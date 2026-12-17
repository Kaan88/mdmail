//! The sidebar's right-click menus and what they open, and mail dragged onto the sidebar.
//!
//! * A folder's menu: Mark all as read, New subfolder, Rename, Move to, Empty (Trash and Spam,
//!   asked first) and Delete folder (asked first; its messages are not destroyed: those only in
//!   it go to Trash, `jmap::Client::delete_folder_tree`). System folders (Inbox, Sent, Drafts,
//!   Trash, Spam, Archive) are not renamed, moved or deleted. The Folders heading has New folder.
//! * A tag's menu: Rename, Colour (a second menu with the palette) and Delete tag (asked first;
//!   Bulwark removeKeyword: the messages keep their keyword).
//! * Rename and New subfolder name the row in place with the toolkit's `rename::Rename` (a new
//!   folder stands as an empty row under its parent, `FolderTree::add_pending`); Move to opens
//!   the Move picker over the folders the folder may go to.
//! * Mail dragged from the list (the row, or the whole selection when the press was on one of
//!   its rows) onto a folder moves it, onto a tag tags it (`crate::dnd::mail_drop_*`), through
//!   the same path as any action, so the undo toast follows. The target row lights up, a small
//!   card with the count follows the pointer, Escape cancels. The drag is the toolkit's
//!   `dnd::Drag` model.
use crate::ui::tokens as tk;
use super::*;
use super::winmenu::WinMenu;
use mdshared_ui::submenu::MarkedNode;
use crate::dnd::{self as mdnd, MailDrop};
use crate::ui::folder_tree::{self, Section};
use folder_tree::PENDING;
use crate::ui::press::Pressed;
use mdshared_ui::dnd::{self, Drag, Release, Step};
use mdshared_ui::gfx::Gfx;
use mdshared_ui::rename::{self, Outcome, Place, Rename, Select};
use std::time::{Duration, Instant};

const MAIL_DRAG_EXPAND: &str = "mdmail.mail-drag.expand";
const MAIL_DRAG_SCROLL: &str = "mdmail.mail-drag.scroll";
const MAIL_DRAG_DWELL: Duration = Duration::from_millis(550);
const MAIL_DRAG_TICK: Duration = Duration::from_millis(30);

/// A choice of a sidebar menu.
#[derive(Clone, Debug, PartialEq)]
pub enum FCmd {
    MarkRead(String, bool),
    /// A new folder under this one (None: at the top level).
    NewFolder(Option<String>),
    Rename(String),
    Move(String),
    MoveTo(String, String),
    Empty(String),
    Delete(String),
    /// The folder's Rules submenu (its rules load when it opens), a rule to run over the mail
    /// already in the folder (folder, rule id, rule name), and Manage rules (Bulwark 1.22.2).
    Rules(String),
    RunRule(String, String, String),
    ManageRules,
    TagRename(String),
    TagColours(String),
    TagColour(String, String),
    TagDelete(String),
    /// Add to / Remove from Favourites.
    Pin(String),
    /// Move a favourite up (true) or down past the one next to it.
    FavMove(String, bool),
    /// Hide from sidebar: unsubscribe (Hide unsubscribed folders on).
    Hide(String),
    Mute(String),
    Icon(String, String),
    Counter(String, String),
    Role(String, Option<String>),
    Export(String),
    ExportAs(String, bool),
    Import(String),
    ImportFiles(String, bool),
    CancelTransfer,
}

