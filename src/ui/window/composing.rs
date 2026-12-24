//! The window's side of the composer (U6): opening one (Compose, reply, reply all, forward, a
//! mailto link, a draft from Drafts), its events, the recipient chips and their suggestions,
//! the find bar, the From menu, the draft autosave, Send with undo, schedule send, Attach,
//! Discard, Close, and quitting with a composer open. The composer itself is `ui::composer`;
//! the rules are `compose` and `autosave`, as in the old app.

use crate::ui::textin::UndoPass;
use super::*;

#[test]
fn masked_aliases_stay_with_the_login_even_when_jmap_account_ids_match() {
    let client = |base| Arc::new(jmap::Client::fake(base, "same-account", &[], |_| panic!("masked addresses are unsupported")));
    let a = client("https://masked-a.test");
    let b = client("https://masked-b.test");
    let mut shell = Shell::new(true);
    shell.comp.masked = vec![("Fixture alias".into(), "private@masked-a.test".into())];
    shell.comp.masked_scope = Some(a.state_key());
    shell.session = Session::Live { client: a.clone() };
    assert_eq!(shell.masked_addresses().len(), 1);
    shell.session = Session::Live { client: Arc::new(a.scoped("other-account")) };
    assert!(shell.masked_addresses().is_empty());
    shell.session = Session::Live { client: b };
    assert!(shell.masked_addresses().is_empty());
    shell.load_masked(None);
    assert!(shell.comp.masked.is_empty());
    assert!(shell.masked_addresses().is_empty());
}
use crate::compose::{self, ComposeKind, SendCheck};
use crate::recipients::Sources;
use crate::schedule::Filing;
use crate::ui::composer::{self, Composer, Fld, Part as CPart};
use mdshared_ui::textarea::Outcome as AreaOutcome;
use crate::ui::actions;
use crate::ui::composer_dialog::{Action as DialogAction, Dialog};
use crate::ui::composer_format::{Format, LinkAction};
use crate::ui::composer_writing as writing;
use mdshared_ui::{flyout::{self, Flyout, popover::{Dismiss, Outcome as PopOutcome, Popover}}, submenu::RootAlign};
use std::rc::Rc;
use std::time::Instant;

fn inline_thumbnail(bytes: &[u8]) -> Option<crate::ui_types::Raster> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    let bitmap = crate::picture::decode(bytes, limits).ok()?.thumbnail(256, 160).to_rgba8();
    Some(Arc::new(bitmap))
}

/// The status line while a sent message can be taken back (the Undo link follows it).
const SENT_LINE: &str = "Message sent.";

/// Settings > Composing > "Archive after replying" (Bulwark 1.22.2 `archiveAfterReply`, off by
/// default).
pub(crate) const ARCHIVE_AFTER_REPLY: &str = "archiveAfterReply";

fn archive_after_reply() -> bool { settings::bool_pref(ARCHIVE_AFTER_REPLY, false) }

fn restore_draft_metadata(composer: &mut Composer, message: &Value) {
    composer.priority = compose::draft_priority(message);
    composer.classification = crate::classification::Label::from_draft(message);
    composer.missing = compose::missing_mark(message);
    composer.missing_files = compose::missing_files(message);
}

/// What the assistant's reviewed message (`outgoing_json`) carried over from the draft it revises:
/// classification and the note about missing attachments.
fn restore_reviewed_metadata(composer: &mut Composer, outgoing: &Value) {
    composer.classification = outgoing["classification"].as_str().and_then(crate::classification::Label::from_name);
    composer.missing = outgoing["missingAttachments"].as_str().map(str::to_owned);
    composer.missing_files = serde_json::from_value(outgoing["missingFiles"].clone()).unwrap_or_default();
}

/// The composer's menus as the assistant set them: importance, receipts and tags. A receipt the
/// call turned off explicitly is off; one it left out keeps the composer's default.
fn assistant_menus(composer: &mut Composer, args: &Value) {
    let p = &args["_prepared"];
    composer.priority = p["priority"].as_i64().unwrap_or(0).clamp(-1, 1) as i8;
    match args["readReceipt"].as_bool() {
        Some(on) => composer.read_receipt = on,
        None => composer.read_receipt |= p["readReceipt"] == true,
    }
    match args["deliveryNotice"].as_bool() {
        Some(on) => composer.request_dsn = on,
        None => composer.request_dsn |= p["deliveryNotice"] == true,
    }
    for tag in p["keywords"].as_array().into_iter().flatten().filter_map(|t| t.as_str()) {
        if !composer.recovered_keywords.iter().any(|known| known == tag) { composer.recovered_keywords.push(tag.to_owned()); }
    }
}

#[test]
fn rereview_editable_copy_keeps_priority_classification_and_missing_parts() {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let files = vec![("budget.xlsx".to_string(), 1000_usize)];
    let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&files).unwrap());
    let message = serde_json::json!({
        "id": "existing-draft",
        "headers": [
            {"name":"Importance", "value":"high"},
            {"name":"SIO-Label", "value":"marking=\"Confidential\""},
            {"name":crate::jmap::MISSING_HEADER, "value":format!("v1:{encoded}")}
        ],
        "htmlBody": [{"partId":"h","type":"text/html"}],
        "bodyValues": {"h":{"value":"<form><input></form><p>A reply</p>"}}
    });
    let opening = compose::start_editable_copy(&message);
    let mut composer = Composer::new("Editable draft copy", "", &opening);
    restore_draft_metadata(&mut composer, &message);
    let outgoing = compose::outgoing(&composer.saved_form());
    assert_eq!(outgoing.priority, 1);
    assert_eq!(outgoing.classification, Some(crate::classification::Label::Confidential));
    assert_eq!(outgoing.missing_files, files);
    assert!(outgoing.missing_attachments.unwrap().contains("budget.xlsx"));
    assert!(outgoing.replaces_draft.is_none());
}

#[test]
fn an_assistant_revision_with_a_new_body_keeps_the_drafts_metadata_and_explicit_receipts() {
    use crate::classification::Label;
    let files = vec![("budget.xlsx".to_string(), 1000_usize)];
    compose::start(compose::ComposeKind::New, None, "ann@example.test", &[]);
    let mut composer = Composer::new("New message", "", &compose::Opening::default());
    // the user's defaults: both receipts on
    composer.read_receipt = true;
    composer.request_dsn = true;
    // the reviewed message of open_compose(draftId, body) (`writing::outgoing_json`)
    let args = serde_json::json!({"draftId": "D1", "body": "New text", "readReceipt": false, "deliveryNotice": false,
        "_prepared": {"replacesDraft": "D1", "priority": 1, "readReceipt": false, "deliveryNotice": false, "keywords": ["$label:work"],
            "outgoing": {"classification": Label::Confidential.name(), "missingAttachments": "budget.xlsx", "missingFiles": files}}});
    restore_reviewed_metadata(&mut composer, &args["_prepared"]["outgoing"]);
    assistant_menus(&mut composer, &args);
    assert_eq!(composer.classification, Some(Label::Confidential));
    assert_eq!(composer.missing.as_deref(), Some("budget.xlsx"));
    assert_eq!(composer.missing_files, files);
    assert!(!composer.read_receipt && !composer.request_dsn, "an explicit false turns them off");
    assert_eq!(composer.priority, 1);
    assert_eq!(composer.recovered_keywords, ["$label:work"]);
    let outgoing = compose::outgoing(&composer.saved_form());
    assert_eq!(outgoing.classification, Some(Label::Confidential));
    assert_eq!(outgoing.missing_files, files);
    assert!(!outgoing.read_receipt && !outgoing.request_dsn);
    // left out of the call: the composer's default stays
    composer.read_receipt = true;
    composer.request_dsn = true;
    assistant_menus(&mut composer, &serde_json::json!({"_prepared": {"readReceipt": false, "deliveryNotice": false}}));
    assert!(composer.read_receipt && composer.request_dsn);
}

/// What an inline reply says when the list, a folder or the search is used under it and the
/// reply cannot be parked this moment (it is sending or saving).
pub(super) const INLINE_FIRST: &str = "Wait for the reply to finish sending or saving.";

/// Whether the guard is up: an inline reply in the Mail view, and no overlay of the composer
/// (the Files picker is centred over the whole content area, the list's part of it included).
pub(super) fn inline_guard_on(mail: bool, inline: bool, picker: bool) -> bool { mail && inline && !picker }

/// The focus stops an inline reply takes out of the order: the list and its head, the folder
/// tree and the title row's search.
pub(super) fn inline_skips(id: Fid) -> bool { matches!(id, Fid::List | Fid::ListHead(_) | Fid::Tree | Fid::Search) }

/// Whether a press at `at` is on the list (not its grip), the sidebar or the search field.
pub(super) fn inline_blocks_press(at: (f32, f32), list: Rect, grip: Rect, side: Rect, search: Option<Rect>) -> bool {
    (list.contains(at.0, at.1) && !grip.contains(at.0, at.1)) || side.contains(at.0, at.1) || search.is_some_and(|r| r.contains(at.0, at.1))
}

/// Whether a key is for the list, the folders or the search: it is typed with the keyboard
/// there, or it is "/" outside the reply's text fields (it would take the keyboard to the search).
pub(super) fn inline_blocks_key(focus: Option<Fid>, name: &KeyName) -> bool {
    focus.is_some_and(inline_skips)
        || (matches!(name, KeyName::Char('/'))
            && !matches!(focus, Some(Fid::Comp(CPart::Field(_) | CPart::Body | CPart::Find | CPart::OverName | CPart::OverAddr))))
}

/// The identities were read again: a From the user chose is found by its address (`from_addr`)
/// wherever the list now puts it; when no identity has that address any more the choice is let
/// go (the caller applies the reply's own pick) and the From row says so. A choice made before
/// any address was known keeps its place.
/// Ctrl+Shift+C shows and focuses Cc, Ctrl+Shift+B Bcc (Bulwark `lib/keyboard-shortcuts/mail.ts`;
/// Cmd+Shift on a Mac): the part to act on. Alt does not count.
pub(super) fn show_cc_bcc_key(k: &KeyPress) -> Option<CPart> {
    if !k.mods.ctrl || !k.mods.shift || k.mods.alt { return None; }
    match k.name {
        Some(KeyName::Char('c' | 'C')) => Some(CPart::CcBcc),
        Some(KeyName::Char('b' | 'B')) => Some(CPart::BccLink),
        _ => None,
    }
}

pub(super) fn keep_chosen_from(k: &mut Composer, fallback: usize) {
    if !k.from_chosen || (k.from_addr.is_empty() && k.from_id.is_empty()) { return; }
    match compose::identity_by(&k.from_id, &k.from_addr) {
        Some(i) => { k.from_index = i; k.from_id = compose::identity_id_at(i); k.from_note = None; }
        None => {
            k.from_note = Some(format!("{} is no longer one of your sending addresses", k.from_addr));
            k.from_chosen = false;
            k.from_addr.clear();
            k.from_id.clear();
            k.from_index = fallback;
        }
    }
}

/// A message just sent and held by the server: Undo takes it back until `until`.
pub struct Sent {
    pub submission: String,
    retry_key: u64,
    pub until: Instant,
    /// What the composer held, to open it again after an undo.
    pub title: String,
    pub of: String,
    pub source_row_id: Option<String>,
    pub fields: [String; 4],
    body: composer::UndoSendBody,
    omitted_image_recovery: Option<crate::recovery::Entry>,
    pub from_index: usize,
    pub priority: i8,
    pub classification: Option<crate::classification::Label>,
    pub from_override: Option<(String, String)>,
    missing: Option<String>,
    missing_files: Vec<(String, usize)>,
    read_receipt: bool,
    request_dsn: bool,
    recovered_html: bool,
    recovered_keywords: Vec<String>,
    file_in: Option<(String, String)>,
    disable_warnings: Vec<&'static str>,
    /// `compose`'s state (threading, attachments, identities) as it was sent.
    pub state: compose::Snapshot,
    /// Its writing habits, counted when the send can no longer be undone.
    pub style: Option<crate::smart_compose::Obs>,
    pub style_login: String,
    pub names: crate::rte::spell::Names,
    /// File in folder / Archive after replying, run when the send can no longer be undone.
    pub after: Option<AfterSend>,
    /// Foreign original (shared account or other login) to mark `$answered` / `$forwarded`.
    pub foreign_answered: Option<ForeignAnswered>,
    earlier: Option<EarlierRead>,
}

/// Foreign original (shared account, or another login's unified row) to mark `$answered` or
/// `$forwarded` in its own account once the send really went out. Never writes to the sending
/// account, never blocks or fails the send, and skips without write permission there.
#[derive(Clone)]
pub struct ForeignAnswered {
    client: Arc<jmap::Client>,
    row_id: String,
    real_id: String,
    forwarding: bool,
    shared: bool,
    mailboxes: Option<Vec<String>>,
}

impl ForeignAnswered {
    fn plan(active: &jmap::Client, target: Arc<jmap::Client>, row_id: &str, forwarding: bool, mailboxes: Option<Vec<String>>) -> Option<Self> {
        if !crate::mail::foreign(row_id) { return None; }
        let real_id = crate::unified::real_id(row_id);
        if real_id.is_empty() { return None; }
        // Never write a foreign message id into the sending account itself.
        if target.login_key() == active.login_key() && target.account == active.account { return None; }
        let shared = crate::shared_mail::is_shared(row_id);
        Some(Self { client: target, row_id: row_id.into(), real_id: real_id.into(), forwarding, shared, mailboxes })
    }

    fn apply_now(&self) -> bool {
        if self.shared {
            if crate::shared_mail::account_writable(&self.client, &self.client.account).is_err() { return false; }
        } else if self.client.account_read_only(&self.client.account) == Some(true) {
            return false;
        }
        let mut read = jmap::mark_read_on_reply();
        if self.shared {
            let Some(boxes) = crate::unified::row_boxes(&self.row_id)
                .or_else(|| crate::unified::mailboxes_of(&self.client, &self.client.account).ok())
            else { return false };
            let mboxes = match &self.mailboxes {
                Some(list) if !list.is_empty() => list.clone(),
                _ => self.client.email_snapshot(std::slice::from_ref(&self.real_id), &["id", "mailboxIds"]).ok()
                    .and_then(|(_, list)| list.into_iter().next())
                    .and_then(|m| m["mailboxIds"].as_object().map(|o| o.iter().filter(|(_, v)| **v == true).map(|(k, _)| k.clone()).collect()))
                    .unwrap_or_default(),
            };
            if mboxes.is_empty() { return false; }
            let mut may_seen = true;
            for id in &mboxes {
                let Some(b) = boxes.iter().find(|b| b["id"].as_str() == Some(id.as_str())) else { return false };
                if b["myRights"]["maySetKeywords"] != true { return false; }
                if b["myRights"]["maySetSeen"] != true { may_seen = false; }
            }
            read &= may_seen;
        }
        let patch = jmap::answered_patch(self.forwarding, read);
        let _ = self.client.call(serde_json::json!([["Email/set", {
            "accountId": self.client.account,
            "update": { self.real_id.as_str(): patch }
        }, "a"]]));
        true
    }

    fn run(&self) {
        let me = self.clone();
        let guard = FilingGuard::enter();
        std::thread::spawn(move || {
            let _guard = guard;
            me.apply_now();
        });
    }
}

/// Counts a sent message's writing habits once
/// the send succeeded and can no longer be undone, never for a failed or undone one. What is to
/// happen to the answered message then (`AfterSend`, `ForeignAnswered`) runs now too.
pub(super) fn learn_style(s: &Sent) {
    enqueue_style_learning(s);
    read_earlier_on_reply(s);
    if let Some(fa) = &s.foreign_answered { fa.run(); }
    if let Some(after) = &s.after { after.run(); }
}

/// Shutdown counterpart of [`learn_style`]: counts writing habits and ensures pending
/// File-in-folder / Archive-after-reply work survives exit. Held undo-delayed submissions are
/// persisted via `schedule::remember_filing` so `reconcile_filing` applies them once the server
/// releases the message; submissions without a held id fall back to a tracked `AfterSend::run()`
/// awaited by [`drain_filing`].
pub(super) fn learn_style_on_exit(s: &Sent) {
    enqueue_style_learning(s);
    read_earlier_on_reply(s);
    if let Some(fa) = &s.foreign_answered { fa.run(); }
    let Some(after) = &s.after else { return };
    if let (Some(c), Some(sent)) = (&after.client, after.sent.as_deref()) {
        if !s.submission.is_empty() {
            let remaining_ms = s.until.saturating_duration_since(Instant::now())
                .as_millis()
                .min(i64::MAX as u128) as i64;
            let release_at = chrono::Utc::now().timestamp_millis().saturating_add(remaining_ms);
            if crate::schedule::remember_filing(c, &s.submission, sent, release_at, after.filing.clone()).is_ok() {
                return;
            }
        }
    }
    after.run();
}

#[derive(Clone)]
struct EarlierRead {
    session: Arc<jmap::Client>,
    owner: Arc<jmap::Client>,
    row: String,
}

fn should_read_earlier(forwarding: bool, at: Option<i64>) -> bool {
    !forwarding && at.is_none() && jmap::mark_read_on_reply()
}

// Run only on the committed-send path, after the Undo window. Account-qualified
// rows must use the original account and check each affected folder's rights.
fn read_earlier_on_reply(s: &Sent) {
    let Some(EarlierRead { session, owner, row }) = s.earlier.clone() else { return };
    if !jmap::mark_read_on_reply() || owner.account_read_only(&owner.account) == Some(true) { return; }
    let guard = FilingGuard::enter();
    let parent = row.clone();
    crate::writeq::other(crate::writeq::global(), &owner, move |client| {
        let boxes = if crate::shared_mail::is_shared(&parent) {
            crate::shared_mail::account_writable(client, &client.account)?;
            Some(match crate::unified::row_boxes(&parent) {
                Some(boxes) => boxes,
                None => crate::unified::mailboxes_of(client, &client.account)?,
            })
        } else { None };
        client.read_earlier(crate::unified::real_id(&parent), boxes.as_deref())
    }, move |result| {
        let _guard = guard;
        let Ok(messages) = result else { return };
        if messages.is_empty() { return; }
        post::hop(move |sh, cx| {
            if sh.apply_earlier_reads(&session, &row, &messages) {
                sh.folders_changed(cx);
                cx.request_redraw_all();
            }
        });
    });
}

impl Shell {
    /// Reflect this batch without submitting another write. Keep foreign ids
    /// qualified, even if the user has since left the unified view.
    fn apply_earlier_reads(&mut self, session: &Arc<jmap::Client>, parent: &str, messages: &[Value]) -> bool {
        if !self.is_live(session) { return false; }
        let mut changed = false;
        for message in messages {
            let Some(raw) = message["id"].as_str() else { continue };
            let id = if crate::unified::parse_row(parent).is_some() {
                crate::unified::same_source(parent, raw)
            } else {
                let qualified = crate::unified::row_id(session.login_key(), None, raw);
                if mail::has_email(&qualified) || self.reader.conv.as_ref().is_some_and(|c| c.index_of(&qualified).is_some()) {
                    qualified
                } else { raw.to_owned() }
            };
            if mail::seen_pending(&id) { continue; }
            let (_, revert) = self.mark_read_row(&id, Some(message));
            mail::settle(&revert, true);
            if let Some(conv) = self.reader.conv.as_mut() {
                if let Some(i) = conv.index_of(&id) { conv.mark_read(i); }
            }
            changed = true;
        }
        changed
    }
}

fn enqueue_style_learning(s: &Sent) {
    if s.style.is_some() || !s.names.is_empty() {
        let (login, style, names) = (s.style_login.clone(), s.style.clone(), s.names.clone());
        crate::smart_compose::enqueue_learning(move || crate::smart_compose::learn(&login, style.as_ref(), &names));
    }
}

static FILING_IN_FLIGHT: std::sync::LazyLock<(std::sync::Mutex<usize>, std::sync::Condvar)> =
    std::sync::LazyLock::new(|| (std::sync::Mutex::new(0), std::sync::Condvar::new()));

struct FilingGuard;

impl FilingGuard {
    fn enter() -> Self {
        let (lock, _) = &*FILING_IN_FLIGHT;
        if let Ok(mut n) = lock.lock() { *n += 1; }
        Self
    }
}

impl Drop for FilingGuard {
    fn drop(&mut self) {
        let (lock, cv) = &*FILING_IN_FLIGHT;
        if let Ok(mut n) = lock.lock() {
            *n = n.saturating_sub(1);
            if *n == 0 { cv.notify_all(); }
        }
    }
}

/// Waits up to `limit` for any in-flight `AfterSend` filing/archiving workers before process exit.
pub(super) fn drain_filing(limit: Duration) {
    let (lock, cv) = &*FILING_IN_FLIGHT;
    let deadline = Instant::now() + limit;
    let Ok(mut n) = lock.lock() else { return };
    while *n > 0 {
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() { break; }
        let Ok((guard, res)) = cv.wait_timeout(n, rem) else { return };
        n = guard;
        if res.timed_out() { break; }
    }
}

fn learning_signatures(ids: &[(String, String)]) -> Vec<crate::smart_compose::IdentitySignature> {
    ids.iter().enumerate().filter_map(|(index, (address, _))| {
        let (text, html) = compose::identity_signature(index)?;
        Some(crate::smart_compose::IdentitySignature { id: compose::identity_id_at(index), address: address.clone(), text, html })
    }).collect()
}

/// A folder a reply and its original may be filed in (Bulwark fileWithOriginalTargets): one that
/// takes mail and is not Drafts, Sent, Trash, Spam or Scheduled.
pub(super) fn file_in_target(id: &str, boxes: &[serde_json::Value]) -> bool {
    !mail::is_virtual_folder(id) && boxes.iter().any(|m| m["id"] == id
        && !matches!(m["role"].as_str(), Some("drafts" | "sent" | "trash" | "junk" | "scheduled"))
        && m["myRights"]["mayAddItems"] != false)
}

/// What happens to the message a reply or forward answered once it has really gone (after the
/// Undo window): "File in folder" puts the sent copy in the folder too and moves the original
/// there; else "Archive after replying" archives the original if it is still in the Inbox
/// (Bulwark 1.22.2 mail-app: fileWithOriginal, archiveAfterReply; not both).
#[derive(Clone)]
pub struct AfterSend {
    filing: Filing,
    /// The account the reply was written in, filled in when the send is confirmed.
    pub client: Option<Arc<jmap::Client>>,
    /// The sent copy, when the send said which it is.
    pub sent: Option<String>,
}

impl AfterSend {
    /// The plan for a reply or forward of `original` (None: nothing to do).
    pub fn plan(original: Option<String>, file_in: Option<String>, archive_setting: bool) -> Option<AfterSend> {
        Filing::plan(original, file_in, archive_setting).map(|filing| AfterSend { filing, client: None, sent: None })
    }

    fn run(&self) {
        let Some(c) = self.client.clone() else { return };
        let me = self.clone();
        let guard = FilingGuard::enter();
        std::thread::spawn(move || {
            let _guard = guard;
            let result = me.filing.apply(&c, me.sent.as_deref());
            let filing = me.filing.file_in.is_some();
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                if let Err(e) = result {
                    sh.status = if filing { format!("Sent, but it couldn't be filed: {e}") } else { format!("Sent, but the original could not be archived: {e}") }.as_warning();
                }
                sh.reload_folders_from(true);
                sh.sync_list();
                cx.request_redraw_all();
            });
        });
    }
}

/// The demo's record of what would have gone out (the automation channel reads it).
#[derive(Default)]
pub struct DemoOut {
    pub sent: Vec<String>,
    accepted: Vec<Value>,
    sent_content: Vec<serde_json::Value>,
    pub drafts: u32,
    pub(super) hold_park_save: bool,
    pub(super) templates: Vec<serde_json::Value>,
    /// Replies the demo sent into a conversation (as the server's Sent copies), and the
    /// messages deleted from a conversation card.
    pub thread: Vec<serde_json::Value>,
    pub gone: std::collections::HashSet<String>,
    /// For each line of `sent`: whether it joined a conversation (an undo takes it out again).
    pub joined: Vec<bool>,
    fail_undo_restore: bool,
    fail_send_recovery: bool,
    pub(super) fail_forward: bool,
    unconfirmed_send: bool,
    send_warning: Option<String>,
}

struct PendingSend {
    gen: u64,
    seq: u64,
    outgoing: jmap::Outgoing,
    delay: u64,
    at: Option<i64>,
    snap: Sent,
    review: Option<String>,
    resending: bool,
    key: u64,
}

/// The composer's window state that outlives one composer.
#[derive(Default)]
pub struct CompState {
    answer_request: u64,
    filing_poll: bool,
    writing_pop: Option<Popover>,
    /// The suggestions' sources (contacts, groups, recent recipients) of this session.
    pub rcpt: Option<Rc<Sources>>,
    pub known_domains: Option<std::sync::Arc<std::collections::HashSet<String>>>,
    template_request: u64,
    /// Template images being uploaded (their cids), so a retry does not start a second upload.
    template_uploads: Vec<String>,
    /// The identities were asked for with this reply; kept until they arrive (a send before
    /// then asks again instead of letting the server pick the sender).
    pub ids_pending: Option<compose::ReplyFrom>,
    ids_reply: Option<compose::ReplyFrom>,
    /// Quitting waits for the draft save.
    pub quitting: bool,
    quit_discard_pending: bool,
    /// Where the status line's Undo link was drawn.
    pub undo_link: Option<Rect>,
    undo_retry: HashMap<u64, Sent>,
    send_check: Option<PendingSend>,
    repeat_send: Option<PendingSend>,
    recovery_send: Option<composer::ReviewedSend>,
    /// Counts sends: each send's own token (`Composer::sending`).
    pub send_seq: u64,
    /// Why the sending identities could not be read (the From row says it).
    pub ids_error: Option<String>,
    /// The account's masked addresses (description, address) for the From menu, read when a
    /// composer opens.
    masked: Vec<(String, String)>,
    masked_scope: Option<String>,
    /// A masked address is being made (New masked address waits for it).
    pub masked_making: bool,
    /// The composer (its generation) whose answered message's attachments are being carried in
    /// from another account (`Shell::carry_answered`): it neither sends nor parks meanwhile.
    pub carrying: Option<u64>,
    /// Pending answered-message context restore after Put back: `(draft_gen, message_id)`.
    /// Kept separate from `desk.open_when_listed` so async folder loads or subsequent pages
    /// restore the original message's selection/reader only for the same docked draft and never
    /// steal keyboard focus from the editor.
    pub(super) restore_answered: Option<(u64, String)>,
}

/// Why the composer waits (`Shell::carry_answered`).
pub(super) const CARRYING: &str = "Wait for the attachments to finish copying from the other account.";

impl Shell {
    /// Neither the demo nor a live session (signing in again, restoring): nothing may be sent or
    /// saved, and the composer says so.
    fn compose_offline(&mut self) -> bool {
        let off = !matches!(self.session, Session::Live { .. } | Session::Demo { .. });
        if off {
            if let Some(k) = self.composer.as_mut() { k.busy = None; k.note = "Not connected: sign in again to send or save.".into(); k.note_error = true; }
        }
        off
    }

    /// The login and server the composer's identities are ordered for.
    pub(super) fn compose_login(&self) -> (String, String) {
        match &self.session {
            Session::Live { client } => (client.username.clone(), client.base.clone()),
            _ => (self.accounts.get(self.active).map(|a| a.email.clone()).unwrap_or_default(), String::new()),
        }
    }

    /// Another composer is asked for while one is open: the open one is parked (`window/dock.rs`:
    /// saved, and a chip at the foot of the mail view brings it back), so the new one can open.
    /// True when the open one has to stay (it is sending or saving; the status says so).
    fn composer_busy(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        if self.draft_open_blocked(cx) { return true; }
        if self.composer.is_none() { return false; }
        !self.park(cx)
    }

    pub(super) fn draft_open_blocked(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        if !self.account_transition_active() { return false; }
        self.status = "Wait until the account change finishes before opening a draft.".as_warning();
        cx.request_redraw_all();
        true
    }

    pub(super) fn compose_new(&mut self, cx: &mut Cx<'_, Msg>, to: &str, cc: &str, bcc: &str, subject: &str, body: &str) {
        if self.composer_busy(cx) { return; }
        let (me, _) = self.compose_login();
        let mut o = compose::start(ComposeKind::New, None, &me, &self.me());
        o.to = to.into();
        o.cc = cc.into();
        o.bcc = bcc.into();
        o.subject = subject.into();
        if !body.is_empty() { crate::rte::set_doc(crate::rte::model::Doc::from_text(body)); }
        self.open_composer(cx, "New message", "", o, true);
    }

    pub(super) fn assistant_compose(&mut self, cx: &mut Cx<'_, Msg>, args: &serde_json::Value) -> Result<(), String> {
        if self.composer.is_some() { return Err("Close or park the current composer first.".into()); }
        let p = &args["_prepared"];
        if let Some(refusal) = self.assistant_draft_parked(p) { return Err(refusal); }
        let Session::Live { client, .. } = &self.session else { return Err("The sending account is no longer connected.".into()); };
        let login = p["login"].as_str().unwrap_or_default();
        if login != client.login_key() || p["account"] != client.account { return Err("Switch to the sending account first.".into()); }
        let kind = if args["replyTo"].is_object() {
            if args["replyAll"] == true { ComposeKind::ReplyAll } else { ComposeKind::Reply }
        } else if args["forward"].is_object() { ComposeKind::Forward }
        else { ComposeKind::New };
        let original = p.get("original").filter(|m| m.is_object());
        let (me, _) = self.compose_login();
        // a body-less draft revision reopens the draft as Drafts does: formatting, quote, inline
        // images and signature as they were; the draft is the one this composer replaces
        let draft = p.get("draftMessage").filter(|m| m.is_object());
        let raw_of = original.and_then(|m| m["id"].as_str()).unwrap_or_default();
        let source_row = p["rowId"].as_str()
            .or_else(|| original.and_then(|m| m["__rowId"].as_str()))
            .filter(|s| !s.is_empty())
            .or_else(|| (!raw_of.is_empty()).then_some(raw_of))
            .map(str::to_owned);
        let shared = source_row.as_deref().and_then(|r| self.shared_mailbox_email(r));
        let mut opening = match draft {
            Some(m) => {
                let opening = compose::start_draft(m).0;
                compose::assistant_take_over();
                opening
            }
            None => compose::start_for_login_in(kind, original, &me, &crate::identity_addresses(), login, shared.as_deref()),
        };
        // the revised draft's body is the user's: the identity's signature is not added again
        if draft.is_none() && p["replacesDraft"].is_string() { compose::preserve_signature(); }
        let mut origins: Vec<_> = serde_json::from_value(p["assistantOrigins"].clone()).unwrap_or_default();
        origins.extend(self.ai_current_origins());
        compose::assistant_origins(origins);
        let str_ = |k| p[k].as_str().unwrap_or_default().to_owned();
        opening.to = str_("to");
        opening.cc = str_("cc");
        opening.bcc = str_("bcc");
        opening.subject = str_("subject");
        let body = p["bodyText"].as_str().unwrap_or_default();
        if draft.is_none() && (!body.is_empty() || p["bodyHtml"].is_string()) {
            // a Markdown body, or a revised draft's formatted one, comes as the HTML reviewed
            let mut doc = match p["bodyHtml"].as_str() {
                Some(html) => crate::rte::model::Doc { blocks: crate::rte::html::import(html) },
                None => crate::rte::model::Doc::from_text(body),
            };
            if original.is_some() { doc.blocks.extend(crate::rte::doc().blocks); }
            doc.fix();
            crate::rte::set_doc(doc);
        }
        if let Some(identity) = p["identity"].as_str() { compose::choose_identity(identity); }
        let title = match kind {
            ComposeKind::New => "New message", ComposeKind::Reply => "Reply",
            ComposeKind::ReplyAll => "Reply all", ComposeKind::Forward => "Forward",
        };
        self.open_composer(cx, title, raw_of, opening, true);
        // an account change or a busy dock can keep the composer from opening
        if self.composer.is_none() { return Err("The composer could not be opened.".into()); }
        if let Some(k) = self.composer.as_mut() {
            k.source_row_id = source_row;
            match draft {
                Some(m) => restore_draft_metadata(k, m),
                // a revision with a new body keeps the draft's classification and missing-file note
                None if p["replacesDraft"].is_string() => restore_reviewed_metadata(k, &p["outgoing"]),
                None => {}
            }
            assistant_menus(k, args);
        }
        // a revised draft: this composer's saves and its send replace it; Discard leaves it
        if let Some(id) = p["replacesDraft"].as_str() {
            let list = |key: &str| serde_json::from_value::<Vec<String>>(p[key].clone()).unwrap_or_default();
            compose::assistant_revision(id, list("inReplyTo"), list("references"));
            self.protect_draft(id);
        }
        // one row each: a forward already carries the original's attachments
        let have = compose::attachments_now();
        let parts: Vec<jmap::Attachment> = p["parts"].as_array().into_iter().flatten().map(|part| jmap::Attachment {
            blob_id: part["blobId"].as_str().unwrap_or_default().to_owned(),
            name: part["name"].as_str().unwrap_or("attachment").to_owned(),
            mime: part["type"].as_str().unwrap_or("application/octet-stream").to_owned(),
            size: part["size"].as_u64().unwrap_or(0) as usize,
        }).filter(|a| !a.blob_id.is_empty() && !have.iter().any(|h| h.blob_id == a.blob_id && h.name == a.name)).collect();
        if !parts.is_empty() { compose::add_attachments(parts); }
        // what the assistant set is where this composer starts: closing it untouched saves nothing
        self.compose_baseline();
        Ok(())
    }

