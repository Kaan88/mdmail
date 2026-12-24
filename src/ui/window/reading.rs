//! The reader's U5 half of the window: the HTML view (`webview`), the banners and what their
//! buttons do, the actions (toolbar, context menus, keys) through `actions::run_local` and the
//! server write on a worker, the composer placeholder, the "Move to" picker, the tag menu, the
//! attachment cards (open, save, thumbnails), the conversation's cards (`window/thread_web.rs`), the still of the page under
//! a popup or in a screenshot, and the automation channel's reader probes.
//!
//! In the demo nothing leaves the process: a link, an unsubscribe, a receipt, an invitation
//! answer or "open attachment" say what they would do (and the probes record it), so a test run
//! starts no browser and no other program.
use crate::ui::tokens as tk;
use super::*;
use super::winmenu::{PickerOwner, WinMenu};
use mdshared_ui::submenu::{FolderPicker, FolderRow, MarkedNode};
use crate::ui::actions::{self, Do, Draft, Kind, RiskyAsk, RiskyPress, ThumbGuard};
use crate::ui::reader_pane::{BannerView, Part};
use crate::ui::webview::{self, LinkAct, MailWeb, Place, WebEvent};
use crate::reader::{Banner, Step};
use crate::ui::press::Pressed;
use mdshared_ui::controls::button;
use mdshared_ui::infobar::Severity;

pub(super) const TAG_PICKER_WIDTH: f32 = 260.0;

pub(super) fn fill_security(head: &mut rp::Head, id: &str, m: &Value, client: Option<&jmap::Client>, demo: bool) {
    let (auth, headers) = if let Some(c) = client {
        crate::reader::message_checks(id, m, c)
    } else if demo {
        let origin = crate::auth::Origin::of(m, crate::ui::demo_senders::SERVER, &[]);
        let headers = m["headers"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        crate::auth::detail_checks(headers, &origin)
    } else {
        return;
    };
    head.spam = crate::spam::analyze(headers);
    // The named JMAP property has no position. When a message has duplicates, read the
    // trusted occurrence from the ordered list instead of using the server's unindexed value.
    let ai_count = m["headers"].as_array().into_iter().flatten().filter(|h| {
        h["name"].as_str().is_some_and(|name| name.eq_ignore_ascii_case("X-Spam-AI"))
    }).take(2).count();
    let ai_text = if ai_count == 1 { m[jmap::SPAM_AI_TEXT].as_str() } else { None };
    let received = crate::reader::header(headers, "Received");
    if let Some(host) = received.as_deref().and_then(crate::auth::receiving_host) {
        head.details.set_receiving_host(&host);
    }
    let local_delivery = head.spam.is_some() && received.is_none();
    let ai = head.spam.as_ref().filter(|s| !local_delivery && s.header == "X-Spam-Status")
        .and_then(|_| crate::spam::ai_review(headers, ai_text));
    let ai_reported = ["X-Spam-AI", "X-Spam-LLM"].iter().any(|name| crate::reader::header(headers, name).is_some());
    head.details.set_security(crate::auth::detail_rows(&auth), head.spam.as_ref(), ai, ai_reported, local_delivery);
}

#[test]
fn the_demo_banner_and_details_use_the_same_trusted_headers() {
    let mut shell = Shell::new(true);
    let mut msg = json!({"id": "sample", "header:X-Spam-AI:asText": "spam; tier=1", "headers": [
        {"name": "X-Spam-Status", "value": "No"},
        {"name": "X-Spam-AI", "value": "transactional; tier=1"},
        {"name": "Received", "value": "from relay.example.test by mail.example.com with ESMTP"},
        {"name": "From", "value": "from@example.test"},
        {"name": "X-Spam-Status", "value": "Yes, score=9 required=5"},
        {"name": "X-Spam-AI", "value": "spam; tier=1"}
    ]});
    for verdict in ["No", "Yes"] {
        msg["headers"][0]["value"] = json!(verdict);
        let mut head = rp::head_of(&msg, &[]);
        fill_security(&mut head, "sample", &msg, None, true);
        let analysis = &head.details.sections.iter().find(|(name, _)| *name == "Spam analysis").unwrap().1;
        assert!(analysis.iter().any(|(key, value)| key == "AI verdict" && value == "TRANSACTIONAL"));
        shell.reader.head = Some(head);
        shell.rx.shown_row = Some("sample".into());
        shell.rx.msg = Some(Arc::new(msg.clone()));
        shell.refresh_banners();
        assert_eq!(shell.reader.banners.iter().any(|b| b.key == "spam"), verdict == "Yes");
    }
}

#[test]
fn reader_security_uses_the_shared_account_folder_roles() {
    let login = "security-test@example.test";
    let account = "shared-security-test";
    let row = crate::unified::row_id(login, Some(account), "email");
    let key = crate::unified::source_key(login, Some(account));
    mail::install_mailboxes("active", "test", vec![json!({"id": "collision", "role": "sent"})]);
    crate::unified::remember_boxes(&key, vec![json!({"id": "collision", "role": "inbox"})]);
    let msg = json!({"id": "email", "mailboxIds": {"collision": true}, "headers": [
        {"name": "X-Spam-Status", "value": "Yes, score=8 required=5"},
        {"name": "Received", "value": "from relay.example.test by mx.example.test with ESMTP"},
        {"name": "Authentication-Results", "value": "mx.example.test; spf=pass smtp.mailfrom=example.test"}
    ]});
    let client = jmap::Client::fake("https://mx.example.test", account, &[], |_| panic!("reader uses the loaded mailbox roles"));
    let mut head = rp::head_of(&msg, &[]);
    fill_security(&mut head, &row, &msg, Some(&client), false);
    let trusted_auth = head.details.sections.iter().flat_map(|(_, rows)| rows).any(|(name, value)| name == "SPF" && value == "Pass · example.test");
    crate::unified::forget_boxes(&key);
    mail::install_mailboxes("active", "test", vec![]);
    assert_eq!(head.spam.map(|s| s.verdict), Some("spam"));
    assert!(trusted_auth);
}

#[test]
fn tag_actions_use_the_message_roles_for_archive_trash_and_mixed_rows() {
    let mut shell = Shell::new(true);
    shell.open_tag = Some("blue".into());
    mail::install_mailboxes("tags", "test-tags", vec![
        json!({"id": "in", "role": "inbox"}), json!({"id": "arc", "role": "archive"}),
        json!({"id": "tr", "role": "trash"}),
    ]);
    mail::set_conv_messages(vec![
        json!({"id": "archived", "mailboxIds": {"arc": true}}),
        json!({"id": "trashed", "mailboxIds": {"tr": true}}),
    ]);
    let archive = vec!["archived".to_string()];
    let trash = vec!["trashed".to_string()];
    let mixed = [archive[0].clone(), trash[0].clone()];
    let folder = shell.mail_action_folder();
    let archive_label = shell.archive_slot(&archive, folder, false).map(|(_, label)| label);
    let trash_label = shell.archive_slot(&trash, folder, false).map(|(_, label)| label);
    let mixed_label = shell.archive_slot(&mixed, folder, false).map(|(_, label)| label);
    let groups = mail::role_groups(folder, &mixed);
    mail::set_conv_messages(vec![]);
    mail::install_mailboxes("tags", "test-tags", vec![]);
    assert_eq!(archive_label, Some("Move to Inbox"));
    assert_eq!(trash_label, Some("Restore"));
    assert_eq!(mixed_label, None);
    assert_eq!(groups, vec![("archive".into(), archive), ("trash".into(), trash)]);
}

#[test]
fn the_spam_banner_uses_the_qualified_row_for_its_junk_action() {
    let login = "banner-test@example.test";
    let account = "shared-banner-test";
    let row = crate::unified::row_id(login, Some(account), "email");
    let key = crate::unified::source_key(login, Some(account));
    let mut shell = Shell::new(true);
    shell.searching = Some(ActiveSearch { text: "mail".into(), scope: SearchScope::Account, date_preset: None });
    mail::install_mailboxes("active", "test", vec![json!({"id": "collision", "role": "inbox"})]);
    crate::unified::remember_boxes(&key, vec![json!({"id": "collision", "role": "junk"})]);
    let msg = json!({"id": "email", "mailboxIds": {"collision": true}});
    mail::set_conv_messages(vec![msg.clone()]);
    shell.rx.shown_row = Some(row);
    shell.rx.msg = Some(Arc::new(msg));
    shell.reader.head = Some(rp::Head { spam: crate::spam::analyze(&[json!({"name": "X-Spam-Status", "value": "Yes"})]), ..rp::Head::default() });
    shell.refresh_banners();
    crate::unified::forget_boxes(&key);
    mail::set_conv_messages(vec![]);
    mail::install_mailboxes("active", "test", vec![]);
    let banner = shell.reader.banners.iter().find(|b| b.key == "spam").unwrap();
    assert_eq!(banner.actions[0].0, "notspam");
}

#[test]
fn smtp_ai_review_requires_a_verified_spam_status() {
    let msg = json!({"id": "sample", "headers": [
        {"name": "X-Spam-AI", "value": "transactional; tier=1"},
        {"name": "Received", "value": "from relay.example.test by mail.example.com with ESMTP"},
        {"name": "Authentication-Results", "value": "mail.example.com; spf=pass smtp.mailfrom=example.test"}
    ]});
    let mut head = rp::head_of(&msg, &[]);
    fill_security(&mut head, "sample", &msg, None, true);
    assert!(!head.details.sections.iter().flat_map(|(_, rows)| rows).any(|(name, _)| name == "AI verdict"));
}

#[test]
fn the_details_distinguish_missing_ai_from_an_error_and_name_the_receiving_host() {
    let msg = json!({"receivedAt": "2026-12-10T09:00:05Z", "headers": [
        {"name": "X-Spam-Status", "value": "No, score=4.00 required=5.00"},
        {"name": "Received", "value": "from relay.test (by ignored.test) by mail.example.com with ESMTP"}
    ]});
    for value in [None, Some("error; tier=1; error=timeout"), Some("phishing; reason=look-alike site")] {
        let mut msg = msg.clone();
        if let Some(value) = value {
            msg["headers"].as_array_mut().unwrap().insert(1, json!({"name": "X-Spam-AI", "value": value}));
        }
        let mut head = rp::head_of(&msg, &[]);
        fill_security(&mut head, "sample", &msg, None, true);
        let rows = || head.details.sections.iter().flat_map(|(_, rows)| rows);
        assert!(rows().any(|(label, value)| label == "Received" && value.ends_with("\nby mail.example.com")));
        assert!(rows().any(|(label, value)| label == "Verdict" && value == "Suspicious"));
        assert!(rows().any(|(label, value)| label == "Server header" && value == "X-Spam-Status: No"));
        let ai = rows().find(|(label, _)| label == "AI verdict").map(|(_, value)| value.as_str());
        assert_eq!(ai, match value {
            None => Some("Not run on this message"),
            Some(v) if v.starts_with("error") => None,
            _ => Some("PHISHING · look-alike site"),
        });
    }
}

#[cfg(test)]
fn owner_stalwart_message(fields: &[(&str, &str)]) -> Value {
    let headers: Vec<_> = fields.iter().map(|(name, value)| json!({"name": name, "value": value})).collect();
    json!({"id": "stalwart-sample", "headers": headers})
}

#[cfg(test)]
fn owner_stalwart_security(msg: &Value) -> rp::Head {
    let client = jmap::Client::fake("https://mail.kweb.ovh", "owner", &[], |_| panic!("reader uses the fetched headers"));
    let mut head = rp::head_of(msg, &[]);
    fill_security(&mut head, "stalwart-sample", msg, Some(&client), false);
    head
}

#[test]
fn owner_stalwart_smtp_keeps_checks_between_received_and_return_path() {
    let msg = owner_stalwart_message(&[
        ("X-Original-To", "owner@example.test"),
        ("Delivered-To", "owner@example.test"),
        ("X-Spam-Status", "No"),
        ("Received", "from stripe.example.test by mail.kweb.ovh with ESMTPS"),
        ("Authentication-Results", "mail.kweb.ovh; spf=pass smtp.mailfrom=stripe.example.test"),
        ("Received-SPF", "pass"),
        ("X-Spam-Result", "TRANSACTIONAL (0.1)"),
        ("X-Spam-AI", "transactional; p=0.90; confidence=0.88; model=example; tier=1"),
        ("X-Spam-Score", "1.3"),
        ("Return-Path", "<bounce@stripe.example.test>"),
        ("DKIM-Signature", "v=1; d=stripe.example.test"),
        ("DKIM-Signature", "v=1; d=mailer.example.test"),
        ("Date", "Mon, 30 Nov 2026 09:00:00 +0000"),
        ("From", "billing@stripe.example.test"),
    ]);
    let head = owner_stalwart_security(&msg);
    let spam = head.spam.expect("the receiving block reports a verdict");
    assert_eq!((spam.verdict, spam.score, spam.header), ("clean", Some(1.3), "X-Spam-Status"));
    let headers = msg["headers"].as_array().unwrap();
    let origin = crate::auth::Origin::of(&msg, "mail.kweb.ovh", &[]);
    let block = crate::auth::server_block(headers, &origin);
    assert_eq!(block, &headers[..9]);
    assert_eq!(crate::reader::header(block, "X-Spam-Result").as_deref(), Some("TRANSACTIONAL (0.1)"));
    assert!(head.details.sections.iter().flat_map(|(_, rows)| rows)
        .any(|(key, text)| key == "AI verdict" && text == "TRANSACTIONAL"));

    // A claimed results header after Return-Path cannot stand in for the server's own.
    let mut planted = msg.clone();
    let headers = planted["headers"].as_array_mut().unwrap();
    let results = headers.remove(4);
    headers.insert(9, results);
    let head = owner_stalwart_security(&planted);
    assert_eq!(head.spam.unwrap().score, None);
    assert!(head.details.sections.iter().flat_map(|(_, rows)| rows)
        .all(|(key, text)| key != "SPF" && text != "TRANSACTIONAL"));
}

#[test]
fn owner_stalwart_local_delivery_shows_clean_and_not_scanned() {
    let msg = owner_stalwart_message(&[
        ("Return-Path", "<local@example.test>"),
        ("Delivered-To", "owner@example.test"),
        ("X-Spam-Status", "No"),
        ("DKIM-Signature", "v=1; d=example.test"),
        ("Message-Instance", "local-instance"),
        ("DKIM2-Signature", "v=1; d=example.test"),
        ("From", "local@example.test"),
        ("To", "owner@example.test"),
    ]);
    let head = owner_stalwart_security(&msg);
    let spam = head.spam.expect("the local delivery reports clean");
    assert_eq!((spam.verdict, spam.score, spam.header), ("clean", None, "X-Spam-Status"));
    let rows = &head.details.sections.iter().find(|(section, _)| *section == "Spam analysis").unwrap().1;
    assert_eq!(*rows, [("Verdict".into(), "Not scanned".into()), ("Server header".into(), "X-Spam-Status: No".into())]);
}

#[test]
fn owner_stalwart_forward_keeps_only_the_receiving_servers_results() {
    let msg = owner_stalwart_message(&[
        ("Delivered-To", "owner@example.test"),
        ("X-Spam-Status", "No"),
        ("Received", "from mail.google.com by mail.kweb.ovh with ESMTPS"),
        ("Authentication-Results", "mail.kweb.ovh; dkim=pass header.d=stripe.example.test"),
        ("Received-SPF", "pass"),
        ("X-Spam-Result", "TRANSACTIONAL (0.1)"),
        ("X-Spam-AI", "transactional; p=0.9; tier=1"),
        ("X-Spam-Score", "1.3"),
        ("Return-Path", "<forwarding@google.com>"),
        ("Received", "from stripe.example.test by mail.google.com with ESMTPS"),
        ("ARC-Seal", "i=1; d=google.com"),
        ("ARC-Message-Signature", "i=1; d=google.com"),
        ("X-Spam-Status", "Yes, score=99 required=5"),
        ("X-Spam-Score", "99"),
        ("X-Spam-LLM", "SPAM (planted review)"),
        ("Received", "from previous.example.test by relay.google.com with ESMTPS"),
        ("Authentication-Results", "mx.google.com; spf=softfail smtp.mailfrom=older.example.test"),
    ]);
    let head = owner_stalwart_security(&msg);
    let spam = head.spam.expect("the receiving server reports a verdict");
    assert_eq!((spam.verdict, spam.score), ("clean", Some(1.3)));
    let headers = msg["headers"].as_array().unwrap();
    let origin = crate::auth::Origin::of(&msg, "mail.kweb.ovh", &[]);
    let block = crate::auth::server_block(headers, &origin);
    assert_eq!(block, &headers[..8]);
    let without_return_path: Vec<_> = headers.iter().enumerate().filter(|(i, _)| *i != 8).map(|(_, h)| h.clone()).collect();
    assert_eq!(crate::auth::server_block(&without_return_path, &origin), &headers[..8]);
    let rows = head.details.sections.iter().flat_map(|(_, rows)| rows);
    assert!(rows.clone().any(|(label, value)| label == "AI verdict" && value == "TRANSACTIONAL"));
    assert!(rows.clone().any(|(label, value)| label == "DKIM" && value == "Pass · stripe.example.test"));
    assert!(rows.clone().all(|(_, value)| !value.contains("older.example.test")));
}

/// What the window's menu is for: the account switcher, or a mail command.
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    SearchChip(crate::gsearch::ChipTerm),
    ClearSearchFilters,
    Acct(Acct),
    /// Open a folder or tag from the folded list-title folder menu, or switch to the account menu.
    NavFolder(String),
    NavTag(String),
    OpenAccountMenu(Rect),
    Do(Cmd),
    From(usize),
    ComposeFormat(crate::ui::composer_format::Format),
    ComposeAction(crate::ui::composer::Part),
    ComposePriority(i8),
    WritingChoice(crate::ui::composer_writing::Choice, usize),
    File(crate::ui::files_page::Tool),
    FilePreview(u64, super::files_view::PreviewAction),
    FileMove { login: String, keys: Arc<[String]>, to: String },
    RuleFolder { key: String, editor: Arc<()>, folder: Option<String> },
    FileSelection(crate::ui::files_page::Tool, Arc<crate::ui::files_page::MenuSelection>),
    /// An entry of a Contacts menu (an index into the page's menu).
    Contact(u32),
    /// An entry of the notification centre's menu.
    Centre(super::centre::CAct),
    /// An entry of a sidebar menu (a folder, a tag).
    Folder(String, super::folder_menu::FCmd),
    /// The composer's File in folder menu: a folder ("" for Don't file); None is its title row.
    FileIn(Option<String>),
    /// The composer's Options menu: Request read receipt (false), Delivery notification (true).
    ComposeOption(bool),
    /// An entry of the message body's menu (`window/body_ctx.rs`).
    Body(crate::ui::body_menu::BodyCmd),
    /// An entry of a settings text row's edit menu (Cut, Copy, Paste, Select all).
    Edit(mdshared_ui::textarea::MenuAction),
    SettingsAccount(String),
    SettingsTag { login: String, tag: String, choice: usize },
    /// An item of a Settings row's ⋯ menu the window opened (a filter's, a calendar's): the
    /// press of its settings key.
    SettingsKey(String),
    SearchDate(Option<u8>),
    /// A range of the admin dashboard's range menu (`dashboard::RANGES`).
    Admin(u8),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Compose(Kind),
    ReaderTool(Tool),
    ReaderSeen(bool),
    ListTab(super::list_head::Tab),
    Assistant,
    Mail(String),
    Move,
    MoveTo { source: String, mailbox: String },
    CopyAccount,
    CopyFolders(crate::copymsg::Place),
    CopyTo(crate::copymsg::Dest),
    Tag,
    /// The tag flyout's "Manage tags": the settings page that holds the tags.
    ManageTags,
    /// The tag flyout's "New tag…": a name field there, which makes the tag and puts it on the
    /// messages the flyout was opened for.
    NewTag,
    Source,
    ForwardAttachment,
    Files(Option<usize>),
    SaveFile(Value, String, bool, Option<String>),
    Rules,
    RuleFolders(&'static str),
    SaveRule(Value),
    BlockSender,
    AddSender,
    DownloadAll,
    /// Save the open message as .eml, then what Settings > Reading > Downloads > After export says.
    SaveEml,
    /// Save the open message as one of the user's templates.
    SaveTemplate,
    /// A sent message as a new one (Bulwark 1.22.2 "Edit as new").
    EditAsNew,
    /// "Create event…": a new calendar event filled in from the open message.
    CreateEvent,
    /// An attachment in the app's preview (the Files preview, over the reader).
    PreviewAtt(usize),
    /// An attachment in the system's app.
    OpenAtt(usize),
    SaveAtt(usize),
    /// The list's Select all (the list head's menu).
    SelectAll,
    /// Mark all of the list read (on the server, past the loaded rows).
    MarkAllRead,
    /// The list's Refresh (the results head has it in its More menu).
    Refresh,
    /// A conversation card's answer (its index), and Expand all (true) / Collapse all.
    CardAnswer(String, Kind),
    Thread(bool),
    /// A mail action from a conversation card's menu (acts from the card's own mailbox).
    CardMail(String),
    /// The sender menu's "Write to": a new message to the address, as a mailto link goes.
    ComposeTo(String),
    /// The sender menu's "Copy address".
    CopyAddress(String),
}

/// The message menu's "Delete conversation" (a `Cmd::Mail` action that is no mail action of its own).
pub(super) const DELETE_CONVERSATION: &str = "delete-conversation";

/// Why the page's own picture was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose { Cover, Shot }

/// How far a popup's shadow reaches past its rectangle (logical px): a page under it is parked.
#[cfg(not(target_os = "macos"))]
const COVER_SHADOW: f32 = 18.0;

/// What the open popups paint over: their rectangles, or the whole window (`scrim`: a dialog, or
/// a popup whose rectangle is not known yet). Only the HTML views it meets are parked.
#[derive(Default, PartialEq)]
pub(super) struct WebCover {
    scrim: bool,
    rects: Vec<Rect>,
}

impl WebCover {
    pub(super) fn is_empty(&self) -> bool { !self.scrim && self.rects.is_empty() }

    pub(super) fn covers(&self, slot: Rect) -> bool {
        slot.w > 0.0 && slot.h > 0.0 && (self.scrim || self.rects.iter().any(|&r| meets(r, slot)))
    }
}

/// The buttons of the "Open anyway?" question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RiskyHit { Cancel, Open }

/// The reader's U5 state in the window.
#[derive(Default)]
pub struct Rx {
    /// The list row the shown message (`msg`) was shown for: its page's reports and menus are of
    /// that row only (`body_ctx::page_is_open`).
    pub shown_row: Option<String>,
    reply_link: Option<(String, String, String)>,
    /// Undo entries the last Ctrl+Z refused (a login not connected) and when: a second Ctrl+Z
    /// moments later skips them to the next one (`undoing::undo_pick`).
    pub undo_skip: (Vec<u64>, Option<std::time::Instant>),
    /// The open message as fetched.
    pub msg: Option<Arc<Value>>,
    /// The split layout restored this message without activating a draft.
    pub layout_preview: bool,
    /// The page's show number, and the one on screen.
    pub seq: u64,
    pub revealed: u64,
    /// The pages the view keeps to show again at once (`webview::warm`).
    pub(super) kept: webview::warm::Pages,
    /// A message opened from the cache whose page lays out, out of view, while the message
    /// before stays on screen (`defer_open`).
    pub(super) pending_open: Option<PendingOpen>,
    /// The list position of the last message opened, and whether the user went up the list to
    /// it: which neighbour's page is made ahead first (`prep_ahead`).
    pub(super) travel: (Option<usize>, bool),
    /// The view the kept pages belong to (its `reader_gen`).
    pub(super) kept_view: Option<u64>,
    /// The message whose page went on screen ahead of its header (`front_pending`), while it opens.
    pub(super) fronted: Option<String>,
    /// The page went on screen ahead of the header: Servo's held frames show with the next draw.
    pub(super) unfreeze: bool,
    /// The window's scale as last drawn (`view_layout`).
    pub(super) view_scale: f32,
    /// The page that went on screen ahead of its header waits for Servo's frame with it.
    pub(super) await_frame: Option<u64>,
    /// Servo's frames are held back (`MailWeb::freeze`): every way out of a page put on screen
    /// ahead of its header lets them out (`end_front`).
    pub(super) frozen: bool,
    /// The open being made now is not known to show its page (the watch or the wait's limit
    /// opened it): its mark as read and its read receipt wait for the page's reveal (`held`).
    pub(super) mark_on_reveal: bool,
    /// What an open whose page was not confirmed does once that page shows (`HeldOpen`).
    pub(super) held: Option<HeldOpen>,
    /// The waiting open is being opened by a timeout (`Timer::OpenHold`), not by its page.
    pub(super) commit_timeout: bool,
    /// How often the watch on a page asked on screen fired (`switch-state`; none in a normal switch).
    pub(super) front_watches: u32,
    /// The demo's prepared bodies, as the body cache keeps them for a live account: by row and
    /// a hash of the message's body.
    pub(super) demo_prepared: HashMap<String, (u64, Arc<crate::Prepared>)>,
    /// The page an open from the cache made for its message (`defer_open`), for `show_page`.
    pub(super) page_made: Option<PageMade>,
    /// The frames drawn while the automation watches a switch (`switch-state`).
    pub(super) switch_frames: Option<Vec<Value>>,
    /// How switches went, for `switch-state`: opens whose page was kept laid out (no wait), opens
    /// that waited and showed once their page was laid out, and opens that waited and went on
    /// without it.
    pub(super) switch_counts: (u32, u32, u32),
    /// The list row whose message the page shows (as of its last reveal), and the row of the show
    /// it waits for (with its number): only that same message may stay under a new show
    /// (`webview::Under`); any other goes from view at once.
    pub page_on: Option<String>,
    pub page_next: Option<(u64, String)>,
    /// When the page was last asked to show a message (`page_held`'s limit), and the colour
    /// asked for with it.
    pub page_since: Option<std::time::Instant>,
    pub page_asked: Option<[u8; 3]>,
    pub shell_ready: bool,
    pub web_error: Option<String>,
    #[cfg(windows)]
    pub(super) web_start: Option<(u32, webview::win_layer::LayerStartup)>,
    /// How many times `Timer::WebStart` ran out while the current start went on, and how many
    /// starts were given up for being slow (`slow_web_start`): a slow start is not a failure.
    #[cfg(windows)]
    pub(super) web_start_waits: u32,
    #[cfg(windows)]
    pub(super) web_start_dropped: u32,
    /// A start was dropped: none starts again (reader or card page) until a message is opened.
    #[cfg(windows)]
    pub(super) web_start_held: bool,
    /// The next show of this message keeps its links off (a reload, an attached .eml).
    pub carry: Option<String>,
    /// Banners closed for the open message.
    pub closed: HashSet<String>,
    /// The last action and how it went (the probes).
    pub last: String,
    pub draft: Option<Draft>,
    /// The tag picker's "New tag…" card, while it is up (`window/tag_new.rs`).
    pub tag_new: Option<super::tag_new::TagNew>,
    pub thumbs: ThumbGuard,
    /// Links clicked in the page and what was done with them.
    pub links: Vec<String>,
    /// A popup covers the page (it is parked, its still drawn), or one that closed still fades.
    pub covered: bool,
    /// A theme change waits for the open page (R3): it was sent the new colours, and the window
    /// keeps the old ones until that page is revealed (or `THEME_HOLD_TIMER` runs out), so the
    /// page and the reader around it change together. The colours and darkness to apply.
    pub theme_hold: Option<(crate::ui::metrics::Colours, bool)>,
    /// A popup was open in the last frame.
    pub open_last: bool,
    /// What the popups cover now (kept while a closed one fades, unless input came: `linger_cut`).
    pub(super) web_cover: WebCover,
    /// Input arrived while the pages lingered under a closing popup: they come back at once.
    pub linger_cut: bool,
    #[cfg(target_os = "macos")]
    first_search_edit_place: Option<Place>,
    /// The pages' shows when they were parked (`Shell::page_shows`): one shown again while
    /// parked has a stale still, so the pages come back rather than linger under it.
    pub parked_shows: u64,
    /// How the last still was made.
    pub capture: String,
    /// Stills taken (or asked for) because a popup covered a page, since the start: the probe's
    /// "cover_captures" (an ordinary menu away from the pages takes none).
    pub cover_captures: u64,
    pub preview: Option<(u64, Purpose)>,
    /// Screenshots that wait for the page's picture.
    pub shots: Vec<(PathBuf, Sender<String>)>,
    /// The page has the keyboard.
    pub web_focus: bool,
    /// A popup took a page's keyboard (`window/page_keys.rs`), and the window's focus before it.
    pub(super) page_keys: super::page_keys::KeyGuard<super::page_keys::Holder>,
    pub(super) keys_focus: Option<super::Fid>,
    /// The messages the open mail menu acts on.
    pub menu_for: Vec<String>,
    pub menu_expand: bool,
    menu_threads: std::collections::HashMap<String, String>,
    /// The similar-emails groups the menu's rows stood for when it opened (`mail::freeze`): its
    /// action is refused if one grew, shrank or formed while the menu was up.
    pub(super) menu_frozen: mail::Frozen,
    /// The similar-emails group the reader stacks (its messages with their read state,
    /// `mail::similar_state`): the stack follows the list when they change (`similar_follow`).
    pub(super) group_shown: Option<u64>,
    /// Enter opened a group's row: the keyboard goes into its cards once they show.
    pub(super) ring_on_open: Option<String>,
    /// View source on a card: the card opened, its source shows once it has landed, and the
    /// reader comes back as it was (`SourceReturn`).
    pub(super) source_on_open: Option<SourceReturn>,
    /// The message whose source shows and whether the keyboard's ring was on its conversation's
    /// card when it opened: every way back (Escape, More's Back to message, the banner's Close)
    /// gives the ring back (`close_reader_source`), a pointer press on the banner included.
    pub(super) source_ring: Option<(String, bool)>,
    /// The reader scope a toolbar button's press began in (the press takes the ring away
    /// before the click lands): the click acts in it (`reader_tool`).
    pub(super) press_scope: Option<(Tool, ReaderScope)>,
    /// The window changed size: the next layout checks the ring's card is still in view.
    pub(super) ring_layout_check: bool,
    /// The scope the reader's More menu was opened in (`more_menu`): its rows act in it.
    pub(super) menu_scope: Option<ReaderScope>,
    /// The list's loaded length when the folded rows asked for the next page by themselves
    /// (`more_if_short`): asked once per length, so a page that does not advance stops it.
    pub(super) auto_more_at: Option<(u64, usize)>,
    pub pressed_row: Option<String>,
    /// What the pressed row's button stood for at the press (`mail::freeze`).
    pub(super) pressed_frozen: mail::Frozen,
    /// The selection a selection-bar button was pressed on, and its groups then.
    pub(super) pressed_sel: Option<(mail::Frozen, Vec<String>)>,
    /// Override for demo automation to test the quick-action dwell without real sleeps.
    pub row_action_clock: Option<Instant>,
    pub reader_fixture: bool,
    pub place: Option<Place>,
    /// "Open anyway?" about a risky attachment, while it is up.
    pub risky: Option<RiskyAsk>,
    /// The risky question's button a press is on, until the release.
    pub risky_press: crate::ui::press::Press<RiskyHit>,
    /// Cancel and Open anyway as the last frame drew them (the builder places them).
    pub risky_rects: std::cell::Cell<Option<(Rect, Rect)>>,
    /// The composer placeholder's Close (or the dimmed window), armed by a press.
    pub draft_press: crate::ui::press::Press<()>,
    /// The demo's body for the messages opened next (`reader-pref body-from FILE`, automation):
    /// a real message's body parts, so a delivered mail can be shown in the demo window.
    pub demo_body: Option<Value>,
    /// The demo's bodies for single messages, by id (`reader-pref body-for ID FILE`, automation).
    pub demo_bodies: HashMap<String, Value>,
    /// An automation fixture replayed through the demo reader and cards.
    pub demo_thread: Vec<Value>,
    /// Copy code's preview, while it is up (`ui/code_dialog.rs`).
    pub code: Option<crate::ui::code_dialog::CodeDialog>,
    /// The conversation's card pages and what its cards wait for (`window/thread_web.rs`).
    pub cards: super::thread_web::Pool,
    /// Layers: where the pointer is among the pages (`window/layers.rs`).
    #[cfg(any(windows, feature = "servo-reader"))]
    pub(super) page_ptr: super::layers::PagePointer,
    /// True while replaying a `WebEvent::Key` into `Shell::event` so `servo_keys` does not
    /// re-intercept a page-originated accelerator or single-key shortcut into an infinite loop.
    pub(super) web_key_replay: bool,
    /// Generation of the active main reader `MailWeb` instance (SL-16): queued `post::hop`
    /// events tagged with an older non-zero generation are dropped after a reader is retired.
    pub(super) web_gen: u64,
}

/// Whether a reader `WebEvent` tagged with `event_gen` belongs to the active reader
/// `current_gen` (`0` is reserved for untagged synthetic/automation events).
pub(super) fn web_event_accepts_gen(current_gen: u64, event_gen: u64) -> bool {
    event_gen == 0 || event_gen == current_gen
}

/// Builds the `KeyPress` replayed into `Shell::event` for a page-originated `WebEvent::Key`.
pub(super) fn replay_web_key_press(name: KeyName, mods: Mods, repeat: bool) -> KeyPress {
    let text = match &name { KeyName::Char(c) if !mods.ctrl => Some(c.to_string()), _ => None };
    KeyPress { name: Some(name), mods, text, repeat }
}

/// Whether popup overlay cover must be computed for the backends actually visible in the
/// active view (SL-11): even when composition layers are active globally, any visible
/// non-layered reader, card, or Files child still requires overlay parking.
pub(super) fn overlays_needed_for_visible_backends(
    layers_active: bool,
    in_files: bool,
    files_non_layered: bool,
    in_mail: bool,
    reader_non_layered: bool,
    any_card_non_layered: bool,
) -> bool {
    if !layers_active { return true; }
    if in_files { return files_non_layered; }
    if in_mail { return reader_non_layered || any_card_non_layered; }
    false
}

/// The longest a page laying out another message is kept out of view (`Shell::page_held`): one
/// that never says it is laid out shows as it is after this.
pub(super) const PAGE_HOLD_MAX: std::time::Duration = std::time::Duration::from_millis(2500);

/// A page put on screen ahead of its header waits at most this long for its acknowledgement and
/// (Servo) its frame (`Timer::FrontWatch`).
pub(super) const FRONT_WAIT_MAX: std::time::Duration = std::time::Duration::from_millis(400);

/// A message as the cache holds it for an open (`Shell::open_message_now`): its body, its
/// conversation, its page prepared on the fetch thread, the client of its row (None: the demo).
pub(super) struct InstantBody {
    pub m: Arc<Value>,
    pub thread: Vec<Value>,
    pub prepared: Arc<crate::Prepared>,
    pub client: Option<Arc<jmap::Client>>,
}

/// An open from the cache and the page it shows (`Shell::instant_page`).
pub(super) struct InstantPage {
    page: PageMade,
    body: InstantBody,
}

/// A message's page as `show_page` would make it (`main.rs page_for_open`), and its key.
pub(super) struct PageMade {
    html: String,
    script: bool,
    bg: String,
    key: webview::warm::Key,
    /// What it was made with: remote content let in, links off.
    allow: bool,
    links_off: bool,
}

/// A message opened from the cache, waiting (out of view) for its page to lay out while the one
/// before stays on screen (`Shell::defer_open`): page `pid`, and the open as it was asked for.
pub(super) struct PendingOpen {
    pub id: String,
    pub pid: u64,
    may_mark_read: bool,
    may_send_receipt: bool,
    mode: OpenMode,
    body: InstantBody,
    page: PageMade,
    /// Its page was asked to go on screen ahead of the header (`front_pending`). It still opens
    /// only while it is wanted (`pending_wanted`); given up, the open message's page comes back.
    pub fronted: bool,
    /// The view confirmed the page on screen: acknowledged (`fronted:pid:1`) and, where the
    /// window holds the engine's frames (`MailWeb::holds_frames`), a frame with it received.
    confirmed: bool,
    /// It was the list's selection when it was asked for: it opens only while it still is.
    selected: bool,
}

/// Whether a page may be made ahead in the view: Servo's network gate (`gate`, None for an engine
/// whose pages each carry their own policy) must be what the page's remote content asks for
/// (SL-03: no blocked page where the gate is open, no allowed one where opening it would reload
/// the view), and a page not opened (`opened` false, a neighbour) must load nothing from the web.
/// The activation of an open whose page was not confirmed on screen (opened by the watch or the
/// wait's limit): its mark as read and its read receipt, done when that open's own page (`seq`)
/// is revealed with the message still open. Anything that ends or replaces the open, or marks it
/// read or unread itself, drops it (`drop_held_activation`).
#[derive(Clone, Debug)]
pub(super) struct HeldOpen {
    pub id: String,
    /// The page show that must be revealed (0 until the open made it).
    pub seq: u64,
    pub plan: Option<MarkRead>,
    pub receipt: bool,
}

/// What the window does once the view answers a page asked on screen (`fronted:pid:ok`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fronted {
    /// It could not go on screen: the open goes on with its page made afresh.
    Failed,
    /// On screen; the window waits for the engine's frame with it (it holds the frames).
    AwaitFrame,
    /// On screen and drawn: the header follows now.
    Commit,
}

/// [`Fronted`] for an answer `ok`, from a view whose frames the window holds or not (only Servo on
/// Windows, `MailWeb::holds_frames`: elsewhere no frame is ever reported, so none is waited for).
pub(super) fn after_fronted(ok: bool, holds_frames: bool) -> Fronted {
    match (ok, holds_frames) {
        (false, _) => Fronted::Failed,
        (true, true) => Fronted::AwaitFrame,
        (true, false) => Fronted::Commit,
    }
}

pub(super) fn may_stage(gate: Option<bool>, page_remote: bool, opened: bool) -> bool {
    (opened || !page_remote) && gate.is_none_or(|open| open == page_remote)
}

/// Whether the page is kept out of view now: it waits for another message (`fresh`), asked for
/// at `since`, not longer than `PAGE_HOLD_MAX`.
pub(super) fn page_held_at(waiting: bool, fresh: bool, since: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    waiting && fresh && since.is_some_and(|t| now.saturating_duration_since(t) < PAGE_HOLD_MAX)
}