/// What the confirm dialog asks about.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    MarkRead { scope: String, count: usize },
    Empty { folder: String, ids: Arc<[(String, jmap::DeleteConfirmation)]> }, Delete(String), TagDelete(String),
    Contact(String),
    /// Merge duplicate contacts: each set to merge, by its cards' ids.
    MergeContacts { sets: Vec<super::contacts_view::MergeReview>, skipped: Vec<(String, String)> },
    /// A rule run over a folder would move mail to Trash (Bulwark askTrash): the folder, the
    /// rule's name, the scanned plan and its Email state, and how many go to Trash.
    RuleTrash { folder: String, name: String, steps: crate::filters_x::Steps, state: String, trashed: usize },
    Files(Vec<(String, bool)>),
    Draft(u64),
    EditableDraftCopy(Box<Value>),
    RetryForward { row: String, error: String },
    MaskedAddress(u64),
    SendWithoutRecovery { gen: u64, key: u64, at: Option<i64> },
    RepeatUnconfirmedSend,
    QuitWithoutSaving,
    QuitDraft(crate::parked::QuitDraft),
    QuitDiscardDraft(crate::parked::QuitDraft),
    Recovered(Vec<String>),
    /// Signing out of the shown account (`sign_out`) or removing another saved one: asked first,
    /// naming it; `count` drafts kept only on this computer are said too.
    RemoveLogin { login: crate::oauth::LoginId, count: usize, sign_out: bool },
    RemoveOldSignIns,
    /// A saved search (of `login`), by id; `name` is asked about.
    SavedSearchDelete { login: String, id: String, name: String },
    /// Pending synced settings would be lost by the Sign out (`sign_out`) or Remove just asked.
    LoseSettings { login: crate::oauth::LoginId, count: usize, sign_out: bool },
    /// The one delete question of Settings (Composing's template delete): the item named in
    /// `title`, Cancel first and focused, the red `verb` (Delete, or Remove for what is only
    /// taken off) on the right. `state`: what the page saw when it asked (a filter script's
    /// state, a folder's subtree, a category's contacts), checked again on the answer.
    SettingsDelete { key: String, title: String, body: String, verb: &'static str, epoch: u64, state: Option<String> },
    SettingsReset,
    /// A Settings press that needs consent but deletes nothing (encryption at rest on or off):
    /// the careful question, Cancel first and focused, as Troubleshooting's Reset.
    SettingsConfirm { key: String, title: String, body: String, action: &'static str, epoch: u64 },
    /// Closing or replacing a changed form no generic Save may commit (the password change,
    /// two-step sign-in, turning on encryption at rest; on leaving, quitting or changing
    /// accounts a typed New app password or New API key too; `form`, by its commit): Discard,
    /// or Keep editing first and focused, never Save. Its Discard goes on with the press `key`
    /// (its Cancel, a new setup, another key picked), with `leave` (leaving Settings or
    /// quitting, and whether it was asked from any view), or, `key` empty and no `leave`, with
    /// the account change asked about (`dock`'s pending change). `epoch`: the security page's.
    SettingsDiscard { key: String, form: &'static str, leave: Option<(SettingsLeave, bool)>, epoch: u64 },
    /// Out of office's Use template over a message with edits not saved (Replace, Cancel first
    /// and focused), for the reply of `account` as read then (`epoch`).
    VacationReplace { account: String, epoch: u64 },
    /// Cancelling the held send of list row `row` (its `submission`).
    CancelSend { row: String, submission: String },
    A11yReset,
    SettingsImport,
    DeviceSyncReupload,
    ClaudeExecutable(String),
    OpenLink(String),
    FolderRole { role: String, target: Option<String>, assignments: Vec<(String, Value)>, label: String },
    AfterFolderExport { folder: String, ids: Vec<String>, action: &'static str, summary: String },
    Mail { ids: Vec<String>, action: String, generation: u64, folder: String, permanent: Vec<(String, Option<jmap::DeleteConfirmation>)>, conversations: Option<usize>, targets: reading::MailTargets, archive_label: Option<&'static str> },
    CopyConversation { ids: Vec<String>, dest: crate::copymsg::Dest, generation: u64, conversations: usize },
    BlockSender { id: String, sender: String, rule: Value },
    ReplaceContact { name: String, address: String },
    SaveEditor(EditorKind),
    DiscardCalendarScope,
    /// Turning Trash or Junk retention on for one account (its `state_key`, shown as `label`):
    /// deleting for good from then on. Asked only after the user's own act (the days set in
    /// Settings, the folder note's "Turn on"); Cancel is the default (`default_choice`).
    Retention { account: String, label: String, role: String, folder: String, days: i64, revision: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorKind { Contact, Calendar, Settings }

/// Where leaving Settings was going when it asked about unsaved edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsLeave {
    Rail(crate::ui::layout::RailItem),
    Close,
    Quit,
    /// About's Restart to update: the user's quit, asked about like Quit before the update starts.
    Update,
    Inline { editor: crate::ui::settings_page::InlineEditorTarget, login: Option<String> },
}

impl SettingsLeave {
    /// Leaving ends mdmail (a quit, or a restart to update): every unsaved edit is asked about,
    /// the inline editors' too, since nothing stays in memory after it.
    pub(super) fn ends_app(&self) -> bool { matches!(self, Self::Quit | Self::Update) }
}

/// What waits for Settings' writes after Save: leaving, or the account change asked about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AfterSave {
    Leave(SettingsLeave),
    Account,
    /// A quit or a restart to update waits for Settings writes still on their way, then checks
    /// again for unsaved edits (`settings_ready_to_end`).
    Recheck(SettingsLeave),
}

impl Ask {
    /// The Settings delete question with its Delete (`SettingsDelete`).
    pub(super) fn settings_delete(key: String, title: String, body: impl Into<String>, epoch: u64, state: Option<String>) -> Ask {
        Ask::SettingsDelete { key, title, body: body.into(), verb: "Delete", epoch, state }
    }

    fn default_choice(&self) -> crate::ui::confirm::Choice { self.tone().default_choice() }

    /// Whether this confirmation question belongs to the active composer (and therefore draws in
    /// the popped-out compose window while the draft is popped out).
    pub(super) fn is_composer(&self) -> bool {
        matches!(self, Ask::Draft(_) | Ask::MaskedAddress(_) | Ask::SendWithoutRecovery { .. } | Ask::RepeatUnconfirmedSend)
    }

    /// The cancel button's words: "Cancel" unless that would read like the action.
    pub(super) fn cancel_label(&self) -> &'static str {
        match self {
            Ask::CancelSend { .. } => "Keep scheduled",
            Ask::SettingsDiscard { .. } => "Keep editing",
            _ => "Cancel",
        }
    }

    /// The action's role (V3): red only for delete, discard, empty and remove; a dangerous
    /// question that is not a deletion keeps Cancel as its accented default (D8); an ordinary
    /// one puts the accent and the default on its action.
    pub(super) fn tone(&self) -> crate::ui::confirm::Tone {
        use crate::ui::confirm::Tone::{Careful, Destructive, Plain};
        match self {
            Ask::Empty { .. } | Ask::Delete(_) | Ask::TagDelete(_) | Ask::Contact(_) | Ask::Files(_) | Ask::Draft(_)
            | Ask::Recovered(_) | Ask::RemoveLogin { sign_out: false, .. } | Ask::RemoveOldSignIns | Ask::SavedSearchDelete { .. } | Ask::SettingsDelete { .. }
            | Ask::ReplaceContact { .. } | Ask::DiscardCalendarScope | Ask::SaveEditor(_) | Ask::QuitWithoutSaving | Ask::SettingsDiscard { .. }
            | Ask::QuitDraft(_) | Ask::QuitDiscardDraft(_) => Destructive,
            // the opt-in archive question guards against stray keys: Cancel stays its default
            Ask::Mail { action, permanent, archive_label, .. } => if permanent.is_empty() && (action == "archive" || archive_label.is_some()) { Careful } else { Destructive },
            Ask::AfterFolderExport { action, .. } => if *action == "archive" { Careful } else { Destructive },
            Ask::MaskedAddress(_) | Ask::SettingsImport | Ask::CopyConversation { .. } | Ask::RetryForward { .. } => Plain,
            Ask::RemoveLogin { sign_out: true, .. } | Ask::MergeContacts { .. } | Ask::EditableDraftCopy(_) | Ask::SendWithoutRecovery { .. } | Ask::RepeatUnconfirmedSend | Ask::LoseSettings { .. }
            | Ask::SettingsReset | Ask::SettingsConfirm { .. } | Ask::VacationReplace { .. } | Ask::A11yReset | Ask::DeviceSyncReupload | Ask::CancelSend { .. } | Ask::ClaudeExecutable(_) | Ask::OpenLink(_)
            | Ask::FolderRole { .. } | Ask::BlockSender { .. } | Ask::Retention { .. } | Ask::RuleTrash { .. } | Ask::MarkRead { .. } => Careful,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AskHit { Yes, No, SaveEditor(crate::ui::confirm::SaveChoice) }

#[test]
fn bulk_dialog_keeps_full_scope_and_filters_in_wrapped_body() {
    let shell = Shell::new(true);
    let query = crate::gsearch::parse("account:robin@example.com is:untagged");
    let login = crate::oauth::LoginId::from_entry(&json!({"loginId":"robin","user":"robin@example.com"}));
    let (source, writes) = crate::unified::scope_tests::fixture("robin-mail", "robin", vec![json!({"id":"inbox","role":"inbox"})], vec![
        json!({"id":"plain","mailboxIds":{"inbox":true},"keywords":{}}),
        json!({"id":"tagged","mailboxIds":{"inbox":true},"keywords":{"$label:other":true}}),
    ]);
    let request = crate::mail_scope::Request::search(query, "All inboxes".into(), &[login]);
    let resolved = crate::unified::resolved_sources(crate::mail_scope::ResolvedScope { request, ..Default::default() }, vec![source], crate::unified::View::Inboxes);
    let plan = resolved.prepare(&Default::default()).unwrap();
    let scope = crate::mail_scope::read_scope_text(&resolved.request.title, &resolved.request.query);
    let a = Ask::MarkRead { scope, count: plan.count() };
    let (title, body, _) = shell.ask_words(&a);
    assert_eq!(title, "Mark 1 message as read?");
    assert!(body.contains("All inboxes") && body.contains("robin@example.com") && body.contains("No tags"));
    assert_eq!(*writes.lock().unwrap(), []);
    assert_eq!(plan.write().0, 1);
    assert_eq!(*writes.lock().unwrap(), [("robin-mail".into(), "plain".into())]);
}

/// What a rename field names.
#[derive(Clone, Debug, PartialEq)]
pub enum Naming { Folder(String), NewFolder, Tag(String) }

struct DeferredListPress {
    id: String,
    many: bool,
    avatar: bool,
}

/// The sidebar menus' state in the window.
#[derive(Default)]
pub struct FolderUi {
    pub ask: Option<Ask>,
    pub(super) pending_read: Option<(u64, String, super::list_head::PendingRead)>,
    pub(super) mark_read_after_search: Option<u64>,
    pub(super) claude_reply: Option<std::sync::mpsc::Sender<bool>>,
    ask_login: String,
    empty_request: u64,
    /// When the question came up: a careful one takes no input for [`ASK_SETTLE`] after.
    ask_at: Option<std::time::Instant>,
    pub(super) ask_focus: crate::ui::confirm::Choice,
    save_focus: crate::ui::confirm::SaveChoice,
    ask_hover: Option<AskHit>,
    ask_press: crate::ui::press::Press<AskHit>,
    ask_hits: Vec<(AskHit, Rect)>,
    merge_scroll: Option<MergeScroll>,
    /// The question on screen, kept until its exit has played (`dialog::Shown`).
    pub(super) ask_shown: crate::ui::dialog::Shown,
    pub rename: Option<(Naming, Rename)>,
    /// Leaving Settings asked about unsaved edits: where it was going, and the account the page
    /// belongs to.
    pub(super) settings_leave: Option<(SettingsLeave, Option<String>)>,
    /// Settings writes running on workers, whether one failed since the last Save, and what
    /// goes on when they are all done.
    pub(super) settings_writes: usize,
    pub(super) settings_write_failed: bool,
    /// The words of the next Settings server job (`server_settings::JobWords`), set by the
    /// press that starts it; a save's when none was set.
    pub(super) settings_job_words: Option<crate::server_settings::JobWords>,
    /// The delete press (its key) the next Settings server job runs, set by the delete
    /// dialog's answer: when it goes through, an editor of the item deleted goes with it.
    pub(super) settings_job_deletes: Option<String>,
    pub(super) settings_after: Option<AfterSave>,
    /// The template editor (its `tpl_session`) whose close or replacement the question's Save
    /// is saving: the press asked about goes on only on that editor (`settings_template_held`).
    pub(super) settings_tpl_session: Option<u64>,
    gfx: Gfx,
    /// The mail being dragged (list ids) and the sidebar row under it.
    pub drag: Drag<Vec<String>, MailDrop>,
    /// Row identity stays stable if the list reloads between press and release.
    deferred: Option<DeferredListPress>,
    /// The similar-emails groups the dragged rows stood for at the press (`mail::freeze`).
    pub(super) drag_frozen: mail::Frozen,
    expand_at: Option<(Key, Instant)>,
    drag_scroll_armed: bool,
    /// The id of the next folder the demo makes.
    demo_next: u32,
    pub transfer: Option<super::mail_transfer::Job>,
    folder_menu_at: (f32, f32),
    reorder: Drag<String, FolderDrop>,
}

struct MergeScroll {
    offset: f32,
    extent: Option<kit::scroll::Extent>,
    bar: kit::scroll::Scroll,
}

impl MergeScroll {
    fn by(&mut self, by: f32) {
        if let Some(extent) = &mut self.extent {
            self.offset = (self.offset + by).clamp(0.0, (extent.content - extent.view).max(0.0) as f32);
            extent.offset = self.offset.into();
        }
    }
}

fn same_folder_login(expected: &str, current: &str) -> bool {
    !expected.is_empty() && expected == current
}

#[test]
fn a_stale_folder_action_cannot_run_on_a_second_login_with_the_same_folder_id() {
    assert!(same_folder_login("login-a", "login-a"));
    assert!(!same_folder_login("login-a", "login-b"));
    assert!(!same_folder_login("", ""));
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FolderDrop { id: String, zone: &'static str }

/// How long a question that turns on deleting for good takes no input after it comes up (a
/// press or key meant for what was there before must not answer it).
pub const ASK_SETTLE: std::time::Duration = std::time::Duration::from_millis(500);

#[test]
fn rereview_fresh_retry_is_ready_without_the_confirmation_delay() {
    let question = Ask::RetryForward { row: "message".into(), error: "Offline".into() };
    assert!(!settling(&question, Some(std::time::Duration::from_millis(100))));
}

/// Whether input to the question `a`, up since `at`, is still held back (`ASK_SETTLE`, only
/// for retention and the asynchronous After export prompt).
pub fn settling(a: &Ask, since: Option<std::time::Duration>) -> bool {
    if matches!(a, Ask::RetryForward { .. }) { return false; }
    // a question whose Enter runs its action can come up a moment after the user's own act (a
    // copy waiting for its rows): it takes no stray key until it settles
    (a.tone() == crate::ui::confirm::Tone::Plain || matches!(a, Ask::Retention { .. } | Ask::AfterFolderExport { .. } | Ask::MaskedAddress(_))) && since.is_some_and(|d| d < ASK_SETTLE)
}

/// What "Empty" does to a folder: Trash and Spam are emptied for good; any other folder moves its
/// mail to Trash, or deletes it for good with Delete set to "permanent" (Bulwark
/// emptyFolderMovesToTrash).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EmptyKind { TrashOrSpam, ToTrash, Forever }

/// How many messages a rule's plan moves to Trash (`trash`: that folder's id).
pub(super) fn trashed_by(steps: &[(String, Vec<String>, String)], trash: Option<&str>) -> usize {
    steps.iter().filter(|(kind, _, to)| kind == "move" && Some(to.as_str()) == trash).map(|(_, ids, _)| ids.len()).sum()
}

pub(super) fn empty_kind(role: &str) -> EmptyKind {
    if matches!(role, "trash" | "junk") { EmptyKind::TrashOrSpam }
    else if settings::str_pref("deleteAction", "trash") == "permanent" { EmptyKind::Forever }
    else { EmptyKind::ToTrash }
}

impl Shell {
    // ---------------- menus ----------------

    /// The right-click menu of tree row `i` at `at`.
    pub(super) fn tree_menu(&mut self, cx: &mut Cx<'_, Msg>, i: usize, at: (f32, f32)) {
        let Some(key) = self.tree.outline.visible().get(i).map(|r| r.id.clone()) else { return };
        self.tree_menu_key(cx, key, at);
    }

    /// The right-click or Shift+F10 menu of tree row `key`; the row is marked while it is open.
    pub(super) fn tree_menu_key(&mut self, cx: &mut Cx<'_, Msg>, key: Key, at: (f32, f32)) {
        self.tree.set_ctx(None);
        self.tree_menu_open(cx, key.clone(), at);
        if self.menu.is_some() { self.tree.set_ctx(Some(key)); }
    }

    /// Shift+F10 or the Menu key with the keyboard on the tree: the selected row's menu beside it.
    pub(super) fn tree_context_key(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        let Some(key) = self.tree.outline.selected().cloned() else { return false };
        let area = self.side_parts(self.frame(cx).side).tree;
        let Some(i) = self.tree.outline.visible().iter().position(|r| r.id == key) else { return false };
        let Some(rect) = self.tree.outline.rect(area, self.m.row_pitch, self.tree_scroll, i) else { return false };
        self.tree_menu_key(cx, key, (rect.x + 80.0_f32.min(rect.w / 2.0), rect.cy()));
        cx.request_redraw_all();
        true
    }

    fn tree_menu_open(&mut self, cx: &mut Cx<'_, Msg>, key: Key, at: (f32, f32)) {
        let login = mail::view_login();
        let f = |c: FCmd| Pick::Folder(login.clone(), c);
        // rows that open their choices beside them (the Import and Export formats): (row, choices)
        let mut opens: Vec<(usize, Vec<MarkedItem<Pick>>)> = Vec::new();
        // the Rules row: its rules are read from the server when it opens
        let mut lazy: Option<usize> = None;
        let items: Vec<MarkedItem<Pick>> = match &key {
            // tags: the tags part of the Folders page (there is no tag editor of its own yet)
            Key::Account | Key::Section(Section::AcrossAccounts | Section::Favourites) => return,
            Key::Section(Section::Tags) | Key::TagGroup(_) => vec![Item::new(Pick::Do(reading::Cmd::ManageTags), "&Manage tags").icon(icons::EDIT).into()],
            Key::Section(Section::Folders) => vec![Item::new(f(FCmd::NewFolder(None)), "&New folder\u{2026}").icon(icons::PLUS).into()],
            Key::Folder(id) | Key::Favourite(id) if id == PENDING || mail::is_virtual_folder(id) => return,
            Key::Folder(id) | Key::Favourite(id) => {
                // the favourite's own row can move among the favourites (Bulwark 1.22.2)
                let fav_row = matches!(key, Key::Favourite(_));
                let role = mail::mailbox_role(id);
                let system = !role.is_empty();
                let boxes = mail::mailboxes();
                let Some(m) = boxes.iter().find(|m| m["id"] == id.as_str()) else { return };
                let total = m["totalEmails"].as_i64().unwrap_or(0);
                let unread = m["unreadEmails"].as_i64().unwrap_or(0);
                let can_read = m["myRights"]["maySetSeen"] != false;
                let trash_or_spam = matches!(role.as_str(), "trash" | "junk");
                let mut v: Vec<MarkedItem<Pick>> = Vec::new();
                if fav_row {
                    let favs = self.tree.favourites();
                    let at = favs.iter().position(|x| x == id).unwrap_or(0);
                    if at > 0 { v.push(Item::new(f(FCmd::FavMove(id.clone(), true)), "Move up").icon(icons::UP).into()); }
                    if at + 1 < favs.len() { v.push(Item::new(f(FCmd::FavMove(id.clone(), false)), "Move down").icon(icons::DOWN).into()); }
                }
                v.extend([
                    Item::new(f(FCmd::MarkRead(id.clone(), false)), "Mark all as &read").icon(icons::UNREAD).enabled(can_read && unread > 0).into(),
                ]);
                if crate::folders::has_children(&boxes, id) {
                    v.push(Item::new(f(FCmd::MarkRead(id.clone(), true)), "Mark folder and subfolders as read").icon(icons::UNREAD)
                        .enabled(can_read && crate::folders::subtree_unread(&boxes, id) > 0).into());
                }
                if !trash_or_spam {
                    v.push(Item::new(f(FCmd::NewFolder(Some(id.clone()))), "&New subfolder\u{2026}").icon(icons::PLUS).sep().into());
                }
                if !system {
                    v.push(Item::new(f(FCmd::Rename(id.clone())), "Rena&me").icon(icons::EDIT).hint("F2").into());
                    v.push(Item::new(f(FCmd::Move(id.clone())), "M&ove to\u{2026}").icon(icons::MOVE_TO).into());
                }
                v.push(Item::new(f(FCmd::Pin(id.clone())), if mail::is_pinned(id) { "Remove from Favourites" } else { "Add to Favourites" }).icon(icons::STAR).into());
                // Rules: run a saved rule over the mail already here (Bulwark FolderRulesSubMenu;
                // not for folders that get no incoming mail, nor without Sieve)
                // nor for a shared account's folder: the rules and the scan are the login's own
                // account's (`filters_x::scan_folder` reads `c.account`)
                let shared = crate::shared_mail::is_shared(id);
                if self.can_run_rules() && !shared && !matches!(role.as_str(), "sent" | "drafts" | "scheduled" | "trash" | "junk") {
                    lazy = Some(v.len());
                    v.push(Item::new(f(FCmd::Rules(id.clone())), "R&ules").icon(icons::TAG).into());
                }
                if !crate::folders::mute_hidden(&role) && role != "scheduled" {
                    let muted = mail::is_muted(id);
                    v.push(Item::new(f(FCmd::Mute(id.clone())), if muted { "Unmute notifications" } else { "Mute notifications" }).icon(icons::BELL).into());
                }
                // Hide from sidebar: only while unsubscribed folders are hidden, for a folder without a role
                if settings::Settings::load().bool(crate::folders::KEY_HIDE_UNSUBSCRIBED, false) && crate::folders::can_hide(m)
                    && !crate::shared_mail::is_shared(id) && m["isSubscribed"] != false {
                    v.push(Item::new(f(FCmd::Hide(id.clone())), "Hide from sidebar").icon(icons::EYE_OFF).into());
                }
                // Import and Export open their formats beside them (a cascade); disabled, they open nothing
                if !trash_or_spam {
                    let can = m["myRights"]["mayAddItems"] != false && self.fm.transfer.is_none();
                    if can { opens.push((v.len(), super::mail_transfer::transfer_rows(&login, id, false))); }
                    v.push(Item::new(f(FCmd::Import(id.clone())), "Import messages").icon(icons::FOLDER).sep().enabled(can).into());
                }
                if let Some(job) = &self.fm.transfer {
                    v.push(Item::new(f(FCmd::CancelTransfer), job.cancel_label()).enabled(job.cancellable()).into());
                } else {
                    let can = self.fm.transfer.is_none() && m["myRights"]["mayReadItems"] != false && total > 0;
                    if can { opens.push((v.len(), super::mail_transfer::transfer_rows(&login, id, true))); }
                    v.push(Item::new(f(FCmd::Export(id.clone())), "Export messages").icon(mdshared_ui::glyph::DOWNLOAD).enabled(can).into());
                }
                if trash_or_spam {
                    let label = if role == "trash" { "&Empty Trash\u{2026}" } else { "&Empty Spam\u{2026}" };
                    v.push(Item::new(f(FCmd::Empty(id.clone())), label).icon(icons::DELETE).sep().enabled(total > 0).danger());
                }
                // any other folder of the user's own: "Empty folder…" (Bulwark mail_p2_folders);
                // not a shared account's, whose messages the login's own account would be asked
                // for and moved in (`empty_mailbox_snapshot`, `move_to` use `c.account`)
                if !system && !shared && role != "scheduled" {
                    let can = m["myRights"]["mayRemoveItems"] != false;
                    v.push(Item::new(f(FCmd::Empty(id.clone())), "Empty folder\u{2026}").icon(icons::DELETE).sep().enabled(total > 0 && can).danger());
                }
                // a tree that holds a system folder is not deleted (`jmap::delete_folder_tree` refuses too)
                let holds_system = crate::folders::subtree_has_role(&boxes, id);
                if !system { v.push(Item::new(f(FCmd::Delete(id.clone())), "&Delete folder\u{2026}").icon(icons::DELETE).enabled(!holds_system).danger()); }
                v
            }
            // a tag: Rename, Colour (its colours open beside it: a cascade) and Delete tag
            Key::Tag(id) => {
                let nodes = vec![
                    MarkedNode::new(Item::new(f(FCmd::TagRename(id.clone())), "Rena&me").icon(icons::EDIT).hint("F2")),
                    MarkedNode::submenu(Item::new(f(FCmd::TagColours(id.clone())), "&Colour").icon(icons::PALETTE), self.tag_colour_rows(id).into_iter().map(MarkedNode::new).collect()),
                    MarkedNode::new(Item::new(f(FCmd::TagDelete(id.clone())), "&Delete tag\u{2026}").icon(icons::DELETE).sep().danger()),
                ];
                self.rx.menu_for.clear();
                self.fm.folder_menu_at = at;
                self.menu = Some(WinMenu::tree(nodes, at, 220.0, cx.high_contrast()));
                self.rx.last = format!("tree menu {key:?}");
                return cx.request_redraw_all();
            }
        };
        self.rx.menu_for.clear();
        self.fm.folder_menu_at = at;
        if opens.is_empty() && lazy.is_none() {
            let mut m = Menu::new_marked(items, at.0, at.1, false).access_keys(true).min_width(220.0);
            m.set_high_contrast(cx.high_contrast());
            self.menu = Some(m.into());
        } else {
            let mut opens = opens.into_iter().peekable();
            let nodes = items.into_iter().enumerate().map(|(i, it)| match opens.next_if(|(k, _)| *k == i) {
                Some((_, kids)) => MarkedNode::submenu(it, kids.into_iter().map(MarkedNode::new).collect()),
                None if lazy == Some(i) => MarkedNode::lazy(it, "Loading rules\u{2026}").when_empty("No rules yet"),
                None => MarkedNode::new(it),
            }).collect();
            self.menu = Some(WinMenu::tree(nodes, at, 220.0, cx.high_contrast()));
        }
        self.rx.last = format!("tree menu {key:?}");
        cx.request_redraw_all();
    }

    /// The tag's colours, each with its dot (the toolkit's `Lead::Dot`), the current one marked:
    /// the Colour submenu of a tag's menu.
    fn tag_colour_rows(&self, id: &str) -> Vec<MarkedItem<Pick>> {
        let now = crate::tags::defs().into_iter().find(|t| t.id == id).map(|t| t.color).unwrap_or_default();
        crate::tags::PALETTE.iter().map(|c| {
            let mut name = c.to_string();
            if let Some(f) = name.get_mut(0..1) { f.make_ascii_uppercase(); }
            Item::new(Pick::Folder(mail::view_login(), FCmd::TagColour(id.to_string(), c.to_string())), name).radio(now == *c)
                .inline_lead(mdshared_ui::menu::Lead::Dot(crate::tags::dot_rgb(c)), crate::tags::DOT_PX)
        }).collect()
    }

    /// The tag's colours as a menu of their own: a Colour row chosen without its submenu open
    /// (Enter on it opens the submenu; this is the automation's way and a fallback).
    fn tag_colours(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let items = self.tag_colour_rows(id);
        let at = self.pointer;
        let mut m = Menu::new_marked(items, at.0, at.1, false).min_width(200.0);
        m.set_high_contrast(cx.high_contrast());
        self.menu = Some(m.into());
        cx.request_redraw_all();
    }

    /// A sidebar menu's choice.
    pub(super) fn folder_cmd(&mut self, cx: &mut Cx<'_, Msg>, login: &str, c: FCmd) {
        if !same_folder_login(login, &mail::view_login()) {
            self.status = "The account changed. Open the folder menu again.".as_warning();
            return cx.request_redraw_all();
        }
        self.rx.last = format!("folder {c:?}");
        match c {
            FCmd::MarkRead(id, tree) => self.folder_mark_read(cx, &id, tree),
            FCmd::NewFolder(parent) => {
                if let Some(i) = self.tree.add_pending(parent.as_deref()) {
                    self.reveal_tree_row(cx, i);
                    self.fm.rename = Some((Naming::NewFolder, undoable(Rename::new("", Select::All))));
                }
            }
            FCmd::Rename(id) => {
                let name = self.tree.label(&Key::Folder(id.clone()));
                self.start_rename(cx, Key::Folder(id.clone()), Naming::Folder(id), &name);
            }
            FCmd::TagRename(id) => {
                let name = self.tree.label(&Key::Tag(id.clone()));
                self.start_rename(cx, Key::Tag(id.clone()), Naming::Tag(id), &name);
            }
            FCmd::Move(id) => self.open_folder_picker(cx, login, &id),
            FCmd::MoveTo(id, to) => self.move_folder(cx, &id, &to, false),
            FCmd::TagColours(id) => self.tag_colours(cx, &id),
            FCmd::TagColour(id, colour) => {
                let mut defs = crate::tags::defs();
                crate::tags::set_color(&mut defs, &id, &colour);
                crate::tags::save(&defs);
                self.folders_changed(cx);
            }
            FCmd::Empty(id) => self.ask_empty(cx, id),
            FCmd::Rules(_) => {}
            FCmd::RunRule(folder, rule, name) => self.run_rule_on_folder(cx, folder, rule, name),
            FCmd::ManageRules => {
                self.open_settings(cx);
                if let Some(pg) = self.settings_page.as_mut() { pg.open_id(crate::settings::page::FILTERS); }
            }
            FCmd::Delete(id) if crate::folders::subtree_has_role(&mail::mailboxes(), &id) => self.status = "That folder holds a system folder and is not deleted.".as_warning(),
            FCmd::Delete(id) => self.ask_open(Ask::Delete(id)),
            FCmd::TagDelete(id) => self.ask_open(Ask::TagDelete(id)),
            FCmd::Pin(id) => {
                if !crate::ctxmenu::toggle_pin(&id) { self.status = format!("Favourites hold at most {} folders.", crate::folders::MAX_FAVOURITES).as_warning(); }
                self.folders_changed(cx);
            }
            FCmd::FavMove(id, up) => {
                let favs = self.tree.favourites();
                if let Some(at) = favs.iter().position(|x| *x == id) {
                    let other = if up { at.checked_sub(1) } else { Some(at + 1) };
                    if let Some(other) = other.and_then(|o| favs.get(o)) {
                        let (a, b) = (mail::pin_key_of(&id), mail::pin_key_of(other));
                        crate::settings::update_pref(crate::folders::KEY_PINNED, |v| crate::folders::swap_pins(v, &a, &b));
                    }
                }
                self.folders_changed(cx);
            }
            FCmd::Hide(id) => {
                if self.demo {
                    mail::patch_mailboxes(|boxes| for m in boxes { if m["id"] == id.as_str() { m["isSubscribed"] = json!(false); } });
                    self.folders_changed(cx);
                }
                let name = self.tree.label(&Key::Folder(id.clone()));
                self.folder_write(move |c| c.set_mailbox_subscribed(&id, false), format!("{name} is hidden from the sidebar"));
            }
            FCmd::Mute(id) => {
                self.status = crate::ctxmenu::toggle_mute(&id).into();
                self.folders_changed(cx);
            }
            FCmd::Icon(id, icon) => {
                crate::ctxmenu::set_icon(&id, &icon);
                self.folders_changed(cx);
                self.refresh_folder_settings();
            }
            FCmd::Counter(id, mode) => {
                crate::ctxmenu::set_count_mode(&id, &mode);
                self.folders_changed(cx);
                self.refresh_folder_settings();
            }
            FCmd::Role(role, target) => self.folder_role_choice(cx, role, target),
            FCmd::Export(id) => self.folder_transfer_menu(cx, &id, true, self.fm.folder_menu_at),
            FCmd::Import(id) => self.folder_transfer_menu(cx, &id, false, self.fm.folder_menu_at),
            FCmd::ExportAs(id, mbox) => self.export_folder(cx, id, mbox),
            FCmd::ImportFiles(id, keep) => self.import_folder(id, keep),
            FCmd::CancelTransfer => self.cancel_transfer(),
        }
        cx.request_redraw_all();
    }

    fn reveal_tree_row(&mut self, cx: &mut Cx<'_, Msg>, i: usize) {
        let area = self.side_parts(self.frame(cx).side).tree;
        let top = i as f32 * self.m.row_pitch;
        if top < self.tree_scroll { self.tree_scroll = top; }
        if top + self.m.row_pitch > self.tree_scroll + area.h { self.tree_scroll = top + self.m.row_pitch - area.h; }
    }

    fn start_rename(&mut self, cx: &mut Cx<'_, Msg>, key: Key, what: Naming, name: &str) {
        self.tree.outline.reveal(&key);
        if let Some(i) = self.tree.outline.visible().iter().position(|r| r.id == key) { self.reveal_tree_row(cx, i); }
        self.fm.rename = Some((what, undoable(Rename::new(name, Select::All))));
    }

    /// The row a rename field is over, and where its field goes: the part of the row the name is
    /// drawn in, so the name does not move when the field opens.
    fn rename_place(&self, cx: &Cx<'_, Msg>) -> Option<Place> {
        let (what, _) = self.fm.rename.as_ref()?;
        let i = match what {
            Naming::NewFolder => self.tree.pending_row()?,
            Naming::Folder(id) => self.tree.outline.visible().iter().position(|r| r.id == Key::Folder(id.clone()))?,
            Naming::Tag(id) => self.tree.outline.visible().iter().position(|r| r.id == Key::Tag(id.clone()))?,
        };
        let area = self.side_parts(self.frame(cx).side).tree;
        let (b, text_x) = self.tree_label_at(area, i)?;
        let frame = Rect::new(text_x - rename::PAD, b.y + 3.0, (b.right() - 6.0 - text_x + rename::PAD).max(40.0), b.h - 6.0);
        Some(Place::new(frame, area, cx.scale()))
    }

    /// A tree row's box and where its name starts (as `draw_side` draws them).
    pub(super) fn tree_label_at(&self, area: Rect, i: usize) -> Option<(Rect, f32)> {
        let row = self.tree.outline.visible().get(i)?;
        let r = self.tree.outline.rect(area, self.m.row_pitch, self.tree_scroll, i)?;
        let b = row_box(r, &self.m);
        let flat_tag = matches!(row.id, Key::Tag(_) | Key::TagGroup(_)) && !self.tree.tags_nested();
        let icon_cx = if top_system(row) || flat_tag { b.x + 18.0 } else { b.x + 40.0 + (row.depth.max(1) - 1) as f32 * self.m.indent };
        Some((b, icon_cx + 18.0))
    }

    /// The name a rename field committed.
    fn commit_rename(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some((what, field)) = self.fm.rename.as_mut() else { return };
        let name = field.name().trim().to_string();
        let what = what.clone();
        if name.is_empty() { field.refuse("Give it a name."); return; }
        match what {
            Naming::Tag(id) => {
                let mut defs = crate::tags::defs();
                if let Err(e) = crate::tags::rename(&mut defs, &id, &name) { if let Some((_, f)) = self.fm.rename.as_mut() { f.refuse(e); } return; }
                crate::tags::save(&defs);
                self.status = format!("Tag renamed to {name}").into();
            }
            Naming::Folder(id) => {
                let parent = mail::mailboxes().iter().find(|m| m["id"] == id.as_str()).and_then(|m| m["parentId"].as_str().map(String::from));
                if let Some(e) = name_taken(parent.as_deref(), &name, Some(&id)) { if let Some((_, f)) = self.fm.rename.as_mut() { f.refuse(e); } return; }
                mail::patch_mailboxes(|l| { if let Some(m) = l.iter_mut().find(|m| m["id"] == id.as_str()) { m["name"] = json!(name); } });
                let (id2, name2) = (id.clone(), name.clone());
                self.folder_write(move |c| c.rename_mailbox(&id2, &name2), format!("Folder renamed to {name}"));
            }
            Naming::NewFolder => {
                let parent = self.tree.pending_parent().flatten();
                if let Some(e) = name_taken(parent.as_deref(), &name, None) { if let Some((_, f)) = self.fm.rename.as_mut() { f.refuse(e); } return; }
                self.tree.drop_pending();
                let done = format!("Folder {name} created");
                if matches!(self.session, Session::Live { .. }) {
                    self.create_folder_live(name, parent, done);
                } else {
                    // the demo: a folder of its own, in memory
                    self.fm.demo_next += 1;
                    let id = format!("demo-new-{}", self.fm.demo_next);
                    mail::patch_mailboxes(|l| l.push(json!({"id": id, "name": name, "parentId": parent, "role": null, "totalEmails": 0, "unreadEmails": 0, "sortOrder": 50, "isSubscribed": true})));
                    self.status = done.into();
                }
            }
        }
        self.end_rename(cx);
    }

    fn end_rename(&mut self, cx: &mut Cx<'_, Msg>) {
        if matches!(self.fm.rename, Some((Naming::NewFolder, _))) { self.tree.drop_pending(); }
        self.fm.rename = None;
        cx.set_ime_focus(None);
        self.folders_changed(cx);
        cx.request_redraw_all();
    }

    /// A folder write in the account's lane: the folders are read again after it (the local
    /// change stays meanwhile); a failure says so, and the read puts the server's back.
    pub(super) fn folder_write(&mut self, run: impl FnOnce(&jmap::Client) -> Result<(), String> + Send + 'static, done: String) {
        let demo_status = done.clone();
        self.folder_write_status(move |c| run(c).map(|()| done), demo_status);
    }

    pub(super) fn delete_tag_definition(&mut self, cx: &mut Cx<'_, Msg>, id: &str) -> bool {
        let removed = self.remove_tag_definition(id);
        if removed { self.folders_changed(cx); }
        removed
    }

    /// [`delete_tag_definition`](Self::delete_tag_definition) before the folder list is told:
    /// the tag leaves the list, and a Settings editor of it goes with it (any other stays).
    pub(super) fn remove_tag_definition(&mut self, id: &str) -> bool {
        let login = self.settings_page.as_ref().and_then(|p| p.login.clone()).unwrap_or_else(mail::view_login);
        let mut defs = crate::tags::defs_for(&login);
        if let Err(e) = crate::tags::remove(&mut defs, id) {
            self.status = e.as_error();
            return false;
        }
        crate::tags::save_for(&login, &defs);
        self.status = "Tag deleted".into();
        if let Some(p) = self.settings_page.as_mut() {
            p.forget_deleted_tag(id);
            p.load();
        }
        true
    }

    /// Like [`Self::folder_write`], for a move that can be put back: the toast offers Undo with each
    /// folder's old place (`undo`: the `Mailbox/set` patches that restore it).
    fn folder_write_undoable(&mut self, run: impl FnOnce(&jmap::Client) -> Result<(), String> + Send + 'static,
        done: String, undo: Vec<(String, Value)>, settings_move: Option<Arc<()>>,
    ) {
        let demo_status = done.clone();
        self.folder_write_result(move |c| run(c).map(|()| done), demo_status, Some(undo), settings_move);
    }

    fn folder_write_status(&mut self, run: impl FnOnce(&jmap::Client) -> Result<String, String> + Send + 'static, demo_status: String) {
        self.folder_write_result(run, demo_status, None, None);
    }

    fn folder_write_result(&mut self, run: impl FnOnce(&jmap::Client) -> Result<String, String> + Send + 'static, demo_status: String,
        undo: Option<Vec<(String, Value)>>, settings_move: Option<Arc<()>>,
    ) {
        let action = undo.filter(|u| !u.is_empty()).map(|u| self.undo_action(UndoOp::FolderOrder(u)));
        let with_undo = move |s: Status| match action { Some(a) => s.with_action(a), None => s };
        let Session::Live { client, .. } = &self.session else {
            self.status = with_undo(Status::success(demo_status));
            if let Some(token) = settings_move { self.finish_settings_move(&token, true); }
            return;
        };
        let client = client.clone();
        let c = client.clone();
        if settings_move.is_some() { self.settings_write_started(); }
        crate::writeq::other(crate::writeq::global(), &client, run, move |res| {
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) {
                    if let Some(token) = settings_move {
                        sh.finish_settings_move(&token, false);
                        sh.settings_write_done(cx, false);
                    }
                    return;
                }
                let ok = res.is_ok();
                sh.status = match res { Ok(status) => with_undo(Status::success(status)), Err(e) => Status::error(format!("Could not change the folder: {e}")) };
                crate::ctxmenu::folders_changed(&crate::unified::login_of(&c));
                if sh.view == RailItem::Settings {
                    sh.settings_server_tab.clear();
                    sh.settings_server_load();
                }
                sh.reload_folders_from(true);
                sh.sync_list();
                if let Some(token) = settings_move {
                    sh.finish_settings_move(&token, ok);
                    sh.settings_write_done(cx, ok);
                }
                cx.request_redraw_all();
            });
        });
    }

    /// A new folder on the server: it shows in the tree as soon as the server gives its id (from
    /// the Mailbox/set answer), then the folders are read again for the server's own values.
    fn create_folder_live(&mut self, name: String, parent: Option<String>, done: String) {
        let Session::Live { client, .. } = &self.session else { return };
        let c = client.clone();
        let (n2, p2) = (name.clone(), parent.clone());
        crate::writeq::other(crate::writeq::global(), client, move |c: &jmap::Client| c.create_mailbox(&n2, p2.as_deref()), move |res: Result<String, String>| {
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                match res {
                    Ok(id) => {
                        mail::patch_mailboxes(|l| if !l.iter().any(|m| m["id"] == id.as_str()) {
                            l.push(json!({"id": id, "name": name, "parentId": parent, "role": null, "totalEmails": 0, "unreadEmails": 0, "sortOrder": 0, "isSubscribed": true, "myRights": {"mayReadItems": true, "mayAddItems": true, "mayRemoveItems": true, "mayRename": true, "mayDelete": true, "mayCreateChild": true}}));
                        });
                        sh.folders_changed(cx);
                        sh.status = done.into();
                    }
                    Err(e) => sh.status = format!("Could not create the folder: {e}").as_error(),
                }
                crate::ctxmenu::folders_changed(&c.username);
                sh.reload_folders_from(true);
                cx.request_redraw_all();
            });
        });
    }

    /// The folder and subtree menu share the list command's confirmed-ID writer.
    fn folder_mark_read(&mut self, cx: &mut Cx<'_, Msg>, id: &str, tree: bool) {
        self.mark_sidebar_read(cx, id, tree);
    }

    // ---------------- Move to ----------------

    /// The Move picker over the folders `id` may go to: not itself or its subfolders, not where
    /// it is (its parent's other children stay), and "Top level" unless it is there.
    fn open_folder_picker(&mut self, cx: &mut Cx<'_, Msg>, login: &str, id: &str) {
        let list = mail::mailboxes();
        let parent = list.iter().find(|m| m["id"] == id).and_then(|m| m["parentId"].as_str()).unwrap_or("").to_string();
        let mut rows: Vec<(String, String, i32, &'static str)> = Vec::new();
        if crate::folders::can_move_folder(&list, id, "") { rows.push((TOP.to_string(), "Top level".to_string(), 0, icons::FOLDER)); }
        rows.extend(mail::folder_rows().iter().filter(|f| !mail::is_virtual_folder(&f.id)
            && (f.id == parent || crate::folders::can_move_folder(&list, id, &f.id)))
            .map(|f| (f.id.clone(), f.name.clone(), f.depth, folder_icon(&f.icon))));
        let destination = |to| Pick::Folder(login.into(), FCmd::MoveTo(id.into(), to));
        let picker = super::reading::folder_picker(rows.into_iter().map(|(to, name, depth, icon)| {
            mdshared_ui::submenu::FolderRow::new(destination(to), name, depth as usize).with_icon(icon)
        }), Some(&destination(parent)));
        let title = format!("Move “{}” to", self.tree.label(&Key::Folder(id.into())));
        let anchor = Rect::new(self.fm.folder_menu_at.0, self.fm.folder_menu_at.1, 0.0, 0.0);
        self.open_folder_popup(cx, Item::new(Pick::Folder(login.into(), FCmd::Move(id.into())), title).icon(icons::MOVE_TO),
            picker, anchor, super::winmenu::PickerOwner::Other);
    }

    /// The picker's choice for a folder: it moves there (`TOP`: to the top level).
    pub(super) fn move_folder(&mut self, cx: &mut Cx<'_, Msg>, id: &str, to: &str, from_settings: bool) {
        let target = if to == TOP { "" } else { to };
        if !crate::folders::can_move_folder(&mail::mailboxes(), id, target) { self.status = "The folder cannot go there.".as_warning(); return; }
        let settings_move = if from_settings {
            let Some(page) = self.settings_page.as_mut() else { return; };
            let token = Arc::new(());
            page.folders_view.saving = Some(token.clone());
            Some(token)
        } else { None };
        let name = self.tree.label(&Key::Folder(id.to_string()));
        let parent = (!target.is_empty()).then(|| target.to_string());
        let undo = old_places(&mail::mailboxes(), &[(id.to_string(), json!({"parentId": parent}))]);
        mail::patch_mailboxes(|l| { if let Some(m) = l.iter_mut().find(|m| m["id"] == id) { m["parentId"] = json!(parent); } });
        self.folders_changed(cx);
        // the folder shows where it went: its new parent opens
        if let Some(p) = &parent { self.tree.outline.reveal(&Key::Folder(p.clone())); self.tree.outline.expand(&Key::Folder(p.clone())); }
        let where_ = if target.is_empty() { "the top level".to_string() } else { self.tree.label(&Key::Folder(target.to_string())) };
        let id2 = id.to_string();
        self.folder_write_undoable(move |c| {
            if !crate::folders::can_move_folder(&c.mailboxes()?, &id2, parent.as_deref().unwrap_or("")) {
                return Err("The folder cannot go there.".into());
            }
            c.move_mailbox(&id2, parent.as_deref())
        }, format!("{name} moved to {where_}"), undo, settings_move);
    }

    fn finish_settings_move(&mut self, token: &Arc<()>, ok: bool) {
        if let Some(page) = self.settings_page.as_mut().filter(|p| p.folders_view.saving.as_ref().is_some_and(|save| Arc::ptr_eq(save, token))) {
            page.folders_view.saving = None;
            if ok { page.close_folders_editor(); }
            if page.tab_id() == settings::page::FOLDERS { page.load(); }
        }
    }

    // ---------------- the confirm dialog ----------------

    fn ask_empty(&mut self, cx: &mut Cx<'_, Msg>, folder: String) {
        let Session::Live { client, .. } = &self.session else {
            if let Session::Demo { account } = self.session {
                let total = demo::total(account, &folder);
                let page = demo::page(account, &folder, 0, total, self.demo_now, false);
                let ids: Vec<_> = page.emails.iter().filter_map(|m| {
                    let id = m["id"].as_str().filter(|id| !self.demo_out.gone.contains(*id))?;
                    Some((id.into(), jmap::DeleteConfirmation::new(m, jmap::DeleteReason::Empty(folder.clone()))?))
                }).collect();
                self.ask_open(Ask::Empty { folder, ids: ids.into() });
            }
            return;
        };
        let c = client.clone();
        let trash_or_spam = matches!(mail::mailbox_role(&folder).as_str(), "trash" | "junk");
        self.fm.empty_request += 1;
        let request = self.fm.empty_request;
        self.status = "Checking messages to delete…".as_info();
        std::thread::spawn(move || {
            let snapshot = c.empty_mailbox_snapshot(&folder);
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) || sh.fm.empty_request != request { return; }
                // a folder of the user's own goes for good only with Delete set to "permanent"
                let snapshot = snapshot.map(|ids| if trash_or_spam { ids } else {
                    ids.into_iter().filter_map(|(id, c)| Some((id, jmap::DeleteConfirmation::from_mailboxes(c.mailboxes().to_vec(), jmap::DeleteReason::Setting)?))).collect()
                });
                match snapshot {
                    Ok(ids) if ids.is_empty() => sh.status = "The folder is already empty.".into(),
                    Ok(ids) => {
                        sh.status.clear();
                        sh.ask_open(Ask::Empty { folder, ids: ids.into() });
                    }
                    Err(error) => sh.status = format!("Could not check messages to delete: {error}").as_error(),
                }
                cx.request_redraw_all();
            });
        });
        cx.request_redraw_all();
    }

    /// "Empty folder…" of a folder of the user's own, with Delete moving to Trash: everything in
    /// it goes to Trash, noted so Restore puts it back here.
    fn empty_to_trash(&mut self, cx: &mut Cx<'_, Msg>, folder: String, ids: Vec<String>, name: String) {
        let origin = serde_json::Map::from_iter([(folder.clone(), json!(true))]);
        let noted: Vec<_> = ids.iter().map(|id| (id.clone(), origin.clone())).collect();
        crate::trash_origin::remember(&mail::trash_scope(), &noted, &|f| mail::mailbox_role(f));
        if self.demo {
            self.demo_out.gone.extend(ids.iter().cloned());
            mail::remove_local(&ids);
            self.mlist.rebuild(mail::list_rows());
            if self.open.as_deref() == Some(folder.as_str()) { self.close_reader(cx); }
            self.folders_changed(cx);
        }
        let n = ids.len();
        self.folder_write_status(move |c| {
            let trash = c.move_destination("trash")?;
            let mut moved = 0;
            let mut failed: Vec<String> = Vec::new();
            for group in crate::folders::batches(&ids, c.max_set()) {
                match c.move_to(group, &trash) {
                    Ok((ok, bad)) => { moved += ok; failed.extend(bad); }
                    Err(e) => { failed.push(e); break }
                }
            }
            if failed.is_empty() { return Ok(format!("{name} emptied")); }
            Ok(format!("Moved {moved} of {n} messages from {name} to Trash. {}", failed[0]))
        }, "Folder emptied".into());
        cx.request_redraw_all();
    }

    /// A folder's Rules submenu can be offered: the account has Sieve (or the demo).
    fn can_run_rules(&self) -> bool {
        self.demo || matches!(&self.session, Session::Live { client, .. } if client.has("urn:ietf:params:jmap:sieve"))
    }

    /// The Rules submenu of a folder opened: its rules come from the server's filter script, each
    /// a row that runs it over the folder (disabled when it can only act on new mail), then Manage
    /// rules (Bulwark 1.22.2 FolderRulesContent).
    pub(super) fn load_folder_rules(&mut self, request: mdshared_ui::submenu::ChildrenWanted<Pick>, generation: Arc<()>, login: String, folder: String) {
        if self.demo {
            let rules = Ok(vec![("demo-news".to_string(), "Newsletters".to_string(), true), ("demo-fwd".to_string(), "Forward invoices".to_string(), false)]);
            return self.folder_rules_loaded(&request, &generation, &login, &folder, rules);
        }
        let Session::Live { client, .. } = &self.session else { return };
        let c = client.clone();
        std::thread::spawn(move || {
            let rules = crate::server_settings::read_filter_script(&c)
                .and_then(|script| crate::filters_x::folder_rules(&crate::sieve::parse(&script.text)));
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                sh.folder_rules_loaded(&request, &generation, &login, &folder, rules);
                cx.request_redraw_all();
            });
        });
    }

    fn folder_rules_loaded(&mut self, request: &mdshared_ui::submenu::ChildrenWanted<Pick>, generation: &Arc<()>, login: &str, folder: &str, rules: Result<Vec<(String, String, bool)>, String>) {
        let Some(super::winmenu::WinMenu::Tree(cascade, state)) = self.menu.as_mut() else { return };
        if !Arc::ptr_eq(&state.generation, generation) { return; }
        let f = |c: FCmd| Pick::Folder(login.to_string(), c);
        match rules {
            Ok(rules) => {
                let mut kids: Vec<MarkedNode<Pick>> = rules.into_iter().map(|(id, name, runs)| {
                    let label = menu::escape_access(&name);
                    let mut it = Item::new(f(FCmd::RunRule(folder.to_string(), id, name)), label).icon(icons::PLAY).enabled(runs);
                    if !runs { it = it.hint("Only for new messages"); }
                    MarkedNode::new(it)
                }).collect();
                if kids.is_empty() { kids.push(MarkedNode::new(Item::new(f(FCmd::Rules(folder.to_string())), "No rules yet").enabled(false))); }
                kids.push(MarkedNode::new(Item::new(f(FCmd::ManageRules), "Manage rules").icon(icons::SLIDERS).sep()));
                cascade.set_children_for(&request.path, &request.id, kids);
            }
            Err(e) => {
                let words = if e.contains("by hand") { e } else { "Could not load the rules".to_string() };
                cascade.set_failed_for(&request.path, &request.id, words);
            }
        }
    }

    /// Run a saved rule over the mail already in `folder` (Bulwark runRuleOnFolder): the rule is
    /// read again from the server, the folder looked through, and the changes made in one go.
    fn run_rule_on_folder(&mut self, cx: &mut Cx<'_, Msg>, folder: String, rule: String, name: String) {
        let where_ = self.tree.label(&Key::Folder(folder.clone()));
        if self.demo {
            self.status = Status::success(format!("Demo: \u{201c}{name}\u{201d} would run on {where_}."));
            return cx.request_redraw_all();
        }
        let Session::Live { client, .. } = &self.session else { return };
        let c = client.clone();
        self.status = format!("Running \u{201c}{name}\u{201d} on {where_}\u{2026}").as_info();
        cx.request_redraw_all();
        std::thread::spawn(move || {
            let scan = (|| {
                let script = crate::server_settings::read_filter_script(&c)?;
                let parsed = crate::sieve::parse(&script.text);
                let r = parsed.metadata["rules"].as_array().into_iter().flatten().find(|r| r["id"] == rule.as_str()).cloned()
                    .ok_or("The rule is no longer there.")?;
                let trash = c.role_ids()?.get("trash").cloned();
                let (steps, state) = crate::filters_x::scan_folder(&c, &r, &folder)?;
                Ok::<_, String>((steps, state, trash))
            })();
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                match scan {
                    Ok((steps, state, trash)) => {
                        let trashed = trashed_by(&steps, trash.as_deref());
                        if trashed > 0 {
                            sh.status.clear();
                            sh.ask_open(Ask::RuleTrash { folder, name, steps, state, trashed });
                        } else {
                            sh.apply_rule_on_folder(cx, folder, name, steps, state);
                        }
                    }
                    Err(e) => sh.status = Status::error(format!("Could not apply the rule to existing messages: {e}")),
                }
                cx.request_redraw_all();
            });
        });
    }

    /// The scanned plan of a rule run over `folder` goes to the server; what it moves to Trash is
    /// noted so Restore puts it back in `folder`.
    fn apply_rule_on_folder(&mut self, cx: &mut Cx<'_, Msg>, folder: String, name: String, steps: crate::filters_x::Steps, state: String) {
        let Session::Live { client, .. } = &self.session else { return };
        let c = client.clone();
        if let Some(trash) = mail::role_id("trash") {
            let origin = serde_json::Map::from_iter([(folder.clone(), json!(true))]);
            let noted: Vec<_> = steps.iter().filter(|(kind, _, to)| kind == "move" && *to == trash)
                .flat_map(|(_, ids, _)| ids.iter().map(|id| (id.clone(), origin.clone()))).collect();
            crate::trash_origin::remember(&mail::trash_scope(), &noted, &|f| mail::mailbox_role(f));
        }
        self.status = format!("Running \u{201c}{name}\u{201d}\u{2026}").as_info();
        cx.request_redraw_all();
        std::thread::spawn(move || {
            let n = crate::filters_x::plan_count(&steps);
            let applied = crate::filters_x::apply_plan(&c, state, &steps);
            let result = crate::filters_x::folder_run_text(&applied).ok_or_else(|| crate::filters_x::applied_text(&applied, n));
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                sh.status = match result {
                    Ok(said) => Status::success(format!("{said} ({name})")),
                    Err(e) => Status::error(format!("Could not apply the rule to existing messages: {e}")),
                };
                sh.reload_folders_from(true);
                sh.sync_list();
                cx.request_redraw_all();
            });
        });
    }

    pub(super) fn ask_open(&mut self, a: Ask) {
        self.fm.empty_request += 1;
        self.fm.ask_focus = a.default_choice();
        // nothing fading out: the question enters afresh
        if !self.fm.ask_shown.leaving() { crate::ui::dialog::restart(crate::ui::kit::key("folder-ask")); }
        self.fm.save_focus = Default::default();
        self.fm.claude_reply = None;
        // a new question replaces the Settings one: its answer must not leave later
        self.fm.settings_leave = None;
        self.fm.merge_scroll = matches!(a, Ask::MergeContacts { .. }).then(|| MergeScroll {
            offset: 0.0, extent: None, bar: kit::scroll::Scroll::new("merge-confirm-bar"),
        });
        self.fm.ask = Some(a);
        self.fm.ask_login = mail::view_login();
        self.fm.ask_at = Some(std::time::Instant::now());
        self.fm.ask_hover = None;
        self.fm.ask_press.cancel();
        self.fm.ask_hits.clear();
    }

    /// The dialog's words: title, text, the button.
    pub(super) fn ask_words(&self, a: &Ask) -> (String, String, &'static str) {
        let folder = |id: &str| self.tree.label(&Key::Folder(id.to_string()));
        match a {
            Ask::MarkRead { scope, count } => (format!("Mark {} {noun} as read?", count,
                noun = if *count == 1 { "message" } else { "messages" }),
                scope.clone(), "Mark as read"),
            Ask::Empty { folder: id, ids } => {
                let n = ids.len();
                let noun = if n == 1 { "message" } else { "messages" };
                let name = folder(id);
                // any other folder: Bulwark mail_p2_folders.empty_folder_confirm_trash / _delete
                let all = if n == 1 { "the message".to_string() } else { format!("all {n} messages") };
                match empty_kind(&mail::mailbox_role(id)) {
                    EmptyKind::ToTrash => (format!("Empty {name}?"), format!("Move {all} in {name} to the Trash?"), "Move to Trash"),
                    EmptyKind::Forever => (format!("Empty {name}?"), format!("Delete {all} in {name} forever? You can't undo this."), "Delete forever"),
                    EmptyKind::TrashOrSpam => (format!("Empty {name}?"), format!("{n} {noun} will be deleted for good.\nThis cannot be undone."), "Delete for good"),
                }
            }
            Ask::Delete(id) => {
                let kids = crate::folders::has_children(&mail::mailboxes(), id);
                let text = if kids { "Its subfolders go too.\nMessages only in them move to Trash." } else { "Messages only in it move to Trash." };
                (format!("Delete the folder \u{201c}{}\u{201d}?", folder(id)), text.into(), "Delete")
            }
            Ask::TagDelete(id) => {
                let login = self.settings_page.as_ref().and_then(|p| p.login.clone()).unwrap_or_else(mail::view_login);
                let defs = crate::tags::defs_for(&login);
                let path = defs.iter().find(|tag| tag.id == *id)
                    .map_or_else(|| id.clone(), |tag| crate::tags::full_path(&defs, tag));
                (format!("Delete the tag “{path}”?"),
                    "It leaves your list of tags only.\nNo message is changed on the server.\nIf you create a tag with the same name later, messages that still carry it will show it again.".into(), "Delete")
            }
            Ask::RuleTrash { name, trashed, .. } => (
                format!("Move {trashed} {} to Trash?", if *trashed == 1 { "message" } else { "messages" }),
                format!("\u{201c}{name}\u{201d} moves {} to Trash. You can restore {} from there.", if *trashed == 1 { "it" } else { "them" }, if *trashed == 1 { "it" } else { "them" }),
                "Move to Trash"),
            Ask::MergeContacts { sets, .. } => {
                let title = if sets.len() == 1 { format!("Merge these {} contacts?", sets[0].selection.ids.len()) }
                    else { format!("Merge {} sets of duplicate contacts?", sets.len()) };
                let mut text = sets.iter().map(|set| set.summary.as_str()).collect::<Vec<_>>().join("\n\n");
                text.push_str("\n\nThis cannot be undone.");
                (title, text, "Merge")
            }
            Ask::Contact(id) => {
                let name = crate::contacts::card(id).map(|c| crate::contacts::display_name(&c)).unwrap_or_default();
                (format!("Delete contact “{name}”?"), "This removes the contact from its address book.".into(), "Delete")
            }
            Ask::Files(items) => {
                let permanent = items.iter().filter(|(_, permanent)| *permanent).count();
                let what = if items.len() == 1 {
                    let name = crate::files::node(&items[0].0).and_then(|n| n["name"].as_str().map(str::to_owned)).unwrap_or_default();
                    format!("“{name}”")
                } else { format!("{} items", items.len()) };
                if permanent == 0 {
                    (format!("Move {what} to Trash?"), "You can restore these items from Trash.".into(), "Move to Trash")
                } else if permanent == items.len() {
                    (format!("Delete {what} for good?"), "This cannot be undone.".into(), "Delete for good")
                } else {
                    (format!("Delete {what}?"), format!("{permanent} will be deleted for good. The rest will move to Trash."), "Delete")
                }
            }
            Ask::SavedSearchDelete { name, .. } => (format!("Delete the saved search \u{201c}{name}\u{201d}?"),
                "Only the saved search goes. No message is changed.".into(), "Delete saved search"),
            Ask::MaskedAddress(_) => ("Create a masked address?".into(),
                "Mail sent to the new address will be delivered to your account.".into(), "Create address"),
            Ask::CancelSend { .. } => ("Cancel this scheduled send?".into(), "The message will not be sent. It goes back to Drafts.".into(), "Cancel send"),
            Ask::Draft(_) | Ask::QuitDiscardDraft(_) => ("Discard this draft?".into(), "The message and its unsent changes will be discarded.".into(), "Discard"),
            Ask::QuitDraft(_) => (
                "A draft couldn’t be saved to Drafts".into(),
                "Keep your draft on this device to recover it the next time you open mdmail.".into(),
                "Keep on device and quit",
            ),
            Ask::EditableDraftCopy(_) => ("This draft has unsupported formatting".into(),
                "An editable copy keeps the recipients and attachments. The original draft stays in Drafts.".into(), "Create editable copy"),
            Ask::RetryForward { error, .. } => ("Could not load the original message".into(), error.clone(), "Retry"),
            Ask::QuitWithoutSaving => (
                "Quit without saving?".into(),
                "Unsaved draft changes may be lost.".into(),
                "Quit without saving",
            ),
            Ask::Recovered(ids) => (
                if ids.len() == 1 { "Discard the recovered draft?".into() } else { format!("Discard {} recovered drafts?", ids.len()) },
                "Unsaved changes will be lost for good.".into(), "Discard",
            ),
            Ask::LoseSettings { count, sign_out: true, .. } => (
                "Sign out before settings sync?".into(), crate::settings_sync::removal_warning(*count), "Sign out anyway",
            ),
            Ask::LoseSettings { count, .. } => (
                "Remove before settings sync?".into(), crate::settings_sync::removal_warning_for(*count, false), "Remove anyway",
            ),
            Ask::RemoveLogin { login, count, sign_out: shown } => {
                // the shown account is signed out of; another saved one is removed
                let name = self.accounts.iter().find(|a| a.login.key == login.key).map_or(login.user.as_str(), |a| a.email.as_str());
                let name = if name.is_empty() { login.user.as_str() } else { name };
                let mut body = String::from(if *shown { "mdmail forgets this account on this computer. Your mail stays on the server." }
                    else { "mdmail forgets this saved sign-in on this computer. Your mail stays on the server." });
                if *count > 0 { body = format!("{body}\n{}", crate::recovery::removal_warning(*count)); }
                if *shown { (format!("Sign out of {name}?"), body, "Sign out") } else { (format!("Remove {name}?"), body, "Remove") }
            }
            Ask::RemoveOldSignIns => ("Remove old saved sign-ins?".into(),
                "This removes the previous saved sign-ins from this device. Your current accounts and backed-up data are kept.".into(), "Remove"),
            Ask::SettingsDelete { title, body, verb, .. } => (title.clone(), body.clone(), verb),
            Ask::ClaudeExecutable(path) => ("Approve this Claude executable?".into(),
                format!("{path}\nThe test sends a short prompt. mdmail remembers approval for this program until it changes."), "Run executable"),
            Ask::SettingsConfirm { title, body, action, .. } => (title.clone(), body.clone(), action),
            Ask::SettingsDiscard { key, form, leave, .. } => {
                let (title, body, _) = crate::server_settings::discard_only_words(&self.settings_cache(), form);
                // a New app password or API key is never created on the way out
                let done = if form.ends_with(".create") { "created" } else { "saved" };
                let when = match leave {
                    None if key.is_empty() => format!(" It is never {done} when you change accounts."),
                    None => String::new(),
                    Some((SettingsLeave::Quit, _)) => format!(" It is never {done} when mdmail quits."),
                    Some((SettingsLeave::Update, _)) => format!(" It is never {done} when mdmail restarts to update."),
                    Some(_) => format!(" It is never {done} when you leave Settings."),
                };
                (title.into(), format!("{body}{when}"), "Discard")
            }
            Ask::VacationReplace { .. } => ("Replace your message with the template?".into(),
                "The subject and message you typed are not saved. The template takes their place.".into(), "Replace"),
            Ask::SettingsReset => ("Reset all settings?".into(),
                "This restores the defaults and turns Settings sync back on. Other devices can receive the defaults on their next sync.".into(), "Reset"),
            Ask::A11yReset => ("Reset accessibility settings?".into(),
                crate::a11y::RESET_TEXT.into(), "Reset"),
            Ask::DeviceSyncReupload => ("Upload sync settings again?".into(),
                "The synced file is missing from Files. This device’s settings become the new copy. Your other devices receive it on their next sync.".into(), "Upload again"),
            Ask::SettingsImport => ("Import settings?".into(),
                "Settings in the JSON file replace matching settings on this device. Settings the file does not name stay as they are.".into(), "Choose file…"),
            Ask::OpenLink(url) => {
                let body = if let Some(mail) = crate::mailto::parse(url) {
                    mail.to.first().map_or_else(|| "Open a new draft in the current account.".into(), |to| format!("Open a new draft addressed to {to}."))
                } else if let Some(file) = crate::protocol_links::calendar_file(url) {
                    format!("Review events in {} before importing.", file.file_name().unwrap_or_default().to_string_lossy())
                } else { "Review a calendar subscription in the current account.".into() };
                ("Open this link?".into(), body, "Open")
            }
            Ask::FolderRole { label, .. } => ("Change folder role?".into(), label.clone(), "Change role"),
            Ask::SendWithoutRecovery { .. } => (
                "Send without local recovery?".into(),
                "Could not write the recovery copy on this device.".into(),
                "Send anyway",
            ),
            Ask::RepeatUnconfirmedSend => (
                "Send another copy?".into(),
                "This message may already have gone out without a copy in Sent.".into(),
                "Send another copy",
            ),
            Ask::AfterFolderExport { ids, action, .. } => (
                if *action == "archive" { format!("Archive {} exported messages?", ids.len()) }
                else { format!("Move {} exported messages to Trash?", ids.len()) },
                "Only messages saved in this file will be moved.".into(),
                if *action == "archive" { "Archive" } else { "Move to Trash" },
            ),
            Ask::Mail { ids, action, permanent, conversations, archive_label, .. } => {
                let what = match conversations {
                    Some(1) => "this conversation".into(),
                    Some(n) => format!("{n} conversations"),
                    None if ids.len() == 1 => "this message".into(),
                    None => format!("{} messages", ids.len()),
                };
                if let Some(label) = archive_label {
                    if *label == "Restore" {
                        (format!("Restore {what}?"), "These messages will leave Trash and return to their original folder or Inbox.".into(), *label)
                    } else {
                        (format!("Move {what} to Inbox?"), "These messages will leave Archive and appear in Inbox.".into(), *label)
                    }
                } else if !permanent.is_empty() && permanent.len() != ids.len() {
                    (format!("Delete {what}?"),
                        format!("Messages deleted for good cannot be restored. {} will be deleted for good and {} moved to Trash.",
                            permanent.len(), ids.len() - permanent.len()), "Delete messages")
                } else if !permanent.is_empty() {
                    (format!("Delete {what} for good?"), "This cannot be undone.".into(), "Delete for good")
                } else if action == "archive" {
                    (format!("Archive {what}?"), "You can find archived messages in Archive.".into(), "Archive")
                } else {
                    (format!("Move {what} to Trash?"), "You can restore messages from Trash.".into(), "Delete")
                }
            }
            Ask::CopyConversation { ids, conversations, .. } => (
                format!("Copy {}?", conversation_count(*conversations)),
                format!("{} messages will be copied to the selected folder.", ids.len()), "Copy"),
            Ask::BlockSender { sender, .. } => (format!("Block {sender}?"),
                "Future messages from this sender will go to Junk.".into(), "Block sender"),
            Ask::ReplaceContact { .. } => ("Discard the contact you are editing?".into(),
                "Unsaved changes to that contact will be lost.".into(), "Discard"),
            // a nested text (a template body, the AI instructions): Done only puts it back in its
            // form, whose own Save stores it; the question says so and names its action Done
            Ask::SaveEditor(EditorKind::Settings) if let Some((label, parent)) = self.settings_nested_close() => (
                "Keep your changes?".into(),
                format!("Done puts your changes to {label} back in the form. {parent}."), "Done"),
            Ask::SaveEditor(EditorKind::Settings) => ("Save your changes to Settings?".into(),
                if matches!(self.fm.settings_leave, Some((SettingsLeave::Inline { editor: crate::ui::settings_page::InlineEditorTarget::CloseCalendar, .. }, _))) {
                    "Save or discard your changes before closing the calendar editor."
                } else if matches!(&self.fm.settings_leave, Some((SettingsLeave::Inline { editor, .. }, _)) if editor.closes()) {
                    "Save or discard your changes before closing this editor."
                } else if matches!(self.fm.settings_leave, Some((SettingsLeave::Inline { .. }, _))) {
                    "Save or discard your changes before opening another editor."
                } else { return ("Save your changes to Settings?".into(), self.settings_leave_words(), "Save") }.into(), "Save"),
            Ask::SaveEditor(editor) => (
                match editor { EditorKind::Contact => "Save changes to this contact?", _ => "Save changes to this event?" }.into(),
                (if self.editor_change_is_close() { "Your changes have not been saved." } else { "Save or discard your changes before changing accounts." }).into(), "Save"),
            Ask::DiscardCalendarScope => ("Discard the pending calendar change?".into(),
                "Cancel to return to the calendar question.".into(), "Discard"),
            Ask::Retention { label, role, days, .. } => { let (q, x) = crate::retention::question(role, *days, label); (q, x, "Turn on") }
        }
    }

    /// The open nested editor the closing question is about: its label and the Save that stores it.
    fn settings_nested_close(&self) -> Option<(String, &'static str)> {
        if !matches!(&self.fm.settings_leave, Some((SettingsLeave::Inline { editor: crate::ui::settings_page::InlineEditorTarget::CloseLines(_), .. }, _))) { return None; }
        self.settings_page.as_ref()?.nested_lines()
    }

    /// Leaving Settings (or quitting, restarting to update, changing accounts) with unsaved
    /// edits: what the question's Save or Discard covers, page by page.
    fn settings_leave_words(&self) -> String {
        let why = match &self.fm.settings_leave {
            Some((SettingsLeave::Update, _)) => "Save or discard what you typed before mdmail restarts to update.",
            Some((SettingsLeave::Quit, _)) => "Save or discard what you typed before mdmail quits.",
            Some(_) => "Save or discard what you typed before leaving Settings.",
            None => "Save or discard what you typed in Settings before changing accounts.",
        };
        let list = self.settings_page.as_ref().map(|p| p.unsaved_list()).unwrap_or_default();
        if list.is_empty() { return why.into(); }
        let items: Vec<String> = list.iter().map(|item| format!("\u{2022} {item}")).collect();
        format!("{why}\n{}", items.join("\n"))
    }

    /// The dialog's answer.
    pub(super) fn ask_answer(&mut self, cx: &mut Cx<'_, Msg>, yes: bool) {
        let Some(a) = self.fm.ask.take() else { return };
        if matches!(&a, Ask::MarkRead { .. }) { return self.answer_mark_read(cx, yes); }
        if let Ask::SaveEditor(editor) = a {
            use crate::ui::confirm::SaveChoice;
            return self.answer_editor_change(cx, editor, if yes { SaveChoice::Save } else { SaveChoice::Cancel });
        }
        if let Ask::QuitDraft(draft) = a {
            use crate::ui::confirm::SaveChoice;
            return self.answer_quit_draft(cx, draft, if yes { SaveChoice::Save } else { SaveChoice::Cancel });
        }
        if matches!(a, Ask::DiscardCalendarScope) {
            use crate::ui::confirm::SaveChoice;
            return self.answer_editor_change(cx, EditorKind::Calendar, if yes { SaveChoice::Discard } else { SaveChoice::Cancel });
        }
        // retention: yes is kept; no keeps nothing (nothing is deleted, the note offers it again)
        if matches!(a, Ask::Delete(_) | Ask::TagDelete(_) | Ask::Empty { .. } | Ask::FolderRole { .. } | Ask::AfterFolderExport { .. })
            && !same_folder_login(&self.fm.ask_login, &mail::view_login())
        {
            self.status = "The account changed. Open the folder menu again.".as_warning();
            return cx.request_redraw_all();
        }
        if let Ask::Retention { account, role, folder, days, revision, .. } = a {
            return self.retention_answer(cx, account, role, folder, days, revision, yes);
        }
        if matches!(a, Ask::RepeatUnconfirmedSend) { return self.answer_repeat_send(cx, yes); }
        // Keep editing is an answer too: the keyboard goes back to the form, a quit stays
        if let Ask::SettingsDiscard { key, form, leave, epoch } = a { return self.answer_settings_discard(cx, &key, form, leave, epoch, yes); }
        if matches!(a, Ask::ClaudeExecutable(_)) {
            if let Some(reply) = self.fm.claude_reply.take() { let _ = reply.send(yes); }
            return cx.request_redraw_all();
        }
        if !yes {
            if matches!(a, Ask::SendWithoutRecovery { .. }) { self.cancel_send_without_recovery(); }
            return cx.request_redraw_all();
        }
        match a {
            Ask::Empty { folder, ids } => {
                let name = self.tree.label(&Key::Folder(folder.clone()));
                if self.demo {
                    let rows = ids.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
                    self.demo_out.gone.extend(rows.iter().cloned());
                    mail::remove_local(&rows);
                    self.mlist.rebuild(mail::list_rows());
                    if self.open.as_deref() == Some(folder.as_str()) { self.close_reader(cx); }
                    mail::patch_mailboxes(|boxes| {
                        if let Some(m) = boxes.iter_mut().find(|m| m["id"] == folder) {
                            m["totalEmails"] = json!(0);
                            m["unreadEmails"] = json!(0);
                        }
                    });
                    self.folders_changed(cx);
                }
                if empty_kind(&mail::mailbox_role(&folder)) == EmptyKind::ToTrash {
                    return self.empty_to_trash(cx, folder, ids.iter().map(|(id, _)| id.clone()).collect(), name);
                }
                let done = format!("Deleted {} confirmed messages from {name}.", ids.len());
                self.folder_write_status(move |c| {
                    let failures = c.destroy_confirmed(&ids);
                    if failures.is_empty() { return Ok(done); }
                    Ok(format!("{} of {} messages were skipped. {}", failures.len(), ids.len(), failures[0].1))
                }, format!("{name} emptied"));
            }
            Ask::Delete(id) => {
                let name = self.tree.label(&Key::Folder(id.clone()));
                let list = mail::mailboxes();
                let gone: HashSet<String> = crate::folders::subtree(&list, &id).into_iter().collect();
                mail::patch_mailboxes(|l| l.retain(|m| m["id"].as_str().is_none_or(|i| !gone.contains(i))));
                // the list showed it: the Inbox instead
                if self.open.as_deref().is_some_and(|o| gone.contains(o)) {
                    if let Some(inbox) = mail::role_id("inbox") { self.open_folder(cx, &inbox); }
                }
                self.folders_changed(cx);
                self.folder_write(move |c| c.delete_folder_tree(&list, &id).map(|_| ()), format!("Folder {name} deleted"));
            }
            Ask::Retention { .. } | Ask::MarkRead { .. } => {}
            Ask::RuleTrash { folder, name, steps, state, .. } => self.apply_rule_on_folder(cx, folder, name, steps, state),
            Ask::TagDelete(id) => { self.delete_tag_definition(cx, &id); }
            Ask::SavedSearchDelete { login, id, .. } => {
                let done = if self.demo { Ok(true) } else { crate::saved_searches::remove(&login, &id) };
                self.sx.stale();
                match done {
                    Ok(true) => self.status = "Saved search deleted".into(),
                    Ok(false) => self.status = "That saved search is already gone.".as_info(),
                    Err(e) => self.status = e.as_error(),
                }
            }
            Ask::Contact(id) => self.contacts_delete(cx, id),
            Ask::MergeContacts { sets, skipped } => self.contacts_merge(cx, sets, skipped),
            Ask::Files(items) => self.files_delete(cx, items),
            Ask::Draft(gen) if gen == crate::autosave::gen() => self.compose_discard(cx),
            Ask::EditableDraftCopy(message) => self.compose_as_new(cx, &message, true),
            Ask::RetryForward { row, .. } => self.card_answer_id(cx, super::super::actions::Kind::Forward, &row),
            Ask::MaskedAddress(gen) if gen == crate::autosave::gen() && self.composer.is_some() => self.create_masked(cx),
            Ask::SendWithoutRecovery { gen, key, at } => self.send_without_recovery(cx, gen, key, at),
            Ask::QuitWithoutSaving => self.quit_without_saving(cx),
            Ask::QuitDiscardDraft(draft) => self.discard_quit_draft(cx, draft),
            Ask::Recovered(ids) => self.recovery_discard(cx, &ids),
            Ask::RemoveLogin { login, sign_out, .. } => self.remove_login_asked(cx, &login, sign_out),
            Ask::RemoveOldSignIns => self.remove_old_signins(cx),
            Ask::LoseSettings { login, .. } => self.finish_remove_login(cx, &login),
            Ask::SettingsDelete { key, epoch, state, .. } => self.settings_delete(cx, &key, epoch, state),
            Ask::SettingsReset => self.settings_reset(cx),
            Ask::SettingsConfirm { key, epoch, .. } => self.settings_confirmed(cx, &key, epoch),
            Ask::VacationReplace { account, epoch } => { self.vacation_replace_confirmed(&account, epoch); }
            Ask::A11yReset => self.a11y_reset(cx),
            Ask::SettingsImport => self.settings_import(cx),
            Ask::DeviceSyncReupload => crate::device_sync::reupload(),
            Ask::ClaudeExecutable(_) => {}
            Ask::OpenLink(url) => self.open_protocol(cx, &url),
            Ask::FolderRole { role, target, assignments, .. } => self.set_folder_role(cx, role, target, assignments),
            Ask::AfterFolderExport { folder, ids, action, summary } => self.after_folder_export(cx, folder, ids, action, summary),
            Ask::CopyConversation { ids, dest, generation, .. } => {
                if generation == mail::list_generation() { self.copy_messages(cx, ids, dest); }
                else { self.status = "The list changed. Check the selection and try again.".as_warning(); }
            }
            Ask::BlockSender { id, rule, .. } => self.save_reader_rule(cx, &id, rule),
            Ask::ReplaceContact { name, address } => self.open_sender_contact(cx, &name, &address),
            Ask::Mail { ids, action, generation, folder, permanent, targets, .. } => {
                let card = folder == mail::CONV;
                let scoped = match &targets { reading::MailTargets::Members(Some(scope)) => Some(scope), _ => None };
                let original_len = ids.len();
                let ids = (generation == mail::list_generation())
                    .then(|| reading::still_here(&ids, |id| if card { self.card_is_here(id) } else { mail::has_email(id) })).flatten();
                let ids = ids.filter(|ids| {
                    if scoped.is_some_and(|scope| ids.len() != original_len || !reading::all_original_sources_present(ids, scope)) { return false; }
                    let now = reading::permanent_confirmations(&mail::role_groups(&folder, ids), &action);
                    now.len() == permanent.len() && permanent.iter().all(|entry| now.contains(entry))
                });
                match ids {
                    Some(ids) if card => self.card_act_with_confirm(cx, ids, &action, true),
                    Some(ids) => { self.act_on_targets(cx, ids, &action, &folder, true, targets); }
                    None => self.status = "The list changed. Check the selection and try again.".as_warning(),
                }
            }
            Ask::CancelSend { row, submission } => self.cancel_send_confirmed(cx, row, submission),
            Ask::Draft(_) | Ask::MaskedAddress(_) | Ask::SaveEditor(_) | Ask::QuitDraft(_) | Ask::DiscardCalendarScope | Ask::RepeatUnconfirmedSend
            | Ask::SettingsDiscard { .. } => {}
        }
        cx.request_redraw_all();
    }

    fn draw_folder_ask(&mut self, cx: &Cx<'_, Msg>, p: &mut Painter) {
        if self.ask_in_popout() { return; }
        let (w, h) = cx.size();
        self.draw_folder_ask_in(p, Rect::new(0.0, 0.0, w, h), cx.high_contrast());
    }

    pub(super) fn draw_folder_ask_in(&mut self, p: &mut Painter, win: Rect, _hc: bool) {
        use crate::ui::confirm;
        self.fm.ask_hits.clear();
        let key = crate::ui::kit::key("folder-ask");
        let Some(a) = self.fm.ask.clone() else {
            let _ = self.fm.ask_shown.draw(p, &self.col.pal, win, self.m.text, key, None, Default::default());
            return;
        };
        let (title, text, yes) = self.ask_words(&a);
        // pressed only while the pointer is still over it
        let press = self.fm.ask_press.armed().copied().filter(|h| self.fm.ask_hover == Some(*h));
        if matches!(a, Ask::SaveEditor(_) | Ask::QuitDraft(_)) {
            let hover = match self.fm.ask_hover { Some(AskHit::SaveEditor(choice)) => Some(choice), _ => None };
            let pressed = match press { Some(AskHit::SaveEditor(choice)) => Some(choice), _ => None };
            let d = if matches!(a, Ask::QuitDraft(_)) {
                use crate::ui::dialog::{Dialog, Role};
                Dialog::new(&title, &text).width(480.0).button(Role::Cancel, "Back to draft")
                    .button(Role::Destructive, "Discard…").button(Role::Primary, yes)
            } else { confirm::save_dialog_with(&title, &text, yes) };
            let rects = self.fm.ask_shown.draw(p, &self.col.pal, win, self.m.text, key, Some(&d), confirm::save_look(hover, pressed, self.fm.save_focus));
            self.fm.ask_hits.extend(confirm::save_hits(&rects).into_iter().map(|(choice, rect)| (AskHit::SaveEditor(choice), rect)));
            return;
        }
        let mut d = confirm::dialog_with(&title, &text, a.cancel_label(), yes, a.tone());
        if let Some(scroll) = &mut self.fm.merge_scroll {
            d = d.width(540.0).scrolling_body(scroll.offset, scroll.bar.holding());
            let extent = d.body_extent(p, win, self.m.text);
            scroll.offset = extent.offset as f32;
            scroll.extent = Some(extent);
        }
        let look = confirm::look(self.fm.ask_hover.map(|h| h == AskHit::Yes), press.map(|h| h == AskHit::Yes), self.fm.ask_focus);
        let rects = self.fm.ask_shown.draw(p, &self.col.pal, win, self.m.text, key, Some(&d), look);
        if let [cancel, ok] = rects[..] { self.fm.ask_hits = vec![(AskHit::Yes, ok), (AskHit::No, cancel)]; }
    }

    /// A closed question is still fading out (the pages stay parked under it).
    pub(super) fn ask_leaving(&self) -> bool { self.fm.ask.is_none() && self.fm.ask_shown.leaving() }

    fn answer_save_choice(&mut self, cx: &mut Cx<'_, Msg>, ask: Ask, choice: crate::ui::confirm::SaveChoice) {
        self.fm.ask = None;
        match ask {
            Ask::SaveEditor(editor) => self.answer_editor_change(cx, editor, choice),
            Ask::QuitDraft(draft) => self.answer_quit_draft(cx, draft, choice),
            _ => {}
        }
    }

    pub(super) fn merge_confirm_timer(&mut self, cx: &mut Cx<'_, Msg>, name: &str) {
        let Some(scroll) = &mut self.fm.merge_scroll else { return };
        if self.fm.ask.is_none() { scroll.bar.block(cx); return; }
        let Some(extent) = scroll.extent else { return };
        let out = scroll.bar.timer(cx, extent, name, extent.area);
        if let Some(offset) = out.offset { scroll.by(offset as f32 - scroll.offset); }
    }

    // ---------------- events ----------------

    /// The sidebar menus' turn at an event, before the window's own handling: the confirm dialog
    /// (modal), the rename field (it has the keyboard), a mail drag. True: taken.
    pub(super) fn folder_ui_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if let Some(a) = self.fm.ask.clone() {
            let hit = |s: &Self, x: f32, y: f32| s.fm.ask_hits.iter().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h);
            if matches!(a, Ask::RetryForward { .. }) && self.fm.ask_hits.is_empty()
                && matches!(event, Event::Key(k) if matches!(k.name, Some(KeyName::Enter | KeyName::Space))) {
                return true;
            }
            // a question that turns on deleting for good takes nothing for a moment after it shows
            if settling(&a, self.fm.ask_at.map(|t| t.elapsed())) && matches!(event, Event::Press { .. } | Event::Key(_) | Event::Release { .. } | Event::Text(_)) {
                return true;
            }
            if let Some(scroll) = &mut self.fm.merge_scroll {
                if let Some(extent) = scroll.extent {
                    let out = scroll.bar.event(cx, extent, event, extent.area);
                    if let Some(offset) = out.offset { scroll.by(offset as f32 - scroll.offset); }
                    if out.taken { return true; }
                    let by = match event {
                        Event::Wheel { dy, .. } => Some(-*dy),
                        Event::Key(k) => match k.name {
                            Some(KeyName::PageDown) => Some(extent.view as f32 * 0.85),
                            Some(KeyName::PageUp) => Some(-extent.view as f32 * 0.85),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(by) = by {
                        scroll.by(by);
                        cx.request_redraw_all();
                        return true;
                    }
                }
            }
            match event {
                Event::PointerMove { x, y } => {
                    let h = hit(self, *x, *y);
                    if h != self.fm.ask_hover { self.fm.ask_hover = h; cx.request_redraw_all(); }
                }
                // Escape while a button is held only lets go of it
                Event::Key(_) if self.fm.ask_press.escape(event) => {}
                // a button answers on release over the one it was pressed on
                Event::Press { .. } | Event::Release { .. } | Event::PressLost { .. } | Event::Focus(false) => {
                    let hits = self.fm.ask_hits.clone();
                    let at = |x: f32, y: f32| hits.iter().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h);
                    let pressed = self.fm.ask_press.event(event, at);
                    let lost = matches!(event, Event::PressLost { .. } | Event::Focus(false)) && pressed.is_none();
                    match pressed {
                        Some(Pressed::Fire(AskHit::Yes)) => self.ask_answer(cx, true),
                        Some(Pressed::Fire(AskHit::No)) => self.ask_answer(cx, false),
                        Some(Pressed::Fire(AskHit::SaveEditor(choice))) => self.answer_save_choice(cx, a, choice),
                        _ => {}
                    }
                    if lost { return false; }
                }
                Event::Key(k) if matches!(a, Ask::SaveEditor(_) | Ask::QuitDraft(_)) => {
                    use crate::ui::confirm::SaveChoice;
                    use crate::ui::dialog::Key as DKey;
                    let order = [SaveChoice::Cancel, SaveChoice::Discard, SaveChoice::Save];
                    let at = order.iter().position(|c| *c == self.fm.save_focus).unwrap_or(0);
                    let d = crate::ui::confirm::save_dialog("", "");
                    let choice = match k.name.as_ref().and_then(|name| d.on_key(at, name, k.mods.shift, k.repeat)) {
                        Some(DKey::Move(i)) => { self.fm.save_focus = order[i]; None }
                        Some(DKey::Answer(i)) => Some(order[i]),
                        None => None,
                    };
                    if let Some(choice) = choice { self.answer_save_choice(cx, a, choice); }
                }
                Event::Key(k) => match k.name.as_ref().and_then(|name| self.fm.ask_focus.on_key(name, k.repeat)) {
                    Some(crate::ui::confirm::Key::Move(choice)) => self.fm.ask_focus = choice,
                    Some(crate::ui::confirm::Key::Answer(choice)) => self.ask_answer(cx, choice == crate::ui::confirm::Choice::Action),
                    _ => {}
                },
                Event::Text(_) | Event::Wheel { .. } => {}
                _ => return false,
            }
            cx.request_redraw_all();
            return true;
        }
        if self.fm.rename.is_some() {
            let Some(place) = self.rename_place(cx) else {
                // its row went (the folder was deleted meanwhile): nothing to name
                self.end_rename(cx);
                return false;
            };
            let Some((_, field)) = self.fm.rename.as_mut() else { return false };
            let out = field.event(cx, &mut self.fm.gfx, place, event);
            if let Event::PointerMove { x, y } = event {
                if let Some(c) = field.cursor_at(place, (*x, *y)) { cx.set_cursor(c); }
            }
            match out {
                Outcome::Commit => self.commit_rename(cx),
                Outcome::Cancel => self.end_rename(cx),
                _ => {}
            }
            // a press outside ended it and still does what it does there
            let went_on = self.fm.rename.is_none() && matches!(event, Event::Press { .. });
            if out.taken() && !went_on { cx.request_redraw_all(); return true; }
        }
        self.folder_drag_event(cx, event) || self.drag_event(cx, event)
    }

    /// The sidebar drag and rename timers.
    pub(super) fn folder_ui_timer(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> bool {
        if matches!(name, MAIL_DRAG_EXPAND | MAIL_DRAG_SCROLL) {
            self.mail_drag_tick(cx, name);
            return true;
        }
        let Some(place) = self.rename_place(cx) else { return false };
        let Some((_, field)) = self.fm.rename.as_mut() else { return false };
        let out = field.timer_fired(cx, &mut self.fm.gfx, place, name);
        if out.redraw() { cx.request_redraw_all(); }
        out.taken()
    }

    /// F2 on the tree's selected folder or tag: rename it. True: taken.
    pub(super) fn tree_f2(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        match self.tree.outline.selected().cloned() {
            Some(Key::Folder(id)) if !crate::shared_mail::is_shared(&id) && mail::mailbox_role(&id).is_empty() && !mail::is_virtual_folder(&id) => { self.folder_cmd(cx, &mail::view_login(), FCmd::Rename(id)); true }
            Some(Key::Tag(id)) => { self.folder_cmd(cx, &mail::view_login(), FCmd::TagRename(id)); true }
            _ => false,
        }
    }

    // ---------------- dragging mail ----------------

    pub(super) fn arm_folder_drag(&mut self, cx: &mut Cx<'_, Msg>, row: usize, key: &Key, x: f32, y: f32) -> bool {
        let Key::Folder(id) = key else { return false };
        if self.fm.rename.is_some() || cx.mods().ctrl || cx.mods().shift || id == PENDING
            || crate::shared_mail::is_shared(id) || mail::is_virtual_folder(id) || !mail::mailbox_role(id).is_empty() { return false; }
        let area = self.side_parts(self.frame(cx).side).tree;
        let Some(rect) = self.tree.outline.rect(area, self.m.row_pitch, self.tree_scroll, row) else { return false };
        self.fm.reorder.press(x, y, id.clone(), rect);
        self.focus.focus(Fid::Tree);
        true
    }

    pub(super) fn cancel_folder_drag(&mut self) { self.fm.reorder.cancel(); }

    fn folder_drop_at(&self, cx: &Cx<'_, Msg>, id: &str, x: f32, y: f32) -> Option<FolderDrop> {
        if self.view != RailItem::Mail || self.folded() { return None; }
        let area = self.side_parts(self.frame(cx).side).tree;
        let i = self.tree.outline.row_at(area, self.m.row_pitch, self.tree_scroll, x, y)?;
        let Key::Folder(target) = &self.tree.outline.visible().get(i)?.id else { return None };
        if target == id || target == PENDING || crate::shared_mail::is_shared(target) || mail::is_virtual_folder(target) { return None; }
        let r = self.tree.outline.rect(area, self.m.row_pitch, self.tree_scroll, i)?;
        let fraction = (y - r.y) / r.h;
        let zone = if fraction < 0.25 { "before" } else if fraction > 0.75 { "after" } else { "inside" };
        let boxes = mail::mailboxes();
        let pins = pinned_ids(&boxes);
        let target = FolderDrop { id: target.clone(), zone };
        plan_reorder(&boxes, &pins, id, &target).ok().filter(|p| !p.is_empty()).map(|_| target)
    }

    fn folder_drag_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if !self.fm.reorder.is_pressed() { return false; }
        match *event {
            Event::PointerMove { x, y } => {
                if self.fm.reorder.move_to(x, y) == Step::Nothing { return false; }
                let target = self.fm.reorder.source().and_then(|id| self.folder_drop_at(cx, id, x, y));
                self.fm.reorder.set_target(target);
                self.hover = None;
                cx.request_redraw_all();
            }
            Event::Release { x, y, button: Button::Left } => {
                if self.fm.reorder.is_dragging() {
                    let target = self.fm.reorder.source().and_then(|id| self.folder_drop_at(cx, id, x, y));
                    self.fm.reorder.set_target(target);
                }
                match self.fm.reorder.release() {
                    Release::Click(id) if matches!(self.target(cx, x, y), Some(Target::TreeRow(i))
                        if self.tree.outline.visible().get(i).is_some_and(|r| r.id == Key::Folder(id.clone()))) => {
                            self.activate_tree_item(cx, Key::Folder(id));
                            self.finish_tree_press(cx);
                        }
                    Release::Drop { source, target } => self.reorder_folder(cx, source, target),
                    _ => {}
                }
                cx.request_redraw_all();
            }
            Event::Key(ref k) if k.name == Some(KeyName::Escape) => {
                self.cancel_folder_drag();
                cx.request_redraw_all();
            }
            Event::PressLost { .. } => { self.cancel_folder_drag(); cx.request_redraw_all(); return false; }
            _ => return false,
        }
        true
    }

    fn reorder_folder(&mut self, cx: &mut Cx<'_, Msg>, source: String, target: FolderDrop) {
        let boxes = mail::mailboxes();
        let pins = pinned_ids(&boxes);
        // what each folder the drop changes has now: the toast's Undo writes it back
        let undo = plan_reorder(&boxes, &pins, &source, &target).map(|patches| old_places(&boxes, &patches)).unwrap_or_default();
        if self.demo {
            let Ok(patches) = plan_reorder(&boxes, &pins, &source, &target) else { return };
            mail::patch_mailboxes(|boxes| for (id, patch) in patches {
                if let Some(m) = boxes.iter_mut().find(|m| m["id"] == id) {
                    if let Some(parent) = patch.get("parentId") { m["parentId"] = parent.clone(); }
                    if let Some(order) = patch.get("sortOrder") { m["sortOrder"] = order.clone(); }
                }
            });
            self.folders_changed(cx);
            if target.zone == "inside" { self.tree.outline.expand(&Key::Folder(target.id.clone())); }
        }
        self.folder_write_undoable(move |c| {
            let patches = plan_reorder(&c.mailboxes()?, &pins, &source, &target)?;
            let expected = patches.len();
            let (n, bad) = c.update("Mailbox/set", &c.account, patches)?;
            if n == expected { Ok(()) } else if bad.is_empty() { Err("The server did not reorder every folder.".into()) }
            else { Err(bad.join("; ")) }
        }, "Folder order updated".into(), undo, None);
    }

    /// Puts the folders back where they were (the Undo of a drag or a move): each one's `parentId`
    /// and `sortOrder` as they were before it.
    pub(super) fn folder_undo_order(&mut self, cx: &mut Cx<'_, Msg>, patches: Vec<(String, Value)>) {
        if self.demo {
            mail::patch_mailboxes(|boxes| for (id, patch) in &patches {
                if let Some(m) = boxes.iter_mut().find(|m| m["id"] == *id) {
                    if let Some(parent) = patch.get("parentId") { m["parentId"] = parent.clone(); }
                    if let Some(order) = patch.get("sortOrder") { m["sortOrder"] = order.clone(); }
                }
            });
            self.folders_changed(cx);
        }
        self.folder_write(move |c| {
            let expected = patches.len();
            let (n, bad) = c.update("Mailbox/set", &c.account, patches)?;
            if n == expected { Ok(()) } else if bad.is_empty() { Err("The server did not put every folder back.".into()) }
            else { Err(bad.join("; ")) }
        }, "Folder move undone".into());
    }

    pub(super) fn draw_folder_drop(&self, p: &mut Painter, key: &Key, row: Rect, depth: usize) {
        let Some(target) = self.fm.reorder.target().filter(|target| matches!(key, Key::Folder(id) if *id == target.id)) else { return };
        if target.zone == "inside" { return; }
        let x = row.x + 40.0 + (depth.max(1) - 1) as f32 * self.m.indent;
        let y = if target.zone == "before" { row.y } else { row.bottom() - 2.0 };
        p.rbox(Rect::new(x, y, (row.right() - x - 8.0).max(2.0), 2.0), tk::RADIUS_HAIR, self.col.pal.accent);
    }

    /// A plain press on a list row can become a drag or a click on release.
    pub(super) fn drag_press(&mut self, x: f32, y: f32, r: usize, mods: Mods, row: Rect) -> bool {
        self.fm.deferred = None;
        if mods.ctrl || mods.shift || self.composer.is_some() { return false; }
        let avatar = self.mlist.tick_armed(r);
        let many = self.mlist.selected_count() > 1 && self.mlist.sel.contains(r) && !avatar;
        let Some(id) = self.mlist.rows.get(r).map(|m| m.id.clone()) else { return false };
        let ids = if many { self.targets(true) } else { vec![id.clone()] };
        if ids.is_empty() { return false; }
        self.fm.drag_frozen = mail::freeze(&ids);
        self.fm.drag.press(x, y, ids, row);
        self.fm.deferred = Some(DeferredListPress { id, many, avatar });
        true
    }

    fn mail_drag_area(&self, cx: &Cx<'_, Msg>) -> Option<Rect> {
        if !self.has_folders() || self.view != RailItem::Mail || self.composer.is_some() { return None; }
        let side = self.frame(cx).side;
        Some(if self.folded() { layout::strip_parts(side, &self.m).items } else { self.side_parts(side).tree })
    }

    fn mail_drag_key(&self, cx: &Cx<'_, Msg>, x: f32, y: f32) -> Option<Key> {
        let area = self.mail_drag_area(cx)?;
        if self.folded() {
            self.tree.strip().get(self.strip_at(area, x, y)?).cloned()
        } else {
            let i = self.tree.outline.row_at(area, self.m.row_pitch, self.tree_scroll, x, y)?;
            self.tree.outline.visible().get(i).map(|r| r.id.clone())
        }
    }

    pub(super) fn drop_target_for(&self, key: &Key) -> Option<MailDrop> {
        let open = self.open.clone().unwrap_or_default();
        match key {
            Key::Folder(f) | Key::Favourite(f) => mdnd::mail_drop_target(Some(f), None, &open, |f| f == PENDING || crate::shared_mail::is_shared(f) || mail::is_virtual_folder(f)),
            Key::Tag(t) => mdnd::mail_drop_target(None, Some(t), &open, |_| false),
            Key::Account | Key::Section(_) | Key::TagGroup(_) => None,
        }
    }

    fn clear_mail_drag_timers(&mut self, cx: &mut Cx<'_, Msg>) {
        self.fm.expand_at = None;
        self.fm.drag_scroll_armed = false;
        cx.cancel_timer(MAIL_DRAG_EXPAND);
        cx.cancel_timer(MAIL_DRAG_SCROLL);
    }

    fn update_mail_drag_target(&mut self, cx: &mut Cx<'_, Msg>, x: f32, y: f32) {
        let key = self.mail_drag_key(cx, x, y);
        self.fm.drag.set_target(key.as_ref().and_then(|k| self.drop_target_for(k)));
        let parent = key.filter(|k| !self.folded() && matches!(k, Key::Folder(_) | Key::Tag(_) | Key::Section(_) | Key::TagGroup(_))
            && self.tree.outline.has_children(k) && !self.tree.outline.is_expanded(k));
        if self.fm.expand_at.as_ref().map(|(k, _)| k) != parent.as_ref() {
            cx.cancel_timer(MAIL_DRAG_EXPAND);
            self.fm.expand_at = parent.map(|k| (k, cx.now() + MAIL_DRAG_DWELL));
            if let Some((_, due)) = self.fm.expand_at { cx.timer_at(MAIL_DRAG_EXPAND, due); }
        }
        if self.mail_drag_scroll_step(cx, x, y) != 0.0 {
            if !self.fm.drag_scroll_armed {
                self.fm.drag_scroll_armed = true;
                cx.timer_at(MAIL_DRAG_SCROLL, cx.now() + MAIL_DRAG_TICK);
            }
        } else {
            self.fm.drag_scroll_armed = false;
            cx.cancel_timer(MAIL_DRAG_SCROLL);
        }
    }

    fn mail_drag_scroll_step(&self, cx: &Cx<'_, Msg>, x: f32, y: f32) -> f32 {
        let Some(area) = self.mail_drag_area(cx).filter(|r| r.contains(x, y)) else { return 0.0 };
        let (max, offset) = if self.folded() {
            let max = self.strip_scroll_limit(area);
            (max, self.strip_scroll.min(max))
        } else {
            ((self.tree.outline.visible().len() as f32 * self.m.row_pitch - area.h).max(0.0), self.tree_scroll)
        };
        let edge = 28.0_f32.min(area.h / 2.0);
        if y < area.y + edge && offset > 0.0 {
            4.0 + (area.y + edge - y) * 0.4
        } else if y > area.bottom() - edge && offset < max {
            -4.0 - (y - (area.bottom() - edge)) * 0.4
        } else { 0.0 }
    }

    fn scroll_mail_drag_area(&mut self, area: Rect, dy: f32) {
        if self.folded() { self.scroll_strip(dy, area); }
        else { self.scroll_tree(dy, area.h); }
    }

    fn mail_drag_tick(&mut self, cx: &mut Cx<'_, Msg>, name: &str) {
        let Some((x, y)) = self.fm.drag.pointer().filter(|_| self.fm.drag.is_dragging()) else { return };
        if name == MAIL_DRAG_EXPAND {
            let Some((parent, due)) = self.fm.expand_at.take() else { return };
            if cx.now() < due {
                cx.timer_at(MAIL_DRAG_EXPAND, due);
                self.fm.expand_at = Some((parent, due));
                return;
            }
            if !self.folded() && self.mail_drag_key(cx, x, y).as_ref() == Some(&parent) {
                self.tree.outline.expand(&parent);
            }
        } else {
            if !std::mem::take(&mut self.fm.drag_scroll_armed) { return; }
            if let Some(area) = self.mail_drag_area(cx) {
                self.scroll_mail_drag_area(area, self.mail_drag_scroll_step(cx, x, y));
            }
        }
        self.update_mail_drag_target(cx, x, y);
        cx.request_redraw_all();
    }

    /// A drag's events: moves while held, the release, Escape and a lost press. True: taken.
    fn drag_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if !self.fm.drag.is_pressed() { return false; }
        match event {
            Event::PointerMove { x, y } => {
                let step = self.fm.drag.move_to(*x, *y);
                if step == Step::Nothing { return false; }
                if step == Step::Started {
                    self.pressed = None;
                    self.rx.pressed_row = None;
                    self.mlist.forget_tick();
                    self.tip_hide();
                    self.rx.last = format!("drag {}", self.fm.drag.source().map(|s| s.len()).unwrap_or(0));
                }
                self.update_mail_drag_target(cx, *x, *y);
                // the rows under the pointer do not light up as hovered while mail is carried
                let old = self.hover.take();
                self.redraw_targets(cx, old, None);
                cx.set_cursor(Cursor::Default);
                cx.request_redraw_all();
                true
            }
            Event::Wheel { dy, .. } if self.fm.drag.is_dragging() => {
                let Some((x, y)) = self.fm.drag.pointer() else { return true };
                if let Some(area) = self.mail_drag_area(cx).filter(|r| r.contains(x, y)) {
                    self.scroll_mail_drag_area(area, *dy);
                    self.update_mail_drag_target(cx, x, y);
                    cx.request_redraw_all();
                }
                true
            }
            Event::PointerLeave if self.fm.drag.is_dragging() => {
                self.clear_mail_drag_timers(cx);
                self.fm.drag.set_target(None);
                cx.request_redraw_all();
                true
            }
            Event::Release { x, y, button: Button::Left } => {
                self.clear_mail_drag_timers(cx);
                if self.fm.drag.is_dragging() {
                    let target = self.mail_drag_key(cx, *x, *y).as_ref().and_then(|k| self.drop_target_for(k));
                    self.fm.drag.set_target(target);
                }
                let deferred = self.fm.deferred.take();
                match self.fm.drag.release() {
                    Release::Click(_) => {
                        if let (Some(press), Some(Target::ListRow(r) | Target::RowControl(r, _))) =
                            (deferred, self.target(cx, *x, *y))
                        {
                            if self.mlist.rows.get(r).is_some_and(|row| row.id == press.id)
                                && self.mlist.tick_armed(r) == press.avatar
                            {
                                self.mlist.click(r, Mods::default());
                                if self.finish_list_tick(cx, *x, *y) { return true; }
                                if !press.many && self.responsive.single && !self.pane_off && !self.mlist.checking() && self.mlist.single().is_some() {
                                    self.open_full(cx);
                                } else {
                                    self.activate_list_selection(cx);
                                }
                            }
                        }
                    }
                    Release::Drop { source, target } => self.drop_mail(cx, source, target),
                    Release::Cancel(_) | Release::Nothing => {}
                }
                self.mlist.forget_tick();
                cx.request_redraw_all();
                true
            }
            Event::Key(k) if k.name == Some(KeyName::Escape) => {
                self.clear_mail_drag_timers(cx);
                self.fm.drag.cancel();
                self.fm.deferred = None;
                self.mlist.forget_tick();
                self.rx.last = "drag cancelled".into();
                cx.request_redraw_all();
                true
            }
            Event::PressLost { .. } | Event::Focus(false) => {
                self.clear_mail_drag_timers(cx);
                self.fm.drag.cancel();
                self.fm.deferred = None;
                self.mlist.forget_tick();
                cx.request_redraw_all();
                false
            }
            _ => false,
        }
    }

    /// Mail dropped on a sidebar row: moved or tagged as the menus do (the undo toast follows).
    fn drop_mail(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, target: MailDrop) {
        // a group the dragged rows stood for grew, shrank or formed during the drag: not dropped
        if !mail::frozen_holds(&std::mem::take(&mut self.fm.drag_frozen)) {
            self.status = mail::GROUP_CHANGED.as_warning();
            self.rx.last = "drop refused: the group changed".into();
            return;
        }
        // the sidebar holds the folders of the account on screen: another account's messages (a
        // unified row of another login or a shared account) are not moved there (Copy to account
        // copies them); a tag is a keyword and goes to each message's own account
        if matches!(target, MailDrop::Folder(_)) && ids.iter().any(|i| mail::foreign(i)) {
            self.status = super::reader_actions::OTHER_ACCOUNT_FOLDER.as_warning();
            self.rx.last = "drop refused: another account".into();
            return;
        }
        let msgs: Vec<Value> = ids.iter().filter_map(|i| mail::email(i)).collect();
        match mdnd::mail_drop_action(&target, &msgs) {
            Some((action, ids)) => { self.act(cx, ids, &action, true); }
            None => {
                if let MailDrop::Folder(f) = &target { self.status = format!("Already in {}", self.tree.label(&Key::Folder(f.clone()))).as_info(); }
            }
        }
    }

    /// Whether tree row `key` is the drop target now, and how lit (its fade).
    pub(super) fn drop_lit(&self, key: &Key) -> bool {
        if self.fm.reorder.target().is_some_and(|t| t.zone == "inside" && matches!(key, Key::Folder(id) if *id == t.id)) { return true; }
        match (self.fm.drag.target(), key) {
            // another account's messages are not dropped into this account's folders: none lights
            (Some(MailDrop::Folder(f)), Key::Folder(k) | Key::Favourite(k)) => f == k && !self.fm.drag.source().is_some_and(|ids| ids.iter().any(|i| mail::foreign(i))),
            (Some(MailDrop::Tag(t)), Key::Tag(k)) => t == k,
            _ => false,
        }
    }

    /// The icon-only sidebar needs a visible name for its current destination.
    fn folded_mail_drop_label(&self, ids: &[String]) -> Option<String> {
        if !self.folded() { return None; }
        match self.fm.drag.target()? {
            MailDrop::Folder(id) if !ids.iter().any(|source| mail::foreign(source)) => {
                Some(format!("Move to {}", self.tree.label(&Key::Folder(id.clone()))))
            }
            target @ MailDrop::Tag(id) => {
                let messages: Vec<_> = ids.iter().filter_map(|source| mail::email(source)).collect();
                let (action, _) = mdnd::mail_drop_action(target, &messages)?;
                let name = self.tree.label(&Key::Tag(id.clone()));
                Some(if action.starts_with("untag:") { format!("Remove tag {name}") } else { format!("Tag as {name}") })
            }
            _ => None,
        }
    }

    /// The card follows the pointer, leaving the sidebar clear while the pointer is over it.
    fn draw_drag_ghost(&self, cx: &Cx<'_, Msg>, p: &mut Painter, window: Rect) {
        if self.fm.reorder.is_dragging() {
            if let (Some((x, y)), Some(source)) = (self.fm.reorder.pointer(), self.fm.reorder.source()) {
                let label = self.tree.label(&Key::Folder(source.clone()));
                let w = p.measure(Face::Ui, self.m.text, &label).clamp(60.0, 220.0);
                let r = Rect::new(x + 14.0, y + 10.0, w + 46.0, 32.0);
                let pal = self.col.pal;
                crate::ui::elevation::mid(p, r, 8.0, pal.dark);
                p.frame(r, tk::RADIUS_POPUP, pal.popup, pal.popup_line);
                p.icon(icons::FOLDER, self.m.icon, r.x + 16.0, r.cy(), pal.muted);
                p.text(Face::Ui, self.m.text, r.x + 32.0, r.cy(), &label, pal.text, w);
            }
            return;
        }
        if !self.fm.drag.is_dragging() { return; }
        let Some(ids) = self.fm.drag.source() else { return };
        let n = ids.len();
        let pal = self.col.pal;
        let m = self.m;
        let text = if n == 1 {
            mail::email(&ids[0]).and_then(|e| e["subject"].as_str().map(String::from)).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "1 message".into())
        } else { format!("{n} messages") };
        let label = self.folded_mail_drop_label(ids);
        let height = if label.is_some() { 50.0 } else { 32.0 };
        let mut bounds = window.inset(12.0);
        let Some((x, y)) = self.fm.drag.pointer() else { return };
        let over_sidebar = self.mail_drag_area(cx).is_some_and(|area| area.contains(x, y));
        let beside = self.frame(cx).side.right() + 12.0;
        let room_beside = bounds.right() - beside;
        if over_sidebar && room_beside >= 140.0 {
            bounds = Rect::new(beside, bounds.y, room_beside, bounds.h);
        }
        let source_w = p.measure(Face::Ui, m.text, &text);
        let label_w = label.as_ref().map_or(0.0, |label| p.measure(Face::Semibold, m.text, label));
        let tw = source_w.max(label_w).min(240.0).min((bounds.w - 54.0).max(0.0));
        let Some(img) = self.fm.drag.card_image(54.0 + tw, height, bounds) else { return };
        let mut card = img.rect;
        if over_sidebar && room_beside < 140.0 {
            card.y = (y - self.m.row_pitch - card.h).max(bounds.y);
        }
        let image = dnd::Image { rect: card.inset(-24.0), opacity: img.opacity };
        let under = dnd::begin_image(p, &image);
        crate::ui::elevation::mid(p, card, 8.0, pal.dark);
        p.frame(card, tk::RADIUS_POPUP, pal.popup, pal.popup_line);
        p.icon(icons::MAIL, m.icon, card.x + 16.0, card.cy(), pal.muted);
        if let Some(label) = label {
            p.text(Face::Semibold, m.text, card.x + 32.0, card.y + 16.0, &label, pal.text, tw);
            p.text(Face::Ui, m.text, card.x + 32.0, card.y + 34.0, &text, pal.muted, tw);
        } else {
            p.text(Face::Ui, m.text, card.x + 32.0, card.cy(), &text, pal.text, tw);
        }
        if n > 1 {
            let label = n.to_string();
            let bw = (p.measure(Face::Semibold, m.text_small, &label) + 10.0).max(18.0);
            let badge = Rect::new(card.right() - bw / 2.0 - 2.0, card.y - 9.0 + 2.0, bw, 18.0);
            p.rbox(badge, tk::RADIUS_TILE, pal.accent);
            p.text_center(Face::Semibold, m.text_small, badge, &label, pal.on_accent);
        }
        dnd::end_image(p, &under, &image);
    }

    // ---------------- drawing ----------------

    /// Over the tree: the rename field (and its reason and menu).
    pub(super) fn draw_folder_rename(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter) {
        let Some(place) = self.rename_place(cx) else { return };
        let pal = self.col.pal;
        let (w, h) = cx.size();
        let Some((_, field)) = self.fm.rename.as_mut() else { return };
        let sel = field.field().has_selection() && field.field().preedit().is_none();
        let on = !sel && crate::ui::caret::on(true, crate::ui::caret::clip(place.frame(), place.view()));
        let caret = rename::draw(p, &pal, place, field, on);
        rename::draw_reason(p, &pal, place, field, Rect::new(0.0, 0.0, w, h));
        let caret = if field.menu_open() { None } else { caret };
        field.draw_menu(p, &pal, Rect::new(0.0, 0.0, w, h));
        cx.set_ime_focus(caret);
    }

    pub(super) fn folder_drag_preview(&self) -> bool {
        self.fm.drag.is_dragging() || self.fm.reorder.is_dragging()
    }

    /// Over everything but the menus: the drag card and the confirm dialog.
    pub(super) fn draw_folder_ui(&mut self, cx: &Cx<'_, Msg>, p: &mut Painter) {
        let (w, h) = cx.size();
        self.draw_drag_ghost(cx, p, Rect::new(0.0, 0.0, w, h));
        self.draw_folder_ask(cx, p);
    }

    // ---------------- automation ----------------

    /// `tree` (the rows with their rects), `list-rows` (the list's), `fask yes|no`, `drag-state`.
    pub(super) fn folder_command(&mut self, cx: &mut Cx<'_, Msg>, cmd: &str, rest: &str) -> String {
        match cmd {
            "tree" => {
                let area = self.side_parts(self.frame(cx).side).tree;
                let rows: Vec<Value> = self.tree.outline.visible().iter().enumerate().filter_map(|(i, r)| {
                    let rect = self.tree.outline.rect(area, self.m.row_pitch, self.tree_scroll, i)?;
                    let folder = match &r.id { Key::Folder(id) => Some(id.as_str()), _ => None };
                    Some(json!({"i": i, "key": format!("{:?}", r.id), "folder": folder, "label": self.tree.label(&r.id), "x": rect.x, "y": rect.y, "w": rect.w, "h": rect.h}))
                }).collect();
                Value::Array(rows).to_string()
            }
            "list-rows" => {
                let f = self.frame(cx);
                let body = self.list_body(&f);
                let rows: Vec<Value> = self.mlist.visible_rows().into_iter().filter_map(|r| {
                    let rect = self.mlist.row_rect(body, r)?;
                    let row = self.mlist.rows.get(r)?;
                    Some(json!({"r": r, "id": row.id, "sender": row.sender, "threads": row.threads,
                        "x": rect.x, "y": rect.y, "w": rect.w, "h": rect.h}))
                }).collect();
                Value::Array(rows).to_string()
            }
            "list-controls" if self.demo => {
                let f = self.frame(cx);
                let controls = mlist::RowControls::load();
                let Some(index) = self.mlist.index_of(rest.trim()) else { return "no row".into(); };
                let Some(rect) = self.mlist.row_rect(self.list_body(&f), index) else { return "no row".into(); };
                let row = &self.mlist.rows[index];
                use mlist::RowAction::*;
                let buttons: Vec<_> = [Delete, Archive, Spam, More, Star, Read].into_iter().filter_map(|action| {
                    let r = controls.rect_of(rect, &self.m, row, action)?;
                    Some(json!({"action": format!("{action:?}"), "x": r.cx(), "y": r.cy()}))
                }).collect();
                json!({"buttons": buttons, "pressed": self.rx.pressed_row,
                    "flagged": row.flagged, "unread": row.unread}).to_string()
            }
            "fask" if self.demo && rest == "preview-empty-trash" => {
                let Some(folder) = mail::role_id("trash") else { return "no Trash folder".into() };
                self.ask_empty(cx, folder);
                "ok".into()
            }
            "fask" if self.demo && rest == "preview-export" => {
                self.ask_open(Ask::AfterFolderExport { folder: String::new(), ids: vec![String::new(); 4],
                    action: "archive", summary: String::new() });
                cx.request_redraw_all();
                "ok".into()
            }
            "fask" if self.demo && rest == "preview-retention-role" => {
                let boxes = mail::mailboxes();
                let Some(archive) = boxes.iter().find(|m| m["role"] == "archive").and_then(|m| m["id"].as_str()) else { return "no Archive folder".into() };
                let consent = [(crate::retention::consent_key("demo", "trash"), 30)].into_iter().collect();
                let Some(label) = crate::ctxmenu::role_confirm_label(&boxes, archive, Some("trash"), "demo", &consent) else { return "no question".into() };
                self.ask_open(Ask::FolderRole { role: "trash".into(), target: Some(archive.into()), assignments: vec![], label });
                cx.request_redraw_all();
                "ok".into()
            }
            "fask" if self.demo && rest.starts_with("preview-progress-") => {
                use super::mail_transfer::JobKind;
                let kind = match rest {
                    "preview-progress-import" => JobKind::Import,
                    "preview-progress-copy" => JobKind::Copy,
                    "preview-progress-export" => JobKind::Export,
                    _ => return "unknown transfer".into(),
                };
                self.preview_transfer(kind);
                cx.request_redraw_all();
                "ok".into()
            }
            "fask" if self.demo && rest == "transfer-state" => self.transfer_state(),
            "fask" => match (rest, self.fm.ask.is_some()) {
                (_, false) => "no question".into(),
                ("yes", true) => { self.ask_answer(cx, true); format!("ok {}", self.status) }
                (_, true) => { self.ask_answer(cx, false); "ok".into() }
            },
            _ => json!({"dragging": self.fm.drag.is_dragging() || self.fm.reorder.is_dragging(), "target": format!("{:?}", self.fm.drag.target()),
                "label": self.fm.drag.source().and_then(|ids| self.folded_mail_drop_label(ids)),
                "folder_drop": self.fm.reorder.target().map(|t| json!({"id": t.id, "zone": t.zone})), "renaming": self.fm.rename.as_ref().map(|r| r.1.name().to_string()), "ask": format!("{:?}", self.fm.ask),
                "ask_focus": self.fm.ask.as_ref().map(|_| format!("{:?}", self.fm.ask_focus)),
                "ask_ready": !self.fm.ask_hits.is_empty(),
                "ask_title": self.fm.ask.as_ref().map(|a| self.ask_words(a).0),
                "ask_body": self.fm.ask.as_ref().map(|a| self.ask_words(a).1)}).to_string(),
        }
    }
}