    /// A revision of a draft that is already in a parked composer: refused (a second composer on
    /// the same draft would save over the parked one's work).
    pub(super) fn assistant_draft_parked(&self, p: &Value) -> Option<String> {
        let draft = p["replacesDraft"].as_str()?;
        self.parked_with_draft(draft, p["account"].as_str())?;
        Some("That draft is already open in a parked composer. Ask the user to resume it from the bar at the foot of the mail view, or to close it first.".into())
    }

    pub(super) fn assistant_draft_card(&mut self, cx: &mut Cx<'_, Msg>, text: &str,
        reply: Option<(&str, &serde_json::Value)>, action: actions::Kind) -> Result<(), String> {
        if self.composer.is_some() || self.composer_busy(cx) { return Err("Close or park the current composer first.".into()); }
        let Some((row, message)) = reply else {
            self.compose_new(cx, "", "", "", "", text);
            return Ok(());
        };
        self.compose_answer_in(cx, action, row, message, false);
        if self.composer.is_none() { return Err("Could not open the reply.".into()); }
        self.put_assistant_text(text);
        cx.request_redraw_all();
        Ok(())
    }

    /// The assistant's text above the opened reply's quote. The body shows the document again:
    /// a formatting body holds its own copy, which the next sync would otherwise write back.
    fn put_assistant_text(&mut self, text: &str) {
        let mut doc = crate::rte::model::Doc::from_text(text);
        doc.blocks.extend(crate::rte::doc().blocks);
        crate::rte::set_doc(doc);
        if let Some(c) = self.composer.as_mut() { c.reload_body(); c.body_dirty = true; }
    }

    /// A new message with the open message attached as .eml. `source`: the message's own client
    /// (its login and account); the blob is carried into the active login's account when that
    /// differs (`reader::carry_blob`). None (the demo): attached as it is.
    pub(super) fn compose_forward_attachment(&mut self, cx: &mut Cx<'_, Msg>, subject: &str, mut attachment: jmap::Attachment, source: Option<Arc<jmap::Client>>) {
        if self.composer_busy(cx) { return; }
        let (me, _) = self.compose_login();
        let mut outgoing = compose::start(ComposeKind::New, None, &me, &self.me());
        outgoing.subject = subject.into();
        self.open_composer(cx, "Forward as attachment", "", outgoing, true);
        let Some((from, c)) = source.zip(match &self.session {
            Session::Live { client, .. } => Some(client.clone()),
            _ => None,
        }) else {
            compose::add_attachments(vec![attachment]);
            return;
        };
        if Arc::ptr_eq(&from, &c) {
            compose::add_attachments(vec![attachment]);
            return;
        }
        let gen = crate::autosave::gen();
        self.dock.upload_started(gen);
        std::thread::spawn(move || {
            let part = serde_json::json!({"blobId": attachment.blob_id, "name": attachment.name, "type": attachment.mime});
            let result = crate::reader::carry_blob(&from, &c, &c.account, &part);
            let (files, error) = match result {
                Ok(blob) => { attachment.blob_id = blob; (vec![attachment], None) }
                Err(error) => (Vec::new(), Some(error)),
            };
            post::hop(move |sh, cx| if sh.is_live(&c) { sh.attachments_landed(cx, gen, files, error); });
        });
    }

    /// Reply, reply all or forward of a unified row of another signed-in login: that login is
    /// switched to, the message is opened there and the answer starts from it (`commit_account_view`).
    /// False: the row is this login's (or a shared account's, or that login is not signed in
    /// here), so the answer is written as it is.
    pub(super) fn answer_in_owner_login(&mut self, cx: &mut Cx<'_, Msg>, kind: actions::Kind, id: &str) -> bool {
        if self.demo || self.account_transition_active() || !matches!(self.session, Session::Live { .. }) { return false; }
        let Some((user, None, real)) = crate::unified::parse_row(id) else { return false };
        if user.is_empty() || user == crate::unified::active_user() { return false; }
        let Some(i) = self.accounts.iter().position(|a| a.login.key == user) else { return false };
        // the open composer is parked first (or the switch waits: the status says why)
        if self.composer_busy(cx) { return true; }
        self.answer_then = Some((real.to_string(), kind));
        self.switch_account(cx, i, None);
        // refused or waiting on a question: no answer is kept for a later switch
        if !self.switching { self.answer_then = None; }
        true
    }

    /// Reply, reply all or forward of message `m` (list row or card `id`).
    pub(super) fn compose_answer(&mut self, cx: &mut Cx<'_, Msg>, kind: actions::Kind, id: &str, m: &serde_json::Value) {
        self.compose_answer_in(cx, kind, id, m, true);
    }