/// The colour the open message's slot shows while its page is held out of view (layers): the
/// colour asked for the page laying out another message, and while the next body is on its way
/// the last page's own; None: the reader's page colour (a dark app between two light mails
/// would blink dark at every open).
pub(super) fn held_ground(shown: &rp::Shown, waiting: bool, fresh: bool, asked: Option<[u8; 3]>, last: Option<[u8; 3]>) -> Option<[u8; 3]> {
    match shown {
        rp::Shown::Ready if waiting && fresh => asked,
        rp::Shown::Loading => last,
        _ => None,
    }
}

/// A page shown at `since`: when it is held (`fresh`, another message) the window is woken at
/// the hold's limit (`Timer::PageHold`), so the page shows then with animations off and no input.
pub(super) fn arm_page_hold(timers: &mut Timers, fresh: bool, since: std::time::Instant) {
    if fresh { timers.arm_in(Timer::PageHold, since, PAGE_HOLD_WAKE); }
}

/// The hold's wake comes this long after the hold began: just past `PAGE_HOLD_MAX`, so the
/// page is no longer held when it comes.
const PAGE_HOLD_WAKE: std::time::Duration = std::time::Duration::from_millis(2505);

/// The hold's wake came: one that was on its way for an earlier hold when a later one moved it
/// (the host had queued it already) is armed again for the hold still running (`held`, since
/// `since`), which would otherwise get none.
pub(super) fn page_hold_woke(timers: &mut Timers, held: bool, since: Option<std::time::Instant>) {
    if let (true, Some(s)) = (held, since) { timers.arm_in(Timer::PageHold, s, PAGE_HOLD_WAKE); }
}

impl Rx {
    fn eml_export_source(&self) -> Option<(Arc<Value>, String)> {
        Some((self.msg.clone()?, self.shown_row.clone()?))
    }
}

#[test]
fn eml_export_trash_keeps_the_unified_row_when_email_ids_collide() {
    let a = Arc::new(jmap::Client::fake("https://export-a.test", "acct", &[], |_| panic!("no requests")));
    let b = Arc::new(jmap::Client::fake("https://export-b.test", "acct", &[], |_| panic!("no requests")));
    let row = crate::unified::row_id(b.login_key(), Some("shared"), "m1");
    let rx = Rx { shown_row: Some(row), msg: Some(Arc::new(json!({"id":"m1"}))), ..Default::default() };
    let (message, target) = rx.eml_export_source().unwrap();
    assert_eq!(message["id"], "m1");
    assert_eq!(crate::dlnames::post_export_action("trash"), Some("delete"));
    let owner = super::reader_actions::owner_of(&a, a.login_key(), &[target], |login| (login == b.login_key()).then(|| b.clone())).unwrap();
    assert_eq!(owner.login_key(), b.login_key());
    assert_eq!(owner.account, "shared");
}

/// The search a "find mails from" row runs: `from:` the address, trimmed and quoted when it needs it.
fn find_from_query(address: &str) -> String { crate::search_history::person_query(address.trim()) }

#[cfg(test)]
mod header_tests {
    use super::find_from_query;

    #[test]
    fn find_from_trims_and_quotes_the_address() {
        assert_eq!(find_from_query(" ann@x.org "), "from:ann@x.org");
        assert_eq!(find_from_query("a b@x.org"), "from:\"a b@x.org\"");
    }
}

impl Shell {
    // ---------------- the HTML view ----------------

    /// The view, made on first use. False: there is none here (the text shows).
    pub(super) fn web_ok(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        if self.web.is_none() && self.rx.web_error.is_none() {
            #[cfg(windows)]
            if self.start_reader_layer(cx, 0) { return false; }
            // On Linux without an available system child webview (Servo-only builds or Wayland),
            // Servo's off-thread startup is transient: show plain text while it initializes and
            // never record "initializing" as a permanent `web_error` (SL-10).
            #[cfg(all(target_os = "linux", feature = "servo-reader"))]
            if webview::servo_pages() && !webview::servo_ready() {
                webview::servo::warm_up();
                let has_system_web = cfg!(feature = "linux-web") && cx.child_window_capabilities().embedding;
                if !has_system_web && webview::servo_starting() {
                    return false;
                }
            }
            match MailWeb::create(cx) {
                // a new page knows nothing of the conversation or its scroll: told again (M3)
                Ok(w) => {
                    self.rx.web_gen = w.reader_gen();
                    self.web = Some(w);
                    self.rx.shell_ready = false;
                    self.rx.cards.main_page_replaced();
                }
                Err(e) => {
                    // the reader says "no HTML view on this system"; the line says what went wrong,
                    // so the failure is not taken for a mail without formatting
                    self.status = web_start_failed(&e);
                    self.rx.web_error = Some(e);
                }
            }
        }
        self.web.is_some()
    }

    /// Main reader and card pages share one in-flight startup. The text stays
    /// usable until the page is ready. Files and the windowed accessibility path
    /// still use their own builders.
    #[cfg(windows)]
    pub(super) fn start_reader_layer(&mut self, cx: &mut Cx<'_, Msg>, tag: u32) -> bool {
        use webview::win_layer;
        if !win_layer::wanted() { return false; }
        // Only skip async WebView2 startup once Servo is actually ready; while Servo is still
        // initializing off-thread, warm it up and let WebView2 start asynchronously (SL-09).
        #[cfg(feature = "servo-reader")]
        if webview::servo_pages() {
            if webview::servo_ready() && !webview::servo::at_capacity() { return false; }
            webview::servo::warm_up();
        }
        let can = cx.layer_capabilities();
        if !can.embedding || !can.system { return false; }
        if self.rx.web_start.is_some() || self.rx.web_start_held { return true; }
        let bg = webview::rgb_of(&crate::mailview::reader_bg());
        match win_layer::LayerStartup::start(cx, bg) {
            Ok(startup) => {
                self.rx.web_start = Some((tag, startup));
                self.rx.web_start_waits = 0;
                self.timers.arm_in(Timer::WebStart, cx.now(), web_start_wait());
            }
            Err(error) => self.reader_web_start_failed(tag, error),
        }
        true
    }

    #[cfg(windows)]
    pub(crate) fn reader_web_start_wake(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some((tag, startup)) = self.rx.web_start.as_mut() else { return };
        let tag = *tag;
        let result = match startup.poll() {
            Ok(None) => return,
            Ok(Some(ready)) if webview::win_layer::wanted() => MailWeb::from_ready(cx, tag, ready),
            Ok(Some(_)) => Err("The window changed its HTML view while the page was starting.".into()),
            Err(error) => Err(error),
        };
        self.rx.web_start = None;
        self.timers.cancel(Timer::WebStart);
        if result.is_ok() {
            // a start that was slow said so: that line goes once the view is there, and starts
            // given up before it no longer count against a later one
            self.status.clear_answered(SLOW_WEB_START, 0);
            self.rx.web_start_dropped = 0;
        }
        match result {
            Ok(web) if tag == 0 => {
                self.rx.web_gen = web.reader_gen();
                self.web = Some(web);
                self.rx.shell_ready = false;
                self.rx.cards.main_page_replaced();
            }
            Ok(web) if self.reader.conv.is_some() => { self.install_card_web(tag, web); }
            Ok(web) => web.forget(cx),
            Err(error) => self.reader_web_start_failed(tag, error),
        }
        self.reader_resume_html(cx);
    }

    /// `Timer::WebStart` ran out: WebView2 has not finished starting. A slow start (a cold boot,
    /// a slow disk, antivirus reading the runtime) is waited for while the message shows as text,
    /// and the page takes over when it is ready (`reader_web_start_wake`). A start that never
    /// finishes is given up and tried again with the next message opened; only after
    /// `WEB_START_TRIES` such starts does the text stay for the session.
    #[cfg(windows)]
    pub(super) fn reader_web_start_timeout(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some((tag, _)) = self.rx.web_start.as_ref() else { return };
        let tag = *tag;
        self.rx.web_start_waits += 1;
        match slow_web_start(self.rx.web_start_waits, self.rx.web_start_dropped) {
            SlowWebStart::Wait => {
                webview::win_layer::trace_start("slow", &format!("still starting after {} waits", self.rx.web_start_waits));
                // (a line about something that went wrong stays)
                if self.rx.web_start_waits == 1 && tag == 0 && !self.status.is_problem() {
                    self.status = "The HTML view is slow to start. Messages show as text until it is ready."
                        .as_info().tied(SLOW_WEB_START, 0);
                }
                self.timers.arm_in(Timer::WebStart, cx.now(), web_start_wait());
                // the line shows, and conversation cards go to their text (`cards_web_ok`)
                cx.request_redraw_all();
            }
            SlowWebStart::Drop => {
                webview::win_layer::trace_start("dropped", "not ready; tried again with the next message");
                self.rx.web_start = None;
                self.rx.web_start_dropped += 1;
                self.rx.web_start_held = true;
                if self.status.clear_answered(SLOW_WEB_START, 0) {
                    self.status = "The HTML view did not start. Messages show as text; it tries again with the next message you open."
                        .as_info().tied(SLOW_WEB_START, 0);
                }
                cx.request_redraw_all();
            }
            SlowWebStart::Fail => {
                self.rx.web_start = None;
                self.status.clear_answered(SLOW_WEB_START, 0);
                self.reader_web_start_failed(tag, "WebView2 did not finish starting.".into());
                self.reader_resume_html(cx);
            }
        }
    }

    #[cfg(any(windows, feature = "servo-reader"))]
    pub(super) fn reader_resume_html(&mut self, cx: &mut Cx<'_, Msg>) {
        // Make the page for the message currently open, even if selection changed during startup.
        if self.reader.is_ready() && crate::current_state().is_some_and(|(html, ..)| html) && !self.reader.html {
            self.reader.html = self.web_ok(cx);
            if self.reader.html { self.show_page(); }
        }
        cx.request_redraw_all();
    }

    #[cfg(windows)]
    fn reader_web_start_failed(&mut self, tag: u32, error: String) {
        webview::win_layer::trace_start("failed", &error);
        if tag == 0 {
            self.status = web_start_failed(&error);
            self.rx.web_error = Some(error);
        } else {
            self.card_web_start_failed(error);
        }
    }

    /// A page's event while an account change runs: what a page may do then is nothing, except
    /// that Escape cancels the change. True when the event is spent.
    pub(super) fn page_event_in_switch(&mut self, cx: &mut Cx<'_, Msg>, ev: &WebEvent) -> bool {
        match switch_gate(self.account_transition_active(), ev) {
            SwitchGate::Pass => false,
            SwitchGate::Drop => true,
            SwitchGate::Cancel => { self.cancel_account_transition(cx); true }
        }
    }

    /// What the view said, filtered by the emitting reader's generation (SL-16): queued
    /// callbacks from a retired reader are dropped instead of mutating the active reader.
    #[cfg(any(windows, target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader"))))]
    pub(crate) fn web_event_for(&mut self, cx: &mut Cx<'_, Msg>, reader_gen: u64, ev: WebEvent) {
        if !web_event_accepts_gen(self.rx.web_gen, reader_gen) { return; }
        self.web_event(cx, ev);
    }

    /// What the view said.
    pub(crate) fn web_event(&mut self, cx: &mut Cx<'_, Msg>, ev: WebEvent) {
        if ev.is_user_input() && self.ai_cancel_link_check() { cx.request_redraw_all(); }
        if self.page_event_in_switch(cx, &ev) { return; }
        if matches!(ev, WebEvent::Key { .. } | WebEvent::Body(_)) && !self.reader_shown() { return; }
        if ev.blocked_by_code_preview(self.rx.code.is_some()) { return; }
        if matches!(&ev, WebEvent::Link(_) | WebEvent::RiskyLink(..) | WebEvent::CopyCode(..))
            && (self.rx.covered || self.popups().any() || self.files_has_preview() || self.body_page_slot(&crate::ui::body_menu::BodyPage::Reader).is_none()
                // layers: the page is never covered, so a dialog over it refuses its links itself
                || (webview::layers_active() && self.modal_open())) { return; }
        if matches!(ev, WebEvent::Input | WebEvent::Body(_)) && self.page_took_pointer(cx) { return; }
        match ev {
            WebEvent::Input | WebEvent::FileNavigationFailed(_) => {}
            WebEvent::Engaged(n) => {
                if n == self.rx.seq && n == self.rx.revealed {
                    self.engage_reader();
                }
            }
            WebEvent::Anchor(n, y) => {
                if n == self.rx.seq && n == self.rx.revealed {
                    if let Some(main) = self.reader.conv.as_ref().map(|c| c.main) {
                        if matches!(
                            self.reader.conv_anchor,
                            Some(rp::ConvAnchor::CardBodyFrac { card, .. } | rp::ConvAnchor::CardDomY { card, .. }) if card == main
                        ) {
                            self.reader.conv_anchor = Some(rp::ConvAnchor::CardDomY { card: main, y });
                            cx.request_redraw_all();
                        }
                    }
                }
            }
            WebEvent::Shell => {
                // a new shell holds no page of the one before, and holds nothing back
                self.rx.kept.clear();
                self.end_front();
                self.rx.shell_ready = true;
                if let Some(w) = self.web.as_mut() {
                    w.shell_loaded();
                    // WebView2 paints a kept page only while it draws it (`stow` in the shell)
                    if cfg!(windows) && !w.is_servo() { w.script("window.__bb.keepPaint(true)"); }
                    // Servo keeps only pages made ahead (`keepShown` in the shell)
                    let servo = w.is_servo();
                    if servo { w.script("window.__bb.keepShown(false)"); }
                    self.rx.kept.set_keep_shown(!servo);
                }
                // the view may go on screen now (`place_web`)
                cx.request_redraw_all();
            }
            // a page in new theme colours swaps in at once: the window's colours change with it
            // another message shows at once, in one frame (the reader's ground or skeleton before it);
            // the same message shown again fades in over itself
            WebEvent::Ready(n) => { crate::ui::framerec::stage(|| format!("ready {n}")); let fade = cx.anim().animates() && self.rx.theme_hold.is_none() && !self.reader.web_fresh; if let Some(w) = self.web.as_mut() { w.reveal(n, fade); } }
            WebEvent::Revealed(n) => {
                if n == self.rx.seq && self.rx.revealed != n { crate::ui::framerec::stage(|| format!("revealed {n}")); }
                if n == self.rx.seq {
                    self.rx.revealed = n;
                    self.rx.kept.revealed();
                    // the reader is quiet a moment after: the neighbours' pages are made ahead
                    self.timers.arm(Timer::PrepAhead, cx.now());
                    // shown before its limit: no wake for it
                    self.timers.cancel(Timer::PageHold);
                    if let Some((_, row)) = self.rx.page_next.take().filter(|(k, _)| *k == n) { self.rx.page_on = Some(row); }
                    // the activation of a message whose page was not confirmed at its open: only
                    // that open's own page, the message still open
                    if let Some(h) = self.rx.held.take() {
                        if h.seq == n && self.reader.guard.is_open(&h.id) { self.held_activation(cx, h); }
                    }
                    self.reader.web_waiting = false;
                    self.reader.web_fresh = false;
                    self.end_theme_hold(cx);
                    cx.request_redraw_all();
                }
            }
            WebEvent::Key { name: KeyName::F(6), mods, .. } => {
                self.focus.focus(Fid::Reader);
                self.rx.web_focus = false;
                if !self.background {
                    let web = self.body.key_card.as_deref().and_then(|id| self.card_page_web(id)).or(self.web.as_ref());
                    if let Some(w) = web { w.focus(false); }
                    #[cfg(target_os = "linux")]
                    cx.window().focus_window();
                }
                self.focus_next_pane(cx, mods.shift);
            }
            WebEvent::Key { name, mods, repeat } => {
                let press = replay_web_key_press(name, mods, repeat);
                self.focus.focus(Fid::Reader);
                self.run_with_web_key_replay(|sh| {
                    sh.event(cx, Event::Key(press));
                });
                #[cfg(feature = "servo-reader")]
                if self.focus.focused() != Some(Fid::Reader) || !self.reader_shown() || self.composer.is_some() {
                    self.blur_servo_pages();
                }
            }
            WebEvent::Link(url) => { self.engage_reader(); self.follow_link(cx, &url); }
            WebEvent::RiskyLink(url, text) => { self.engage_reader(); self.follow_checked_link(cx, &url, &text, crate::mailview::links_off()); }
            WebEvent::Body(hit) => { self.engage_reader(); self.body_hit(cx, crate::ui::body_menu::BodyPage::Reader, hit); }
            WebEvent::CopyCode(n, text, why) => {
                if n == self.rx.seq && n == self.rx.revealed && self.reader.html && !self.rx.covered && self.reader.is_ready() {
                    self.engage_reader();
                    self.copy_code_block(cx, text, &why, None);
                }
            }
            // a conversation's page passes the wheel on: the pane scrolls
            WebEvent::Wheel(dy) => { if self.reader.wheel(0.0, -dy) { self.engage_reader(); cx.request_redraw_all(); } }
            WebEvent::Height(..) | WebEvent::Selection(..) => {}
            WebEvent::Prepped(pid, h, wide) => match preload::demo_prep_delay() {
                Some(d) => { std::thread::spawn(move || { std::thread::sleep(d); post::hop(move |sh, cx| sh.page_prepped(cx, pid, h, wide)); }); }
                None => self.page_prepped(cx, pid, h, wide),
            },
            WebEvent::Fronted(pid, ok) => self.page_fronted(cx, pid, ok),
            // the kept frame of the message on screen could not come back: its page is made again
            WebEvent::Unfronted => { if self.reader.html && self.reader.is_ready() && self.rx.pending_open.is_none() { self.rx.page_on = None; self.show_page(); cx.request_redraw_all(); } }
            // the view had no such page: the open message's page is sent whole, as a new one
            WebEvent::Miss(n) => {
                if n == self.rx.seq {
                    crate::ui::framerec::stage(|| format!("miss {n}"));
                    self.rx.kept.clear();
                    if self.reader.html && self.reader.is_ready() { self.show_page(); }
                    cx.request_redraw_all();
                }
            }
            WebEvent::Preview(n, res) => {
                let Some((want, purpose)) = self.rx.preview else { return };
                if want != n { return; }
                self.rx.preview = None;
                match res.ok().and_then(|png| image::load_from_memory(&png).ok()).map(|i| i.to_rgba8()) {
                    Some(img) => {
                        self.reader.still = Some((img.width(), img.height(), img.into_raw()));
                        self.reader.show_still = true;
                        if purpose == Purpose::Cover { self.rx.capture = "CapturePreview (WebView2's own picture; capture_child gave none)".into(); }
                    }
                    None => self.rx.capture = "no picture: CapturePreview failed".into(),
                }
                if purpose == Purpose::Shot && !self.card_shots_pending() {
                    self.shots.append(&mut self.rx.shots);
                    if !self.timers.is_armed(Timer::Shot) { self.timers.arm(Timer::Shot, cx.now()); }
                }
                cx.request_redraw_all();
            }
        }
    }