fn conversation_count(n: usize) -> String {
    if n == 1 { "this conversation".into() } else { format!("{n} conversations") }
}

/// The folders that keep a place of their own in the sibling order: none since favourites
/// (Bulwark 1.22.2) stay where they are in the tree and are listed again under Favourites.
fn pinned_ids(_boxes: &[Value]) -> HashSet<String> { HashSet::new() }

/// Each folder a plan changes, with the `parentId` and `sortOrder` it has now (only the keys the plan sets):
/// the patches that put it back.
pub(super) fn old_places(boxes: &[Value], patches: &[(String, Value)]) -> Vec<(String, Value)> {
    patches.iter().filter_map(|(id, patch)| {
        let m = boxes.iter().find(|m| m["id"] == id.as_str())?;
        let mut old = serde_json::Map::new();
        for key in ["parentId", "sortOrder"] {
            if patch.get(key).is_some() { old.insert(key.into(), m.get(key).cloned().unwrap_or(if key == "sortOrder" { json!(0) } else { Value::Null })); }
        }
        Some((id.clone(), Value::Object(old)))
    }).collect()
}

fn plan_reorder(boxes: &[Value], pins: &HashSet<String>, id: &str, target: &FolderDrop) -> Result<Vec<(String, Value)>, String> {
    let source = boxes.iter().find(|m| m["id"] == id).ok_or("The folder is gone.")?;
    let dest = boxes.iter().find(|m| m["id"] == target.id).ok_or("The destination folder is gone.")?;
    if source["role"].is_string() || source["myRights"]["mayRename"] == false {
        return Err("That folder cannot be reordered.".into());
    }
    if target.zone == "inside" {
        if dest["myRights"]["mayCreateChild"] == false || matches!(dest["role"].as_str(), Some("trash" | "junk")) {
            return Err("This folder cannot contain a subfolder.".into());
        }
    } else if dest["role"].is_string() || pins.contains(id) != pins.contains(&target.id) {
        return Err("Pinned and standard folders keep their own places.".into());
    }
    mdnd::plan_folder_drop(boxes, pins, id, &target.id, target.zone)
}