    /// A reply or forward from the list opens only when its original has arrived (a forward: all of
    /// it) and the user is still where they requested it. Opening any composer supersedes the request.
    pub(super) fn load_and_answer(&mut self, cx: &mut Cx<'_, Msg>, kind: actions::Kind, id: &str, cached: Option<Value>) {
        let forward = kind == actions::Kind::Forward;
        let complete = move |m: &Value| if forward { compose::require_complete_body(m) } else { Ok(()) };
        if self.answer_in_owner_login(cx, kind, id) { return; }
        self.comp.answer_request = self.comp.answer_request.wrapping_add(1);
        if let Some(message) = cached.filter(|m| complete(m).is_ok()) {
            return self.compose_answer_in(cx, kind, id, &message, false);
        }
        if self.composer_busy(cx) { return; }
        let loading = if forward { "Loading the original for forwarding…" } else { "Loading the message to answer…" };
        self.status = loading.as_info();
        cx.request_redraw_all();
        let request = self.comp.answer_request;
        let generation = crate::autosave::gen();
        let list = mail::list_generation();
        let focus = self.focus.focused();
        let selection = self.mlist.single().map(|row| row.id.clone());
        let reading = self.reader.guard.current().map(str::to_owned);
        let id = id.to_string();
        let row = id.clone();
        let landed = move |sh: &mut Shell, cx: &mut Cx<'_, Msg>, result: Result<Value, String>| {
            if sh.comp.answer_request != request { return; }
            if sh.status.text() == loading { sh.status.clear(); }
            if sh.composer.is_some() || crate::autosave::gen() != generation || sh.view != RailItem::Mail
                || mail::list_generation() != list || sh.focus.focused() != focus
                || sh.mlist.single().map(|row| &row.id) != selection.as_ref()
                || sh.reader.guard.current() != reading.as_deref() || sh.modal_open()
            {
                return cx.request_redraw_all();
            }
            match result.and_then(|message| complete(&message).map(|()| message)) {
                Ok(message) => sh.compose_answer_in(cx, kind, &row, &message, false),
                Err(error) if forward => sh.ask_open(super::folder_menu::Ask::RetryForward { row, error }),
                Err(error) => sh.status = format!("Could not load the message: {error}").as_error(),
            }
            cx.request_redraw_all();
        };
        if self.demo {
            let result = if std::mem::take(&mut self.demo_out.fail_forward) {
                Err("The demo could not fetch the message.".into())
            } else {
                let mut message = self.rx.demo_thread.iter().find(|m| m["id"] == id).cloned()
                    .or_else(|| demo::body(&id, self.demo_now)).or_else(|| crate::ui::demo_mock::thread_body(&id, self.demo_now))
                    .or_else(|| self.demo_out.thread.iter().find(|m| m["id"] == id).cloned());
                if let Some(m) = message.as_mut() {
                    if self.rx.reader_fixture { crate::tnef::demo_message(m); }
                    if let Some(body) = &self.rx.demo_body {
                        for field in ["htmlBody", "textBody", "bodyValues"] { m[field] = body[field].clone(); }
                    }
                }
                message.ok_or_else(|| "The demo has no such message.".into())
            };
            let delay = super::preload::demo_latency();
            if delay.is_zero() {
                landed(self, cx, result);
            } else {
                std::thread::spawn(move || {
                    std::thread::sleep(delay);
                    post::hop(move |sh, cx| landed(sh, cx, result));
                });
            }
        } else {
            let source = self.row_client(&id);
            let account = self.rec_account();
            let real = crate::unified::real_id(&id).to_owned();
            std::thread::spawn(move || {
                let result = source.ok_or("The message's account is not connected.".into())
                    // a reply takes the reader's copy (cached or on its way), which names a shared account
                    .and_then(|source| if forward { source.email_full(&real, false) }
                        else { crate::msgload::fetch_for_open(&source, &id, false).map(|(m, _)| m.as_ref().clone()) });
                post::hop(move |sh, cx| {
                    if sh.rec_account() == account && !sh.account_transition_active() { landed(sh, cx, result); }
                });
            });
        }
    }

    /// Prefer a resolved principal for a bare account name. Never query on the UI thread.
    pub(super) fn shared_mailbox_email(&self, id: &str) -> Option<String> {
        let (login, account, _) = crate::shared_mail::folder_ref(id)?;
        crate::shared_mail::owner_address(login, account)
            .or_else(|| {
                let session = self.row_client(id)?.session_snapshot();
                let name = session["accounts"][account]["name"].as_str()?.trim();
                name.contains('@').then(|| name.to_owned())
            })
    }

    /// `switch`: a message of another signed-in login (the unified view) is answered from that
    /// login, with its identities, so that login comes up first. False (the assistant's draft
    /// card, a reply quoting a selection): written here, as the active login's.
    pub(super) fn compose_answer_in(&mut self, cx: &mut Cx<'_, Msg>, kind: actions::Kind, id: &str, m: &serde_json::Value, switch: bool) {
        // a list copy of a unified row carries the qualified row id: the composer answers the
        // server id, while `source_row_id` keeps the qualified one for Put back and routing
        let server_copy;
        let m = match m["id"].as_str().filter(|i| crate::unified::parse_row(i).is_some()) {
            Some(row) => {
                let mut c = m.clone();
                c["id"] = crate::unified::real_id(row).into();
                server_copy = c;
                &server_copy
            }
            None => m,
        };
        if kind == actions::Kind::Forward {
            if let Err(error) = compose::require_complete_body(m) {
                self.ask_open(super::folder_menu::Ask::RetryForward { row: id.into(), error });
                return cx.request_redraw_all();
            }
        }
        if switch && self.answer_in_owner_login(cx, kind, id) { return; }
        if self.composer_busy(cx) { return; }
        let (me, _) = self.compose_login();
        let active = self.rec_account();
        let login = crate::other_addresses::login_for_message(id, &active);
        let shared = self.shared_mailbox_email(id);
        let o = compose::start_for_login_in(kind.compose(), Some(m), &me, &crate::identity_addresses(), login, shared.as_deref());
        let of = m["id"].as_str().unwrap_or("").to_string();
        self.rx.last = format!("compose {} to={} cc={} subject={}", kind.label(), o.to, o.cc, o.subject);
        // Bulwark replyUnderMessage: under the message in the reading pane (not with the pane
        // off, or the message opened over the list, which leave no room beside the list)
        let inline = compose::should_dock(settings::bool_pref("replyUnderMessage", true), false, true, m["keywords"]["$draft"].as_bool() == Some(true))
            && self.view == RailItem::Mail && self.has_folders() && !self.list_only() && !self.reading;
        let head = composer::InlineHead {
            name: crate::mail::sender(m),
            preview: m["preview"].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" "),
            when: crate::mail::parse_time(&m["receivedAt"]).map(|t| crate::cal_fmt::DateFmt::current().stamp(t.naive_local(), false, false)).unwrap_or_default(),
        };
        self.open_composer(cx, kind.label(), &of, o, true);
        if let Some(k) = self.composer.as_mut() {
            k.source_row_id = (!id.is_empty()).then(|| id.to_string());
            if inline { k.inline = Some(head); }
            // the people being answered are not flagged as outside on their chips
            if kind != actions::Kind::Forward { k.quiet = [Fld::To, Fld::Cc].iter().flat_map(|f| k.chips(*f)).map(|c| crate::recipients::split_mailbox(&c.full).1).collect(); }
        }
        if crate::mail::foreign(id) { self.carry_answered(cx, id); }
    }

    /// Reply, reply all or forward of another account's message (a unified row of another login
    /// or a shared account). The composer stays the active login's, as in Bulwark (it sends from
    /// the signed-in account's identities; Forward as attachment does the same), so the
    /// original's attachments and the quote's inline pictures, blobs of the message's own
    /// account, are carried into this one first (`reader::carry_blob`: downloaded and uploaded
    /// across logins, `Blob/copy` within one); until they are, the composer neither sends nor
    /// parks. The sending account does not mark the foreign id answered (`compose::not_answering`);
    /// instead `ForeignAnswered` marks `$answered`/`$forwarded` in the original's own account once
    /// the send goes out.
    fn carry_answered(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        compose::not_answering();
        let (atts, inline) = compose::take_carried();
        if atts.is_empty() && inline.is_empty() { return; }
        let Session::Live { client, .. } = &self.session else { compose::put_carried(atts, inline); return };
        let to = client.clone();
        let Some(gen) = self.composer.as_ref().map(|k| k.gen) else { return };
        let Some(from) = self.row_client(id) else {
            // that login is not connected here: its blobs can't be read
            let who = crate::mail::owner(id).unwrap_or_else(|| "That account".into());
            let why = format!("{who} is not connected, so the original's attachments can't be read.");
            if let Some(k) = self.composer.as_mut() { k.note = format!("Not attached: {why}"); k.note_error = true; k.missing = Some(why); }
            return cx.request_redraw_all();
        };
        self.dock.upload_started(gen);
        self.comp.carrying = Some(gen);
        if let Some(k) = self.composer.as_mut() { k.note = "Copying the attachments\u{2026}".into(); k.note_error = false; }
        std::thread::spawn(move || {
            let mut errors: Vec<String> = Vec::new();
            let mut carry = |mut a: jmap::Attachment| {
                let part = serde_json::json!({"blobId": a.blob_id, "name": a.name, "type": a.mime});
                match crate::reader::carry_blob(&from, &to, &to.account, &part) {
                    Ok(blob) => { a.blob_id = blob; Some(a) }
                    Err(e) => { errors.push(format!("{}: {e}", a.name)); None }
                }
            };
            let atts: Vec<jmap::Attachment> = atts.into_iter().filter_map(&mut carry).collect();
            let inline: Vec<(String, jmap::Attachment)> = inline.into_iter().filter_map(|(cid, a)| carry(a).map(|a| (cid, a))).collect();
            let error = (!errors.is_empty()).then(|| errors.join("; "));
            post::hop(move |sh, cx| if sh.is_live(&to) { sh.carried_landed(cx, gen, atts, inline, error); });
        });
        cx.request_redraw_all();
    }

    /// The answered message's parts are blobs of this account now (`carry_answered`): into the
    /// composer they were carried for, if it is still open (it could not park meanwhile).
    fn carried_landed(&mut self, cx: &mut Cx<'_, Msg>, gen: u64, atts: Vec<jmap::Attachment>, inline: Vec<(String, jmap::Attachment)>, error: Option<String>) {
        if self.comp.carrying == Some(gen) { self.comp.carrying = None; }
        // some did not come: Send asks before it goes without them (the note can be replaced; the
        // mark is the composer's own, open or parked)
        if let Some(e) = &error { self.mark_missing(gen, e); }
        if self.composer.as_ref().is_some_and(|k| k.gen == gen) && crate::autosave::gen() == gen { compose::put_carried(Vec::new(), inline); }
        self.attachments_landed(cx, gen, atts, error);
    }

    /// The composer of generation `gen` (open, or parked since) lacks its answered message's
    /// attachments (`why`): its Send asks first.
    pub(super) fn mark_missing(&mut self, gen: u64, why: &str) {
        if let Some(k) = self.composer.as_mut().filter(|k| k.gen == gen) { k.missing = Some(why.to_string()); return; }
        let g = crate::parked::resolve_gen(&self.dock.renames, gen);
        if let Some(s) = self.dock.slots.iter_mut().find(|s| s.comp.gen == g || s.comp.gen == gen) { s.comp.missing = Some(why.to_string()); s.out.missing_attachments = Some(why.to_string()); }
    }

    /// The open composer waits for an answered message's attachments (`carry_answered`).
    pub(super) fn carrying_now(&self) -> bool {
        self.composer.as_ref().is_some_and(|k| self.comp.carrying == Some(k.gen))
    }

    /// Where the open composer is drawn: the whole content area, or (an inline reply) the
    /// reading pane's place.
    pub(super) fn comp_area(&self, f: &Frame) -> Rect {
        if self.comp_full() { f.content } else { f.reader }
    }

    /// While an inline reply is open, a press or a key for the list, the folders or the search
    /// beside it parks the reply first (`window/dock.rs`: saved, a chip brings it back) and then
    /// goes where it was meant to: a message opened or a folder switched under a reply would
    /// leave it beside an unrelated list. With the full composer, the folders and the search do
    /// the same. True when the event was refused (the composer could not be parked now).
    pub(super) fn inline_guard(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if !self.composer_in_main() { return false; }
        let full = self.comp_full();
        let inline = self.composer_in_main() && !full;
        if !inline_guard_on(self.view == RailItem::Mail, self.composer_in_main(), self.files.picker.is_some()) { return false; }
        let f = self.frame(cx);
        let focus = self.focus.focused();
        // the full composer covers the list: only the folders and the search are beside it
        let list = if full { Rect::default() } else { f.list };
        let hit = match event {
            Event::Press { x, y, .. } => inline_blocks_press((*x, *y), list, f.list_grip, f.side, f.search),
            Event::Key(kp) if inline => kp.name.as_ref().is_some_and(|n| inline_blocks_key(focus, n)),
            _ => false,
        };
        if hit && self.park(cx) { return false; }
        if hit {
            // it could not be parked now (the status says why): the keyboard goes back to its text
            if focus.is_some_and(inline_skips) { self.focus.focus(Fid::Comp(CPart::Body)); }
            if self.status.is_empty() { self.status = INLINE_FIRST.as_warning(); }
            cx.request_redraw_all();
        }
        hit
    }

    /// A composer that takes the list's place too (everything docked in the main window except an
    /// inline reply). A popped-out draft lives in its own window and leaves the main window free.
    pub(super) fn comp_full(&self) -> bool {
        self.composer_in_main() && self.composer.as_ref().is_some_and(|k| self.list_only() || k.inline.is_none())
    }


    /// A saved draft opened from Drafts goes into the composer (Bulwark opens drafts there), with
    /// its recipients, subject, text, attachments, threading and sender; it is what the server
    /// has, so it counts as saved until edited.
    pub(super) fn compose_draft(&mut self, cx: &mut Cx<'_, Msg>, m: &serde_json::Value) {
        self.compose_draft_from(cx, m["__rowId"].as_str(), m);
    }

    pub(super) fn compose_draft_from(&mut self, cx: &mut Cx<'_, Msg>, row: Option<&str>, m: &serde_json::Value) {
        // already open in its own window: bring that window to the front (never open a second copy)
        if self.composer_popped_out()
            && m["id"].as_str().is_some_and(|id| compose::snapshot().draft_id() == Some(id) || compose::assistant_replaces().as_deref() == Some(id))
            && self.same_draft_account(compose::snapshot().draft_account(), m["__sharedAccount"].as_str())
        {
            self.raise_popout_window(cx);
            return;
        }
        // already parked: it comes back from its slot (one composer per draft)
        if let Some(id) = self.parked_rich_draft(m) { return self.resume(cx, id); }
        if let Err(e) = compose::require_complete_body(m) {
            self.status = e.as_warning();
            return cx.request_redraw_all();
        }
        if !compose::composer_draft(m) {
            self.ask_open(super::folder_menu::Ask::EditableDraftCopy(Box::new(m.clone())));
            return cx.request_redraw_all();
        }
        if let Some(id) = self.parked_draft_message(m) { return self.resume(cx, id); }
        let account = m["__draftAccount"].as_str();
        if self.composer.is_some() && (compose::snapshot().draft_id() == m["id"].as_str()
            || (m["id"].is_string() && compose::assistant_replaces().as_deref() == m["id"].as_str()))
            && self.same_draft_account(compose::draft_account().as_deref(), account) { return cx.request_redraw_all(); }
        if self.composer_busy(cx) { return; }
        if let Some(id) = m["id"].as_str() { self.protect_draft(id); }
        let scope = match (&self.session, m["id"].as_str()) {
            (Session::Live { client }, Some(id)) =>
                crate::mail_operations::unconfirmed_draft_scope(&client.in_account(account), id),
            _ => None,
        };
        let (o, _) = compose::start_draft(m);
        self.open_composer(cx, "Draft", "", o, true);
        self.resolve_draft_original(row, m);
        if let Some(k) = self.composer.as_mut() {
            if let Some(scope) = scope {
                k.recovery = scope;
                k.note = crate::mail_operations::SEND_UNCONFIRMED.into();
                k.note_error = true;
            }
            restore_draft_metadata(k, m);
            let f = k.saved_form();
            crate::autosave::start(compose::content_key(&f), compose::cheap_key(&f), true);
        }
    }

    pub(super) fn qualify_draft_original(draft_row: Option<&str>, owner: &jmap::Client, active_login: &str, active_account: &str, original: &str) -> String {
        if original.is_empty() { return String::new(); }
        if let Some(row) = draft_row.filter(|r| crate::unified::parse_row(r).is_some()) {
            return crate::unified::same_source(row, original);
        }
        if owner.login_key() != active_login {
            crate::unified::row_id(owner.login_key(), None, original)
        } else if owner.account != active_account {
            crate::unified::row_id(owner.login_key(), Some(&owner.account), original)
        } else {
            original.to_string()
        }
    }

    fn resolve_draft_original(&mut self, draft_row: Option<&str>, m: &Value) {
        if let (Session::Live { client }, Some(id), Some(gen)) =
            (&self.session, m["id"].as_str(), self.composer.as_ref().map(|k| k.gen)) {
            let row = draft_row.or_else(|| m["__rowId"].as_str());
            let owner = match row {
                Some(row) => self.row_client(row),
                None => Some(client.in_account(compose::draft_account().as_deref())),
            };
            if let Some(owner) = owner {
                let key = draft_origin_key(&owner, id);
                compose::assistant_origins(crate::assistant::draft_origins::cached(&key));
                // a reply reopened from Drafts: the message it answers, found by its In-Reply-To
                // in the draft's account, so sending it marks, archives or files that message
                if let Some(irt) = compose::unresolved_reply() {
                    let draft_account = compose::draft_account();
                    let active_login = client.login_key().to_string();
                    let active_account = client.account.clone();
                    let row_owned = row.map(str::to_owned);
                    std::thread::spawn(move || {
                        if let Ok(Some(original)) = owner.answered_original(&irt) {
                            let source_row = Self::qualify_draft_original(
                                row_owned.as_deref(), &owner, &active_login, &active_account, &original,
                            );
                            post::hop(move |sh, cx| {
                                if let Some(k) = sh.composer.as_mut().filter(|k| k.gen == gen) {
                                    if k.source_row_id.is_none() && !source_row.is_empty() {
                                        k.source_row_id = Some(source_row);
                                    }
                                    compose::restore_answering(&irt, draft_account.as_deref(), original);
                                    cx.request_redraw_all();
                                }
                            });
                        }
                    });
                }
            }
        }
    }

    /// "Edit as new" on a sent message (Bulwark 1.22.2, #1781): a new message filled in as it went
    /// out, read in full from its account first (the list has no body).
    pub(super) fn edit_as_new(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        if self.demo {
            let Some(m) = demo::body(id, self.demo_now) else { return };
            return self.compose_as_new(cx, &m, false);
        }
        let Some(c) = self.row_client(id) else {
            self.status = "That message's account is no longer connected.".as_warning();
            return cx.request_redraw_all();
        };
        let real = crate::unified::real_id(id).to_string();
        let gen = crate::autosave::gen();
        let active = match &self.session { Session::Live { client } => client.clone(), _ => return };
        self.status = "Opening the message\u{2026}".as_info();
        cx.request_redraw_all();
        std::thread::spawn(move || {
            let full = c.email_full(&real, false);
            post::hop(move |sh, cx| {
                if !sh.is_live(&active) || crate::autosave::gen() != gen { return; }
                match full {
                    Ok(m) => { sh.status.clear(); sh.compose_as_new(cx, &m, false); }
                    Err(e) => sh.status = format!("Could not open the message: {e}").as_error(),
                }
                cx.request_redraw_all();
            });
        });
    }

    pub(super) fn compose_as_new(&mut self, cx: &mut Cx<'_, Msg>, m: &serde_json::Value, from_draft: bool) {
        if let Err(e) = compose::require_complete_body(m) {
            self.status = e.as_warning();
            return cx.request_redraw_all();
        }
        if self.composer_busy(cx) { return; }
        if from_draft {
            if let (Session::Live { client }, Some(irt)) = (&self.session, m["inReplyTo"][0].as_str()) {
                let client = client.clone();
                let owner = match m["__rowId"].as_str() {
                    Some(row) => self.row_client(row),
                    None => Some(client.in_account(m["__draftAccount"].as_str())),
                };
                let Some(owner) = owner else {
                    self.status = "The draft's account is no longer connected.".as_warning();
                    return cx.request_redraw_all();
                };
                self.status = "Finding the original message for this reply…".as_info();
                let message = m.clone();
                let irt = irt.to_owned();
                let gen = crate::autosave::gen();
                let active_login = client.login_key().to_string();
                let active_account = client.account.clone();
                let row_owned = m["__rowId"].as_str().map(str::to_owned);
                std::thread::spawn(move || {
                    let result = owner.answered_original(&irt).map(|orig| {
                        let source_row = orig.as_deref().map(|o| {
                            Self::qualify_draft_original(row_owned.as_deref(), &owner, &active_login, &active_account, o)
                        }).filter(|s| !s.is_empty());
                        (orig, source_row)
                    });
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&client) || crate::autosave::gen() != gen || sh.composer.is_some() { return; }
                        match result {
                            Ok((original, source_row)) => {
                                sh.status.clear();
                                sh.open_message_copy(cx, &message, true, original, source_row);
                            }
                            Err(error) => sh.status = format!("Could not find the original reply target. Reopen the draft to retry. {error}").as_error(),
                        }
                        cx.request_redraw_all();
                    });
                });
                return cx.request_redraw_all();
            }
        }
        self.open_message_copy(cx, m, from_draft, None, None);
    }

    fn open_message_copy(&mut self, cx: &mut Cx<'_, Msg>, m: &Value, from_draft: bool, original: Option<String>, source_row: Option<String>) {
        let simplified = !compose::composer_draft(m);
        let o = if from_draft { compose::start_editable_copy(m) } else { compose::start_as_new(m) };
        if let (Some(original), Some(irt)) = (original, compose::unresolved_reply()) {
            compose::restore_answering(&irt, compose::draft_account().as_deref(), original);
        }
        self.open_composer(cx, if from_draft { "Editable draft copy" } else { "New message" }, "", o, true);
        if let Some(k) = self.composer.as_mut() {
            k.source_row_id = source_row;
            k.copy_notice = simplified;
            if from_draft { restore_draft_metadata(k, m); }
        }
    }

    pub(super) fn same_draft_account(&self, left: Option<&str>, right: Option<&str>) -> bool {
        let primary = match &self.session { Session::Live { client, .. } => Some(client.account.as_str()), _ => None };
        left.or(primary) == right.or(primary)
    }

    fn open_composer(&mut self, cx: &mut Cx<'_, Msg>, title: &str, of: &str, o: compose::Opening, reload_ids: bool) {
        if self.draft_open_blocked(cx) { return; }
        crate::autosave::reset();
        let reply = o.reply.clone();
        let mut c = Composer::new(title, of, &o);
        c.gen = crate::autosave::gen();
        // the own domains before the session's addresses are known: the login's
        if c.own_domains.is_empty() { c.own_domains = crate::trust::own_domains(&[self.compose_login().0]); }
        let first = if c.text(Fld::To).trim().is_empty() { CPart::Field(Fld::To) } else { CPart::Body };
        // from Settings (Compose, a mailto): the composer is in the Mail view
        self.leave_settings();
        self.set_view(cx, RailItem::Mail);
        self.comp_caret = None;
        self.comp.restore_answered = None;
        self.composer = Some(c);
        self.refresh_protected_drafts();
        self.style_scan();
        self.menu = None;
        self.rx.draft = None; self.rx.draft_press.cancel();
        if reload_ids {
            // read again for this composer (the list may be another account's)
            compose::clear_identities();
            self.load_identities(reply);
        }
        self.load_recipients();
        self.load_inline_previews();
        self.load_masked(None);
        self.compose_baseline();
        self.focus.focus(Fid::Comp(first));
        self.timers.arm(Timer::Autosave, cx.now());
        cx.request_redraw_all();
    }

    pub(super) fn load_inline_previews(&self) {
        let Session::Live { client, .. } = &self.session else { return };
        let Some(k) = self.composer.as_ref() else { return };
        let images = k.inline_previews();
        if images.is_empty() { return; }
        let gen = k.gen;
        let rich = k.rich_body_active();
        let c = client.clone();
        let reading = c.in_account(compose::draft_account().as_deref());
        std::thread::spawn(move || {
            for (cid, blob, mime) in images {
                let max = if rich { crate::jmap::DEFAULT_MAX_UPLOAD } else { 12 * 1024 * 1024 };
                let Ok(bytes) = reading.download_capped(&reading.account, &blob, &mime, max) else { continue };
                let bitmap = if rich { None } else { inline_thumbnail(&bytes) };
                let client = c.clone();
                post::hop(move |sh, cx| {
                    if !sh.is_live(&client) { return; }
                    if let Some(k) = sh.composer.as_mut().filter(|k| k.gen == gen) {
                        if let Some(bitmap) = bitmap { k.set_inline_preview(&cid, bitmap); }
                        else if rich { k.set_inline_preview_bytes(&cid, bytes); }
                        cx.request_redraw_all();
                    }
                });
            }
        });
    }

    /// What the composer holds now counts as unedited (autosave's baseline).
    fn compose_baseline(&mut self) {
        let Some(c) = self.composer.as_mut() else { return };
        c.body_dirty = true;
        c.sync_body();
        let f = c.saved_form();
        crate::autosave::start(compose::content_key(&f), compose::cheap_key(&f), false);
    }

    /// Reads the masked addresses for the From menu (live sessions only; a server without them
    /// leaves the list empty). `use_id`: a masked address just made, to send from once read.
    fn load_masked(&mut self, use_id: Option<String>) {
        self.comp.masked.clear();
        self.comp.masked_scope = None;
        // the demo has one made-up masked address (nothing is made or read on a server)
        if matches!(self.session, Session::Demo { .. }) {
            self.comp.masked = vec![("Masked: shop sign-ups".into(), "k7q2.p9@example.com".into())];
            return;
        }
        let Session::Live { client, .. } = &self.session else { return };
        let c = client.clone();
        // the composer it is for, and its From now: a new one goes in only if neither changed
        let gen = crate::autosave::gen();
        let from_then = self.composer.as_ref().map(|k| (k.gen, k.from_index, k.from_override.clone()));
        std::thread::spawn(move || {
            let r = crate::masked::list(&c);
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                sh.comp.masked_scope = Some(c.state_key());
                match r {
                    Ok(list) => {
                        let found = use_id.as_ref().and_then(|id| list.iter().find(|m| &m.id == id)).map(|m| m.email.clone());
                        sh.comp.masked = list.into_iter().filter(|m| m.enabled)
                            .map(|m| (m.description.clone().filter(|d| !d.trim().is_empty()).or(m.for_domain.clone()).unwrap_or_else(|| "Masked address".into()), m.email))
                            .collect();
                        let same = crate::autosave::gen() == gen
                            && sh.composer.as_ref().map(|k| (k.gen, k.from_index, k.from_override.clone())) == from_then;
                        if let (Some(e), Some(k), true) = (found, sh.composer.as_mut(), same) {
                            k.commit_template_recipients();
                            k.from_override = Some((String::new(), e));
                            k.from_chosen = true;
                            k.note.clear();
                        }
                    }
                    Err(e) => {
                        sh.comp.masked.clear();
                        if use_id.is_some() && crate::autosave::gen() == gen {
                            if let Some(k) = sh.composer.as_mut() { k.note = format!("Could not read the masked addresses: {}", e.desc); k.note_error = true; }
                        }
                    }
                }
                cx.request_redraw_all();
            });
        });
    }

    /// Ask before making a new From address on the server.
    fn new_masked(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.composer.is_some() && !self.comp.masked_making {
            self.ask_open(super::folder_menu::Ask::MaskedAddress(crate::autosave::gen()));
            cx.request_redraw_all();
        }
    }

    pub(super) fn create_masked(&mut self, cx: &mut Cx<'_, Msg>) {
        let Session::Live { client, .. } = &self.session else {
            if let Some(k) = self.composer.as_mut() { k.note = "Masked addresses need a server that offers them.".into(); k.note_error = true; }
            return cx.request_redraw_all();
        };
        // one at a time: a second press while one is being made does nothing
        if self.comp.masked_making { return; }
        self.comp.masked_making = true;
        let c = client.clone();
        let gen = crate::autosave::gen();
        if let Some(k) = self.composer.as_mut() { k.note = "Making a masked address\u{2026}".into(); k.note_error = false; }
        std::thread::spawn(move || {
            let r = crate::masked::create(&c, "", "");
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                sh.comp.masked_making = false;
                // made for a composer that is gone: the list is read again, nothing is chosen
                let ours = crate::autosave::gen() == gen && sh.composer.is_some();
                match r {
                    Ok(id) => sh.load_masked(ours.then_some(id)),
                    Err(_) if !ours => {}
                    Err(e) => if let Some(k) = sh.composer.as_mut() {
                        k.note = if e.unavailable() { "This server does not offer masked addresses.".into() } else { format!("Could not make a masked address: {}", e.desc) };
                        k.note_error = true;
                    },
                }
                cx.request_redraw_all();
            });
        });
        cx.request_redraw_all();
    }

    /// The suggestions' sources: the address book and the people written to (Bulwark reads them
    /// again for each composer); the demo has its own people.
    pub(super) fn load_recipients(&mut self) {
        match &self.session {
            Session::Live { client, .. } => {
                let c = client.clone();
                let mut own = crate::own_addresses();
                std::thread::spawn(move || {
                    let src = crate::chips::fetch_sources(&c);
                    for login in crate::oauth::descriptors().unwrap_or_default() {
                        own.extend(crate::other_addresses::for_login(&login.key));
                        own.push(login.user);
                        own.push(login.principal);
                    }
                    let domains = src.known_domains(&own);
                    post::hop(move |sh, _| {
                        if !sh.is_live(&c) { return; }
                        let src = Rc::new(src);
                        sh.cal_sources_arrived(&src);
                        sh.comp.known_domains = Some(domains);
                        sh.comp.rcpt = Some(src);
                    });
                });
            }
            Session::Demo { .. } => {
                let mut sources = demo::recipients();
                sources.cache_contact_spellings();
                self.comp.known_domains = Some(sources.known_domains(&crate::own_addresses()));
                self.comp.rcpt = Some(Rc::new(sources));
            }
            _ => {}
        }
    }

    /// The identities of the account (the From list), then the From the message calls for and
    /// its signature.
    pub(super) fn load_identities(&mut self, reply: compose::ReplyFrom) {
        let (login, base) = self.compose_login();
        self.comp.ids_reply = Some(reply.clone());
        match &self.session {
            Session::Live { client, .. } => {
                let c = client.clone();
                let gen = crate::autosave::gen();
                self.comp.ids_pending = Some(reply.clone());
                self.comp.ids_error = None;
                std::thread::spawn(move || {
                    let ids = c.identities();
                    post::hop(move |sh, cx| {
                        // for this session and this composer only
                        if !sh.is_live(&c) || sh.composer.as_ref().is_none_or(|k| k.gen != gen) || crate::autosave::gen() != gen { return; }
                        match ids {
                            Ok(ids) if ids.is_empty() => {
                                sh.comp.ids_pending = None;
                                if let Some(k) = sh.composer.as_mut() { k.note = "Set up a sending address for this account before sending.".into(); k.note_error = true; }
                            }
                            Ok(ids) => { sh.comp.ids_pending = None; sh.identities_loaded(cx, &login, &base, &ids, &reply) }
                            Err(e) => {
                                // not loading any more: the From row says why there is no sender
                                sh.comp.ids_pending = None;
                                sh.comp.ids_error = Some(e.to_string());
                                if let Some(k) = sh.composer.as_mut() { k.note = format!("Could not load your sending addresses: {e}"); k.note_error = true; }
                            }
                        }
                        cx.request_redraw_all();
                    });
                });
            }
            Session::Restoring | Session::SignIn(_) => {}
            Session::Demo { .. } => {
                // the demo: one identity per demo account, the open one first
                let ids: Vec<serde_json::Value> = demo::accounts().iter().map(|a| serde_json::json!({
                    "id": a.id, "name": a.name, "email": a.email, "textSignature": "", "htmlSignature": "",
                })).collect();
                // the demo's own addresses (the external-recipient check reads them)
                crate::set_own_addresses(ids.iter().filter_map(|i| i["email"].as_str().map(String::from)).collect());
                // no hop needed: the composer is open now
                let mut sh_ids = ids;
                if let Some(pos) = sh_ids.iter().position(|i| i["email"] == login.as_str()) { let me = sh_ids.remove(pos); sh_ids.insert(0, me); }
                let (idx, _) = compose::set_identities(&login, &base, &sh_ids, &reply);
                self.style_scan();
                // a From the user picked (or a parked or recovered draft had) stays, by its address
                if let Some(k) = self.composer.as_mut() { keep_chosen_from(k, idx); if !k.from_chosen { k.from_index = idx; } }
            }
        }
    }

    fn set_current_identities(&self, login: &str, base: &str, ids: &[Value], reply: &compose::ReplyFrom) -> (usize, Option<(String, String)>) {
        match &self.session {
            Session::Live { client, .. } => {
                let mut list = crate::identities::ordered_for_client(ids, client);
                // Bulwark's reply-only addresses: kept out of From for new mail
                if reply.is_new_mail() {
                    let prefs = settings::Settings::load();
                    let reply_only = crate::identities::reply_only_ids(prefs.prefs.get(crate::identities::KEY_REPLY_ONLY), &client.account_scope());
                    list = crate::identities::offered_for_new_mail(list, &reply_only);
                }
                compose::set_ordered_identities(&list, reply)
            }
            _ => compose::set_identities(login, base, ids, reply),
        }
    }

    pub(super) fn compose_identities_changed(&mut self, ids: &[Value]) {
        if self.composer.is_none() || self.comp.ids_pending.is_some() { return; }
        let Some(reply) = self.comp.ids_reply.clone() else { return };
        self.comp.ids_error = None;
        let (login, base) = self.compose_login();
        let before = compose::from_list();
        let (idx, over) = self.set_current_identities(&login, &base, ids, &reply);
        // An already rendered From menu holds indices into the old list.
        if before != compose::from_list() { self.menu = None; }
        let Some(k) = self.composer.as_mut() else { return };
        keep_chosen_from(k, idx);
        if !k.from_chosen {
            k.from_index = idx;
            if k.from_override.is_none() { k.from_override = over; }
        }
        k.refresh_signature();
    }

    fn identities_loaded(&mut self, _cx: &mut Cx<'_, Msg>, login: &str, base: &str, ids: &[serde_json::Value], reply: &compose::ReplyFrom) {
        if self.composer.is_none() { return; }
        // whether anything was typed, judged before the list arrives (the identity is part of the
        // content, so filling the list would itself look like an edit)
        let unedited = {
            let k = self.composer.as_mut().unwrap();
            k.sync_body();
            let f = k.saved_form();
            crate::autosave::unedited(compose::content_key(&f))
        };
        let (idx, over) = self.set_current_identities(login, base, ids, reply);
        self.style_scan();
        let Some(k) = self.composer.as_mut() else { return };
        // what the user picked meanwhile (or a parked or recovered draft had) stays, by its address
        keep_chosen_from(k, idx);
        if !k.from_chosen {
            k.from_index = idx;
            if let Some((name, email)) = &over { k.note = format!("Sending as {name} <{email}>"); k.note_error = false; }
            k.from_override = over;
        }
        k.refresh_signature();
        // nor does the identity the system just settled (its id is part of the content): a draft
        // reopened unchanged is not saved again. But a copy saved before the identities came (a
        // reply parked or autosaved early) carries the server's pick, not this From: then the
        // settled From stays a change, and the next autosave (or Close) writes it.
        if unedited {
            k.sync_body();
            let f = k.saved_form();
            match compose::settle_after_identities(k.saved_without_from) {
                compose::Settle::Rebase => crate::autosave::rebase(compose::content_key(&f)),
                compose::Settle::SaveAgain => {}
            }
        }
    }

    /// Closes the composer (nothing saved here: see `compose_close`).
    fn composer_gone(&mut self, cx: &mut Cx<'_, Msg>, discard_recovery: bool) {
        self.composer_gone_with_exit(cx, discard_recovery, true);
    }

    /// Closes the composer. When `may_auto_quit` is false, the caller takes responsibility for
    /// calling [`maybe_quit_after_popout_closed`] once post-send state (undo, filing, and any
    /// partial-delivery warning) has been handled.
    fn composer_gone_with_exit(&mut self, cx: &mut Cx<'_, Msg>, discard_recovery: bool, may_auto_quit: bool) -> bool {
        let was_popped_out = self.popout.is_some();
        self.comp.restore_answered = None;
        self.suspend_writing(cx);
        self.close_popout_host();
        if let Some(mut k) = self.composer.take() {
            k.cancel_body_ime(cx);
            if discard_recovery && !k.recovery.is_empty() {
                self.recovery_done(&k.recovery, compose::draft_account().as_deref());
            }
        }
        compose::clear_recovery_mode();
        self.refresh_protected_drafts();
        if !self.recovery_slots_pending() { self.timers.cancel(Timer::Autosave); }
        self.timers.cancel(Timer::SendWait);
        crate::autosave::reset();
        self.focus.focus(if self.list_shown() { Fid::List } else { Fid::Reader });
        let auto_quit = was_popped_out && self.main_closed_while_popout;
        if auto_quit && may_auto_quit {
            self.maybe_quit_after_popout_closed(cx);
            return true;
        }
        cx.request_redraw_all();
        auto_quit
    }

    fn maybe_quit_after_popout_closed(&mut self, cx: &mut Cx<'_, Msg>) {
        if !self.main_closed_while_popout { return; }
        self.main_closed_while_popout = false;
        if !self.comp.quitting {
            let setting = self.desk.close_override.unwrap_or_else(|| crate::desktop::Prefs::load().close_to_tray);
            if !crate::ui::desk::hides_on_close(setting, self.desk.available()) {
                return self.quit_asking(cx);
            }
        }
        cx.request_redraw_all();
    }

    // ---------------- events ----------------

    /// Every event while a composer is open, before the list and the reader. True when it was
    /// the composer's.
    pub(super) fn schedule_spelling(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.view != RailItem::Mail { return; }
        let Some(composer) = self.composer.as_mut() else { return };
        if !settings::bool_pref("spellCheck", true) {
            if composer.spelling.disable() { cx.request_redraw_all(); }
            return;
        }
        let context = composer.spelling_context(self.comp.rcpt.as_ref());
        if composer.spelling.want(context) {
            use crate::ui::composer_spell::{DEBOUNCE, TIMER};
            cx.timer_at(TIMER, cx.now() + DEBOUNCE);
            cx.request_redraw_all();
        }
    }

    pub(super) fn check_spelling(&mut self) {
        if !settings::bool_pref("spellCheck", true) { return; }
        let Some(c) = self.composer.as_mut() else { return };
        let old = c.spelling.checked.clone();
        let (gen, wanted) = (c.gen, c.spelling_snapshot(self.comp.rcpt.as_deref()));
        crate::ui::composer_spell::submit(move || {
            let checked = crate::ui::composer_spell::check(&old, wanted);
            post::hop(move |sh, cx| {
                if let Some(c) = sh.composer.as_mut().filter(|c| c.gen == gen) {
                    if c.spelling.accept(checked) { cx.request_redraw_all(); }
                }
            });
        });
    }

    pub(super) fn composer_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if self.composer.is_none() { return false; }
        let fr = self.frame(cx);
        let content = self.comp_area(&fr);
        self.composer_event_in(cx, content, cx.scale(), event)
    }

    pub(super) fn composer_event_in(&mut self, cx: &mut Cx<'_, Msg>, content: Rect, scale: f32, event: &Event) -> bool {
        if self.composer.is_none() { return false; }
        {
            let focused = match self.focus.focused() { Some(Fid::Comp(p)) => Some(p), _ => None };
            let k = self.composer.as_mut().unwrap();
            let on_bin = match *event {
                Event::Press { x, y, .. } | Event::Release { x, y, .. } => k.part_at(x, y) == Some(CPart::Discard),
                Event::Key(ref kp) => focused == Some(CPart::Discard) && matches!(kp.name, Some(KeyName::Enter | KeyName::Space)),
                _ => true,
            };
            if !on_bin && k.disarm() { cx.request_redraw_all(); }
        }
        let focused = match self.focus.focused() { Some(Fid::Comp(p)) => Some(p), _ => None };
        if let (Some(p), Some(k)) = (focused, self.composer.as_mut()) {
            k.remember_editable_focus(p);
        }
        let busy = self.composer.as_ref().is_some_and(|c| c.busy.is_some());
        if self.composer.as_ref().is_some_and(composer::modal_open) { return self.warn_event(cx, event); }
        let c = self.composer.as_mut().unwrap();
        let scroll = if matches!(event, Event::Press { x, y, .. } | Event::PointerMove { x, y } if c.over_suggestions(*x, *y)) {
            Default::default()
        } else { c.form_scrollbar_event(event) };
        if scroll.changed || scroll.scrolled { cx.request_redraw(content); }
        if scroll.over {
            self.pressed = None;
            self.hover = None;
            if let Some(part) = focused {
                let next = c.attachment_focus_after_scroll(part);
                if next != part { self.focus.focus(Fid::Comp(next)); }
            }
            cx.request_redraw(content);
            return true;
        }
        if let Event::Wheel { dy, .. } = *event {
            let c = self.composer.as_mut().unwrap();
            let (x, y) = self.pointer;
            if c.scroll_list(x, y, dy) {
                self.pressed = None;
                if c.over_suggestions(x, y) {
                    self.hover = c.part_at(x, y).map(Target::Comp);
                } else if let Some(p) = focused {
                    let next = c.attachment_focus_after_scroll(p);
                    if next != p { self.focus.focus(Fid::Comp(next)); }
                }
                cx.request_redraw(content);
                return true;
            }
        }
        if let Event::Press { x, y, .. } = *event {
            let c = self.composer.as_mut().unwrap();
            if !matches!(c.part_at(x, y), Some(CPart::Chip(..))) && c.chip_address.take().is_some() {
                cx.request_redraw(content);
            }
        }
        // the recipient fields' and the find bar's own keys, before the fields edit with them
        if let Event::Key(kp) = event {
            // Ctrl+Shift+C / Ctrl+Shift+B show and focus Cc / Bcc, from any field or the body, plain or rich
            // (Bulwark lib/keyboard-shortcuts/mail.ts "Show Cc", "Show Bcc"); a held key acts once
            if let Some(part) = show_cc_bcc_key(kp).filter(|_| focused.is_some()) {
                if !busy && !kp.repeat { self.focus.key_used(); self.composer_act(cx, part); }
                return true;
            }
            if !busy && self.composer_field_key(cx, focused, kp) { return true; }
        }
        // a pointer over the open suggestion list is the list's, not the field or body under it
        let over_sugg = match *event {
            Event::Press { x, y, .. } | Event::Release { x, y, .. } | Event::PointerMove { x, y } =>
                self.composer.as_ref().is_some_and(|k| k.over_suggestions(x, y)),
            _ => false,
        };
        // the fields and the body first: their own presses, keys, menus and timers
        if !busy && !over_sugg {
            let src = self.comp.rcpt.clone();
            let k = self.composer.as_mut().unwrap();
            for fld in k.shown_fields() {
                let Some(r) = k.field_event_rect(CPart::Field(fld), event) else { continue };
                let (field, input) = &mut k.fields[fld as usize];
                let out = field.on_event_pass(cx, input, r, focused == Some(CPart::Field(fld)), event);
                match out {
                    FieldOutcome::Focus => {
                        k.remember_editable_focus(CPart::Field(fld));
                        self.focus.focus(Fid::Comp(CPart::Field(fld)));
                        self.focus.pointer_used();
                        cx.request_redraw_all();
                        return true;
                    }
                    FieldOutcome::Edited => {
                        k.recip_edited(fld, src.as_deref());
                        k.note.clear();
                        k.discard_armed = None;
                        cx.request_redraw_all();
                        return true;
                    }
                    o if o.taken() => return true,
                    _ => {}
                }
            }
            let over_rects = [CPart::OverName, CPart::OverAddr].map(|part| k.field_event_rect(part, event).unwrap_or_default());
            if let Some(ov) = k.over.as_mut() {
                for (i, part) in [CPart::OverName, CPart::OverAddr].into_iter().enumerate() {
                    if k.sub_address_edit && part == CPart::OverName { continue; }
                    let r = over_rects[i];
                    let (ff, input) = &mut ov[i];
                    match ff.on_event_pass(cx, input, r, focused == Some(part), event) {
                        FieldOutcome::Focus => { self.focus.focus(Fid::Comp(part)); self.focus.pointer_used(); cx.request_redraw_all(); return true; }
                        FieldOutcome::Edited => { k.commit_template_recipients(); k.over_error = None; cx.request_redraw_all(); return true; }
                        o if o.taken() => return true,
                        _ => {}
                    }
                }
            }
            if k.find.is_some() {
                let r = k.field_event_rect(CPart::Find, event).unwrap_or_default();
                let (ff, input) = k.find.as_mut().unwrap();
                match ff.on_event_pass(cx, input, r, focused == Some(CPart::Find), event) {
                    FieldOutcome::Focus => { self.focus.focus(Fid::Comp(CPart::Find)); self.focus.pointer_used(); cx.request_redraw_all(); return true; }
                    FieldOutcome::Edited => { k.find_edited(); cx.request_redraw_all(); return true; }
                    o if o.taken() => return true,
                    _ => {}
                }
            }
            let area = k.body_area(&self.m, scale);
            // the "•••" pill may lie over the body's empty part: it has the pointer there
            let on_pill = match *event {
                Event::Press { x, y, .. } | Event::Release { x, y, .. } | Event::PointerMove { x, y } => k.quote_pill() && k.parts_rect(CPart::Quote).contains(x, y),
                _ => false,
            };
            let on_image_control = match *event {
                Event::Press { x, y, button: Button::Left, .. } => matches!(k.part_at(x, y), Some(CPart::BodyImage(..))),
                Event::Release { button: Button::Left, .. } => matches!(self.pressed, Some(Target::Comp(CPart::BodyImage(..)))),
                _ => false,
            };
            // Preserve the selected occurrence when identical labels belong to different images.
            let typed = match event {
                Event::Text(text) => Some(text.as_str()),
                Event::Key(key) if mdshared_ui::keys::types_text(key.mods) => key.text.as_deref(),
                _ => None,
            }.filter(|t| !t.is_empty() && !t.chars().any(char::is_control));
            let replacement = if !k.rich_body_active() && focused == Some(CPart::Body) && !k.body.menu_open() && !k.body_composing() {
                use unicode_segmentation::UnicodeSegmentation;
                let selection = k.body.selection();
                let body = k.body.text();
                let remove = match event {
                    Event::Key(key) if !key.mods.ctrl && !key.mods.alt => match key.name {
                        Some(KeyName::Backspace) if selection.is_empty() =>
                            body[..selection.start].grapheme_indices(true).next_back().map(|(start, _)| start..selection.end),
                        Some(KeyName::Delete) if selection.is_empty() =>
                            body[selection.end..].graphemes(true).next().map(|next| selection.start..selection.end + next.len()),
                        Some(KeyName::Backspace | KeyName::Delete) => Some(selection.clone()),
                        _ => None,
                    },
                    _ => None,
                };
                typed.map(|text| (k.body_replacement(selection), text))
                    .or_else(|| remove.map(|range| (k.body_replacement(range), "")))
            } else { None };
            let on_body = focused == Some(CPart::Body);
            let pointer = match *event {
                Event::Press { x, y, button: Button::Right, .. } if area.rect.contains(x, y) => Some((x, y)),
                _ => None,
            };
            let keyboard = on_body && matches!(event, Event::Key(key) if super::is_shift_f10(key));
            let opening = (keyboard || pointer.is_some()) && !k.any_menu_open();
            let body_edit = if opening && !on_pill && !k.body_composing() {
                k.configure_body_menu(pointer.and_then(|at| cx.gfx().map(|gfx| (gfx, area, at))));
                k.body_event(cx, area, on_body, event, true)
            } else if keyboard || pointer.is_some() || on_pill || on_image_control {
                AreaOutcome::Unused
            } else if on_body && k.marker_text_input(event) {
                AreaOutcome::Edited
            } else {
                k.body_event(cx, area, on_body, event, false)
            };
            match body_edit {
                AreaOutcome::Focus => {
                    k.remember_editable_focus(CPart::Body);
                    self.focus.focus(Fid::Comp(CPart::Body));
                    self.focus.pointer_used();
                    cx.request_redraw_all();
                    return true;
                }
                AreaOutcome::Edited => {
                    k.retain_draft();
                    k.body_dirty = true;
                    if let Some((edit, text)) = replacement { k.track_replacement(edit, text); } else { k.track_quote(); }
                    k.note.clear();
                    k.discard_armed = None;
                    if k.take_pasted_image() {
                        k.sync_body();
                        self.upload_template_images(cx);
                    }
                    self.ghost_refresh();
                    return true;
                }
                AreaOutcome::Find => {
                    k.open_find();
                    self.focus.focus(Fid::Comp(CPart::Find));
                    self.focus.key_used();
                    cx.request_redraw_all();
                    return true;
                }
                o if o.taken() => return true,
                _ => {}
            }
        }
        match *event {
            Event::PointerMove { x, y } if content.contains(x, y) => {
                let part = self.composer.as_ref().and_then(|k| k.part_at(x, y));
                let hover = part.map(Target::Comp);
                if hover != self.hover { self.hover = hover; cx.request_redraw(content); }
                cx.set_cursor(match part { Some(CPart::Field(_) | CPart::Body | CPart::Find) => Cursor::Text, _ => Cursor::Default });
                true
            }
            Event::Press { x, y, button: Button::Left, clicks } if content.contains(x, y) => {
                let part = self.composer.as_ref().and_then(|k| k.part_at(x, y));
                self.pressed = part.map(Target::Comp);
                // a chip's press is its field's; a suggestion or a find button keeps the keyboard
                // where it is (moving it would commit what is typed before the pick)
                let to = match part {
                    Some(CPart::Chip(f, _) | CPart::ChipX(f, _)) => Some(CPart::Field(f)),
                    Some(CPart::SuggPopup | CPart::Sugg(_) | CPart::FindPrev | CPart::FindNext | CPart::Status) => None,
                    p => p,
                };
                if let Some(p) = to { self.focus.focus(Fid::Comp(p)); self.focus.pointer_used(); }
                if let (Some(CPart::Chip(f, i)), 2) = (part, clicks) {
                    if let Some(k) = self.composer.as_mut() { k.edit_chip(f, i as usize); }
                    self.pressed = None;
                }
                cx.request_redraw(content);
                true
            }
            Event::Release { x, y, button: Button::Left } => {
                // The rail and title controls get their own release, even while the
                // composer is covering the mail pane.
                let was = match self.pressed {
                    Some(Target::Comp(part)) => { self.pressed = None; Some(part) }
                    Some(_) => return false,
                    None => None,
                };
                let part = self.composer.as_ref().and_then(|k| k.part_at(x, y));
                if let Some(p) = was.filter(|&p| part == Some(p)) { self.composer_act(cx, p); }
                cx.request_redraw(content);
                was.is_some() || content.contains(x, y)
            }
            // other buttons and the wheel over the composer go no further
            Event::Press { x, y, .. } if content.contains(x, y) => true,
            Event::Wheel { dy, .. } if content.contains(self.pointer.0, self.pointer.1) => {
                if let Some(k) = self.composer.as_mut() {
                    if k.head_max > 0.0 && k.head_view.contains(self.pointer.0, self.pointer.1) {
                        k.head_scroll = (k.head_scroll - dy).clamp(0.0, k.head_max);
                        cx.request_redraw(content);
                    }
                }
                true
            }
            Event::Key(ref k) => self.composer_key(cx, k),
            _ => false,
        }
    }

    /// Every event while the send warnings dialog is open, before anything else of the window's
    /// (the menus, the search, the list, the reader, the sidebar, the rail, the title row): it is
    /// modal (`Composer::warn_event`). False only for what is the window's own (a resize, the
    /// theme, closing the window).
    pub(super) fn warn_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        // a menu open when the dialog came (or a pending `g`) does not outlive it
        if self.menu.take().is_some() { cx.request_redraw_all(); }
        self.go_armed = None;
        let pointer = self.pointer;
        let Some(k) = self.composer.as_mut() else { return false };
        if k.body.menu_open() {
            k.body.close_menu();
            cx.request_redraw_all();
        }
        if let Some(link) = k.link_dialog.as_mut() {
            if matches!(event, Event::Focus(_) | Event::Resize { .. } | Event::Scale(_)) { return false; }
            match link.event(cx, event) {
                LinkAction::Stay => {}
                LinkAction::Close => { k.link_dialog = None; }
                LinkAction::Apply { url, text } => {
                    k.link_dialog = None;
                    k.apply_format_link(&url, &text);
                }
            }
            cx.request_redraw_all();
            return true;
        }
        if let Some(dialog) = k.dialog.as_mut() {
            if matches!(event, Event::Focus(false) | Event::Resize { .. } | Event::Scale(_)) { dialog.close_time_list(); }
            if matches!(event, Event::Focus(_) | Event::Resize { .. } | Event::Scale(_)) { return false; }
            let action = dialog.event(cx, event);
            self.composer_dialog_action(cx, action);
            cx.request_redraw_all();
            return true;
        }
        // a wheel turn before any pointer move over the dialog (it opened under a resting
        // pointer) goes by where the window last saw the pointer
        if matches!(event, Event::Wheel { .. }) { k.seed_warn_pointer(pointer); }
        let out = k.warn_event(event);
        if let Event::Key(_) = event {
            // the keyboard is the dialog's: wherever it was (the list, the rail), it comes into
            // the composer, so Back to editing leaves it there
            if !matches!(self.focus.focused(), Some(Fid::Comp(_))) { self.focus.focus(Fid::Comp(CPart::Send)); }
            self.focus.key_used();
        }
        if let Event::PointerMove { .. } = event {
            // what the pointer was over behind the dialog is not lit any more
            if self.hover.take().is_some() { cx.request_redraw_all(); }
            cx.set_cursor(Cursor::Default);
        }
        if matches!(event, Event::Press { .. }) { self.pressed = None; }
        match out {
            composer::WarnDo::Window => false,
            composer::WarnDo::Take(redraw) => {
                if redraw { cx.request_redraw_all(); }
                true
            }
            composer::WarnDo::Act(p) => {
                self.composer_act(cx, p);
                cx.request_redraw_all();
                true
            }
        }
    }

    /// Keys a recipient field or the find field answers before editing: the suggestions' arrows,
    /// Enter and Tab, Escape, Backspace over the chips; Enter and Escape in the find bar.
    fn composer_field_key(&mut self, cx: &mut Cx<'_, Msg>, focused: Option<CPart>, kp: &KeyPress) -> bool {
        let Some(name) = kp.name.clone() else { return false };
        if kp.mods.ctrl && !kp.mods.alt && !kp.mods.shift && matches!(name, KeyName::Char('z' | 'Z'))
            && matches!(focused, Some(CPart::Body | CPart::AttRemove(_)))
            && self.composer.as_mut().is_some_and(Composer::undo_tray_removal) {
            cx.request_redraw_all();
            return true;
        }
        if kp.mods.ctrl || kp.mods.alt { return false; }
        let src = self.comp.rcpt.clone();
        let Some(k) = self.composer.as_mut() else { return false };
        if k.ghost.is_some() && k.ghost_shown().is_none() { k.ghost = None; }
        let done = match (focused, name) {
            // the suggested completion: Tab (or Right, as it shows only at the end of
            // the line) takes it, Escape drops it; anything else goes on to the text
            (Some(CPart::Body), name) if k.ghost.is_some() => {
                use crate::smart_compose::{key_act, Key, KeyAct};
                let key = match name { KeyName::Tab => Key::Tab, KeyName::Right => Key::Right, KeyName::Escape => Key::Escape, _ => Key::Other };
                match key_act(k.visible_ghost(), key, kp.mods.shift) {
                    KeyAct::Take => k.ghost_take(),
                    KeyAct::Drop => { k.ghost = None; true }
                    KeyAct::Pass => false,
                }
            }
            (Some(CPart::Find), KeyName::Enter) => { k.find_step(!kp.mods.shift); true }
            (Some(CPart::OverName | CPart::OverAddr), KeyName::Enter) => {
                let ok = k.commit_override();
                self.focus.focus(Fid::Comp(if ok { CPart::From } else { CPart::OverAddr }));
                true
            }
            (Some(CPart::OverName | CPart::OverAddr), KeyName::Escape) if !kp.repeat => {
                k.cancel_override();
                self.focus.focus(Fid::Comp(CPart::From));
                true
            }
            (Some(CPart::Find), KeyName::Escape) if !kp.repeat => {
                k.close_find();
                self.focus.focus(Fid::Comp(CPart::Body));
                true
            }
            (Some(CPart::Field(f)), name) if f != Fld::Subject => {
                let open = k.sugg.as_ref().is_some_and(|s| s.fld == f);
                match name {
                    KeyName::Down if open => { k.step_sugg(true); true }
                    KeyName::Up if open => { k.step_sugg(false); true }
                    KeyName::Escape if open => { k.sugg = None; true }
                    KeyName::Enter | KeyName::Tab if open && k.highlight() >= 0 && !kp.mods.shift => {
                        if let Some(i) = k.visible_suggestion_pick() { k.take_sugg(i, src.as_deref()) }
                        else { name == KeyName::Enter }
                    }
                    // Enter makes a chip of what is typed (Bulwark)
                    KeyName::Enter if !k.input(f).trim().is_empty() => {
                        let t = k.input(f).to_string();
                        k.set_recipient_chips(f, crate::chips::commit(&k.recip[f as usize], &t));
                        k.fields[f as usize].0.field_mut().set_text("");
                        k.sugg = None;
                        true
                    }
                    KeyName::Backspace => k.backspace(f),
                    KeyName::Delete => match k.armed { Some((g, i)) if g == f => { k.remove_chip(f, i); true } _ => false },
                    _ => false,
                }
            }
            _ => false,
        };
        if done { self.focus.key_used(); cx.request_redraw_all(); }
        done
    }

    /// The rich body's shortcuts take priority over window chords such as Ctrl+K.
    pub(super) fn composer_format_key(&mut self, cx: &mut Cx<'_, Msg>, key: &KeyPress) -> bool {
        if self.view != RailItem::Mail || self.focus.focused() != Some(Fid::Comp(CPart::Body)) {
            return false;
        }
        let Some(c) = self.composer.as_ref().filter(|c| !c.body_composing() && c.busy.is_none()) else { return false; };
        let Some(editor) = c.format_editor() else { return false; };
        let Some(mut command) = Format::enabled_shortcut(key, editor, !c.visible_ghost()) else { return false; };
        if command == Format::CodeBlock && command.current_style(editor) { command = Format::Heading(0); }
        if !key.repeat { self.composer_act(cx, CPart::Format(command)); }
        true
    }

    /// The composer's keys: Ctrl+Enter sends, Ctrl+Shift+Enter schedules, Ctrl+S saves the
    /// draft (Bulwark's composer shortcuts), Escape closes, Enter or Space presses a button.
    fn composer_key(&mut self, cx: &mut Cx<'_, Msg>, k: &KeyPress) -> bool {
        let Some(name) = k.name.clone() else { return false };
        let focused = match self.focus.focused() { Some(Fid::Comp(p)) => Some(p), _ => None };
        if let (Some(p), Some(k)) = (focused, self.composer.as_mut()) {
            k.remember_editable_focus(p);
        }
        match name {
            KeyName::Enter if k.mods.ctrl && k.mods.shift && !k.mods.alt => { if !k.repeat { self.composer_act(cx, CPart::Schedule); } true }
            KeyName::Char('s' | 'S') if k.mods.ctrl && !k.mods.shift && !k.mods.alt => {
                // an untouched composer has nothing to save; the note says "Draft saved" once the server has it (`saved`)
                if !k.repeat && self.composer.as_ref().is_some_and(|c| c.busy.is_none() && !composer::modal_open(c)) {
                    self.compose_save(cx, false);
                }
                true
            }
            // a held key repeats: only the press itself sends (a repeat would confirm a warning)
            KeyName::Enter if k.mods.ctrl => { if !k.repeat { self.composer_act(cx, CPart::Send); } true }
            KeyName::Char('f') if k.mods.ctrl && !k.repeat && focused.is_some() => {
                if let Some(c) = self.composer.as_mut() { c.open_find(); }
                self.focus.focus(Fid::Comp(CPart::Find));
                cx.request_redraw_all();
                true
            }
            KeyName::Escape if focused.is_some() && !k.repeat && self.composer.as_ref().is_some_and(|c| !c.any_menu_open()) => { self.composer_act(cx, CPart::Close); true }
            KeyName::Enter | KeyName::Space if !k.repeat && matches!(focused, Some(p) if !matches!(p, CPart::Field(_) | CPart::Body | CPart::Find)) => {
                self.focus.key_used();
                self.composer_act(cx, focused.unwrap());
                true
            }
            _ => false,
        }
    }

    pub(super) fn composer_act(&mut self, cx: &mut Cx<'_, Msg>, part: CPart) {
        // while a send or a discard runs nothing else may; Close waits only for a save
        let busy = self.composer.as_ref().and_then(|c| c.busy);
        if busy.is_some() && !(part == CPart::Close && busy == Some("Saving\u{2026}")) { return; }
        // while the send warnings dialog is up only its own parts act (automation, a timer or a
        // menu reaching for Send, Close or the bin behind it do nothing)
        if self.composer.as_ref().is_some_and(composer::modal_open) && !matches!(part, CPart::WarnDont | CPart::WarnBack | CPart::WarnSend) { return; }
        let src = self.comp.rcpt.clone();
        // any other action: the bin's first press is forgotten
        if part != CPart::Discard { if let Some(k) = self.composer.as_mut() { k.disarm(); } }
        match part {
            CPart::Send => self.compose_send(cx, None),
            CPart::Close => self.compose_close(cx),
            CPart::Discard => {
                if let Some(k) = &self.composer {
                    if k.should_keep_draft(compose::snapshot().draft_id().is_some(), self.dock.uploading(k.gen) > 0) {
                        self.ask_open(super::folder_menu::Ask::Draft(crate::autosave::gen()));
                    } else { self.compose_discard(cx); }
                }
            }
            CPart::Attach => self.compose_attach(cx),
            CPart::Quote => if let Some(k) = self.composer.as_mut() { k.toggle_quote(); },
            CPart::PopOut => {
                if composer::popout_supported() { self.pop_out_composer(cx); }
            }
            CPart::Templates => self.composer_templates(cx),
            CPart::Ai => self.open_writing(cx, writing::Entry::Open, false),
            CPart::Format(command) => {
                let Some(c) = self.composer.as_mut() else { return };
                let Some(editor) = c.format_editor() else { return };
                if !command.enabled(editor) { return; }
                if command == Format::Style {
                    let Some(r) = c.rect(part) else { return };
                    let items: Vec<_> = Format::STYLES.into_iter().map(|style| {
                        let item = Item::new(Pick::ComposeFormat(style), style.label()).hint(style.hint());
                        let item = if style == Format::CodeBlock { item.sep() } else { item };
                        item.radio(style.current_style(editor))
                    }).collect();
                    let mut menu = Menu::new_marked(items, r.x, r.bottom(), false).around(r).min_width(236.0);
                    menu.set_high_contrast(cx.high_contrast());
                    self.menu = Some(menu.into());
                    c.seal_body_edit();
                    return cx.request_redraw_all();
                }
                c.cancel_body_ime(cx);
                if command == Format::Link {
                    c.open_format_link();
                } else if c.apply_format(command) {
                    self.ghost_refresh();
                }
                self.focus.focus(Fid::Comp(CPart::Body));
            }
            CPart::Proofread => if let Some(k) = self.composer.as_mut() { k.proofreading = !k.proofreading; },
            CPart::More | CPart::FormatMore => self.composer_more(cx, part),
            CPart::SpellingPrev | CPart::SpellingNext => {
                if let Some(k) = self.composer.as_mut() { k.spelling_step(part == CPart::SpellingNext); }
                self.focus.focus(Fid::Comp(CPart::Body));
            }
            CPart::BodyImage(index, action) => {
                use composer::ImageAction;
                let Some(k) = self.composer.as_mut() else { return; };
                k.cancel_body_ime(cx);
                match action {
                    ImageAction::Preview => { k.select_body_image(index); }
                    _ => { k.edit_body_image(index, action); }
                }
                if !matches!(action, ImageAction::Size(_)) {
                    self.focus.focus(Fid::Comp(CPart::Body));
                }
            }
            CPart::ImagePrev | CPart::ImageNext => if let Some(k) = self.composer.as_mut() {
                k.step_inline_image(part == CPart::ImageNext);
            },
            CPart::ImageRetry | CPart::ImageRemoveFailed => {
                if let Some(k) = self.composer.as_mut() {
                    k.resolve_failed_clipboard_images(part == CPart::ImageRemoveFailed);
                    k.sync_body();
                    k.note.clear();
                    self.focus.focus(Fid::Comp(CPart::Body));
                }
                if part == CPart::ImageRetry { self.upload_template_images(cx); }
            }
            CPart::Priority => if let Some(k) = self.composer.as_mut() { k.cycle_priority(); },
            CPart::Options => self.options_menu(cx),
            CPart::FileIn => self.file_in_menu(cx),
            CPart::FromFiles => self.open_file_picker(cx),
            CPart::CcBcc | CPart::BccLink => {
                let field = if part == CPart::BccLink { Fld::Bcc } else { Fld::Cc };
                if let Some(k) = self.composer.as_mut() { k.reveal_field(field); }
                self.focus.focus(Fid::Comp(CPart::Field(field)));
            }
            CPart::From => {
                let items = self.from_menu_items();
                if let Some(r) = self.composer.as_ref().and_then(|k| k.rect(CPart::From)) {
                    // the menu's left edge is 8 px in from the hover box (mockup: left 364, the box 356; top 128, the box ends at 119)
                    let r = Rect::new(r.x + 8.0, r.y, r.w, r.h + 9.0);
                    let mut m = Menu::new_marked(items, r.x, r.bottom(), false).around(r).max_width(composer::FROM_MENU_W).min_width(composer::FROM_MENU_W);
                    m.set_high_contrast(cx.high_contrast());
                    self.menu = Some(m.into());
                }
            }
            CPart::Override => {
                if let Some(k) = self.composer.as_mut() { k.open_override(); }
                self.focus.focus(Fid::Comp(CPart::OverAddr));
            }
            CPart::OverDone => {
                if self.composer.as_mut().is_some_and(|k| k.commit_override()) { self.focus.focus(Fid::Comp(CPart::From)); }
                else { self.focus.focus(Fid::Comp(CPart::OverAddr)); }
            }
            CPart::OverCancel => {
                if let Some(k) = self.composer.as_mut() { k.cancel_override(); }
                self.focus.focus(Fid::Comp(CPart::From));
            }
            CPart::WarnDont => if let Some(w) = self.composer.as_mut().and_then(|k| k.warn.as_mut()) { w.dont = !w.dont; w.focus = CPart::WarnDont; },
            CPart::WarnBack => {
                if let Some(k) = self.composer.as_mut() { k.cancel_send_warning(); }
            }
            CPart::WarnSend => {
                if let Some(send) = self.composer.as_mut().and_then(Composer::approve_send_warning) {
                    return self.submit_validated(cx, send, false);
                }
            }
            CPart::Schedule => {
                let max = match &self.session {
                    Session::Live { client, .. } => client.max_delayed_send(),
                    Session::Demo { .. } => 7 * 86400,
                    _ => 0,
                };
                if let Some(k) = self.composer.as_mut() {
                    if max == 0 {
                        k.note = "Scheduled send is not supported for this account.".into();
                        k.note_error = true;
                    } else {
                        k.dialog = Some(Dialog::schedule(chrono::Local::now(), max));
                    }
                }
            }
            CPart::AttRemove(i) => {
                if self.composer.as_ref().is_none_or(|k| k.rect(part).is_none()) { return; }
                if let Some(k) = self.composer.as_mut() {
                    k.remove_tray_file(i as usize);
                    k.retain_draft();
                    k.note.clear();
                }
            }
            CPart::Chip(f, i) => if let Some(k) = self.composer.as_mut() {
                k.armed = Some((f, i as usize));
                k.chip_address = k.armed;
            },
            CPart::FixDomain(f, i, domain) => {
                if let Some(k) = self.composer.as_mut() {
                    k.fix_domain(f, i as usize, domain);
                    self.focus.focus(Fid::Comp(CPart::Field(f)));
                    cx.request_redraw_all();
                }
            }
            CPart::ChipX(f, i) => if let Some(k) = self.composer.as_mut() { k.remove_chip(f, i as usize); },
            CPart::SuggPopup => {}
            CPart::Sugg(i) => if let Some(k) = self.composer.as_mut() {
                let f = k.sugg.as_ref().map(|s| s.fld);
                k.take_sugg(i as usize, src.as_deref());
                if let Some(f) = f { self.focus.focus(Fid::Comp(CPart::Field(f))); }
            },
            CPart::FindPrev | CPart::FindNext => if let Some(k) = self.composer.as_mut() { k.find_step(part == CPart::FindNext); },
            CPart::FindClose => {
                if let Some(k) = self.composer.as_mut() { k.close_find(); }
                self.focus.focus(Fid::Comp(CPart::Body));
            }
            CPart::Field(_) | CPart::Body | CPart::Find | CPart::OverName | CPart::OverAddr | CPart::WarnImagePrevious | CPart::WarnImageNext | CPart::Status => {}
        }
        cx.request_redraw_all();
    }

    fn composer_more(&mut self, cx: &mut Cx<'_, Msg>, part: CPart) {
        let Some(k) = self.composer.as_ref() else { return };
        let Some(anchor) = k.rect(part) else { return };
        let items = if part == CPart::FormatMore {
            let Some(editor) = k.format_editor() else { return };
            let marks = editor.current_marks();
            Format::BAR.into_iter().filter(|command| !Format::COMPACT.contains(command)).map(|command| {
                let item = Item::new(Pick::ComposeFormat(command), command.label()).hint(command.hint())
                    .icon(crate::ui::composer_format::glyph(command));
                let mut item = if command.active(editor, &marks) { item.checked(true) } else { item };
                item.enabled = command.enabled(editor);
                item.into()
            }).collect()
        } else {
            let action = |part, label: &str, glyph| Item::new(Pick::ComposeAction(part), label.to_owned()).icon(glyph);
            let mut rows: Vec<MarkedItem<Pick>> = vec![action(CPart::Schedule, "Send later", icons::CLOCK).into()];
            rows.push(Item::new(Pick::ComposeOption(false), "Request read receipt").checked(k.read_receipt).sep().into());
            if self.compose_offers_dsn() || k.request_dsn {
                rows.push(Item::new(Pick::ComposeOption(true), "Delivery notification").checked(k.request_dsn).into());
            }
            if k.offers_file_in() {
                rows.push(action(CPart::FileIn, &menu::escape_access(&k.file_in_label()), icons::MOVE_TO).into());
            }
            rows.push(action(CPart::Templates, "Templates", composer::TEMPLATE_ICON).sep().into());
            if k.writing_enabled && !self.composer_popped_out() && k.rect(CPart::Ai).is_none() {
                rows.push(action(CPart::Ai, "AI writing help", icons::SPARKLE).into());
            }
            if composer::popout_supported() && !self.composer_popped_out() && k.rect(CPart::PopOut).is_none() {
                rows.push(action(CPart::PopOut, "Pop out", icons::EXTERNAL).into());
            }
            rows.push(Item::new(Pick::ComposeAction(CPart::Proofread), "Proofread spelling").checked(k.proofreading).into());
            for (priority, label) in [(1, "High priority"), (-1, "Low priority")] {
                let checked = k.priority == priority;
                rows.push(Item::new(Pick::ComposePriority(if checked { 0 } else { priority }), label).checked(checked).into());
            }
            rows.push(action(CPart::FromFiles, "Attach from Files", icons::FOLDER).sep().into());
            rows.push(action(CPart::Discard, "Discard the draft", icons::DELETE).sep().danger());
            rows
        };
        let mut menu = Menu::new_marked(items, anchor.x, anchor.bottom(), false).around(anchor).min_width(216.0);
        if part == CPart::More { menu = menu.above(); }
        menu.set_high_contrast(cx.high_contrast());
        self.menu = Some(menu.into());
        cx.request_redraw_all();
    }

    pub(super) fn set_compose_priority(&mut self, cx: &mut Cx<'_, Msg>, priority: i8) {
        if let Some(k) = &mut self.composer {
            k.priority = priority;
            k.retain_draft();
            k.note.clear();
        }
        cx.request_redraw_all();
    }

    /// "File in folder": the folders of the account a reply or forward and its original are in
    /// (Bulwark fileWithOriginalTargets: none that holds drafts, sent mail, Trash or Spam), and
    /// "Don't file" once one is picked.
    fn file_in_menu(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(k) = self.composer.as_ref() else { return };
        let Some(anchor) = k.rect(CPart::FileIn).or_else(|| k.rect(CPart::More)) else { return };
        let chosen = k.file_in.as_ref().map(|(id, _)| id.clone());
        let pick = |folder: Option<String>| Pick::FileIn(folder);
        let boxes = mail::mailboxes();
        let mut rows: Vec<mdshared_ui::submenu::FolderRow<Pick>> = Vec::new();
        if chosen.is_some() { rows.push(mdshared_ui::submenu::FolderRow::new(pick(Some(String::new())), "Don't file", 0).with_icon(icons::CROSS)); }
        rows.extend(mail::folder_rows().iter().filter(|f| file_in_target(&f.id, &boxes)).map(|f| {
            mdshared_ui::submenu::FolderRow::new(pick(Some(f.id.clone())), f.name.clone(), f.depth.max(0) as usize).with_icon(icons::FOLDER)
        }));
        let current = chosen.map(|id| pick(Some(id)));
        self.open_folder_popup(cx, Item::new(pick(None), "File in folder"), super::reading::folder_picker(rows, current.as_ref()),
            anchor, super::winmenu::PickerOwner::Other);
    }

    /// The composer's Options menu (Bulwark composer-options-menu): Request read receipt, and
    /// Delivery notification where the server offers DSN.
    fn options_menu(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(k) = self.composer.as_ref() else { return };
        let Some(anchor) = k.rect(CPart::Options) else { return };
        let mut items = vec![Item::new(Pick::ComposeOption(false), "Request read receipt").hint("Ask the recipient to confirm they opened it").checked(k.read_receipt)];
        // one already ticked stays visible to untick
        if self.compose_offers_dsn() || k.request_dsn {
            items.push(Item::new(Pick::ComposeOption(true), "Delivery notification").hint("Get a report when the server delivers it").checked(k.request_dsn));
        }
        let mut menu = Menu::new_marked(items.into_iter().map(Into::into).collect::<Vec<_>>(), anchor.x, anchor.y, false).around(anchor).above().min_width(260.0);
        menu.set_high_contrast(cx.high_contrast());
        self.menu = Some(menu.into());
        cx.request_redraw_all();
    }

    fn compose_offers_dsn(&self) -> bool {
        match &self.session {
            Session::Live { client, .. } => client.offers_dsn(),
            Session::Demo { .. } => true,
            _ => false,
        }
    }

    /// The Options menu's choice.
    pub(super) fn compose_option(&mut self, cx: &mut Cx<'_, Msg>, dsn: bool) {
        let Some(k) = self.composer.as_mut() else { return };
        k.retain_draft();
        if dsn { k.request_dsn = !k.request_dsn; } else { k.read_receipt = !k.read_receipt; }
        k.note.clear();
        cx.request_redraw_all();
    }

    /// The File in menu's choice: `folder` ("" for Don't file).
    pub(super) fn file_in_chosen(&mut self, cx: &mut Cx<'_, Msg>, folder: &str) {
        let Some(k) = self.composer.as_mut() else { return };
        k.file_in = (!folder.is_empty()).then(|| {
            let name = mail::folder_rows().iter().find(|f| f.id == folder).map(|f| f.name.clone()).unwrap_or_default();
            (folder.to_string(), name)
        });
        cx.request_redraw_all();
    }

    fn composer_templates(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(k) = self.composer.as_mut() else { return };
        k.dialog = Some(Dialog::templates());
        let gen = k.gen;
        self.comp.template_request += 1;
        let request = self.comp.template_request;
        match &self.session {
            Session::Live { client, .. } => {
                let c = client.clone();
                std::thread::spawn(move || {
                    let result = if crate::templates::supported(&c) { crate::templates::list(&c) }
                        else { Err("This server cannot store templates.".into()) };
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) || sh.comp.template_request != request { return; }
                        if let Some(dialog) = sh.composer.as_mut().filter(|c| c.gen == gen).and_then(|c| c.dialog.as_mut()) {
                            dialog.templates_loaded(result);
                            cx.request_redraw_all();
                        }
                    });
                });
            }
            Session::Demo { .. } => {
                let mut rows = self.demo_out.templates.clone();
                rows.push(serde_json::json!({
                    "name": "Meeting follow-up", "subject": "Following up with {{name}}",
                    "body": "Hi {{name}},\n\nThanks for meeting on {{date}}.",
                }));
                if let Some(d) = k.dialog.as_mut() { d.templates_loaded(Ok(rows)); }
            }
            _ => if let Some(d) = k.dialog.as_mut() { d.templates_loaded(Err("Connect to use templates.".into())); },
        }
        cx.request_redraw_all();
    }

    fn composer_dialog_action(&mut self, cx: &mut Cx<'_, Msg>, action: DialogAction) {
        let Some(k) = self.composer.as_mut() else { return };
        match action {
            DialogAction::Stay => {}
            DialogAction::Cancel => k.dialog = None,
            DialogAction::SendAt(at) => {
                k.dialog = None;
                self.compose_send(cx, Some(at));
            }
            DialogAction::PickTemplate(template) => {
                let sender = k.sender_name();
                let (names, values) = crate::tplflow::fill_values(&template, &sender);
                if names.is_empty() {
                    self.composer_dialog_action(cx, DialogAction::Insert(template, values));
                } else {
                    k.dialog = Some(Dialog::fill(template, names, values));
                }
            }
            DialogAction::Insert(template, values) => {
                k.dialog = None;
                let before = k.template_state();
                let subject_empty = k.input(Fld::Subject).trim().is_empty();
                let content = k.insert_template_body(&template, &values);
                let fields = crate::tplflow::applied(&template, &content, subject_empty);
                k.track_quote();
                k.note.clear();
                if let Some(subject) = fields.subject { k.set_text(Fld::Subject, &subject); }
                for (field, addrs) in [(Fld::To, fields.to), (Fld::Cc, fields.cc), (Fld::Bcc, fields.bcc)] {
                    if let Some(addrs) = addrs {
                        k.merge_template_recipients(field, &addrs);
                        k.reveal_field(field);
                    }
                }
                if let Some(index) = fields.identity.as_deref().and_then(compose::choose_identity) {
                    self.apply_compose_from(cx, index, false);
                }
                if let Some(k) = self.composer.as_mut() { k.record_template(before); }
                self.focus.focus(Fid::Comp(CPart::Body));
                self.upload_template_images(cx);
            }
            DialogAction::Save(name) if name.is_empty() => k.dialog = Some(Dialog::save(k.input(Fld::Subject))),
            DialogAction::Save(name) => self.save_composer_template(cx, &name),
        }
    }

    /// Images from templates and the clipboard are uploaded into the draft's account so they go out as
    /// inline parts (Bulwark embedTemplateImages); the send waits for them. A result for a
    /// composer that is no longer the open one is dropped: the image stays pending and is
    /// uploaded again when that draft comes back (`resume`) or on the next send. One that fails
    /// is taken out of the draft, with a note.
    pub(super) fn upload_template_images(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(gen) = self.composer.as_ref().map(|k| k.gen) else { return };
        let pending: Vec<_> = crate::rte::pending_inline_images().into_iter()
            .filter(|(cid, ..)| !self.comp.template_uploads.contains(cid))
            .filter(|(cid, ..)| self.composer.as_ref().is_none_or(|k| k.upload_inline_image(cid))).collect();
        if pending.is_empty() { return; }
        match &self.session {
            Session::Live { client } => {
                let (c, account) = (client.clone(), compose::draft_account());
                for (cid, bytes, mime) in pending {
                    let clipboard = self.composer.as_ref().is_some_and(|k| k.pending_clipboard_image(Some(&cid)));
                    if clipboard { self.dock.upload_started(gen); }
                    self.comp.template_uploads.push(cid.clone());
                    let (c, guard) = (c.in_account(account.as_deref()), client.clone());
                    std::thread::spawn(move || {
                        let result = c.upload(bytes, &mime).map(|(blob, _)| blob);
                        post::hop(move |sh, cx| {
                            sh.comp.template_uploads.retain(|id| *id != cid);
                            if !sh.is_live(&guard) { return; }
                            if clipboard { return sh.clipboard_image_landed(cx, gen, &cid, result); }
                            if sh.composer.as_ref().map(|k| k.gen) != Some(gen) { return; }
                            match result {
                                Ok(blob) => crate::rte::set_image_blob(&cid, &blob),
                                Err(error) => {
                                    crate::rte::remove_inline_image(&cid);
                                    if let Some(k) = sh.composer.as_mut() {
                                        k.reload_body();
                                        k.note = format!("A template image could not be uploaded and was left out: {error}");
                                        k.note_error = true;
                                    }
                                }
                            }
                            if let Some(k) = sh.composer.as_mut() { k.body_dirty = true; }
                            cx.request_redraw_all();
                        });
                    });
                }
            }
            Session::Demo { .. } => for (cid, ..) in pending {
                let doc = self.composer.as_mut().and_then(|k| k.clipboard_image_result(&cid, &Ok("demo-blob".into())));
                if let Some(doc) = doc { compose::commit_rich_document(doc); }
                else { crate::rte::set_image_blob(&cid, "demo-blob"); }
            },
            _ => {}
        }
        cx.request_redraw_all();
    }

    fn save_composer_template(&mut self, cx: &mut Cx<'_, Msg>, name: &str) {
        let Some(k) = self.composer.as_mut() else { return };
        k.sync_body();
        let (fields, dropped) = crate::tplflow::draft_fields(!k.rich_format_active(), k.input(Fld::Subject), name);
        let preview = crate::templates::build(None, &fields, "1970-01-01T00:00:00.000Z", || "demo-template".into());
        let entry = match preview {
            Ok(entry) => entry,
            Err(error) => {
                if let Some(d) = k.dialog.as_mut() { d.failed(error); }
                return;
            }
        };
        let gen = k.gen;
        k.dialog = None;
        let success = if dropped { "Saved as template (inline images omitted)" } else { "Saved as template" };
        match &self.session {
            Session::Live { client, .. } => {
                let c = client.clone();
                let guard = c.clone();
                k.note = "Saving template…".into();
                k.note_error = false;
                crate::writeq::other(crate::writeq::global(), &c,
                    move |c| crate::tplflow::save_fields(c, &fields, dropped),
                    move |result| { post::hop(move |sh, cx| {
                        if !sh.is_live(&guard) { return; }
                        if let Some(k) = sh.composer.as_mut().filter(|k| k.gen == gen) {
                            k.note_error = result.is_err();
                            k.note = result.unwrap_or_else(|e| e);
                        } else {
                            sh.status = match result { Ok(m) => Status::success(m), Err(e) => Status::error(e) };
                        }
                        cx.request_redraw_all();
                    }); });
            }
            Session::Demo { .. } => {
                self.demo_out.templates.insert(0, entry);
                k.note = success.into();
                k.note_error = false;
            }
            _ => {}
        }
        cx.request_redraw_all();
    }

    pub(super) fn composer_body_menu_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        self.composer_body_menu_event_in(cx, cx.scale(), event)
    }

    pub(super) fn composer_body_menu_event_in(&mut self, cx: &mut Cx<'_, Msg>, scale: f32, event: &Event) -> bool {
        let Some(c) = self.composer.as_mut() else { return false };
        if !c.body.menu_open() { return false; }
        let area = c.body_area(&self.m, scale);
        let focused = self.focus.is_focused(Fid::Comp(CPart::Body));
        let outcome = c.body_event(cx, area, focused, event, false);
        // The toolkit can distinguish a right press in the existing popup from one that
        // reopened it on the body. Replace the new popup's rows once that press is accepted.
        if outcome == AreaOutcome::Focus {
            if let Event::Press { x, y, button: Button::Right, .. } = *event {
                c.configure_body_menu(cx.gfx().map(|gfx| (gfx, area, (x, y))));
                c.body.open_context_menu_at((x, y));
                cx.request_redraw_all();
            }
        }
        match outcome {
            AreaOutcome::AppMenu(id) => {
                c.body_menu_choice_key = match event {
                    Event::Key(key) => key.name.clone(),
                    _ => None,
                };
                match c.body_menu_command(id) {
                    Some(edit @ (composer::BodyMenuAction::Edit(_) | composer::BodyMenuAction::PastePlain)) => {
                        let edited = match edit {
                            composer::BodyMenuAction::Edit(action) => c.body_menu_action(action),
                            _ => c.paste_as_plain_text(),
                        };
                        if edited {
                            c.retain_draft();
                            c.body_dirty = true;
                            c.track_quote();
                            c.note.clear();
                            c.discard_armed = None;
                            if c.take_pasted_image() {
                                c.sync_body();
                                self.upload_template_images(cx);
                            }
                            self.ghost_refresh();
                        }
                    }
                    Some(composer::BodyMenuAction::Spelling(range, word, action)) => {
                        c.apply_spelling(range, &word, action);
                        self.ghost_refresh();
                    }
                    Some(composer::BodyMenuAction::Writing(entry)) => self.open_writing(cx, entry, false),
                    Some(composer::BodyMenuAction::Quote(action)) => {
                        if c.quote_action(action) {
                            c.discard_armed = None;
                            self.ghost_refresh();
                        }
                    }
                    None => {}
                }
                cx.request_redraw_all();
            }
            AreaOutcome::Edited => {
                c.retain_draft();
                c.body_dirty = true;
                c.track_quote();
                c.note.clear();
                c.discard_armed = None;
                self.ghost_refresh();
            }
            AreaOutcome::Focus => {
                self.focus.focus(Fid::Comp(CPart::Body));
                self.focus.pointer_used();
            }
            _ => {}
        }
        outcome.taken()
    }

    pub(super) fn open_writing(&mut self, cx: &mut Cx<'_, Msg>, entry: writing::Entry, fixture: bool) {
        let Some(c) = self.composer.as_mut().filter(|c| c.busy.is_none() && !composer::modal_open(c)) else { return };
        let fixture = (fixture || c.writing_enabled) && self.demo && demo::mockups() && crate::automation::enabled();
        let live = matches!(self.session, Session::Live { .. }) && !crate::automation::enabled();
        if !live && !fixture { return; }
        if !c.writing_enabled && !fixture { return; }
        c.writing_enabled = true;
        c.body.close_menu();
        c.seal_body_edit();
        c.ghost = None;
        c.sugg = None;
        let settings = if live { crate::assistant::config::Settings::load() } else { Default::default() };
        if settings.hidden { return; }
        let mut popup = writing::Popup::new(c.writing_target(), settings, fixture);
        if let Some(job) = popup.open_job(entry) { popup.start(job); }
        let (w, h) = self.popout.as_ref().map(|p| p.size).unwrap_or_else(|| cx.size());
        let size = popup.content_size(Rect::new(0.0, 0.0, w, h));
        let trigger = if c.rect(CPart::Ai).is_some() || self.popout.is_some() { CPart::Ai } else { CPart::More };
        let anchor = self.popout.as_ref().and_then(|p| p.title_layout.ai).unwrap_or_else(|| c.parts_rect(trigger));
        self.comp.writing_pop = Some(Popover::new(Flyout::new(anchor, size).align(RootAlign::Right).gap(5.0).padding(13.0)));
        if self.focus.scope() != Some(Fid::WritingCard) {
            flyout::open_scope_returning(&mut self.focus, Fid::WritingCard, Fid::Comp(trigger), Some(Fid::Writing(popup.focus())));
        }
        c.writing = Some(popup);
        self.tick_writing(cx);
    }

    pub(super) fn composer_writing_choice(&mut self, cx: &mut Cx<'_, Msg>, choice: writing::Choice, index: usize) {
        if let Some(popup) = self.composer.as_mut().and_then(|c| c.writing.as_mut()) {
            popup.choose(choice, index);
            cx.request_redraw_all();
        }
    }

    pub(super) fn close_writing_scope(&mut self) {
        if let Some(pop) = self.comp.writing_pop.as_mut() { pop.close(); }
        flyout::close_scope(&mut self.focus, Fid::WritingCard);
    }

    fn dismiss_writing(&mut self) {
        self.close_writing_scope();
        if let Some(c) = self.composer.as_mut() { c.suspend_writing(); }
    }

    pub(super) fn suspend_writing(&mut self, cx: &mut Cx<'_, Msg>) {
        // Programmatic teardown has no dismissing press or Escape to finish swallowing.
        self.comp.writing_pop = None;
        self.dismiss_writing();
        cx.cancel_timer(writing::TIMER);
    }

    pub(super) fn writing_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        let Some(pop) = self.comp.writing_pop.as_mut() else { return false };
        let popup = self.composer.as_mut().and_then(|c| c.writing.as_mut());
        let inner_open = popup.as_ref().is_some_and(|popup| popup.inner_open() || self.menu.is_some());
        let outcome = pop.on_event(cx, event, inner_open);
        if writing::keep_open_on_focus_loss(pop, &outcome) { return false; }
        match outcome {
            PopOutcome::Closed { why, pass_on, .. } => {
                self.dismiss_writing();
                self.menu = None;
                self.tick_writing(cx);
                return !pass_on && !matches!(why, Dismiss::ChildFocus);
            }
            PopOutcome::Swallowed => return true,
            _ => {}
        }
        if self.menu.is_some() || self.view != RailItem::Mail { return false; }
        let Some(popup) = popup else { return false };
        if let Event::Key(k) = event {
            if k.name == Some(KeyName::F(6)) {
                self.dismiss_writing();
                return false;
            }
            self.focus.key_used();
            if k.name == Some(KeyName::Tab) && !popup.edit_menu_open() {
                if !k.repeat && self.focus.tab(k.mods.shift) {
                    if let Some(Fid::Writing(control)) = self.focus.focused() { popup.focus_control(control); }
                }
                cx.request_redraw_all();
                return true;
            }
        } else if matches!(event, Event::Press { .. }) { self.focus.pointer_used(); }
        if matches!(event, Event::PressLost { .. } | Event::PointerLeave) {
            popup.event(cx, event);
            cx.request_redraw_all();
            return false;
        }
        if !matches!(event, Event::Key(_) | Event::Text(_) | Event::Preedit(_) | Event::Press { .. }
            | Event::Release { .. } | Event::PointerMove { .. } | Event::Wheel { .. }) {
            return false;
        }
        match popup.event(cx, event) {
            writing::Action::Stay => {}
            writing::Action::Close => self.dismiss_writing(),
            writing::Action::Settings => {
                self.dismiss_writing();
                if self.park(cx) {
                    self.open_settings(cx);
                    if let Some(page) = self.settings_page.as_mut() { page.open_id(crate::settings::page::AI); }
                }
            }
            writing::Action::Start(job) => popup.start(job),
            writing::Action::Replace => {
                let c = self.composer.as_mut().unwrap();
                let mut popup = c.writing.take().unwrap();
                if popup.can_replace() && c.apply_writing(&popup.target, popup.result()) {
                    self.close_writing_scope();
                    self.focus.focus(Fid::Comp(CPart::Body));
                } else {
                    popup.replace_failed();
                    c.writing = Some(popup);
                }
            }
            writing::Action::Choose(choice, anchor) => {
                let items = popup.choice_rows(choice).into_iter().enumerate().map(|(i, label)| {
                    Item::new(Pick::WritingChoice(choice, i), menu::escape_access(&label))
                }).collect();
                self.menu = Some(Menu::new(items, anchor.x, anchor.bottom(), false).min_width(anchor.w).into());
            }
        }
        self.tick_writing(cx);
        true
    }

    pub(super) fn tick_writing(&mut self, cx: &mut Cx<'_, Msg>) {
        if let Some(popup) = self.composer.as_mut().and_then(|c| c.writing.as_mut()) {
            popup.tick();
            self.focus.focus(Fid::Writing(popup.focus()));
            if popup.running() { cx.timer_at(writing::TIMER, writing::tick_after(cx.now())); }
            else { cx.cancel_timer(writing::TIMER); }
        } else { cx.cancel_timer(writing::TIMER); }
        cx.request_redraw_all();
    }

    pub(super) fn draw_writing(&mut self, p: &mut Painter, pal: &mdshared_ui::theme::Palette, window: Rect) {
        if self.view != RailItem::Mail { return; }
        if let Some(c) = self.composer.as_mut() {
            let anchor = c.rect(CPart::Ai).or_else(|| c.rect(CPart::More)).unwrap_or_default();
            if let (Some(popup), Some(pop)) = (c.writing.as_mut(), self.comp.writing_pop.as_mut()) {
                let flyout = pop.flyout_mut();
                flyout.set_anchor(anchor);
                flyout.set_content_size(popup.content_size(window));
                let card = flyout.place_in(window.inset(4.0));
                popup.draw(p, pal, window, card);
            }
        }
    }

    pub(super) fn reset_masked_addresses(&mut self) {
        self.comp.masked.clear();
        self.comp.masked_scope = None;
        self.comp.masked_making = false;
    }

    fn masked_addresses(&self) -> &[(String, String)] {
        match &self.session {
            Session::Demo { .. } => &self.comp.masked,
            Session::Live { client } if self.comp.masked_scope.as_deref() == Some(client.state_key().as_str()) => &self.comp.masked,
            _ => &[],
        }
    }

    /// The From menu (mockup compose-identities): the identities with their addresses, the
    /// masked addresses, then a new masked address, another sender and the identities' settings.
    fn from_menu_items(&self) -> Vec<MarkedItem<Pick>> {
        let k = self.composer.as_ref();
        let cur = k.filter(|k| k.from_override.is_none()).map(|k| k.from_index);
        let over = k.and_then(|k| k.from_override.as_ref()).map(|o| o.1.to_lowercase());
        let mut items: Vec<MarkedItem<Pick>> = compose::from_list().iter().enumerate().map(|(i, l)| {
            let (name, email) = crate::recipients::split_mailbox(l);
            let label = if name.trim().is_empty() { email.clone() } else { name };
            Item::new(Pick::From(i), menu::escape_access(&label)).hint(email).icon(icons::USER).radio(cur == Some(i))
        }).collect();
        let masked = self.masked_addresses();
        if !masked.is_empty() || matches!(self.session, Session::Live { .. }) {
            items.push(Item::new(Pick::From(composer::FROM_NONE), "Masked addresses").sep().heading());
            for (i, (desc, email)) in masked.iter().enumerate() {
                let on = over.as_deref() == Some(email.to_lowercase().as_str());
                items.push(Item::new(Pick::From(composer::from_masked(i)), menu::escape_access(desc)).hint(email.clone()).icon(icons::SHIELD).radio(on));
            }
            // a session that cannot make one says why instead of offering it (never a silent gap)
            let gap = match &self.session {
                Session::Live { client } if crate::masked::context(client).is_none() => Some(crate::masked::why_missing(client.tokens().is_some_and(|t| crate::oauth::lacks_requested_scope(&t)), false)),
                _ => None,
            };
            match gap {
                Some((label, _, again)) => items.push(Item::new(Pick::From(composer::FROM_MASKED_GAP), format!("Masked addresses: {}", label.to_lowercase()))
                    .hint(if again { "Sign in again in Settings" } else { "Open Settings" }).icon(icons::SHIELD).into()),
                None => items.push(Item::new(Pick::From(composer::FROM_NEW_MASKED), "New masked address\u{2026}").icon(icons::PLUS).enabled(!self.comp.masked_making).into()),
            }
        }
        items.push(Item::new(Pick::From(composer::FROM_OVERRIDE), "Send from another address\u{2026}").icon(icons::EDIT).sep().into());
        if k.is_some_and(|k| k.from_override.is_none() && crate::reader::valid_email(&compose::from_address(k.from_index as i32))) {
            items.push(Item::new(Pick::From(composer::FROM_SUB_ADDRESS), "Use a sub-address…").icon(icons::TAG).into());
            if !compose::sub_tag().is_empty() {
                items.push(Item::new(Pick::From(composer::FROM_CLEAR_SUB_ADDRESS), "Clear sub-address tag").into());
            }
        }
        items.push(Item::new(Pick::From(composer::FROM_EDIT_IDS), "Edit addresses and signatures").icon(icons::GEAR).into());
        items
    }

    /// The From menu chose identity `i`.
    /// The From menu's rows past the identities come as the indexes `composer::FROM_*`.
    pub(super) fn compose_from(&mut self, cx: &mut Cx<'_, Msg>, i: usize) {
        self.apply_compose_from(cx, i, true);
    }

    fn apply_compose_from(&mut self, cx: &mut Cx<'_, Msg>, i: usize, writer: bool) {
        match i {
            composer::FROM_NONE => {}
            composer::FROM_SUB_ADDRESS => {
                if let Some(k) = self.composer.as_mut() { k.open_sub_address(); }
                self.focus.focus(Fid::Comp(CPart::OverAddr));
            }
            composer::FROM_CLEAR_SUB_ADDRESS => {
                if let Some(k) = self.composer.as_mut() { k.commit_template_recipients(); }
                crate::subaddr::clear_tag();
            }
            composer::FROM_OVERRIDE => return self.composer_act(cx, CPart::Override),
            composer::FROM_NEW_MASKED => return self.new_masked(cx),
            composer::FROM_MASKED_GAP => {
                // the composer stays (its draft is kept); Security says why and offers to sign in again
                self.open_settings(cx);
                if let Some(pg) = self.settings_page.as_mut() { pg.open_id(crate::settings::page::SECURITY); }
                self.settings_server_load();
            }
            composer::FROM_EDIT_IDS => {
                // the composer stays (its draft is kept); the Account page lists the identities
                self.open_settings(cx);
                if let Some(pg) = self.settings_page.as_mut() { pg.open_id(crate::ui::settings_page::YOUR_ADDRESSES); }
                self.settings_server_load();
            }
            _ => if let Some(m) = composer::masked_of(i) {
                if let (Some((_, e)), Some(k)) = (self.masked_addresses().get(m).cloned(), self.composer.as_mut()) {
                    if writer { k.commit_template_recipients(); }
                    let from = (String::new(), e);
                    if k.from_override.as_ref() != Some(&from) { k.retain_draft(); }
                    k.from_override = Some(from);
                    k.from_chosen = true;
                }
            } else if let Some(k) = self.composer.as_mut() {
                if writer { k.commit_template_recipients(); }
                if k.from_index != i || k.from_override.is_some() || !compose::sub_tag().is_empty() { k.retain_draft(); }
                compose::restore_sub_address(None);
                k.from_index = i; k.from_chosen = true; k.from_override = None; k.from_addr = compose::from_address(i as i32); k.from_id = compose::identity_id_at(i); k.from_note = None;
            },
        }
        if let Some(k) = self.composer.as_mut() { k.refresh_signature(); }
        // a sign-off suggested for the old sender is made again for the new one
        if self.composer.as_ref().is_some_and(|k| k.ghost.is_some()) { self.ghost_refresh(); }
        cx.request_redraw_all();
    }

    /// Learn from sent mail already in memory, once per message in this session.
    fn style_scan(&self) {
        let smart = settings::bool_pref(crate::smart_compose::PREF, true);
        let spelling = settings::bool_pref("spellCheck", true);
        if !smart && !spelling { return; }
        let ids: Vec<(String, String)> = compose::from_list().iter().map(|e| { let (n, a) = crate::recipients::split_mailbox(e); (a, n) }).collect();
        if ids.is_empty() { return; }
        let signatures = learning_signatures(&ids);
        let scope = mail::folder_scope();
        let sent = mail::role_id("sent");
        crate::smart_compose::scan_caches(&self.rec_account(), ids, crate::own_addresses(), signatures,
            sent.as_deref().map(|id| (scope.as_str(), id)), smart, spelling);
    }

    /// Makes the composer's suggestion again for the body as it is now.
    pub(super) fn ghost_refresh(&mut self) {
        let src = self.comp.rcpt.clone();
        let login = self.rec_account();
        let Some(k) = self.composer.as_mut() else { return };
        let contacts = src.as_deref().map_or(&[][..], |s| &s.contacts[..]);
        k.ghost_refresh(settings::bool_pref(crate::smart_compose::PREF, true), contacts, &crate::smart_compose::style(&login));
    }

    // ---------------- send, save, discard ----------------

    /// Send now (`at` None) or at `at` (Unix ms, schedule send).
    pub(super) fn compose_send(&mut self, cx: &mut Cx<'_, Msg>, at: Option<i64>) {
        if self.composer.as_ref().is_some_and(|k| k.sending.is_some()) { return; }
        // Only approval from the current dialog can advance a pending attempt.
        if self.composer.as_ref().is_some_and(composer::modal_open) {
            if self.comp.quitting { self.quit_refused(cx, "The message was not sent"); }
            return cx.request_redraw_all();
        }
        self.comp.recovery_send = None;
        if let Some(k) = self.composer.as_mut() {
            if k.over.is_some() && !k.commit_override() {
                self.focus.focus(Fid::Comp(CPart::OverAddr));
                return cx.request_redraw_all();
            }
        }
        if self.compose_offline() { return cx.request_redraw_all(); }
        self.upload_template_images(cx);
        // the answered message's attachments are still being carried in from its own account
        if self.carrying_now() {
            if let Some(k) = self.composer.as_mut() { k.note = CARRYING.into(); k.note_error = true; }
            if self.comp.quitting { self.quit_refused(cx, "The message was not sent"); }
            return cx.request_redraw_all();
        }
        if self.composer.as_ref().is_some_and(|k| self.dock.uploading(k.gen) > 0) {
            self.status = "Wait for the attachments to finish uploading.".as_info();
            return cx.request_redraw_all();
        }
        // no identities yet: the server would pick the sender; ask for them again instead
        if matches!(self.session, Session::Live { .. }) && compose::from_list().is_empty() {
            match self.comp.ids_pending.clone() {
                Some(reply) => {
                    if let Some(k) = self.composer.as_mut() { k.note = "Your sending addresses are not loaded yet. Try again in a moment.".into(); k.note_error = true; }
                    self.load_identities(reply);
                }
                None => {
                    let why = match &self.comp.ids_error {
                        Some(e) => format!("Could not read your sending addresses: {e}"),
                        None => "Set up a sending address for this account before sending.".into(),
                    };
                    if let Some(k) = self.composer.as_mut() { k.note = why; k.note_error = true; }
                }
            }
            return cx.request_redraw_all();
        }
        let Some(k) = self.composer.as_mut() else { return };
        k.sync_body();
        k.sugg = None;
        match k.check_send(&crate::settings::Settings::load(), at) {
            SendCheck::Queued => { k.busy = Some("Sending\u{2026}"); }
            SendCheck::Recipient(index, why) => {
                let field = Fld::ALL[index];
                k.busy = None;
                k.recipient_required = why == compose::RECIPIENT_REQUIRED;
                k.recipient_invalid = (!k.recipient_required).then_some(field);
                k.reveal_recipient_error(field);
                k.armed = k.chips(field).iter().position(|chip| chip.kind == 2).map(|i| (field, i));
                self.focus.focus(Fid::Comp(CPart::Field(field)));
                if self.comp.quitting { self.quit_refused(cx, "The message was not sent"); }
            }
            SendCheck::Stop(why) => {
                k.busy = None;
                k.recipient_required = false;
                k.recipient_invalid = None;
                k.note = why;
                k.note_error = true;
                // a quit waiting on this send (queued behind a save) is not going to happen
                if self.comp.quitting { self.quit_refused(cx, "The message was not sent"); }
            }
            SendCheck::Go(outgoing, delay, checks) => {
                k.recipient_required = false;
                k.recipient_invalid = None;
                if let Some(send) = k.review_send(outgoing, delay, checks) {
                    return self.submit_validated(cx, send, false);
                }
                k.busy = None;
                self.menu = None;
                if !matches!(self.focus.focused(), Some(Fid::Comp(_))) { self.focus.focus(Fid::Comp(CPart::Send)); }
                if self.comp.quitting { self.quit_refused(cx, "The message was not sent"); }
            }
        }
        cx.request_redraw_all();
    }

    pub(super) fn send_without_recovery(&mut self, cx: &mut Cx<'_, Msg>, gen: u64, key: u64, _at: Option<i64>) {
        let Some(send) = self.comp.recovery_send.take() else { return };
        let Some(k) = self.composer.as_mut().filter(|k| k.gen == gen) else { return };
        k.sync_body();
        if k.send_review_key() == key {
            self.submit_validated(cx, send, true);
        } else {
            k.note = "The draft changed. Review it before sending.".into();
            k.note_error = true;
            cx.request_redraw_all();
        }
    }

    pub(super) fn cancel_send_without_recovery(&mut self) { self.comp.recovery_send = None; }

    fn submit_validated(&mut self, cx: &mut Cx<'_, Msg>, send: composer::ReviewedSend, send_anyway: bool) {
        if self.compose_offline() { return cx.request_redraw_all(); }
        let composer::ReviewedSend { outgoing: mut o, delay, disable_warnings } = send;
        let at = o.send_at;
        let recovery_account = self.rec_account();
        let Some(k) = self.composer.as_mut() else { return };
        let after = AfterSend::plan(compose::answering(), k.file_in.as_ref().map(|(id, _)| id.clone()), archive_after_reply());
        if at.is_some() { o.scheduled_filing = after.as_ref().map(|after| after.filing.clone()); }
        if k.recovery.is_empty() { k.recovery = crate::recovery::new_id(); }
        o.operation_scope = Some(k.recovery.clone());
        let body = k.undo_send_body();
        let original = body.has_failed_images().then(|| compose::outgoing(&k.saved_form()));
        let mut entry = crate::recovery::Entry::from_outgoing(&k.recovery, &recovery_account, &k.title, &k.of, k.from_index, original.as_ref().unwrap_or(&o));
        entry.source_row_id = k.source_row_id.clone();
        let write = if self.demo_out.fail_send_recovery {
            Err(std::io::Error::other("Recovery write refused by the demo"))
        } else if matches!(self.session, Session::Live { .. }) {
            let mut recovery = entry.clone();
            body.keep_local_images(&mut recovery);
            crate::recovery::put(recovery)
        } else { Ok(()) };
        k.recovery_failed = write.is_err();
        if write.is_err() && !send_anyway {
            k.busy = None;
            let gen = k.gen;
            let key = k.send_review_key();
            self.comp.recovery_send = Some(composer::ReviewedSend { outgoing: o, delay, disable_warnings });
            self.ask_open(super::folder_menu::Ask::SendWithoutRecovery { gen, key, at });
            if self.comp.quitting { self.quit_refused(cx, crate::recovery::WRITE_FAILED); }
            return cx.request_redraw_all();
        }
        k.busy = Some("Sending\u{2026}");
        k.note.clear();
        k.ghost = None;
        let smart = at.is_none() && matches!(&self.session, Session::Live { .. }) && settings::bool_pref(crate::smart_compose::PREF, true);
        let spelling = at.is_none() && matches!(&self.session, Session::Live { .. }) && settings::bool_pref("spellCheck", true);
        let doc = &body.doc;
        let written = (smart || spelling).then(|| {
            let text = crate::smart_compose::written_doc(doc);
            if doc.blocks.iter().any(|block| block.signature) { return text; }
            let (_, address) = crate::recipients::split_mailbox(&o.from);
            let ids: Vec<_> = compose::from_list().iter().map(|entry| {
                let (name, email) = crate::recipients::split_mailbox(entry);
                (email, name)
            }).collect();
            let identity = o.identity_id.as_deref().filter(|_| o.from_override.is_none());
            crate::smart_compose::without_identity_signature(&text, identity, &address, &learning_signatures(&ids))
        }).unwrap_or_default();
        let style = smart.then(|| crate::smart_compose::observe(&written, &k.sender_name())).filter(|o| *o != Default::default());
        let names = spelling.then(|| {
            let known = k.recipient_spellings(self.comp.rcpt.as_deref());
            crate::rte::spell::observe_names_with_known(&written, &known)
        }).unwrap_or_default();
        let mut snap = Sent {
            style_login: recovery_account.clone(),
            submission: String::new(),
            retry_key: 0,
            until: Instant::now(),
            title: k.title.clone(),
            of: k.of.clone(),
            source_row_id: k.source_row_id.clone(),
            fields: Fld::ALL.map(|f| k.text(f)),
            body,
            omitted_image_recovery: original.is_some().then_some(entry),
            from_index: k.from_index,
            priority: k.priority,
            classification: k.classification,
            from_override: k.from_override.clone(),
            missing: k.missing.clone(),
            missing_files: k.missing_files.clone(),
            read_receipt: k.read_receipt,
            request_dsn: k.request_dsn,
            recovered_html: k.recovered_html,
            recovered_keywords: k.recovered_keywords.clone(),
            file_in: k.file_in.clone(),
            disable_warnings,
            state: compose::snapshot(),
            style,
            names,
            after,
            earlier: None,
            foreign_answered: None,
        };
        let gen = crate::autosave::begin();
        self.comp.send_seq += 1;
        let seq = self.comp.send_seq;
        k.sending = Some(seq);
        let key = compose::content_key(&k.saved_form());
        if let (Session::Live { client }, true, Some(row_id)) = (&self.session, o.answering.is_none(), snap.source_row_id.as_deref()) {
            if crate::mail::foreign(row_id) {
                let mboxes = mail::email(row_id).or_else(|| mail::conv_message(row_id))
                    .and_then(|m| m["mailboxIds"].as_object().map(|o| o.iter().filter(|(_, v)| **v == true).map(|(k, _)| k.clone()).collect()));
                snap.foreign_answered = self.row_client(row_id)
                    .and_then(|target| ForeignAnswered::plan(client, target, row_id, o.forwarding, mboxes));
            }
        }
        if should_read_earlier(o.forwarding, at) {
            if let Session::Live { client } = &self.session {
                if let Some(parent) = &o.answering {
                    snap.earlier = Some(EarlierRead { session: client.clone(), owner: client.clone(), row: parent.clone() });
                } else if let Some(fa) = &snap.foreign_answered {
                    snap.earlier = Some(EarlierRead { session: client.clone(), owner: fa.client.clone(), row: fa.row_id.clone() });
                }
            }
        }
        let pending = PendingSend { gen, seq, outgoing: o, delay, at, snap, review: None, resending: false, key };
        match &self.session {
            Session::Live { client, .. } => self.run_live_send(cx, client.clone(), pending),
            Session::Demo { .. } if self.demo_out.unconfirmed_send =>
                self.offer_repeat_send(cx, pending, "demo-submission".into()),
            Session::Demo { .. } => self.run_demo_send(cx, pending),
            // guarded by `compose_offline`: nothing goes out
            Session::Restoring | Session::SignIn(_) => {}
        }
        cx.request_redraw_all();
    }

    fn run_demo_send(&mut self, cx: &mut Cx<'_, Msg>, pending: PendingSend) {
        let PendingSend { gen, seq, outgoing: o, delay, at, snap, .. } = pending;
        let line = format!("from={} to={} cc={} bcc={} subject={} hold={} at={}", o.from, o.to, o.cc, o.bcc, o.subject, o.hold_seconds, o.send_at.unwrap_or(0));
        self.demo_out.sent.push(line);
        self.demo_out.accepted.push(serde_json::json!({
            "to": o.to, "cc": o.cc, "bcc": o.bcc, "subject": o.subject, "text": o.text, "html": o.html,
            "send_at": o.send_at,
            "attachments": o.attachments.iter().chain(o.inline.iter().map(|(_, part)| part))
                .map(|part| &part.name).collect::<Vec<_>>()
        }));
        self.demo_out.sent_content.push(serde_json::json!({
            "text": o.text, "html": o.html,
            "attachments": o.attachments.iter().map(|part| serde_json::json!({
                "blobId": part.blob_id, "name": part.name, "size": part.size,
            })).collect::<Vec<_>>(),
            "inline": o.inline.iter().map(|(cid, part)| serde_json::json!({
                "cid": cid, "blobId": part.blob_id, "name": part.name, "size": part.size,
            })).collect::<Vec<_>>(),
        }));
        // a reply joins the open conversation (`window/thread_web.rs`)
        let before = self.demo_out.thread.len();
        self.conv_demo_sent(&o);
        self.demo_out.joined.push(self.demo_out.thread.len() > before);
        let sub = (delay > 0 && at.is_none()).then(|| "demo-submission".to_string());
        let warning = self.demo_out.send_warning.take();
        self.sent(cx, gen, seq, Ok(sub), delay, at, snap, warning);
    }

    fn run_live_send(&mut self, cx: &mut Cx<'_, Msg>, c: Arc<jmap::Client>, mut pending: PendingSend) {
        self.timers.arm(Timer::SendWait, cx.now());
        std::thread::spawn(move || {
            let writing = c.in_account(pending.outgoing.mail_account.as_deref());
            let mut adopted = None;
            let mut prompt = None;
            // Approval is for the old journal only. A timer checks the new attempt without it.
            let approval = pending.review.take();
            let _ = jmap::take_send_warning();
            let _ = jmap::take_sent_email();
            let result = writing.send_message_reviewed(&pending.outgoing, &mut adopted, approval.as_deref(), &mut prompt);
            let warning = jmap::take_send_warning();
            let sent_email = jmap::take_sent_email();
            if let Some(after) = pending.snap.after.as_mut() {
                after.client = Some(writing.clone());
                after.sent = sent_email;
            }
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) || crate::autosave::gen() != pending.gen { return; }
                if result.as_ref().is_err_and(|error| error == crate::mail_operations::SEND_UNKNOWN) {
                    if let Some(k) = sh.composer.as_mut() {
                        k.busy = Some(crate::mail_operations::SEND_UNKNOWN);
                        k.note = crate::mail_operations::SEND_UNKNOWN.into();
                        k.note_error = false;
                    }
                    sh.status = crate::mail_operations::SEND_UNKNOWN.as_warning();
                    sh.comp.send_check = Some(pending);
                    sh.timers.arm_in(Timer::SendWait, cx.now(), Duration::from_secs(8));
                    cx.request_redraw_all();
                    return;
                }
                if let Some(id) = adopted {
                    let location = jmap::DraftLocation { account: writing.account.clone(), id };
                    compose::set_draft_location(&location, pending.gen);
                    sh.refresh_protected_drafts();
                    sh.timers.arm(Timer::Autosave, cx.now());
                }
                if let Some(review) = prompt {
                    return sh.offer_repeat_send(cx, pending, review);
                }
                let acknowledge = result.is_ok();
                let result = if pending.resending { result.map_err(resend_error) } else { result };
                let scope = pending.outgoing.operation_scope;
                sh.sent(cx, pending.gen, pending.seq, result, pending.delay, pending.at, pending.snap, warning.filter(|_| acknowledge));
                if let Some(scope) = scope.filter(|scope| acknowledge && crate::recovery::remove_checked(scope).is_ok()) {
                    writing.acknowledge_mail_operation("send", &scope);
                }
            });
        });
    }

    fn offer_repeat_send(&mut self, cx: &mut Cx<'_, Msg>, mut pending: PendingSend, review: String) {
        pending.review = Some(review);
        self.comp.repeat_send = Some(pending);
        self.timers.cancel(Timer::SendWait);
        if let Some(composer) = self.composer.as_mut() {
            composer.busy = None;
            composer.note = crate::mail_operations::SEND_UNCONFIRMED.into();
            composer.note_error = true;
        }
        self.ask_open(super::folder_menu::Ask::RepeatUnconfirmedSend);
        cx.request_redraw_all();
    }

    pub(super) fn answer_repeat_send(&mut self, cx: &mut Cx<'_, Msg>, confirmed: bool) {
        let Some(mut pending) = self.comp.repeat_send.take() else { return };
        if crate::autosave::gen() != pending.gen { return; }
        let unchanged = self.composer.as_mut().is_some_and(|composer| {
            composer.sync_body();
            composer.sending == Some(pending.seq) && compose::content_key(&composer.saved_form()) == pending.key
        });
        if confirmed && unchanged {
            pending.resending = true;
            match &self.session {
                Session::Live { client, .. } => return self.run_live_send(cx, client.clone(), pending),
                Session::Demo { .. } => {
                    self.demo_out.unconfirmed_send = false;
                    return self.run_demo_send(cx, pending);
                }
                Session::Restoring | Session::SignIn(_) => {}
            }
        }
        self.sent(cx, pending.gen, pending.seq, Err(crate::mail_operations::SEND_UNCONFIRMED.into()),
            pending.delay, pending.at, pending.snap, None);
    }

    #[allow(clippy::too_many_arguments)]
    fn sent(&mut self, cx: &mut Cx<'_, Msg>, gen: u64, seq: u64, r: Result<Option<String>, String>, delay: u64, at: Option<i64>, mut snap: Sent, warning: Option<String>) {
        // the composer still waits for this very send (not given back after the wait ran out)
        let ours = crate::autosave::gen() == gen && self.composer.as_ref().is_some_and(|k| k.sending == Some(seq));
        let late = !ours && crate::autosave::gen() == gen && self.composer.is_some();
        if ours { self.timers.cancel(Timer::SendWait); }
        if ours || !late { crate::autosave::finish(gen, None); }
        let mut deferred_auto_quit = false;
        match r {
            Ok(sub) => {
                for pref in std::mem::take(&mut snap.disable_warnings) { settings::set_pref(pref, false.into()); }
                // Defer automatic shutdown (when the main window closed while popped out) until
                // undo, filing and any partial-delivery warning are registered below.
                if ours { deferred_auto_quit = self.composer_gone_with_exit(cx, true, false); }
                if late {
                    // the composer was given back: it stays, and says the message went
                    // and no longer saves drafts of a message that went out
                    if let Some(k) = self.composer.as_mut() { k.note = "The server sent the message after all: do not send it again.".into(); k.note_error = true; }
                    self.timers.cancel(Timer::Autosave);
                }
                match sub {
                    _ if at.is_some() => {
                        if let Some(fa) = &snap.foreign_answered { fa.run(); }
                        self.status = compose::scheduled_toast(at.unwrap_or(0)).into();
                    }
                    Some(s) if delay > 0 && !late => {
                        snap.submission = s;
                        snap.retry_key = seq;
                        snap.until = Instant::now() + Duration::from_secs(delay);
                        // a send still held before it can no longer be taken back: it counts now
                        if let Some(old) = self.undo.take() { learn_style(&old); }
                        self.undo = Some(snap);
                        // its place in the order Ctrl+Z walks back (mail actions and sends)
                        self.undo_stack.push(crate::undo::Entry::Send, Instant::now());
                        self.status = SENT_LINE.into();
                        self.timers.arm(Timer::Undo, cx.now());
                    }
                    _ => { learn_style(&snap); self.status = SENT_LINE.into() }
                }
                if self.demo { self.status = Status::new(self.status.kind(), format!("Demo: {}", self.status)); }
                if let Some(warning) = warning {
                    // Some recipients were refused: keep the sent line (undo reads it), cancel
                    // any pending explicit or automatic quit, and surface the warning visibly.
                    let line = if self.status.ends_with(SENT_LINE) { format!("{warning} {SENT_LINE}") } else { format!("{warning} {}", self.status) };
                    self.status = line.as_warning();
                    let was_quitting = self.comp.quitting;
                    if was_quitting {
                        self.stop_quit();
                    }
                    if was_quitting || deferred_auto_quit || self.main_closed_while_popout || self.desk.hidden {
                        deferred_auto_quit = false;
                        self.main_closed_while_popout = false;
                        self.show_main(cx);
                    }
                }
                // the open conversation shows the reply in place
                self.conv_after_send(cx);
                if deferred_auto_quit {
                    self.maybe_quit_after_popout_closed(cx);
                }
            }
            Err(e) => {
                let note = send_error_note(e);
                match self.composer.as_mut().filter(|_| ours) {
                    Some(k) => { k.busy = None; k.sending = None; k.note = note.clone(); k.note_error = true; }
                    None => self.status = note.clone().as_error(),
                }
                if self.comp.quitting && ours { self.quit_refused(cx, &note); }
            }
        }
        self.quit_when_done(cx);
        cx.request_redraw_all();
    }

    pub(super) fn scheduled_filing_tick(&mut self, cx: &mut Cx<'_, Msg>) {
        let Session::Live { client } = &self.session else { return };
        self.timers.arm(Timer::ScheduledFiling, cx.now());
        if self.comp.filing_poll { return; }
        self.comp.filing_poll = true;
        let client = client.clone();
        let clients = std::iter::once(client.clone()).chain(self.accounts.iter()
            .filter(|account| account.login.key != client.login_key())
            .filter_map(|account| crate::unified::client(&account.login.key)))
            .collect::<Vec<_>>();
        std::thread::spawn(move || {
            let now = chrono::Utc::now().timestamp_millis();
            let mut changed = false;
            let mut error = None;
            for account in clients {
                let (filed, failed) = crate::schedule::reconcile_filing(&account, now);
                changed |= filed;
                error = failed.or(error);
            }
            post::hop(move |sh, cx| {
                sh.comp.filing_poll = false;
                if !sh.is_live(&client) { return; }
                if changed {
                    sh.reload_folders_from(true);
                    sh.sync_list();
                }
                if let Some(error) = &error { sh.status = format!("Sent, but scheduled filing has not finished: {error}").as_warning(); }
                if changed || error.is_some() { cx.request_redraw_all(); }
            });
        });
    }

    /// An unanswered send stays attached to its composer while we wait for the worker or
    /// reconcile an uncertain submission.
    pub(super) fn send_wait_tick(&mut self, cx: &mut Cx<'_, Msg>) {
        if let (Some(pending), Session::Live { client, .. }) = (self.comp.send_check.take(), &self.session) {
            self.run_live_send(cx, client.clone(), pending);
            return;
        }
        let Some(k) = self.composer.as_mut().filter(|k| k.sending.is_some()) else { return };
        k.busy = Some(crate::mail_operations::SEND_UNKNOWN);
        k.note = crate::mail_operations::SEND_UNKNOWN.into();
        k.note_error = false;
        if self.comp.quitting { self.quit_refused(cx, crate::mail_operations::SEND_UNKNOWN); }
        cx.request_redraw_all();
    }

    /// The undo window: the status goes when it ends.
    pub(super) fn undo_tick(&mut self, cx: &mut Cx<'_, Msg>) {
        match &self.undo {
            Some(u) if Instant::now() < u.until => { self.timers.arm(Timer::Undo, cx.now()); }
            Some(_) => {
                // the hold is over: the message went, its style counts
                if let Some(u) = self.undo.take() { learn_style(&u); }
                if self.status.ends_with(SENT_LINE) { self.status.clear(); }
                cx.request_redraw_all();
            }
            None => {}
        }
    }

    /// Whether the status line offers Undo now (its link is drawn after the text).
    pub(super) fn undo_offered(&self) -> bool {
        self.undo.as_ref().is_some_and(|u| Instant::now() < u.until) && self.status.ends_with(SENT_LINE)
    }

    /// Undo send: the held submission is cancelled and the composer comes back as it was.
    pub(super) fn undo_send(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        if !matches!(self.session, Session::Live { .. } | Session::Demo { .. }) { self.undo = None; return false; }
        if self.undo.is_none() { return false; }
        // the message comes back into the composer: the one being written is parked first
        if self.composer.is_some() && !self.park(cx) {
            cx.request_redraw_all();
            return true;
        }
        let Some(u) = self.undo.take() else { return false };
        // the hold ran out before its tick: the message went, so it counts
        if Instant::now() >= u.until { learn_style(&u); return false; }
        self.status = "Undoing\u{2026}".as_info();
        match &self.session {
            Session::Live { client, .. } => {
                self.cancel_held_send(client.clone(), u);
            }
            // guarded by `compose_offline`: nothing goes out
            Session::Restoring | Session::SignIn(_) => {}
            Session::Demo { .. } => {
                self.demo_out.sent.pop();
                self.demo_out.accepted.pop();
                self.demo_out.sent_content.pop();
                // the reply leaves the conversation it joined
                if self.demo_out.joined.pop() == Some(true) {
                    if let Some(m) = self.demo_out.thread.pop() { if let Some(i) = m["id"].as_str() { self.demo_out.gone.insert(i.to_string()); } }
                }
                let result = if std::mem::take(&mut self.demo_out.fail_undo_restore) {
                    Err(jmap::DRAFTS_RESTORE_FAILED.into())
                } else { Ok(None) };
                self.undone(cx, result, u);
            }
        }
        cx.request_redraw_all();
        true
    }

    fn cancel_held_send(&mut self, c: Arc<jmap::Client>, u: Sent) {
        std::thread::spawn(move || {
            let r = c.cancel_submission(&u.submission);
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                sh.undone(cx, r, u);
            });
        });
    }

    pub(super) fn retry_undo_send(&mut self, cx: &mut Cx<'_, Msg>, key: u64) {
        let Some(u) = self.comp.undo_retry.remove(&key) else { return };
        self.hide_send_restore_retry(key);
        if !self.undo_offered() { self.status = "Checking the canceled message…".as_info(); }
        match &self.session {
            Session::Live { client, .. } => self.cancel_held_send(client.clone(), u),
            Session::Demo { .. } => self.undone(cx, Ok(Some(jmap::DraftLocation {
                account: "demo".into(), id: format!("demo-restored-{key}"),
            })), u),
            Session::Restoring | Session::SignIn(_) => {}
        }
        cx.request_redraw_all();
    }

    pub(super) fn clear_send_restore(&mut self) {
        for (key, _) in std::mem::take(&mut self.comp.undo_retry) { self.hide_send_restore_retry(key); }
        self.comp.send_check = None;
        self.comp.repeat_send = None;
        self.comp.recovery_send = None;
    }

    /// The send was taken back: the server put the message back in Drafts as `draft` (its id).
    fn undone(&mut self, cx: &mut Cx<'_, Msg>, r: Result<Option<jmap::DraftLocation>, String>, u: Sent) {
        match r {
            Ok(draft) => {
                let keep_undo = self.undo_offered();
                if !keep_undo { self.status = "Sending undone.".into(); }
                // the reply leaves the open conversation again
                self.conv_after_send(cx);
                let recovery = u.omitted_image_recovery.map(|mut entry| {
                    entry.id = crate::recovery::new_id();
                    entry.draft_id = draft.as_ref().map(|d| d.id.clone());
                    entry.draft_account = draft.as_ref().map(|d| d.account.clone());
                    entry.source_row_id = u.source_row_id.clone();
                    u.body.keep_local_images(&mut entry);
                    let failed = crate::recovery::put(entry.clone()).is_err();
                    (entry, failed)
                });
                if self.composer.is_some() {
                    // Another editor opened while the server was canceling the submission.
                    if let Some((entry, failed)) = recovery {
                        self.dock.recovered.push(entry);
                        if !keep_undo {
                            self.status = if failed { crate::recovery::WRITE_FAILED.as_error() }
                                else { "Sending undone. Restore the full draft from the draft bar.".into() };
                        }
                    } else if !keep_undo { self.status = "Sending undone. The message is in Drafts.".into(); }
                    return cx.request_redraw_all();
                }
                let [to, cc, bcc, subject] = u.fields;
                let o = compose::Opening { to, cc, bcc, subject, ..Default::default() };
                // Reopen the editor with the original draft and the server's restored draft ID.
                compose::restore(u.state);
                let _ = compose::take_draft_id();
                if let Some(location) = &draft { compose::set_draft_location(location, crate::autosave::gen()); }
                crate::rte::set_doc(u.body.doc.clone());
                self.open_composer(cx, &u.title, &u.of, o, false);
                if let Some(k) = self.composer.as_mut() {
                    k.source_row_id = u.source_row_id;
                    k.retain_draft();
                    k.restore_undo_send_body_state(&u.body);
                    k.from_index = u.from_index;
                    k.priority = u.priority;
                    k.classification = u.classification;
                    k.from_override = u.from_override;
                    k.missing = u.missing;
                    k.missing_files = u.missing_files;
                    k.read_receipt = u.read_receipt;
                    k.request_dsn = u.request_dsn;
                    k.recovered_html = u.recovered_html;
                    k.recovered_keywords = u.recovered_keywords;
                    k.file_in = u.file_in;
                    k.from_chosen = true;
                    k.from_addr = compose::from_address(u.from_index as i32);
                    k.from_id = compose::identity_id_at(u.from_index);
                    if let Some((entry, failed)) = recovery {
                        k.recovery = entry.id;
                        k.recovery_failed = failed;
                    } else if draft.is_some() {
                        let f = k.saved_form();
                        crate::autosave::start(compose::content_key(&f), compose::cheap_key(&f), true);
                    }
                }
                self.refresh_protected_drafts();
                // no draft came back: save one now, or a Close would keep nothing
                if draft.is_none() { self.compose_save(cx, false); }
            }
            Err(e) if e == "The message has already been sent." => {
                learn_style(&u);
                if !self.undo_offered() { self.status = e.as_error(); }
            }
            Err(e) => {
                let error = format!("Could not undo: {e}");
                if !self.undo_offered() { self.status = error.clone().as_error(); }
                let key = u.retry_key;
                self.offer_send_restore_retry(key, &error);
                self.comp.undo_retry.insert(key, u);
            }
        }
        cx.request_redraw_all();
    }

    /// The autosave tick: a draft is saved two seconds after the last change.
    pub(super) fn autosave_tick(&mut self, cx: &mut Cx<'_, Msg>) {
        self.recovery_slots_tick(cx);
        let Some(k) = self.composer.as_mut() else {
            if !self.recovery_slots_pending() { self.timers.cancel(Timer::Autosave); }
            return;
        };
        // the bin's first press waits only so long
        if k.discard_armed.is_some_and(|(t, _)| t.elapsed() >= composer::DISCARD_ARM) && k.disarm() { cx.request_redraw_all(); }
        k.sync_body();
        let f = k.saved_form();
        let key = crate::autosave::current_key(compose::cheap_key(&f), || compose::content_key(&f));
        let sending = k.sending.is_some() || k.busy == Some("Sending\u{2026}")
            || matches!(self.fm.ask, Some(super::folder_menu::Ask::SendWithoutRecovery { .. }));
        let due = k.should_keep_draft(compose::snapshot().draft_id().is_some(), self.dock.uploading(k.gen) > 0)
            && !k.unresolved_clipboard_images() && self.dock.uploading(k.gen) == 0
            && (f.plain || crate::rte::inline_images().iter().all(|image| image.1.is_some()))
            && crate::autosave::tick_due(key, sending);
        // while the server lacks it, the text is kept on this machine too (`crate::recovery`)
        let was_failed = k.recovery_failed;
        self.recovery_tick(key, &f);
        if self.composer.as_ref().is_some_and(|k| was_failed != k.recovery_failed) { cx.request_redraw_all(); }
        if due { self.compose_save(cx, false); }
    }

    /// Saves the draft (`close`: then closes the composer).
    pub(super) fn compose_save(&mut self, cx: &mut Cx<'_, Msg>, close: bool) {
        if self.compose_offline() { return cx.request_redraw_all(); }
        if close { self.suspend_writing(cx); }
        let Some(k) = self.composer.as_mut() else { return };
        let unresolved = k.unresolved_clipboard_images();
        k.sync_body();
        let f = k.saved_form();
        let key = compose::content_key(&f);
        let untouched = !k.should_keep_draft(compose::snapshot().draft_id().is_some(), self.dock.uploading(k.gen) > 0);
        if untouched && !close { return; }
        self.recovery_tick(key, &f);
        if unresolved {
            let why = "Retry or remove failed inline images before saving to the server.";
            let local = self.composer.as_ref().is_some_and(|k| !k.recovery_failed);
            if self.comp.quitting { self.quit_refused(cx, why); }
            else if local { self.status = "Draft kept on this device while inline images need attention.".as_info(); }
            return cx.request_redraw_all();
        }
        match compose::save_step(close, key, untouched) {
            compose::SaveStep::Queued => {}
            compose::SaveStep::Nothing => self.composer_gone(cx, false),
            compose::SaveStep::AlreadySaved => if close { self.composer_gone(cx, false); self.status = "Draft saved.".into(); },
            compose::SaveStep::Save => {
                let Some(k) = self.composer.as_mut() else { return; };
                let mut o = compose::outgoing(&f);
                if k.recovery.is_empty() { k.recovery = crate::recovery::new_id(); }
                o.operation_scope = Some(k.recovery.clone());
                k.saved_without_from = o.from.is_empty();
                let gen = crate::autosave::begin_save(key);
                if close { k.busy = Some("Saving\u{2026}"); } else { k.save_note = "Saving\u{2026}".into(); k.save_error = false; }
                self.mark_popout_dirty();
                let protected = self.dock.protected_drafts.clone();
                match &self.session {
                    Session::Live { client, .. } => {
                        let c = client.clone();
                        let replace = o.replaces_draft.clone();
                        std::thread::spawn(move || {
                            let r = c.in_account(o.mail_account.as_deref()).save_draft(&o, replace.as_deref(), &protected);
                            post::hop(move |sh, cx| {
                                if !sh.is_live(&c) { return; }
                                sh.saved(cx, gen, key, r, close);
                            });
                        });
                    }
                    // guarded by `compose_offline`: nothing goes out
                    Session::Restoring | Session::SignIn(_) => {}
                    Session::Demo { .. } => {
                        self.demo_out.drafts += 1;
                        let id = format!("demo-draft-{}", self.demo_out.drafts);
                        self.saved(cx, gen, key, Ok(id), close);
                    }
                }
            }
        }
        cx.request_redraw_all();
    }

    fn saved(&mut self, cx: &mut Cx<'_, Msg>, gen: u64, key: u64, r: Result<String, String>, close: bool) {
        // the composer was parked while this save ran: its slot takes the answer
        if self.park_route(cx, gen, key, &r) { return; }
        let ok = match &r { Ok(id) => compose::set_draft_id(id, gen), Err(_) => false };
        if r.is_err() { compose::note_save_failed(); }
        let queued = crate::autosave::finish(gen, ok.then_some(key));
        // the server holds what the recovery store keeps: its entry goes now, not at the next tick
        // (a crash in between would offer back a draft that is already in Drafts)
        let mut cleanup_failed = false;
        if let Some(draft) = r.as_ref().ok().filter(|_| ok) {
            self.refresh_protected_drafts();
            cleanup_failed = !self.recovery_saved(key, draft);
            if let Some(k) = self.composer.as_mut() {
                let form = k.saved_form();
                if compose::content_key(&form) == key {
                    k.draft_attachments_saved(compose::outgoing(&form).missing_files);
                    compose::confirm_saved_attachments();
                }
            }
        }
        if let Some(k) = self.composer.as_mut() {
            if close && k.busy == Some("Saving\u{2026}") { k.busy = None; }
            match &r {
                Ok(_) if cleanup_failed => { k.save_note = crate::recovery::CLEANUP_FAILED.into(); k.save_error = true; }
                Ok(_) => { k.save_note = format!("Draft saved {}", chrono::Local::now().format("%H:%M")); k.save_error = false; }
                Err(e) => { k.save_note = format!("Draft not saved: {e}"); k.save_error = true; }
            }
        }
        self.mark_popout_dirty();
        if close && ok {
            self.composer_gone(cx, false);
            self.status = if cleanup_failed { crate::recovery::CLEANUP_FAILED.as_warning() } else { "Draft saved.".into() };
        }
        match queued {
            Some(crate::autosave::Queued::Send) => self.compose_send(cx, None),
            Some(crate::autosave::Queued::Schedule(t)) => self.compose_send(cx, Some(t)),
            Some(crate::autosave::Queued::Save(c)) => self.compose_save(cx, c),
            Some(crate::autosave::Queued::Discard) => self.compose_discard(cx),
            _ => {}
        }
        if self.comp.quitting && r.is_err() && queued.is_none() { self.quit_refused(cx, "The draft was not saved"); }
        self.quit_when_done(cx);
        cx.request_redraw_all();
    }

    /// Close: an untouched composer goes; one with content is saved as a draft first.
    pub(super) fn compose_close(&mut self, cx: &mut Cx<'_, Msg>) {
        // Refuse while a modal dialog is open or a send/discard is running or queued behind an
        // in-flight autosave (replacing the single-slot autosave queue with Save(true) would
        // silently drop a queued Send/Schedule).
        if let Some(k) = self.composer.as_ref() {
            if composer::modal_open(k) { return; }
            if k.sending.is_some() || k.busy.is_some_and(|b| b != "Saving\u{2026}") { return; }
        }
        if self.composer.as_ref().is_some_and(|k| self.dock.uploading(k.gen) > 0) {
            self.status = "Wait for the attachments to finish uploading.".as_info();
            return cx.request_redraw_all();
        }
        self.suspend_writing(cx);
        let has_draft = compose::snapshot().draft_id().is_some();
        let blank = self.composer.as_mut().is_none_or(|k| {
            k.sync_body();
            !k.should_keep_draft(has_draft, false)
        });
        if blank && crate::autosave::in_flight() { crate::autosave::queue(crate::autosave::Queued::Discard); }
        if blank { return self.compose_discard(cx); }
        self.compose_save(cx, true);
    }

    /// Discard: the composer goes, and its saved draft with it.
    pub(super) fn compose_discard(&mut self, cx: &mut Cx<'_, Msg>) {
        self.discard_open_draft(cx, false);
    }

    fn discard_open_draft(&mut self, cx: &mut Cx<'_, Msg>, quit_after: bool) {
        self.suspend_writing(cx);
        if crate::autosave::in_flight() {
            crate::autosave::queue(crate::autosave::Queued::Discard);
            if let Some(k) = self.composer.as_mut() { k.busy = Some("Discarding\u{2026}"); }
            return;
        }
        let mail_account = compose::draft_account();
        if let Some(id) = compose::take_draft_id() { self.destroy_draft(id, mail_account.as_deref(), quit_after); }
        self.composer_gone(cx, true);
        if quit_after { self.quit(cx); } else { self.quit_when_done(cx); }
    }

    pub(super) fn destroy_draft(&mut self, id: String, account: Option<&str>, quit_after: bool) {
        if let Session::Live { client, .. } = &self.session {
            let c = client.in_account(account);
            if quit_after { self.comp.quit_discard_pending = true; }
            std::thread::spawn(move || {
                let result = c.destroy(&[id]);
                post::hop(move |sh, cx| {
                    if quit_after { sh.comp.quit_discard_pending = false; }
                    match result {
                        Ok(_) if quit_after => sh.quit(cx),
                        Err(e) => { sh.status = format!("Could not remove the draft: {e}").as_error(); cx.request_redraw_all(); }
                        _ => {}
                    }
                });
            });
        }
    }

    fn compose_attach(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.compose_offline() { return cx.request_redraw_all(); }
        if self.composer.as_ref().is_some_and(|k| k.sending.is_some()) { return; }
        let Some(files) = crate::automation::pick_files().filter(|f| !f.is_empty()) else { return };
        self.compose_attach_paths(cx, None, files);
    }

    /// The Attach picker and a file drop use the same attachment upload and completion.
    pub(super) fn compose_attach_paths(&mut self, cx: &mut Cx<'_, Msg>, parked: Option<u64>, files: Vec<PathBuf>) {
        if self.comp.quitting || self.compose_offline() { return cx.request_redraw_all(); }
        let (composer, account) = match parked {
            Some(id) => {
                let Some(slot) = self.dock.slots.iter_mut().find(|s| s.id == id) else { return };
                if slot.then == crate::parked::Then::Close {
                    self.status = "The draft is closing. Reopen it to attach files.".as_warning();
                    return cx.request_redraw_all();
                }
                (&mut slot.comp, slot.state.draft_account().map(str::to_owned))
            }
            None => {
                let Some(k) = self.composer.as_mut() else { return };
                k.disarm();
                (k, compose::draft_account())
            }
        };
        let gen = composer.gen;
        composer.retain_draft();
        if let Session::Live { client } = &self.session {
            let c = client.clone();
            composer.note = "Uploading…".into();
            composer.note_error = false;
            self.dock.upload_started(gen);
            let writing = c.in_account(account.as_deref());
            std::thread::spawn(move || {
                let (atts, err) = compose::upload_files(&writing, files);
                post::hop(move |sh, cx| {
                    if sh.is_live(&c) { sh.attachments_landed(cx, gen, atts, err); }
                });
            });
        } else {
            let (atts, err) = compose::demo_attachments(files);
            self.attachments_landed(cx, gen, atts, err);
        }
        cx.request_redraw_all();
    }

    // ---------------- quitting ----------------

    /// Quits. A send still held for undo goes out on the server all the same: its greeting and
    /// sign-off count now.
    fn exit_counting(&mut self, cx: &mut Cx<'_, Msg>, wait_for_learning: bool) {
        self.close_popout_host();
        crate::writeq::global().begin_shutdown();
        self.cal_flush_task_ticks_now();
        self.cancel_transfer();
        if let Some(u) = self.undo.take() { learn_style_on_exit(&u); }
        drain_filing(Duration::from_secs(5));
        if wait_for_learning { crate::smart_compose::drain_learning(Duration::from_secs(2)); }
        crate::device_sync::flush(std::time::Duration::from_secs(2));
        crate::avatars::flush_on_exit();
        cx.exit();
    }

    fn prepare_to_quit(&mut self, cx: &mut Cx<'_, Msg>) {
        // the user's quit asked about unsaved Settings edits already (`quit_asking`); a quit from
        // outside (Hub's installer, an update) never asks: they are in memory only and go
        self.drop_settings_drafts();
        self.flush_calendar_task(cx);
        self.ai.reset();
        self.ai.open = false;
        // a settings text row being typed is applied first
        self.leave_settings();
        self.save_layout(cx);
    }

    /// A normal quit saves open and parked drafts before exiting.
    pub(super) fn quit(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.comp.quitting || self.comp.quit_discard_pending
            || matches!(self.fm.ask, Some(super::folder_menu::Ask::QuitDraft(_) | super::folder_menu::Ask::QuitDiscardDraft(_))) { return; }
        if let Some(draft) = self.quit_blocked_draft() { return self.quit_draft_refused(cx, draft); }
        self.prepare_to_quit(cx);
        let online = matches!(self.session, Session::Live { .. } | Session::Demo { .. });
        let busy = self.composer.as_ref().and_then(|k| k.busy);
        let uploading = self.composer.as_ref().is_some_and(|k| self.dock.uploading(k.gen) > 0);
        let has_draft = compose::snapshot().draft_id().is_some();
        let open = self.composer.as_mut().map(|k| {
            k.sync_body();
            crate::parked::Open { blank: !k.should_keep_draft(has_draft, uploading), busy: k.busy.is_some() || uploading }
        });
        // parked drafts the server does not hold yet are saved and waited for as well
        let plan = crate::parked::quit_plan(online, open, self.dock.unsaved());
        if plan == crate::parked::Quit::Exit { return self.exit_counting(cx, true); }
        self.comp.quitting = true;
        self.timers.arm(Timer::QuitWait, cx.now());
        self.park_quit(cx);
        let Some(plan) = crate::parked::quit_after_park(self.comp.quitting, plan) else { return };
        if let crate::parked::Quit::WaitParked { close_blank } = plan {
            // a blank composer would hold the quit until it times out: it goes now (as Close)
            if close_blank { self.compose_discard(cx); }
            self.status = "Saving the drafts before quitting\u{2026}".as_info();
            self.quit_when_done(cx);
            return cx.request_redraw_all();
        }
        if let Some(b) = busy {
            // a send, save or discard runs (or a send waits behind a save): it finishes the quit;
            // a save now would replace a queued send
            self.status = format!("{b} Quitting when it is done.").as_info();
            return cx.request_redraw_all();
        }
        if uploading {
            self.status = "Waiting for attachments before quitting…".as_info();
            return cx.request_redraw_all();
        }
        self.status = "Saving the draft before quitting\u{2026}".as_info();
        self.compose_save(cx, true);
        self.quit_when_done(cx);
        cx.request_redraw_all();
    }

    fn quit_blocked_draft(&self) -> Option<crate::parked::QuitDraft> {
        use crate::parked::QuitDraft;
        if let Some(k) = self.composer.as_ref().filter(|k| k.unresolved_clipboard_images()) {
            return Some(QuitDraft::Open(k.gen));
        }
        self.dock.slots.iter().find(|s| s.comp.unresolved_clipboard_images()).map(|s| QuitDraft::Parked(s.id))
    }

    fn quit_draft_refused(&mut self, cx: &mut Cx<'_, Msg>, draft: crate::parked::QuitDraft) {
        self.stop_quit();
        self.status = "A draft has inline images that need attention.".as_warning()
            .with_action(super::status::StatusAction::ReviewQuitDraft(draft));
        self.show_main(cx);
        cx.request_redraw_all();
    }

    pub(super) fn answer_quit_draft(&mut self, cx: &mut Cx<'_, Msg>, draft: crate::parked::QuitDraft, choice: crate::ui::confirm::SaveChoice) {
        use crate::ui::confirm::SaveChoice;
        match choice {
            SaveChoice::Cancel => {
                if let crate::parked::QuitDraft::Parked(id) = draft { self.resume(cx, id); }
            }
            SaveChoice::Discard => self.ask_open(super::folder_menu::Ask::QuitDiscardDraft(draft)),
            SaveChoice::Save => {
                let uploads_not_in_recovery = |k: &Composer| self.dock.uploading(k.gen) > self.comp.template_uploads.iter()
                    .filter(|cid| k.pending_clipboard_image(Some(cid))).count();
                if self.composer.as_ref().is_some_and(|k| k.busy == Some("Sending…") || uploads_not_in_recovery(k))
                    || self.dock.slots.iter().any(|s| uploads_not_in_recovery(&s.comp)) {
                    self.status = "Wait for the message or file uploads to finish before quitting.".as_warning()
                        .with_action(super::status::StatusAction::ReviewQuitDraft(draft));
                } else if self.persist_quit_drafts() {
                    self.prepare_to_quit(cx);
                    return self.exit_counting(cx, true);
                } else {
                    self.status = crate::recovery::WRITE_FAILED.as_error().with_action(super::status::StatusAction::ReviewQuitDraft(draft));
                }
            }
        }
        cx.request_redraw_all();
    }

    pub(super) fn discard_quit_draft(&mut self, cx: &mut Cx<'_, Msg>, draft: crate::parked::QuitDraft) {
        match draft {
            crate::parked::QuitDraft::Open(gen) if self.composer.as_ref().is_some_and(|k| k.gen == gen) => {
                self.discard_open_draft(cx, true);
            }
            crate::parked::QuitDraft::Parked(id) => if self.discard_parked_draft(id) { self.quit(cx); },
            _ => {}
        }
    }

    /// Used only by the affirmative answer to the quit-without-saving dialog.
    pub(super) fn quit_without_saving(&mut self, cx: &mut Cx<'_, Msg>) {
        self.prepare_to_quit(cx);
        self.exit_counting(cx, false);
    }

    #[cfg(unix)]
    pub(crate) fn quit_for_update(&mut self, cx: &mut Cx<'_, Msg>) {
        self.quit_after_update(cx);
    }

    /// Quitting and the composer is gone (saved, or nothing to keep) and every parked draft is on
    /// the server: quit now.
    pub(super) fn quit_when_done(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.comp.quitting && crate::parked::quit_ready(self.composer.is_some(), self.dock.unsaved()) { self.exit_counting(cx, true); }
    }

    /// Stay after a failed or slow save and offer an explicit confirmation for discarding changes.
    pub(super) fn quit_refused(&mut self, cx: &mut Cx<'_, Msg>, why: &str) {
        if let Some(draft) = self.quit_blocked_draft() { return self.quit_draft_refused(cx, draft); }
        self.stop_quit();
        self.status = format!("{why}.").as_warning().with_action(super::status::StatusAction::QuitWithoutSaving);
        self.show_main(cx);
        cx.request_redraw_all();
    }

    fn stop_quit(&mut self) {
        #[cfg(unix)]
        crate::updater::cancel_restart();
        self.comp.quitting = false;
        self.timers.cancel(Timer::QuitWait);
    }

    pub(super) fn quit_wait_tick(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.comp.quitting { self.quit_refused(cx, "Saving or sending takes too long"); }
    }

    // ---------------- drawing and automation ----------------

    pub(super) fn draw_composer(&mut self, p: &mut Painter, area: Rect, focused: bool, hc: bool, compact: bool) -> Option<Rect> {
        let cols = self.col;
        let m = self.m;
        let now = match self.focus.focused() { Some(Fid::Comp(p)) => Some(p), _ => None };
        let look = composer::Look {
            focus: now,
            ring: self.focus.focused().is_some_and(|id| self.focus.ring_visible(id)),
            hover: match self.hover { Some(Target::Comp(p)) => Some(p), _ => None },
            pressed: match self.pressed { Some(Target::Comp(p)) => Some(p), _ => None },
            // the Files picker over the composer has the keyboard
            caret_on: focused && self.files.picker.is_none(),
            high_contrast: hc,
            popped_out: false,
            compact,
        };
        let live = matches!(self.session, Session::Live { .. });
        let pending = self.comp.ids_pending.is_some();
        let failed = self.comp.ids_error.clone();
        let k = self.composer.as_mut()?;
        k.ids_note = match () {
            _ if pending || !live => "Loading\u{2026}".into(),
            _ if failed.is_some() => format!("Could not read your sending addresses: {}", failed.unwrap_or_default()),
            _ => "No sending address is set up for this account (Settings, Account).".into(),
        };
        k.check_armed();
        // the keyboard left a recipient field: what is typed there becomes a chip
        if k.last_focus != now {
            if k.last_focus == Some(CPart::Body) || now == Some(CPart::Body) { k.seal_body_edit(); }
            if let Some(CPart::Field(f)) = k.last_focus { k.blur(f); }
            k.last_focus = now;
        }
        k.known_domains = self.comp.known_domains.clone();
        composer::draw(p, &cols, &m, area, k, &look)
    }

    /// The automation channel's `composer ...` commands.
    pub(super) fn compose_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        let (verb, arg) = rest.split_once(' ').unwrap_or((rest, ""));
        let fld = |s: &str| match s { "to" => Some(Fld::To), "cc" => Some(Fld::Cc), "bcc" => Some(Fld::Bcc), "subject" => Some(Fld::Subject), _ => None };
        match verb {
            "new" => { self.compose_new(cx, arg, "", "", "", ""); "ok".into() }
            "editor" if self.demo && matches!(arg, "rich" | "plain") => {
                let Some(c) = self.composer.as_ref() else { return "error no composer".into(); };
                let editor = if c.rich_body_active() { "rich" } else { "plain" };
                if arg == editor { format!("ok {editor}") } else { format!("error expected {arg} composer, got {editor}") }
            }
            "ai-menu" if self.demo && demo::mockups() => {
                let Some(c) = self.composer.as_mut() else { return "error no composer".into() };
                c.writing_enabled = true;
                let rect = c.parts_rect(CPart::Body);
                c.configure_body_menu(None);
                c.body.open_context_menu_at((rect.x + 183.0, rect.y + 55.0));
                self.focus.focus(Fid::Comp(CPart::Body));
                cx.request_redraw_all();
                "ok".into()
            }
            "ai" if self.demo && demo::mockups() => {
                let entry = match arg {
                    "improve" => writing::Entry::Rewrite("improve"),
                    "translate" => writing::Entry::Translate,
                    _ => writing::Entry::Open,
                };
                self.open_writing(cx, entry, true);
                if self.composer.as_ref().is_some_and(|c| c.writing.is_some()) { "ok".into() } else { "error no writing popup".into() }
            }
            "state" => {
                let Some(k) = self.composer.as_ref() else { return serde_json::json!({"open": false, "status": self.status, "undo": self.undo.is_some(), "undo_link": self.undo_offered()}).to_string() };
                let delivery = serde_json::json!({
                    "read_receipt": k.read_receipt, "request_dsn": k.request_dsn, "file_in": k.file_in,
                });
                let mut state = serde_json::json!({
                    "open": true, "title": k.title, "of": k.of,
                    "from": compose::from_list().get(k.from_index), "to": k.text(Fld::To), "cc": k.text(Fld::Cc), "bcc": k.text(Fld::Bcc),
                    "chips": ([Fld::To, Fld::Cc, Fld::Bcc]).map(|f| k.chips(f).iter().map(|c| format!("{}{}{}", c.label, if c.kind == 2 { " (invalid)" } else if k.external(c) { " (external)" } else { "" }, if c.selected { " *" } else { "" })).collect::<Vec<_>>()),
                    "typed": [k.input(Fld::To), k.input(Fld::Cc), k.input(Fld::Bcc)],
                    "suggestions": k.sugg.as_ref().map(|s| s.list.iter().map(|x| crate::chips::suggestion_row(x).name).collect::<Vec<_>>()),
                    "highlight": k.highlight(),
                    "find": k.find.as_ref().map(|f| f.0.text().to_string()), "found": k.find_label(),
                    "selection": k.body.selected_text(), "rich_body": k.rich_body_active(),
                    "formatting": k.format_editor().map(|editor| {
                        let marks = editor.current_marks();
                        serde_json::json!({"style": crate::ui::composer_format::style_label(editor), "bold": marks.bold,
                            "italic": marks.italic, "underline": marks.underline, "strike": marks.strike, "code": marks.code,
                            "link": editor.current_link()})
                    }),
                    "suggestion": k.ghost_shown().map(|g| serde_json::json!({"insert": g.insert, "announce": g.announce()})),
                    "subject": k.text(Fld::Subject), "body": k.body.text(),
                    "note": k.recipient_error(Fld::To).as_deref().unwrap_or(if k.note.is_empty() { &k.save_note } else { &k.note }),
                    "recipient_error": ([Fld::To, Fld::Cc, Fld::Bcc]).into_iter().find_map(|field| k.recipient_error(field)),
                    "save_note": k.save_note, "busy": k.busy, "recipient_required": k.recipient_required,
                    "from_override": k.from_override, "from_error": k.over_error, "copy_notice": k.copy_notice,
                    "delivery": delivery,
                    "dialog": k.dialog.as_ref().map(Dialog::title).or(k.link_dialog.as_ref().map(|_| "Link")),
                    "time_list": k.dialog.as_ref().is_some_and(Dialog::time_list_open),
                    "custom_time": k.dialog.as_ref().and_then(Dialog::custom_time), "priority": k.priority,
                    "quote": k.quote.as_ref().map(|q| serde_json::json!({"open": q.open, "pill": q.foldable()})),
                    "attachments": compose::attachment_rows().iter().map(|a| a.0.clone()).collect::<Vec<_>>(),
                    "draft_saved": crate::autosave::is_saved(compose::content_key(&k.saved_form())),
                    "focus": format!("{:?}", self.focus.focused()),
                    "missing": k.missing, "gen": k.gen,
                    "warn": k.warn.as_ref().map(|w| format!("{:?}", w.kind)),
                    "writing": k.writing.is_some(),
                    "writing_popover": self.comp.writing_pop.is_some(),
                });
                state["source_row_id"] = serde_json::json!(k.source_row_id);
                state["popout"] = serde_json::json!(self.composer_popped_out());
                state["popout_focus"] = serde_json::json!(self.popout.as_ref().map(|p| format!("{:?}", p.focus)));
                state["focus"] = serde_json::json!(self.focus.focused().map(|f| format!("{f:?}")));
                state["selected_text"] = serde_json::json!(k.body.selected_text());
                state["att_count"] = serde_json::json!(compose::attachment_rows().len());
                state["to_chips"] = serde_json::json!(crate::recipients::split_recipients(&k.recip[Fld::To as usize], ",").len());
                state["sugg_open"] = serde_json::json!(k.sugg.is_some());
                state["main_closed"] = serde_json::json!(self.main_closed_while_popout);
                state["send_rect"] = serde_json::json!(k.rect(CPart::Send).map(|r| serde_json::json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h})));
                state["popout_rect"] = serde_json::json!(k.rect(CPart::PopOut).map(|r| serde_json::json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h})));
                if self.demo && crate::automation::enabled() {
                    state["layout"] = k.layout_state();
                    state["layout"]["folder_strip_width"] = self.frame(cx).side.w.into();
                    state["layout"]["popout_size"] = serde_json::json!(self.popout.as_ref().map(|p| p.size));
                    let rect = |r: Rect| serde_json::json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h});
                    state["body_rect"] = state["layout"]["body"].clone();
                    state["style_rect"] = serde_json::json!(k.rect(CPart::Format(Format::Style)).map(rect));
                    state["image_controls"] = serde_json::json!(k.image_parts().filter_map(|(part, r)| {
                        use composer::ImageAction;
                        let CPart::BodyImage(i, action) = part else { return None; };
                        let action = match action {
                            ImageAction::Preview => "Picture",
                            ImageAction::Size(size) => size.label(),
                            ImageAction::Remove => "Remove",
                        };
                        Some(serde_json::json!({"block": i, "action": action, "rect": rect(r)}))
                    }).collect::<Vec<_>>());
                    if let Some(menu) = self.menu.as_ref().map(|menu| menu.root()) {
                        state["layout"]["menu_rows"] = serde_json::json!(menu.items.iter().map(|item| &item.label).collect::<Vec<_>>());
                        // the row the keyboard or the pointer lit (Enter chooses it)
                        state["layout"]["menu_lit"] = serde_json::json!(menu.hover.and_then(|i| menu.items.get(i)).map(|item| &item.label));
                        state["style_menu"] = serde_json::json!(menu.items.iter().enumerate()
                            .filter(|(_, item)| matches!(item.id, Pick::ComposeFormat(_)))
                            .map(|(i, item)| serde_json::json!({
                                "label": item.label, "checked": item.checked, "rect": rect(menu.row_rect(i)),
                            })).collect::<Vec<_>>());
                    }
                }
                state.to_string()
            }
            // the answered message's attachments could not be copied in (as `carry_answered` marks
            // it when a copy fails): `composer missing <why>`
            "missing" => {
                let Some(k) = self.composer.as_mut() else { return "no composer".into() };
                k.missing = Some(if arg.is_empty() { "plan.pdf: the other account did not answer".to_string() } else { arg.to_string() });
                "ok".into()
            }
            "fixture-missing-file" if self.demo => {
                let Some(k) = self.composer.as_mut() else { return "no composer".into() };
                k.missing_files = vec![(arg.to_string(), 1000)];
                k.missing = crate::recovery::attachment_warning(&k.missing_files);
                "ok".into()
            }
            // park the open composer (a chip at the foot of the mail view), resume chip `n` (0 first)
            "popout" => {
                if self.composer.is_none() { return "no composer".into(); }
                if !composer::popout_supported() { return "popout not supported".into(); }
                self.pop_out_composer(cx);
                if self.composer_popped_out() { "ok".into() } else { format!("error {}", self.status) }
            }
            "putback" => {
                if !self.composer_popped_out() { return "not popped out".into(); }
                self.put_back_composer(cx);
                "ok".into()
            }
            "popout-click" if self.demo && crate::automation::enabled() => {
                let mut parts = arg.split_whitespace();
                let (Some(x), Some(y)) = (parts.next().and_then(|s| s.parse::<f32>().ok()), parts.next().and_then(|s| s.parse::<f32>().ok())) else {
                    return "usage: composer popout-click <x> <y>".into();
                };
                self.popout_event(cx, Event::PointerMove { x, y });
                self.popout_event(cx, Event::Press { x, y, button: Button::Left, clicks: 1 });
                self.popout_event(cx, Event::Release { x, y, button: Button::Left });
                "ok".into()
            }
            "popout-screenshot" if self.demo && crate::automation::enabled() => {
                self.screenshot_popout(cx, arg).map_or_else(|err| format!("error {err}"), |()| "ok".into())
            }
            #[cfg(windows)]
            "popout-resize" if self.demo && crate::automation::enabled() && self.composer_popped_out() => {
                let Some((w, h)) = arg.split_once(' ').and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))) else {
                    return "usage: composer popout-resize W H".into();
                };
                if !(520..=1920).contains(&w) || !(480..=1080).contains(&h) { return "error invalid compose size".into(); }
                if self.resize_popout_for_automation(cx, w, h) { "ok".into() } else { "error resize compose window".into() }
            }
            // `popout-native-move [X Y]`: a native WM_MOUSEMOVE to the popout at X Y, or with none
            // where the screen's pointer rests (as Windows sends when a window opens or closes
            // under it); a repeat at the last place is dropped
            #[cfg(windows)]
            "popout-native-move" if self.demo && crate::automation::enabled() && self.composer_popped_out() => {
                let parts: Vec<f32> = arg.split_whitespace().filter_map(|s| s.parse().ok()).collect();
                let at = match (arg.split_whitespace().count(), parts.as_slice()) {
                    (0, _) => None,
                    (2, &[x, y]) => Some((x, y)),
                    _ => return "usage: composer popout-native-move [X Y]".into(),
                };
                if self.native_move_popout_for_automation(cx, at) { "ok".into() } else { "error no popout window".into() }
            }
            "popout-key" if self.demo && crate::automation::enabled() => {
                let Some(chord) = mdshared_ui::keys::parse(arg) else { return "error unknown key".into(); };
                let text = match chord.key { KeyName::Char(c) => Some(c.to_string()), _ => None };
                self.popout_event(cx, Event::Key(KeyPress { name: Some(chord.key), mods: chord.mods, text, repeat: false }));
                "ok".into()
            }
            "popout-close" if self.demo && crate::automation::enabled() => {
                self.popout_event(cx, Event::CloseRequested);
                "ok".into()
            }
            "popout-drop" if self.demo && crate::automation::enabled() => {
                let gen = self.composer.as_ref().map(|k| k.gen);
                match self.popout_files_dropped(cx, gen, None, vec![PathBuf::from(arg.trim())]) {
                    None => "ok".into(),
                    Some(note) => format!("refused: {note}"),
                }
            }
            "popout-drop-at" if self.demo && crate::automation::enabled() => {
                let mut args = arg.splitn(3, ' ');
                let (Some(x), Some(y), Some(path)) = (args.next().and_then(|n| n.parse::<f32>().ok()),
                    args.next().and_then(|n| n.parse::<f32>().ok()), args.next()) else {
                    return "usage: composer popout-drop-at X Y PATH".into();
                };
                let gen = self.composer.as_ref().map(|k| k.gen);
                self.popout_files_dropped(cx, gen, Some((x, y)), vec![PathBuf::from(path)]).map_or("ok", |s| s).into()
            }
            "popout-drop-gen" if self.demo && crate::automation::enabled() => {
                let Some((g, p)) = arg.split_once(' ') else { return "usage: composer popout-drop-gen <gen> <path>".into() };
                let Ok(gen) = g.parse::<u64>() else { return "bad gen".into() };
                match self.popout_files_dropped(cx, Some(gen), None, vec![PathBuf::from(p.trim())]) {
                    None => "ok".into(),
                    Some(note) => format!("refused: {note}"),
                }
            }
            "select-body" if self.demo && crate::automation::enabled() => {
                let Some(k) = self.composer.as_mut() else { return "no composer".into() };
                let Some((a, b)) = arg.split_once(' ') else { return "usage: composer select-body <start> <end>".into() };
                let (Ok(s), Ok(e)) = (a.parse::<usize>(), b.parse::<usize>()) else { return "bad range".into() };
                if !k.select_body_range(s, e) { return "error invalid body range".into(); }
                self.mark_popout_dirty();
                self.paint_popout_now(cx);
                cx.request_redraw_all();
                "ok".into()
            }
            "insert-body" if self.demo && crate::automation::enabled() => {
                let Some(k) = self.composer.as_mut() else { return "no composer".into() };
                k.insert_body_text(arg);
                k.body_dirty = true;
                cx.request_redraw_all();
                "ok".into()
            }
            // paste-file PATH: a saved "HTML Format" copy goes into the body as a paste would put it
            // there; copy-file PATH: writes the HTML a copy of the selection makes. Neither touches the clipboard.
            "paste-file" if self.demo && crate::automation::enabled() => {
                let raw = match std::fs::read(arg.trim()) { Ok(raw) => raw, Err(error) => return format!("error {error}") };
                let Some(k) = self.composer.as_mut() else { return "no composer".into() };
                let result = k.paste_clipboard_bytes(&raw);
                k.body_dirty = true;
                cx.request_redraw_all();
                result.into()
            }
            "copy-file" if self.demo && crate::automation::enabled() => {
                let Some(html) = self.composer.as_ref().and_then(|k| k.copied_html()) else { return "error nothing selected".into() };
                match std::fs::write(arg.trim(), html) { Ok(()) => "ok".into(), Err(error) => format!("error {error}") }
            }
            "focus-part" if self.demo && crate::automation::enabled() => {
                let part = match arg.trim() {
                    "body" => CPart::Body,
                    "to" => CPart::Field(Fld::To),
                    "subject" => CPart::Field(Fld::Subject),
                    "popout" => CPart::PopOut,
                    _ => return format!("unknown part {arg}"),
                };
                if let Some(k) = self.composer.as_mut() { k.remember_editable_focus(part); }
                if let Some(p) = self.popout.as_mut() {
                    p.focus = super::compose_win::PopoutFocus::Shell(Fid::Comp(part));
                } else {
                    self.focus.focus(Fid::Comp(part));
                }
                "ok".into()
            }
            "autosave-hold" if self.demo && crate::automation::enabled() => {
                if self.composer.is_none() { return "no composer".into(); }
                let _ = crate::autosave::begin();
                "ok".into()
            }
            "autosave-finish" if self.demo && crate::automation::enabled() => {
                let Some(k) = self.composer.as_ref() else { return "no composer".into() };
                let gen = k.gen;
                let key = compose::content_key(&k.saved_form());
                self.saved(cx, gen, key, Ok("demo-draft-held".into()), false);
                "ok".into()
            }
            "queue-schedule" if self.demo && crate::automation::enabled() => {
                let at = arg.trim().parse::<i64>().unwrap_or_else(|_| chrono::Utc::now().timestamp_millis() + 3_600_000);
                self.compose_send(cx, Some(at));
                format!("ok {at}")
            }
            "popout-text" if self.demo && crate::automation::enabled() => {
                self.popout_event(cx, Event::Text(arg.to_string()));
                "ok".into()
            }
            "send-warning" if self.demo && crate::automation::enabled() => {
                self.demo_out.send_warning = (!arg.is_empty()).then(|| arg.to_string());
                "ok".into()
            }
            "park" => if self.park(cx) { format!("ok parked {}", self.dock.slots.len()) } else { format!("not parked: {}", self.status) },
            "fixture-parked-upload" if self.demo => {
                let Some(slot) = self.dock.slots.first() else { return "error no parked draft".into() };
                let gen = slot.comp.gen;
                match arg {
                    "start" => self.dock.upload_started(gen),
                    "fail" if self.comp.quitting && self.dock.uploading(gen) > 0 => {
                        self.attachments_landed(cx, gen, Vec::new(), Some("fixture.mkv (upload failed)".into()));
                        if self.comp.quitting { return "error quit was not refused".into(); }
                    }
                    _ => return "error unexpected parked upload state".into(),
                }
                "ok".into()
            }
            "hold-park-save" if self.demo && crate::automation::enabled() => match arg {
                "on" => { self.demo_out.hold_park_save = true; "ok".into() }
                "off" => { self.resume_demo_park_saves(cx); "ok".into() }
                _ => "usage: composer hold-park-save on|off".into(),
            },
            "resume" => {
                let n = arg.parse::<usize>().unwrap_or(0);
                let Some(id) = self.dock.slots.get(n).map(|s| s.id) else { return format!("no chip {n}") };
                self.resume(cx, id);
                "ok".into()
            }
            "set" => {
                let (f, text) = arg.split_once(' ').unwrap_or((arg, ""));
                let Some(k) = self.composer.as_mut() else { return "no composer".into() };
                if f == "body" {
                    k.set_body_text(&text.replace("\\n", "\n"));
                    k.track_quote();
                    k.body_dirty = true;
                    cx.request_redraw_all();
                    return "ok".into();
                }
                let Some(f) = fld(f) else { return format!("no field {f}") };
                k.reveal_field(f);
                k.set_text(f, text);
                cx.request_redraw_all();
                "ok".into()
            }
            // what typing leaves in a recipient field (suggestions, a separator, a pasted list)
            "type" => {
                let (f, text) = arg.split_once(' ').unwrap_or((arg, ""));
                let src = self.comp.rcpt.clone();
                let Some(k) = self.composer.as_mut() else { return "no composer".into() };
                if f == "body" {
                    // typed at the caret as keys do (`\s` a space, `\n` a new line: the channel
                    // trims), the greeting or sign-off suggestion made again
                    if k.insert_body_text(&text.replace("\\s", " ").replace("\\n", "\n")) { k.body_dirty = true; k.track_quote(); }
                    self.focus.focus(Fid::Comp(CPart::Body));
                    self.ghost_refresh();
                    cx.request_redraw_all();
                    return "ok".into();
                }
                let Some(f) = fld(f) else { return format!("no field {f}") };
                k.reveal_field(f);
                k.fields[f as usize].0.field_mut().set_text(text);
                k.recip_edited(f, src.as_deref());
                self.focus.focus(Fid::Comp(CPart::Field(f)));
                cx.request_redraw_all();
                "ok".into()
            }
            "pick" => {
                let src = self.comp.rcpt.clone();
                let Some(k) = self.composer.as_mut() else { return "no composer".into() };
                let i = arg.parse::<usize>().ok().unwrap_or_else(|| k.highlight().max(0) as usize);
                let r = k.take_sugg(i, src.as_deref());
                cx.request_redraw_all();
                if r { "ok".into() } else { "no suggestion".into() }
            }
            "backspace" => {
                let Some(f) = fld(arg) else { return format!("no field {arg}") };
                let Some(k) = self.composer.as_mut() else { return "no composer".into() };
                let r = k.backspace(f);
                cx.request_redraw_all();
                r.to_string()
            }
            "blur" => {
                self.focus.focus(Fid::Comp(CPart::Body));
                cx.request_redraw_all();
                "ok".into()
            }
            "find" => {
                let Some(k) = self.composer.as_mut() else { return "no composer".into() };
                match arg {
                    "next" | "prev" => k.find_step(arg == "next"),
                    "close" => k.close_find(),
                    q => {
                        k.open_find();
                        if let Some((ff, _)) = k.find.as_mut() { ff.field_mut().set_text(q); }
                        k.find_edited();
                        self.focus.focus(Fid::Comp(CPart::Find));
                    }
                }
                cx.request_redraw_all();
                "ok".into()
            }
            "inline-draft-demo" if self.demo => {
                let cid = "draft-image@example.test";
                let png = include_bytes!("../../../packaging/icons/mdmail-128.png");
                let message = serde_json::json!({
                    "id": "demo-cid-draft",
                    "from": [{"name": "Robin Ashgrove", "email": "robin@example.com"}],
                    "to": [{"name": "Ada Fernwood", "email": "ada.fernwood@example.com"}],
                    "subject": "Inline image preview",
                    "headers": [{"name": "Importance", "value": "high"}],
                    "htmlBody": [{"partId": "h", "type": "text/html"}],
                    "bodyValues": {"h": {"value": format!("<p>Here is the draft image.</p><img src=\"cid:{cid}\"><p>Thanks, Robin</p>")}},
                    "attachments": [{"cid": cid, "blobId": "demo-png", "size": png.len(), "name": "mdmail.png", "type": "image/png"}],
                });
                self.compose_draft(cx, &message);
                if let Some((k, bitmap)) = self.composer.as_mut().zip(inline_thumbnail(png)) {
                    if k.rich_body_active() { k.set_inline_preview_bytes(cid, png.to_vec()); }
                    else { k.set_inline_preview(cid, bitmap); }
                }
                cx.request_redraw_all();
                "ok".into()
            }
            "fixture-signatures" if self.demo => {
                let (login, base) = self.compose_login();
                let reply = compose::ReplyFrom::default();
                let ids = [
                    serde_json::json!({"id":"personal", "name":"Robin Ashgrove", "email":login, "textSignature":"Personal sign-off"}),
                    serde_json::json!({"id":"work", "name":"Robin at work", "email":"robin@work.example", "textSignature":"Work sign-off"}),
                ];
                self.identities_loaded(cx, &login, &base, &ids, &reply);
                cx.request_redraw_all();
                "ok".into()
            }
            "schedule-focus" if self.demo => { self.focus.focus(Fid::Comp(CPart::Schedule)); "ok".into() }
            "schedule-dialog" => { self.composer_act(cx, CPart::Schedule); "ok".into() }
            "templates" => { self.composer_act(cx, CPart::Templates); "ok".into() }
            "proofread" => {
                let part = match arg { "next" => CPart::SpellingNext, "prev" => CPart::SpellingPrev, _ => CPart::Proofread };
                self.composer_act(cx, part);
                "ok".into()
            }
            // schedule send: the preset `arg` (its index in the menu)
            "schedule" => {
                let rows = crate::schedule::preset_rows(chrono::Local::now(), false);
                let Some(row) = arg.parse::<usize>().ok().and_then(|i| rows.get(i)) else {
                    return serde_json::json!(rows.iter().map(|r| format!("{}: {}", r.0, r.1)).collect::<Vec<_>>()).to_string();
                };
                self.compose_send(cx, Some(row.2.timestamp_millis()));
                "ok".into()
            }
            "send" => { self.composer_act(cx, CPart::Send); "ok".into() }
            // the send warnings dialog: its state, or back|send|dont
            "warn" => {
                let Some(k) = self.composer.as_ref() else { return "no composer".into() };
                let Some(w) = k.warn.as_ref() else { return "no warning".into() };
                match arg {
                    "" | "state" => serde_json::json!({
                        "kind": format!("{:?}", w.kind), "title": w.title, "msg": w.msg, "dont": w.dont,
                        "scroll": w.scroll, "scroll_max": w.scroll_max,
                        "scrollbar": w.detail_scrollbar().map(|(track, thumb)| [[track.x, track.y, track.w, track.h], [thumb.x, thumb.y, thumb.w, thumb.h]]),
                    }).to_string(),
                    "back" => { self.composer_act(cx, CPart::WarnBack); "ok".into() }
                    "send" => { self.composer_act(cx, CPart::WarnSend); "ok".into() }
                    "dont" => { self.composer_act(cx, CPart::WarnDont); "ok".into() }
                    _ => format!("error warn {arg}"),
                }
            }
            // a setting the checks before sending read (the demo's settings page does not save):
            // `composer pref attachmentReminderEnabled on`
            "pref" => {
                let (key, on) = arg.split_once(' ').unwrap_or((arg, "on"));
                if !self.demo { return "error pref: demo only".into(); }
                if key.is_empty() { return "usage: composer pref KEY on|off".into(); }
                crate::settings::set_pref(key, serde_json::Value::Bool(on == "on"));
                "ok".into()
            }
            "from" => { self.composer_act(cx, CPart::From); "ok".into() }
            // the From menu's identity `N`, as a click on it would choose it (the live checks)
            "from-pick" => match arg.parse::<usize>() {
                Ok(i) => { self.compose_from(cx, i); format!("ok {}", compose::from_list().get(i).cloned().unwrap_or_default()) }
                Err(_) => "usage: composer from-pick N".into(),
            },
            "override" => {
                let Some(k) = self.composer.as_mut() else { return "no composer".into() };
                if arg.is_empty() { k.open_override(); cx.request_redraw_all(); return "ok".into(); }
                let (name, addr) = arg.rsplit_once(' ').unwrap_or(("", arg));
                k.open_override();
                if let Some(ov) = k.over.as_mut() { ov[0].0.field_mut().set_text(name); ov[1].0.field_mut().set_text(addr); }
                let ok = k.commit_override();
                cx.request_redraw_all();
                if ok { "ok".into() } else { k.over_error.clone().unwrap_or_default() }
            }