    /// Runs `f` with `rx.web_key_replay` set so `Shell::servo_keys` lets a replayed
    /// `WebEvent::Key` flow straight to the window's shortcut handling instead of bouncing
    /// back into the Servo page.
    pub(super) fn run_with_web_key_replay<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = std::mem::replace(&mut self.rx.web_key_replay, true);
        let out = f(self);
        self.rx.web_key_replay = prev;
        out
    }

    /// The click-time link policy: the browser, the composer, or nothing (links off).
    fn follow_link(&mut self, cx: &mut Cx<'_, Msg>, url: &str) {
        self.follow_link_with(cx, url, crate::mailview::links_off());
    }

    /// [`Self::follow_link`] for a page whose links are `off` or not (a conversation card's page
    /// has its own message's state).
    pub(super) fn follow_link_with(&mut self, cx: &mut Cx<'_, Msg>, url: &str, off: bool) {
        match webview::link_action(url, off) {
            LinkAct::Browser(u) if self.demo => {
                self.rx.links.push(format!("browser {u}"));
                self.status = format!("Demo: this would open in the browser: {u}").into();
            }
            LinkAct::Browser(u) => { self.rx.links.push(format!("browser {u}")); crate::oauth::open_browser(&u); }
            LinkAct::Compose(u) => {
                self.rx.links.push(format!("compose {u}"));
                self.choose_protocol(cx, u);
            }
            LinkAct::Calendar(u) => self.choose_protocol(cx, u),
            LinkAct::Refuse => {
                self.rx.links.push(format!("refused {url}"));
                if off { self.status = "The links of this message are turned off.".as_warning(); }
            }
        }
        cx.request_redraw_all();
    }

    /// A web link the page found worth a question: one that could deceive (`link_warning`) asks
    /// "Open anyway?" first, naming its real host; any other goes as a click does.
    pub(super) fn follow_checked_link(&mut self, cx: &mut Cx<'_, Msg>, url: &str, text: &str, off: bool) {
        let warning = if off { None } else { webview::link_warning(url, text) };
        let Some((host, why)) = warning else { return self.follow_link_with(cx, url, off) };
        self.rx.links.push(format!("asked {url}"));
        self.rx.last = format!("asked: link {host}");
        let msg = self.reader.guard.current().unwrap_or("").to_string();
        self.rx.risky = Some(RiskyAsk { msg, att: None, name: host, at: cx.now(), on_open: false, link: Some((url.to_string(), why)) });
        self.timers.arm(Timer::Risky, cx.now());
        cx.request_redraw_all();
    }

    pub(super) fn follow_assistant_link(&mut self, cx: &mut Cx<'_, Msg>, url: &str, off: bool) {
        self.follow_link_with(cx, url, off);
        if off { self.status = "Links are off because this chat read flagged mail.".as_warning(); }
    }

    /// Shows the open body (`main.rs current_page`: sanitised, its CSP, remote content by the
    /// policy) in the view.
    pub(super) fn show_page(&mut self) {
        let t0 = std::time::Instant::now();
        // the page an open from the cache made for this very message (`defer_open`), else made now
        // (made with what the open decided: remote content and links as the message has them now)
        let state = crate::current_state();
        let made = self.rx.page_made.take().filter(|p| self.rx.shown_row.as_ref() == Some(&p.key.row)
            && state.is_some_and(|(_, _, allow, links_off)| allow == p.allow && links_off == p.links_off));
        let (html, script, bg, key) = match made {
            Some(p) => (p.html, p.script, p.bg, Some(p.key)),
            None => {
                let Some((html, script, bg)) = crate::current_page(&settings::snapshot(), self.reader.flip_light) else { return };
                (html, script, bg, None)
            }
        };
        let built = t0.elapsed();
        self.page_show_keyed(&html, script, &bg, false, key);
        crate::ui::framerec::stage(|| format!("show {} page {:.1} ms send {:.1} ms {} bytes", self.rx.seq, built.as_secs_f64() * 1000.0, (t0.elapsed() - built).as_secs_f64() * 1000.0, html.len()));
    }

    /// Loads the open message's page. The message the page shows now stays under it only when
    /// it is this same message (shown again: images, a conversation's fill; `keep`: new colours, at
    /// its scroll position). Another message goes from view at once, and the page itself is kept
    /// out of view until the new one is laid out (`page_held`): the reader's own ground shows,
    /// then its skeleton if that takes `SHOW_AFTER`, and the new message fades in from the ground.
    pub(super) fn page_show(&mut self, html: &str, script: bool, bg: &str, keep: bool) {
        self.page_show_keyed(html, script, bg, keep, None);
    }

    /// [`Self::page_show`], with the page's key when it is known already (`webview::warm`).
    fn page_show_keyed(&mut self, html: &str, script: bool, bg: &str, keep: bool, key: Option<webview::warm::Key>) {
        if self.web.is_none() { return; }
        self.kept_view_check();
        let still = self.kept_rows_still_cached();
        let layout = self.view_layout();
        let fronted = self.rx.fronted.as_ref().is_some_and(|f| self.rx.shown_row.as_ref() == Some(f));
        // leaving a conversation: the page stops scrolling with the reader before it shows
        if self.reader.conv.is_none() { if let Some(w) = self.web.as_mut() { w.conv(false); } }
        let Some(w) = self.web.as_mut() else { return };
        let row = self.rx.shown_row.clone();
        // another message's page not yet revealed: the frame on screen may be its, never kept under
        if self.rx.page_next.as_ref().is_some_and(|(_, r)| Some(r) != row.as_ref()) { self.rx.page_on = None; }
        let mut under = match webview::Under::of(self.rx.page_on.as_deref(), row.as_deref()) {
            webview::Under::Same if keep => webview::Under::Keep,
            u => u,
        };
        // the pages the view keeps (`webview::warm`): this one may be one of them, and the one on
        // screen is kept once it leaves
        let gen = crate::bodycache::generation();
        self.rx.kept.generation(gen);
        let key = row.as_deref().map(|r| key.filter(|k| k.row == r).unwrap_or_else(|| webview::warm::Key::of(r, html, script, bg, &crate::search_ui::body_terms())));
        let measure = webview::page_height().map(|h| (h, webview::page_wide()));
        // (the page leaving is kept only while its message is still in the body cache)
        let (plan, _) = self.rx.kept.show(key, measure, layout, &still);
        self.rx.kept.sweep(&still);
        let mut kept = self.rx.kept.kept();
        // (a page swapped in stays until the swap took it: the shell drops what is not kept)
        if let Some(webview::warm::Plan::Swap { pid, .. }) = plan { kept.push(pid); }
        w.script(&format!("window.__bb.retain({})", json!(kept)));
        let mut swapped = None;
        if let Some(webview::warm::Plan::Swap { pid, ready, measure }) = plan {
            under = webview::Under::SwapIn(pid);
            if ready { swapped = Some(measure); }
        }
        // a kept page laid out is swapped in by its number: its document is not sent again (should
        // the view not have it after all, `miss` sends it, `WebEvent::Miss`)
        let sent = if swapped.is_some() { webview::kept_stub(crate::mailview::page_allows_remote(html)) } else { html };
        self.rx.seq = w.show_under(sent, script, bg, under);
        if let Some(webview::warm::Plan::Build { pid }) = plan { w.script(&format!("window.__bb.tag({pid})")); }
        // a kept page laid out swaps in at once: the slot takes its size now, nothing is held
        if let Some(Some((h, wide))) = swapped { webview::premeasure(self.rx.seq, h, wide); }
        crate::ui::framerec::stage(|| format!("page {} {}", self.rx.seq, match plan { Some(webview::warm::Plan::Swap { ready: true, .. }) => "swap", Some(webview::warm::Plan::Swap { .. }) => "adopt", _ => "build" }));
        self.rx.page_next = row.map(|r| (self.rx.seq, r));
        let since = std::time::Instant::now();
        self.rx.page_since = Some(since);
        self.rx.page_asked = Some(webview::rgb_of(bg));
        self.reader.web_waiting = true;
        self.reader.web_fresh = matches!(under, webview::Under::Ground) || (matches!(under, webview::Under::SwapIn(_)) && swapped.is_none());
        // its page is on screen already (`front_pending`): it counts as shown from this frame, the
        // frame that draws its header, and Servo's held frames come with it
        if fronted && swapped.is_some() {
            if let Some((_, r)) = self.rx.page_next.as_ref() { self.rx.page_on = Some(r.clone()); }
            self.rx.unfreeze = true;
        }
        arm_page_hold(&mut self.timers, self.reader.web_fresh, since);
    }

    /// Whether the kept page of a row may stay: its message is still in the body cache (the demo
    /// keeps all of its own).
    fn kept_rows_still_cached(&self) -> impl Fn(&str) -> bool + use<> {
        let clients: Option<HashMap<String, String>> = match &self.session {
            Session::Live { .. } => Some(self.rx.kept.rows().into_iter()
                .filter_map(|row| self.row_client(&row).map(|c| (row, c.account_scope()))).collect()),
            _ => None,
        };
        move |row: &str| match &clients {
            None => true,
            Some(c) => c.get(row).is_some_and(|acct| crate::bodycache::with(|b| b.contains(acct, row))),
        }
    }

    // ---------------- switching from the cache ----------------

    /// Opening `id` waits for its page when everything it shows is cached and a message's page
    /// is on screen: the page is made out of view (`webview::warm`, the shell's `prep`) while the
    /// message on screen stays, header and page. Once it is laid out it goes on screen first
    /// (`__bb.front`), and once a frame with it has been drawn (`fronted`) the reader's own part,
    /// the header, follows (`commit_pending_open`): Servo's frames are held back meanwhile and the
    /// two show in one frame. A key acting on the message, an automation command or the wait's
    /// limit (`Timer::OpenHold`, `PAGE_HOLD_MAX`) open it at once; another open, a selection that
    /// no longer asks for it, the reader closing or leaving Mail give it up. True when the open
    /// waits.
    pub(super) fn defer_open(&mut self, cx: &mut Cx<'_, Msg>, id: &str, may_mark_read: bool, may_send_receipt: bool, mode: OpenMode) -> bool {
        self.kept_view_check();
        // asked for again while it waits (the selection reported again): it keeps waiting
        if self.rx.pending_open.as_ref().is_some_and(|p| p.id == id) { return true; }
        self.drop_pending_open();
        if !self.can_defer_open(id) { return false; }
        let Some(inst) = self.instant_page(id, mode) else { return false };
        let remote = crate::mailview::page_allows_remote(&inst.page.html);
        // Servo: a page whose remote content would open the view's gate reloads the whole view,
        // and one that blocks it must not lay out where the gate is open (SL-03): the gate as the
        // view itself has it decides
        if !may_stage(self.web.as_ref().and_then(MailWeb::remote_gate), remote, true) { return false; }
        let ready = self.rx.kept.ready(&inst.page.key);
        let Some(pid) = ready.or_else(|| self.prep_page(&inst.page, true)) else { return false };
        crate::ui::framerec::stage(|| format!("{} {id} {pid}", if ready.is_some() { "kept" } else { "prep" }));
        if ready.is_some() { self.rx.switch_counts.0 += 1; }
        let selected = self.mlist.single().is_some_and(|m| m.id == id);
        self.rx.pending_open = Some(PendingOpen { id: id.to_string(), pid, may_mark_read, may_send_receipt, mode, body: inst.body, page: inst.page, fronted: false, confirmed: false, selected });
        self.timers.arm_in(Timer::OpenHold, cx.now(), PAGE_HOLD_MAX);
        if ready.is_some() { self.front_pending(cx); }
        // the neighbours are warmed now, as an open does at the click
        self.prefetch_bodies(id, &[]);
        cx.request_redraw_all();
        true
    }

    /// The screen a switch can wait on: another message open and shown, its page on screen.
    fn can_defer_open(&self, id: &str) -> bool {
        // (a conversation's page scrolls with the reader: its place would carry over)
        self.reader.conv.is_none() && !self.composer_in_main() && self.reader.guard.current().is_some_and(|c| c != id)
            && self.reader.is_ready() && self.reader.html && !self.reader.source_mode
            && self.rx.shown_row.is_some() && self.rx.page_on == self.rx.shown_row && self.rx.revealed == self.rx.seq
            && self.rx.shell_ready && self.web.is_some()
            // (on screen in the frame drawn last: not a reader that comes into view with this open)
            && self.rx.place == Some(Place::Shown)
            && self.view == RailItem::Mail && self.reader_shown() && !self.account_transition_active()
            && self.rx.theme_hold.is_none() && self.rx.code.is_none() && self.rx.source_on_open.is_none()
    }

    /// Message `id` as an open from the cache shows it, with its page: None when anything of it
    /// is not cached, or it opens otherwise (a draft in the composer, a conversation's cards, a
    /// message with no HTML).
    pub(super) fn instant_page(&mut self, id: &str, mode: OpenMode) -> Option<InstantPage> {
        let body = self.instant_body(id, mode)?;
        // a conversation opens with its cards (their pages are made then)
        if self.conv_visible(id, &body.thread).0.len() >= 2 { return None; }
        let carried = self.rx.carry.as_deref() == Some(id);
        // the policy of this message's own row and login, as its open decides it
        let (html, script, bg, allow, links_off) = crate::page_for_open(&body.m, (*body.prepared).clone(), carried, id, body.client.as_deref(), &settings::snapshot())?;
        let key = webview::warm::Key::of(id, &html, script, &bg, &crate::search_ui::body_terms());
        Some(InstantPage { page: PageMade { html, script, bg, key, allow, links_off }, body })
    }

    /// Message `id` as the cache holds it for an open (no request, no wait), or None (not all of
    /// it is cached, or it opens in the composer).
    pub(super) fn instant_body(&mut self, id: &str, mode: OpenMode) -> Option<InstantBody> {
        if id == demo::LONG_ID { return None; }
        let (m, thread, prepared, client) = match &self.session {
            Session::Demo { .. } => {
                let lat = preload::demo_latency();
                if !lat.is_zero() && !demo_opened().lock().is_ok_and(|s| s.contains(id)) { return None; }
                let (m, thread) = self.demo_open_body(id)?;
                let prepared = self.demo_prepared(id, &m);
                (m, thread, prepared, None)
            }
            Session::Live { .. } => {
                if mail::similar_thread(id).is_some() { return None; }
                let c = self.row_client(id)?;
                let want_thread = crate::msgload::threading(&settings::snapshot());
                let (m, thread, prepared) = crate::msgload::cached_for_open(&c, id, want_thread)?;
                (m, thread.map(|t| t.as_ref().clone()).unwrap_or_default(), prepared, Some(c))
            }
            _ => return None,
        };
        if activates_draft(mode, &m) { return None; }
        Some(InstantBody { m, thread, prepared, client })
    }

    /// The demo's body of `id` prepared once (a live account's are, on the fetch thread).
    fn demo_prepared(&mut self, id: &str, m: &Value) -> Arc<crate::Prepared> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        m["bodyValues"].to_string().hash(&mut h);
        m["htmlBody"].to_string().hash(&mut h);
        m["_tnefBody"].to_string().hash(&mut h);
        let h = h.finish();
        if let Some((_, p)) = self.rx.demo_prepared.get(id).filter(|(k, _)| *k == h) { return p.clone(); }
        let p = Arc::new(crate::prepare_message_body(m));
        if self.rx.demo_prepared.len() >= 32 { self.rx.demo_prepared.clear(); }
        self.rx.demo_prepared.insert(id.to_string(), (h, p.clone()));
        p
    }

    /// Makes `inst`'s page ahead in the view (hidden), or finds it made: its number. `stage`: the
    /// page an open waits for (made whatever its size, `warm::Pages::stage`).
    fn prep_page(&mut self, inst: &PageMade, stage: bool) -> Option<u64> {
        let w = self.web.as_ref()?;
        if let Some(pid) = self.rx.kept.ready(&inst.key) { return Some(pid); }
        let made = if stage { self.rx.kept.stage(inst.key.clone()) } else { self.rx.kept.prep(inst.key.clone()) };
        let (pid, kept) = match made {
            Some(made) => made,
            // laying out already (made ahead, not ready yet)
            None => return self.rx.kept.pid_of(&inst.key),
        };
        let page = webview::engine_page(&inst.html, w.is_servo());
        w.script(&format!("window.__bb.retain({})", json!(kept)));
        w.script(&format!("window.__bb.prep({pid},{},{},{},{})", json!(page.as_ref()), json!(inst.bg),
            json!(crate::mailview::mail_sandbox(inst.script)), json!(crate::search_ui::body_terms())));
        Some(pid)
    }

    /// Whether the waiting open is still what the window asks for: Mail on screen with its reader,
    /// no account change, no composer over the reader, and (asked for by the list) still the row
    /// selected. One that is not never opens, its page on screen already or not.
    pub(super) fn pending_wanted(&self) -> bool {
        let Some(p) = self.rx.pending_open.as_ref() else { return false };
        !self.account_transition_active() && self.view == RailItem::Mail && self.reader_shown() && !self.composer_in_main()
            && (!p.selected || self.mlist.single().is_some_and(|m| m.id == p.id))
    }

    /// The activation of an open whose page was not confirmed (`HeldOpen`): now that its page
    /// shows, its mark as read and its read receipt.
    fn held_activation(&mut self, cx: &mut Cx<'_, Msg>, h: HeldOpen) {
        if let Some(plan) = h.plan { self.mark_when_shown(cx, &h.id, plan); }
        if h.receipt {
            if let (Some(c), Some(m)) = (self.row_client(&h.id), self.rx.msg.clone()) {
                if let Some(f) = crate::reader::auto_receipt_followup(c, &m, &h.id, &settings::snapshot()) {
                    self.followup(f);
                    self.refresh_banners();
                }
            }
        }
    }

    /// A held activation never follows: the open ended, was replaced, or was marked by hand.
    pub(super) fn drop_held_activation(&mut self) { self.rx.held = None; }

    /// Input that opens a waiting message first: a key acting on a message (`key_acts_on_message`;
    /// typed text never: a key's text follows its key event, which decided already).
    pub(super) fn opens_pending(&self, event: &Event) -> bool {
        let Event::Key(k) = event else { return false };
        if self.rx.pending_open.is_none() { return false; }
        // with the context the key's own handler resolves it in: the second key of a `g`
        // sequence goes to a folder, never acts on the message
        let g_pending = self.go_armed.is_some_and(|t| t.elapsed() < crate::shortcuts::GO_TO_SEQUENCE);
        key_acts_on_message(k, crate::shortcuts::Ctx { has_mail: true, g_pending, ..self.key_ctx() })
    }

    /// The waiting message as the cache holds it now (keywords and folders as they are), and
    /// whether the page made for it may still show: the same prepared body, and the same verdicts
    /// on remote content and links for the message as it is now. None: no longer cached.
    fn pending_fresh(&mut self) -> Option<(InstantBody, bool)> {
        let (id, mode, prepared, allow, links_off) = {
            let p = self.rx.pending_open.as_ref()?;
            (p.id.clone(), p.mode, p.body.prepared.clone(), p.page.allow, p.page.links_off)
        };
        let fresh = self.instant_body(&id, mode)?;
        let carried = self.rx.carry.as_deref() == Some(id.as_str());
        let reuse = Arc::ptr_eq(&fresh.prepared, &prepared)
            && crate::allow_remote_for(&fresh.m, &id, fresh.client.as_deref()) == allow
            && actions::links_off_at_open(&fresh.m, carried) == links_off;
        Some((fresh, reuse))
    }

    /// The page the waiting open asked for, laid out, goes on screen ahead of the header
    /// (`__bb.front`); Servo's frames are held back until the header follows. An open no longer
    /// wanted is given up first, and one whose message changed meanwhile (its links or remote
    /// content decided otherwise now) opens at once with its page made afresh.
    fn front_pending(&mut self, cx: &mut Cx<'_, Msg>) {
        if !self.rx.pending_open.as_ref().is_some_and(|p| !p.fronted) { return; }
        if !self.pending_wanted() { return self.drop_pending_open(); }
        if !self.pending_fresh().is_some_and(|(_, reuse)| reuse) { return self.flush_pending_open(cx); }
        let Some(p) = self.rx.pending_open.as_mut() else { return };
        p.fronted = true;
        let pid = p.pid;
        let Some(w) = self.web.as_ref() else { return };
        // the page on screen is kept (as the shell retires it now), the one coming in too
        let mut keep = self.rx.kept.kept();
        keep.extend(self.rx.kept.cur_pid());
        w.script(&format!("window.__bb.retain({})", json!(keep)));
        if w.holds_frames() { w.freeze(true); self.rx.frozen = true; }
        // nothing waits on the page for long: past this, the open goes on or is given up
        self.timers.arm_in(Timer::FrontWatch, cx.now(), FRONT_WAIT_MAX);
        crate::ui::framerec::stage(|| format!("front {pid}"));
        w.script(&format!("window.__bb.front({pid})"));
    }

    /// The page went on screen (`fronted`): the message opens, its header in the next frame.
    fn page_fronted(&mut self, cx: &mut Cx<'_, Msg>, pid: u64, ok: bool) {
        crate::ui::framerec::stage(|| format!("fronted {pid} {ok}"));
        if !self.rx.pending_open.as_ref().is_some_and(|p| p.pid == pid) { return; }
        let holds = self.web.as_ref().is_some_and(MailWeb::holds_frames);
        match after_fronted(ok, holds) {
            Fronted::Failed => {
                // nothing changed in the view, and the page is not to be swapped in again: it opens
                // as one whose page is still to be made
                if let Some(p) = self.rx.pending_open.as_mut() { p.fronted = false; }
                self.rx.kept.forget(pid);
                self.end_front();
                self.commit_pending_open(cx);
            }
            // a frame drawn from now on carries the page: one is asked for (one drawn before this
            // acknowledgement may be the page before's), it comes held back (`servo_frame_held`),
            // or the watch gives up on it (`Timer::FrontWatch`)
            Fronted::AwaitFrame => {
                if let Some(w) = self.web.as_ref() { w.mark_frames(); w.script("window.__bb.repaint()"); }
                self.rx.await_frame = Some(pid);
            }
            Fronted::Commit => {
                if let Some(p) = self.rx.pending_open.as_mut() { p.confirmed = true; }
                self.commit_pending_open(cx);
            }
        }
    }

    /// Servo's first frame held back since the page was acknowledged on screen: the message opens
    /// with it.
    pub(crate) fn servo_frame_held(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(pid) = self.rx.await_frame.take() else { return };
        if !self.rx.pending_open.as_ref().is_some_and(|p| p.pid == pid) { return; }
        if let Some(p) = self.rx.pending_open.as_mut() { p.confirmed = true; }
        self.commit_pending_open(cx);
    }

    /// The watch on a page asked on screen ahead of its header: its acknowledgement or its frame
    /// never came (a renderer slower than `FRONT_WAIT_MAX`). The open goes on if still wanted, but
    /// as one whose page is not known to be on screen: the page counts as shown, and the mark as
    /// read starts, only once the view reports it shown (`WebEvent::Revealed`). Servo's frames are
    /// let out with the frame that draws the header.
    pub(super) fn front_watch_fired(&mut self, cx: &mut Cx<'_, Msg>) {
        crate::ui::framerec::stage(|| "front watch".into());
        self.rx.front_watches += 1;
        if self.rx.pending_open.as_ref().is_some_and(|p| p.fronted) {
            if let Some(p) = self.rx.pending_open.as_mut() { p.confirmed = false; }
            self.rx.commit_timeout = true;
            self.commit_pending_open(cx);
            self.rx.commit_timeout = false;
        }
        if !self.rx.unfreeze { self.end_front(); }
    }

    /// Whatever a page put on screen ahead of its header held: the wait for Servo's frame, the
    /// watch, and Servo's frames themselves (the newest shows now).
    pub(super) fn end_front(&mut self) { self.end_front_showing(true); }

    /// [`Self::end_front`]; `show`: the frame held back last shows now (false: it is dropped, the
    /// page it shows is no longer the one to come).
    fn end_front_showing(&mut self, show: bool) {
        self.rx.await_frame = None;
        self.timers.cancel(Timer::FrontWatch);
        self.rx.unfreeze = false;
        if std::mem::take(&mut self.rx.frozen) {
            if let Some(w) = self.web.as_ref() { if show { w.freeze(false); } else { w.thaw_dropping(); } }
        }
    }

    /// The waiting message opens now, laid out or not, with the message as the cache holds it now
    /// (its page reused only when it may still show, `pending_fresh`); given up instead when it is
    /// no longer what the window asks for, its page on screen already or not.
    pub(super) fn commit_pending_open(&mut self, cx: &mut Cx<'_, Msg>) {
        let stale = self.kept_view_check();
        if self.rx.pending_open.is_none() { return; }
        if !self.pending_wanted() { return self.drop_pending_open(); }
        let fresh = self.pending_fresh();
        let Some(p) = self.rx.pending_open.take() else { return };
        self.timers.cancel(Timer::OpenHold);
        let ready = self.rx.kept.ready(&p.page.key).is_some();
        if !ready { self.rx.switch_counts.2 += 1; }
        crate::ui::framerec::stage(|| format!("commit {}", p.id));
        let reuse = fresh.as_ref().is_some_and(|(_, reuse)| *reuse) && !stale;
        if reuse { self.rx.page_made = Some(p.page); if p.fronted && p.confirmed { self.rx.fronted = Some(p.id.clone()); } }
        else { self.unstage_kept(); }
        // opened by a timeout (the watch, the wait's limit) rather than by its page shown: the
        // mark as read and the read receipt wait for that page's reveal
        let timeout = std::mem::take(&mut self.rx.commit_timeout);
        self.rx.mark_on_reveal = (p.fronted && !p.confirmed) || timeout;
        self.rx.held = self.rx.mark_on_reveal.then(|| HeldOpen { id: p.id.clone(), seq: 0, plan: None, receipt: p.may_send_receipt });
        let receipt = p.may_send_receipt && !self.rx.mark_on_reveal;
        // (a message no longer cached opens as any other, through a worker)
        self.open_message_now(cx, &p.id, p.may_mark_read, receipt, p.mode, fresh.map(|(b, _)| b));
        self.rx.fronted = None;
        if self.rx.mark_on_reveal {
            // bound to the page this open showed
            let seq = self.rx.seq;
            if let Some(h) = self.rx.held.as_mut().filter(|h| h.id == p.id) { h.seq = seq; }
        }
        self.rx.mark_on_reveal = false;
        // the page swapped in with its header: Servo's held frames show with this draw
        // (`place_web`); any other way, nothing stays held
        if self.rx.unfreeze { self.rx.await_frame = None; self.timers.cancel(Timer::FrontWatch); } else { self.end_front(); }
    }

    /// A theme change or another state that the page made for the waiting message no longer
    /// matches: the message opens now (if still wanted) with its page made afresh.
    pub(super) fn flush_pending_open(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.rx.pending_open.is_none() { return; }
        if !self.pending_wanted() { return self.drop_pending_open(); }
        let Some(p) = self.rx.pending_open.take() else { return };
        self.timers.cancel(Timer::OpenHold);
        self.unstage_kept();
        self.end_front();
        let fresh = self.instant_body(&p.id, p.mode);
        self.open_message_now(cx, &p.id, p.may_mark_read, p.may_send_receipt, p.mode, fresh);
    }

    /// The waiting message does not open (another open, a selection elsewhere, the reader closed
    /// or covered). Should its page be on screen already, the open message's page comes back: the
    /// kept frame swapped back (`__bb.unfront`), or, where none is kept, made again.
    pub(super) fn drop_pending_open(&mut self) {
        let Some(p) = self.rx.pending_open.take() else { return };
        self.timers.cancel(Timer::OpenHold);
        let mut remade = false;
        if p.fronted && self.reader.html && self.reader.is_ready() {
            let old = self.rx.kept.cur_pid();
            match (self.web.as_ref(), old) {
                (Some(w), Some(old)) if !w.is_servo() => w.script(&format!("window.__bb.unfront({},{old})", p.pid)),
                _ => {
                    // the open message's page is made again; the page that went on screen leaves
                    // the view with it (Servo keeps no page that showed): not kept, never swapped in
                    self.rx.kept.forget(p.pid);
                    self.rx.page_on = None;
                    self.show_page();
                    remade = true;
                }
            }
        }
        self.unstage_kept();
        // (a frame of the page given up, held back, never shows under the open message's header:
        // the page made again shows once laid out)
        self.end_front_showing(!remade);
    }

    /// The page an open waited for is back under the bounds (`warm::Pages::unstage`).
    fn unstage_kept(&mut self) {
        if let (Some(keep), Some(w)) = (self.rx.kept.unstage(), self.web.as_ref()) { w.script(&format!("window.__bb.retain({})", json!(keep))); }
    }

    /// The page made for an open is for that open only.
    pub(super) fn drop_page_made(&mut self) { self.rx.page_made = None; }

    /// The kept pages belong to the view that made them: a view made again (a screen reader, Servo
    /// starting or stopping) has none, and nothing waits on it. True when that happened.
    pub(super) fn kept_view_check(&mut self) -> bool {
        let gen = self.web.as_ref().map(MailWeb::reader_gen);
        if self.rx.kept_view == gen { return false; }
        self.rx.kept_view = gen;
        self.rx.kept.clear();
        // (a new view holds nothing back)
        self.rx.frozen = false;
        self.rx.await_frame = None;
        true
    }

    /// The list position of `id`, and the way the user went to it (for `prep_ahead`).
    pub(super) fn note_travel(&mut self, id: &str) {
        let Some(i) = self.mlist.index_of(id) else { return };
        let back = match self.rx.travel.0 { Some(l) if l != i => l > i, _ => self.rx.travel.1 };
        self.rx.travel = (Some(i), back);
    }

    /// A page made ahead is laid out: the message waiting for it goes on screen.
    fn page_prepped(&mut self, cx: &mut Cx<'_, Msg>, pid: u64, h: f32, wide: bool) {
        crate::ui::framerec::stage(|| format!("prepped {pid}"));
        if self.kept_view_check() { return; }
        if !self.rx.kept.prepped(pid, (h, wide), self.view_layout()) { return; }
        if self.rx.pending_open.as_ref().is_some_and(|p| p.pid == pid) {
            self.rx.switch_counts.1 += 1;
            self.front_pending(cx);
            cx.request_redraw_all();
        }
        else { self.timers.arm(Timer::PrepAhead, cx.now()); }
    }

    /// The layout the page is measured at (`warm::layout`).
    pub(super) fn view_layout(&self) -> u64 {
        webview::warm::layout(self.reader.web_slot().map_or(0.0, |r| r.w), self.rx.view_scale)
    }

    /// The open message's neighbours in the list (the way the user goes first) are made ahead,
    /// one at a time, when their bodies are cached: only pages that load nothing from the web
    /// (remote content blocked or none), so no sender learns of a message the user has not opened.
    pub(super) fn prep_ahead(&mut self, _cx: &mut Cx<'_, Msg>) {
        self.kept_view_check();
        // (tests holding pages back decide themselves which are laid out)
        if preload::demo_prep_delay().is_some() { return; }
        if self.rx.pending_open.is_some() || !self.reader.is_ready() || self.rx.revealed != self.rx.seq || !self.rx.shell_ready { return; }
        let Some(open) = self.reader.guard.current().map(String::from) else { return };
        if self.reader.conv.is_some() { return; }
        let Some(i) = self.mlist.index_of(&open) else { return };
        let back = self.rx.travel.1;
        let near = [if back { i.checked_sub(1) } else { Some(i + 1) }, if back { Some(i + 1) } else { i.checked_sub(1) }];
        let gate = self.web.as_ref().and_then(MailWeb::remote_gate);
        for j in near.into_iter().flatten() {
            let Some(id) = self.mlist.rows.get(j).map(|r| r.id.clone()) else { continue };
            let Some(inst) = self.instant_page(&id, OpenMode::Activate) else { continue };
            if self.rx.kept.has(&inst.page.key) { continue; }
            if !may_stage(gate, crate::mailview::page_allows_remote(&inst.page.html), false) { continue; }
            if let Some(pid) = self.prep_page(&inst.page, false) {
                crate::ui::framerec::stage(|| format!("ahead {id} {pid}"));
                // one at a time: the next when this one is laid out (`page_prepped`)
                return;
            }
        }
    }

    /// The switch as the automation sees it, without ending a wait (`switch-state`); `watch`
    /// starts recording the frames drawn, `frames` hands them over.
    pub(super) fn switch_state(&self) -> Value {
        json!({
            "pending": self.rx.pending_open.as_ref().map(|p| p.id.clone()),
            "open": self.reader.guard.current(),
            "shown": match &self.reader.shown { rp::Shown::Ready => "ready", rp::Shown::Loading => "loading", rp::Shown::Empty => "empty", _ => "other" },
            "page_on": self.rx.page_on, "seq": self.rx.seq, "revealed": self.rx.revealed,
            "held": self.page_held(), "kept": self.rx.kept.len(), "frozen": self.rx.frozen,
            "swaps": self.rx.switch_counts.0, "waited": self.rx.switch_counts.1, "went_on": self.rx.switch_counts.2, "watchdog": self.rx.front_watches,
            "frames": self.rx.switch_frames,
        })
    }

    /// A frame drawn while the automation watches a switch: what the reader showed in it.
    pub(super) fn note_switch_frame(&mut self) {
        if self.rx.switch_frames.is_none() { return; }
        let f = json!({
            "open": self.reader.guard.current(), "pending": self.rx.pending_open.as_ref().map(|p| p.id.clone()),
            "shown": matches!(self.reader.shown, rp::Shown::Ready), "html": self.reader.html,
            "held": self.page_hold_now(), "page_on": self.rx.page_on, "waiting": self.reader.web_waiting,
        });
        if let Some(v) = self.rx.switch_frames.as_mut() { if v.len() < 2000 { v.push(f); } }
    }

    /// The open message's page waits for another message to lay out, out of view: the reader's
    /// own ground shows there, and its skeleton once that takes `SHOW_AFTER`. Layers (Windows)
    /// only: a layer is held (`MailWeb::hold`: not drawn, still working at its place). A windowed
    /// page (the fallback, macOS, Linux) shows meanwhile, its own ground only (the message before
    /// went from view at the click, `away`): one parked or hidden is slower to lay out (WebKitGTK
    /// without parking would not at all). A page that has not said it is laid out after
    /// `PAGE_HOLD_MAX` shows as it is.
    pub(super) fn page_held(&self) -> bool {
        self.page_layered() && page_held_at(self.reader.web_waiting, self.reader.web_fresh, self.rx.page_since, std::time::Instant::now())
    }

    /// What the open message's slot shows while its page is held (`held_ground`), for the draw.
    pub(super) fn reader_ground(&self) -> Option<[u8; 3]> {
        if !self.page_layered() { return None; }
        #[cfg(any(windows, feature = "servo-reader"))]
        let last = self.rx.page_on.as_ref().and(self.web.as_ref()).map(MailWeb::ground);
        #[cfg(not(any(windows, feature = "servo-reader")))]
        let last = None;
        held_ground(&self.reader.shown, self.reader.web_waiting, self.reader.web_fresh, self.rx.page_asked, last)
    }

    /// The hold's wake (`Timer::PageHold`): armed again while a later hold still runs.
    pub(super) fn page_hold_wake(&mut self) {
        let held = self.page_held();
        page_hold_woke(&mut self.timers, held, self.rx.page_since);
    }

    /// The open message's page is a composition layer that can be held.
    fn page_layered(&self) -> bool {
        #[cfg(any(windows, feature = "servo-reader"))]
        { self.web.as_ref().is_some_and(MailWeb::can_hold) }
        #[cfg(not(any(windows, feature = "servo-reader")))]
        { false }
    }

    /// The page is held out of view this frame (`page_held`), or another message's body is on its
    /// way after one was shown: the layer keeps working at its place instead of being hidden, so
    /// the next message lays out at once when its body lands.
    pub(super) fn page_hold_now(&self) -> bool {
        let shown = self.reader_pages_on();
        shown && self.page_layered() && (self.page_held() || (self.reader.shown == rp::Shown::Loading && self.rx.page_on.is_some()))
    }

    /// Another message is opening (`open_message_in`): the one the page shows goes from view now,
    /// not when the next one's page is asked for, so a windowed page shown again for it never
    /// shows the one before for a frame (`away`).
    pub(super) fn page_away(&mut self) {
        if let Some(w) = self.web.as_ref() { w.script(&format!("window.__bb.away({})", serde_json::Value::from(crate::mailview::reader_bg()))); }
    }

    /// Nothing is open: the page, the body state and the banners' state go.
    pub(super) fn reader_closed(&mut self) {
        self.drop_pending_open();
        // the view is blanked: it keeps no page
        self.rx.kept.clear();
        crate::set_current(None, None);
        crate::reader::detach();
        self.rx.msg = None;
        self.rx.layout_preview = false;
        self.rx.shown_row = None;
        self.rx.closed.clear();
        self.risky_close();
        self.rx.code = None;
        self.rx.page_on = None;
        self.rx.page_next = None;
        if let Some(w) = self.web.as_mut() { w.blank(&crate::mailview::reader_bg()); }
    }

    /// Native children need only yield the slots an in-window popup actually paints over. Pages
    /// shown as layers yield nothing, but overlay parking is computed from the backends actually
    /// visible so a non-layered reader, card, or Files preview still parks under popups (SL-11).
    fn web_overlays(&self, p: &mut Painter, w: f32, h: f32) -> WebCover {
        let files_non_layered = self.files_web().is_some_and(|w| !w.layered());
        let reader_non_layered = self.web.as_ref().is_some_and(|w| !w.layered());
        let any_card_non_layered = self.has_non_layered_visible_card();
        if !overlays_needed_for_visible_backends(
            webview::layers_active(),
            self.view == RailItem::Files || self.files_has_preview(),
            files_non_layered,
            self.view == RailItem::Mail,
            reader_non_layered,
            any_card_non_layered,
        ) {
            return WebCover::default();
        }
        self.overlay_cover(p, w, h)
    }

    /// What the popups paint over (their rectangles with their shadows), or the whole window for
    /// a modal one or one whose rectangle is not known yet.
    pub(super) fn overlay_cover(&self, p: &mut Painter, w: f32, h: f32) -> WebCover {
        let popups = self.popups();
        let mut rects = self.menu.as_ref().map_or_else(Vec::new, WinMenu::panel_rects);
        rects.extend(self.sx.cover());
        rects.extend(self.sx.edit_menu_rects());
        rects.extend(self.search_input.edit_menu_bounds());
        rects.extend(self.file_drop_refusal_rect(p, w, h));
        if self.ov.centre.is_some() { rects.push(self.centre_rect_now()); }
        if let Some(composer) = self.composer.as_ref().filter(|_| self.view == RailItem::Mail) {
            rects.extend(composer.edit_menu_rects());
        }
        if self.view == RailItem::Files {
            rects.extend(self.files.page.as_ref().and_then(crate::ui::files_page::Page::edit_menu_rect));
        }
        rects.retain(|r| r.w > 0.0 && r.h > 0.0);
        #[cfg(target_os = "macos")]
        let scrim = popups.modal || self.composer_modal();
        // a popup whose rectangle is not known (yet) covers everything, as all popups did before
        #[cfg(not(target_os = "macos"))]
        let scrim = {
            let unknown = self.menu.as_ref().is_some_and(|m| m.panel_rects().iter().all(|r| r.w <= 0.0 || r.h <= 0.0))
                || (self.search_input.menu_open() && self.search_input.edit_menu_bounds().is_none())
                || (self.sx.panel_menu_open() && self.sx.edit_menu_rects().next().is_none())
                || self.sx.panel.as_ref().is_some_and(|panel| panel.rect.w <= 0.0 || panel.rect.h <= 0.0)
                || (self.view == RailItem::Mail && self.composer.as_ref().is_some_and(|k| k.any_menu_open() && k.edit_menu_rects().next().is_none()))
                || (self.signed_out() && popups.field_menu)
                || self.text_menu_open()
                || self.ai_settings_popover_open()
                || (self.ov.centre.is_some() && self.centre_rect_now().w <= 0.0)
                || (self.file_drop.refusal.is_some() && rects.is_empty());
            // the popups' shadows reach a little past their rectangles
            for r in rects.iter_mut() { *r = Rect::new(r.x - COVER_SHADOW, r.y - COVER_SHADOW, r.w + 2.0 * COVER_SHADOW, r.h + 2.0 * COVER_SHADOW); }
            popups.modal || self.composer_modal() || unknown
        };
        WebCover { scrim, rects }
    }

    #[cfg(target_os = "macos")]
    fn set_mac_web_cover(&mut self, cover: WebCover) -> bool {
        let open = !cover.is_empty();
        let mut changed = false;
        if open || !(self.rx.open_last || self.popup_fading()) || self.page_shows() != self.rx.parked_shows {
            changed = self.rx.web_cover != cover;
            self.rx.web_cover = cover;
            if open { self.rx.parked_shows = self.page_shows(); }
        }
        let covered_cards = self.reader.card_slots.iter()
            .filter(|card| self.card_is_non_layered(&card.id) && self.rx.web_cover.covers(card.slot))
            .map(|card| card.id.clone()).collect::<Vec<_>>();
        changed |= self.reader.covered_cards != covered_cards;
        // the newly covered cards ask for their own pictures (WKWebView: no synchronous capture)
        self.card_cover_pictures(None, &covered_cards);
        self.reader.covered_cards = covered_cards;
        changed
    }

    #[cfg(target_os = "macos")]
    pub(super) fn prepare_mac_web_cover(&mut self, p: &mut Painter, w: f32, h: f32) {
        self.set_mac_web_cover(self.web_overlays(p, w, h));
    }

    /// Field menus and other overlays can gain their bounds while drawing. Commit the final
    /// geometry before the native placements, and repaint any new placeholders on the next frame.
    #[cfg(target_os = "macos")]
    pub(super) fn finish_mac_web_cover(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, w: f32, h: f32) {
        let cover = self.web_overlays(p, w, h);
        let open = !cover.is_empty();
        let changed = self.set_mac_web_cover(cover);
        self.rx.open_last = open;
        let covered = self.mac_reader_covered();
        let reader_changed = covered != self.rx.covered;
        if reader_changed { self.update_web_cover(cx, covered); }
        if changed || reader_changed { cx.request_redraw_all(); }
    }

    #[cfg(target_os = "macos")]
    fn mac_reader_covered(&self) -> bool {
        self.web.as_ref().is_some_and(|w| !w.layered())
            && self.reader.web_slot().is_some_and(|slot| self.rx.web_cover.covers(slot))
    }

    /// A press in a live page while a light popup (a menu, the Filters panel, the centre) is open
    /// closes the popup, as a press outside it in the window does; the press is used up.
    pub(super) fn page_took_pointer(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        if !self.popups().any() { return false; }
        let mut closed = false;
        if self.menu.is_some() { self.menu = None; closed = true; }
        if self.sx.panel.is_some() { self.close_filters(cx); closed = true; }
        if self.ov.centre.is_some() { self.ov.centre = None; closed = true; }
        if closed { cx.request_redraw_all(); }
        closed
    }

    /// After drawing: popups that gained (or changed) their rectangles while drawing (a menu's
    /// first frame, the Filters panel) cover the pages they meet now, on this frame's slots, before
    /// the pages are placed; the stills show from the next frame.
    #[cfg(not(target_os = "macos"))]
    pub(super) fn finish_web_cover(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, w: f32, h: f32) {
        let cover = self.web_overlays(p, w, h);
        if cover.is_empty() || cover == self.rx.web_cover { return; }
        if self.rx.web_cover.is_empty() { self.rx.parked_shows = self.page_shows(); }
        self.rx.open_last = true;
        self.rx.linger_cut = false;
        self.rx.web_cover = cover;
        let covered = self.web.as_ref().is_some_and(|w| !w.layered())
            && self.reader.web_slot().is_some_and(|slot| self.rx.web_cover.covers(slot));
        let cards = self.reader.covered_cards.clone();
        let was = self.rx.covered;
        self.update_web_cover(cx, covered);
        // only a change of what is covered is drawn again (no loop when the two passes differ)
        if was != covered || cards != self.reader.covered_cards { cx.request_redraw_all(); }
    }

    /// Capture the last frame before parking a child under an overlay.
    pub(super) fn web_before_draw(&mut self, cx: &mut Cx<'_, Msg>, _p: &mut Painter, _w: f32, _h: f32) {
        #[cfg(any(target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader"))))]
        if self.web.as_ref().is_some_and(MailWeb::process_failed) {
            if let Some(web) = self.web.take() { web.forget(cx); }
            self.rx.web_gen = webview::next_reader_gen();
            self.rx.shell_ready = false;
            self.reader.html = false;
            self.reader.web_waiting = false;
            self.reader.web_fresh = false;
            self.rx.web_error = Some(format!("{} stopped while displaying this message.", webview::ENGINE));
            self.rx.place = None;
            self.rx.preview = None;
        }
        #[cfg(any(target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader"))))]
        self.retire_failed_card_views(cx);
        // the page is a native child: left in place it would hide a popup and take its pointer.
        // Only the pages a popup meets are parked (with their stills); the others stay live.
        #[cfg(not(target_os = "macos"))]
        let covered = {
            let cover = self.web_overlays(_p, _w, _h);
            let open = !cover.is_empty();
            // keep the stills under a fading popup unless the pages changed since capture or
            // input came for them (`linger_cut`)
            let lingering = !open && !self.rx.web_cover.is_empty() && (self.rx.open_last || self.popup_fading())
                && self.page_shows() == self.rx.parked_shows && !self.rx.linger_cut;
            if open && self.rx.web_cover.is_empty() { self.rx.parked_shows = self.page_shows(); }
            self.rx.open_last = open;
            if open || !lingering { self.rx.linger_cut = false; }
            if open { self.rx.web_cover = cover; } else if !lingering { self.rx.web_cover = WebCover::default(); }
            self.web.as_ref().is_some_and(|w| !w.layered())
                && self.reader.web_slot().is_some_and(|slot| self.rx.web_cover.covers(slot))
        };
        #[cfg(target_os = "macos")]
        let covered = self.mac_reader_covered();
        self.update_web_cover(cx, covered);
    }

    fn update_web_cover(&mut self, cx: &mut Cx<'_, Msg>, covered: bool) {
        let can_capture = cx.child_window_capabilities().synchronous_capture;
        let shown = self.rx.place == Some(Place::Shown);
        if covered && !self.rx.covered { self.rx.parked_shows = self.page_shows(); }
        if covered && !self.rx.covered && shown && self.reader.html {
            self.rx.cover_captures += 1;
            let img = if can_capture { self.web.as_ref().and_then(|w| w.capture(cx)) } else { None };
            match img {
                Some(i) => {
                    // the window's own pixels under the page, before the host parks it (`MailWeb::prime`)
                    if let Some(w) = self.web.as_ref() { w.prime(&i); }
                    self.reader.still = Some(i);
                    self.reader.show_still = true;
                    self.rx.capture = "capture_child (Parent): real pixels".into();
                }
                None => {
                    self.rx.capture = if can_capture { "capture_child gave none: CapturePreview asked" } else { "native preview placeholder" }.into();
                    if let Some(n) = self.web.as_mut().and_then(|w| w.preview().ok()) { self.rx.preview = Some((n, Purpose::Cover)); }
                }
            }
        }
        if !covered && self.rx.covered && self.rx.shots.is_empty() {
            self.reader.show_still = false;
            if !can_capture && matches!(self.rx.preview, Some((_, Purpose::Cover))) { self.rx.preview = None; }
        }
        #[cfg(not(target_os = "macos"))]
        self.card_stills(cx);
        if !covered && self.rx.covered && !self.card_shots_pending() { self.reader.card_stills = false; }
        self.rx.covered = covered;
    }

    /// The automation's view of the pages as layers (null where layers are not built).
    fn layers_probe(&self) -> Value {
        #[cfg(any(windows, feature = "servo-reader"))]
        { self.layers_state() }
        #[cfg(not(any(windows, feature = "servo-reader")))]
        { Value::Null }
    }

    /// The open message's page and its conversation's card pages are on screen: Mail with its
    /// reader, not signing out, and no attachment's preview over them (it covers the reader whole:
    /// a native page would show through it).
    pub(super) fn reader_pages_on(&self) -> bool {
        !self.signing_out && self.reader_shown() && self.view == RailItem::Mail && !self.files_has_preview()
    }

    /// Where the open message's page goes in this frame: None while it is not on screen.
    pub(super) fn reader_page_slot(&self, f: &Frame) -> Option<Rect> {
        let shown = self.reader_pages_on();
        // not on screen before its shell page loaded: until then the reader's own colour shows
        // in the slot, not a native view that has drawn nothing yet (R4)
        let on = shown && self.reader.html && self.reader.is_ready() && self.rx.shell_ready;
        let mut slot = if on { self.reader.web_slot() } else { None };
        // the status line over the foot of the content stays readable
        if let (Some(s), false) = (slot.as_mut(), self.status.is_empty()) {
            let top = f.content.bottom() - 48.0;
            if s.bottom() > top { s.h = (top - s.y).max(0.0); }
        }
        slot
    }

    /// After the frame: the view goes in its slot (shown, parked under a popup, or hidden).
    pub(super) fn place_web(&mut self, cx: &mut Cx<'_, Msg>, f: &Frame) {
        // parked after its popup closed (`web_before_draw`): the next frame brings the pages (the
        // reader's, the cards', the Files preview's) back once nothing fades over them any more
        let covered = !self.rx.web_cover.is_empty();
        if covered && !self.rx.open_last && !self.popup_fading() { cx.request_redraw_all(); }
        // the conversation's card pages first (they tell the open message's page how it scrolls)
        let shown = self.reader_pages_on();
        self.place_card_webs(cx, shown);
        // Delays scheduled from the rendered viewport need to wake even on idle frames.
        self.apply_timers(cx);
        if self.rx.cards.moving { cx.animating(f.reader); }
        self.rx.view_scale = cx.scale();
        let Some(w) = self.web.as_ref() else { return };
        // a page that went on screen ahead of its header: this frame draws the header, Servo's
        // frames held back since show with it
        if std::mem::take(&mut self.rx.unfreeze) { w.freeze(false); self.rx.frozen = false; }
        #[cfg(any(windows, feature = "servo-reader"))]
        if self.page_hold_now() { w.hold(cx); self.rx.place = Some(Place::Parked); return; }
        let slot = self.reader_page_slot(f);
        // layers: a still shows only for a screenshot (the page is not in the frame's pixels)
        #[cfg(not(target_os = "macos"))]
        let covered = if w.layered() {
            self.reader.show_still
        } else {
            self.rx.covered || slot.is_some_and(|slot| self.rx.web_cover.covers(slot))
        };
        #[cfg(target_os = "macos")]
        let covered = if w.layered() {
            self.reader.show_still
        } else {
            slot.is_some_and(|slot| self.rx.web_cover.covers(slot))
        };
        let place = webview::placement(slot.unwrap_or_default(), slot.is_some(), covered);
        // During an Assistant resize, keep the reader's existing order while it moves.
        // Reveal remains in effect when the drag ends and for other native children.
        if cx.child_window_capabilities().reveal && self.ai.dragging_width() && self.rx.place == Some(Place::Shown) && place == Place::Shown {
            w.keep_order_this_frame(cx);
        }
        w.place(cx, slot.unwrap_or_default(), place);
        self.rx.place = Some(place);
        #[cfg(feature = "servo-reader")]
        self.update_servo_idle_timer(cx, place == Place::Hidden);
        #[cfg(target_os = "macos")]
        if self.background && self.demo {
            if !self.search_input.menu_open() {
                self.rx.first_search_edit_place = None;
            } else if self.search_input.edit_menu_bounds().is_some() {
                self.rx.first_search_edit_place.get_or_insert(place);
            }
        }
    }

    // ---------------- opening ----------------

    pub(super) fn message_is_draft(&self, id: &str) -> bool {
        if !self.draft_is_ours(id) { return false; }
        match self.rx.msg.as_deref().filter(|m| self.rx.shown_row.as_deref() == Some(id) || m["id"] == id) {
            Some(message) => activates_draft(OpenMode::Activate, message),
            None => mail::email(id).is_some_and(|m| m["keywords"]["$draft"] == true),
        }
    }

    /// The open's load landed: the reader takes it, then the page, the banners, the
    /// conversation and the thumbnails.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn message_landed(&mut self, cx: &mut Cx<'_, Msg>, seq: u64, id: &str, res: Result<(Arc<Value>, Vec<Value>, Option<crate::Prepared>), String>,
        plan: MarkRead, may_send_receipt: bool, hide_inline: bool, client: Option<Arc<jmap::Client>>, mode: OpenMode) {
        crate::ui::framerec::stage(|| format!("landed {id}"));
        let me = self.me();
        let view = res.as_ref().map(|(m, _, _)| m.as_ref()).map_err(|e| e.clone());
        if !self.reader.landed(seq, id, view, &me, hide_inline) { return; }
        // View source on a card (`reader_source`): the conversation's cards, the scroll and the ring
        // as they were before the card became the open message
        let mut source = self.rx.source_on_open.take_if(|s| s.id == id);
        let saved = if mode == OpenMode::RestoreChecks && self.retained_check_reader() == Some(id) {
            self.checks_return.take()
        } else {
            source.as_mut().map(|s| super::CheckedReader { generation: mail::list_generation(), id: s.id.clone(), conversation: s.view.take(), scroll: s.scroll })
        };
        match res {
            // a draft opens in the composer (Bulwark), unless one is open already; only the active
            // login's own account (a unified row of another login or a shared account would be
            // saved and sent through this one).
            Ok((m, _, _)) if activates_draft(mode, &m)
                && self.composer.is_none() && self.view == RailItem::Mail
                && self.draft_is_ours(id) => {
                self.reader_closed();
                self.compose_draft_from(cx, Some(id), &m);
                return cx.request_redraw_all();
            }
            Ok((m, thread, prepared)) => {
                let unread = m["keywords"]["$seen"] != true;
                self.rx.cards.start_read_tracking(plan);
                self.show_body(cx, id, m, thread, prepared, client, may_send_receipt, saved);
                if unread && self.reader.conv.is_none() { self.mark_when_shown(cx, id, plan); }
                if let Some(s) = source {
                    if s.ring && self.reader.conv.is_some() { self.reader.kb_focus = true; self.focus.focus(Fid::Reader); }
                    self.reader_source(cx, id);
                }
            }
            Err(_) => self.reader_closed(),
        }
        cx.request_redraw_all();
    }

    /// Whether a mark on list row `id` can be sent: the account on screen's own row, or another
    /// account's whose login is connected here (the write goes through it, `write_client`).
    pub(super) fn can_write_row(&self, id: &str) -> bool {
        self.demo || !mail::foreign(id) || self.row_client(id).is_some()
    }

    /// Whether list row `id` is a message of the active login's own account.
    pub(super) fn draft_is_ours(&self, id: &str) -> bool {
        match crate::unified::parse_row(id) {
            None => true,
            Some((user, acct, _)) => acct.is_none() && self.is_current_login(user),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn show_body(&mut self, cx: &mut Cx<'_, Msg>, id: &str, m: Arc<Value>, thread: Vec<Value>, prepared: Option<crate::Prepared>, client: Option<Arc<jmap::Client>>, may_send_receipt: bool, saved: Option<CheckedReader>) {
        if let Some(head) = self.reader.head.as_mut() {
            let junk = self.searching.is_none() && self.open.as_deref().is_some_and(|folder| mail::mailbox_role(folder) == "junk");
            head.avatar_sender = mail::avatar_sender(&m, junk);
            head.avatar_sender.id = id.to_owned();
            fill_security(head, id, &m, client.as_deref(), self.demo);
        }
        let carried = self.rx.carry.take().is_some_and(|c| c == id);
        let links_off = actions::links_off_at_open(&m, carried);
        self.ai_note_link_policy(id, crate::assistant::tools::mail::message_links_off(&m));
        self.ai_note_thread_policy(id, &thread);
        // The image policy reads the reader's client and qualified row. Install this message
        // before deciding whether any remote content can load.
        let followup = match &client {
            Some(c) => Some(crate::reader::loaded(c.clone(), &m, id, &settings::snapshot(), may_send_receipt)),
            None => {
                crate::reader::loaded_offline(&m, id, demo::invite_event(id, self.demo_now));
                None
            }
        };
        let prepared = prepared.unwrap_or_else(|| {
            let t0 = std::time::Instant::now();
            let p = crate::prepare_message_body(&m);
            crate::ui::framerec::stage(|| format!("prepared here {:.1} ms", t0.elapsed().as_secs_f64() * 1000.0));
            p
        });
        let allow = crate::allow_remote(&m);
        let atts = crate::tnef::shown_attachments(&m).as_array().cloned().unwrap_or_default();
        let has_html = prepared.html.is_some();
        crate::set_current(Some(crate::current_for(prepared, allow, links_off)), Some((m.clone(), atts)));
        self.rx.msg = Some(m.clone());
        self.rx.shown_row = Some(id.to_string());
        self.rx.closed.clear();
        self.risky_close();
        // a line about the message before (a refused link, an action) goes with it; the note that
        // the reply under it was kept as a draft (`window/dock.rs`) is about this very click: it stays
        if self.status != super::dock::PARKED_NOTE { self.status.clear(); }
        if let Some(f) = followup { self.followup(f); }
        // the conversation as cards in date order (`window/thread_web.rs`); first, so the page
        // takes the card's colour
        let (scroll, cards) = saved.map_or((None, None), |saved| (Some(saved.scroll), saved.conversation));
        self.conv_open(cx, id, &thread, false, cards);
        if let Some(scroll) = scroll { self.reader.restore_check_scroll(scroll); }
        self.reader.html = has_html && self.web_ok(cx);
        if self.reader.html { self.show_page(); } else {
            // the text shows: no page of an earlier message counts as on screen (its ground is
            // not the slot's while the next body is on its way, `held_ground`)
            self.rx.page_on = None;
            self.rx.page_next = None;
        }
        // and its conversation's neighbours, now that they are known
        self.prefetch_bodies(id, &crate::msgload::thread_rows(id, &thread));
        self.find_sent_reply(id, &m, &thread, client);
        self.refresh_banners();
        self.want_thumbs();
    }

    /// The background work a shown message starts (an invitation to read, an automatic receipt).
    pub(super) fn followup(&mut self, f: crate::reader::Followup) {
        if let Some(job) = f.invite {
            std::thread::spawn(move || {
                let r = crate::reader::load_invite(job);
                post::hop(move |sh, cx| { if crate::reader::invite_loaded(r) { sh.refresh_banners(); cx.request_redraw_all(); } });
            });
        }
        if let Some((c, m)) = f.auto_receipt {
            let id = m["id"].as_str().unwrap_or("").to_string();
            crate::mdn::mark_sent(&c, &id);
            // only the active login's own messages ("Always send" is its setting): its client is
            // both the sender and the message's account
            std::thread::spawn(move || { if crate::mdn::send(&c, &c, &m, true).is_err() { crate::mdn::unmark_sent(&c, &id); } });
        }
    }

    /// The conversation of `id` among the loaded rows (the demo; the server path fetches it).
    pub(super) fn listed_thread(&self, id: &str) -> Vec<Value> {
        if let Some((latest, earlier)) = self.rx.demo_thread.split_last() {
            let mut latest = latest.clone();
            latest["id"] = json!(id);
            return earlier.iter().cloned().chain(std::iter::once(latest)).collect();
        }
        // a similar-emails group: its members as the list holds them, stacked as a conversation
        // (`crate::similar`; the list is what a card's delete and its Undo change)
        if let Some(group) = mail::similar_thread(id) { return group; }
        let Some(t) = mail::email(id).and_then(|m| m["threadId"].as_str().map(String::from)) else { return Vec::new() };
        let mut v: Vec<Value> = self.mlist.rows.iter().filter_map(|r| mail::email(&r.id)).filter(|m| m["threadId"] == t.as_str())
            .flat_map(|m| crate::thread_rows::members(&m).cloned().collect::<Vec<_>>()).collect();
        // the mockups' own six-message conversation (demo only)
        if demo::mockups() { v.extend(crate::ui::demo_mock::thread_extra(&t, self.demo_now)); }
        // the demo's replies sent into it, less what was deleted from a card
        v.extend(self.demo_out.thread.iter().filter(|m| m["threadId"] == t.as_str()).cloned());
        let mut seen = HashSet::new();
        v.retain(|m| m["id"].as_str().is_some_and(|i| !self.demo_out.gone.contains(i) && seen.insert(i.to_string())));
        v
    }

    fn find_sent_reply(&mut self, row: &str, m: &Value, thread: &[Value], client: Option<Arc<jmap::Client>>) {
        self.rx.reply_link = None;
        let Some(original) = m["messageId"][0].as_str().filter(|s| !s.is_empty() && s.len() <= 998) else { return };
        let Some(c) = client else { return };
        let Some(sent) = c.cached_sent_folder().or_else(|| if mail::foreign(row) { None } else { mail::role_id("sent") }) else { return };
        let row = row.to_string();
        if let Some((id, date)) = crate::reader::sent_reply(thread, &sent, original) {
            let target = crate::unified::same_source(&row, crate::unified::real_id(&id));
            self.rx.reply_link = Some((row, target, settings::long_stamp(&date)));
            return;
        }
        if m["keywords"]["$answered"] != true { return; }
        let guard = self.reader.guard.clone();
        let original = original.to_string();
        std::thread::spawn(move || {
            let Ok(rows) = c.possible_replies(&sent, &original) else { return };
            let Some((id, date)) = crate::reader::sent_reply(&rows, &sent, &original) else { return };
            post::hop(move |sh, cx| {
                if sh.reader.guard != guard || !guard.is_open(&row) { return; }
                let target = crate::unified::same_source(&row, &id);
                sh.rx.reply_link = Some((row, target, settings::long_stamp(&date)));
                sh.refresh_banners();
                cx.request_redraw_all();
            });
        });
    }

    // ---------------- banners ----------------

    /// The open message's banners: the spam verdict, remote images blocked, then the reader's
    /// (phishing, long message, invitation, read receipt, mailing list).
    pub(crate) fn refresh_banners(&mut self) {
        let mut v: Vec<BannerView> = Vec::new();
        if let Some(id) = self.rx.shown_row.as_ref().filter(|_| self.rx.msg.is_some()) {
            let verdict = self.reader.head.as_ref().and_then(|h| h.spam.as_ref()).map(|s| s.verdict);
            if let Some(verdict) = verdict.filter(|v| *v != "clean" && !self.rx.closed.contains("spam")) {
                let junk = self.acting_role(std::slice::from_ref(id)) == "junk";
                let (a, l) = if junk { ("notspam", "Not spam") } else { ("spam", "Report spam") };
                let (severity, title, message) = if verdict == "spam" {
                    (Severity::Error, "Likely spam", "The mail server flagged this message as likely spam.")
                } else {
                    (Severity::Warning, "Suspicious message", "The mail server flagged this message as suspicious.")
                };
                v.push(BannerView {
                    key: "spam".into(),
                    severity,
                    title: title.into(),
                    message: message.into(),
                    actions: vec![(a.into(), l.into(), true)],
                    closable: true,
                });
            }
        }
        if let Some((true, true, false, _)) = crate::current_state() {
            if !self.rx.closed.contains("images") {
                let o = crate::images_offers();
                let mut acts = Vec::new();
                if o.load_once { acts.push(("show".to_string(), "Show images".to_string(), true)); }
                if o.trust { acts.push(("trust".to_string(), "Always from this sender".to_string(), true)); }
                let message = if acts.is_empty() { "Your privacy settings block remote content (Settings > Privacy & security > Images & external content)." } else { "Pictures from the web are not loaded, so the sender cannot tell that you opened this message." };
                v.push(BannerView { key: "images".into(), severity: Severity::Warning, title: "Remote images are blocked".into(), message: message.into(), actions: acts, closable: true });
            }
        }
        if let Some((row, _, date)) = &self.rx.reply_link {
            if self.reader.guard.is_open(row) && self.rx.msg.is_some() {
                v.push(BannerView { key: "replied".into(), severity: Severity::Info, title: String::new(), message: String::new(),
                    actions: vec![("open".into(), format!("You replied on {date}"), true)], closable: false });
            }
        }
        if let Some(b) = self.scheduled_banner() { v.push(b); }
        for b in crate::reader::current_banners() {
            if self.rx.closed.contains(&b.id) { continue; }
            let (severity, title, message, actions) = actions::bar_of(&b);
            v.push(BannerView { key: b.id.clone(), severity, title, message, actions, closable: false });
        }
        // the invitation (the card with its own buttons) goes last, as in the mock
        v.sort_by_key(|b| b.actions.len() > 2);
        self.reader.banners = v;
        self.reader.unsub_tip = crate::reader::unsub_link();
    }

    /// A banner's button.
    pub(super) fn banner_action(&mut self, cx: &mut Cx<'_, Msg>, bi: usize, ai: usize) {
        let Some(b) = self.reader.banners.get(bi).cloned() else { return };
        let Some((act, label, enabled)) = b.actions.get(ai).cloned() else { return };
        if !enabled { return; }
        let id = self.reader.guard.current().unwrap_or("").to_string();
        self.rx.last = format!("banner {} {act}", b.key);
        let step = |b: Banner, s: Step| { crate::reader::set_banner_step(&id, b, s); };
        match (b.key.as_str(), act.as_str()) {
            ("replied", "open") => {
                if let Some((_, target, _)) = self.rx.reply_link.clone().filter(|(row, _, _)| row == &id) {
                    self.open_message(cx, &target);
                }
                return;
            }
            ("images", "show") => {
                if crate::allow_images_now() { self.show_page(); }
                self.rx.closed.insert("images".into());
            }
            ("images", "trust") => {
                let from = self.rx.msg.as_ref().and_then(|m| m["from"][0]["email"].as_str().map(String::from)).unwrap_or_default();
                if crate::allow_images_now() { self.show_page(); }
                self.rx.closed.insert("images".into());
                if self.demo {
                    self.status = format!("Demo: images from {from} would load from now on (not remembered).").into();
                } else {
                    let c = match &self.session { Session::Live { client, .. } => Some(client.clone()), _ => None };
                    let on = crate::trustbook::setting_on(&settings::snapshot());
                    let done: crate::trustbook::Finished = Arc::new(|msg: Option<Result<String, String>>| { post::hop(move |sh, cx| { if let Some(t) = msg { sh.status = match t { Ok(t) => Status::success(t), Err(t) => Status::warning(t) }; } cx.request_redraw_all(); }); });
                    crate::trustbook::trust_sender(done, c, from, on);
                }
            }
            ("spam", a) => { let a = a.to_string(); self.act(cx, vec![id.clone()], &a, false); }
            ("unsub", "start") => self.unsub_start(&id),
            ("unsub", "cancel") => step(Banner::Unsubscribe, Step::Idle),
            ("unsub", "dismiss") => crate::reader::hide_unsubscribe(),
            ("unsub", "confirm") => self.unsubscribe(cx, &id),
            ("mdn", "send") => self.on_server(&id, Banner::Receipt, "Read receipt sent.", |login, owner, m| crate::mdn::send(login, owner, m, false)),
            ("mdn", "ignore") => crate::reader::ignore_receipt(),
            ("invite", st @ ("accepted" | "tentative" | "declined")) => {
                let st = st.to_string();
                let input = crate::reader::invite_answer_input();
                let label = match st.as_str() { "accepted" => "accept", "tentative" => "maybe", _ => "decline" };
                let said = format!("You answered: {label}.");
                self.on_server(&id, Banner::Invite, &said, move |c, _, _| {
                    let (ev, mine) = input.ok_or("The invitation is not read yet.")?;
                    crate::invite::answer(c, &ev, &mine, &st).map(|_| ())
                });
            }
            // a cancellation: asked in the banner first (G-002), then planned again on the
            // calendar as it is now and removed, telling nobody (Bulwark handleRemoveCancelled)
            ("invite", "remove") => step(Banner::Invite, Step::Confirm),
            ("invite", "keep") => step(Banner::Invite, Step::Idle),
            // the second press of a double click on "Remove from calendar" is not a confirmation
            ("invite", "confirm-remove") if !crate::reader::invite_confirm_ready(std::time::Instant::now(), mdshared_ui::platform::double_click_time()) => {
                self.rx.last.push_str(" (inside a double click: ignored)");
            }
            ("invite", "confirm-remove") => {
                let input = crate::reader::invite_change_input();
                self.on_server(&id, Banner::Invite, "Removed from your calendar.", move |c, _, _| {
                    let (ev, sender, _) = input.ok_or("The cancellation is not read yet.")?;
                    crate::invite::remove_cancelled(c, &ev, sender.as_deref()).map(|_| ())
                });
            }
            // a counter proposal to an event the user organises (G-001, Bulwark handleApplyProposal):
            // the stored event read again, changed, and the attendees told by the server
            ("invite", "apply") => {
                let input = crate::reader::invite_change_input();
                self.on_server(&id, Banner::Invite, "Proposed changes applied.", move |c, _, _| {
                    let (ev, sender, mine) = input.ok_or("The proposal is not read yet.")?;
                    let zone = iana_time_zone::get_timezone().unwrap_or_default();
                    crate::invite::apply_proposal(c, &ev, sender.as_deref(), &mine, &zone).map(|_| ())
                });
            }
            ("source", "copy") => { self.status = if crate::platform::copy_text(&crate::reader::source_text()) { "Source copied.".into() } else { "Could not copy source.".as_error() }; }
            ("source", "save") => self.save_eml(cx),
            ("source", "close") => { self.close_reader_source(cx); }
            ("sender", "details") => crate::reader::toggle_sender_checks(true),
            ("sender", "hide") => crate::reader::toggle_sender_checks(false),
            ("trunc", "full") => self.load_full(cx, &id),
            ("scheduled", a) => { let a = a.to_string(); self.scheduled_action(cx, &a); }
            _ => self.status = format!("{label}: not available here.").as_warning(),
        }
        self.refresh_banners();
        cx.request_redraw_all();
    }

    /// A banner action that writes to the server: busy, then done or failed (the demo says what
    /// it would have done and sends nothing).
    /// `work` gets the open message's own login (what sends: a receipt, an unsubscribe mail, an
    /// invitation's answer from that login's own calendar) and the client of the account the
    /// message is in (that login scoped to a shared account; what a flag on the message goes
    /// through). Never the account on screen for another login's message: a receipt for it would
    /// go out from this login and flag the message here with the same id. When that login is not
    /// connected, nothing is sent and the banner says why.
    fn on_server(&mut self, id: &str, b: Banner, done: &str, work: impl FnOnce(&jmap::Client, &jmap::Client, &Value) -> Result<(), String> + Send + 'static) {
        let Session::Live { .. } = &self.session else {
            crate::reader::set_banner_step(id, b, Step::Done(format!("{done} (Demo: nothing was sent.)")));
            // a finished unsubscribe is said as a toast: its banner is gone
            if matches!(b, Banner::Unsubscribe) { self.status = format!("{done} (Demo: nothing was sent.)").into(); }
            self.rx.last.push_str(" (demo)");
            return;
        };
        let (Some(login), Some(owner)) = (self.reader_login_client(), self.reader_client()) else {
            let who = mail::owner(id).unwrap_or_else(|| "That account".into());
            crate::reader::set_banner_step(id, b, Step::Failed(format!("{who} is not connected right now, so nothing was sent.")));
            return;
        };
        let (mut m, id, done) = (crate::reader::open_message(), id.to_string(), done.to_string());
        m["id"] = json!(id);
        let receipt_owner = matches!(b, Banner::Receipt).then(|| owner.state_key());
        crate::reader::set_banner_step(&id, b, Step::Busy);
        std::thread::spawn(move || {
            let res = work(&login, &owner, &m);
            post::hop(move |sh, cx| {
                if receipt_owner.is_some_and(|scope| sh.row_client(&id).is_none_or(|client| client.state_key() != scope)) { return; }
                let ok = res.is_ok();
                if ok && matches!(b, Banner::Unsubscribe) { sh.status = done.clone().into(); }
                let s = match res { Ok(()) => Step::Done(done), Err(e) => Step::Failed(e) };
                let open = crate::reader::set_banner_step(&id, b, s);
                // an answer, a removal or an applied proposal changed the calendar: the open
                // calendar and the reminders read it again
                if ok && matches!(b, Banner::Invite) { sh.calendar_changed(cx); }
                if open { sh.refresh_banners(); cx.request_redraw_all(); }
            });
        });
    }

    /// The header's "Unsubscribe" link: the confirm step (what goes where) shows as a banner.
    fn unsub_start(&mut self, id: &str) { crate::reader::set_banner_step(id, Banner::Unsubscribe, Step::Confirm); }

    /// The list's name for the toast: the sender's name, else its address.
    fn unsub_list(&self) -> String {
        self.reader.head.as_ref().map(|h| if h.from.is_empty() { h.email.clone() } else { h.from.clone() }).unwrap_or_default()
    }

    fn unsubscribe(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        use crate::reader::UnsubHow;
        let done = format!("Unsubscribed from {}.", self.unsub_list());
        match crate::reader::unsub_how() {
            Some(UnsubHow::Post(url)) => self.on_server(id, Banner::Unsubscribe, &done, move |_, _, _| crate::reader::one_click_post(&url)),
            Some(UnsubHow::Browser(url)) => {
                self.follow_link(cx, &url);
                crate::reader::set_banner_step(id, Banner::Unsubscribe, Step::Done(done.clone()));
                self.status = "The unsubscribe page was opened in the browser.".into();
            }
            Some(UnsubHow::Mail { to, subject, body }) => self.on_server(id, Banner::Unsubscribe, &done, move |login, _, m| crate::reader::send_unsubscribe(login, m, to, subject, body)),
            Some(UnsubHow::Invalid(e)) => { crate::reader::set_banner_step(id, Banner::Unsubscribe, Step::Failed(e)); }
            None => {}
        }
    }

    /// "Load full message": use the link policy from the refetched body.
    fn load_full(&mut self, _cx: &mut Cx<'_, Msg>, id: &str) {
        if !matches!(self.session, Session::Live { .. }) { return; }
        // the message's own login and account (`row_client`): its id means nothing in another
        let Some(c) = self.reader_client() else { return };
        let (id, m) = (id.to_string(), self.rx.msg.clone().unwrap_or_default());
        let generation = app::session_gen();
        let source = self.ai_link_refetch_origin(&id);
        crate::reader::set_banner_step(&id, Banner::FullBody, Step::Busy);
        std::thread::spawn(move || {
            let res = crate::reader::fetch_full_body(&c, &id, &m);
            post::hop(move |sh, cx| {
                if let Ok((full, _)) = &res { sh.ai_note_link_refetch(source, full); }
                if !app::is_current(generation) || !sh.reader.guard.is_open(&id)
                    || !sh.reader_client().is_some_and(|current| full_body_owner(&c, &id, &current,
                        sh.reader.guard.current().unwrap_or_default())) { return; }
                match res {
                    Ok((full, prepared)) => {
                        crate::reader::full_body_loaded(&c, &id, full.clone(), prepared.clone());
                        // only the body is replaced: the thread, the banners and their steps stay
                        let allow = crate::current_state().is_some_and(|s| s.2);
                        let atts = crate::tnef::shown_attachments(&full).as_array().cloned().unwrap_or_default();
                        let has_html = prepared.html.is_some();
                        let full = Arc::new(full);
                        let carried = sh.rx.carry.as_deref() == Some(&id)
                            || local_reader_block(crate::current_state().is_some_and(|s| s.3), &m, sh.rx.msg.as_deref());
                        crate::set_current(Some(crate::reader::full_body_current(prepared, &full, allow, carried)), Some((full.clone(), atts)));
                        if !sh.reader.source_mode {
                            sh.reader.set_message_text(&full);
                            sh.reader.html = has_html && sh.web_ok(cx);
                            if sh.reader.html { sh.show_page(); }
                        }
                        sh.rx.msg = Some(full);
                        sh.refresh_banners();
                    }
                    Err(e) => { crate::reader::set_banner_step(&id, Banner::FullBody, Step::Failed(e)); sh.refresh_banners(); }
                }
                cx.request_redraw_all();
            });
        });
    }

    // ---------------- actions ----------------

    /// The open message's id, or the list's selection (the row a context menu targets outside
    /// the selection, while that menu is up).
    pub(super) fn targets(&self, from_list: bool) -> Vec<String> {
        if from_list {
            return self.mlist.menu_targets();
        } else {
            self.command_reader_id().map(|s| vec![s.to_string()]).unwrap_or_default()
        }
    }

    /// Runs a mail action on `ids`: locally at once (list, counts, reader), then on the server.
    /// True once it was done locally (false: refused, the status says why, or asked first).
    pub(super) fn act(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, action: &str, expand: bool) -> bool {
        self.act_with_confirm(cx, ids, action, false, expand)
    }

    /// Resolve capped rows on a worker before freezing the action or its confirmation.
    pub(super) fn with_complete_rows(&mut self, cx: &mut Cx<'_, Msg>, ids: &[String],
        resume: impl FnOnce(&mut Shell, &mut Cx<'_, Msg>) + Send + 'static) -> bool {
        let partial = mail::partial_conversations(ids);
        if partial.is_empty() { return false; }
        let generation = mail::list_generation();
        let list_filter = mail::list_filter();
        let mut jobs = Vec::new();
        for row in partial {
            let id = row["id"].as_str().unwrap_or("").to_string();
            let Some(c) = self.row_client(&id) else {
                self.status = "That conversation's account is no longer connected.".as_warning();
                cx.request_redraw_all();
                return true;
            };
            let thread = row["threadId"].as_str().unwrap_or("").to_string();
            let filter = row.get("__conversationFilter").cloned().unwrap_or_else(|| list_filter.clone());
            jobs.push((id, thread, filter, c));
        }
        self.status = "Checking conversation members…".as_info();
        cx.request_redraw_all();
        std::thread::spawn(move || {
            let result = jobs.into_iter().map(|(id, thread, filter, c)| {
                let mut rows = c.complete_conversation(&filter, &thread)?;
                let real = crate::unified::real_id(&id);
                if !rows.iter().any(|row| row["id"] == real) {
                    return Err("The conversation changed. Check the selection and try again.".to_string());
                }
                rows.retain(|row| row["id"] != real);
                if let Some((login, shared, _)) = crate::unified::parse_row(&id) {
                    let source = crate::unified::source_key(login, shared);
                    for row in &mut rows {
                        crate::unified::tag_row(row, login, shared, &source);
                        if let Some(box_id) = crate::thread_rows::filter_mailbox(&filter) { row["__viewMailbox"] = json!(box_id); }
                    }
                }
                Ok((id, rows))
            }).collect::<Result<Vec<_>, String>>();
            post::hop(move |sh, cx| {
                if mail::list_generation() != generation { return; }
                let error = match result {
                    Ok(rows) => {
                        if mail::complete_conversations(generation, rows) { return resume(sh, cx); }
                        "The conversation changed. Check the selection and try again.".to_string()
                    }
                    Err(error) => error,
                };
                sh.status = error.as_error();
                cx.request_redraw_all();
            });
        });
        true
    }

    pub(super) fn act_with_confirm(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, action: &str, confirmed: bool, expand: bool) -> bool {
        let folder = self.mail_action_folder().to_string();
        // the `!` key names the folder's own action ("Report spam"); in Junk it means Not spam,
        // as the context menu and the toolbar say there (`actions::group_actions` filters the rest)
        let action = mail::spam_action(action, &mail::acting_role(&folder, &ids));
        self.act_in(cx, ids, action, &folder, confirmed, expand)
    }

    pub(super) fn shared_action_error(&self, ids: &[String], action: &str, folder: &str) -> Option<&'static str> {
        let slot = (action == SLOT).then(|| self.archive_slot(ids, folder, false)).flatten();
        let action = slot_action(action, &slot);
        self.resolved_shared_action_error(ids, &mail::resolve_toggle(ids, action), folder)
    }

    /// Check the same messages an action on whole list rows will expand to.
    pub(super) fn list_action_error(&self, ids: &[String], action: &str) -> Option<&'static str> {
        if !ids.iter().any(|id| crate::shared_mail::is_shared(id)) { return None; }
        let folder = self.mail_action_folder();
        let slot = (action == SLOT).then(|| self.archive_slot(ids, folder, true)).flatten();
        self.shared_action_error(&mail::action_ids(ids), slot_action(action, &slot), folder)
    }

    pub(super) fn resolved_shared_action_error(&self, ids: &[String], action: &str, folder: &str) -> Option<&'static str> {
        if !matches!(self.session, Session::Live { .. }) || !ids.iter().any(|id| crate::shared_mail::is_shared(id)) { return None; }
        let target = super::reader_actions::move_target(action).map(|(_, folder)| folder)
            .or_else(|| action.strip_prefix("move:").map(str::to_owned));
        let groups = mail::role_groups(folder, ids);
        let trash_read = settings::str_pref("deleteAction", "trash") == "trash-and-read";
        for (role, group) in actions::group_actions(groups, action) {
            let permanent = action == "delete" && mail::delete_destroys(&role);
            for (_, source) in super::reader_actions::by_source(&group) {
                if !crate::shared_mail::is_shared(&source[0]) { continue; }
                let Ok(client) = self.write_client(&source) else { continue }; // write_plan reports disconnected logins
                let message = |id: &str| mail::email(id).or_else(|| mail::conv_message(id))
                    .or_else(|| self.reader.guard.is_open(id).then(|| self.rx.msg.as_deref().cloned()).flatten());
                if let Err(error) = crate::shared_mail::check_selection(&client, &source, message,
                    action, permanent, !permanent && trash_read, target.as_deref())
                { return Some(error); }
            }
        }
        None
    }

    pub(super) fn mail_action_folder(&self) -> &str {
        mail::action_folder(self.open.as_deref().unwrap_or_default(), self.searching.is_some() || self.open_tag.is_some())
    }

    pub(super) fn acting_role(&self, ids: &[String]) -> String {
        mail::acting_role(self.mail_action_folder(), ids)
    }

    /// The Archive slot's action and label for `ids` in `folder` ([`mail::archive_slot`]).
    pub(super) fn archive_slot(&self, ids: &[String], folder: &str, expand: bool) -> Option<(String, &'static str)> {
        let expanded;
        let ids = if folder == mail::SEARCH && expand {
            if !mail::partial_conversations(ids).is_empty() { return None; }
            expanded = mail::action_ids(ids);
            &expanded
        } else { ids };
        let own = ids.iter().all(|id| !mail::foreign(id));
        mail::archive_slot(&mail::acting_role(folder, ids), own, ids)
    }

    fn archive_slot_command(&self, ids: &[String], action: &str, folder: &str, from_rows: bool) -> String {
        if action == SLOT && folder == mail::SEARCH && from_rows && !mail::partial_conversations(ids).is_empty() {
            return action.to_string();
        }
        let slot = (action == SLOT).then(|| self.archive_slot(ids, folder, from_rows)).flatten();
        slot_action(action, &slot).to_string()
    }

    fn completed_archive_question(&self, ids: &[String], folder: &str, completed: bool) -> Option<&'static str> {
        if !completed || folder != mail::SEARCH { return None; }
        self.archive_slot(ids, folder, true).map(|(_, label)| label)
    }

    fn preflight_retry_status(&self, why: String, ids: Vec<String>, action: &str, folder: &str,
                              expanded: bool, move_scope: Option<Vec<(String, String)>>) -> Status {
        let moving = mail::uses_move_scope(action) || action.starts_with("movein:");
        if folder == mail::SEARCH && expanded && moving && move_scope.is_none() {
            return Status::error(format!("{why} Select the messages again to retry."));
        }
        let mut retry = self.mail_retry(ids, action, folder, expanded, false);
        retry.move_scope = move_scope;
        says::mail_write_failed(why, retry)
    }

    pub(super) fn shared_tool_error(&self, tool: Tool) -> Option<&'static str> {
        let id = self.command_reader_id()?;
        if !crate::shared_mail::is_shared(id) { return None; }
        let folder = self.mail_action_folder();
        let action = match tool {
            Tool::Archive => SLOT, Tool::Delete => "delete", Tool::Move => "move", Tool::Tag => "tag",
            Tool::Unread => "unread", Tool::Star => "star",
            Tool::Spam => if self.acting_role(&[id.to_string()]) == "junk" { "notspam" } else { "spam" },
            _ => return None,
        };
        self.shared_action_error(&[id.to_string()], action, folder)
    }

    /// [`Self::act`] from `folder`'s role: a conversation card's acts from `mail::CONV` (each
    /// message from its own mailbox, never from the folder the conversation was opened in).
    /// Returns true once the action was applied locally, rather than waiting for a confirmation.
    pub(super) fn act_in(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, action: &str, folder: &str, confirmed: bool, expand: bool) -> bool {
        let targets = match (confirmed, expand) {
            (_, false) => MailTargets::Messages,
            (false, true) => MailTargets::Rows,
            (true, true) => MailTargets::Members(None),
        };
        self.act_on_targets(cx, ids, action, folder, confirmed, targets)
    }

    pub(super) fn act_on_targets(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, action: &str, folder: &str, confirmed: bool, targets: MailTargets) -> bool {
        if ids.is_empty() { return false; }
        // "slot": the controls labelled by [`Self::archive_slot`] (reader toolbar, message menus,
        // selection bar): Move to Inbox in Archive, Restore in Trash, else Archive. Every other
        // control says Archive and sends "archive", which stays Archive.
        let from_rows = matches!(targets, MailTargets::Rows | MailTargets::CompletedArchiveRows);
        let command = self.archive_slot_command(&ids, action, folder, from_rows);
        if from_rows {
            let (selection, command, view) = (ids.clone(), command.clone(), folder.to_string());
            if self.with_complete_rows(cx, &ids, move |sh, cx| {
                let targets = if command == SLOT { MailTargets::CompletedArchiveRows } else { MailTargets::Rows };
                sh.act_on_targets(cx, selection, &command, &view, false, targets);
            }) {
                return false;
            }
        }
        let adaptive_move = folder == mail::SEARCH && action == SLOT && command.starts_with("move:");
        let archive_label = self.completed_archive_question(&ids, folder, matches!(targets, MailTargets::CompletedArchiveRows));
        let action = command.as_str();
        let conversations = (from_rows && mail::all_conversation_rows(&ids)).then_some(ids.len());
        let expanded = adaptive_move || conversations.is_some() || matches!(targets, MailTargets::Members(_));
        let action = if from_rows { mail::resolve_row_toggle(&ids, action) }
            else if confirmed { action.to_string() } else { mail::resolve_toggle(&ids, action) };
        let mut ids = if from_rows { mail::action_ids(&ids) } else { ids };
        if folder == mail::SEARCH && action == "archive" && !expanded {
            ids.retain(|id| !mail::already_in_single_archive(id));
            if ids.is_empty() {
                self.status = "The selected messages are already in Archive.".into();
                cx.request_redraw_all();
                return false;
            }
        }
        let move_scope = match targets {
            MailTargets::Members(scope) => scope,
            _ if adaptive_move => Some(mail::archive_move_scope(&ids, &mail::acting_role(folder, &ids))),
            _ => None,
        };
        if move_scope.as_ref().is_some_and(|scope| !all_original_sources_present(&ids, scope)) {
            self.status = "The messages have left their original folders. Check the selection and try again.".as_warning();
            cx.request_redraw_all();
            return false;
        }
        if let Some(error) = self.resolved_shared_action_error(&ids, &action, folder) {
            self.status = error.as_warning();
            cx.request_redraw_all();
            return false;
        }
        // every account's rows are written through their own login, to their own account, in that
        // account's write lane (`write_client`; a unified row's bare id is some other message in
        // any other account). A login that is not connected here, or a move to a folder of
        // another account: refused before anything changes, never sent.
        let asked = action.clone();
        let action = match self.write_plan(&ids, &action) {
            Ok(a) => a,
            Err(why) => {
                self.status = if why == super::reader_actions::OTHER_ACCOUNT_FOLDER { Status::error(why) } else {
                    let retry_scope = if archive_label.is_some() { None } else { move_scope };
                    self.preflight_retry_status(why, ids, &asked, folder, expanded, retry_scope)
                };
                cx.request_redraw_all();
                return false;
            }
        };
        let action = action.as_str();
        // marked unread on purpose (any control): an expanded card of them in view is not marked
        // read again by itself (read tracking), under its list id or its server id
        // read or unread by hand: an automatic mark (or receipt) still waiting never follows
        if matches!(action, "read" | "read!" | "unread" | "unread!") { self.drop_held_activation(); }
        if matches!(action, "unread" | "unread!") {
            let kept: Vec<String> = ids.iter().flat_map(|id| [id.clone(), crate::unified::real_id(id).to_string()]).collect();
            self.rx.cards.keep_unread(&kept);
        }
        let folder = folder.to_string();
        // in a view over several mailboxes (Starred or search), each group acts from its own
        // folder's role (Delete in Trash is permanent, through the usual question; Spam in
        // Spam is Not spam); each of those groups goes out account by account
        let open = self.command_reader_id().unwrap_or("").to_string();
        let groups: Vec<(String, Vec<String>)> = mail::role_groups(&folder, &ids).into_iter()
            .flat_map(|(role, g)| super::reader_actions::by_source(&g).into_iter().map(move |(_, g)| (role.clone(), g)))
            .collect();
        let permanent = permanent_confirmations(&groups, action);
        if !confirmed && (archive_label.is_some() || !permanent.is_empty() || mail::ordinary_action_asks(action, ids.len())) {
            // the action as asked: the answer comes back through here and is checked again
            let targets = if expanded { MailTargets::Members(move_scope) } else { MailTargets::Messages };
            self.ask_open(super::folder_menu::Ask::Mail { ids, action: asked, generation: mail::list_generation(), folder, permanent, conversations, targets, archive_label });
            cx.request_redraw_all();
            return false;
        }
        let plan_rows = |group: &[String]| actions::run_resolved_rows_scoped(
            group, action, &folder, &open, &ids, expanded, move_scope.as_deref());
        if groups.len() > 1 {
            // star / read flip once, from the whole selection, for every group alike
            // one question for the whole selection, then every group unasked; the next message
            // to open is worked out from the whole selection
            let groups = actions::group_actions(groups, action);
            self.status.clear();
            // where every row sits before any group moves (each group's own capture sees the
            // list after the groups before it took their rows out)
            let (before, generation) = (mail::listed_rows(&ids), mail::list_generation());
            let mut planned: Vec<(actions::Planned, Vec<String>)> = Vec::new();
            let mut undo: Option<crate::undo::MailUndo> = None;
            for (_, g) in groups {
                let mut p = plan_rows(&g);
                if (p.plan.expanded || mail::records_plain_move(&p.plan.action)) && !self.demo {
                    if let Some(u) = p.undo.as_mut() { u.pending = g.clone(); }
                }
                if let Some(u) = p.undo.take() { match undo.as_mut() { Some(all) => all.merge(u), None => undo = Some(u) } }
                planned.push((p, g));
            }
            if let Some(u) = undo.as_mut() {
                let keep = u.ids();
                let selected: HashSet<_> = keep.iter().map(String::as_str).collect();
                u.rows = before.into_iter().filter(|(_, m)| m["id"].as_str().is_some_and(|i| selected.contains(i))).collect();
                u.generation = generation;
                // the toast counts the whole selection, not the first group
                u.text = actions::undo_text(&u.action, &keep, keep.len());
            }
            // one undo (and one toast) for the whole selection
            let seq = self.record_undo(undo);
            for (p, g) in planned { self.applied(cx, p, &g, &folder, seq); }
            cx.request_redraw_all();
            return true;
        }
        let mut p = plan_rows(&ids);
        if (p.plan.expanded || mail::records_plain_move(&p.plan.action)) && !self.demo {
            if let Some(u) = p.undo.as_mut() { u.pending = ids.clone(); }
        }
        self.status.clear();
        let seq = self.record_undo(p.undo.take());
        self.applied(cx, p, &ids, &folder, seq);
        cx.request_redraw_all();
        true
    }

    /// An action done locally: the list and reader follow, then the server is told. `seq`: its
    /// entry on the undo stack, forgotten when the write fails (the rows are back already).
    /// True when the write was sent (queued); false: nothing went out, the rows are back and the
    /// status says why.
    pub(super) fn applied(&mut self, cx: &mut Cx<'_, Msg>, p: actions::Planned, ids: &[String], folder: &str, seq: Option<u64>) -> bool {
        self.rx.last = format!("{} {} ok", p.plan.action, ids.join(","));
        self.after_local(cx, &p.plan);
        let Session::Live { client } = &self.session else {
            // nothing goes to a server: the change is final
            mail::settle(&p.revert, true);
            if p.plan.removed && self.open_tag.is_some() && self.mlist.rows.is_empty() { self.more_if_near_end(cx); }
            cx.request_redraw_all();
            return true;
        };
        let (session, user) = (client.clone(), client.login_key().to_owned());
        // the rows' own login and account (`queue_mail` through `owner_of`, checked before the
        // change was made), in that account's lane after its earlier writes: quick toggles reach
        // the server as they were made, and a mark-read on opening goes first
        let (c, deltas, revert, group) = (session.clone(), p.deltas.clone(), p.revert.clone(), ids.to_vec());
        let count_changes = p.count_changes;
        let retry = self.retry_mail_plan(ids.to_vec(), &p.plan, folder);
        // Retry acts from the folder the action ran from, not the one on screen when the server answers
        let retry_folder = folder.to_string();
        let queued = super::reader_actions::queue_mail(crate::writeq::global(), &session, &user, ids, p.plan, super::reader_actions::pool_login, move |plan, res| {
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                match res {
                    Ok(()) => {
                        if let Some(seq) = seq { sh.undo_stack.completed(seq, &group, &plan.restore_patches, &plan.restore_destinations); }
                        let failures: HashSet<_> = plan.failures.iter().map(|(id, _)| id.as_str()).collect();
                        let failed: Vec<_> = group.iter().filter(|id| failures.contains(crate::unified::real_id(id))).cloned().collect();
                        let unchanged = plan.unchanged_archive_rows(&group);
                        if !failed.is_empty() || !unchanged.is_empty() {
                            let dropped: Vec<_> = failed.iter().chain(&unchanged).cloned().collect();
                            let changes = deltas_for_rows(&count_changes, &dropped);
                            if let Some(seq) = seq { sh.undo_failed_group(seq, &dropped, &changes); }
                            actions::undo_counts(&changes);
                            mail::settle_partial(&revert, &failed);
                            mail::restore_move_rows(&revert, &unchanged);
                            sh.rows_put_back();
                        } else {
                            mail::settle(&revert, true);
                        }
                        if failed.is_empty() {
                            sh.writes_ok();
                            sh.reload_folders();
                            sh.sync_list();
                        } else {
                            sh.reload_folders();
                            sh.reload_list();
                            let reasons = plan.failures.iter().take(3).map(|(id, why)| format!("{id}: {why}")).collect::<Vec<_>>().join("\n");
                            sh.status = says::mail_rows_failed(plan.permanent, group.len() - unchanged.len(), &reasons, sh.retry_mail_plan(failed, &plan, &retry_folder));
                        }
                    }
                    Err(e) => {
                        let retry_ids = if let Some(not_sent) = &plan.not_sent {
                            let not_sent: HashSet<_> = not_sent.iter().map(String::as_str).collect();
                            let refused: HashSet<_> = plan.failures.iter().map(|(id, _)| id.as_str()).collect();
                            let unsent: Vec<_> = group.iter().filter(|id| not_sent.contains(crate::unified::real_id(id))).cloned().collect();
                            let rejected: Vec<_> = group.iter().filter(|id| refused.contains(crate::unified::real_id(id))).cloned().collect();
                            let unconfirmed: Vec<_> = group.iter().filter(|id| !plan.restore_destinations.contains_key(crate::unified::real_id(id))).cloned().collect();
                            if let Some(seq) = seq {
                                sh.undo_stack.completed(seq, &group, &plan.restore_patches, &plan.restore_destinations);
                                sh.undo_failed_group(seq, &unconfirmed, &deltas_for_rows(&count_changes, &unconfirmed));
                            }
                            actions::undo_counts(&deltas_for_rows(&count_changes, &rejected));
                            actions::undo_counts(&deltas_for_rows(&count_changes, &unsent));
                            if mail::restore_move_rows(&revert, &unsent) { sh.rows_put_back(); }
                            sh.writes_stale.failed();
                            sh.folders_changed(cx);
                            if !crate::writeq::unreachable(&e) { sh.writes_ok(); }
                            unsent
                        } else {
                            if let Some(seq) = seq { sh.undo_failed_group(seq, &group, &deltas); }
                            sh.write_failed(cx, &deltas, &revert, &e);
                            group.clone()
                        };
                        let message = format!("Could not {}{}: {e}", plan.action, super::reader_actions::account_note(&group));
                        sh.status = if retry_ids.is_empty() { Status::error(message) }
                            else { says::mail_write_failed(message, sh.retry_mail_plan(retry_ids, &plan, &retry_folder)) };
                        sh.rx.last = format!("{} failed: {e}", plan.action);
                    }
                }
                cx.request_redraw_all();
            });
        });
        if let Err(e) = queued {
            // a login gone since the change was checked: the rows go back, nothing is sent
            if let Some(seq) = seq { self.undo_failed_group(seq, ids, &p.deltas); }
            self.write_failed(cx, &p.deltas, &p.revert, &e);
            self.status = says::mail_write_failed(e, retry);
            cx.request_redraw_all();
            return false;
        }
        cx.request_redraw_all();
        true
    }

    pub(super) fn after_local(&mut self, cx: &mut Cx<'_, Msg>, plan: &mail::ApplyPlan) {
        if self.demo {
            if matches!(plan.action.as_str(), "pin" | "unpin") { mail::sort_demo_pins(); }
            let tags: Vec<_> = mail::action_keywords(&plan.action).into_iter().filter(|(key, _)| crate::tags::id_of_keyword(key).is_some()).collect();
            let tag_move = self.open_tag.is_some() && !plan.permanent && mail::uses_move_scope(&plan.action);
            for (keyword, on) in &tags { demo::edit_tags(&plan.ids, keyword, *on); }
            if tag_move { demo::move_tagged(&plan.ids, &plan.action, &plan.move_scope, &plan.archive_mode, self.demo_now); }
            if !tags.is_empty() || tag_move {
                if let Some(id) = self.open_tag.as_deref() {
                    self.demo_list = match &self.searching {
                        Some(search) => self.demo_search(search),
                        None => self.demo_tag_list(id),
                    };
                    crate::listcache::with(|cache| cache.clear());
                }
            }
        }
        self.mlist.rebuild(mail::list_rows());
        self.folders_changed(cx);
        if plan.close_reader {
            match plan.open_next.clone() {
                Some(next) => { self.mlist.select_id(&next); self.open_message(cx, &next); }
                None if self.reading => {
                    self.close_reader(cx);
                    self.back_to_list(cx);
                }
                None => self.close_reader(cx),
            }
        } else {
            self.refresh_retained_header();
        }
    }

    /// The header follows the message's state even while the list owns command targeting.
    pub(super) fn refresh_retained_header(&mut self) {
        let Some(row) = self.reader.guard.current().map(str::to_owned) else { return; };
        let Some(m) = mail::email(&row) else { return; };
        self.ai_note_link_policy(&row, crate::assistant::tools::mail::message_links_off(&m));
        if let Some(h) = self.reader.head.as_mut() {
            h.flagged = m["keywords"]["$flagged"] == true;
            h.tags = rp::tag_chips(&m);
            let junk = self.searching.is_none() && self.open.as_deref().is_some_and(|folder| mail::mailbox_role(folder) == "junk");
            h.avatar_sender.junk = junk || mail::in_junk(&m);
        }
    }

    /// The composer placeholder for `kind` of the open message (or the list's single selection).
    pub(super) fn compose(&mut self, cx: &mut Cx<'_, Msg>, kind: Kind, from_list: bool) {
        self.compose_for(cx, kind, self.targets(from_list));
    }

    /// Answers (or forwards) message `id`: the open message's full copy when it is that one, else once
    /// it is fetched. The list's copy has no Reply-To, delivery headers, message id or text.
    fn compose_for(&mut self, cx: &mut Cx<'_, Msg>, kind: Kind, ids: Vec<String>) {
        let [id] = ids.as_slice() else {
            self.status = "Select one message to reply or forward.".as_info();
            return;
        };
        if kind == Kind::Forward {
            return self.card_answer_id(cx, kind, id);
        }
        let m = self.rx.msg.as_deref()
            .filter(|m| self.rx.shown_row.as_deref() == Some(id.as_str()) || m["id"] == id.as_str())
            .cloned();
        match m {
            Some(m) => self.compose_answer(cx, kind, id, &m),
            None if mail::email(id).is_some() => self.load_and_answer(cx, kind, id, None),
            None => self.status = "Open a message to answer it.".as_info(),
        }
    }

    /// The state the toolbar's buttons act on and their tips name: the open message is
    /// (starred, unread, in Spam).
    pub(super) fn reader_tool_state(&self) -> (bool, bool, bool) {
        match self.reader_scope() {
            Some(scope) => self.scope_state(&scope),
            None => (false, false, false),
        }
    }

    /// Star, unread and Spam as the messages of `scope` have them: a whole group read as one row
    /// (`mail::row_view`), a card as that message. What the toolbar's tips, the More menu's labels
    /// and the commands they run all go by.
    pub(super) fn scope_state(&self, scope: &ReaderScope) -> (bool, bool, bool) {
        let (flagged, unread, ids) = match scope {
            ReaderScope::Group { row, .. } => {
                let m = mail::row_view(row);
                (m.as_ref().is_some_and(|m| crate::thread_rows::any_keyword(m, "$flagged")),
                    m.as_ref().is_some_and(crate::thread_rows::unread), vec![row.clone()])
            }
            // one message: its own marks (the list's copy first: it takes each mark at once, the
            // fetched body's can be older)
            ReaderScope::Card(id) | ReaderScope::Open(id) => {
                let m = mail::email(id).or_else(|| self.card_message(id));
                (m.as_ref().is_some_and(|m| m["keywords"]["$flagged"] == true),
                    m.as_ref().is_some_and(|m| m["keywords"]["$seen"] != true), vec![id.clone()])
            }
        };
        (flagged, unread, self.acting_role(&ids) == "junk")
    }

    /// A toolbar button: in the scope captured when its press began (`press_scope`; the press
    /// takes the keyboard's ring away before the click), else the one shown now.
    pub(super) fn reader_tool(&mut self, cx: &mut Cx<'_, Msg>, t: Tool) {
        let scope = match self.rx.press_scope.take() {
            Some((pressed, scope)) if pressed == t => Some(scope),
            _ => self.reader_scope(),
        };
        self.reader_tool_in(cx, t, scope);
    }

    /// A toolbar button (or its row in More) acting on `scope`.
    pub(super) fn reader_tool_in(&mut self, cx: &mut Cx<'_, Msg>, t: Tool, scope: Option<ReaderScope>) {
        if let Some(error) = self.shared_tool_error(t) {
            self.status = error.as_warning();
            return cx.request_redraw_all();
        }
        let Some(scope) = scope else { return };
        let (flagged, unread, junk) = self.scope_state(&scope);
        match t {
            Tool::Reply => self.scope_compose(cx, &scope, Kind::primary_reply()),
            Tool::ReplyAll => self.scope_compose(cx, &scope, Kind::alternate_reply()),
            Tool::More => {
                let r = self.focus_rect(cx, Fid::ReaderTool(Tool::More)).unwrap_or_else(|| self.frame(cx).reader);
                let y = r.y + r.h.min(self.m.toolbar_h);
                self.more_menu(cx, (r.right(), y), scope);
            }
            Tool::Move => self.scope_picker(cx, scope),
            Tool::Tag => { let r = self.reader.tool_rect(Tool::Tag).unwrap_or_default(); self.scope_tags(cx, scope, (r.x, r.bottom())); }
            t => match actions::tool_action(t, flagged, unread, junk) {
                Some(Do::Compose(k)) => self.scope_compose(cx, &scope, k),
                Some(Do::Mail(a)) => {
                    // the toolbar's Archive is labelled by the folder (`reader_pane::set_archive_as`)
                    let a = if t == Tool::Archive { SLOT.to_string() } else { a };
                    self.act_scope(cx, scope, &a);
                }
                None => {}
            },
        }
    }

    /// Whether `scope` is a card other than the open message's (the ring's card).
    fn scope_is_ring_card(&self, scope: &ReaderScope) -> bool {
        matches!(scope, ReaderScope::Card(id) if self.reader.guard.current() != Some(id.as_str()))
    }

    /// The one place a reader gesture's mail action runs: on exactly the messages its scope named
    /// when it began. A group runs only while it still holds the messages it held then (else
    /// nothing is done and the status says why); a card other than the open message acts as its
    /// own menu does; the open message alone otherwise.
    pub(super) fn act_scope(&mut self, cx: &mut Cx<'_, Msg>, scope: ReaderScope, action: &str) -> bool {
        match scope {
            ReaderScope::Group { row, frozen, .. } => {
                if !mail::frozen_holds(&frozen) { return self.group_changed(cx); }
                self.act(cx, vec![row], action, true)
            }
            ReaderScope::Card(id) if self.reader.guard.current() != Some(id.as_str()) => {
                // the Archive slot is the card's own: Restore in Trash, Move to Inbox in Archive
                let slot = (action == SLOT).then(|| self.archive_slot(std::slice::from_ref(&id), mail::CONV, false)).flatten();
                let action = slot_action(action, &slot).to_string();
                self.card_act(cx, vec![id], &action);
                true
            }
            ReaderScope::Card(id) | ReaderScope::Open(id) => self.act(cx, vec![id], action, false),
        }
    }

    /// A gesture whose group changed before it ran: nothing done, the status says why.
    pub(super) fn group_changed(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        self.status = mail::GROUP_CHANGED.as_warning();
        self.rx.last = "refused: the group changed".into();
        cx.request_redraw_all();
        false
    }

    /// Move to… for `scope`.
    pub(super) fn scope_picker(&mut self, cx: &mut Cx<'_, Msg>, scope: ReaderScope) {
        match scope {
            ReaderScope::Group { row, frozen, .. } => {
                if !mail::frozen_holds(&frozen) { self.group_changed(cx); return; }
                self.open_picker_for(cx, vec![row], true);
            }
            ReaderScope::Card(id) | ReaderScope::Open(id) => self.open_picker_for(cx, vec![id], false),
        }
    }

    /// The tag menu for `scope`.
    pub(super) fn scope_tags(&mut self, cx: &mut Cx<'_, Msg>, scope: ReaderScope, at: (f32, f32)) {
        match scope {
            ReaderScope::Group { row, frozen, .. } => {
                if !mail::frozen_holds(&frozen) { self.group_changed(cx); return; }
                self.tag_menu_ids(cx, vec![row], true, at);
            }
            ReaderScope::Card(id) | ReaderScope::Open(id) => self.tag_menu_ids(cx, vec![id], false, at),
        }
    }

    /// An answer (Reply, Reply all, Forward) from the reader: the ring's card's, else the open message's.
    pub(super) fn scope_compose(&mut self, cx: &mut Cx<'_, Msg>, scope: &ReaderScope, k: Kind) {
        match scope {
            ReaderScope::Card(id) if self.scope_is_ring_card(scope) => self.card_answer_id(cx, k, &id.clone()),
            // a whole similar-emails group ("All N"): its newest message, as a conversation answers
            // without a ring, whichever message was opened last ("Reply to newest")
            ReaderScope::Group { row, .. } => self.card_answer_id(cx, k, &row.clone()),
            _ => self.compose(cx, k, false),
        }
    }

    /// A mail key (r, R, a, f, s, e, #, Delete, u, I, !, v, l, z, the `g` sequences) in the list
    /// or the reader, as `shortcuts::resolve` names it: single keys do nothing while
    /// single-key shortcuts are off. True: taken.
    pub(super) fn mail_key(&mut self, cx: &mut Cx<'_, Msg>, name: &KeyName, mods: Mods, from_list: bool) -> bool {
        use crate::shortcuts::{self as keys, Action};
        if mods.ctrl || mods.alt { return false; }
        let ctx = keys::Ctx {
            has_mail: !self.targets(from_list).is_empty(),
            g_pending: self.go_live.take().is_some_and(|t| t.elapsed() < keys::GO_TO_SEQUENCE),
            ..self.key_ctx()
        };
        let action = match keys::resolve_key(keys::Place::Mail, ctx, name, mods) {
            Action::ArmGo => { self.go_armed = Some(std::time::Instant::now()); return true; }
            Action::GoTo(to) => { self.go_armed = None; return self.go_to(cx, to); }
            Action::Undo => { self.undo_last(cx); return true; }
            Action::Mail(a) => a,
            _ => return false,
        };
        // in the reader, the keys act on the scope the toolbar shows (`reader_scope`: the whole
        // similar-emails group, the ring's card, or the open message), through the same path
        let scope = if from_list { None } else { self.reader_scope() };
        match action {
            "tag-menu" => {
                let at = if from_list { self.pointer } else { self.reader.tool_rect(Tool::Tag).map(|r| (r.x, r.bottom())).unwrap_or(self.pointer) };
                match scope { Some(scope) => self.scope_tags(cx, scope, at), None => self.tag_menu(cx, from_list, at) }
                return true;
            }
            "move-menu" => {
                match scope { Some(scope) => self.scope_picker(cx, scope), None => self.open_picker(cx, from_list) }
                return true;
            }
            _ => {}
        }
        match actions::action_do(action) {
            Some(Do::Compose(k)) => match &scope { Some(scope) => self.scope_compose(cx, scope, k), None => self.compose(cx, k, from_list) },
            Some(Do::Mail(a)) => {
                // in the reader E is the Archive slot, as its button (Restore in Trash, Move to Inbox
                // in Archive); in the list, the slot in a search as before
                let action = if a == "archive" && (scope.is_some() || self.mail_action_folder() == mail::SEARCH) { SLOT } else { &a };
                match scope {
                    Some(scope) => { self.act_scope(cx, scope, action); }
                    None => { let ids = self.targets(from_list); self.act(cx, ids, action, from_list); }
                }
            }
            None => return false,
        }
        true
    }

    /// The second key of a `g` sequence: the folder (or view) it names. False: there is none.
    pub(super) fn go_to(&mut self, cx: &mut Cx<'_, Msg>, to: &str) -> bool {
        let id = match to {
            "starred" => Some(mail::STARRED.to_string()),
            // no "All mail" view yet: Archive is the nearest (Bulwark's "all" is every message)
            "all" => mail::role_id("archive"),
            role => mail::role_id(role),
        };
        match id {
            Some(id) => { self.open_folder(cx, &id); cx.request_redraw_all(); true }
            None => false,
        }
    }

    /// What the reader's toolbar, its More menu and its keys act on now (see [`ReaderScope`]): with
    /// a similar-emails group stacked, the card the keyboard's ring is on, else the whole group;
    /// otherwise the open message. The scope label shows the same (`reader_scope_label`).
    pub(super) fn reader_scope(&self) -> Option<ReaderScope> {
        let open = self.command_reader_id()?.to_string();
        // (a ring whose card scrolled out of sight is no target: the toolbar never acts on it)
        // the ring on a card, in any conversation: that message (the toolbar acts where the
        // keyboard is). On a folded divider ("2 more messages") there is no one message: a
        // similar-emails group's whole group, labelled so; a conversation's open message
        if let Some((_, id)) = self.ring_target() { return Some(ReaderScope::Card(id)); }
        if !self.group_stacked() { return Some(ReaderScope::Open(open)); }
        Some(match mail::similar_row_of(&open) {
            Some((row, n)) => ReaderScope::Group { frozen: mail::freeze(std::slice::from_ref(&row)), row, n },
            None => ReaderScope::Open(open),
        })
    }

    /// The card the keyboard's ring is on, as a target: the one resolver every reader path asks
    /// (the toolbar, the keys, the keyboard menu, the palette, the answers). Only while the
    /// keyboard is in the reader and the card is in view: a ring on a card that a scroll or a
    /// smaller window took out of sight targets nothing. None on a divider too.
    pub(super) fn ring_target(&self) -> Option<(usize, String)> {
        if !self.reader.kb_focus || !self.focus.is_focused(super::Fid::Reader) || !self.reader.ring_in_view() { return None; }
        let c = self.reader.conv.as_ref()?;
        let crate::ui::thread_view::Entry::Card(i) = c.focus_entry() else { return None };
        c.cards.get(i).map(|k| (i, k.id.clone()))
    }

    /// A similar-emails group is stacked in the reader: two or more of its cards show.
    pub(super) fn group_stacked(&self) -> bool {
        self.reader.similar && self.reader.conv.as_ref().is_some_and(|c| c.len() > 1)
    }

    /// The Archive button's name in the scope shown: Restore in Trash, Move to Inbox in Archive,
    /// for the ring's card from the card's own folder.
    pub(super) fn scope_archive_label(&self) -> Option<&'static str> {
        let (ids, folder, rows) = match self.reader_scope()? {
            ReaderScope::Group { row, .. } => (vec![row], self.mail_action_folder().to_string(), true),
            ReaderScope::Card(id) if self.reader.guard.current() != Some(id.as_str()) => (vec![id], mail::CONV.to_string(), false),
            ReaderScope::Card(id) | ReaderScope::Open(id) => (vec![id], self.mail_action_folder().to_string(), false),
        };
        self.archive_slot(&ids, &folder, rows).map(|(_, label)| label)
    }

    /// The label beside the reader's toolbar (`Look::scope`), from the same scope the actions use.
    pub(super) fn reader_scope_label(&self) -> Option<String> {
        // a similar-emails group's label (a conversation's ring shows on its card)
        if !self.group_stacked() { return None; }
        scope_label(self.reader_scope().as_ref())
    }

    // ---------------- menus ----------------

    pub(super) fn set_menu_targets(&mut self, ids: Vec<String>, from_list: bool) {
        self.rx.menu_threads = if from_list { mail::menu_threads(&ids) } else { Default::default() };
        self.rx.menu_frozen = if from_list { mail::freeze(&ids) } else { Default::default() };
        self.rx.menu_scope = None;
        self.rx.menu_for = ids;
        self.rx.menu_expand = from_list;
    }

    fn current_menu_targets(&self) -> Vec<String> {
        mail::menu_row_ids(&self.rx.menu_for, &self.rx.menu_threads)
    }

    pub(super) fn mail_menu(&mut self, cx: &mut Cx<'_, Msg>, at: (f32, f32), ids: Vec<String>, items: Vec<Item<Pick>>, from_list: bool) {
        self.mail_menu_w(cx, at, ids, items, 220.0, from_list);
    }

    /// The same with a least width (the tag flyout is 260 wide in the mock).
    pub(super) fn mail_menu_w(&mut self, cx: &mut Cx<'_, Msg>, at: (f32, f32), ids: Vec<String>, items: Vec<Item<Pick>>, width: f32, from_list: bool) {
        let mut m = Menu::new(items, at.0, at.1, false).access_keys(true).min_width(width);
        m.set_high_contrast(cx.high_contrast());
        self.set_menu_targets(ids, from_list);
        self.menu = Some(m.into());
        cx.request_redraw_all();
    }

    /// The context menu of the open message (`from_list`: of the list's selection) at a point.
    pub(super) fn context_menu(&mut self, cx: &mut Cx<'_, Msg>, at: (f32, f32), from_list: bool) {
        let ids = self.targets(from_list);
        let Some(nodes) = self.message_menu_items(&ids, from_list) else { return };
        self.set_menu_targets(ids, from_list);
        self.menu = Some(WinMenu::tree(nodes, at, 240.0, cx.high_contrast()));
        cx.request_redraw_all();
    }

    /// The rows of the message menu for `ids` (the body's menu appends them too, `window/body_ctx.rs`):
    /// Tag opens the tags beside it (a cascade), where it used to swap the menu for the tag menu.
    pub(super) fn message_menu_items(&self, ids: &[String], from_list: bool) -> Option<Vec<MarkedNode<Pick>>> {
        // the menu's own message: the list's copy, or the open message only when it is that one;
        // from the list, the row as a whole (a similar-emails group's every message, `row_view`),
        // so the labels say what the action will do
        let first = menu_message(ids, |i| if from_list { mail::row_view(i) } else { mail::email(i) }, self.rx.msg.as_deref())?;
        let flagged = if from_list { crate::thread_rows::any_keyword(&first, "$flagged") } else { first["keywords"]["$flagged"] == true };
        let unread = if from_list { crate::thread_rows::unread(&first) } else { first["keywords"]["$seen"] != true };
        let junk = self.acting_role(ids) == "junk";
        let one = ids.len() == 1;
        let d = |c: Cmd| Pick::Do(c);
        // the mockup's order (kit mail-context-menu): answer / mark / file / delete, Delete in the error ink
        let mut items: Vec<MarkedItem<Pick>> = Vec::new();
        if one {
            // a similar-emails group's row answers its newest message, and says so (as the toolbar
            // and the palette do for "All N")
            let newest = from_list && mail::similar_row_of(&ids[0]).is_some();
            let (reply, all, fwd) = if newest { ("&Reply to newest", "Reply &all to newest", "&Forward newest") } else { ("&Reply", "Reply &all", "&Forward") };
            items.push(Item::new(d(Cmd::Compose(Kind::Reply)), reply).icon(icons::REPLY).hint("R").into());
            items.push(Item::new(d(Cmd::Compose(Kind::ReplyAll)), all).icon(icons::REPLY_ALL).hint("Shift+R").into());
            items.push(Item::new(d(Cmd::Compose(Kind::Forward)), fwd).icon(icons::FWD).hint("F").into());
            // Sent mail: send it again, changed (Bulwark 1.22.2 #1781)
            if self.draft_is_ours(&ids[0]) && edit_as_new_offered(&mail::acting_role(self.open.as_deref().unwrap_or(mail::CONV), ids), &first) {
                items.push(Item::new(d(Cmd::EditAsNew), "Edit as &new").icon(icons::EDIT).into());
            }
        }
        let folder = self.mail_action_folder();
        let enabled = |action| if from_list { self.list_action_error(ids, action).is_none() }
            else { self.shared_action_error(ids, action, folder).is_none() };
        // Archive in Archive is Move to Inbox; in Trash, Restore comes first after answering
        let slot = self.archive_slot(ids, folder, from_list).map(|(_, label)| label);
        if slot == Some("Restore") {
            let mut restore = Item::new(d(Cmd::Mail(SLOT.into())), "Rest&ore").icon(icons::RECENT).enabled(enabled(SLOT));
            if !items.is_empty() { restore = restore.sep(); }
            items.push(restore.into());
        }
        let mark_sep = !items.is_empty();
        let mut mark = Item::new(d(Cmd::Mail(if unread { "read!" } else { "unread!" }.into())), if unread { "Mark as r&ead" } else { "Mark as &unread" }).icon(icons::UNREAD).hint(if unread { "Shift+I" } else { "U" }).enabled(enabled("read"));
        if mark_sep { mark = mark.sep(); }
        items.push(mark.into());
        items.push(Item::new(d(Cmd::Mail(if flagged { "unstar" } else { "star" }.into())), if flagged { "Uns&tar" } else { "&Star" }).icon(icons::STAR).hint("S").enabled(enabled("star")).into());
        // Pin is a mark like the others: offered wherever the row's own account can be written
        if one && self.can_write_row(&ids[0]) {
            let pinned = if from_list { crate::thread_rows::any_keyword(&first, "$pinned") } else { first["keywords"]["$pinned"] == true };
            let (key, label) = if pinned { ("unpin", "Unpin") } else { ("pin", "Pin") };
            items.push(Item::new(d(Cmd::Mail(key.into())), label).icon(mdshared_ui::glyph::PIN).enabled(enabled(key)).into());
        }
        let move_row = items.len();
        let move_item = Item::new(d(Cmd::Move), "&Move to…").icon(icons::MOVE_TO).enabled(enabled("move")).sep();
        items.push(move_item.clone().into());
        let tag_row = items.len();
        items.push(Item::new(d(Cmd::Tag), "&Tag").icon(icons::TAG).enabled(enabled("tag")).into());
        match slot {
            Some("Restore") => {}
            Some(_) => items.push(Item::new(d(Cmd::Mail(SLOT.into())), "Move to &Inbox").icon(icons::INBOX).hint("E").enabled(enabled(SLOT)).into()),
            None => items.push(Item::new(d(Cmd::Mail(SLOT.into())), "Arc&hive").icon(icons::ARCHIVE).hint("E").enabled(enabled(SLOT)).into()),
        }
        items.push(Item::new(d(Cmd::Mail(if junk { "notspam" } else { "spam" }.into())), if junk { "&Not spam" } else { "Report s&pam" }).icon(icons::SPAM).hint("!").enabled(enabled(if junk { "notspam" } else { "spam" })).into());
        items.push(Item::new(d(Cmd::Mail("delete".into())), "&Delete").icon(icons::DELETE).hint("Delete").enabled(enabled("delete")).danger());
        // right under Delete, in the reader: the whole conversation (Bulwark 1.22.1 delete_conversation)
        if let Some(label) = self.delete_conversation_label(ids, from_list) {
            items.push(Item::new(d(Cmd::Mail(DELETE_CONVERSATION.into())), label).icon(icons::DELETE).enabled(self.delete_conversation_allowed(ids)).danger());
        }
        // "Find emails from <sender>": the search box with from:
        if let Some(addr) = first["from"][0]["email"].as_str().filter(|_| one) {
            let who = first["from"][0]["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(addr).to_string();
            items.push(Item::new(d(Cmd::Mail(format!("find-from:{addr}"))), menu::escape_access(&format!("Find emails from {who}"))).icon(icons::SEARCH).sep().into());
        }
        // Each account opens a third level when its folders arrive.
        let copies = self.copy_rows(ids);
        let copy_row = items.len();
        if !copies.is_empty() {
            items.push(Item::new(d(Cmd::CopyAccount), "Copy to").icon(mdshared_ui::glyph::COPY).sep().into());
        }
        let tags = if enabled("tag") { self.tag_rows(ids, from_list) } else { vec![] };
        Some(items.into_iter().enumerate().map(|(i, it)| {
            if i == move_row { return self.move_picker_node(move_item.clone(), ids); }
            let kids: Vec<MarkedNode<Pick>> = if i == tag_row { tags.iter().cloned().map(MarkedNode::new).collect() }
                else if i == copy_row { copies.clone() } else { vec![] };
            let node = MarkedNode::submenu(it, kids);
            if i == tag_row { node.with_filter("Tag as…") } else { node }
        }).collect())
    }

    /// "Delete conversation" for the open message's menu: only in the reader, for one message
    /// whose conversation the list holds with more than one message ("forever" where Delete would
    /// destroy, as Bulwark's `bulkDeleteIsPermanent`).
    pub(super) fn delete_conversation_label(&self, ids: &[String], from_list: bool) -> Option<&'static str> {
        if from_list || ids.len() != 1 { return None; }
        let row = mail::conversation_row_of(&ids[0])?;
        let members = mail::action_ids(&[row]);
        let forever = mail::role_groups(self.mail_action_folder(), &members).iter().all(|(role, _)| mail::delete_destroys(role));
        Some(if forever { "Delete conversation &forever" } else { "Delete &conversation" })
    }

    fn delete_conversation_allowed(&self, ids: &[String]) -> bool {
        ids.first().and_then(|id| mail::conversation_row_of(id))
            .is_some_and(|row| self.list_action_error(&[row], "delete").is_none())
    }

    pub(super) fn more_menu(&mut self, cx: &mut Cx<'_, Msg>, at: (f32, f32), scope: ReaderScope) {
        // the scope the More button was pressed in: a whole similar-emails group's rows are its
        // row (frozen, as a list menu is), a card its own message, else the open message
        let (ids, rows) = match &scope {
            ReaderScope::Group { row, .. } => (vec![row.clone()], true),
            ReaderScope::Card(id) if self.scope_is_ring_card(&scope) => (vec![id.clone()], false),
            _ => (self.targets(false), false),
        };
        let (scope_flagged, scope_unread, _) = self.scope_state(&scope);
        let d = |c: Cmd| Pick::Do(c);
        let folder = self.mail_action_folder();
        let enabled = |action| self.shared_action_error(&ids, action, folder).is_none();
        let overflow = self.reader.hidden_tools();
        let junk = self.acting_role(&ids) == "junk";
        let mark_seen = scope_unread;
        let mut items: Vec<MarkedItem<Pick>> = Vec::new();
        let mut tag_row = None;
        let mut move_row = None;
        for t in overflow.iter().copied().chain([Tool::Move, Tool::Tag].into_iter().filter(|t| !overflow.contains(t))) {
            let cmd = match t {
                Tool::Move => Cmd::Move,
                Tool::Tag => { tag_row = Some(items.len()); Cmd::Tag }
                Tool::Unread => Cmd::ReaderSeen(mark_seen),
                _ => Cmd::ReaderTool(t),
            };
            let label = match t {
                Tool::Move => "&Move to…",
                Tool::Tag => "&Tag",
                Tool::Star if scope_flagged => "Unstar",
                Tool::Unread => reader_seen_action(mark_seen).0,
                Tool::Spam => if junk { "Not spam" } else { "Report spam" },
                _ => t.label(),
            };
            let item = Item::new(d(cmd), label).icon(t.icon()).enabled(self.shared_tool_error(t).is_none());
            if t == Tool::Move { move_row = Some((items.len(), item.clone())); }
            items.push(if t == Tool::Delete { item.danger() } else { item.into() });
        }
        // after the tools, where Delete is when the toolbar has no room for it (Bulwark: right under Delete)
        if let Some(label) = self.delete_conversation_label(&ids, false) {
            items.push(Item::new(d(Cmd::Mail(DELETE_CONVERSATION.into())), label).icon(icons::DELETE).enabled(self.delete_conversation_allowed(&ids)).danger());
        }
        let base_items = items.len();
        if let Some(id) = ids.first().filter(|id| self.can_write_row(id)) {
            let pinned = mail::email(id).is_some_and(|m| m["keywords"]["$pinned"] == true);
            items.push(Item::new(d(Cmd::Mail(if pinned { "unpin" } else { "pin" }.into())),
                if pinned { "Unpin" } else { "Pin" }).icon(mdshared_ui::glyph::PIN).enabled(enabled("pin")).into());
        }
        // Bulwark's "Export as .eml" (the desktop's Save as): the open message's own file, read
        // through its own login and account (not offered when that login is not connected)
        let reachable = self.demo || self.reader_client().is_some();
        // the rows about one message's own file and body serve the scope's one message: the open
        // one; for the ring's card only Forward as attachment (its own file); none for a whole
        // group ("All N" is not one message)
        // the rows about one message's own file and body serve the scope's one message: the open
        // message, or the ring's card with its own id, account, file and attachments; none for a
        // whole group ("All N" is not one message)
        let card = self.scope_is_ring_card(&scope);
        let one: Option<(String, Value)> = match &scope {
            ReaderScope::Group { .. } => None,
            ReaderScope::Card(id) if card => self.scope_message(id).map(|m| (id.clone(), m)),
            _ => self.rx.shown_row.clone().zip(self.rx.msg.as_deref().cloned()),
        };
        let open_message = one.is_some() && !card;
        if let Some((id, m)) = one.as_ref().filter(|(_, m)| reachable && (m["blobId"].is_string() || self.demo)) {
            let source = if !card && crate::reader::source_raw().is_some() { "Back to message" } else { "View source" };
            items.push(Item::new(d(Cmd::Source), source).icon(icons::MORE).sep().into());
            items.push(Item::new(d(Cmd::ForwardAttachment), "Forward as attachment").icon(icons::FWD).into());
            let one_ids = std::slice::from_ref(id);
            if self.draft_is_ours(id) && edit_as_new_offered(&mail::acting_role(if card { mail::CONV } else { folder }, one_ids), m) {
                items.push(Item::new(d(Cmd::EditAsNew), "Edit as &new").icon(icons::EDIT).into());
            }
            items.push(Item::new(d(Cmd::SaveEml), "Save as .e&ml\u{2026}").icon(mdshared_ui::glyph::DOWNLOAD).into());
            // a template takes the body: a card's once it is loaded
            let body = !card || self.reader.cards.get(id).is_some_and(|b| b.msg.is_some());
            if body && self.can_save_template_of(id) {
                items.push(Item::new(d(Cmd::SaveTemplate), "Save as &template\u{2026}").icon(icons::MORE).into());
            }
            if self.can_reader_files() {
                items.push(Item::new(d(Cmd::Files(None)), "Save to Files…").icon(icons::FOLDER).into());
            }
        }
        // Bulwark 1.22.0 "Create event…": where there is a calendar to put it in
        let has_calendar = self.demo || matches!(&self.session, Session::Live { client, .. } if client.has(crate::calendar::CAL));
        // only for the open message: the menu also serves a list row's More and selections
        let open_one = one.is_some() && (card || (open_message && ids.len() == 1 && self.rx.msg.is_some() && self.rx.shown_row.as_deref() == Some(ids[0].as_str())));
        if has_calendar && open_one {
            items.push(Item::new(d(Cmd::CreateEvent), "Create event\u{2026}").icon(icons::CALENDAR).into());
        }
        // the sender rows (a filter, a block, a contact) are the scope's message's sender: the ring's
        // card, else the open message (a similar-emails group's members share one address)
        let sender_id = match &scope {
            ReaderScope::Card(id) if card => Some(id.clone()),
            _ => self.rx.shown_row.clone(),
        };
        let can_rules = self.demo || matches!(&self.session, Session::Live { client, .. } if client.has("urn:ietf:params:jmap:sieve"));
        if can_rules && sender_id.as_deref().is_some_and(|id| self.rules_subject(id).is_some()) {
            items.push(Item::new(d(Cmd::Rules), "Filter from this message…").icon(icons::TAG).sep().into());
            items.push(Item::new(d(Cmd::BlockSender), "Block sender…").icon(icons::SPAM).into());
        }
        if sender_id.as_deref().and_then(|id| self.scope_message(id)).is_some_and(|m| m["from"][0]["email"].as_str().is_some_and(crate::reader::valid_email)) {
            items.push(Item::new(d(Cmd::AddSender), "Add sender to contacts").icon(icons::USER).into());
        }
        let files = match &one { Some((_, m)) if card => card_files(m).len(), Some(_) => self.reader.atts.len(), None => 0 };
        if reachable && files > 1 {
            let mut all = Item::new(d(Cmd::DownloadAll), "&Download all attachments").icon(mdshared_ui::glyph::DOWNLOAD);
            if items.len() == base_items { all = all.sep(); }
            items.push(all.into());
        }
        if self.reader.conv.is_some() {
            items.push(Item::new(d(Cmd::Thread(true)), "E&xpand all").hint(";").sep().into());
            items.push(Item::new(d(Cmd::Thread(false)), "&Collapse all").hint(":").into());
        }
        if self.ai_enabled() {
            items.push(Item::new(d(Cmd::Assistant), "AI assistant").hint("Ctrl+Shift+Y").sep().into());
        }
        let copies = self.copy_rows(&ids);
        let copy_row = items.len();
        if !copies.is_empty() {
            items.push(Item::new(d(Cmd::CopyAccount), "Copy to").icon(mdshared_ui::glyph::COPY).sep().into());
        }
        // Tag opens the tags beside it (a cascade under the button, at its right edge)
        let tags = if enabled("tag") { self.tag_rows(&ids, rows) } else { vec![] };
        let nodes: Vec<MarkedNode<Pick>> = items.into_iter().enumerate().map(|(i, it)| {
            if let Some((_, item)) = move_row.as_ref().filter(|(row, _)| *row == i) {
                return self.move_picker_node(item.clone(), &ids);
            }
            let tag = tag_row == Some(i);
            let kids: Vec<MarkedNode<Pick>> = if tag { tags.iter().cloned().map(MarkedNode::new).collect() }
                else if i == copy_row { copies.clone() } else { vec![] };
            let node = MarkedNode::submenu(it, kids);
            if tag { node.with_filter("Tag as…") } else { node }
        }).collect();
        // the menu hangs from the button, kept on screen (right-aligned at the window's edge)
        if let ReaderScope::Group { frozen, .. } = &scope {
            // the frozen group of the press, not a fresh one: what the label said then
            self.set_menu_targets(ids, true);
            self.rx.menu_frozen = frozen.clone();
        } else {
            self.set_menu_targets(ids, false);
        }
        self.rx.menu_scope = Some(scope);
        let anchor = self.focus_rect(cx, Fid::ReaderTool(Tool::More))
            .unwrap_or(Rect::new(at.0 - 1.0, at.1 - 1.0, 1.0, 1.0));
        self.menu = Some(WinMenu::tree_right(nodes, anchor, 220.0, cx.high_contrast()));
        cx.request_redraw_all();
    }

    /// Reply all's menu half: the three ways to answer.
    pub(super) fn reply_menu(&mut self, cx: &mut Cx<'_, Msg>) {
        let r = self.reader.tool_rect(Tool::ReplyAll).unwrap_or_default();
        let d = |k: Kind| Pick::Do(Cmd::Compose(k));
        let items = vec![
            Item::new(d(Kind::Reply), "&Reply").icon(icons::REPLY).hint("R"),
            Item::new(d(Kind::ReplyAll), "Reply &all").icon(icons::REPLY_ALL).hint("Shift+R"),
            Item::new(d(Kind::Forward), "&Forward").icon(icons::FWD).hint("F"),
        ];
        let ids = self.targets(false);
        let scope = self.reader_scope();
        self.mail_menu(cx, (r.x, r.bottom()), ids, items, false);
        // its answers go where the toolbar's do (`scope_compose`)
        self.rx.menu_scope = scope;
    }

    /// The open message's sender menu (a click on its avatar, name or address): the body's mailto
    /// rows (copy the address, add to contacts) with Write to and the sender's mail. Nothing
    /// offers when the header has no usable address for it.
    pub(super) fn sender_menu(&mut self, cx: &mut Cx<'_, Msg>) {
        if !self.reader.is_ready() { return; }
        let Some(address) = self.reader.head.as_ref().map(|h| h.email.trim().to_string()).filter(|a| crate::reader::valid_email(a)) else { return };
        let r = self.reader.part_rect(Part::Sender).unwrap_or_default();
        let d = |c: Cmd| Pick::Do(c);
        let mut items = vec![
            Item::new(d(Cmd::CopyAddress(address.clone())), "Copy a&ddress").icon(mdshared_ui::glyph::COPY),
            Item::new(d(Cmd::ComposeTo(address.clone())), "&Write to").icon(icons::EDIT),
            Item::new(d(Cmd::Mail(format!("find-from:{address}"))), "&Mails from this sender").icon(icons::SEARCH),
        ];
        // Add to contacts reads the fetched message's sender (not the previous one's)
        if self.rx.msg.is_some() {
            items.insert(1, Item::new(d(Cmd::AddSender), "Add to co&ntacts").icon(icons::USER));
        }
        let id = self.reader.guard.current().unwrap_or("").to_string();
        self.mail_menu(cx, (r.x, r.bottom()), vec![id], items, false);
    }

    /// The Tag flyout has a text filter, a tick and colour dot per tag, and Create and Manage
    /// actions. A tick keeps the list open for the next tag.
    pub(super) fn tag_menu(&mut self, cx: &mut Cx<'_, Msg>, from_list: bool, at: (f32, f32)) {
        let ids = self.targets(from_list);
        self.tag_menu_ids(cx, ids, from_list, at);
    }

    /// The tag flyout for `ids` (`from_list`: placed at `at`, else under the reader's Tag button).
    pub(super) fn tag_menu_ids(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, from_list: bool, at: (f32, f32)) {
        if ids.is_empty() { return; }
        if let Some(error) = self.shared_action_error(&ids, "tag", self.mail_action_folder()) {
            self.status = error.as_warning();
            return cx.request_redraw_all();
        }
        let items = self.tag_rows(&ids, from_list);
        if items.is_empty() { return; }
        // the mock hangs the flyout 6 px under the button, its right edge 52 px in from the pane's
        let at = if from_list { at } else { ((self.reader.view_rect().right() - 52.0 - TAG_PICKER_WIDTH).max(8.0), at.1 + 6.0) };
        let mut m = Menu::new_marked(items, at.0, at.1, false).access_keys(true).min_width(TAG_PICKER_WIDTH)
            .with_filter("Tag as…").with_filter_undo();
        m.set_high_contrast(cx.high_contrast());
        self.set_menu_targets(ids, from_list);
        self.menu = Some(m.into());
        cx.request_redraw_all();
    }

    /// The tag flyout's rows: a tick row and colour dot per tag, checked where the first
    /// message has the tag. A tick keeps the menu open. Then Create tag and Manage
    /// tags. The tag button's menu and the message menu's Tag submenu alike.
    pub(super) fn tag_rows(&self, ids: &[String], from_list: bool) -> Vec<MarkedItem<Pick>> {
        // the list's copy, or the open message when it is that one (not in the list's copy); from
        // the list the row as a whole (`row_view`: a tag any member of a group has is ticked)
        let first = menu_message(ids, |i| if from_list { mail::row_view(i) } else { mail::email(i) }, self.rx.msg.as_deref());
        let current = mail::view_login();
        let login = |id: &String| mail::owner(id).unwrap_or_else(|| current.clone());
        let owner = tag_owner(ids, &login);
        let defs = owner.as_deref().map(crate::tags::defs_for).unwrap_or_default();
        let mut items: Vec<MarkedItem<Pick>> = defs.iter().map(|t| {
            let on = menu_has_tag(first.as_ref(), &t.id, from_list);
            let a = format!("{}:{}", if on { "untag" } else { "tag" }, t.id);
            Item::new(Pick::Do(Cmd::Mail(a)), menu::escape_access(&crate::tags::full_path(&defs, t))).multi_check(on).inline_lead(menu::Lead::Dot(crate::tags::dot_rgb(&t.color)), crate::tags::DOT_PX)
        }).collect();
        if owner.is_some() { items.push(Item::new(Pick::Do(Cmd::NewTag), "New tag…").icon(icons::PLUS).sep().into()); }
        items.push(Item::new(Pick::Do(Cmd::ManageTags), "Manage tags").icon(icons::EDIT).into());
        items
    }

    /// A tick row that keeps the menu open (the tag flyout): the action runs, the menu stays. The
    /// row's tick is what the press made of it (the menu turned it over): tagged when ticked.
    pub(super) fn menu_keep(&mut self, cx: &mut Cx<'_, Msg>, a: Pick) {
        if self.menu_group_changed(cx) { return; }
        let ids = self.current_menu_targets();
        let mut ticked = None;
        if let Some(m) = self.menu.as_mut() {
            m.each_level(|lv| if ticked.is_none() { ticked = lv.items.iter().find(|it| it.id == a).map(|it| it.checked); });
        }
        if let (Pick::Do(Cmd::Mail(act)), Some(on)) = (&a, ticked) {
            if let Some((_, tag)) = act.split_once(':') {
                self.act(cx, ids.clone(), &format!("{}:{tag}", if on { "tag" } else { "untag" }), self.rx.menu_expand);
            }
        }
        self.sync_tag_rows();
        cx.request_redraw_all();
    }

    fn reader_seen_menu_state(&self) -> Option<bool> {
        if let Some(scope) = &self.rx.menu_scope { return Some(self.scope_state(scope).1); }
        let id = self.rx.menu_for.first()?;
        if !self.reader.guard.is_open(id) { return None; }
        menu_message(&self.rx.menu_for, mail::email, self.rx.msg.as_deref())
            .map(|m| m["keywords"]["$seen"] != true)
    }

    pub(super) fn reader_seen_menu_needs_refresh(&self) -> bool {
        let Some(menu) = &self.menu else { return false };
        let Some(shown) = menu.root().items.iter().find_map(|item| match item.id {
            Pick::Do(Cmd::ReaderSeen(seen)) => Some(seen),
            _ => None,
        }) else { return false };
        self.reader_seen_menu_state().is_some_and(|seen| seen != shown)
    }

    pub(super) fn refresh_reader_seen_menu(&mut self) {
        if !self.reader_seen_menu_needs_refresh() { return; }
        let Some(seen) = self.reader_seen_menu_state() else { return };
        if let Some(menu) = self.menu.as_mut() {
            menu.each_level(|level| update_reader_seen_row(&mut level.items, seen));
        }
    }

    /// The tag rows of the open menu, at every level, as the messages it acts on have them now:
    /// ticked where the first one has the tag, and the row's id the press that turns it over. A
    /// Tag submenu opened again (it is made afresh from the menu's tree) shows the state too.
    pub(super) fn sync_tag_rows(&mut self) {
        let from_list = self.rx.menu_expand;
        let first = menu_message(&self.current_menu_targets(), |i| if from_list { mail::row_view(i) } else { mail::email(i) }, self.rx.msg.as_deref());
        let Some(m) = self.menu.as_mut() else { return };
        m.each_level(|lv| tick_tag_rows(lv, &|tag: &str| menu_has_tag(first.as_ref(), tag, from_list)));
    }

    /// Whether a list menu's rows no longer stand for the messages they did when it opened (a
    /// similar-emails group grew, shrank or formed meanwhile): the status says so, and nothing is done.
    fn menu_group_changed(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        if !self.rx.menu_expand || mail::frozen_holds(&self.rx.menu_frozen) { return false; }
        self.status = mail::GROUP_CHANGED.as_warning();
        self.rx.last = "refused: the group changed".into();
        cx.request_redraw_all();
        true
    }

    /// A mail command chosen from a menu.
    pub(super) fn mail_cmd(&mut self, cx: &mut Cx<'_, Msg>, c: Cmd) {
        // a command run, from wherever (a menu, the palette, the system's menu, a hook): a newer
        // gesture than an earlier press in a card's text (`Reader::text_card`)
        self.reader.bump_gesture();
        // the commands that act on the rows the menu was opened for
        let on_rows = matches!(c, Cmd::Mail(_) | Cmd::Move | Cmd::MoveTo { .. } | Cmd::CopyTo(_) | Cmd::NewTag | Cmd::Tag);
        if on_rows && self.menu_group_changed(cx) { self.rx.menu_for.clear(); self.rx.menu_scope = None; return; }
        // the reader's More menu: the scope its button was pressed in (`more_menu`)
        let menu_scope = self.rx.menu_scope.take();
        let ids = self.current_menu_targets();
        self.rx.menu_for.clear();
        self.rx.menu_threads.clear();
        let expand = self.rx.menu_expand;
        // the messages the menu was opened for, as far as they are still here (the open message
        // counts): a row that went while the menu was up is not replaced by the selection
        let open = self.command_reader_id().map(String::from);
        let live = still_here(&ids, |i| mail::has_email(i) || open.as_deref() == Some(i));
        // the More menu's own message is the open one, whatever its rows are (a group's row)
        let reader_id = if menu_scope.is_some() { open.as_deref().unwrap_or_default() } else { ids.first().map(String::as_str).unwrap_or_default() };
        // the ring's card the More menu was opened for: its own message, never the open one's
        let scope_card = match &menu_scope { Some(s @ ReaderScope::Card(id)) if self.scope_is_ring_card(s) => Some(id.clone()), _ => None };
        // the open message (its sender's rows: filters, block, contacts), and the message the
        // menu's one-message rows serve: the ring's card, else the open message
        let open_id = reader_id;
        let reader_id = scope_card.as_deref().unwrap_or(reader_id);
        match c {
            Cmd::ReaderTool(t @ (Tool::Back | Tool::Newer | Tool::Older)) if open.as_deref() == Some(open_id) => self.tool(cx, t),
            Cmd::ReaderTool(t) if open.as_deref() == Some(open_id) => {
                let scope = menu_scope.or_else(|| self.reader_scope());
                self.reader_tool_in(cx, t, scope);
            }
            Cmd::ReaderTool(_) => {}
            Cmd::ReaderSeen(seen) => {
                if open.as_deref() == Some(open_id) {
                    match menu_scope {
                        Some(scope) => { self.act_scope(cx, scope, reader_seen_action(seen).1); }
                        None => if let Some(ids) = live { self.act(cx, ids, reader_seen_action(seen).1, false); },
                    }
                }
            }
            Cmd::ListTab(t) => self.head_part(cx, super::list_head::HeadPart::Tab(t)),
            Cmd::Compose(k) => match (&menu_scope, live) {
                (Some(scope), _) => self.scope_compose(cx, scope, k),
                (None, Some(l)) => self.compose_for(cx, k, l),
                (None, None) => {}
            },
            // the sender menu's rows: a new message to the address, and its address to copy
            Cmd::ComposeTo(a) => self.compose_new(cx, &a, "", "", "", ""),
            Cmd::CopyAddress(a) => {
                let ok = crate::ui::body_menu::copy_text(&a);
                self.rx.last = if ok { format!("copied {} chars", a.chars().count()) } else { "copy failed".into() };
                self.status = if ok { "Copied".into() } else { "Could not copy to the clipboard.".as_error() };
            }
            Cmd::Mail(a) if a.starts_with("find-from:") => {
                self.search.field_mut().set_text(&find_from_query(&a["find-from:".len()..]));
                self.run_search(cx, true);
            }
            // what ticking the conversation's row in the list and pressing Delete does (its question, its Undo)
            Cmd::Mail(a) if a == DELETE_CONVERSATION => {
                if open.as_deref() == Some(reader_id) {
                    if let Some(row) = mail::conversation_row_of(reader_id) { self.act(cx, vec![row], "delete", true); }
                }
            }
            Cmd::Mail(a) => { if let Some(ids) = live { self.act(cx, ids, &a, expand); } }
            Cmd::Assistant => self.ai_toggle(cx),
            Cmd::Move => {
                let targets = if !expand && live.is_none() { still_here(&ids, |id| self.card_is_here(id)) } else { live };
                if let Some(ids) = targets { self.open_picker_for(cx, ids, expand); }
            }
            Cmd::MoveTo { source, mailbox } => {
                let action = super::reader_actions::move_in(&source, &mailbox);
                if let Some(ids) = live { self.act(cx, ids, &action, expand); }
                else if !expand { self.card_act(cx, ids, &action); }
            }
            Cmd::CopyAccount | Cmd::CopyFolders(_) => {}
            Cmd::CopyTo(dest) => self.ask_copy_messages(cx, ids, dest, expand),
            Cmd::ManageTags => {
                self.open_settings(cx);
                if let Some(pg) = self.settings_page.as_mut() { pg.open_id(crate::settings::page::FOLDERS); }
            }
            Cmd::NewTag => { if let Some(l) = live { self.open_tag_new(cx, l, expand); } }
            Cmd::Tag => { if let Some(l) = live { let p = self.pointer; self.tag_menu_ids(cx, l, expand, p); } }
            Cmd::Source if open.as_deref() == Some(reader_id) && self.close_reader_source(cx) => {}
            Cmd::Source => self.reader_source(cx, reader_id),
            Cmd::ForwardAttachment => self.forward_attachment(cx, reader_id),
            Cmd::Files(index) => self.reader_files(cx, reader_id, index),
            Cmd::SaveFile(file, account, draft, parent) => self.reader_save_file(reader_id, file, account, draft, parent),
            // the scope's message's sender (the ring's card, else the open message)
            Cmd::Rules => self.reader_rules(cx, reader_id),
            Cmd::RuleFolders(_) => {}
            Cmd::SaveRule(rule) => self.save_reader_rule(cx, reader_id, rule),
            Cmd::BlockSender => self.ask_block_sender(cx, reader_id),
            Cmd::AddSender => self.add_message_sender(cx, reader_id),
            Cmd::DownloadAll => self.download_all(cx, reader_id),
            Cmd::SaveEml => self.save_eml_of(cx, reader_id),
            Cmd::SaveTemplate => self.save_message_as_template_of(cx, reader_id),
            Cmd::EditAsNew => if live.is_some() || self.card_is_here(reader_id) { self.edit_as_new(cx, reader_id) },
            Cmd::CreateEvent => { if let Some(m) = self.scope_message(reader_id) { self.create_event_from(m); } cx.request_redraw_all(); }
            Cmd::PreviewAtt(i) => self.preview_att(cx, i),
            Cmd::OpenAtt(i) => self.open_att(cx, i),
            Cmd::SaveAtt(i) => self.save_att(cx, i),
            Cmd::MarkAllRead => self.mark_all_read(cx),
            Cmd::Refresh => self.head_part(cx, super::list_head::HeadPart::Refresh),
            Cmd::SelectAll => { self.mlist.select_all(); self.selection_changed(cx); }
            Cmd::CardAnswer(id, k) => self.card_answer_id(cx, k, &id),
            Cmd::CardMail(a) => self.card_act(cx, ids, &a),
            Cmd::Thread(open) => self.conv_all(cx, open),
        }
        cx.request_redraw_all();
    }



    // ---------------- the "Move to" picker ----------------

    pub(super) fn open_picker(&mut self, cx: &mut Cx<'_, Msg>, from_list: bool) {
        let ids = self.targets(from_list);
        self.open_picker_for(cx, ids, from_list);
    }

    pub(super) fn move_picker_node(&self, item: Item<Pick>, ids: &[String]) -> MarkedNode<Pick> {
        if item.enabled {
            if let Ok(Some(picker)) = self.message_move_picker(ids) {
                return MarkedNode::folder_picker(item, picker);
            }
        }
        MarkedNode::new(item)
    }

    fn message_move_picker(&self, ids: &[String]) -> Result<Option<FolderPicker<Pick>>, String> {
        let groups = super::reader_actions::by_source(ids);
        if groups.len() > 1 {
            return Err("These messages are in different accounts. Move them one account at a time.".into());
        }
        let source = groups.into_iter().next().map(|g| g.0).unwrap_or_default();
        let (rows, current): (Vec<(String, String, i32, &'static str)>, String) = if source.is_empty() {
            (mail::folder_rows().iter().filter(|f| !mail::is_virtual_folder(&f.id))
                .map(|f| (f.id.clone(), f.name.clone(), f.depth, folder_icon(&f.icon))).collect(), self.open.clone().unwrap_or_default())
        } else {
            self.write_client(ids)?;
            let Some(list) = crate::unified::row_boxes(&ids[0]) else { return Ok(None) };
            let shared = crate::shared_mail::is_shared(&ids[0]);
            let rows = mail::source_folder_rows(&list).into_iter()
                .filter(|(id, ..)| !mail::is_virtual_folder(id) && (!shared || list.iter().any(|b| b["id"] == id.as_str() && crate::shared_mail::may_add(b))))
                .map(|(id, name, depth, icon)| (id, name, depth, folder_icon(icon))).collect();
            let current = self.open.as_deref().filter(|id| super::reader_actions::write_source(id) == source)
                .map(crate::unified::real_id).unwrap_or_default().to_string();
            (rows, current)
        };
        let destination = |mailbox| Pick::Do(Cmd::MoveTo { source: source.clone(), mailbox });
        Ok(Some(folder_picker(rows.into_iter().map(|(id, name, depth, icon)| {
            FolderRow::new(destination(id), name, depth as usize).with_icon(icon)
        }), Some(&destination(current)))))
    }

    pub(super) fn open_picker_for(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, expand: bool) {
        if ids.is_empty() || (!expand && !self.reader_shown()) { return; }
        if let Some(error) = self.shared_action_error(&ids, "move", self.mail_action_folder()) {
            self.status = error.as_warning();
            return cx.request_redraw_all();
        }
        let picker = match self.message_move_picker(&ids) {
            Ok(Some(picker)) => picker,
            Ok(None) => return self.picker_after_folders(cx, ids, expand),
            Err(error) => { self.status = error.as_warning(); return cx.request_redraw_all(); }
        };
        let owner = if expand { PickerOwner::Other } else { PickerOwner::Reader };
        let anchor = self.reader.tool_rect(Tool::Move).unwrap_or_else(|| {
            let content = self.frame(cx).content;
            Rect::new(content.cx(), content.cy() - 100.0, 0.0, 0.0)
        });
        let label = if ids.len() == 1 { "Move 1 message to".into() } else { format!("Move {} messages to", ids.len()) };
        self.set_menu_targets(ids, expand);
        self.open_folder_popup(cx, Item::new(Pick::Do(Cmd::Move), label).icon(icons::MOVE_TO), picker, anchor, owner);
    }

    pub(super) fn open_folder_popup(&mut self, cx: &mut Cx<'_, Msg>, item: Item<Pick>, picker: FolderPicker<Pick>, anchor: Rect, owner: PickerOwner) {
        self.menu = Some(WinMenu::picker(item, picker, anchor, owner, cx.high_contrast()));
        cx.request_redraw_all();
    }

    /// Another account's folders were not read in this run: they are read through the rows' own
    /// client, then the picker opens with them.
    fn picker_after_folders(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, expand: bool) {
        let (Ok(c), Some(key), Session::Live { client, .. }) = (self.write_client(&ids), crate::unified::row_source_key(&ids[0]), &self.session) else { return };
        let session = client.clone();
        let reader = self.command_reader_id().map(String::from);
        self.status = "Reading that account's folders\u{2026}".as_info();
        cx.request_redraw_all();
        std::thread::spawn(move || {
            let res = crate::unified::mailboxes_of(&c, &c.account);
            post::hop(move |sh, cx| {
                if !sh.is_live(&session) { return; }
                match res {
                    Ok(list) => {
                        crate::unified::remember_boxes(&key, list);
                        sh.status.clear();
                        if expand || reader.as_deref() == sh.command_reader_id() { sh.open_picker_for(cx, ids, expand); }
                    }
                    Err(e) => { sh.status = format!("Could not read that account's folders: {e}").as_error(); cx.request_redraw_all(); }
                }
            });
        });
    }

    fn folder_picker_state(&self) -> Option<Value> {
        let (_, menu) = self.menu.as_ref()?.folder_level()?;
        let shown = menu.items.iter().enumerate().filter(|(i, it)| it.enabled && menu.is_shown(*i));
        let chosen = menu.hover.and_then(|i| menu.items.get(i)).and_then(|it| picker_destination(&it.id));
        let source = menu.items.iter().find_map(|it| match &it.id {
            Pick::Do(Cmd::MoveTo { source, .. }) => Some(source.as_str()),
            _ => None,
        }).unwrap_or_default();
        Some(json!({
            "ids": self.rx.menu_for, "chosen": chosen, "source": source, "filter": menu.query(),
            "names": shown.clone().map(|(_, it)| &it.label).collect::<Vec<_>>(),
            "rows": shown.filter_map(|(_, it)| picker_destination(&it.id)).collect::<Vec<_>>(),
        }))
    }

    // ---------------- the composer placeholder ----------------

    fn draft_geo(&self, cx: &Cx<'_, Msg>) -> (Rect, Rect) {
        let f = self.frame(cx);
        let w = 520.0f32.min(f.content.w - 24.0);
        let panel = Rect::new((f.content.cx() - w / 2.0).round(), (f.content.cy() - 140.0).round(), w, 280.0);
        (panel, Rect::new(panel.right() - 16.0 - 96.0, panel.bottom() - 48.0, 96.0, 32.0))
    }

    fn draw_draft(&self, cx: &Cx<'_, Msg>, p: &mut Painter) {
        let Some(d) = &self.rx.draft else { return };
        let (panel, close) = self.draft_geo(cx);
        let pal = self.col.pal;
        let m = self.m;
        let (w, h) = cx.size();
        p.fill_a(Rect::new(0.0, 0.0, w, h), tk::SCRIM, 0.35);
        crate::ui::elevation::high(p, panel, 10.0, pal.dark);
        p.frame(panel, tk::RADIUS_CHIP, pal.popup, pal.line);
        p.text(Face::Semibold, m.text_title, panel.x + 20.0, panel.y + 28.0, &d.kind, pal.text, panel.w - 40.0);
        p.text(Face::Ui, m.text_small, panel.x + 20.0, panel.y + 52.0, "The composer comes in U6. It will open with:", pal.muted, panel.w - 40.0);
        let mut y = panel.y + 86.0;
        for (k, v) in [("To", &d.to), ("Cc", &d.cc), ("Bcc", &d.bcc), ("Subject", &d.subject)] {
            if v.is_empty() && k != "To" && k != "Subject" { continue; }
            p.text(Face::Semibold, m.text, panel.x + 20.0, y, k, pal.muted, 70.0);
            p.text(Face::Ui, m.text, panel.x + 96.0, y, if v.is_empty() { "\u{2014}" } else { v }, pal.text, panel.w - 116.0);
            y += 28.0;
        }
        button::draw(p, &pal, close, "Close", button::Kind::Primary, button::Look { hovered: close.contains(self.pointer.0, self.pointer.1), pressed: self.rx.draft_press.is(&()) && close.contains(self.pointer.0, self.pointer.1), ..Default::default() });
    }

    /// The picker and the composer placeholder over the window (after the content, before the menu).
    pub(super) fn draw_modals(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, damage: Rect) {
        self.draw_tag_new(cx, p);
        self.draw_draft(cx, p);
        self.draw_risky(cx, p);
        let (w, h) = cx.size();
        let pal = self.col.pal;
        let hc = cx.high_contrast() || crate::a11y::A11y::load().more_contrast;
        if let Some(d) = self.rx.code.as_mut() {
            d.draw(p, &pal, Rect::new(0.0, 0.0, w, h), hc);
            d.record_draw(p, damage, cx.scale(), &pal, self.background);
        }
    }

    // ---------------- "Open anyway?" ----------------

    /// The panel, Cancel and Open anyway.
    fn risky_geo(&self, cx: &Cx<'_, Msg>) -> (Rect, Rect, Rect) {
        let f = self.frame(cx);
        let w = 460.0f32.min(f.content.w - 24.0);
        let panel = Rect::new((f.content.cx() - w / 2.0).round(), (f.content.cy() - 100.0).round(), w, 190.0);
        let open = Rect::new(panel.right() - 16.0 - 128.0, panel.bottom() - 48.0, 128.0, tk::BTN_H);
        let cancel = Rect::new(open.x - 8.0 - 96.0, open.y, 96.0, tk::BTN_H);
        let (cancel, open) = self.rx.risky_rects.get().unwrap_or((cancel, open));
        (panel, cancel, open)
    }

    fn draw_risky(&self, cx: &Cx<'_, Msg>, p: &mut Painter) {
        use crate::ui::dialog::Look;
        let Some(q) = &self.rx.risky else { return };
        let (panel, _, _) = self.risky_geo(cx);
        let pal = self.col.pal;
        let m = self.m;
        let (w, h) = cx.size();
        let dlg = if q.link.is_some() { risky_link_dialog(panel.w) } else { risky_dialog(panel.w) };
        let hot = |r: Rect| r.contains(self.pointer.0, self.pointer.1);
        let (cancel, open) = self.rx.risky_rects.get().unwrap_or_default();
        let look = Look { disabled: 0,
            hover: if hot(cancel) { Some(0) } else if hot(open) { Some(1) } else { None },
            pressed: if self.rx.risky_press.is(&RiskyHit::Cancel) && hot(cancel) { Some(0) } else if self.rx.risky_press.is(&RiskyHit::Open) && hot(open) { Some(1) } else { None },
            focus: Some(usize::from(q.on_open)),
        };
        let (fr, _) = dlg.frame(p, &pal, Rect::new(0.0, 0.0, w, h), m.text, look, 1.0, crate::ui::kit::key("risky-attachment"));
        self.rx.risky_rects.set(Some((fr.buttons[0], fr.buttons[1])));
        dlg.finish(p, &pal, &fr);
        let c = fr.content;
        if let Some((_, why)) = &q.link {
            p.text(Face::Semibold, m.text, c.x, c.y + 6.0, &format!("It goes to {}", crate::ui::body_menu::host_hint(&q.name, 48)), pal.text, c.w);
            p.text(Face::Ui, m.text, c.x, c.y + 32.0, why, pal.text, c.w);
            p.text(Face::Ui, m.text_small, c.x, c.y + 54.0, "Open it only when you trust where it goes.", pal.muted, c.w);
            return;
        }
        p.text(Face::Semibold, m.text, c.x, c.y + 6.0, &q.name, pal.text, c.w);
        p.text(Face::Ui, m.text, c.x, c.y + 32.0, "This kind of file can run a program on this computer.", pal.text, c.w);
        p.text(Face::Ui, m.text_small, c.x, c.y + 54.0, "Open it only when you know the sender and expected the file.", pal.muted, c.w);
    }

    /// Takes the question down (answered, expired, or another message).
    pub(super) fn risky_close(&mut self) {
        self.rx.risky_press.cancel();
        if self.rx.risky.take().is_some() { self.timers.cancel(Timer::Risky); }
    }

    /// "Open anyway", by a press (`clicks`) or Enter (1).
    pub(super) fn risky_answer(&mut self, cx: &mut Cx<'_, Msg>, clicks: u32) {
        let Some(q) = self.rx.risky.clone() else { return };
        match q.press(cx.now(), clicks) {
            RiskyPress::Ignore => {}
            RiskyPress::Expired => self.risky_close(),
            RiskyPress::Open => {
                self.risky_close();
                if let Some((url, _)) = &q.link { self.follow_link_with(cx, url, false); }
                else if let Some(a) = q.att.filter(|_| self.reader.guard.is_open(&q.msg) || self.card_is_here(&q.msg)) { self.open_att_confirmed(cx, a); }
            }
        }
        cx.request_redraw_all();
    }

    /// Events while the picker or the composer placeholder is up: they take them all. True: taken.
    pub(super) fn modal_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if self.rx.tag_new.is_some() { return self.tag_new_event(cx, event); }
        if self.rx.code.is_some() { return self.code_event(cx, event); }
        if self.rx.risky.is_some() {
            match event {
                // a button answers on release over the one it was pressed on; a press beside the buttons
                // does nothing (the second click of a double click lands there, and one too soon after
                // the question showed arms nothing)
                Event::Press { .. } | Event::Release { .. } | Event::PressLost { .. } | Event::Focus(false) => {
                    let (_, cancel, open) = self.risky_geo(cx);
                    let ready = self.rx.risky.as_ref().is_some_and(|q| matches!(q.press(cx.now(), 1), RiskyPress::Open));
                    let at = |x: f32, y: f32| if cancel.contains(x, y) { Some(RiskyHit::Cancel) } else if ready && open.contains(x, y) { Some(RiskyHit::Open) } else { None };
                    let pressed = self.rx.risky_press.event(event, at);
                    let lost = matches!(event, Event::PressLost { .. } | Event::Focus(false)) && pressed.is_none();
                    match pressed {
                        Some(Pressed::Fire(RiskyHit::Cancel)) => self.risky_close(),
                        Some(Pressed::Fire(RiskyHit::Open)) => self.risky_answer(cx, 1),
                        _ => {}
                    }
                    if lost { return false; }
                }
                Event::Key(_) if self.rx.risky_press.escape(event) => {}
                Event::PointerMove { .. } => {}
                Event::Key(k) => {
                    let on_open = self.rx.risky.as_ref().is_some_and(|q| q.on_open);
                    match k.name {
                        Some(KeyName::Escape) => self.risky_close(),
                        Some(KeyName::Tab | KeyName::Left | KeyName::Right) => { if let Some(q) = self.rx.risky.as_mut() { q.on_open = !on_open; } }
                        // a held Enter is not an answer
                        Some(KeyName::Enter) if !k.repeat => { if on_open { self.risky_answer(cx, 1); } else { self.risky_close(); } }
                        _ => {}
                    }
                }
                Event::Text(_) | Event::Wheel { .. } => {}
                _ => return false,
            }
            cx.request_redraw_all();
            return true;
        }
        if self.rx.draft.is_some() {
            let (panel, close) = self.draft_geo(cx);
            match event {
                Event::Key(_) if self.rx.draft_press.escape(event) => {}
                Event::Press { .. } | Event::Release { .. } | Event::PressLost { .. } | Event::Focus(false) => {
                    let at = |x: f32, y: f32| (close.contains(x, y) || !panel.contains(x, y)).then_some(());
                    let pressed = self.rx.draft_press.event(event, at);
                    if matches!(event, Event::PressLost { .. } | Event::Focus(false)) && pressed.is_none() { return false; }
                    if let Some(Pressed::Fire(())) = pressed { self.rx.draft = None; self.rx.draft_press.cancel(); }
                }
                Event::Key(k) if matches!(k.name, Some(KeyName::Escape | KeyName::Enter)) => { self.rx.draft = None; self.rx.draft_press.cancel(); }
                Event::PointerMove { .. } => {}
                Event::Key(_) | Event::Text(_) | Event::Wheel { .. } => {}
                _ => return false,
            }
            cx.request_redraw_all();
            return true;
        }
        false
    }

    // ---------------- the pane's parts ----------------

    /// A press on a part of the pane (banner buttons, cards, conversation rows, Reply all's menu).
    pub(super) fn reader_part(&mut self, cx: &mut Cx<'_, Msg>, part: Part) {
        match part {
            Part::Banner(b, a) => self.banner_action(cx, b as usize, a as usize),
            Part::BannerClose(b) => {
                if let Some(v) = self.reader.banners.get(b as usize) { self.rx.closed.insert(v.key.clone()); }
                self.refresh_banners();
            }
            Part::Unsub => {
                let id = self.reader.guard.current().unwrap_or("").to_string();
                self.rx.last = "unsub start".into();
                self.unsub_start(&id);
                self.refresh_banners();
                cx.request_redraw_all();
            }
            Part::Lighting(card) => {
                if !crate::is_dark() { return; }
                if let Some(i) = card {
                    self.toggle_card_light(i as usize);
                } else if self.reader.html {
                    self.reader.flip_light = !self.reader.flip_light;
                    self.drop_page_made();
                    if let Some((html, script, bg)) = crate::current_page(&settings::snapshot(), self.reader.flip_light) {
                        self.page_show(&html, script, &bg, true);
                    }
                }
                cx.request_redraw_all();
            }
            Part::VerifiedBrand | Part::CardVerifiedBrand(_) => {}
            // Settings > Reading > Attachment click action: a click saves it, or previews it in the
            // app when it can ("Preview when possible"), else opens it in the system's app
            Part::Att(i) if settings::str_pref("mailAttachmentAction", "preview") == "download" => self.save_att(cx, i as usize),
            Part::Att(i) => self.preview_att(cx, i as usize),
            Part::AttSave(i) => self.save_att(cx, i as usize),
            // the star in the open message's own header: that message, whatever the toolbar's scope
            Part::Star => { let scope = self.command_reader_id().map(|id| ReaderScope::Card(id.to_string())); self.reader_tool_in(cx, Tool::Star, scope) }
            // the sender's avatar, name or address: its menu (copy, contacts, write, search)
            Part::Sender => self.sender_menu(cx),
            // The recipient line and the visible link toggle the same details.
            Part::ToMe | Part::Details => self.reader.toggle_recipients(),
            Part::CardDetails(key) => self.reader.toggle_card_details(key),
            // each card's buttons answer that message; the reply bar answers the newest
            Part::CardReply(i) => self.card_answer(cx, Kind::Reply, i as usize),
            Part::QuickReply => self.quick_reply(cx),
            Part::CardMore(i) if self.reader.conv.as_ref().is_some_and(|c| c.main == i as usize) => {
                let r = self.reader.part_rect(Part::CardMore(i)).unwrap_or_default();
                self.context_menu(cx, (r.x, r.bottom()), false);
            }
            Part::CardMore(i) => self.card_menu(cx, i as usize),
            Part::CardQuote(i) => self.card_quote(cx, i as usize),
            Part::CardAtt(i, k) => self.card_att(cx, i as usize, k as usize),
            Part::CardImages(i) => self.card_images(cx, i as usize),
            Part::ConvHidden => self.conv_show_hidden(cx),
            Part::AttMore(i) => {
                let r = self.reader.part_rect(Part::AttMore(i)).unwrap_or_default();
                let i = i as usize;
                // read through the open message's own login and account: nothing to offer when
                // that login is not connected here
                if !self.demo && self.reader_client().is_none() { return; }
                let mut items = Vec::new();
                if self.att_value(i).is_some_and(|a| super::files_view::att_can_preview(&a)) {
                    items.push(Item::new(Pick::Do(Cmd::PreviewAtt(i)), "Pre&view").icon(icons::EYE));
                }
                items.push(Item::new(Pick::Do(Cmd::OpenAtt(i)), "&Open in another app").icon(icons::EXTERNAL));
                items.push(Item::new(Pick::Do(Cmd::SaveAtt(i)), "&Save as...").icon(mdshared_ui::glyph::DOWNLOAD));
                if self.can_reader_files() {
                    items.push(Item::new(Pick::Do(Cmd::Files(Some(i))), "Save to Files…").icon(icons::FOLDER));
                }
                let ids = self.targets(false);
                self.mail_menu(cx, (r.x, r.bottom()), ids, items, false);
            }
            Part::DownloadAll => { if let Some(id) = self.rx.shown_row.clone() { self.download_all(cx, &id); } }
            // a card expands or collapses where it is; nothing else moves
            Part::Thread(i) => self.card_toggle(cx, i as usize),
            Part::ThreadMore(i) => self.card_unfold(cx, i as usize),
            Part::Quote => {
                if let Some(c) = self.reader.conv.as_ref() { let m = c.main; self.reader.anchor_card(m); }
                self.reader.toggle_quote();
            }
            Part::ReplyMenu => self.reply_menu(cx),
            // the selection summary's buttons do what the selection bar's do
            Part::Sel(i) => if let Some(a) = super::list_head::SelAct::ALL.get(i as usize) {
                self.head_part(cx, super::list_head::HeadPart::Sel(*a));
            },
        }
        cx.request_redraw_all();
    }

    // ---------------- attachments ----------------

    pub(super) fn att_value(&self, i: usize) -> Option<Value> {
        let a = self.reader.atts.get(i)?;
        let m = self.rx.msg.as_ref()?;
        Some(crate::tnef::shown_attachments(m).get(a.index)?.clone())
    }

    /// The bytes of attachment `a`: the demo's own, or a download (blocking: a worker).
    fn att_bytes(c: Option<&jmap::Client>, a: &Value) -> Result<Vec<u8>, String> {
        match c {
            Some(c) => crate::tnef::fetch(c, a),
            None => Ok(demo::blob_bytes(a["blobId"].as_str().unwrap_or(""), a["name"].as_str().unwrap_or(""))),
        }
    }

    /// Attachment `i` of the open message in the app's preview (the Files preview, over the
    /// reader) when it has one; else it opens in the system's app (`open_att`).
    pub(super) fn preview_att(&mut self, cx: &mut Cx<'_, Msg>, i: usize) {
        let Some(a) = self.att_value(i) else { return };
        let msg = self.reader.guard.current().unwrap_or("").to_string();
        if !self.preview_att_value(cx, &msg, a) { self.open_att(cx, i); }
    }

    /// Opens an attachment in the system's app. A type that can run a program
    /// (`risky_attachment`) is asked about first ("Open anyway?").
    pub(super) fn open_att(&mut self, cx: &mut Cx<'_, Msg>, i: usize) {
        let Some(a) = self.att_value(i) else { return };
        let msg = self.reader.guard.current().unwrap_or("").to_string();
        self.open_att_value(cx, &msg, a);
    }

    /// Opens message `msg`'s attachment `a` (the open message's, or a conversation card's) in the
    /// system's app, asking first about one that can run a program.
    pub(super) fn open_att_value(&mut self, cx: &mut Cx<'_, Msg>, msg: &str, a: Value) {
        let name = crate::attachments::save_name(&a);
        if !crate::platform::risky_attachment(&name) { return self.open_att_confirmed(cx, a); }
        self.rx.last = format!("asked: open {name}");
        self.rx.risky = Some(RiskyAsk { msg: msg.to_string(), att: Some(a), name, at: cx.now(), on_open: false, link: None });
        self.timers.arm(Timer::Risky, cx.now());
        cx.request_redraw_all();
    }

    /// Into its own new folder under the mail temp folder, marked as coming from the internet,
    /// then the system's app. The demo writes the file and says so; it starts no program.
    fn open_att_confirmed(&mut self, cx: &mut Cx<'_, Msg>, a: Value) {
        let name = crate::attachments::save_name(&a);
        let risky = crate::platform::risky_attachment(&name);
        let write = move |bytes: Vec<u8>, name: &str| -> Result<std::path::PathBuf, String> {
            let dir = crate::platform::fresh_open_dir().map_err(|e| e.to_string())?;
            let path = dir.join(name);
            std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
            // a file that cannot carry the mark (no alternate streams) is not run if it could run code
            if let Err(e) = crate::platform::mark_from_internet(&path) {
                if risky { let _ = std::fs::remove_dir_all(&dir); return Err(format!("the file could not be marked as downloaded: {e}")); }
            }
            Ok(path)
        };
        match &self.session {
            Session::Live { .. } => {
                // through the open message's own login and account
                let Some(c) = self.reader_client() else { self.status = says::file_open_failed(&name, "that account is not connected."); return cx.request_redraw_all(); };
                std::thread::spawn(move || {
                    let res = Self::att_bytes(Some(&c), &a).and_then(|b| write(b, &name));
                    post::hop(move |sh, cx| {
                        match res {
                            Ok(path) => { crate::oauth::open_browser(&path.to_string_lossy()); sh.rx.last = format!("opened {}", path.display()); }
                            Err(e) => { sh.status = says::file_open_failed(&name, &e); sh.rx.last = format!("open failed: {e}"); }
                        }
                        cx.request_redraw_all();
                    });
                });
            }
            _ => {
                let res = Self::att_bytes(None, &a).and_then(|b| write(b, &name));
                self.rx.last = match res { Ok(p) => format!("open {} (demo: written, not opened)", p.display()), Err(e) => format!("open failed: {e}") };
                self.status = format!("Demo: {name} was written to the mail temp folder; it is not opened.").into();
            }
        }
        cx.request_redraw_all();
    }

    /// Saves an attachment where the user says (a save dialog; the automation channel's
    /// queued path).
    pub(super) fn save_att(&mut self, cx: &mut Cx<'_, Msg>, i: usize) {
        let Some(a) = self.att_value(i) else { return };
        self.save_att_value(cx, a);
    }

    /// Saves attachment `a` (of the open message, or of a conversation card) where the user says.
    pub(super) fn save_att_value(&mut self, cx: &mut Cx<'_, Msg>, a: Value) {
        let name = crate::attachments::save_name(&a);
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_string()).unwrap_or_default();
        let exts: Vec<&str> = if ext.is_empty() { vec![] } else { vec![ext.as_str()] };
        let Some(path) = crate::automation::save_file(&name, "File", &exts) else { self.rx.last = "save cancelled".into(); return };
        // through the open message's own login and account
        let c = match &self.session { Session::Live { .. } => self.reader_client(), _ => None };
        if c.is_none() && matches!(self.session, Session::Live { .. }) { self.status = format!("Could not save {name}: that account is not connected.").as_error(); return cx.request_redraw_all(); }
        std::thread::spawn(move || {
            let res = Self::att_bytes(c.as_deref(), &a).and_then(|b| crate::platform::save_from_internet(&path, &b).map_err(|e| e.to_string()));
            post::hop(move |sh, cx| {
                sh.rx.last = match &res { Ok(()) => format!("saved {}", path.display()), Err(e) => format!("save failed: {e}") };
                sh.status = match res { Ok(()) => Status::success(format!("Saved {}", path.display())), Err(e) => Status::error(format!("Could not save {name}: {e}")) };
                cx.request_redraw_all();
            });
        });
        cx.request_redraw_all();
    }

    /// Saves the open message as .eml where the user says (Bulwark useEmailExport: the name by
    /// the file name settings), then archives or deletes it as Settings > Reading > Downloads > After export
    /// says (`dlnames::post_export`); a failed or cancelled save does neither.
    pub(super) fn save_eml(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(id) = self.rx.shown_row.clone() else { return };
        self.save_eml_of(cx, &id);
    }

    /// The message one-message actions serve for `id`: the open message as fetched, or a card of
    /// its conversation (its loaded body, else the list's copy: id, folders, file, attachments).
    pub(super) fn scope_message(&self, id: &str) -> Option<Value> {
        if self.rx.shown_row.as_deref() == Some(id) || self.reader.guard.is_open(id) { return self.rx.msg.as_deref().cloned(); }
        self.card_is_here(id).then(|| self.card_message(id)).flatten()
    }

    /// Save as .eml for message `id`: the open message, or the ring's card (its own file).
    pub(super) fn save_eml_of(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let open = self.rx.shown_row.as_deref() == Some(id);
        let (m, id) = if open { let Some(s) = self.rx.eml_export_source() else { return }; s } else {
            let Some(m) = self.scope_message(id) else { return };
            (Arc::new(m), id.to_string())
        };
        let source = self.row_client(&id);
        let folder = self.mail_action_folder().to_string();
        let name = crate::dlnames::eml_save_name(&m);
        let Some(path) = crate::automation::save_file(&name, "Email message", &["eml"]) else { self.rx.last = "save cancelled".into(); return };
        let shown = path.display().to_string();
        // the session the message is from: After export acts only while it is still the one shown
        let from = match &self.session { Session::Live { client, .. } => Some(client.clone()), _ => None };
        let done = move |sh: &mut Shell, cx: &mut Cx<'_, Msg>, res: Result<(), String>| {
            let same = match &from { Some(c) => sh.is_live(c), None => matches!(sh.session, Session::Demo { .. }) };
            match res {
                Ok(()) => {
                    sh.rx.last = format!("saved {}", shown);
                    sh.status = format!("Saved {}", shown).into();
                    if let Some(a) = crate::dlnames::post_export().filter(|_| same) {
                        sh.rx.last.push_str(&format!(" then {a}"));
                        sh.act_in(cx, vec![id], a, &folder, false, false);
                    }
                }
                Err(e) => { sh.rx.last = format!("save failed: {e}"); sh.status = format!("The message could not be saved as a file: {e}").as_error(); }
            }
            cx.request_redraw_all();
        };
        match &self.session {
            Session::Live { .. } => {
                let Some(c) = source else {
                    return done(self, cx, Err("that account is not connected".into()));
                };
                let blob = m["blobId"].as_str().unwrap_or("").to_string();
                let to = path.clone();
                // the open message's source as already read; a card's is downloaded
                let raw = if open { crate::reader::source_raw() } else { None };
                std::thread::spawn(move || {
                    let res = raw.map_or_else(|| c.download(&blob, &name, "message/rfc822").map(Arc::new), Ok)
                        .and_then(|b| crate::platform::save_from_internet(&to, &b).map_err(|e| e.to_string()));
                    post::hop(move |sh, cx| done(sh, cx, res));
                });
            }
            // the demo has no server: the message's headers and text, as a small .eml
            _ => {
                let res = crate::platform::save_from_internet(&path, demo_eml(&m).as_bytes()).map_err(|e| e.to_string());
                done(self, cx, res);
            }
        }
        cx.request_redraw_all();
    }

    fn download_all(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let open = self.rx.shown_row.as_deref() == Some(id);
        let Some(m) = self.scope_message(id) else { return };
        let atts: Vec<Value> = if open {
            self.reader.atts.iter().filter_map(|a| crate::tnef::shown_attachments(&m).get(a.index).cloned()).collect()
        } else { card_files(&m) };
        let client = self.row_client(id);
        let name = crate::reader::bundle_name(m["subject"].as_str().unwrap_or(""));
        let Some(path) = crate::automation::save_file(&name, "ZIP archive", &["zip"]) else { self.rx.last = "save cancelled".into(); return };
        match &self.session {
            Session::Live { .. } => {
                let Some(c) = client else { self.status = "Nothing could be downloaded: that account is not connected.".as_error(); return cx.request_redraw_all(); };
                std::thread::spawn(move || {
                    let said = crate::reader::download_all_to(&c, &atts, &path);
                    post::hop(move |sh, cx| { sh.rx.last = format!("download all: {}", said.as_ref().unwrap_or_else(|e| e)); sh.status = match said { Ok(t) => Status::success(t), Err(t) => Status::error(t) }; cx.request_redraw_all(); });
                });
            }
            _ => {
                let entries: Vec<crate::zip::Entry> = atts.iter().map(|a| crate::zip::Entry { name: crate::attachments::save_name(a), data: Self::att_bytes(None, a).unwrap_or_default() }).collect();
                let res = crate::zip::build(&entries, chrono::Local::now().naive_local()).and_then(|b| crate::platform::save_from_internet(&path, &b).map_err(|e| e.to_string()));
                self.rx.last = match res { Ok(()) => format!("download all: saved {}", path.display()), Err(e) => format!("download all failed: {e}") };
            }
        }
        cx.request_redraw_all();
    }

    /// The thumbnails the cards lack (the guard decides; a fetch per blob, on a worker).
    fn want_thumbs(&mut self) {
        let on = settings::bool_pref("attachmentImagePreviewsEnabled", true);
        let login = self.login_key();
        let Some(m) = self.rx.msg.clone() else { return };
        for a in self.reader.atts.clone() {
            let Some(v) = crate::tnef::shown_attachments(&m).get(a.index).cloned() else { continue };
            if !self.rx.thumbs.want(&login, &v, on) { continue; }
            match &self.session {
                Session::Live { .. } => {
                    let Some(c) = self.reader_client() else { continue };
                    let login = login.clone();
                    std::thread::spawn(move || {
                        let r = crate::attachments::fetch_thumb(&c, &a.blob, &a.name, &a.mime);
                        post::hop(move |sh, cx| { sh.thumb_landed(&login, &a.blob, r); cx.request_redraw_all(); });
                    });
                }
                _ => {
                    let r = crate::attachments::thumbnail(&demo::blob_bytes(&a.blob, &a.name));
                    self.thumb_landed(&login, &a.blob, r);
                }
            }
        }
    }

    fn thumb_landed(&mut self, login: &str, blob: &str, r: Option<crate::ui_types::Raster>) {
        if let Some(t) = self.rx.thumbs.landed(login, blob, r) {
            for a in self.reader.atts.iter_mut().filter(|a| a.blob == blob) { a.thumb = Some(t.clone()); }
        }
    }

    /// Whose thumbnails these are (a result for another login is not shown).
    fn login_key(&self) -> String {
        match &self.session { Session::Live { client, .. } => client.login_key().to_owned(), Session::Demo { account } => format!("demo:{account}"), _ => String::new() }
    }

    pub(super) fn is_current_login(&self, key: &str) -> bool {
        match &self.session {
            Session::Live { client, .. } => client.login_key() == key,
            _ => self.compose_login().0 == key,
        }
    }

    // ---------------- screenshots ----------------

    /// A screenshot is asked for while the page is on screen: the painter has no page pixels,
    /// so WebView2's own picture is drawn in the slot first. False: nothing to wait for.
    pub(super) fn shot_waits(&mut self, path: PathBuf, reply: &Sender<String>) -> bool {
        // The composer replaces the reader. Its menus must not make a screenshot wait
        // on the reader's parked WebView.
        if !self.reader_shown() { return false; }
        // the conversation's card pages too (`window/thread_web.rs`)
        let cards = self.card_shots_wait();
        let main = (self.reader.html && self.rx.place == Some(Place::Shown)) || (self.rx.covered && self.reader.html && self.reader.still.is_none());
        let n = if main { self.web.as_mut().and_then(|w| w.preview().ok()) } else { None };
        if let Some(n) = n { self.rx.preview = Some((n, Purpose::Shot)); }
        if n.is_none() && !cards { return false; }
        self.rx.shots.push((path, reply.clone()));
        true
    }

    /// The shots were written: the pages show themselves again.
    pub(super) fn shots_done(&mut self) {
        if !self.rx.covered { self.reader.show_still = false; }
        self.card_shots_done();
    }

    // ---------------- the automation channel ----------------

    /// The reader toolbar's buttons as drawn, by name, at their centres (the probes click them).
    fn tool_centres(&self) -> std::collections::BTreeMap<String, [f32; 2]> {
        [Tool::Archive, Tool::Delete, Tool::Spam, Tool::Move, Tool::Tag, Tool::Unread, Tool::Star, Tool::More].into_iter()
            .filter_map(|t| self.reader.tool_rect(t).map(|r| (format!("{t:?}"), [r.cx(), r.cy()]))).collect()
    }

    /// The reader's probe (`reader`).
    pub(super) fn reader_probe(&self, cx: &Cx<'_, Msg>) -> Value {
        let st = crate::current_state();
        let folder = self.open.clone().unwrap_or_default();
        let counts = mail::folder_rows().into_iter().find(|f| f.id == folder).map(|f| json!({"total": f.total, "unread": f.unread}));
        #[cfg(windows)]
        let web_starting = self.rx.web_start.as_ref().map(|(tag, _)| *tag);
        #[cfg(not(windows))]
        let web_starting = Option::<u32>::None;
        #[cfg(windows)]
        let start_slow = [self.rx.web_start_waits, self.rx.web_start_dropped];
        #[cfg(not(windows))]
        let start_slow = [0u32, 0];
        let state = json!({
            "id": self.reader.guard.current(),
            "shown": match &self.reader.shown { rp::Shown::Ready => "ready".to_string(), rp::Shown::Loading => "loading".into(), rp::Shown::Failed(e) => format!("failed: {e}"), rp::Shown::Empty => "empty".into(), rp::Shown::Many(n) => format!("{n} selected") },
            "subject": self.reader.head.as_ref().map(|h| h.subject.clone()),
            "flagged": self.reader.head.as_ref().map(|h| h.flagged),
            "html": self.reader.html,
            "web": {
                "made": self.web.is_some(), "page_h": webview::page_height(), "heights": webview::heights(), "page_top": self.reader.page_top, "error": self.rx.web_error, "shell": self.rx.shell_ready, "seq": self.rx.seq, "revealed": self.rx.revealed,
                "waiting": self.reader.web_waiting, "theme_hold": self.rx.theme_hold.is_some(), "conv": self.reader.conv.is_some(), "place": self.rx.place.map(|p| format!("{p:?}")), "slot": self.reader.web_slot().map(|r| [r.x, r.y, r.w, r.h]),
                "covered": self.rx.covered, "still": self.reader.still.as_ref().map(|s| [s.0, s.1]), "still_shown": self.reader.show_still, "capture": self.rx.capture, "cover_captures": self.rx.cover_captures, "focus": self.rx.web_focus,
                "cover": { "scrim": self.rx.web_cover.scrim, "rects": self.rx.web_cover.rects.iter().map(|r| [r.x, r.y, r.w, r.h]).collect::<Vec<_>>(), "cards": self.reader.covered_cards },
                "layers": self.layers_probe(),
                "starting": web_starting, "start_waits": start_slow[0], "start_dropped": start_slow[1],
            },
            "remote": st.map(|s| s.1), "images": st.map(|s| s.2), "links_off": st.map(|s| s.3),
            "banners": self.reader.banners.iter().map(|b| json!({"key": b.key, "severity": format!("{:?}", b.severity), "title": b.title, "message": b.message,
                "actions": b.actions.iter().map(|a| json!({"id": a.0, "label": a.1, "enabled": a.2})).collect::<Vec<_>>()})).collect::<Vec<_>>(),
            "conv": self.conv_probe(),
            "hidden_cards": self.reader.conv_hidden,
            "attachments": self.reader.atts.iter().map(|a| json!({"name": a.name, "size": a.size, "thumb": a.thumb.is_some()})).collect::<Vec<_>>(),
            "last": self.rx.last,
            // the reader toolbar's scope label and its buttons' centres (`Look::scope`)
            "scope": self.reader_scope_label(),
            "tools": self.tool_centres(),
            "code": self.rx.code.as_ref().map(|d| json!({"rows": d.preview.rows.iter().map(crate::code_preview::row_text).collect::<Vec<_>>(),
                "gutter": d.preview.rows.iter().map(|r| [r.first, r.last]).collect::<Vec<_>>(), "lines": d.preview.lines, "chars": d.preview.chars,
                "hidden": d.preview.hidden, "bidi": d.preview.bidi, "summary": d.preview.summary(), "warning": d.preview.warning(),
                "show_code_points": d.show_points,
                "focus": format!("{:?}", d.focus), "offset": d.scroll.offset(), "card": d.card, "text": d.preview.text})),
            "risky": self.rx.risky.as_ref().map(|q| json!({"name": q.name, "age_ms": cx.now().saturating_duration_since(q.at).as_millis() as u64})),
            "draft": self.rx.draft.as_ref().map(|d| json!({"kind": d.kind, "to": d.to, "cc": d.cc, "bcc": d.bcc, "subject": d.subject, "of": d.of})),
            "tag_new": self.rx.tag_new.as_ref().map(|t| json!({"name": t.field.text(), "error": t.error, "ids": t.ids.len()})),
            "picker": self.folder_picker_state(),
            "menu": self.menu.as_ref().map(|m| m.root().items.iter().map(|i| i.label.replace('&', "")).collect::<Vec<_>>()),
            "links": self.rx.links,
            "folder_counts": counts,
            "inbox_unread": self.accounts.get(self.active).map(|a| a.unread),
            "status": self.status,
            "focus": self.focus.focused().map(|f| format!("{f:?}")),
            "size": cx.size(),
        });
        #[cfg(target_os = "macos")]
        let state = {
            let mut state = state;
            state["menu_rect"] = json!(self.menu.as_ref().map(|menu| menu.bounds())
                .filter(|r| r.w > 0.0 && r.h > 0.0).map(|r| [r.x, r.y, r.w, r.h]));
            state["search_edit_rect"] = json!(self.search_input.edit_menu_bounds().map(|r| [r.x, r.y, r.w, r.h]));
            state["first_search_edit_place"] = json!(self.rx.first_search_edit_place.map(|place| format!("{place:?}")));
            state
        };
        state
    }

    /// The reader's automation commands. None: not one of them.
    pub(super) fn reader_command(&mut self, cx: &mut Cx<'_, Msg>, cmd: &str, rest: &str) -> Option<String> {
        let mut args = rest.split_whitespace();
        Some(match cmd {
            "reader" => self.reader_probe(cx).to_string(),
            #[cfg(target_os = "macos")]
            "fixture-search-edit-menu" if self.demo && self.background => {
                let (x, y) = args.next().and_then(|x| x.parse::<f32>().ok()).zip(args.next().and_then(|y| y.parse::<f32>().ok()))?;
                let r = self.frame(cx).search?;
                // Place the search control's hit area over the web fixture for this event.
                // The real FieldInput creates its menu; the regular draw path lays it out.
                let hit = Rect::new(x - r.w / 2.0, y - r.h / 2.0, r.w, r.h);
                let event = Event::Press { x, y, button: Button::Right, clicks: 1 };
                self.focus.focus(Fid::Search);
                self.search.on_event_pass(cx, &mut self.search_input, hit, true, &event);
                cx.request_redraw_all();
                if self.search_input.menu_open() { "ok".into() } else { "search edit menu did not open".into() }
            }
            "reader-pref" if self.demo => {
                match rest {
                    "showRowActionButton on" | "showRowActionButton off" => {
                        settings::Settings::put("showRowActionButton", Some(json!(rest.ends_with("on"))));
                    }
                    "fixture on" => self.rx.reader_fixture = true,
                    "body-clear" => self.rx.demo_body = None,
                    "thread-clear" => self.rx.demo_thread.clear(),
                    "conv-expand-all" => self.conv_all(cx, true),
                    // body-for ID FILE: the demo's body for that one message (several, unlike body-from)
                    r if r.starts_with("body-for ") => match r[9..].trim().split_once(' ').and_then(|(id, f)| std::fs::read_to_string(f.trim()).ok().map(|s| (id, s)))
                        .and_then(|(id, s)| serde_json::from_str::<Value>(&s).ok().filter(Value::is_object).map(|m| (id.to_string(), m))) {
                        Some((id, m)) => { self.rx.demo_bodies.insert(id, m); }
                        None => return Some("error body-for: usage body-for ID FILE (a message JSON)".into()),
                    },
                    r if r.starts_with("body-from ") => match std::fs::read_to_string(r[10..].trim()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
                        Some(m) if m.is_object() => self.rx.demo_body = Some(m),
                        _ => return Some("error body-from: no message JSON there".into()),
                    },
                    r if r.starts_with("thread-from ") => match std::fs::read_to_string(r[12..].trim()).ok().and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok()) {
                        Some(messages) if !messages.is_empty() && messages.iter().all(|m| m["id"].is_string()) => self.rx.demo_thread = messages,
                        _ => return Some("error thread-from: expected a nonempty JSON array of messages".into()),
                    },
                    _ => return Some("usage: reader-pref showRowActionButton on|off | fixture on | body-from FILE | thread-from FILE".into()),
                }
                cx.request_redraw_all();
                "ok".into()
            }
            // keywords ID: a listed message's keywords (the probes read each member's own flags)
            "keywords" => mail::email(rest.trim()).map(|m| m["keywords"].to_string()).unwrap_or_else(|| "no message".into()),
            // forward-name ID: the file name Forward as attachment gives a listed message
            "forward-name" => mail::email(rest.trim()).map(|m| crate::dlnames::forward_name(&m)).unwrap_or_else(|| "no message".into()),
            "act" | "act-row" => {
                // (an action run by the hook is a gesture, as a real one is)
                self.reader.bump_gesture();
                let action = args.next().unwrap_or("");
                let ids: Vec<String> = args.map(String::from).collect();
                let ids = if ids.is_empty() { self.targets(cmd == "act-row") } else { ids };
                if action.is_empty() || ids.is_empty() { return Some("usage: act ACTION [ID..] (the open message by default)".into()); }
                self.act(cx, ids, action, cmd == "act-row");
                format!("ok {}", self.rx.last)
            }
            "tool" | "reader-tool" if matches!(rest, "reply" | "reply-all") => {
                let kind = if rest == "reply-all" { Kind::ReplyAll } else { Kind::Reply };
                self.compose(cx, kind, false);
                format!("ok {}", self.rx.last)
            }
            "quick-reply" => { self.quick_reply(cx); "ok".into() }
            "tool" | "reader-tool" => {
                let t = match rest { "primary-reply" => Tool::Reply, "alternate-reply" => Tool::ReplyAll, "forward" => Tool::Forward, "archive" => Tool::Archive, "delete" => Tool::Delete,
                    "spam" => Tool::Spam, "move" => Tool::Move, "tag" => Tool::Tag, "unread" => Tool::Unread, "star" => Tool::Star, "more" => Tool::More, _ => return Some("usage: tool reply|reply-all|forward|archive|delete|spam|move|tag|unread|star|more".into()) };
                self.reader_tool(cx, t);
                format!("ok {}", self.rx.last)
            }
            "reply-menu" => { self.reply_menu(cx); "ok".into() }
            // the More menu's Save as .eml (a path queued by `save PATH`), then After export
            "save-eml" => { self.save_eml(cx); format!("ok {}", self.rx.last) }
            // ctx at X Y: the open message's context menu at a point (the shots)
            "ctx" if rest.starts_with("at ") => {
                let n: Vec<f32> = rest[3..].split_whitespace().filter_map(|v| v.parse().ok()).collect();
                let [x, y] = n[..] else { return Some("usage: ctx at X Y".into()) };
                self.context_menu(cx, (x, y), false);
                "ok".into()
            }
            "ctx" => {
                let from_list = rest == "list";
                let at = if from_list {
                    self.mlist.sel.cursor().and_then(|r| self.mlist.row_rect(self.list_body(&self.frame(cx)), r)).map(|r| (r.x + 80.0, r.cy())).unwrap_or(self.pointer)
                } else { self.reader.web_slot().or(Some(self.reader.view())).map(|r| (r.x + 60.0, r.y + 40.0)).unwrap_or(self.pointer) };
                self.context_menu(cx, at, from_list);
                "ok".into()
            }
            "menu-pick" if matches!(self.menu, Some(WinMenu::Tree(..))) => {
                let Some(m) = self.menu.as_mut() else { return Some("no menu".into()) };
                match m.pick_label(rest) {
                    Some(Some(p)) => { self.menu_chose(cx, p); format!("ok {}", self.rx.last) }
                    Some(None) => { cx.request_redraw_all(); "ok submenu".into() },
                    None => format!("no item {rest}"),
                }
            }
            "menu-pick" => {
                let Some(m) = self.menu.as_mut() else { return Some("no menu".into()) };
                let want = rest.trim().to_lowercase();
                let available = |i: usize| m.is_shown(i) && m.items[i].enabled;
                let i = rest.trim().parse::<usize>().ok().filter(|&i| available(i)).or_else(|| {
                    m.items.iter().enumerate().position(|(i, it)| available(i) && it.label.replace('&', "").to_lowercase().starts_with(&want))
                });
                let Some(i) = i else { return Some(format!("no item {rest}")) };
                m.hover = Some(i);
                match m.activate() {
                    Some((p, keep)) => {
                        if keep { self.menu_keep(cx, p); } else { self.menu_chose(cx, p); }
                        format!("ok {}", self.rx.last)
                    }
                    None => "that item cannot be chosen".into(),
                }
            }
            "picker" => match rest {
                "" => { self.open_picker(cx, false); "ok".into() }
                "move" => {
                    if self.menu.as_ref().and_then(WinMenu::folder_level).is_none() { return Some("no folder picker".into()); }
                    self.menu_key(cx, &KeyPress { name: Some(KeyName::Enter), mods: Mods::default(), text: None, repeat: false });
                    format!("ok {}", self.rx.last)
                }
                "cancel" if self.menu.as_ref().and_then(WinMenu::folder_level).is_some() => { self.menu = None; cx.request_redraw_all(); "ok".into() }
                id => {
                    let Some(WinMenu::Tree(c, _)) = self.menu.as_mut() else { return Some("no picker (picker opens it)".into()) };
                    let Some(level) = c.folder_picker_level() else { return Some("no folder picker".into()) };
                    let row = c.menu(level).and_then(|m| m.items.iter().position(|it| picker_destination(&it.id) == Some(id)));
                    if row.is_some_and(|i| c.highlight(level, i)) { cx.request_redraw_all(); "ok".into() }
                    else { format!("no folder {id} in the picker") }
                }
            },
            "move" => {
                let to = rest.trim();
                if self.tree.folder(to).is_none() { return Some(format!("no folder {to}")); }
                let ids = self.targets(false);
                let action = match crate::shared_mail::folder_ref(to) {
                    Some((_, _, raw)) => super::reader_actions::move_in(&super::reader_actions::write_source(to), raw),
                    None => format!("move:{to}"),
                };
                self.act(cx, ids, &action, false);
                format!("ok {}", self.rx.last)
            }
            "tag" => {
                let id = rest.trim();
                let ids = self.targets(false);
                let on = ids.first().and_then(|i| mail::email(i)).is_some_and(|m| crate::tags::has(&m, id));
                self.act(cx, ids, &format!("{}:{id}", if on { "untag" } else { "tag" }), false);
                format!("ok {}", self.rx.last)
            }
            "tag-menu" => { let r = self.reader.tool_rect(Tool::Tag).unwrap_or_default(); self.tag_menu(cx, false, (r.x, r.bottom())); "ok".into() }
            "compose" => {
                let k = match rest { "reply" => Kind::Reply, "reply-all" => Kind::ReplyAll, "forward" => Kind::Forward, _ => return Some("usage: compose reply|reply-all|forward".into()) };
                self.compose(cx, k, false);
                format!("ok {}", self.rx.last)
            }
            "draft" if rest == "close" => { self.rx.draft = None; self.rx.draft_press.cancel(); cx.request_redraw_all(); "ok".into() }
            "banner" => {
                let (key, act) = (args.next().unwrap_or(""), args.next().unwrap_or(""));
                let found = self.reader.banners.iter().enumerate().find(|(_, b)| b.key == key)
                    .and_then(|(bi, b)| b.actions.iter().position(|a| a.0 == act).map(|ai| (bi, ai)));
                match found {
                    None if key == "unsub" && act == "start" && self.reader.unsub_tip.is_some() => {
                        let id = self.reader.guard.current().unwrap_or("").to_string();
                        self.unsub_start(&id);
                        self.refresh_banners();
                        cx.request_redraw_all();
                        "ok unsub start".into()
                    }
                    Some((bi, ai)) => { self.banner_action(cx, bi, ai); format!("ok {}", self.rx.last) }
                    None if act == "close" => {
                        self.rx.closed.insert(key.to_string());
                        self.refresh_banners();
                        cx.request_redraw_all();
                        "ok".into()
                    }
                    None => format!("no banner {key} with action {act}"),
                }
            }
            // the demo's invitation as a cancellation or a counter proposal (its banner's buttons)
            "invite-demo" => {
                if !crate::reader::demo_invite(rest.trim()) { return Some("usage: invite-demo cancel|counter (the demo's open invitation)".into()); }
                self.refresh_banners();
                cx.request_redraw_all();
                "ok".into()
            }
            // Copy code's preview: `code-preview "json string"` (or plain text) opens it as a button
            // click would; `code-preview copy|cancel|key K`
            "code-preview" => {
                let arg = rest.trim();
                match arg {
                    "copy" => self.code_command_key(cx, KeyName::Char('c'), Mods { ctrl: true, ..Mods::default() }),
                    "cancel" => self.code_command_key(cx, KeyName::Escape, Mods::default()),
                    k if k.starts_with("key ") => match mdshared_ui::keys::parse(&k[4..]) {
                        Some(chord) => self.code_command_key(cx, chord.key, chord.mods),
                        None => format!("unknown key {}", &k[4..]),
                    },
                    _ => {
                        let text = if arg.starts_with('"') { match serde_json::from_str::<String>(arg) { Ok(t) => t, Err(e) => return Some(format!("error {e}")) } } else { arg.to_string() };
                        self.copy_code_block(cx, text, "", None);
                        format!("ok open={} {}", self.rx.code.is_some(), self.status)
                    }
                }
            }
            "att" if rest == "confirm" => { self.risky_answer(cx, 1); format!("ok {} asked={}", self.rx.last, self.rx.risky.is_some()) }
            "att" if rest == "cancel" => { self.risky_close(); cx.request_redraw_all(); "ok".into() }
            // `att preview-as NAME`: a made-up attachment NAME of the open message previewed (the
            // demo's own files: an .html one is a page)
            "att" if rest.starts_with("preview-as ") && self.demo => {
                let name = rest["preview-as ".len()..].trim();
                let msg = self.reader.guard.current().unwrap_or("").to_string();
                let a = json!({"name": name, "type": "", "size": 64, "disposition": "attachment", "blobId": format!("demo-as-{name}")});
                if self.preview_att_value(cx, &msg, a) { format!("ok {}", self.rx.last) } else { "not previewed".into() }
            }
            "att" => {
                let (what, n) = (args.next().unwrap_or(""), args.next().and_then(|s| s.parse::<usize>().ok()));
                match (what, n) {
                    ("open", Some(i)) => { self.open_att(cx, i); format!("ok {}", self.rx.last) }
                    ("preview", Some(i)) => { self.preview_att(cx, i); format!("ok {}", self.rx.last) }
                    ("save", Some(i)) => { self.save_att(cx, i); "ok (the answer is in reader.last when written)".into() }
                    ("all", _) => { if let Some(id) = self.rx.shown_row.clone() { self.download_all(cx, &id); } format!("ok {}", self.rx.last) }
                    _ => "usage: att open|preview|save N | att all|confirm|cancel".into(),
                }
            }
            "thread" => self.conv_command(cx, rest.trim()),
            "quote" => { let on = self.reader.toggle_quote(); cx.request_redraw_all(); format!("ok {on} open={}", self.reader.quote_open) }
            "link" => { self.follow_link(cx, rest.trim()); format!("ok {}", self.rx.links.last().cloned().unwrap_or_default()) }
            "web-key" => match webview::page_key(rest).or_else(|| mdshared_ui::keys::parse(rest)
                .map(|chord| WebEvent::Key { name: chord.key, mods: chord.mods, repeat: false })) {
                Some(event) => { self.web_event(cx, event); "ok".into() }
                None => format!("unknown key {rest}"),
            },
            "web-nav" => {
                let (allow, link) = webview::navigation(rest.trim(), self.rx.shell_ready, crate::mailview::links_off());
                if let Some(u) = link { self.follow_link(cx, &u); }
                format!("allow {allow}")
            }
            _ => return None,
        })
    }
}

