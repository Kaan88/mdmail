//! The composer (U6): a new message, a reply, reply all or forward in the content area, where
//! the list and the reader were (`docs/mockups/compose-new.html`). On Windows the draft can move
//! into a window of its own (`window/compose_win.rs`).
//!
//! What it holds is the form (From, To, Cc, Bcc, Subject) and the body, a plain-text
//! `textarea::TextArea` (toolkit K9). Everything else is `compose`'s, as it was in the old app:
//! the identities, the threading, the attachments, the draft id, the checks before sending and
//! the body as an `rte` document (`sync_body` copies the text area into it before a key, a save
//! or a send).
//!
//! U6b: To, Cc and Bcc are recipient chips with suggestions (`chips`, `recipients`: the committed
//! list is a comma list, the field holds what is still typed), a find bar over the body (Ctrl+F)
//! and a schedule arrow beside Send. The rich editor displays supported inline images in the
//! body. The plain text area represents stored images with atomic markers and a preview strip.

use crate::ui::tokens as tk;
use super::icons;
use super::metrics::{Colours, Metrics};
use crate::compose::{self, Fields};
use crate::recipients::{Sources, Suggestion};
use crate::rte::model::{ImageData, ImageSize, Kind, Pos, Sel};
use mdshared_ui::controls::button;
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::gfx::{mix, Face, Painter, Rect, Rgb, Wrap};
use mdshared_ui::textarea::{Area, AreaColors, DropReason, FindOptions, StepId, TabKey, TextArea, UndoEvent};
use mdshared_ui::textfield::FieldInput;
use mdshared_ui::theme::Palette;
use super::composer_rich::RichBody;
use super::composer_format::{self, Format, LinkDialog};

#[path = "composer_layout.rs"]
mod chrome_layout;
use chrome_layout::{attachment_layout, draw_attachment_tray, draw_format_row, Footer};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum SpellAction { Replace(String), Add, Ignore }

#[derive(Clone)]
pub(super) enum BodyMenuAction {
    Spelling(std::ops::Range<usize>, String, SpellAction),
    Edit(mdshared_ui::textarea::MenuAction),
    PastePlain,
    Writing(super::composer_writing::Entry),
    /// The formatting body's quoted original: remove it, or edit it in the text area.
    Quote(QuoteAction),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuoteAction { Remove, EditAsText }

fn signature_separator(text: &str) -> Option<usize> {
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if matches!(line.trim_end_matches('\n'), "-- " | "--") { return Some(at); }
        at += line.len();
    }
    None
}

/// A matching identity signature still protects a passage selected in an older draft.
fn legacy_signature_start(text: &str, signatures: &[String; 2]) -> Option<usize> {
    signatures.iter().filter_map(|signature| {
        let signature = signature.trim_matches('\n').trim_end();
        if signature.is_empty() { return None; }
        let before = text.trim_end().strip_suffix(signature)?;
        (before.is_empty() || before.ends_with('\n')).then_some(before.len())
    }).min()
}

// The snapshot is the state immediately after its step, or the starting state before step 1.
type RichSnapshot = (Option<StepId>, crate::rte::model::Doc, Option<crate::rte::quote::QuoteView>, usize);

struct QuoteFoldStep {
    id: StepId,
    before: crate::rte::quote::FoldAnchor,
    after: crate::rte::quote::FoldAnchor,
}

fn snapshot_bytes(doc: &crate::rte::model::Doc, quote: Option<&crate::rte::quote::QuoteView>) -> usize {
    use crate::rte::model::Kind;
    std::mem::size_of::<RichSnapshot>() + std::mem::size_of_val(doc.blocks.as_slice())
        + quote.map_or(0, crate::rte::quote::QuoteView::snapshot_bytes)
        + doc.blocks.iter().map(|block| {
            let kind = match &block.kind {
                Kind::Quoted { html, text, .. } => html.len() + text.len(),
                Kind::Image(img) => img.src.len() + img.mime.len() + img.name.len() + img.alt.len()
                    + img.cid.as_ref().map_or(0, String::len) + img.blob_id.as_ref().map_or(0, String::len),
                _ => 0,
            };
            let runs = block.runs.iter().map(|r| r.text.len() + [&r.marks.link, &r.marks.color, &r.marks.highlight]
                .into_iter().flatten().map(String::len).sum::<usize>()).sum::<usize>();
            kind + runs + std::mem::size_of_val(block.runs.as_slice())
        }).sum::<usize>()
}

fn formatted_content_removed(before: &crate::rte::model::Doc, after: &crate::rte::model::Doc) -> bool {
    use crate::rte::model::{Block, Marks};
    let inventory = |blocks: &[Block]| {
        let mut bytes = std::collections::HashMap::<(crate::rte::model::Kind, _, _, bool, Marks), usize>::new();
        for block in blocks.iter().filter(|b| b.has_formatting()) {
            let key = |marks| (block.kind.clone(), block.align, block.indent, block.signature, marks);
            *bytes.entry(key(Marks::default())).or_default() += 1;
            for run in block.runs.iter().filter(|r| !r.marks.is_plain()) {
                *bytes.entry(key(run.marks.clone())).or_default() += 1;
            }
        }
        bytes
    };
    let next = inventory(&after.blocks);
    inventory(&before.blocks).into_iter().any(|(key, bytes)| next.get(&key).copied().unwrap_or(0) < bytes)
}

struct InlineImage {
    marker: String,
    number: usize,
    occurrences: std::cell::Cell<usize>,
    block: crate::rte::model::Block,
    thumbnail: Option<crate::ui_types::Raster>,
}

pub(super) struct BodyReplacement {
    old_len: usize,
    replaced: std::ops::Range<usize>,
    markers: Vec<usize>,
}

fn lift_body(mut doc: crate::rte::model::Doc) -> (String, Option<crate::rte::quote::QuoteView>, Vec<InlineImage>) {
    use crate::rte::model::{Block, Kind};
    let plain = crate::rte::html::to_text(&doc);
    let mut images = Vec::new();
    let mut number = 1;
    for block in &mut doc.blocks {
        if matches!(&block.kind, Kind::Image(i) if i.cid.is_some() && i.blob_id.is_some()) {
            let marker = loop {
                // A process-wide token prevents clipboard text from naming a different draft's
                // image. The square and its variation selectors form one editable grapheme.
                use std::sync::atomic::{AtomicU64, Ordering};
                static NEXT: AtomicU64 = AtomicU64::new(0);
                let token = NEXT.fetch_add(1, Ordering::Relaxed);
                let mut marker = String::from("▧");
                for digit in format!("{:08x}{token:016x}", std::process::id()).chars() {
                    marker.push(char::from_u32(0xfe00 + digit.to_digit(16).unwrap()).unwrap());
                }
                if !plain.contains(&marker) { break marker; }
            };
            let signature = block.signature;
            let original = std::mem::replace(block, Block::para(&marker));
            block.signature = signature;
            images.push(InlineImage { marker, number, block: original, thumbnail: None, occurrences: std::cell::Cell::new(1) });
            number += 1;
        }
    }
    let (text, quote) = crate::rte::quote::QuoteView::lift(&doc);
    (text, quote, images)
}

fn has_draft_formatting(doc: &crate::rte::model::Doc) -> bool {
    if !compose::rich_editor_enabled() { return legacy_has_draft_formatting(doc); }
    use crate::rte::model::Kind;
    has_body_formatting(doc) || doc.blocks.iter().any(|b| b.signature || matches!(b.kind, Kind::Quoted { .. } | Kind::Image(_)))
}

fn has_body_formatting(doc: &crate::rte::model::Doc) -> bool {
    doc.blocks.iter().any(crate::rte::model::Block::has_body_formatting)
}

fn legacy_has_draft_formatting(doc: &crate::rte::model::Doc) -> bool {
    use crate::rte::model::{Kind, Marks};
    doc.blocks.iter().any(|b| {
        b.signature || !matches!(b.kind, Kind::Para | Kind::Quoted { .. } | Kind::Image(_))
            || b.align != Default::default()
            || b.runs.iter().any(|r| r.marks != Marks::default())
    })
}

fn rich_preview_enabled() -> bool {
    compose::configured_editor_mode()
}

#[cfg(test)]
thread_local! {
    /// Tests of the text area's own quote handling (editing the open quote, deleting it): a
    /// reply or forward opens there, as it does when its blocks are past the formatting editor.
    static QUOTES_ON_TEXT_AREA: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Tests: until dropped, replies and forwards open in the text area.
#[cfg(test)]
pub(crate) struct QuotesOnTextArea(bool);

#[cfg(test)]
impl Drop for QuotesOnTextArea {
    fn drop(&mut self) { QUOTES_ON_TEXT_AREA.with(|f| f.set(self.0)); }
}

#[cfg(test)]
#[must_use]
pub(crate) fn quotes_on_text_area() -> QuotesOnTextArea { QuotesOnTextArea(QUOTES_ON_TEXT_AREA.with(|f| f.replace(true))) }

fn opt_in_body(doc: &crate::rte::model::Doc, enabled: bool) -> Option<Box<RichBody>> {
    #[cfg(test)]
    if QUOTES_ON_TEXT_AREA.with(|f| f.get()) && crate::rte::quote::island_start(doc).is_some() { return None; }
    // A recovered rich draft may still own a local upload even if the current
    // preference for new drafts is plain text. Keep its Retry controls.
    let local_upload = doc.blocks.iter().any(|block| matches!(&block.kind,
        crate::rte::model::Kind::Image(image) if image.blob_id.is_none() && image.bytes.is_some()));
    (enabled && (!compose::plain_text_only() || local_upload) && RichBody::supported(doc))
        .then(|| Box::new(RichBody::new(doc.clone())))
}

/// The form's fields, in tab order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fld { To = 0, Cc = 1, Bcc = 2, Subject = 3 }

impl Fld {
    pub const ALL: [Fld; 4] = [Fld::To, Fld::Cc, Fld::Bcc, Fld::Subject];
    pub fn label(self) -> &'static str {
        match self { Fld::To => "To", Fld::Cc => "Cc", Fld::Bcc => "Bcc", Fld::Subject => "Subject" }
    }
}

/// A part of the composer, for the pointer and the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Field(Fld),
    Body,
    BodyImage(usize, ImageAction),
    Format(Format),
    From,
    CcBcc,
    /// The "Bcc" link beside "Cc": reveal and focus the Bcc row.
    BccLink,
    More,
    FormatMore,
    Status,
    /// "Override" at the right of From: a name and an address of its own.
    Override,
    /// The override editor: its name and address fields, Done, Cancel.
    OverName,
    OverAddr,
    OverDone,
    OverCancel,
    /// The send warnings dialog: "Don't warn me" check, Back to editing, Send anyway.
    WarnDont,
    WarnBack,
    WarnSend,
    WarnImagePrevious,
    WarnImageNext,
    Send,
    Attach,
    /// Attach from Files (Bulwark file-picker-dialog): a file of the file storage, its blob reused.
    FromFiles,
    Discard,
    Close,
    /// An attachment's remove button.
    AttRemove(u16),
    /// A recipient chip, and its remove button.
    Chip(Fld, u16),
    FixDomain(Fld, u16, &'static str),
    ChipX(Fld, u16),
    /// A row of the suggestion list.
    Sugg(u16),
    SuggPopup,
    /// The arrow beside Send: the schedule menu.
    Schedule,
    /// The "•••" pill under the body: shows or hides the trimmed quoted original.
    Quote,
    /// Inline reply: write in the full pane instead.
    PopOut,
    /// The footer's priority button: Normal, High, Low.
    Priority,
    /// The footer's Options button (Bulwark's composer Options menu): Request read receipt, Delivery notification.
    Options,
    /// A reply or forward's "File in folder" (Bulwark 1.22.2 composer-file-in-menu): once sent,
    /// the message and the one it answers go to the folder picked.
    FileIn,
    Proofread,
    Ai,
    Templates,
    SpellingPrev,
    SpellingNext,
    ImagePrev,
    ImageNext,
    ImageRetry,
    ImageRemoveFailed,
    /// The find bar: its field, previous, next, close.
    Find,
    FindPrev,
    FindNext,
    FindClose,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageAction { Preview, Size(ImageSize), Remove }

/// The suggestion list under a recipient field.
#[derive(Clone, Debug)]
pub struct Sugg {
    pub fld: Fld,
    pub list: Vec<Suggestion>,
    /// The text the list was made for.
    pub query: String,
    /// Where the arrows moved the highlight.
    pub moved: Option<i32>,
    first: usize,
    wheel_y: f32,
    visible: usize,
    view: Rect,
}

impl Sugg {
    fn reveal(&mut self, highlight: i32) {
        if highlight < 0 || self.visible == 0 { return; }
        let index = highlight as usize;
        self.first = self.first.clamp((index + 1).saturating_sub(self.visible), index);
        self.wheel_y = 0.0;
    }

    fn row_at(&self, x: f32, y: f32) -> Option<u16> {
        let inner = self.view.inset(SUGG_PAD);
        inner.contains(x, y).then(|| ((y - inner.y) / SUGG_ROW_H) as usize)
            .filter(|row| *row < self.visible).map(|row| (self.first + row) as u16)
    }
}

/// The message an inline reply is written under: the compact header over the composer
/// (`docs/mockups/compose-inline.html`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InlineHead {
    pub name: String,
    pub preview: String,
    pub when: String,
}

#[derive(Clone, PartialEq, Eq)]
struct TemplateSender {
    index: usize,
    chosen: bool,
    address: String,
    identity: String,
    custom: Option<(String, String)>,
    note: Option<String>,
    compose: compose::TemplateSenderState,
}

#[derive(Clone)]
pub(super) struct TemplateState {
    doc: crate::rte::model::Doc,
    selection: std::ops::Range<usize>,
    recip: [String; 3],
    subject: String,
    show_cc: bool,
    show_bcc: bool,
    sender: TemplateSender,
    html: bool,
    history: Option<TemplateBodyStep>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TemplateBodyStep { Rich(u64), Text(StepId) }

struct TemplateEdit {
    before: TemplateState,
    after: TemplateState,
    recipients_committed: bool,
    undone: bool,
    history: Option<TemplateBodyStep>,
}

fn unique_template_chips(chips: &str) -> Vec<crate::recipients::Recipient> {
    let mut addresses = std::collections::HashSet::new();
    let mut groups = std::collections::HashSet::new();
    crate::recipients::parse_list(chips).into_iter().filter(|chip| {
        if chip.group.is_some() { groups.insert(crate::recipients::format_entry(chip)) }
        else { addresses.insert(crate::recipients::to_ascii_email(&chip.email).to_lowercase()) }
    }).collect()
}

/// The composer's state on screen.
/// Whether composing in a separate OS window is supported on this platform.
pub const fn popout_supported() -> bool {
    cfg!(windows)
}

pub struct Composer {
    /// The answered message's attachments could not be carried into the account that sends
    /// (a reply or forward of another account's message), and why: Send asks "Send without the
    /// attachments?" until it is answered. Kept on the composer, so it goes with it when it is
    /// parked and resumed and into the recovered draft.
    pub missing: Option<String>,
    pub missing_files: Vec<(String, usize)>,
    /// Written under the message in the reading pane (Reply, Reply all, Forward) rather than in
    /// the whole content area; "pop out" makes it the full composer. Nothing else differs.
    pub inline: Option<InlineHead>,
    /// Addresses a reply opened with (the people being answered): their chips are plain, not
    /// marked as outside (mockup compose-inline); the send warning still counts them.
    pub quiet: Vec<String>,
    /// Importance (G-077): 1 high, -1 low, 0 normal.
    pub priority: i8,
    /// "File in folder": the folder (id, name) the reply and its original go to once sent.
    pub file_in: Option<(String, String)>,
    /// Asks the recipient for a read receipt (Bulwark `requestReadReceipt`): starts as "Request read receipts by default".
    pub read_receipt: bool,
    /// Asks for a delivery notification (DSN, Bulwark `requestDsn`): starts as "Request delivery notifications by default".
    pub request_dsn: bool,
    pub recovered_html: bool,
    pub recovered_keywords: Vec<String>,
    pub classification: Option<crate::classification::Label>,
    /// The completion suggested after the caret (`smart_compose`), drawn faint; Tab
    /// takes it.
    pub ghost: Option<crate::smart_compose::Ghost>,
    ghost_visible: bool,
    /// The suggestion last taken (where, and `smart_compose::context_key` before it went in):
    /// after an undo it is not offered again at that place.
    pub ghost_taken: Option<(usize, u64)>,
    /// "New message", "Reply", "Reply all", "Forward", "Draft".
    pub title: String,
    /// The message it answers or forwards (empty for a new one; raw server id used for
    /// sending, threading, drafts, and filing).
    pub of: String,
    /// The qualified source row id (`unified::row_id` for shared/combined mailboxes, or the raw id
    /// for a normal personal row) of the message this composer answers or forwards, kept separately
    /// from `of` so Put back routes to the originating account/mailbox without altering `of`.
    pub source_row_id: Option<String>,
    pub fields: [(FramedField, FieldInput); 4],
    pub show_cc: bool,
    pub show_bcc: bool,
    pub body: TextArea,
    // A plain projection remains available to find, spelling, and existing compose commands.
    // With this opt-in surface, only the RTE editor mutates the document or owns undo.
    rich_body: Option<Box<RichBody>>,
    body_menu_actions: Vec<BodyMenuAction>,
    // A delegated choice can return directly to the rich editor or move into a writing
    // popover, where TextArea cannot consume repeats of that key.
    pub(super) body_menu_choice_key: Option<mdshared_ui::keys::KeyName>,
    body_ime_cancel_pending: bool,
    pub(crate) writing: Option<super::composer_writing::Popup>,
    pub(crate) writing_enabled: bool,
    writing_base: Option<StepId>,
    writing_edits: Vec<RichSnapshot>,
    /// A formatted template went into the text area's document: the draft goes out as HTML (unless
    /// "Plain text only" is on). Not derived from the document: with the rich editor off, a
    /// document's own formatting (a signature's, say) is sent as text, the flag-off contract.
    template_html: bool,
    template_edits: Vec<TemplateEdit>,
    body_doc_step: Option<StepId>,
    attachment_undo_steps: Vec<(Option<StepId>, String)>,
    body_step_before: Option<RichSnapshot>,
    quote_folds: Vec<QuoteFoldStep>,
    pending_quote_fold: Option<crate::rte::quote::FoldAnchor>,
    body_replacement_range: Option<(usize, usize, usize)>,
    rich_body_text: Option<String>,
    /// The reply's or forward's original, taken out of the body's text while it is folded (the
    /// "•••" pill under the body opens it).
    pub quote: Option<crate::rte::quote::QuoteView>,
    /// Where From is in `compose::from_list()`.
    pub from_index: usize,
    /// The stored sender of a reopened draft, used to find an older signature.
    draft_sender: Option<String>,
    /// What runs now ("Sending…", "Saving…"): the buttons wait.
    pub busy: Option<&'static str>,
    /// A line under the buttons: a warning to confirm, what is wrong, "Draft saved".
    pub note: String,
    pub note_error: bool,
    pub save_note: String,
    pub save_error: bool,
    pub recipient_required: bool,
    pub recipient_invalid: Option<Fld>,
    pub copy_notice: bool,
    pub recovery_failed: bool,
    /// The body changed since it was last copied into `rte` (`sync_body`).
    pub body_dirty: bool,
    /// From as a name and an address of its own (a catch-all reply, a draft's sender).
    pub from_override: Option<(String, String)>,
    /// The user picked From: identities read late do not change it.
    pub from_chosen: bool,
    /// The address of the identity the user chose (or a parked or recovered draft had): a
    /// reload of the identities finds it by this, not by its place in the list.
    pub from_addr: String,
    /// The chosen identity's server id (two identities may share an address).
    pub from_id: String,
    /// Said in the From row when the chosen identity is gone after a reload.
    pub from_note: Option<String>,
    /// The last save of it went out before the identities were read (no From): the server put
    /// its own pick on that copy, so settling the identity later is a change still to be saved.
    pub saved_without_from: bool,
    /// The last editable part focused in this composer (Field, Body, Find, or From override),
    /// restored across Pop out / Put back so clicking Pop out doesn't strand keyboard focus.
    pub last_editable_focus: Option<Part>,
    /// The autosave generation it opened in (late answers for another composer are dropped).
    pub gen: u64,
    /// The committed recipients of To, Cc and Bcc (a comma list, groups in RFC 5322 group
    /// syntax); the fields hold what is still typed.
    pub recip: [String; 3],
    /// The chip Backspace selected (the next Backspace removes it).
    pub armed: Option<(Fld, usize)>,
    pub sugg: Option<Sugg>,
    /// The find bar over the body (Ctrl+F).
    pub find: Option<(FramedField, FieldInput)>,
    /// The send in flight (its autosave generation): an answer after the wait ran out is not
    /// this composer's.
    pub sending: Option<u64>,
    /// Its name in the draft recovery store (`crate::recovery`), once something was written there.
    pub recovery: String,
    /// A draft that already existed or has held content stays a draft even when emptied.
    keep_draft: bool,
    /// The part that had the keyboard in the last frame (leaving a recipient field commits it).
    pub last_focus: Option<Part>,
    /// The own domains, for the external-recipient mark.
    pub own_domains: Vec<String>,
    pub(super) known_domains: Option<std::sync::Arc<std::collections::HashSet<String>>>,
    original_participants: std::sync::Arc<std::collections::HashSet<String>>,
    domain_matches: std::collections::HashMap<String, Option<&'static str>>,
    /// The bin was pressed once on a draft with something in it: a second press within
    /// [`DISCARD_ARM`] discards (the note asks for it).
    pub discard_armed: Option<(std::time::Instant, u64)>,
    /// The attachment tray shows every card ("+N more" pressed).
    compact: bool,
    att_first: usize,
    att_visible: usize,
    att_count: usize,
    att_rows: Vec<usize>,
    att_wheel: f32,
    att_offset: f32,
    att_pointer: mdshared_ui::scroll::BarPointer,
    head_pointer: mdshared_ui::scroll::BarPointer,
    att_view: Rect,
    att_focus: Option<Part>,
    pub(super) footer_top: f32,
    pub(super) save_rect: Option<Rect>,
    /// A recipient selected with the pointer shows its full mailbox.
    pub chip_address: Option<(Fld, usize)>,
    /// How far the header rows are scrolled (a short window keeps the body's least height).
    pub head_scroll: f32,
    /// The header rows' viewport and how far they can scroll, from the last frame.
    pub head_view: Rect,
    pub head_max: f32,
    /// The last focused header control and its position before scrolling.
    head_focus: Option<Part>,
    head_focus_y: Option<f32>,
    required_rect: Option<Rect>,
    /// What the From row says when there is no identity to show (loading, none, failed).
    pub ids_note: String,
    /// The sender override being edited: name, address.
    pub over: Option<[(FramedField, FieldInput); 2]>,
    pub sub_address_edit: bool,
    /// What is wrong with the override's address.
    pub over_error: Option<String>,
    /// The send warnings dialog, while open.
    pub warn: Option<SendWarn>,
    send_attempt: Option<SendAttempt>,
    image_review: ImageReviewPage,
    missing_review: MissingReview,
    pub(super) dialog: Option<super::composer_dialog::Dialog>,
    pub(super) link_dialog: Option<LinkDialog>,
    /// High contrast in the last frame (for what `draw_menus` draws).
    high_contrast: bool,
    parts: Vec<(Part, Rect)>,
    pub(super) spelling: super::composer_spell::Spelling,
    pub proofreading: bool,
    images: Vec<InlineImage>,
    image_page: usize,
    images_dirty: std::cell::Cell<bool>,
    body_rect: Rect,
}

/// A modal of the composer is open (the send warnings dialog): the window gives it every key and
/// press (`Composer::warn_event`) and keeps its other handlers out while it is (window.rs
/// `composer_modal`).
pub fn modal_open(c: &Composer) -> bool { c.warn.is_some() || c.dialog.is_some() || c.link_dialog.is_some() }

/// The From menu's width (mockup compose-identities).
pub const FROM_MENU_W: f32 = 440.0;
/// The From menu's rows past the identities, as the index `Pick::From` carries (the identities
/// are 0..n): edit the identities, another sender, a new masked address, a group heading, and
/// masked address `i` at `from_masked(i)`.
pub const FROM_EDIT_IDS: usize = usize::MAX;
pub const FROM_OVERRIDE: usize = usize::MAX - 1;
pub const FROM_NEW_MASKED: usize = usize::MAX - 2;
pub const FROM_NONE: usize = usize::MAX - 3;
pub const FROM_SUB_ADDRESS: usize = usize::MAX - 4;
pub const FROM_CLEAR_SUB_ADDRESS: usize = usize::MAX - 5;
/// The row that stands in for "New masked address" when the session cannot make one: it opens
/// Settings > Security, which says why and offers to sign in again.
pub const FROM_MASKED_GAP: usize = usize::MAX - 6;
const FROM_MASKED0: usize = usize::MAX - 16;
const MASKED_MAX: usize = 1 << 20;
pub fn from_masked(i: usize) -> usize { FROM_MASKED0 - i.min(MASKED_MAX - 1) }
pub fn masked_of(pick: usize) -> Option<usize> {
    (pick <= FROM_MASKED0 && pick > FROM_MASKED0 - MASKED_MAX).then(|| FROM_MASKED0 - pick)
}

/// How long the bin's first press waits for the second.
pub const DISCARD_ARM: std::time::Duration = std::time::Duration::from_secs(4);
/// A second press sooner than this after arming is the same click (a double click).
pub const DISCARD_SEPARATE: std::time::Duration = std::time::Duration::from_millis(300);
/// The note while the bin waits for its second press.
pub const DISCARD_NOTE: &str = "Press again to discard";

impl Composer {
    /// A composer for `title` with the opening `compose::start` (or `start_draft`) made; the body
    /// is what `compose` put into the editor (the quote, a draft's text).
    pub fn new(title: &str, of: &str, o: &compose::Opening) -> Composer {
        Self::new_with_editor(title, of, o, compose::rich_editor_enabled())
    }

    fn new_with_editor(title: &str, of: &str, o: &compose::Opening, rich_enabled: bool) -> Composer {
        let mk = |face: Face, timer: &'static str| (FramedField::new().with_undo().with_placeholder("").with_face(face).with_underline_edge(), crate::ui::textin::input(timer));
        // the subject is semibold (kit `.cfield` with font-weight 600)
        let mut fields = [mk(Face::Ui, "mdmail.field.compose-to"), mk(Face::Ui, "mdmail.field.compose-cc"), mk(Face::Ui, "mdmail.field.compose-bcc"), mk(Face::Semibold, "mdmail.field.compose-subject")];
        fields[Fld::Subject as usize].0.field_mut().set_text(&o.subject);
        let doc = crate::rte::doc();
        let rich = has_draft_formatting(&doc) || crate::rte::origin::has_annotations(&doc);
        let rich_body = opt_in_body(&doc, rich_enabled);
        let (text, quote, images) = lift_body(doc);
        let mut body = crate::ui::caret::style(TextArea::with_text(&text)).undo_reports(true).tab_key(TabKey::MoveFocus).placeholder("Write your message").line_height(BODY_LINE).menu_look(crate::ui::elevation::menu_look()).timer_name("mdmail.area.compose");
        body.set_caret(0);
        let mut composer = Composer {
            missing: None,
            missing_files: Vec::new(),
            inline: None,
            quiet: Vec::new(),
            priority: 0,
            file_in: None,
            read_receipt: crate::settings::bool_pref("requestReadReceiptDefault", false),
            request_dsn: crate::settings::bool_pref("requestDsnDefault", false),
            recovered_html: false,
            recovered_keywords: Vec::new(),
            classification: None,
            ghost: None,
            ghost_visible: false,
            ghost_taken: None,
            title: title.to_string(),
            of: of.to_string(),
            source_row_id: None,
            show_cc: !o.cc.is_empty(),
            show_bcc: !o.bcc.is_empty(),
            fields,
            body,
            rich_body,
            body_menu_actions: Vec::new(),
            body_menu_choice_key: None,
            body_ime_cancel_pending: false,
            writing: None,
            writing_enabled: !crate::automation::enabled() && !crate::ui::demo::enabled()
                && !crate::ai::Config::load_local().hidden,
            writing_edits: Vec::new(),
            template_html: false,
            template_edits: Vec::new(),
            writing_base: None,
            body_doc_step: None,
            attachment_undo_steps: Vec::new(),
            body_step_before: None,
            quote_folds: Vec::new(),
            pending_quote_fold: None,
            body_replacement_range: None,
            rich_body_text: rich.then_some(text),
            quote,
            from_index: 0,
            draft_sender: o.reply.draft_sender().map(str::to_owned),
            busy: None,
            note: String::new(),
            recovery_failed: false,
            note_error: false,
            save_note: String::new(),
            save_error: false,
            recipient_required: false,
            recipient_invalid: None,
            copy_notice: false,
            body_dirty: false,
            from_override: None,
            from_chosen: false,
            from_addr: String::new(),
            from_id: String::new(),
            from_note: None,
            saved_without_from: false,
            last_editable_focus: None,
            gen: 0,
            recip: [crate::chips::commit("", &o.to), crate::chips::commit("", &o.cc), crate::chips::commit("", &o.bcc)],
            armed: None,
            sugg: None,
            find: None,
            sending: None,
            recovery: String::new(),
            // a reopened draft is kept; an assistant's revision of one (opened with `start_draft`,
            // its draft the one it replaces) is a new, unsaved composer until the user edits it:
            // closing, parking or quitting it untouched writes nothing over that draft
            keep_draft: compose::reopened() && compose::assistant_replaces().is_none(),
            last_focus: None,
            known_domains: None, original_participants: compose::original_participants(), domain_matches: Default::default(),
            own_domains: crate::trust::own_domains(&crate::identity_addresses()),
            discard_armed: None,
            compact: false,
            att_first: 0,
            att_visible: 0,
            att_count: 0,
            att_rows: Vec::new(),
            att_wheel: 0.0,
            att_offset: 0.0,
            att_pointer: Default::default(),
            head_pointer: Default::default(),
            att_view: Rect::default(),
            att_focus: None,
            footer_top: 0.0,
            save_rect: None,
            chip_address: None,
            head_scroll: 0.0,
            head_view: Rect::default(),
            head_max: 0.0,
            head_focus: None,
            head_focus_y: None,
            required_rect: None,
            ids_note: "Loading\u{2026}".into(),
            over: None,
            sub_address_edit: false,
            over_error: None,
            warn: None,
            send_attempt: None,
            image_review: ImageReviewPage::default(),
            missing_review: MissingReview::default(),
            dialog: None,
            link_dialog: None,
            high_contrast: false,
            parts: Vec::new(),
            spelling: super::composer_spell::Spelling::default(),
            proofreading: false,
            images,
            image_page: 0,
            images_dirty: std::cell::Cell::new(true),
            body_rect: Rect::default(),
        };
        composer.sync_rich_preview();
        compose::sync_attachment_tray(composer.form().plain);
        composer
    }

    /// Row id to restore when putting a detached composer back into the main window: prefers the
    /// qualified `source_row_id` (preserving shared/combined-mailbox routing), falling back to `of`.
    pub fn restore_row_id(&self) -> Option<&str> {
        self.source_row_id.as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| (!self.of.is_empty()).then_some(self.of.as_str()))
    }

    /// What is typed in a field (for a recipient field: not a chip yet).
    pub fn input(&self, f: Fld) -> &str { self.fields[f as usize].0.text() }

    /// The field's whole content: the subject, or the recipients with what is typed committed.
    pub fn text(&self, f: Fld) -> String {
        match f {
            Fld::Subject => self.input(f).to_string(),
            _ => crate::chips::commit(&self.recip[f as usize], self.input(f)),
        }
    }

    pub(super) fn recipient_error(&self, field: Fld) -> Option<String> {
        if self.recipient_invalid == Some(field) {
            return compose::invalid_recipient_message(&self.text(field));
        }
        (field == Fld::To && self.recipient_required && [Fld::To, Fld::Cc, Fld::Bcc].into_iter()
            .all(|field| self.text(field).trim().is_empty())).then(|| compose::RECIPIENT_REQUIRED.into())
    }

    /// Sets a field's whole content (recipients become chips).
    pub fn set_text(&mut self, f: Fld, t: &str) {
        if self.text(f) != t { self.retain_draft(); }
        if f == Fld::Subject { return self.fields[f as usize].0.field_mut().set_text(t); }
        if !self.input(f).is_empty() { self.commit_template_recipients(); }
        self.set_recipient_chips(f, crate::chips::commit("", t));
        self.fields[f as usize].0.field_mut().set_text("");
        self.sugg = None;
        self.armed = None;
        self.chip_address = None;
    }

    pub(super) fn set_recipient_chips(&mut self, field: Fld, chips: String) {
        let index = field as usize;
        if self.recip[index] != chips {
            self.commit_template_recipients();
            self.retain_draft();
        }
        let chips = if self.template_edits.is_empty() { chips }
            else { crate::recipients::format_list(&unique_template_chips(&chips)) };
        self.recip[index] = chips;
    }

    pub(super) fn commit_template_recipients(&mut self) {
        for edit in &mut self.template_edits { edit.recipients_committed = true; }
    }

    pub(super) fn merge_template_recipients(&mut self, field: Fld, addresses: &str) {
        let chips = &mut self.recip[field as usize];
        *chips = crate::chips::commit(chips, addresses);
    }

    /// The chips of a recipient field.
    pub fn chips(&self, f: Fld) -> Vec<crate::chips::RChip> {
        let armed = self.armed.filter(|a| a.0 == f).map(|a| a.1);
        crate::chips::chips(&self.recip[f as usize], armed)
    }

    /// A chip's address is outside the own domains (Bulwark marks external recipients).
    pub fn external(&self, chip: &crate::chips::RChip) -> bool {
        if chip.kind != 0 || self.own_domains.is_empty() { return false; }
        let (_, email) = crate::recipients::split_mailbox(&chip.full);
        if self.quiet.iter().any(|q| q.eq_ignore_ascii_case(&email)) { return false; }
        let d = email.rsplit_once('@').map(|x| x.1.to_lowercase()).unwrap_or_default();
        !d.is_empty() && !crate::trust::domain_matches(&d, &self.own_domains)
    }

    /// What was typed in recipient field `f` changed: a separator or a pasted list makes chips,
    /// anything else asks for suggestions.
    pub fn recip_edited(&mut self, f: Fld, src: Option<&Sources>) {
        self.retain_draft();
        if f == Fld::Subject { return; }
        self.commit_template_recipients();
        self.armed = None;
        self.chip_address = None;
        let i = f as usize;
        let input = self.input(f).to_string();
        if crate::chips::is_pasted_list(&input) {
            if let Some((list, rest)) = crate::chips::paste(&self.recip[i], &input) {
                self.set_recipient_chips(f, list);
                self.fields[i].0.field_mut().set_text(&rest);
                self.sugg = None;
                return;
            }
        }
        if input.ends_with([',', ';']) {
            self.set_recipient_chips(f, crate::chips::commit(&self.recip[i], input.trim_end_matches([',', ';'])));
            self.fields[i].0.field_mut().set_text("");
            self.sugg = None;
            return;
        }
        let list = src.map(|s| crate::chips::suggestions(s, &self.recip[i], &input)).unwrap_or_default();
        self.sugg = (!list.is_empty()).then(|| Sugg {
            fld: f, list, query: input.trim().to_string(), moved: None,
            first: 0, wheel_y: 0.0, visible: 0, view: Rect::default(),
        });
    }

    /// The highlighted suggestion (-1: none).
    pub fn highlight(&self) -> i32 {
        let Some(s) = &self.sugg else { return -1 };
        crate::chips::highlight(&s.list, s.moved, &s.query, self.input(s.fld))
    }

    /// Moves the highlight down (or up).
    pub fn step_sugg(&mut self, down: bool) {
        let h = self.highlight();
        let Some(s) = self.sugg.as_mut() else { return };
        let n = s.list.len() as i32;
        if n == 0 { return; }
        s.moved = Some(if down { (h + 1).rem_euclid(n) } else if h <= 0 { n - 1 } else { h - 1 });
        s.reveal(s.moved.unwrap());
    }

    pub fn over_suggestions(&self, x: f32, y: f32) -> bool {
        self.sugg.as_ref().is_some_and(|s| s.visible > 0 && s.view.contains(x, y))
    }

    pub fn visible_suggestion_pick(&self) -> Option<usize> {
        let s = self.sugg.as_ref()?;
        let i = usize::try_from(self.highlight()).ok()?;
        (s.first..s.first + s.visible).contains(&i).then_some(i)
    }

    pub(super) fn attachment_focus_after_scroll(&self, focused: Part) -> Part {
        if let Part::AttRemove(i) = focused {
            if !self.att_rows.get(i as usize).is_some_and(|row| (self.att_first..self.att_first + self.att_visible).contains(row)) {
                return Part::Attach;
            }
        }
        focused
    }

    /// Scroll the topmost list under the pointer without changing the keyboard pick.
    pub fn scroll_list(&mut self, x: f32, y: f32, dy: f32) -> bool {
        if self.over_suggestions(x, y) {
            let s = self.sugg.as_mut().unwrap();
            s.wheel_y -= dy;
            let rows = (s.wheel_y / SUGG_ROW_H) as isize;
            s.wheel_y -= rows as f32 * SUGG_ROW_H;
            let max = s.list.len() - s.visible;
            s.first = s.first.saturating_add_signed(rows).min(max);
            if (s.first == 0 && s.wheel_y < 0.0) || (s.first == max && s.wheel_y > 0.0) { s.wheel_y = 0.0; }
            return true;
        }
        if self.att_view.h > 0.0 && self.att_view.contains(x, y) {
            self.att_wheel -= dy;
            let rows = (self.att_wheel / ATT_ROW_H) as isize;
            self.att_wheel -= rows as f32 * ATT_ROW_H;
            let max = self.attachment_rows() - self.att_visible;
            self.att_first = self.att_first.saturating_add_signed(rows).min(max);
            if (self.att_first == 0 && self.att_wheel < 0.0) || (self.att_first == max && self.att_wheel > 0.0) {
                self.att_wheel = 0.0;
            }
            return true;
        }
        false
    }

    fn attachment_rows(&self) -> usize {
        self.att_rows.last().map_or(0, |row| row + 1)
    }

    fn attachment_bar(&self) -> Option<(Rect, Rect)> {
        mdshared_ui::scroll::scrollbar(self.att_view, self.attachment_rows() as f32 * ATT_ROW_H,
            self.att_view.h, self.att_offset)
    }

    fn head_bar(&self) -> Option<(Rect, Rect)> {
        mdshared_ui::scroll::scrollbar(self.head_view, self.head_view.h + self.head_max, self.head_view.h, self.head_scroll)
    }

    pub(super) fn form_scrollbar_event(&mut self, event: &mdshared_ui::host::Event) -> mdshared_ui::scroll::BarOutcome {
        let rows = self.attachment_rows() as f32 * ATT_ROW_H;
        if self.att_pointer.dragging().is_none() { self.att_offset = self.att_first as f32 * ATT_ROW_H; }
        let att_bar = self.attachment_bar();
        let outcome = scroll_bar_event(&mut self.att_pointer, event, att_bar, rows, self.att_view.h, &mut self.att_offset);
        if outcome.over {
            self.att_first = (self.att_offset / ATT_ROW_H).round() as usize;
            return outcome;
        }
        let head_bar = self.head_bar();
        scroll_bar_event(&mut self.head_pointer, event, head_bar, self.head_view.h + self.head_max,
            self.head_view.h, &mut self.head_scroll)
    }

    /// Suggestion `i` taken into its field.
    pub fn take_sugg(&mut self, i: usize, src: Option<&Sources>) -> bool {
        let Some(s) = self.sugg.take() else { return false };
        let Some(x) = s.list.get(i) else { return false };
        let empty = Sources::default();
        let Some(list) = crate::chips::insert(&self.recip[s.fld as usize], x, src.unwrap_or(&empty)) else { return false };
        self.set_recipient_chips(s.fld, list);
        self.fields[s.fld as usize].0.field_mut().set_text("");
        true
    }

    /// Backspace in an empty recipient field: the first selects the last chip, the next removes
    /// it. False when there is text to erase.
    pub fn backspace(&mut self, f: Fld) -> bool {
        if f == Fld::Subject || !self.input(f).is_empty() { return false; }
        let n = self.chips(f).len();
        match self.armed {
            Some((g, i)) if g == f => self.remove_chip(f, i),
            _ if n > 0 => self.armed = Some((f, n - 1)),
            _ => return false,
        }
        true
    }

    fn domain_hint(&mut self, email: &str) -> Option<&'static str> {
        // This exclusion belongs to the address, even on a domain cache hit.
        if !self.original_participants.is_empty() && self.original_participants.contains(&email.trim().to_ascii_lowercase()) { return None; }
        let domain = email.rsplit_once('@')?.1.to_ascii_lowercase();
        if self.known_domains.as_ref()?.contains(&domain) || self.own_domains.contains(&domain) { return None; }
        if let Some(hit) = self.domain_matches.get(&domain) { return *hit; }
        let hit = crate::recipients::domains::suggest_domain(&domain, self.known_domains.as_ref()?);
        if self.domain_matches.len() < 256 { self.domain_matches.insert(domain, hit); }
        hit
    }

    pub(super) fn fix_domain(&mut self, f: Fld, i: usize, domain: &str) {
        let mut list = crate::recipients::parse_list(&self.recip[f as usize]);
        let Some(chip) = list.get_mut(i) else { return };
        if chip.group.is_some() || self.domain_hint(&chip.email) != Some(domain) { return; }
        let Some((user, _)) = chip.email.rsplit_once('@') else { return };
        chip.email = format!("{user}@{domain}");
        self.set_recipient_chips(f, crate::recipients::format_list(&list));
        self.armed = None;
        self.chip_address = None;
    }

    pub fn remove_chip(&mut self, f: Fld, i: usize) {
        self.set_recipient_chips(f, crate::chips::remove(&self.recip[f as usize], i));
        self.armed = None;
        self.chip_address = None;
    }

    /// Double click on a chip: a group opens into its members, a person goes back to be edited.
    pub fn edit_chip(&mut self, f: Fld, i: usize) {
        let input = self.input(f).to_string();
        if let Some((list, typed)) = crate::chips::edit_chip(&self.recip[f as usize], &input, i) {
            self.set_recipient_chips(f, list);
            if let Some(t) = typed { self.fields[f as usize].0.field_mut().set_text(&t); }
        }
        self.armed = None;
        self.chip_address = None;
    }

    /// The keyboard left recipient field `f`: an address typed there becomes a chip (partial
    /// text stays while suggestions were open, Bulwark).
    pub fn blur(&mut self, f: Fld) {
        if f == Fld::Subject { return; }
        let open = self.sugg.as_ref().is_some_and(|s| s.fld == f && !s.list.is_empty());
        let input = self.input(f).to_string();
        if crate::chips::blur_commits(&input, open) {
            self.set_recipient_chips(f, crate::chips::commit(&self.recip[f as usize], &input));
            self.fields[f as usize].0.field_mut().set_text("");
        }
        if self.sugg.as_ref().is_some_and(|s| s.fld == f) { self.sugg = None; }
        if self.armed.is_some_and(|a| a.0 == f) { self.armed = None; }
        if self.chip_address.is_some_and(|a| a.0 == f) { self.chip_address = None; }
    }

    // ---------------- find in the body ----------------

    /// Opens the find bar, seeded with the body's selection when it is on one line.
    pub fn open_find(&mut self) {
        let seed = self.body.find_seed().map(str::to_string);
        let (ff, _) = self.find.get_or_insert_with(|| (FramedField::new().with_undo().with_placeholder("Find in message"), crate::ui::textin::input("mdmail.field.compose-find")));
        if let Some(t) = seed { ff.field_mut().set_text(&t); }
        let q = ff.text().to_string();
        self.body.set_find(&q, FindOptions::default());
    }

    /// The find query changed: the first match after the caret is selected.
    pub fn find_edited(&mut self) {
        let q = self.find.as_ref().map(|f| f.0.text().to_string()).unwrap_or_default();
        self.body.set_find(&q, FindOptions::default());
        if !q.is_empty() { self.find_step(true); }
    }

    pub fn find_step(&mut self, forward: bool) {
        if self.find.is_none() { return; }
        if forward { self.body.find_next(); } else { self.body.find_previous(); }
        if let Some(rich) = &mut self.rich_body { rich.select(self.body.selection()); }
    }

    pub fn close_find(&mut self) {
        self.find = None;
        self.body.clear_find();
    }

    /// "3 of 17", "No results", or nothing while the query is empty.
    pub fn find_label(&self) -> String {
        let q = self.find.as_ref().map(|f| f.0.text()).unwrap_or("");
        if q.is_empty() { return String::new(); }
        let st = self.body.find_status();
        match (st.total, st.current) {
            (0, _) => "No results".into(),
            (n, Some(c)) => format!("{} of {n}", c + 1),
            (n, None) => format!("{n} found"),
        }
    }

    pub fn spelling_at(&self, x: f32, y: f32) -> Option<(std::ops::Range<usize>, String)> {
        if !self.body_rect.contains(x, y) || self.body_composing() { return None; }
        let range = self.spelling.at(x, y)?;
        let word = self.body.text().get(range.clone())?;
        Some((range, word.to_string()))
    }

    pub fn spelling_step(&mut self, forward: bool) {
        let selection = self.body.selection();
        let issues = self.spelling.issues();
        let issue = if forward {
            issues.iter().find(|r| r.start >= selection.end).or(issues.first())
        } else {
            issues.iter().rfind(|r| r.end <= selection.start).or(issues.last())
        };
        if let Some(range) = issue {
            self.body.select_range(range.clone());
            if let Some(rich) = &mut self.rich_body { rich.select(range.clone()); }
        }
    }

    /// Whether the draft goes out with formatting ("Plain text only" is off): templates then keep
    /// theirs, on every surface (Bulwark: isHTML = !plainTextMode).
    pub(super) fn rich_format_active(&self) -> bool { !compose::plain_text_only() }

    fn template_sender(&self) -> TemplateSender {
        TemplateSender {
            index: self.from_index,
            chosen: self.from_chosen,
            address: self.from_addr.clone(),
            identity: self.from_id.clone(),
            custom: self.from_override.clone(),
            note: self.from_note.clone(),
            compose: compose::template_sender_state(),
        }
    }

    pub(super) fn template_state(&mut self) -> TemplateState {
        self.seal_body_edit();
        self.sync_body();
        TemplateState {
            doc: crate::rte::doc(),
            selection: self.body.selection(),
            recip: self.recip.clone(),
            subject: self.input(Fld::Subject).to_string(),
            show_cc: self.show_cc,
            show_bcc: self.show_bcc,
            sender: self.template_sender(),
            html: self.template_html,
            history: self.template_body_step(false),
        }
    }

    pub(super) fn record_template(&mut self, before: TemplateState) {
        for chips in &mut self.recip {
            *chips = crate::recipients::format_list(&unique_template_chips(chips));
        }
        let after = self.template_state();
        if before.doc != after.doc || before.subject != after.subject || before.recip != after.recip {
            self.retain_draft();
        }
        let history = after.history.filter(|step| Some(*step) != before.history);
        self.prune_rich_template_history();
        self.template_edits.retain(|edit| !edit.undone);
        self.template_edits.push(TemplateEdit { before, after, recipients_committed: false, undone: false, history });
    }

    fn template_body_step(&self, redo: bool) -> Option<TemplateBodyStep> {
        if let Some(rich) = &self.rich_body {
            return rich.editor.history_step(redo).map(TemplateBodyStep::Rich);
        }
        (if redo { self.body.redo_head() } else { self.body.undo_head() }).map(TemplateBodyStep::Text)
    }

    fn prune_rich_template_history(&mut self) {
        let editor = self.rich_body.as_ref().map(|body| &body.editor);
        self.template_edits.retain(|edit| match edit.history {
            Some(TemplateBodyStep::Rich(id)) => editor.is_some_and(|editor| editor.has_history_step(id)),
            _ => true,
        });
    }

    fn template_history(&mut self, redo: bool) -> bool {
        if self.template_edits.is_empty() { return false; }
        self.sync_body();
        self.prune_rich_template_history();
        let doc = crate::rte::doc();
        let native_step = self.template_body_step(redo);
        let index = if redo { self.template_edits.iter().position(|edit| edit.undone) }
            else { self.template_edits.iter().rposition(|edit| !edit.undone) };
        let Some(index) = index else { return false; };
        let edit = &mut self.template_edits[index];
        let native = edit.history.is_some();
        if native && edit.history != native_step { return false; }
        let (from, to) = if redo { (&mut edit.before, &edit.after) } else { (&mut edit.after, &edit.before) };
        // Pending template image uploads update blob IDs without adding an edit.
        let same_body = doc.blocks.len() == from.doc.blocks.len() && doc.blocks.iter().zip(&from.doc.blocks).all(|(now, saved)| {
            if now == saved { return true; }
            let (crate::rte::model::Kind::Image(a), crate::rte::model::Kind::Image(b)) = (&now.kind, &saved.kind) else { return false; };
            let mut saved = saved.clone();
            if let crate::rte::model::Kind::Image(img) = &mut saved.kind { img.blob_id = a.blob_id.clone(); }
            a.cid == b.cid && now == &saved
        });
        if !same_body { return false; }
        from.doc = doc.clone();
        let (from, to) = (from.clone(), to.clone());
        // An untouched template may retract the chips it added once. Replay never
        // adds an address back, even if the writer has not edited any fields yet.
        let retract_recipients = !redo && !edit.recipients_committed;
        edit.recipients_committed = true;
        edit.undone = !redo;
        if from.doc != to.doc {
            use mdshared_ui::textarea::MenuAction;
            let action = if redo { MenuAction::Redo } else { MenuAction::Undo };
            if native {
                self.native_body_menu_action(action);
                self.body_dirty = true;
                self.sync_body();
            }
            // A matching rich-editor step already restored the document and its history.
            if !(native && self.rich_body.is_some()) && crate::rte::doc() != to.doc {
                compose::commit_rich_document(to.doc);
                self.reload_body();
            }
            // the saved selection, on character boundaries of the text shown now
            let text = self.body.text();
            let boundary = |at: usize| { let mut at = at.min(text.len()); while !text.is_char_boundary(at) { at -= 1; } at };
            let selection = boundary(to.selection.start)..boundary(to.selection.end);
            self.body.select_range(selection.clone());
            if let Some(rich) = &mut self.rich_body { rich.select(selection); }
        }
        let subject = Fld::Subject as usize;
        if self.input(Fld::Subject) == from.subject {
            self.fields[subject].0.field_mut().set_text(&to.subject);
        }
        if retract_recipients {
            for (i, chips) in self.recip.iter_mut().enumerate() {
                let before = unique_template_chips(&to.recip[i]);
                let after = unique_template_chips(&from.recip[i]);
                let mut current = unique_template_chips(chips);
                current.retain(|chip| !after.contains(chip) || before.contains(chip));
                *chips = crate::recipients::format_list(&current);
            }
            if self.show_cc == from.show_cc {
                self.show_cc = to.show_cc || !self.text(Fld::Cc).is_empty();
            }
            if self.show_bcc == from.show_bcc {
                self.show_bcc = to.show_bcc || !self.text(Fld::Bcc).is_empty();
            }
        }
        if retract_recipients && from.sender != to.sender && self.template_sender() == from.sender {
            self.from_index = compose::identity_by(&to.sender.identity, &to.sender.address).unwrap_or(to.sender.index);
            self.from_chosen = to.sender.chosen;
            self.from_addr = to.sender.address;
            self.from_id = to.sender.identity;
            self.from_override = to.sender.custom;
            self.from_note = to.sender.note;
            compose::restore_template_sender(to.sender.compose);
        }
        self.template_html = to.html;
        self.sugg = None;
        true
    }

    /// Put a template's body in at the caret (replacing the selection). With formatting on, its
    /// blocks go in whole: into the opt-in rich editor, else into the document the text area
    /// shows (signature and quoted original stay) as one undoable step. Plain-text mode inserts
    /// its text.
    pub(super) fn insert_template_body(&mut self, template: &serde_json::Value, values: &std::collections::HashMap<String, String>) -> crate::tplflow::Rendered {
        let rich = self.rich_format_active();
        let content = crate::tplflow::render(template, values, !rich);
        if !rich {
            self.body_dirty |= self.insert_body_text(&content.body);
            return content;
        }
        let mut blocks = if content.html { crate::rte::html::import(&content.body) } else { crate::rte::html::import_text(&content.body) };
        crate::rte::embed_template_images(&mut blocks);
        if blocks.is_empty() { return content; }
        if let Some(rich_body) = &self.rich_body {
            let sel = rich_body.editor.sel;
            let shown = crate::rte::template_doc(&rich_body.editor.doc, sel.start(), sel.end(), blocks.clone());
            if shown.as_ref().is_some_and(RichBody::supported) {
                let has_images = blocks.iter().any(|b| matches!(b.kind, crate::rte::model::Kind::Image(_)));
                if self.format_edit(|e| e.insert_template_blocks(blocks)) && has_images { self.sync_body(); }
                return content;
            }
            // blocks the opt-in editor cannot show (rules, some images) go out all the same: the
            // text area takes over with them put in at the formatted editor's selection (its
            // text can differ from the text area's, as around a table), one step to undo
            let full = rich_body.full_doc();
            if let Some(doc) = crate::rte::template_doc(&full, sel.start(), sel.end(), blocks.clone()) {
                self.body_dirty = true;
                self.sync_body();
                self.reload_body_with_editor(false);
                let before = crate::rte::doc();
                self.retain_draft();
                self.discard_armed = None;
                self.template_html = true;
                self.commit_text_area_doc(before, doc);
                return content;
            }
            let sel = self.body.selection();
            self.body_dirty = true;
            self.sync_body();
            self.reload_body();
            let len = self.body.text().len();
            let (a, b) = (sel.start.min(len), sel.end.min(len));
            if self.body.text().is_char_boundary(a) && self.body.text().is_char_boundary(b) { self.body.select_range(a..b); }
        }
        self.insert_template_in_text_area(blocks, &content);
        content
    }

    /// Show `doc` (`before` with a template put in) in the text area as one undoable step, else
    /// (past the undo memory) rebuilt with its history restarting. The caret goes after the
    /// inserted part.
    fn commit_text_area_doc(&mut self, before: crate::rte::model::Doc, doc: crate::rte::model::Doc) {
        use crate::rte::quote::QuoteView;
        let original = self.body.text().to_string();
        let (new, _) = QuoteView::lift(&self.writing_projection(&doc, &original));
        let prefix = original.char_indices().zip(new.chars()).take_while(|((_, a), b)| a == b)
            .last().map_or(0, |((at, ch), _)| at + ch.len_utf8());
        let suffix: usize = original[prefix..].chars().rev().zip(new[prefix..].chars().rev())
            .take_while(|(a, b)| a == b).map(|(ch, _)| ch.len_utf8()).sum();
        if !self.commit_doc_edit(before, doc.clone(), &original, prefix..original.len() - suffix) {
            compose::commit_rich_document(doc);
            self.reload_body_with_editor(false);
        }
        let mut at = self.body.text().len().saturating_sub(suffix);
        while !self.body.text().is_char_boundary(at) { at -= 1; }
        self.body.set_caret(at);
    }

    fn insert_template_in_text_area(&mut self, blocks: Vec<crate::rte::model::Block>, content: &crate::tplflow::Rendered) {
        use crate::rte::model::Kind;
        self.sync_body();
        let (body, sel) = (self.body.text().to_string(), self.body.selection());
        let before = crate::rte::doc();
        let projected = self.writing_projection(&before, &body);
        let doc = crate::rte::projected_pos(&before, &projected, &body, sel.start)
            .zip(crate::rte::projected_pos(&before, &projected, &body, sel.end))
            .and_then(|(a, b)| crate::rte::template_doc(&before, a, b, blocks.clone()));
        self.discard_armed = None;
        let Some(doc) = doc else {
            // the caret is somewhere the document has no text (an image, the folded quote): its text
            let text = if content.html { crate::rte::html::html_text(&content.body) } else { content.body.clone() };
            self.body_dirty |= self.insert_body_text(&text);
            return;
        };
        self.retain_draft();
        self.template_html = true;
        let simple = blocks.iter().all(|b| matches!(b.kind, Kind::Para | Kind::Heading(_) | Kind::Bullet | Kind::Ordered | Kind::Quote));
        if simple && self.commit_doc_edit(before, doc.clone(), &body, sel.clone()) { return; }
        // images and the like need their markers: the text area is rebuilt (its undo history restarts)
        compose::commit_rich_document(doc);
        self.reload_body();
        let grown = (self.body.text().len() + (sel.end - sel.start)).saturating_sub(body.len());
        let mut at = (sel.start + grown).min(self.body.text().len());
        while !self.body.text().is_char_boundary(at) { at -= 1; }
        self.body.set_caret(at);
    }

    /// At an image boundary, printable input starts its own paragraph. The text area's
    /// grapheme navigation and undo handle the image token itself as one character.
    pub fn insert_body_text(&mut self, text: &str) -> bool {
        if self.rich_body.is_some() {
            let changed = self.replace_preview(self.body.selection(), text);
            if changed { self.retain_draft(); }
            return changed;
        }
        if self.reject_partial_link_edit(self.body.selection()) { return false; }
        let edit = if self.body.has_selection() { None } else {
            let at = self.body.caret().0;
            self.images.iter().find_map(|image| {
                if self.body.text()[..at].ends_with(&image.marker) && !text.starts_with('\n') {
                    Some(format!("\n{text}"))
                } else if self.body.text()[at..].starts_with(&image.marker) && !text.ends_with('\n') {
                    Some(format!("{text}\n"))
                } else { None }
            })
        };
        let changed = self.edit_body(|body| body.insert(edit.as_deref().unwrap_or(text)));
        if changed { self.retain_draft(); }
        changed
    }

    fn edit_body(&mut self, edit: impl FnOnce(&mut TextArea) -> bool) -> bool {
        let changed = edit(&mut self.body);
        self.take_body_undo_events();
        changed
    }

    fn writing_state(&self) -> Option<StepId> { self.body.undo_head().or(self.writing_base) }

    fn take_body_undo_events(&mut self) -> Option<StepId> {
        let mut started = None;
        for event in self.body.take_undo_events() {
            match event {
                UndoEvent::Started(id) => started = Some(id),
                // Formatting snapshots use undo_head. Fold steps store their own anchors.
                UndoEvent::Undone(id) | UndoEvent::Redone(id) => {
                    if let Some(fold) = self.quote_folds.iter().find(|fold| fold.id == id) {
                        self.pending_quote_fold = Some(if matches!(event, UndoEvent::Undone(_)) { fold.before } else { fold.after });
                    }
                }
                UndoEvent::Sealed(_) => {}
                UndoEvent::Dropped(id, DropReason::StepCap | DropReason::ByteCap) => {
                    self.template_edits.retain(|edit| edit.history != Some(TemplateBodyStep::Text(id)));
                    // The new oldest step can still undo to the state after the one just trimmed.
                    let old = self.writing_base.replace(id);
                    self.writing_edits.retain(|(key, ..)| *key != old);
                    self.quote_folds.retain(|fold| fold.id != id);
                }
                UndoEvent::Dropped(id, DropReason::NewEdit) => {
                    self.template_edits.retain(|edit| edit.history != Some(TemplateBodyStep::Text(id)));
                    self.writing_edits.retain(|(key, ..)| *key != Some(id));
                    self.quote_folds.retain(|fold| fold.id != id);
                }
                UndoEvent::Dropped(_, DropReason::Cleared) => {
                    self.template_edits.retain(|edit| !matches!(edit.history, Some(TemplateBodyStep::Text(_))));
                    self.writing_base = None;
                    self.writing_edits.clear();
                    self.body_doc_step = None;
                    self.body_step_before = None;
                    self.quote_folds.clear();
                    self.pending_quote_fold = None;
                }
                _ => {}
            }
        }
        started
    }

    /// Finish the native typing run when the app moves focus or opens its own menu.
    pub(super) fn seal_body_edit(&mut self) {
        if let Some(rich) = &mut self.rich_body { rich.editor.break_group(); }
        self.body.end_undo_step();
        self.take_body_undo_events();
    }

    /// Snapshot the rows for this opening before TextArea handles the right press.
    pub(super) fn configure_body_menu(&mut self,
        pointer: Option<(&mut mdshared_ui::gfx::Gfx, Area, (f32, f32))>,
    ) {
        use mdshared_ui::{menu::{escape_access, Item}, textarea::{ContextMenu, ContextSection, MenuAction}};

        let mut spelling = ContextSection::new();
        let mut writing = ContextSection::new();
        let mut actions = Vec::new();
        let mut command = |action| {
            let id = actions.len() as u32;
            actions.push(action);
            id
        };
        if let Some((gfx, area, at)) = pointer {
            let offset = if let Some(rich) = &mut self.rich_body {
                rich.secondary_press(gfx, area, at)
            } else {
                self.body.hit_test(gfx, area, at)
            };
            // Hit testing snaps to the nearest insertion point. The painted word bounds
            // distinguish a press on the last glyph from a press in adjacent whitespace.
            if let Some((range, word)) = self.spelling_at(at.0, at.1)
                .filter(|(range, _)| offset.is_some_and(|at| range.start <= at && at <= range.end))
            {
                let mut row = |action, label| Item::new(
                    command(BodyMenuAction::Spelling(range.clone(), word.clone(), action)), label,
                );
                for suggestion in crate::rte::spell::suggestions(&word).into_iter().take(6) {
                    let label = escape_access(&suggestion);
                    spelling = spelling.item(row(SpellAction::Replace(suggestion), label));
                }
                spelling = spelling.item(row(SpellAction::Add, "&Add to dictionary".into()))
                    .item(row(SpellAction::Ignore, "&Ignore".into()));
            }
        }
        if self.writing_enabled {
            let children = super::composer_writing::CONTEXT.iter().map(|(label, entry)| {
                Item::new(command(BodyMenuAction::Writing(*entry)), *label)
            }).collect();
            writing = writing.submenu(Item::new(u32::MAX, "AI &writing help"), children);
        }
        let mut quote = ContextSection::new();
        if self.rich_body.as_ref().is_some_and(|rich| rich.quote_state().is_some()) {
            quote = quote.item(Item::new(command(BodyMenuAction::Quote(QuoteAction::Remove)), "Re&move quoted text"))
                .item(Item::new(command(BodyMenuAction::Quote(QuoteAction::EditAsText)), "Edit &quoted text as plain text"));
        }
        let (paste_rich, paste_plain) = self.rich_body.as_ref().map_or((false, false), |_| super::composer_rich::clipboard_paste_availability());
        let clipboard = if self.rich_body.is_some() {
            ContextSection::new().item(Item::new(command(BodyMenuAction::PastePlain), "Paste as plain text")
                .hint("Ctrl+Shift+V").enabled(paste_plain))
        } else { ContextSection::new() };
        let mut menu = ContextMenu::new(vec![spelling], vec![clipboard, quote, writing]);
        if let Some(rich) = &self.rich_body {
            let selected = !rich.selection().is_empty();
            for (action, enabled) in [
                (MenuAction::Undo, Some(rich.editor.can_undo())),
                (MenuAction::Redo, Some(rich.editor.can_redo())),
                (MenuAction::Cut, Some(selected)),
                (MenuAction::Copy, Some(selected)),
                (MenuAction::Paste, Some(if compose::plain_text_only() { paste_plain } else { paste_rich })),
                (MenuAction::SelectAll, Some(!rich.text().is_empty())),
            ] {
                menu = menu.report_edit(action, command(BodyMenuAction::Edit(action)), enabled);
            }
        } else if compose::rich_editor_enabled() {
            // The legacy rich projection still guards partial edits of generated link suffixes.
            for action in [MenuAction::Cut, MenuAction::Paste] {
                menu = menu.report_edit(action, command(BodyMenuAction::Edit(action)), None);
            }
        }
        self.body_menu_actions = actions;
        self.body.set_context_menu(Some(menu));
        self.sync_rich_preview();
        self.seal_body_edit();
    }

    pub(super) fn body_menu_command(&self, id: u32) -> Option<BodyMenuAction> {
        self.body_menu_actions.get(id as usize).cloned()
    }

    pub(super) fn apply_spelling(&mut self, range: std::ops::Range<usize>, word: &str, action: SpellAction) {
        if self.body.text().get(range.clone()) != Some(word) { return; }
        match action {
            SpellAction::Replace(text) => {
                if self.replace_body_range(range, &text) { self.note.clear(); }
            }
            SpellAction::Add => crate::rte::spell::add(word),
            SpellAction::Ignore => crate::rte::spell::ignore(word),
        }
    }

    fn replace_preview(&mut self, range: std::ops::Range<usize>, text: &str) -> bool {
        if let Some(rich) = &mut self.rich_body {
            let changed = rich.replace(range, text);
            if changed { self.sync_rich_preview(); }
            return changed;
        }
        if self.reject_partial_link_edit(range.clone()) { return false; }
        self.edit_body(|body| body.replace_range(range, text))
    }

    fn reject_partial_link_edit(&mut self, range: std::ops::Range<usize>) -> bool {
        if !compose::rich_editor_enabled() { return false; }
        let body = self.body.text();
        if self.quote.as_ref().is_some_and(|quote| {
            let (start, end) = quote.span(body);
            start < end && range.start >= start && range.end <= end
        }) { return false; }
        let Some((before, after)) = body.get(..range.start).zip(body.get(range.end..)) else { return false; };
        let line_before = before.rsplit('\n').next().unwrap_or("");
        let line_after = after.split('\n').next().unwrap_or("");
        // Either endpoint can be inside a generated address, even when the
        // other endpoint belongs to a different paragraph.
        let selected = &body[range.clone()];
        if !line_before.contains('<') && !selected.contains('<') && !line_after.starts_with('<')
            && !line_after.starts_with(" <") { return false; }
        if !line_after.contains('>') && !selected.contains('>') { return false; }
        if self.rich_body_text.as_deref() != Some(body) { return false; }
        let protected = crate::rte::with(|editor| {
            if self.images.is_empty() {
                crate::rte::html::partial_link_suffix(&editor.doc, body, range)
            } else {
                let projected = self.writing_projection(&editor.doc, body);
                crate::rte::html::partial_link_suffix(&projected, body, range)
            }
        });
        if !protected { return false; }
        self.note = "The displayed address belongs to the link. Select the entire link to remove it.".into();
        self.note_error = true;
        true
    }

    /// Tests outside `ui`: type `text` at the end of the rich body, as the keyboard would.
    #[cfg(test)]
    pub(crate) fn type_in_rich_body(&mut self, text: &str) {
        let rich = self.rich_body.as_mut().expect("the rich body");
        let end = rich.text().len();
        assert!(rich.replace(end..end, text));
        let end = rich.text().len();
        rich.select(end..end);
        self.sync_rich_preview();
        self.body_dirty = true;
    }

    /// Tests outside `ui`: Undo, from the body's menu or Ctrl+Z.
    #[cfg(test)]
    pub(crate) fn undo_body(&mut self) -> bool { self.body_menu_action(mdshared_ui::textarea::MenuAction::Undo) }

    pub(super) fn body_menu_action(&mut self, action: mdshared_ui::textarea::MenuAction) -> bool {
        use mdshared_ui::textarea::MenuAction;
        if action == MenuAction::Undo && self.undo_tray_removal() { return true; }
        if matches!(action, MenuAction::Undo | MenuAction::Redo) && self.template_history(action == MenuAction::Redo) {
            return true;
        }
        self.native_body_menu_action(action)
    }

    pub(super) fn remove_tray_file(&mut self, index: usize) {
        if compose::plain_text_only() && compose::attachment_name(index).is_some() {
            self.seal_body_edit();
            self.attachment_undo_steps.push((self.writing_state(), self.body.text().to_owned()));
        }
        compose::remove_attachment(index);
    }

    pub(super) fn undo_tray_removal(&mut self) -> bool {
        let ready = self.attachment_undo_steps.last().is_some_and(|(step, text)|
            *step == self.writing_state() && text == self.body.text());
        if !ready || !compose::undo_attachment_removal() { return false; }
        self.attachment_undo_steps.pop();
        true
    }

    fn native_body_menu_action(&mut self, action: mdshared_ui::textarea::MenuAction) -> bool {
        use mdshared_ui::textarea::MenuAction;
        if let Some(rich) = &mut self.rich_body {
            let outcome = rich.menu(action);
            self.sync_rich_preview();
            self.show_rich_body_note();
            return outcome == mdshared_ui::textarea::Outcome::Edited;
        }
        if compose::rich_editor_enabled() && matches!(action, MenuAction::Undo | MenuAction::Redo) {
            self.sync_body();
        }
        if matches!(action, MenuAction::Cut | MenuAction::Paste)
            && self.reject_partial_link_edit(self.body.selection()) { return false; }
        self.edit_body(|body| body.apply_menu(action))
    }

    pub(super) fn paste_as_plain_text(&mut self) -> bool {
        let Some(body) = self.rich_body.as_mut() else { return false; };
        let outcome = body.paste_clipboard(true);
        self.sync_rich_preview();
        self.show_rich_body_note();
        outcome == mdshared_ui::textarea::Outcome::Edited
    }

    /// The probes' paste of a saved "HTML Format" copy (`RichBody::paste_clipboard_bytes`).
    pub(super) fn paste_clipboard_bytes(&mut self, raw: &[u8]) -> &'static str {
        let Some(body) = self.rich_body.as_mut() else { return "error no rich body" };
        let result = body.paste_clipboard_bytes(raw);
        self.sync_rich_preview();
        self.show_rich_body_note();
        result
    }

    pub(super) fn copied_html(&self) -> Option<String> { self.rich_body.as_ref()?.copied_html() }

    pub(super) fn take_pasted_image(&mut self) -> bool {
        self.rich_body.as_mut().is_some_and(|body| body.take_pasted_image())
    }

    pub(super) fn pending_clipboard_image(&self, cid: Option<&str>) -> bool {
        self.rich_body.as_ref().is_some_and(|body| body.has_image(cid, true))
    }

    pub(super) fn upload_inline_image(&self, cid: &str) -> bool {
        self.rich_body.as_ref().is_none_or(|body| !body.has_image(Some(cid), false) || body.has_image(Some(cid), true))
    }

    pub(super) fn clipboard_image_result(&mut self, cid: &str, result: &Result<String, String>) -> Option<crate::rte::model::Doc> {
        let body = self.rich_body.as_mut()?;
        let present = body.has_image(Some(cid), false);
        match result {
            Ok(blob) => body.note_image_blob(cid, blob),
            Err(error) => body.note_image_failure(cid, error.clone()),
        }
        let doc = present.then(|| body.full_doc());
        self.sync_rich_preview();
        doc
    }

    pub(super) fn unresolved_clipboard_images(&self) -> bool {
        self.rich_body.as_ref().is_some_and(|body| body.unresolved_images().next().is_some())
    }

    fn failed_clipboard_images(&self) -> usize {
        self.rich_body.as_ref().map_or(0, |body| body.failed_image_review().count())
    }

    pub(super) fn clipboard_image_warning(&self, at: Option<i64>) -> Option<SendWarn> {
        let count = self.failed_clipboard_images();
        if count == 0 { return None; }
        Some(SendWarn {
            kind: WarnKind::InlineImages, title: format!("{count} inline {} could not be uploaded.", if count == 1 { "image" } else { "images" }),
            ..SendWarn::missing("", at)
        })
    }

    fn show_send_warning(&mut self, warn: SendWarn) {
        self.image_review = ImageReviewPage::default();
        self.missing_review = MissingReview::default();
        self.warn = Some(warn);
    }

    pub(super) fn resolve_failed_clipboard_images(&mut self, remove: bool) {
        if let Some(body) = &mut self.rich_body { body.resolve_failed_images(remove); }
        self.body_dirty = true;
        self.sync_rich_preview();
    }

    pub(super) fn send_body_without_failed_images(&self) -> Option<crate::rte::model::Doc> {
        self.rich_body.as_ref()?.send_body_without_failed_images()
    }

    pub(super) fn undo_send_body(&self) -> UndoSendBody {
        UndoSendBody {
            doc: crate::rte::doc(),
            failures: self.failed_images().map(|(cid, error)| (cid.into(), error.into())).collect(),
            template_html: self.template_html,
        }
    }

    fn failed_images(&self) -> impl Iterator<Item = (&str, &str)> {
        self.rich_body.iter().flat_map(|body| body.unresolved_images()).filter_map(|(img, error)| {
            Some((img.cid.as_deref()?, error?))
        })
    }

    pub(super) fn check_send(&mut self, prefs: &crate::settings::Settings, at: Option<i64>) -> compose::SendCheck {
        if self.pending_clipboard_image(None) {
            return compose::SendCheck::Stop("Wait for the images to finish uploading.".into());
        }
        let mut form = self.form();
        let body = self.send_body_without_failed_images();
        if let Some(doc) = &body {
            let inline = doc.blocks.iter().any(|block| matches!(block.kind, crate::rte::model::Kind::Image(_)))
                || compose::draft_has_retained_inline(doc);
            form.plain = !inline && (compose::plain_text_only()
                || (!self.has_quote() && !has_body_formatting(doc) && !self.template_html
                    && !compose::keeps_saved_html()));
        }
        let check = compose::check_send_with_body(&mut form, prefs, at, body.as_ref());
        self.show_form(&form);
        check
    }

    pub(super) fn keep_local_images(&self, entry: &mut crate::recovery::Entry) {
        if let Some(body) = &self.rich_body { entry.keep_local_images(body.unresolved_images()); }
    }

    pub(super) fn restore_local_image_failures(&mut self, entry: &crate::recovery::Entry) {
        self.restore_image_failures(entry.local_image_failures());
    }

    pub(super) fn restore_image_failures<'a>(&mut self, failures: impl IntoIterator<Item = (&'a str, &'a str)>) {
        if let Some(body) = &mut self.rich_body {
            for (cid, error) in failures { body.note_image_failure(cid, error.to_string()); }
        }
    }

    pub(super) fn restore_undo_send_body_state(&mut self, body: &UndoSendBody) {
        self.restore_image_failures(body.failures.iter().map(|(cid, error)| (cid.as_str(), error.as_str())));
        self.template_html = body.template_html;
    }

    pub(super) fn body_composing(&self) -> bool {
        self.rich_body.as_ref().map_or_else(|| self.body.preedit().is_some(), |rich| rich.composing())
    }

    pub(super) fn rich_body_active(&self) -> bool { self.rich_body.is_some() }

    pub(super) fn format_allowed(&self) -> bool {
        self.format_editor().is_some()
    }

    pub(super) fn format_editor(&self) -> Option<&crate::rte::editor::Editor> {
        self.rich_body.as_ref().filter(|_| !compose::plain_text_only()).map(|body| &body.editor)
    }

    pub(super) fn apply_format(&mut self, command: Format) -> bool {
        if !self.format_allowed() { return false; }
        self.format_edit(|editor| command.apply(editor))
    }

    pub(super) fn select_body_image(&mut self, index: usize) -> bool {
        let Some(rich) = self.rich_body.as_mut() else { return false; };
        if !rich.select_image(index) { return false; }
        self.sync_rich_preview();
        true
    }

    pub(super) fn select_body_range(&mut self, start: usize, end: usize) -> bool {
        if start > end || !self.body.text().is_char_boundary(start) || !self.body.text().is_char_boundary(end) {
            return false;
        }
        self.body.select_range(start..end);
        if let Some(rich) = &mut self.rich_body { rich.select(start..end); }
        true
    }

    pub(super) fn edit_body_image(&mut self, index: usize, action: ImageAction) -> bool {
        let changed = self.format_edit(|editor| {
            if !matches!(editor.doc.blocks.get(index).map(|b| &b.kind), Some(Kind::Image(_))) { return; }
            match action {
                ImageAction::Size(size) => { editor.resize_image(index, size.width(), 0, true); }
                ImageAction::Remove => editor.edit_text(Sel { anchor: Pos::new(index, 0), focus: Pos::new(index + 1, 0) },
                    "", crate::rte::editor::EditKind::Other),
                ImageAction::Preview => {}
            }
        });
        if let Some(rich) = self.rich_body.as_mut().filter(|_| matches!(action, ImageAction::Size(_))) {
            rich.keep_scroll();
        }
        changed
    }

    pub(super) fn drop_body_images(&mut self, gfx: &mut mdshared_ui::gfx::Gfx, area: Area,
        at: (f32, f32), images: Vec<ImageData>) -> bool {
        let Some(rich) = self.rich_body.as_mut() else { return false; };
        if !rich.place_drop(gfx, area, at) { return false; }
        self.format_edit(|editor| editor.insert_images(images))
    }

    pub(super) fn open_format_link(&mut self) -> bool {
        let Some(editor) = self.format_editor() else { return false; };
        let start = editor.sel.start();
        let end = editor.sel.end();
        let url = editor.current_link().unwrap_or_default();
        let label = if editor.sel.is_collapsed() {
            editor.link_range().map_or_else(String::new, |(a, b, _)| editor.focus_block().text()[a..b].to_string())
        } else {
            editor.selected_text()
        };
        let can_remove = !url.is_empty() || editor.selected_blocks().iter().any(|block| {
            block.runs.iter().any(|run| run.marks.link.is_some())
        });
        self.link_dialog = Some(LinkDialog::new(&label, &url, start.b == end.b && !label.contains('\n'), can_remove));
        true
    }

    pub(super) fn apply_format_link(&mut self, url: &str, label: &str) -> bool {
        if !self.format_allowed() { return false; }
        self.format_edit(|editor| editor.set_link(url, label))
    }

    fn format_edit(&mut self, edit: impl FnOnce(&mut crate::rte::editor::Editor)) -> bool {
        let Some(rich) = self.rich_body.as_mut() else { return false; };
        if !rich.apply_format(edit) { return false; }
        self.sync_rich_preview();
        self.body_dirty = true;
        self.retain_draft();
        self.discard_armed = None;
        self.note.clear();
        true
    }

    pub(super) fn cancel_body_ime<M: 'static>(&mut self, cx: &mut mdshared_ui::host::Cx<'_, M>) {
        if let Some(rich) = &mut self.rich_body { rich.discard_ime(); }
        self.flush_body_ime(cx);
    }

    pub(super) fn flush_body_ime<M: 'static>(&mut self, cx: &mut mdshared_ui::host::Cx<'_, M>) {
        if self.take_body_ime_cancel() {
            cx.cancel_ime_composition();
            cx.request_redraw_all();
        }
    }

    fn take_body_ime_cancel(&mut self) -> bool {
        let from_editor = self.rich_body.as_mut().is_some_and(|rich| rich.take_ime_cancel());
        std::mem::take(&mut self.body_ime_cancel_pending) || from_editor
    }

    fn install_rich_body(&mut self, next: Option<Box<RichBody>>) {
        if let Some(mut old) = std::mem::replace(&mut self.rich_body, next) {
            if let Some(body) = &mut self.rich_body { body.inherit_image_state(&mut old); }
            old.discard_ime();
            self.body_ime_cancel_pending |= old.take_ime_cancel();
        }
        self.sync_rich_preview();
    }

    fn show_rich_body_note(&mut self) {
        let Some(rich) = self.rich_body.as_mut() else { return; };
        if rich.take_oversized_paste() {
            let mib = mdshared_ui::textarea::MAX_PASTE_BYTES >> 20;
            self.note = format!("The clipboard text exceeds {mib} MiB. Paste a smaller selection.");
            self.note_error = true;
        } else if rich.take_clipboard_image_unavailable() {
            self.note = "The inline image must finish loading before it can be copied or cut.".into();
            self.note_error = true;
        }
    }

    fn sync_rich_preview(&mut self) {
        let Some(rich) = &self.rich_body else { return; };
        if self.body.text() != rich.text() {
            self.body.set_text(rich.text());
            self.spelling.body_changed();
        }
        let range = rich.selection();
        if self.body.selection() != range {
            self.body.select_range(range);
        }
    }

    pub(super) fn body_event<M: 'static>(&mut self, cx: &mut mdshared_ui::host::Cx<'_, M>,
        area: Area, focused: bool, event: &mdshared_ui::host::Event, opening_menu: bool,
    ) -> mdshared_ui::textarea::Outcome {
        if focused && !self.body.menu_open() && !self.body_composing() {
            if let mdshared_ui::host::Event::Key(key) = event {
                if let Some(name) = key.name.clone() {
                    use mdshared_ui::keys::{KeyName, text_key};
                    let (name, mods) = text_key(name, key.mods);
                    if mods.ctrl && !mods.alt && matches!(name, KeyName::Char('z' | 'Z' | 'y' | 'Y')) {
                        let redo = mods.shift || matches!(name, KeyName::Char('y' | 'Y'));
                        if self.template_history(redo) { return mdshared_ui::textarea::Outcome::Edited; }
                    }
                }
            }
        }
        if let Some(rich) = self.rich_body.as_mut().filter(|_| !opening_menu && !self.body.menu_open()) {
            let outcome = rich.event(cx, area, focused, event);
            if outcome.redraw() { self.sync_rich_preview(); }
            self.show_rich_body_note();
            return outcome;
        }
        if compose::rich_editor_enabled() && self.body_dirty {
            use mdshared_ui::{host::Event, keys::{KeyName, text_key}};
            let history_key = if let Event::Key(key) = event {
                key.name.clone().is_some_and(|name| {
                    let (key, mods) = text_key(name, key.mods);
                    focused && mods.ctrl && !mods.alt
                        && matches!(key, KeyName::Char(c) if matches!(c.to_ascii_lowercase(), 'z' | 'y'))
                })
            } else { false };
            if history_key || self.body.menu_open() { self.sync_body(); }
        }
        if focused && compose::rich_editor_enabled() && !self.body.menu_open() {
            use mdshared_ui::{host::Event, keys::{KeyName, text_key}};
            match event {
                Event::Text(_) if self.reject_partial_link_edit(self.body.selection()) => {
                    self.body.set_preedit(None);
                    return mdshared_ui::textarea::Outcome::Redraw;
                }
                Event::Key(press) => if let Some(name) = press.name.clone() {
                    let (key, mods) = text_key(name, press.mods);
                    let mut range = self.body.selection();
                    let erase = matches!(key, KeyName::Backspace | KeyName::Delete) && !mods.alt;
                    let changes_text = erase || (mdshared_ui::keys::types_text(press.mods) && press.text.is_some())
                        || (!mods.alt && matches!(key, KeyName::Enter | KeyName::Tab))
                        || (mods.ctrl && !mods.alt && matches!(key, KeyName::Char('v' | 'V' | 'x' | 'X')));
                    if changes_text {
                        if range.is_empty() && erase {
                            use unicode_segmentation::UnicodeSegmentation;
                            let text = self.body.text();
                            if key == KeyName::Backspace {
                                range.start = text[..range.start].grapheme_indices(true).next_back()
                                    .map_or(range.start, |(start, _)| start);
                            } else {
                                range.end += text[range.end..].graphemes(true).next().map_or(0, str::len);
                            }
                        }
                        if self.reject_partial_link_edit(range) {
                            return mdshared_ui::textarea::Outcome::Redraw;
                        }
                    }
                },
                _ => {}
            }
        }
        let outcome = self.body.on_event(cx, area, focused, event);
        if self.body.menu_open() { self.body.end_undo_step(); }
        self.sync_rich_preview();
        self.take_body_undo_events();
        outcome
    }

    pub(super) fn set_body_text(&mut self, text: &str) {
        if self.body.text() != text { self.retain_draft(); }
        if self.rich_body.is_some() {
            let doc = crate::rte::model::Doc::from_text(&crate::rte::quote::clean(text));
            self.install_rich_body(Some(Box::new(RichBody::new(doc))));
        } else {
            self.set_textarea_body(text);
        }
    }

    fn set_textarea_body(&mut self, text: &str) {
        self.body.set_text(text);
        self.take_body_undo_events();
    }

    pub(super) fn suspend_writing(&mut self) {
        drop(self.writing.take());
    }

    pub fn marker_text_input(&mut self, event: &mdshared_ui::host::Event) -> bool {
        use mdshared_ui::host::Event;
        if self.images.is_empty() || self.body.has_selection() { return false; }
        let at = self.body.caret().0;
        if !self.images.iter().any(|i| self.body.text()[..at].ends_with(&i.marker)
            || self.body.text()[at..].starts_with(&i.marker)) { return false; }
        let text = match event {
            Event::Text(text) => Some(text.as_str()),
            Event::Key(key) if mdshared_ui::keys::types_text(key.mods) => key.text.as_deref(),
            _ => None,
        };
        let Some(text) = text.filter(|t| !t.is_empty() && !t.chars().any(char::is_control)) else { return false };
        self.body.set_preedit(None);
        self.insert_body_text(text)
    }

    /// The fields `compose` checks, saves and sends: plain text, the text area has no rich text,
    /// except a reply or forward with its original, which goes out as text and HTML (the original
    /// as it was, as a blockquote) unless "Plain text only" is on.
    pub fn form(&self) -> Fields {
        let inline_images = self.visible_images().next().is_some()
            || self.rich_body.as_ref().is_some_and(|body| body.has_image(None, false));
        let required = compose::rich_editor_enabled() && crate::rte::with(|e| compose::draft_has_retained_inline(&e.doc));
        let keep_recovered_html = self.recovered_html && (!compose::rich_editor_enabled() || required);
        let plain = if compose::plain_text_only() && !keep_recovered_html {
            true
        } else if !compose::rich_editor_enabled() {
            !self.recovered_html && !inline_images && self.quote.is_none()
                && !self.rich_body.as_ref().is_some_and(|b| has_draft_formatting(&b.full_doc()))
                && !self.template_html
        } else {
            !required && !inline_images && !self.has_quote() && !self.authored_formatting() && !self.template_html
        };
        Fields {
            to: self.recip[0].clone(),
            cc: self.recip[1].clone(),
            bcc: self.recip[2].clone(),
            subject: self.input(Fld::Subject).to_string(),
            typed: [self.input(Fld::To).to_string(), self.input(Fld::Cc).to_string(), self.input(Fld::Bcc).to_string()],
            from_index: self.from_index as i32,
            plain: plain && (compose::plain_text_only() || !compose::keeps_saved_html()),
            from_custom: self.from_override.is_some(),
            from_name: self.from_override.as_ref().map(|o| o.0.clone()).unwrap_or_default(),
            from_email: self.from_override.as_ref().map(|o| o.1.clone()).unwrap_or_default(),
            priority: self.priority,
            read_receipt: self.read_receipt,
            request_dsn: self.request_dsn,
            tag_ids: self.recovered_keywords.iter().filter_map(|tag| tag.strip_prefix("$label:").map(str::to_owned)).collect(),
            tag_on: vec![true; self.recovered_keywords.iter().filter(|tag| tag.starts_with("$label:")).count()],
            classification: self.classification,
            missing_attachments: self.missing.clone(),
            missing_files: self.missing_files.clone(),
            ..Fields::default()
        }
    }

    /// Update the warning only once the server holds the saved attachments.
    pub fn draft_attachments_saved(&mut self, missing: Vec<(String, usize)>) {
        if self.missing_files.is_empty() { return; }
        self.missing = crate::recovery::attachment_warning(&missing);
        self.missing_files = missing;
    }

    /// The form with what is typed in the recipient fields counted (what a draft keeps).
    pub fn saved_form(&self) -> Fields {
        let mut f = self.form();
        if compose::rich_editor_enabled() && (self.recovered_html || self.authored_formatting() || self.unresolved_clipboard_images()) {
            f.plain = false;
        }
        for (field, typed) in [&mut f.to, &mut f.cc, &mut f.bcc].into_iter().zip(f.typed.iter_mut()) {
            *field = crate::chips::commit(field, typed);
            typed.clear();
        }
        f
    }

    fn authored_formatting(&self) -> bool {
        match &self.rich_body {
            Some(body) => has_body_formatting(&body.full_doc()),
            None => self.rich_body_text.is_some() && crate::rte::with(|e| has_body_formatting(&e.doc)),
        }
    }

    /// Puts back what `check_send` changed in the fields (typed recipients committed).
    pub fn show_form(&mut self, f: &Fields) {
        for (i, t) in [&f.to, &f.cc, &f.bcc].into_iter().enumerate() {
            self.set_recipient_chips(Fld::ALL[i], t.clone());
            if self.fields[i].0.text() != f.typed[i] { self.fields[i].0.field_mut().set_text(&f.typed[i]); }
        }
        if self.input(Fld::Subject) != f.subject { self.fields[Fld::Subject as usize].0.field_mut().set_text(&f.subject); }
    }

    /// Copies the body into `compose`'s document, when it changed.
    pub fn sync_body(&mut self) {
        self.sync_body_document();
        compose::sync_attachment_tray(self.form().plain);
    }

    fn sync_body_document(&mut self) {
        if !compose::rich_editor_enabled() { return self.sync_legacy_body(); }
        use crate::rte::quote::{self, QuoteView};
        if !self.body_dirty { return; }
        if let Some(rich) = &self.rich_body {
            compose::commit_rich_document(rich.full_doc());
            self.body_dirty = false;
            return;
        }
        let replacement = self.body_replacement_range.take();
        self.take_body_undo_events();
        let step = self.writing_state();
        let before_step = std::mem::replace(&mut self.body_doc_step, step);
        if step != before_step { self.body_step_before = None; }
        if let Some(anchor) = self.pending_quote_fold.take() {
            self.sync_quote_fold(anchor);
            return;
        }
        let mut invalid_restore = false;
        if let Some((_, doc, quote, _)) = self.writing_edits.iter().rev().find(|(id, ..)| *id == step) {
            let body = self.body.text();
            if self.body_projection_matches(doc) {
                self.quote.clone_from(quote);
                if let Some(q) = &mut self.quote { q.track(body); }
                compose::commit_rich_document(doc.clone());
                self.rich_body_text = Some(body.into());
                self.body_dirty = false;
                return;
            }
            invalid_restore = step != before_step;
        }
        let mut unmapped = None;
        if let Some(old) = self.rich_body_text.take() {
            let body = self.body.text();
            if body == old {
                self.rich_body_text = Some(old);
                self.body_dirty = false;
                return;
            }
            let (start, end, after) = Self::body_edit_region(&old, body, replacement);
            let before = crate::rte::doc();
            let projected = self.writing_projection(&before, &old);
            if crate::rte::html::partial_link_suffix(&projected, &old, start..end) {
                // Discard the invalid step. If it also held accepted typing, put
                // that typing back as the next step so Undo can leave this edit.
                if self.body.apply_menu(mdshared_ui::textarea::MenuAction::Undo) {
                    let (start, end, after) = quote::edit_region(self.body.text(), &old);
                    if start != end || start != after {
                        self.body.replace_range(start..end, &old[start..after]);
                    }
                } else {
                    self.set_textarea_body(&old);
                }
                self.take_body_undo_events();
                self.body_doc_step = self.writing_state();
                self.rich_body_text = Some(old);
                self.body_dirty = false;
                self.track_quote();
                self.note = "The displayed address belongs to the link. Select the entire link to remove it.".into();
                self.note_error = true;
                return;
            }
            if let Some(mut doc) = (!invalid_restore).then(|| {
                crate::rte::replace_projected(&before, &projected, &old, start..end, &body[start..after])
            }).flatten() {
                Self::restore_plain_edit_origins(&mut doc, &projected, body, (start, end, after));
                let (visible, quote) = QuoteView::project_for_textarea(&self.writing_projection(&doc, body), body);
                if visible == body && self.body_image_blocks_match(&doc, body) {
                    self.quote = quote;
                    self.rich_body_text = Some(body.into());
                    let removed_formatting = formatted_content_removed(&before, &doc);
                    if step != before_step && crate::rte::origin::has_annotations(&before) {
                        let old_quote = QuoteView::project_for_textarea(&projected, &old).1;
                        self.keep_body_snapshot(before_step, &before, old_quote.as_ref());
                    }
                    if step.is_some() && step != before_step && before.blocks.iter().any(|b| b.has_formatting()) {
                        let old_quote = QuoteView::project_for_textarea(&projected, &old).1;
                        let bytes = snapshot_bytes(&before, old_quote.as_ref());
                        if bytes <= mdshared_ui::textarea::MAX_UNDO_BYTES {
                            self.body_step_before = Some((before_step, before, old_quote, bytes));
                        }
                    }
                    if removed_formatting {
                        if let (Some(step), Some((id, old, quote, _))) = (step, self.body_step_before.take()) {
                            self.keep_body_snapshot(id, &old, quote.as_ref());
                            self.finish_formatting_undo(step, &doc);
                        }
                    }
                    compose::commit_rich_document(doc);
                    self.body_dirty = false;
                    return;
                }
            }
            unmapped = Some((before, projected, old, (start, end, after)));
        }
        self.images_dirty.set(true);
        let mut doc = self.rebuild_rich_doc();
        if self.quote.as_ref().is_some_and(|q| !q.alive(self.body.text())) { self.quote = None; }
        if let Some((before, old_projection, old, edit)) = unmapped {
            if step != before_step && crate::rte::origin::has_annotations(&before) {
                let old_quote = QuoteView::project_for_textarea(&old_projection, &old).1;
                self.keep_body_snapshot(before_step, &before, old_quote.as_ref());
            }
            let body = self.body.text();
            Self::restore_plain_edit_origins(&mut doc, &old_projection, body, edit);
            let projected = self.writing_projection(&doc, body);
            if let Some(span) = quote::signature_bytes(&old_projection, &old) {
                let span = quote::shift_signature(span, edit);
                if !span.is_empty() { quote::mark_signature_bytes(&mut doc, &projected, body, span); }
            }
            let mut restored = doc.clone();
            let mut lost_formatting = quote::restore_unchanged_formatting(&mut restored, &projected, body, &before, &old_projection, &old, edit);
            if self.body_projection_matches(&restored) {
                doc = restored;
            } else {
                lost_formatting |= formatted_content_removed(&before, &doc);
            }
            if !self.body_projection_matches(&doc) {
                doc = self.rebuild_rich_doc();
                lost_formatting |= formatted_content_removed(&before, &doc);
            }
            self.note = if self.quote.as_ref().is_some_and(|q| q.normalized_prefix(body)) {
                    "The quote prefix edit was not applied."
                } else if lost_formatting { "Your text was kept. Formatting was removed from the edited part of the draft." }
                else if invalid_restore { "Your text was kept. The saved formatting snapshot did not match." }
                else { "Your text was kept while the draft was rebuilt." }.into();
            self.note_error = true;
            if lost_formatting || invalid_restore {
                if let Some(step) = step {
                    if Some(step) != before_step {
                        let old_quote = QuoteView::project_for_textarea(&old_projection, &old).1;
                        self.keep_body_snapshot(before_step, &before, old_quote.as_ref());
                    } else if let Some((id, old, quote, _)) = self.body_step_before.take() {
                        self.keep_body_snapshot(id, &old, quote.as_ref());
                    }
                    self.finish_formatting_undo(step, &doc);
                }
            }
            self.rich_body_text = (has_draft_formatting(&doc) || crate::rte::origin::has_annotations(&doc)).then(|| self.body.text().into());
        }
        if !self.body_projection_matches(&doc) {
            doc = self.rebuild_rich_doc();
            if self.note.is_empty() {
                self.note = "Your text was kept while the draft was rebuilt.".into();
                self.note_error = true;
            }
        }
        compose::commit_rich_document(doc);
        if let Some(q) = self.quote.as_mut() { q.track(self.body.text()); }
        self.body_dirty = false;
    }

    fn body_projection_matches(&self, doc: &crate::rte::model::Doc) -> bool {
        let body = self.body.text();
        if !self.body_image_blocks_match(doc, body) { return false; }
        let displayed = self.image_boundary_text(body);
        crate::rte::quote::QuoteView::project_for_textarea(&self.writing_projection(doc, body), &displayed).0 == displayed
    }

    fn body_image_blocks_match(&self, doc: &crate::rte::model::Doc, body: &str) -> bool {
        use crate::rte::model::Kind;
        if self.images.is_empty() && !body.contains('▧') { return true; }
        let displayed = crate::rte::image_markers().find_iter(body).map(|token| {
            self.images.iter().find(|image| image.marker == token.as_str()).map(|image| &image.block.kind)
        });
        let actual = doc.blocks.iter().filter_map(|block| {
            matches!(&block.kind, Kind::Image(image) if image.cid.is_some() && image.blob_id.is_some())
                .then_some(Some(&block.kind))
        });
        displayed.eq(actual)
    }

    fn sync_quote_fold(&mut self, anchor: crate::rte::quote::FoldAnchor) {
        use crate::rte::{model::Kind, quote::QuoteView};
        let mut doc = crate::rte::doc();
        if let Some(open) = doc.blocks.iter_mut().find_map(|block| {
            if let Kind::Quoted { open, .. } = &mut block.kind { Some(open) } else { None }
        }) { *open = anchor.open; }
        let body = self.body.text();
        let projected = self.writing_projection(&doc, body);
        let (_, quote) = QuoteView::project_for_textarea(&projected, body);
        self.quote = quote.or_else(|| self.quote.take());
        if let Some(q) = &mut self.quote { q.restore_anchor(anchor, body); }
        if !self.body_projection_matches(&doc) {
            doc = self.rebuild_rich_doc();
            self.note = "Your text was kept while the draft was rebuilt.".into();
            self.note_error = true;
        }
        self.rich_body_text = Some(self.body.text().into());
        self.images_dirty.set(true);
        self.body_dirty = false;
        compose::commit_rich_document(doc);
    }

    /// Image markers are atomic paragraphs in MIME, including when a textarea edit
    /// has joined a marker to adjacent text. Compare their structural line breaks
    /// without resetting the native textarea or its undo history.
    fn image_boundary_text<'a>(&self, body: &'a str) -> std::borrow::Cow<'a, str> {
        if self.images.is_empty() { return body.into(); }
        let mut fixed = String::new();
        let mut start = 0;
        for token in crate::rte::image_markers().find_iter(body) {
            if !self.images.iter().any(|image| image.marker == token.as_str()) { continue; }
            fixed.push_str(&body[start..token.start()]);
            if !fixed.is_empty() && !fixed.ends_with('\n') { fixed.push('\n'); }
            fixed.push_str(token.as_str());
            if token.end() < body.len() && body.as_bytes()[token.end()] != b'\n' { fixed.push('\n'); }
            start = token.end();
        }
        if start == 0 { return body.into(); }
        fixed.push_str(&body[start..]);
        fixed.into()
    }

    fn rebuild_rich_doc(&self) -> crate::rte::model::Doc {
        let body = self.body.text();
        let mut doc = match &self.quote {
            Some(q) => q.doc(body),
            None => crate::rte::model::Doc::from_text(body),
        };
        self.restore_inline_blocks(&mut doc);
        doc
    }

    fn finish_formatting_undo(&mut self, step: StepId, doc: &crate::rte::model::Doc) {
        if self.body_projection_matches(doc) {
            let quote = self.quote.clone();
            self.keep_body_snapshot(Some(step), doc, quote.as_ref());
        }
        self.seal_body_edit();
    }

    fn keep_body_snapshot(&mut self, step: Option<StepId>, doc: &crate::rte::model::Doc, quote: Option<&crate::rte::quote::QuoteView>) {
        if self.writing_edits.iter().any(|(id, ..)| *id == step) { return; }
        let bytes = snapshot_bytes(doc, quote);
        if bytes + self.writing_edits.iter().map(|(_, _, _, n)| n).sum::<usize>() <= 2 * mdshared_ui::textarea::MAX_UNDO_BYTES {
            self.writing_edits.push((step, doc.clone(), quote.cloned(), bytes));
        }
    }

    // Keep the native undo steps and the rich model aligned when several edits arrive
    // between autosaves. Ordinary unformatted input still syncs at the usual boundaries.
    pub(super) fn sync_formatted_body(&mut self) {
        if self.body_dirty && compose::plain_text_only() { return self.sync_body(); }
        if !compose::rich_editor_enabled() || !self.body_dirty { return; }
        if self.pending_quote_fold.is_some() { self.sync_body(); return; }
        if self.rich_body.is_some() {
            if compose::has_linked_files() { self.sync_body(); }
            return;
        }
        if !self.writing_edits.is_empty()
            || (self.rich_body_text.is_some() && crate::rte::with(|e| e.doc.blocks.iter().any(|b| b.has_formatting()))) {
            let large_quote = self.quote.as_ref().is_some_and(|q| q.origin.html.len() + q.origin.text.len() >= 512 * 1024);
            if large_quote && self.rich_body_text.as_ref().is_some_and(|old| {
                crate::rte::with(|e| crate::rte::quote::can_defer_reply_edit(&e.doc, old, self.body.text()))
            }) { return; }
            // Autosave and explicit Save/Send sync the deferred text as one burst.
            // Edits that can remove formatting still sync at each native step.
            self.sync_body();
        }
    }

    fn sync_legacy_body(&mut self) {
        if !self.body_dirty { return; }
        if let Some(rich) = &self.rich_body {
            crate::rte::set_doc(rich.full_doc());
            self.body_dirty = false;
            return;
        }
        let replacement = self.body_replacement_range.take();
        let step = self.writing_state();
        let previous = std::mem::replace(&mut self.body_doc_step, step);
        if step != previous {
            let doc = crate::rte::doc();
            if crate::rte::origin::has_annotations(&doc)
                || doc.blocks.iter().any(|b| matches!(b.kind, crate::rte::model::Kind::Quoted { .. })) {
                let (_, quote) = crate::rte::quote::QuoteView::lift(&self.writing_projection(&doc, self.body.text()));
                self.keep_body_snapshot(previous, &doc, quote.as_ref());
            }
        }
        if let Some((_, doc, quote, _)) = self.writing_edits.iter().rev().find(|(id, ..)| *id == step) {
            let body = self.body.text();
            let (visible, _) = crate::rte::quote::QuoteView::lift(&self.writing_projection(doc, body));
            if crate::rte::quote::clean(&visible).trim_end_matches('\n') == body.trim_end_matches('\n') {
                self.quote.clone_from(quote);
                crate::rte::set_doc(doc.clone());
                self.rich_body_text = Some(body.into());
                self.body_dirty = false;
                return;
            }
        }
        let mut signature = None;
        let mut origin_edit = None;
        if let Some(old) = self.rich_body_text.take() {
            let body = self.body.text();
            if body == old {
                self.rich_body_text = Some(old);
                self.body_dirty = false;
                return;
            }
            let (start, end, after) = Self::body_edit_region(&old, body, replacement);
            let before = crate::rte::doc();
            let projected = self.writing_projection(&before, &old);
            signature = crate::rte::quote::signature_bytes(&projected, &old)
                .map(|span| crate::rte::quote::shift_signature(span, (start, end, after)));
            if let Some(mut doc) = crate::rte::replace_projected(&before, &projected, &old, start..end, &body[start..after]) {
                Self::restore_plain_edit_origins(&mut doc, &projected, body, (start, end, after));
                let (visible, quote) = crate::rte::quote::QuoteView::lift(&self.writing_projection(&doc, body));
                let fold_state = |quote: &Option<crate::rte::quote::QuoteView>| quote.as_ref().filter(|q| q.foldable()).map(|q| q.open);
                if visible.trim_end_matches('\n') == body.trim_end_matches('\n')
                    && fold_state(&quote) == fold_state(&self.quote) {
                    self.quote = quote;
                    if let Some(q) = &mut self.quote { q.track(body); }
                    self.rich_body_text = Some(body.into());
                    crate::rte::set_doc(doc);
                    self.body_dirty = false;
                    return;
                }
            }
            origin_edit = Some((projected, (start, end, after)));
        }
        let mut doc = match &self.quote {
            Some(q) => q.doc(self.body.text()),
            None => crate::rte::model::Doc::from_text(self.body.text()),
        };
        if self.quote.as_ref().is_some_and(|q| !q.alive(self.body.text())) { self.quote = None; }
        self.images_dirty.set(true);
        self.restore_inline_blocks(&mut doc);
        if let Some((old, edit)) = origin_edit {
            Self::restore_plain_edit_origins(&mut doc, &old, self.body.text(), edit);
        }
        if let Some(span) = signature.filter(|span| !span.is_empty()) {
            let projected = self.writing_projection(&doc, self.body.text());
            crate::rte::quote::mark_signature_bytes(&mut doc, &projected, self.body.text(), span);
            self.rich_body_text = Some(self.body.text().into());
        }
        if crate::rte::origin::has_annotations(&doc) || self.quote.is_some() {
            self.rich_body_text = Some(self.body.text().into());
        }
        crate::rte::set_doc(doc);
        if let Some(q) = self.quote.as_mut() { q.track(self.body.text()); }
        self.body_dirty = false;
    }

    fn restore_plain_edit_origins(doc: &mut crate::rte::model::Doc, old: &crate::rte::model::Doc, body: &str, edit: (usize, usize, usize)) {
        use crate::rte::{model::Kind, origin};
        if old.blocks.iter().any(|block| block.kind.is_atomic() || !matches!(block.kind, Kind::Para))
            || !origin::has_annotations(old) { return; }
        let mut spans = origin::projected(old);
        origin::edit(&mut spans, edit);
        origin::restore(doc, body.trim_end_matches('\n'), &spans);
    }

    fn body_edit_region(old: &str, body: &str, exact: Option<(usize, usize, usize)>) -> (usize, usize, usize) {
        exact.filter(|&(start, end, after)| {
            old.get(..start).is_some_and(|head| body.get(..start) == Some(head))
                && old.get(end..).is_some_and(|tail| body.get(after..) == Some(tail))
        }).unwrap_or_else(|| crate::rte::quote::edit_region(old, body))
    }

    fn marker_counts(&self, text: &str) -> Vec<usize> {
        let mut counts = vec![0; self.images.len()];
        if !counts.is_empty() {
            for token in crate::rte::image_markers().find_iter(text) {
                if let Some(i) = self.images.iter().position(|image| image.marker == token.as_str()) {
                    counts[i] += 1;
                }
            }
        }
        counts
    }

    fn refresh_image_counts(&self) {
        if self.images_dirty.replace(false) {
            for (image, count) in self.images.iter().zip(self.marker_counts(self.body.text())) {
                image.occurrences.set(count);
            }
        }
    }

    fn visible_images(&self) -> impl Iterator<Item = &InlineImage> {
        self.refresh_image_counts();
        self.images.iter().filter(|image| image.occurrences.get() != 0)
    }

    // Include both boundary paragraphs. A replacement can merge two paragraphs or split one.
    fn edited_paragraphs(text: &str, range: std::ops::Range<usize>) -> &str {
        let start = text[..range.start].rfind('\n').map_or(0, |i| i + 1);
        let end = text[range.end..].find('\n').map_or(text.len(), |i| range.end + i);
        &text[start..end]
    }

    pub(super) fn body_replacement(&self, replaced: std::ops::Range<usize>) -> BodyReplacement {
        let text = self.body.text();
        let markers = if self.images.is_empty() {
            Vec::new()
        } else {
            self.refresh_image_counts();
            self.marker_counts(Self::edited_paragraphs(text, replaced.clone()))
        };
        BodyReplacement { old_len: text.len(), replaced, markers }
    }

    pub(super) fn track_replacement(&mut self, edit: BodyReplacement, typed: &str) {
        let text = self.body.text();
        let start = edit.replaced.start;
        let Some(n) = text.len().checked_sub(edit.old_len - edit.replaced.len()) else {
            self.track_quote();
            return;
        };
        let end = start + n;
        let range = start..end;
        if text.get(range.clone()) != Some(typed) {
            self.track_quote();
            return;
        }
        if !self.images.is_empty() {
            let counts = self.marker_counts(Self::edited_paragraphs(text, range));
            for ((image, before), after) in self.images.iter().zip(edit.markers).zip(counts) {
                image.occurrences.set(image.occurrences.get().saturating_sub(before) + after);
            }
        }
        self.body_replacement_range = Some((start, edit.replaced.end, end));
        if let Some(q) = self.quote.as_mut().filter(|_| self.rich_body.is_none()) { q.track_replacement(text, edit.old_len, edit.replaced, end); }
        self.spelling.body_changed();
    }

    pub(super) fn replace_body_range(&mut self, range: std::ops::Range<usize>, text: &str) -> bool {
        let edit = self.body_replacement(range.clone());
        if !self.replace_preview(range, text) { return false; }
        self.retain_draft();
        self.track_replacement(edit, text);
        self.body_dirty = true;
        true
    }

    pub(crate) fn writing_target(&mut self) -> super::composer_writing::Target {
        use crate::assistant::prompts::{ComposeDetails, ComposeDoc};
        self.sync_body();
        let body = self.body.text();
        let (quote_at, quote_end) = match &self.rich_body {
            Some(rich) => rich.quote_span().unwrap_or((body.len(), body.len())),
            None => self.quote.as_ref().map_or((body.len(), body.len()), |q| q.span(body)),
        };
        let before_quote = &body[..quote_at];
        let projected = self.writing_projection(&crate::rte::doc(), body);
        let marked = crate::rte::quote::signature_bytes(&projected, body).map(|span| span.start);
        let separator = || signature_separator(before_quote)
            .or_else(|| signature_separator(&body[quote_end..]).map(|at| quote_end + at));
        let (boundary, require_selection) = match marked.or_else(separator) {
            Some(at) => (Some(at), false),
            None => {
                let identity_index = match &self.draft_sender {
                    Some(address) => compose::identity_by("", address),
                    None => Some(self.from_index),
                };
                let identity = identity_index.and_then(compose::identity_signature);
                let (plain, html) = identity.as_ref().map(|(plain, html)| (plain.as_str(), html.as_str())).unwrap_or_default();
                let html_text = crate::rte::html::html_text(html);
                let signatures = [plain, &html_text].map(crate::rte::quote::clean);
                let boundary = legacy_signature_start(before_quote, &signatures)
                    .or_else(|| legacy_signature_start(&body[quote_end..], &signatures).map(|at| quote_end + at));
                let possible = !plain.trim().is_empty() || !html_text.trim().is_empty();
                (boundary, compose::reopened() || (boundary.is_none() && possible))
            }
        };
        let signature_at = boundary.map_or(quote_at, |at| at.min(quote_at));
        let before_signature = &before_quote[..signature_at];
        let own = before_signature.trim_end();
        let mut selection = self.body.selection();
        let selected = !selection.is_empty() && !body[selection.clone()].trim().is_empty();
        if selected && signature_at < quote_at && selection.end == signature_at {
            // A selection through the preceding newline must leave the signature in its
            // own block. Ending on the signature's first position would merge its runs.
            selection.end = before_signature.trim_end_matches('\n').len().max(selection.start);
        }
        let protected = selected && (selection.end > signature_at || self.rich_body.as_ref().map_or_else(
            || self.images.iter().any(|image| {
                body.match_indices(&image.marker).any(|(i, s)| selection.start < i + s.len() && selection.end > i)
            }),
            |rich| rich.intersects_image(&selection),
        ));
        let has_images = self.rich_body.as_ref().map_or_else(
            || self.images.iter().any(|image| before_signature.contains(&image.marker)),
            |rich| rich.intersects_image(&(0..signature_at)),
        );
        let blocked = if !selected && require_selection { Some("Select the text to rewrite — mdmail can't tell where your signature starts") }
            else if protected { Some("Select text outside the quote, signature or inline image.") }
            else if !selected && has_images { Some("This draft contains inline images. Select a passage to edit while keeping the images in place.") }
            else { None };
        let range = if selected { selection } else { 0..own.len() };
        let quote = self.quote.as_ref().map_or_else(String::new, |q| {
            if q.open && self.rich_body.is_none() { body[quote_at..quote_end].chars().take(crate::assistant::prompts::MAX_QUOTE).collect() }
            else { q.origin.text.chars().take(crate::assistant::prompts::MAX_QUOTE).collect() }
        });
        let fields = self.form();
        let from = if fields.from_custom {
            format!("{} <{}>", fields.from_name, fields.from_email)
        } else { compose::from_list().get(self.from_index).cloned().unwrap_or_default() };
        let to = crate::recipients::split_recipients(&self.text(Fld::To), ",");
        super::composer_writing::Target {
            original: body.into(), range: range.clone(), blocked,
            doc: ComposeDoc { selection: if selected && !protected { body[range].into() } else { String::new() },
                own: if has_images || require_selection { String::new() } else { own.into() }, quote },
            details: ComposeDetails { from, to, subject: fields.subject },
        }
    }

    fn writing_projection(&self, doc: &crate::rte::model::Doc, body: &str) -> crate::rte::model::Doc {
        let mut projected = doc.clone();
        if self.images.is_empty() { return projected; }
        let mut occurrences = crate::rte::image_markers().find_iter(body)
            .filter_map(|token| self.images.iter().find(|image| image.marker == token.as_str())).peekable();
        for block in &mut projected.blocks {
            if occurrences.peek().is_some_and(|image| image.block.kind == block.kind) {
                let signature = block.signature;
                *block = crate::rte::model::Block::para(&occurrences.next().unwrap().marker);
                block.signature = signature;
            }
        }
        projected
    }

    pub(crate) fn apply_writing(&mut self, target: &super::composer_writing::Target, text: &str) -> bool {
        use crate::rte::quote::clean;
        if target.blocked.is_some() || self.body.text() != target.original || text.trim().is_empty() { return false; }
        if let Some(rich) = &self.rich_body {
            if rich.intersects_image(&target.range) { return false; }
            let text = clean(text);
            if text.trim().is_empty() { return false; }
            if self.body.text().get(target.range.clone()) == Some(text.as_str()) { return true; }
            if !self.replace_body_range(target.range.clone(), &text) { return false; }
            self.sync_body();
            self.note.clear();
            return true;
        }
        self.sync_body();
        let before = crate::rte::doc();
        let projected = self.writing_projection(&before, &target.original);
        let mut text = clean(text);
        // A new draft body goes above a signature already at the first visible line.
        if target.range.is_empty() && !target.original.is_empty() && !target.original.starts_with('\n') {
            text.push_str("\n\n");
        }
        let Some(doc) = crate::rte::replace_projected(&before, &projected, &target.original, target.range.clone(), &text) else { return false };
        self.commit_doc_edit(before, doc, &target.original, target.range.clone())
    }

    /// Put an edited document into the text area as one undoable step: `doc` is `before` changed
    /// over `range` of `original` (the text now in the area).
    fn commit_doc_edit(&mut self, before: crate::rte::model::Doc, doc: crate::rte::model::Doc, original: &str, range: std::ops::Range<usize>) -> bool {
        use crate::rte::quote::QuoteView;
        let (new, quote) = QuoteView::lift(&self.writing_projection(&doc, original));
        if new == original { return true; }
        let prefix = &original[..range.start];
        let suffix = &original[range.end..];
        let (range, preview) = match new.strip_prefix(prefix).and_then(|s| s.strip_suffix(suffix)) {
            Some(preview) => (range.clone(), preview),
            // A rich block can change its plain projection, such as list numbering.
            None => (0..original.len(), new.as_str()),
        };
        let old_id = self.writing_state();
        let old_bytes = (!self.writing_edits.iter().any(|(id, ..)| *id == old_id))
            .then(|| snapshot_bytes(&before, self.quote.as_ref()));
        let new_bytes = snapshot_bytes(&doc, quote.as_ref());
        let total = self.writing_edits.iter().map(|(_, _, _, bytes)| bytes).sum::<usize>();
        if total + old_bytes.unwrap_or(0) + new_bytes > 2 * mdshared_ui::textarea::MAX_UNDO_BYTES { return false; }
        let changed = self.body.replace_range(range, preview);
        let step = self.take_body_undo_events();
        if !changed { return false; }
        self.retain_draft();
        if let Some(id) = step {
            if let Some(bytes) = old_bytes { self.writing_edits.push((old_id, before, self.quote.clone(), bytes)); }
            self.writing_edits.push((Some(id), doc.clone(), quote.clone(), new_bytes));
        }
        self.quote = quote;
        self.rich_body_text = Some(self.body.text().into());
        self.body_doc_step = self.writing_state();
        compose::commit_rich_document(doc);
        self.body_dirty = false;
        self.images_dirty.set(true);
        self.spelling.body_changed();
        self.note.clear();
        true
    }

    fn restore_inline_blocks(&self, doc: &mut crate::rte::model::Doc) {
        use crate::rte::model::{Block, Kind};
        let markers = crate::rte::image_markers();
        let mut blocks = Vec::with_capacity(doc.blocks.len());
        for block in std::mem::take(&mut doc.blocks) {
            if block.kind != Kind::Para {
                blocks.push(block);
                continue;
            }
            let text = block.text();
            if !markers.is_match(&text) {
                blocks.push(block);
                continue;
            }
            let mut written = String::new();
            let mut start = 0;
            for token in markers.find_iter(&text) {
                written.push_str(&text[start..token.start()]);
                if let Some(image) = self.images.iter().find(|image| image.marker == token.as_str()) {
                    if !written.is_empty() {
                        let mut plain = Block::para(&std::mem::take(&mut written));
                        plain.signature = block.signature;
                        blocks.push(plain);
                    }
                    let mut image = image.block.clone();
                    image.signature |= block.signature;
                    blocks.push(image);
                }
                start = token.end();
            }
            written.push_str(&text[start..]);
            if !written.is_empty() {
                let mut plain = Block::para(&written);
                plain.signature = block.signature;
                blocks.push(plain);
            }
        }
        doc.blocks = blocks;
    }

    pub fn inline_previews(&self) -> Vec<(String, String, String)> {
        if compose::plain_text_only() { return Vec::new(); }
        if let Some(body) = &self.rich_body { return body.inline_previews(); }
        self.images.iter().filter_map(|image| {
            if image.thumbnail.is_some() { return None; }
            let crate::rte::model::Kind::Image(data) = &image.block.kind else { return None };
            Some((data.cid.clone()?, data.blob_id.clone()?, data.mime.clone()))
        }).collect()
    }

    pub fn set_inline_preview(&mut self, cid: &str, bitmap: crate::ui_types::Raster) {
        for image in &mut self.images {
            if matches!(&image.block.kind, crate::rte::model::Kind::Image(data) if data.cid.as_deref() == Some(cid)) {
                image.thumbnail = Some(bitmap.clone());
            }
        }
    }

    pub fn set_inline_preview_bytes(&mut self, cid: &str, bytes: Vec<u8>) {
        if let Some(body) = &mut self.rich_body { body.set_inline_bytes(cid, bytes); }
    }

    pub fn step_inline_image(&mut self, forward: bool) {
        let n = self.visible_images().count();
        if n == 0 { return; }
        self.image_page = if forward { (self.image_page + 1) % n } else { (self.image_page + n - 1) % n };
    }

    /// The body again from `compose`'s document (a signature went into it): the quote is taken
    /// out of it again, folded or open as it was.
    pub fn reload_body(&mut self) {
        self.reload_body_with_editor(compose::rich_editor_enabled());
    }

    pub(super) fn refresh_signature(&mut self) {
        self.sync_body();
        // A custom address still uses the selected identity for submission.
        let Some(change) = compose::change_signature(self.from_index as i32) else { return };
        if let Some(rich) = self.rich_body.as_mut() {
            rich.apply_format(|editor| editor.rebase_signature(&change));
            self.sync_rich_preview();
            self.body_dirty = true;
            self.sync_body();
        } else {
            self.rebase_textarea_signature(&change);
        }
        for edit in &mut self.template_edits {
            for state in [&mut edit.before, &mut edit.after] {
                change.apply(&mut state.doc, &mut Default::default());
            }
        }
    }

    fn rebase_textarea_signature(&mut self, change: &compose::SignatureChange) {
        use crate::rte::quote::{self, QuoteView};

        let note = self.note.clone();
        let note_error = self.note_error;
        let mut current = 0;
        self.seal_body_edit();
        let mut templates = std::mem::take(&mut self.template_edits);
        while self.body.undo() {
            self.take_body_undo_events();
            self.body_dirty = true;
            self.sync_body();
            current += 1;
        }
        // TextArea's native operations own their history. Replay those existing revisions
        // with the automatic signature rebased, retaining the redo branch and selections.
        let mut revisions = Vec::new();
        loop {
            let original = self.body.text();
            let selection = self.body.selection();
            let mut doc = crate::rte::doc();
            change.apply(&mut doc, &mut Default::default());
            let (text, quote) = QuoteView::lift(&self.writing_projection(&doc, original));
            let (start, end, after) = quote::edit_region(original, &text);
            let mapped = |at: usize| {
                if at <= start { at } else if at >= end { after + at - end } else { start }
            };
            revisions.push((self.body.undo_head(), doc, text, quote, mapped(selection.start)..mapped(selection.end)));
            if !self.body.redo() { break; }
            self.take_body_undo_events();
            self.body_dirty = true;
            self.sync_body();
        }
        let mut steps_after = 0;
        for (i, (old_step, doc, text, quote, selection)) in revisions.into_iter().enumerate() {
            let changed = if i == 0 {
                self.set_textarea_body(&text);
                self.pending_quote_fold = None;
                false
            } else {
                let (from, to, end) = quote::edit_region(self.body.text(), &text);
                let changed = self.body.replace_range(from..to, &text[from..end]);
                self.take_body_undo_events();
                changed
            };
            if let Some(old_step) = old_step {
                for edit in templates.iter_mut().filter(|edit| edit.history == Some(TemplateBodyStep::Text(old_step))) {
                    edit.history = if changed { self.body.undo_head().map(TemplateBodyStep::Text) } else { None };
                }
            }
            if i > current && changed { steps_after += 1; }
            self.body.select_range(selection);
            self.keep_body_snapshot(self.writing_state(), &doc, quote.as_ref());
            self.quote = quote;
            self.rich_body_text = Some(text);
            self.body_dirty = false;
            compose::commit_rich_document(doc);
        }
        for _ in 0..steps_after {
            self.body.undo();
            self.take_body_undo_events();
            self.body_dirty = true;
            self.sync_body();
        }
        self.template_edits = templates;
        self.note = note;
        self.note_error = note_error;
        self.images_dirty.set(true);
        self.spelling.body_changed();
    }

    fn reload_body_with_editor(&mut self, rich_enabled: bool) {
        let doc = crate::rte::doc();
        let rich = has_draft_formatting(&doc);
        let rich_body = opt_in_body(&doc, rich_enabled);
        let (text, quote, mut images) = lift_body(doc);
        for image in &mut images {
            image.thumbnail = self.images.iter().find(|old| old.block == image.block)
                .and_then(|old| old.thumbnail.clone());
        }
        self.images = images;
        self.set_textarea_body(&text);
        self.install_rich_body(rich_body);
        self.rich_body_text = rich.then_some(text);
        self.body.set_caret(0);
        self.quote = quote;
        self.spelling.body_changed();
        self.images_dirty.set(true);
        self.body_dirty = false;
    }

    /// Whether the "•••" pill shows: a reply has its original folded away or open.
    /// The draft holds a quoted original (the formatting body's own block, or the text area's).
    fn has_quote(&self) -> bool {
        match &self.rich_body {
            Some(rich) => rich.quote_state().is_some(),
            None => self.quote.is_some(),
        }
    }

    pub fn quote_pill(&self) -> bool {
        match &self.rich_body {
            Some(rich) => rich.quote_state().is_some_and(|(_, cite)| cite),
            None => self.quote.as_ref().is_some_and(|q| q.foldable()),
        }
    }

    /// The formatting body's quote menu rows: "Remove quoted text" (one undo step) and "Edit
    /// quoted text", which moves the draft to the text area, where the quote's lines are text.
    pub(super) fn quote_action(&mut self, action: QuoteAction) -> bool {
        if action == QuoteAction::EditAsText && self.unresolved_clipboard_images() {
            self.note = "Retry or remove unuploaded inline images before switching to plain-text editing.".into();
            self.note_error = true;
            return false;
        }
        let Some(rich) = self.rich_body.as_mut() else { return false; };
        match action {
            QuoteAction::Remove => {
                if !rich.remove_quote() { return false; }
                // AI writing, the greeting and the own-text checks stop using the original
                self.quote = None;
                self.sync_rich_preview();
            }
            QuoteAction::EditAsText => {
                if rich.quote_state().is_none() { return false; }
                if rich.quote_state().is_some_and(|(open, _)| !open) { rich.set_quote_open(true); }
                self.body_dirty = true;
                self.sync_body();
                self.reload_body_with_editor(false);
            }
        }
        self.body_dirty = true;
        self.retain_draft();
        self.note.clear();
        true
    }

    /// Follows an edit of the body (one at a time, so the quote's place is known).
    pub fn track_quote(&mut self) {
        self.body_replacement_range = None;
        self.spelling.body_changed();
        self.images_dirty.set(true);
        if let Some(q) = self.quote.as_mut() { q.track(self.body.text()); }
    }

    /// The pill: folds the open quote away, or opens the folded one in the body's text.
    pub fn toggle_quote(&mut self) {
        if compose::rich_editor_enabled() { return self.toggle_rich_quote(); }
        let Some(q) = self.quote.as_mut() else { return };
        let (text, caret) = (self.body.text().to_string(), self.body.caret().0);
        let (new, caret) = if q.open { q.fold(&text, caret) } else { q.unfold(&text, caret) };
        if new != text {
            // one undo step over the changed part: what the user typed before stays undoable
            let (p, oe, ne) = crate::rte::quote::edit_region(&text, &new);
            self.replace_preview(p..oe, &new[p..ne]);
            if self.body.text() != new { self.set_textarea_body(&new); }
        }
        self.body.set_caret(caret);
        self.track_quote();
        self.body_dirty = true;
        self.note.clear();
    }

    fn toggle_rich_quote(&mut self) {
        use crate::rte::{model::Kind, quote::edit_region};
        if let Some(rich) = self.rich_body.as_mut() {
            // the formatting editor holds the original as one block: the pill folds or opens it
            let Some((open, true)) = rich.quote_state() else { return; };
            if rich.set_quote_open(!open) {
                if let Some(q) = self.quote.as_mut() { q.open = !open; }
                self.sync_rich_preview();
                self.body_dirty = true;
                self.note.clear();
                self.sync_body();
            }
            return;
        }
        self.sync_body();
        let before = crate::rte::doc();
        let old_quote = self.quote.clone();
        let Some(q) = self.quote.as_mut() else { return; };
        let text = self.body.text().to_owned();
        let before_anchor = q.fold_anchor(&text);
        let caret = self.body.caret().0;
        let (new, caret) = if q.open { q.fold(&text, caret) } else { q.unfold(&text, caret) };
        if new == text { return; }
        let (start, end, after) = edit_region(&text, &new);
        let mut doc = before.clone();
        let Some(open) = doc.blocks.iter_mut().find_map(|block| {
            if let Kind::Quoted { open, .. } = &mut block.kind { Some(open) } else { None }
        }) else { self.quote = old_quote; return; };
        *open = q.open;
        if !self.replace_preview(start..end, &new[start..after]) {
            self.quote = old_quote;
            return;
        }
        self.body.set_caret(caret);
        self.track_quote();
        if !self.body_projection_matches(&doc) {
            // Rebuild the view of the same quote with the new fold state.
            // If its visible text still differs, revert the toggle as one edit.
            if let Some(q) = &self.quote {
                doc = q.doc(self.body.text());
                self.restore_inline_blocks(&mut doc);
            }
            if !self.body_projection_matches(&doc) {
                self.body_menu_action(mdshared_ui::textarea::MenuAction::Undo);
                self.quote = old_quote;
                self.track_quote();
                return;
            }
        }
        let step = self.writing_state();
        if let (Some(id), Some(q)) = (step, &self.quote) {
            self.quote_folds.push(QuoteFoldStep { id, before: before_anchor, after: q.fold_anchor(&new) });
        }
        self.body_doc_step = step;
        self.rich_body_text = Some(new);
        self.body_dirty = false;
        self.note.clear();
        compose::commit_rich_document(doc);
    }

    /// The pill's tooltip.
    pub fn quote_tip(&self) -> &'static str {
        let open = match &self.rich_body {
            Some(rich) => rich.quote_state().is_some_and(|(open, _)| open),
            None => self.quote.as_ref().is_some_and(|q| q.open),
        };
        if open { "Hide trimmed content" } else { "Show trimmed content" }
    }

    /// The fields shown, in tab order.
    pub fn shown_fields(&self) -> Vec<Fld> {
        Fld::ALL.into_iter().filter(|&field| self.field_shown(field)).collect()
    }

    fn field_shown(&self, field: Fld) -> bool {
        match field {
            Fld::Cc => self.show_cc,
            Fld::Bcc => self.show_bcc,
            _ => true,
        }
    }

    pub(super) fn reveal_field(&mut self, field: Fld) {
        match field {
            Fld::Cc => self.show_cc = true,
            Fld::Bcc => self.show_bcc = true,
            _ => return,
        }
        self.head_focus = None;
    }

    pub(super) fn reveal_recipient_error(&mut self, field: Fld) {
        self.reveal_field(field);
        self.head_focus = None;
    }

    /// The focus stops, in tab order.
    pub fn stops(&self) -> Vec<Part> { self.stops_for(false) }

    /// Records `part` as the last editable focus target if it accepts text input.
    pub fn remember_editable_focus(&mut self, part: Part) {
        if matches!(part, Part::Field(_) | Part::Body | Part::Find | Part::OverName | Part::OverAddr) {
            self.last_editable_focus = Some(part);
        }
    }

    /// The focus stops, in tab order (`popped_out`: the draft is in its own window, whose title
    /// row owns Close, Put back and AI).
    pub fn stops_for(&self, popped_out: bool) -> Vec<Part> {
        let mut v = Vec::new();
        if !popped_out && !self.compact {
            v.push(Part::Close);
            if popout_supported() { v.push(Part::PopOut); }
            if self.writing_enabled { v.push(Part::Ai); }
        }
        if self.over.is_some() {
            if !self.sub_address_edit { v.push(Part::OverName); }
            v.extend([Part::OverAddr, Part::OverDone, Part::OverCancel]);
        }
        else { v.extend([Part::From, Part::Override]); }
        v.push(Part::Field(Fld::To));
        v.extend(self.parts.iter().filter_map(|(part, _)| matches!(part, Part::FixDomain(..)).then_some(*part)));
        if !self.field_shown(Fld::Cc) { v.push(Part::CcBcc); }
        if !self.field_shown(Fld::Bcc) { v.push(Part::BccLink); }
        v.extend(self.shown_fields().into_iter().filter(|f| *f != Fld::To).map(Part::Field));
        if self.find.is_some() { v.extend([Part::Find, Part::FindPrev, Part::FindNext, Part::FindClose]); }
        v.push(Part::Body);
        for (part, _) in &self.parts {
            let Part::BodyImage(index, ImageAction::Preview) = *part else { continue; };
            if v.contains(part) { continue; }
            v.push(*part);
            v.extend(self.parts.iter().filter_map(|(part, _)| matches!(part,
                Part::BodyImage(i, action) if *i == index && *action != ImageAction::Preview).then_some(*part)));
        }
        // the formatting toolbar comes after the body, so Tab from Subject goes straight to the text
        if let Some(editor) = self.format_editor() {
            let bar = if self.compact { &Format::COMPACT[..] } else { &Format::BAR };
            v.extend(bar.iter().copied().filter(|part| part.enabled(editor)).map(Part::Format));
        }
        if self.compact && self.rect(Part::Proofread).is_some() { v.push(Part::Proofread); }
        if self.rect(Part::FormatMore).is_some() { v.push(Part::FormatMore); }
        if self.quote_pill() { v.push(Part::Quote); }
        if self.proofreading { v.extend([Part::SpellingPrev, Part::SpellingNext]); }
        v.extend(self.parts.iter().filter(|(p, _)| matches!(p, Part::ImagePrev | Part::ImageNext | Part::ImageRetry | Part::ImageRemoveFailed)).map(|(p, _)| *p));
        v.extend((0..self.att_count as u16).map(Part::AttRemove));
        v.push(Part::Send);
        if self.rect(Part::More).is_some() { v.extend([Part::Attach, Part::More]); }
        else {
            v.extend([Part::Schedule, Part::Attach, Part::FromFiles, Part::Templates, Part::Priority, Part::Options]);
            if self.offers_file_in() { v.push(Part::FileIn); }
            if !self.compact { v.push(Part::Proofread); }
            v.push(Part::Discard);
        }
        if self.compact && !popped_out { v.push(Part::Close); }
        v
    }

    pub fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        // the send warnings dialog is modal: only its own parts answer
        let modal = self.warn.is_some();
        if !modal && self.over_suggestions(x, y) {
            let s = self.sugg.as_ref().unwrap();
            return Some(s.row_at(x, y).map_or(Part::SuggPopup, Part::Sugg));
        }
        self.parts.iter().rev()
            .filter(|(p, _)| !modal || warning_part(*p))
            .filter(|(p, _)| !matches!(p, Part::Sugg(_)))
            .filter(|(p, _)| !Self::head_part(*p) || self.head_view.contains(x, y))
            .find(|(_, r)| r.contains(x, y)).map(|(p, _)| *p)
    }

    fn head_part(part: Part) -> bool {
        matches!(part, Part::Field(_) | Part::From | Part::Override | Part::OverName | Part::OverAddr |
            Part::OverDone | Part::OverCancel | Part::CcBcc | Part::BccLink |
            Part::Chip(..) | Part::ChipX(..) | Part::FixDomain(..) | Part::Find | Part::FindClose | Part::FindPrev | Part::FindNext)
    }

    pub(super) fn field_event_rect(&self, part: Part, event: &mdshared_ui::host::Event) -> Option<Rect> {
        if matches!(*event, mdshared_ui::host::Event::Press { x, y, .. } if !self.head_view.contains(x, y)) {
            return None;
        }
        self.rect(part)
    }

    pub(super) fn layout_state(&self) -> serde_json::Value {
        let rect = |r: Rect| serde_json::json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h});
        serde_json::json!({
            "compact": self.compact, "recipient_view": rect(self.head_view), "recipient_scroll": self.head_scroll,
            "recipient_message": self.required_rect.map(rect), "attachment_view": rect(self.att_view),
            "save_note": self.save_rect.map(rect), "body": rect(self.body_rect),
            "controls": self.parts.iter().map(|(part, r)| (format!("{part:?}"), rect(*r)))
                .collect::<std::collections::BTreeMap<_, _>>(),
        })
    }

    /// A part's rect from the last frame, or an empty one.
    pub fn parts_rect(&self, part: Part) -> Rect { self.rect(part).unwrap_or_default() }

    pub(super) fn image_parts(&self) -> impl Iterator<Item = (Part, Rect)> + '_ {
        self.parts.iter().copied().filter(|(part, _)| matches!(part, Part::BodyImage(..)))
    }

    pub fn rect(&self, part: Part) -> Option<Rect> {
        if part == Part::Body { return Some(self.body_rect); }
        // the dialog's parts are pushed last (`draw_menus`): they come before the form's
        if warning_part(part) {
            return self.parts.iter().rev().find(|(p, _)| *p == part).map(|(_, r)| *r);
        }
        self.parts.iter().find(|(p, _)| *p == part).map(|(_, r)| *r)
    }

    /// The body's area for the toolkit (also between frames: the last one drawn).
    pub fn body_area(&self, m: &Metrics, scale: f32) -> Area {
        Area::new(self.body_rect, Face::Ui, m.composer_text_size(), scale)
    }

    pub fn any_menu_open(&self) -> bool {
        self.sugg.is_some() || self.body.menu_open() || self.fields.iter().any(|(_, i)| i.menu_open())
            || self.over.as_ref().is_some_and(|o| o.iter().any(|(_, i)| i.menu_open()))
            || self.find.as_ref().is_some_and(|f| f.1.menu_open())
    }

    pub fn edit_menu_rects(&self) -> impl Iterator<Item = Rect> + '_ {
        self.fields.iter().chain(self.over.iter().flat_map(|over| over.iter()))
            .filter_map(|(_, input)| input.edit_menu_bounds())
            .chain(self.body.edit_menu_bounds())
            .chain(self.find.as_ref().and_then(|find| find.1.edit_menu_bounds()))
    }

    /// The bin pressed: true when it should discard now (blank, or the second press in time);
    /// otherwise it waits for the second press and the note says so.
    pub fn arm_discard(&mut self, now: std::time::Instant) -> bool {
        if !self.should_keep_draft(compose::snapshot().draft_id().is_some(), false) { self.disarm(); return true; }
        let key = self.draft_hash();
        if let Some((t, k)) = self.discard_armed {
            let since = now.saturating_duration_since(t);
            // the second click of a double click is not a second press
            if since < DISCARD_SEPARATE { return false; }
            if since < DISCARD_ARM && k == key { self.disarm(); return true; }
        }
        self.discard_armed = Some((now, key));
        self.note = DISCARD_NOTE.into();
        self.note_error = false;
        false
    }

    /// What the draft holds now (fields, chips, typed text, body, attachments, sender): an armed
    /// bin forgets its press when this changes.
    pub fn draft_hash(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for f in Fld::ALL { self.text(f).hash(&mut h); }
        self.body.text().hash(&mut h);
        self.quote.as_ref().map(|q| q.open).hash(&mut h);
        compose::attachment_rows().hash(&mut h);
        (self.from_index, &self.from_override, self.priority).hash(&mut h);
        h.finish()
    }

    /// The bin's press is forgotten when the draft changed since (call it each frame).
    pub fn check_armed(&mut self) -> bool {
        match self.discard_armed {
            Some((_, k)) if k != self.draft_hash() => self.disarm(),
            _ => false,
        }
    }

    /// Opens the sender override editor, seeded with the sender shown now.
    pub fn open_override(&mut self) {
        self.sub_address_edit = false;
        let (n, e) = match &self.from_override {
            Some(o) => o.clone(),
            None => crate::recipients::split_mailbox(compose::from_list().get(self.from_index).map(String::as_str).unwrap_or("")),
        };
        let mk = |ph: &str, t: &str, timer: &'static str| {
            let mut f = FramedField::new().with_undo().with_placeholder(ph);
            f.field_mut().set_text(t);
            (f, crate::ui::textin::input(timer))
        };
        self.over = Some([mk("Name", &n, "mdmail.field.compose-from-name"), mk("Address", &e, "mdmail.field.compose-from-address")]);
        self.over_error = None;
    }

    pub fn open_sub_address(&mut self) {
        self.open_override();
        self.sub_address_edit = true;
        if let Some(ov) = &mut self.over {
            let mut field = FramedField::new().with_undo().with_placeholder("Sub-address tag");
            field.field_mut().set_text(&compose::sub_tag());
            ov[1].0 = field;
        }
    }

    /// Done in the override editor: the name and address become From (true), or the address is
    /// not one and the editor stays with the reason.
    pub fn commit_override(&mut self) -> bool {
        let Some(ov) = &self.over else { return false };
        if self.sub_address_edit {
            let previous = compose::sub_tag();
            let tag = ov[1].0.text().trim();
            if tag.is_empty() { crate::subaddr::clear_tag(); }
            else if let Err(err) = crate::subaddr::use_tag(tag, &self.text(Fld::To)) {
                self.over_error = Some(err);
                return false;
            }
            if tag != previous {
                self.commit_template_recipients();
                self.retain_draft();
            }
            self.cancel_override();
            return true;
        }
        let typed_name = ov[0].0.text().trim().to_string();
        let addr = ov[1].0.text().trim().to_string();
        let list = crate::recipients::parse_list(&addr);
        let one = list.len() == 1 && list[0].group.is_none() && !addr.ends_with([',', ';']) && !addr.contains([',', ';'])
            && crate::recipients::invalid_addresses(&list).is_empty() && list[0].email.contains('@');
        if !one {
            self.over_error = Some("Enter one address, like name@example.com.".into());
            return false;
        }
        // the address as parsed ("Robin <r@x>" gives r@x); its name when Name is empty
        let entry = &list[0];
        let name = if typed_name.is_empty() { entry.name.trim().to_string() } else { typed_name };
        let from = (name, entry.email.trim().to_string());
        if self.from_override.as_ref() != Some(&from) {
            self.commit_template_recipients();
            self.retain_draft();
        }
        self.from_override = Some(from);
        self.from_chosen = true;
        self.over = None;
        self.over_error = None;
        true
    }

    /// Cancel in the override editor.
    pub fn cancel_override(&mut self) {
        self.over = None;
        self.over_error = None;
        self.sub_address_edit = false;
    }

    /// Anything else happened (or the wait ran out): the bin starts over. True when it was armed.
    pub fn disarm(&mut self) -> bool {
        let was = self.discard_armed.take().is_some();
        if self.note == DISCARD_NOTE { self.note.clear(); }
        was
    }

    /// Priority: Normal, then High, then Low.
    /// "File in folder" is offered on a reply or forward (Bulwark: with the answered message).
    pub fn offers_file_in(&self) -> bool { crate::compose::answering().is_some() }

    /// The footer's File in label: "File in <folder>" once one is picked.
    pub fn file_in_label(&self) -> String {
        match &self.file_in { Some((_, name)) => format!("File in {name}"), None => "File in folder".into() }
    }

    pub fn cycle_priority(&mut self) {
        self.retain_draft();
        self.priority = match self.priority { 0 => 1, 1 => -1, _ => 0 };
        self.note.clear();
    }

    /// "High" or "Low" (empty for Normal): the footer's label.
    pub fn priority_label(&self) -> &'static str {
        match self.priority { 1.. => "High", ..=-1 => "Low", 0 => "" }
    }

    pub(super) fn footer_status(&self) -> &str { chrome_layout::status(self).0 }

    /// The inline reply becomes the full composer (same message, same state).
    pub fn pop_out(&mut self) { self.inline = None; }

    /// The sending identity's display name: the override's, else the chosen identity's.
    pub fn sender_name(&self) -> String {
        match &self.from_override {
            Some((n, _)) => n.clone(),
            None => compose::from_list().get(self.from_index).map(|e| crate::recipients::split_mailbox(e).0).unwrap_or_default(),
        }
    }

    /// Fields and contact sources can change without an edit to the body.
    pub(super) fn spelling_context(&self, contacts: Option<&std::rc::Rc<Sources>>) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for field in [Fld::To, Fld::Cc] {
            self.recip[field as usize].hash(&mut h);
            self.input(field).hash(&mut h);
        }
        self.sender_name().hash(&mut h);
        self.from_addr.hash(&mut h);
        self.from_override.hash(&mut h);
        self.quote.as_ref().map(|q| (&q.origin.lead, q.origin.text.as_ptr(), q.origin.text.len())).hash(&mut h);
        self.rich_body.as_ref().map(|rich| rich.spelling_quote_key()).hash(&mut h);
        contacts.map(std::rc::Rc::as_ptr).hash(&mut h);
        h.finish()
    }

    pub(super) fn recipient_spellings(&self, sources: Option<&Sources>) -> crate::rte::spell::Names {
        let mut names = sources.map(|s| (*s.contact_spellings).clone()).unwrap_or_default();
        for field in [Fld::To, Fld::Cc] { crate::rte::spell::add_recipient_names(&mut names, &self.text(field)); }
        names
    }

    pub(super) fn spelling_names(&self, sources: Option<&Sources>) -> crate::rte::spell::Names {
        use crate::rte::spell::{add_display_name, add_quoted_senders, add_recipient_names};
        let mut names = self.recipient_spellings(sources);
        let sender = self.sender_name();
        if sender.is_empty() {
            let address = self.from_override.as_ref().map_or(self.from_addr.as_str(), |(_, email)| email.as_str());
            add_recipient_names(&mut names, address);
        } else {
            add_display_name(&mut names, &sender);
        }
        if let Some(quote) = &self.quote {
            for line in &quote.origin.lead { add_quoted_senders(&mut names, line); }
            add_quoted_senders(&mut names, &quote.origin.text);
        }
        names
    }

    pub(super) fn spelling_snapshot(&mut self, sources: Option<&Sources>) -> super::composer_spell::Checked {
        let names = self.spelling.cached_names().unwrap_or_else(|| std::sync::Arc::new(self.spelling_names(sources)));
        let mut snapshot = self.spelling.snapshot(self.body.text(), names);
        if let Some(rich) = &self.rich_body { snapshot.quote_regions = rich.spelling_quote_regions(); }
        snapshot
    }

    /// The user's own text, above and below a reply's or forward's quote (a reply may be written
    /// under the quote): what is learned from when it is sent.
    pub fn own_text(&self) -> String {
        if let Some(rich) = &self.rich_body {
            return crate::smart_compose::written_doc(&rich.full_doc());
        }
        let t = self.body.text();
        match self.quote.as_ref().map(|q| q.span(t)) {
            Some((s, e)) => format!("{}\n{}", &t[..s], &t[e.max(s)..]),
            None => t.to_string(),
        }
    }

    /// The user's own addresses (including their other addresses and the sender): a greeting never
    /// names them (reply all leaves them out the same way).
    pub fn own_addresses(&self) -> Vec<String> {
        let mut own = crate::own_addresses();
        own.extend(compose::from_list().iter().map(|e| crate::recipients::split_mailbox(e).1));
        if let Some((_, a)) = &self.from_override { own.push(a.clone()); }
        own
    }

    /// What a suggestion depends on, hashed: To (typed part too), the sender, the body's text.
    fn ghost_key(&self) -> u64 {
        crate::smart_compose::context_key(&self.text(Fld::To), &self.sender_name(), self.body.text())
    }

    /// The completion to suggest at the caret (`smart_compose`), made again after an
    /// edit; none while off, with a selection, an input method composing or the "@" list open,
    /// and not the one just taken and undone at the same place (Tab then moves on).
    pub fn ghost_refresh(&mut self, enabled: bool, contacts: &[(String, String)], style: &crate::smart_compose::Style) {
        use chrono::Timelike;
        self.ghost = None;
        self.ghost_visible = false;
        if !enabled || self.body.has_selection() || self.body.preedit().is_some() { return; }
        let text = self.body.text();
        let caret = self.body.caret().0;
        let quote = self.quote.as_ref().map(|q| q.span(text));
        if crate::smart_compose::spot(text, caret, quote).is_none() { return; }
        let to = self.text(Fld::To);
        let sender = self.sender_name();
        let signature = compose::signature_text(self.from_index);
        let own = self.own_addresses();
        let input = crate::smart_compose::Input {
            text,
            caret,
            quote,
            to: &to,
            contacts,
            own: &own,
            sender: &sender,
            signature: &signature,
            // a reply's original (a forward's was written to someone else)
            original: self.quote.as_ref().filter(|q| q.origin.cite).map_or("", |q| q.origin.text.as_str()),
            hour: chrono::Local::now().hour(),
            key: crate::smart_compose::context_key(&to, &sender, text),
        };
        let g = crate::smart_compose::suggest(&input, style);
        self.ghost = g.filter(|g| self.ghost_taken != Some((g.at, g.key)));
    }

    /// The suggestion, while it still belongs to the text, the caret, To and the sender.
    pub fn ghost_shown(&self) -> Option<&crate::smart_compose::Ghost> {
        let g = self.ghost.as_ref()?;
        if self.rich_body.as_ref().is_some_and(|body| body.editor.focus_block().kind == Kind::Code) { return None; }
        (!self.body_composing() && g.current(self.body.text(), self.body.caret().0, self.body.has_selection(), self.ghost_key())).then_some(g)
    }

    pub(super) fn visible_ghost(&self) -> bool {
        self.ghost_visible && self.ghost_shown().is_some()
    }

    /// Takes the suggestion (Tab, or Right at the end of the line): its text goes in at the caret
    /// as one undo step, the caret after it.
    pub fn ghost_take(&mut self) -> bool {
        let Some(g) = self.ghost.take() else { return false };
        if !g.current(self.body.text(), self.body.caret().0, self.body.has_selection(), self.ghost_key()) { return false; }
        if !self.replace_body_range(g.at..g.at, &g.insert) { return false; }
        // an undo brings back this text and caret: the same suggestion is not offered there again
        self.ghost_taken = Some((g.at, g.key));
        true
    }

    #[cfg(test)]
    pub fn is_blank(&self) -> bool {
        Fld::ALL.iter().all(|f| self.text(*f).trim().is_empty()) && self.body.text().trim().is_empty()
            && compose::attachment_rows().is_empty()
    }

    pub(super) fn retain_draft(&mut self) { self.keep_draft = true; }

    /// User edits are latched, including edits that put a field back to its initial value.
    /// System-populated recipients, signatures and quoted text never count as edits.
    pub(super) fn should_keep_draft(&self, has_saved_draft: bool, uploading: bool) -> bool {
        self.keep_draft || has_saved_draft || !self.recovery.is_empty() || uploading || self.unresolved_clipboard_images()
    }
}

/// What a send warning is about: the setting its "Don't warn me" check turns off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WarnKind { Subject, Placeholder, Attachment, Confirm, Missing, InlineImages }

impl WarnKind {
    pub fn key(self) -> &'static str {
        match self {
            WarnKind::Subject => "emptySubjectWarningEnabled",
            WarnKind::Placeholder => "placeholderWarningEnabled",
            WarnKind::Attachment => "attachmentReminderEnabled",
            WarnKind::Confirm => "sendConfirmation",
            // asked each time: no setting turns it off
            WarnKind::Missing | WarnKind::InlineImages => "",
        }
    }
    pub fn check_label(self) -> &'static str {
        match self {
            WarnKind::Subject => "Don't warn me about an empty subject again",
            WarnKind::Placeholder => "Don't warn me about placeholders again",
            WarnKind::Attachment => "Don't warn me about attachments again",
            WarnKind::Confirm => "Don't ask before sending again",
            WarnKind::Missing | WarnKind::InlineImages => "",
        }
    }
}

/// One warning in the send attempt. Each dialog approves only the warning it displays.
#[derive(Clone, Debug, PartialEq)]
pub struct SendWarn {
    pub kind: WarnKind,
    pub title: String,
    pub msg: String,
    /// The schedule time it was raised for (None: send now): Send anyway repeats it.
    pub at: Option<i64>,
    /// "Don't warn me … again" is ticked.
    pub dont: bool,
    /// The keyboard's place: the check, Back, Send anyway. Back to editing at first (the
    /// default button): an Enter meant for something else never sends.
    pub focus: Part,
    /// The keyboard moved in it: the focus ring shows.
    pub kbd: bool,
    pub hover: Option<Part>,
    /// The dialog part the left button went down on (a click is a press and a release on it).
    pub pressed: Option<Part>,
    pub scroll: f32,
    pub scroll_max: f32,
    scroll_viewport: Rect,
    scroll_pointer: mdshared_ui::scroll::BarPointer,
    pub(super) needs_scroll: bool,
}

struct SendAttempt {
    key: u64,
    send: ReviewedSend,
    warnings: std::collections::VecDeque<SendWarn>,
}

pub(super) struct ReviewedSend {
    pub outgoing: crate::jmap::Outgoing,
    pub delay: u64,
    pub disable_warnings: Vec<&'static str>,
}

pub(super) struct UndoSendBody {
    pub doc: crate::rte::model::Doc,
    failures: Vec<(String, String)>,
    template_html: bool,
}

impl UndoSendBody {
    pub(super) fn has_failed_images(&self) -> bool { !self.failures.is_empty() }

    pub(super) fn keep_local_images(&self, entry: &mut crate::recovery::Entry) {
        entry.keep_local_images(self.doc.blocks.iter().filter_map(|block| {
            let crate::rte::model::Kind::Image(image) = &block.kind else { return None };
            let (_, error) = self.failures.iter().find(|(cid, _)| image.cid.as_ref() == Some(cid))?;
            Some((image, Some(error.as_str())))
        }));
    }
}

/// What the window does with an event while the send warnings dialog is up (`Composer::warn_event`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WarnDo {
    /// The window's own, nothing the dialog covers: resizing, the theme, the window's focus,
    /// closing, a press lost, the pointer leaving.
    Window,
    /// The dialog took it (whatever it was aimed at); `true`: it changed and is drawn again.
    Take(bool),
    /// The dialog took it: press this part of it (the check, Back to editing, Send anyway).
    Act(Part),
}

fn warning_part(part: Part) -> bool {
    matches!(part, Part::WarnDont | Part::WarnBack | Part::WarnSend | Part::WarnImagePrevious | Part::WarnImageNext)
}

/// Height of one failed image's row in the send review.
const IMAGE_REVIEW_ROW: f32 = 66.0;

/// The failed-image review's page: `visible` rows from `first` of `count`. The buttons and keys
/// move a page; the wheel over the rows (`list`) moves a row per row height it has turned.
#[derive(Default)]
struct ImageReviewPage { first: usize, visible: usize, count: usize, list: Rect, pointer: Option<(f32, f32)>, wheel: f32 }

impl ImageReviewPage {
    fn step(&mut self, forward: bool) -> bool {
        self.wheel = 0.0;
        let next = if forward {
            (self.first + self.visible).min(self.count.saturating_sub(self.visible))
        } else {
            self.first.saturating_sub(self.visible)
        };
        std::mem::replace(&mut self.first, next) != next
    }

    /// A wheel turn (`dy` as the host gives it: negative moves on; a wheel's notch, not
    /// `precise`, moves at least a row). None when the pointer is not over the rows.
    fn wheel(&mut self, dy: f32, precise: bool) -> Option<bool> {
        if !self.pointer.is_some_and(|(x, y)| self.list.contains(x, y)) { return None; }
        let dy = if precise { dy } else { dy.signum() * dy.abs().max(IMAGE_REVIEW_ROW) };
        let last = self.count.saturating_sub(self.visible);
        // turning on at the last page, or back at the first, is not saved up for later
        if (dy < 0.0 && self.first >= last) || (dy > 0.0 && self.first == 0) { self.wheel = 0.0; return Some(false); }
        if self.wheel * dy > 0.0 { self.wheel = 0.0; }
        self.wheel -= dy;
        let rows = (self.wheel / IMAGE_REVIEW_ROW).trunc();
        if rows == 0.0 { return Some(false); }
        self.wheel -= rows * IMAGE_REVIEW_ROW;
        let next = (self.first as f32 + rows).clamp(0.0, last as f32) as usize;
        Some(std::mem::replace(&mut self.first, next) != next)
    }
}

#[derive(Default)]
struct MissingReview {
    view: Rect,
    height: f32,
    offset: f32,
    pointer: Option<(f32, f32)>,
    grab: Option<f32>,
}

impl MissingReview {
    fn max_offset(&self) -> f32 { (self.height - self.view.h).max(0.0) }

    fn set_offset(&mut self, offset: f32) -> bool {
        let offset = offset.clamp(0.0, self.max_offset());
        std::mem::replace(&mut self.offset, offset) != offset
    }

    fn scrollbar(&self) -> Option<(Rect, Rect)> {
        mdshared_ui::scroll::scrollbar(self.view, self.height, self.view.h, self.offset)
    }

    fn drag_to(&mut self, y: f32) -> bool {
        let Some(((track, thumb), grab)) = self.scrollbar().zip(self.grab) else { return false };
        self.set_offset(mdshared_ui::scroll::offset_for_thumb(track, thumb.h, y - grab, self.height, self.view.h))
    }

    fn event(&mut self, event: &mdshared_ui::host::Event) -> Option<WarnDo> {
        use mdshared_ui::host::{Button, Event};
        use mdshared_ui::keys::KeyName;
        match event {
            Event::PointerMove { x, y } => {
                let previous = self.pointer.replace((*x, *y));
                if self.grab.is_some() { return Some(WarnDo::Take(self.drag_to(*y))); }
                if let Some((track, _)) = self.scrollbar() {
                    let was_on_bar = previous.is_some_and(|(x, y)| track.contains(x, y));
                    if was_on_bar != track.contains(*x, *y) { return Some(WarnDo::Take(true)); }
                }
            }
            Event::PointerLeave | Event::Focus(false) => { self.pointer = None; self.grab = None; }
            Event::PressLost { .. } => { self.grab = None; }
            Event::Press { x, y, button: Button::Left, .. } => {
                if let Some((_, thumb)) = self.scrollbar().filter(|(track, _)| track.contains(*x, *y)) {
                    self.grab = Some(if thumb.contains(*x, *y) { y - thumb.y } else { thumb.h / 2.0 });
                    self.drag_to(*y);
                    return Some(WarnDo::Take(true));
                }
            }
            Event::Release { button: Button::Left, .. } if self.grab.take().is_some() => return Some(WarnDo::Take(true)),
            Event::Wheel { dy, .. } if self.pointer.is_some_and(|(x, y)| self.view.contains(x, y)) =>
                return Some(WarnDo::Take(self.set_offset(self.offset - dy))),
            Event::Key(key) if self.max_offset() > 0.0 && !key.mods.ctrl && !key.mods.alt => {
                let page = (self.view.h - 24.0).max(1.0);
                let offset = match key.name.as_ref()? {
                    KeyName::Up => self.offset - 24.0,
                    KeyName::Down => self.offset + 24.0,
                    KeyName::PageUp => self.offset - page,
                    KeyName::PageDown => self.offset + page,
                    KeyName::Home => 0.0,
                    KeyName::End => self.max_offset(),
                    _ => return None,
                };
                return Some(WarnDo::Take(self.set_offset(offset)));
            }
            _ => {}
        }
        None
    }
}

impl Composer {
    pub(super) fn send_review_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        let fields = self.saved_form();
        (compose::cheap_key(&fields), compose::content_key(&fields), &self.missing, &self.missing_files, &self.file_in)
            .hash(&mut hash);
        for failure in self.failed_images() { failure.hash(&mut hash); }
        hash.finish()
    }

    pub(super) fn review_send(&mut self, outgoing: crate::jmap::Outgoing, delay: u64, checks: Vec<compose::SendWarning>) -> Option<ReviewedSend> {
        let at = outgoing.send_at;
        let mut warnings = std::collections::VecDeque::new();
        if let Some(why) = &outgoing.missing_attachments {
            warnings.push_back(SendWarn::missing_files(why, &outgoing.missing_files, at));
        }
        warnings.extend(checks.into_iter().map(|check| SendWarn::from_check(check, at)));
        warnings.extend(self.clipboard_image_warning(at));
        let send = ReviewedSend { outgoing, delay, disable_warnings: Vec::new() };
        self.send_attempt = Some(SendAttempt { key: self.send_review_key(), send, warnings });
        self.next_send_warning()
    }

    pub(super) fn approve_send_warning(&mut self) -> Option<ReviewedSend> {
        if self.warn.as_ref().is_some_and(|w| w.needs_scroll) { return None; }
        let warning = self.warn.take()?;
        self.sync_body();
        let key = self.send_review_key();
        let Some(attempt) = self.send_attempt.as_mut().filter(|attempt| attempt.key == key) else {
            self.cancel_send_warning();
            self.note = "The draft changed. Review it before sending.".into();
            self.note_error = true;
            return None;
        };
        if warning.dont && !warning.kind.key().is_empty() {
            attempt.send.disable_warnings.push(warning.kind.key());
        }
        self.next_send_warning()
    }

    pub(super) fn cancel_send_warning(&mut self) {
        self.warn = None;
        self.send_attempt = None;
        self.note.clear();
    }

    fn next_send_warning(&mut self) -> Option<ReviewedSend> {
        if let Some(warning) = self.send_attempt.as_mut()?.warnings.pop_front() {
            self.show_send_warning(warning);
            return None;
        }
        let attempt = self.send_attempt.take()?;
        Some(attempt.send)
    }

    /// Every event while the send warnings dialog is up: it is modal, wherever the keyboard was
    /// (the list, the rail, the title row) and wherever the pointer is. Every key is the
    /// dialog's: Tab and the arrows move in it, Enter and Space press its focused button (Back to
    /// editing at first: only a Tab or a click reaches Send anyway; the arrows only return to Back to editing), Escape is Back to editing, and nothing else acts (Delete, `e`, the `g`
    /// chords, Ctrl+Enter). Every press and wheel turn is the dialog's; only a click on one of
    /// its own parts does anything.
    /// Where the window last saw the pointer, for the failed-image list when no pointer move
    /// reached the dialog since it opened.
    pub fn seed_warn_pointer(&mut self, at: (f32, f32)) {
        if self.image_review.pointer.is_none() { self.image_review.pointer = Some(at); }
    }

    pub fn warn_event(&mut self, event: &mdshared_ui::host::Event) -> WarnDo {
        use mdshared_ui::host::{Button, Event};
        use mdshared_ui::keys::KeyName;
        let hit = match *event {
            Event::PointerMove { x, y } | Event::Press { x, y, .. } | Event::Release { x, y, .. } =>
                self.part_at(x, y).filter(|&p| warning_part(p)),
            _ => None,
        };
        match *event {
            Event::PointerMove { x, y } => self.image_review.pointer = Some((x, y)),
            Event::PointerLeave => self.image_review.pointer = None,
            _ => {}
        }
        let Some(w) = self.warn.as_mut() else { return WarnDo::Window };
        if w.kind == WarnKind::Missing {
            if let Some(outcome) = self.missing_review.event(event) {
                w.pressed = None;
                return outcome;
            }
        }
        let bar = w.scroll_pointer_event(event);
        if bar.over {
            let changed = w.hover.take().is_some() || bar.redraw();
            w.pressed = None;
            return WarnDo::Take(changed);
        }
        match *event {
            Event::PointerMove { .. } => {
                let changed = w.hover != hit || bar.redraw();
                w.hover = hit;
                WarnDo::Take(changed)
            }
            Event::PointerLeave => {
                w.hover = None;
                WarnDo::Window
            }
            // a second press of a double click is nothing: the next warning's Send anyway can lie
            // where this one's did, and two quick clicks must not send past it
            Event::Press { button: Button::Left, clicks, .. } => {
                w.pressed = if clicks >= 2 { None } else { hit };
                WarnDo::Take(false)
            }
            Event::Release { button: Button::Left, .. } => match (w.pressed.take(), hit) {
                (Some(part @ (Part::WarnImagePrevious | Part::WarnImageNext)), Some(q)) if part == q =>
                    WarnDo::Take(self.image_review.step(part == Part::WarnImageNext)),
                (Some(p), Some(q)) if p == q => WarnDo::Act(p),
                _ => WarnDo::Take(false),
            },
            Event::PressLost { .. } => {
                w.pressed = None;
                WarnDo::Window
            }
            Event::Key(ref kp) => {
                let Some(name) = kp.name.clone() else { return WarnDo::Take(false) };
                // Ctrl+Enter (the composer's send) and every other shortcut are nothing here
                if kp.mods.ctrl || kp.mods.alt { return WarnDo::Take(false); }
                match name {
                    KeyName::Tab => { w.step(!kp.mods.shift); WarnDo::Take(true) }
                    KeyName::Up | KeyName::Down | KeyName::PageUp | KeyName::PageDown if w.kind == WarnKind::InlineImages =>
                        WarnDo::Take(self.image_review.step(matches!(name, KeyName::Down | KeyName::PageDown))),
                    // the arrows only come back to Back to editing: Send anyway takes a Tab or a click
                    KeyName::Left | KeyName::Up | KeyName::Right | KeyName::Down => { w.focus = Part::WarnBack; w.kbd = true; WarnDo::Take(true) }
                    KeyName::PageUp if w.scroll_max > 0.0 => w.scroll_by(-w.scroll_viewport.h * 0.8),
                    KeyName::PageDown if w.scroll_max > 0.0 => w.scroll_by(w.scroll_viewport.h * 0.8),
                    KeyName::Home if w.scroll_max > 0.0 => w.scroll_by(-w.scroll_max),
                    KeyName::End if w.scroll_max > 0.0 => w.scroll_by(w.scroll_max),
                    KeyName::Escape if !kp.repeat => WarnDo::Act(Part::WarnBack),
                    // a held key repeats: only the press itself acts (a repeat would send)
                    KeyName::Enter | KeyName::Space if !kp.repeat => {
                        w.kbd = true;
                        WarnDo::Act(w.focus)
                    }
                    _ => WarnDo::Take(false),
                }
            }
            Event::Wheel { dy, precise, .. } if w.kind == WarnKind::InlineImages && dy != 0.0 =>
                WarnDo::Take(self.image_review.wheel(dy, precise).unwrap_or(false)),
            // typed text, the wheel, the other buttons, a native child (the reader's page) asking
            // for the keyboard: nothing behind the dialog gets them
            Event::Wheel { dy, .. } if w.scroll_max > 0.0 => w.scroll_by(-dy),
            Event::Press { .. } | Event::Release { .. } | Event::Wheel { .. } | Event::Text(_) | Event::Preedit(_) | Event::ChildFocus(_) => WarnDo::Take(false),
            _ => WarnDo::Window,
        }
    }
}

impl SendWarn {
    fn image_omission_action(&self) -> (&'static str, Option<String>) {
        let Some(at) = self.at.and_then(chrono::DateTime::from_timestamp_millis) else { return ("Send anyway", None); };
        let local = at.with_timezone(&chrono::Local);
        let when = crate::schedule::label(local, crate::settings::h12(), chrono::Local::now());
        let zone = iana_time_zone::get_timezone().unwrap_or_else(|_| format!("UTC{}", local.offset()));
        ("Schedule without these images", Some(format!("Delivery at {when} · {zone}")))
    }

    fn scroll_pointer_event(&mut self, event: &mdshared_ui::host::Event) -> mdshared_ui::scroll::BarOutcome {
        use mdshared_ui::{host::{Button, Event}, scroll, viewport::Viewport};

        let height = self.scroll_viewport.h;
        let content = height + self.scroll_max;
        let bars = (self.detail_scrollbar(), None);
        let mut viewport = Viewport::new((0.0, f64::from(content)), (0.0, f64::from(height)));
        viewport.offset.1 = f64::from(self.scroll);
        let result = match *event {
            Event::PointerMove { x, y } => self.scroll_pointer.pointer_move(&mut viewport, bars, x, y),
            Event::Press { x, y, button: Button::Left, clicks: 1 } =>
                self.scroll_pointer.press(&mut viewport, bars, x, y, std::time::Instant::now()),
            Event::Release { x, y, button: Button::Left } => self.scroll_pointer.release(bars, x, y),
            Event::PointerLeave => {
                self.scroll_pointer.leave();
                scroll::BarOutcome::default()
            }
            Event::PressLost { .. } | Event::Focus(false) => {
                self.scroll_pointer.cancel();
                scroll::BarOutcome::default()
            }
            _ => scroll::BarOutcome::default(),
        };
        self.scroll = viewport.offset.1 as f32;
        result
    }

    fn scroll_by(&mut self, dy: f32) -> WarnDo {
        self.scroll = (self.scroll + dy).clamp(0.0, self.scroll_max);
        WarnDo::Take(true)
    }

    pub(super) fn detail_scrollbar(&self) -> Option<(Rect, Rect)> {
        let view = self.scroll_viewport;
        mdshared_ui::scroll::scrollbar(view, view.h + self.scroll_max, view.h, self.scroll)
    }

    fn from_check(check: compose::SendWarning, at: Option<i64>) -> SendWarn {
        let mut msg = String::new();
        let (kind, title) = match check {
            compose::SendWarning::Confirm => (WarnKind::Confirm, "Send this message now?".into()),
            compose::SendWarning::Subject => (WarnKind::Subject, "The subject is empty.".into()),
            compose::SendWarning::Placeholder(found) => {
                msg = format!("{}.", found.join(", "));
                (WarnKind::Placeholder, "Still to fill in".into())
            }
            compose::SendWarning::Attachment => (WarnKind::Attachment, "Mentions an attachment, but no file is attached.".into()),
        };
        SendWarn { kind, title, msg, at, dont: false, focus: Part::WarnBack, kbd: false, hover: None, pressed: None,
            scroll: 0.0, scroll_max: 0.0, scroll_viewport: Rect::default(), scroll_pointer: Default::default(), needs_scroll: false }
    }

    /// The dialog's title.
    pub fn heading(&self) -> &'static str {
        match self.kind {
            WarnKind::Confirm => "Send this message?",
            WarnKind::Missing => "Send without the attachments?",
            WarnKind::InlineImages if self.at.is_some() => "Schedule without the failed images?",
            WarnKind::InlineImages => "Send without the failed images?",
            _ => "Send this message anyway?",
        }
    }

    /// Tab (or Shift+Tab) in the dialog.
    pub fn step(&mut self, forward: bool) {
        // a warning no setting turns off has no check to stop on
        let order: &[Part] = if self.kind.key().is_empty() { &[Part::WarnBack, Part::WarnSend] } else { &[Part::WarnDont, Part::WarnBack, Part::WarnSend] };
        let n = order.len() as i32;
        let i = order.iter().position(|p| *p == self.focus).unwrap_or(n as usize - 2) as i32;
        self.focus = order[(i + if forward { 1 } else { -1 }).rem_euclid(n) as usize];
        self.kbd = true;
    }

    /// The original's attachments could not be copied into the account that sends (a reply or
    /// forward of another account's message, `Shell::carry_answered`): Send asks first, Back to
    /// editing the default; asked every time until the composer is sent or changed.
    pub fn missing(why: &str, at: Option<i64>) -> SendWarn {
        SendWarn { kind: WarnKind::Missing, title: "The original's attachments are not attached.".into(), msg: why.to_string(), at,
            dont: false, focus: Part::WarnBack, kbd: false, hover: None, pressed: None,
            scroll: 0.0, scroll_max: 0.0, scroll_viewport: Rect::default(), scroll_pointer: Default::default(), needs_scroll: false }
    }

    fn missing_files(why: &str, files: &[(String, usize)], at: Option<i64>) -> SendWarn {
        if files.is_empty() { return Self::missing(&format!("Not copied: {why}"), at); }
        let msg = files.iter().map(|(file, _)| {
            file.chars().map(|ch| if ch.is_control() { ' ' } else { ch }).collect::<String>()
        }).collect::<Vec<_>>().join("\n");
        Self::missing(&msg, at)
    }
}

/// The dialog's width (the mockup's 500) and its room inside.
const WARN_W: f32 = 500.0;
const WARN_PAD: f32 = 24.0;

/// The send warning as a dialog of the builder: Sending anyway is risky but no deletion, so
/// Back to editing is the accent and the default.
pub(super) fn warn_dialog(heading: &str, content_h: f32) -> super::dialog::Dialog {
    super::confirm::dialog_with(heading, "", "Back to editing", "Send anyway", super::confirm::Tone::Careful).width(WARN_W).content(content_h.max(1.0))
}

fn draw_inline_image_warning(p: &mut Painter, pal: &Palette, window: Rect, c: &mut Composer, w: &SendWarn, high_contrast: bool) {
    let Some(body) = c.rich_body.as_ref() else { return };
    const ROW: f32 = IMAGE_REVIEW_ROW;
    let (action, delivery) = w.image_omission_action();
    let schedule_space = if delivery.is_some() { 22.0 } else { 0.0 };
    let count = body.failed_image_review().count();
    // Allow for the dialog margins, heading, paging controls and fixed footer.
    let rows = ((window.h - 240.0 - schedule_space) / ROW).floor().max(1.0) as usize;
    let visible = rows.min(count);
    let paging = visible < count;
    let first = c.image_review.first.min(count - visible);
    c.image_review.first = first;
    c.image_review.visible = visible;
    c.image_review.count = count;
    let height = 36.0 + schedule_space + ROW * visible as f32 + if paging { 36.0 } else { 0.0 };
    let dlg = super::confirm::dialog_with(w.heading(), "", "Back to editing", action, super::confirm::Tone::Careful).width(WARN_W).content(height);
    let button_index = |part| match part { Part::WarnBack => Some(0), Part::WarnSend => Some(1), _ => None };
    let look = super::dialog::Look {
        disabled: 0, hover: w.hover.and_then(button_index), pressed: w.pressed.and_then(button_index),
        focus: if w.kbd || high_contrast { button_index(w.focus) } else { None },
    };
    let (frame, _) = dlg.frame(p, pal, window, 13.0, look, 1.0, super::kit::key("inline-image-warn"));
    let area = frame.content;
    let clip = p.clip(area);
    p.text(Face::Ui, tk::TEXT, area.x, area.y + 12.0, &w.title, pal.danger, area.w);
    if let Some(delivery) = delivery { p.text(Face::Ui, tk::TEXT, area.x, area.y + 28.0, &delivery, pal.text, area.w); }
    let mut y = area.y + 32.0 + schedule_space;
    c.image_review.list = Rect::new(area.x, y, area.w, ROW * visible as f32);
    for (position, image, error) in body.failed_image_review().skip(first).take(visible) {
        let tile = Rect::new(area.x, y + 4.0, 64.0, 52.0);
        p.rbox(tile, tk::RADIUS_SM, pal.hover);
        if let Some(raster) = crate::rte::image_pixels(image) {
            let scale = (tile.w / raster.width() as f32).min(tile.h / raster.height() as f32);
            let (width, height) = (raster.width() as f32 * scale, raster.height() as f32 * scale);
            let preview = Rect::new(tile.cx() - width / 2.0, tile.cy() - height / 2.0, width, height);
            p.image(raster.as_raw(), raster.width(), raster.height(), preview, tk::RADIUS_SM, 1.0);
        } else {
            p.icon(icons::IMAGE, 16.0, tile.cx(), tile.cy(), pal.muted);
        }
        let x = tile.right() + 12.0;
        let width = area.right() - x;
        let name = format!("Image {position} · {}", image.name);
        p.text(Face::Semibold, tk::TEXT, x, y + 15.0, &name, pal.text, width);
        let row_clip = p.clip(Rect::new(x, y + 28.0, width, ROW - 28.0));
        p.paragraph_wrapped(Face::Ui, tk::TEXT_SMALL, x, y + 28.0, width, error, pal.muted, Wrap::Anywhere);
        p.restore(row_clip);
        y += ROW;
    }
    if paging {
        let summary = format!("{}–{} of {count}", first + 1, first + visible);
        p.text_center(Face::Ui, tk::TEXT_SMALL, Rect::new(area.x, y, area.w, 30.0), &summary, pal.muted);
        for (part, label, enabled) in [
            (Part::WarnImagePrevious, "Previous", first > 0),
            (Part::WarnImageNext, "Next", first + visible < count),
        ] {
            let width = button::width(p, label, button::Kind::Subtle);
            let x = if part == Part::WarnImagePrevious { area.x } else { area.right() - width };
            let rect = Rect::new(x, y, width, 30.0);
            button::draw(p, pal, rect, label, button::Kind::Subtle, button::Look {
                hovered: w.hover == Some(part), pressed: w.pressed == Some(part), disabled: !enabled, ..Default::default()
            });
            if enabled { c.parts.push((part, rect)); }
        }
    }
    p.restore(clip);
    dlg.finish(p, pal, &frame);
    c.parts.push((Part::WarnBack, frame.buttons[0]));
    c.parts.push((Part::WarnSend, frame.buttons[1]));
}

/// Draws the send warnings dialog over the window and lays out its parts.
fn draw_warn(p: &mut Painter, pal: &Palette, window: Rect, c: &mut Composer, high_contrast: bool) {
    use mdshared_ui::gfx::Wrap;
    use mdshared_ui::infobar::{self, InfoBar, Severity};
    use mdshared_ui::scroll;
    // this frame's parts only (nothing else clears them while another view is up)
    c.parts.retain(|(p, _)| !warning_part(*p));
    let Some(w) = c.warn.clone() else { return };
    if w.kind == WarnKind::InlineImages {
        draw_inline_image_warning(p, pal, window, c, &w, high_contrast);
        return;
    }
    let nominal = mdshared_ui::overlay::dialog_card(WARN_W, 0.0, window.w, window.h);
    let inner_w = nominal.w - 2.0 * mdshared_ui::overlay::DIALOG_PAD;
    let detail_w = (inner_w - 56.0).max(1.0);
    let bar = (w.kind != WarnKind::Confirm).then(|| {
        let message = if w.kind == WarnKind::Placeholder { "" } else { &w.msg };
        let bar = InfoBar::new(Severity::Warning, &w.title, message).closable(false);
        if matches!(w.kind, WarnKind::Attachment | WarnKind::Missing) { bar.icon(icons::CLIP) } else { bar }
    });
    let placeholder_h = if w.kind == WarnKind::Placeholder {
        12.0 + p.paragraph_height_wrapped(Face::Ui, tk::TEXT, detail_w, &w.msg, Wrap::Anywhere)
    } else { 0.0 };
    let bar_h = bar.as_ref().map_or(0.0, |b| b.height(p, inner_w) + placeholder_h);
    // a warning no setting turns off has no "Don't warn me" check
    let check_h = if w.kind.check_label().is_empty() { 0.0 } else { 30.0 };
    let viewport_limit = (window.h - 180.0 - check_h).max(40.0);
    let row_view_h = if w.kind == WarnKind::Placeholder { bar_h.min(viewport_limit) } else { bar_h };
    let content_h = row_view_h + check_h + if bar.is_some() { 14.0 } else { 0.0 };
    let dlg = warn_dialog(w.heading(), content_h);
    let is = |part| w.hover == Some(part);
    let needs_scroll = w.kind == WarnKind::Placeholder && w.scroll < bar_h - viewport_limit - 0.5;
    let look = super::dialog::Look { disabled: if needs_scroll { 2 } else { 0 },
        hover: if is(Part::WarnBack) { Some(0) } else if is(Part::WarnSend) { Some(1) } else { None },
        pressed: match w.pressed { Some(Part::WarnBack) => Some(0), Some(Part::WarnSend) => Some(1), _ => None },
        focus: (w.kbd || high_contrast).then_some(if w.focus == Part::WarnSend { 1 } else { 0 }).filter(|_| w.focus != Part::WarnDont),
    };
    let (frame, _) = dlg.frame(p, pal, window, 13.0, look, 1.0, super::kit::key("send-warn"));
    let (x, y) = (frame.content.x, frame.content.y);
    let inner_w = frame.content.w;
    let viewport = Rect::new(x, y, inner_w, row_view_h.min((frame.content.h - check_h).max(0.0)));
    let look = infobar::Look { high_contrast, ..Default::default() };
    if let Some(b) = &bar {
        if w.kind == WarnKind::Missing {
            let review = &mut c.missing_review;
            review.view = frame.content;
            let width = if bar_h > review.view.h { inner_w - 12.0 } else { inner_w };
            review.height = b.height(p, width);
            review.set_offset(review.offset);
            let clip = p.clip(review.view);
            let r = Rect::new(x, y - review.offset, width, review.height);
            infobar::draw_infobar_with(p, pal, r, b, look);
            if let Some((track, thumb)) = review.scrollbar() {
                let active = review.grab.is_some() || review.pointer.is_some_and(|(x, y)| track.contains(x, y));
                mdshared_ui::scroll::draw_scrollbar(p, pal, track, thumb, active);
            }
            p.restore(clip);
        } else if w.kind == WarnKind::Placeholder {
            let scroll_max = (bar_h - viewport.h).max(0.0);
            let offset = w.scroll.min(scroll_max);
            if let Some(w) = &mut c.warn {
                w.scroll = offset;
                w.scroll_max = scroll_max;
                w.scroll_viewport = viewport;
                w.needs_scroll = needs_scroll;
            }
            let width = inner_w - if scroll_max > 0.0 { 12.0 } else { 0.0 };
            let clip = p.clip(viewport);
            let r = Rect::new(x, y - offset, width, bar_h);
            infobar::draw_infobar_with(p, pal, r, b, look);
            p.paragraph_wrapped(Face::Ui, tk::TEXT, x + 36.0, r.y + 35.0, detail_w, &w.msg, pal.text, Wrap::Anywhere);
            if let Some((track, thumb)) = scroll::scrollbar(viewport, bar_h, viewport.h, offset) {
                scroll::draw_scrollbar(p, pal, track, thumb, w.scroll_pointer.active().0);
            }
            p.restore(clip);
        } else {
            infobar::draw_infobar_with(p, pal, viewport, b, look);
        }
    }
    let y = viewport.bottom() + if bar.is_some() { 14.0 } else { 0.0 };
    // the check: "Don't warn me ... again"
    let label = w.kind.check_label();
    let chk = Rect::new(x - 4.0, y, p.measure(Face::Ui, tk::TEXT, label) + 34.0, check_h);
    if !label.is_empty() {
        if w.hover == Some(Part::WarnDont) { p.rbox(chk, tk::RADIUS, pal.hover); }
        let bx = Rect::new(x, chk.cy() - 8.0, 16.0, 16.0);
        if w.dont {
            p.rbox(bx, tk::RADIUS_SM, pal.accent);
            p.icon(icons::CHECK, 12.0, bx.cx(), bx.cy(), pal.on_accent);
        } else {
            p.frame(bx, tk::RADIUS_SM, pal.popup, super::fieldstyle::rest_edge(pal, high_contrast));
        }
        p.text(Face::Ui, tk::TEXT, bx.right() + 10.0, chk.cy(), label, pal.text, inner_w - 30.0);
        c.parts.push((Part::WarnDont, chk));
        if (w.kbd || high_contrast) && w.focus == Part::WarnDont { mdshared_ui::focus::draw_ring(p, pal, chk, 5.0); }
    }
    dlg.finish(p, pal, &frame);
    c.parts.push((Part::WarnBack, frame.buttons[0]));
    c.parts.push((Part::WarnSend, frame.buttons[1]));
}

/// How it is drawn this frame.
#[derive(Default)]
pub struct Look {
    pub focus: Option<Part>,
    pub ring: bool,
    pub hover: Option<Part>,
    pub pressed: Option<Part>,
    pub caret_on: bool,
    pub high_contrast: bool,
    pub compact: bool,
    /// The composer is open in its own top-level window (no inline header card or inner title bar).
    pub popped_out: bool,
}

/// The label column of a form row (kit `.cfield > .k`).
const LABEL_W: f32 = 56.0;
/// A recipient chip (kit `.token`).
const CHIP_H: f32 = 24.0;
const CHIP_REMOVE_W: f32 = 18.0;

fn chip_label<'a>(chip: &crate::chips::RChip, others: impl Iterator<Item = &'a str>) -> String {
    if chip.kind != 0 || chip.full == chip.label { return chip.label.clone(); }
    let (_, email) = crate::recipients::split_mailbox(&chip.full);
    let Some((_, domain)) = email.rsplit_once('@') else { return chip.label.clone() };
    let mut others = others.peekable();
    if others.peek().is_none() { return chip.label.clone(); }
    let same_domain = others.any(|other| crate::recipients::split_mailbox(other).1.rsplit_once('@')
        .is_some_and(|(_, d)| d.eq_ignore_ascii_case(domain)));
    format!("{} · {}", chip.label, if same_domain { &email } else { domain })
}
/// The narrowest the typing field gets beside the chips before it goes to a line of its own.
const INPUT_MIN: f32 = 140.0;
/// The head bar, a form row's least height, the footer (kit `.compose-foot`).
const HEAD_H: f32 = 45.0;
const ROW_H: f32 = 40.0;
/// The middle of a form row's content (the row is 40 px with its hairline in the last).
const MID: f32 = 19.5;
const FOOT_H: f32 = 56.0;
const COMPACT_FOOT_H: f32 = 49.0;
const COMPACT_FORMAT_H: f32 = 37.0;
pub(super) const COMPACT_WIDTH: f32 = 640.0;
/// The room at the sides of a form row and the footer (kit `.cfield`, `.compose-foot`).
const ROW_PAD: f32 = 12.0;
const ATT_ROW_H: f32 = 34.0;
const SUGG_ROW_H: f32 = 40.0;
const SUGG_PAD: f32 = 4.0;

fn scroll_bar_event(pointer: &mut mdshared_ui::scroll::BarPointer, event: &mdshared_ui::host::Event,
    bar: Option<(Rect, Rect)>, content: f32, height: f32, offset: &mut f32) -> mdshared_ui::scroll::BarOutcome
{
    use mdshared_ui::{host::{Button, Event}, viewport::Viewport};
    let bars = (bar, None);
    let mut view = Viewport::new((0.0, f64::from(content)), (0.0, f64::from(height)));
    view.offset.1 = f64::from(*offset);
    let outcome = match *event {
        Event::PointerMove { x, y } => pointer.pointer_move(&mut view, bars, x, y),
        Event::Press { x, y, button: Button::Left, .. } =>
            pointer.press(&mut view, bars, x, y, std::time::Instant::now()),
        Event::Release { x, y, button: Button::Left } => pointer.release(bars, x, y),
        Event::PointerLeave => { pointer.leave(); Default::default() }
        Event::PressLost { .. } | Event::Focus(false) => { pointer.cancel(); Default::default() }
        _ => Default::default(),
    };
    *offset = view.offset.1 as f32;
    outcome
}

fn suggestion_view(area: Rect, anchor: Rect, count: usize) -> Option<(Rect, usize)> {
    let above = anchor.y - 2.0 - area.y;
    let below = area.bottom() - anchor.bottom() - 2.0;
    let desired = SUGG_ROW_H * count as f32 + 2.0 * SUGG_PAD;
    let up = below < desired && above > below;
    let available = if up { above } else { below };
    let visible = (((available - 2.0 * SUGG_PAD) / SUGG_ROW_H) as usize).min(count);
    if visible == 0 { return None; }
    let height = SUGG_ROW_H * visible as f32 + 2.0 * SUGG_PAD;
    let top = if up { anchor.y - 2.0 - height } else { anchor.bottom() + 2.0 };
    Some((Rect::new(anchor.x, top, anchor.w.min(420.0), height), visible))
}

fn list_thumb(p: &mut Painter, pal: &Palette, view: Rect, first: usize, visible: usize, len: usize) {
    if visible >= len { return; }
    let h = (view.h * visible as f32 / len as f32).max(16.0).min(view.h);
    let y = view.y + (view.h - h) * first as f32 / (len - visible) as f32;
    p.rbox(Rect::new(view.right() - 3.0, y, 2.0, h), tk::RADIUS_HAIR, pal.faint);
}

/// A line of chips in a form row (four above and below it make the row's 40).
const LINE_H: f32 = 32.0;
/// An icon button of the head and the footer.
const ICON_BTN: f32 = tk::BTN_H;
/// The body's room (kit `.editor`: 16 above, 20 at the sides).
const BODY_PAD_Y: f32 = 16.0;
const BODY_PAD_X: f32 = 20.0;
const BODY_PAD_BOTTOM: f32 = 4.0;
const PROOF_STRIP: f32 = 32.0;
/// Space for a legacy inline image thumbnail and its paging buttons.
const IMAGE_PREVIEW_MIN: f32 = 38.0;
/// The "•••" pill (Gmail's, Bulwark's): 24 by 12 drawn, its strip under the body, and the part it
/// answers to.
const QUOTE_W: f32 = 24.0;
const QUOTE_H: f32 = 12.0;
const QUOTE_HIT_W: f32 = 32.0;
const QUOTE_HIT_H: f32 = 20.0;
const QUOTE_STRIP: f32 = 24.0;
/// The body's line height as a multiple of its size (kit `.editor`: 1.6).
pub(crate) const BODY_LINE: f32 = 1.6;
/// Send and its schedule caret (kit `.splitbtn`).
const SEND_W: f32 = 96.0;
const CARET_W: f32 = 32.0;

/// The warning fill and edge of an external recipient's chip (tokens.css `--warning-fill`, and
/// `--warning-line`: the warning ink at 45% over the fill).
fn warning(pal: &Palette, hc: bool) -> (Rgb, Rgb) {
    if hc { return (pal.warn_bg, pal.warn); }
    let fill = tk::warn_fill(pal.dark);
    (fill, mix(fill, pal.warn, 0.45))
}

/// A 1 px `--line` hairline.
fn hairline(p: &mut Painter, pal: &Palette, x: f32, y: f32, w: f32) {
    p.fill(Rect::new(x, y, w, 1.0), pal.line);
}

/// The same avatar as Mail, at chip size. A From label may also contain the address.
fn avatar(p: &mut Painter, cols: &Colours, r: Rect, name: &str, hc: bool) {
    let name = name.split_once(" <").map_or(name, |(n, _)| n).trim();
    let letters = crate::app::initials(name);
    if hc {
        p.rbox(r, (r.w * 0.23).round(), cols.pal.accent);
        p.text_center(Face::Semibold, (r.w * 0.47).round(), r, &letters, cols.pal.on_accent);
    } else {
        super::list::draw_tile(p, cols, r, name, &letters);
    }
}

/// `name` in `w` px: the middle gives way, so the end (the extension) stays.
fn mid_ellipsis(p: &mut Painter, size: f32, name: &str, w: f32) -> String {
    if p.measure(Face::Ui, size, name) <= w { return name.to_string(); }
    let ch: Vec<char> = name.chars().collect();
    let tail_n = name.rsplit_once('.').map(|(_, e)| e.chars().count() + 4).unwrap_or(6).min(ch.len());
    let tail: String = ch[ch.len() - tail_n..].iter().collect();
    let mut head = ch.len() - tail_n;
    while head > 0 {
        let t = format!("{}\u{2026}{tail}", ch[..head].iter().collect::<String>());
        if p.measure(Face::Ui, size, &t) <= w { return t; }
        head -= 1;
    }
    format!("\u{2026}{tail}")
}

/// The file tile colour of an attachment (kit `.bg-pdf` and the rest) and its glyph.
fn file_tile(badge: &str) -> (Rgb, &'static str) {
    use crate::ui::tokens::{file_colour, FileKind};
    match badge {
        "PDF" => (file_colour(FileKind::Pdf), icons::PDF),
        "PNG" | "JPG" | "JPEG" | "GIF" | "WEBP" | "BMP" | "SVG" | "HEIC" => (file_colour(FileKind::Image), icons::IMAGE),
        "XLS" | "XLSX" | "CSV" | "ODS" => (file_colour(FileKind::Sheet), icons::SHEET),
        "ZIP" | "7Z" | "RAR" | "GZ" | "TAR" => (file_colour(FileKind::Archive), icons::ZIP),
        _ => (file_colour(FileKind::Other), icons::DOC),
    }
}

/// The glyph matching a draft's kind (tab, composer header, dock chip).
pub fn title_glyph(title: &str, of: &str) -> &'static str {
    match title {
        "Reply all" => icons::REPLY_ALL,
        "Forward" => icons::FWD,
        "Reply" => icons::REPLY,
        _ if !of.is_empty() => icons::REPLY,
        _ => icons::EDIT,
    }
}

/// The inline reply's compact header over the card (kit: 10 px above and below a 24 px avatar).
const INLINE_HEAD_H: f32 = 45.0;
/// Glyphs the icon set lacks (16 grid): templates, priority flag.
pub(super) const TEMPLATE_ICON: &str = "M8 1l1.5 4.5L14 7l-4.5 1.5L8 13 6.5 8.5 2 7l4.5-1.5L8 1zM13 10v5m-2.5-2.5h5";
const FLAG: &str = "M3.5 14V2.5M3.5 3h8l-2 3 2 3h-8";

/// Draws the composer in `area`: all of it, or (an inline reply) the message's compact header and
/// the form as a card under it (`docs/mockups/compose-inline.html`). When `look.popped_out` is
/// true, draws the form edge-to-edge inside the draft's own window while keeping `c.inline` intact
/// for Put back.
pub fn draw(p: &mut Painter, cols: &Colours, m: &Metrics, area: Rect, c: &mut Composer, look: &Look) -> Option<Rect> {
    let Some(h) = c.inline.clone().filter(|_| !look.popped_out && !look.compact) else { return draw_form(p, cols, m, area, c, look) };
    let pal = &cols.pal;
    p.fill(area, pal.page);
    let bar = Rect::new(area.x, area.y, area.w, INLINE_HEAD_H);
    let av = Rect::new(bar.x + 20.0, bar.cy() - 12.0, 24.0, 24.0);
    avatar(p, cols, av, &h.name, look.high_contrast);
    let nx = av.right() + 8.0;
    let nw = p.text(Face::Semibold, m.text, nx, bar.cy(), &h.name, pal.text, bar.w * 0.4);
    let tw = p.measure(Face::Ui, m.text_small, &h.when);
    p.text(Face::Ui, m.text_small, bar.right() - 20.0 - tw, bar.cy(), &h.when, pal.muted, tw + 1.0);
    let px = nx + nw + 8.0;
    p.text(Face::Ui, m.text, px, bar.cy(), &h.preview, pal.muted, (bar.right() - 20.0 - tw - 12.0 - px).max(0.0));
    hairline(p, pal, area.x, bar.bottom() - 1.0, area.w);
    // the card: 12 px under the header, 16 at the sides (kit: margin 12 16, line, popup shadow)
    let card = Rect::new(area.x + 16.0, bar.bottom() + 12.0, (area.w - 32.0).max(0.0), (area.h - INLINE_HEAD_H - 24.0).max(0.0));
    // elevation::card: the old .4 strength, as the mock's --shadow-popup
    crate::ui::elevation::card(p, card, 8.0, pal.dark);
    p.frame(card, tk::RADIUS_POPUP, pal.page, pal.line);
    let clip = p.clip(card.inset(1.0));
    let r = draw_form(p, cols, m, card.inset(1.0), c, look);
    p.restore(clip);
    r
}

/// Draws the composer form in `area` and lays out its parts (`docs/mockups/compose-new.html`: a head
/// bar, borderless form rows on hairlines, the body on the page, the attachment tray and the
/// footer). Returns the body's caret (for the input method) when the body has the keyboard.
fn draw_form(p: &mut Painter, cols: &Colours, m: &Metrics, area: Rect, c: &mut Composer, look: &Look) -> Option<Rect> {
    if c.body_dirty && compose::plain_text_only() { c.sync_body(); }
    let pal = &cols.pal;
    p.fill(area, pal.page);
    c.parts.clear();
    c.high_contrast = look.high_contrast;
    c.compact = look.compact;
    let hot = |part: Part| look.hover == Some(part);
    let busy = c.busy.is_some();
    let lk = |part: Part| button::Look {
        hovered: hot(part),
        pressed: look.pressed == Some(part) && hot(part),
        disabled: busy && !matches!(part, Part::Close),
        ..Default::default()
    };
    // the fields sit on the page with no box of their own (the toolkit field's fill is the page)
    let mut bare = *pal;
    bare.field = pal.page;
    bare.line = pal.page;
    let (x, w) = (area.x, area.w);
    let field_h = ROW_H;
    let field_mid = if look.compact { field_h / 2.0 } else { MID };
    // ---- the head: the kind icon, title, optional AI, Pop out, and Close (the draft is kept).
    // When popped out into its own window, the window's title row carries these controls instead.
    let mut y = area.y;
    if !look.popped_out && !look.compact {
        let head_glyph = title_glyph(&c.title, &c.of);
        let head_ink = if c.inline.is_some() { pal.muted } else { pal.accent };
        p.icon(head_glyph, 16.0, x + 16.0 + 8.0, y + HEAD_H / 2.0, head_ink);
        let cr = Rect::new(x + w - 8.0 - ICON_BTN, y + (HEAD_H - ICON_BTN) / 2.0, ICON_BTN, ICON_BTN);
        button::draw(p, pal, cr, "", button::Kind::Subtle, lk(Part::Close));
        p.icon(icons::CROSS, 16.0, cr.cx(), cr.cy(), pal.text);
        c.parts.push((Part::Close, cr));
        // Pop out: subtle small labeled button (icon + "Pop out"), falling back to icon-only on
        // very tight widths so the title and AI button never collide at 520 px / 150% text.
        // Only shown on platforms that support a separate compose window.
        let title_x = x + 16.0 + 16.0 + 8.0;
        let mut right_edge = cr.x - 4.0;
        if popout_supported() {
            let pop_label = "Pop out";
            let pop_tw = p.measure(Face::Ui, m.text_small, pop_label).ceil();
            let pop_full_w = 8.0 + 14.0 + 6.0 + pop_tw + 10.0;
            let ai_w = if c.writing_enabled { 44.0 + 4.0 } else { 0.0 };
            let show_pop_label = cr.x - 4.0 - pop_full_w - ai_w - title_x >= 80.0;
            let pop_w = if show_pop_label { pop_full_w } else { ICON_BTN };
            let pr = Rect::new(cr.x - 4.0 - pop_w, cr.y, pop_w, ICON_BTN);
            let pop_ink = if busy { pal.faint } else { pal.text };
            button::draw(p, pal, pr, "", button::Kind::Subtle, lk(Part::PopOut));
            if show_pop_label {
                p.icon(icons::EXTERNAL, 14.0, pr.x + 8.0 + 7.0, pr.cy(), pop_ink);
                p.text(Face::Ui, m.text_small, pr.x + 8.0 + 14.0 + 6.0, pr.cy(), pop_label, pop_ink, pop_tw + 1.0);
            } else {
                p.icon(icons::EXTERNAL, 15.0, pr.cx(), pr.cy(), pop_ink);
            }
            c.parts.push((Part::PopOut, pr));
            right_edge = pr.x - 4.0;
        }
        if c.writing_enabled {
            let rect = Rect::new(right_edge - 44.0, cr.y, 44.0, cr.h);
            button::draw(p, pal, rect, "AI", button::Kind::Subtle, lk(Part::Ai));
            c.parts.push((Part::Ai, rect));
            right_edge = rect.x - 4.0;
        }
        p.text(Face::Semibold, m.text, title_x, y + HEAD_H / 2.0, &c.title, pal.text, (right_edge - title_x - 4.0).max(0.0));
        y += HEAD_H;
        hairline(p, pal, x, y - 1.0, w);
    }
    let label_x = x + ROW_PAD;
    let label_w = LABEL_W.max(p.measure(Face::Ui, m.text, "Subject").ceil());
    let x0 = label_x + label_w + 8.0;
    let right = x + w - ROW_PAD;
    let footer = Footer::layout(p, m, area, c, look);
    let format_h = if look.compact { COMPACT_FORMAT_H }
        else if c.format_editor().is_some() { composer_format::bar_height(w) } else { 0.0 };
    let chip_h = CHIP_H.max((m.text_small * 1.38 + 4.0).ceil());
    let line_h = LINE_H.max(chip_h + 8.0);
    let field_min = field_h.max(line_h + 8.0);

    // Reserve three lines of editable text after the controls around the editor. Keep at
    // least one row in each scrollable area, and reduce the top padding if space is tight.
    let rows_top = y;
    let proof_h = if c.proofreading { PROOF_STRIP } else { 0.0 };
    let strip = if c.quote_pill() { QUOTE_STRIP } else { 0.0 };
    let failed_images = c.failed_clipboard_images();
    let failed_h = if failed_images > 0 { tk::BTN_H_SMALL + 8.0 } else { 0.0 };
    let image_count = if compose::plain_text_only() { 0 } else { c.visible_images().count() };
    let atts = compose::attachment_rows();
    let tray_pad = if atts.is_empty() { 0.0 } else { 4.0 };
    let tray_min = if atts.is_empty() { 0.0 } else { ATT_ROW_H + tray_pad };
    let form_room = footer.top - rows_top - format_h;
    let text_h = 3.0 * (m.composer_text_size() * BODY_LINE).ceil();
    let body_bands = proof_h + strip + failed_h + BODY_PAD_BOTTOM;
    let body_room = form_room - field_min - tray_min;
    let body_pad = (body_room - text_h - body_bands).clamp(0.0, BODY_PAD_Y);
    let body_min = text_h + body_bands + body_pad;
    let preview_min = if image_count > 0 && body_room >= body_min + IMAGE_PREVIEW_MIN { IMAGE_PREVIEW_MIN } else { 0.0 };

    let tray = attachment_layout(p, m, w - 2.0 * ROW_PAD - 8.0, &atts);
    let focused_file = match look.focus { Some(Part::AttRemove(i)) => Some(i as usize), _ => None };
    let previous_row = focused_file.and_then(|i| c.att_rows.get(i).copied());
    c.att_count = tray.len();
    c.att_rows = tray.iter().map(|file| file.row).collect();
    let total_rows = tray.last().map_or(0, |file| file.row + 1);
    // Give the fields two rows before adding a second or third row of attachments.
    let tray_room = form_room - body_min - preview_min - 2.0 * field_min - tray_pad;
    let rows = (tray_room / ATT_ROW_H) as usize;
    let visible = total_rows.min(rows.clamp(1, if look.compact { 2 } else { 3 }));
    if let Some(row) = focused_file.and_then(|i| c.att_rows.get(i).copied())
        .filter(|&row| look.focus != c.att_focus || visible != c.att_visible || Some(row) != previous_row)
    {
        c.att_first = c.att_first.clamp((row + 1).saturating_sub(visible), row);
    }
    c.att_visible = visible;
    c.att_first = c.att_first.min(total_rows - c.att_visible);
    if c.att_pointer.dragging().is_none() { c.att_offset = c.att_first as f32 * ATT_ROW_H; }
    c.att_focus = look.focus;
    let tray_h = tray_pad + c.att_visible as f32 * ATT_ROW_H;
    let tray_top = footer.top - tray_h;
    c.att_view = Rect::new(x + ROW_PAD, tray_top + 3.0, w - ROW_PAD - 5.0, c.att_visible as f32 * ATT_ROW_H);
    // The fields scroll above the fixed formatting row.
    let rows_limit = (tray_top - format_h - body_min - preview_min)
        .clamp(rows_top + field_min, rows_top + if look.compact { 160.0 } else { 240.0 });
    let strong = super::fieldstyle::strong(look.ring, look.high_contrast);
    let parts_before = c.parts.len();
    let recipient_chips = [Fld::To, Fld::Cc, Fld::Bcc].map(|f| c.chips(f));
    let draw_rows = |p: &mut Painter, c: &mut Composer, mut y: f32| {
        let right = right - 6.0;
        // ---- From: the identity, the From menu (identities, masked addresses, another sender) and
        // "Override"; or, while overriding, a name and an address of its own
        if c.over.is_some() {
            p.text(Face::Ui, m.text, label_x, y + field_h / 2.0, "From", pal.muted, label_w);
            let dw = button::width(p, "Done", button::Kind::Primary);
            let cw = button::width(p, "Cancel", button::Kind::Subtle);
            let br = right - dw - 6.0 - cw;
            let nw = ((br - 12.0 - x0) * 0.4).clamp(56.0, 220.0);
            let nr = Rect::new(x0 - 8.0, y + 4.0, nw, field_h - 8.0);
            let ax = if c.sub_address_edit { x0 - 8.0 } else { nr.right() + 8.0 };
            let ar = Rect::new(ax, y + 4.0, (br - 12.0 - ax).max(80.0), field_h - 8.0);
            let over_err = c.over_error.clone();
            if let Some(ov) = c.over.as_mut() {
                for (i, (part, r)) in [(Part::OverName, nr), (Part::OverAddr, ar)].into_iter().enumerate() {
                    if c.sub_address_edit && part == Part::OverName { continue; }
                    let fl = field::Look { focused: look.focus == Some(part), high_contrast: look.high_contrast, ..field::Look::default() };
                    let caret = look.caret_on && fl.focused;
                    super::fieldstyle::draw(p, pal, r, &mut ov[i].0, fl, look.ring, crate::ui::caret::on(caret, r));
                    c.parts.push((part, r));
                }
            }
            let dr = Rect::new(right - dw - 6.0 - cw, y + (field_h - button::HEIGHT) / 2.0, dw, button::HEIGHT);
            button::draw(p, pal, dr, "Done", button::Kind::Primary, lk(Part::OverDone));
            c.parts.push((Part::OverDone, dr));
            let xr = Rect::new(dr.right() + 6.0, dr.y, cw, button::HEIGHT);
            button::draw(p, pal, xr, "Cancel", button::Kind::Subtle, lk(Part::OverCancel));
            c.parts.push((Part::OverCancel, xr));
            y += field_h;
            if let Some(e) = over_err {
                // what is wrong with the address, under the row
                p.text(Face::Ui, m.text_small, x0, y + 8.0, &e, pal.danger, right - x0);
                y += 18.0;
            } else if c.sub_address_edit {
                let tag = c.over.as_ref().map(|ov| ov[1].0.text()).unwrap_or_default();
                let preview = crate::subaddr::preview(&compose::from_address(c.from_index as i32), tag);
                let (recent, suggested) = crate::subaddr::offered(&c.text(Fld::To));
                let hint = if tag.is_empty() {
                    let hints: Vec<_> = suggested.iter().chain(&recent).take(3).map(String::as_str).collect();
                    if hints.is_empty() { crate::subaddr::help_text() } else { format!("Suggested tags: {}", hints.join(", ")) }
                } else { preview };
                p.text(Face::Ui, m.text_small, x0, y + 8.0, &hint, pal.muted, right - x0);
                y += 18.0;
            }
            hairline(p, pal, x, y - 1.0, w);
        } else {
            // a sender of its own (a catch-all reply, a draft's From, a masked address) wins
            let label = match &c.from_override {
                Some((n, e)) if n.trim().is_empty() => e.clone(),
                Some((n, e)) => format!("{n} <{e}>"),
                None => compose::shown_from(c.from_index),
            };
            p.text(Face::Ui, m.text, label_x, y + field_mid, "From", pal.muted, label_w);
            let ow = p.measure(Face::Ui, m.text_small, "Override") + 12.0;
            let orr = Rect::new(right - ow + 6.0, y + 6.0, ow, field_h - 12.0);
            if hot(Part::Override) { p.rbox(orr, m.radius, pal.hover); }
            p.text_center(Face::Ui, m.text_small, orr, "Override", pal.accent);
            c.parts.push((Part::Override, orr));
            let reserve = c.from_note.as_ref().map_or(0.0, |note| p.measure(Face::Ui, m.text_small, note).min(100.0));
            let tw = p.measure(Face::Ui, m.text, &label).min((orr.x - 8.0 - x0 - 60.0 - reserve).max(0.0));
            let fr = Rect::new(x0 - 4.0, y + 6.0, (tw + 29.0 + 32.0).min(orr.x - 8.0 - x0), field_h - 12.0);
            if hot(Part::From) { p.rbox(fr, m.radius, pal.hover); }
            if label.is_empty() {
                // the identities are still being read
                p.text(Face::Ui, m.text, x0, y + field_h / 2.0, &c.ids_note, pal.muted, right - x0);
            } else {
                // kit: a 1 px (transparent) border, the 16 px avatar, 12 px to the text
                avatar(p, cols, Rect::new(x0 + 1.0, y + field_mid - 8.0, 16.0, 16.0), &label, look.high_contrast);
                p.text(Face::Ui, m.text, x0 + 1.0 + 16.0 + 12.0, y + field_mid, &label, pal.text, tw);
                p.icon(icons::DOWN, 12.0, x0 + 1.0 + 16.0 + 12.0 + tw + 14.0, y + field_mid, pal.muted);
                // the identity a draft was written from is gone: the row says it sends from this one
                if let Some(n) = &c.from_note {
                    let nx = x0 + 1.0 + 16.0 + 12.0 + tw + 30.0;
                    p.text(Face::Ui, m.text_small, nx, y + field_mid, n, pal.danger, (orr.x - 8.0 - nx).max(0.0));
                }
            }
            c.parts.push((Part::From, fr));
            y += field_h;
            hairline(p, pal, x, y - 1.0, w);
        }
        // ---- the form: chips, then the field for what is typed
        let mut sugg_anchor = None;
        let mut required_rect = None;
        let mut chip_names = std::collections::HashMap::<String, Vec<&str>>::new();
        for chip in recipient_chips.iter().flatten().filter(|c| c.kind == 0 && c.full != c.label) {
            chip_names.entry(chip.label.to_lowercase()).or_default().push(&chip.full);
        }
        let (wfill, wline) = warning(pal, look.high_contrast);
        let error_ink = tk::danger_ink(pal);
        for fld in c.shown_fields() {
            let top = y;
            p.text(Face::Ui, m.text, label_x, top + field_mid, fld.label(), pal.muted, label_w);
            let mut fr_right = right;
            if fld == Fld::To {
                let mut lx = right;
                for (field, part) in [(Fld::Bcc, Part::BccLink), (Fld::Cc, Part::CcBcc)] {
                    if c.field_shown(field) { continue; }
                    let label = field.label();
                    let lw = p.measure(Face::Ui, m.text_small, label) + 12.0;
                    lx -= lw;
                    let lr = Rect::new(lx + 6.0, top + 6.0, lw, field_h - 12.0);
                    if hot(part) { p.rbox(lr, m.radius, pal.hover); }
                    p.text_center(Face::Ui, m.text_small, lr, label, pal.accent);
                    c.parts.push((part, lr));
                    lx -= 2.0;
                }
                if lx < right { fr_right = lx - 8.0; }
            }
            let required = fld == Fld::To && c.recipient_required && c.recipient_error(fld).is_some();
            if required {
                let error = compose::RECIPIENT_REQUIRED;
                let width = p.measure(Face::Ui, m.text_small, error).ceil();
                let left = fr_right - width - 20.0;
                p.icon(icons::WARN, 13.0, left + 7.0, top + field_mid, error_ink);
                p.text(Face::Ui, m.text_small, left + 18.0, top + field_mid, error, error_ink, width + 1.0);
                fr_right = left - 6.0;
                required_rect = Some(Rect::new(left, top, width + 18.0, field_h));
            }
            let (cl, cr) = (x0, fr_right);
            let mut ly = top + 4.0;
            let mut cx = cl;
            let mut placed = Vec::new();
            let mut hints = Vec::new();
            if fld != Fld::Subject {
                for (i, chip) in recipient_chips[fld as usize].iter().enumerate() {
                    let names = chip_names.get(&chip.label.to_lowercase()).into_iter().flatten().copied()
                        .filter(|full| *full != chip.full);
                    let label = chip_label(chip, names);
                    let tw = p.measure(Face::Ui, m.text_small, &label).min(220.0);
                    // Reserve the remove button's width even while it is hidden.
                    let open = hot(Part::Chip(fld, i as u16)) || hot(Part::ChipX(fld, i as u16)) || chip.selected;
                    let cw = (35.0 + tw + CHIP_REMOVE_W).min(cr - cl);
                    if cx + cw > cr && cx > cl { cx = cl; ly += line_h; }
                    placed.push((i, Rect::new(cx, ly + (line_h - chip_h) / 2.0, cw, chip_h), label, open));
                    cx += cw + 4.0;
                    if chip.kind != 0 { continue; }
                    let (_, email) = crate::recipients::split_mailbox(&chip.full);
                    if let Some(domain) = c.domain_hint(&email) {
                        let text = format!("Did you mean {domain}?");
                        let width = (p.measure(Face::Ui, m.text_small, &text).ceil() + 12.0).min(cr - cl);
                        if cx + width > cr { cx = cl; ly += line_h; }
                        hints.push((Part::FixDomain(fld, i as u16, domain), Rect::new(cx, ly + (line_h - chip_h) / 2.0, width, chip_h), text));
                        cx += width + 4.0;
                    }
                }
                if cx + INPUT_MIN > cr && cx > cl { cx = cl; ly += line_h; }
            }
            // no chip on its line: the field's text lines up with the From line's
            let fx = if cx == cl { x0 - 8.0 } else { cx };
            let r = Rect::new(fx, ly + 1.0, (cr - fx).max(16.0), line_h - 2.0);
            let row_h = (ly + line_h + 4.0 - top).max(field_h);
            let fl = field::Look { focused: look.focus == Some(Part::Field(fld)), high_contrast: look.high_contrast, disabled: c.busy.is_some(), ..field::Look::default() };
            let rowr = Rect::new(x0 - 8.0, top, cr - x0 + 8.0, row_h);
            // the input's rect first (what `rect` finds), then the row: a press between the chips
            // or beside them is the input's (`part_at` takes the last that holds the point)
            c.parts.push((Part::Field(fld), r));
            c.parts.push((Part::Field(fld), rowr));
            for (part, r, text) in hints {
                if hot(part) { p.rbox(r, m.radius, pal.hover); }
                p.text_center(Face::Ui, m.text_small, r, &text, pal.accent);
                c.parts.push((part, r));
            }
            for (i, r, label, open) in placed {
                let chip = &recipient_chips[fld as usize][i];
                let ext = c.external(chip);
                let (bg, edge) = match () {
                    _ if chip.selected => (pal.on, pal.accent),
                    _ if chip.kind == 2 => (pal.hover, pal.danger),
                    _ if ext => (wfill, wline),
                    _ if chip.kind == 1 => (pal.hover, pal.accent),
                    _ => (if hot(Part::Chip(fld, i as u16)) { pal.press } else { pal.hover }, pal.line),
                };
                p.frame(r, chip_h / 2.0, bg, edge);
                avatar(p, cols, Rect::new(r.x + 4.0, r.cy() - 8.0, 16.0, 16.0), &chip.label, look.high_contrast);
                let ink = if chip.kind == 2 { pal.danger } else { pal.text };
                let room = (r.w - 35.0 - CHIP_REMOVE_W).max(0.0);
                let label = mid_ellipsis(p, m.text_small, &label, room);
                p.text(Face::Ui, m.text_small, r.x + 26.0, r.cy(), &label, ink, room);
                c.parts.push((Part::Chip(fld, i as u16), r));
                if open {
                    let xr = Rect::new(r.right() - CHIP_REMOVE_W - 3.0, r.cy() - 9.0, CHIP_REMOVE_W, CHIP_REMOVE_W);
                    if hot(Part::ChipX(fld, i as u16)) { p.rbox(xr, tk::RADIUS_TILE, pal.press); }
                    p.icon(icons::CROSS, 9.0, xr.cx(), xr.cy(), pal.muted);
                    c.parts.push((Part::ChipX(fld, i as u16), xr));
                }
            }
            let caret = look.caret_on && fl.focused;
            // the field's own underline edge (toolkit): drawn on a rect that ends at the row's
            // hairline, so the keyboard's mark sits on it; at rest the page-coloured frame and
            // underline are invisible (the rows have no box)
            let dr = Rect::new(r.x, ly - 2.0, r.w, line_h + 5.0);
            super::fieldstyle::draw_on(p, &bare, pal, dr, &mut c.fields[fld as usize].0, fl, crate::ui::caret::on(caret, dr));
            if required && fl.focused {
                p.fill(Rect::new(dr.x + field::RADIUS, dr.bottom() - 2.0, (dr.w - 2.0 * field::RADIUS).max(0.0), 2.0), error_ink);
            } else if !fl.focused || fl.disabled {
                p.fill(Rect::new(dr.x + field::RADIUS, dr.bottom() - p.px(), (dr.w - 2.0 * field::RADIUS).max(0.0), p.px()), pal.page);
            }
            y = top + row_h;
            if let Some(error) = c.recipient_error(fld).filter(|_| !required) {
                y += p.paragraph(Face::Ui, m.text_small, x0, y, right - x0, &error, error_ink) + 4.0;
            }
            hairline(p, pal, x, y - 1.0, w);
            if c.sugg.as_ref().is_some_and(|s| s.fld == fld) {
                let top = (ly - 4.0).max(rows_top);
                let bottom = y.min(rows_limit);
                if bottom > top { sugg_anchor = Some(Rect::new(x0, top, cr - x0, bottom - top)); }
            }
        }
        if c.copy_notice {
            p.text(Face::Ui, m.text_small, label_x, y + 12.0, "Some formatting and embedded content may be missing.", pal.muted, right - label_x);
            y += 26.0;
            hairline(p, pal, x, y - 1.0, w);
        }
        // ---- the find bar (Ctrl+F), a row of its own
        if c.find.is_some() {
            let fr = Rect::new(x0 - 8.0, y + 4.0, 260.0f32.min(right - x0 - 190.0).max(80.0), 28.0);
            p.text(Face::Ui, m.text, label_x, y + field_h / 2.0, "Find", pal.muted, label_w);
            let fl = field::Look { focused: look.focus == Some(Part::Find), high_contrast: look.high_contrast, ..field::Look::default() };
            let caret = look.caret_on && fl.focused;
            if let Some((ff, _)) = c.find.as_mut() { super::fieldstyle::draw(p, pal, fr, ff, fl, look.ring, crate::ui::caret::on(caret, fr)); }
            c.parts.push((Part::Find, fr));
            let label = c.find_label();
            p.text(Face::Ui, m.text_small, fr.right() + 10.0, fr.cy(), &label, if label == "No results" { pal.danger } else { pal.muted }, (right - fr.right() - 116.0).max(0.0));
            let mut bx = right - 96.0;
            for (part, icon) in [(Part::FindPrev, icons::UP), (Part::FindNext, icons::DOWN), (Part::FindClose, icons::CROSS)] {
                let br = Rect::new(bx, fr.y + 2.0, tk::BTN_H_SMALL, tk::BTN_H_SMALL);
                if hot(part) { p.rbox(br, m.radius, pal.hover); }
                p.icon(icon, 12.0, br.cx(), br.cy(), pal.text);
                c.parts.push((part, br));
                bx += 32.0;
            }
            y += field_h;
            hairline(p, pal, x, y - 1.0, w);
        }
        (y, sugg_anchor, required_rect)
    };
    let viewport = Rect::new(x, rows_top, w, rows_limit - rows_top);
    let clip = p.clip(viewport);
    let scroll = c.head_scroll.round();
    let (mut end, mut sugg_anchor, mut required_rect) = draw_rows(p, c, rows_top - scroll);
    c.head_max = (end + scroll - rows_limit).max(0.0);
    let focused = look.focus.and_then(|f| c.parts[parts_before..].iter().find(|(part, _)| *part == f).map(|(_, r)| *r));
    let focus_y = focused.map(|r| (r.y + scroll).round());
    // A chip edit can move the input to another line without changing focus. Comparing
    // positions before scrolling lets the wheel or scrollbar move away from a stationary input.
    let focus_moved = look.focus != c.head_focus || focus_y != c.head_focus_y
        || viewport.h < c.head_view.h || viewport.y != c.head_view.y;
    c.head_focus = look.focus;
    c.head_focus_y = focus_y;
    let mut next = scroll;
    if focus_moved {
        if let Some(r) = focused {
            // Include the line below a bad recipient so the validation message and caret are visible.
            let below = match look.focus {
                Some(Part::Field(f)) if c.recipient_invalid == Some(f) => 24.0,
                _ => 4.0,
            };
            if r.y - 4.0 < rows_top { next -= rows_top - (r.y - 4.0); }
            else if r.bottom() + below > rows_limit { next += r.bottom() + below - rows_limit; }
        }
    }
    c.head_scroll = if next == scroll { c.head_scroll } else { next };
    c.head_scroll = c.head_scroll.clamp(0.0, c.head_max);
    if c.head_scroll.round() != scroll {
        c.parts.truncate(parts_before);
        p.fill(viewport, pal.page);
        (end, sugg_anchor, required_rect) = draw_rows(p, c, rows_top - c.head_scroll.round());
    }
    p.restore(clip);
    let y = end.clamp(rows_top, rows_limit);
    c.head_view = Rect::new(x, rows_top, w, y - rows_top);
    c.required_rect = required_rect.filter(|r| r.y >= rows_top && r.bottom() <= rows_limit);
    let mut i = parts_before;
    while i < c.parts.len() {
        let (part, r) = c.parts[i];
        if (r.bottom() <= rows_top || r.y >= y) && look.focus != Some(part) {
            c.parts.remove(i);
        } else {
            i += 1;
        }
    }
    if let Some((track, thumb)) = c.head_bar() {
        mdshared_ui::scroll::draw_scrollbar(p, pal, track, thumb, c.head_pointer.active().0);
    }
    let y = y + draw_format_row(p, pal, m, Rect::new(x, y, w, format_h), c, look, lk);
    // ---- the body: on the page, no frame and no ring; it never reaches into the tray
    let preview_room = tray_top - y - body_min;
    let image_h = if image_count > 0 && preview_room >= IMAGE_PREVIEW_MIN { preview_room.min(74.0) } else { 0.0 };
    let body_bottom = tray_top - image_h - failed_h;
    let body_h = (body_bottom - y).max(0.0);
    if proof_h > 0.0 {
        let n = c.spelling.issues().len();
        let label = match n {
            0 if !crate::settings::bool_pref("spellCheck", true) => "Spelling underlines are off".into(),
            0 if c.spelling.pending() => "Checking spelling…".into(),
            0 => "No spelling issues".into(),
            1 => "1 spelling issue".into(),
            _ => format!("{n} spelling issues"),
        };
        let left = x + BODY_PAD_X;
        let ty = y + proof_h / 2.0;
        let lw = p.text(Face::Ui, m.text_small, left, ty, &label, pal.muted, 160.0);
        for (i, (part, glyph)) in [(Part::SpellingPrev, icons::UP), (Part::SpellingNext, icons::DOWN)].into_iter().enumerate() {
            let r = Rect::new(left + lw + 10.0 + i as f32 * 30.0, y + 2.0, 28.0, 28.0);
            if hot(part) || look.focus == Some(part) { p.rbox(r, m.radius, pal.hover); }
            p.icon(glyph, 12.0, r.cx(), r.cy(), if n == 0 { pal.faint } else { pal.text });
            c.parts.push((part, r));
        }
        hairline(p, pal, x, y + proof_h - 1.0, w);
    }
    let inner = Rect::new(x + BODY_PAD_X, y + proof_h + body_pad, (w - 2.0 * BODY_PAD_X).max(1.0),
        (body_h - proof_h - body_pad - BODY_PAD_BOTTOM - strip).max(1.0));
    c.body_rect = inner;
    let colors = AreaColors::from_palette(pal);
    let body_area = c.body_area(m, p.scale);
    let focused = look.focus == Some(Part::Body);
    let clip = p.clip(Rect::new(x, y, w, body_h));
    let caret_on = super::caret::on(look.caret_on && focused, inner);
    let mut rich_pill = None;
    c.ghost_visible = false;
    if c.ghost.is_some() && (!focused || c.ghost_shown().is_none()) { c.ghost = None; }
    let ghost = c.ghost_shown().map(|g| {
        let after = &c.body.text()[g.at..];
        let next = after.strip_prefix('\n').map(|r| r.lines().next().unwrap_or(""));
        let free = match next { Some(l) => l.trim().is_empty(), None => !c.quote_pill() };
        let shown = if free { g.insert.clone() } else { g.insert.replace('\n', "  \u{21b5} ") };
        (g.at, shown)
    });
    let (candidate, bars) = if let Some(rich) = &mut c.rich_body {
        let frame = rich.draw(p, body_area, pal, look.high_contrast, focused, caret_on, hot(Part::Body), c.body.matches());
        if !rich.composing() {
            c.spelling.draw_mapped(p, body_area, Some((c.body.caret().0, frame.caret)), pal.danger, |_, issues| {
                let indices = super::composer_spell::visible_issues(issues, frame.visible());
                (indices.start, frame.rects(&issues[indices]))
            });
        }
        rich_pill = Some(frame.pill_y);
        if let Some((_, shown)) = &ghost { c.ghost_visible = rich.draw_ghost(p, &frame, shown, pal); }
        draw_body_images(p, pal, inner, look, &frame, rich.selected_image().filter(|_| focused), &mut c.parts);
        (frame.candidate, (None, None))
    } else {
        let caret = c.body.draw_highlighted(p, body_area, &colors, super::selection::highlight(pal, look.high_contrast), focused, caret_on);
        let bars = c.body.bars(p.gfx, body_area);
        c.spelling.draw(p, &mut c.body, body_area, caret, pal.danger);
        let candidate = caret.and_then(|r| mdshared_ui::richtext::ime::candidate_area(r, inner));
        if let (Some((at, shown)), Some(caret)) = (&ghost, caret) {
            if let Some(line) = c.body.caret_line_box(p.gfx, body_area) {
                let prefix = &c.body.text()[c.body.text()[..*at].rfind('\n').map_or(0, |i| i + 1)..*at];
                c.ghost_visible = draw_ghost(p, inner, m.composer_text_size(), line, caret.x, prefix, shown, &colors);
            }
        }
        (candidate, bars)
    };
    let scrollbar_active = hot(Part::Body) || c.body.is_dragging();
    if let Some((track, thumb)) = bars.0 { mdshared_ui::scroll::draw_scrollbar(p, pal, track, thumb, scrollbar_active); }
    if let Some((track, thumb)) = bars.1 { mdshared_ui::scroll::draw_hscrollbar(p, pal, track, thumb, scrollbar_active); }
    p.restore(clip);
    // the keyboard's place in the body (keyboard or high contrast): an accent bar down its left
    // edge, unlike a form row's underline
    if focused && strong { p.fill(Rect::new(x, y + 4.0, 3.0, (body_h - 8.0).max(0.0)), pal.accent); }
    if strip > 0.0 {
        // Bulwark's pill: a rounded chip of the ink at 10% (20% under the pointer) with three dots
        // under the text when it is short (its lines counted, wrapped by their width), else in the strip
        let line_h = m.composer_text_size() * BODY_LINE;
        // text below a folded quote is shown below the pill (as it is sent): the pill goes on the
        // blank line after the text above it
        let shown = c.body.text();
        let shown = c.quote.as_ref().and_then(|q| q.gap_at(shown)).map_or(shown, |at| &shown[..at]);
        let rows: f32 = if c.body.text().len() > 20_000 { 1e4 } else {
            shown.split('\n').map(|l| (p.measure(Face::Ui, m.composer_text_size(), l) / inner.w).ceil().max(1.0)).sum()
        };
        let low = body_bottom - BODY_PAD_BOTTOM - strip + (strip - QUOTE_HIT_H) / 2.0;
        let under = rich_pill.map_or(inner.y + rows * line_h, |y| y.max(inner.y)) + 4.0;
        let r = Rect::new(x + BODY_PAD_X - 2.0, under.min(low), QUOTE_HIT_W, QUOTE_HIT_H);
        let lit = hot(Part::Quote) && c.busy.is_none();
        let v = Rect::new(r.cx() - QUOTE_W / 2.0, r.cy() - QUOTE_H / 2.0, QUOTE_W, QUOTE_H);
        let fill = mix(pal.page, pal.text, if lit { 0.20 } else { 0.10 });
        if look.high_contrast { p.frame(v, QUOTE_H / 2.0, fill, pal.text); } else { p.rbox(v, QUOTE_H / 2.0, fill); }
        let ink = if c.busy.is_some() { pal.faint } else if lit { pal.text } else { pal.muted };
        for i in 0..3 {
            let dx = v.cx() - 7.5 + i as f32 * 6.0;
            p.rbox(Rect::new(dx, v.cy() - 1.5, 3.0, 3.0), tk::RADIUS_BAR, ink);
        }
        c.parts.push((Part::Quote, r));
    }
    if image_h >= 18.0 {
        let selected = c.image_page.min(image_count - 1);
        if let Some(image) = c.visible_images().nth(selected) {
            let preview = Rect::new(x + BODY_PAD_X, body_bottom + 6.0, 96.0, image_h - 12.0);
            p.rbox(preview, tk::RADIUS_CARD, pal.hover);
            if let Some(bitmap) = &image.thumbnail {
                let ratio = (preview.w / bitmap.width() as f32).min(preview.h / bitmap.height() as f32);
                let (w, h) = (bitmap.width() as f32 * ratio, bitmap.height() as f32 * ratio);
                let dst = Rect::new(preview.cx() - w / 2.0, preview.cy() - h / 2.0, w, h);
                p.image(bitmap.as_raw(), bitmap.width(), bitmap.height(), dst, 4.0, 1.0);
            } else {
                p.icon(icons::IMAGE, 16.0, preview.cx(), preview.cy(), pal.muted);
            }
            let label = format!("Inline image {}", image.number);
            p.text(Face::Ui, m.text, preview.right() + 10.0, preview.cy(), &label, pal.text, 140.0);
        }
        if image_count > 1 {
            for (i, (part, glyph)) in [(Part::ImagePrev, icons::UP), (Part::ImageNext, icons::DOWN)].into_iter().enumerate() {
                let r = Rect::new(x + BODY_PAD_X + 230.0 + 32.0 * i as f32, body_bottom + 8.0, 28.0, 28.0);
                button::draw(p, pal, r, "", button::Kind::Subtle, lk(part));
                p.icon(glyph, 12.0, r.cx(), r.cy(), pal.text);
                c.parts.push((part, r));
            }
        }
        hairline(p, pal, x, body_bottom, w);
    }
    if failed_images > 0 {
        let top = tray_top - failed_h;
        hairline(p, pal, x, top, w);
        let mut edge = right;
        for (part, label) in [(Part::ImageRemoveFailed, if failed_images == 1 { "Remove" } else { "Remove all" }),
            (Part::ImageRetry, if failed_images == 1 { "Retry" } else { "Retry all" })] {
            let bw = button::width(p, label, button::Kind::Subtle);
            let r = Rect::new(edge - bw, top + 4.0, bw, tk::BTN_H_SMALL);
            button::draw(p, pal, r, label, button::Kind::Subtle, lk(part));
            c.parts.push((part, r));
            edge = r.x - 4.0;
        }
        let label = if failed_images == 1 { "Inline image upload failed".into() }
            else { format!("{failed_images} inline image uploads failed") };
        p.text(Face::Ui, m.text_small, x + ROW_PAD, top + failed_h / 2.0, &label, pal.danger, (edge - x - ROW_PAD).max(0.0));
    }
    draw_attachment_tray(p, cols, m, Rect::new(x, tray_top, w, tray_h), &atts, &tray, c, look);
    footer.draw(p, pal, m, c, lk);
    // ---- the suggestions, over the body
    let popup = sugg_anchor.and_then(|anchor| suggestion_view(area, anchor, c.sugg.as_ref()?.list.len()));
    if let Some((lr, visible)) = popup {
        let highlight = c.highlight();
        let s = c.sugg.as_mut().unwrap();
        if visible != s.visible {
            s.visible = visible;
            s.reveal(highlight);
        }
        s.first = s.first.min(s.list.len() - visible);
        s.view = lr;
        let keyboard = (highlight >= 0 && (s.first..s.first + visible).contains(&(highlight as usize)))
            .then_some(Part::Sugg(highlight as u16));
        crate::ui::elevation::mid(p, lr, 8.0, pal.dark);
        p.frame(lr, m.radius, pal.popup, pal.popup_line);
        for (line, (i, x)) in s.list.iter().enumerate().skip(s.first).take(visible).enumerate() {
            let row = crate::chips::suggestion_row(x);
            let rr = Rect::new(lr.x + SUGG_PAD, lr.y + SUGG_PAD + line as f32 * SUGG_ROW_H, lr.w - 2.0 * SUGG_PAD, SUGG_ROW_H);
            let part = Some(Part::Sugg(i as u16));
            if keyboard == part {
                p.frame(rr, m.radius, if look.hover == part { pal.hover } else { pal.popup }, pal.accent);
            } else if look.hover == part {
                p.rbox(rr, m.radius, pal.hover);
            }
            let icon_x = rr.x + 16.0;
            p.icon(if row.group { icons::PEOPLE } else { icons::USER }, 14.0, icon_x, rr.cy(), pal.muted);
            if row.detail.is_empty() {
                p.text(Face::Ui, m.text, rr.x + 34.0, rr.cy(), &row.name, pal.text, rr.w - 40.0);
            } else {
                p.text(Face::Ui, m.text, rr.x + 34.0, rr.y + 13.0, &row.name, pal.text, rr.w - 40.0);
                p.text(Face::Ui, m.text_small, rr.x + 34.0, rr.y + 29.0, &row.detail, pal.muted, rr.w - 40.0);
            }
            c.parts.push((Part::Sugg(i as u16), rr));
        }
        list_thumb(p, pal, lr.inset(2.0), s.first, visible, s.list.len());
    } else if let Some(s) = c.sugg.as_mut() {
        s.visible = 0;
    }
    if let Some((fld, i)) = c.chip_address.filter(|(f, _)| look.focus == Some(Part::Field(*f)) && c.sugg.is_none()) {
        if let (Some(chip), Some(anchor)) = (recipient_chips[fld as usize].get(i), c.rect(Part::Chip(fld, i as u16))) {
            mdshared_ui::overlay::Bubble::tip_wrapped(p, &chip.full, anchor, area.right(), area.bottom(), 420.0).draw(p, pal);
        }
    }
    let caret_abs = candidate.filter(|_| focused).map(|r| {
        let (x, y) = p.origin();
        Rect::new(r.x + x as f32 / p.scale, r.y + y as f32 / p.scale, r.w, r.h)
    });
    // the keyboard's place on the buttons
    if look.ring {
        if let Some(focus) = look.focus.filter(|f| !matches!(f, Part::Field(_) | Part::Body | Part::Find)) {
            if let Some(r) = c.rect(focus) {
                let clip = Composer::head_part(focus).then(|| p.clip(c.head_view));
                mdshared_ui::focus::draw_ring(p, pal, r, m.radius);
                if let Some(clip) = clip { p.restore(clip); }
            }
        }
    }
    caret_abs
}

fn draw_body_images(p: &mut Painter, pal: &Palette, view: Rect, look: &Look,
    frame: &super::composer_rich::Frame, selected: Option<usize>, parts: &mut Vec<(Part, Rect)>) {
    let clip_rect = mdshared_ui::a11y::clip;
    let clip = p.clip(view);
    let active = [look.focus, look.hover].into_iter().flatten().find_map(|part| match part {
        Part::BodyImage(i, _) => Some(i),
        _ => None,
    }).or(selected);
    for &(i, rect, _) in &frame.images {
        if let Some(visible) = clip_rect(rect, view) {
            parts.push((Part::BodyImage(i, ImageAction::Preview), visible));
        }
    }
    if let Some(&(i, rect, size)) = frame.images.iter().find(|(i, rect, _)|
        Some(*i) == active && clip_rect(*rect, view).is_some()) {
        mdshared_ui::focus::draw_ring(p, pal, rect, tk::RADIUS_SM);
        let room = (view.w - 16.0).max(1.0);
        let w = 195.0f32.min(room);
        let right = view.right() - 8.0;
        let beside = rect.right() + 8.0 + w <= right;
        let x = if beside { rect.right() + 8.0 } else { right - w };
        let y = (rect.y + if beside { 0.0 } else { 6.0 }).clamp(view.y, (view.bottom() - 34.0).max(view.y));
        let strip = Rect::new(x, y, w, 34.0);
        if beside {
            let bridge = Rect::new(rect.right(), y, 8.0, strip.h);
            if let Some(hit) = clip_rect(bridge, view) {
                // The strip stays open as the pointer crosses from the picture.
                parts.push((Part::BodyImage(i, ImageAction::Preview), hit));
            }
        }
        super::elevation::mid(p, strip, tk::RADIUS, pal.dark);
        p.frame(strip, tk::RADIUS, pal.popup, pal.popup_line);
        let sizes = Rect::new(strip.x + 4.0, strip.y + 4.0, (w - 36.0).max(1.0), 26.0);
        p.rbox(sizes, tk::RADIUS_SM, pal.field);
        for (j, option) in ImageSize::ALL.into_iter().enumerate() {
            let width = sizes.w / 3.0;
            let r = Rect::new(sizes.x + j as f32 * width, sizes.y, width, sizes.h);
            let part = Part::BodyImage(i, ImageAction::Size(option));
            let selected = size == Some(option);
            if selected || look.hover == Some(part) {
                p.rbox(r, tk::RADIUS_SM, if selected { pal.accent } else { pal.hover });
            }
            p.text_center(if selected { Face::Semibold } else { Face::Ui }, tk::TEXT_SMALL, r, option.label(),
                if selected { pal.on_accent } else { pal.text });
            if let Some(hit) = clip_rect(r, view) { parts.push((part, hit)); }
        }
        let r = Rect::new(strip.right() - 30.0, sizes.y, 26.0, sizes.h);
        let part = Part::BodyImage(i, ImageAction::Remove);
        if look.hover == Some(part) { p.rbox(r, tk::RADIUS_SM, pal.hover); }
        p.icon(icons::DELETE, 14.0, r.cx(), r.cy(), if look.hover == Some(part) { pal.danger } else { pal.text });
        if let Some(hit) = clip_rect(r, view) { parts.push((part, hit)); }
    }
    p.restore(clip);
}

/// Draws a suggestion (`shown`) after the caret of the body whose text area is `inner` at
/// `size`, `prefix` being the caret's paragraph up to the caret. The paragraph and the suggestion
/// are laid out together in a read-only text area of the body's face, size, line height and
/// width, placed where the paragraph is, and drawn clipped to what follows the caret: the very
/// layout the line gets when the suggestion is taken (kerning, sub-pixel positions, wrapping and
/// rounding included), at any display scale, whatever caret is drawn there.
pub fn draw_ghost(p: &mut Painter, inner: Rect, size: f32, line: Rect, caret_x: f32, prefix: &str, shown: &str, colors: &AreaColors) -> bool {
    // The caret's toolkit line box gives the top at
    // very value the line was drawn at, so the rounding is the line's
    let top = line.y;
    let line_h = size * BODY_LINE;
    // which visual line of its paragraph the caret is on: the paragraph laid out alone, unseen
    let mut probe = TextArea::with_text(prefix).line_height(BODY_LINE);
    probe.set_caret(prefix.len());
    let tall = |lines: f32| (lines + 2.0) * line_h;
    let lines = (prefix.len() as f32 / 4.0).max(1.0);
    let probe_area = Area::new(Rect::new(inner.x, 0.0, inner.w, tall(lines)), Face::Ui, size, p.scale);
    let Some(at) = probe.caret_line_box(p.gfx, probe_area) else { return false };
    let para_top = top - at.y;
    let ink = AreaColors { text: colors.placeholder, ..*colors };
    let full = format!("{prefix}{shown}");
    let mut ta = TextArea::with_text(&full).read_only(true).line_height(BODY_LINE);
    ta.set_caret(0);
    let area = Area::new(Rect::new(inner.x, para_top, inner.w, tall(lines + shown.len() as f32 / 4.0 + 2.0)), Face::Ui, size, p.scale);
    // the caret's line from the caret on, then every line under it. The caret's x is snapped to
    // a device pixel; on a one-line paragraph the boundary is the text's true advance, and the
    // device column holding it goes to the suggestion (a typed glyph's side bearing leaves it
    // empty, a suggestion's first glyph may start in it)
    let from = if at.y < 0.5 && !prefix.contains('\t') {
        // a measured width leaves out trailing spaces: measured with a bar after it, less the bar
        let x = inner.x + p.measure(Face::Ui, size, &format!("{prefix}|")) - p.measure(Face::Ui, size, "|");
        // after a space the column before it is empty of typed ink too, and a glyph's edge (an A,
        // a W) may reach into it
        let back = if prefix.ends_with(char::is_whitespace) { 1.0 } else { 0.0 };
        if (x - caret_x).abs() <= 1.0 { ((x * p.scale).floor() - back) / p.scale } else { caret_x }
    } else { caret_x };
    let ink_ranges: Vec<_> = shown.char_indices().filter(|(_, c)| !c.is_whitespace()).map(|(at, c)| {
        let start = prefix.len() + at;
        start..start + c.len_utf8()
    }).collect();
    let glyph_rects = ta.range_rects_many(p.gfx, area, &ink_ranges);
    let mut visible = false;
    for clip in [Rect::new(from, top, inner.right() - from, line_h), Rect::new(inner.x, top + line_h, inner.w, inner.bottom() - top - line_h)] {
        let left = clip.x.max(inner.x);
        let right = clip.right().min(inner.right());
        let top = clip.y.max(inner.y);
        let bottom = clip.bottom().min(inner.bottom());
        if right <= left || bottom <= top || !glyph_rects.iter().flatten().any(|r| {
            r.x < right && r.right() > left && r.y < bottom && r.bottom() > top
        }) { continue; }
        visible = true;
        let body = p.clip(inner);
        let c = p.clip(clip);
        ta.draw(p, area, &ink, false, false);
        p.restore(c);
        p.restore(body);
    }
    visible
}

/// Draws the fields' and the body's edit menus (last, over everything).
pub fn draw_menus(p: &mut Painter, pal: &Palette, window: Rect, c: &mut Composer) {
    for (_, i) in c.fields.iter_mut() { i.draw_menu(p, pal, window); }
    if let Some((_, i)) = c.find.as_mut() { i.draw_menu(p, pal, window); }
    if let Some(ov) = c.over.as_mut() { for (_, i) in ov.iter_mut() { i.draw_menu(p, pal, window); } }
    c.body.draw_menu(p, pal, window);
    // the send warnings dialog over everything (B3's dialog helper can take this over)
    let hc = c.high_contrast;
    draw_warn(p, pal, window, c, hc);
    if let Some(dialog) = c.dialog.as_mut() { dialog.draw(p, pal, window, hc); }
    if let Some(link) = c.link_dialog.as_mut() { link.draw(p, pal, window, hc); }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw_review_composer(c: &mut Composer, look: &Look) -> mdshared_text::Bitmap {
        let mut bitmap = mdshared_text::Bitmap::new(520, 480);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        draw(&mut painter, &Colours::new(false), &Metrics::DEFAULT, Rect::new(104.0, 40.0, 416.0, 440.0), c, look);
        bitmap
    }

    fn review_look(focus: Part) -> Look {
        Look { focus: Some(focus), ..Default::default() }
    }

    fn review_suggestions(c: &mut Composer) {
        c.show_cc = true;
        c.show_bcc = true;
        c.sugg = Some(Sugg {
            fld: Fld::Bcc, query: "a".into(), moved: Some(0),
            list: (0..10).map(|i| Suggestion { name: format!("Address {i}"), email: format!("a{i}@example.com"), group: None }).collect(),
            first: 0, wheel_y: 0.0, visible: 0, view: Rect::default(),
        });
    }

    #[test]
    fn pr69_r3_14_pointer_and_tab_visibly_identify_different_rows() {
        compose::reset();
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        review_suggestions(&mut c);
        let mut look = review_look(Part::Field(Fld::Bcc));
        let before = draw_review_composer(&mut c, &look);
        let keyboard = c.rect(Part::Sugg(0)).unwrap();
        let pointer = c.rect(Part::Sugg(1)).unwrap();
        look.hover = c.part_at(pointer.cx(), pointer.cy());
        let after = draw_review_composer(&mut c, &look);
        let sample = |bitmap: &mdshared_text::Bitmap, r: Rect, y: f32| {
            let i = (y as usize * 520 + (r.right() - 12.0) as usize) * 4;
            <[u8; 4]>::try_from(&bitmap.pixels[i..i + 4]).unwrap()
        };
        assert_eq!(c.visible_suggestion_pick(), Some(0));
        assert_ne!(sample(&before, pointer, pointer.cy()), sample(&after, pointer, pointer.cy()), "the row under the pointer must visibly change");
        assert_ne!(sample(&after, keyboard, keyboard.y), sample(&after, keyboard, keyboard.cy()), "the keyboard pick has a distinct outline");
    }

    fn review_inline_image(c: &mut Composer, name: &str, pixels: [u8; 4], result: Result<String, String>) -> String {
        let mut image = crate::rte::clipboard_image(arboard::ImageData { width: 1, height: 1, bytes: pixels.to_vec().into() }).unwrap();
        image.name = name.into();
        let cid = image.cid.clone().unwrap();
        c.rich_body.as_mut().unwrap().apply_format(|editor| editor.insert_image(image));
        c.clipboard_image_result(&cid, &result);
        c.body_dirty = true;
        cid
    }

    #[test]
    fn pr69_r6_24_unedited_replies_and_forwards_are_never_kept() {
        let message = serde_json::json!({
            "subject": "Workshop papers",
            "from": [{"email": "ada@example.com"}],
            "textBody": [{"partId": "p", "type": "text/plain"}],
            "bodyValues": {"p": {"value": "Original message"}}
        });
        for kind in [compose::ComposeKind::Reply, compose::ComposeKind::Reply, compose::ComposeKind::Forward] {
            compose::reset();
            let opening = compose::start(kind, Some(&message), "robin@example.com", &[]);
            let mut c = Composer::new("Reply or forward", "original", &opening);
            assert!(!c.text(Fld::Subject).is_empty());
            assert!(!c.should_keep_draft(false, false));
            assert!(c.should_keep_draft(true, false));
            assert!(c.should_keep_draft(false, true));
            c.set_text(Fld::Subject, "Updated subject");
            assert!(c.should_keep_draft(false, false));
            c.set_text(Fld::Subject, &opening.subject);
            assert!(c.should_keep_draft(false, false));
        }
    }

    #[test]
    fn pr69_r6_27_image_only_draft_requires_discard_confirmation() {
        compose::reset();
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        assert!(!c.should_keep_draft(false, false));
        review_inline_image(&mut c, "Floor plan.png", [0, 0, 255, 255], Err("Upload refused".into()));
        c.sync_body();
        // A reopened image-only draft can have an empty plain-text projection.
        c.body.set_text("");
        assert!(c.should_keep_draft(false, false));
        assert!(c.unresolved_clipboard_images());
        assert_eq!(c.failed_clipboard_images(), 1);
    }

    #[test]
    fn pr69_r5_23_missing_filenames_remain_readable_above_the_warning_footer() {
        use mdshared_ui::infobar::{InfoBar, Severity};
        use mdshared_ui::host::Event;
        use mdshared_ui::keys::KeyName;
        let mut bmp = mdshared_text::Bitmap::new(520, 480);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let mut c = Composer::new("Forward", "", &opening("ada@example.com", "", "Workshop"));
        let names = (1..=18).map(|i| (format!("Workshop {i:02} Venue access and arrival instructions for everyone.pdf"), 3062)).collect::<Vec<_>>();
        let window = Rect::new(0.0, 0.0, 520.0, 480.0);
        let pal = &mdshared_ui::theme::LIGHT;
        for count in [3, 18] {
            c.show_send_warning(SendWarn::missing_files("The other account did not answer", &names[..count], None));
            draw_warn(&mut p, pal, window, &mut c, false);
            let footer = c.rect(Part::WarnSend).unwrap();
            let view = c.missing_review.view;
            assert!(view.bottom() <= footer.y && footer.bottom() <= window.bottom());
            assert_eq!(c.missing_review.scrollbar().is_some(), count == 18);
            let warning = c.warn.as_ref().unwrap();
            let lines = warning.msg.lines().collect::<Vec<_>>();
            assert_eq!(lines, names[..count].iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>());
            let width = view.w - if count == 18 { 12.0 } else { 0.0 };
            let total = (1..=count).map(|n| {
                InfoBar::new(Severity::Warning, warning.title.clone(), lines[..n].join("\n"))
                    .closable(false).icon(icons::CLIP).height(&mut p, width)
            }).collect::<Vec<_>>();
            assert_eq!(c.missing_review.height, total[count - 1]);
            let mut visible = vec![false; count];
            loop {
                let top = c.missing_review.offset;
                for (index, bottom) in total.iter().enumerate() {
                    let first = index.checked_sub(1).map_or(0.0, |prev| total[prev]);
                    visible[index] |= (top <= first) && (*bottom <= top + view.h + 0.01);
                }
                if top >= c.missing_review.max_offset() { break; }
                assert_eq!(c.warn_event(&key(KeyName::Down, false)), WarnDo::Take(true));
                draw_warn(&mut p, pal, window, &mut c, false);
                assert_eq!(c.rect(Part::WarnSend), Some(footer));
            }
            assert!(visible.into_iter().all(|seen| seen), "all {count} filenames must be fully reachable");
            if count == 18 {
                assert_eq!(c.missing_review.offset, c.missing_review.max_offset());
                assert_eq!(c.warn_event(&key(KeyName::Home, false)), WarnDo::Take(true));
                assert_eq!(c.warn_event(&key(KeyName::PageDown, false)), WarnDo::Take(true));
                assert_eq!(c.warn_event(&key(KeyName::Home, false)), WarnDo::Take(true));
                c.warn_event(&Event::PointerMove { x: view.cx(), y: view.cy() });
                assert_eq!(c.warn_event(&Event::Wheel { dx: 0.0, dy: -24.0, precise: false }), WarnDo::Take(true));
                assert_eq!(c.missing_review.offset, 24.0);
            }
        }
    }

    #[test]
    fn pr69_r4_17_each_warning_requires_its_own_approval() {
        let (_feature, _prefs) = rich_prefs();
        let mut c = Composer::new("New message", "", &opening("ada@example.com", "", ""));
        c.set_body_text("Please see the attached floor plan.");
        let failed = review_inline_image(&mut c, "Floor plan.png", [0, 0, 255, 255], Err("Upload refused".into()));
        let prefs = crate::settings::Settings::with_prefs(serde_json::Map::new());
        assert!(review_attempt(&mut c, &prefs, None).is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::Subject);
        assert!(c.approve_send_warning().is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::Attachment);
        assert!(c.approve_send_warning().is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::InlineImages);
        let out = c.approve_send_warning().unwrap().outgoing;
        assert!(c.approve_send_warning().is_none(), "a completed attempt can only submit once");
        assert!(out.subject.is_empty() && out.to.contains("ada@example.com"));
        assert!(out.attachments.is_empty() && out.inline.is_empty());
        assert!(!out.html.unwrap_or_default().contains(&failed));
    }

    #[test]
    fn pr69_r4_18_undo_send_restores_local_image_bytes_and_retry() {
        let (_feature, _prefs) = rich_prefs();
        let mut c = Composer::new("New message", "", &opening("ada@example.com", "", "Correct the drawing"));
        let failed = review_inline_image(&mut c, "Floor plan.png", [0, 0, 255, 255], Err("Upload refused".into()));
        let kept = review_inline_image(&mut c, "Control.png", [0, 190, 190, 255], Ok("control-blob".into()));
        c.sync_body();
        let snapshot = c.undo_send_body();
        let html = crate::rte::html::export(&snapshot.doc);
        assert!(html.contains(&failed) && html.contains(&kept), "{html}");
        crate::rte::set_doc(snapshot.doc.clone());
        let mut reopened = Composer::new("New message", "", &opening("ada@example.com", "", "Correct the drawing"));
        reopened.restore_undo_send_body_state(&snapshot);
        let body = reopened.rich_body.as_ref().unwrap();
        let (_, image, error) = body.failed_image_review().next().unwrap();
        assert_eq!(image.cid.as_deref(), Some(failed.as_str()));
        assert_eq!(error, "Upload refused");
        assert_eq!(crate::rte::image_pixels(image).unwrap().get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert!(!reopened.upload_inline_image(&failed));
        reopened.resolve_failed_clipboard_images(false);
        assert!(reopened.upload_inline_image(&failed));
    }

    #[test]
    fn pr69_r4_19_canceling_omission_keeps_the_missing_forwarded_file_warning() {
        let (_feature, _prefs) = rich_prefs();
        let mut c = Composer::new("Forward", "", &opening("ada@example.com", "", "Meeting"));
        c.missing = Some("minutes.pdf: the other account did not answer".into());
        c.missing_files = vec![("minutes.pdf".into(), 42)];
        review_inline_image(&mut c, "Floor plan.png", [0, 0, 255, 255], Err("Upload refused".into()));
        let prefs = crate::settings::Settings::with_prefs(serde_json::Map::new());
        assert!(review_attempt(&mut c, &prefs, None).is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::Missing);
        assert!(c.approve_send_warning().is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::InlineImages);
        c.cancel_send_warning();
        c.set_text(Fld::Subject, "Updated meeting");
        assert_eq!(c.saved_form().missing_files, [("minutes.pdf".into(), 42)]);
        assert!(c.missing.as_deref().unwrap().contains("minutes.pdf"));
        assert!(review_attempt(&mut c, &prefs, None).is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::Missing);
        assert!(c.warn.as_ref().unwrap().msg.contains("minutes.pdf"));
        assert!(c.approve_send_warning().is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::InlineImages);
        let out = c.approve_send_warning().unwrap().outgoing;
        assert_eq!(out.subject, "Updated meeting");
        assert!(out.attachments.is_empty() && out.inline.is_empty());
        assert_eq!(c.saved_form().missing_files, [("minutes.pdf".into(), 42)]);
    }

    fn review_attempt(c: &mut Composer, prefs: &crate::settings::Settings, at: Option<i64>) -> Option<ReviewedSend> {
        c.sync_body();
        let compose::SendCheck::Go(out, delay, warnings) = c.check_send(prefs, at) else { panic!("draft failed validation") };
        c.review_send(out, delay, warnings)
    }

    #[test]
    fn merged_untouched_draft_retention_and_review_preserve_saved_mime() {
        let (_feature, _prefs) = rich_prefs();
        let text = "Please call me at 020 7946 0123.\n";
        let html = "<p>Please <em>call</em> me.</p>";
        let (opening, _) = compose::start_draft(&serde_json::json!({
            "id": "draft", "to": [{"email":"pat@example.org"}],
            "textBody": [{"partId":"t","type":"text/plain"}], "htmlBody": [{"partId":"h","type":"text/html"}],
            "bodyValues": {"t":{"value":text},"h":{"value":html}}
        }));
        let mut c = Composer::new("Draft", "", &opening);
        assert!(c.should_keep_draft(compose::snapshot().draft_id().is_some(), false));
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        assert!(review_attempt(&mut c, &prefs, None).is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::Subject);
        c.cancel_send_warning();
        assert!(review_attempt(&mut c, &prefs, None).is_none());
        let outgoing = c.approve_send_warning().unwrap().outgoing;
        assert_eq!((outgoing.text.as_str(), outgoing.html.as_deref()), (text, Some(html)));
        assert_eq!(outgoing.to, "pat@example.org");
    }

    #[test]
    fn merged_review_uses_authored_placeholders_and_omits_only_failed_image() {
        let (_feature, _prefs) = rich_prefs();
        let source = serde_json::json!({
            "subject": "Original", "from": [{"email":"sender@example.org"}],
            "textBody": [{"partId":"t","type":"text/plain"}],
            "bodyValues": {"t":{"value":"Imported {{source_only}}."}}
        });
        let mut opening = compose::start(compose::ComposeKind::Forward, Some(&source), "", &[]);
        opening.to = "pat@example.org".into();
        opening.subject.clear();
        let mut c = Composer::new("Forward", "", &opening);
        assert!(c.replace_body_range(0..0, "Please check {{deadline}}.\n"));
        let failed = review_inline_image(&mut c, "Failed.png", [0, 0, 255, 255], Err("Upload refused".into()));
        let kept = review_inline_image(&mut c, "Kept.png", [0, 190, 190, 255], Ok("good-blob".into()));
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        assert!(review_attempt(&mut c, &prefs, None).is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::Subject);
        assert!(c.approve_send_warning().is_none());
        let warn = c.warn.as_ref().unwrap();
        assert_eq!(warn.kind, WarnKind::Placeholder);
        assert_eq!(warn.msg, "{{deadline}}.");
        assert!(c.approve_send_warning().is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::InlineImages);
        let outgoing = c.approve_send_warning().unwrap().outgoing;
        assert!(outgoing.text.contains("Imported {{source_only}}."));
        assert_eq!(outgoing.inline.iter().map(|(cid, p)| (cid.as_str(), p.name.as_str())).collect::<Vec<_>>(), [(kept.as_str(), "Kept.png")]);
        assert!(!outgoing.html.unwrap().contains(&failed));
        assert!(c.undo_send_body().has_failed_images());
    }

    #[test]
    fn merged_recovery_keeps_retry_and_distinct_tray_files_with_plain_default() {
        let (_feature, _prefs) = rich_prefs();
        let mut c = Composer::new("New", "", &opening("pat@example.org", "", "Files"));
        let failed = review_inline_image(&mut c, "Failed.png", [0, 0, 255, 255], Err("Upload refused".into()));
        let tray = ["agenda.pdf", "handout.pdf"].map(|name| crate::jmap::Attachment {
            name: name.into(), blob_id: "shared-blob".into(), mime: "application/pdf".into(), size: 42,
        });
        compose::add_attachments(tray.to_vec());
        c.sync_body();
        let draft = compose::outgoing(&c.saved_form());
        let mut entry = crate::recovery::Entry::from_outgoing("draft", "demo", "New", "", 0, &draft);
        c.keep_local_images(&mut entry);

        crate::settings::set_pref("plainTextMode", true.into());
        let (doc, quoted_inline, complete) = entry.document();
        assert!(complete);
        let restored = entry.to_outgoing();
        compose::set_recovered(compose::Recovered {
            in_reply_to: vec![], references: vec![], answering: None, forwarding: false,
            attachments: restored.attachments, draft_id: None, draft_account: None, quoted_inline,
        });
        compose::set_recovery_mode(true);
        crate::rte::set_doc(doc);
        let mut c = Composer::new("New", "", &opening("pat@example.org", "", "Files"));
        c.recovery = entry.id.clone();
        c.recovered_html = entry.html.is_some();
        c.restore_local_image_failures(&entry);
        assert!(c.should_keep_draft(false, false));
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        assert!(review_attempt(&mut c, &prefs, None).is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::InlineImages);
        let outgoing = c.approve_send_warning().unwrap().outgoing;
        assert!(outgoing.inline.is_empty() && outgoing.html.is_none());
        assert_eq!(outgoing.attachments.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["agenda.pdf", "handout.pdf"]);

        let snapshot = c.undo_send_body();
        crate::rte::set_doc(snapshot.doc.clone());
        let mut c = Composer::new("New", "", &opening("pat@example.org", "", "Files"));
        c.restore_undo_send_body_state(&snapshot);
        assert!(!c.upload_inline_image(&failed));
        c.resolve_failed_clipboard_images(false);
        assert!(c.upload_inline_image(&failed));
        assert!(matches!(c.check_send(&prefs, None), compose::SendCheck::Stop(why) if why.contains("finish uploading")));
    }

    #[test]
    fn merged_template_edits_keep_reply_work_and_freeze_recipients_after_review() {
        let (_feature, _prefs) = rich_prefs();
        let opening = compose::start(compose::ComposeKind::Reply, Some(&reply_msg()), "", &[]);
        let mut c = Composer::new("Reply", "", &opening);
        assert!(!c.should_keep_draft(false, false));
        let before = c.template_state();
        c.insert_template_body(&serde_json::json!({"body":"{{deadline}}"}), &Default::default());
        c.merge_template_recipients(Fld::Cc, "ada@example.org");
        c.record_template(before);
        assert!(c.should_keep_draft(false, false));
        c.set_text(Fld::To, "pat@example.org");
        c.set_text(Fld::Cc, "");
        c.set_text(Fld::Bcc, "ada@example.org");
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        assert!(review_attempt(&mut c, &prefs, None).is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::Placeholder);
        c.cancel_send_warning();
        assert!(c.undo_body());
        assert!(c.body_menu_action(mdshared_ui::textarea::MenuAction::Redo));
        assert!(review_attempt(&mut c, &prefs, None).is_none());
        let out = c.approve_send_warning().unwrap().outgoing;
        assert_eq!((out.to.as_str(), out.cc.as_str(), out.bcc.as_str()), ("pat@example.org", "", "ada@example.org"));
    }

    #[test]
    fn merged_long_placeholder_is_readable_before_its_own_approval() {
        let (_feature, _prefs) = rich_prefs();
        let mut c = Composer::new("New", "", &opening("pat@example.org", "", ""));
        let text = (0..24).map(|i| format!("{{{{field_{i:02}_{} }}}}", "x".repeat(60))).collect::<Vec<_>>().join("\n");
        assert!(c.insert_body_text(&text));
        c.body_dirty = true;
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        assert!(review_attempt(&mut c, &prefs, None).is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::Subject);
        assert!(c.approve_send_warning().is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::Placeholder);
        let mut bitmap = mdshared_text::Bitmap::new(520, 480);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let window = Rect::new(0.0, 0.0, 520.0, 480.0);
        let pal = &mdshared_ui::theme::LIGHT;
        draw_warn(&mut painter, pal, window, &mut c, false);
        let footer = c.rect(Part::WarnSend).unwrap();
        assert!(footer.bottom() <= window.bottom());
        assert!(c.warn.as_ref().unwrap().scroll_max > 0.0);
        assert!(c.approve_send_warning().is_none());
        assert!(c.warn.as_ref().unwrap().msg.contains("field_23_"));
        assert_eq!(c.warn_event(&key(mdshared_ui::keys::KeyName::End, false)), WarnDo::Take(true));
        draw_warn(&mut painter, pal, window, &mut c, false);
        assert_eq!(c.rect(Part::WarnSend), Some(footer));
        assert!(c.approve_send_warning().is_some());
    }

    #[test]
    fn editing_during_review_invalidates_prior_approvals() {
        let (_feature, _prefs) = rich_prefs();
        let mut c = Composer::new("New message", "", &opening("ada@example.com", "", ""));
        c.set_body_text("Please see the attached agenda.");
        c.body_dirty = true;
        let prefs = crate::settings::Settings::with_prefs(serde_json::Map::new());
        assert!(review_attempt(&mut c, &prefs, None).is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::Subject);
        assert!(c.approve_send_warning().is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::Attachment);
        c.set_text(Fld::To, "sol@example.com");
        assert!(c.approve_send_warning().is_none());
        assert!(c.warn.is_none());
        assert!(review_attempt(&mut c, &prefs, None).is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::Subject);
    }

    #[test]
    fn send_review_key_tracks_recipients_subject_and_body() {
        let (_feature, _prefs) = rich_prefs();
        let mut c = Composer::new("New", "", &opening("pat@example.org", "", "Subject"));
        let mut key = c.send_review_key();
        for (field, text) in [(Fld::To, "to@example.org"), (Fld::Cc, "cc@example.org"),
            (Fld::Bcc, "bcc@example.org"), (Fld::Subject, "Another subject")] {
            c.set_text(field, text);
            let next = c.send_review_key();
            assert_ne!(key, next, "{field:?}");
            assert_eq!(next, c.send_review_key());
            key = next;
        }
        assert!(c.insert_body_text("Changed text"));
        c.body_dirty = true;
        c.sync_body();
        assert_ne!(key, c.send_review_key());
    }

    #[test]
    fn send_warnings_are_told_from_errors() {
        let mut w = SendWarn::from_check(compose::SendWarning::Attachment, None);
        assert_eq!(w.focus, Part::WarnBack);
        w.step(true);
        assert_eq!(w.focus, Part::WarnSend);
        w.step(true);
        assert_eq!(w.focus, Part::WarnDont);
        w.step(false);
        assert_eq!(w.focus, Part::WarnSend);
        let mut w = SendWarn::missing("Not copied: plan.pdf: no connection", None);
        assert_eq!((w.kind, w.kind.key(), w.kind.check_label(), w.focus), (WarnKind::Missing, "", "", Part::WarnBack));
        assert_eq!(w.heading(), "Send without the attachments?");
        w.step(true);
        assert_eq!(w.focus, Part::WarnSend);
        w.step(true);
        assert_eq!(w.focus, Part::WarnBack);
        let (_feature, _prefs) = rich_prefs();
        let mut c = Composer::new("New", "", &opening("", "", ""));
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        assert!(matches!(c.check_send(&prefs, None), compose::SendCheck::Recipient(0, why) if why == compose::RECIPIENT_REQUIRED));
        assert!(c.warn.is_none());
        let w = SendWarn::from_check(compose::SendWarning::Subject, None);
        assert_eq!((w.kind, w.kind.key()), (WarnKind::Subject, "emptySubjectWarningEnabled"));
        assert_eq!(SendWarn::from_check(compose::SendWarning::Confirm, None).kind, WarnKind::Confirm);
    }

    #[test]
    fn switching_from_a_canceled_schedule_to_send_computes_a_new_warning_set() {
        let (_feature, _prefs) = rich_prefs();
        let mut c = Composer::new("New message", "", &opening("ada@example.com", "", ""));
        c.set_body_text("Please see the enclosed agenda.");
        c.body_dirty = true;
        let prefs = crate::settings::Settings::with_prefs([("sendConfirmation".into(), true.into())].into_iter().collect());
        assert!(review_attempt(&mut c, &prefs, Some(4_000_000_000_000)).is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::Subject);
        c.warn.as_mut().unwrap().dont = true;
        assert!(c.approve_send_warning().is_none());
        c.cancel_send_warning();
        assert!(review_attempt(&mut c, &prefs, None).is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::Confirm);
        assert!(c.approve_send_warning().is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::Subject);
        assert!(c.approve_send_warning().is_none());
        assert_eq!(c.warn.as_ref().unwrap().kind, WarnKind::Attachment);
        assert!(c.approve_send_warning().unwrap().disable_warnings.is_empty());
    }

    #[test]
    fn send_review_key_changes_if_an_image_failure_changes() {
        let (_feature, _prefs) = rich_prefs();
        let mut c = Composer::new("New message", "", &opening("ada@example.com", "", "Floor plan"));
        let cid = review_inline_image(&mut c, "Floor plan.png", [0, 0, 255, 255], Err("Upload refused".into()));
        c.sync_body();
        let key = c.send_review_key();
        c.clipboard_image_result(&cid, &Err("Connection lost".into()));
        assert_ne!(key, c.send_review_key());
    }

    #[test]
    fn pr69_r4_21_scheduled_omission_names_the_action_and_delivery_time() {
        let (_feature, _prefs) = rich_prefs();
        let mut c = Composer::new("New message", "", &opening("ada@example.com", "", "Floor plan"));
        review_inline_image(&mut c, "Floor plan.png", [0, 0, 255, 255], Err("Upload refused".into()));
        let at = crate::schedule::parse_local("2027-01-12", "13:00").unwrap().timestamp_millis();
        let warning = c.clipboard_image_warning(Some(at)).unwrap();
        let (label, delivery) = warning.image_omission_action();
        assert_eq!(label, "Schedule without these images");
        let delivery = delivery.unwrap();
        assert!(delivery.contains("13:00") || delivery.contains("1:00"), "{delivery}");
        assert_eq!(c.clipboard_image_warning(None).unwrap().image_omission_action(), ("Send anyway", None));
    }

    #[test]
    fn pr69_r3_13_approving_omission_preserves_the_editable_draft() {
        let (_feature, _prefs) = rich_prefs();
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        let failed = review_inline_image(&mut c, "Seating plan.png", [0, 0, 255, 255], Err("Upload failed".into()));
        let kept = review_inline_image(&mut c, "Teal control.png", [0, 190, 190, 255], Ok("teal-blob".into()));
        c.sync_body();
        let mut prefs = crate::settings::Settings::load();
        prefs.prefs.insert("emptySubjectWarningEnabled".into(), true.into());
        assert!(matches!(c.check_send(&prefs, None), compose::SendCheck::Recipient(0, why) if why == compose::RECIPIENT_REQUIRED));
        c.recip[0] = "ada@example.test".into();
        assert!(matches!(c.check_send(&prefs, None), compose::SendCheck::Go(_, _, warnings) if warnings.contains(&compose::SendWarning::Subject)));
        c.fields[Fld::Subject as usize].0.field_mut().set_text("Floor plan");
        let compose::SendCheck::Go(out, _, warnings) = c.check_send(&prefs, None) else { panic!("draft failed validation") };
        assert!(warnings.is_empty());
        assert!(c.clipboard_image_warning(None).is_some());
        let html = out.html.unwrap();
        assert!(!html.contains(&failed) && html.contains(&kept));
        assert_eq!(out.inline[0].0, kept);
        assert_eq!(out.inline.len(), 1);
        assert!(!out.text.contains("Seating plan.png"));
        assert!(c.rich_body.as_ref().unwrap().unresolved_images().any(|(img, err)| {
            img.cid.as_deref() == Some(&failed) && img.bytes.is_some() && err.is_some()
        }));
        let draft = compose::outgoing(&c.saved_form());
        let mut recovery = crate::recovery::Entry::from_outgoing("draft", "demo", "Draft", "", 0, &draft);
        c.keep_local_images(&mut recovery);
        assert!(recovery.html.as_deref().unwrap().contains(&failed));
        assert!(recovery.local_image_failures().any(|(cid, _)| cid == failed));
    }

    #[test]
    fn pr69_r3_15_omission_review_identifies_each_failed_image() {
        let (_feature, _prefs) = rich_prefs();
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        review_inline_image(&mut c, "Seating plan.png", [0, 0, 255, 255], Err("Upload refused".into()));
        review_inline_image(&mut c, "Teal control.png", [0, 190, 190, 255], Ok("teal-blob".into()));
        review_inline_image(&mut c, "Room dimensions.png", [255, 220, 0, 255], Err("Network disconnected".into()));
        let review = |c: &Composer| c.rich_body.as_ref().unwrap().failed_image_review().map(|(position, img, err)| {
            (position, img.name.clone(), err.to_string(), crate::rte::image_pixels(img).unwrap().get_pixel(0, 0).0)
        }).collect::<Vec<_>>();
        assert_eq!(review(&c), vec![
            (1, "Seating plan.png".into(), "Upload refused".into(), [0, 0, 255, 255]),
            (3, "Room dimensions.png".into(), "Network disconnected".into(), [255, 220, 0, 255]),
        ]);
        for n in 0..5 {
            review_inline_image(&mut c, "Clipboard image.png", [n, 0, 0, 255], Err("Try again".into()));
        }
        c.show_send_warning(c.clipboard_image_warning(None).unwrap());
        let mut bitmap = mdshared_text::Bitmap::new(520, 480);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let window = Rect::new(0.0, 0.0, 520.0, 480.0);
        let pal = &mdshared_ui::theme::LIGHT;
        draw_warn(&mut painter, pal, window, &mut c, false);
        let next = c.rect(Part::WarnImageNext).unwrap();
        let send = c.rect(Part::WarnSend).unwrap();
        assert!(next.bottom() <= send.y && send.bottom() <= window.bottom(), "next {next:?}, send {send:?}");
        // [PR69-20] the wheel moves the rows only over them, by the distance it turned
        let wheel = mdshared_ui::host::Event::Wheel { dx: 0.0, dy: -48.0, precise: true };
        c.warn_event(&mdshared_ui::host::Event::PointerMove { x: send.x, y: send.cy() });
        assert_eq!(c.warn_event(&wheel), WarnDo::Take(false));
        assert_eq!(c.image_review.first, 0);
        let list = c.image_review.list;
        assert_eq!(c.image_review.visible, 3);
        c.warn_event(&mdshared_ui::host::Event::PointerMove { x: list.cx(), y: list.cy() });
        assert_eq!(c.warn_event(&wheel), WarnDo::Take(false), "less than a row");
        assert_eq!(c.warn_event(&wheel), WarnDo::Take(true));
        assert_eq!(c.image_review.first, 1);
        let back = mdshared_ui::host::Event::Wheel { dx: 0.0, dy: 30.0, precise: true };
        assert_eq!(c.warn_event(&back), WarnDo::Take(false), "a turn back starts over");
        assert_eq!(c.image_review.first, 1);
        // the keys and buttons still move a page
        let down = mdshared_ui::host::Event::Key(mdshared_ui::host::KeyPress { name: Some(mdshared_ui::keys::KeyName::Down), mods: Default::default(), text: None, repeat: false });
        assert_eq!(c.warn_event(&down), WarnDo::Take(true));
        draw_warn(&mut painter, pal, window, &mut c, false);
        assert_eq!(c.image_review.first + c.image_review.visible, 7);
        assert_eq!(c.warn_event(&wheel), WarnDo::Take(false), "nothing past the end");
        assert_eq!(c.image_review.wheel, 0.0);
        // one notch of a wheel moves a row even when it is shorter than one
        assert!(c.warn_event(&mdshared_ui::host::Event::Key(mdshared_ui::host::KeyPress { name: Some(mdshared_ui::keys::KeyName::Up), mods: Default::default(), text: None, repeat: false })) == WarnDo::Take(true));
        let first = c.image_review.first;
        let notch = mdshared_ui::host::Event::Wheel { dx: 0.0, dy: -48.0, precise: false };
        assert_eq!(c.warn_event(&notch), WarnDo::Take(true));
        assert_eq!(c.image_review.first, first + 1);
        assert!(c.rect(Part::WarnImagePrevious).is_some());
        // a pointer that rested over the list as the dialog opened (no move since): the window's
        // last pointer place is used; a move the dialog saw wins over it
        let (at, first) = ((list.cx(), list.cy()), c.image_review.first);
        c.image_review.pointer = None;
        c.seed_warn_pointer(at);
        assert_eq!(c.warn_event(&mdshared_ui::host::Event::Wheel { dx: 0.0, dy: 48.0, precise: false }), WarnDo::Take(true));
        assert_eq!(c.image_review.first, first - 1);
        c.seed_warn_pointer((send.x, send.cy()));
        assert_eq!(c.image_review.pointer, Some(at));
    }

    #[test]
    fn pr69_1_popup_padding_shields_send_and_discard() {
        compose::reset();
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        review_suggestions(&mut c);
        draw_review_composer(&mut c, &review_look(Part::Field(Fld::Bcc)));
        let view = c.sugg.as_ref().unwrap().view;
        for (part, x) in [(Part::Send, view.x + 1.0), (Part::Discard, view.right() - 1.0)] {
            let y = c.rect(part).unwrap().cy().min(view.bottom() - 1.0);
            assert!(view.contains(x, y));
            let target = c.part_at(x, y);
            assert!(target.is_some() && !matches!(target, Some(Part::Send | Part::Discard | Part::Body)), "{part:?}: {target:?}");
        }
    }

    #[test]
    fn pr69_2_wheel_accumulates_without_replacing_the_keyboard_pick() {
        compose::reset();
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        review_suggestions(&mut c);
        draw_review_composer(&mut c, &review_look(Part::Field(Fld::Bcc)));
        let view = c.sugg.as_ref().unwrap().view;
        for _ in 0..39 { assert!(c.scroll_list(view.cx(), view.cy(), -1.0)); }
        assert_eq!(c.highlight(), 0);
        assert_eq!(c.sugg.as_ref().unwrap().first, 0);
        assert!(c.scroll_list(view.cx(), view.cy(), -1.0));
        assert_eq!(c.sugg.as_ref().unwrap().first, 1);
        assert_eq!(c.highlight(), 0);
        assert_eq!(c.visible_suggestion_pick(), None);
        assert_eq!(c.part_at(view.cx(), view.y + SUGG_PAD + 1.0), Some(Part::Sugg(1)));
        c.step_sugg(true);
        assert_eq!(c.visible_suggestion_pick(), Some(1));
    }

    #[test]
    fn pr69_5_failed_image_stays_in_the_document_with_its_bytes() {
        let (_feature, _prefs) = rich_prefs();
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        let image = crate::rte::clipboard_image(arboard::ImageData { width: 1, height: 1, bytes: vec![0, 0, 255, 255].into() }).unwrap();
        let cid = image.cid.clone().unwrap();
        c.rich_body.as_mut().unwrap().apply_format(|editor| editor.insert_image(image));
        let doc = c.clipboard_image_result(&cid, &Err("Upload failed".into())).unwrap();
        assert!(doc.blocks.iter().any(|b| matches!(&b.kind, crate::rte::model::Kind::Image(img)
            if img.cid.as_deref() == Some(&cid) && img.bytes.is_some())));
        assert!(!c.upload_inline_image(&cid));
        c.note.clear();
        assert_eq!(c.clipboard_image_warning(None).unwrap().kind, WarnKind::InlineImages);
        c.resolve_failed_clipboard_images(false);
        assert!(c.upload_inline_image(&cid));
        c.clipboard_image_result(&cid, &Err("Failed again".into()));
        c.resolve_failed_clipboard_images(true);
        assert!(c.clipboard_image_warning(None).is_none());
        assert!(!c.unresolved_clipboard_images());
    }

    #[test]
    fn pr69_6_a_cid_image_draft_reopens_rich_and_keeps_its_outgoing_part() {
        let (_feature, _prefs) = rich_prefs();
        let (opening, _) = compose::start_draft(&serde_json::json!({
            "id":"cid-draft", "htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":r#"<p>Review</p><img src="cid:scan" alt="Scan">"#}},
            "attachments":[{"cid":"scan","blobId":"scan-blob","name":"Scan.png","type":"image/png","size":20}]
        }));
        let mut c = Composer::new("Draft", "", &opening);
        assert!(c.format_editor().is_some());
        c.rich_body.as_mut().unwrap().select(0..6);
        assert!(c.apply_format(Format::Mark(crate::rte::model::Mark::Bold)));
        c.sync_body();
        let outgoing = compose::outgoing(&c.saved_form());
        assert_eq!(outgoing.inline[0].1.blob_id, "scan-blob");
        let html = outgoing.html.unwrap();
        assert!(html.contains("<strong>Review</strong>") && html.contains("cid:scan"), "{html}");
    }

    #[test]
    fn sized_picture_and_code_round_trip_together_with_their_distinct_mime_parts() {
        use serde_json::json;
        let _prefs = rich_prefs();
        let mut draft = json!({
            "id":"draft", "htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":"<p>Above</p><img src=\"cid:banner@test\" alt=\"Banner\"><p>Below</p>"}},
            "attachments":[
                {"cid":"banner@test", "blobId":"pixels", "name":"banner.png", "type":"image/png", "size":120},
                {"blobId":"file", "name":"agenda.pdf", "type":"application/pdf", "size":240}
            ]
        });
        let (opening, _) = compose::start_draft(&draft);
        let mut c = Composer::new("Draft", "", &opening);
        let initial = compose::outgoing(&c.saved_form());
        assert!(initial.html.unwrap().contains("width=\"360\""));
        assert_eq!(initial.attachments[0].name, "agenda.pdf");
        let end = c.body.text().len();
        assert!(c.select_body_range(end, end));
        assert!(c.apply_format(Format::CodeBlock));
        assert!(c.insert_body_text("\n  <tag> & value\n\t"));
        c.body_dirty = true;
        assert!(c.edit_body_image(1, ImageAction::Size(ImageSize::Full)));
        c.sync_body();
        let out = compose::outgoing(&c.saved_form());
        let html = out.html.unwrap();
        assert!(html.contains("width=\"680\"") && html.contains("<code>Below\n  &lt;tag&gt; &amp; value\n\t</code>"));
        assert!(out.text.ends_with("Below\n  <tag> & value\n\t"));
        assert_eq!(out.inline[0].1.blob_id, "pixels");
        assert_eq!(out.attachments[0].blob_id, "file");
        draft["bodyValues"]["h"]["value"] = json!(html);
        assert!(compose::composer_draft(&draft));
        let (opening, _) = compose::start_draft(&draft);
        let mut c = Composer::new("Draft", "", &opening);
        assert!(c.rich_body_active());
        assert!(c.edit_body_image(1, ImageAction::Remove));
        c.sync_body();
        assert!(compose::outgoing(&c.saved_form()).inline.is_empty());
        assert!(c.undo_body());
        c.body_dirty = true;
        c.sync_body();
        let restored = compose::outgoing(&c.saved_form());
        assert!(restored.html.unwrap().contains("width=\"680\""));
        assert_eq!(restored.inline[0].1.blob_id, "pixels");
    }

    #[test]
    fn pr69_8_scrolling_the_tray_moves_focus_off_a_hidden_remove_button() {
        compose::reset();
        compose::add_attachments((0..10).map(|i| crate::jmap::Attachment {
            blob_id: i.to_string(), name: format!("attachment-number-{i}-agenda.pdf"),
            mime: "application/pdf".into(), size: 410_000,
        }).collect());
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        let focus = Part::AttRemove(9);
        draw_review_composer(&mut c, &review_look(focus));
        let last = c.rect(focus).unwrap();
        assert!(c.scroll_list(last.cx(), last.cy(), 800.0));
        assert_eq!(c.attachment_focus_after_scroll(focus), Part::Attach);
    }

    #[test]
    fn comp9_autocomplete_keeps_the_keyboard_pick_inside_the_window() {
        compose::reset();
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        review_suggestions(&mut c);
        for _ in 0..8 { c.step_sugg(true); }
        draw_review_composer(&mut c, &review_look(Part::Field(Fld::Bcc)));
        let pick = c.rect(Part::Sugg(8)).unwrap();
        assert!(pick.h > 0.0 && pick.bottom() <= 480.0, "{pick:?}");
        assert!(c.parts.iter().filter(|(p, _)| matches!(p, Part::Sugg(_))).all(|(_, r)| r.bottom() <= 480.0));
        assert!(c.scroll_list(pick.cx(), pick.cy(), 400.0));
        draw_review_composer(&mut c, &review_look(Part::Field(Fld::Bcc)));
        assert!(c.rect(Part::Sugg(0)).is_some());
        assert_eq!(c.highlight(), 8);
        assert_eq!(c.visible_suggestion_pick(), None);
    }

    #[test]
    fn attachment_tray_scrolls_to_the_last_file_without_changing_height() {
        compose::reset();
        compose::add_attachments((0..10).map(|i| crate::jmap::Attachment {
            blob_id: i.to_string(), name: format!("attachment-number-{i}-agenda.pdf"),
            mime: "application/pdf".into(), size: 410_000,
        }).collect());
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        draw_review_composer(&mut c, &review_look(Part::Body));
        let view = c.att_view;
        let last_visible = c.parts.iter().filter(|(p, _)| matches!(p, Part::AttRemove(_))).last().unwrap().1;
        assert!(view.bottom() >= last_visible.bottom());
        assert_eq!(c.stops().into_iter().filter(|p| matches!(p, Part::AttRemove(_))).count(), 10);
        assert!(c.scroll_list(last_visible.cx(), last_visible.cy(), -800.0));
        draw_review_composer(&mut c, &review_look(Part::Body));
        let last = c.rect(Part::AttRemove(9)).unwrap();
        assert_eq!(c.part_at(last.cx(), last.cy()), Some(Part::AttRemove(9)));
        assert_eq!(c.att_view, view);
    }

    #[test]
    fn attachment_focus_follows_the_file_when_resize_rewraps_the_tray() {
        compose::reset();
        compose::add_attachments((0..10).map(|i| crate::jmap::Attachment {
            blob_id: i.to_string(), name: format!("quarterly-planning-attachment-{i}.pdf"),
            mime: "application/pdf".into(), size: 410_000,
        }).collect());
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        let part = Part::AttRemove(9);
        let look = Look { compact: true, popped_out: true, focus: Some(part), ..Default::default() };
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut bitmap = mdshared_text::Bitmap::new(800, 480);
        let mut p = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let colors = Colours::new(false);
        draw(&mut p, &colors, &Metrics::DEFAULT, Rect::new(0.0, 0.0, 800.0, 440.0), &mut c, &look);
        let (wide_row, visible) = (c.att_rows[9], c.att_visible);
        assert!(c.rect(part).is_some());
        draw(&mut p, &colors, &Metrics::DEFAULT, Rect::new(0.0, 0.0, 520.0, 440.0), &mut c, &look);
        assert_eq!(c.att_visible, visible);
        assert!(c.att_rows[9] > wide_row);
        let remove = c.rect(part).expect("the focused file stays in view after wrapping");
        assert_eq!(c.part_at(remove.cx(), remove.cy()), Some(part));
    }

    #[test]
    fn compact_layout_reserves_room_for_fields_editor_and_full_save_note() {
        let (_feature, _prefs) = rich_prefs();
        compose::reset();
        compose::add_attachments((0..10).map(|i| crate::jmap::Attachment {
            blob_id: i.to_string(), name: format!("quarterly-planning-attachment-{i}.pdf"),
            mime: "application/pdf".into(), size: 410_000,
        }).collect());
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        for dark in [false, true] {
            for (width, height, compact, popped_out, text_scale) in [
                (468.0, 440.0, true, false, 1.0), (468.0, 440.0, true, false, 1.5),
                (520.0, 440.0, true, true, 1.5), (696.0, 530.0, false, false, 1.0),
                (980.0, 760.0, false, false, 1.0),
            ] {
                let cols = Colours::new(dark);
                let m = Metrics { text_scale, text: Metrics::DEFAULT.text * text_scale,
                    text_small: Metrics::DEFAULT.text_small * text_scale, ..Metrics::DEFAULT };
                let mut c = Composer::new("Reply all", "", &opening("", "", "Q3 planning"));
                c.show_bcc = true;
                c.save_note = "Draft saved 10:44".into();
                c.recipient_required = true;
                let mut bmp = mdshared_text::Bitmap::new(width as u32, height as u32);
                let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
                let area = Rect::new(0.0, 0.0, width, height);
                let mut look = Look { compact, popped_out, focus: Some(Part::Field(Fld::To)), ..Default::default() };
                draw(&mut p, &cols, &m, area, &mut c, &look);
                let send = c.rect(Part::Send).unwrap();
                let save = c.save_rect.unwrap();
                assert!(save.w >= p.measure(Face::Ui, m.text_small, &c.save_note));
                assert!(save.y >= send.bottom() || save.bottom() <= send.y || save.x > send.right());
                assert!(save.right() <= width && save.bottom() <= height);
                assert!(c.required_rect.unwrap().x > c.rect(Part::Field(Fld::To)).unwrap().right());
                assert!(c.body_rect.h >= 40.0);
                assert_eq!(c.att_visible, if compact { 2 } else { 3 });
                let format = c.rect(Part::Format(Format::Style)).unwrap();
                assert!(format.y >= c.head_view.bottom() && format.bottom() <= c.body_rect.y);
                if compact {
                    assert_eq!(c.rect(Part::Close).is_none(), popped_out);
                    assert!(c.rect(Part::Schedule).is_none());
                    assert!(c.rect(Part::More).is_some());
                    let link = c.rect(Part::Format(Format::Link)).unwrap();
                    let proof = c.rect(Part::Proofread).unwrap();
                    assert!(proof.x > link.right() && proof.x - link.right() <= 10.0);
                    let overflow = c.rect(Part::FormatMore).unwrap();
                    assert_eq!(format.cy(), overflow.cy());
                    assert!(c.rect(Part::Format(Format::Clear)).is_none());
                    if text_scale == 1.0 {
                        let to = c.rect(Part::Field(Fld::To)).unwrap();
                        let bcc = c.rect(Part::Field(Fld::Bcc)).unwrap();
                        assert_eq!(bcc.y - to.y, 40.0);
                    }
                } else {
                    assert!(c.rect(Part::Schedule).is_some());
                }
                c.set_text(Fld::To, &(0..25).map(|i| format!("planner-{i}@example.com")).collect::<Vec<_>>().join(", "));
                c.reveal_field(Fld::Cc);
                look.focus = Some(Part::Field(Fld::Cc));
                draw(&mut p, &cols, &m, area, &mut c, &look);
                assert!(c.head_scroll > 0.0);
                let cc = c.rect(Part::Field(Fld::Cc)).unwrap();
                assert!(c.head_view.contains(cc.cx(), cc.cy()));
                assert!(c.body_rect.h >= 40.0);
            }
        }
    }

    #[test]
    fn proofreading_and_folded_quote_leave_three_editor_lines_at_short_window_sizes() {
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        for (width, height, x, compact, text_scale, attachment_rows) in [
            (800, 520, 105.0, false, 1.0, 3),
            (800, 520, 105.0, false, 1.5, 2),
            (520, 480, 52.0, true, 1.0, 2),
            (520, 480, 52.0, true, 1.5, 2),
        ] {
            let _scopes = rich_prefs();
            let mut c = opened_reply(&reply_msg());
            c.reveal_field(Fld::Bcc);
            c.proofreading = true;
            assert!(c.quote_pill() && !c.quote.as_ref().unwrap().open);
            compose::add_attachments((0..10).map(|i| crate::jmap::Attachment {
                blob_id: i.to_string(), name: format!("quarterly-planning-attachment-{i}.pdf"),
                mime: "application/pdf".into(), size: 410_000,
            }).collect());
            let m = Metrics { text_scale, text: Metrics::DEFAULT.text * text_scale,
                text_small: Metrics::DEFAULT.text_small * text_scale, ..Metrics::DEFAULT };
            let mut bmp = mdshared_text::Bitmap::new(width, height);
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            let area = Rect::new(x, 40.0, width as f32 - x, height as f32 - 40.0);
            let look = Look { compact, focus: Some(Part::Body), ..Default::default() };
            draw(&mut p, &Colours::new(false), &m, area, &mut c, &look);
            let editor = c.body_rect;
            assert!(editor.h >= 3.0 * m.composer_text_size() * BODY_LINE, "{width}x{height}, {text_scale}: {editor:?}");
            assert!(c.rect(Part::SpellingNext).unwrap().bottom() <= editor.y);
            assert!(c.rect(Part::Quote).unwrap().bottom() < c.att_view.y);
            assert!(editor.bottom() < c.att_view.y);
            assert_eq!(c.att_visible, attachment_rows);
            assert!(c.head_max > 0.0, "the fields scroll to make room for text");
        }
    }

    #[test]
    fn a_wrapping_recipient_input_reveals_itself_without_undoing_manual_scroll() {
        let _scopes = rich_prefs();
        let mut c = Composer::new("New message", "", &opening("", "", "Planning"));
        c.reveal_field(Fld::Bcc);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut bmp = mdshared_text::Bitmap::new(520, 480);
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let area = Rect::new(52.0, 40.0, 468.0, 440.0);
        let look = Look { compact: true, focus: Some(Part::Field(Fld::Bcc)), ..Default::default() };
        let cols = Colours::new(false);
        draw(&mut p, &cols, &Metrics::DEFAULT, area, &mut c, &look);
        for i in 0..15 {
            c.fields[Fld::Bcc as usize].0.field_mut().set_text(&format!("planner-{i}@example.com,"));
            c.recip_edited(Fld::Bcc, None);
            draw(&mut p, &cols, &Metrics::DEFAULT, area, &mut c, &look);
            let input = c.rect(Part::Field(Fld::Bcc)).unwrap();
            assert!(input.y >= c.head_view.y && input.bottom() <= c.head_view.bottom(), "{input:?}");
        }
        assert_eq!(c.chips(Fld::Bcc).len(), 15);
        assert!(c.head_scroll > 0.0);
        c.head_scroll = 0.0;
        draw(&mut p, &cols, &Metrics::DEFAULT, area, &mut c, &look);
        assert_eq!(c.head_scroll, 0.0);
        assert!(c.rect(Part::Field(Fld::Bcc)).unwrap().y > c.head_view.bottom());
    }

    #[test]
    fn comp11_plain_draft_reopens_with_formatting_available_and_plain_export() {
        let (feature, _prefs) = rich_prefs();
        let draft = serde_json::json!({
            "id": "draft", "textBody": [{"partId": "t", "type": "text/plain"}],
            "bodyValues": {"t": {"value": "Workshop slides"}}
        });
        let (opening, _) = compose::start_draft(&draft);
        let mut c = Composer::new("Draft", "", &opening);
        assert!(c.format_editor().is_some());
        assert!(compose::outgoing(&c.form()).html.is_none());
        c.rich_body.as_mut().unwrap().select(0..8);
        assert!(c.apply_format(Format::Mark(crate::rte::model::Mark::Bold)));
        c.sync_body();
        assert!(compose::outgoing(&c.saved_form()).html.unwrap().contains("<strong>Workshop</strong>"));
        drop(feature);
        crate::settings::set_pref("plainTextMode", serde_json::json!(true));
        let (opening, _) = compose::start_draft(&draft);
        let c = Composer::new("Draft", "", &opening);
        assert!(c.format_editor().is_none());
        assert!(compose::outgoing(&c.form()).html.is_none());
    }

    #[test]
    fn review_original_participants_get_no_domain_hint() {
        let msg = serde_json::json!({"id":"original",
            "from":[{"email":"sender@gmial.com"}], "replyTo":[{"email":"reply@gmail.co"}],
            "to":[{"email":"to@hotnail.com"}], "cc":[{"email":"cc@outllok.con"}]});
        for kind in [compose::ComposeKind::Reply, compose::ComposeKind::ReplyAll, compose::ComposeKind::Forward] {
            let o = compose::start(kind, Some(&msg), "", &[]);
            let mut c = Composer::new("", "original", &o);
            c.known_domains = Some(Default::default());
            assert_eq!(c.domain_hint("other@gmial.com"), Some("gmail.com"));
            for original in ["Sender@GMIAL.com", "reply@gmail.co", "to@hotnail.com", "cc@outllok.con"] {
                assert!(c.domain_hint(original).is_none());
            }
        }
        let o = compose::start(compose::ComposeKind::New, None, "", &[]);
        let mut c = Composer::new("", "", &o);
        c.known_domains = Some(Default::default());
        assert_eq!(c.domain_hint("sender@gmial.com"), Some("gmail.com"));
    }

    #[test]
    fn domain_hint_corrects_only_its_chip_and_never_a_known_domain() {
        compose::reset();
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        let mut src = Sources::default();
        src.contacts.push((String::new(), "a@gnail.com".into()));
        src.recent.push((String::new(), "b@hotnail.com".into()));
        c.known_domains = Some(src.known_domains(&["c@gmali.com".into()]));
        for known in ["x@gnail.com", "x@hotnail.com", "x@gmali.com"] { assert!(c.domain_hint(known).is_none()); }
        c.set_text(Fld::To, "One <one@gmial.com>, two@gnail.com");
        let part = Part::FixDomain(Fld::To, 0, "gmail.com");
        draw_review_composer(&mut c, &review_look(Part::Field(Fld::To)));
        assert!(c.rect(part).is_some() && c.stops_for(false).contains(&part));
        assert!(c.text(Fld::To).contains("gmial.com"));
        c.fix_domain(Fld::To, 0, "gmail.com");
        assert!(c.text(Fld::To).contains("One <one@gmail.com>") && c.text(Fld::To).contains("two@gnail.com"));
    }

    #[test]
    fn comp16_hover_keeps_recipient_chip_rects_fixed() {
        compose::reset();
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        c.set_text(Fld::To, "Alex Smith <alex@first.com>, Alex Smith <alex@second.com>");
        let first = Part::Chip(Fld::To, 0);
        let second = Part::Chip(Fld::To, 1);
        let chips = c.chips(Fld::To);
        assert_eq!(chip_label(&chips[0], [&chips[1].full[..]].into_iter()), "Alex Smith · first.com");
        let mut look = review_look(Part::Field(Fld::To));
        draw_review_composer(&mut c, &look);
        let before = (c.rect(first), c.rect(second));
        look.hover = Some(first);
        draw_review_composer(&mut c, &look);
        assert_eq!((c.rect(first), c.rect(second)), before);
    }

    #[test]
    fn comp17_sub_address_remembers_the_committed_to_domain() {
        compose::reset();
        let _prefs = crate::settings::CacheScope::new();
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        c.set_text(Fld::To, "Ada Fernwood <ada@workshop.example>");
        c.fields[Fld::To as usize].0.field_mut().set_text("person@typed.example");
        assert_eq!(crate::subaddr::offered(&c.text(Fld::To)).1[0], "workshop");
        assert_eq!(crate::subaddr::recipients(&c.text(Fld::To)), ["ada@workshop.example", "person@typed.example"]);
        c.open_sub_address();
        c.over.as_mut().unwrap()[1].0.field_mut().set_text("slides");
        assert!(c.commit_override());
        assert_eq!(crate::settings::snapshot()[crate::identities::KEY_SUB_TAGS]["tagSuggestions"]["workshop.example"][0], "slides");
    }

    fn attach_test_pdf() {
        compose::add_attachments(vec![crate::jmap::Attachment {
            blob_id: "regular-pdf".into(), name: "Agenda.pdf".into(), mime: "application/pdf".into(), size: 12,
        }]);
    }

    fn assert_test_pdf(out: &crate::jmap::Outgoing) {
        assert_eq!(out.attachments.iter().map(|a| (a.blob_id.as_str(), a.mime.as_str())).collect::<Vec<_>>(),
            [("regular-pdf", "application/pdf")]);
    }

    #[test]
    fn rich_quote_open_close_and_undo_keep_one_edited_original() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
        use crate::rte::{self, model::{Block, Doc, Kind}};
        let _feature = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        compose::reset();
        let mut sig = crate::rte::html::import("<p><b>Robin</b></p>").remove(0);
        sig.signature = true;
        rte::set_doc(Doc { blocks: vec![Block::para("My reply"),
            Block::new(Kind::Quoted { html: "<p>Original quote</p>".into(), text: "Original quote".into(), open: false, cite: true }), sig] });
        let mut c = Composer::new("Reply", "", &compose::Opening::default());
        attach_test_pdf();
        c.toggle_quote();
        assert!(c.quote.as_ref().unwrap().open);
        let start = c.body.text().find("Original").unwrap();
        assert!(c.replace_body_range(start..start + "Original".len(), "Updated"));
        c.sync_body();
        for open in [true, false, true] {
            if c.quote.as_ref().unwrap().open != open { c.toggle_quote(); }
            assert_eq!(c.quote.as_ref().unwrap().open, open);
            let out = compose::outgoing(&c.saved_form());
            assert_eq!(out.text.matches("Updated quote").count(), 1);
            assert!(!out.text.contains("Original quote"));
            let html = out.html.as_deref().unwrap_or_default();
            assert_eq!(html.matches("Updated quote").count(), 1, "{html}");
            assert!(html.contains("<strong>Robin</strong>"));
            assert_test_pdf(&out);
        }
        assert!(c.body_menu_action(mdshared_ui::textarea::MenuAction::Undo));
        c.body_dirty = true;
        c.sync_body();
        assert!(!c.quote.as_ref().unwrap().open);
        assert_eq!(compose::outgoing(&c.saved_form()).text.matches("Updated quote").count(), 1);
    }

    fn formatted_draft_composer() -> Composer {
        use crate::rte::{html, model::Doc};
        let doc = Doc { blocks: html::import("<h2>Draft</h2><p>Body <em>end</em></p>") };
        let draft = serde_json::json!({"id": "d", "keywords": {"$draft": true},
            "htmlBody": [{"partId": "h", "type": "text/html"}], "bodyValues": {"h": {"value": html::export(&doc)}}});
        let (opening, _) = compose::start_draft(&draft);
        let c = Composer::new_with_editor("Draft", "", &opening, true);
        assert!(c.rich_body_active());
        c
    }

    #[test]
    fn template_insert_keeps_formatting_in_the_rich_editor_and_text_in_plain_mode() {
        use serde_json::json;
        let _rich = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        compose::reset();
        let t = json!({"subject": "", "isHTML": true, "body": "<p>Hi <strong>{{name}}</strong></p><ul><li>one</li></ul>"});
        let values: std::collections::HashMap<String, String> = [("name".to_string(), "A<b>".to_string())].into();
        let mut c = formatted_draft_composer();
        c.rich_body.as_mut().unwrap().select(0..0);
        let r = c.insert_template_body(&t, &values);
        assert!(r.html);
        c.sync_body();
        let html = crate::rte::to_html();
        assert!(html.contains("<strong>A&lt;b&gt;</strong>") && html.contains("<ul") && html.contains("<li") && html.contains("<em>end</em>"), "{html}");
        // a text template goes in as paragraphs, not markup
        let mut c = formatted_draft_composer();
        c.rich_body.as_mut().unwrap().select(0..0);
        c.insert_template_body(&json!({"subject": "", "isHTML": false, "body": "a <b> line"}), &Default::default());
        c.sync_body();
        assert!(crate::rte::to_text().contains("a <b> line"));
        // plain-text mode: the text of the template
        crate::settings::set_pref("plainTextMode", json!(true));
        // (an open composer keeps its mode: this stands for one opened after the change)
        compose::clear_recovery_mode();
        let r = c.insert_template_body(&t, &values);
        assert!(!r.html && !r.body.contains("<strong") && !r.body.contains("<li") && r.body.contains("Hi A<b>"), "{}", r.body);
    }

    fn reply_with_signature_composer(rich_mode: bool) -> Composer {
        use crate::rte::{self, model::{Block, Doc, Kind}};
        let mut sig = rte::html::import("<p><b>Robin</b></p>").remove(0);
        sig.signature = true;
        rte::set_doc(Doc { blocks: vec![Block::para("My reply"),
            Block::new(Kind::Quoted { html: "<p>Original quote</p>".into(), text: "Original quote".into(), open: false, cite: true }), sig] });
        let _ = rich_mode;
        Composer::new("Reply", "", &compose::Opening::default())
    }

    #[test]
    fn template_insert_on_the_standard_surface_keeps_formatting_signature_and_quote() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
        use serde_json::json;
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let t = json!({"subject": "", "isHTML": true, "body": "<p>Hi <strong>{{name}}</strong></p><ul><li>one</li></ul>"});
        let values: std::collections::HashMap<String, String> = [("name".to_string(), "Ann".to_string())].into();
        for rich in [false, true] {
            let _mode = compose::RichEditorScope::for_mode(rich);
            compose::reset();
            let mut c = reply_with_signature_composer(rich);
            assert!(!c.rich_body_active());
            c.body.set_caret(0);
            let r = c.insert_template_body(&t, &values);
            assert!(r.html);
            c.sync_body();
            let html = crate::rte::to_html();
            assert!(html.contains("<strong>Ann</strong>") && html.contains("<li"), "{rich} {html}");
            assert_eq!(html.matches("Robin").count(), 1, "{rich} {html}");
            assert_eq!(html.matches("Original quote").count(), 1, "{rich} {html}");
            assert!(html.find("Ann").unwrap() < html.find("My reply").unwrap(), "{html}");
            let doc = crate::rte::doc();
            assert!(doc.blocks.iter().any(|b| b.signature) && doc.blocks.iter().any(|b| matches!(b.kind, crate::rte::model::Kind::Quoted { .. })));
            // caret at the end of the reply text: after "My reply", whole blocks, not merged into it
            let mut c = reply_with_signature_composer(rich);
            let end = "My reply".len();
            c.body.set_caret(end);
            c.insert_template_body(&json!({"subject": "", "isHTML": true, "body": "<p>Regards</p>"}), &Default::default());
            c.sync_body();
            let doc = crate::rte::doc();
            let texts: Vec<String> = doc.blocks.iter().map(|b| b.text()).collect();
            assert_eq!(&texts[..2], ["My reply", "Regards"], "{rich} {texts:?}");
        }
    }

    #[test]
    fn a_new_message_with_a_formatted_template_is_sent_and_saved_as_html() {
        use serde_json::json;
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let t = json!({"subject": "", "isHTML": true, "body": "<p>Hi <strong>Ann</strong></p>"});
        for rich in [false, true] {
            let _mode = compose::RichEditorScope::for_mode(rich);
            compose::reset();
            crate::rte::set_doc(crate::rte::model::Doc::default());
            let mut c = Composer::new("New", "", &compose::Opening::default());
            c.insert_template_body(&t, &Default::default());
            c.sync_body();
            for form in [c.saved_form(), c.form()] {
                let out = compose::outgoing(&form);
                assert!(out.html.as_deref().is_some_and(|h| h.contains("<strong>Ann</strong>")), "{rich} {:?}", out.html);
            }
            // "Plain text only" wins, in both branches
            crate::settings::set_pref("plainTextMode", json!(true));
            let form = c.form();
            assert!(form.plain && compose::outgoing(&form).html.is_none(), "{rich}");
            crate::settings::set_pref("plainTextMode", json!(false));
        }
    }

    #[test]
    fn template_inserts_keep_the_signature_and_can_be_undone() {
        use serde_json::json;
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let t = json!({"subject": "", "isHTML": true, "body": "<p>Hi <em>Ann</em></p>"});
        for rich in [false, true] {
            let _mode = compose::RichEditorScope::for_mode(rich);
            compose::reset();
            let mut c = reply_with_signature_composer(rich);
            let before = c.body.text().to_string();
            c.body.set_caret(0);
            c.insert_template_body(&t, &Default::default());
            c.body.set_caret(0);
            c.insert_template_body(&t, &Default::default());
            c.sync_body();
            let html = compose::outgoing(&c.saved_form()).html.unwrap_or_default();
            assert!(html.contains("<strong>Robin</strong>") && html.matches("<em>Ann</em>").count() == 2, "{rich} {html}");
            assert_eq!(html.matches("Original quote").count(), 1, "{rich} {html}");
            // each insert is one undo step
            assert!(c.body_menu_action(mdshared_ui::textarea::MenuAction::Undo));
            c.body_dirty = true;
            c.sync_body();
            assert_eq!(crate::rte::to_html().matches("<em>Ann</em>").count(), 1, "{rich}");
            assert!(c.body_menu_action(mdshared_ui::textarea::MenuAction::Undo));
            c.body_dirty = true;
            c.sync_body();
            assert_eq!(c.body.text(), before, "{rich}");
            assert!(!crate::rte::to_html().contains("Ann"), "{rich}");
        }
    }

    #[test]
    fn template_undo_retracts_envelope_and_redo_restores_only_content() {
        use mdshared_ui::textarea::MenuAction;
        use serde_json::json;
        let _mode = compose::RichEditorScope::enabled();
        let opening = compose::start(compose::ComposeKind::New, None, "", &[]);
        let ids = [
            json!({"id": "personal", "email": "me@example.com"}),
            json!({"id": "work", "email": "me@work.example"}),
        ];
        compose::set_ordered_identities(&ids, &opening.reply);
        let mut c = Composer::new("New", "", &opening);
        c.set_text(Fld::To, "Original <original@example.com>");
        let before = c.template_state();
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        c.insert_template_body(&json!({"isHTML": true,
            "body": format!("<p>Logo</p><img src=\"data:image/png;base64,{png}\">")
        }), &Default::default());
        c.set_text(Fld::Subject, "Template subject");
        c.set_text(Fld::Cc, "cc@example.com");
        c.show_cc = true;
        c.from_index = compose::choose_identity("work").unwrap();
        c.from_id = "work".into();
        c.from_chosen = true;
        c.record_template(before);
        let cid = crate::rte::pending_inline_images()[0].0.clone();
        let doc = c.clipboard_image_result(&cid, &Ok("template-logo".into())).unwrap();
        compose::commit_rich_document(doc);
        assert!(c.body_menu_action(MenuAction::Undo));
        assert!(c.text(Fld::Subject).is_empty() && c.text(Fld::Cc).is_empty());
        assert_eq!(c.text(Fld::To), "Original <original@example.com>");
        assert_eq!(c.from_index, 0);
        assert!(!c.show_cc);
        assert!(compose::outgoing(&c.saved_form()).inline.is_empty());
        assert!(c.body_menu_action(MenuAction::Redo));
        assert_eq!(c.text(Fld::Subject), "Template subject");
        assert!(c.text(Fld::Cc).is_empty());
        assert_eq!(c.from_index, 0);
        assert_eq!(compose::outgoing(&c.saved_form()).inline[0].1.blob_id, "template-logo");
    }

    #[test]
    fn rereview_template_undo_keeps_all_recipients_after_a_writer_edit() {
        let _mode = compose::RichEditorScope::enabled();
        let opening = compose::start(compose::ComposeKind::New, None, "", &[]);
        let mut composer = Composer::new("New", "", &opening);
        for field in [Fld::To, Fld::Cc, Fld::Bcc] {
            composer.set_text(field, "keep@example.org, remove@example.org");
        }
        let before = composer.template_state();
        composer.insert_template_body(&serde_json::json!({"body":"Template"}), &Default::default());
        for field in [Fld::To, Fld::Cc, Fld::Bcc] {
            composer.set_text(field, "keep@example.org, remove@example.org, Ada <ada@example.org>");
        }
        composer.record_template(before);
        for field in [Fld::To, Fld::Cc, Fld::Bcc] {
            composer.set_text(field, "keep@example.org, Ada <ada@example.org>, pat@example.org");
        }
        assert!(composer.undo_body());
        let output = compose::outgoing(&composer.saved_form());
        for field in [output.to, output.cc, output.bcc] {
            assert_eq!(field, "keep@example.org, Ada <ada@example.org>, pat@example.org");
        }
    }

    #[test]
    fn round7_plain_prefix_trim_keeps_all_image_files() {
        let _prefs = crate::settings::CacheScope::new();
        let _legacy = compose::RichEditorScope::for_mode(false);
        crate::settings::set_pref("plainTextMode", serde_json::json!(true));
        let source = round7_photo_source("<p>Original {{source_code}}.</p>");
        for kind in [compose::ComposeKind::Forward, compose::ComposeKind::Reply] {
            let opening = compose::start(kind, Some(&source), "", &[]);
            let mut composer = Composer::new("Quote", "", &opening);
            if kind == compose::ComposeKind::Reply { composer.toggle_quote(); }
            composer.sync_body();
            let caption = composer.body.text().find("[Map]").unwrap();
            assert!(composer.replace_body_range(0..caption, ""));
            composer.sync_body();
            let fields = Fields { to: "pat@example.org".into(), ..composer.form() };
            let out = compose::outgoing(&fields);
            assert!(out.text.starts_with("[Map]") && out.html.is_none(), "{kind:?}: {}", out.text);
            let files: Vec<_> = out.attachments.iter().map(|file| file.name.as_str()).collect();
            assert!(files.contains(&"client-map.png") && files.contains(&"team-plan.png"), "{kind:?}: {files:?}");
            let prefs = crate::settings::Settings::with_prefs(Default::default());
            assert!(matches!(compose::check_send(&mut fields.clone(), &prefs, None), compose::SendCheck::Go(_, _, warnings) if warnings.is_empty()));
        }
    }

    #[test]
    fn round7_plain_editable_copy_keeps_photos_and_ordinary_files() {
        let _prefs = crate::settings::CacheScope::new();
        let _legacy = compose::RichEditorScope::for_mode(false);
        crate::settings::set_pref("plainTextMode", serde_json::json!(true));
        let source = round7_photo_source("<table><tr><td>Agenda</td></tr></table>");
        let opening = compose::start_editable_copy(&source);
        let composer = Composer::new("Editable draft copy", "", &opening);
        let files: Vec<_> = compose::attachment_rows().into_iter().map(|row| row.0).collect();
        assert_eq!(files, ["agenda.pdf", "client-map.png", "team-plan.png"]);
        let out = compose::outgoing(&composer.form());
        assert_eq!(out.to, "pat@example.org");
        assert!(out.html.is_none());
        assert_eq!(out.attachments.iter().map(|file| file.name.as_str()).collect::<Vec<_>>(), files);
    }

    #[test]
    fn round7_untouched_reopen_uses_saved_alternatives_and_source_origins() {
        let _prefs = crate::settings::CacheScope::new();
        let _rich = compose::RichEditorScope::enabled();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        let mut source = round7_photo_source("<p>Original {{source_code}}.</p>");
        source["textBody"] = serde_json::json!([{"partId":"t","type":"text/plain"}]);
        source["bodyValues"]["t"] = serde_json::json!({"value":"Original {{source_code}}.\nTelephone fallback: 020 7946 0123.\n"});
        let opening = compose::start(compose::ComposeKind::Forward, Some(&source), "", &[]);
        let composer = Composer::new("Forward", "", &opening);
        let fields = Fields { to: "pat@example.org".into(), ..composer.saved_form() };
        let saved = compose::outgoing(&fields);
        let mut fetched = crate::jmap::build_email_object(&saved, &serde_json::json!({"email":"robin@example.org"}), "drafts", true, "robin@example.org").unwrap();
        let structure = &fetched["bodyStructure"]["subParts"];
        let related = &structure[0]["subParts"][1]["subParts"];
        let mut files = related.as_array().unwrap()[1..].to_vec();
        files.extend_from_slice(&structure.as_array().unwrap()[1..]);
        fetched["attachments"] = serde_json::json!(files);
        fetched["textBody"] = serde_json::json!([{"partId":"t","type":"text/plain"}]);
        fetched["htmlBody"] = serde_json::json!([{"partId":"h","type":"text/html"}]);
        for plain in [false, true] {
            crate::settings::set_pref("plainTextMode", serde_json::json!(plain));
            let (opening, _) = compose::start_draft(&fetched);
            let mut composer = Composer::new("Draft", "", &opening);
            if !plain { assert!(crate::rte::html::to_text(&crate::rte::doc()).contains("[Map]")); }
            let mut fields = composer.form();
            let out = compose::outgoing(&fields);
            assert_eq!(out.text, saved.text);
            assert_eq!(out.html.as_ref(), if plain { None } else { saved.html.as_ref() });
            let prefs = crate::settings::Settings::with_prefs(Default::default());
            assert!(matches!(compose::check_send(&mut fields, &prefs, None),
                compose::SendCheck::Go(_, _, warnings) if warnings.is_empty()), "plain={plain}, origins={:?}", out.body_origins);
            assert!(composer.replace_body_range(0..0, "New note. "));
            composer.sync_body();
            let mut edited = composer.form();
            let out = compose::outgoing(&edited);
            assert!(out.text.starts_with("New note.") && out.text.contains("Telephone fallback: 020 7946 0123."));
            assert!(matches!(compose::check_send(&mut edited, &prefs, None), compose::SendCheck::Go(_, _, warnings) if warnings.is_empty()));
        }
    }

    #[test]
    fn round7_editing_html_only_words_preserves_the_independent_plain_text() {
        let _prefs = crate::settings::CacheScope::new();
        let _rich = compose::RichEditorScope::enabled();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        let draft = serde_json::json!({
            "subject":"Telephone", "to":[{"email":"pat@example.org"}],
            "textBody":[{"partId":"t","type":"text/plain"}], "htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"t":{"value":"Hello\nTelephone fallback: 020 7946 0123.\nClosing"},
                "h":{"value":"<p>Hello</p><p>Office contact details</p><p>Closing</p>"}}
        });
        for copy in [false, true] {
            let mut draft = draft.clone();
            let opening = if copy {
                draft["bodyValues"]["h"]["value"] = serde_json::json!("<form><input></form><p>Hello</p><p>Office contact details</p><p>Closing</p>");
                assert!(!compose::composer_draft(&draft));
                compose::start_editable_copy(&draft)
            } else { compose::start_draft(&draft).0 };
            let mut composer = Composer::new("Draft", "", &opening);
            let start = composer.body.text().find("contact").unwrap();
            assert!(composer.replace_body_range(start..start + "contact".len(), "telephone"));
            composer.sync_body();
            let out = compose::outgoing(&composer.form());
            assert_eq!(out.text, draft["bodyValues"]["t"]["value"].as_str().unwrap());
            assert!(out.html.as_deref().is_some_and(|html| crate::rte::html::html_text(html).contains("Office telephone details")),
                "copy={copy}: {:?}", out.html);
            let start = composer.body.text().find("telephone").unwrap();
            assert!(composer.replace_body_range(start..start + "telephone".len(), "{{deadline}}"));
            composer.sync_body();
            let mut fields = composer.form();
            let prefs = crate::settings::Settings::with_prefs(Default::default());
            assert!(matches!(compose::check_send(&mut fields, &prefs, None), compose::SendCheck::Go(_, _, warnings)
                if warnings == [compose::SendWarning::Placeholder(vec!["{{deadline}}".into()])]));
        }
    }

    #[test]
    fn round7_plain_caption_edits_never_add_or_remove_files() {
        let _prefs = crate::settings::CacheScope::new();
        let _legacy = compose::RichEditorScope::for_mode(false);
        crate::settings::set_pref("plainTextMode", serde_json::json!(true));
        let source = round7_photo_source("<p>Original text.</p>");
        let opening = compose::start(compose::ComposeKind::Forward, Some(&source), "", &[]);
        let mut composer = Composer::new("Forward", "", &opening);
        let m = composer.body.text().find("[Map]").unwrap() + 1;
        assert!(composer.replace_body_range(m..m + 1, "m"));
        composer.sync_body();
        assert!(compose::attachment_rows().iter().any(|row| row.0 == "client-map.png"));
        assert!(composer.replace_body_range(0..composer.body.text().len(), "Public update."));
        composer.sync_body();
        assert_eq!(compose::outgoing(&composer.form()).attachments.len(), 3);
        let map = compose::attachment_rows().iter().position(|row| row.0 == "client-map.png").unwrap();
        composer.remove_tray_file(map);
        assert_eq!(compose::outgoing(&composer.form()).attachments.len(), 2);
        assert!(composer.undo_body());
        assert_eq!(compose::outgoing(&composer.form()).attachments.len(), 3);

        let saved = compose::outgoing(&composer.saved_form());
        let mut fetched = crate::jmap::build_email_object(&saved, &serde_json::json!({"email":"robin@example.org"}), "drafts", true, "robin@example.org").unwrap();
        let parts = fetched["bodyStructure"]["subParts"].as_array().unwrap();
        assert!(parts[1..].iter().all(|part| part["disposition"] == "attachment" && part["cid"].is_null()));
        fetched["attachments"] = serde_json::json!(parts[1..]);
        fetched["textBody"] = serde_json::json!([{"partId":"t","type":"text/plain"}]);
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        let _rich = compose::RichEditorScope::enabled();
        let (opening, _) = compose::start_draft(&fetched);
        let reopened = Composer::new("Draft", "", &opening);
        let out = compose::outgoing(&reopened.form());
        assert!(out.inline.is_empty());
        assert_eq!(out.attachments.len(), 3);
    }

    fn round7_photo_source(intro: &str) -> serde_json::Value {
        serde_json::json!({"subject":"Thursday briefing", "from":[{"email":"robin@example.org"}],
            "to":[{"email":"pat@example.org"}], "htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":format!("{intro}<img src=\"cid:map@test\" alt=\"Map\"><img src=\"cid:plan@test\" alt=\"Plan\"><p>End of brief.</p>")}},
            "attachments":[{"cid":"map@test","blobId":"map","name":"client-map.png","type":"image/png"},
                {"cid":"plan@test","blobId":"plan","name":"team-plan.png","type":"image/png"},
                {"blobId":"agenda","name":"agenda.pdf","type":"application/pdf"}]})
    }

    #[test]
    fn round6_reopening_inline_draft_honors_pinned_plain_mode() {
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(true));
        let draft = serde_json::json!({"id":"draft", "subject":"Photo", "to":[{"email":"pat@example.org"}],
            "htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":"<p>Update</p><img src=\"cid:photo@test\" alt=\"Photo\">"}},
            "attachments":[{"partId":"2","cid":"photo@test","blobId":"image","name":"photo.png","type":"image/png"}]});
        let (opening, _) = compose::start_draft(&draft);
        let c = Composer::new("Draft", "", &opening);
        assert_eq!(compose::attachment_rows().iter().map(|row| row.0.as_str()).collect::<Vec<_>>(), ["photo.png"]);
        assert!(c.visible_images().next().is_none());
        let out = compose::outgoing(&c.form());
        assert!(out.html.is_none() && out.inline.is_empty());
        assert_eq!(out.to, "pat@example.org");
        assert_eq!(out.attachments[0].blob_id, "image");
        compose::remove_attachment(0);
        assert!(compose::outgoing(&c.form()).attachments.is_empty());
    }

    #[test]
    fn round6_plain_quote_edits_and_undo_leave_both_files_in_the_tray() {
        let _prefs = crate::settings::CacheScope::new();
        let _legacy = compose::RichEditorScope::for_mode(false);
        crate::settings::set_pref("plainTextMode", serde_json::json!(true));
        let mut source = serde_json::json!({"subject":"Pictures", "htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":"<p>Original text.</p><img src=\"cid:map@test\" alt=\"Map\"><img src=\"cid:timeline@test\" alt=\"Timeline\">"}},
            "attachments":[{"cid":"map@test","blobId":"map","name":"map.png","type":"image/png"},
                {"cid":"timeline@test","blobId":"timeline","name":"timeline.png","type":"image/png"}]});
        for (kind, same_label) in [(compose::ComposeKind::Forward, false), (compose::ComposeKind::Reply, false),
            (compose::ComposeKind::Forward, true), (compose::ComposeKind::Reply, true)] {
            if same_label {
                let html = source["bodyValues"]["h"]["value"].as_str().unwrap().replace("alt=\"Timeline\"", "alt=\"Map\"");
                source["bodyValues"]["h"]["value"] = serde_json::json!(html);
            }
            let opening = compose::start(kind, Some(&source), "", &[]);
            let mut c = Composer::new("Quote", "", &opening);
            if kind == compose::ComposeKind::Reply { c.toggle_quote(); c.sync_body(); }
            let names = |c: &Composer| compose::outgoing(&c.form()).attachments.into_iter().map(|file| file.name).collect::<Vec<_>>();
            assert_eq!(names(&c).len(), 2);
            let point = c.body.text().find("Original text").unwrap();
            assert!(c.replace_body_range(point..point, "See: "));
            c.sync_body();
            assert_eq!(names(&c).len(), 2);
            let start = c.body.text().find("[Map]").unwrap();
            assert!(c.replace_body_range(start..start + "[Map]".len(), ""));
            c.sync_body();
            assert_eq!(names(&c), ["map.png", "timeline.png"], "{kind:?}");
            assert!(c.undo_body());
            c.body_dirty = true;
            c.sync_body();
            assert_eq!(names(&c).len(), 2);
        }
    }

    #[test]
    fn round5_forward_sends_only_visible_tray_files_and_current_inline_images() {
        use serde_json::json;
        use mdshared_ui::textarea::MenuAction;
        let message = json!({"subject":"Payroll", "htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":"<p>Private figures</p><img src=\"cid:payroll@photo\">"}},
            "attachments":[{"cid":"payroll@photo","blobId":"chart","type":"image/png","name":"payroll-chart.png"}]});
        let _prefs = crate::settings::CacheScope::new();
        for plain in [false, true] {
            crate::settings::set_pref("plainTextMode", json!(plain));
            let _rich = compose::RichEditorScope::for_mode(!plain);
            let opening = compose::start(compose::ComposeKind::Forward, Some(&message), "", &[]);
            let mut c = Composer::new("Forward", "", &opening);
            c.sync_body();
            let intact = compose::outgoing(&c.form());
            assert_eq!(intact.html.is_none(), plain);
            assert_eq!(intact.inline.len(), usize::from(!plain));
            assert_eq!(intact.attachments.len(), usize::from(plain));
            assert_eq!(compose::attachment_rows().len(), usize::from(plain));
            let wire = crate::jmap::build_email_object(&intact, &json!({"email":"self@example.test"}), "sent", false, "self@example.test").unwrap();
            assert_eq!(wire.to_string().matches("payroll-chart.png").count(), 1);

            assert!(c.replace_body_range(0..c.body.text().len(), "Public meeting moved to Friday."));
            c.body_dirty = true;
            c.track_quote();
            c.sync_body();
            for action in [None, Some(MenuAction::Undo), Some(MenuAction::Redo)] {
                if let Some(action) = action {
                    assert!(c.body_menu_action(action));
                    c.body_dirty = true;
                    c.track_quote();
                    c.sync_body();
                }
                let sent = compose::outgoing(&c.form());
                if action == Some(MenuAction::Undo) {
                    assert_eq!(sent.attachments.len() + sent.inline.len(), 1, "plain mode: {plain}, text: {:?}", sent.text);
                } else {
                    assert_eq!(sent.text, "Public meeting moved to Friday.");
                    assert_eq!(compose::attachment_rows().len(), usize::from(plain));
                    assert_eq!(sent.attachments.len(), usize::from(plain));
                    assert!(sent.inline.is_empty());
                }
            }
        }
    }

    #[test]
    fn round5_template_history_retracts_envelope_after_thirty_three_undos() {
        let _prefs = crate::settings::CacheScope::new();
        for rich in [true, false] {
            crate::settings::set_pref("plainTextMode", serde_json::json!(!rich));
            let _editor = compose::RichEditorScope::for_mode(rich);
            let opening = compose::start(compose::ComposeKind::New, None, "", &[]);
            let mut c = Composer::new("New", "", &opening);
            for i in 0..33 {
                let before = c.template_state();
                c.insert_template_body(&serde_json::json!({"body":format!("Template {i}\n")}), &Default::default());
                if i == 0 { c.set_text(Fld::Subject, "Template subject"); }
                for field in [Fld::To, Fld::Cc, Fld::Bcc] { c.merge_template_recipients(field, "ada@example.org"); }
                c.record_template(before);
            }
            for _ in 0..33 {
                assert!(c.undo_body());
                c.body_dirty = true;
                c.sync_body();
            }
            let out = compose::outgoing(&c.saved_form());
            assert!(out.text.is_empty(), "{rich}: {:?}", out.text);
            assert!(out.subject.is_empty() && out.to.is_empty() && out.cc.is_empty() && out.bcc.is_empty(), "{rich}: {} / {} / {} / {}", out.subject, out.to, out.cc, out.bcc);
        }
    }

    #[test]
    fn round4_template_replay_never_exposes_a_recipient_moved_to_bcc() {
        use mdshared_ui::textarea::MenuAction;
        let _editor = compose::RichEditorScope::enabled();
        for field in [Fld::To, Fld::Cc, Fld::Bcc] {
            let opening = compose::start(compose::ComposeKind::New, None, "", &[]);
            let mut c = Composer::new("New", "", &opening);
            let before = c.template_state();
            c.insert_template_body(&serde_json::json!({"body":"Template body"}), &Default::default());
            c.set_text(Fld::Subject, "Template subject");
            c.set_text(field, "Ada <ada@example.org>");
            c.record_template(before);
            assert!(c.undo_body());
            c.set_text(field, "Ada <ada@example.org>");
            assert!(c.body_menu_action(MenuAction::Redo));
            c.set_text(field, "pat@example.org");
            c.set_text(Fld::Bcc, "Ada <ada@example.org>, blind@example.org");
            assert!(c.undo_body());
            assert!(c.text(Fld::Subject).is_empty());
            assert!(c.body_menu_action(MenuAction::Redo));
            let out = compose::outgoing(&c.saved_form());
            assert_eq!(out.subject, "Template subject");
            assert!(!out.to.contains("ada@") && !out.cc.contains("ada@"));
            assert_eq!(out.bcc, "Ada <ada@example.org>, blind@example.org");
        }
        let opening = compose::start(compose::ComposeKind::New, None, "", &[]);
        let mut c = Composer::new("New", "", &opening);
        let before = c.template_state();
        c.insert_template_body(&serde_json::json!({"body":"Template body"}), &Default::default());
        c.merge_template_recipients(Fld::To, "ada@example.org");
        c.record_template(before);
        c.open_override();
        c.over.as_mut().unwrap()[1].0.field_mut().set_text("alias@example.org");
        assert!(c.commit_override());
        assert!(c.undo_body());
        assert!(c.body_menu_action(MenuAction::Redo));
        let out = compose::outgoing(&c.saved_form());
        assert_eq!(out.to, "ada@example.org");
        assert_eq!(out.from_override.unwrap().1, "alias@example.org");
    }

    #[test]
    fn round4_repeated_templates_deduplicate_recipient_chips_per_field() {
        let _editor = compose::RichEditorScope::enabled();
        let opening = compose::start(compose::ComposeKind::New, None, "", &[]);
        let mut c = Composer::new("New", "", &opening);
        for _ in 0..2 {
            let before = c.template_state();
            c.insert_template_body(&serde_json::json!({"body":"Template"}), &Default::default());
            for field in [Fld::To, Fld::Cc, Fld::Bcc] {
                c.merge_template_recipients(field, "Ada <ada@example.org>");
            }
            c.record_template(before);
        }
        for field in [Fld::To, Fld::Cc, Fld::Bcc] { assert_eq!(c.chips(field).len(), 1); }
        assert!(c.undo_body());
        assert!(c.body_menu_action(mdshared_ui::textarea::MenuAction::Redo));
        for field in [Fld::To, Fld::Cc, Fld::Bcc] { assert_eq!(c.chips(field).len(), 1); }
    }

    #[test]
    fn round3_template_redo_keeps_exactly_the_writers_recipient_chips() {
        let _editor = compose::RichEditorScope::enabled();
        let opening = compose::start(compose::ComposeKind::New, None, "", &[]);
        let mut c = Composer::new("New", "", &opening);
        let fields = [(Fld::To, "ada@example.org"), (Fld::Cc, "cc@example.org"), (Fld::Bcc, "bcc@example.org")];
        let before = c.template_state();
        c.insert_template_body(&serde_json::json!({"body":"Template"}), &Default::default());
        for (field, user) in fields { c.set_text(field, &format!("{user}, template-only@example.org")); }
        c.record_template(before);
        assert!(c.undo_body());
        c.set_text(Fld::To, "ada@example.org, pat@example.org");
        c.set_text(Fld::Cc, "cc@example.org");
        c.set_text(Fld::Bcc, "My Contact <bcc@example.org>");
        assert!(c.body_menu_action(mdshared_ui::textarea::MenuAction::Redo));
        for (field, address) in fields {
            let chips = crate::recipients::parse_list(&c.text(field));
            assert_eq!(chips.iter().filter(|chip| chip.email == address).count(), 1);
            assert!(!chips.iter().any(|chip| chip.email == "template-only@example.org"));
        }
        assert!(c.undo_body());
        let output = compose::outgoing(&c.saved_form());
        assert_eq!(output.to, "ada@example.org, pat@example.org");
        assert_eq!(output.cc, "cc@example.org");
        assert_eq!(output.bcc, "My Contact <bcc@example.org>");
    }

    #[test]
    fn round3_editable_reply_copy_accepts_new_formatting() {
        let _editor = compose::RichEditorScope::enabled();
        let source = serde_json::json!({
            "id":"source", "__draftAccount":"owner", "inReplyTo":["thread@example.org"],
            "to":[{"email":"pat@example.org"}], "htmlBody":[{"partId":"html","type":"text/html"}],
            "bodyValues":{"html":{"value":"<form><input></form><p>Earlier text</p>"}}
        });
        assert!(!compose::composer_draft(&source));
        let opening = compose::start_editable_copy(&source);
        let mut c = Composer::new("Editable draft copy", "", &opening);
        assert!(c.rich_body_active());
        assert!(c.apply_format(Format::Mark(crate::rte::model::Mark::Bold)));
        assert!(c.insert_body_text("Bold review"));
        c.body_dirty = true;
        c.sync_body();
        let output = compose::outgoing(&c.saved_form());
        assert!(output.html.as_ref().is_some_and(|html| html.contains("<strong>Bold review</strong>")), "{:?}", output.html);
        assert_eq!(output.to, "pat@example.org");
        assert_eq!(output.in_reply_to, ["thread@example.org"]);
        assert_eq!(output.mail_account.as_deref(), Some("owner"));
        assert!(output.replaces_draft.is_none());
    }

    #[test]
    fn round3_warning_scrollbar_pages_and_captures_the_thumb() {
        use mdshared_ui::host::{Button, Event};
        let mut c = Composer::new("New", "", &compose::Opening::default());
        let mut warn = SendWarn::from_check(compose::SendWarning::Placeholder(vec!["{{editable}}".into()]), None);
        warn.scroll_viewport = Rect::new(0.0, 50.0, 105.0, 120.0);
        warn.scroll_max = 150.0;
        c.warn = Some(warn);
        let press = |x, y| Event::Press { x, y, button: Button::Left, clicks: 1 };
        let release = |x, y| Event::Release { x, y, button: Button::Left };
        c.warn_event(&press(97.0, 155.0));
        c.warn_event(&release(97.0, 155.0));
        assert!((0.0..150.0).contains(&c.warn.as_ref().unwrap().scroll) && c.warn.as_ref().unwrap().scroll > 0.0);
        c.warn.as_mut().unwrap().scroll = 0.0;
        c.warn_event(&press(97.0, 65.0));
        c.warn_event(&Event::PointerMove { x: 40.0, y: 190.0 });
        assert_eq!(c.warn.as_ref().unwrap().scroll, 150.0);
        c.warn_event(&release(40.0, 190.0));
        c.warn_event(&Event::PointerMove { x: 40.0, y: 50.0 });
        assert_eq!(c.warn.as_ref().unwrap().scroll, 150.0);
    }

    #[test]
    fn rereview_changing_signature_keeps_body_undo_and_redo() {
        let ids = [
            serde_json::json!({"id":"personal","email":"me@example.org","textSignature":"Personal"}),
            serde_json::json!({"id":"work","email":"me@work.example","textSignature":"Work"}),
        ];
        for rich in [true, false] {
            let _mode = compose::RichEditorScope::for_mode(rich);
            let opening = compose::start(compose::ComposeKind::New, None, "", &[]);
            compose::set_ordered_identities(&ids, &opening.reply);
            let mut composer = Composer::new("New", "", &opening);
            assert_eq!(composer.rich_body_active(), rich);
            composer.refresh_signature();
            assert!(composer.insert_body_text("Authored paragraph"));
            composer.body_dirty = true;
            composer.from_index = 1;
            composer.refresh_signature();
            assert!(composer.undo_body(), "rich editor: {rich}");
            assert!(!composer.body.text().contains("Authored paragraph"));
            assert!(composer.body.text().contains("Work"));
            assert!(!composer.body.text().contains("Personal"));
            assert!(composer.body_menu_action(mdshared_ui::textarea::MenuAction::Redo));
            assert!(composer.body.text().contains("Authored paragraph"));
        }
    }

    #[test]
    fn template_data_images_go_out_as_cid_parts() {
        use serde_json::json;
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        let t = json!({"subject": "", "isHTML": true, "body": format!("<p>Logo</p><p><img src=\"data:image/png;base64,{png}\"></p>")});
        for rich in [false, true] {
            let _mode = compose::RichEditorScope::for_mode(rich);
            compose::reset();
            crate::rte::set_doc(crate::rte::model::Doc::default());
            let mut c = Composer::new("New", "", &compose::Opening::default());
            c.insert_template_body(&t, &Default::default());
            c.sync_body();
            let pending = crate::rte::pending_inline_images();
            assert_eq!(pending.len(), 1, "{rich}");
            crate::rte::set_image_blob(&pending[0].0, "blob-1");
            let out = compose::outgoing(&c.saved_form());
            let html = out.html.unwrap_or_default();
            assert!(!html.contains("data:") && html.contains("cid:"), "{rich} {html}");
            assert_eq!(out.inline.len(), 1, "{rich}");
        }
    }

    #[test]
    fn template_blocks_go_in_whole_at_the_caret() {
        use crate::rte::model::{Block, Doc, Pos};
        use crate::rte::html::import;
        // caret at the start of a heading: the heading keeps its text and kind
        let mut d = Doc { blocks: import("<h2>Title</h2><p>Body</p>") };
        d.insert_whole(Pos::new(0, 0), import("<p>Hello Ann,</p><p>Regards</p>"));
        let t: Vec<String> = d.blocks.iter().map(|b| b.text()).collect();
        assert_eq!(t, ["Hello Ann,", "Regards", "Title", "Body"]);
        assert!(matches!(d.blocks[2].kind, crate::rte::model::Kind::Heading(2)));
        // inside a block it is split; one block keeps its kind
        let mut d = Doc { blocks: vec![Block::para("abcd")] };
        d.insert_whole(Pos::new(0, 2), import("<h2>X</h2>"));
        let t: Vec<String> = d.blocks.iter().map(|b| b.text()).collect();
        assert_eq!(t, ["ab", "X", "cd"]);
        assert!(matches!(d.blocks[1].kind, crate::rte::model::Kind::Heading(2)));
        // an empty block is replaced
        let mut d = Doc { blocks: vec![Block::para("")] };
        d.insert_whole(Pos::new(0, 0), import("<p>One</p><p>Two</p>"));
        assert_eq!(d.blocks.iter().map(|b| b.text()).collect::<Vec<_>>(), ["One", "Two"]);
    }

    #[test]
    fn rich_editor_template_at_caret_zero_keeps_the_draft_and_unsupported_blocks_fall_back() {
        use serde_json::json;
        let _rich = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        compose::reset();
        let mut c = formatted_draft_composer();
        c.rich_body.as_mut().unwrap().select(0..0);
        c.insert_template_body(&json!({"subject": "", "isHTML": true, "body": "<p>Hello</p><p>Regards</p>"}), &Default::default());
        let texts: Vec<String> = c.rich_body.as_ref().unwrap().editor.doc.blocks.iter().map(|b| b.text()).collect();
        assert_eq!(texts[..3], ["Hello", "Regards", "Draft"], "{texts:?}");
        assert!(c.rich_body_active());
        // the opt-in editor shows a table too
        c.rich_body.as_mut().unwrap().select(0..0);
        c.insert_template_body(&json!({"subject": "", "isHTML": true, "body": "<table><tr><td>cell</td></tr></table>"}), &Default::default());
        assert!(c.rich_body_active());
        c.sync_body();
        assert!(crate::rte::to_html().contains("cell"));
        // a rule it cannot show: the text area takes over, the rule is kept
        let end = c.rich_body.as_ref().unwrap().text().len();
        c.rich_body.as_mut().unwrap().select(end..end);
        c.insert_template_body(&json!({"subject": "", "isHTML": true, "body": "<p>Above</p><hr><p>Below</p>"}), &Default::default());
        assert!(!c.rich_body_active());
        c.sync_body();
        let html = crate::rte::to_html();
        // the rule goes where the formatted editor's caret was, after the table and the draft
        let (cell, draft, rule) = (html.find("cell").unwrap(), html.find("Draft").unwrap(), html.find("<hr").unwrap());
        assert!(cell < draft && draft < rule, "{html}");
        assert_eq!(html.matches("<hr").count(), 1, "{html}");
        // one undo takes the rule out again
        assert!(c.body_menu_action(mdshared_ui::textarea::MenuAction::Undo));
        c.body_dirty = true;
        c.sync_body();
        let html = crate::rte::to_html();
        assert!(!html.contains("<hr") && html.contains("cell") && html.contains("Draft"), "{html}");
    }

    /// What Windows hands over for three rows copied in Excel: the CF_HTML fragment only,
    /// which opens inside the table, at its columns (made up, in the shape Excel 2016 and 365 write).
    pub(super) const EXCEL_FRAGMENT: &str = "\r\n <col width=64 span=2 style='width:48pt'>\r\n <col width=80 style='width:60pt'>\r\n \
        <tr height=20 style='height:15.0pt'>\r\n  <td height=20 class=xl65 width=64 style='height:15.0pt;width:48pt'>Item</td>\r\n  \
        <td class=xl65 width=64 style='width:48pt'>Qty</td>\r\n  <td class=xl65 width=80 style='width:60pt'>Note</td>\r\n </tr>\r\n \
        <tr height=20 style='height:15.0pt'>\r\n  <td height=20 style='height:15.0pt'><b>Apples</b></td>\r\n  \
        <td align=right>3</td>\r\n  <td class=xl66></td>\r\n </tr>\r\n <tr height=20 style='height:15.0pt'>\r\n  \
        <td height=20 style='height:15.0pt'><a href=\"https://example.test/pears\">Pears</a></td>\r\n  \
        <td align=right>12</td>\r\n  <td><i>ripe</i></td>\r\n </tr>\r\n";

    #[test]
    fn excel_paste_keeps_its_table_in_the_formatted_editor_the_sent_html_and_aligned_plain_text() {
        let (_feature, _prefs) = rich_prefs();
        let prefs = crate::settings::Settings::with_prefs(serde_json::Map::new());
        let mut c = Composer::new("New message", "", &opening("ada@example.com", "", "Order"));
        type_at(&mut c, 0, "Order:");
        let at = c.rich_body.as_ref().unwrap().text().len();
        type_at(&mut c, at, "\n");
        let before = c.rich_body.as_ref().unwrap().editor.doc.clone();
        assert!(c.rich_body.as_mut().unwrap().paste_html(EXCEL_FRAGMENT));
        c.sync_rich_preview();
        c.body_dirty = true;
        // the formatting editor keeps the draft and shows the table
        assert!(c.rich_body_active());
        c.sync_body();
        let doc = crate::rte::doc();
        let cells: Vec<_> = doc.blocks.iter().filter(|b| b.kind.is_cell()).collect();
        assert_eq!(cells.iter().map(|b| b.text()).collect::<Vec<_>>(),
            ["Item", "Qty", "Note", "Apples", "3", "", "Pears", "12", "ripe"]);
        assert!(cells[3].runs[0].marks.bold && cells[8].runs[0].marks.italic);
        assert_eq!(cells[6].runs[0].marks.link.as_deref(), Some("https://example.test/pears"));
        assert_eq!(cells[4].align, crate::rte::model::Align::Right);
        let compose::SendCheck::Go(out, _, _) = c.check_send(&prefs, None) else { panic!("draft failed validation") };
        let html = out.html.unwrap();
        assert_eq!(html.matches("<tr>").count(), 3, "{html}");
        assert!(html.contains("<strong>Apples</strong>") && html.contains("href=\"https://example.test/pears\""), "{html}");
        assert!(!html.contains("xl65") && !html.contains("15.0pt"), "{html}");
        // the text/plain part lines the columns up
        let pears = "Pears <https://example.test/pears>";
        let w = pears.len();
        let table = format!("{:w$} | Qty | Note\n{:w$} | 3   | \n{pears} | 12  | ripe", "Item", "Apples");
        assert!(out.text.contains(&table), "{}", out.text);
        // one undo takes the table out again, formatting and all
        assert!(c.body_menu_action(mdshared_ui::textarea::MenuAction::Undo));
        assert!(c.note.is_empty(), "{}", c.note);
        assert_eq!(c.rich_body.as_ref().unwrap().editor.doc, before);
    }

    #[test]
    fn a_single_cell_or_a_one_column_layout_table_pastes_as_paragraphs() {
        let (_feature, _prefs) = rich_prefs();
        for html in [
            "<td height=20 class=xl65 width=64 style='height:15.0pt;width:48pt'>Total</td>\r\n",
            "<table width=600><tr><td><h2>Newsletter</h2></td></tr><tr><td>Read <b>this</b>.</td></tr></table>",
            "<table><tr><td>One</td><td>row</td></tr></table>",
        ] {
            let mut c = Composer::new("New message", "", &opening("ada@example.com", "", "Order"));
            assert!(c.rich_body.as_mut().unwrap().paste_html(html), "{html}");
            let doc = &c.rich_body.as_ref().unwrap().editor.doc;
            assert!(!doc.blocks.iter().any(|b| b.kind.is_cell()), "{html}: {doc:?}");
        }
    }

    #[test]
    fn a_saved_draft_with_a_pasted_table_reopens_in_the_formatted_editor_unchanged() {
        let (_feature, _prefs) = rich_prefs();
        let mut c = Composer::new("New message", "", &opening("ada@example.com", "", "Order"));
        type_at(&mut c, 0, "Order:");
        let at = c.rich_body.as_ref().unwrap().text().len();
        type_at(&mut c, at, "\n");
        assert!(c.rich_body.as_mut().unwrap().paste_html(EXCEL_FRAGMENT));
        // a header row, a cell of two lines, one ending in a break
        let rich = c.rich_body.as_mut().unwrap();
        let first = rich.editor.doc.blocks.iter().position(|b| b.kind.is_cell()).unwrap();
        rich.editor.select(crate::rte::model::Pos::new(first, 0), crate::rte::model::Pos::new(first, 0));
        assert!(rich.editor.table_op("header"));
        rich.editor.select(crate::rte::model::Pos::new(first + 8, 4), crate::rte::model::Pos::new(first + 8, 4));
        assert_eq!(rich.paste_plain("\nsoft\n"), mdshared_ui::textarea::Outcome::Edited);
        c.sync_rich_preview();
        c.body_dirty = true;
        c.sync_body();
        let saved = crate::rte::doc();
        let cells = |doc: &crate::rte::model::Doc| doc.blocks.iter().filter(|b| b.kind.is_cell()).cloned().collect::<Vec<_>>();
        // the table as it is sent (export leaves out where each piece of text came from)
        let table = |doc: &crate::rte::model::Doc| crate::rte::html::export(&crate::rte::model::Doc { blocks: cells(doc) });
        let before = cells(&saved);
        assert!(matches!(before[0].kind, crate::rte::model::Kind::Cell { header: true, .. }), "{before:?}");
        assert_eq!(before[4].align, crate::rte::model::Align::Right);
        assert_eq!(before[8].text(), "ripe\nsoft\n");
        let html = compose::outgoing(&c.saved_form()).html.unwrap();
        let draft = serde_json::json!({"id":"saved","htmlBody":[{"partId":"h","type":"text/html"}],"bodyValues":{"h":{"value":html}}});
        // it opens directly in the formatted editor: no copy of the draft, no text editor
        assert!(compose::composer_draft(&draft), "{html}");
        let (opening, _) = compose::start_draft(&draft);
        let reopened = Composer::new("Draft", "", &opening);
        assert!(reopened.rich_body_active());
        assert_eq!(table(&reopened.rich_body.as_ref().unwrap().editor.doc), table(&saved));
        assert_eq!(compose::outgoing(&reopened.saved_form()).html.unwrap(), html);
    }

    #[test]
    fn a_table_pasted_into_a_table_cell_goes_in_as_its_text() {
        let (_feature, _prefs) = rich_prefs();
        let mut c = Composer::new("New message", "", &opening("ada@example.com", "", "Order"));
        let rich = c.rich_body.as_mut().unwrap();
        assert!(rich.paste_html(EXCEL_FRAGMENT));
        let first = rich.editor.doc.blocks.iter().position(|b| b.kind.is_cell()).unwrap();
        rich.editor.select(crate::rte::model::Pos::new(first, 4), crate::rte::model::Pos::new(first, 4));
        assert!(rich.paste_html("<table><tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>"));
        let doc = &rich.editor.doc;
        assert_eq!(doc.blocks.iter().filter(|b| b.kind.is_cell()).count(), 9);
        assert_eq!(doc.blocks[first].text(), "Itema\tb\nc\td");
    }

    #[test]
    fn quick_save_drops_the_quoted_original_and_its_intro() {
        use crate::rte::{self, model::{Block, Doc, Kind}};
        let q = |cite| Block::new(Kind::Quoted { html: "<p>Orig</p>".into(), text: "Orig".into(), open: false, cite });
        rte::set_doc(Doc { blocks: vec![Block::para("Mine"), Block::para("On Mon, 1 Dec 2026, Ann wrote:"), q(true)] });
        let body = crate::tplflow::draft_fields(false, "S", "n").0.body;
        assert!(body.contains("Mine") && !body.contains("Orig") && !body.contains("wrote"), "{body}");
        rte::set_doc(Doc { blocks: vec![Block::para("Mine"), Block::para("---------- Forwarded message ----------"),
            Block::para("From: Ann <ann@x.test>\nDate: Mon\nSubject: Plan"), q(false)] });
        let body = crate::tplflow::draft_fields(true, "S", "n").0.body;
        assert_eq!(body.trim(), "Mine");
        // the user's own "Label: value" lines and a signature right above the intro stay
        rte::set_doc(Doc { blocks: vec![Block::para("Order: 1234"), Block::para("PS: call me"),
            Block::para("Here are the details:"), Block::para("Tel: +1 555"), Block::para("On Mon, Ann wrote:"), q(true)] });
        let body = crate::tplflow::draft_fields(true, "S", "n").0.body;
        for l in ["Order: 1234", "PS: call me", "Here are the details:", "Tel: +1 555"] { assert!(body.contains(l), "{body}"); }
        assert!(!body.contains("wrote") && !body.contains("Orig"), "{body}");
        // a forward without its forward line: only the original goes
        rte::set_doc(Doc { blocks: vec![Block::para("Mine"), Block::para("Tel: +1 555"), q(false)] });
        let body = crate::tplflow::draft_fields(true, "S", "n").0.body;
        assert!(body.contains("Tel: +1 555") && !body.contains("Orig"), "{body}");
        // headers split into their own paragraphs (a reopened draft), the user's line above stays
        rte::set_doc(Doc { blocks: vec![Block::para("Order: 1234"), Block::para("---------- Forwarded message ----------"),
            Block::para("From: Ann <ann@x.test>"), Block::para("Date: Mon"), Block::para("Subject: Plan"), q(false)] });
        assert_eq!(crate::tplflow::draft_fields(true, "S", "n").0.body.trim(), "Order: 1234");
    }

    #[test]
    fn composer_quick_save_stores_html_when_the_draft_is_rich() {
        use serde_json::json;
        let _rich = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        compose::reset();
        let mut c = formatted_draft_composer();
        c.sync_body();
        assert!(c.rich_format_active());
        let (f, _) = crate::tplflow::draft_fields(!c.rich_format_active(), "S", "n");
        assert!(f.html && f.body.contains("<h2") && f.body.contains("<em>end</em>"), "{}", f.body);
        crate::settings::set_pref("plainTextMode", json!(true));
        assert!(c.rich_format_active(), "an open composer keeps its mode");
        compose::clear_recovery_mode();
        assert!(!c.rich_format_active());
        let (f, _) = crate::tplflow::draft_fields(!c.rich_format_active(), "S", "n");
        assert!(!f.html && !f.body.contains('<'));
    }

    #[test]
    fn backspace_below_an_inline_image_keeps_it_and_the_folded_reply() {
        use crate::rte::{html, model::{Block, Doc, Kind}};
        use mdshared_ui::{gfx::Gfx, keys::{KeyName, Mods}, textarea::{MenuAction, Outcome}};
        use serde_json::json;
        let _feature = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let mut blocks = html::import(r#"<p>Above</p><img src="cid:photo" alt="Photo"><p>Below</p>"#);
        blocks.push(Block::new(Kind::Quoted {
            html: "<p>Hidden original</p>".into(), text: "Hidden original".into(), cite: true, open: false,
        }));
        let draft = json!({"id":"draft", "htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":html::export(&Doc { blocks })}},
            "attachments":[{"cid":"photo","blobId":"photo-blob","type":"image/png","name":"Photo.png"}]});
        let (opening, _) = compose::start_draft(&draft);
        let mut c = Composer::new_with_editor("Reply", "", &opening, false);
        attach_test_pdf();
        let original = c.body.text().to_owned();
        let at = original.find("Below").unwrap();
        c.body.set_caret(at);
        let mut gfx = Gfx::new();
        let area = Area::new(Rect::new(0.0, 0.0, 360.0, 160.0), Face::Ui, 14.0, 1.0);
        assert_eq!(c.body.key_with_repeat(&mut gfx, area, &KeyName::Backspace, Mods::default(), None, false), Outcome::Edited);
        c.body_dirty = true;
        c.track_quote();
        for undo in [false, true] {
            if undo {
                assert!(c.body_menu_action(MenuAction::Undo));
                c.body_dirty = true;
                c.track_quote();
            }
            c.sync_body();
            assert!(!c.quote.as_ref().unwrap().open);
            let out = compose::outgoing(&c.form());
            let html = out.html.as_deref().unwrap();
            assert!(html.contains("src=\"cid:photo\"") && html.contains("<p>Hidden original</p>"));
            assert_eq!(out.text.matches("Hidden original").count(), 1);
            assert!(out.text.contains("Below") && !out.text.contains('▧'));
            assert_eq!(out.inline[0].1.blob_id, "photo-blob");
            assert_test_pdf(&out);
        }
        assert_eq!(c.body.text(), original);
    }

    #[test]
    fn cut_autosave_and_paste_rebind_the_image_after_the_other_image() {
        use crate::rte::{html, model::Doc};
        use serde_json::json;
        let _feature = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let source = html::export(&Doc { blocks: html::import(
            r#"<p>Above</p><img src="cid:photo-a" alt="Picture A"><img src="cid:photo-b" alt="Picture B"><p>After B</p>"#) });
        let draft = json!({"id":"draft","htmlBody":[{"partId":"h","type":"text/html"}],"bodyValues":{"h":{"value":source}},
            "attachments":[
                {"cid":"photo-a","blobId":"blob-a","type":"image/png","name":"A.png"},
                {"cid":"photo-b","blobId":"blob-b","type":"image/png","name":"B.png"}
            ]});
        let (opening, _) = compose::start_draft(&draft);
        let mut c = Composer::new_with_editor("Draft", "", &opening, false);
        let marker = c.images[0].marker.clone();
        let at = c.body.text().find(&marker).unwrap();
        let a_line = at..at + marker.len() + 1;
        // Exercise the textarea edits using a local clipboard payload.
        let cut = c.body.text()[a_line.clone()].trim_end_matches('\n').to_owned();
        assert!(c.replace_body_range(a_line, ""));
        c.sync_body();
        let autosaved = compose::outgoing(&c.saved_form());
        assert!(!autosaved.html.as_deref().unwrap().contains("cid:photo-a"));
        assert_eq!(autosaved.inline.iter().map(|(_, part)| part.blob_id.as_str()).collect::<Vec<_>>(), ["blob-b"]);
        c.body.set_caret(c.body.text().len());
        assert!(c.insert_body_text(&format!("\n{cut}")));
        c.body_dirty = true;
        c.track_quote();
        c.sync_body();
        let sent = compose::outgoing(&c.form());
        let html = sent.html.as_deref().unwrap();
        assert!(html.find("cid:photo-b").unwrap() < html.find("cid:photo-a").unwrap());
        assert!(sent.text.contains("[Picture B]\nAfter B\n[Picture A]"), "{}", sent.text);
        assert!(sent.attachments.is_empty() && !html.contains('▧'));
        assert_eq!(sent.inline.iter().map(|(cid, part)| (cid.as_str(), part.blob_id.as_str())).collect::<Vec<_>>(),
            [("photo-b", "blob-b"), ("photo-a", "blob-a")]);
    }

    #[test]
    fn quoted_image_with_dollar_in_cid_carries_its_blob_in_both_modes() {
        use serde_json::json;
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let mut message = json!({
            "id":"original", "subject":"Original", "from":[{"email":"sender@example.test"}],
            "htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":"<p>Chart<img src=\"cid:chart$1@example.test\" alt=\"Quarterly chart\"></p>"}},
            "attachments":[{"cid":"<chart$1@example.test>","blobId":"chart-blob","type":"image/png","name":"Chart.png"}]
        });
        for rich in [false, true] {
            let _feature = rich.then(compose::RichEditorScope::enabled);
            let opening = compose::start(compose::ComposeKind::Reply, Some(&message), "self@example.test", &[]);
            let mut c = Composer::new("Reply", "", &opening);
            assert!(c.replace_body_range(0..0, "Thanks"));
            c.sync_body();
            let sent = compose::outgoing(&c.form());
            assert!(sent.text.contains("Thanks") && sent.text.contains("Chart"));
            assert!(sent.html.as_deref().unwrap().contains("src=\"cid:chart$1@example.test\""));
            assert_eq!(sent.inline.len(), 1);
            assert_eq!(sent.inline[0].0, "chart$1@example.test");
            assert_eq!(sent.inline[0].1.blob_id, "chart-blob");
            let wire = crate::jmap::build_email_object(&sent, &json!({"email":"self@example.test"}), "sent", false, "self@example.test").unwrap();
            let inline = &wire["bodyStructure"]["subParts"][1]["subParts"][1];
            assert_eq!(inline["cid"], "chart$1@example.test");
            assert_eq!(inline["blobId"], "chart-blob");
        }
        let _feature = compose::RichEditorScope::enabled();
        message["bodyValues"]["h"]["value"] = json!(r#"<p>Chart<img src="CID:chart$1@example.test" alt="Quarterly chart"></p>"#);
        let opening = compose::start(compose::ComposeKind::Reply, Some(&message), "self@example.test", &[]);
        let mut c = Composer::new("Reply", "", &opening);
        assert!(c.replace_body_range(0..0, "Thanks"));
        c.sync_body();
        let sent = compose::outgoing(&c.form());
        assert!(sent.text.starts_with("Thanks"));
        assert!(sent.html.as_deref().unwrap().contains(r#"src="CID:chart$1@example.test""#));
        assert!(sent.attachments.is_empty());
        let wire = crate::jmap::build_email_object(&sent, &json!({"email":"self@example.test"}), "sent", false, "self@example.test").unwrap();
        let inline = &wire["bodyStructure"]["subParts"][1]["subParts"][1];
        assert_eq!(inline["cid"], "chart$1@example.test");
        assert_eq!(inline["blobId"], "chart-blob");

        message["bodyValues"]["h"]["value"] = json!(r#"<p>Chart<img src="cId:chart%2FQ1@example.test"></p>"#);
        message["attachments"][0]["cid"] = json!("<chart/Q1@example.test>");
        let opening = compose::start(compose::ComposeKind::Reply, Some(&message), "self@example.test", &[]);
        let mut c = Composer::new("Reply", "", &opening);
        assert!(c.replace_body_range(0..0, "Thanks"));
        c.sync_body();
        let sent = compose::outgoing(&c.form());
        assert!(sent.html.as_deref().unwrap().contains("cId:chart%2FQ1@example.test"));
        let wire = crate::jmap::build_email_object(&sent, &json!({"email":"self@example.test"}), "sent", false, "self@example.test").unwrap();
        let inline = &wire["bodyStructure"]["subParts"][1]["subParts"][1];
        assert_eq!(inline["cid"], "chart/Q1@example.test");
        assert_eq!(inline["blobId"], "chart-blob");
    }

    #[test]
    fn forward_wire_keeps_punctuated_content_ids_as_inline_parts() {
        use serde_json::json;
        let _feature = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let cids = ["team's-chart@example.test", "Costs$(Q1)+tax=15%@example.test"];
        let html = format!(r#"<p>Charts</p><img src="cid:{}"><img src="CiD:{}">"#, cids[0], cids[1].replace('%', "%25"));
        let message = json!({
            "id":"original", "subject":"Charts", "from":[{"email":"sender@example.test"}],
            "htmlBody":[{"partId":"h","type":"text/html"}], "bodyValues":{"h":{"value":html}},
            "attachments":[
                {"cid":cids[0],"blobId":"team-chart","type":"image/png","name":"Team.png","disposition":"attachment"},
                {"cid":format!("<{}>", cids[1]),"blobId":"cost-chart","type":"image/png","name":"Costs.png"},
                {"cid":"separate@example.test","blobId":"team-chart","type":"image/png","name":"Separately attached.png","disposition":"attachment"}
            ]
        });
        let opening = compose::start(compose::ComposeKind::Forward, Some(&message), "self@example.test", &[]);
        let mut c = Composer::new("Forward", "", &opening);
        assert!(c.replace_body_range(0..0, "See the attached charts."));
        c.sync_body();
        let sent = compose::outgoing(&c.form());
        assert_eq!(sent.attachments.len(), 1);
        assert_eq!(sent.inline.iter().map(|(cid, _)| cid.as_str()).collect::<Vec<_>>(), cids);
        let wire = crate::jmap::build_email_object(&sent, &json!({"email":"self@example.test"}), "sent", false, "self@example.test").unwrap();
        let body = &wire["bodyStructure"]["subParts"];
        assert_eq!(body[1]["blobId"], "team-chart");
        assert_eq!(body[1]["name"], "Separately attached.png");
        assert_eq!(body[1]["disposition"], "attachment");
        let related = &body[0]["subParts"][1];
        assert_eq!(related["type"], "multipart/related");
        let parts = related["subParts"].as_array().unwrap();
        assert_eq!(parts.len(), 3);
        for ((part, cid), blob) in parts[1..].iter().zip(cids).zip(["team-chart", "cost-chart"]) {
            assert_eq!(part["cid"], cid);
            assert_eq!(part["blobId"], blob);
            assert_eq!(part["disposition"], "inline");
        }
        assert!(wire["bodyValues"]["t"]["value"].as_str().unwrap().contains("Charts"));
        assert_eq!(wire["bodyValues"]["h"]["value"].as_str(), sent.html.as_deref());

        crate::settings::set_pref("plainTextMode", json!(true));
        let opening = compose::start(compose::ComposeKind::Forward, Some(&message), "self@example.test", &[]);
        let (carried_regular, carried_inline) = compose::take_carried();
        assert_eq!(carried_regular.len(), 3);
        assert!(carried_inline.is_empty());
        compose::put_carried(carried_regular, carried_inline);
        let mut c = Composer::new("Forward", "", &opening);
        assert!(c.replace_body_range(0..0, "Forward the files."));
        c.sync_body();
        let sent = compose::outgoing(&c.form());
        assert!(sent.html.is_none() && sent.inline.is_empty());
        let wire = crate::jmap::build_email_object(&sent, &json!({"email":"self@example.test"}), "sent", false, "self@example.test").unwrap();
        let parts = wire["bodyStructure"]["subParts"].as_array().unwrap();
        assert_eq!(parts[0]["type"], "text/plain");
        assert_eq!(parts.len(), 4);
        for (part, (name, blob)) in parts[1..].iter().zip([
            ("Separately attached.png", "team-chart"), ("Team.png", "team-chart"), ("Costs.png", "cost-chart"),
        ]) {
            assert_eq!(part["name"], name);
            assert_eq!(part["blobId"], blob);
            assert_eq!(part["disposition"], "attachment");
        }
    }

    #[test]
    fn saved_rich_formatting_reopens_and_sends_with_the_flag_off() {
        use serde_json::json;
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let ident = json!({"email":"self@example.test"});
        let out = crate::jmap::Outgoing {
            rich_compose: Some(true),
            text: "Report".into(),
            html: Some(crate::rte::html::export(&crate::rte::model::Doc {
                blocks: crate::rte::html::import("<h2>Report</h2>"),
            })),
            ..Default::default()
        };
        let mut draft = crate::jmap::build_email_object(&out, &ident, "drafts", true, "self@example.test").unwrap();
        draft["id"] = json!("rich-report");
        draft["htmlBody"] = json!([{"partId":"h","type":"text/html"}]);
        draft["textBody"] = json!([{"partId":"t","type":"text/plain"}]);
        let opening = {
            let _flag_off = compose::RichEditorScope::for_mode(false);
            let mut unmarked = draft.clone();
            unmarked.as_object_mut().unwrap().remove(&format!("header:{}:asText", crate::jmap::RICH_DRAFT_HEADER));
            assert!(!compose::composer_draft(&unmarked));
            assert!(compose::composer_draft(&draft));
            compose::start_draft(&draft).0
        };
        let c = Composer::new("Draft", "", &opening);
        assert!(c.format_editor().is_some(), "saved origin enables the rich surface");
        let sent = compose::outgoing(&c.form());
        let wire = crate::jmap::build_email_object(&sent, &ident, "sent", false, "self@example.test").unwrap();
        assert_eq!(wire["bodyValues"]["t"]["value"], "Report");
        assert_eq!(wire["bodyValues"]["h"]["value"].as_str(), out.html.as_deref());
        assert!(wire.get(format!("header:{}:asText", crate::jmap::RICH_DRAFT_HEADER)).is_none());
        compose::reset();
    }

    #[test]
    fn saved_html_forward_retains_the_explicit_file_after_its_quote_is_deleted() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
        use serde_json::json;
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let ident = json!({"email":"self@example.test"});
        let (saved, mut draft) = {
            let _rich = compose::RichEditorScope::enabled();
            let source = json!({
                "id":"original", "subject":"Chart", "from":[{"email":"sender@example.test"}],
                "htmlBody":[{"partId":"h","type":"text/html"}],
                "bodyValues":{"h":{"value":r#"<p>Original chart</p><img src="cid:chart">"#}},
                "attachments":[{"cid":"chart","blobId":"chart-blob","type":"image/png","name":"Chart.png","disposition":"attachment","size":19}]
            });
            let opening = compose::start(compose::ComposeKind::Forward, Some(&source), "self@example.test", &[]);
            let mut c = Composer::new("Forward", "", &opening);
            assert!(c.replace_body_range(0..0, "Here is the chart."));
            c.sync_body();
            let form = c.saved_form();
            let key = compose::content_key(&form);
            compose::rename_attachment(0, "Renamed.png");
            assert_ne!(compose::content_key(&form), key, "renaming an inline attachment triggers autosave");
            let saved = compose::outgoing(&form);
            assert_eq!(saved.forward_cid_attachments, ["chart"]);
            assert!(saved.attachments.is_empty());
            let draft = crate::jmap::build_email_object(&saved, &ident, "drafts", true, "self@example.test").unwrap();
            (saved, draft)
        };
        let part = &draft["bodyStructure"]["subParts"][1]["subParts"][1];
        assert_eq!(part["name"], "Renamed.png");
        assert_eq!(part["blobId"], "chart-blob");
        let mut part = part.clone();
        part["size"] = json!(19);
        draft["attachments"] = json!([part]);
        draft["id"] = json!("saved-forward");
        draft["htmlBody"] = json!([{"partId":"h","type":"text/html"}]);
        draft["textBody"] = json!([{"partId":"t","type":"text/plain"}]);
        draft["keywords"]["$draft"] = json!(true);
        let header = crate::jmap::RICH_DRAFT_HEADER;
        let value = draft.as_object_mut().unwrap().remove(&format!("header:{header}:asText")).unwrap();
        draft["headers"] = json!([{"name":header, "value":value}]);

        let opening = {
            let _flag_off = compose::RichEditorScope::for_mode(false);
            assert!(compose::composer_draft(&draft), "reopen saved origin with the flag off: {draft}");
            compose::start_draft(&draft).0
        };
        assert!(compose::rich_editor_enabled());
        assert_eq!(compose::attachment_name(0).as_deref(), Some("Renamed.png"));
        let mut c = Composer::new("Draft", "", &opening);
        let body = c.body.text();
        let quote = body.find("Original chart").unwrap();
        assert!(c.replace_body_range(quote..body.len(), ""));
        c.sync_body();
        let sent = compose::outgoing(&c.form());
        let wire = crate::jmap::build_email_object(&sent, &ident, "sent", false, "self@example.test").unwrap();
        assert!(wire.get(format!("header:{header}:asText")).is_none());
        assert!(wire["bodyValues"]["t"]["value"].as_str().unwrap().starts_with("Here is the chart."));
        assert!(!wire["bodyValues"]["h"]["value"].as_str().unwrap().contains("cid:chart"));
        let parts = wire["bodyStructure"]["subParts"].as_array().unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[1]["disposition"], "attachment");
        assert_eq!(parts[1]["name"], "Renamed.png");
        assert_eq!(parts[1]["blobId"], "chart-blob");

        let recovered = crate::recovery::Entry::from_outgoing("forward", "login", "Forward", "", 0, &saved).to_outgoing();
        assert_eq!(recovered.forward_cid_attachments, ["chart"]);
        let recovery_wire = crate::jmap::build_email_object(&recovered, &ident, "drafts", true, "self@example.test").unwrap();
        assert_eq!(crate::jmap::rich_draft_attachments(&recovery_wire).unwrap(), ["chart"]);
        compose::reset();
    }

    #[test]
    fn last_empty_quote_line_matches_preview_and_sent_plain_text() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
        use crate::rte::{self, model::{Block, Doc, Kind}};
        use serde_json::json;
        let _feature = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        compose::reset();
        rte::set_doc(Doc { blocks: vec![Block::para("Reply"), Block::para("On Tuesday, Ada wrote:"), Block::new(Kind::Quoted {
            html: "<p>First</p><p>Last</p>".into(), text: "First\nLast".into(), open: true, cite: true,
        })] });
        let mut c = Composer::new("Reply", "", &compose::Opening::default());
        let at = c.body.text().find("> Last").unwrap();
        assert!(c.replace_body_range(at..at + "> Last".len(), ">"));
        c.sync_body();
        assert!(c.body.text().ends_with("> First\n>"));
        for folded in [false, true] {
            if folded {
                c.toggle_quote();
                c.sync_body();
            }
            let saved = compose::outgoing(&c.saved_form());
            let ident = json!({"email":"self@example.test"});
            let saved_wire = crate::jmap::build_email_object(&saved, &ident, "drafts", true, "self@example.test").unwrap();
            let draft = json!({
                "id":"saved-reply", "htmlBody":[{"partId":"h","type":"text/html"}], "textBody":[{"partId":"t","type":"text/plain"}],
                "bodyValues":saved_wire["bodyValues"], "attachments":[]
            });
            drop(c);
            compose::reset();
            assert!(compose::composer_draft_with_editor(&draft, true));
            let (opening, _) = compose::start_draft(&draft);
            c = Composer::new("Reopened reply", "", &opening);
            assert_eq!(c.quote.as_ref().unwrap().open, !folded);
            if !folded { assert!(c.body.text().ends_with("> First\n>")); }
            assert_eq!(c.quote.as_ref().unwrap().origin.text, "First\n");
            let sent = compose::outgoing(&c.form());
            let wire = crate::jmap::build_email_object(&sent, &ident, "sent", false, "self@example.test").unwrap();
            assert!(wire["bodyValues"]["t"]["value"].as_str().unwrap().ends_with("> First\n>"), "{}", sent.text);
            let markup = sent.html.as_deref().unwrap();
            assert!(markup.contains("<blockquote") && markup.contains("<div>First</div><div><br></div>"), "{markup}");
        }
    }

    #[test]
    fn consecutive_undos_flush_deferred_text_before_reopening_the_quote() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
        use crate::rte::{self, model::{Block, Doc, Kind}};
        use mdshared_ui::textarea::MenuAction;
        let _feature = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        compose::reset();
        let quote = "One original ".repeat(32_000);
        let mut signature = crate::rte::html::import("<p><strong>Robin</strong></p>").remove(0);
        signature.signature = true;
        rte::set_doc(Doc { blocks: vec![Block::para("Reply"), Block::new(Kind::Quoted {
            html: format!("<p>{quote}</p>"), text: quote, open: true, cite: true,
        }), signature] });
        let mut c = Composer::new("Reply", "", &compose::Opening::default());
        attach_test_pdf();
        c.toggle_quote();
        assert!(!c.quote.as_ref().unwrap().open);
        assert!(c.replace_body_range(0..0, "Typed "));
        c.sync_formatted_body();
        assert!(c.body_dirty, "typing should wait for autosave");
        c.sync_body();
        assert!(compose::outgoing(&c.form()).text.starts_with("Typed Reply"));
        assert!(c.body_menu_action(MenuAction::Undo));
        c.body_dirty = true;
        c.track_quote();
        c.sync_formatted_body();
        assert!(c.body_dirty, "the first Undo stayed deferred");
        assert!(c.body_menu_action(MenuAction::Undo));
        c.body_dirty = true;
        c.track_quote();
        c.sync_formatted_body();
        assert!(c.quote.as_ref().unwrap().open);
        let sent = compose::outgoing(&c.form());
        let html = sent.html.as_deref().unwrap();
        assert!(html.contains("<strong>Robin</strong>") && html.matches("<blockquote").count() == 1);
        assert!(sent.text.starts_with("Reply\n> One original") && sent.text.ends_with("Robin"));
        assert_test_pdf(&sent);
    }

    #[test]
    fn native_fold_undo_and_redo_work_when_full_snapshots_do_not_fit() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
        use crate::rte::{self, model::{Block, Doc, Kind}};
        use mdshared_ui::textarea::{MenuAction, MAX_UNDO_BYTES};
        let _feature = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        compose::reset();
        rte::set_doc(Doc { blocks: vec![Block::para("Reply"), Block::new(Kind::Quoted {
            html: "<p><b>One original</b></p>".into(), text: "One original".into(), open: true, cite: true,
        })] });
        let mut c = Composer::new("Reply", "", &compose::Opening::default());
        attach_test_pdf();
        c.writing_edits.push((None, Doc::default(), None, 2 * MAX_UNDO_BYTES));
        c.toggle_quote(); // fold
        c.toggle_quote(); // unfold
        for (action, open) in [(MenuAction::Undo, false), (MenuAction::Undo, true), (MenuAction::Redo, false), (MenuAction::Redo, true)] {
            assert!(c.body_menu_action(action));
            c.body_dirty = true;
            c.track_quote();
            c.sync_body();
            assert_eq!(c.quote.as_ref().unwrap().open, open);
            assert_eq!(c.writing_edits.len(), 1);
            let out = compose::outgoing(&c.form());
            let html = out.html.as_deref().unwrap();
            assert!(html.contains("<b>One original</b>"));
            assert_eq!(html.matches("One original").count(), 1);
            assert_eq!(out.text.matches("One original").count(), 1);
            assert_test_pdf(&out);
        }
    }

    #[test]
    fn plain_text_only_forwards_original_inline_parts_as_files() {
        use serde_json::json;
        let _feature = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(true));
        let original = json!({
            "id":"original", "subject":"Original", "from":[{"email":"sender@example.test"}],
            "htmlBody":[{"partId":"h","type":"text/html"}], "bodyValues":{"h":{"value":"<p>Original <img src=\"cid:photo\"></p>"}},
            "attachments":[
                {"cid":"photo","blobId":"photo-blob","type":"image/png","name":"Photo.png"},
                {"blobId":"extra-pdf","type":"application/pdf","name":"Extra.pdf"}
            ]
        });
        for kind in [compose::ComposeKind::Reply, compose::ComposeKind::Forward] {
            let opening = compose::start(kind, Some(&original), "self@example.test", &[]);
            let mut c = Composer::new("Compose", "", &opening);
            assert!(c.replace_body_range(0..0, "My text"));
            c.sync_body();
            let out = compose::outgoing(&c.form());
            assert!(out.html.is_none() && out.inline.is_empty());
            assert!(out.text.contains("My text") && out.text.contains("Original"));
            assert_eq!(out.attachments.len(), if kind == compose::ComposeKind::Forward { 2 } else { 1 });
        }
    }

    #[test]
    fn open_quote_keeps_unspaced_and_empty_quote_lines_after_rebuild() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
        use crate::rte::{self, model::{Block, Doc, Kind}};
        let _feature = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        for (typed, fragment, text) in [(">x", "<div>x</div>", "> x\n> Second"), ("> ", "<div><br></div>", ">\n> Second")] {
            compose::reset();
            rte::set_doc(Doc { blocks: vec![Block::para("Reply"), Block::new(Kind::Quoted {
                html: "<p>Original</p><p>Second</p>".into(), text: "Original\nSecond".into(), open: true, cite: true,
            })] });
            let mut c = Composer::new("Reply", "", &compose::Opening::default());
            attach_test_pdf();
            let at = c.body.text().find("> Original").unwrap();
            assert!(c.replace_body_range(at..at + "> Original".len(), typed));
            c.sync_body();
            assert!(c.quote.as_ref().unwrap().open);
            assert!(c.note.contains("rebuilt"), "{}", c.note);
            let sent = compose::outgoing(&c.form());
            let html = sent.html.as_deref().unwrap();
            assert!(html.contains("<blockquote") && html.contains(fragment), "{html}");
            assert!(sent.text.contains(text), "{}", sent.text);
            assert_test_pdf(&sent);
        }
    }

    #[test]
    fn explicit_attachment_removal_outlives_every_body_history_order() {
        use crate::rte::{html, model::Doc};
        use mdshared_ui::textarea::MenuAction;
        use serde_json::json;

        #[derive(Clone, Copy, Debug)]
        enum Action { DeleteLink, Undo, Redo, RemoveRow, Readd }
        use Action::*;

        let _feature = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let source = html::export(&Doc { blocks: html::import(
            r#"<h2>Title</h2><p><a href="cid:plan">Plan</a></p><table><tr><td>Keep</td></tr></table><hr>"#) });
        let draft = json!({
            "id":"saved", "htmlBody":[{"partId":"h","type":"text/html"}], "bodyValues":{"h":{"value":source}},
            "attachments":[{"cid":"plan","blobId":"plan-blob","name":"Plan.pdf","type":"application/pdf","size":5}]
        });
        let part = crate::jmap::Attachment { blob_id: "plan-blob".into(), name: "Plan.pdf".into(),
            mime: "application/pdf".into(), size: 5 };
        let mut sequences = vec![
            vec![DeleteLink, RemoveRow, Undo, Redo, RemoveRow, Undo, Redo],
            vec![DeleteLink, RemoveRow, Undo, Readd, RemoveRow, Redo],
            vec![DeleteLink, RemoveRow, Undo, Redo, Readd, Undo],
        ];
        let choices = [DeleteLink, Undo, Redo, RemoveRow, Readd];
        let mut seed = 937_213u64;
        for _ in 0..40 {
            sequences.push((0..80).map(|_| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                choices[((seed >> 32) % choices.len() as u64) as usize]
            }).collect());
        }
        let ident = json!({"email":"self@example.test"});
        for (case, sequence) in sequences.into_iter().enumerate() {
            let (opening, _) = compose::start_draft(&draft);
            let mut c = Composer::new("Draft", "", &opening);
            assert!(!c.rich_body_active());
            let mut removed = false;
            for (step, action) in sequence.into_iter().enumerate() {
                match action {
                    DeleteLink => {
                        let linked = "Plan <cid:plan>";
                        if let Some(at) = c.body.text().find(linked) {
                            assert!(c.replace_body_range(at..at + linked.len(), ""));
                        }
                    }
                    Undo | Redo => {
                        let menu = if matches!(action, Undo) { MenuAction::Undo } else { MenuAction::Redo };
                        if c.body_menu_action(menu) { c.body_dirty = true; c.track_quote(); }
                    }
                    RemoveRow if !compose::attachment_rows().is_empty() => {
                        compose::remove_attachment(0);
                        removed = true;
                    }
                    Readd if removed => {
                        compose::add_attachments(vec![part.clone()]);
                        removed = false;
                    }
                    _ => {}
                }
                c.sync_body();
                let out = compose::outgoing(&c.form());
                let wire = crate::jmap::build_email_object(&out, &ident, "sent", false, "self@example.test").unwrap();
                if removed {
                    assert!(out.inline.is_empty() && out.attachments.is_empty(), "case {case}, step {step}, {action:?}");
                    assert!(!wire.to_string().contains("plan-blob"), "case {case}, step {step}, {action:?}");
                    assert!(!out.text.contains("cid:plan") && out.html.as_deref().is_none_or(|h| !h.contains("cid:plan")));
                } else {
                    assert_eq!(out.inline.len() + out.attachments.len(), 1, "case {case}, step {step}, {action:?}");
                    assert!(wire.to_string().contains("plan-blob"));
                }
            }
        }
    }

    #[test]
    fn attachment_history_keeps_named_parts_separate_when_their_blob_is_identical() {
        use mdshared_ui::textarea::MenuAction;
        use serde_json::json;
        let _rich = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let ids = ["a", "b"];
        let names = ["A.pdf", "B.pdf"];
        let parts: Vec<_> = ids.into_iter().zip(names).map(|(cid, name)| json!({
            "cid":cid,"name":name,"blobId":"shared-blob","type":"application/pdf","size":5
        })).collect();
        let draft = json!({"htmlBody":[{"partId":"h","type":"text/html"}], "attachments":parts,
            "bodyValues":{"h":{"value":r#"<p><a href="cid:a">Alpha</a></p><p><a href="cid:b">Beta</a></p><table><tr><td>Text</td></tr></table>"#}}});
        let mut seed = 842_130u64;
        for trial in 0..32 {
            let (opening, _) = compose::start_draft(&draft);
            let mut c = Composer::new("Draft", "", &opening);
            let mut removed = [false; 2];
            for step in 0..100 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let (kind, i) = if trial == 0 && step < 6 {
                    [(0,0), (1,0), (0,1), (1,1), (2,0), (4,1)][step]
                } else { (((seed >> 32) % 5) as usize, ((seed >> 35) % 2) as usize) };
                match kind {
                    0 => {
                        let label = ["Alpha <cid:a>", "Beta <cid:b>"][i];
                        if let Some(at) = c.body.text().find(label) {
                            assert!(c.replace_body_range(at..at + label.len(), ""));
                        }
                    }
                    1 => if let Some(row) = compose::attachment_rows().iter().position(|row| row.0 == names[i]) {
                        compose::remove_attachment(row);
                        removed[i] = true;
                    },
                    2 | 3 => {
                        let action = if kind == 2 { MenuAction::Undo } else { MenuAction::Redo };
                        if c.body_menu_action(action) { c.body_dirty = true; }
                    }
                    4 if removed[i] => {
                        compose::add_attachments(vec![crate::jmap::Attachment { blob_id:"shared-blob".into(),
                            name:names[i].into(), mime:"application/octet-stream".into(), size:5 }]);
                        removed[i] = false;
                    }
                    _ => {}
                }
                c.sync_body();
                let sent = compose::outgoing(&c.form());
                if trial == 0 && step == 5 {
                    assert!(sent.inline.iter().any(|(cid, part)| cid == "b" && part.name == "B.pdf"));
                }
                let wire = crate::jmap::build_email_object(&sent, &json!({"email":"sender@example.test"}), "sent", false, "sender@example.test").unwrap();
                let mime = wire["bodyStructure"].to_string();
                for part in 0..2 {
                    assert_eq!(mime.contains(names[part]), !removed[part], "trial {trial}, step {step}, action {kind}, part {part}: {mime}");
                    if let Some((cid, value)) = sent.inline.iter().find(|(_, a)| a.name == names[part]) {
                        assert_eq!(cid, ids[part]);
                        assert_eq!(value.blob_id, "shared-blob");
                    }
                }
            }
        }
    }

    #[test]
    fn flattening_a_cell_promotes_its_cid_file_without_losing_other_links() {
        use crate::rte::{html, model::Doc};
        use serde_json::json;
        let _feature = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let source = html::export(&Doc { blocks: html::import(r#"<p><a href="cid:outside">Outside</a></p><table><tr><td>Cell <a href="cid:inside">Inside</a></td><td>Other</td></tr></table><hr>"#) });
        let draft = json!({"id":"saved","htmlBody":[{"partId":"h","type":"text/html"}],"bodyValues":{"h":{"value":source}},
            "attachments":[
                {"cid":"outside","blobId":"outer-blob","name":"Outside.pdf","type":"application/pdf"},
                {"cid":"inside","blobId":"inner-blob","name":"Inside.pdf","type":"application/pdf"}
            ]});
        let (opening, _) = compose::start_draft(&draft);
        let mut c = Composer::new("Draft", "", &opening);
        let at = c.body.text().find("Cell").unwrap();
        assert!(c.replace_body_range(at..at + 4, "Changed"));
        c.sync_body();
        let out = compose::outgoing(&c.form());
        let html = out.html.as_deref().unwrap();
        assert!(html.contains("href=\"cid:outside\"") && !html.contains("href=\"cid:inside\""));
        assert!(out.text.contains("Changed Inside") && out.text.contains("Other"));
        assert_eq!(out.inline.len(), 1);
        assert_eq!(out.inline[0].1.blob_id, "outer-blob");
        assert_eq!(out.attachments.len(), 1);
        assert_eq!(out.attachments[0].blob_id, "inner-blob");
    }

    #[test]
    fn rich_reopen_checks_cid_background_in_retained_quote() {
        use crate::rte::{html, model::{Block, Doc, Kind}};
        use serde_json::json;
        let _feature = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(true));
        let source = html::export(&Doc { blocks: vec![Block::para("Reply"), Block::new(Kind::Quoted {
            html: r#"<table background="cid:bg"><tr><td style="background-image:url(cid:css)">Original says cid:example</td></tr></table>"#.into(),
            text: "Original says cid:example".into(), open: false, cite: true,
        })] });
        let mut draft = json!({"id":"draft", "htmlBody":[{"partId":"h","type":"text/html"}], "bodyValues":{"h":{"value":source}}});
        assert!(!compose::composer_draft(&draft));
        draft["attachments"] = json!([{"cid":"bg","blobId":"background-blob","type":"image/png","name":"Background.png"}]);
        assert!(!compose::composer_draft(&draft));
        draft["attachments"].as_array_mut().unwrap().push(json!({"cid":"css","blobId":"css-blob","type":"image/png","name":"Css.png"}));
        assert!(compose::composer_draft(&draft));
        for plain in [true, false] {
            crate::settings::set_pref("plainTextMode", json!(plain));
            let (opening, _) = compose::start_draft(&draft);
            let c = Composer::new("Reply", "", &opening);
            let out = compose::outgoing(&c.form());
            assert!(out.text.contains("Original says cid:example"));
            if plain {
                assert!(out.html.is_none() && out.inline.is_empty());
                assert_eq!(out.attachments.iter().map(|part| part.blob_id.as_str()).collect::<Vec<_>>(), ["background-blob", "css-blob"]);
            } else {
                assert!(out.html.unwrap().contains("background=\"cid:bg\""));
                assert_eq!(out.inline[0].1.blob_id, "background-blob");
                assert_eq!(out.inline[1].1.blob_id, "css-blob");
                assert!(out.attachments.is_empty());
            }
        }
    }

    #[test]
    fn rich_opt_in_sync_cost_for_large_folded_reply() {
        use crate::rte::{self, model::{Block, Doc, Kind}};
        let _feature = compose::RichEditorScope::enabled();
        compose::reset();
        let message = "A sample line in the quoted original.\n".repeat(67_000);
        let bytes = message.len();
        let mut signature = crate::rte::html::import("<p><b>Robin</b></p>").remove(0);
        signature.signature = true;
        rte::set_doc(Doc { blocks: vec![Block::para("Body"), Block::new(Kind::Quoted {
            html: format!("<pre>{message}</pre>"), text: message, open: false, cite: true,
        }), signature] });
        let mut c = Composer::new("Reply", "", &compose::Opening::default());
        let mut samples = Vec::new();
        for _ in 0..6 {
            let start = std::time::Instant::now();
            assert!(c.replace_body_range(0..0, "x"));
            c.sync_formatted_body();
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        assert!(c.body_dirty, "typing above the folded quote waits for autosave");
        let start = std::time::Instant::now();
        c.sync_body();
        eprintln!("folded quote {bytes} text bytes + HTML, milliseconds per key {samples:?}, autosave sync {:.2} ms",
            start.elapsed().as_secs_f64() * 1000.0);
        let out = compose::outgoing(&c.saved_form());
        assert!(out.text.starts_with("xxxxxxBody") && out.text.ends_with("Robin"));
    }

    #[test]
    fn large_open_quote_defers_safe_typing_above_the_original() {
        use crate::rte::{self, model::{Block, Doc, Kind, Marks}};
        let _rich = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        for formatted in [false, true] {
            compose::reset();
            let message = "A line from the original.\n".repeat(20_000);
            let bytes = message.len();
            assert!(bytes >= 500_000);
            let mut reply = Block::para("");
            reply.insert(0, "Reply", &Marks { bold: formatted, ..Default::default() });
            let mut signature = crate::rte::html::import("<p><strong>Robin</strong></p>").remove(0);
            signature.signature = true;
            rte::set_doc(Doc { blocks: vec![reply, Block::new(Kind::Quoted {
                html: format!("<pre>{message}</pre>"), text: message, open: true, cite: true,
            }), signature] });
            let mut c = Composer::new("Reply", "", &compose::Opening::default());
            assert!(c.quote.as_ref().unwrap().open);
            let mut sync_times = Vec::new();
            for _ in 0..32 {
                assert!(c.replace_body_range(1..1, "x"));
                let before = std::time::Instant::now();
                c.sync_formatted_body();
                sync_times.push(before.elapsed().as_secs_f64() * 1000.0);
                assert!(c.body_dirty, "safe typing should defer model sync until autosave");
            }
            sync_times.sort_by(f64::total_cmp);
            eprintln!("open quote {bytes} bytes, formatted reply {formatted}, per-key sync median {:.3} ms, max {:.3} ms",
                sync_times[sync_times.len() / 2], sync_times.last().unwrap());
            c.sync_body();
            let sent = compose::outgoing(&c.form());
            assert!(sent.text.starts_with(&format!("R{}eply\n> A line", "x".repeat(32))));
            let html = sent.html.as_deref().unwrap();
            assert!(html.contains("<strong>Robin</strong>") && html.matches("<blockquote").count() == 1);
            assert_eq!(html.contains(&format!("<strong>R{}eply", "x".repeat(32))), formatted);
        }
    }

    #[test]
    fn quote_prefix_spacing_alone_reports_normalization_on_send() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
        use crate::rte::{self, model::{Block, Doc, Kind}};
        let _rich = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        compose::reset();
        rte::set_doc(Doc { blocks: vec![Block::para("Reply"), Block::new(Kind::Quoted {
            html: "<p><strong>Original</strong></p>".into(), text: "Original".into(), open: true, cite: true,
        })] });
        let mut c = Composer::new("Reply", "", &compose::Opening::default());
        let at = c.body.text().find("> Original").unwrap();
        assert!(c.replace_body_range(at + 1..at + 2, ""));
        c.sync_body();
        assert_eq!(c.note, "The quote prefix edit was not applied.");
        let out = compose::outgoing(&c.form());
        assert!(out.text.ends_with("> Original"));
        assert!(out.html.unwrap().contains("<strong>Original</strong>"));
    }

    #[test]
    fn a_partial_delete_in_a_projected_address_keeps_the_complete_outgoing_link() {
        use crate::rte::{self, html, model::Doc};
        let _rich = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        compose::reset();
        rte::set_doc(Doc { blocks: html::import(r#"<p>Read <a href="https://example.test/report">the report</a></p><table><tr><td>Keep</td></tr></table><hr>"#) });
        let mut c = Composer::new("Draft", "", &compose::Opening::default());
        let before = compose::outgoing(&c.form());
        let at = c.body.text().find("/report>").unwrap();
        // Exercise the native textarea mutation before it is synced to the model.
        assert!(c.body.replace_range(at..at + 3, ""));
        c.body_dirty = true;
        c.track_quote();
        c.sync_body();
        assert!(c.note.contains("displayed address"));
        let sent = compose::outgoing(&c.form());
        assert_eq!(sent.text, before.text);
        assert_eq!(sent.html, before.html);
        assert!(c.body.text().contains("<https://example.test/report>"));
    }

    #[test]
    fn replacing_the_displayed_address_and_word_deleting_it_leave_undo_available() {
        use crate::rte::{self, html, model::Doc};
        use mdshared_ui::{gfx::Gfx, keys::{KeyName, Mods}, textarea::{MenuAction, Outcome}};
        let _rich = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        compose::reset();
        rte::set_doc(Doc { blocks: html::import(r#"<p>Read <a href="https://example.test/report">the report</a></p><table><tr><td>Keep</td></tr></table><hr>"#) });
        let mut c = Composer::new("Draft", "", &compose::Opening::default());
        let before = compose::outgoing(&c.form());
        assert!(c.replace_body_range(0..0, "Now "));
        c.sync_body();
        let at = c.body.text().find("/report>").unwrap();
        assert!(!c.replace_body_range(at + 1..at + 4, "wrong"));
        assert!(c.note.contains("displayed address"));
        let mut gfx = Gfx::new();
        let area = Area::new(Rect::new(0.0, 0.0, 360.0, 160.0), Face::Ui, 14.0, 1.0);
        c.body.set_caret(at + "/report".len());
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        // Exercise the underlying editor's grouped word erase, bypassing the
        // composer guard to cover recovery from an already-applied edit.
        for _ in 0..2 {
            assert_eq!(c.body.key_with_repeat(&mut gfx, area, &KeyName::Backspace, ctrl, None, false), Outcome::Edited);
        }
        c.body_dirty = true;
        c.track_quote();
        c.sync_body();
        assert!(c.body.text().contains("<https://example.test/report>"));
        assert!(c.body_menu_action(MenuAction::Undo));
        c.body_dirty = true;
        c.sync_body();
        let sent = compose::outgoing(&c.form());
        assert_eq!(sent.html, before.html);
        assert_eq!(sent.text, before.text);
    }

    #[test]
    fn derived_address_guard_is_local_to_its_line_with_a_large_open_quote() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
        use crate::rte::{self, html, model::{Doc, Block, Kind}};
        let _rich = compose::RichEditorScope::enabled();
        compose::reset();
        let mut blocks = html::import(r#"<p>Literal &lt;angle&gt; and <a href="https://example.test/head">Head link</a></p>"#);
        let text = "A line from the original.\n".repeat(20_000);
        let bytes = text.len();
        blocks.push(Block::new(Kind::Quoted { html: format!("<pre>{text}</pre>"), text, open:true, cite:true }));
        blocks.extend(html::import(r#"<p><a href="https://example.test/tail">Tail link</a></p>"#));
        rte::set_doc(Doc { blocks });
        let mut c = Composer::new("Draft", "", &compose::Opening::default());
        for (token, guarded) in [("<angle>", false), ("/head>", true), ("/tail>", true)] {
            let at = c.body.text().find(token).unwrap() + 2;
            let mut micros = Vec::new();
            for _ in 0..64 {
                let start = std::time::Instant::now();
                assert_eq!(c.reject_partial_link_edit(at..at + 1), guarded);
                micros.push(start.elapsed().as_secs_f64() * 1_000.0);
            }
            micros.sort_by(f64::total_cmp);
            eprintln!("open quote {bytes} bytes, address check {token}: median {:.3} ms, max {:.3} ms",
                micros[micros.len()/2], micros.last().unwrap());
        }
    }

    #[test]
    fn suffix_guard_protects_its_leading_separator_and_cross_paragraph_selections() {
        use crate::rte::{self, html, model::Doc};
        let _rich = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        compose::reset();
        rte::set_doc(Doc { blocks: html::import(r#"<p>Before</p><p><a href="https://example.test/report">Report</a></p><p>After</p><table><tr><td>Keep</td><td><a href="https://example.test/cell">Cell</a></td></tr></table><hr>"#) });
        let mut c = Composer::new("Draft", "", &compose::Opening::default());
        let before = compose::outgoing(&c.form());
        let start = c.body.text().find(" <https://").unwrap();
        assert!(!c.replace_body_range(start + 1..start + 1, "x"));
        let after = c.body.text().find("After").unwrap();
        assert!(!c.replace_body_range(start + 3..after + 2, ""));
        assert!(!c.replace_body_range(0..start + 4, "replacement"));
        let cell = c.body.text().find("/cell>").unwrap();
        assert!(!c.replace_body_range(after..cell + 2, "replacement"));
        assert!(c.note.contains("displayed address"));
        c.sync_body();
        let sent = compose::outgoing(&c.form());
        assert_eq!(sent.text, before.text);
        assert_eq!(sent.html, before.html);
        // A selection containing the visible label and all of its suffix can
        // remove the whole link as one edit.
        let link_start = c.body.text().find("Report <").unwrap();
        let link_end = c.body.text().find(">\nAfter").unwrap() + 1;
        assert!(c.replace_body_range(link_start..link_end, ""));
        c.sync_body();
        let sent = compose::outgoing(&c.form());
        let html = sent.html.unwrap();
        assert!(!html.contains("href=\"https://example.test/report\""));
        assert!(html.contains("href=\"https://example.test/cell\""));
    }

    #[test]
    fn typing_at_a_link_label_end_keeps_the_link_and_protects_the_address() {
        let _rich = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        compose::reset();
        crate::rte::set_doc(crate::rte::model::Doc { blocks: crate::rte::html::import(
            r#"<p><a href="https://example.test/report">Report</a></p><table><tr><td>Keep</td></tr></table><hr>"#) });
        let mut c = Composer::new("Draft", "", &compose::Opening::default());
        let at = c.body.text().find(" <https://").unwrap();
        assert!(!c.replace_body_range(at + 1..at + 1, "X"));
        assert!(c.replace_body_range(at..at, "s"));
        c.sync_body();
        let sent = compose::outgoing(&c.form());
        assert!(sent.text.starts_with("Reports <https://example.test/report>"), "{}", sent.text);
        let html = sent.html.unwrap();
        assert!(html.contains(r#"<a href="https://example.test/report""#) && html.contains(">Reports</a>"), "{html}");
        assert!(html.contains("<td ") && html.contains(">Keep</td>"), "{html}");
    }

    #[test]
    fn folded_reply_sends_edited_signature_after_autosaving_a_final_newline() {
        let _rich = crate::compose::RichEditorScope::enabled();
        use crate::rte::model::{Block, Doc, Kind};
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        compose::reset();
        let quote = Block::new(Kind::Quoted { html: "<p>Original reply</p>".into(), text: "Original reply".into(), cite: true, open: false });
        let mut signature = crate::rte::html::import("<p><strong>Robin</strong></p>").remove(0);
        signature.signature = true;
        crate::rte::set_doc(Doc { blocks: vec![Block::para("My reply"), quote, signature] });
        attach_test_pdf();
        let mut c = Composer::new_with_editor("Reply", "", &compose::Opening::default(), false);
        let end = c.body.text().len();
        assert!(c.replace_body_range(end..end, "\n"));
        c.sync_body();
        let saved = compose::outgoing(&c.saved_form());
        assert!(saved.html.as_deref().unwrap().contains("<strong>Robin</strong>"));
        assert!(saved.text.ends_with("Robin"));
        assert_test_pdf(&saved);
        let start = c.body.text().find("Robin").unwrap();
        assert!(c.replace_body_range(start..start + 1, "X"));
        c.sync_body();
        let sent = compose::outgoing(&c.form());
        let html = sent.html.as_deref().unwrap();
        assert!(html.contains("<p>Original reply</p>") && html.contains("<strong>Xobin</strong>"), "{html}");
        assert!(sent.text.contains("> Original reply") && sent.text.ends_with("Xobin"), "{}", sent.text);
        assert!(!html.contains("Robin") && !sent.text.contains("Robin"));
        assert_test_pdf(&sent);
    }

    #[test]
    fn fallback_undo_and_redo_restore_outgoing_html_text_and_attachments() {
        let _rich = crate::compose::RichEditorScope::enabled();
        use crate::rte::{html, model::Doc};
        use mdshared_ui::textarea::MenuAction;
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        for (markup, target, replacement) in [
            (r#"<p><a href="https://example.test/link">Label</a></p>"#, "Label <https://example.test/link>", "(changed)"),
            ("<table><tr><td>First</td><td>Second</td></tr></table>", "First", "Changed"),
        ] {
            compose::reset();
            let mut doc = Doc { blocks: html::import(&format!("<h2>Title</h2>{markup}")) };
            doc.fix();
            let original_html = html::export(&doc);
            let original_text = html::to_text(&doc);
            crate::rte::set_doc(doc);
            attach_test_pdf();
            let mut c = Composer::new_with_editor("Draft", "", &compose::Opening::default(), false);
            let start = c.body.text().find(target).unwrap();
            assert!(c.replace_body_range(start..start + target.len(), replacement));
            c.sync_body();
            assert!(c.note.contains("Formatting was removed"));
            let edited = compose::outgoing(&c.saved_form());
            assert_ne!(edited.html.as_deref(), Some(original_html.as_str()));
            assert_eq!(edited.text, original_text.replace(target, replacement));
            assert_test_pdf(&edited);
            assert!(c.body_menu_action(MenuAction::Undo));
            c.body_dirty = true;
            c.sync_body();
            let undone = compose::outgoing(&c.saved_form());
            assert_eq!(undone.html.as_deref(), Some(original_html.as_str()));
            assert_eq!(undone.text, original_text);
            assert_test_pdf(&undone);
            assert!(c.body_menu_action(MenuAction::Redo));
            c.body_dirty = true;
            c.sync_body();
            let redone = compose::outgoing(&c.saved_form());
            assert_eq!(redone.html, edited.html);
            assert_eq!(redone.text, edited.text);
            assert_test_pdf(&redone);
        }
    }

    #[test]
    fn grouped_delete_undo_recovers_formatting_from_before_the_first_key() {
        let _rich = crate::compose::RichEditorScope::enabled();
        use crate::rte::{html, model::Doc};
        use mdshared_ui::{gfx::Gfx, keys::{KeyName, Mods}, textarea::{MenuAction, Outcome}};
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        compose::reset();
        let doc = Doc { blocks: html::import("<h2>XY</h2><p>Next</p>") };
        let original_html = html::export(&doc);
        crate::rte::set_doc(doc);
        attach_test_pdf();
        let mut c = Composer::new_with_editor("Draft", "", &compose::Opening::default(), false);
        c.body.set_caret(1);
        let mut gfx = Gfx::new();
        let area = Area::new(Rect::new(0.0, 0.0, 300.0, 100.0), Face::Ui, 14.0, 1.0);
        let key = KeyName::Delete;
        for expected in ["X\nNext", "XNext"] {
            assert_eq!(c.body.key_with_repeat(&mut gfx, area, &key, Mods::default(), None, false), Outcome::Edited);
            c.body_dirty = true;
            c.sync_body();
            assert_eq!(compose::outgoing(&c.saved_form()).text, expected);
        }
        assert!(c.body_menu_action(MenuAction::Undo));
        c.body_dirty = true;
        c.sync_body();
        let undone = compose::outgoing(&c.saved_form());
        assert_eq!(undone.html.as_deref(), Some(original_html.as_str()));
        assert_eq!(undone.text, "XY\nNext");
        assert_test_pdf(&undone);
        assert!(c.body_menu_action(MenuAction::Redo));
        c.body_dirty = true;
        c.sync_body();
        let redone = compose::outgoing(&c.saved_form());
        assert!(redone.html.is_none());
        assert_eq!(redone.text, "XNext");
        assert_test_pdf(&redone);
    }

    #[test]
    fn stale_restore_candidate_cannot_replace_outgoing_user_text() {
        let _rich = crate::compose::RichEditorScope::enabled();
        use crate::rte::{html, model::Doc};
        compose::reset();
        let original = Doc { blocks: html::import("<h2>Heading</h2><p>Before</p>") };
        crate::rte::set_doc(original);
        attach_test_pdf();
        let mut c = Composer::new_with_editor("Draft", "", &compose::Opening::default(), false);
        let start = c.body.text().find("Before").unwrap();
        assert!(c.replace_body_range(start..start + "Before".len(), "Typed"));
        let stale = Doc { blocks: html::import("<h2>Heading</h2><p>Stale</p>") };
        c.keep_body_snapshot(c.writing_state(), &stale, None);
        c.sync_body();
        let out = compose::outgoing(&c.saved_form());
        assert_eq!(out.text, "Heading\nTyped");
        assert!(out.html.as_deref().unwrap().contains(">Typed</p>"));
        assert!(c.note.contains("Your text was kept"));
        assert_test_pdf(&out);
    }

    #[test]
    fn recovered_html_respects_plain_send_unless_an_inline_part_is_required() {
        let _rich = crate::compose::RichEditorScope::enabled();
        use crate::rte::html;
        use serde_json::json;
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(true));
        for has_cid in [false, true] {
            let expected_text = if has_cid { "Plan\nRead <cid:plan>" } else { "Plan" };
            let doc = crate::rte::model::Doc { blocks: html::import(if has_cid {
                r#"<h2>Plan</h2><p><a href="cid:plan">Read</a></p>"#
            } else { "<h2>Plan</h2>" }) };
            let original_html = html::export(&doc);
            let attachments = vec![crate::jmap::Attachment {
                blob_id: "regular-pdf".into(), name: "Agenda.pdf".into(), mime: "application/pdf".into(), size: 12,
            }];
            let inline = has_cid.then(|| ("plan".into(), crate::jmap::Attachment {
                blob_id: "linked-pdf".into(), name: "Plan.pdf".into(), mime: "application/pdf".into(), size: 34,
            })).into_iter().collect();
            let entry = crate::recovery::Entry::from_outgoing("recovered", "local", "Draft", "", 0, &crate::jmap::Outgoing {
                html: Some(original_html.clone()), text: expected_text.into(), attachments, inline, ..Default::default()
            });
            let (doc, quoted_inline, complete) = entry.document();
            assert!(complete);
            compose::set_recovered(compose::Recovered {
                in_reply_to: vec![], references: vec![], answering: None, forwarding: false, attachments: entry.attachments(),
                draft_id: None, draft_account: None, quoted_inline,
            });
            crate::rte::set_doc(doc);
            let mut c = Composer::new_with_editor("Recovered", "", &compose::Opening::default(), false);
            c.recovered_html = true;
            let sent = compose::outgoing(&c.form());
            assert_eq!(sent.text, expected_text);
            assert_eq!(sent.html.as_deref(), has_cid.then_some(original_html.as_str()));
            assert_eq!(sent.inline.len(), usize::from(has_cid));
            assert_test_pdf(&sent);
            let draft = compose::outgoing(&c.saved_form());
            assert_eq!(draft.html.as_deref(), Some(original_html.as_str()));
            assert_eq!(draft.text, expected_text);
            assert_eq!(draft.inline.len(), usize::from(has_cid));
            assert_test_pdf(&draft);
        }
    }

    #[test]
    fn reopened_rich_draft_keeps_linked_mime_parts_in_save_send_and_recovery() {
        let _rich = crate::compose::RichEditorScope::enabled();
        use crate::rte::{html, model::Doc};
        use serde_json::json;
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let source = html::export(&Doc { blocks: html::import(r#"<h2>Plan</h2><p><a href="cid:card">Contact</a> <a href="cid:plan">Read</a></p>"#) });
        let mut draft = json!({
            "id": "draft-id", "htmlBody": [{"partId": "h", "type": "text/html"}], "bodyValues": {"h": {"value": source}},
            "attachments": [
                {"cid":"<card>", "blobId":"linked-card", "name":"Contact.vcf", "type":"text/vcard", "size":21},
                {"cid":"<plan>", "blobId":"linked-pdf", "name":"Plan.pdf", "type":"application/pdf", "size":34},
                {"blobId":"regular-pdf", "name":"Agenda.pdf", "type":"application/pdf", "size":12}
            ]
        });
        assert!(compose::composer_draft_with_editor(&draft, true));
        let (opening, downloads) = compose::start_draft(&draft);
        assert!(downloads.is_empty());
        let mut c = Composer::new_with_editor("Draft", "", &opening, true);
        assert!(c.rich_body_active());
        c.rich_body.as_mut().unwrap().select(0..0);
        assert!(c.insert_body_text("New "));
        c.body_dirty = true;
        c.sync_body();
        for (form, is_draft) in [(c.saved_form(), true), (c.form(), false)] {
            let out = compose::outgoing(&form);
            let html = out.html.as_deref().unwrap();
            assert!(html.contains("New Plan</h2>") && html.contains(r#"href="cid:card""#) && html.contains(r#"href="cid:plan""#));
            assert_eq!(out.text, "New Plan\nContact <cid:card> Read <cid:plan>");
            assert_eq!(out.replaces_draft.as_deref(), Some("draft-id"));
            assert_test_pdf(&out);
            assert_eq!(out.inline.iter().map(|(id, a)| (id.as_str(), a.blob_id.as_str())).collect::<Vec<_>>(),
                [("card", "linked-card"), ("plan", "linked-pdf")]);
            let email = crate::jmap::build_email_object(&out, &json!({"email":"sender@example.test"}), "drafts", is_draft, "sender@example.test").unwrap();
            let related = &email["bodyStructure"]["subParts"][0]["subParts"][1];
            assert_eq!(related["type"], "multipart/related");
            assert_eq!(related["subParts"][1]["blobId"], "linked-card");
            assert_eq!(related["subParts"][2]["blobId"], "linked-pdf");
            assert_eq!(email["bodyStructure"]["subParts"][1]["blobId"], "regular-pdf");
            let recovered = crate::recovery::Entry::from_outgoing("recovered", "local", "Draft", "", 0, &out).to_outgoing();
            assert_eq!(recovered.html, out.html);
            assert_eq!(recovered.text, out.text);
            assert_eq!(recovered.inline.len(), 2);
            assert_test_pdf(&recovered);
        }
        for broken in [json!(""), json!(null)] {
            draft["attachments"][0]["blobId"] = broken;
            assert!(!compose::composer_draft_with_editor(&draft, true));
        }
    }

    #[test]
    fn heading_followed_by_enter_round_trips_through_drafts_and_outgoing() {
        let _rich = crate::compose::RichEditorScope::enabled();
        use crate::rte::{editor::Editor, html, model::{Doc, Kind}};
        use serde_json::json;
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let mut editor = Editor::new(Doc::from_text("Heading"));
        editor.set_block(Kind::Heading(2));
        editor.set_caret(editor.doc.end());
        editor.enter(false);
        let source = html::export(&editor.doc);
        assert!(source.contains(r#"<p style="margin:4px 0;"><br></p>"#));
        let draft = json!({
            "id":"draft-id", "htmlBody":[{"partId":"h", "type":"text/html"}], "bodyValues":{"h":{"value":source}},
            "attachments":[{"blobId":"regular-pdf", "name":"Agenda.pdf", "type":"application/pdf", "size":12}]
        });
        assert!(compose::composer_draft_with_editor(&draft, true));
        let (opening, _) = compose::start_draft(&draft);
        let c = Composer::new_with_editor("Draft", "", &opening, true);
        assert_eq!(c.format_editor().unwrap().doc, editor.doc);
        let out = compose::outgoing(&c.saved_form());
        assert_eq!(out.html.as_deref(), Some(source.as_str()));
        assert_eq!(out.text, "Heading");
        assert_test_pdf(&out);
    }

    #[test]
    fn rich_drafts_reopen_with_trailing_spaces_tabs_and_nonbreaking_spaces() {
        use crate::rte::{html, model::{Block, Doc, Kind, Marks}};
        use serde_json::json;
        let _rich = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        for text in ["Title ", "Title\t", "Title\u{a0}", "Title \t\u{a0}  ", "Title\u{3000}\u{2009}\u{202f}"] {
            let mut heading = Block::new(Kind::Heading(2));
            heading.insert(0, text, &Marks::default());
            let original = Doc { blocks: vec![heading] };
            let source = html::export(&original);
            let draft = json!({"id":"draft","htmlBody":[{"partId":"h","type":"text/html"}],"bodyValues":{"h":{"value":source}}});
            assert!(compose::composer_draft(&draft), "{text:?}");
            let (opening, _) = compose::start_draft(&draft);
            let c = Composer::new("Reopened", "", &opening);
            assert_eq!(c.format_editor().unwrap().doc, original);
            let out = compose::outgoing(&c.form());
            assert_eq!(out.text, text);
            assert_eq!(out.html.as_deref(), Some(source.as_str()));

            let (before, rest) = source.split_once("<span style=\"white-space:pre-wrap\">").unwrap();
            let (_, after) = rest.split_once("</span>").unwrap();
            let old_html = format!("{before}{}{after}", html::esc(text));
            let old_draft = json!({"id":"old-draft","htmlBody":[{"partId":"h","type":"text/html"}],
                "textBody":[{"partId":"t","type":"text/plain"}],
                "bodyValues":{"h":{"value":old_html},"t":{"value":text}}});
            assert!(compose::composer_draft(&old_draft), "old draft {text:?}");
            let (opening, _) = compose::start_draft(&old_draft);
            let c = Composer::new("Reopened old draft", "", &opening);
            assert_eq!(c.format_editor().unwrap().doc, original);
            assert_eq!(compose::outgoing(&c.form()).text, text);
        }
    }

    #[test]
    fn a_reply_with_trailing_space_reopens_with_its_original_quote() {
        use crate::rte::{self, model::{Block, Doc, Kind}};
        use serde_json::json;
        let _rich = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        compose::reset();
        rte::set_doc(Doc { blocks: vec![Block::para("Thanks "), Block::para("On Tuesday, Ada wrote:"),
            Block::new(Kind::Quoted { html:"<p><strong>Original</strong></p>".into(), text:"Original".into(), open:false, cite:true })] });
        let before = Composer::new("Reply", "", &compose::Opening::default());
        let saved = compose::outgoing(&before.saved_form());
        let draft = json!({"id":"reply","htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":saved.html}}});
        assert!(compose::composer_draft(&draft));
        let (opening, _) = compose::start_draft(&draft);
        let mut reopened = Composer::new("Reopened reply", "", &opening);
        assert!(reopened.quote.is_some());
        reopened.toggle_quote();
        reopened.sync_body();
        let sent = compose::outgoing(&reopened.form());
        assert!(sent.text.starts_with("Thanks \n") && sent.text.ends_with("> Original"));
        assert!(sent.html.as_deref().unwrap().contains("<strong>Original</strong>"));
    }

    #[test]
    fn an_uppercase_cid_image_draft_passes_the_gate_and_keeps_its_mime_part() {
        use serde_json::json;
        let _rich = compose::RichEditorScope::enabled();
        let draft = json!({"id":"uppercase-image-draft", "htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":r#"<p>Image draft</p><img src="CID:chart%2FQ1@example.test">"#}},
            "attachments":[{"cid":"<chart/Q1@example.test>","blobId":"chart","type":"image/png","name":"Chart.png"}]
        });
        assert!(compose::composer_draft(&draft));
        let (opening, downloads) = compose::start_draft(&draft);
        assert_eq!(downloads[0].0, "chart/Q1@example.test");
        let c = Composer::new("Reopened", "", &opening);
        let sent = compose::outgoing(&c.form());
        let wire = crate::jmap::build_email_object(&sent, &json!({"email":"self@example.test"}), "sent", false, "self@example.test").unwrap();
        let part = &wire["bodyStructure"]["subParts"][1]["subParts"][1];
        assert_eq!(part["cid"], "chart/Q1@example.test");
        assert_eq!(part["blobId"], "chart");
        assert!(sent.attachments.is_empty());
    }

    #[test]
    fn a_quote_image_paragraph_creates_no_extra_blank_line_on_reopen() {
        use crate::rte::{self, html, model::{Block, Doc, Kind}};
        use serde_json::json;
        let _rich = compose::RichEditorScope::enabled();
        for blank in [false, true] {
            let suffix = if blank { "<p><br></p>" } else { "" };
            let source = html::export(&Doc { blocks: vec![Block::para("Reply"), Block::para("On Tuesday, Ada wrote:"),
                Block::new(Kind::Quoted { html: format!(r#"<p><img src="cid:chart" alt="Chart"></p>{suffix}"#),
                    text: if blank { "[Chart]\n" } else { "[Chart]" }.into(), open: true, cite: true })] });
            let draft = json!({"id":"draft","htmlBody":[{"partId":"h","type":"text/html"}],"bodyValues":{"h":{"value":source}},
                "attachments":[{"cid":"chart","blobId":"chart-blob","type":"image/png","name":"Chart.png"}]});
            assert!(compose::composer_draft(&draft));
            let (opening, _) = compose::start_draft(&draft);
            let c = Composer::new("Reopened", "", &opening);
            let sent = compose::outgoing(&c.form());
            assert!(sent.text.ends_with(if blank { "> [Chart]\n>" } else { "> [Chart]" }), "{:?}", sent.text);
            assert_eq!(sent.inline[0].1.blob_id, "chart-blob");
            assert!(rte::to_html().contains("cid:chart"));
        }
    }

    #[test]
    fn outgoing_links_use_shared_policy_and_signature_loss_is_reported() {
        let _rich = crate::compose::RichEditorScope::enabled();
        use crate::rte::{html, model::Doc};
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        compose::reset();
        let source = r##"<p>Body</p><blockquote type="cite"><a href="tel:5550">Hidden phone</a><a href="https://example.test">Web</a></blockquote><p><b>Robin</b> <a href="tel:5550">Phone</a> <a href="#card">Anchor</a> <a href="custom:route">Unknown</a></p>"##;
        let mut doc = Doc { blocks: html::import_with_quotes(&html::clean_draft_html(source)) };
        doc.blocks.last_mut().unwrap().signature = true;
        crate::rte::set_doc(doc);
        attach_test_pdf();
        let mut c = Composer::new_with_editor("Reply", "", &compose::Opening::default(), false);
        let before = compose::outgoing(&c.form());
        let html = before.html.as_deref().unwrap();
        assert_eq!(html.matches(r#"href="tel:5550""#).count(), 1);
        assert!(html.contains("href=\"#card\"") && html.contains("href=\"https://example.test\""));
        assert!(!html.contains("custom:route"));
        assert!(before.text.contains("Phone <tel:5550> Anchor Unknown") && !before.text.contains("<#card>"));
        assert_test_pdf(&before);
        let target = "Phone <tel:5550>";
        let start = c.body.text().find(target).unwrap();
        assert!(c.replace_body_range(start..start + target.len(), "Number (removed)"));
        c.sync_body();
        let after = compose::outgoing(&c.form());
        assert!(c.note.contains("Formatting was removed"));
        assert!(after.text.ends_with("Robin Number (removed) Anchor Unknown"));
        let html = after.html.as_deref().unwrap();
        assert!(!html.contains("<strong>Robin</strong>") && !html.contains("href=\"tel:"));
        assert!(html.contains("Hidden phone"));
        assert_test_pdf(&after);
    }

    #[test]
    fn supported_formatted_drafts_and_crash_recovery_reopen_in_the_opt_in_body() {
        let _rich = crate::compose::RichEditorScope::enabled();
        use crate::rte::{html, model::{Doc, Kind}};
        use serde_json::json;
        compose::reset();
        let doc = Doc { blocks: html::import("<h2>Özet</h2><ol><li>Bir</li><li><a href=\"https://example.test/plan\">Plan</a></li></ol><blockquote>Not</blockquote>") };
        let source = html::export(&doc);
        let draft = json!({"id": "local-draft", "keywords": {"$draft": true},
            "htmlBody": [{"partId": "h", "type": "text/html"}], "bodyValues": {"h": {"value": source}}});
        assert!(compose::composer_draft_with_editor(&draft, true));
        assert!(!compose::composer_draft_with_editor(&draft, false));
        let (opening, _) = compose::start_draft(&draft);
        let mut c = Composer::new_with_editor("Draft", "", &opening, true);
        assert!(c.rich_body_active());
        assert_eq!(c.body.text(), "Özet\nBir\nPlan\nNot");
        assert_eq!(c.rich_body.as_ref().unwrap().editor.doc, doc);
        c.reload_body_with_editor(true);
        assert!(c.rich_body_active());
        assert!(c.apply_format(Format::Mark(crate::rte::model::Mark::Bold)));
        c.sync_body();
        let out = compose::outgoing(&c.saved_form());
        let entry = crate::recovery::Entry::from_outgoing("recovered", "local", "Draft", "", 0, &out);
        let (recovered, quoted_inline, complete) = entry.document();
        assert!(complete);
        compose::set_recovered(compose::Recovered {
            in_reply_to: entry.in_reply_to.clone(), references: entry.references.clone(),
            answering: entry.answering.clone(), forwarding: entry.forwarding, attachments: entry.attachments(),
            draft_id: entry.draft_id.clone(), draft_account: entry.draft_account.clone(), quoted_inline,
        });
        crate::rte::set_doc(recovered);
        let c = Composer::new_with_editor("Recovered draft", "", &opening, true);
        assert_eq!(c.format_editor().unwrap().doc.blocks[3].kind, Kind::Quote);
        assert_eq!(c.body.text(), "Özet\nBir\nPlan\nNot");
    }

    #[test]
    fn plain_fallback_keeps_edits_and_limits_formatting_loss() {
        let _rich = crate::compose::RichEditorScope::enabled();
        use crate::rte::{html, model::Doc};
        use mdshared_ui::textarea::MenuAction;
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        let original = Doc { blocks: html::import(r#"<h2>Özet</h2><ol><li>Bir</li><li>İki</li></ol><p><a href="https://example.test/plan">Plan</a></p>"#) };
        for (source, replaced, unaffected) in [("1. ", "Item ", 0), ("Plan <https://example.test/plan>", "(edited)", 0), ("Özet\n1. B", "Joined b", 3)] {
            compose::reset();
            crate::rte::set_doc(original.clone());
            let mut c = Composer::new_with_editor("Draft", "", &compose::Opening::default(), false);
            let projection = c.body.text().to_string();
            let start = projection.find(source).unwrap();
            assert!(c.body.replace_range(start..start + source.len(), replaced));
            let edited = c.body.text().to_string();
            c.body_dirty = true;
            c.sync_body();
            assert_eq!(c.body.text(), edited);
            assert_eq!(compose::outgoing(&c.form()).text, edited);
            assert!(crate::rte::doc().blocks.contains(&original.blocks[unaffected]));
            assert!(c.note.contains("Formatting was removed"));
            assert!(!c.body_dirty);
            assert!(c.body_menu_action(MenuAction::Undo));
            assert_eq!(c.body.text(), projection);
        }
    }

    #[test]
    fn plain_default_keeps_multiline_edits_and_undo_with_an_html_signature() {
        let _rich = crate::compose::RichEditorScope::enabled();
        use crate::rte::model::Doc;
        use mdshared_ui::textarea::MenuAction;
        use serde_json::json;
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("signatureSeparatorEnabled", json!(false));
        for (range, edit, expected) in [
            (5..6, "", "FirstSecond"),
            (3..9, "", "Firond"),
            (3..9, " NEW\nTEXT ", "Fir NEW\nTEXT ond"),
        ] {
            compose::reset();
            crate::rte::set_doc(Doc::from_text("First\nSecond\n\n"));
            let (sender, _) = compose::set_identities("robin@example.test", "", &[json!({
                "email": "robin@example.test",
                "htmlSignature": r#"<p><b>Robin</b> <a href="https://example.test/contact">Contact</a></p>"#
            })], &compose::ReplyFrom::default());
            assert!(compose::apply_signature(sender as i32));
            let original_sig = crate::rte::doc().blocks.into_iter().find(|b| b.signature).unwrap();
            let mut c = Composer::new_with_editor("New", "", &compose::Opening::default(), false);
            let original = c.body.text().to_string();
            assert!(!c.rich_body_active());
            assert!(c.body.replace_range(range, edit));
            c.body_dirty = true;
            // Send calls sync directly even when no autosave tick has run.
            c.sync_body();
            assert!(c.body.text().starts_with(expected));
            assert_eq!(compose::outgoing(&c.form()).text, c.body.text());
            assert!(crate::rte::doc().blocks.contains(&original_sig));
            assert!(c.note.is_empty());
            assert!(c.body_menu_action(MenuAction::Undo));
            c.body_dirty = true;
            c.sync_body();
            assert_eq!(c.body.text(), original);
            assert!(crate::rte::doc().blocks.contains(&original_sig));
        }
    }

    #[test]
    fn signature_only_formatting_keeps_send_autosave_and_reopen_plain() {
        let _rich = crate::compose::RichEditorScope::enabled();
        use crate::rte::{html, model::Doc};
        use serde_json::json;
        let _prefs = crate::settings::CacheScope::new();
        for plain_pref in [false, true] {
            crate::settings::set_pref("plainTextMode", json!(plain_pref));
            compose::reset();
            let mut doc = Doc { blocks: html::import(r#"<p>Body</p><p><b>Robin</b> <a href="tel:+15550100">Phone</a></p>"#) };
            doc.blocks[1].signature = true;
            crate::rte::set_doc(doc);
            let c = Composer::new_with_editor("New", "", &compose::Opening::default(), false);
            let sent = compose::outgoing(&c.form());
            let saved = compose::outgoing(&c.saved_form());
            assert_eq!(sent.text, saved.text);
            assert!(sent.html.is_none() && saved.html.is_none());
            assert_eq!(saved.draft_signature, Some((1, 2)));
            let draft = json!({
                "id": "draft", "textBody": [{"partId": "t", "type": "text/plain"}],
                "bodyValues": {"t": {"value": saved.text.clone()}},
                (format!("header:{}:asText", crate::jmap::SIGNATURE_HEADER)): "1-2"
            });
            let (opening, _) = compose::start_draft(&draft);
            let reopened = Composer::new_with_editor("Draft", "", &opening, false);
            assert!(reopened.form().plain && reopened.saved_form().plain);
            assert_eq!(compose::outgoing(&reopened.form()).text, saved.text);
        }
    }

    #[test]
    fn plain_fallback_maps_typing_after_link_targets_and_soft_returns() {
        let _rich = crate::compose::RichEditorScope::enabled();
        use crate::rte::{html, model::Doc};
        compose::reset();
        let original = Doc { blocks: html::import(r#"<p>First</p><p>Second</p><ul><li>Baş<br>ışık</li></ul><p><a href="https://example.test/plan">Plan</a></p>"#) };
        crate::rte::set_doc(original.clone());
        let mut c = Composer::new_with_editor("Draft", "", &compose::Opening::default(), false);
        for (after, text) in [("First", ""), ("ışık", " ek"), ("<https://example.test/plan>", " extra")] {
            let end = c.body.text().find(after).unwrap() + after.len();
            assert!(c.body.replace_range(end..end + usize::from(text.is_empty()), text));
            c.body_dirty = true;
            c.sync_body();
            assert!(c.note.is_empty());
            assert_eq!(crate::rte::to_text(), c.body.text());
        }
        let doc = crate::rte::doc();
        assert_eq!(doc.blocks[0].text(), "FirstSecond");
        assert_eq!(doc.blocks[1].text(), "Baş\nışık ek");
        assert_eq!(doc.blocks[1].kind, original.blocks[2].kind);
        assert_eq!(doc.blocks[2].runs[0], original.blocks[3].runs[0]);
        assert_eq!(doc.blocks[2].runs[1].text, " extra");
        assert!(doc.blocks[2].runs[1].marks.link.is_none());
    }

    #[test]
    fn rich_toolbar_edits_use_the_same_draft_and_send_body_builder() {
        let _rich = crate::compose::RichEditorScope::enabled();
        use crate::rte::{html, model::{Doc, Mark}};
        use serde_json::json;
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        compose::reset();
        crate::rte::set_doc(Doc::from_text("Plan\nRead this"));
        let mut composer = Composer::new_with_editor("New", "", &compose::Opening::default(), true);
        let before = compose::content_key(&composer.saved_form());
        composer.rich_body.as_mut().unwrap().select(0..4);
        assert!(composer.apply_format(Format::Heading(2)));
        assert!(composer.apply_format(Format::Mark(Mark::Bold)));
        composer.rich_body.as_mut().unwrap().select(5..14);
        assert!(composer.apply_format_link("https://example.test/plan", ""));
        composer.sync_body();
        assert_ne!(compose::content_key(&composer.saved_form()), before);
        let form = composer.saved_form();
        assert!(!form.plain);
        let outgoing = compose::outgoing(&form);
        let expected = Doc { blocks: html::import("<h2><strong>Plan</strong></h2><p><a href=\"https://example.test/plan\">Read this</a></p>") };
        assert_eq!(outgoing.html, Some(html::export(&expected)));
        assert_eq!(outgoing.text, "Plan\nRead this <https://example.test/plan>");
        for draft in [false, true] {
            let email = crate::jmap::build_email_object(&outgoing, &json!({"email": "sender@example.test"}), "box", draft, "sender@example.test").unwrap();
            assert_eq!(email["bodyStructure"]["type"], "multipart/alternative");
            assert_eq!(email["bodyStructure"]["subParts"][0]["type"], "text/plain");
            assert_eq!(email["bodyStructure"]["subParts"][1]["type"], "text/html");
            assert_eq!(email["bodyValues"]["t"]["value"], outgoing.text);
            assert_eq!(email["bodyValues"]["h"]["value"], html::export(&expected));
        }
        crate::settings::set_pref("plainTextMode", json!(true));
        assert!(composer.format_editor().is_none());
        assert!(compose::outgoing(&composer.form()).html.is_none());
        assert_eq!(compose::outgoing(&composer.saved_form()).html, Some(html::export(&expected)));
    }

    #[test]
    fn rich_format_controls_are_absent_on_the_default_composer() {
        compose::reset();
        crate::rte::set_doc(crate::rte::model::Doc::from_text("Existing text"));
        let mut composer = Composer::new_with_editor("New", "", &compose::Opening::default(), false);
        assert!(composer.format_editor().is_none());
        assert!(!composer.apply_format(Format::Quote));
        assert!(!composer.open_format_link());
        assert!(!composer.stops().iter().any(|p| matches!(p, Part::Format(_))));
    }

    #[test]
    fn rich_projection_tracks_turkish_link_text_on_open_edit_and_reload() {
        use crate::rte::model::{Block, Doc, Marks, Run};
        let link = "https://example.test/istanbul";
        let mut place = Block::para("İstanbul");
        place.runs[0].marks.link = Some(link.into());
        place.runs.push(Run { text: " ışık".into(), marks: Marks::default() });
        let doc = Doc { blocks: vec![place, Block::para("")] };
        compose::reset();
        crate::rte::set_doc(doc.clone());
        assert!(crate::rte::to_text().contains(link));
        let mut c = Composer::new_with_editor("New", "", &compose::Opening::default(), true);
        assert!(c.rich_body_active());
        assert_eq!(c.body.text(), "İstanbul ışık\n");

        // A stale range drawn inside the multibyte İ must not panic or produce a menu word.
        let area = Area::new(Rect::new(0.0, 0.0, 160.0, 80.0), Face::Ui, 14.0, 1.0);
        c.body_rect = area.rect;
        assert!(c.spelling.want(0));
        let mut checked = c.spelling.snapshot(c.body.text(), Default::default());
        checked.issues = vec![1..2].into();
        assert!(c.spelling.accept(checked));
        let mut bitmap = mdshared_text::Bitmap::new(160, 80);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let hit = Rect::new(1.0, 1.0, 40.0, 15.0);
        let mut p = Painter::new(&mut bitmap, &mut gfx, 1.0);
        c.spelling.draw_mapped(&mut p, area, Some((0, hit)), [255, 0, 0], |_, _| (0, vec![vec![hit]]));
        assert_eq!(c.spelling.at(2.0, 2.0), Some(1..2));
        assert!(c.spelling_at(2.0, 2.0).is_none());

        let rich = c.rich_body.as_mut().unwrap();
        assert!(rich.replace(rich.text().len()..rich.text().len(), "son"));
        c.sync_rich_preview();
        assert!(c.spelling.issues().is_empty());
        assert!(c.body.text().ends_with("\nson"));
        crate::rte::set_doc(doc);
        c.reload_body_with_editor(true);
        assert_eq!(c.body.text(), "İstanbul ışık\n");
        c.open_find();
        c.find.as_mut().unwrap().0.field_mut().set_text("ışık");
        c.find_edited();
        assert_eq!(c.body.selected_text(), "ışık");
        let target = c.writing_target();
        assert_eq!(&target.original[target.range.clone()], "ışık");
        assert!(c.apply_writing(&target, "güneş"));
        assert_eq!(c.body.text(), "İstanbul güneş\n");
        assert!(crate::rte::to_html().contains(link));

        let (opening, _) = compose::start_draft(&serde_json::json!({
            "id": "draft", "textBody": [{"partId": "1", "type": "text/plain"}],
            "bodyValues": {"1": {"value": "İstanbul ışık"}}
        }));
        assert!(compose::reopened());
        let mut c = Composer::new_with_editor("Draft", "", &opening, true);
        assert!(c.rich_body_active());
        c.reload_body_with_editor(true);
        assert!(c.rich_body_active());
    }

    #[test]
    fn replacing_or_reloading_the_rich_body_carries_its_native_ime_cancel() {
        compose::reset();
        crate::rte::set_doc(crate::rte::model::Doc::from_text("Original"));
        let mut c = Composer::new_with_editor("New", "", &compose::Opening::default(), true);
        c.rich_body.as_mut().unwrap().begin_test_ime();
        c.set_body_text("Replacement");
        assert!(!c.body_composing());
        assert!(c.take_body_ime_cancel());
        assert!(!c.take_body_ime_cancel());

        c.rich_body.as_mut().unwrap().begin_test_ime();
        c.reload_body_with_editor(false);
        assert!(!c.rich_body_active());
        assert!(c.take_body_ime_cancel());
        assert!(!c.take_body_ime_cancel());
    }

    #[test]
    fn oversized_rich_paste_reports_the_limit_without_changing_the_selection() {
        use mdshared_ui::textarea::{MAX_PASTE_BYTES, Outcome};
        compose::reset();
        crate::rte::set_doc(crate::rte::model::Doc::from_text("Keep this"));
        let mut c = Composer::new_with_editor("New", "", &compose::Opening::default(), true);
        let rich = c.rich_body.as_mut().unwrap();
        rich.select(0..4);
        let huge = "x".repeat(MAX_PASTE_BYTES + 1);
        assert_eq!(rich.paste_plain(&huge), Outcome::Redraw);
        assert_eq!(rich.text(), "Keep this");
        assert_eq!(rich.selection(), 0..4);
        assert!(!rich.editor.can_undo());
        c.show_rich_body_note();
        assert!(c.note_error);
        assert!(c.note.contains("exceeds 4 MiB"));
    }

    #[test]
    fn removing_a_readded_attachment_before_save_keeps_the_missing_warning() {
        let file = |blob: &str| crate::jmap::Attachment {
            blob_id: blob.into(), name: "budget.pdf".into(), mime: "application/pdf".into(), size: 12,
        };
        compose::reset();
        let mut composer = Composer::new("Draft", "", &compose::Opening::default());
        compose::add_attachments(vec![file("already-on-draft")]);
        compose::confirm_saved_attachments();
        let expected = vec![("budget.pdf".to_owned(), 12)];
        composer.missing = crate::recovery::attachment_warning(&expected);
        composer.missing_files.clone_from(&expected);
        let draft = |composer: &Composer| compose::outgoing(&composer.saved_form());

        assert_eq!(draft(&composer).missing_files, expected, "the existing duplicate cannot satisfy the warning");
        compose::add_attachments(vec![file("replacement")]);
        assert!(draft(&composer).missing_files.is_empty(), "a save with the replacement needs no header");
        assert_eq!(composer.missing.as_deref(), Some("Attachment budget.pdf needs re-adding"));
        compose::remove_attachment(1);
        let without_replacement = draft(&composer);
        assert_eq!(without_replacement.missing_files, expected);
        assert_eq!(without_replacement.missing_attachments.as_deref(), Some("Attachment budget.pdf needs re-adding"));

        compose::add_attachments(vec![file("replacement-again")]);
        composer.draft_attachments_saved(draft(&composer).missing_files);
        compose::confirm_saved_attachments();
        assert!(composer.missing.is_none());
        compose::remove_attachment(1);
        assert!(draft(&composer).missing_files.is_empty(), "the replacement was already saved");
        compose::reset();
    }

    #[test]
    fn writing_replace_keeps_rich_runs_and_undo_restores_draft() {
        use mdshared_ui::textarea::MenuAction;
        let html = "<p>Hello <b>Ada</b>, see the <i>agenda</i>.</p><p>-- </p><p><u>Robin</u></p>";
        let before = crate::rte::model::Doc { blocks: crate::rte::html::import(html) };
        crate::rte::set_doc(before.clone());
        let mut c = Composer::new("Draft", "", &opening("", "", ""));
        let start = c.body.text().find("Ada").unwrap();
        c.body.select_range(start..start + 3);
        let target = c.writing_target();
        assert_eq!(target.doc.selection, "Ada");
        assert!(!target.doc.own.contains("Robin"));
        assert!(c.apply_writing(&target, "Avery"));
        let rendered = crate::rte::to_html();
        assert!(rendered.contains("<b>Avery</b>") || rendered.contains("<strong>Avery</strong>"), "{rendered}");
        assert!(rendered.contains("agenda") && rendered.contains("<u>Robin</u>"), "{rendered}");
        assert!(!c.apply_writing(&target, "Stale answer"));
        assert!(c.body_menu_action(MenuAction::Undo));
        c.body_dirty = true;
        c.track_quote();
        c.sync_body();
        assert_eq!(crate::rte::doc(), before);
        assert!(c.body_menu_action(MenuAction::Redo));
        c.body_dirty = true;
        c.sync_body();
        assert_eq!(crate::rte::to_html(), rendered);
    }

    #[test]
    fn writing_replace_draft_keeps_folded_quote_and_preserves_its_html() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
        use crate::rte::model::{Block, Doc, Kind};
        let quoted = Block::new(Kind::Quoted {
            html: "<b>Original</b>".into(), text: "Original".into(), open: false, cite: true,
        });
        let mut doc = Doc { blocks: vec![Block::para("My answer"), Block::para(""), Block::para("On Friday, Ada wrote:"), quoted.clone()] };
        doc.fix();
        crate::rte::set_doc(doc);
        let mut c = Composer::new("Reply", "", &opening("", "", ""));
        let target = c.writing_target();
        assert_eq!(target.doc.own, "My answer");
        assert_eq!(target.doc.quote, "Original");
        assert!(c.apply_writing(&target, "A better answer\n\nThanks!"));
        assert!(!c.body.text().contains("Original"));
        assert!(crate::rte::doc().blocks.contains(&quoted));
        assert!(c.body.can_undo());
    }

    #[test]
    fn selection_through_the_signature_boundary_keeps_the_original_blocks() {
        use crate::rte::model::{Block, Doc};
        let signature = crate::rte::html::import("<p><i>Robin</i></p>").remove(0);
        crate::rte::set_doc(Doc { blocks: vec![Block::para("Please reply"), Block::para(""),
            Block::para("-- "), signature.clone()] });
        let mut c = Composer::new("Draft", "", &opening("", "", ""));
        let boundary = c.body.text().find("-- ").unwrap();
        c.body.select_range(0..boundary);
        let target = c.writing_target();
        assert_eq!(target.doc.selection, "Please reply");
        assert!(c.apply_writing(&target, "Call me"));
        let doc = crate::rte::doc();
        assert_eq!(doc.blocks[0].text(), "Call me");
        assert_eq!(doc.blocks[2].text(), "-- ");
        assert_eq!(doc.blocks[3], signature);
        assert!(c.body.text().starts_with("Call me\n\n-- "));
    }

    #[test]
    fn unmarked_separatorless_drafts_require_a_selection_even_with_a_matching_identity_signature() {
        use crate::assistant::prompts::{Job, build_prompt};
        use serde_json::json;
        let sender = "robin@example.test";
        compose::set_identities(sender, "", &[
            json!({"id": "other", "email": "other@example.test"}),
            json!({"id": "identity", "email": sender, "textSignature": "Plain signature\r\nTeam", "htmlSignature": "<p><b>Rendered signature</b><br>Team</p>"}),
        ], &compose::ReplyFrom::default());
        let rewrite = Job::Rewrite { how: "Improve".into() };
        for (mime, content, signature, matched) in [
            ("text/plain", "Message to edit\n\nPlain signature\nTeam", "Plain signature\nTeam", true),
            ("text/html", "<p>Message to edit</p><p><b>Rendered signature</b><br>Team</p>", "Rendered signature\nTeam", true),
            ("text/plain", "Message to edit\n\nPlain signature\nTeam\nAn older signature", "An older signature", false),
        ] {
            let mut draft = json!({"id":"legacy", "from":[{"email":sender}], "bodyValues":{"body":{"value":content}}});
            let part = if mime == "text/html" { "htmlBody" } else { "textBody" };
            draft[part] = json!([{"partId":"body", "type":mime}]);
            let (opening, _) = compose::start_draft(&draft);
            let mut c = Composer::new("Draft", "", &opening);
            assert!(crate::rte::doc().blocks.iter().all(|block| !block.signature));
            let target = c.writing_target();
            let prompt = build_prompt(&target.doc, &target.details, "", &rewrite);
            assert!(target.blocked.is_some() && target.doc.own.is_empty() && prompt.is_none());
            if matched {
                let start = c.body.text().find(signature).unwrap();
                c.body.select_range(start..c.body.text().len());
                assert!(c.writing_target().blocked.is_some());
            }
            c.body.select_range(0.."Message to edit".len());
            let selected = c.writing_target();
            let prompt = build_prompt(&selected.doc, &selected.details, "", &rewrite).unwrap();
            assert!(prompt.contains("Message to edit") && !prompt.contains(signature));
            assert!(c.apply_writing(&selected, "Rewritten"));
            assert!(c.body.text().ends_with(signature));
        }
    }

    #[test]
    fn a_cleared_identity_signature_cannot_enable_whole_draft_rewrite() {
        use crate::assistant::prompts::{Job, build_prompt};
        use serde_json::json;
        let sender = "robin@example.test";
        compose::set_identities(sender, "", &[json!({"id":"identity", "email":sender})], &compose::ReplyFrom::default());
        let rewrite = Job::Rewrite { how: "Improve".into() };
        for separator in ["", "-- \n"] {
            let draft = json!({"id":"legacy", "from":[{"email":sender}],
                "textBody":[{"partId":"body", "type":"text/plain"}],
                "bodyValues":{"body":{"value":format!("Message to edit\n\n{separator}An older signature")}}});
            let (opening, _) = compose::start_draft(&draft);
            let mut c = Composer::new("Draft", "", &opening);
            let target = c.writing_target();
            if separator.is_empty() {
                assert_eq!(target.blocked, Some("Select the text to rewrite — mdmail can't tell where your signature starts"));
                assert!(target.doc.own.is_empty());
                assert!(build_prompt(&target.doc, &target.details, "", &rewrite).is_none());
                let mut popup = super::super::composer_writing::Popup::new(target, Default::default(), true);
                popup.start(rewrite.clone());
                assert!(popup.result().is_empty() && !popup.can_replace());
                c.body.select_range(0.."Message to edit".len());
            }
            let selected_or_separated = c.writing_target();
            let prompt = build_prompt(&selected_or_separated.doc, &selected_or_separated.details, "", &rewrite).unwrap();
            assert!(prompt.contains("Message to edit") && !prompt.contains("An older signature"));
            assert!(c.apply_writing(&selected_or_separated, "Rewritten"));
            assert!(c.body.text().ends_with("An older signature"));
        }
    }

    #[test]
    fn inserted_signature_is_protected_even_when_html_differs_and_the_separator_is_off() {
        use crate::assistant::prompts::{Job, build_prompt};
        use crate::compose::{ComposeKind, ReplyFrom};
        use serde_json::json;
        let _prefs = crate::settings::CacheScope::new();
        for separator in [false, true] {
            crate::settings::set_pref("signatureSeparatorEnabled", json!(separator));
            for (text, html, expected) in [
                ("Plain signature", "", "Plain signature"),
                ("", "<p><b>HTML signature</b></p>", "HTML signature"),
                ("Different plain fallback", "<p><b>Rendered signature</b></p>", "Rendered signature"),
            ] {
                for plain in [true, false] {
                    crate::settings::set_pref("plainTextMode", json!(plain));
                    let o = compose::start(ComposeKind::New, None, "robin@example.test", &[]);
                    let (sender, _) = compose::set_identities("robin@example.test", "", &[json!({
                        "id": "identity", "email": "robin@example.test", "textSignature": text, "htmlSignature": html
                    })], &ReplyFrom::default());
                    assert!(compose::apply_signature(sender as i32));
                    let mut c = Composer::new("New message", "", &o);
                    c.from_index = sender;
                    assert!(c.insert_body_text("Original body"));
                    c.body_dirty = true;
                    let target = c.writing_target();
                    assert_eq!(target.doc.own, "Original body", "{separator} {text:?} {html:?}");
                    let prompt = build_prompt(&target.doc, &target.details, "", &Job::Write { ask: "Reply".into() }).unwrap();
                    assert!(!prompt.contains(expected));
                    assert!(c.apply_writing(&target, "Revised body"));
                    assert!(c.body.text().contains(expected));
                    assert!(crate::rte::doc().blocks.iter().any(|b| b.signature && b.text() == expected));

                    let out = compose::outgoing(&c.form());
                    let identity = json!({"id": "identity", "email":"robin@example.test"});
                    let mut draft = crate::jmap::build_email_object(&out, &identity, "drafts", true, "robin@example.test").unwrap();
                    let name = crate::jmap::SIGNATURE_HEADER;
                    let header = format!("header:{name}:asText");
                    assert!(draft[&header].is_string());
                    let sent = crate::jmap::build_email_object(&out, &identity, "drafts", false, "robin@example.test").unwrap();
                    assert!(sent.get(&header).is_none());
                    let signature = draft.as_object_mut().unwrap().remove(&header).unwrap();
                    draft["headers"] = json!([{"name": name, "value": signature}]);
                    draft["id"] = json!("saved");
                    draft["textBody"] = json!([{"partId":"t", "type":"text/plain"}]);
                    draft["htmlBody"] = if plain { draft["textBody"].clone() } else { json!([{"partId":"h", "type":"text/html"}]) };
                    let (o, _) = compose::start_draft(&draft);
                    let mut reopened = Composer::new("Draft", "", &o);
                    let target = reopened.writing_target();
                    assert_eq!(target.doc.own, "Revised body", "reopened {separator} {plain} {text:?} {html:?}");
                    assert!(reopened.apply_writing(&target, "Reopened body"));
                    assert!(reopened.body.text().contains(expected));
                }
            }
        }
    }

    #[test]
    fn undo_and_redo_restore_each_step_even_when_visible_text_is_the_same() {
        use mdshared_ui::textarea::MenuAction;
        let original = crate::rte::model::Doc { blocks: crate::rte::html::import("<p><b>Echo</b> <i>echo</i></p>") };
        crate::rte::set_doc(original.clone());
        let mut c = Composer::new("Draft", "", &opening("", "", ""));
        let first = c.writing_target();
        assert!(c.apply_writing(&first, "Temporary text"));
        let second = c.writing_target();
        assert!(c.apply_writing(&second, "Echo echo"));
        let after = crate::rte::doc();
        assert_ne!(after, original);
        for action in [MenuAction::Undo, MenuAction::Undo, MenuAction::Redo, MenuAction::Redo] {
            assert!(c.body_menu_action(action));
            c.body_dirty = true;
            c.sync_body();
            if c.body.text() == "Echo echo" {
                assert_eq!(crate::rte::doc(), if action == MenuAction::Undo { original.clone() } else { after.clone() });
            }
        }
        assert!(c.body_menu_action(MenuAction::Undo));
        c.body_dirty = true;
        c.sync_body();
        assert!(c.replace_body_range(0..c.body.text().len(), "Echo echo"));
        c.sync_body();
        assert_eq!(crate::rte::doc(), after);
        assert!(!c.body.can_redo());
    }

    #[test]
    fn ordinary_typing_in_a_large_draft_keeps_the_rich_undo_snapshot_until_its_step_expires() {
        // the legacy plain composer; the rich editor is the default now
        let _legacy = crate::compose::RichEditorScope::for_mode(false);
        use mdshared_ui::{keys::{KeyName, Mods}, textarea::{MenuAction, Outcome}};
        let large = format!("{}<p><b>Original</b></p>", "<p>Filler for the draft buffer.</p>".repeat(7_200));
        let before = crate::rte::model::Doc { blocks: crate::rte::html::import(&large) };
        crate::rte::set_doc(before.clone());
        let mut c = Composer::new("Draft", "", &opening("", "", ""));
        let start = c.body.text().len() - "Original".len();
        c.body.select_range(start..start + "Original".len());
        let target = c.writing_target();
        assert!(c.apply_writing(&target, "Edited"));
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let area = Area::new(Rect::new(0.0, 0.0, 400.0, 240.0), Face::Ui, 14.0, 1.0);
        for _ in 0..160 {
            assert!(c.edit_body(|body| {
                body.key_with_repeat(&mut gfx, area, &KeyName::Char('x'), Mods::default(), Some("x"), false) == Outcome::Edited
            }));
        }
        assert_eq!(c.writing_edits.len(), 2);
        assert!(c.body_menu_action(MenuAction::Undo));
        assert!(c.body_menu_action(MenuAction::Undo));
        c.body_dirty = true;
        c.sync_body();
        assert_eq!(crate::rte::doc(), before);

        let target = c.writing_target();
        assert!(c.apply_writing(&target, "Edited again"));
        for _ in 0..mdshared_ui::textarea::MAX_UNDO_STEPS {
            assert!(c.insert_body_text("x"));
        }
        // StepCap drops the original state. The oldest remaining step can still undo to the AI result.
        assert_eq!(c.writing_base, c.writing_edits[0].0);
        assert_eq!(c.writing_edits.len(), 1);
        assert!(c.insert_body_text("x"));
        assert!(c.writing_edits.is_empty());
    }

    #[test]
    fn byte_cap_keeps_the_ai_result_as_the_oldest_reachable_state() {
        // the legacy plain composer; the rich editor is the default now
        let _legacy = crate::compose::RichEditorScope::for_mode(false);
        use mdshared_ui::textarea::{MAX_UNDO_BYTES, MenuAction};
        let doc = crate::rte::model::Doc { blocks: crate::rte::html::import("<p><b>Original</b></p>") };
        crate::rte::set_doc(doc);
        let mut c = Composer::new("Draft", "", &opening("", "", ""));
        let target = c.writing_target();
        assert!(c.apply_writing(&target, "Edited"));
        let step = c.body.undo_head().unwrap();
        let edited = crate::rte::doc();
        assert!(c.insert_body_text(&"x".repeat(MAX_UNDO_BYTES)));
        assert_eq!(c.writing_base, Some(step));
        assert_eq!(c.writing_edits.len(), 1);
        assert!(c.body_menu_action(MenuAction::Undo));
        assert!(!c.body.can_undo());
        c.body_dirty = true;
        c.sync_body();
        assert_eq!(crate::rte::doc(), edited);
        assert!(c.body_menu_action(MenuAction::Redo));
        assert!(c.insert_body_text("y"));
        assert!(c.writing_edits.is_empty());
    }

    #[test]
    fn full_undo_history_evicts_the_oldest_step_and_still_groups_typed_words() {
        // the legacy plain composer; the rich editor is the default now
        let _legacy = crate::compose::RichEditorScope::for_mode(false);
        use mdshared_ui::{keys::{KeyName, Mods}, textarea::{MAX_UNDO_STEPS, MenuAction, Outcome}};
        let doc = crate::rte::model::Doc { blocks: crate::rte::html::import("<p><b>Original</b></p>") };
        crate::rte::set_doc(doc);
        let mut c = Composer::new("Draft", "", &opening("", "", ""));
        let target = c.writing_target();
        assert!(c.apply_writing(&target, "Edited"));
        for _ in 1..MAX_UNDO_STEPS { assert!(c.insert_body_text("x")); }
        let before_words = c.body.text().to_string();
        assert_eq!(c.body.undo_steps(), MAX_UNDO_STEPS);
        assert_eq!(c.writing_edits.len(), 2);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let area = Area::new(Rect::new(0.0, 0.0, 400.0, 240.0), Face::Ui, 14.0, 1.0);
        for ch in "one two".chars() {
            assert!(c.edit_body(|body| {
                body.key_with_repeat(&mut gfx, area, &KeyName::Char(ch), Mods::default(), Some(&ch.to_string()), false) == Outcome::Edited
            }));
            assert_eq!(c.body.undo_steps(), MAX_UNDO_STEPS);
        }
        assert!(c.body_menu_action(MenuAction::Undo));
        assert_eq!(c.body.text(), format!("{before_words}one "));
        assert!(c.body_menu_action(MenuAction::Undo));
        assert_eq!(c.body.text(), before_words);
        assert!(c.body_menu_action(MenuAction::Redo));
        assert!(c.body_menu_action(MenuAction::Redo));
        assert_eq!(c.body.text(), format!("{before_words}one two"));
    }

    #[test]
    fn right_click_at_full_undo_history_preserves_the_first_word_and_autosaves_it() {
        // the legacy plain composer; the rich editor is the default now
        let _legacy = crate::compose::RichEditorScope::for_mode(false);
        use mdshared_ui::{keys::{KeyName, Mods}, textarea::{MAX_UNDO_STEPS, Outcome}};
        let doc = crate::rte::model::Doc { blocks: crate::rte::html::import("<p><b>Original</b> body </p>") };
        crate::rte::set_doc(doc);
        let mut c = Composer::new("Draft", "", &opening("", "", ""));
        c.body.set_caret(c.body.text().len());
        for _ in 0..MAX_UNDO_STEPS { assert!(c.insert_body_text("x")); }
        c.body_dirty = true;
        c.body.select_range(0.."Original".len());
        let target = c.writing_target();
        assert!(c.apply_writing(&target, "Edited"));
        assert_eq!(c.body.undo_steps(), MAX_UNDO_STEPS);
        let leading = c.body.text().to_string();
        c.body.set_caret(leading.len());
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let area = Area::new(Rect::new(0.0, 0.0, 400.0, 240.0), Face::Ui, 14.0, 1.0);
        let type_word = |c: &mut Composer, gfx: &mut mdshared_ui::gfx::Gfx, word: &str| {
            for ch in word.chars() {
                assert!(c.edit_body(|body| {
                    body.key_with_repeat(gfx, area, &KeyName::Char(ch), Mods::default(), Some(&ch.to_string()), false) == Outcome::Edited
                }));
            }
            c.body_dirty = true;
            c.sync_body();
        };
        type_word(&mut c, &mut gfx, "one");
        let first_word = c.body.open_undo_step().unwrap();
        let caret = c.body.caret_rect(&mut gfx, area).unwrap();
        let at = (caret.x + 4.0, caret.y + caret.h / 2.0);
        c.configure_body_menu(Some((&mut gfx, area, at)));
        c.body.secondary_press(&mut gfx, area, at);
        assert!(c.body.menu_open());
        c.body.close_menu();
        assert_eq!(c.body.open_undo_step(), None);
        assert_eq!(c.body.caret().0, c.body.text().len());
        type_word(&mut c, &mut gfx, "two");
        assert_ne!(c.body.open_undo_step(), Some(first_word));
        assert_eq!(c.body.text(), format!("{leading}onetwo"));
        assert!(c.edit_body(|body| {
            body.key_with_repeat(&mut gfx, area, &KeyName::Char('z'), Mods { ctrl: true, ..Mods::default() }, None, false) == Outcome::Edited
        }));
        c.body_dirty = true;
        assert_eq!(c.body.text(), format!("{leading}one"));
        c.sync_body();
        assert_eq!(crate::rte::to_text(), c.body.text());
        assert_eq!(compose::outgoing(&c.saved_form()).text, c.body.text());
        assert!(crate::rte::doc().blocks.iter().flat_map(|block| &block.runs).any(|run| run.marks.bold));
    }

    #[test]
    fn a_draft_with_an_inline_image_refuses_whole_draft_writing_but_accepts_a_passage_after_it() {
        use crate::rte::model::{Block, Doc, ImageData, Kind};
        let image = Block::new(Kind::Image(ImageData { cid: Some("writing-fixture@example.test".into()),
            blob_id: Some("image-fixture".into()), ..Default::default() }));
        crate::rte::set_doc(Doc { blocks: vec![Block::para("Before"), image.clone(), Block::para("After")] });
        let mut c = Composer::new("Draft", "", &opening("", "", ""));
        let whole = c.writing_target();
        assert!(whole.blocked.is_some_and(|reason| reason.contains("contains inline images")));
        assert!(!c.apply_writing(&whole, "This would lose a passage"));
        let before = c.body.text().to_string();
        let start = before.find("After").unwrap();
        c.body.select_range(start..before.len());
        let target = c.writing_target();
        assert_eq!(target.doc.selection, "After");
        assert!(c.apply_writing(&target, "Revised closing"));
        assert_eq!(crate::rte::doc().blocks[1], image);
        assert!(c.body.text().starts_with("Before\n") && c.body.text().ends_with("Revised closing"));
    }

    #[test]
    fn replacing_text_after_a_saved_and_reopened_image_copy_keeps_both_occurrences() {
        use serde_json::json;
        let _prefs = crate::settings::CacheScope::new();
        let draft = json!({
            "id":"original", "htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":"<p>Before</p><img src=\"cid:example@example.test\"><p>After image</p>"}},
            "attachments":[{"cid":"example@example.test","blobId":"picture","type":"image/png","size":42}]
        });
        let (opening, _) = compose::start_draft(&draft);
        let mut c = Composer::new_with_editor("Draft", "", &opening, false);
        let marker = c.images[0].marker.clone();
        let insert_at = c.body.text().find("After image").unwrap();
        assert!(c.replace_body_range(insert_at..insert_at, &format!("{marker}\n")));
        c.sync_body();
        let saved = compose::outgoing(&c.form());
        assert_eq!(saved.inline.len(), 1);
        assert_eq!(saved.html.as_ref().unwrap().matches("cid:example@example.test").count(), 2);
        let mut reopened = draft;
        reopened["id"] = json!("saved");
        reopened["bodyValues"]["h"]["value"] = json!(saved.html.unwrap());
        let (opening, _) = compose::start_draft(&reopened);
        let mut c = Composer::new_with_editor("Draft", "", &opening, false);
        assert_ne!(c.images[0].marker, c.images[1].marker);
        let start = c.body.text().find("After image").unwrap();
        c.body.select_range(start..c.body.text().len());
        let target = c.writing_target();
        assert!(c.apply_writing(&target, "After both images"));
        let saved = compose::outgoing(&c.form());
        assert_eq!(saved.inline.len(), 1);
        assert_eq!(saved.html.as_ref().unwrap().matches("cid:example@example.test").count(), 2);
        assert!(saved.text.ends_with("After both images"));
    }

    fn opening(to: &str, cc: &str, subject: &str) -> compose::Opening {
        compose::Opening { to: to.into(), cc: cc.into(), subject: subject.into(), ..Default::default() }
    }

    fn src() -> Sources {
        Sources {
            contacts: vec![("Ada Fernwood".into(), "ada@example.com".into()), ("Delia Marsh".into(), "delia@example.org".into())],
            groups: vec![],
            recent: vec![("".into(), "adam@other.test".into())],
            ..Default::default()
        }
    }

    #[test]
    fn the_form_carries_the_opening_and_is_plain() {
        crate::rte::set_doc(crate::rte::model::Doc::from_text("hello\n\n> quoted"));
        let c = Composer::new("Reply", "m1", &opening("ada@example.org", "", "Re: plans"));
        let f = c.form();
        assert_eq!((f.to.as_str(), f.subject.as_str(), f.plain), ("ada@example.org", "Re: plans", true));
        assert_eq!(c.body.text(), "hello\n\n> quoted");
        assert!(!c.show_cc);
        assert_eq!(c.of, "m1");
        assert_eq!(c.chips(Fld::To).len(), 1);
    }

    #[test]
    fn cc_shows_when_the_opening_has_one() {
        let _scope = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        let _rich = crate::compose::RichEditorScope::enabled();
        crate::rte::set_doc(crate::rte::model::Doc::default());
        let c = Composer::new("Reply all", "m1", &opening("a@example.org", "b@example.org", "Re: x"));
        assert!(c.format_editor().is_some(), "the rich body has its toolbar");
        assert!(c.show_cc);
        assert_eq!(c.shown_fields(), [Fld::To, Fld::Cc, Fld::Subject]);
        let stops = c.stops();
        assert!(!stops.contains(&Part::CcBcc));
        let subject = stops.iter().position(|p| *p == Part::Field(Fld::Subject)).unwrap();
        assert_eq!(&stops[subject..subject + 2], &[Part::Field(Fld::Subject), Part::Body]);
        // the toolbar's buttons follow the body
        assert!(matches!(stops[subject + 2], Part::Format(_)), "{stops:?}");
    }

    #[test]
    fn a_new_message_with_a_text_signature_keeps_the_toolbar_and_sends_the_signature_once() {
        use serde_json::json;
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let _rich = crate::compose::RichEditorScope::enabled();
        let o = compose::start(compose::ComposeKind::New, None, "robin@example.test", &[]);
        let mut c = Composer::new("New message", "", &o);
        assert!(c.format_editor().is_some());
        let (sender, _) = compose::set_identities("robin@example.test", "", &[json!({
            "id": "identity", "email": "robin@example.test", "textSignature": "Robin\nFernwood Ltd", "htmlSignature": ""
        })], &compose::ReplyFrom::default());
        // the identities arrive after the composer opened: the signature goes in, the toolbar stays
        assert!(compose::apply_signature(sender as i32));
        c.reload_body();
        c.from_index = sender;
        assert!(c.format_editor().is_some(), "the signature no longer takes the toolbar away");
        assert!(!compose::apply_signature(sender as i32), "inserted once");
        let rich = c.rich_body.as_mut().unwrap();
        rich.select(0..0);
        assert_eq!(rich.replace(0..0, "Hello"), true);
        rich.select(0..5);
        assert!(rich.apply_format(|e| e.toggle_mark(crate::rte::model::Mark::Bold)));
        c.body_dirty = true;
        c.sync_body();
        let doc = crate::rte::doc();
        assert_eq!(doc.blocks.iter().filter(|b| b.signature && b.text() == "Robin").count(), 1);
        let out = compose::outgoing(&c.form());
        let html = out.html.expect("formatted text goes out as HTML");
        assert!(html.contains("<strong>Hello</strong>") || html.contains("<b>Hello</b>"), "{html}");
        assert_eq!(html.matches("Fernwood Ltd").count(), 1, "{html}");
        assert_eq!(out.text.matches("Fernwood Ltd").count(), 1);
    }

    #[test]
    fn an_open_composer_keeps_its_mode_when_plain_text_only_changes() {
        if std::env::var_os("MDMAIL_RICH_COMPOSE").is_some() { return; }
        use serde_json::json;
        let _prefs = crate::settings::CacheScope::new();
        // rich at open, "Plain text only" turned on while writing
        crate::settings::set_pref("plainTextMode", json!(false));
        let o = compose::start(compose::ComposeKind::New, None, "robin@example.test", &[]);
        let mut c = Composer::new("New message", "", &o);
        assert!(c.rich_body_active());
        let rich = c.rich_body.as_mut().unwrap();
        assert!(rich.replace(0..0, "Hello"));
        rich.select(0..5);
        assert!(rich.apply_format(|e| e.toggle_mark(crate::rte::model::Mark::Bold)));
        c.body_dirty = true;
        crate::settings::set_pref("plainTextMode", json!(true));
        assert!(compose::rich_editor_enabled());
        assert!(c.format_editor().is_some());
        c.sync_body();
        assert!(compose::outgoing(&c.form()).html.is_some(), "the formatted draft keeps its HTML");
        compose::clear_recovery_mode();
        // plain at open, the setting turned off while writing
        let o = compose::start(compose::ComposeKind::New, None, "robin@example.test", &[]);
        let mut c = Composer::new("New message", "", &o);
        assert!(!c.rich_body_active());
        crate::settings::set_pref("plainTextMode", json!(false));
        assert!(!compose::rich_editor_enabled());
        assert!(c.format_editor().is_none());
        assert!(c.insert_body_text("Plain words"));
        c.body_dirty = true;
        c.sync_body();
        assert!(compose::outgoing(&c.form()).html.is_none(), "the plain message stays plain");
        compose::clear_recovery_mode();
        assert!(compose::rich_editor_enabled(), "the next composer follows the setting");
    }

    #[test]
    fn reopened_draft_body_edits_keep_cid_blobs_at_their_markers() {
        let _scope = crate::settings::CacheScope::new();
        let _legacy = compose::RichEditorScope::for_mode(false);
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        let message = serde_json::json!({
            "id": "draft", "subject": "Picture", "htmlBody": [{"partId":"h", "type":"text/html"}],
            "bodyValues": {"h":{"value":"<p>First</p><img src=\"cid:test@example.test\"><p>Last</p>"}},
            "attachments": [{"blobId":"image-blob", "type":"image/png", "cid":"test@example.test", "size":321}],
            "headers":[{"name":"Importance","value":" high "}]
        });
        assert!(compose::composer_draft(&message));
        assert_eq!(compose::draft_priority(&message), 1);
        for rich in ["<p><strong>Bold</strong></p>", "<p><a href='https://example.test'>Link</a></p>",
            "<p style='color:red'>Style</p>", "<style>p { color: red }</style><p>CSS</p>",
            "<ul><li>List</li></ul>", "<table><tr><td>Cell</td></tr></table>",
            "<h1>Heading</h1>", "<blockquote><h2>Quote</h2></blockquote>"] {
            let mut outside = message.clone();
            outside["bodyValues"]["h"]["value"] = serde_json::json!(format!("{rich}<img src=\"cid:test@example.test\">"));
            assert!(!compose::composer_draft(&outside), "{rich}");
        }
        let (opening, _) = compose::start_draft(&message);
        let mut c = Composer::new("Draft", "", &opening);
        assert!(c.body.text().contains('▧'));
        c.body.set_caret(0);
        assert!(c.body.insert("Edited\n"));
        c.body_dirty = true;
        c.sync_body();
        let sent = compose::outgoing(&c.form());
        assert_eq!(sent.inline[0].1.blob_id, "image-blob");
        assert_eq!(sent.inline[0].1.size, 321);
        let html = sent.html.unwrap();

        assert!(html.contains("Edited") && html.contains("cid:test@example.test") && html.contains("Last"));

        let marker = c.images[0].marker.clone();
        let at = c.body.text().find(&marker).unwrap();
        c.body.set_caret(at + marker.len());
        assert!(c.insert_body_text("After"));
        assert!(c.body.text().contains(&format!("{marker}\nAfter")));
        c.body.set_caret(at + marker.len());
        assert!(c.body.apply_menu(mdshared_ui::textarea::MenuAction::Undo));
        assert!(c.body.text().contains(&marker));
        c.body.set_caret(at + marker.len());
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let area = Area::new(Rect::new(0.0, 0.0, 400.0, 240.0), Face::Ui, 14.0, 1.0);
        c.body.set_caret(at + 3);
        assert!([at, at + marker.len()].contains(&c.body.caret().0));
        c.body.set_caret(at + marker.len());
        assert_eq!(c.body.key_with_repeat(&mut gfx, area, &mdshared_ui::keys::KeyName::Backspace, Default::default(), None, false), mdshared_ui::textarea::Outcome::Edited);
        c.body_dirty = true;
        c.sync_body();
        assert!(compose::outgoing(&c.form()).inline.is_empty());
        assert!(c.body.apply_menu(mdshared_ui::textarea::MenuAction::Undo));
        assert!(c.body.text().contains(&marker));
        assert!(c.body.insert(&format!("\n{marker}\n[Inline image 42]")));
        c.body_dirty = true;
        c.sync_body();
        let saved = compose::outgoing(&c.form());
        assert_eq!(saved.inline.len(), 1);
        assert!(saved.text.contains("[Inline image 42]") && !saved.text.contains(&marker));
        let html = saved.html.unwrap();
        assert!(html.contains("[Inline image 42]") && !html.contains(&marker));
        assert_eq!(html.matches("cid:test@example.test").count(), 2, "both markers refer to the same MIME part");

        let first = c.body.text().find(&marker).unwrap();
        assert!(c.replace_body_range(first..first + marker.len(), ""));
        assert_eq!(c.visible_images().count(), 1, "the other paragraph still has a copy");
        let last = c.body.text().find(&marker).unwrap();
        assert!(c.replace_body_range(last..last + marker.len(), ""));
        assert_eq!(c.visible_images().count(), 0);
        assert!(c.replace_body_range(first..first, &format!("{marker}\n")));
        assert_eq!(c.visible_images().count(), 1);
    }

    #[test]
    fn reloading_the_body_hides_old_spelling_until_the_new_check_arrives() {
        let _scope = crate::settings::CacheScope::new();
        crate::rte::set_doc(crate::rte::model::Doc::from_text("mispell"));
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        assert!(c.spelling.want(0));
        let mut checked = c.spelling.snapshot(c.body.text(), Default::default());
        checked.issues = vec![0..7].into();
        assert!(c.spelling.accept(checked.clone()));
        assert_eq!(c.spelling.issues(), &[0..7]);
        crate::rte::set_doc(crate::rte::model::Doc::from_text("correct"));
        c.reload_body();
        assert!(c.spelling.issues().is_empty());
        assert!(!c.spelling.accept(checked));
        assert!(c.spelling.want(0));
        assert!(!c.spelling.want(0));
    }

    #[test]
    fn the_body_reaches_compose_only_when_it_changed() {
        // the legacy plain composer; the rich editor is the default now
        let _legacy = crate::compose::RichEditorScope::for_mode(false);
        crate::rte::set_doc(crate::rte::model::Doc::from_text("first"));
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        c.body.set_text("second line\nthird");
        c.sync_body();
        // not marked dirty: compose still has the old text
        assert_eq!(crate::rte::to_text().trim_end(), "first");
        c.body_dirty = true;
        c.sync_body();
        assert_eq!(crate::rte::to_text().trim_end(), "second line\nthird");
        assert!(!c.body_dirty);
    }

    #[test]
    fn blank_until_something_is_typed() {
        crate::rte::set_doc(crate::rte::model::Doc::default());
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        assert!(c.is_blank());
        c.set_text(Fld::Subject, "Hello");
        assert!(!c.is_blank());
    }

    fn typed(c: &mut Composer, f: Fld, t: &str, s: &Sources) {
        c.fields[f as usize].0.field_mut().set_text(t);
        c.recip_edited(f, Some(s));
    }

    #[test]
    fn typing_suggests_and_a_pick_becomes_a_chip() {
        crate::rte::set_doc(crate::rte::model::Doc::default());
        let s = src();
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        typed(&mut c, Fld::To, "ad", &s);
        let list = c.sugg.as_ref().map(|x| x.list.len()).unwrap_or(0);
        assert_eq!(list, 2, "the contact and the recent address");
        assert_eq!(c.highlight(), 0);
        c.step_sugg(true);
        assert_eq!(c.highlight(), 1);
        c.step_sugg(true);
        assert_eq!(c.highlight(), 0, "wraps");
        assert!(c.take_sugg(0, Some(&s)));
        assert_eq!(c.input(Fld::To), "");
        assert_eq!(c.chips(Fld::To)[0].label, "Ada Fernwood");
        // already a chip: not offered again
        typed(&mut c, Fld::To, "ada", &s);
        let left: Vec<String> = c.sugg.as_ref().map(|x| x.list.iter().map(|y| y.email.clone()).collect()).unwrap_or_default();
        assert_eq!(left, vec!["adam@other.test".to_string()]);
    }

    #[test]
    fn a_comma_commits_and_backspace_selects_then_removes() {
        crate::rte::set_doc(crate::rte::model::Doc::default());
        let s = src();
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        typed(&mut c, Fld::To, "x@example.com,", &s);
        typed(&mut c, Fld::To, "y@example.com;", &s);
        assert_eq!(c.chips(Fld::To).len(), 2);
        assert!(c.backspace(Fld::To));
        assert!(c.chips(Fld::To)[1].selected);
        assert!(c.backspace(Fld::To));
        assert_eq!(c.chips(Fld::To).len(), 1);
        typed(&mut c, Fld::To, "a@b.com c@d.com", &s);
        assert_eq!(c.chips(Fld::To).len(), 3, "a pasted list");
    }

    #[test]
    fn typed_text_goes_out_committed_and_blur_keeps_partial_text() {
        crate::rte::set_doc(crate::rte::model::Doc::default());
        let s = src();
        let mut c = Composer::new("New message", "", &opening("ada@example.com", "", ""));
        typed(&mut c, Fld::To, "de", &s);
        assert_eq!(c.form().typed[0], "de");
        assert!(c.saved_form().to.contains("de"));
        c.blur(Fld::To);
        assert_eq!(c.input(Fld::To), "de", "partial text with suggestions open stays");
        typed(&mut c, Fld::To, "zed@example.net", &s);
        c.blur(Fld::To);
        assert_eq!(c.chips(Fld::To).len(), 2);
    }

    #[test]
    fn external_recipients_are_marked() {
        crate::rte::set_doc(crate::rte::model::Doc::default());
        let mut c = Composer::new("New message", "", &opening("a@example.com, b@other.test", "", ""));
        c.own_domains = vec!["example.com".into()];
        let ch = c.chips(Fld::To);
        assert!(!c.external(&ch[0]));
        assert!(c.external(&ch[1]));
    }

    #[test]
    fn the_bin_asks_twice_for_a_draft_with_something_in_it() {
        crate::rte::set_doc(crate::rte::model::Doc::default());
        let t0 = std::time::Instant::now();
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        assert!(c.arm_discard(t0), "blank: at once");
        c.set_text(Fld::Subject, "Hello");
        assert!(!c.arm_discard(t0));
        assert_eq!(c.note, DISCARD_NOTE);
        // a double click's second click is not the second press
        assert!(!c.arm_discard(t0 + std::time::Duration::from_millis(100)));
        assert!(c.arm_discard(t0 + std::time::Duration::from_secs(1)));
        assert!(c.note.is_empty());
        // the wait ran out: it asks again
        assert!(!c.arm_discard(t0));
        assert!(!c.arm_discard(t0 + DISCARD_ARM + std::time::Duration::from_millis(1)));
        // another action in between: it starts over
        assert!(c.disarm());
        assert!(c.note.is_empty());
        // the draft changed after the first press: the bin forgets it
        assert!(!c.arm_discard(t0));
        c.set_text(Fld::Subject, "Hello again");
        assert!(c.check_armed());
        assert!(c.discard_armed.is_none());
    }

    #[test]
    fn send_warning_kinds_have_their_own_preferences_and_safe_defaults() {
        let w = SendWarn::from_check(compose::SendWarning::Subject, None);
        assert_eq!((w.kind, w.kind.key()), (WarnKind::Subject, "emptySubjectWarningEnabled"));
        let w = SendWarn::from_check(compose::SendWarning::Confirm, None);
        assert_eq!(w.kind, WarnKind::Confirm);
        let mut w = SendWarn::from_check(compose::SendWarning::Attachment, None);
        assert_eq!(w.focus, Part::WarnBack, "the default button is the safe one");
        w.step(true);
        assert_eq!(w.focus, Part::WarnSend);
        w.step(true);
        assert_eq!(w.focus, Part::WarnDont);
        w.step(false);
        assert_eq!(w.focus, Part::WarnSend);
        // v31-xacct: the original's attachments were not copied: asked each time, no check to
        // turn it off, Back to editing first
        let mut w = SendWarn::missing("Not copied: plan.pdf: no connection", None);
        assert_eq!((w.kind, w.kind.key(), w.kind.check_label(), w.focus), (WarnKind::Missing, "", "", Part::WarnBack));
        assert_eq!(w.heading(), "Send without the attachments?");
        w.step(true);
        assert_eq!(w.focus, Part::WarnSend);
        w.step(true);
        assert_eq!(w.focus, Part::WarnBack, "no check to stop on");
    }

    #[test]
    fn the_override_takes_one_address() {
        crate::rte::set_doc(crate::rte::model::Doc::default());
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        c.open_override();
        let ov = c.over.as_mut().unwrap();
        ov[0].0.field_mut().set_text("Robin");
        ov[1].0.field_mut().set_text("not an address");
        assert!(!c.commit_override());
        assert!(c.over_error.is_some());
        for bad in ["a@example.org, b@example.org", "a@example.org,", "a@example.org;"] {
            c.over.as_mut().unwrap()[1].0.field_mut().set_text(bad);
            assert!(!c.commit_override(), "{bad}");
        }
        c.over.as_mut().unwrap()[1].0.field_mut().set_text("robin@example.org");
        assert!(c.commit_override());
        assert_eq!(c.from_override, Some(("Robin".into(), "robin@example.org".into())));
        // the name from the address when Name is empty, and the address alone kept
        c.open_override();
        c.over.as_mut().unwrap()[0].0.field_mut().set_text("");
        c.over.as_mut().unwrap()[1].0.field_mut().set_text("Robin Work <robin@work.example.org>");
        assert!(c.commit_override());
        assert_eq!(c.from_override, Some(("Robin Work".into(), "robin@work.example.org".into())));
        assert!(c.over.is_none() && c.from_chosen);
    }

    #[test]
    fn find_counts_matches() {
        crate::rte::set_doc(crate::rte::model::Doc::from_text("one two one three one"));
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        c.open_find();
        assert_eq!(c.find_label(), "");
        c.find.as_mut().unwrap().0.field_mut().set_text("one");
        c.find_edited();
        assert_eq!(c.find_label(), "1 of 3");
        c.find_step(true);
        assert_eq!(c.find_label(), "2 of 3");
        c.find.as_mut().unwrap().0.field_mut().set_text("zzz");
        c.find_edited();
        assert_eq!(c.find_label(), "No results");
        c.close_find();
        assert!(c.find.is_none());
    }

    /// A composer whose Send raised the empty-subject warning, laid out as a frame draws it:
    /// the form's Send and Close under the dialog, the dialog's three parts over it.
    fn warned() -> Composer {
        crate::rte::set_doc(crate::rte::model::Doc::default());
        let mut c = Composer::new("New message", "", &opening("ivo@example.com", "", "Plans"));
        c.warn = Some(SendWarn::from_check(compose::SendWarning::Subject, None));
        c.parts.push((Part::Close, Rect::new(900.0, 60.0, 32.0, 32.0)));
        c.parts.push((Part::Send, Rect::new(300.0, 700.0, 96.0, 32.0)));
        c.parts.push((Part::WarnDont, Rect::new(380.0, 400.0, 300.0, 32.0)));
        c.parts.push((Part::WarnBack, Rect::new(520.0, 470.0, 130.0, 32.0)));
        c.parts.push((Part::WarnSend, Rect::new(660.0, 470.0, 120.0, 32.0)));
        assert!(modal_open(&c));
        c
    }

    fn key(name: mdshared_ui::keys::KeyName, ctrl: bool) -> mdshared_ui::host::Event {
        let mods = mdshared_ui::keys::Mods { ctrl, ..Default::default() };
        mdshared_ui::host::Event::Key(mdshared_ui::host::KeyPress { name: Some(name), mods, text: None, repeat: false })
    }

    #[test]
    fn the_send_warning_takes_every_key_wherever_the_keyboard_was() {
        use mdshared_ui::keys::KeyName;
        // the keyboard was in the list (or the rail, the title row) when the dialog came: the
        // window hands every key to the dialog first, and the composer's focus plays no part
        let mut c = warned();
        // Delete and `e` (the list's delete and archive) are nothing: no part acts, none leaks
        assert_eq!(c.warn_event(&key(KeyName::Delete, false)), WarnDo::Take(false));
        assert_eq!(c.warn_event(&key(KeyName::Char('e'), false)), WarnDo::Take(false));
        assert_eq!(c.warn_event(&key(KeyName::Char('g'), false)), WarnDo::Take(false));
        assert_eq!(c.warn_event(&key(KeyName::Char('i'), false)), WarnDo::Take(false));
        // Ctrl+Enter (the composer's send, from anywhere) never sends past the dialog
        assert_eq!(c.warn_event(&key(KeyName::Enter, true)), WarnDo::Take(false));
        assert!(c.warn.is_some());
        // Escape is Back to editing
        assert_eq!(c.warn_event(&key(KeyName::Escape, false)), WarnDo::Act(Part::WarnBack));
        // Enter presses the focused button: Back to editing at first (an Enter meant for the list
        // does not send), Send anyway only where Tab took it
        let mut c = warned();
        assert_eq!(c.warn_event(&key(KeyName::Enter, false)), WarnDo::Act(Part::WarnBack));
        assert_eq!(c.warn_event(&key(KeyName::Space, false)), WarnDo::Act(Part::WarnBack));
        assert_eq!(c.warn_event(&key(KeyName::Tab, false)), WarnDo::Take(true));
        assert_eq!(c.warn.as_ref().unwrap().focus, Part::WarnSend);
        assert_eq!(c.warn_event(&key(KeyName::Enter, false)), WarnDo::Act(Part::WarnSend));
        assert_eq!(c.warn_event(&key(KeyName::Tab, false)), WarnDo::Take(true));
        assert_eq!(c.warn.as_ref().unwrap().focus, Part::WarnDont);
        assert_eq!(c.warn_event(&key(KeyName::Enter, false)), WarnDo::Act(Part::WarnDont));
        assert_eq!(c.warn_event(&key(KeyName::Tab, false)), WarnDo::Take(true));
        assert_eq!(c.warn.as_ref().unwrap().focus, Part::WarnBack, "Tab cycles the three");
        // a held Enter repeating does not send
        let held = mdshared_ui::host::Event::Key(mdshared_ui::host::KeyPress { name: Some(KeyName::Enter), mods: Default::default(), text: None, repeat: true });
        assert_eq!(c.warn_event(&held), WarnDo::Take(false));
        // typed text goes nowhere either
        assert_eq!(c.warn_event(&mdshared_ui::host::Event::Text("e".into())), WarnDo::Take(false));
    }

    #[test]
    fn the_send_warning_takes_every_press_and_only_its_own_parts_act() {
        use mdshared_ui::host::{Button, Event};
        let mut c = warned();
        let click = |c: &mut Composer, x: f32, y: f32| {
            let a = c.warn_event(&Event::Press { x, y, button: Button::Left, clicks: 1 });
            let b = c.warn_event(&Event::Release { x, y, button: Button::Left });
            (a, b)
        };
        // a click on the list (beside the composer), the sidebar, the rail, the title row's search
        for (x, y) in [(150.0, 300.0), (40.0, 200.0), (10.0, 100.0), (500.0, 12.0)] {
            assert_eq!(click(&mut c, x, y), (WarnDo::Take(false), WarnDo::Take(false)), "{x},{y}");
        }
        // the composer's own Send and Close under the dialog do nothing either
        assert_eq!(click(&mut c, 310.0, 710.0), (WarnDo::Take(false), WarnDo::Take(false)));
        assert_eq!(click(&mut c, 910.0, 70.0), (WarnDo::Take(false), WarnDo::Take(false)));
        // a right press (the list's context menu) and the wheel are the dialog's too
        assert_eq!(c.warn_event(&Event::Press { x: 150.0, y: 300.0, button: Button::Right, clicks: 1 }), WarnDo::Take(false));
        assert_eq!(c.warn_event(&Event::Wheel { dx: 0.0, dy: -48.0, precise: false }), WarnDo::Take(false));
        // a press on Send anyway let go elsewhere is not a click
        c.warn_event(&Event::Press { x: 670.0, y: 480.0, button: Button::Left, clicks: 1 });
        assert_eq!(c.warn_event(&Event::Release { x: 150.0, y: 300.0, button: Button::Left }), WarnDo::Take(false));
        assert!(c.warn.is_some());
        // its own parts do act
        assert_eq!(click(&mut c, 400.0, 410.0).1, WarnDo::Act(Part::WarnDont));
        assert_eq!(click(&mut c, 530.0, 480.0).1, WarnDo::Act(Part::WarnBack));
        assert_eq!(click(&mut c, 670.0, 480.0).1, WarnDo::Act(Part::WarnSend));
        // what is the window's own still is
        assert_eq!(c.warn_event(&Event::CloseRequested), WarnDo::Window);
        assert_eq!(c.warn_event(&Event::Resize { w: 1200.0, h: 800.0 }), WarnDo::Window);
        // with the dialog gone nothing is the dialog's
        c.warn = None;
        assert_eq!(c.warn_event(&Event::Press { x: 150.0, y: 300.0, button: Button::Left, clicks: 1 }), WarnDo::Window);
    }

    #[test]
    fn a_double_click_does_not_send_past_a_second_warning() {
        use mdshared_ui::host::{Button, Event};
        let mut c = warned();
        // the second press of a double click on Send anyway starts nothing, so its release acts on nothing
        c.warn_event(&Event::Press { x: 670.0, y: 480.0, button: Button::Left, clicks: 2 });
        assert_eq!(c.warn_event(&Event::Release { x: 670.0, y: 480.0, button: Button::Left }), WarnDo::Take(false));
        c.warn_event(&Event::Press { x: 670.0, y: 480.0, button: Button::Left, clicks: 1 });
        assert_eq!(c.warn_event(&Event::Release { x: 670.0, y: 480.0, button: Button::Left }), WarnDo::Act(Part::WarnSend));
    }

    #[test]
    fn the_arrows_never_reach_send_anyway() {
        use mdshared_ui::keys::KeyName;
        for name in [KeyName::Right, KeyName::Down, KeyName::Left, KeyName::Up] {
            let mut c = warned();
            assert_eq!(c.warn_event(&key(name, false)), WarnDo::Take(true));
            assert_eq!(c.warn.as_ref().unwrap().focus, Part::WarnBack);
            assert_eq!(c.warn_event(&key(KeyName::Enter, false)), WarnDo::Act(Part::WarnBack));
        }
    }

    // ---------------- the folded quote (v24-quote) ----------------

    fn reply_msg() -> serde_json::Value {
        serde_json::json!({"id": "m1", "subject": "Plans", "from": [{"name": "Ada", "email": "ada@example.org"}],
            "to": [{"email": "me@example.com"}], "receivedAt": "2026-03-02T09:00:00Z", "messageId": ["a@x"],
            "htmlBody": [{"partId": "1"}], "textBody": [{"partId": "2"}],
            "bodyValues": {"1": {"value": "<p>Lunch at <b>one</b>?</p><blockquote>older</blockquote>"}, "2": {"value": "Lunch at one?\n> older"}}})
    }

    fn opened_reply(m: &serde_json::Value) -> Composer {
        let o = compose::start(compose::ComposeKind::Reply, Some(m), "me@example.com", &["me@example.com".to_string()]);
        Composer::new("Reply", "m1", &o)
    }

    /// The body menu's "Reply quoting selection": the reply quotes that text alone, shown open;
    /// a forward, or the next reply, quotes as before.
    #[test]
    fn a_reply_can_quote_only_the_selection() {
        let m = reply_msg();
        compose::quote_only_next(Some("Lunch at
"));
        let _ = compose::start(compose::ComposeKind::Reply, Some(&m), "me@example.com", &["me@example.com".to_string()]);
        let quoted = crate::rte::doc().blocks.into_iter().find_map(|b| match b.kind { crate::rte::model::Kind::Quoted { html, text, open, .. } => Some((html, text, open)), _ => None });
        assert_eq!(quoted, Some(("<div>Lunch at</div>".to_string(), "Lunch at".to_string(), true)));
        // taken: the next reply quotes the whole message, folded
        let _ = compose::start(compose::ComposeKind::Reply, Some(&m), "me@example.com", &[]);
        let quoted = crate::rte::doc().blocks.into_iter().find_map(|b| match b.kind { crate::rte::model::Kind::Quoted { text, open, .. } => Some((text, open)), _ => None });
        assert!(quoted.as_ref().is_some_and(|(t, open)| t.contains("older") && !open), "{quoted:?}");
        // a forward never takes it
        compose::quote_only_next(Some("Lunch"));
        let _ = compose::start(compose::ComposeKind::Forward, Some(&m), "me@example.com", &[]);
        let quoted = crate::rte::doc().blocks.into_iter().find_map(|b| match b.kind { crate::rte::model::Kind::Quoted { text, .. } => Some(text), _ => None });
        assert!(quoted.is_some_and(|t| t.contains("older")));
        compose::quote_only_next(None);
    }

    fn type_body(c: &mut Composer, text: &str) {
        c.body.set_text(text);
        c.body_dirty = true;
        c.track_quote();
    }

    fn sent(c: &mut Composer) -> crate::jmap::Outgoing {
        c.sync_body();
        compose::outgoing(&c.form())
    }

    fn inline_head() -> InlineHead { InlineHead { name: "Ada".into(), preview: "Lunch at one?".into(), when: "02 Mar 09:00".into() } }

    #[test]
    fn an_inline_reply_sends_the_message_the_full_composer_sends() {
        for kind in [compose::ComposeKind::Reply, compose::ComposeKind::ReplyAll, compose::ComposeKind::Forward] {
            let mut m = reply_msg();
            m["references"] = serde_json::json!(["r0@x"]);
            m["cc"] = serde_json::json!([{"name": "Basil", "email": "basil@example.org"}]);
            let go = |inline: bool, pop: bool| {
                let o = compose::start(kind, Some(&m), "me@example.com", &["me@example.com".to_string()]);
                let mut c = Composer::new("Reply", "m1", &o);
                if inline { c.inline = Some(inline_head()); }
                type_body(&mut c, "Sounds good.");
                if pop { c.pop_out(); assert!(c.inline.is_none()); }
                let mut o = sent(&mut c);
                // the same `form` too: what the checks and the draft see
                let f = c.form();
                o.hold_seconds = 0;
                (o, f)
            };
            let (full, ff) = go(false, false);
            let (inl, fi) = go(true, false);
            let (popped, _) = go(true, true);
            for (name, o) in [("inline", &inl), ("popped out", &popped)] {
                assert_eq!((&o.to, &o.cc, &o.bcc, &o.subject), (&full.to, &full.cc, &full.bcc, &full.subject), "{kind:?} {name}: recipients and subject");
                assert_eq!((&o.in_reply_to, &o.references, &o.answering, o.forwarding), (&full.in_reply_to, &full.references, &full.answering, full.forwarding), "{kind:?} {name}: threading");
                assert_eq!((&o.text, &o.html), (&full.text, &full.html), "{kind:?} {name}: the body with its quote");
                assert_eq!((o.priority, o.read_receipt, o.attachments.len()), (full.priority, full.read_receipt, full.attachments.len()));
            }
            assert_eq!(ff, fi, "{kind:?}: the form is the same");
            if kind != compose::ComposeKind::Forward { assert_eq!(inl.in_reply_to, vec!["a@x".to_string()]); assert_eq!(inl.references, vec!["r0@x".to_string(), "a@x".to_string()]); }
        }
    }

    #[test]
    fn an_inline_reply_keeps_plain_text_mode_and_the_send_checks() {
        let _scope = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(true));
        let mut c = opened_reply(&reply_msg());
        c.inline = Some(inline_head());
        type_body(&mut c, "Thanks");
        let o = sent(&mut c);
        assert!(o.html.is_none(), "plainTextMode sends text only, inline too");
        assert!(o.text.contains("Thanks") && o.text.contains("> older"));
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        // Both an inline reply and a full composer offer Pop out right after Close in tab order
        // where separate compose windows are supported (Windows); elsewhere Pop out is omitted.
        // Once popped out into its own window, the window title row owns Close and Pop out / Put back.
        if popout_supported() {
            assert_eq!(c.stops()[..2], [Part::Close, Part::PopOut]);
            assert_eq!(opened_reply(&reply_msg()).stops()[..2], [Part::Close, Part::PopOut]);
        } else {
            assert_eq!(c.stops()[0], Part::Close);
            assert!(!c.stops().contains(&Part::PopOut));
            assert!(!opened_reply(&reply_msg()).stops().contains(&Part::PopOut));
        }
        assert!(!c.stops_for(true).contains(&Part::PopOut));
        assert!(!c.stops_for(true).contains(&Part::Close));
    }

    /// "Request read receipts by default" and "Request delivery notifications by default" start the
    /// composer's two Options ticked (Bulwark `requestDsn` state starts as the default); either can be
    /// unticked for one message, and what is ticked goes out with the message and is an edit worth saving.
    #[test]
    fn the_receipt_and_delivery_notification_defaults_start_the_options_and_can_be_unticked() {
        let _scope = crate::settings::CacheScope::new();
        let fresh = || Composer::new("New", "", &compose::Opening::default());
        let c = fresh();
        assert!(!c.read_receipt && !c.request_dsn);
        assert!(!c.form().read_receipt && !c.form().request_dsn);
        crate::settings::set_pref("requestDsnDefault", serde_json::json!(true));
        let mut c = fresh();
        assert!(c.request_dsn && !c.read_receipt);
        assert!(compose::outgoing(&c.form()).request_dsn, "a ticked delivery notification goes out");
        // unticked for this message: the default does not come back at send time
        c.request_dsn = false;
        assert!(!compose::outgoing(&c.form()).request_dsn);
        crate::settings::set_pref("requestReadReceiptDefault", serde_json::json!(true));
        let mut c = fresh();
        assert!(c.read_receipt && c.request_dsn);
        c.read_receipt = false;
        assert!(!compose::outgoing(&c.form()).read_receipt);
        // ticking one is an edit
        let before = compose::content_key(&c.form());
        c.request_dsn = !c.request_dsn;
        assert_ne!(before, compose::content_key(&c.form()));
        let before = compose::content_key(&c.form());
        c.read_receipt = !c.read_receipt;
        assert_ne!(before, compose::content_key(&c.form()));
        // the Options button is a stop of its own, right after Priority
        let stops = c.stops();
        let at = stops.iter().position(|p| *p == Part::Priority).unwrap();
        assert_eq!(stops[at + 1], Part::Options);
    }

    #[test]
    fn priority_goes_out_as_x_priority_and_importance_and_normal_as_nothing() {
        let mut c = opened_reply(&reply_msg());
        let ident = serde_json::json!({"id": "i1", "email": "me@example.com"});
        let headers = |c: &mut Composer| {
            let o = sent(c);
            let e = crate::jmap::build_email_object(&o, &ident, "mb", false, "me@example.com").unwrap();
            (e["header:X-Priority:asText"].clone(), e["header:Importance:asText"].clone())
        };
        assert_eq!(headers(&mut c), (serde_json::Value::Null, serde_json::Value::Null));
        c.cycle_priority();
        assert_eq!((c.priority, c.priority_label()), (1, "High"));
        assert_eq!(headers(&mut c), (serde_json::json!("1 (Highest)"), serde_json::json!("high")));
        c.cycle_priority();
        assert_eq!((c.priority, c.priority_label()), (-1, "Low"));
        assert_eq!(headers(&mut c), (serde_json::json!("5 (Lowest)"), serde_json::json!("low")));
        c.cycle_priority();
        assert_eq!(c.priority, 0);
        // a priority change alone is an edit worth saving
        let before = compose::content_key(&c.form());
        c.cycle_priority();
        assert_ne!(before, compose::content_key(&c.form()));
        assert_ne!(compose::cheap_key(&c.form()), { c.cycle_priority(); compose::cheap_key(&c.form()) });
    }

    #[test]
    fn the_people_a_reply_answers_are_plain_chips_and_an_added_outsider_is_marked() {
        let mut c = Composer::new("Reply", "m1", &opening("Ada <ada@elsewhere.test>", "", "Re: Hi"));
        c.own_domains = vec!["example.com".into()];
        let chip = |c: &Composer, i: usize| c.chips(Fld::To)[i].clone();
        assert!(c.external(&chip(&c, 0)), "marked until the reply says whom it answers");
        c.quiet = vec!["ada@elsewhere.test".into()];
        assert!(!c.external(&chip(&c, 0)));
        c.recip[0] = crate::chips::commit(&c.recip[0], "Ivo <ivo@elsewhere.test>");
        assert!(c.external(&chip(&c, 1)), "someone the user added is still marked");
    }

    #[test]
    fn a_reply_starts_with_the_quote_folded_and_sends_all_of_it() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
        let mut c = opened_reply(&reply_msg());
        assert!(c.quote_pill() && !c.quote.as_ref().unwrap().open);
        // only the blank line above the attribution is in the text area until the user types
        assert_eq!(c.body.text(), "\n");
        type_body(&mut c, "Sounds good.");
        let o = sent(&mut c);
        let h = o.html.clone().expect("a reply with its original goes out as text and HTML");
        // HTML: the user's text, the attribution, the original in a cite blockquote with its own nesting
        assert!(h.find("Sounds good.").unwrap() < h.find("wrote:").unwrap(), "{h}");
        assert!(h.contains("<blockquote class=\"gmail_quote\" type=\"cite\""), "{h}");
        assert!(h.contains("<p>Lunch at <b>one</b>?</p><blockquote>older</blockquote>"), "{h}");
        // text: the attribution and "> " lines, the original's own quoted line "> > "
        assert!(o.text.starts_with("Sounds good.\nOn "), "{}", o.text);
        assert!(o.text.contains(", Ada <ada@example.org> wrote:\n> Lunch at one?\n> > older"), "{}", o.text);
        // folded or not, the same message goes out
        c.toggle_quote();
        assert!(c.quote.as_ref().unwrap().open && c.body.text().contains("> Lunch at one?"));
        let o2 = sent(&mut c);
        assert_eq!((o2.html.as_deref().map(crate::rte::html::without_marks), &o2.text), (Some(crate::rte::html::without_marks(&h)), &o.text));
        assert_ne!(o2.html.as_deref(), Some(h.as_str()), "a saved draft remembers that the quote is open");
    }

    #[test]
    fn expand_edit_send_uses_the_edit_and_collapsing_keeps_it() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
        let mut c = opened_reply(&reply_msg());
        type_body(&mut c, "Hi");
        c.toggle_quote();
        // a line of the quote is replaced by a deeper one
        let t = c.body.text().replace("> Lunch at one?\n", "> > > deep\n");
        type_body(&mut c, &t);
        let o = sent(&mut c);
        let h = o.html.clone().unwrap();
        assert!(!h.contains("Lunch at one?"), "the edited quote is sent, not the original: {h}");
        assert_eq!(h.matches("<blockquote class=\"gmail_quote\" type=\"cite\"").count(), 3, "nesting kept: {h}");
        assert!(o.text.contains("> > > deep"), "{}", o.text);
        // collapse again: the edit is what stays folded
        c.toggle_quote();
        assert_eq!(c.body.text(), "Hi");
        let o2 = sent(&mut c);
        assert_eq!((&o2.text, o2.html.as_deref().map(crate::rte::html::without_marks)), (&o.text, Some(crate::rte::html::without_marks(&h))));
        // and a change of the user's text lands above the quote
        type_body(&mut c, "Hi there");
        assert!(sent(&mut c).text.starts_with("Hi there\nOn "));
    }

    #[test]
    fn a_draft_keeps_the_quote_and_whether_it_was_open() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
        for open in [false, true] {
            let mut c = opened_reply(&reply_msg());
            type_body(&mut c, "Hi");
            if open { c.toggle_quote(); }
            let o = sent(&mut c);
            // the server hands the saved HTML back as the draft's body
            let m = serde_json::json!({"id": "D1", "subject": "Re: Plans", "htmlBody": [{"partId": "1", "type": "text/html"}],
                "bodyValues": {"1": {"value": o.html.clone().unwrap()}}});
            assert!(compose::composer_draft(&m), "the composer opens its own reply draft");
            let (od, _) = compose::start_draft(&m);
            let mut c2 = Composer::new("Draft", "", &od);
            assert_eq!(c2.quote.as_ref().expect("the quote is lifted out of the draft").open, open);
            assert_eq!(c2.body.text().contains("> Lunch at one?"), open);
            let o2 = sent(&mut c2);
            assert!(o2.html.unwrap().contains("<p>Lunch at <b>one</b>?</p><blockquote>older</blockquote>"));
            assert!(o2.text.contains("> > older") && o2.text.starts_with("Hi\nOn "), "{}", o2.text);
        }
    }

    #[test]
    fn a_forward_is_open_with_its_header_block_and_keeps_the_original_html() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
        let m = reply_msg();
        let o = compose::start(compose::ComposeKind::Forward, Some(&m), "me@example.com", &[]);
        let mut c = Composer::new("Forward", "m1", &o);
        assert!(!c.quote_pill(), "a forward is not folded");
        assert!(c.body.text().contains("---------- Forwarded message ----------\nFrom: Ada <ada@example.org>"), "{}", c.body.text());
        let out = sent(&mut c);
        assert!(out.html.unwrap().contains("<p>Lunch at <b>one</b>?</p><blockquote>older</blockquote>"));
        assert!(out.text.contains("Forwarded message"));
    }

    #[test]
    fn an_edit_outside_the_predicted_selection_tracks_the_actual_quote_span() {
        let m = reply_msg();
        let o = compose::start(compose::ComposeKind::Forward, Some(&m), "me@example.com", &[]);
        let mut c = Composer::new("Forward", "m1", &o);
        let mut expected = c.quote.clone().unwrap();
        let edit = c.body_replacement(0..0);
        let original = c.body.text();
        c.body.set_text(&format!("{original}\nA new paragraph"));
        expected.track(c.body.text());
        c.track_replacement(edit, "\nA new paragraph");
        assert_eq!(c.quote.as_ref().unwrap().span(c.body.text()), expected.span(c.body.text()));
    }

    #[test]
    fn the_quotes_images_go_while_the_quote_stays_and_not_when_it_is_deleted() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
        let mut m = reply_msg();
        m["__cidBodyValues"] = serde_json::json!({"1": "<p>pic</p><img src=\"cid:q@example.test\">"});
        m["attachments"] = serde_json::json!([{"cid": "<q@example.test>", "blobId": "BQ", "type": "image/png", "name": "q.png", "size": 3, "disposition": "inline"}]);
        let mut c = opened_reply(&m);
        assert_eq!(sent(&mut c).inline.len(), 1, "kept while folded");
        c.toggle_quote();
        assert_eq!(sent(&mut c).inline.len(), 1, "kept while open");
        // every quote line deleted: the quote is gone, and its image with it
        let t = c.body.text().lines().filter(|l| !l.starts_with('>')).collect::<Vec<_>>().join("\n");
        type_body(&mut c, &t);
        let o = sent(&mut c);
        assert!(o.inline.is_empty());
        assert!(o.html.is_none_or(|h| !h.contains("cid:q@example.test")));
    }

    #[test]
    fn the_pill_is_in_the_tab_order_after_the_body_and_only_for_a_reply() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
        let c = opened_reply(&reply_msg());
        let order = c.stops();
        let b = order.iter().position(|p| *p == Part::Body).unwrap();
        assert_eq!(order[b + 1], Part::Quote);
        assert_eq!(c.quote_tip(), "Show trimmed content");
        crate::rte::set_doc(crate::rte::model::Doc::default());
        let plain = Composer::new("New message", "", &opening("", "", ""));
        assert!(!plain.stops().contains(&Part::Quote));
    }

    fn rich_prefs() -> (compose::RichEditorScope, crate::settings::CacheScope) {
        let rich = compose::RichEditorScope::enabled();
        let prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(false));
        compose::reset();
        (rich, prefs)
    }

    fn type_at(c: &mut Composer, at: usize, text: &str) {
        let rich = c.rich_body.as_mut().unwrap();
        assert!(rich.replace(at..at, text));
        rich.select(at + text.len()..at + text.len());
        c.sync_rich_preview();
        c.body_dirty = true;
    }

    fn bold_reply_text(c: &mut Composer, text: &str) {
        type_at(c, 0, text);
        c.rich_body.as_mut().unwrap().select(0..text.len());
        assert!(c.apply_format(Format::Mark(crate::rte::model::Mark::Bold)));
    }

    #[test]
    fn a_rich_reply_has_the_toolbar_and_sends_text_then_one_quote_folded_or_open() {
        let _scopes = rich_prefs();
        let mut c = opened_reply(&reply_msg());
        assert!(c.rich_body_active() && c.format_allowed(), "a reply gets the formatting toolbar");
        assert!(c.quote_pill() && !c.quote.as_ref().unwrap().open);
        assert!(c.body.text().starts_with("\n\nOn "), "the quote is one block behind the caret paragraph and the blank one: {:?}", c.body.text());
        bold_reply_text(&mut c, "Sounds good.");
        let o = sent(&mut c);
        let h = o.html.clone().unwrap();
        assert!(h.contains("<strong>Sounds good.</strong>") || h.contains("<b>Sounds good.</b>"), "{h}");
        assert!(h.find("Sounds good.").unwrap() < h.find("wrote:").unwrap(), "{h}");
        assert_eq!(h.matches("<p>Lunch at <b>one</b>?</p><blockquote>older</blockquote>").count(), 1, "{h}");
        assert_eq!(h.matches("wrote:").count(), 1, "{h}");
        assert!(o.text.starts_with("Sounds good.\n\nOn ") && o.text.contains("> Lunch at one?\n> > older"), "{}", o.text);
        // the pill opens the quote under the text: the same message goes out, still formatted
        c.toggle_quote();
        assert!(c.quote.as_ref().unwrap().open && c.rich_body_active());
        assert_eq!(c.quote_tip(), "Hide trimmed content");
        let o2 = sent(&mut c);
        assert_eq!(crate::rte::html::without_marks(o2.html.as_deref().unwrap()), crate::rte::html::without_marks(&h));
        assert_eq!(o2.text, o.text);
        c.toggle_quote();
        assert!(!c.quote.as_ref().unwrap().open);
        // Undo takes the bold off; the quote stays
        assert!(c.undo_body());
        c.body_dirty = true;
        let o3 = sent(&mut c);
        let h3 = o3.html.unwrap();
        assert!(!h3.contains("<strong>Sounds") && !h3.contains("<b>Sounds"), "{h3}");
        assert_eq!(h3.matches("<blockquote>older</blockquote>").count(), 1, "{h3}");
    }

    #[test]
    fn a_rich_reply_draft_reopens_with_the_toolbar_and_its_quote() {
        for open in [false, true] {
            let _scopes = rich_prefs();
            let mut c = opened_reply(&reply_msg());
            bold_reply_text(&mut c, "Hi");
            if open { c.toggle_quote(); }
            c.sync_body();
            let saved = compose::outgoing(&c.saved_form());
            let m = serde_json::json!({"id": "D1", "subject": "Re: Plans", "keywords": {"$draft": true},
                "htmlBody": [{"partId": "1", "type": "text/html"}], "bodyValues": {"1": {"value": saved.html.clone().unwrap()}}});
            let (od, _) = compose::start_draft(&m);
            let mut c2 = Composer::new("Draft", "", &od);
            assert!(c2.rich_body_active(), "the reopened reply has the toolbar");
            assert_eq!(c2.quote.as_ref().expect("the quote is kept").open, open);
            assert!(c2.body.text().starts_with("Hi\n"), "{:?}", c2.body.text());
            type_at(&mut c2, 2, " there");
            let o2 = sent(&mut c2);
            let h = o2.html.unwrap();
            assert_eq!(h.matches("<blockquote>older</blockquote>").count(), 1, "{h}");
            assert_eq!(h.matches("wrote:").count(), 1, "{h}");
            assert!(o2.text.starts_with("Hi there\n\nOn "), "{}", o2.text);
        }
    }

    #[test]
    fn rich_reply_and_forward_drafts_with_code_and_a_cid_picture_pass_the_reopen_gate() {
        use serde_json::json;
        let _scopes = rich_prefs();
        let from = "me@example.com";
        let code = "fn main() {\n    println!(\"hello\");\n}";
        for (kind, title, cite, open) in [
            (compose::ComposeKind::Reply, "Reply", true, false),
            (compose::ComposeKind::Reply, "Reply", true, true),
            (compose::ComposeKind::Forward, "Forward", false, true),
        ] {
            let opening = compose::start(kind, Some(&reply_msg()), from, &[]);
            let mut c = Composer::new(title, "m1", &opening);
            if cite && open { c.toggle_quote(); }
            let mut image = crate::rte::clipboard_image(arboard::ImageData {
                width: 1, height: 1, bytes: vec![20, 40, 80, 255].into(),
            }).unwrap();
            image.blob_id = Some("uploaded-picture".into());
            let cid = image.cid.clone().unwrap();
            assert!(c.format_edit(|editor| {
                editor.set_block(Kind::Code);
                editor.insert_text(code);
                editor.enter(false);
                editor.enter(false);
                editor.insert_image(image);
            }));
            c.sync_body();
            let saved = compose::outgoing(&c.saved_form());
            let mut message = crate::jmap::build_email_object(&saved, &json!({"email": from}), "drafts", true, from).unwrap();
            // Email/get exposes the MIME parts from the draft as body lists and attachments.
            let mime = &message["bodyStructure"]["subParts"];
            let parts = &mime[1]["subParts"];
            let (text, html, picture) = (mime[0].clone(), parts[0].clone(), parts[1].clone());
            assert_eq!(picture["cid"], cid);
            message["textBody"] = json!([text]);
            message["htmlBody"] = json!([html]);
            message["attachments"] = json!([picture]);
            assert!(compose::composer_draft(&message), "{title} draft failed the gate: {:?}", saved.html);

            let (opening, previews) = compose::start_draft(&message);
            let mut reopened = Composer::new("Draft", "", &opening);
            assert!(reopened.rich_body_active());
            assert_eq!(previews[0].0, cid);
            let doc = reopened.rich_body.as_ref().unwrap().full_doc();
            assert_eq!(doc.blocks[0].kind, Kind::Code);
            assert_eq!(doc.blocks[0].text(), code);
            assert!(matches!(&doc.blocks[1].kind, Kind::Image(img) if img.cid.as_deref() == Some(&cid)));
            assert!(matches!(doc.blocks[doc.blocks.len() - 2].kind, Kind::Quoted { cite: c, open: o, .. } if (c, o) == (cite, open)));
            assert_eq!(crate::rte::html::export(&doc), saved.html.as_deref().unwrap());
            let outgoing = sent(&mut reopened);
            assert!(outgoing.attachments.is_empty());
            assert_eq!(outgoing.inline[0].1.blob_id, "uploaded-picture");
            assert_eq!(outgoing.text, saved.text);
        }
    }

    #[test]
    fn a_rich_forward_keeps_its_header_and_original_under_the_formatted_text() {
        let _scopes = rich_prefs();
        let o = compose::start(compose::ComposeKind::Forward, Some(&reply_msg()), "me@example.com", &[]);
        let mut c = Composer::new("Forward", "m1", &o);
        assert!(c.rich_body_active() && !c.quote_pill(), "a forward has the toolbar and no pill");
        bold_reply_text(&mut c, "FYI");
        let out = sent(&mut c);
        let h = out.html.unwrap();
        assert_eq!(h.matches("Forwarded message").count(), 1, "{h}");
        assert_eq!(h.matches("<p>Lunch at <b>one</b>?</p><blockquote>older</blockquote>").count(), 1, "{h}");
        assert!(h.find("FYI").unwrap() < h.find("Forwarded message").unwrap(), "{h}");
        // the saved forward reopens with the toolbar and one original
        let m = serde_json::json!({"id": "D2", "subject": "Fwd: Plans", "keywords": {"$draft": true},
            "htmlBody": [{"partId": "1", "type": "text/html"}], "bodyValues": {"1": {"value": h}}});
        let (od, _) = compose::start_draft(&m);
        let mut c2 = Composer::new("Draft", "", &od);
        assert!(c2.rich_body_active());
        let h2 = sent(&mut c2).html.unwrap();
        assert_eq!(h2.matches("Forwarded message").count(), 1, "{h2}");
        assert_eq!(h2.matches("<blockquote>older</blockquote>").count(), 1, "{h2}");
    }

    #[test]
    fn a_rich_reply_keeps_one_signature_and_takes_templates_above_the_quote() {
        let _scopes = rich_prefs();
        let mut c = reply_with_signature_composer(true);
        assert!(c.rich_body_active(), "a text signature below the quote stays with it");
        c.rich_body.as_mut().unwrap().select(0..0);
        let t = serde_json::json!({"subject": "", "isHTML": true, "body": "<p>Hi <strong>{{name}}</strong></p>"});
        let values: std::collections::HashMap<String, String> = [("name".to_string(), "Ann".to_string())].into();
        assert!(c.insert_template_body(&t, &values).html);
        assert!(c.rich_body_active());
        let o = sent(&mut c);
        let h = o.html.unwrap();
        assert!(h.contains("<strong>Ann</strong>"), "{h}");
        assert_eq!(h.matches("Robin").count(), 1, "{h}");
        assert_eq!(h.matches("Original quote").count(), 1, "{h}");
        assert!(h.find("Ann").unwrap() < h.find("My reply").unwrap() && h.find("My reply").unwrap() < h.find("Original quote").unwrap(), "{h}");
        // the template is one undo step
        assert!(c.undo_body());
        c.body_dirty = true;
        let h2 = sent(&mut c).html.unwrap();
        assert!(!h2.contains("Ann") && h2.matches("Original quote").count() == 1 && h2.matches("Robin").count() == 1, "{h2}");
    }

    fn rich_html(c: &mut Composer) -> String {
        c.body_dirty = true;
        // without a quote or formatting the draft goes out as text alone
        let o = sent(c);
        o.html.unwrap_or(o.text)
    }

    #[test]
    fn backspace_at_the_quote_or_a_selection_removes_it_whole_and_undo_brings_it_back() {
        let _scopes = rich_prefs();
        let mut c = opened_reply(&reply_msg());
        c.toggle_quote();
        type_at(&mut c, 0, "Hi");
        // the caret right after the quote (the empty paragraph after it), then Backspace
        let rich = c.rich_body.as_mut().unwrap();
        let q = rich.editor.doc.blocks.iter().position(|b| matches!(b.kind, crate::rte::model::Kind::Quoted { .. })).unwrap();
        let after = rich.text().len();
        rich.select(after..after);
        assert_eq!(rich.editor.sel.focus, crate::rte::model::Pos::new(q + 1, 0));
        assert!(rich.apply_format(|e| e.backspace(false)));
        assert!(!rich_html(&mut c).contains("Lunch at"), "the quote went in one step");
        assert!(c.undo_body());
        assert_eq!(rich_html(&mut c).matches("<blockquote>older</blockquote>").count(), 1);
        // all selected and deleted: the quote goes with the text
        let rich = c.rich_body.as_mut().unwrap();
        let all = rich.text().len();
        assert!(rich.replace(0..all, ""));
        let h = rich_html(&mut c);
        assert!(!h.contains("Lunch at") && !h.contains("Hi"), "{h}");
        assert!(c.undo_body());
        assert!(rich_html(&mut c).contains("Lunch at"));
    }

    #[test]
    fn remove_quoted_text_is_one_undo_step_and_edit_as_text_moves_to_the_text_area() {
        let _scopes = rich_prefs();
        let mut c = opened_reply(&reply_msg());
        type_at(&mut c, 0, "Hi");
        assert!(c.quote_action(QuoteAction::Remove));
        let h = rich_html(&mut c);
        assert!(!h.contains("Lunch at") && !h.contains("wrote:") && h.contains("Hi"), "{h}");
        assert!(!c.quote_pill());
        assert!(c.undo_body());
        assert!(c.quote_pill());
        assert_eq!(rich_html(&mut c).matches("wrote:").count(), 1);
        // edit the quote's lines: the draft moves to the text area with the quote open
        assert!(c.quote_action(QuoteAction::EditAsText));
        assert!(!c.rich_body_active());
        assert!(c.quote.as_ref().unwrap().open && c.body.text().contains("> Lunch at one?"), "{}", c.body.text());
        let t = c.body.text().replace("> Lunch at one?", "> Lunch at two?");
        type_body(&mut c, &t);
        let o = sent(&mut c);
        assert!(o.text.starts_with("Hi\n\nOn ") && o.text.contains("> Lunch at two?"), "{}", o.text);
    }

    #[test]
    fn a_folded_reply_keeps_its_attribution_line_visible_and_editable() {
        // every row of the body is drawn: the caret never goes where nothing is shown
        let _scopes = rich_prefs();
        let mut c = opened_reply(&reply_msg());
        assert!(!c.quote.as_ref().unwrap().open);
        type_at(&mut c, 0, "Hi");
        let at = c.body.text().find("On ").unwrap();
        assert_eq!(&c.body.text()[..at], "Hi

");
        // Delete across the blank line at the end of the text joins the visible attribution
        // line, as any paragraph
        let rich = c.rich_body.as_mut().unwrap();
        assert!(rich.replace(2..4, ""));
        let h = rich_html(&mut c);
        assert!(h.contains("HiOn "), "{h}");
        assert_eq!(h.matches("<blockquote>older</blockquote>").count(), 1, "{h}");
    }

    #[test]
    fn a_signature_below_the_quote_stays_editable() {
        let _scopes = rich_prefs();
        let mut c = reply_with_signature_composer(true);
        assert!(c.rich_body_active());
        let at = c.body.text().find("Robin").unwrap() + "Robin".len();
        type_at(&mut c, at, " Fernwood");
        let h = rich_html(&mut c);
        assert!(h.contains("Fernwood"), "{h}");
        assert!(h.find("Original quote").unwrap() < h.find("Fernwood").unwrap(), "{h}");
        assert_eq!(h.matches("Robin").count(), 1, "{h}");
    }

    #[test]
    fn a_reply_with_plain_text_only_keeps_the_text_area() {
        let _rich = compose::RichEditorScope::for_mode(false);
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", serde_json::json!(true));
        compose::reset();
        let c = opened_reply(&reply_msg());
        assert!(!c.rich_body_active() && !c.format_allowed());
        assert!(c.quote_pill());
    }

}

#[cfg(test)]
#[path = "composer_interop_tests.rs"]
mod interop_tests;

#[cfg(test)]
#[path = "composer_equivalence_tests.rs"]
mod equivalence_tests;