"close" => { self.composer_act(cx, CPart::Close); "ok".into() }
            // the pill under a reply's body: shows or hides the trimmed quoted original
            "quote" => {
                if !self.composer.as_ref().is_some_and(|k| k.quote_pill()) { return "no quote".into(); }
                self.composer_act(cx, CPart::Quote);
                cx.request_redraw_all();
                "ok".into()
            }
            // what would be sent now: the text and the HTML part
            "outgoing" => {
                let Some(k) = self.composer.as_mut() else { return "no composer".into() };
                k.sync_body();
                let o = compose::outgoing(&k.saved_form());
                serde_json::json!({"text": o.text, "html": o.html, "inline": o.inline.len(), "answering": o.answering}).to_string()
            }
            "draft-wire" if self.demo => {
                let Some(k) = self.composer.as_mut() else { return "no composer".into() };
                k.sync_body();
                let out = compose::outgoing(&k.saved_form());
                let sender = self.me().into_iter().next().unwrap_or_default();
                let identity = serde_json::json!({"email": sender});
                jmap::build_email_object(&out, &identity, "drafts", true, &sender)
                    .map(|draft| draft.to_string()).unwrap_or_else(|err| format!("error draft-wire: {err}"))
            }
            "discard" => { self.composer_act(cx, CPart::Discard); "ok".into() }
            "remove-file" if self.demo => match arg.parse::<u16>() {
                Ok(row) => { self.composer_act(cx, CPart::AttRemove(row)); "ok".into() }
                Err(_) => "usage: composer remove-file ROW".into(),
            },
            "attach" => { self.composer_act(cx, CPart::Attach); "ok".into() }
            // a demo attachment by name and size in KB (the demo only: nothing is read or uploaded)
            "attachdemo" => {
                if !self.demo { return "no demo session".into(); }
                let (name, kb) = arg.rsplit_once(' ').unwrap_or((arg, "1"));
                compose::add_attachments(vec![crate::jmap::Attachment {
                    blob_id: "demo".into(), name: name.into(), mime: compose::mime_for(name).into(),
                    size: kb.parse::<usize>().unwrap_or(1) * 1000,
                }]);
                if let Some(k) = self.composer.as_mut() { k.retain_draft(); }
                cx.request_redraw_all();
                "ok".into()
            }
            "fromfiles" => { self.composer_act(cx, CPart::FromFiles); "ok".into() }
            "save" => { self.compose_save(cx, false); "ok".into() }
            "undo" => if self.undo_send(cx) { "ok".into() } else { "nothing to undo".into() },
            "retry-undo" => {
                if let Some(key) = arg.parse().ok().or_else(|| self.comp.undo_retry.keys().copied().max()) {
                    self.retry_undo_send(cx, key);
                }
                "ok".into()
            },
            "retry-visible" if self.demo => serde_json::json!(self.visible_send_retry()).to_string(),
            "undo-retries" if self.demo => {
                let mut keys = self.comp.undo_retry.keys().copied().collect::<Vec<_>>();
                keys.sort_unstable();
                serde_json::json!(keys).to_string()
            },
            "fail-undo-restore" if self.demo => { self.demo_out.fail_undo_restore = true; "ok".into() },
            "unconfirmed-send" if self.demo => { self.demo_out.unconfirmed_send = true; "ok".into() },
            "fail-send-recovery" if self.demo => { self.demo_out.fail_send_recovery = true; "ok".into() },
            "fail-forward" if self.demo => { self.demo_out.fail_forward = true; "ok".into() },
            "allow-send-recovery" if self.demo => { self.demo_out.fail_send_recovery = false; "ok".into() },
            "outbox" => serde_json::json!({"sent": self.demo_out.sent, "accepted": self.demo_out.accepted, "drafts": self.demo_out.drafts, "content": self.demo_out.sent_content}).to_string(),
            _ => "usage: composer new [TO] | state | set to|cc|bcc|subject|body TEXT | type to|cc|bcc TEXT | pick [N] | backspace FIELD | blur | find TEXT|next|prev|close | schedule [N] | send | save | close | discard | attach | quote | outgoing | undo | outbox".into(),
        }
    }
}