/// Whether to act on the given messages, expand whole rows, or use already expanded members.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum MailTargets {
    Messages,
    Rows,
    CompletedArchiveRows,
    Members(Option<Vec<(String, String)>>),
}

pub(super) fn all_original_sources_present(ids: &[String], scope: &[(String, String)]) -> bool {
    let scope: std::collections::HashMap<_, _> = scope.iter().map(|(id, folder)| (id.as_str(), folder.as_str())).collect();
    ids.iter().all(|id| {
        let Some(message) = mail::email(id).or_else(|| mail::conv_message(id)) else { return false };
        scope.get(crate::unified::real_id(id)).is_some_and(|folder| message["mailboxIds"][*folder] == true)
    })
}

fn deltas_for_rows(count_changes: &[(String, Vec<(String, i64, i64)>)], ids: &[String]) -> Vec<(String, i64, i64)> {
    let ids: HashSet<_> = ids.iter().map(String::as_str).collect();
    count_changes.iter().filter(|(id, _)| ids.contains(id.as_str()))
        .flat_map(|(_, changes)| changes.iter().cloned()).collect()
}

pub(super) fn permanent_confirmations(groups: &[(String, Vec<String>)], action: &str)
    -> Vec<(String, Option<jmap::DeleteConfirmation>)>
{
    if action != "delete" { return Vec::new(); }
    groups.iter().filter(|(role, _)| mail::delete_destroys(role))
        .flat_map(|(role, ids)| ids.iter().map(|id| (id.clone(), mail::delete_confirmation(id, role))))
        .collect()
}