/// The Move picker's row for the top level.
pub(super) const TOP: &str = "\u{1}top";

/// Why a folder name is refused: another folder under the same parent has it (any case).
fn name_taken(parent: Option<&str>, name: &str, except: Option<&str>) -> Option<String> {
    let taken = mail::mailboxes().iter().any(|m| m["parentId"].as_str() == parent && m["id"].as_str() != except
        && m["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)));
    taken.then(|| "A folder with that name is already there.".to_string())
}

/// A rename field with undo and redo in it (Ctrl+Z, Ctrl+Y: toolkit K-undo).
fn undoable(mut r: Rename) -> Rename { r.field_mut().set_undo(true); r }

#[cfg(test)]
mod careful_tests {
    use super::*;
    use crate::ui::confirm::{Choice, Key};

    /// V3's table: every sidebar question instantiated through the dialog builder, with its
    /// button order and heights, what Enter and Escape answer, and red only on delete, discard,
    /// empty and remove.
    #[test]
    fn every_question_has_its_roles_order_and_keys() {
        use crate::ui::confirm::{self, Tone};
        use crate::ui::dialog::{Key as DKey, Role};
        let sh = Shell::new(true);
        let login = || crate::login_store::LoginId::from_entry(&json!({"user": "ann@example.com", "loginId": "k"}));
        let dest = crate::copymsg::Dest { place: crate::copymsg::Place { login: "k".into(), account: "a".into() }, mailbox: "m".into() };
        let mail = |action: &str, permanent: Vec<(String, Option<jmap::DeleteConfirmation>)>| Ask::Mail { ids: vec!["m1".into(), "m2".into()], action: action.into(), generation: 0, folder: String::new(), permanent, conversations: None, targets: reading::MailTargets::Messages, archive_label: None };
        // (question, tone, Enter at the default focus runs the action)
        let table: Vec<(Ask, Tone)> = vec![
            (Ask::Empty { folder: "t".into(), ids: Arc::from([]) }, Tone::Destructive),
            (Ask::Delete("f".into()), Tone::Destructive),
            (Ask::TagDelete("work".into()), Tone::Destructive),
            (Ask::Contact("c".into()), Tone::Destructive),
            (Ask::SavedSearchDelete { login: "l".into(), id: "i".into(), name: "Invoices".into() }, Tone::Destructive),
            (Ask::MergeContacts { sets: vec![], skipped: vec![] }, Tone::Careful),
            (Ask::Files(vec![("n".into(), false)]), Tone::Destructive),
            (Ask::Files(vec![("n".into(), true)]), Tone::Destructive),
            (Ask::Draft(1), Tone::Destructive),
            (Ask::MaskedAddress(1), Tone::Plain),
            (Ask::SendWithoutRecovery { gen: 0, key: 0, at: None }, Tone::Careful),
            (Ask::RepeatUnconfirmedSend, Tone::Careful),
            (Ask::Recovered(vec!["d".into()]), Tone::Destructive),
            (Ask::RemoveLogin { login: login(), count: 0, sign_out: false }, Tone::Destructive),
            // signing out removes nothing from the server: Cancel stays the accented default (D8)
            (Ask::RemoveLogin { login: login(), count: 2, sign_out: true }, Tone::Careful),
            (Ask::RemoveOldSignIns, Tone::Destructive),
            (Ask::LoseSettings { login: login(), count: 1, sign_out: true }, Tone::Careful),
            (Ask::settings_delete("k".into(), "Delete this rule?".into(), "It goes.", 0, None), Tone::Destructive),
            (Ask::SettingsReset, Tone::Careful),
            (Ask::SettingsConfirm { key: "server.sec.enc.disable".into(), title: "Turn off?".into(), body: String::new(), action: "Turn off", epoch: 0 }, Tone::Careful),
            (Ask::CancelSend { row: "r".into(), submission: "s".into() }, Tone::Careful),
            (Ask::A11yReset, Tone::Careful),
            (Ask::SettingsImport, Tone::Plain),
            (Ask::DeviceSyncReupload, Tone::Careful),
            (Ask::ClaudeExecutable("claude.exe".into()), Tone::Careful),
            (Ask::OpenLink("mailto:bob@example.com".into()), Tone::Careful),
            (Ask::FolderRole { role: "inbox".into(), target: None, assignments: vec![], label: "Inbox".into() }, Tone::Careful),
            (Ask::AfterFolderExport { folder: "p".into(), ids: vec!["m1".into()], action: "archive", summary: String::new() }, Tone::Careful),
            (Ask::AfterFolderExport { folder: "p".into(), ids: vec!["m1".into()], action: "delete", summary: String::new() }, Tone::Destructive),
            (mail("archive", vec![]), Tone::Careful),
            (mail("delete", vec![]), Tone::Destructive),
            (mail("delete", vec![("m1".into(), None), ("m2".into(), None)]), Tone::Destructive),
            (mail("delete", vec![("m1".into(), None)]), Tone::Destructive),
            (Ask::CopyConversation { ids: vec!["m1".into()], dest, generation: 0, conversations: 1 }, Tone::Plain),
            (Ask::BlockSender { id: "m".into(), sender: "spam@example.com".into(), rule: json!({}) }, Tone::Careful),
            (Ask::ReplaceContact { name: "A".into(), address: "a@example.com".into() }, Tone::Destructive),
            (Ask::DiscardCalendarScope, Tone::Destructive),
            (Ask::Retention { account: "k".into(), label: "ann".into(), role: "trash".into(), folder: "t".into(), days: 30, revision: 0 }, Tone::Careful),
        ];
        let red_words = ["delete", "discard", "empty", "remove", "trash"];
        let mut bmp = mdshared_text::Bitmap::new(1000, 700);
        let mut gfx = Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let win = Rect::new(0.0, 0.0, 1000.0, 700.0);
        for (ask, tone) in table {
            assert_eq!(ask.tone(), tone, "{ask:?}");
            let (title, body, action) = sh.ask_words(&ask);
            let d = confirm::dialog_with(&title, &body, ask.cancel_label(), action, tone);
            assert_eq!(d.buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(), [ask.cancel_label(), action], "{ask:?}");
            // a question Enter answers yes to takes no key for a moment after it shows
            if tone == Tone::Plain { assert!(settling(&ask, Some(Duration::from_millis(100))) && !settling(&ask, Some(ASK_SETTLE)), "{ask:?}"); }
            let red = d.buttons.iter().any(|b| b.role == Role::Destructive);
            let named = red_words.iter().any(|w| title.to_lowercase().contains(w) || action.to_lowercase().contains(w));
            assert_eq!(red, tone == Tone::Destructive, "{ask:?}");
            if red { assert!(named, "red without a deletion: {title} / {action}"); }
            // Cancel left of the action, both right-aligned in the card, one height. Measured
            // against the card, not a fixed x: label widths follow the platform's font (the
            // Linux fallback is wider than Segoe UI); the footer sits 1 px inside the card's border
            let r = d.draw(&mut p, &mdshared_ui::theme::LIGHT, win, 14.0, Default::default(), 1.0, 0);
            let card = mdshared_ui::overlay::dialog_card(d.width, 0.0, win.w, win.h);
            let pad = mdshared_ui::overlay::DIALOG_PAD;
            assert!(r[0].right() < r[1].x && (r[1].right() - (card.right() - pad)).abs() <= 1.0 && r[0].x >= card.x + pad, "{ask:?} {r:?} {card:?}");
            assert!(r.iter().all(|r| r.h == crate::ui::tokens::BTN_H));
            // focus starts where the tone says; Enter answers it, Escape answers Cancel
            let focus = d.default_focus();
            assert_eq!(focus, if tone == Tone::Plain { 1 } else { 0 }, "{ask:?}");
            assert_eq!(confirm::Choice::from_index(focus), ask.default_choice());
            assert_eq!(d.on_key(focus, &KeyName::Enter, false, false), Some(DKey::Answer(focus)));
            assert_eq!(d.on_key(1, &KeyName::Escape, false, false), Some(DKey::Answer(0)));
            assert_eq!(d.on_key(focus, &KeyName::Enter, false, true), None);
        }
        // the unsaved-changes question: Cancel, Discard (red), Save (the accent)
        let d = confirm::save_dialog("Save changes to this contact?", "");
        assert_eq!(d.buttons.iter().map(|b| (b.role, b.label.as_str())).collect::<Vec<_>>(),
            [(Role::Cancel, "Cancel"), (Role::Destructive, "Discard"), (Role::Primary, "Save")]);
        assert_eq!(d.default_focus(), 0);
        assert_eq!(d.on_key(2, &KeyName::Escape, false, false), Some(DKey::Answer(0)));
        assert_eq!(d.on_key(0, &KeyName::Tab, true, false), Some(DKey::Move(2)));
    }

    /// V3's table for the dialogs with a body of their own (the second slice): each is built by
    /// its module's dialog function, so the roles, the order, where the keyboard starts and what
    /// Escape answers are the ones drawn. Red appears only on removing; a risky action is never
    /// the default; no single Enter answers a destructive button from the start.
    #[test]
    fn every_migrated_dialog_has_its_roles_order_and_keys() {
        use crate::ui::dialog::{Dialog, Key as DKey, Role};
        use crate::ui::{admin_page, cal_dialogs, calendar_editor, calendar_page, code_dialog, composer, composer_dialog, composer_format};
        use super::super::{files_view, reading, tag_new};
        // (dialog, its buttons left to right, the one the keyboard starts on, the one Escape answers)
        let table: Vec<(&str, Dialog, Vec<(Role, &str)>, &str, Option<&str>)> = vec![
            ("calendar scope", calendar_page::scope_dialog("Delete a repeating event", 3), vec![(Role::Cancel, "Cancel")], "Cancel", Some("Cancel")),
            ("send warning", composer::warn_dialog("Send this message anyway?", 60.0),
                vec![(Role::SafeDefault, "Back to editing"), (Role::Secondary, "Send anyway")], "Back to editing", Some("Back to editing")),
            ("copy code", code_dialog::copy_dialog(700.0, 500.0), vec![(Role::SafeDefault, "Cancel"), (Role::Secondary, "Copy")], "Cancel", Some("Cancel")),
            ("schedule send", composer_dialog::schedule_dialog("Schedule send", 1000.0), vec![(Role::Cancel, "Cancel"), (Role::Primary, "Schedule send")], "Schedule send", Some("Cancel")),
            ("insert link", composer_format::link_dialog(false), vec![(Role::Cancel, "Cancel"), (Role::Primary, "Apply")], "Apply", Some("Cancel")),
            ("edit link", composer_format::link_dialog(true),
                vec![(Role::Cancel, "Cancel"), (Role::Destructive, "Remove link"), (Role::Primary, "Apply")], "Cancel", Some("Cancel")),
            ("admin run", admin_page::run_dialog(false, 20.0), vec![(Role::SafeDefault, "Cancel"), (Role::Secondary, "Run")], "Cancel", Some("Cancel")),
            ("admin running", admin_page::run_dialog(true, 20.0), vec![], "", None),
            ("admin form", admin_page::form_dialog("Spam Filter: Classify a message", 300.0), vec![(Role::Cancel, "Cancel"), (Role::Primary, "Run")], "Run", Some("Cancel")),
            ("admin result", admin_page::result_dialog("Reload", 20.0), vec![(Role::Primary, "Done")], "Done", None),
            ("calendar import", cal_dialogs::built("Import calendar", 560.0, 300.0, "Cancel", false, "Import 3 events"),
                vec![(Role::Cancel, "Cancel"), (Role::Primary, "Import 3 events")], "Import 3 events", Some("Cancel")),
            ("calendar import, results pending", cal_dialogs::built("Import calendar", 560.0, 300.0, "Dismiss remaining", true, "Import"),
                vec![(Role::Cancel, "Dismiss remaining"), (Role::Secondary, "Check results"), (Role::Primary, "Import")], "Import", Some("Dismiss remaining")),
            ("custom repeat", crate::ui::repeat_dialog::custom_repeat_dialog(3), vec![(Role::Cancel, "Cancel"), (Role::Primary, "Done")], "Done", Some("Cancel")),
            ("event editor", calendar_editor::event_dialog(300.0, "Save"), vec![(Role::Cancel, "Cancel"), (Role::Primary, "Save")], "Save", Some("Cancel")),
            ("upload conflict", files_view::conflict_dialog("a.txt", 480.0),
                vec![(Role::Cancel, "Skip"), (Role::SafeDefault, "Keep both"), (Role::Secondary, "Replace")], "Keep both", None), // Escape gives the whole upload up: the window answers it, not a button
            ("new tag", tag_new::new_tag_dialog(340.0, 0.0), vec![(Role::Cancel, "Cancel"), (Role::Primary, "Create")], "Create", Some("Cancel")),
            ("risky attachment", reading::risky_dialog(460.0), vec![(Role::SafeDefault, "Cancel"), (Role::Secondary, "Open anyway")], "Cancel", Some("Cancel")),
        ];
        let mut bmp = mdshared_text::Bitmap::new(1200, 800);
        let mut gfx = Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let win = Rect::new(0.0, 0.0, 1200.0, 800.0);
        for (name, d, buttons, start, escape) in table {
            let got: Vec<(Role, &str)> = d.buttons.iter().map(|b| (b.role, b.label.as_str())).collect();
            assert_eq!(got, buttons, "{name}");
            // red only for removing, and a deleting button is never where the keyboard starts
            for b in &d.buttons {
                if b.role == Role::Destructive { assert!(["remove", "delete", "discard", "empty"].iter().any(|w| b.label.to_lowercase().contains(w)), "{name}: red {}", b.label); }
            }
            if d.buttons.is_empty() { continue; }
            let focus = d.default_focus();
            assert_eq!(d.buttons[focus].label, start, "{name}");
            assert_ne!(d.buttons[focus].role, Role::Destructive, "{name}");
            // a risky action (anything but the accent or the cancel) never starts focused
            if d.buttons.iter().any(|b| matches!(b.role, Role::SafeDefault | Role::Destructive)) {
                assert!(matches!(d.buttons[focus].role, Role::SafeDefault | Role::Cancel), "{name}");
            }
            assert_eq!(d.on_key(focus, &KeyName::Enter, false, true), None, "{name}: a held Enter answers nothing");
            assert_eq!(d.on_key(focus, &KeyName::Enter, false, false), Some(DKey::Answer(focus)), "{name}");
            let esc = d.on_key(focus, &KeyName::Escape, false, false);
            assert_eq!(esc, escape.map(|l| DKey::Answer(d.buttons.iter().position(|b| b.label == l).unwrap())), "{name}");
            // drawn: the buttons right-aligned in one row, one height, in the order they stand
            let r = d.draw(&mut p, &mdshared_ui::theme::LIGHT, win, 14.0, Default::default(), 1.0, 0);
            assert_eq!(r.len(), d.buttons.len(), "{name}");
            assert!(r.windows(2).all(|w| w[0].right() < w[1].x && w[0].y == w[1].y), "{name}");
            assert!(r.iter().all(|r| r.h == crate::ui::tokens::BTN_H), "{name}");
        }
    }

    #[test]
    fn deleting_a_tag_explains_that_keywords_remain() {
        let _scope = crate::settings::CacheScope::new();
        let mut sh = Shell::new(true);
        let login = "tag-delete-test";
        let mut defs = vec![];
        crate::tags::add_path(&mut defs, "Work", "blue").unwrap();
        let id = crate::tags::add_path(&mut defs, "Work/Clients", "blue").unwrap();
        crate::tags::save_for(login, &defs);
        let mut page = crate::ui::settings_page::Page::new(false, crate::settings::Account::default());
        page.login = Some(login.into());
        sh.settings_page = Some(page);
        let (title, text, _) = sh.ask_words(&Ask::TagDelete(id));
        assert_eq!(title, "Delete the tag “Work / Clients”?");
        assert!(text.contains("No message is changed on the server."));
        assert!(text.contains("If you create a tag with the same name later, messages that still carry it will show it again."));
    }

    #[test]
    fn turning_retention_on_is_hard_to_answer_yes_by_accident() {
        let a = Ask::Retention { account: "k".into(), label: "ann@example.com".into(), role: "trash".into(), folder: "t".into(), days: 30, revision: 0 };
        // Cancel is the default: Enter (and Escape) answer Cancel; a repeat answers nothing
        assert_eq!(a.default_choice(), Choice::Cancel);
        assert!(matches!(Choice::Cancel.on_key(&KeyName::Enter, false), Some(Key::Answer(Choice::Cancel))));
        assert!(matches!(Choice::Cancel.on_key(&KeyName::Escape, false), Some(Key::Answer(Choice::Cancel))));
        assert!(Choice::Cancel.on_key(&KeyName::Enter, true).is_none());
        // input waits for it to settle; other questions do not
        assert!(settling(&a, Some(std::time::Duration::from_millis(100))));
        assert!(!settling(&a, Some(ASK_SETTLE)));
        assert!(!settling(&Ask::Empty { folder: "t".into(), ids: Arc::from([]) }, Some(std::time::Duration::from_millis(100))));
    }

    #[test]
    fn changing_a_delivery_role_or_moving_exported_mail_defaults_to_cancel() {
        let role = Ask::FolderRole { role: "inbox".into(), target: Some("p".into()), assignments: vec![], label: String::new() };
        let after = Ask::AfterFolderExport { folder: "p".into(), ids: vec!["m1".into()], action: "delete", summary: String::new() };
        assert!(settling(&after, Some(Duration::from_millis(100))));
        assert!(!settling(&after, Some(ASK_SETTLE)));
        for ask in [role, after] {
            assert_eq!(ask.default_choice(), Choice::Cancel);
            assert_eq!(ask.default_choice().on_key(&KeyName::Enter, false), Some(Key::Answer(Choice::Cancel)));
            assert_eq!(Choice::Action.on_key(&KeyName::Enter, true), None);
        }
    }

    #[test]
    fn folder_drop_refuses_to_put_a_parent_inside_its_child() {
        let boxes = [
            json!({"id": "p", "name": "Projects"}),
            json!({"id": "c", "name": "Q3", "parentId": "p"}),
            json!({"id": "t", "name": "Trash", "role": "trash"}),
        ];
        let drop = |id, zone| FolderDrop { id: String::from(id), zone };
        let pins = HashSet::new();
        assert!(plan_reorder(&boxes, &pins, "p", &drop("c", "inside")).is_err());
        assert!(plan_reorder(&boxes, &pins, "p", &drop("t", "inside")).is_err());
        assert!(plan_reorder(&boxes, &pins, "c", &drop("p", "after")).is_ok());
    }
}

#[cfg(test)]
mod empty_kind_tests {
    use super::*;

    /// Bulwark 1.22.2 emptyFolderMovesToTrash: Trash and Spam go for good; another folder's mail
    /// goes to Trash unless Delete is set to delete permanently.
    #[test]
    fn empty_moves_to_trash_except_trash_spam_and_permanent_delete() {
        let _prefs = crate::settings::CacheScope::new();
        assert_eq!(empty_kind("trash"), EmptyKind::TrashOrSpam);
        assert_eq!(empty_kind("junk"), EmptyKind::TrashOrSpam);
        assert_eq!(empty_kind(""), EmptyKind::ToTrash);
        crate::settings::set_pref("deleteAction", serde_json::json!("permanent"));
        assert_eq!(empty_kind(""), EmptyKind::Forever);
        assert_eq!(empty_kind("trash"), EmptyKind::TrashOrSpam);
    }

    #[test]
    fn a_rule_that_moves_to_trash_is_counted_before_it_runs() {
        let steps = vec![("keyword".to_string(), vec!["a".to_string()], "$seen".to_string()),
            ("move".to_string(), vec!["a".to_string(), "b".to_string()], "tr".to_string())];
        assert_eq!(trashed_by(&steps, Some("tr")), 2);
        assert_eq!(trashed_by(&steps, Some("other")), 0);
        assert_eq!(trashed_by(&steps, None), 0);
    }
}