const RESEND_FAILED: &str = "Could not send another copy:";

fn resend_error(error: String) -> String {
    if error.starts_with("The earlier version was sent.") || error == crate::mail_operations::SEND_UNCONFIRMED
        || error == crate::jmap::SEND_RECHECK_FAILED {
        error
    } else {
        format!("{RESEND_FAILED} {error} Earlier delivery remains unconfirmed.")
    }
}

fn send_error_note(error: String) -> String {
    if error.starts_with("The earlier version was sent.") || error.starts_with(RESEND_FAILED)
        || error == crate::mail_operations::SEND_UNCONFIRMED || error == crate::jmap::SEND_RECHECK_FAILED {
        error
    } else {
        format!("Not sent: {error}")
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_composer_does_not_label_an_unconfirmed_submission_not_sent() {
        use crate::mail_operations::SEND_UNCONFIRMED;
        assert_eq!(super::send_error_note(SEND_UNCONFIRMED.into()), SEND_UNCONFIRMED);
        assert_eq!(super::send_error_note(super::resend_error(SEND_UNCONFIRMED.into())), SEND_UNCONFIRMED);
        use crate::jmap::SEND_RECHECK_FAILED;
        assert_eq!(super::send_error_note(super::resend_error(SEND_RECHECK_FAILED.into())), SEND_RECHECK_FAILED);
        let refused = super::send_error_note(super::resend_error("The server refused this request.".into()));
        assert!(refused.starts_with("Could not send another copy:"));
        assert!(refused.ends_with("Earlier delivery remains unconfirmed."));
        assert_eq!(super::send_error_note("The server rejected the recipient.".into()),
            "Not sent: The server rejected the recipient.");
    }

    use super::*;

    fn ids(list: &[(&str, &str)]) -> Vec<serde_json::Value> {
        list.iter().map(|(id, e)| serde_json::json!({"id": id, "name": "", "email": e, "textSignature": "", "htmlSignature": ""})).collect()
    }

    /// A parked or recovered draft keeps the identity it was written from by its address when
    /// the identities are read again: one inserted before it moves it, one removed lets the
    /// choice go with a note in the From row.
    #[test]
    fn a_chosen_from_survives_a_reload_by_address() {
        let reply = compose::ReplyFrom::default();
        compose::set_identities("nobody@login.test", "", &ids(&[("i1", "robin@example.com"), ("i2", "robin@work.example")]), &reply);
        let mut k = Composer::new("Reply", "", &compose::Opening::default());
        k.from_index = compose::identity_by("", "robin@work.example").unwrap();
        k.from_chosen = true;
        k.from_addr = "robin@work.example".into();
        // an identity inserted before it
        let (idx, _) = compose::set_identities("nobody@login.test", "", &ids(&[("i0", "new@example.com"), ("i1", "robin@example.com"), ("i2", "robin@work.example")]), &reply);
        keep_chosen_from(&mut k, idx);
        assert!(k.from_chosen);
        assert_eq!(compose::from_address(k.from_index as i32), "robin@work.example");
        assert!(k.from_note.is_none());
        // the identity removed: the choice goes, the reply's pick applies and the row says why
        let (idx, _) = compose::set_identities("nobody@login.test", "", &ids(&[("i1", "robin@example.com")]), &reply);
        keep_chosen_from(&mut k, idx);
        assert!(!k.from_chosen);
        assert_eq!(k.from_index, idx);
        assert!(k.from_note.as_deref().is_some_and(|n| n.contains("robin@work.example")));
        compose::clear_identities();
    }

    #[test]
    fn an_assistant_reply_draft_keeps_its_text_in_the_formatting_body() {
        let _rich = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        compose::reset();
        let m = serde_json::json!({"id": "m1", "subject": "Plans", "from": [{"name": "Ada", "email": "ada@example.org"}],
            "to": [{"email": "me@example.com"}], "receivedAt": "2026-03-02T09:00:00Z", "messageId": ["a@x"],
            "htmlBody": [{"partId": "1"}], "bodyValues": {"1": {"value": "<p>Lunch?</p>"}}});
        let o = compose::start(compose::ComposeKind::Reply, Some(&m), "me@example.com", &["me@example.com".to_string()]);
        let mut sh = Shell::new(true);
        sh.composer = Some(Composer::new("Reply", "m1", &o));
        assert!(sh.composer.as_ref().unwrap().rich_body_active());
        sh.put_assistant_text("Yes, one works.");
        let c = sh.composer.as_mut().unwrap();
        c.sync_body();
        let out = compose::outgoing(&c.form());
        assert!(out.text.starts_with("Yes, one works.
"), "{}", out.text);
        assert_eq!(out.html.unwrap().matches("Lunch?").count(), 1);
    }

    #[test]
    fn an_inline_reply_refuses_presses_on_the_list_the_folders_and_the_search() {
        let (list, grip, side, search) = (Rect::new(285.0, 40.0, 380.0, 760.0), Rect::new(663.0, 40.0, 6.0, 760.0), Rect::new(50.0, 40.0, 235.0, 760.0), Some(Rect::new(294.0, 5.0, 520.0, 30.0)));
        for at in [(400.0, 300.0), (100.0, 300.0), (500.0, 20.0)] {
            assert!(inline_blocks_press(at, list, grip, side, search), "{at:?}");
        }
        assert!(!inline_blocks_press((664.0, 300.0), list, grip, side, search), "the splitter still drags");
        assert!(!inline_blocks_press((900.0, 300.0), list, grip, side, search), "the reply itself");
    }

    #[test]
    fn an_inline_reply_refuses_list_keys_and_the_slash_outside_its_text() {
        let k = KeyName::Char('j');
        for f in [Fid::List, Fid::Tree, Fid::Search, Fid::ListHead(HeadPart::Refresh)] {
            assert!(inline_blocks_key(Some(f), &k), "{f:?}");
            assert!(inline_blocks_key(Some(f), &KeyName::Enter));
            assert!(inline_blocks_key(Some(f), &KeyName::Delete));
        }
        assert!(!inline_blocks_key(Some(Fid::Comp(CPart::Body)), &k));
        assert!(!inline_blocks_key(Some(Fid::Comp(CPart::Send)), &KeyName::Enter));
        assert!(inline_blocks_key(Some(Fid::Comp(CPart::Send)), &KeyName::Char('/')), "/ would take the keyboard to the search");
        assert!(!inline_blocks_key(Some(Fid::Comp(CPart::Body)), &KeyName::Char('/')), "typed in the reply");
    }

    fn chord(ch: char, ctrl: bool, shift: bool, alt: bool) -> KeyPress {
        KeyPress { name: Some(KeyName::Char(ch)), mods: Mods { ctrl, shift, alt, ..Mods::default() }, text: None, repeat: false }
    }

    /// Bulwark's composer list: Mod+Shift+C shows Cc and Mod+Shift+B shows Bcc. The window reads the
    /// key before the fields and the body (`composer_event`), so a plain body and the formatting
    /// body behave alike; the keys are the same with either capital or small letter.
    #[test]
    fn ctrl_shift_c_and_b_show_cc_and_bcc() {
        assert_eq!(show_cc_bcc_key(&chord('c', true, true, false)), Some(CPart::CcBcc));
        assert_eq!(show_cc_bcc_key(&chord('C', true, true, false)), Some(CPart::CcBcc));
        assert_eq!(show_cc_bcc_key(&chord('b', true, true, false)), Some(CPart::BccLink));
        assert_eq!(show_cc_bcc_key(&chord('B', true, true, false)), Some(CPart::BccLink));
        // not Ctrl+C (copy), Ctrl+B (bold), Ctrl+Shift+Alt+C, Shift+C (a capital typed)
        for key in [chord('c', true, false, false), chord('b', true, false, false), chord('c', true, true, true), chord('C', false, true, false), chord('x', true, true, false)] {
            assert_eq!(show_cc_bcc_key(&key), None);
        }
        // the formatting body's own chords never claim these two
        for key in [chord('c', true, true, false), chord('b', true, true, false)] {
            assert!(Format::shortcut(&key, false).is_none());
        }
        // what the keys do is what clicking "Cc" and "Bcc" does: show the row, focus its field
        let mut c = Composer::new("New", "", &compose::Opening::default());
        assert!(!c.show_cc);
        c.reveal_field(Fld::Cc);
        assert_eq!(c.shown_fields(), [Fld::To, Fld::Cc, Fld::Subject]);
        c.reveal_field(Fld::Bcc);
        assert_eq!(c.shown_fields(), Fld::ALL);
    }

    #[test]
    fn the_guard_stands_down_while_the_files_picker_is_open() {
        assert!(inline_guard_on(true, true, false));
        assert!(!inline_guard_on(true, true, true), "the picker covers the list");
        assert!(!inline_guard_on(true, false, false) && !inline_guard_on(false, true, false));
    }

    #[test]
    fn the_focus_order_of_an_inline_reply_leaves_out_the_list_the_folders_and_the_search() {
        for id in [Fid::List, Fid::Tree, Fid::Search, Fid::ListHead(HeadPart::Refresh)] { assert!(inline_skips(id), "{id:?}"); }
        for id in [Fid::Reader, Fid::Compose, Fid::Comp(CPart::Body), Fid::Comp(CPart::PopOut), Fid::Fold] { assert!(!inline_skips(id), "{id:?}"); }
        assert_eq!(INLINE_FIRST, "Wait for the reply to finish sending or saving.");
    }
}

fn draft_origin_key(client: &jmap::Client, id: &str) -> crate::assistant::tools::mail::MessageId {
    crate::assistant::tools::mail::MessageId { login:client.login_key().into(),
        account:client.account.clone(), id:crate::unified::real_id(id).into() }
}

#[cfg(test)]
#[test]
fn reopening_a_qualified_draft_looks_up_the_row_owners_origin() {
    use crate::assistant::{draft_origins, tools::mail::MessageId};
    let active = Arc::new(jmap::Client::fake("https://active-draft-reopen.test", "a", &[], |_| unreachable!()));
    let other = Arc::new(jmap::Client::fake("https://other-draft-reopen.test", "b", &[], |_| unreachable!()));
    let own = MessageId { login:"source-one".into(), account:"one".into(), id:"origin-a".into() };
    let foreign = MessageId { login:"source-two".into(), account:"two".into(), id:"origin-b".into() };
    for (client, origin) in [(&active, own), (&other, foreign.clone())] {
        draft_origins::prepare(client.login_key(), &client.account, "reopen-test", "d", &[origin]);
        draft_origins::bind(client.login_key(), &client.account, "reopen-test", "d", "same");
    }
    let row = crate::unified::row_id(other.login_key(), None, "same");
    let routed = super::reader_actions::route(&active, active.login_key(), &row, |_| Some(other.clone())).unwrap();
    assert_eq!(draft_origins::cached(&draft_origin_key(&routed, &row)), vec![foreign]);
}

#[cfg(test)]
mod after_send_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn review_earlier_read_requires_an_unscheduled_reply_and_the_preference() {
        let _prefs = settings::CacheScope::new();
        for on in [true, false] {
            settings::set_pref(jmap::MARK_READ_ON_REPLY, json!(on));
            assert_eq!(should_read_earlier(false, None), on);
            assert!(!should_read_earlier(false, Some(42)));
            assert!(!should_read_earlier(true, None));
            assert!(!should_read_earlier(true, Some(42)));
        }
    }

    #[test]
    fn review_earlier_reads_update_the_list_and_count_only_for_accepted_ids() {
        let _prefs = settings::CacheScope::new();
        let item = |id, at| json!({"id":id, "threadId":"t", "receivedAt":at, "mailboxIds":{"in":true}, "keywords":{}});
        let rows = vec![item("old", "2026-12-01T00:00:00Z"), item("refused", "2026-12-01T01:00:00Z"),
            item("parent", "2026-12-02T00:00:00Z"), item("newer", "2026-12-03T00:00:00Z")];
        let mut thread = rows.clone();
        // Counts include older messages beyond the loaded part of the list.
        thread.push(item("unloaded", "2026-11-30T20:00:00Z"));
        let client = Arc::new(jmap::Client::fake("https://earlier.test", "a", &[], move |calls| {
            match calls[0][0].as_str() {
                Some("Email/get") => Ok(vec![json!(["Email/get",{},"a"]), json!(["Thread/get",{},"b"]),
                    json!(["Email/get",{"list":thread},"c"])]),
                Some("Email/set") => {
                    let patches = &calls[0][1]["update"];
                    assert_eq!(patches.as_object().unwrap().len(), 3);
                    assert!(patches["old"]["keywords/$seen"] == true && patches["refused"]["keywords/$seen"] == true);
                    Ok(vec![json!(["Email/set",{"updated":{"old":null, "unloaded":null},"notUpdated":{"refused":{"type":"forbidden"}}},calls[0][2]])])
                }
                _ => panic!("unexpected call"),
            }
        }));
        let mut sh = Shell::new(true);
        sh.session = Session::Live { client: client.clone() };
        mail::install_mailboxes("a", "test", vec![json!({"id":"in", "totalEmails":5, "unreadEmails":5})]);
        mail::set_rows_for_test(false, rows);
        sh.mlist.rows = mail::list_rows();
        assert_eq!(sh.mlist.rows.iter().filter(|r| r.unread).count(), 4);
        let messages = client.read_earlier("parent", None).unwrap();
        let stale = Arc::new(jmap::Client::fake("https://other.test", "a", &[], |_| panic!("unexpected call")));
        assert!(!sh.apply_earlier_reads(&stale, "parent", &messages));
        assert_eq!(mail::mailboxes()[0]["unreadEmails"], 5);
        assert!(sh.apply_earlier_reads(&client, "parent", &messages));
        assert!(!sh.mlist.rows.iter().find(|r| r.id == "old").unwrap().unread);
        assert!(sh.mlist.rows.iter().filter(|r| r.id != "old").all(|r| r.unread));
        assert!(mail::email("old").unwrap()["keywords"]["$seen"] == true);
        assert_eq!(mail::mailboxes()[0]["unreadEmails"], 3);
    }

    /// Bulwark 1.22.2: File in folder files the reply too and moves the original; Archive after
    /// replying archives the original only while it is in the Inbox, and never with File in.
    #[test]
    fn file_in_and_archive_after_reply_patches() {
        assert!(Filing::plan(None, Some("f".into()), true).is_none(), "nothing answered");
        assert!(Filing::plan(Some("o".into()), None, false).is_none(), "nothing asked for");
        let filed = Filing::plan(Some("o".into()), Some("f/1".into()), true).unwrap();
        assert!(!filed.archive, "File in already moves the original");
        assert_eq!(filed.patches(Some("s"), Some("in"), Some("ar"), true), vec![
            ("s".to_string(), json!({"mailboxIds/f~11": true})),
            ("o".to_string(), json!({"mailboxIds": {"f/1": true}})),
        ]);
        assert_eq!(filed.patches(None, None, None, false).len(), 1, "no sent copy known: the original still moves");
        let archive = Filing::plan(Some("o".into()), None, true).unwrap();
        assert_eq!(archive.patches(None, Some("in"), Some("ar"), true), vec![("o".to_string(), json!({"mailboxIds/in": null, "mailboxIds/ar": true}))]);
        assert!(archive.patches(None, Some("in"), Some("ar"), false).is_empty(), "moved meanwhile: left where the user put it");
    }

    #[test]
    fn file_in_offers_folders_that_take_mail_and_are_not_system_bins() {
        let boxes = vec![json!({"id": "in", "role": "inbox"}), json!({"id": "dr", "role": "drafts"}), json!({"id": "se", "role": "sent"}),
            json!({"id": "tr", "role": "trash"}), json!({"id": "jk", "role": "junk"}), json!({"id": "w", "role": null}),
            json!({"id": "ro", "myRights": {"mayAddItems": false}})];
        let offered: Vec<_> = ["in", "dr", "se", "tr", "jk", "w", "ro", "gone"].into_iter().filter(|id| file_in_target(id, &boxes)).collect();
        assert_eq!(offered, ["in", "w"]);
        let _prefs = crate::settings::CacheScope::new();
        assert!(!crate::settings::default_bool(ARCHIVE_AFTER_REPLY), "Bulwark's default is off");
    }

    /// S1: when exiting while an undo-delayed reply with File in folder is still pending,
    /// `learn_style_on_exit` persists the filing via `schedule::remember_filing` so it survives
    /// exit and `reconcile_filing` applies it once the submission is final; an immediate
    /// `AfterSend::run()` is waited on by `drain_filing` before exit.
    #[test]
    fn exit_filing_persists_held_submission_and_drains_immediate_filing() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let filed_by_reconcile = Arc::new(AtomicBool::new(false));
        let flag = filed_by_reconcile.clone();
        let client = Arc::new(jmap::Client::fake(
            "https://s1-exit-filing.test",
            "acc-s1",
            &["urn:ietf:params:jmap:mail", "urn:ietf:params:jmap:submission"],
            move |calls| {
                let name = calls[0][0].as_str().unwrap_or("");
                match name {
                    "EmailSubmission/get" => Ok(vec![json!(["EmailSubmission/get", {
                        "list": [{
                            "id": "sub-s1",
                            "emailId": "sent-s1",
                            "undoStatus": "final",
                            "deliveryStatus": {"a@example.com": {"delivered": "yes"}}
                        }]
                    }, "g"])]),
                    "Email/set" => {
                        flag.store(true, Ordering::SeqCst);
                        let updated = calls[0][1]["update"].as_object().unwrap().keys()
                            .map(|k| (k.clone(), json!(null))).collect::<serde_json::Map<_, _>>();
                        Ok(vec![json!(["Email/set", {"updated": updated, "notUpdated": {}}, "u"])])
                    }
                    other => panic!("unexpected JMAP call: {other}"),
                }
            },
        ));
        let mut after = AfterSend::plan(Some("orig-s1".into()), Some("folder-s1".into()), false).unwrap();
        after.client = Some(client.clone());
        after.sent = Some("sent-s1".into());
        let body = Composer::new("Reply", "orig-s1", &compose::Opening::default()).undo_send_body();
        let sent = Sent {
            submission: "sub-s1".into(),
            retry_key: 1,
            until: Instant::now() + Duration::from_secs(10),
            title: "Reply".into(),
            of: "orig-s1".into(),
            source_row_id: None,
            fields: Default::default(),
            body,
            omitted_image_recovery: None,
            from_index: 0,
            priority: 0,
            classification: None,
            from_override: None,
            missing: None,
            missing_files: Vec::new(),
            read_receipt: false,
            request_dsn: false,
            recovered_html: false,
            recovered_keywords: Vec::new(),
            file_in: Some(("folder-s1".into(), "Projects".into())),
            disable_warnings: Vec::new(),
            state: compose::snapshot(),
            style: None,
            style_login: String::new(),
            names: Default::default(),
            after: Some(after),
            earlier: None,
            foreign_answered: None,
        };

        learn_style_on_exit(&sent);
        // S1a: persisted deadline is in milliseconds (matching scheduled_filing_tick).
        // Before the 10 s deadline elapses, reconcile_filing must leave the record pending.
        let before_deadline = chrono::Utc::now().timestamp_millis() + 1_000;
        let (changed_early, err_early) = crate::schedule::reconcile_filing(&client, before_deadline);
        assert!(err_early.is_none(), "early reconcile_filing error: {err_early:?}");
        assert!(!changed_early, "reconcile_filing must not fire before the ms deadline");
        assert!(!filed_by_reconcile.load(Ordering::SeqCst), "Email/set must not run before deadline");

        // After the deadline has elapsed, reconcile_filing must find the persisted record and
        // apply the Email/set filing update.
        let after_deadline = chrono::Utc::now().timestamp_millis() + 60_000;
        let (changed, err) = crate::schedule::reconcile_filing(&client, after_deadline);
        assert!(err.is_none(), "reconcile_filing error: {err:?}");
        assert!(changed, "persisted exit filing must be applied on reconcile after ms deadline");
        assert!(filed_by_reconcile.load(Ordering::SeqCst), "Email/set filing patch ran");

        // Also verify drain_filing waits for an immediate (delay == 0) AfterSend::run worker.
        let immediate_done = Arc::new(AtomicBool::new(false));
        let done_flag = immediate_done.clone();
        let immediate_client = Arc::new(jmap::Client::fake(
            "https://s1-immediate-filing.test",
            "acc-s1",
            &["urn:ietf:params:jmap:mail"],
            move |_| {
                std::thread::sleep(Duration::from_millis(80));
                done_flag.store(true, Ordering::SeqCst);
                Ok(vec![json!(["Email/set", {"updated": {"orig-imm": null, "sent-imm": null}, "notUpdated": {}}, "u"])])
            },
        ));
        let mut imm_after = AfterSend::plan(Some("orig-imm".into()), Some("folder-s1".into()), false).unwrap();
        imm_after.client = Some(immediate_client);
        imm_after.sent = Some("sent-imm".into());
        imm_after.run();
        drain_filing(Duration::from_secs(5));
        assert!(immediate_done.load(Ordering::SeqCst), "drain_filing must wait for in-flight AfterSend worker");
    }

    #[test]
    fn foreign_answered_writes_to_owning_account_respects_permissions_and_never_hits_active() {
        use std::sync::Mutex;
        let _prefs = crate::settings::CacheScope::new();
        let active_calls: Arc<Mutex<Vec<Value>>> = Default::default();
        let shared_calls: Arc<Mutex<Vec<Value>>> = Default::default();
        let other_calls: Arc<Mutex<Vec<Value>>> = Default::default();
        let active_log = active_calls.clone();
        let shared_log = shared_calls.clone();
        let other_log = other_calls.clone();

        let active = Arc::new(jmap::Client::fake("https://fa-active.test", "own-acc", &["urn:ietf:params:jmap:mail"], move |calls| {
            active_log.lock().unwrap().extend(calls.as_array().cloned().unwrap_or_default());
            Ok(vec![json!(["Email/set", {"updated": {}}, "a"])])
        }));
        let shared_base = jmap::Client::fake("https://fa-active.test", "own-acc", &["urn:ietf:params:jmap:mail"], move |calls| {
            shared_log.lock().unwrap().extend(calls.as_array().cloned().unwrap_or_default());
            Ok(vec![json!(["Email/set", {"updated": {"orig-1": null}, "notUpdated": {}}, "a"])])
        });
        shared_base.set_live_session(json!({"accounts": {
            "own-acc": {"name": "me@example.test", "isReadOnly": false},
            "team-acc": {"name": "team@example.test", "isReadOnly": false},
            "ro-acc": {"name": "readonly@example.test", "isReadOnly": true},
        }}));
        let other = Arc::new(jmap::Client::fake("https://fa-other.test", "other-acc", &["urn:ietf:params:jmap:mail"], move |calls| {
            other_log.lock().unwrap().extend(calls.as_array().cloned().unwrap_or_default());
            Ok(vec![json!(["Email/set", {"updated": {"orig-u": null}, "notUpdated": {}}, "a"])])
        }));
        other.set_live_session(json!({"accounts": {"other-acc": {"name": "other@example.test", "isReadOnly": false}}}));

        // 1. Shared mailbox reply with full keyword + seen permissions: sets $answered + $seen in team-acc.
        let login = active.login_key().to_string();
        let shared_row = crate::unified::row_id(&login, Some("team-acc"), "orig-1");
        crate::unified::remember_boxes(&crate::unified::source_key(&login, Some("team-acc")), vec![
            json!({"id": "mb-in", "myRights": {"maySetKeywords": true, "maySetSeen": true}}),
            json!({"id": "mb-kw-only", "myRights": {"maySetKeywords": true, "maySetSeen": false}}),
            json!({"id": "mb-ro", "myRights": {"maySetKeywords": false, "maySetSeen": true}}),
        ]);
        let team_client = Arc::new(shared_base.scoped("team-acc"));
        let fa = ForeignAnswered::plan(&active, team_client.clone(), &shared_row, false, Some(vec!["mb-in".into()])).unwrap();
        assert!(fa.apply_now());
        {
            let calls = shared_calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0][0], "Email/set");
            assert_eq!(calls[0][1]["accountId"], "team-acc");
            assert_eq!(calls[0][1]["update"]["orig-1"], json!({"keywords/$answered": true, "keywords/$seen": true}));
        }

        // 2. Shared mailbox forward with maySetKeywords=true, maySetSeen=false: sets $forwarded only (no $seen).
        shared_calls.lock().unwrap().clear();
        let fa_fwd = ForeignAnswered::plan(&active, team_client.clone(), &shared_row, true, Some(vec!["mb-kw-only".into()])).unwrap();
        assert!(fa_fwd.apply_now());
        {
            let calls = shared_calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0][1]["accountId"], "team-acc");
            assert_eq!(calls[0][1]["update"]["orig-1"], json!({"keywords/$forwarded": true}));
        }

        // 3. Shared mailbox folder without maySetKeywords: does nothing.
        shared_calls.lock().unwrap().clear();
        let fa_no_kw = ForeignAnswered::plan(&active, team_client.clone(), &shared_row, false, Some(vec!["mb-ro".into()])).unwrap();
        assert!(!fa_no_kw.apply_now());
        assert!(shared_calls.lock().unwrap().is_empty());

        // 4. Read-only shared account: does nothing.
        let ro_row = crate::unified::row_id(&login, Some("ro-acc"), "orig-1");
        crate::unified::remember_boxes(&crate::unified::source_key(&login, Some("ro-acc")), vec![
            json!({"id": "mb-in", "myRights": {"maySetKeywords": true, "maySetSeen": true}}),
        ]);
        let ro_client = Arc::new(shared_base.scoped("ro-acc"));
        let fa_ro = ForeignAnswered::plan(&active, ro_client, &ro_row, false, Some(vec!["mb-in".into()])).unwrap();
        assert!(!fa_ro.apply_now());
        assert!(shared_calls.lock().unwrap().is_empty());

        // 5. Another login's unified row: writes $answered to other-acc via its own client.
        let unified_row = crate::unified::row_id("other-login@example.test", None, "orig-u");
        let fa_other = ForeignAnswered::plan(&active, other.clone(), &unified_row, false, None).unwrap();
        assert!(fa_other.apply_now());
        {
            let calls = other_calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0][1]["accountId"], "other-acc");
            assert_eq!(calls[0][1]["update"]["orig-u"], json!({"keywords/$answered": true, "keywords/$seen": true}));
        }

        // 6. Safety guards: never accepts non-foreign id or a client pointing at the active account.
        assert!(ForeignAnswered::plan(&active, team_client.clone(), "plain-id", false, None).is_none());
        assert!(ForeignAnswered::plan(&active, active.clone(), &shared_row, false, None).is_none());
        assert!(active_calls.lock().unwrap().is_empty(), "active account must never be written");

        // 7. Delayed / undo-held send: learn_style runs ForeignAnswered and drain_filing waits for it.
        shared_calls.lock().unwrap().clear();
        let body = Composer::new("Reply", "orig-1", &compose::Opening::default()).undo_send_body();
        let sent = Sent {
            submission: "sub-fa".into(), retry_key: 2, until: Instant::now() + Duration::from_secs(5),
            title: "Reply".into(), of: "orig-1".into(), source_row_id: Some(shared_row.clone()),
            fields: Default::default(), body, omitted_image_recovery: None, from_index: 0, priority: 0,
            classification: None, from_override: None, missing: None, missing_files: Vec::new(),
            read_receipt: false, request_dsn: false, recovered_html: false, recovered_keywords: Vec::new(),
            file_in: None, disable_warnings: Vec::new(), state: compose::snapshot(), style: None,
            style_login: String::new(), names: Default::default(), after: None,
            earlier: None,
            foreign_answered: ForeignAnswered::plan(&active, team_client, &shared_row, false, Some(vec!["mb-in".into()])),
        };
        learn_style(&sent);
        drain_filing(Duration::from_secs(5));
        assert_eq!(shared_calls.lock().unwrap().len(), 1, "learn_style must run ForeignAnswered");
        assert!(active_calls.lock().unwrap().is_empty());

        // 8. Shell::shared_mailbox_email resolves the shared account's address from its session.
        let mut shell = Shell::new(true);
        shell.session = Session::Live { client: Arc::new(shared_base) };
        let sh_login = match &shell.session { Session::Live { client } => client.login_key().to_string(), _ => unreachable!() };
        let row_with_email = crate::unified::row_id(&sh_login, Some("team-acc"), "orig-1");
        assert_eq!(shell.shared_mailbox_email(&row_with_email).as_deref(), Some("team@example.test"));
        assert_eq!(shell.shared_mailbox_email("plain-id"), None);
    }
    #[test]
    fn backlog_shared_reply_uses_the_principal_for_a_bare_name() {
        let client = jmap::Client::fake("https://share.test", "me", &["urn:ietf:params:jmap:mail", "urn:ietf:params:jmap:principals"], |calls| {
            let body = match calls[0][0].as_str().unwrap() {
                "Mailbox/get" => json!({"list":[{"id":"in","role":"inbox"}]}),
                "Principal/get" => json!({"list":[{"id":"team","email":"team@example.test"}]}),
                _ => panic!("unexpected request"),
            };
            Ok(vec![json!([calls[0][0],body,calls[0][2]])])
        });
        let mut session = client.session_snapshot();
        session["accounts"] = json!({"team":{"name":"team","accountCapabilities":{"urn:ietf:params:jmap:mail":{}}}});
        client.set_live_session(session);
        let mut shell = Shell::new(true);
        let login = client.login_key().to_owned();
        let row = crate::unified::row_id(&login, Some("team"), "m");
        let accounts = crate::shared_mail::fetch(&client, false).unwrap();
        assert_eq!(accounts.len(), 1);
        crate::shared_mail::install(client.state_key(), login, accounts);
        shell.session = Session::Live { client: Arc::new(client) };
        assert!(shell.shared_mailbox_email(&row).as_deref() == Some("team@example.test"));
        crate::shared_mail::clear();
    }

    #[test]
    fn backlog_shared_owner_respects_the_rows_login() {
        let client = jmap::Client::fake("https://here.test", "me", &[], |_| panic!("unexpected request"));
        let mut session = client.session_snapshot();
        session["accounts"] = json!({"team":{"name":"here@example.test"}});
        client.set_live_session(session);
        let mut shell = Shell::new(true);
        let row = crate::unified::row_id(client.login_key(), Some("team"), "m");
        shell.session = Session::Live { client: Arc::new(client) };
        crate::shared_mail::install("elsewhere".into(), "other-login".into(), vec![crate::shared_mail::Account {
            id:"team".into(), name:"other@example.test".into(), boxes:vec![], error:None, email:None,
        }]);
        assert!(shell.shared_mailbox_email(&row).as_deref() == Some("here@example.test"));
        crate::shared_mail::clear();
    }

}