/// The ids still present for a menu command. An empty result cancels the command.
pub(super) fn still_here(ids: &[String], here: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    let live: Vec<String> = ids.iter().filter(|i| here(i)).cloned().collect();
    (!live.is_empty()).then_some(live)
}

/// The tag of a tag row's id (`tag:ID` or `untag:ID`), or `None` for any other row.
fn tag_of(id: &Pick) -> Option<String> {
    let Pick::Do(Cmd::Mail(a)) = id else { return None };
    let (verb, tag) = a.split_once(':')?;
    (verb == "tag" || verb == "untag").then(|| tag.to_string())
}

fn has_tag(m: Option<&Value>, tag: &str) -> bool { m.is_some_and(|m| crate::tags::has(m, tag)) }

fn activates_draft(mode: OpenMode, message: &Value) -> bool {
    mode == OpenMode::Activate && message["keywords"]["$draft"] == true
}

fn reader_seen_action(seen: bool) -> (&'static str, &'static str) {
    if seen { ("Mark as read", "read!") } else { ("Mark as unread", "unread!") }
}

fn update_reader_seen_row(items: &mut [Item<Pick>], seen: bool) {
    if let Some(item) = items.iter_mut().find(|item| matches!(item.id, Pick::Do(Cmd::ReaderSeen(_)))) {
        item.id = Pick::Do(Cmd::ReaderSeen(seen));
        item.label = reader_seen_action(seen).0.into();
    }
}

/// "Open this attachment?" as a dialog of the builder: a program may run, so Cancel is the accent
/// and the default and Open anyway is a plain button.
pub(super) fn risky_link_dialog(w: f32) -> crate::ui::dialog::Dialog {
    use crate::ui::dialog::{Dialog, Role};
    Dialog::new("Open this link?", "").width(w).content(70.0).button(Role::SafeDefault, "Cancel").button(Role::Secondary, "Open anyway")
}

pub(super) fn risky_dialog(w: f32) -> crate::ui::dialog::Dialog {
    use crate::ui::dialog::{Dialog, Role};
    Dialog::new("Open this attachment?", "").width(w).content(70.0).button(Role::SafeDefault, "Cancel").button(Role::Secondary, "Open anyway")
}

#[cfg(test)]
#[test]
fn layout_preview_keeps_an_editable_draft_in_the_reader() {
    let draft = json!({"keywords": {"$draft":true}, "textBody":[{"partId":"1","type":"text/plain"}]});
    assert!(activates_draft(OpenMode::Activate, &draft));
    assert!(!activates_draft(OpenMode::LayoutPreview, &draft));
}

#[cfg(test)]
#[test]
fn activating_an_unsupported_draft_offers_to_continue_it() {
    let draft = json!({
        "keywords": {"$draft": true},
        "htmlBody": [{"partId": "h", "type": "text/html"}],
        "bodyValues": {"h": {"value": "<form><input value='unsupported'></form><p>Draft</p>"}}
    });
    assert!(!crate::compose::composer_draft(&draft));
    assert!(activates_draft(OpenMode::Activate, &draft));
    assert!(!activates_draft(OpenMode::LayoutPreview, &draft));
}

#[cfg(test)]
#[test]
fn delayed_read_refreshes_the_visible_command_without_inverting_a_captured_choice() {
    let (label, _) = reader_seen_action(true);
    let mut items = vec![Item::new(Pick::Do(Cmd::ReaderSeen(true)), label)];
    let shown = items[0].id.clone();
    update_reader_seen_row(&mut items, false);
    assert_eq!(items[0].label, "Mark as unread");
    assert_eq!(items[0].id, Pick::Do(Cmd::ReaderSeen(false)));
    let Pick::Do(Cmd::ReaderSeen(seen)) = shown else { panic!("expected an explicit read action"); };
    assert_eq!(reader_seen_action(seen).1, "read!");
}

fn menu_has_tag(message: Option<&Value>, tag: &str, from_list: bool) -> bool {
    if from_list {
        message.is_some_and(|m| crate::thread_rows::members(m).any(|member| crate::tags::has(member, tag)))
    } else {
        has_tag(message, tag)
    }
}

/// Brings the tag rows of `lv` to what the messages have (`has(tag)`): the tick, and the id the
/// next press runs.
pub(super) fn tag_owner(ids: &[String], login: &impl Fn(&String) -> String) -> Option<String> {
    let owner = login(ids.first()?);
    ids.iter().all(|id| login(id) == owner).then_some(owner)
}

fn tick_tag_rows(lv: &mut Menu<Pick>, has: &dyn Fn(&str) -> bool) {
    for it in lv.items.iter_mut() {
        let Some(tag) = tag_of(&it.id) else { continue };
        let on = has(&tag);
        it.checked = on;
        it.id = Pick::Do(Cmd::Mail(format!("{}:{tag}", if on { "untag" } else { "tag" })));
    }
}

#[cfg(test)]
mod tag_row_tests {
    use super::*;

    /// A rebuilt Tag submenu reflects the tags on its message and the next toggle for each.
    #[test]
    fn tag_rows_follow_the_messages_and_a_press_goes_by_the_tick() {
        let row = |t: &str, on: bool| Item::new(Pick::Do(Cmd::Mail(format!("{}:{t}", if on { "untag" } else { "tag" }))), t.to_string());
        let mut m = Menu::new(vec![row("work", false), row("home", false), Item::new(Pick::Do(Cmd::ManageTags), "Manage tags")], 0.0, 0.0, false);
        // fresh from the tree (nothing ticked) while the message has "work": synced
        tick_tag_rows(&mut m, &|t: &str| t == "work");
        assert!(m.items[0].checked && !m.items[1].checked);
        assert_eq!(m.items[0].id, Pick::Do(Cmd::Mail("untag:work".into())));
        assert_eq!(m.items[1].id, Pick::Do(Cmd::Mail("tag:home".into())));
        assert_eq!(tag_of(&m.items[2].id), None, "not a tag row");
        // both tagged now: the rows say so
        tick_tag_rows(&mut m, &|_: &str| true);
        assert!(m.items[0].checked && m.items[1].checked);
        assert_eq!(m.items[1].id, Pick::Do(Cmd::Mail("untag:home".into())));
        assert_eq!(m.items[2].id, Pick::Do(Cmd::ManageTags));
    }

    /// The tag rows read the menu's message as the menu does (`menu_message`): the list's copy,
    /// or the open message when the list has no copy of it, so its ticks are not reset every frame.
    #[test]
    fn tag_rows_read_the_open_message_when_the_list_has_no_copy() {
        let open = serde_json::json!({"id": "r1", "keywords": {"$label:work": true}});
        let ids = vec!["r1".to_string()];
        let first = menu_message(&ids, |_| None, Some(&open));
        let has = |tag: &str| has_tag(first.as_ref(), tag);
        let mut m = Menu::new(vec![Item::new(Pick::Do(Cmd::Mail("tag:work".into())), "Work")], 0.0, 0.0, false);
        tick_tag_rows(&mut m, &has);
        assert!(m.items[0].checked, "ticked from the open message");
        assert_eq!(m.items[0].id, Pick::Do(Cmd::Mail("untag:work".into())));
        // another open message: nothing to read, not ticked
        let other = serde_json::json!({"id": "r2", "keywords": {"$label:work": true}});
        assert!(menu_message(&ids, |_| None, Some(&other)).is_none());
    }
}

#[cfg(test)]
mod menu_target_tests {
    use super::still_here;

    #[test]
    fn a_menu_acts_on_its_own_messages_and_never_on_the_selection() {
        let ids = vec!["a".to_string(), "b".to_string()];
        // all still listed: all of them
        assert_eq!(still_here(&ids, |_| true), Some(ids.clone()));
        // one went while the menu was up: the other only
        assert_eq!(still_here(&ids, |i| i == "b"), Some(vec!["b".to_string()]));
        // the target row vanished: nothing (the caller closes the menu, no fallback)
        assert_eq!(still_here(&["gone".to_string()], |_| false), None);
        assert_eq!(still_here(&[], |_| true), None);
    }
}

/// The status line when the HTML view could not be made: a warning that names the failure (the
/// reader only says there is no HTML view and shows the text).
fn web_start_failed(why: &str) -> Status { format!("The HTML view could not start: {why}").as_warning() }

/// The status tie of "the HTML view is slow to start" (it goes when the view is ready).
#[cfg(windows)]
pub(super) const SLOW_WEB_START: &str = "web-start";
/// How many `Timer::WebStart` waits (15 s each) one start is given before it is dropped, and how
/// many dropped starts turn the HTML view off for the session.
#[cfg(any(windows, test))]
const WEB_START_WAITS: u32 = 8;
#[cfg(any(windows, test))]
const WEB_START_TRIES: u32 = 3;

#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
enum SlowWebStart {
    /// Keep waiting for this start (the message shows as text).
    Wait,
    /// Give this start up; the next message opened starts the view again.
    Drop,
    /// Give up for the session: the messages show as text until mdmail restarts.
    Fail,
}

/// What a start does when `Timer::WebStart` runs out for the `waits`th time, `dropped` starts
/// having been given up before it.
#[cfg(any(windows, test))]
fn slow_web_start(waits: u32, dropped: u32) -> SlowWebStart {
    if waits < WEB_START_WAITS { SlowWebStart::Wait }
    else if dropped + 1 < WEB_START_TRIES { SlowWebStart::Drop }
    else { SlowWebStart::Fail }
}

/// One `Timer::WebStart` wait; the demo can shorten it (`MDMAIL_DEMO_WEBVIEW_START_WAIT_MS`) to
/// test a slow start without waiting minutes.
#[cfg(windows)]
fn web_start_wait() -> std::time::Duration {
    crate::automation::enabled().then(|| std::env::var("MDMAIL_DEMO_WEBVIEW_START_WAIT_MS").ok()).flatten()
        .and_then(|v| v.parse::<u64>().ok()).filter(|&ms| ms > 0)
        .map_or(Timer::WebStart.delay(), std::time::Duration::from_millis)
}

#[cfg(test)]
mod slow_web_start_tests {
    use super::{slow_web_start, SlowWebStart, WEB_START_TRIES, WEB_START_WAITS};

    #[test]
    fn a_slow_start_is_waited_for_then_tried_again_before_the_view_turns_off() {
        // the first timeouts of a start only wait: a start that is slow is not a failure
        for waits in 1..WEB_START_WAITS { assert_eq!(slow_web_start(waits, 0), SlowWebStart::Wait); }
        // a start that never finishes is dropped, and the next one tried
        assert_eq!(slow_web_start(WEB_START_WAITS, 0), SlowWebStart::Drop);
        for dropped in 0..WEB_START_TRIES - 1 { assert_eq!(slow_web_start(WEB_START_WAITS, dropped), SlowWebStart::Drop); }
        // a later start still waits as long
        assert_eq!(slow_web_start(1, WEB_START_TRIES - 1), SlowWebStart::Wait);
        // the last start's end turns the view off for the session
        assert_eq!(slow_web_start(WEB_START_WAITS, WEB_START_TRIES - 1), SlowWebStart::Fail);
    }
}

#[cfg(test)]
mod web_start_failed_tests {
    #[test]
    fn a_failed_html_view_says_why_as_a_warning() {
        let s = super::web_start_failed("This window cannot embed WebKitGTK.");
        assert_eq!(s.text(), "The HTML view could not start: This window cannot embed WebKitGTK.");
        assert!(s.is_problem(), "a warning stays until closed");
    }
}

/// The message a menu for `ids` describes (its star, read state, sender): the list's copy of the
/// first, else the open message only when it is that very one (never another message's state).
/// What View source on a card keeps of the reader while the card becomes the open message: the
/// conversation's cards (expanded, folded, the ring's card), the scroll and whether the ring showed.
#[derive(Debug)]
pub(super) struct SourceReturn {
    pub(super) id: String,
    pub(super) view: Option<crate::ui::thread_view::CardView>,
    pub(super) scroll: f64,
    pub(super) ring: bool,
}

/// What a reader gesture acts on, captured when it begins (a toolbar press, a key, the More
/// menu opening) and carried to [`Shell::act_scope`], so the action takes exactly what the label
/// said then, whatever changes in between (the ring going with the press, a group growing).
#[derive(Clone, Debug, PartialEq)]
pub(super) enum ReaderScope {
    /// The open message; no similar-emails group is stacked.
    Open(String),
    /// One card of a group's stack, the one the keyboard's ring is on ("This message").
    Card(String),
    /// The whole group ("All N"): its row, its size and the messages it held (`mail::freeze`).
    Group { row: String, n: usize, frozen: mail::Frozen },
}

/// The toolbar's label for `scope`: "All 3" for a whole group, "This message" for a card of a
/// group; none outside a group.
fn scope_label(scope: Option<&ReaderScope>) -> Option<String> {
    match scope? {
        ReaderScope::Group { n, .. } => Some(format!("All {n}")),
        ReaderScope::Card(_) => Some("This message".into()),
        ReaderScope::Open(_) => None,
    }
}

#[cfg(test)]
#[test]
fn a_group_open_in_the_reader_acts_on_the_scope_its_label_names() {
    let group = ReaderScope::Group { row: "m6".into(), n: 3, frozen: Default::default() };
    assert_eq!(scope_label(Some(&group)).as_deref(), Some("All 3"));
    assert_eq!(scope_label(Some(&ReaderScope::Card("m7".into()))).as_deref(), Some("This message"));
    assert_eq!(scope_label(Some(&ReaderScope::Open("m6".into()))), None);
    // every reader path runs through the captured scope and the one executor
    let src = include_str!("reading.rs");
    let body = |name: &str| src.split(name).nth(1).unwrap().split("\n    pub(super) fn ").next().unwrap().to_string();
    assert!(body("fn reader_tool(").contains("press_scope"), "a toolbar click acts in the scope its press began in");
    assert!(body("fn reader_tool_in(").contains("self.act_scope(cx, scope"));
    assert!(body("fn mail_key(").contains("self.reader_scope()") && body("fn mail_key(").contains("self.act_scope("));
    assert!(!body("fn reader_tool_in(").contains("self.act(cx"), "no reader tool resolves its targets again");
    let cmd = body("fn mail_cmd(");
    assert!(cmd.contains("menu_scope") && cmd.contains("self.reader_tool_in(cx, t, scope)") && cmd.contains("self.act_scope(cx, scope"));
}

pub(super) fn menu_message(ids: &[String], list: impl Fn(&str) -> Option<Value>, open: Option<&Value>) -> Option<Value> {
    let id = ids.first()?;
    list(id).or_else(|| open.filter(|m| m["id"].as_str() == Some(id.as_str())).cloned())
}

#[cfg(test)]
mod body_menu_target_tests {
    use super::menu_message;
    use serde_json::json;

    #[test]
    fn a_menu_reads_its_own_message() {
        let open = json!({"id": "B", "keywords": {"$flagged": true}});
        let ids = vec!["A".to_string()];
        // A is not in the list and not open: no state is borrowed from B
        assert_eq!(menu_message(&ids, |_| None, Some(&open)), None);
        assert_eq!(menu_message(&["B".to_string()], |_| None, Some(&open)), Some(open.clone()));
        assert_eq!(menu_message(&ids, |i| Some(json!({"id": i})), Some(&open)), Some(json!({"id": "A"})));
    }
}

/// The demo's message as a small .eml (it has no server copy): its sender, recipients, subject
/// and date, and its text or preview.
pub(super) fn demo_eml(m: &Value) -> String {
    let addrs = |k: &str| m[k].as_array().map(|a| a.iter().filter_map(|x| x["email"].as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let text = m["bodyValues"].as_object().and_then(|b| b.values().next()).and_then(|v| v["value"].as_str())
        .or_else(|| m["preview"].as_str()).unwrap_or("");
    let one = |v: &str| v.replace(['\r', '\n'], " ");
    format!("From: {}\r\nTo: {}\r\nSubject: {}\r\nDate: {}\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{}\r\n",
        one(&addrs("from")), one(&addrs("to")), one(m["subject"].as_str().unwrap_or("")), one(m["receivedAt"].as_str().unwrap_or("")), text.replace("\r\n", "\n").replace('\n', "\r\n"))
}

/// Preserve an independent local block, including one that appeared during the fetch.
fn local_reader_block(links_off: bool, before: &Value, current: Option<&Value>) -> bool {
    links_off && (!actions::links_off_at_open(before, false)
        || current.is_some_and(|message| !actions::links_off_at_open(message, false)))
}

/// A row string alone cannot identify an open message after an account switch.
fn full_body_owner(start: &jmap::Client, original: &str, current: &jmap::Client, shown: &str) -> bool {
    start.login_key() == current.login_key() && start.account == current.account
        && crate::unified::real_id(original) == crate::unified::real_id(shown)
}
#[cfg(test)]
#[test]
fn full_reload_keeps_an_independent_local_phishing_block() {
    let clean = json!({"keywords":{}});
    let flagged = json!({"keywords":{"$phishing":true}});
    for (before, current) in [(&clean, &clean), (&flagged, &clean)] {
        let carried = local_reader_block(true, before, Some(current));
        let page = crate::reader::full_body_current(crate::prepare_message_body(&clean), &clean, false, carried);
        assert!(page.links_off);
    }
    assert!(!local_reader_block(true, &flagged, Some(&flagged)));
}

#[cfg(test)]
#[test]
fn load_full_completion_cannot_install_into_a_same_id_row_in_another_account() {
    let a = jmap::Client::fake("https://first-reader.test", "a", &[], |_| unreachable!());
    let b = a.scoped("b");
    let other = jmap::Client::fake("https://second-reader.test", "a", &[], |_| unreachable!());
    assert!(full_body_owner(&a, "same-id", &a, "same-id"));
    assert!(!full_body_owner(&a, "same-id", &b, "same-id"));
    assert!(!full_body_owner(&a, "same-id", &other, "same-id"));
}
/// "Edit as new" is offered on a message in Sent that is not a draft (Bulwark message-actions).
/// The action of the controls labelled Restore / Move to Inbox / Archive by the folder role.
pub(super) const SLOT: &str = "archive-slot";

fn slot_action<'a>(action: &'a str, slot: &'a Option<(String, &'static str)>) -> &'a str {
    if action == SLOT { slot.as_ref().map_or("archive", |(a, _)| a.as_str()) } else { action }
}

/// A card's files as Download all takes them: its attachments, inline pictures left out when the
/// reader leaves them out.
fn card_files(m: &Value) -> Vec<Value> {
    let hide_inline = settings::bool_pref("hideInlineImageAttachments", true);
    crate::tnef::shown_attachments(m).as_array().into_iter().flatten()
        .filter(|a| !(hide_inline && mail::is_inline_image(a))).cloned().collect()
}

pub(super) fn edit_as_new_offered(role: &str, m: &Value) -> bool {
    role == "sent" && m["keywords"]["$draft"] != true
}

pub(super) fn folder_picker(rows: impl IntoIterator<Item = FolderRow<Pick>>, current: Option<&Pick>) -> FolderPicker<Pick> {
    FolderPicker::new(rows, current, "Find a folder").fold_diacritics(true)
}

fn picker_destination(pick: &Pick) -> Option<&str> {
    match pick {
        Pick::Do(Cmd::MoveTo { mailbox, .. }) => Some(mailbox),
        Pick::Do(Cmd::CopyTo(dest)) => Some(&dest.mailbox),
        Pick::RuleFolder { folder, .. } => folder.as_deref(),
        Pick::FileIn(folder) => folder.as_deref(),
        Pick::FileMove { to, .. } => Some(to),
        Pick::Folder(_, super::folder_menu::FCmd::MoveTo(_, dest)) => Some(dest),
        _ => None,
    }
}

/// What a page's event does while an account change runs.
#[derive(Debug, PartialEq)]
pub(super) enum SwitchGate { Pass, Drop, Cancel }

pub(super) fn switch_gate(active: bool, ev: &WebEvent) -> SwitchGate {
    if !active { return SwitchGate::Pass; }
    match ev {
        WebEvent::Key { name: KeyName::Escape, repeat: false, .. } => SwitchGate::Cancel,
        WebEvent::Key { .. } | WebEvent::Body(_) | WebEvent::Link(_) | WebEvent::RiskyLink(..) | WebEvent::CopyCode(..) | WebEvent::Wheel(_) => SwitchGate::Drop,
        _ => SwitchGate::Pass,
    }
}

#[cfg(test)]
mod switch_gate_tests {
    use super::*;
    use mdshared_ui::keys::Mods;

    fn key(name: KeyName, repeat: bool) -> WebEvent { WebEvent::Key { name, mods: Mods::default(), repeat } }

    #[test]
    fn pages_do_nothing_during_a_switch_and_escape_cancels() {
        assert_eq!(switch_gate(false, &key(KeyName::Delete, false)), SwitchGate::Pass);
        for ev in [key(KeyName::Delete, false), key(KeyName::Escape, true), WebEvent::Link("https://x.test".into()), WebEvent::Wheel(3.0)] {
            assert_eq!(switch_gate(true, &ev), SwitchGate::Drop, "{ev:?}");
        }
        assert_eq!(switch_gate(true, &key(KeyName::Escape, false)), SwitchGate::Cancel);
        assert_eq!(switch_gate(true, &WebEvent::Input), SwitchGate::Pass);
    }
}

#[cfg(test)]
mod delete_conversation_tests {
    use super::*;

    /// Bulwark 1.22.1: the reader's menus have "Delete conversation" under Delete, for a message
    /// whose conversation the list holds with more than one message; "forever" where Delete destroys.
    #[test]
    fn the_readers_menus_offer_delete_conversation_for_a_conversation_of_several_messages() {
        let _prefs = crate::settings::CacheScope::new();
        let msg = |id: &str| json!({"id": id, "threadId": "t1", "mailboxIds": {"inbox": true}});
        let mut thread = msg("a");
        crate::thread_rows::attach(&mut thread, vec![msg("b")], "a");
        mail::set_rows_for_test(true, vec![thread, json!({"id": "solo", "threadId": "t2"})]);
        let sh = Shell::new(true);
        let one = |id: &str| vec![id.to_string()];
        assert_eq!(sh.delete_conversation_label(&one("a"), false), Some("Delete &conversation"));
        assert_eq!(sh.delete_conversation_label(&one("b"), false), Some("Delete &conversation"));
        // not for a lone message, a list row's own menu (it deletes the row's conversation already), or a selection
        assert_eq!(sh.delete_conversation_label(&one("solo"), false), None);
        assert_eq!(sh.delete_conversation_label(&one("a"), true), None);
        assert_eq!(sh.delete_conversation_label(&["a".to_string(), "solo".to_string()], false), None);
        // where Delete destroys, the label says so
        crate::settings::set_pref("deleteAction", json!("permanent"));
        assert_eq!(sh.delete_conversation_label(&one("a"), false), Some("Delete conversation &forever"));
        // threading off: no conversation rows
        mail::set_rows_for_test(false, vec![json!({"id": "a", "threadId": "t1"})]);
        assert_eq!(sh.delete_conversation_label(&one("a"), false), None);
        mail::set_rows_for_test(false, vec![]);
    }
}

#[cfg(test)]
mod search_action_tests {
    use super::*;

    fn mailboxes() {
        mail::install_mailboxes("own", "search-action-tests", vec![
            json!({"id": "in", "role": "inbox"}), json!({"id": "ar", "role": "archive"}),
            json!({"id": "tr", "role": "trash"}),
        ]);
    }

    fn search_from_trash() -> Shell {
        let mut shell = Shell::new(true);
        shell.open = Some("tr".into());
        shell.searching = Some(ActiveSearch { text: "meeting".into(), scope: SearchScope::Account, date_preset: None });
        shell
    }

    #[test]
    fn search_delete_confirms_and_destroys_only_trash_hits_in_a_mixed_selection() {
        let _prefs = settings::CacheScope::new();
        settings::set_pref("deleteAction", json!("trash"));
        mailboxes();
        mail::set_rows_for_test(false, vec![
            json!({"id": "in-hit", "mailboxIds": {"in": true}}),
            json!({"id": "tr-hit", "mailboxIds": {"tr": true}}),
        ]);
        let mut shell = search_from_trash();
        let ids = vec!["in-hit".into(), "tr-hit".into()];
        let folder = shell.mail_action_folder();
        let groups = mail::role_groups(folder, &ids);
        assert_eq!(groups, vec![("inbox".to_string(), vec![ids[0].clone()]), ("trash".to_string(), vec![ids[1].clone()])]);
        let confirmations = permanent_confirmations(&groups, "delete");
        assert_eq!(confirmations.len(), 1);
        assert_eq!(confirmations[0].0, "tr-hit");
        assert!(confirmations[0].1.is_some());
        for (role, hits) in groups {
            let planned = actions::run_resolved_rows(&hits, "delete", folder, "", &ids, false);
            assert_eq!(planned.plan.permanent, role == "trash");
            assert_eq!(planned.undo.is_some(), role == "inbox");
            if role == "inbox" {
                assert!(planned.deltas.iter().any(|(id, total, _)| id == "tr" && *total == 1));
            }
        }
        shell.searching = None;
        assert_eq!(shell.mail_action_folder(), "tr");
        mail::set_rows_for_test(false, vec![]);
        mail::install_mailboxes("", "", vec![]);
    }

    #[test]
    fn search_archive_labels_follow_all_targeted_hits() {
        let _prefs = settings::CacheScope::new();
        mailboxes();
        let mut thread = json!({"id": "ar-hit", "threadId": "thread", "mailboxIds": {"ar": true}});
        let inbox = json!({"id": "in-hit", "threadId": "thread", "mailboxIds": {"in": true}});
        crate::thread_rows::attach(&mut thread, vec![inbox], "ar-hit");
        mail::set_rows_for_test(true, vec![thread, json!({"id": "tr-hit", "mailboxIds": {"tr": true}})]);
        let shell = search_from_trash();
        let slot = |ids: &[&str], expand| {
            let ids = ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
            shell.archive_slot(&ids, shell.mail_action_folder(), expand)
        };
        assert_eq!(slot(&["ar-hit"], false), Some(("move:in".into(), "Move to Inbox")));
        assert_eq!(slot(&["tr-hit"], false), Some(("move:in".into(), "Restore")));
        assert_eq!(slot(&["in-hit"], false), None);
        assert_eq!(slot(&["ar-hit", "tr-hit"], false), None);
        assert_eq!(slot(&["ar-hit"], true), None, "the list row also targets an Inbox hit");
        mail::set_rows_for_test(false, vec![]);
        mail::install_mailboxes("", "", vec![]);
    }

    #[test]
    fn search_review_archive_waits_for_an_entire_conversation() {
        mailboxes();
        let shell = search_from_trash();
        for folder in ["tr", "ar"] {
            let mut head = json!({"id": "head", "threadId": "thread", "mailboxIds": {folder: true}});
            head["__threadPartial"] = json!(true);
            let sibling = json!({"id": "other", "threadId": "thread", "mailboxIds": {folder: true}});
            mail::set_rows_for_test(true, vec![head]);
            let ids = vec!["head".into()];
            let deferred = shell.archive_slot_command(&ids, SLOT, mail::SEARCH, true);
            assert!(mail::complete_conversations(mail::list_generation(), vec![("head".into(), vec![sibling])]));
            assert_eq!(shell.archive_slot_command(&ids, &deferred, mail::SEARCH, true), "move:in");
        }
        mail::set_rows_for_test(false, vec![]);
        mail::install_mailboxes("", "", vec![]);
    }

    #[test]
    fn rereview_archive_asks_when_hydration_changes_the_label() {
        let _prefs = settings::CacheScope::new();
        settings::set_pref("confirmArchive", json!(true));
        mailboxes();
        let shell = search_from_trash();
        for (folder, label) in [("tr", "Restore"), ("ar", "Move to Inbox")] {
            let head = json!({"id": "head", "threadId": "thread", "mailboxIds": {folder: true}, "__threadPartial": true});
            let sibling = json!({"id": "other", "threadId": "thread", "mailboxIds": {folder: true}});
            mail::set_rows_for_test(true, vec![head]);
            let ids = vec!["head".into()];
            let deferred = shell.archive_slot_command(&ids, SLOT, mail::SEARCH, true);
            assert!(shell.archive_slot(&ids, mail::SEARCH, true).is_none());
            assert!(mail::complete_conversations(mail::list_generation(), vec![("head".into(), vec![sibling])]));
            assert_eq!(shell.archive_slot_command(&ids, &deferred, mail::SEARCH, true), "move:in");
            assert_eq!(shell.completed_archive_question(&ids, mail::SEARCH, true), Some(label));
            assert_eq!(shell.completed_archive_question(&ids, mail::SEARCH, false), None);
        }
    }

    #[test]
    fn rereview_disconnected_search_move_requires_reselection_without_original_sources() {
        let mut shell = search_from_trash();
        let client = jmap::Client::fake("https://preflight.example.test", "own", &[], |_| panic!("preflight must stay local"));
        shell.session = Session::Live { client: Arc::new(client) };
        let row = crate::unified::row_id("other@example.test", None, "hit");
        let ids = vec![row];
        let move_in = super::super::reader_actions::move_in("other@example.test", "work");
        for action in ["delete", "archive", move_in.as_str()] {
            let error = shell.write_plan(&ids, action).unwrap_err();
            let refusal = shell.preflight_retry_status(error, ids.clone(), action, mail::SEARCH, true, None);
            assert!(refusal.action().is_none());
            assert!(refusal.text().contains("Select the messages again"));
        }
    }

    #[test]
    fn rereview_retry_checks_all_original_sources_before_confirmation() {
        mailboxes();
        let ids = vec!["still".into(), "moved".into()];
        mail::set_rows_for_test(false, vec![
            json!({"id": "still", "mailboxIds": {"in": true}}),
            json!({"id": "moved", "mailboxIds": {"tr": true}}),
        ]);
        let scope = vec![("still".to_string(), "in".to_string()), ("moved".to_string(), "in".to_string())];
        assert!(!all_original_sources_present(&ids, &scope));
    }

    #[test]
    fn search_review_archive_keeps_the_membership_used_by_the_search_filter() {
        let _prefs = settings::CacheScope::new();
        mailboxes();
        mail::set_rows_for_test(true, vec![
            json!({"id": "hit", "threadId": "thread", "mailboxIds": {"work": true, "ar": true}, "__viewMailbox": "work"}),
        ]);
        let ids = vec!["hit".into()];
        assert_eq!(mail::message_role("hit"), "archive");
        let scope = mail::archive_move_scope(&ids, "archive");
        assert_eq!(scope, vec![("hit".to_string(), "ar".to_string())]);
        let mut plan = actions::run_resolved_rows_scoped(&ids, "move:in", mail::SEARCH, "", &ids, true, Some(&scope)).plan;
        let client = jmap::Client::fake("https://search-archive.example.test", "own", &[], |request| {
            let args = &request[0][1];
            let tag = &request[0][2];
            Ok(vec![match request[0][0].as_str() {
                Some("Email/get") => json!(["Email/get", {"list": [{"id": "hit", "mailboxIds": {"work": true, "ar": true}}]}, tag]),
                Some("Email/set") => {
                    assert_eq!(args["update"]["hit"], json!({"mailboxIds/ar": null, "mailboxIds/in": true}));
                    json!(["Email/set", {"updated": {"hit": null}}, tag])
                }
                _ => panic!("unexpected Archive request: {request}"),
            }])
        });
        mail::apply_remote_record(&client, &mut plan).unwrap();
        assert!(plan.failures.is_empty());
        mail::set_rows_for_test(false, vec![]);
        mail::install_mailboxes("", "", vec![]);
    }

    #[test]
    fn search_review_retry_carries_the_original_delete_scope() {
        let _prefs = settings::CacheScope::new();
        settings::set_pref("deleteAction", json!("trash"));
        mailboxes();
        mail::set_rows_for_test(false, vec![json!({"id": "hit", "mailboxIds": {"in": true}, "__viewMailbox": "in"})]);
        let shell = search_from_trash();
        let ids = vec!["hit".into()];
        let plan = actions::run_resolved_rows(&ids, "delete", mail::SEARCH, "", &ids, true).plan;
        let retry = shell.retry_mail_plan(ids, &plan, mail::SEARCH);
        assert_eq!(retry.move_scope, Some(vec![("hit".to_string(), "in".to_string())]));
        mail::set_rows_for_test(false, vec![json!({"id": "hit", "mailboxIds": {"later": true}, "__viewMailbox": "later"})]);
        let scope = retry.move_scope.as_deref().unwrap();
        assert!(!all_original_sources_present(&retry.ids, scope));
        let mut plan = actions::run_resolved_rows_scoped(&retry.ids, "delete", mail::SEARCH, "", &retry.ids, true, Some(scope)).plan;
        let client = jmap::Client::fake("https://search-retry.example.test", "own", &[], |request| {
            let tag = &request[0][2];
            Ok(vec![match request[0][0].as_str() {
                Some("Mailbox/get") => json!(["Mailbox/get", {"list": [{"id": "tr", "role": "trash"}]}, tag]),
                Some("Email/get") => json!(["Email/get", {"list": [{"id": "hit", "mailboxIds": {"later": true}}]}, tag]),
                _ => panic!("retry must skip the moved message: {request}"),
            }])
        });
        mail::apply_remote_record(&client, &mut plan).unwrap();
        assert_eq!(plan.failures, vec![("hit".into(), "The message has left its original folder.".into())]);
        mail::set_rows_for_test(false, vec![]);
        mail::install_mailboxes("", "", vec![]);
    }

    #[test]
    fn search_review_selection_summary_uses_the_adaptive_archive_label() {
        mailboxes();
        let shell = search_from_trash();
        for (folder, label) in [("tr", "Restore"), ("ar", "Move to Inbox"), ("in", "Archive")] {
            mail::set_rows_for_test(false, vec![json!({"id": "hit", "mailboxIds": {folder: true}})]);
            let ids = vec!["hit".into()];
            let buttons = shell.selection_summary_actions(&ids);
            assert_eq!(buttons[0], (label, true));
        }
        mail::set_rows_for_test(false, vec![]);
        mail::install_mailboxes("", "", vec![]);
    }

    #[test]
    fn search_shared_delete_checks_remove_and_destroy_rights_for_their_own_hits() {
        let _prefs = settings::CacheScope::new();
        settings::set_pref("deleteAction", json!("trash"));
        let client = jmap::Client::fake("https://search-acl.example.test", "own", &[], |_| panic!("permission check must be local"));
        client.set_live_session(json!({"accounts": {"team": {"isReadOnly": false,
            "accountCapabilities": {"urn:ietf:params:jmap:mail": {}}}}}));
        let login = client.login_key().to_string();
        let inbox = crate::unified::row_id(&login, Some("team"), "in-hit");
        let trash = crate::unified::row_id(&login, Some("team"), "tr-hit");
        let install = |may_remove: bool, may_add| crate::shared_mail::install("search-acl".into(), login.clone(), vec![crate::shared_mail::Account {
            email: None,
            id: "team".into(), name: "Team".into(), error: None,
            boxes: vec![
                json!({"id": "in", "role": "inbox", "myRights": {"mayRemoveItems": true, "mayDelete": false}}),
                json!({"id": "tr", "role": "trash", "myRights": {"mayRemoveItems": may_remove, "mayDelete": !may_remove, "mayAddItems": may_add}}),
                json!({"id": "ar", "role": "archive", "myRights": {"mayAddItems": false}}),
            ],
        }]);
        install(true, true);
        mail::set_rows_for_test(false, vec![
            json!({"id": inbox, "mailboxIds": {"in": true}}),
            json!({"id": trash, "mailboxIds": {"tr": true}}),
        ]);
        let mut shell = search_from_trash();
        shell.open = Some(crate::unified::row_id(&login, Some("team"), "tr"));
        shell.session = Session::Live { client: Arc::new(client) };
        let ids = [inbox, trash];
        assert_eq!(shell.list_action_error(&ids, "delete"), None);
        assert!(shell.list_action_error(&ids[..1], SLOT).unwrap().contains("destination"));
        install(false, true);
        assert!(shell.list_action_error(&ids, "delete").unwrap().contains("remove mail"));
        install(true, false);
        assert!(shell.list_action_error(&ids, "delete").unwrap().contains("destination"));
        crate::shared_mail::clear();
        mail::set_rows_for_test(false, vec![]);
    }

    fn search_with_restricted_sibling() -> (Shell, String) {
        let client = jmap::Client::fake("https://search-buttons.example.test", "own", &[], |_| panic!("permission check must be local"));
        client.set_live_session(json!({"accounts": {"team": {"isReadOnly": false,
            "accountCapabilities": {"urn:ietf:params:jmap:mail": {}}}}}));
        let login = client.login_key();
        let head = crate::unified::row_id(login, Some("team"), "head");
        let sibling = crate::unified::row_id(login, Some("team"), "sibling");
        crate::shared_mail::install("search-buttons".into(), login.into(), vec![crate::shared_mail::Account {
            email: None,
            id: "team".into(), name: "Team".into(), error: None,
            boxes: vec![
                json!({"id": "in", "role": "inbox", "myRights": {"mayRemoveItems": true}}),
                json!({"id": "restricted", "myRights": {"mayRemoveItems": false}}),
                json!({"id": "ar", "role": "archive", "myRights": {"mayAddItems": true}}),
                json!({"id": "tr", "role": "trash", "myRights": {"mayAddItems": true}}),
            ],
        }]);
        let mut row = json!({"id": head, "threadId": "thread", "mailboxIds": {"in": true}});
        let other = json!({"id": sibling, "threadId": "thread", "mailboxIds": {"restricted": true}});
        crate::thread_rows::attach(&mut row, vec![other], &head);
        mail::set_rows_for_test(true, vec![row]);
        let mut shell = search_from_trash();
        shell.session = Session::Live { client: Arc::new(client) };
        shell.mlist.rebuild(mail::list_rows());
        (shell, head)
    }

    #[test]
    fn search_review_selection_summary_checks_shared_permissions() {
        let _prefs = settings::CacheScope::new();
        let (shell, head) = search_with_restricted_sibling();
        let buttons = shell.selection_summary_actions(&[head]);
        assert_eq!(buttons[0], ("Archive", false));
        assert_eq!(buttons[1], ("Delete", false));
    }

    #[test]
    fn search_review_row_buttons_check_shared_permissions() {
        let _prefs = settings::CacheScope::new();
        let (shell, _) = search_with_restricted_sibling();
        let blocked = shell.row_blocked_buttons(0);
        assert!(blocked.contains(&mlist::RowAction::Delete));
        assert!(blocked.contains(&mlist::RowAction::Archive));
    }

    #[test]
    fn rereview_disabled_hover_buttons_do_not_activate() {
        let _prefs = settings::CacheScope::new();
        let (shell, _) = search_with_restricted_sibling();
        assert!(!shell.row_action_enabled(0, mlist::RowAction::Delete));
        assert!(shell.row_action_enabled(0, mlist::RowAction::More));
    }

    #[test]
    fn rereview_hover_expands_the_row_once_for_all_permissions() {
        let _prefs = settings::CacheScope::new();
        let (shell, _) = search_with_restricted_sibling();
        mail::take_action_id_expansions();
        let blocked = shell.row_blocked_buttons(0);
        assert!(blocked.contains(&mlist::RowAction::Archive));
        assert_eq!(mail::take_action_id_expansions(), 1);
    }

    #[test]
    fn search_review_delete_conversation_checks_every_member() {
        let _prefs = settings::CacheScope::new();
        let (shell, head) = search_with_restricted_sibling();
        assert!(shell.shared_action_error(std::slice::from_ref(&head), "delete", mail::SEARCH).is_none());
        assert!(!shell.delete_conversation_allowed(&[head]));
    }
}

#[cfg(test)]
mod page_hold_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_page_laying_out_another_message_is_held_for_a_while_only() {
        let t0 = Instant::now();
        let at = |n: u64| t0 + Duration::from_millis(n);
        // another message laying out: held (the reader's ground, then its skeleton, shows)
        assert!(page_held_at(true, true, Some(t0), at(10)));
        assert!(page_held_at(true, true, Some(t0), at(2000)));
        // the same message shown again (images, new colours): it stays on screen under the new frame
        assert!(!page_held_at(true, false, Some(t0), at(10)));
        // laid out and revealed: on screen
        assert!(!page_held_at(false, true, Some(t0), at(10)));
        // a page that never says it is laid out shows as it is after the limit
        assert!(!page_held_at(true, true, Some(t0), t0 + PAGE_HOLD_MAX));
        assert!(!page_held_at(true, true, None, at(10)));
    }

    /// While a page is held, its slot shows the colour of the page to come (and, while the body
    /// is on its way, the last page's own), not the reader's: a dark app between two light mails
    /// does not blink dark at each open.
    #[test]
    fn a_held_slot_shows_the_coming_pages_colour() {
        let (light, last) = (Some([0xff, 0xff, 0xff]), Some([0xfe, 0xfe, 0xf0]));
        assert_eq!(held_ground(&rp::Shown::Ready, true, true, light, last), light, "another message laying out");
        assert_eq!(held_ground(&rp::Shown::Loading, false, false, light, last), last, "the body on its way");
        assert_eq!(held_ground(&rp::Shown::Ready, true, false, light, last), None, "the same message shown again");
        assert_eq!(held_ground(&rp::Shown::Ready, false, false, light, last), None, "revealed");
        assert_eq!(held_ground(&rp::Shown::Loading, false, false, light, None), None, "no page before");
    }

    /// The limit is kept with nothing else drawing the window (animations off, no input): a
    /// fresh hold wakes the window when it is over.
    #[test]
    fn a_held_page_wakes_the_window_at_its_limit() {
        let t0 = Instant::now();
        let mut timers = Timers::new();
        // the same message shown again is not held: nothing to wake for
        arm_page_hold(&mut timers, false, t0);
        assert!(!timers.is_armed(Timer::PageHold));
        arm_page_hold(&mut timers, true, t0);
        let wake = timers.deadline(Timer::PageHold).unwrap();
        assert!(wake > t0 + PAGE_HOLD_MAX && !page_held_at(true, true, Some(t0), wake), "past the limit (a wake a little early still finds it over)");
        // another message before the limit: the wake moves with the new hold
        let t1 = t0 + Duration::from_millis(400);
        arm_page_hold(&mut timers, true, t1);
        let due = timers.deadline(Timer::PageHold).unwrap();
        assert_eq!(due, t1 + (wake - t0));
        // the first hold's wake, already on its way, comes: the second hold is still on, so
        // it is woken for too
        assert_eq!(timers.fired(Timer::PageHold.name(), wake), Some(Timer::PageHold));
        page_hold_woke(&mut timers, page_held_at(true, true, Some(t1), wake), Some(t1));
        assert_eq!(timers.deadline(Timer::PageHold), Some(due));
        // its own wake: the page is no longer held, nothing more
        assert_eq!(timers.fired(Timer::PageHold.name(), due), Some(Timer::PageHold));
        assert!(!page_held_at(true, true, Some(t1), due));
        page_hold_woke(&mut timers, page_held_at(true, true, Some(t1), due), Some(t1));
        assert!(!timers.is_armed(Timer::PageHold));
    }
}

/// Servo's network gate decides what may be made ahead (SL-03): no page that blocks remote content
/// where the gate is open, no page that lets it in where the gate is shut (opening it reloads the
/// whole view), and never a page not opened that would load anything from the web. Engines with a
/// policy per page have no gate.
#[test]
fn what_may_be_made_ahead_follows_the_servo_gate() {
    // Servo, gate shut (a blocked message on screen): a blocked page may wait or be made ahead
    assert!(may_stage(Some(false), false, true));
    assert!(may_stage(Some(false), false, false));
    // ... a page that lets remote content in may not (it reloads the view)
    assert!(!may_stage(Some(false), true, true));
    // gate open (after blocked -> allowed): a blocked page, opened or a neighbour, may not
    assert!(!may_stage(Some(true), false, true));
    assert!(!may_stage(Some(true), false, false));
    // the allowed page the user opens may; an allowed neighbour, never opened, may not
    assert!(may_stage(Some(true), true, true));
    assert!(!may_stage(Some(true), true, false));
    // WebView2 / WebKit: each page its own policy; a neighbour still loads nothing from the web
    assert!(may_stage(None, true, true));
    assert!(may_stage(None, false, false));
    assert!(!may_stage(None, true, false));
}

/// Only a view whose frames the window holds (Servo on Windows) waits for a frame after the page's
/// acknowledgement; WebView2, WebKit and Servo on Linux and macOS report none, and open at once.
#[test]
fn only_a_view_holding_frames_waits_for_one() {
    assert_eq!(after_fronted(true, false), Fronted::Commit, "no frame is ever reported: none is waited for");
    assert_eq!(after_fronted(true, true), Fronted::AwaitFrame);
    assert_eq!(after_fronted(false, true), Fronted::Failed);
    assert_eq!(after_fronted(false, false), Fronted::Failed);
}
