//! The reader pane (U4b, U5): the open message's header (subject, sender, To, Cc, date), its
//! conversation as cards in date order (v29-thread, `thread_view`: each collapsed or expanded in
//! place), its banners (toolkit `infobar`), its body and its attachment cards. A plain-text body is the toolkit's `seltext` inside a
//! `scrollarea`; an HTML body is the WebView2 child's (`webview`): the pane lays out its slot
//! (`Reader::web_slot`) and draws a still of the page there when the page is parked (under a
//! popup, in a screenshot). Where there is no HTML view the text of the HTML shows, with a note.
//!
//! The toolbar's buttons and the pane's other parts (banner buttons, attachment cards, the
//! conversation's cards and dividers, Reply all's menu half) are hit-tested here; what they do is the
//! window's (`window/reading.rs`).
//!
//! Two safety rules of the old reader are kept here (PLAN.md, "What U2/U3 must rebuild"):
//! * the open-sequence guard (OLD msgload.rs OPEN_SEQ): every open takes the next number, and a
//!   load that lands for an earlier open, or for a message that is no longer the one open, is
//!   dropped, so a slow fetch never shows one message under another's header;
//! * the mark-as-read delay (OLD msgload.rs mark_read, Bulwark markAsReadDelay): 0 marks the
//!   message read at once, N ms marks it only if it is still the one open after N ms, -1 never;
//!   a message that was read already is not marked again.
use crate::ui::tokens as tk;
use super::icons;
use super::list::draw_tile;
use super::metrics::{Colours, Metrics};
use super::thread_view::{self as tv, Conv, Entry};
use crate::ui_types::Raster;
use mdshared_ui::controls::{button, menu_button};
use mdshared_ui::gfx::{Face, Line, Painter, Rect, Rgb, Wrap};
use mdshared_ui::infobar::{self, InfoBar, Severity};
use mdshared_ui::richtext::{self, parley::{FontContext, FontFamily, FontWeight, Layout, LayoutContext, LineHeight, OverflowWrap, StyleProperty}};
use mdshared_ui::scrollarea::ScrollArea;
use mdshared_ui::seltext::{self, SelectableText};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

// ---------------- the open-sequence guard ----------------

/// Which open is the current one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpenGuard {
    seq: u64,
    current: Option<String>,
}

impl OpenGuard {
    /// Message `id` is being opened: its number, which the load must bring back.
    pub fn begin(&mut self, id: &str) -> u64 {
        self.seq += 1;
        self.current = Some(id.to_string());
        self.seq
    }

    /// Whether a load for open `seq` of message `id` may be shown: it is the last open and that
    /// message is still the one open.
    pub fn accepts(&self, seq: u64, id: &str) -> bool {
        self.seq == seq && self.current.as_deref() == Some(id)
    }

    /// Nothing is open now (another list, a selection of several, sign-out): every load still
    /// on its way is dropped.
    pub fn close(&mut self) {
        self.seq += 1;
        self.current = None;
    }

    pub fn current(&self) -> Option<&str> { self.current.as_deref() }

    pub fn revision(&self) -> u64 { self.seq }

    /// Whether `id` is the message open.
    pub fn is_open(&self, id: &str) -> bool { self.current.as_deref() == Some(id) }
}

// ---------------- mark as read ----------------

/// When an opened message is marked read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkRead {
    Now,
    /// After this long, if it is still the one open.
    After(Duration),
    Never,
}

/// The rule for a message opened with the setting at `delay_ms` (Bulwark markAsReadDelay: 0 at
/// once, N ms, -1 never) that was unread (`unseen`) when it was opened.
pub fn mark_plan(delay_ms: i64, unseen: bool) -> MarkRead {
    match delay_ms {
        _ if !unseen => MarkRead::Never,
        d if d < 0 => MarkRead::Never,
        0 => MarkRead::Now,
        d => MarkRead::After(Duration::from_millis(d as u64)),
    }
}

/// A delayed mark waiting for its timer: the message it is for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PendingMark(pub Option<String>);

impl PendingMark {
    pub fn arm(&mut self, id: &str) { self.0 = Some(id.to_string()); }

    /// The timer fired: the message to mark, when it is still the one open.
    pub fn fired(&mut self, guard: &OpenGuard) -> Option<String> {
        self.0.take().filter(|id| guard.is_open(id))
    }
}

// ---------------- what is shown ----------------

/// One section of the open header's "Show details": its label and its label-value rows.
pub type DetailRows = Vec<(String, String)>;

const ROUTING: &str = "Recipients & routing";
const IDENTIFIERS: &str = "Identifiers & threading";
const SPAM_ANALYSIS: &str = "Spam analysis";
const AUTHENTICATION: &str = "Authentication & security";
const PROPERTIES: &str = "Message properties";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    pub sections: Vec<(&'static str, DetailRows)>,
    address_ranges: HashMap<&'static str, Vec<Range<usize>>>,
    ai_category: Option<String>,
    verdict: Option<&'static str>,
}

/// A header's text as a detail value: line breaks and control characters become spaces, bidi
/// controls go (as an attachment's name loses them), and at most 200 characters stay.
fn tidy(v: &str) -> String {
    let s = detail_line(v);
    if s.chars().count() <= 200 { s } else { format!("{}\u{2026}", s.chars().take(200).collect::<String>().trim_end()) }
}

fn detail_line(value: &str) -> String {
    value.chars().filter(|c| !crate::attachments::is_bidi_control(*c))
        .map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_string()
}

impl Details {
    fn fill(&mut self, section: &str, rows: DetailRows) {
        if let Some(s) = self.sections.iter_mut().find(|(n, _)| *n == section) {
            s.1 = rows.into_iter().map(|(k, v)| (k, tidy(&v))).collect();
        }
    }

    pub fn set_receiving_host(&mut self, host: &str) {
        if let Some((_, rows)) = self.sections.iter_mut().find(|(name, _)| *name == ROUTING) {
            if let Some((_, received)) = rows.iter_mut().find(|(key, _)| key == "Received") {
                if let Some(end) = received.find('\n') { received.truncate(end); }
                received.push_str(&format!("\nby {}", tidy(host)));
            }
        }
    }

    /// Fill the results after the message's ordered header block has been checked.
    pub fn set_security(&mut self, mut auth: DetailRows, spam: Option<&crate::spam::Spam>,
        ai: Option<crate::spam::AiReview>, ai_reported: bool, local_delivery: bool) {
        fn score(n: f64, precision: usize) -> String { format!("{n:.precision$}").replace('-', "−") }

        let mut rows = Vec::new();
        self.verdict = spam.filter(|_| !local_delivery).map(|s| s.verdict);
        if local_delivery {
            rows.push(("Verdict".into(), "Not scanned".into()));
            auth.retain(|(label, value)| label != "Results" || value != "none reported");
            auth.insert(0, ("Delivered".into(), "Local".into()));
        }
        if let Some(s) = spam {
            if !local_delivery { rows.push(("Verdict".into(), s.label().into())); }
            if let Some(n) = s.score {
                let mut value = score(n, 2);
                if let Some(r) = s.threshold { value.push_str(&format!(" (spam at {})", score(r, 2))); }
                rows.push(("Score".into(), value));
                let verdict = match s.verdict { "clean" => "ham", "spam" => "spam", _ => "suspicious" };
                auth.push(("Spam score".into(), format!("{} · {verdict}", score(n, 1))));
            }
        }
        self.ai_category = ai.as_ref().map(|a| a.category.clone());
        if !local_delivery {
            if let Some(a) = ai {
                rows.push(("AI verdict".into(), a.text));
            } else if spam.is_some() && !ai_reported {
                rows.push(("AI verdict".into(), "Not run on this message".into()));
            }
        }
        if let Some(s) = spam { rows.push(("Server header".into(), s.server_header())); }
        self.fill(SPAM_ANALYSIS, rows);
        self.fill(AUTHENTICATION, auth);
    }
}

/// The header of the open message.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Head {
    pub from: String,
    pub email: String,
    pub initials: String,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub date: String,
    pub subject: String,
    pub flagged: bool,
    pub avatar_sender: crate::avatars::Sender,
    /// The trusted spam analysis shared by the header, details and banner.
    pub spam: Option<crate::spam::Spam>,
    /// The "Show details" rows the expanded header shows.
    pub details: Details,
    /// The message's tags as chips: (colour, label).
    pub tags: Vec<(Rgb, String)>,
}

fn names(m: &Value, k: &str, me: &[String]) -> String {
    m[k].as_array().map(|a| a.iter().map(|x| {
        let e = x["email"].as_str().unwrap_or("");
        if !e.is_empty() && me.iter().any(|x| x.eq_ignore_ascii_case(e)) { "me".to_string() } else { x["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(e).to_string() }
    }).collect::<Vec<_>>().join(", ")).unwrap_or_default()
}

/// The header of message `m`; `me` are the user's own addresses (shown as "me").
pub fn head_of(m: &Value, me: &[String]) -> Head {
    let from = crate::mail::sender(m);
    Head {
        email: m["from"][0]["email"].as_str().unwrap_or("").to_string(),
        initials: initials(&from),
        from,
        to: names(m, "to", me),
        cc: names(m, "cc", me),
        bcc: names(m, "bcc", me),
        date: crate::mail::parse_time(&m["receivedAt"]).map(|t| crate::settings::long_stamp(&t)).unwrap_or_default(),
        subject: m["subject"].as_str().filter(|s| !s.is_empty()).unwrap_or("(no subject)").to_string(),
        flagged: m["keywords"]["$flagged"].as_bool() == Some(true),
        avatar_sender: crate::mail::avatar_sender(m, false),
        // the spam chip and analysis come from the server's own headers, filled when the load lands
        spam: None,
        details: details_of(m),
        tags: tag_chips(m),
    }
}

/// Keep each complete address list in a single selectable value, with addresses styled separately.
fn routing_addresses(addresses: &[Value], from: bool) -> (String, Vec<Range<usize>>) {
    let stacked = from || addresses.len() == 1;
    let mut text = String::new();
    let mut secondary = Vec::new();
    for address in addresses {
        let field = |key: &str| if from { tidy(address[key].as_str().unwrap_or("")) }
            else { detail_line(address[key].as_str().unwrap_or("")) };
        let name = field("name");
        let email = field("email");
        if name.is_empty() && email.is_empty() { continue; }
        if !text.is_empty() { text.push_str(if from { "\n" } else { ", " }); }
        if name.is_empty() || (from && name == email) { text.push_str(&email); }
        else if email.is_empty() { text.push_str(&name); }
        else {
            text.push_str(&name);
            text.push_str(if stacked { "\n" } else { " " });
            let start = text.len();
            if stacked { text.push_str(&email); }
            else { text.push_str(&format!("<{email}>")); }
            secondary.push(start..text.len());
        }
    }
    (text, secondary)
}

/// A header of the message by name, unfolded (the first one wins).
fn header_of(m: &Value, name: &str) -> Option<String> {
    m["headers"].as_array()?.iter()
        .find(|h| h["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))
        .and_then(|h| h["value"].as_str()).map(|v| crate::reader::unfold(v))
}

/// A message timestamp as the details show it.
fn stamp(m: &Value, k: &str) -> Option<String> {
    crate::mail::parse_time(&m[k]).map(|t| crate::settings::long_stamp(&t))
}

/// The details' rows that come from the message alone (see [`Details`]). The Authentication
/// section stays empty: whether its results are the server's is judged when the load lands.
fn details_of(m: &Value) -> Details {
    let row = |k: &'static str, v: String| (k.to_string(), tidy(&v));
    let mut routing: DetailRows = vec![];
    let mut address_ranges = HashMap::new();
    for (key, label) in [("from", "From"), ("to", "To"), ("cc", "Cc"), ("bcc", "Bcc")] {
        if let Some(addresses) = m[key].as_array() {
            let (value, ranges) = routing_addresses(addresses, key == "from");
            if !value.is_empty() { routing.push((label.into(), value)); }
            if !ranges.is_empty() { address_ranges.insert(label, ranges); }
        }
    }
    if let Some(v) = stamp(m, "sentAt") { routing.push(row("Sent", v)); }
    if let Some(v) = stamp(m, "receivedAt") { routing.push(row("Received", v)); }
    let mut ids: DetailRows = vec![];
    if let Some(list) = m["messageId"].as_array().map(|a| a.iter().filter_map(|v| v.as_str())
        .map(|v| v.trim().trim_start_matches('<').trim_end_matches('>').to_string()).collect::<Vec<_>>()) {
        if !list.is_empty() { ids.push(("Message ID".into(), detail_line(&list.join(", ")))); }
    }
    if let Some(v) = m["threadId"].as_str().filter(|v| !v.is_empty()) { ids.push(("Thread ID".into(), detail_line(v))); }
    let mut props: DetailRows = vec![row("Subject", m["subject"].as_str().filter(|s| !s.is_empty()).unwrap_or("(no subject)").to_string())];
    let kind = header_of(m, "Content-Type").map(|t| t.split(';').next().unwrap_or("").trim().to_string()).filter(|t| !t.is_empty());
    match (m["size"].as_u64(), kind) {
        (Some(n), Some(kind)) => props.push(row("Size", format!("{} · {kind}", crate::human_size(n)))),
        (Some(n), None) => props.push(row("Size", crate::human_size(n))),
        (None, Some(kind)) => props.push(row("Type", kind)),
        (None, None) => {},
    }
    // Authentication and Spam analysis stay empty: whether those headers are the server's is
    // judged when the load lands (the window fills them)
    let sections = vec![
        (ROUTING, routing), (AUTHENTICATION, vec![]), (IDENTIFIERS, ids),
        (PROPERTIES, props), (SPAM_ANALYSIS, vec![]),
    ];
    Details { sections, address_ranges, ..Details::default() }
}

fn spam_chip(head: &Head) -> Option<&'static str> {
    head.spam.as_ref().filter(|s| s.verdict == "spam").map(crate::spam::Spam::label)
}

/// "A", "A and B", "A, B and C": the sender and the other recipients (never "me"), once each.
pub fn reply_names(from: &str, to: &str, cc: &str) -> String {
    let mut names: Vec<&str> = Vec::new();
    for n in std::iter::once(from).chain(to.split(", ")).chain(cc.split(", ")) {
        let n = n.trim();
        if !n.is_empty() && n != "me" && !names.contains(&n) { names.push(n); }
    }
    match names.as_slice() {
        [] => String::new(),
        [a] => a.to_string(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The tags a message carries, as the list's chips show them.
pub fn tag_chips(m: &Value) -> Vec<(Rgb, String)> {
    let login = m["id"].as_str().and_then(crate::unified::parse_row)
        .map_or_else(crate::mail::view_login, |(login, _, _)| login.to_owned());
    let defs = crate::tags::defs_for(&login);
    let mut out: Vec<(Rgb, String)> = defs.iter().filter(|d| crate::tags::has(m, &d.id)).map(|d| {
        let c = crate::tags::color_rgb(&d.color);
        ([(c >> 16) as u8, (c >> 8) as u8, c as u8], if d.label.is_empty() { d.id.clone() } else { d.label.clone() })
    }).collect();
    out.truncate(3);
    out
}

/// An avatar's letters: the first letters of the first two words, else two of one.
pub fn initials(name: &str) -> String {
    crate::app::initials(name)
}

/// The kind of an attachment, for its glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttKind { Pdf, Sheet, Image, Archive, Doc }

impl AttKind {
    pub fn of(name: &str, mime: &str) -> AttKind {
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
        if mime == "application/pdf" || ext == "pdf" { AttKind::Pdf }
        else if mime.starts_with("image/") { AttKind::Image }
        else if mime.contains("spreadsheet") || mime.contains("excel") || ["xlsx", "xls", "csv", "ods"].contains(&ext.as_str()) { AttKind::Sheet }
        else if mime.contains("zip") || mime.contains("compressed") || ["zip", "7z", "rar", "gz", "tar"].contains(&ext.as_str()) { AttKind::Archive }
        else { AttKind::Doc }
    }

    fn icon(self) -> &'static str {
        match self { AttKind::Pdf => icons::PDF, AttKind::Sheet => icons::SHEET, AttKind::Image => icons::IMAGE, AttKind::Archive => icons::ZIP, AttKind::Doc => icons::DOC }
    }

    fn colour(self) -> Rgb {
        {
            use crate::ui::tokens::{file_colour, FileKind};
            file_colour(match self { AttKind::Pdf => FileKind::Pdf, AttKind::Sheet => FileKind::Sheet, AttKind::Image => FileKind::Image, AttKind::Archive => FileKind::Archive, AttKind::Doc => FileKind::Other })
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AttRow {
    pub name: String,
    pub size: String,
    pub bytes: u64,
    pub kind: AttKind,
    /// Its place in the message's `attachments` (the Value the actions take).
    pub index: usize,
    pub blob: String,
    pub mime: String,
    /// The picture's thumbnail, once fetched.
    pub thumb: Option<Raster>,
}

/// The attachments the reader lists (inline pictures left out when `hide_inline`).
pub fn atts_of(m: &Value, hide_inline: bool) -> Vec<AttRow> {
    crate::tnef::shown_attachments(m).as_array().map(|a| a.iter().enumerate().filter(|(_, x)| !(hide_inline && crate::mail::is_inline_image(x))).map(|(index, x)| {
        // the chip shows the name without bidi controls, as it is saved (Z52: `exe.pdf` drawn
        // from `\u{202e}fdp.exe` must not show)
        let name: String = x["name"].as_str().unwrap_or("").chars().filter(|c| !crate::attachments::is_bidi_control(*c)).collect();
        let name = if name.trim().is_empty() { "attachment".to_string() } else { name };
        let bytes = x["size"].as_u64().unwrap_or(0);
        let mime = x["type"].as_str().unwrap_or("").to_string();
        let blob = x["blobId"].as_str().unwrap_or("").to_string();
        let thumb = (!blob.is_empty()).then(|| crate::attachments::cached_thumb(&blob)).flatten();
        AttRow { kind: AttKind::of(&name, &mime), size: crate::human_size(bytes), bytes, name, index, blob, mime, thumb }
    }).collect()).unwrap_or_default()
}

/// The text shown when the reader cannot display a page, and whether it came from HTML.
/// Derive it from the selected HTML when available, including the labels and targets of links.
pub fn body_of(m: &Value) -> (String, bool) {
    if m["_tnefBody"].is_object() && !crate::tnef::has_real_html_body(m) {
        if let Some(html) = m["_tnefBody"]["html"].as_str() { return (crate::rte::html::reader_text(html), true); }
        if let Some(text) = m["_tnefBody"]["text"].as_str() { return (text.into(), false); }
    }
    let parts = |key: &str, ty: &str| -> Vec<&str> {
        m[key].as_array().map(|a| a.iter().filter(|p| p["type"] == ty).filter_map(|p| {
            m["bodyValues"][p["partId"].as_str()?]["value"].as_str()
        }).collect()).unwrap_or_default()
    };
    let html = parts("htmlBody", "text/html");
    let html = if html.iter().all(|s| s.trim().is_empty()) { parts("textBody", "text/html") } else { html };
    if html.iter().any(|s| !s.trim().is_empty()) { return (crate::rte::html::reader_text(&html.join("\n")), true); }
    let plain = parts("textBody", "text/plain");
    if !plain.is_empty() { return (plain.join("\n"), false); }
    (m["preview"].as_str().unwrap_or("").to_string(), false)
}

/// A banner over the message, as the pane draws it (`actions::bar_of`): `key` names it for the
/// window (a `reader` banner id, or `images` / `spam`).
#[derive(Clone, Debug, PartialEq)]
pub struct BannerView {
    pub key: String,
    pub severity: Severity,
    pub title: String,
    pub message: String,
    /// (id, label, enabled).
    pub actions: Vec<(String, String, bool)>,
    pub closable: bool,
}

/// The body of an expanded card other than the open message's (v29-thread): its own header,
/// text or page, quote fold and attachments, loaded when the card expands. The open message
/// keeps the reader's own body (banners, attachment previews, the main page).
pub struct CardBody {
    pub state: Shown,
    pub head: Head,
    pub atts: Vec<AttRow>,
    pub text: SelectableText,
    lines: Vec<Line>,
    lines_for: Option<LayoutKey>,
    quote_full: String,
    quote_at: Option<usize>,
    pub quote_open: bool,
    /// A page is assigned or being prepared by the pool. Draw its skeleton until it shows.
    pub html: bool,
    /// The page's height once its shell measured it (CSS px), and whether it is on screen.
    pub page_h: Option<f32>,
    pub page_shown: bool,
    /// True while a Servo card view was evicted off-screen and retains its measured `page_h`
    /// placeholder until it scrolls back in. Cleared on collapse, release, or WebView2 fallback.
    pub page_suspended: bool,
    /// The page's remote content is blocked: the card offers "Show images".
    pub images_blocked: bool,
    /// The whole message (answers, the menu, attachments, the page).
    pub msg: Option<Arc<Value>>,
    /// The page's picture while it is parked under a popup, or for a screenshot.
    pub still: Option<(u32, u32, Vec<u8>)>,
}

impl CardBody {
    /// A card opening: the list's header at once, the body on its way.
    pub fn loading(head: Head) -> CardBody {
        CardBody {
            state: Shown::Loading, head, atts: Vec::new(), text: SelectableText::new(), lines: Vec::new(), lines_for: None,
            quote_full: String::new(), quote_at: None, quote_open: false, html: false, page_h: None, page_shown: false,
            page_suspended: false, images_blocked: false, msg: None, still: None,
        }
    }

    /// The message landed: its header, attachments and fallback text. Page ownership is set
    /// by the conversation's pool after the body is ready.
    pub fn landed(&mut self, m: Arc<Value>, me: &[String], hide_inline: bool) {
        self.head = head_of(&m, me);
        self.atts = atts_of(&m, hide_inline);
        let (text, _) = body_of(&m);
        self.set_text(&text);
        // the same message again (fetched twice): its page and its height stay as they are
        let same = self.msg.as_ref().is_some_and(|o| o["id"] == m["id"]);
        if !same { self.release_page(); }
        self.msg = Some(m);
        self.state = Shown::Ready;
    }

    pub fn release_page(&mut self) {
        self.html = false;
        self.page_h = None;
        self.page_shown = false;
        self.page_suspended = false;
        self.images_blocked = false;
        self.still = None;
    }

    /// Evicts a live Servo page view while keeping its measured HTML height (`page_h`) and
    /// blocked-image banner state so an off-screen card keeps its exact height and does not shift
    /// the scroll position when recreated on scroll-in.
    pub fn suspend_page(&mut self) {
        self.html = false;
        self.page_shown = false;
        self.page_suspended = self.page_h.is_some();
        self.still = None;
    }

    pub fn failed(&mut self, e: String) { self.state = Shown::Failed(e); }

    fn set_text(&mut self, text: &str) {
        self.quote_open = false;
        self.lines_for = None;
        match fold_text(text) {
            Some(at) => { self.quote_full = text.to_string(); self.quote_at = Some(at); self.text.set_text(text[..at].trim_end()); }
            None => { self.quote_full.clear(); self.quote_at = None; self.text.set_text(text); }
        }
    }

    /// Shows or folds the quoted history of a text body. False: it has none.
    pub fn toggle_quote(&mut self) -> bool {
        let Some(at) = self.quote_at else { return false };
        self.quote_open = !self.quote_open;
        let t = if self.quote_open { self.quote_full.clone() } else { self.quote_full[..at].trim_end().to_string() };
        self.text.set_text(&t);
        self.lines_for = None;
        true
    }
}

/// Where an expanded card's page goes this frame (on screen, cut to the view and the card), and
/// how far the page's top is scrolled out above it (the page is told to scroll that far).
#[derive(Clone, Debug, PartialEq)]
pub struct CardSlot {
    pub id: String,
    pub slot: Rect,
    pub top: f32,
}

/// What a point of the pane is, besides a toolbar button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    /// Banner `n`'s action `i`.
    Banner(u8, u8),
    BannerClose(u8),
    /// The header's "Unsubscribe" link.
    Unsub,
    /// A BIMI certificate backs the logo. Hover shows the issuer and organisation.
    VerifiedBrand,
    CardVerifiedBrand(u16),
    /// The attachment card `n` (opens it) and its save button.
    Att(u16),
    AttSave(u16),
    DownloadAll,
    /// Card `i` of the conversation: a collapsed row, or an expanded card's header (expands or
    /// collapses it in place); and the "N more messages" divider over card `i`.
    Thread(u16),
    ThreadMore(u16),
    /// Reply all's menu half.
    ReplyMenu,
    /// The selection summary's button `n` (the order of `list_head::SelAct::ALL`).
    Sel(u8),
    /// The star tile beside the sender, and the attachment card `n`'s "more" button.
    Star,
    AttMore(u16),
    /// The open message's sender: its avatar, name and address (a menu: copy, contacts, write, search).
    Sender,
    /// The header's "to me" line: shows or folds the full To/Cc recipient list.
    ToMe,
    /// The visible "Show details" / "Hide details" link beside the recipients.
    Details,
    /// A conversation message's details link, using its stable reader-local message key.
    CardDetails(usize),
    /// In a conversation, card `i`'s reply and more buttons, and the quick reply bar.
    CardReply(u16),
    CardMore(u16),
    QuickReply,
    /// An expanded card's "Show quoted text", its attachment `k`, its "Show images".
    CardQuote(u16),
    CardAtt(u16, u16),
    CardImages(u16),
    /// Invert the reading preference for this HTML body (None is the main page).
    Lighting(Option<u16>),
    /// The "N messages in Trash" line: shows the messages the conversation leaves out.
    ConvHidden,
    /// The "•••" pill under a text body: shows or folds the quoted history.
    Quote,
}

/// What the pane shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    /// Nothing open.
    Empty,
    /// Several messages selected.
    Many(usize),
    /// A message is opening: its header from the list, the body still coming.
    Loading,
    Ready,
    Failed(String),
}

thread_local! {
    static ARCHIVE_AS: std::cell::Cell<Option<(&'static str, &'static str)>> = const { std::cell::Cell::new(None) };
}

/// What the Archive button is for the open message: "Move to Inbox" in Archive, "Restore" in
/// Trash (Bulwark 1.22.2 reader toolbar), as (label, icon); None: Archive. Set before each draw.
pub fn set_archive_as(label: Option<&'static str>) {
    ARCHIVE_AS.with(|a| a.set(label.map(|l| (l, if l == "Restore" { icons::RECENT } else { icons::INBOX }))));
}

fn archive_as() -> Option<(&'static str, &'static str)> { ARCHIVE_AS.with(|a| a.get()) }

/// The toolbar's buttons, in order. Only Back (the pane off), Newer and Older work in U4b.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool { Back, Reply, ReplyAll, Forward, Archive, Delete, Spam, Move, Tag, Unread, Star, Newer, Older, More }

impl Tool {
    pub(super) fn icon(self) -> &'static str {
        match self {
            Tool::Back => icons::BACK,
            Tool::Reply | Tool::ReplyAll => {
                use super::actions::Kind;
                let reply = if self == Tool::Reply { Kind::primary_reply() } else { Kind::alternate_reply() };
                if reply == Kind::ReplyAll { icons::REPLY_ALL } else { icons::REPLY }
            }
            Tool::Forward => icons::FWD,
            Tool::Archive => archive_as().map_or(icons::ARCHIVE, |(_, icon)| icon), Tool::Delete => icons::DELETE, Tool::Spam => icons::SPAM, Tool::Move => icons::MOVE_TO,
            Tool::Tag => icons::TAG, Tool::Unread => icons::UNREAD, Tool::Star => icons::STAR, Tool::Newer => icons::UP,
            Tool::Older => icons::DOWN, Tool::More => icons::MORE,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tool::Back => "Back", Tool::Reply => super::actions::Kind::primary_reply().label(), Tool::ReplyAll => super::actions::Kind::alternate_reply().label(), Tool::Forward => "Forward", Tool::Archive => archive_as().map_or("Archive", |(label, _)| label),
            Tool::Delete => "Delete", Tool::Spam => "Report spam", Tool::Move => "Move", Tool::Tag => "Tag", Tool::Unread => "Mark as unread",
            Tool::Star => "Star", Tool::Newer => "Newer", Tool::Older => "Older", Tool::More => "More actions",
        }
    }

    /// Whether it does something (all do since U5; print is cut).
    pub fn works(self) -> bool { true }

    /// The label drawn beside the icon when the button has one (`labelled`, see [`toolbar`]): a
    /// short word for each. Back always keeps its word.
    fn shown_label(self, labelled: bool, not_spam: bool) -> Option<&'static str> {
        match self {
            Tool::Back => Some("Back"),
            _ if !labelled => None,
            Tool::Reply | Tool::ReplyAll => Some(self.label()), Tool::Forward => Some("Forward"), Tool::Archive => Some(self.label()),
            Tool::Delete => Some("Delete"), Tool::Spam => Some(if not_spam { "Not spam" } else { "Spam" }), Tool::Move => Some("Move"), Tool::Tag => Some("Tag"),
            Tool::Unread => Some("Unread"), Tool::Star => Some("Star"),
            Tool::Newer | Tool::Older | Tool::More => None,
        }
    }
}

/// Where the toolbar goes (Settings > Toolbar position).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarAt { Top, BelowSubject }

impl ToolbarAt {
    pub fn from_setting(v: &str) -> ToolbarAt { if v == "below-subject" { ToolbarAt::BelowSubject } else { ToolbarAt::Top } }
    pub fn setting(self) -> &'static str { match self { ToolbarAt::Top => "top", ToolbarAt::BelowSubject => "below-subject" } }
}

/// What a text layout (and so the selection's geometry) was made for: a change of any of these
/// lays the text out again, so a selection never uses lines of another size, face or scale.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct LayoutKey { scale: u32, width: u32, mono: bool, size: u32, len: usize }

impl LayoutKey {
    pub(super) fn new(scale: f32, width: f32, face: Face, size: f32, len: usize) -> LayoutKey {
        LayoutKey { scale: scale.to_bits(), width: width.to_bits(), mono: face == Face::Mono, size: size.to_bits(), len }
    }
}

/// Where the parts went in the last frame drawn (events hit-test against it).
#[derive(Clone, Debug, Default)]
struct Geo {
    tools: Vec<(Tool, Rect)>,
    hidden_tools: &'static [Tool],
    /// The other parts, on screen.
    parts: Vec<(Part, Rect)>,
    /// Each drawn banner's key and on-screen rectangle.
    banners: Vec<(String, Rect)>,
    detail_values: Vec<DetailValue>,
    /// The HTML view's slot, on screen (clipped to the view).
    web: Option<Rect>,
    /// The scrolled view, on screen.
    view: Rect,
    subject_bottom: f32,
    /// The body's paragraph, in content px.
    body: Rect,
    lines: Vec<Line>,
    /// The width and text the lines were made for (a long body is laid out once, not every
    /// frame: the toolkit caches the shaping, but the lines' stops are one per char).
    lines_for: Option<LayoutKey>,
    /// Each line of the conversation: its first card, its top and the bottom of its header
    /// (content px), and the content's height.
    cards: Vec<(usize, f32, f32, f32)>,
    content_h: f32,
    /// The other expanded cards' text bodies (content px), for selecting.
    card_bodies: Vec<(String, Rect)>,
    attachment_tips: HashMap<Part, String>,
}

#[derive(Clone, Debug)]
struct DetailValue {
    key: DetailKey,
    rect: Rect,
    text: String,
    lines: Vec<Line>,
}

type DetailKey = (Option<usize>, (usize, usize));

/// The reader's edge scroll timer (a selection drag held past the view's top or bottom) and its period.
pub const EDGE_TIMER: &str = "mdmail.reader.edge";
pub const EDGE_TICK: std::time::Duration = std::time::Duration::from_millis(30);

/// A conversation's reading anchor across width and WebView-height changes.
#[derive(Clone, Debug, PartialEq)]
pub enum ConvAnchor {
    /// Inside the main card's plain-text body: byte offset and px gap from viewport top.
    MainLine(usize, f32),
    /// Inside another expanded plain-text card's body: card id, byte offset, and px gap.
    CardLine(String, usize, f32),
    /// Over a card's header: card index and `card_top - oy`.
    CardHeader(usize, f32),
    /// Inside an HTML card's body: card index and relative fraction (0..1) through the body
    /// (instant estimate until the WebView reports its exact DOM line offset via `CardDomY`).
    CardBodyFrac { card: usize, frac: f32 },
    /// Inside an HTML card's body: card index and exact vertical CSS-px offset of the anchored DOM
    /// line reported by the WebView after rewrapping.
    CardDomY { card: usize, y: f32 },
}

pub struct Reader {
    pub guard: OpenGuard,
    pub flip_light: bool,
    pub flipped_cards: std::collections::HashSet<String>,
    pub mark: PendingMark,
    pub shown: Shown,
    pub head: Option<Head>,
    pub atts: Vec<AttRow>,
    pub from_html: bool,
    pub source_mode: bool,
    pub body: SelectableText,
    /// A text body's folded history: the whole text, where the quote starts in it, and whether
    /// it shows (the body then is the whole text, else only what comes before the quote).
    quote_full: String,
    quote_at: Option<usize>,
    pub quote_open: bool,
    pub scroll: ScrollArea,
    pub(super) bar: super::kit::scroll::Scroll,
    geo: Geo,
    /// The body text was set and has not been laid out yet.
    fresh: bool,
    /// How long the last new body took to lay out, and the last frame of the pane, ms.
    pub layout_ms: Option<f64>,
    pub draw_ms: Option<f64>,
    pub hover: Option<Tool>,
    pub hover_part: Option<Part>,
    /// "Ada Fernwood, Hana Ito and Elio Brandt": who the selected messages are from.
    pub many_from: String,
    /// The emails a selection of several rows stands for (a similar-emails group's row counts each
    /// of its messages): what its summary counts.
    pub many_emails: usize,
    /// Some selected message is unread (the summary offers "Mark as read", else "Mark as unread").
    /// The signed-in account's display name (the quick reply bar's avatar).
    pub me_name: String,
    pub selecting: bool,
    /// Where the pointer was last seen in a selection drag: held past the view's top or bottom,
    /// the edge scroll ([`Reader::edge_tick`]) scrolls toward it. None when no drag, and
    /// after a release or another message.
    drag_at: Option<(f32, f32)>,
    /// The edge scroll's timer is set ([`EDGE_TIMER`]): a move while it runs does not set it again.
    pub edge_armed: bool,
    /// The body shows in the HTML view (else as text).
    pub html: bool,
    pub banners: Vec<BannerView>,
    /// The header's "Unsubscribe" link (a list message): its tooltip.
    pub unsub_tip: Option<String>,
    /// The messages whose header shows its full To/Cc list (the "to me" line was clicked);
    /// a message just opened starts folded.
    recips_open: HashSet<String>,
    detail_messages: Vec<String>,
    pub brand_tip: Option<String>,
    pub card_brand_tips: HashMap<u16, String>,
    detail_text: SelectableText,
    detail_selected: Option<DetailKey>,
    /// The open message's conversation as cards (two or more messages); None: one message.
    pub conv: Option<Conv>,
    /// The bodies of the other expanded cards, by message id.
    pub cards: HashMap<String, CardBody>,
    /// How far each card is on its way open this frame (0..1), from the window's animator; a card
    /// not in it is where its state says.
    pub card_frac: HashMap<usize, f32>,
    /// How far each card's row is in (rows a divider let out grow in); a card not in it is in.
    pub row_frac: HashMap<usize, f32>,
    /// A card held at its place in the view (index, px under the view's top) while heights above
    /// it change: the one clicked, or the one the conversation opened on. A scroll lets go.
    pub anchor: Option<(usize, f32)>,
    /// A plain-text line held at its place in the view (byte offset in `body`, px under the
    /// view's top) across width changes so text rewrapping keeps the same line at the top.
    /// Cleared on any user scroll or message change.
    pub line_anchor: Option<(usize, f32)>,
    /// A conversation reading position held across width and WebView-height updates.
    /// Cleared on any user scroll, card anchor, or message change.
    pub conv_anchor: Option<ConvAnchor>,
    /// The conversation just opened: the first layout goes to its newest (or first unread) card.
    pub open_scroll: bool,
    /// The keyboard walks the cards (its card shows a ring).
    pub kb_focus: bool,
    /// Who the reply bar answers: the people Reply all to the newest message goes to.
    pub quick_who: String,
    /// What the conversation leaves out (only in Trash or Junk), as its line says it: "2 messages
    /// in Trash"; empty when nothing is left out.
    pub conv_hidden: String,
    /// The conversation shown is a similar-emails group (`crate::similar`): its count says "3 similar
    /// emails", not "3 messages".
    pub similar: bool,
    /// In a conversation the open message's page is as tall as itself: how far its top is
    /// scrolled out above the view.
    pub page_top: f32,
    /// The other cards' pages this frame, and the width a card's page has (a page out of view is
    /// kept at that width, so it lays out and measures as it will show).
    pub card_slots: Vec<CardSlot>,
    card_column_w: f32,
    /// The frame's light-mode preference, only relevant in a dark theme.
    light_on_dark: Option<bool>,
    /// Tests: the page is wider than its view (the webview's measure is process-wide).
    #[cfg(test)]
    pub test_wide: bool,
    /// The cards' pages show their stills (a popup over them, a screenshot).
    pub card_stills: bool,
    /// The cards whose pages a popup covers (parked, their stills drawn).
    pub covered_cards: Vec<String>,
    /// The card whose text is being selected (None: the open message's).
    pub sel_card: Option<String>,
    /// The reader's gesture count: every pointer press and wheel in the window, every key, a ring
    /// shown, another message opened, its source shown or closed counts one (`bump_gesture`).
    /// Monotonic: "the latest gesture" is true by construction, never a flag each path clears.
    gesture: u64,
    /// The gesture count of the press in `sel_card`'s text (or a keyboard change of its
    /// selection): that card is the keyboard menu's target only while this is still the latest
    /// (`text_card`). Its text stays selected (Ctrl+C copies it) either way.
    sel_stamp: Option<u64>,
    /// A card that came in (a reply sent, a message arrived): it is brought into view.
    pub reveal_new: Option<String>,
    /// Where the scroll glides to (the window's animator moves it there), and where it was
    /// when the glide began.
    pub scroll_goal: Option<f32>,
    /// A restored offset may be beyond the initial layout until the expanded pages have measured.
    checks_scroll: Option<f64>,
    pub scroll_from: Option<f32>,
    /// The page's picture, drawn in the slot while the view is parked (a popup, a screenshot).
    pub still: Option<(u32, u32, Vec<u8>)>,
    pub show_still: bool,
    /// The page is not on screen yet (loading): the slot says so.
    pub web_waiting: bool,
    /// The page waits for another message (not the one it shows, shown again): it is kept out of
    /// view meanwhile, and the skeleton may show (`Shell::page_held`).
    pub web_fresh: bool,
    /// The body's skeleton phase while it shows (`window/motion.rs`: a load shows one only once
    /// it has run a moment); None draws nothing for a body on its way.
    pub skeleton: Option<f32>,
    /// What the body's slot is filled with while its page is held out of view (layers,
    /// `Shell::reader_ground`); None: the reader's page colour.
    pub web_ground: Option<Rgb>,
}

impl Default for Reader {
    fn default() -> Reader { Reader::new() }
}

impl Reader {
    pub fn new() -> Reader {
        Reader {
            guard: OpenGuard::default(),
            flip_light: false,
            flipped_cards: Default::default(),
            mark: PendingMark::default(),
            shown: Shown::Empty,
            head: None,
            atts: Vec::new(),
            from_html: false,
            source_mode: false,
            body: SelectableText::new(),
            quote_full: String::new(),
            quote_at: None,
            quote_open: false,
            scroll: ScrollArea::new(),
            bar: super::kit::scroll::Scroll::new("reader-bar"),
            geo: Geo::default(),
            fresh: false,
            layout_ms: None,
            draw_ms: None,
            hover: None,
            hover_part: None,
            many_from: String::new(),
            many_emails: 0,
            me_name: String::new(),
            selecting: false,
            drag_at: None,
            edge_armed: false,
            html: false,
            banners: Vec::new(),
            unsub_tip: None,
            recips_open: HashSet::new(),
            detail_messages: Vec::new(),
            brand_tip: None,
            card_brand_tips: HashMap::new(),
            detail_text: SelectableText::new(),
            detail_selected: None,
            conv: None,
            cards: HashMap::new(),
            card_frac: HashMap::new(),
            row_frac: HashMap::new(),
            anchor: None,
            line_anchor: None,
            conv_anchor: None,
            open_scroll: false,
            kb_focus: false,
            quick_who: String::new(),
            conv_hidden: String::new(),
            similar: false,
            page_top: 0.0,
            card_slots: Vec::new(),
            card_column_w: 0.0,
            light_on_dark: None,
            #[cfg(test)]
            test_wide: false,
            card_stills: false,
            covered_cards: Vec::new(),
            sel_card: None,
            gesture: 0,
            sel_stamp: None,
            reveal_new: None,
            scroll_goal: None,
            checks_scroll: None,
            scroll_from: None,
            still: None,
            show_still: false,
            web_waiting: false,
            web_fresh: false,
            skeleton: None,
            web_ground: None,
        }
    }

    /// Nothing open (or `n` messages selected).
    pub fn clear(&mut self, many: usize) {
        self.guard.close();
        self.mark = PendingMark::default();
        self.shown = if many > 1 { Shown::Many(many) } else { Shown::Empty };
        self.head = None;
        self.atts.clear();
        self.from_html = false;
        self.body.set_text("");
        self.geo.lines_for = None;
        self.scroll.set_offset((0.0, 0.0));
        self.reset_extras();
    }

    fn reset_extras(&mut self) {
        self.flip_light = false;
        self.flipped_cards.clear();
        // another message: a drag of the old one ends (nothing scrolls the new one)
        self.drag_at = None;
        self.selecting = false;
        self.edge_armed = false;
        self.source_mode = false;
        self.quote_at = None;
        self.quote_open = false;
        self.quote_full.clear();
        self.html = false;
        self.banners.clear();
        self.brand_tip = None;
        self.card_brand_tips.clear();
        self.conv = None;
        self.cards.clear();
        self.card_frac.clear();
        self.row_frac.clear();
        self.anchor = None;
        self.line_anchor = None;
        self.conv_anchor = None;
        self.open_scroll = false;
        self.kb_focus = false;
        self.quick_who.clear();
        self.conv_hidden.clear();
        self.similar = false;
        self.page_top = 0.0;
        self.card_slots.clear();
        self.card_stills = false;
        self.sel_card = None;
        self.bump_gesture();
        self.reveal_new = None;
        self.scroll_goal = None;
        self.checks_scroll = None;
        self.scroll_from = None;
        self.geo.cards.clear();
        self.geo.card_bodies.clear();
        self.geo.subject_bottom = 0.0;
        self.still = None;
        self.show_still = false;
        self.web_waiting = false;
        self.web_fresh = false;
        self.geo.web = None;
        self.geo.parts.clear();
        self.geo.detail_values.clear();
        self.detail_selected = None;
    }

    /// Message `id` is opening; `listed` is the list's copy (the header shows at once). Answers
    /// the open's number for the load to bring back.
    pub fn opening(&mut self, id: &str, listed: Option<&Value>, me: &[String]) -> u64 {
        let seq = self.guard.begin(id);
        self.mark = PendingMark::default();
        self.head = listed.map(|m| head_of(m, me));
        self.atts.clear();
        self.from_html = false;
        self.body.set_text("");
        self.geo.lines_for = None;
        self.shown = Shown::Loading;
        self.scroll.set_offset((0.0, 0.0));
        self.reset_extras();
        seq
    }

    /// The load for open `seq` of `id` landed. False: it is not the current open (dropped).
    pub fn landed(&mut self, seq: u64, id: &str, res: Result<&Value, String>, me: &[String], hide_inline: bool) -> bool {
        if !self.guard.accepts(seq, id) { return false; }
        self.clear_detail_selection();
        self.geo.detail_values.retain(|v| v.key.0.is_some());
        match res {
            Ok(m) => {
                self.head = Some(head_of(m, me));
                self.atts = atts_of(m, hide_inline);
                self.set_message_text(m);
                self.fresh = true;
                self.shown = Shown::Ready;
            }
            Err(e) => {
                self.shown = Shown::Failed(e);
                self.atts.clear();
                self.body.set_text("");
            }
        }
        true
    }

    pub fn set_message_text(&mut self, m: &Value) {
        let (text, from_html) = body_of(m);
        self.from_html = from_html;
        self.set_body_text(&text);
        self.geo.lines_for = None;
    }

    /// Sets the text body: the quoted history of a received message (`fold_text`) is left out
    /// until the pill opens it.
    fn set_body_text(&mut self, text: &str) {
        self.quote_open = false;
        match fold_text(text) {
            Some(at) => {
                self.quote_full = text.to_string();
                self.quote_at = Some(at);
                self.body.set_text(text[..at].trim_end());
            }
            None => { self.quote_full.clear(); self.quote_at = None; self.body.set_text(text); }
        }
    }

    pub fn replace_body_text(&mut self, text: &str, source: bool) {
        self.source_mode = source;
        if source {
            self.quote_at = None;
            self.quote_open = false;
            self.body.set_text(text);
        } else {
            self.set_body_text(text);
        }
        self.geo.lines_for = None;
        self.line_anchor = None;
        self.conv_anchor = None;
        self.checks_scroll = None;
        self.scroll.set_offset((0.0, 0.0));
    }

    /// Shows or folds the quoted history of a text body. False: this body has none.
    pub fn toggle_quote(&mut self) -> bool {
        let Some(at) = self.quote_at else { return false };
        self.quote_open = !self.quote_open;
        let text = if self.quote_open { self.quote_full.clone() } else { self.quote_full[..at].trim_end().to_string() };
        self.body.set_text(&text);
        self.geo.lines_for = None;
        self.line_anchor = None;
        self.conv_anchor = None;
        self.fresh = true;
        true
    }

    /// The open message's body is loaded and shown.
    pub fn is_ready(&self) -> bool { matches!(self.shown, Shown::Ready) }

    pub fn is_empty(&self) -> bool { matches!(self.shown, Shown::Empty | Shown::Many(_)) }

    /// Whether the open message's header shows its full To/Cc list (its "to me" line was clicked).
    pub fn recipients_open(&self) -> bool {
        self.guard.current().is_some_and(|id| self.recips_open.contains(id))
    }

    /// The header's "to me" line was clicked: show or fold the full recipient list. Kept per
    /// message, so another open (or this one again) finds its own state.
    pub fn clear_recipients(&mut self) {
        self.clear_detail_selection();
        self.recips_open.clear();
        self.detail_messages.clear();
    }

    pub fn toggle_recipients(&mut self) {
        let Some(id) = self.guard.current().map(str::to_string) else { return };
        self.toggle_message_details(id, None);
    }

    pub fn toggle_card_details(&mut self, key: usize) {
        let Some(id) = self.detail_messages.get(key).cloned() else { return };
        let Some(i) = self.conv.as_ref().and_then(|c| c.cards.iter().position(|card| card.id == id)) else { return };
        self.anchor_card(i);
        self.toggle_message_details(id, Some(key));
    }

    fn toggle_message_details(&mut self, id: String, owner: Option<usize>) {
        if self.recips_open.remove(&id) {
            if self.detail_selected.is_some_and(|(key, _)| key == owner) {
                self.clear_detail_selection();
            }
            self.geo.detail_values.retain(|v| v.key.0 != owner);
        } else { self.recips_open.insert(id); }
    }

    fn card_detail_key(&mut self, id: &str) -> usize {
        if let Some(key) = self.detail_messages.iter().position(|saved| saved == id) { return key; }
        let key = self.detail_messages.len();
        self.detail_messages.push(id.into());
        key
    }

    fn clear_detail_selection(&mut self) {
        if self.detail_selected.is_some() { self.release(); }
        self.detail_selected = None;
    }

    /// The toolbar button at a point.
    pub fn tool_at(&self, x: f32, y: f32) -> Option<Tool> {
        self.geo.tools.iter().find(|(t, r)| r.contains(x, y) && !(*t == Tool::ReplyAll && reply_halves(*r).1.contains(x, y))).map(|(t, _)| *t)
    }

    /// Whether a point is on Reply all's menu half.
    pub fn on_reply_menu(&self, x: f32, y: f32) -> bool {
        self.tool_rect(Tool::ReplyAll).is_some_and(|r| reply_halves(r).1.contains(x, y))
    }

    /// The pane's content area (below the toolbar) on screen.
    pub fn view_rect(&self) -> Rect { self.geo.view }

    pub(super) fn hidden_tools(&self) -> &[Tool] { self.geo.hidden_tools }

    pub fn tool_rect(&self, t: Tool) -> Option<Rect> { self.geo.tools.iter().find(|(x, _)| *x == t).map(|(_, r)| *r) }

    pub(super) fn tool_in_view(&self, t: Tool, pane: Rect) -> Option<Rect> {
        self.tool_rect(t).filter(|r| r.x >= pane.x && r.y >= pane.y
            && r.right() <= pane.right() && r.bottom() <= pane.bottom())
    }

    pub fn view(&self) -> Rect { self.geo.view }

    /// The pane's other part at a point (banner buttons, cards, conversation rows).
    pub fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        if !self.geo.view.contains(x, y) { return None; }
        self.geo.parts.iter().find(|(_, r)| r.contains(x, y)).map(|(p, _)| *p)
    }

    pub fn part_rect(&self, p: Part) -> Option<Rect> {
        self.geo.parts.iter().filter(|(part, _)| *part == p).find_map(|(_, r)| clip_to_view(*r, self.geo.view))
    }

    pub(super) fn card_details_probe(&self, id: &str) -> (bool, Option<[f32; 2]>) {
        let at = self.detail_messages.iter().position(|saved| saved == id)
            .and_then(|key| self.part_rect(Part::CardDetails(key)));
        (self.recips_open.contains(id), at.map(|r| [r.cx(), r.cy()]))
    }

    pub fn attachment_tip(&self, part: Part) -> Option<&str> {
        self.geo.attachment_tips.get(&part).map(String::as_str)
    }

    /// Where the HTML view goes this frame (on screen, clipped to the view); None when the body
    /// is not shown in it.
    pub fn web_slot(&self) -> Option<Rect> { self.geo.web }

    /// A parked page must wrap at the same width it has when visible.
    pub fn card_page_width(&self, id: &str) -> f32 {
        self.card_column_w + self.page_outset(self.flipped_cards.contains(id))
    }

    /// Whether a point is on the HTML view's slot.
    pub fn in_web(&self, x: f32, y: f32) -> bool { self.geo.web.is_some_and(|r| r.contains(x, y)) }

    /// A point on screen in the body's own px, when it is over the scrolled view.
    fn in_body(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let (cx, cy) = self.scroll.to_content(self.geo.view, x, y)?;
        Some((cx as f32 - self.geo.body.x, cy as f32 - self.geo.body.y))
    }

    /// Whether a point is on the text of a plain-text message (drawn here, not in the page): the
    /// body's own menu opens there (`window/body_ctx.rs`).
    pub fn on_text(&self, x: f32, y: f32) -> bool {
        if self.shown != Shown::Ready || self.html || self.geo.lines.is_empty() || !self.geo.view.contains(x, y) { return false; }
        self.in_body(x, y).is_some_and(|(bx, by)| bx >= -8.0 && by >= -8.0 && bx <= self.geo.body.w + 8.0 && by <= self.geo.body.h + 8.0)
    }

    /// The expanded card whose text (a card drawn as text, not in a page) is under a point.
    /// The conversation card under a point (its header, a collapsed row, its body), by index.
    pub fn card_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.geo.view.contains(x, y) { return None; }
        let (_, cy) = self.scroll.to_content(self.geo.view, x, y)?;
        let cy = cy as f32;
        self.geo.cards.iter().find(|&&(_, top, _, bottom)| cy >= top && cy < bottom).map(|&(i, ..)| i)
    }

    pub fn card_text_at(&self, x: f32, y: f32) -> Option<String> {
        let (cx, cy) = self.scroll.to_content(self.geo.view, x, y)?;
        let (id, _) = self.geo.card_bodies.iter().find(|(_, r)| r.contains(cx as f32, cy as f32))?;
        self.cards.get(id).filter(|b| !b.lines.is_empty()).map(|_| id.clone())
    }

    /// Where a menu from the keyboard opens on an expanded card's text: under its caret's line,
    /// on screen (the card text's top left when that line is scrolled out). None: the card shows
    /// no text here.
    pub fn card_caret_point(&self, id: &str) -> Option<(f32, f32)> {
        let b = self.cards.get(id).filter(|b| !b.lines.is_empty())?;
        let r = self.geo.card_bodies.iter().find(|(i, _)| i == id).map(|(_, r)| *r)?;
        let v = self.geo.view;
        let line = b.text.caret_line().and_then(|i| b.lines.get(i)).map(|l| l.y + l.height).unwrap_or(0.0);
        let (x, y) = self.scroll.to_area(v, (r.x as f64, (r.y + line) as f64));
        let at = (x + 4.0, y);
        if v.contains(at.0, at.1) { return Some(at); }
        let (x, y) = self.scroll.to_area(v, (r.x as f64, r.y as f64));
        Some((x.clamp(v.x, v.right() - 1.0) + 4.0, y.clamp(v.y, v.bottom() - 1.0)))
    }

    /// An expanded card's selected text, and Select all on it.
    pub fn card_selected_text(&self, id: &str) -> String { self.cards.get(id).map(|b| b.text.selected_text().to_string()).unwrap_or_default() }
    pub fn card_select_all(&mut self, id: &str) { if let Some(b) = self.cards.get_mut(id) { b.text.select_all(); } }

    /// Where a menu from the keyboard opens on the text body: under the caret's line, on screen
    /// (the view's top left when that line is scrolled out).
    pub fn text_caret_point(&self) -> Option<(f32, f32)> {
        if self.shown != Shown::Ready || self.html || self.geo.lines.is_empty() { return None; }
        let v = self.geo.view;
        let at = self.body.caret_line().and_then(|i| self.geo.lines.get(i)).map(|l| {
            let (x, y) = self.scroll.to_area(v, ((self.geo.body.x) as f64, (self.geo.body.y + l.y + l.height) as f64));
            (x + 4.0, y)
        });
        Some(at.filter(|(x, y)| v.contains(*x, *y)).unwrap_or((v.x + 16.0, v.y + 16.0)))
    }

    /// A press in the view: starts a selection in the body (the open message's, or an expanded
    /// card's text). True when it was a body's.
    pub fn press(&mut self, x: f32, y: f32, mods: mdshared_ui::keys::Mods, clicks: u32) -> bool {
        if self.geo.view.contains(x, y) {
            if let Some(value) = self.geo.detail_values.iter().find(|v| v.rect.contains(x, y)) {
                if self.detail_selected != Some(value.key) || self.detail_text.text() != value.text {
                    self.detail_text.set_text(&value.text);
                    self.detail_text.set_wrap(Wrap::Anywhere);
                }
                self.detail_text.set_lines(&value.lines);
                self.detail_text.press(&value.lines, x - value.rect.x, y - value.rect.y, mods, clicks.min(3) as u8);
                self.detail_selected = Some(value.key);
                self.sel_card = None;
                self.selecting = true;
                return true;
            }
        }
        self.detail_selected = None;
        if let Some((cx, cy)) = self.scroll.to_content(self.geo.view, x, y) {
            let (cx, cy) = (cx as f32, cy as f32);
            if let Some((id, r)) = self.geo.card_bodies.iter().find(|(_, r)| r.contains(cx, cy)).cloned() {
                let Some(b) = self.cards.get_mut(&id) else { return false };
                if b.lines.is_empty() { return false; }
                b.text.press(&b.lines, cx - r.x, cy - r.y, mods, clicks.min(3) as u8);
                self.sel_card = Some(id);
                // this press is the latest gesture
                self.bump_gesture();
                self.sel_stamp = Some(self.gesture);
                self.selecting = true;
                return true;
            }
        }
        self.sel_card = None;
        if self.shown != Shown::Ready || self.html || self.geo.lines.is_empty() { return false; }
        let Some((bx, by)) = self.in_body(x, y) else { return false };
        self.body.press(&self.geo.lines, bx, by, mods, clicks.min(3) as u8);
        self.selecting = true;
        true
    }

    pub fn drag(&mut self, x: f32, y: f32) -> bool {
        if !self.selecting { return false; }
        if let Some(key) = self.detail_selected {
            if let Some(value) = self.geo.detail_values.iter().find(|v| v.key == key) {
                self.detail_text.drag(&value.lines, x - value.rect.x, y - value.rect.y);
            }
            return true;
        }
        self.drag_at = Some((x, y));
        let Some((cx, cy)) = self.scroll.viewport().to_content_clamped(self.geo.view, x, y) else { return false };
        if let Some(id) = self.sel_card.clone() {
            let Some(r) = self.geo.card_bodies.iter().find(|(i, _)| *i == id).map(|(_, r)| *r) else { return false };
            let Some(b) = self.cards.get_mut(&id) else { return false };
            b.text.drag(&b.lines, cx as f32 - r.x, cy as f32 - r.y);
            return true;
        }
        let (bx, by) = (cx as f32 - self.geo.body.x, cy as f32 - self.geo.body.y);
        self.body.drag(&self.geo.lines, bx, by);
        true
    }

    /// How far one tick of the edge scroll moves the view: negative while a selection drag is
    /// held above the view, positive below it, faster the farther out (4 to 48 px a tick); 0
    /// with no drag, the pointer inside the view, or no more to scroll that way.
    pub fn edge_step(&self) -> f32 {
        if !self.selecting { return 0.0; }
        let Some((_, y)) = self.drag_at else { return 0.0 };
        let v = self.geo.view;
        if v.h <= 0.0 { return 0.0; }
        let d = if y < v.y { y - v.y } else if y >= v.bottom() { y - v.bottom() + 1.0 } else { return 0.0 };
        let oy = self.scroll.offset().1 as f32;
        let max = self.scroll.max().1 as f32;
        if (d < 0.0 && oy <= 0.0) || (d > 0.0 && oy >= max) { return 0.0; }
        (d.abs() * 0.5 + 4.0).min(48.0).copysign(d)
    }

    /// A tick of the edge scroll ([`EDGE_TIMER`]): the view moves by [`edge_step`](Self::edge_step) and the
    /// selection follows the held pointer onto the text scrolled in. False when there was nothing
    /// to do (the timer stops).
    pub fn edge_tick(&mut self) -> bool {
        let step = self.edge_step();
        let Some((x, y)) = self.drag_at.filter(|_| step != 0.0) else { return false };
        let off = (self.scroll.offset().1 as f32 + step).clamp(0.0, self.scroll.max().1 as f32);
        self.anchor = None;
        self.line_anchor = None;
        self.conv_anchor = None;
        self.open_scroll = false;
        self.reveal_new = None;
        self.scroll_goal = None;
        self.checks_scroll = None;
        self.scroll.set_offset((0.0, f64::from(off)));
        self.drag(x, y);
        true
    }

    pub fn release(&mut self) -> bool {
        let was = self.selecting;
        self.selecting = false;
        self.drag_at = None;
        self.edge_armed = false;
        if self.detail_selected.is_some() {
            self.detail_text.release();
            return was;
        }
        match self.sel_card.as_ref().and_then(|id| self.cards.get_mut(id)) {
            Some(b) => b.text.release(),
            None => self.body.release(),
        }
        was
    }

    /// The text under the keyboard's Ctrl+C / Ctrl+A: the card being selected, else the body.
    pub fn selection_text(&mut self) -> &mut SelectableText {
        if self.detail_selected.is_some() { return &mut self.detail_text; }
        match self.sel_card.clone().and_then(|id| self.cards.get_mut(&id)) {
            Some(b) => &mut b.text,
            None => &mut self.body,
        }
    }

    /// Shift with an arrow, Home or End while text is selected: the selection grows or shrinks
    /// from its caret (the toolkit's keys). True: the key was taken (nothing is selected: false,
    /// and the key scrolls as before).
    pub fn refine_selection(&mut self, name: &mdshared_ui::keys::KeyName, mods: mdshared_ui::keys::Mods) -> bool {
        use mdshared_ui::keys::KeyName as K;
        let refining = mods.shift && !mods.alt && matches!(name, K::Left | K::Right | K::Up | K::Down | K::Home | K::End)
            && (!mods.ctrl || matches!(name, K::Home | K::End));
        let card = self.sel_card.as_ref().is_some_and(|id| self.cards.contains_key(id));
        if (self.html && !card && self.detail_selected.is_none()) || !refining || !self.selection_text().has_selection() { return false; }
        self.selection_text().key(name, mods);
        if self.detail_selected.is_none() { self.reveal_caret(); }
        true
    }

    /// Scrolls the least that brings the caret's line of the selected text into view.
    fn reveal_caret(&mut self) {
        let span = match self.sel_card.clone().and_then(|id| self.cards.get(&id).map(|b| (id, b))) {
            Some((id, b)) => {
                let top = self.geo.card_bodies.iter().find(|(i, _)| *i == id).map(|(_, r)| r.y);
                top.zip(b.text.caret_line().and_then(|i| b.lines.get(i))).map(|(t, l)| (t + l.y, l.height))
            }
            None => self.body.caret_line().and_then(|i| self.geo.lines.get(i)).map(|l| (self.geo.body.y + l.y, l.height)),
        };
        let Some((y, h)) = span else { return };
        let oy = self.scroll.offset().1 as f32;
        let off = tv::reveal(y, y + h, oy, self.geo.view.h, self.geo.content_h);
        self.checks_scroll = None;
        self.anchor = None;
        self.line_anchor = None;
        self.conv_anchor = None;
        self.open_scroll = false;
        self.reveal_new = None;
        self.scroll_goal = None;
        self.scroll.set_offset((0.0, f64::from(off)));
    }

    pub(super) fn scroll_extent(&self) -> super::kit::scroll::Extent {
        let area = if self.is_empty() { Rect::default() } else { self.geo.view };
        super::kit::scroll::Extent { area, content: self.scroll.content().1, view: self.scroll.view().1, offset: self.scroll.offset().1 }
    }

    /// Whether the pointer at (`x`, `y`) is on the reader's scrollbar (its track, thumb included),
    /// or the bar is held: the bar's arrow, never the body's text cursor.
    pub(super) fn over_bar(&self, x: f32, y: f32) -> bool {
        self.bar.holding() || self.scroll_extent().bar().is_some_and(|(track, _)| track.contains(x, y))
    }

    pub(super) fn scroll_to(&mut self, offset: f64) {
        self.checks_scroll = None;
        self.open_scroll = false;
        self.anchor = None;
        self.line_anchor = None;
        self.conv_anchor = None;
        self.reveal_new = None;
        self.scroll_goal = None;
        self.scroll_from = None;
        self.scroll.set_offset((self.scroll.offset().0, offset));
    }

    /// The wheel scrolls the pane; a held card lets go.
    pub fn wheel(&mut self, dx: f32, dy: f32) -> bool {
        self.checks_scroll = None;
        // the keyboard's ring does not follow a wheel: the action keys go back to the open message
        self.kb_focus = false;
        self.anchor = None;
        self.line_anchor = None;
        self.conv_anchor = None;
        self.open_scroll = false;
        self.reveal_new = None;
        self.scroll_goal = None;
        self.scroll.wheel(f64::from(dx), f64::from(dy), false)
    }

    /// A scroll key (arrows, pages, Home, End); a held card lets go.
    pub fn scroll_key(&mut self, name: mdshared_ui::keys::KeyName, mods: mdshared_ui::keys::Mods) -> bool {
        self.checks_scroll = None;
        self.anchor = None;
        self.line_anchor = None;
        self.conv_anchor = None;
        self.open_scroll = false;
        self.reveal_new = None;
        self.scroll_goal = None;
        let moved = self.scroll.key(name, mods);
        // the ring's card scrolled out of the view: the ring goes, as with the wheel (the toolbar
        // and keys never act on a card that cannot be seen)
        if self.kb_focus && !self.ring_in_view() { self.kb_focus = false; }
        moved
    }

    /// The entry the keyboard's ring is on (a card, a divider) shows in the view, as last laid
    /// out (before any layout: taken as shown).
    pub fn ring_in_view(&self) -> bool {
        let Some(c) = self.conv.as_ref() else { return false };
        let i = match c.focus_entry() { Entry::Card(i) => i, Entry::More { first, .. } => first };
        self.card_in_view(i)
    }

    /// Card `i` shows in the view, as last laid out (before any layout: taken as shown).
    pub fn card_in_view(&self, i: usize) -> bool {
        let Some(&(_, top, _, bottom)) = self.geo.cards.iter().find(|(c, ..)| *c == i) else { return true };
        let start = self.scroll.offset().1 as f32;
        let end = start + self.geo.view.h;
        self.geo.view.h <= 0.0 || (bottom > start && top < end)
    }

    /// The conversation's card `id` is here and shows in the view.
    pub fn card_id_in_view(&self, id: &str) -> bool {
        self.conv.as_ref().and_then(|c| c.index_of(id)).is_some_and(|i| self.card_in_view(i))
    }

    /// The card whose text the keyboard's menu (Shift+F10) opens on: the one whose text was last
    /// pressed in, while that press is still the reader's latest gesture (a keyboard ring set since
    /// wins) and the card is in view. A caret or selection in a card scrolled away, or one older
    /// than the ring, is no target: the menu goes by the ring, else the reader's scope.
    pub fn text_card(&self) -> Option<&str> {
        let id = self.sel_card.as_deref().filter(|_| self.sel_stamp == Some(self.gesture) && !self.kb_focus)?;
        self.card_text_in_view(id).then_some(id)
    }

    /// A gesture happened (a press, a wheel, a key, a ring, another message, the source): any
    /// earlier press in a card's text is no longer the latest (`text_card`).
    pub fn bump_gesture(&mut self) { self.gesture = self.gesture.wrapping_add(1); }

    /// The keyboard changed the selection in `sel_card`'s text (Shift+arrows, Ctrl+A): that text
    /// is the latest gesture again.
    pub fn restamp_selection(&mut self) {
        if self.sel_card.is_some() { self.sel_stamp = Some(self.gesture); }
    }

    /// Card `id` is expanded with its text drawn, and some of that text shows in the view (a
    /// collapsed card's header alone is not enough).
    pub fn card_text_in_view(&self, id: &str) -> bool {
        let Some(i) = self.conv.as_ref().and_then(|c| c.index_of(id)) else { return false };
        if !self.conv.as_ref().is_some_and(|c| c.is_open(i)) || self.cards.get(id).map_or(true, |b| b.lines.is_empty()) { return false; }
        let Some(r) = self.geo.card_bodies.iter().find(|(k, _)| k == id).map(|(_, r)| *r) else { return false };
        let start = self.scroll.offset().1 as f32;
        r.h > 0.0 && r.bottom() > start && r.y < start + self.geo.view.h
    }

    // ---------------- the conversation ----------------

    pub(super) fn check_scroll_offset(&self) -> f64 { self.checks_scroll.unwrap_or(self.scroll.offset().1) }

    pub(super) fn restore_check_scroll(&mut self, offset: f64) {
        self.open_scroll = false;
        self.checks_scroll = Some(offset);
    }

    /// How far card `i`'s row is in (a divider that unfolded lets its rows grow in): 0..1.
    pub fn row(&self, i: usize) -> f32 { self.row_frac.get(&i).copied().unwrap_or(1.0) }

    /// How far card `i` is open this frame (0 collapsed, 1 expanded).
    pub fn frac(&self, i: usize) -> f32 {
        self.card_frac.get(&i).copied().unwrap_or_else(|| if self.conv.as_ref().is_some_and(|c| c.is_open(i)) { 1.0 } else { 0.0 })
    }

    /// Card `i`'s top and its header's bottom on screen, as last drawn (a divider's for its first card).
    pub fn card_screen(&self, i: usize) -> Option<(f32, f32)> {
        let &(_, top, head, _) = self.geo.cards.iter().find(|(c, ..)| *c == i)?;
        let oy = self.scroll.offset().1 as f32;
        Some((self.geo.view.y + top - oy, self.geo.view.y + head - oy))
    }

    /// Expanded cards whose last laid-out bounds intersect the reader viewport (plus `margin`
    /// logical px above and below). Returns `None` before the first layout pass.
    pub fn near_viewport_cards(&self, margin: f32) -> Option<std::collections::HashSet<String>> {
        let conv = self.conv.as_ref()?;
        if self.geo.cards.is_empty() || self.geo.view.h <= 0.0 || self.geo.view.w <= 0.0 {
            return None;
        }
        let start = self.scroll.offset().1 as f32 - margin.max(0.0);
        let end = self.scroll.offset().1 as f32 + self.geo.view.h + margin.max(0.0);
        let mut out = std::collections::HashSet::new();
        for &(i, top, _, bottom) in &self.geo.cards {
            if bottom <= start || top >= end || !conv.is_open(i) || conv.is_folded(i) || self.frac(i) <= 0.0 {
                continue;
            }
            if let Some(card) = conv.cards.get(i) {
                out.insert(card.id.clone());
            }
        }
        Some(out)
    }

    /// Unread messages whose expanded card has loaded and intersects the current viewport.
    pub fn visible_unread_cards(&self) -> impl Iterator<Item = &str> {
        let start = self.scroll.offset().1 as f32;
        let end = start + self.geo.view.h;
        self.geo.cards.iter().filter_map(move |&(i, top, _, bottom)| {
            let conv = self.conv.as_ref()?;
            let card = conv.cards.get(i)?;
            if self.geo.view.w <= 0.0 || end <= start || bottom <= start || top >= end
                || !card.unread || card.draft || !conv.is_open(i) || conv.is_folded(i) || self.frac(i) <= 0.0
            {
                return None;
            }
            let ready = if i == conv.main { self.is_ready() && self.guard.is_open(&card.id) }
                else { self.cards.get(&card.id).is_some_and(|body| body.state == Shown::Ready) };
            ready.then_some(card.id.as_str())
        })
    }

    /// Holds card `i` where it is in the view now: its header stays put while it opens or closes
    /// and while bodies above it load.
    pub fn anchor_card(&mut self, i: usize) {
        self.checks_scroll = None;
        self.conv_anchor = None;
        let oy = self.scroll.offset().1 as f32;
        if let Some(&(_, top, ..)) = self.geo.cards.iter().find(|(c, ..)| *c == i) { self.anchor = Some((i, top - oy)); }
    }

    /// Scrolls the least that brings card `i`'s header into view (the keyboard went there), and
    /// holds it there.
    pub fn reveal_card(&mut self, i: usize) {
        self.checks_scroll = None;
        let Some(&(_, top, head, _)) = self.geo.cards.iter().find(|(c, ..)| *c == i) else { return };
        let oy = self.scroll.offset().1 as f32;
        let off = tv::reveal(top - 8.0, head + 8.0, oy, self.geo.view.h, self.geo.content_h);
        self.scroll.set_offset((0.0, f64::from(off)));
        self.anchor = Some((i, top - off));
    }

    /// The view is at (or near) the end of the conversation: new mail coming in may scroll to it.
    pub fn near_bottom(&self) -> bool {
        let oy = self.scroll.offset().1 as f32;
        self.geo.content_h - (oy + self.geo.view.h) <= 120.0
    }

    /// The first card that reaches into the view, and how far under the view's top it starts
    /// (holding it keeps the view still while a card above it goes).
    pub fn first_visible(&self) -> Option<(usize, f32)> {
        let oy = self.scroll.offset().1 as f32;
        self.geo.cards.iter().find(|(_, _, _, bottom)| *bottom > oy).map(|&(i, top, ..)| (i, top - oy))
    }

    #[cfg(test)]
    pub(crate) fn set_test_card_geometry(&mut self, cards: Vec<(usize, f32, f32, f32)>) {
        self.geo.cards = cards;
    }

    #[cfg(test)]
    pub(crate) fn set_test_view(&mut self, view: Rect) {
        self.geo.view = view;
    }

    /// The ids of the expanded cards other than the open message's.
    pub fn other_open(&self) -> Vec<String> {
        let Some(c) = self.conv.as_ref() else { return Vec::new() };
        c.opened().into_iter().filter(|&i| i != c.main).filter_map(|i| c.cards.get(i).map(|k| k.id.clone())).collect()
    }
}

/// Clamps a point to a view and turns it into content px (a drag past the view's edge keeps
/// selecting along it).
trait Clamped {
    fn to_content_clamped(&self, area: Rect, x: f32, y: f32) -> Option<(f64, f64)>;
}

impl Clamped for mdshared_ui::viewport::Viewport {
    fn to_content_clamped(&self, area: Rect, x: f32, y: f32) -> Option<(f64, f64)> {
        if area.w <= 0.0 || area.h <= 0.0 { return None; }
        let x = x.clamp(area.x, area.right() - 0.5);
        let y = y.clamp(area.y, area.bottom() - 0.5);
        self.to_content(area, x, y)
    }
}

// ---------------- drawing ----------------

/// How the pane is drawn just now.
pub struct Look {
    pub toolbar: ToolbarAt,
    /// The top bar shared with the Assistant drawer, ending at the content's right edge.
    pub assistant_bar: Option<Rect>,
    /// The pane is off and the message took the list's place: a Back button leads the toolbar.
    pub back: bool,
    pub focused: bool,
    pub pointer_in: bool,
    pub high_contrast: bool,
    /// Settings > Appearance > Show toolbar labels (every button says its name while there is room).
    pub labels: bool,
    /// Settings > Composing > Quick reply: the reply bar under a conversation's open message.
    pub quick_reply: bool,
    pub blocked_tools: Vec<Tool>,
    pub selection_actions: [(&'static str, bool); 5],
    /// The open message is in Junk: the Spam button is Not spam.
    pub not_spam: bool,
    /// What the pane says with no message in it, from the list's state.
    pub idle: Idle,
    /// What the toolbar acts on while a similar-emails group is open (the mockup's label beside
    /// it): "All 3" for the whole group, "This message" while the keyboard is on a card.
    pub scope: Option<String>,
}

/// The reader with no message, by the list's state (A3: the two panes agree).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Idle {
    /// Rows to choose from: "Choose a message in the list" and the moving keys.
    Choose,
    /// The list is empty: what can be done instead (compose, search, the shortcuts) and their
    /// keys (`single_keys`: Settings' single-key shortcuts are on).
    Empty { single_keys: bool },
    /// The list is still loading: nothing to say yet.
    Blank,
}

/// The page's own side margin (main.rs page: messageSpacing auto/always).
const WEB_MARGIN: f32 = 16.0;

impl Reader {
    /// Usually the page margin aligns its text with the sender. A light page
    /// on a dark background has a visible edge, which aligns with the banner.
    fn page_outset(&self, flipped: bool) -> f32 {
        if self.light_on_dark.is_some_and(|always| !crate::message_dark(true, always, flipped)) {
            0.0
        } else { WEB_MARGIN }
    }
}

/// The slot of a page wider than the body column. In a conversation the open message sits in a
/// framed card (`pad` in from each side, its text a further 15 px in), and the slot stays inside
/// that inner area so the page never crosses the border; a single message has no card and takes
/// the reader's width less its margin.
fn wide_slot(conv: bool, pad: f32, w: f32, y: f32, h: f32) -> Rect {
    if conv { Rect::new(pad + 15.0, y, (w - 2.0 * (pad + 15.0)).max(80.0), h) } else { Rect::new(pad / 2.0, y, w - pad, h) }
}

const LEFT_TOOLS: [Tool; 10] = [Tool::Reply, Tool::ReplyAll, Tool::Forward, Tool::Archive, Tool::Delete, Tool::Spam, Tool::Move, Tool::Tag, Tool::Unread, Tool::Star];
const PRIORITY: [Tool; 12] = [Tool::Reply, Tool::ReplyAll, Tool::Forward, Tool::Archive, Tool::Delete, Tool::Move, Tool::Newer, Tool::Older, Tool::Tag, Tool::Unread, Tool::Star, Tool::Spam];

// The mockups' two labels (Reply and Move), then the most used.
const LABEL_ORDER: [Tool; 10] = [Tool::Reply, Tool::Move, Tool::Archive, Tool::Delete, Tool::Forward, Tool::ReplyAll, Tool::Tag, Tool::Spam, Tool::Unread, Tool::Star];
const TOOL_BTN: f32 = 32.0;
const TOOL_GAP: f32 = 2.0;
const TOOL_PAD: f32 = 8.0;

pub(super) fn assistant_drawer_rect(bar: Rect) -> Rect {
    Rect::new(bar.right() - TOOL_PAD - TOOL_BTN, bar.cy() - TOOL_BTN / 2.0, TOOL_BTN, TOOL_BTN)
}

fn reserve_assistant_drawer(bar: Rect) -> Rect {
    Rect::new(bar.x, bar.y, (bar.w - TOOL_BTN - TOOL_GAP).max(0.0), bar.h)
}

fn tool_cost(t: Tool) -> f32 {
    TOOL_BTN + TOOL_GAP + match t {
        Tool::Archive => 11.0,
        Tool::Move => 23.0, // group gap and chevron
        _ => 0.0,
    }
}

fn toolbar_split(width: f32, back_width: f32) -> (&'static [Tool], &'static [Tool]) {
    let shown = super::layout::toolbar_prefix(
        width - 2.0 * TOOL_PAD - 4.0 - back_width,
        &PRIORITY.map(tool_cost),
        tool_cost(Tool::More),
        true,
    );
    PRIORITY.split_at(shown)
}

struct Toolbar {
    buttons: Vec<(Tool, Rect)>,
    labelled: Vec<Tool>,
    hidden: &'static [Tool],
}

/// The room the scope label takes beside the toolbar's buttons (none without one).
fn scope_room(p: &mut Painter, m: &Metrics, scope: Option<&str>) -> f32 {
    scope.map_or(0.0, |s| p.measure(Face::Semibold, m.text_small, s).ceil() + 2.0 * SCOPE_GAP)
}

const SCOPE_GAP: f32 = 10.0;

/// The scope label after the left group of buttons (`Look::scope`), in the accent.
fn draw_scope(p: &mut Painter, cols: &Colours, m: &Metrics, tools: &[(Tool, Rect)], bar: Rect, scope: Option<&str>) {
    let Some(text) = scope else { return };
    let right_group = |t: &Tool| matches!(t, Tool::More | Tool::Older | Tool::Newer);
    let left = tools.iter().filter(|(t, _)| !right_group(t)).map(|(_, r)| r.right()).fold(bar.x + TOOL_PAD, f32::max);
    let right = tools.iter().filter(|(t, _)| right_group(t)).map(|(_, r)| r.x).fold(bar.right(), f32::min);
    let w = p.measure(Face::Semibold, m.text_small, text);
    let x = left + SCOPE_GAP;
    if x + w > right - 4.0 { return; }
    p.text(Face::Semibold, m.text_small, x, bar.cy(), text, cols.pal.accent, w + 1.0);
}

fn toolbar(p: &mut Painter, m: &Metrics, bar: Rect, back: bool, labels: bool, not_spam: bool, reserve: f32) -> Toolbar {
    let btn = TOOL_BTN;
    let y = bar.cy() - btn / 2.0;
    let width = |p: &mut Painter, t: Tool, labelled: bool| match t.shown_label(labelled, not_spam) {
        Some(l) => 44.0 + p.measure(Face::Ui, m.text, l) + if t == Tool::Move { 18.0 } else { 0.0 },
        None if t == Tool::Move => btn + 12.0,
        None => btn,
    };
    let back_width = if back { width(p, Tool::Back, true) + TOOL_GAP + 11.0 } else { 0.0 };
    let (shown, hidden) = toolbar_split(bar.w - reserve, back_width);
    let mut room = bar.w - reserve - 2.0 * TOOL_PAD - 4.0 - back_width
        - tool_cost(Tool::More) - shown.iter().map(|&t| tool_cost(t)).sum::<f32>();
    let mut labelled = Vec::new();
    if labels {
        for t in LABEL_ORDER.into_iter().filter(|t| shown.contains(t)) {
            let more = width(p, t, true) - width(p, t, false);
            if more <= room { room -= more; labelled.push(t); }
        }
    }
    let mut buttons = Vec::new();
    let mut x = bar.x + TOOL_PAD;
    for t in back.then_some(Tool::Back).into_iter().chain(LEFT_TOOLS.into_iter().filter(|t| shown.contains(t))) {
        let w = width(p, t, labelled.contains(&t));
        if matches!(t, Tool::Reply | Tool::Archive | Tool::Move) && x > bar.x + TOOL_PAD { x += 11.0; }
        buttons.push((t, Rect::new(x, y, w, btn)));
        x += w + TOOL_GAP;
    }
    let mut rx = bar.right() - TOOL_PAD;
    for t in [Tool::More, Tool::Older, Tool::Newer] {
        if t == Tool::More || shown.contains(&t) {
            rx -= btn;
            buttons.push((t, Rect::new(rx, y, btn, btn)));
            rx -= TOOL_GAP;
        }
    }
    Toolbar { buttons, labelled, hidden }
}

/// Reply all's two halves (the action, the menu of reply kinds).
fn reply_halves(r: Rect) -> (Rect, Rect) {
    // the mock's reply-all is one plain icon button: no menu half in the toolbar
    let cw = 0.0 * menu_button::CHEVRON_W;
    (Rect::new(r.x, r.y, r.w - cw, r.h), Rect::new(r.right() - cw, r.y, cw, r.h))
}

fn draw_tools(p: &mut Painter, cols: &Colours, m: &Metrics, tools: &[(Tool, Rect)], hover: Option<Tool>, menu_hover: bool, labelled: &[Tool], blocked: &[Tool], not_spam: bool) {
    let pal = cols.pal;
    for (t, r) in tools {
        let enabled = t.works() && !blocked.contains(t);
        let ink = if enabled { pal.text } else { pal.faint };
        if *t == Tool::ReplyAll {
            let (main, chev) = reply_halves(*r);
            super::kit::nav_fill(p, &pal, super::kit::key(("tool", format!("{t:?}"))), main, m.radius, hover == Some(*t));
            super::kit::nav_fill(p, &pal, super::kit::key("tool-reply-menu"), chev, m.radius, menu_hover);
            p.icon(t.icon(), m.icon, main.cx(), main.cy(), ink);
            continue;
        }
        super::kit::nav_fill(p, &pal, super::kit::key(("tool", format!("{t:?}"))), *r, m.radius, enabled && hover == Some(*t));
        // a rule between the groups: before Archive and before Move
        if matches!(t, Tool::Archive | Tool::Move) && tools.iter().any(|(o, q)| *o != *t && q.right() < r.x && q.right() + 20.0 > r.x) {
            p.fill(Rect::new(r.x - 7.0, r.cy() - 14.0, 1.0, 28.0), pal.line);
        }
        match t.shown_label(labelled.contains(t), not_spam) {
            Some(l) => {
                p.icon(t.icon(), m.icon, r.x + 19.0, r.cy(), ink);
                p.text(Face::Ui, m.text, r.x + 33.0, r.cy(), l, ink, r.w - 35.0);
                if *t == Tool::Move { p.icon(icons::DOWN, 12.0, r.right() - 17.0, r.cy(), pal.muted); }
            }
            None if *t == Tool::Move => {
                p.icon(t.icon(), m.icon, r.x + 16.0, r.cy(), ink);
                p.icon(icons::DOWN, 12.0, r.right() - 14.0, r.cy(), pal.muted);
            }
            None => p.icon(t.icon(), m.icon, r.cx(), r.cy(), ink),
        }
    }
}

/// The selection summary (mockup mail-multiselect): three stacked cards, "N emails selected", who
/// they are from, the actions as buttons and the selection keys.
fn draw_many(p: &mut Painter, cols: &Colours, m: &Metrics, area: Rect, rd: &mut Reader, n: usize, actions: &[(&str, bool); 5]) {
    let pal = cols.pal;
    let gap = 14.0;
    // the buttons: (icon, label, a chevron after it); wrapped at 420 px with 8 px between
    let acts = [(icons::ARCHIVE, false), (icons::DELETE, false), (icons::UNREAD, false), (icons::MOVE_TO, true), (icons::TAG, true)];
    let (bh, bgap, maxw) = (32.0, 8.0, 420.0);
    let widths: Vec<f32> = acts.iter().zip(actions).map(|((_, chev), (label, _))| 41.0 + 16.0 + 8.0 + p.measure(Face::Ui, m.text, label) + if *chev { 21.0 } else { 0.0 }).collect();
    let mut rows: Vec<Vec<usize>> = vec![Vec::new()];
    let mut x = 0.0;
    for (i, w) in widths.iter().enumerate() {
        if x > 0.0 && x + bgap + w > maxw { rows.push(Vec::new()); x = 0.0; }
        x += if x > 0.0 { bgap } else { 0.0 } + w;
        rows.last_mut().unwrap().push(i);
    }
    let btn_h = rows.len() as f32 * bh + (rows.len() as f32 - 1.0) * bgap;
    let size = m.text_small;
    let parts = [(true, "Shift"), (false, " + click selects a range, "), (true, "Ctrl"), (false, " + click adds one"),
        (false, ", "), (true, "Ctrl"), (true, "A"), (false, select_all_hint(crate::mail::has_more()))];
    let line_width = |p: &mut Painter, line: &[(bool, &str)]| -> f32 {
        line.iter().map(|(key, label)| {
            let text = p.measure(Face::Ui, size, label);
            if *key { (text + 14.0).max(24.0) + 3.0 } else { text }
        }).sum()
    };
    let lines = if line_width(p, &parts) <= area.w - 16.0 {
        vec![&parts[..]]
    } else if line_width(p, &parts[..4]) <= area.w - 16.0 {
        vec![&parts[..4], &parts[5..]]
    } else {
        vec![&parts[..2], &parts[2..4], &parts[5..]]
    };
    let total = 96.0 + gap + 24.0 + gap + 20.0 + gap + btn_h + gap + 24.0 * lines.len() as f32 - 4.0;
    let mut y = (area.cy() - total / 2.0).max(area.y + 8.0);
    // the stack of three cards, 90 x 60 each, 12 px apart both ways, in a 120 x 96 box
    let bx = area.cx() - 60.0;
    for i in 0..3 {
        let card = Rect::new(bx + 10.0 + 12.0 * i as f32, y + 12.0 * i as f32, 90.0, 60.0);
        p.frame(card, m.radius + 3.0, card_fill(&pal), pal.line);
    }
    y += 96.0 + gap;
    // the emails, not the rows: two groups of three and five are "8 emails" (as their questions say)
    let emails = rd.many_emails.max(n);
    let head = format!("{emails} emails selected");
    p.text_center(Face::Semibold, tk::TEXT_LARGE_TITLE, Rect::new(area.x, y, area.w, 24.0), &head, pal.text);
    y += 24.0 + gap;
    p.text_center(Face::Ui, m.text, Rect::new(area.x + 12.0, y, (area.w - 24.0).max(0.0), 20.0), &rd.many_from, pal.muted);
    y += 20.0 + gap;
    for row in &rows {
        let w: f32 = row.iter().map(|i| widths[*i]).sum::<f32>() + (row.len() as f32 - 1.0) * bgap;
        let mut x = area.cx() - w / 2.0;
        for &i in row {
            let r = Rect::new(x, y, widths[i], bh);
            let (label, enabled) = actions[i];
            let hot = enabled && rd.hover_part == Some(Part::Sel(i as u8));
            p.frame(r, m.radius, if hot { pal.hover } else { pal.pane }, pal.line);
            let (icon, chev) = acts[i];
            let ink = if enabled { pal.text } else { pal.faint };
            p.icon(icon, 16.0, r.x + 20.5 + 8.0, r.cy(), ink);
            p.text(Face::Ui, m.text, r.x + 20.5 + 24.0, r.cy(), label, ink, r.w);
            if chev { p.icon(icons::DOWN, 10.0, r.right() - 20.5 - 4.0, r.cy(), if enabled { pal.muted } else { ink }); }
            if enabled { rd.geo.parts.push((Part::Sel(i as u8), r)); }
            x += widths[i] + bgap;
        }
        y += bh + bgap;
    }
    y += gap - bgap;
    for line in lines {
        let mut x = area.cx() - line_width(p, line) / 2.0;
        for &(is_key, label) in line {
            if is_key {
                let w = (p.measure(Face::Ui, size, label) + 14.0).max(24.0);
                let key = Rect::new(x, y, w, 20.0);
                p.frame(key, tk::RADIUS_SM, pal.hover, pal.line);
                p.text_center(Face::Ui, size, key, label, pal.text);
                x += w + 3.0;
            } else {
                x += p.text(Face::Ui, size, x, y + 10.0, label, pal.muted, area.w);
            }
        }
        y += 24.0;
    }
}

fn select_all_hint(has_more: bool) -> &'static str {
    if has_more { " selects loaded messages" } else { " selects all" }
}

#[test]
fn selection_hint_names_loaded_rows_when_more_exist() {
    assert_eq!(select_all_hint(true), " selects loaded messages");
    assert_eq!(select_all_hint(false), " selects all");
}

/// A card's fill (the mockups' `--card-fill`: the field on light, the bar on dark).
pub fn card_fill(pal: &mdshared_ui::theme::Palette) -> Rgb { if pal.dark { pal.bar } else { pal.field } }

/// The palette a body's skeleton is drawn with: over a held page's own ground (`web_ground`,
/// light mail in a dark app) the light or the dark one by that ground's lightness, else the app's.
fn skeleton_pal(pal: &mdshared_ui::theme::Palette, ground: Option<Rgb>) -> mdshared_ui::theme::Palette {
    match ground {
        Some(g) => Colours::new(0.2126 * f32::from(g[0]) + 0.7152 * f32::from(g[1]) + 0.0722 * f32::from(g[2]) < 128.0).pal,
        None => *pal,
    }
}

/// Where the quoted history of a received text message starts, as a byte offset: a reply's
/// "On ... wrote:" line (or the first "> " line), Outlook's "-----Original Message-----" and its
/// "From: ... Sent: ..." block. None: there is none, or nothing comes before it (a message that
/// is only a quote or a forward shows all of it).
pub fn fold_text(text: &str) -> Option<usize> {
    let lines: Vec<(usize, &str)> = {
        let mut pos = 0;
        text.split_inclusive('\n').map(|l| { let at = pos; pos += l.len(); (at, l) }).collect()
    };
    let blank = |j: usize| lines[j].1.trim().is_empty();
    for (i, &(at, line)) in lines.iter().enumerate() {
        let t = line.trim();
        let start = if line.starts_with('>') {
            // the attribution above, on one line or wrapped over two
            match (0..i).rev().find(|&j| !blank(j)) {
                Some(j) if crate::rte::html::is_attribution(lines[j].1) => Some(lines[j].0),
                Some(j) if lines[j].1.trim_end().ends_with("wrote:") => match (0..j).rev().find(|&k| !blank(k)) {
                    Some(k) if lines[k].1.trim_start().starts_with("On ") => Some(lines[k].0),
                    _ => Some(lines[j].0),
                },
                _ => Some(at),
            }
        } else if t.starts_with("-----Original Message-----") || t.starts_with("----- Original Message -----") {
            Some(at)
        } else if t.starts_with("From:")
            && lines[i + 1..].iter().take(4).any(|(_, l)| l.starts_with("Sent:") || l.starts_with("Date:"))
            && lines[i + 1..].iter().take(6).any(|(_, l)| l.starts_with("Subject:") || l.starts_with("To:")) {
            // Outlook's rule of underscores above the header block
            match (0..i).rev().find(|&j| !blank(j)) {
                Some(j) if lines[j].1.trim().len() >= 10 && lines[j].1.trim().chars().all(|c| c == '_') => Some(lines[j].0),
                _ => Some(at),
            }
        } else { None };
        if let Some(s) = start {
            return (!text[..s].trim().is_empty()).then_some(s);
        }
    }
    None
}

/// Folds the quoted history of a received HTML message behind a "\u{2022}\u{2022}\u{2022}" toggle (a `details`
/// element, so it needs no script): Gmail's `gmail_quote`, a `blockquote type="cite"` (Apple,
/// Thunderbird, with its attribution above it) and Outlook's `divRplyFwdMsg` block with what
/// follows it. A forward is left as it is, and so is a message with nothing before its quote.
/// `html` is the sanitised body. Open, the toggle reads "Hide quoted text" (as the card pill,
/// `quote_pill`, does) and a second click folds the quote again; its label follows the
/// `details` element's `open` state through `QUOTE_FOLD_CSS`, which the reader page carries in
/// its head (main.rs `page`, the one page both engines show), so it still needs no script.
pub fn fold_html(html: &str) -> std::borrow::Cow<'_, str> {
    match fold_range(html) {
        Some((a, b)) => format!("{}<details class=\"mdq-fold\" style=\"margin:10px 0\">{QUOTE_SUMMARY}{}</details>{}", &html[..a], &html[a..b], &html[b..]).into(),
        None => html.into(),
    }
}

/// The fold's toggle: "•••  Show quoted text" closed, "•••  Hide quoted text" open; the dots are
/// hidden from screen readers. The hidden label is `display:none`, so the accessible name is the
/// visible one, and `summary` reports its expanded state itself. Nothing here may name a colour,
/// a background or a stylesheet: main.rs `html_uncolored` and `full_bleed` read the body, and a
/// folded reply must be classed as the same reply unfolded.
const QUOTE_SUMMARY: &str = "<summary style=\"display:inline-block;cursor:pointer;padding:0 10px;line-height:18px;border-radius:10px;opacity:.7;font-size:12px;user-select:none\">\
<span class=\"mdq-show\"><span aria-hidden=\"true\">\u{2022}\u{2022}\u{2022}  </span>Show quoted text</span>\
<span class=\"mdq-hide\"><span aria-hidden=\"true\">\u{2022}\u{2022}\u{2022}  </span>Hide quoted text</span></summary>";

/// The fold toggle's page CSS (main.rs `page` puts it in the head, after the accessibility CSS):
/// one label per state, no disclosure marker, and a hover fill standing in for the card pill's
/// (a neutral tint, as the mail's own background can be any colour).
pub const QUOTE_FOLD_CSS: &str = "details.mdq-fold>summary::-webkit-details-marker{display:none}\
details.mdq-fold>summary:hover{opacity:1!important;background:rgba(128,128,128,.18)!important}\
details.mdq-fold[open]>summary>.mdq-show,details.mdq-fold:not([open])>summary>.mdq-hide{display:none!important}";

/// The byte range `fold_html` folds.
fn fold_range(html: &str) -> Option<(usize, usize)> {
    let lower = html.to_ascii_lowercase();
    let mut best: Option<(usize, usize)> = None;
    let mut consider = |s: usize, e: usize| { if best.is_none_or(|(a, _)| s < a) { best = Some((s, e)); } };
    // Gmail's wrapper div, with its attribution
    if let Some(a) = lower.find("<div class=\"gmail_quote") {
        if let Some(e) = element_end(&lower, a, "div") { consider(a, e); }
    }
    // a cite blockquote, with the attribution block above it
    for pat in ["<blockquote type=\"cite\"", "<blockquote class=\"gmail_quote"] {
        if let Some(a) = lower.find(pat) {
            if let Some(e) = element_end(&lower, a, "blockquote") {
                let mut s = a;
                let before = lower[..a].trim_end();
                if before.ends_with("</div>") {
                    if let Some(d) = before.rfind("<div") {
                        let seg = &before[d..];
                        if (seg.contains("wrote") || seg.contains("cite-prefix") || seg.contains("gmail_attr")) && !seg.contains("<blockquote") { s = d; }
                    }
                }
                consider(s, e);
            }
        }
    }
    // Outlook: the header block and everything after it (the rule above it and an empty
    // `appendonsend` div go too). A divRplyFwdMsg that does not open with a header block holds
    // the sender's own text, not a quote, and is left alone (a header further in is found below).
    if let Some((a, _)) = lower.match_indices("<div id=\"divrplyfwdmsg\"").find(|&(a, _)| opens_with_header(&lower, a)) {
        let s = rule_start(&lower, a);
        consider(s, fold_end(&lower, s));
    }
    // Outlook without the id: a "From: ... Sent: ..." block in bold, and the rest after it, from
    // the rule or the bordered div (Outlook's `border-top` separator) the block opens
    if let Some(f) = ["<b>from:</b>", "<b>from: </b>", "<strong>from:</strong>", "<b>from:"].iter().filter_map(|k| lower.find(k)).min() {
        let mut near_end = (f + 900).min(lower.len());
        while !lower.is_char_boundary(near_end) { near_end -= 1; }
        let near = &lower[f..near_end];
        if near.contains("sent:") && (near.contains("subject:") || near.contains("to:")) {
            let s = lower[..f].rfind("<p").into_iter().chain(lower[..f].rfind("<div")).max().filter(|&o| f - o < 300).unwrap_or(f);
            let s = rule_start(&lower, wrapper_start(&lower, s));
            consider(s, fold_end(&lower, s));
        }
    }
    let (a, b) = best?;
    // a forward is not folded, and neither is a message with nothing before the quote
    let mut cut = (a + 600).min(b);
    while !lower.is_char_boundary(cut) { cut -= 1; }
    let head = &lower[a..cut];
    if head.contains("forwarded message") || head.contains("begin forwarded") { return None; }
    visible_at(&lower, 0, a).is_some().then_some((a, b))
}

/// Where the first thing a reader sees between `from` and `to` of `lower` (lower-case HTML)
/// starts: text outside tags, comments and the `head`, `style`, `script` and `title` elements
/// (whitespace, `&nbsp;` and zero-width characters do not count), or an image.
fn visible_at(lower: &str, from: usize, to: usize) -> Option<usize> {
    let mut i = from;
    'scan: while i < to {
        let rest = &lower[i..to];
        if rest.starts_with("<!--") { i += rest.find("-->").map_or(rest.len(), |x| x + 3); continue; }
        if let Some(tag) = rest.strip_prefix('<') {
            let named = |t: &str| tag.starts_with(t) && tag[t.len()..].starts_with(['>', ' ', '\t', '\n', '\r', '/']);
            if named("img") { return Some(i); }
            if let Some(t) = ["head", "style", "script", "title"].into_iter().find(|t| named(t)) {
                let close = format!("</{t}");
                // a head left open ends where the body starts
                let to_close = rest.find(&close).map(|x| x + close.len());
                let body = if t == "head" { rest.find("<body") } else { None };
                i += match (to_close, body) { (Some(c), Some(b)) if b < c => b, (Some(c), _) => c, (None, Some(b)) => b, (None, None) => rest.len() };
                if body.is_some_and(|b| to_close.is_none_or(|c| b < c)) { continue; }
            }
            let rest = &lower[i..to];
            i += rest.find('>').map_or(rest.len(), |x| x + 1);
            continue;
        }
        for e in ["&nbsp;", "&#160;", "&#xa0;", "&zwnj;", "&zwj;", "&#8203;", "&#x200b;", "&#65279;", "&#xfeff;"] {
            if rest.starts_with(e) { i += e.len(); continue 'scan; }
        }
        let c = rest.chars().next()?;
        if !c.is_whitespace() && !matches!(c, '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}') { return Some(i); }
        i += c.len_utf8();
    }
    None
}

/// Whether the element opening at `a` of `lower` starts with a mail header block: its first
/// visible text "From:", or a short label in bold followed by more of them (a translated
/// "Von: ... Gesendet: ...").
fn opens_with_header(lower: &str, a: usize) -> bool {
    let Some(open_end) = lower[a..].find('>').map(|x| a + x + 1) else { return false };
    let end = element_end(lower, a, "div").unwrap_or(lower.len());
    let Some(v) = visible_at(lower, open_end, end) else { return false };
    let text = &lower[v..];
    if text.starts_with("from:") { return true; }
    let label = text[..text.find('<').unwrap_or(text.len())].trim_end();
    let tags = &lower[open_end..v];
    let bold = tags.contains("<b>") || tags.contains("<b ") || tags.contains("<strong") || tags.contains("font-weight:bold") || tags.contains("font-weight:700") || tags.contains("font-weight: bold") || tags.contains("font-weight: 700");
    // a translated header has more than one label ("Von:", "Gesendet:", ...)
    let mut head_end = (v + 1200).min(end);
    while !lower.is_char_boundary(head_end) { head_end -= 1; }
    let labels = [":</b>", ": </b>", ":</strong>", ": </strong>", ":</span>", ": </span>"].iter().map(|k| lower[v..head_end].matches(k).count()).sum::<usize>();
    bold && label.ends_with(':') && label.chars().count() <= 24 && labels >= 2
}

/// `s`, or the start of the rule (`<hr>`) right above it and of an empty `appendonsend` div above that.
fn rule_start(lower: &str, mut s: usize) -> usize {
    let before = lower[..s].trim_end();
    if let Some(h) = before.rfind("<hr") { if before.len() - h < 240 && !before[h..].contains("</") && visible_at(lower, h, s).is_none() { s = h; } }
    if let Some(x) = lower[..s].trim_end().strip_suffix("<div id=\"appendonsend\"></div>") { s = x.len(); }
    s
}

/// Where a fold that starts at `s` of `lower` ends: at the close tag of the element `s` sits in
/// (a `divRplyFwdMsg`, Word's `WordSection1`, the body), so the fold holds whole elements and
/// its `details` is not closed early by the wrapper's close tag. A stray close tag of an inline
/// element (`</font>`, `</b>`, `</p>` in Word's markup) does not end it, nor does a misnested
/// one (only containers are tracked); the raw text of a
/// `style` or `script` is skipped whole.
fn fold_end(lower: &str, s: usize) -> usize {
    const VOID: [&str; 15] = ["br", "hr", "img", "meta", "link", "input", "wbr", "col", "area", "base", "source", "track", "embed", "param", "frame"];
    const CONTAINER: [&str; 23] = ["body", "html", "div", "td", "th", "tr", "tbody", "thead", "tfoot", "table", "blockquote", "section", "article", "main", "center", "li", "ul", "ol", "header", "footer", "aside", "nav", "figure"];
    let mut open: Vec<&str> = Vec::new();
    let mut i = s;
    while let Some(x) = lower[i..].find('<') {
        let at = i + x;
        let rest = &lower[at..];
        if rest.starts_with("<!--") { i = at + rest.find("-->").map_or(rest.len(), |y| y + 3); continue; }
        let Some(gt) = rest.find('>') else { break };
        let tag = &rest[1..gt];
        i = at + gt + 1;
        let (closing, body) = match tag.strip_prefix('/') { Some(b) => (true, b), None => (false, tag) };
        let name = body.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("");
        if name.is_empty() || !name.starts_with(|c: char| c.is_ascii_alphabetic()) { continue; }
        if closing {
            // only containers are tracked: an inline close tag, stray or misnested
            // (`<font><div>..</font>..</div>`), neither ends the fold nor drops a container
            if !CONTAINER.contains(&name) { continue; }
            match open.iter().rposition(|&o| o == name) {
                Some(k) => open.truncate(k),
                // the close tag of the container the fold starts in
                None => return at,
            }
        } else if !VOID.contains(&name) && !tag.ends_with('/') {
            if matches!(name, "script" | "style") {
                // past its close tag; one left open runs to the end
                let close = format!("</{name}");
                match lower[i..].find(&close).and_then(|y| lower[i + y..].find('>').map(|z| i + y + z + 1)) {
                    Some(e) => i = e,
                    None => break,
                }
                continue;
            }
            if CONTAINER.contains(&name) { open.push(name); }
        }
    }
    lower.len()
}

/// `s`, or the start of the `div`s that open right before it with nothing between (Outlook's
/// `border-top` separator around its header block), so a fold from there is balanced.
fn wrapper_start(lower: &str, mut s: usize) -> usize {
    for _ in 0..4 {
        let before = lower[..s].trim_end();
        let Some(o) = before.strip_suffix('>').and_then(|b| b.rfind('<')) else { break };
        let tag = &before[o..];
        if !(tag.starts_with("<div") && tag[4..].starts_with(['>', ' ', '\t', '\n', '\r'])) { break; }
        s = o;
    }
    s
}

/// The end of the element that opens at `start` (a `tag`), after its matching close tag.
fn element_end(lower: &str, start: usize, tag: &str) -> Option<usize> {
    let (open, close) = (format!("<{tag}"), format!("</{tag}"));
    let mut depth = 1usize;
    let mut at = lower[start..].find('>')? + start + 1;
    loop {
        let o = lower[at..].find(&open).map(|x| x + at).filter(|&x| lower[x + open.len()..].starts_with(['>', ' ', '\t', '\n', '\r', '/']));
        let c = lower[at..].find(&close).map(|x| x + at)?;
        match o {
            Some(o) if o < c => { depth += 1; at = o + open.len(); }
            _ => {
                depth -= 1;
                let end = lower[c..].find('>')? + c + 1;
                if depth == 0 { return Some(end); }
                at = end;
            }
        }
    }
}

/// Where the quoted reply starts in a plain text body: its first line starting with ">" (with the
/// "On ... wrote:" line above it), as a byte offset.
fn quote_start(text: &str) -> Option<usize> {
    let mut pos = 0;
    let mut prev: Option<(usize, &str)> = None;
    for line in text.split_inclusive('\n') {
        if line.starts_with('>') {
            return Some(match prev { Some((at, l)) if l.trim_end().ends_with("wrote:") => at, _ => pos });
        }
        if !line.trim().is_empty() { prev = Some((pos, line)); }
        pos += line.len();
    }
    None
}

/// Draws the pane in `area`.
pub fn draw(p: &mut Painter, cols: &Colours, m: &Metrics, area: Rect, rd: &mut Reader, look: &Look, sender_look: &super::senders::Look) {
    let t0 = Instant::now();
    let fresh = rd.fresh;
    draw_pane(p, cols, m, area, rd, look, sender_look);
    let top_tools = look.toolbar == ToolbarAt::Top && !rd.is_empty();
    if top_tools || look.assistant_bar.is_some() {
        let bar = look.assistant_bar.unwrap_or(Rect::new(area.x, area.y, area.w, m.toolbar_h));
        p.fill(bar, cols.pal.page);
        if top_tools {
            let tools_bar = if look.assistant_bar.is_some() {
                reserve_assistant_drawer(bar)
            } else { bar };
            let reserve = scope_room(p, m, look.scope.as_deref());
            let Toolbar { buttons, labelled, hidden } = toolbar(p, m, tools_bar, look.back, look.labels, look.not_spam, reserve);
            rd.geo.tools = buttons;
            rd.geo.hidden_tools = hidden;
            draw_tools(p, cols, m, &rd.geo.tools, rd.hover, rd.hover_part == Some(Part::ReplyMenu), &labelled, &look.blocked_tools, look.not_spam);
            draw_scope(p, cols, m, &rd.geo.tools, tools_bar, look.scope.as_deref());
        }
        p.fill(Rect::new(bar.x, bar.bottom() - 1.0, bar.w, 1.0), cols.pal.line);
    }
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    rd.draw_ms = Some(ms);
    // a new body's first frame: shaping, its lines and the paint (the long-mail timing)
    if fresh && !rd.fresh { rd.layout_ms = Some(ms); }
}

fn draw_pane(p: &mut Painter, cols: &Colours, m: &Metrics, area: Rect, rd: &mut Reader, look: &Look, sender_look: &super::senders::Look) {
    let pal = cols.pal;
    let clip = p.clip(area);
    p.fill(area, pal.page);
    match rd.shown.clone() {
        Shown::Empty => {
            rd.geo = Geo::default();
            match look.idle {
                Idle::Choose => { super::states::empty(p, &pal, m, area, icons::MAIL, None, "No message selected", "Choose a message in the list to read it here.", super::states::Extra::Keys); }
                Idle::Empty { single_keys } => {
                    let keys = if single_keys { super::states::Extra::KeysOf(&[("c", "to write,"), ("/", "to search,"), ("?", "for shortcuts")]) }
                        else { super::states::Extra::KeysOf(&[("Ctrl+N", "to write,"), ("Ctrl+F", "to search,"), ("Ctrl+K", "for commands")]) };
                    super::states::empty(p, &pal, m, area, icons::MAIL, None, "Nothing to read", "There are no messages here. Write one, or search all your mail.", keys);
                }
                Idle::Blank => {}
            }
            p.restore(clip);
            return;
        }
        Shown::Many(n) => {
            rd.geo = Geo::default();
            rd.geo.view = area;
            draw_many(p, cols, m, area, rd, n, &look.selection_actions);
            p.restore(clip);
            return;
        }
        _ => {}
    }
    // the toolbar on top, or under the subject
    let top = look.toolbar == ToolbarAt::Top;
    let mut view = area;
    if top || look.assistant_bar.is_some() {
        view = Rect::new(area.x, area.y + m.toolbar_h, area.w, (area.h - m.toolbar_h).max(0.0));
    }
    // Capture previous scroll & geometry BEFORE set_view/set_content clamps the offset (NR-02).
    let old_oy = rd.scroll.offset().1 as f32;
    let old_view_w = rd.geo.view.w;
    let old_body = rd.geo.body;
    let old_lines_for = rd.geo.lines_for;
    let old_cards = std::mem::take(&mut rd.geo.cards);
    let old_card_bodies = std::mem::take(&mut rd.geo.card_bodies);
    rd.geo.view = view;
    rd.geo.parts.clear();
    rd.geo.banners.clear();
    rd.geo.detail_values.clear();
    rd.geo.attachment_tips.clear();
    rd.geo.web = None;
    rd.card_slots.clear();
    rd.page_top = 0.0;
    // the content, in its own px: subject, (toolbar), the conversation's cards (the open message's
    // with its sender, banners, (a note), body and attachments), the reply bar
    let w = view.w;
    let conv = rd.conv.is_some();
    let pad = if conv { 20.0 } else { 24.0 };
    // (kit .tmsg.collapsed: 10 + 28 + 10 and the 1 px border = 50 high, 8 apart; .tmore 16 high)
    let row_h = 50.0;
    let main_i = rd.conv.as_ref().map(|c| c.main).unwrap_or(0);
    if let Some((Some(owner), _)) = rd.detail_selected {
        let open = rd.detail_messages.get(owner).zip(rd.conv.as_ref()).is_some_and(|(id, c)| {
            c.cards.iter().enumerate().any(|(i, card)| card.id == *id && c.is_open(i))
        });
        if !open { rd.clear_detail_selection(); }
    }
    // in a conversation the open message's card opens and closes like the others: its body shows
    // while it is open (or on its way), its page only once the card stands still
    let main_frac = if conv { rd.frac(main_i) } else { 1.0 };
    let web = rd.html && rd.shown == Shown::Ready && main_frac > 0.0;
    let web_live = web && main_frac >= 1.0;
    // the subject sits 18 px under the toolbar (kit .rhead padding), as the mock measures
    let mut y = 18.0;
    let subject_y = y;
    let subject_line = (m.text_subject * 1.25).round();
    let head = rd.head.clone().unwrap_or_default();
    let subject_room = (w - 48.0).max(0.0);
    let first_end = if (w < 500.0 || m.text_scale > 1.0)
        && p.measure(Face::Semibold, m.text_subject, &head.subject) > subject_room {
        p.paragraph_lines_wrapped(Face::Semibold, m.text_subject, subject_room, &head.subject, pal.text, mdshared_ui::gfx::Wrap::Anywhere)
            .first().map_or(head.subject.len(), |line| line.range.end)
    } else {
        head.subject.len()
    };
    let wrapped = first_end < head.subject.len();
    let last_y = if wrapped { subject_y + subject_line } else { subject_y };
    y = last_y + subject_line + 13.0;
    let previous_bottom = std::mem::replace(&mut rd.geo.subject_bottom, y);
    // When a resize wraps the subject at the top of the view, keep the header visible.
    // Card anchors still hold their screen position when the user has scrolled down.
    if previous_bottom > 0.0 && rd.scroll.offset().1 == 0.0 {
        if let Some((_, screen_y)) = rd.anchor.as_mut() { *screen_y += y - previous_bottom; }
    }
    let bar_y = y;
    if !top { y += m.toolbar_h + 4.0; }
    let entries: Vec<Entry> = rd.conv.as_ref().map(|c| c.entries()).unwrap_or_default();
    let main_at = entries.iter().position(|e| *e == Entry::Card(main_i)).unwrap_or(entries.len());
    // the body's column: in a conversation 59 px into the card, as the mock has it (x 742)
    let bx = if conv { pad + 59.0 } else { m.body_x.min((w / 4.0).max(pad)) };
    let bw = (w - bx - if conv { pad + 15.0 } else { pad }).max(80.0);
    let geo_c = CardGeo { w, pad, bx, bw, view, focused: look.focused, senders: sender_look };
    // the cards above the open message's: where each starts and how tall it is now
    let mut places: Vec<(f32, f32)> = vec![(0.0, 0.0); entries.len()];
    let mut layouts: HashMap<usize, CardLayout> = HashMap::new();
    for (k, e) in entries.iter().enumerate().take(main_at) {
        let h = entry_height(p, cols, m, rd, *e, &geo_c, &mut layouts);
        places[k] = (y, h);
        y += h + 8.0 * rd.row(e.first());
    }
    let card_top = y;
    // in a conversation the open message is a card too: its head 14 in, 32 avatar
    let from_y = if conv { y + 15.0 } else { y };
    // where the date sits, as draw_sender_header places it: left of the star, or of the open
    // card's reply and more buttons (card_buttons' reply is 36 and 12 in from the card's edge)
    let date_right = if conv { w - pad - 95.0 } else { w - pad - 44.0 };
    let detail_w = (w - bx - pad - if conv { 15.0 } else { 0.0 }).max(1.0);
    let open = rd.recipients_open();
    let meta = header_meta(p, m, &head, (date_right - bx).max(0.0), detail_w, open, rd.is_ready() || open);
    let detail_x = if conv { pad + 15.0 } else { pad };
    let panel_w = (w - 2.0 * detail_x).max(1.0);
    let details = open.then(|| layout_details(p, cols, m, &head.details, panel_w, sender_look.high_contrast));
    let lines_h = meta.height + details.as_ref().map_or(0.0, |(_, height)| *height);
    let av_h = if conv { 32.0 } else { m.reader_avatar };
    y += if conv { 15.0 + lines_h.max(av_h) + 6.0 + 4.0 } else { lines_h.max(av_h) + 16.0 };
    let head_bottom = if conv { from_y + lines_h.max(av_h) + 6.0 } else { y };
    // the banners (toolkit infobar), in the body's column
    // a bar draws two buttons: one with more (the invitation's Accept, Maybe, Decline) gets a
    // row of its own buttons inside it (a toolkit ask)
    let row_of = |b: &BannerView| b.actions.len() > 2;
    let bars: Vec<InfoBar> = rd.banners.iter().map(|b| {
        let mut bar = InfoBar::new(b.severity, b.title.clone(), b.message.clone()).closable(b.closable);
        // the actions on the title row, none the accent: a quiet button and a text one (the mock's banners)
        if !row_of(b) {
            for (i, (_, label, _)) in b.actions.iter().enumerate() {
                bar = bar.action_with(i as u32, label.clone(), if i == 0 { infobar::ActionKind::Secondary } else { infobar::ActionKind::Subtle });
            }
            // Spam keeps the full width for its explanation and places the action below it.
            bar = bar.inline_actions(b.key != "spam");
            if b.key == "images" { bar = bar.side_actions(true); }
        }
        bar
    }).collect();
    // Reclaim the avatar gutter on very narrow panes so banner titles do not clip with wider fonts.
    let (bar_x, bar_w) = if bw < 220.0 {
        let left = if conv { pad + 15.0 } else { pad };
        (left, (w - 2.0 * left).max(80.0))
    } else {
        (bx, bw)
    };
    let mut bar_rects = Vec::new();
    for (bar, b) in bars.iter().zip(&rd.banners) {
        let h = bar.height(p, bar_w) + if row_of(b) { 44.0 } else { 0.0 };
        bar_rects.push(Rect::new(bar_x, y, bar_w, h));
        y += h + 8.0;
    }
    if !bars.is_empty() { y += 4.0; }
    let note_y = y;
    let note = rd.from_html && !rd.html && !rd.source_mode && rd.shown == Shown::Ready;
    if note { y += 40.0; }
    let body_x = bx;
    let body_w = if conv { bw } else { (w - body_x - pad).max(40.0) };
    let ax = body_x;
    let cols_n = (((w - ax - if conv { pad + 15.0 } else { pad }) + 12.0) / (m.att_w + 12.0)).floor().max(1.0) as usize;
    let att_h = if rd.atts.is_empty() { 0.0 } else { 30.0 + rd.atts.len().div_ceil(cols_n) as f32 * (m.att_h + 10.0) };
    let body_y = y;
    let face = if rd.source_mode { Face::Mono } else { Face::Ui };
    let body_h = if web && conv {
        // in a conversation the page is as tall as itself and the conversation scrolls it
        match super::webview::page_height() { Some(h) => (h + 1.0).clamp(24.0, PAGE_MAX), None => 240.0 }
    } else if web {
        // sized to the page once the shell measured it, so the attachments follow a short mail;
        // a longer page (or one not measured yet) takes the room the view has left and scrolls itself
        let fill = (view.h - body_y - att_h - 40.0).max(240.0);
        // (a pixel over: the view is placed on whole device pixels and must not come out short of it)
        match super::webview::page_height() { Some(h) if h + 1.0 < fill => (h + 1.0).max(24.0), _ => fill }
    } else {
        match rd.shown {
            Shown::Ready if !rd.body.text().is_empty() && main_frac > 0.0 => {
                rd.fresh = false;
                p.paragraph_height(face, m.text_body, body_w, rd.body.text())
            }
            _ => 22.0,
        }
    };
    // the pill that shows the quoted history of a text body (HTML pages fold theirs themselves)
    let pill_y = body_y + body_h + 8.0;
    let pill_h = if rd.quote_at.is_some() && !web { 8.0 + 20.0 } else { 0.0 };
    y += body_h + pill_h + if conv { if att_h > 0.0 { 10.0 } else { 0.0 } } else { 20.0 };
    let att_y = y;
    y += att_h;
    // the open message's card ends 14 + 1 under its content (part way while it opens or closes)
    let card_full = y + if conv { 15.0 } else { 0.0 } - card_top;
    let card_h = if conv { tv::between(row_h, card_full, main_frac) } else { card_full };
    // the cards under it, then the quick reply bar (62 high)
    let mut ya = card_top + card_h + 8.0;
    for (k, e) in entries.iter().enumerate().skip(main_at + 1) {
        let h = entry_height(p, cols, m, rd, *e, &geo_c, &mut layouts);
        places[k] = (ya, h);
        ya += h + 8.0 * rd.row(e.first());
    }
    // the line about what the conversation leaves out (Trash, Spam), under the cards (under a
    // single message too: its only answer is there)
    let hidden_y = if conv { ya } else { y + 4.0 };
    let hidden_h = if rd.conv_hidden.is_empty() { 0.0 } else { 20.0 + 8.0 };
    ya += if conv { hidden_h } else { 0.0 };
    let reply_y = ya;
    let quick = conv && look.quick_reply;
    let content_h = if quick { reply_y + 62.0 + 20.0 } else if conv { reply_y + 12.0 } else { y + 16.0 + hidden_h };
    rd.scroll.set_view((f64::from(view.w), f64::from(view.h)));
    rd.scroll.set_content((f64::from(view.w), f64::from(content_h)));
    rd.geo.content_h = content_h;
    // where each card is (the keyboard, the anchors): its top and its header's bottom
    for (k, e) in entries.iter().enumerate() {
        let (t, h) = if k == main_at { (card_top, card_h) } else { places[k] };
        let head_end = match e {
            Entry::Card(i) if k == main_at && main_frac > 0.0 => head_bottom.min(t + h),
            Entry::Card(i) => layouts.get(i).map(|l| t + l.head_h.min(h)).unwrap_or(t + h),
            Entry::More { .. } => t + h,
        };
        rd.geo.cards.push((e.first(), t, head_end, t + h));
    }
    if let Some(offset) = rd.checks_scroll.filter(|_| rd.reveal_new.is_none() && rd.scroll_goal.is_none()) {
        rd.scroll.set_offset((0.0, offset));
    } else if conv {
        rd.checks_scroll = None;
        settle_scroll(rd, view.h, content_h);
    }
    // Keep the top visible line/card in place across width, header-height, or WebView-height changes.
    if conv {
        // Any intentional reveal, card anchor, or initial open scroll supersedes a resize anchor (NR-08).
        if rd.anchor.is_some() || rd.scroll_goal.is_some() || rd.reveal_new.is_some() || rd.open_scroll {
            rd.conv_anchor = None;
        }
        let free_scroll = rd.anchor.is_none() && rd.scroll_goal.is_none()
            && rd.reveal_new.is_none() && !rd.open_scroll && rd.checks_scroll.is_none();
        if free_scroll {
            if rd.conv_anchor.is_none() && old_view_w > 0.0 && (old_view_w - view.w).abs() > 0.5 && old_oy > 0.0 {
                rd.conv_anchor = capture_conv_anchor(
                    old_oy, web, old_body, old_lines_for.is_some(), &rd.geo.lines,
                    &old_cards, &old_card_bodies, &rd.cards,
                );
            }
            if let Some(anchor) = rd.conv_anchor.clone() {
                let target = match anchor {
                    ConvAnchor::MainLine(byte_off, gap) if !web && rd.shown == Shown::Ready && !rd.body.text().is_empty() => {
                        let key = LayoutKey::new(p.scale, body_w, face, m.text_body, rd.body.text().len());
                        if rd.geo.lines_for != Some(key) {
                            rd.geo.lines = seltext::lines(p, &pal, body_w, face, m.text_body, &rd.body);
                            rd.body.set_lines(&rd.geo.lines);
                            rd.geo.lines_for = Some(key);
                        }
                        Some(restored_body_scroll(&rd.geo.lines, body_y, byte_off, gap, view.h, content_h))
                    }
                    ConvAnchor::CardLine(id, byte_off, gap) => {
                        let found = entries.iter().enumerate().find_map(|(k, e)| {
                            let Entry::Card(i) = *e else { return None };
                            let card = rd.conv.as_ref()?.cards.get(i)?;
                            (card.id == id).then_some((k, i))
                        });
                        found.and_then(|(k, i)| {
                            let card_body_y = places[k].0 + layouts.get(&i)?.body_y;
                            let b = rd.cards.get_mut(&id)?;
                            if b.state != Shown::Ready || b.text.text().is_empty() { return None; }
                            let key = LayoutKey::new(p.scale, bw, Face::Ui, m.text_body, b.text.text().len());
                            if b.lines_for != Some(key) {
                                b.lines = seltext::lines(p, &pal, bw, Face::Ui, m.text_body, &b.text);
                                b.text.set_lines(&b.lines);
                                b.lines_for = Some(key);
                            }
                            Some(restored_body_scroll(&b.lines, card_body_y, byte_off, gap, view.h, content_h))
                        })
                    }
                    ConvAnchor::CardHeader(card, gap) => {
                        rd.geo.cards.iter().find(|&&(c, ..)| c == card)
                            .map(|&(_, top, ..)| (top - gap).clamp(0.0, (content_h - view.h).max(0.0)))
                    }
                    ConvAnchor::CardBodyFrac { card, frac } => {
                        rd.geo.cards.iter().find(|&&(c, ..)| c == card)
                            .map(|&(_, _, head_end, bottom)| {
                                (head_end + frac * (bottom - head_end).max(0.0)).clamp(0.0, (content_h - view.h).max(0.0))
                            })
                    }
                    ConvAnchor::CardDomY { card, y } => {
                        let base = if card == main_i {
                            Some(body_y)
                        } else {
                            entries.iter().enumerate().find_map(|(k, e)| {
                                (*e == Entry::Card(card)).then(|| layouts.get(&card).map(|l| places[k].0 + l.body_y)).flatten()
                            })
                        };
                        base.map(|by| (by + y).clamp(0.0, (content_h - view.h).max(0.0)))
                    }
                    _ => None,
                };
                if let Some(target) = target {
                    rd.scroll.set_offset((0.0, f64::from(target)));
                }
            }
        }
    } else if !web && rd.shown == Shown::Ready && !rd.body.text().is_empty() {
        let key = LayoutKey::new(p.scale, body_w, face, m.text_body, rd.body.text().len());
        let width_or_head_changed = old_lines_for != Some(key) || (old_body.y - body_y).abs() > 0.5;
        if width_or_head_changed && old_lines_for.is_some() && rd.line_anchor.is_none() && rd.checks_scroll.is_none() {
            rd.line_anchor = top_body_line(&rd.geo.lines, old_body.y, old_oy);
        }
        if rd.geo.lines_for != Some(key) {
            rd.geo.lines = seltext::lines(p, &pal, body_w, face, m.text_body, &rd.body);
            rd.body.set_lines(&rd.geo.lines);
            rd.geo.lines_for = Some(key);
        }
        if let Some((byte_off, gap)) = rd.line_anchor.filter(|_| rd.checks_scroll.is_none()) {
            let target = restored_body_scroll(&rd.geo.lines, body_y, byte_off, gap, view.h, content_h);
            rd.scroll.set_offset((0.0, f64::from(target)));
        }
    } else if web && rd.shown == Shown::Ready && old_body.y > 0.0 && (body_y - old_body.y).abs() > 0.5 && rd.checks_scroll.is_none() {
        if old_oy >= old_body.y {
            let target = (old_oy + (body_y - old_body.y)).clamp(0.0, (content_h - view.h).max(0.0));
            rd.scroll.set_offset((0.0, f64::from(target)));
        }
    }
    // a page wider than that column (a fixed-width newsletter) takes the width of the area it sits
    // in (the card's inner area in a conversation, the reader's width otherwise), and scrolls inside it
    #[cfg(test)]
    let wide = web && (super::webview::page_wide() || rd.test_wide);
    #[cfg(not(test))]
    let wide = web && super::webview::page_wide();
    // Read once for all visible and parked pages, including the offscreen cards.
    rd.light_on_dark = pal.dark.then(|| crate::settings::bool_pref("emailAlwaysLightMode", false));
    let outset = rd.page_outset(rd.flip_light);
    rd.geo.body = if wide { wide_slot(conv, pad, w, body_y, body_h) }
        else if web && outset == 0.0 { Rect::new(bar_x, body_y, bar_w, body_h) }
        else if web { Rect::new(body_x - outset, body_y, body_w + outset, body_h) }
        else { Rect::new(body_x, body_y, body_w, body_h) };
    let (ox, oy) = rd.scroll.offset();
    let (ox, oy) = (ox as f32, oy as f32);
    let to_screen = move |r: Rect| Rect::new(r.x + view.x - ox, r.y + view.y - oy, r.w, r.h);

    let s = rd.scroll.scrolled(p, view);
    let subject_cy = last_y + subject_line / 2.0;
    let n_conv = rd.conv.as_ref().map(|c| c.len()).unwrap_or(0);
    let count = match n_conv {
        0 | 1 => String::new(),
        n if rd.similar => format!("{n} similar emails"),
        n => format!("{n} messages"),
    };
    let room = subject_room;
    let count_w = if count.is_empty() { 0.0 } else { (p.measure(Face::Ui, m.text_small, &count) + 10.0).min(room / 3.0) };
    // Keep a readable subject on narrow panes. Draw only the chips that fit beside it.
    let last_start = if wrapped { first_end } else { 0 };
    let last = &head.subject[last_start..];
    let subject_w = p.measure(Face::Semibold, m.text_subject, last).min(room * 0.65);
    let mut adornments = count_w;
    let chip_ws: Vec<_> = head.tags.iter().map(|(_, name)| p.measure(Face::Ui, m.text_caption, name).min(90.0) + 28.0)
        .take_while(|cw| {
            adornments += cw + 10.0;
            adornments <= room - subject_w
        }).collect();
    let chips_w = chip_ws.iter().map(|cw| cw + 10.0).sum::<f32>();
    let subject_hits = crate::search_ui::match_ranges(&head.subject, true);
    let line_hits = |start, end| subject_hits.iter().filter_map(|hit| {
        let lo = hit.start.max(start);
        let hi = hit.end.min(end);
        (lo < hi).then(|| lo - start..hi - start)
    }).collect::<Vec<_>>();
    if wrapped {
        super::list::draw_hit_text(p, &pal, Face::Semibold, m.text_subject, 24.0, subject_y + subject_line / 2.0,
            head.subject[..first_end].trim_end(), pal.text, room, &line_hits(0, first_end));
    }
    let sw = super::list::draw_hit_text(p, &pal, Face::Semibold, m.text_subject, 24.0, subject_cy,
        last, pal.text, room - count_w - chips_w, &line_hits(last_start, head.subject.len()));
    let mut cx0 = 24.0 + sw;
    let chip_h = 20.0 * m.text_scale.max(1.0);
    for ((c, name), cw) in head.tags.iter().zip(&chip_ws) {
        let chip = Rect::new(cx0 + 10.0, subject_cy - chip_h / 2.0, *cw, chip_h);
        p.frame(chip, chip_h / 2.0, pal.hover, pal.line);
        p.rbox(Rect::new(chip.x + 8.0, chip.cy() - 3.5, 7.0, 7.0), tk::RADIUS_DOT, *c);
        p.text(Face::Ui, m.text_caption, chip.x + 20.0, chip.cy(), name, pal.muted, cw - 28.0);
        cx0 = chip.right();
    }
    p.text(Face::Ui, m.text_small, cx0 + 10.0, subject_cy, &count, pal.muted, count_w - 10.0);
    if !top {
        let bar = Rect::new(0.0, bar_y, w, m.toolbar_h);
        let reserve = scope_room(p, m, look.scope.as_deref());
        let Toolbar { buttons, labelled, hidden } = toolbar(p, m, bar, look.back, look.labels, look.not_spam, reserve);
        draw_tools(p, cols, m, &buttons, rd.hover, rd.hover_part == Some(Part::ReplyMenu), &labelled, &look.blocked_tools, look.not_spam);
        draw_scope(p, cols, m, &buttons, bar, look.scope.as_deref());
        rd.geo.tools = buttons.into_iter().filter_map(|(t, r)| clip_to_view(to_screen(r), view).map(|r| (t, r))).collect();
        rd.geo.hidden_tools = hidden;
    }
    rd.brand_tip = None;
    rd.card_brand_tips.clear();
    rd.card_column_w = bw;
    // the cards above the open message's
    // only the lines that reach the view are drawn (a long conversation; their places are known)
    let seen = |(y, h): (f32, f32)| y + h >= oy - 40.0 && y <= oy + view.h + 40.0;
    for k in 0..main_at { if seen(places[k]) { draw_entry(p, cols, m, rd, entries[k], places[k], &layouts, &geo_c, to_screen); } }
    let main_card = Rect::new(pad, card_top, w - 2.0 * pad, card_h);
    // the open message's card, collapsed: a row like the others
    if conv && main_frac <= 0.0 {
        if rd.detail_selected.is_some_and(|(owner, _)| owner.is_none()) { rd.clear_detail_selection(); }
        draw_row(p, cols, m, rd, main_i, main_card, &geo_c, to_screen);
    } else {
        // part way open or closed: its content is cut at the card's edge
        let cclip = conv.then(|| p.clip(main_card));
        // (kit .tmsg)
        if conv { p.frame(main_card, m.radius + 2.0, card_fill(&pal), pal.line); }
        // the sender's row
        let av = if conv { Rect::new(pad + 15.0, from_y, 32.0, 32.0) } else { Rect::new(pad, from_y, m.reader_avatar, m.reader_avatar) };
        let tx = body_x;
        // the star tile (kit `.btn.subtle.icon`, 32 square) at the right of the sender row: it stars or unstars;
        // in a conversation the card has reply and more there instead (the star stays on the toolbar)
        let date_right = if conv {
            card_buttons(p, m, &pal, rd, main_i, rd.html, Rect::new(w - pad - 15.0 - 32.0, from_y, 32.0, 32.0), to_screen)
        } else {
            let star = Rect::new(w - pad - 32.0, from_y, 32.0, 32.0);
            if head.flagged { p.rbox(star, m.radius, pal.on); } else if rd.hover_part == Some(Part::Star) { p.rbox(star, m.radius, pal.hover); }
            p.icon(icons::STAR, 16.0, star.cx(), star.cy(), if head.flagged { tk::STAR } else { pal.muted });
            rd.geo.parts.push((Part::Star, to_screen(star)));
            lighting_button(p, m, &pal, rd, star, None, rd.html, to_screen) - 12.0
        };
        draw_sender_header(p, cols, m, rd, &head, &geo_c,
            FromLine { av, tx, date_right, card: None, card_details: None, visible: !conv || av.y < main_card.bottom() }, to_screen);
        if let Some((items, _)) = details {
            let panel = Rect::new(detail_x, from_y + meta.height, panel_w, 0.0);
            draw_details(p, cols, m, rd, &items, panel, &geo_c, None, to_screen);
        }
        // With details open, only the sender row can collapse the card.
        if conv {
            let collapse_bottom = if rd.recipients_open() { from_y + 18.0 * m.text_scale.max(1.0) } else { head_bottom };
            rd.geo.parts.push((Part::Thread(main_i as u16), to_screen(Rect::new(pad, card_top, w - 2.0 * pad, (collapse_bottom - card_top).min(card_h)))));
        }
        // the banners: the bar's two buttons, and a third beside them (the invitation's Decline)
        for (i, (bar, r)) in bars.iter().zip(&bar_rects).enumerate() {
            let hover = match rd.hover_part {
                Some(Part::Banner(b, a)) if b as usize == i => Some(infobar::Hit::Action(u32::from(a))),
                Some(Part::BannerClose(b)) if b as usize == i => Some(infobar::Hit::Close),
                _ => None,
            };
            infobar::draw_infobar_with(p, &pal, *r, bar, infobar::Look { hover, high_contrast: look.high_contrast, ..Default::default() });
            rd.geo.banners.push((rd.banners[i].key.clone(), to_screen(*r)));
            let parts = bar.parts(p, *r);
            for (id, ar) in &parts.actions { rd.geo.parts.push((Part::Banner(i as u8, *id as u8), to_screen(*ar))); }
            if let Some(c) = parts.close { rd.geo.parts.push((Part::BannerClose(i as u8), to_screen(c))); }
            if row_of(&rd.banners[i]) {
                // right-aligned at the foot of the bar, the first one the primary
                let acts = &rd.banners[i].actions;
                let kinds: Vec<button::Kind> = (0..acts.len()).map(|k| if k == 0 { button::Kind::Primary } else { button::Kind::Secondary }).collect();
                let widths: Vec<f32> = acts.iter().zip(&kinds).map(|((_, l, _), k)| button::width(p, l, *k)).collect();
                let mut x = r.right() - 12.0 - widths.iter().sum::<f32>() - 8.0 * (acts.len() as f32 - 1.0);
                let y = r.bottom() - 12.0 - tk::BTN_H;
                for (k, ((_, label, enabled), kind)) in acts.iter().zip(&kinds).enumerate() {
                    let br = Rect::new(x, y, widths[k], tk::BTN_H);
                    let hot = rd.hover_part == Some(Part::Banner(i as u8, k as u8));
                    button::draw(p, &pal, br, label, *kind, button::Look { hovered: hot, disabled: !enabled, ..Default::default() });
                    rd.geo.parts.push((Part::Banner(i as u8, k as u8), to_screen(br)));
                    x += widths[k] + 8.0;
                }
            }
        }
        // the note over an HTML message shown as text (no HTML view on this system)
        if note {
            let r = Rect::new(body_x, note_y, w - body_x - pad, 30.0);
            p.rbox(r, m.radius, pal.bar);
            p.icon(icons::INFO, 14.0, r.x + 16.0, r.cy(), pal.accent);
            p.text(Face::Ui, m.text_small, r.x + 30.0, r.cy(), "This message is HTML: its text is shown here (no HTML view on this system).", pal.muted, r.w - 38.0);
        }
        // the body
        let body_r = rd.geo.body;
        match &rd.shown {
            Shown::Ready if web => {
                p.fill(body_r, if conv { card_fill(&pal) } else { rd.web_ground.unwrap_or(pal.page) });
                if rd.web_waiting && !rd.show_still {
                    if let Some(phase) = rd.skeleton { let line = p.paragraph_height(face, m.text_body, body_w, "Ag"); super::skeleton::body(p, &skeleton_pal(&pal, rd.web_ground.filter(|_| !conv)), body_x, body_r.y + 2.0, body_w, line, phase); }
                }
                if web_live {
                    let sr = to_screen(body_r);
                    rd.geo.web = clip_to_view(sr, view).filter(|r| r.w > 1.0 && r.h > 1.0);
                    // the page scrolls itself to the part of it the view shows
                    if conv { rd.page_top = rd.geo.web.map_or(0.0, |slot| slot.y - sr.y); }
                }
            }
            Shown::Ready => {
                if rd.body.text().is_empty() {
                    p.text(Face::Ui, m.text, body_x, body_y + 10.0, "This message has no text.", pal.muted, body_w);
                } else {
                    let key = LayoutKey::new(p.scale, body_w, face, m.text_body, rd.body.text().len());
                    if rd.geo.lines_for != Some(key) {
                        rd.geo.lines = seltext::lines(p, &pal, body_w, face, m.text_body, &rd.body);
                        rd.body.set_lines(&rd.geo.lines);
                        rd.geo.lines_for = Some(key);
                    }
                    if !rd.source_mode { body_highlights(p, &pal, body_r, &rd.geo.lines, rd.body.text()); }
                    super::selection::draw_reader_text(p, &pal, body_r, face, m.text_body, &rd.body, look.focused, look.high_contrast);
                    // the quoted reply, as the mock has it: a bar and small muted text (drawn over the plain lines)
                    let shown_quote = if rd.source_mode { None } else if rd.quote_at.is_some() { if rd.quote_open { rd.quote_at } else { None } } else { quote_start(rd.body.text()) };
                    if let Some(q) = shown_quote { draw_quote_lines(p, &pal, m, body_r, rd.body.text(), &rd.geo.lines, q, if conv { card_fill(&pal) } else { pal.page }); }
                }
            }
            Shown::Loading => {
                // (the slot of the page held while the next body is on its way, down the view)
                if let (Some(g), false) = (rd.web_ground, conv) {
                    p.fill(Rect::new(body_r.x - outset, body_r.y, body_r.w + outset, (oy + view.h - body_r.y).max(body_r.h)), g);
                }
                if let Some(phase) = rd.skeleton { let line = p.paragraph_height(face, m.text_body, body_w, "Ag"); super::skeleton::body(p, &skeleton_pal(&pal, rd.web_ground.filter(|_| !conv)), body_x, body_y + 2.0, body_w, line, phase); }
            }
            Shown::Failed(e) => { p.text(Face::Ui, m.text, body_x, body_y + 10.0, &format!("Could not load the message: {e}"), pal.danger, body_w); }
            _ => {}
        }
        // the quoted history's pill (a text body that has one)
        if pill_h > 0.0 && rd.shown == Shown::Ready {
            let r = quote_pill(p, m, &pal, rd.hover_part, body_x, pill_y, rd.quote_open, Part::Quote);
            rd.geo.parts.push((Part::Quote, to_screen(r)));
        }
        // the attachment cards: a click opens one, its arrow saves it
        if !rd.atts.is_empty() {
            let total: u64 = rd.atts.iter().map(|a| a.bytes).sum();
            let n = rd.atts.len();
            p.icon(icons::CLIP, 14.0, ax + 7.0, att_y + 10.0, pal.muted);
            let label = if n == 1 { "1 attachment".to_string() } else { format!("{n} attachments") };
            let lw = p.text(Face::Semibold, m.text, ax + 20.0, att_y + 10.0, &label, pal.text, 200.0);
            p.text(Face::Ui, m.text_small, ax + 28.0 + lw, att_y + 10.0, &crate::human_size(total), pal.muted, 120.0);
            if n > 1 {
                let dl = "Download all";
                let dw = p.measure(Face::Semibold, m.text_small, dl) + 16.0;
                let dr = Rect::new(w - pad - dw, att_y, dw, 20.0);
                if rd.hover_part == Some(Part::DownloadAll) { p.rbox(dr, m.radius, pal.hover); }
                p.text_center(Face::Semibold, m.text_small, dr, dl, pal.accent);
                rd.geo.parts.push((Part::DownloadAll, to_screen(dr)));
            }
            for (i, a) in rd.atts.iter().enumerate() {
                let (c, r) = (i % cols_n, i / cols_n);
                let card = Rect::new(ax + c as f32 * (m.att_w + 12.0), att_y + 30.0 + r as f32 * (m.att_h + 10.0), m.att_w, m.att_h);
                let hot = rd.hover_part == Some(Part::Att(i as u16));
                if att_card(p, cols, m, card, a, hot, true) {
                    rd.geo.attachment_tips.insert(Part::Att(i as u16), a.name.clone());
                }
                // the buttons (kit `.btn.xs.icon`): download, then more, 28 wide each
                let more = Rect::new(card.right() - 6.0 - tk::BTN_H_SMALL, card.cy() - tk::BTN_H_SMALL / 2.0, tk::BTN_H_SMALL, tk::BTN_H_SMALL);
                let save = Rect::new(more.x - 4.0 - tk::BTN_H_SMALL, card.cy() - tk::BTN_H_SMALL / 2.0, tk::BTN_H_SMALL, tk::BTN_H_SMALL);
                if rd.hover_part == Some(Part::AttSave(i as u16)) { p.rbox(save, m.radius, pal.line); }
                p.icon(mdshared_ui::glyph::DOWNLOAD, 14.0, save.cx(), save.cy(), pal.muted);
                if rd.hover_part == Some(Part::AttMore(i as u16)) { p.rbox(more, m.radius, pal.line); }
                p.icon(icons::MORE, 14.0, more.cx(), more.cy(), pal.muted);
                rd.geo.parts.push((Part::AttSave(i as u16), to_screen(save)));
                rd.geo.parts.push((Part::AttMore(i as u16), to_screen(more)));
                rd.geo.parts.push((Part::Att(i as u16), to_screen(card)));
            }
        }
        if let Some(c) = cclip { p.restore(c); }
        if conv { focus_mark(p, &pal, m, rd, main_i, main_card); }
    }
    // the cards under it
    for k in main_at + 1..entries.len() { if seen(places[k]) { draw_entry(p, cols, m, rd, entries[k], places[k], &layouts, &geo_c, to_screen); } }
    if !rd.conv_hidden.is_empty() {
        let label = format!("{}  \u{00b7}  Show", rd.conv_hidden);
        let lw = p.measure(Face::Ui, m.text_small, &label) + 16.0;
        let r = Rect::new(w / 2.0 - lw / 2.0, hidden_y, lw, 20.0);
        if rd.hover_part == Some(Part::ConvHidden) { p.rbox(r, m.radius, pal.hover); }
        p.text_center(Face::Ui, m.text_small, r, &label, pal.muted);
        rd.geo.parts.push((Part::ConvHidden, to_screen(r)));
    }
    // the quick reply bar under the conversation (kit: 12 / 14 padding, 28 avatar, 36 field, reply all)
    if quick {
        let r = Rect::new(pad, reply_y, w - 2.0 * pad, 62.0);
        p.frame(r, m.radius + 2.0, card_fill(&pal), pal.line);
        let me = Rect::new(r.x + 15.0, r.cy() - 14.0, 28.0, 28.0);
        let mine = if rd.me_name.is_empty() { "?" } else { rd.me_name.as_str() };
        draw_tile(p, cols, me, mine, &initials(mine));
        let btn = Rect::new(r.right() - 15.0 - 32.0, r.cy() - 16.0, 32.0, 32.0);
        let field = Rect::new(me.right() + 10.0, r.cy() - 18.0, (btn.x - 10.0 - me.right() - 10.0).max(40.0), 36.0);
        p.frame(field, m.radius, pal.field, pal.line);
        // the bar does Reply all to the newest message: it names everyone that answer goes to
        // (the window works them out as the composer will: `compose::reply_all_recipients`)
        let who = if rd.quick_who.is_empty() { String::new() } else { format!(" {}", rd.quick_who) };
        p.text(Face::Ui, m.text, field.x + 12.0, field.cy(), &format!("Reply to{who}\u{2026}"), pal.faint, field.w - 24.0);
        if rd.hover_part == Some(Part::QuickReply) { p.rbox(btn, m.radius, pal.hover); }
        p.icon(icons::REPLY_ALL, 16.0, btn.cx(), btn.cy(), pal.muted);
        rd.geo.parts.push((Part::QuickReply, to_screen(Rect::new(me.x, r.y, r.w - 30.0, r.h))));
        rd.geo.parts.push((Part::QuickReply, to_screen(btn)));
    }
    s.restore(p);
    // the page's still while the view is parked (a popup over it, a screenshot)
    // (none yet, a picture on its way: the slot keeps the pane's colour)
    if let (true, Some(slot), Some((iw, ih, px))) = (web && rd.show_still, rd.geo.web, rd.still.as_ref()) {
        draw_still(p, px, *iw, *ih, slot);
    }
    // and the other cards' pages
    for cs in &rd.card_slots {
        if !rd.card_stills && !rd.covered_cards.contains(&cs.id) { continue; }
        if let Some((iw, ih, px)) = rd.cards.get(&cs.id).and_then(|b| b.still.as_ref()) { draw_still(p, px, *iw, *ih, cs.slot); }
    }
    p.restore(clip);
    rd.bar.draw(p, &pal, rd.scroll_extent(), look.pointer_in);
}

/// A page's still in its slot, never stretched: at its own size (device px), top-left, clipped
/// to the slot (the layout may have changed under a popup). A picture made at another density
/// (more than a third off the slot's width) is fitted to the width, keeping its shape.
pub fn draw_still(p: &mut Painter, px: &[u8], iw: u32, ih: u32, slot: Rect) {
    let r = still_rect(slot, iw, ih, p.scale);
    let clip = p.clip(slot);
    p.image(px, iw, ih, r, 0.0, 1.0);
    p.restore(clip);
}

/// Where [`draw_still`] puts a picture of `iw` × `ih` device px.
pub fn still_rect(slot: Rect, iw: u32, ih: u32, scale: f32) -> Rect {
    if iw == 0 || ih == 0 || slot.w <= 0.0 { return Rect::new(slot.x, slot.y, 0.0, 0.0); }
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let (w, h) = (iw as f32 / scale, ih as f32 / scale);
    if (w - slot.w).abs() > slot.w / 3.0 {
        let k = slot.w / iw as f32;
        Rect::new(slot.x, slot.y, slot.w, ih as f32 * k)
    } else {
        Rect::new(slot.x, slot.y, w, h)
    }
}

/// What shows under a card brought into view: the gap and the reply bar.
const REPLY_FOOT: f32 = 8.0 + 62.0 + 20.0;

/// The tallest page a card gives room to (CSS px).
const PAGE_MAX: f32 = 60_000.0;

/// What the cards of a conversation are drawn in: the content's width, the card's inset, the
/// body column, the view on screen and whether the pane has the keyboard.
struct CardGeo<'a> { w: f32, pad: f32, bx: f32, bw: f32, view: Rect, focused: bool, senders: &'a super::senders::Look }

fn on_screen(r: Rect, view: Rect) -> bool {
    clip_to_view(r, view).is_some()
}

pub(super) fn clip_to_view(r: Rect, view: Rect) -> Option<Rect> {
    let x = r.x.max(view.x);
    let y = r.y.max(view.y);
    let w = r.right().min(view.right()) - x;
    let h = r.bottom().min(view.bottom()) - y;
    (w > 0.0 && h > 0.0).then(|| Rect::new(x, y, w, h))
}

struct FromLine {
    av: Rect,
    tx: f32,
    date_right: f32,
    card: Option<u16>,
    card_details: Option<usize>,
    visible: bool,
}

const HEADER_ACTION_H: f32 = 32.0;

fn ai_tone(category: &str) -> Severity {
    match category {
        "LEGITIMATE" | "TRANSACTIONAL" | "NEWSLETTER" => Severity::Success,
        "SPAM" | "PHISHING" | "MALWARE" | "BULK" | "BULK SPAM" => Severity::Error,
        _ => Severity::Warning,
    }
}

#[derive(Clone, Copy)]
struct DetailChip { severity: Option<Severity>, icon: Option<&'static str> }

impl DetailChip {
    fn auth(label: &str, status: &str, verdict: Option<&str>) -> Self {
        let severity = if label == "Spam score" {
            verdict.map(super::senders::score_severity)
        } else {
            match status {
                "Pass" => Some(Severity::Success),
                "Fail" | "Permanent error" => Some(Severity::Error),
                "Mismatch" | "mismatch" | "Soft fail" | "Temporary error" => Some(Severity::Warning),
                _ => None,
            }
        };
        let icon = if label == "Spam score" { icons::SHIELD } else {
            match severity {
                Some(Severity::Success) => icons::CHECK,
                Some(Severity::Error) => icons::CROSS,
                Some(_) => icons::WARN,
                None => "M4 8h8",
            }
        };
        Self { severity, icon: Some(icon) }
    }
}

thread_local! {
    static DETAIL_SHAPER: std::cell::RefCell<(FontContext, LayoutContext<mdshared_ui::gfx::Brush>)> =
        std::cell::RefCell::new((FontContext::new(), LayoutContext::new()));
}

type DetailSpan = (Range<usize>, f32, FontWeight, Rgb);

struct DetailText {
    text: String,
    mono: bool,
    ink: Rgb,
    spans: Vec<DetailSpan>,
}

impl DetailText {
    fn shape(&self, size: f32, scale: f32, width: f32, selected: Option<Rgb>) -> Layout<mdshared_ui::gfx::Brush> {
        let brush = |ink| { let [r, g, b] = selected.unwrap_or(ink); [r, g, b, 255] };
        DETAIL_SHAPER.with_borrow_mut(|(fonts, cx)| {
            let mut b = cx.ranged_builder(fonts, &self.text, scale, true);
            let family = if self.mono { "Consolas, monospace" } else if cfg!(target_os = "windows") {
                "Segoe UI Variable Text, Segoe UI, sans-serif"
            } else { "system-ui, sans-serif" };
            b.push_default(StyleProperty::FontFamily(FontFamily::from(family)));
            b.push_default(StyleProperty::FontSize(size));
            b.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(1.35)));
            b.push_default(StyleProperty::OverflowWrap(OverflowWrap::Anywhere));
            b.push_default(StyleProperty::Brush(brush(self.ink)));
            for (range, size, weight, ink) in &self.spans {
                b.push(StyleProperty::FontSize(*size), range.clone());
                b.push(StyleProperty::FontWeight(*weight), range.clone());
                b.push(StyleProperty::Brush(brush(*ink)), range.clone());
            }
            let mut layout = b.build(&self.text);
            layout.break_all_lines(Some(width * scale));
            layout
        })
    }
}

enum DetailItem {
    Rule(f32),
    Label { text: String, section: bool, rect: Rect },
    Value {
        key: (usize, usize), value: DetailText, rect: Rect, layout: Layout<mdshared_ui::gfx::Brush>,
        chip: Option<(DetailChip, Rect)>,
    },
}

/// Place the two pairs of sections on aligned rows and give Spam analysis its own full row.
/// Below the width needed for two useful columns, keep the same reading order in one column.
fn layout_details(p: &Painter, cols: &Colours, m: &Metrics, d: &Details, width: f32, hc: bool) -> (Vec<DetailItem>, f32) {
    let pal = cols.pal;
    let scale = m.text_scale.max(1.0);
    let gap = 30.0;
    let two_columns = width >= 440.0 * scale;
    let col_w = if two_columns { (width - gap) / 2.0 } else { width };
    let pitch = 18.0 * scale;
    let small = m.text_small - scale;
    let mut items = vec![DetailItem::Rule(0.0)];
    let mut y = 10.0;
    let mut bottom = y;
    for (s, (name, rows)) in d.sections.iter().enumerate() {
        let right = two_columns && matches!(*name, AUTHENTICATION | PROPERTIES);
        if !right { y = bottom; }
        if rows.is_empty() { continue; }
        let x = if right { col_w + gap } else { 0.0 };
        let w = if *name == SPAM_ANALYSIS { width } else { col_w };
        let mut yy = y;
        if *name == SPAM_ANALYSIS {
            items.push(DetailItem::Rule(yy));
            yy += 10.0;
        }
        items.push(DetailItem::Label { text: (*name).into(), section: true, rect: Rect::new(x, yy, w, pitch) });
        yy += pitch + 3.0;
        let label_w = (110.0 * scale).min(w * 0.44);
        let row_inset = (label_w + 8.0).min(w * 0.55);
        let mut chip_x = x;
        let mut chip_row_h: f32 = 0.0;
        for (i, (label, text)) in rows.iter().enumerate() {
            let auth_check = *name == AUTHENTICATION && label != "Results";
            if !auth_check && chip_row_h > 0.0 {
                yy += chip_row_h + 6.0;
                chip_x = x;
                chip_row_h = 0.0;
            }
            let status = text.split(" · ").next().unwrap_or(text);
            let chip = match (*name, label.as_str()) {
                (AUTHENTICATION, _) if auth_check => Some(DetailChip::auth(label, status, d.verdict)),
                (SPAM_ANALYSIS, "Verdict") => Some(DetailChip {
                    severity: d.verdict.map(super::senders::score_severity),
                    icon: d.verdict.map(|v| match v { "spam" => icons::SPAM, "suspicious" => icons::WARN, _ => icons::CHECK }),
                }),
                (SPAM_ANALYSIS, "AI verdict") => d.ai_category.as_deref().map(|c| DetailChip {
                    severity: Some(ai_tone(c)), icon: Some(icons::SPARKLE),
                }),
                _ => None,
            };
            let muted = *name == AUTHENTICATION && label == "Results"
                || *name == SPAM_ANALYSIS && label == "AI verdict" && chip.is_none();
            let chip_ink = chip.and_then(|c| c.severity)
                .map_or(pal.muted, |s| infobar::severity_colors_in(s, &pal, hc).ink);
            let ink = if auth_check { pal.text } else if chip.is_some() { chip_ink }
                else if muted { pal.muted } else { pal.text };
            let mut value = DetailText {
                text: text.clone(), mono: *name == IDENTIFIERS || label == "Server header", ink, spans: vec![],
            };
            let mut secondary = Vec::new();
            if auth_check {
                value.text = format!("{label} {text}");
                let start = label.len() + 1;
                let end = start + status.len();
                value.spans.push((0..label.len(), m.text_small, FontWeight::BOLD, pal.text));
                value.spans.push((start..end, small, FontWeight::SEMI_BOLD, chip_ink));
                secondary.push(end..value.text.len());
            } else if *name == ROUTING {
                if let Some(ranges) = d.address_ranges.get(label.as_str()) { secondary.extend(ranges.iter().cloned()); }
                if label == "Received" {
                    if let Some(i) = text.find('\n') { secondary.push(i + 1..text.len()); }
                }
            } else if matches!(label.as_str(), "Size" | "Score") {
                if let Some(i) = text.find(if label == "Size" { " · " } else { " (spam at " }) {
                    secondary.push(i..text.len());
                }
            }
            for range in secondary.into_iter().filter(|r| !r.is_empty()) {
                value.spans.push((range, small, FontWeight::NORMAL, pal.muted));
            }

            let (inset, end_pad, pad_y): (f32, f32, f32) = match chip {
                Some(DetailChip { icon: Some(_), .. }) => (24.0, 9.0, 4.0),
                Some(_) => (9.0, 9.0, 4.0),
                None => (0.0, 0.0, 0.0),
            };
            let available = if auth_check { w } else { w - row_inset };
            let inset = inset.min(available * 0.5);
            let end_pad = end_pad.min(available * 0.25);
            let max_text = (available - inset - end_pad).max(1.0);
            let layout = value.shape(m.text_small, p.scale, max_text, None);
            let height = layout.height() / p.scale;
            let text_w = if chip.is_some() { (layout.width() / p.scale).ceil().clamp(1.0, max_text) } else { max_text };
            let box_w = text_w + inset + end_pad;
            let box_h = height + 2.0 * pad_y;
            let xx = if auth_check {
                if chip_x > x && chip_x + box_w > x + w {
                    yy += chip_row_h + 6.0;
                    chip_x = x;
                    chip_row_h = 0.0;
                }
                let xx = chip_x;
                chip_x += box_w + 6.0;
                chip_row_h = chip_row_h.max(box_h);
                xx
            } else {
                items.push(DetailItem::Label { text: label.clone(), section: false,
                    rect: Rect::new(x, yy + pad_y, label_w, pitch) });
                x + row_inset
            };
            let rect = Rect::new(xx + inset, yy + pad_y, text_w, height);
            items.push(DetailItem::Value { key: (s, i), value, rect, layout,
                chip: chip.map(|c| (c, Rect::new(xx, yy, box_w, box_h))) });
            if !auth_check { yy += box_h.max(pitch) + 3.0; }
        }
        bottom = bottom.max(yy + chip_row_h + 12.0);
    }
    (items, bottom)
}

fn draw_details(p: &mut Painter, cols: &Colours, m: &Metrics, rd: &mut Reader, items: &[DetailItem],
    area: Rect, g: &CardGeo<'_>, owner: Option<usize>, to_screen: impl Fn(Rect) -> Rect) {
    let pal = cols.pal;
    let hc = g.senders.high_contrast;
    let small = m.text_small - m.text_scale.max(1.0);
    let at = |r: Rect| Rect::new(r.x + area.x, r.y + area.y, r.w, r.h);
    for item in items {
        match item {
            DetailItem::Rule(y) => p.fill(at(Rect::new(0.0, *y, area.w, 1.0)), pal.line),
            DetailItem::Label { text, section, rect } => {
                let r = at(*rect);
                if *section {
                    p.text(Face::Semibold, small, r.x, r.cy(), &text.to_ascii_uppercase(), pal.muted, r.w);
                } else {
                    p.text(Face::Ui, m.text_small, r.x, r.cy(), text, pal.muted, r.w);
                }
            }
            DetailItem::Value { key, value, rect, layout, chip } => {
                let key = (owner, *key);
                let r = at(*rect);
                let screen = to_screen(r);
                let visible = on_screen(screen, g.view);
                let active = rd.detail_selected == Some(key) && rd.detail_text.text() == value.text;
                if !visible && !active { continue; }
                let lines = richtext::lines(&layout, &value.text, p.scale);
                if active { rd.detail_text.set_lines(&lines); }
                if !visible { continue; }
                if let Some((chip, bounds)) = chip {
                    let bounds = at(*bounds);
                    let (fill, line, ink) = chip.severity.map_or((pal.field, pal.line, pal.muted), |s| {
                        let colors = infobar::severity_colors_in(s, &pal, hc);
                        (colors.fill, colors.line, colors.ink)
                    });
                    p.frame(bounds, tk::RADIUS_PILL, fill, line);
                    if let Some(icon) = chip.icon.filter(|_| bounds.w >= 24.0) {
                        p.icon(icon, 12.0, bounds.x + 12.0, r.y + m.text_small * 0.675, ink);
                    }
                }
                if active && g.focused && rd.detail_text.has_selection() {
                    draw_detail_selection(p, m, &pal, r, &value, &layout, rd.detail_text.selection(), hc);
                } else {
                    let clip = p.clip(r);
                    paint_detail_text(p, r, &layout);
                    p.restore(clip);
                }
                rd.geo.detail_values.push(DetailValue { key, rect: screen, text: value.text.clone(), lines });
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    static DETAIL_TEXT_PAINTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn paint_detail_text(p: &mut Painter, r: Rect, layout: &Layout<mdshared_ui::gfx::Brush>) {
    #[cfg(test)]
    DETAIL_TEXT_PAINTS.set(DETAIL_TEXT_PAINTS.get() + 1);
    p.rich_text(layout, r.x, r.y);
}

fn draw_detail_selection(p: &mut Painter, m: &Metrics, pal: &mdshared_ui::theme::Palette, r: Rect,
    value: &DetailText, layout: &Layout<mdshared_ui::gfx::Brush>, range: Range<usize>, hc: bool) {
    use richtext::parley::{Affinity, Cursor, Selection};
    let selection = Selection::new(Cursor::from_byte_index(layout, range.start, Affinity::Downstream),
        Cursor::from_byte_index(layout, range.end, Affinity::Upstream));
    let scale = p.scale;
    let (x, y) = ((r.x * scale).round() / scale, (r.y * scale).round() / scale);
    let pair = super::selection::highlight(pal, hc);
    let clip = p.clip(r);
    let area = p.dev_rect(r);
    let (left, top, right, bottom) = (clip.0.max(area.0), clip.1.max(area.1), clip.2.min(area.2), clip.3.min(area.3));
    let mut visible = Vec::new();
    selection.geometry_with(layout, |b, _| {
        let rect = Rect::new(x + b.x0 as f32 / scale, y + b.y0 as f32 / scale,
            (b.x1 - b.x0) as f32 / scale, (b.y1 - b.y0) as f32 / scale);
        let (x0, y0, x1, y1) = p.dev_rect(rect);
        if x0.max(left) < x1.min(right) && y0.max(top) < y1.min(bottom) {
            if pair.is_some() { visible.push(rect); }
            else { p.fill_a(rect, pal.selection, 0.35); }
        }
    });
    paint_detail_text(p, r, layout);
    if let Some(pair) = pair.filter(|_| !visible.is_empty()) {
        let selected = value.shape(m.text_small, scale, r.w, Some(pair.text));
        for rect in visible {
            let span_clip = p.clip(rect);
            p.fill(rect, pair.fill);
            paint_detail_text(p, r, &selected);
            p.restore(span_clip);
        }
    }
    p.restore(clip);
}

/// The date's width and whether it drops to a line of its own under the sender (a narrow room),
/// shared by the layout ([`draw_pane`]) and the header's draw so both put it in the same place.
fn date_w_below(p: &mut Painter, m: &Metrics, head: &Head, room: f32) -> (f32, bool) {
    let date_w = p.measure(Face::Ui, m.text_small, &head.date).min(room * 0.65);
    (date_w, room - date_w - 12.0 < 55.0 * m.text_scale.max(1.0))
}

struct HeaderMeta {
    height: f32,
    width: f32,
    label: String,
    cc: bool,
    badge: Option<(&'static str, f32)>,
    link: Option<(&'static str, f32, bool)>,
}

fn header_meta(p: &mut Painter, m: &Metrics, head: &Head, room: f32, full_w: f32, open: bool, show_link: bool) -> HeaderMeta {
    let pitch = 18.0 * m.text_scale.max(1.0);
    let (date_w, date_below) = date_w_below(p, m, head, room);
    let width = if date_below { (room - date_w - 8.0).clamp(1.0, full_w) }
        else if pitch < HEADER_ACTION_H { room.clamp(1.0, full_w) }
        else { full_w };
    let label = if !head.to.is_empty() { format!("to {}", head.to) }
        else if !head.cc.is_empty() { format!("cc {}", head.cc) }
        else if !head.bcc.is_empty() { format!("bcc {}", head.bcc) }
        else { String::new() };
    let cc = !open && !head.to.is_empty() && !head.cc.is_empty();
    let badge = (!open).then(|| spam_chip(head)).flatten().and_then(|label| {
        let w = super::senders::clean_width(p, label);
        (width >= w + 8.0).then_some((label, w))
    });
    let link = show_link.then(|| {
        let label_text = if open { "Hide details" } else { "Show details" };
        // Reserve the wider state so a toggle keeps the link on the same line when possible.
        let w = (p.measure(Face::Ui, m.text_small, "Show details")
            .max(p.measure(Face::Ui, m.text_small, "Hide details"))).ceil() + 16.0;
        let needed = w + badge.map_or(0.0, |(_, w)| w + 8.0)
            + if label.is_empty() { 0.0 } else { 45.0 * m.text_scale.max(1.0) };
        (label_text, w.min(full_w), needed > width)
    });
    let extra_line = link.is_some_and(|(_, _, below)| below);
    let height = (2 + u8::from(cc) + u8::from(extra_line)) as f32 * pitch;
    HeaderMeta { height: height + if open { 5.0 } else { 0.0 }, width, label, cc, badge, link }
}

/// Draw the same sender identity in the main message and in expanded conversation cards.
fn draw_sender_header(p: &mut Painter, cols: &Colours, m: &Metrics, rd: &mut Reader, head: &Head,
    g: &CardGeo<'_>, line: FromLine, to_screen: impl Fn(Rect) -> Rect) {
    let FromLine { av, tx, date_right, card, card_details, visible } = line;
    let pal = cols.pal;
    let top = av.y;
    let pitch = 18.0 * m.text_scale.max(1.0);
    let y = top + pitch / 2.0;
    let meta_y = y + pitch;
    let hc = g.senders.high_contrast;
    let open = if let Some(key) = card_details {
        rd.recips_open.contains(&rd.detail_messages[key])
    } else { card.is_none() && rd.recipients_open() };
    let pic = (visible && on_screen(to_screen(av), g.view)).then(|| g.senders.picture(&head.avatar_sender)).flatten();
    super::senders::avatar(p, cols, av, &head.from, &head.initials, pic.as_ref());
    let brand_tip = pic.and_then(|p| p.brand_tip);
    let room = (date_right - tx).max(0.0);
    let (date_w, date_below) = date_w_below(p, m, head, room);
    let tw = if date_below { room } else { (room - date_w - 12.0).max(1.0) };
    let brand_reserve = if brand_tip.is_some() && tw >= 42.0 { 20.0 } else { 0.0 };
    let name_w = (tw - brand_reserve).max(1.0);
    let mut after = tx + p.text(Face::Semibold, m.text, tx, y, &head.from, pal.text, name_w).min(name_w);
    if let Some(tip) = brand_tip.filter(|_| brand_reserve > 0.0) {
        let r = Rect::new(after + 4.0, y - 8.0, 16.0, 16.0);
        let ink = infobar::severity_colors_in(Severity::Success, &pal, hc).ink;
        p.icon(icons::VERIFIED, 14.0, r.cx(), r.cy(), ink);
        let part = if let Some(i) = card {
            rd.card_brand_tips.insert(i, tip);
            Part::CardVerifiedBrand(i)
        } else {
            rd.brand_tip = Some(tip);
            Part::VerifiedBrand
        };
        rd.geo.parts.push((part, to_screen(r)));
        after += brand_reserve;
    }
    let link_w = if card.is_none() && rd.unsub_tip.is_some() { p.measure(Face::Ui, m.text_small, "Unsubscribe") } else { 0.0 };
    let reserve = if link_w > 0.0 { link_w + 10.0 } else { 0.0 };
    let email_w = tx + tw - after - 8.0 - reserve;
    if email_w >= 20.0 && !head.email.is_empty() && head.email != head.from {
        let ew = p.text(Face::Ui, m.text_small, after + 8.0, y, &format!("<{}>", head.email), pal.muted, email_w);
        after += 8.0 + ew.min(email_w);
    }
    if link_w > 0.0 && after + 10.0 + link_w <= tx + tw {
        let r = Rect::new(after + 10.0, y - 2.0, link_w, 18.0);
        let hot = rd.hover_part == Some(Part::Unsub);
        p.text(Face::Ui, m.text_small, r.x, y, "Unsubscribe", if hot { pal.accent } else { pal.muted }, link_w + 2.0);
        rd.geo.parts.push((Part::Unsub, to_screen(r.inset(-3.0))));
    }
    // the sender: its avatar, name and address (pushed after the Unsubscribe link and the brand
    // badge so those keep their own hits where they overlap this)
    if card.is_none() && rd.is_ready() && crate::reader::valid_email(&head.email) {
        rd.geo.parts.push((Part::Sender, to_screen(av)));
        rd.geo.parts.push((Part::Sender, to_screen(Rect::new(tx, y - 9.0, (after - tx).max(1.0), 18.0))));
    }
    p.text(Face::Ui, m.text_small, date_right - date_w, if date_below { meta_y } else { y }, &head.date, pal.muted, date_w);
    let inner_pad = if rd.conv.is_some() || card.is_some() { 15.0 } else { 0.0 };
    let full_w = (g.w - tx - g.pad - inner_pad).max(1.0);
    let meta = header_meta(p, m, head, room, full_w, open,
        card_details.is_some() || (card.is_none() && (rd.is_ready() || open)));
    let link_reserve = meta.link.filter(|(_, _, below)| !below)
        .map_or(0.0, |(_, w, _)| w + if meta.label.is_empty() { 0.0 } else { 10.0 });
    let badge_reserve = meta.badge.map_or(0.0, |(_, w)| w + 8.0);
    let text_w = (meta.width - link_reserve - badge_reserve).max(1.0);
    let drawn = p.text(Face::Ui, m.text_small, tx, meta_y, &meta.label, pal.muted, text_w).min(text_w);
    if card.is_none() && !meta.label.is_empty() {
        rd.geo.parts.push((Part::ToMe, to_screen(Rect::new(tx, meta_y - pitch / 2.0, drawn.max(1.0), pitch))));
    }
    let mut next_x = tx + drawn;
    if meta.cc {
        let yy = meta_y + pitch;
        let cw = p.text(Face::Ui, m.text_small, tx, yy, &format!("cc {}", head.cc), pal.muted, full_w).min(full_w);
        if card.is_none() { rd.geo.parts.push((Part::ToMe, to_screen(Rect::new(tx, yy - pitch / 2.0, cw.max(1.0), pitch)))); }
    }
    if let Some((label, width, below)) = meta.link {
        let (x, yy) = if below { (tx, meta_y + if meta.cc { 2.0 * pitch } else { pitch }) }
            else { (next_x + if next_x > tx { 10.0 } else { 0.0 }, meta_y) };
        let r = Rect::new(x, yy - pitch / 2.0, width, pitch);
        let part = card_details.map_or(Part::Details, Part::CardDetails);
        let ink = if rd.hover_part == Some(part) { pal.text } else { pal.accent };
        let drawn = p.text(Face::Ui, m.text_small, x, yy, label, ink, (width - 16.0).max(1.0));
        if width >= 16.0 { p.icon(if open { icons::UP } else { icons::DOWN }, 12.0, x + drawn + 9.0, yy, ink); }
        rd.geo.parts.push((part, to_screen(r)));
        if !below { next_x = r.right(); }
    }
    if let Some((label, width)) = meta.badge {
        super::senders::score_badge(p, cols, next_x + 8.0, meta_y, width, label, Severity::Error, hc);
    }
}

/// Where the parts of an expanded card (not the open message's) go, from its top.
struct CardLayout {
    head_h: f32,
    meta_h: f32,
    details: Vec<DetailItem>,
    images_y: Option<f32>,
    body_y: f32,
    body_h: f32,
    pill_y: Option<f32>,
    att_y: Option<f32>,
    cols_n: usize,
    full: f32,
}

fn card_layout(p: &mut Painter, cols: &Colours, m: &Metrics, b: &CardBody, g: &CardGeo, open: bool) -> CardLayout {
    let bw = g.bw;
    let ready = b.state == Shown::Ready;
    let room = (g.w - g.pad - 95.0 - g.bx).max(0.0);
    let meta_h = header_meta(p, m, &b.head, room, (g.w - g.bx - g.pad - 15.0).max(1.0), open, ready).height;
    let (details, details_h) = if open {
        layout_details(p, cols, m, &b.head.details, (g.w - 2.0 * (g.pad + 15.0)).max(1.0), g.senders.high_contrast)
    } else { (Vec::new(), 0.0) };
    let head_h = 15.0 + meta_h.max(32.0) + 6.0;
    let mut y = head_h + details_h + 4.0;
    let html_box = b.html || b.page_suspended;
    let images_y = (ready && html_box && b.images_blocked).then(|| { let v = y; y += 30.0 + 8.0; v });
    let body_y = y;
    let body_h = match &b.state {
        Shown::Ready if html_box => b.page_h.map(|h| (h + 1.0).clamp(24.0, PAGE_MAX)).unwrap_or(120.0),
        Shown::Ready if !b.text.text().is_empty() => p.paragraph_height(Face::Ui, m.text_body, bw, b.text.text()),
        Shown::Loading => 3.0 * p.paragraph_height(Face::Ui, m.text_body, bw, "Ag"),
        _ => 22.0,
    };
    y += body_h;
    let pill_y = (ready && !html_box && b.quote_at.is_some()).then(|| { let v = y + 8.0; y += 28.0; v });
    let cols_n = ((bw + 12.0) / (m.att_w + 12.0)).floor().max(1.0) as usize;
    let att_y = (!b.atts.is_empty()).then(|| { let v = y + 10.0; y += 10.0 + 30.0 + b.atts.len().div_ceil(cols_n) as f32 * (m.att_h + 10.0); v });
    CardLayout { head_h, meta_h, details, images_y, body_y, body_h, pill_y, att_y, cols_n, full: y + 15.0 }
}

/// How tall a line of the conversation (not the open message's card) is this frame.
fn entry_height(p: &mut Painter, cols: &Colours, m: &Metrics, rd: &Reader, e: Entry, g: &CardGeo, layouts: &mut HashMap<usize, CardLayout>) -> f32 {
    let Entry::Card(i) = e else { return 16.0 };
    let frac = rd.frac(i);
    if frac <= 0.0 { return 50.0 * rd.row(i); }
    let Some(card) = rd.conv.as_ref().and_then(|c| c.cards.get(i)) else { return 50.0 };
    let Some(b) = rd.cards.get(&card.id) else { return 50.0 };
    let l = card_layout(p, cols, m, b, g, b.state == Shown::Ready && rd.recips_open.contains(&card.id));
    let h = tv::between(50.0, l.full, frac);
    layouts.insert(i, l);
    h
}

/// A line of the conversation: a card (collapsed, or expanded with its own body) or a divider.
#[allow(clippy::too_many_arguments)]
fn draw_entry(p: &mut Painter, cols: &Colours, m: &Metrics, rd: &mut Reader, e: Entry, (y, h): (f32, f32), layouts: &HashMap<usize, CardLayout>, g: &CardGeo, to_screen: impl Fn(Rect) -> Rect + Copy) {
    let pal = cols.pal;
    match e {
        Entry::More { first, n } => {
            // "N more messages" between two hairlines (kit .tmore)
            let r = Rect::new(g.pad, y, g.w - 2.0 * g.pad, 16.0);
            let hot = rd.hover_part == Some(Part::ThreadMore(first as u16));
            let label = format!("{n} more messages");
            let lw = p.measure(Face::Ui, m.text_small, &label);
            let tr = Rect::new(r.cx() - lw / 2.0 - 4.0, r.y, lw + 8.0, r.h);
            if hot { p.rbox(tr, m.radius, pal.hover); }
            p.text_center(Face::Ui, m.text_small, tr, &label, pal.muted);
            p.fill(Rect::new(tr.x + 4.0 - 8.0 - 120.0, r.cy(), 120.0, 1.0), pal.line);
            p.fill(Rect::new(tr.right() - 4.0 + 8.0, r.cy(), 120.0, 1.0), pal.line);
            if rd.kb_focus && rd.conv.as_ref().is_some_and(|c| c.focus_entry() == e) { mdshared_ui::focus::draw_ring(p, &pal, tr, m.radius); }
            rd.geo.parts.push((Part::ThreadMore(first as u16), to_screen(r)));
        }
        Entry::Card(i) => {
            let r = Rect::new(g.pad, y, g.w - 2.0 * g.pad, h);
            match layouts.get(&i) {
                Some(l) => draw_card(p, cols, m, rd, i, r, l, g, to_screen),
                None => draw_row(p, cols, m, rd, i, r, g, to_screen),
            }
        }
    }
}

/// A collapsed card: avatar, sender, snippet and date (a draft says so in place of the snippet).
#[allow(clippy::too_many_arguments)]
fn draw_row(p: &mut Painter, cols: &Colours, m: &Metrics, rd: &mut Reader, i: usize, r: Rect, g: &CardGeo, to_screen: impl Fn(Rect) -> Rect) {
    let pal = cols.pal;
    let Some(t) = rd.conv.as_ref().and_then(|c| c.cards.get(i)).cloned() else { return };
    if r.h < 0.5 { return; }
    // a row an unfolded divider let out grows in: drawn at its whole height, cut to what shows
    let (cut, r) = (r.h < 49.5, Rect::new(r.x, r.y, r.w, 50.0));
    let cl = cut.then(|| p.clip(Rect::new(r.x - 4.0, r.y, r.w + 8.0, rd.row(i) * 50.0)));
    let hot = rd.hover_part == Some(Part::Thread(i as u16));
    p.frame(r, m.radius + 2.0, if hot { pal.hover } else { card_fill(&pal) }, pal.line);
    let av = Rect::new(r.x + 15.0, r.cy() - 14.0, 28.0, 28.0);
    let pic = on_screen(to_screen(av), g.view).then(|| g.senders.picture(&t.avatar_sender)).flatten();
    super::senders::avatar(p, cols, av, &t.sender, &t.initials, pic.as_ref());
    let dw = p.measure(Face::Ui, m.text_small, &t.date);
    let x = av.right() + 12.0;
    let room = (r.right() - dw - x - 23.0).clamp(0.0, 180.0);
    let nw = p.text(Face::Semibold, m.text, x, r.cy(), &t.sender, pal.text, room).min(room);
    let mut px = av.right() + 12.0 + nw + 12.0;
    if t.draft { px += p.text(Face::Semibold, m.text, px, r.cy(), "Draft", pal.danger, 80.0) + 10.0; }
    let card_head = if rd.conv.as_ref().is_some_and(|c| i == c.main) { rd.head.as_ref() }
        else { rd.cards.get(&t.id).map(|body| &body.head) };
    if let Some(label) = card_head.and_then(spam_chip) {
        let width = super::senders::clean_width(p, label);
        if px + width + 12.0 <= r.right() - dw - 15.0 {
            super::senders::score_badge(p, cols, px, r.cy(), width, label, Severity::Error, g.senders.high_contrast);
            px += width + 8.0;
        }
    }
    if t.unread { p.rbox(Rect::new(r.x + 5.0, r.cy() - 3.0, 6.0, 6.0), tk::RADIUS_XS, pal.accent); }
    p.text(Face::Ui, m.text, px, r.cy(), &t.preview, pal.muted, (r.right() - dw - 15.0 - 12.0 - px).max(0.0));
    p.text_right(Face::Ui, m.text_small, r.right() - 15.0, r.cy(), &t.date, pal.muted);
    if let Some(c) = cl { p.restore(c); } else { focus_mark(p, &pal, m, rd, i, r); }
    rd.geo.parts.push((Part::Thread(i as u16), to_screen(r)));
}

/// The keyboard's ring on card `i` while it walks the conversation.
fn focus_mark(p: &mut Painter, pal: &mdshared_ui::theme::Palette, m: &Metrics, rd: &Reader, i: usize, r: Rect) {
    if rd.kb_focus && rd.conv.as_ref().is_some_and(|c| c.focus_entry() == Entry::Card(i)) { mdshared_ui::focus::draw_ring(p, pal, r, m.radius + 2.0); }
}


/// A card's reply and more buttons at `more` (its right one); answers where the date ends.
fn card_buttons(p: &mut Painter, m: &Metrics, pal: &mdshared_ui::theme::Palette, rd: &mut Reader, i: usize, html: bool, more: Rect, to_screen: impl Fn(Rect) -> Rect) -> f32 {
    let reply = Rect::new(more.x - 4.0 - 32.0, more.y, 32.0, 32.0);
    for (r, part, glyph) in [(reply, Part::CardReply(i as u16), icons::REPLY), (more, Part::CardMore(i as u16), icons::MORE)] {
        if rd.hover_part == Some(part) { p.rbox(r, m.radius, pal.hover); }
        p.icon(glyph, 14.0, r.cx(), r.cy(), pal.muted);
        rd.geo.parts.push((part, to_screen(r)));
    }
    let card = rd.conv.as_ref().filter(|c| c.main != i).map(|_| i as u16);
    lighting_button(p, m, pal, rd, reply, card, html, to_screen) - 12.0
}

fn lighting_button(p: &mut Painter, m: &Metrics, pal: &mdshared_ui::theme::Palette, rd: &mut Reader,
    next: Rect, card: Option<u16>, html: bool, to_screen: impl Fn(Rect) -> Rect) -> f32 {
    if !pal.dark || !html { return next.x; }
    let part = Part::Lighting(card);
    let r = Rect::new(next.x - 36.0, next.y, 32.0, 32.0);
    if rd.hover_part == Some(part) { p.rbox(r, m.radius, pal.hover); }
    p.icon(icons::PALETTE, 16.0, r.cx(), r.cy(), pal.muted);
    rd.geo.parts.push((part, to_screen(r)));
    r.x
}

#[test]
fn message_lighting_ends_when_another_message_opens() {
    let mut r = Reader::new();
    r.opening("1", None, &[]);
    r.flip_light = true;
    r.flipped_cards.insert("2".into());
    r.opening("3", None, &[]);
    assert!(!r.flip_light && r.flipped_cards.is_empty());
}

/// An expanded card other than the open message's: its header, its body (text, or the slot of
/// its own page) with the quote pill, and its attachments, cut at the card's edge while it opens
/// or closes.
#[allow(clippy::too_many_arguments)]
fn draw_card(p: &mut Painter, cols: &Colours, m: &Metrics, rd: &mut Reader, i: usize, r: Rect, l: &CardLayout, g: &CardGeo, to_screen: impl Fn(Rect) -> Rect + Copy) {
    let pal = cols.pal;
    let Some(id) = rd.conv.as_ref().and_then(|c| c.cards.get(i)).map(|c| c.id.clone()) else { return };
    let Some(mut b) = rd.cards.remove(&id) else { return };
    let still = rd.frac(i) >= 1.0;
    let cl = p.clip(r);
    p.frame(r, m.radius + 2.0, card_fill(&pal), pal.line);
    let (top, tx) = (r.y + 15.0, g.bx);
    let av = Rect::new(r.x + 15.0, top, 32.0, 32.0);
    let date_right = card_buttons(p, m, &pal, rd, i, b.html, Rect::new(r.right() - 15.0 - 32.0, top, 32.0, 32.0), to_screen);
    let card_details = (b.state == Shown::Ready).then(|| rd.card_detail_key(&id));
    draw_sender_header(p, cols, m, rd, &b.head, g,
        FromLine { av, tx, date_right, card: Some(i as u16), card_details, visible: av.y < r.bottom() }, |part| {
            let screen = to_screen(part);
            clip_to_view(screen, to_screen(r)).unwrap_or_default()
        });
    if still && !l.details.is_empty() {
        let panel = Rect::new(r.x + 15.0, top + l.meta_h, (r.w - 30.0).max(1.0), 0.0);
        draw_details(p, cols, m, rd, &l.details, panel, g, card_details, to_screen);
    }
    // a click on the header collapses the card (its buttons come first)
    let collapse_h = if l.details.is_empty() { l.head_h } else { 15.0 + 18.0 * m.text_scale.max(1.0) };
    rd.geo.parts.push((Part::Thread(i as u16), to_screen(Rect::new(r.x, r.y, r.w, collapse_h.min(r.h)))));
    // its page's remote pictures are blocked: a quiet line offers them
    if let Some(iy) = l.images_y {
        let strip = Rect::new(tx, r.y + iy, g.bw, 30.0);
        p.rbox(strip, m.radius, pal.bar);
        p.icon(icons::INFO, 14.0, strip.x + 16.0, strip.cy(), pal.accent);
        let label = "Show images";
        let lw = p.measure(Face::Semibold, m.text_small, label) + 16.0;
        let lr = Rect::new(strip.right() - 8.0 - lw, strip.cy() - 11.0, lw, 22.0);
        p.text(Face::Ui, m.text_small, strip.x + 30.0, strip.cy(), "Remote images are blocked.", pal.muted, (lr.x - strip.x - 38.0).max(0.0));
        if rd.hover_part == Some(Part::CardImages(i as u16)) { p.rbox(lr, m.radius, pal.hover); }
        p.text_center(Face::Semibold, m.text_small, lr, label, pal.accent);
        rd.geo.parts.push((Part::CardImages(i as u16), to_screen(lr)));
    }
    let body_r = Rect::new(tx, r.y + l.body_y, g.bw, l.body_h);
    let html_box = b.html || b.page_suspended;
    match &b.state {
        Shown::Ready if html_box => {
            let outset = rd.page_outset(rd.flipped_cards.contains(&id));
            let slot = Rect::new(tx - outset, body_r.y, g.bw + outset, body_r.h);
            p.fill(slot, card_fill(&pal));
            if !b.page_shown || !still {
                let line = p.paragraph_height(Face::Ui, m.text_body, g.bw, "Ag");
                let sk = p.clip(body_r);
                super::skeleton::body(p, &pal, tx, body_r.y + 2.0, g.bw, line, rd.skeleton.unwrap_or(0.5));
                p.restore(sk);
            }
            if b.html && still {
                // on screen: cut to the view and to the card, the page scrolled to the part that shows
                let sr = to_screen(slot);
                let cr = to_screen(r);
                if let Some(slot) = clip_to_view(sr, g.view).and_then(|s| clip_to_view(s, cr)).filter(|s| s.w > 1.0 && s.h > 1.0) {
                    rd.card_slots.push(CardSlot { id: id.clone(), slot, top: slot.y - sr.y });
                }
            }
        }
        Shown::Ready if b.text.text().is_empty() => { p.text(Face::Ui, m.text, tx, body_r.y + 10.0, "This message has no text.", pal.muted, g.bw); }
        Shown::Ready => {
            super::selection::draw_reader_text(p, &pal, body_r, Face::Ui, m.text_body, &b.text,
                g.focused && rd.sel_card.as_deref() == Some(id.as_str()), g.senders.high_contrast);
            let key = LayoutKey::new(p.scale, g.bw, Face::Ui, m.text_body, b.text.text().len());
            if b.lines_for != Some(key) {
                b.lines = seltext::lines(p, &pal, g.bw, Face::Ui, m.text_body, &b.text);
                b.text.set_lines(&b.lines);
                b.lines_for = Some(key);
            }
            let shown_quote = if b.quote_at.is_some() { if b.quote_open { b.quote_at } else { None } } else { quote_start(b.text.text()) };
            if let Some(q) = shown_quote { draw_quote_lines(p, &pal, m, body_r, b.text.text(), &b.lines, q, card_fill(&pal)); }
            rd.geo.card_bodies.push((id.clone(), body_r));
        }
        Shown::Loading => {
            let line = p.paragraph_height(Face::Ui, m.text_body, g.bw, "Ag");
            let sk = p.clip(body_r);
            super::skeleton::body(p, &pal, tx, body_r.y + 2.0, g.bw, line, rd.skeleton.unwrap_or(0.5));
            p.restore(sk);
        }
        Shown::Failed(e) => { p.text(Face::Ui, m.text, tx, body_r.y + 10.0, &format!("Could not load the message: {e}"), pal.danger, g.bw); }
        _ => {}
    }
    if let Some(py) = l.pill_y {
        let pr = quote_pill(p, m, &pal, rd.hover_part, tx, r.y + py, b.quote_open, Part::CardQuote(i as u16));
        rd.geo.parts.push((Part::CardQuote(i as u16), to_screen(pr)));
    }
    if let Some(ay) = l.att_y {
        let ay = r.y + ay;
        let n = b.atts.len();
        p.icon(icons::CLIP, 14.0, tx + 7.0, ay + 10.0, pal.muted);
        let label = if n == 1 { "1 attachment".to_string() } else { format!("{n} attachments") };
        let lw = p.text(Face::Semibold, m.text, tx + 20.0, ay + 10.0, &label, pal.text, 200.0);
        let total: u64 = b.atts.iter().map(|a| a.bytes).sum();
        p.text(Face::Ui, m.text_small, tx + 28.0 + lw, ay + 10.0, &crate::human_size(total), pal.muted, 120.0);
        for (k, a) in b.atts.iter().enumerate() {
            let (c, row) = (k % l.cols_n, k / l.cols_n);
            let card = Rect::new(tx + c as f32 * (m.att_w + 12.0), ay + 30.0 + row as f32 * (m.att_h + 10.0), m.att_w, m.att_h);
            let hot = rd.hover_part == Some(Part::CardAtt(i as u16, k as u16));
            let part = Part::CardAtt(i as u16, k as u16);
            if att_card(p, cols, m, card, a, hot, false) {
                rd.geo.attachment_tips.insert(part, a.name.clone());
            }
            rd.geo.parts.push((part, to_screen(card)));
        }
    }
    p.restore(cl);
    focus_mark(p, &pal, m, rd, i, r);
    rd.cards.insert(id, b);
}

/// The "•••  Show quoted text" pill at (x, y); answers its rectangle.
#[allow(clippy::too_many_arguments)]
fn quote_pill(p: &mut Painter, m: &Metrics, pal: &mdshared_ui::theme::Palette, hover: Option<Part>, x: f32, y: f32, open: bool, part: Part) -> Rect {
    let label = if open { "\u{2022}\u{2022}\u{2022}  Hide quoted text" } else { "\u{2022}\u{2022}\u{2022}  Show quoted text" };
    let r = Rect::new(x, y, p.measure(Face::Ui, m.text_small, label) + 20.0, 20.0);
    if hover == Some(part) { p.rbox(r, tk::RADIUS_CHIP, pal.hover); }
    p.text_center(Face::Ui, m.text_small, r, label, pal.muted);
    r
}

/// An attachment card: the picture's thumbnail or the kind's tile, the name and the size (with
/// `buttons`, room is left at the right for its save and more buttons).
fn att_card(p: &mut Painter, cols: &Colours, m: &Metrics, card: Rect, a: &AttRow, hot: bool, buttons: bool) -> bool {
    let pal = cols.pal;
    p.frame(card, m.radius + 2.0, if hot { pal.hover } else { card_fill(&pal) }, pal.line);
    let side = (card.h - 14.0).min(36.0);
    let tile = Rect::new(card.x + 8.0, card.cy() - side / 2.0, side, side);
    match &a.thumb {
        Some(t) => p.image(t.as_raw(), t.width(), t.height(), tile, 6.0, 1.0),
        None => {
            p.rbox(tile, tk::RADIUS_CARD, a.kind.colour());
            p.icon(a.kind.icon(), 16.0, tile.cx(), tile.cy(), tk::INK_WHITE);
        }
    }
    let end = if buttons { card.right() - 6.0 - tk::BTN_H_SMALL - 4.0 - tk::BTN_H_SMALL } else { card.right() - 8.0 };
    let tw = (end - tile.right() - 14.0).max(10.0);
    let scale = m.text_scale.max(1.0);
    let name = attachment_label(&a.name, tw, |text| p.measure(Face::Ui, m.text, text));
    p.text(Face::Ui, m.text, tile.right() + 10.0, card.cy() - 8.0 * scale, &name, pal.text, tw);
    p.text(Face::Ui, m.text_caption, tile.right() + 10.0, card.cy() + 9.0 * scale, &a.size, pal.muted, tw);
    name != a.name
}

fn attachment_label(name: &str, width: f32, mut measure: impl FnMut(&str) -> f32) -> std::borrow::Cow<'_, str> {
    use unicode_segmentation::UnicodeSegmentation;

    if measure(name) <= width { return name.into(); }
    let (base, suffix) = name.rfind('.').filter(|&dot| dot > 0 && dot + 1 < name.len())
        .map_or((name, ""), |dot| name.split_at(dot));
    let (base, suffix) = if measure(&format!("…{suffix}")) <= width { (base, suffix) } else { (name, "") };
    let mut boundaries: Vec<_> = base.grapheme_indices(true).map(|(at, _)| at).collect();
    boundaries.push(base.len());
    let count = boundaries.len() - 1;
    let candidate = |kept: usize| {
        let left = boundaries[kept.div_ceil(2)];
        let right = boundaries[count - kept / 2];
        format!("{}…{}{suffix}", &base[..left], &base[right..])
    };
    let (mut fits, mut too_many) = (0, count);
    while fits + 1 < too_many {
        let mid = (fits + too_many) / 2;
        if measure(&candidate(mid)) <= width { fits = mid; }
        else { too_many = mid; }
    }
    candidate(fits).into()
}

/// The quoted reply in a text body, as the mock has it: a bar and small muted text drawn over
/// the plain lines from byte `q` on.
#[allow(clippy::too_many_arguments)]
fn body_highlights(p: &mut Painter, pal: &mdshared_ui::theme::Palette, body: Rect, lines: &[Line], text: &str) {
    let hits = crate::search_ui::match_ranges(text, false);
    if hits.is_empty() { return; }
    let clip = p.clip(body);
    for hit in hits {
        let first = lines.partition_point(|line| line.range.end <= hit.start);
        for line in lines[first..].iter().take_while(|line| line.range.start < hit.end) {
            let start = line.range.start;
            let left = text[start..hit.start.max(start)].chars().count();
            let right = text[start..hit.end.min(line.range.end)].chars().count();
            let (Some(&a), Some(&b)) = (line.stops.get(left), line.stops.get(right)) else { continue };
            p.fill_a(Rect::new(body.x + a.min(b), body.y + line.y, (a - b).abs(), line.height), pal.accent, 0.32);
        }
    }
    p.restore(clip);
}

fn draw_quote_lines(p: &mut Painter, pal: &mdshared_ui::theme::Palette, m: &Metrics, body_r: Rect, text: &str, lines: &[Line], q: usize, bg: Rgb) {
    let mut top: Option<(f32, f32)> = None;
    for l in lines.iter().filter(|l| l.range.start >= q) {
        let r = Rect::new(body_r.x, body_r.y + l.y, body_r.w, l.height);
        p.fill(r, bg);
        let line = text.get(l.range.clone()).unwrap_or("").trim_end();
        let line = line.trim_start_matches('>').trim_start();
        p.text(Face::Ui, m.text_small, body_r.x + 14.0, r.cy(), line, pal.muted, body_r.w - 14.0);
        top = Some(match top { Some((a, b)) => (a.min(r.y), b.max(r.bottom())), None => (r.y, r.bottom()) });
    }
    if let Some((a, b)) = top { p.fill(Rect::new(body_r.x, a + 3.0, 2.0, (b - a - 6.0).max(0.0)), pal.line); }
}

/// Captures the visible reading position in a conversation before width/height reflows.
#[allow(clippy::too_many_arguments)]
fn capture_conv_anchor(
    old_oy: f32, web: bool, old_body: Rect, main_has_lines: bool, main_lines: &[Line],
    old_cards: &[(usize, f32, f32, f32)], old_card_bodies: &[(String, Rect)],
    cards: &HashMap<String, CardBody>,
) -> Option<ConvAnchor> {
    if !web && main_has_lines && old_oy + 1.0 >= old_body.y && old_oy < old_body.bottom() {
        if let Some((off, gap)) = top_body_line(main_lines, old_body.y, old_oy) {
            return Some(ConvAnchor::MainLine(off, gap));
        }
    }
    if let Some((id, rect)) = old_card_bodies.iter().find(|(_, r)| old_oy + 1.0 >= r.y && old_oy < r.bottom()) {
        if let Some(b) = cards.get(id) {
            if let Some((off, gap)) = top_body_line(&b.lines, rect.y, old_oy) {
                return Some(ConvAnchor::CardLine(id.clone(), off, gap));
            }
        }
    }
    let &(card, top, head_end, bottom) = old_cards.iter().find(|&&(_, _, _, b)| b > old_oy + 1.0).or_else(|| old_cards.last())?;
    if old_oy < head_end {
        Some(ConvAnchor::CardHeader(card, top - old_oy))
    } else {
        let frac = ((old_oy - head_end) / (bottom - head_end).max(1.0)).clamp(0.0, 1.0);
        Some(ConvAnchor::CardBodyFrac { card, frac })
    }
}

/// The first wrapped body line at or below the top of the scrolled viewport: its starting byte
/// offset in the body text and its pixel gap from the viewport's top edge.
fn top_body_line(lines: &[Line], body_y: f32, oy: f32) -> Option<(usize, f32)> {
    if lines.is_empty() || oy <= 0.0 || oy + 1.0 < body_y { return None; }
    let line = lines.iter().find(|l| body_y + l.y + l.height > oy + 1.0).or_else(|| lines.last())?;
    Some((line.range.start, (body_y + line.y) - oy))
}

/// The scroll offset that places the line containing `byte_off` back at `gap` px below the
/// viewport's top edge after the body rewraps or shifts vertically.
fn restored_body_scroll(lines: &[Line], body_y: f32, byte_off: usize, gap: f32, view_h: f32, content_h: f32) -> f32 {
    let line = lines.iter()
        .find(|l| l.range.start <= byte_off && byte_off < l.range.end)
        .or_else(|| lines.iter().find(|l| l.range.end > byte_off))
        .or_else(|| lines.last());
    let Some(line) = line else { return 0.0 };
    (body_y + line.y - gap).clamp(0.0, (content_h - view_h).max(0.0))
}

/// A conversation's scroll for this frame: the first layout after it opened goes to its newest
/// (or first unread) card; an anchored card stays where it was in the view.
fn settle_scroll(rd: &mut Reader, view_h: f32, content_h: f32) {
    let top_of = |rd: &Reader, i: usize| rd.geo.cards.iter().find(|(c, ..)| *c == i).map(|(_, t, ..)| *t);
    // a card that came in (a reply sent, a message arrived) is brought into view: the window
    // glides the scroll to the goal (`scroll_goal`), recomputed while the card grows
    if let Some(id) = rd.reveal_new.clone() {
        let at = rd.conv.as_ref().and_then(|c| c.index_of(&id));
        match at.and_then(|i| rd.geo.cards.iter().find(|(c, ..)| *c == i).copied()) {
            Some((i, top, _, bottom)) => {
                let off = rd.scroll.offset().1 as f32;
                let goal = tv::bring_in(top, bottom, off, view_h, content_h, REPLY_FOOT);
                if rd.scroll_goal.is_none() { rd.scroll_from = Some(off); }
                rd.scroll_goal = Some(goal);
                rd.anchor = None;
                rd.open_scroll = false;
                if rd.frac(i) >= 1.0 && rd.row(i) >= 1.0 { rd.reveal_new = None; }
            }
            None => rd.reveal_new = None,
        }
        return;
    }
    if rd.scroll_goal.is_some() { return; }
    if rd.open_scroll && rd.shown != Shown::Loading {
        rd.open_scroll = false;
        let target = rd.conv.as_ref().map(|c| c.focus).unwrap_or(0);
        if let Some(t) = top_of(rd, target) {
            let off = tv::open_offset(t, 120.0, 12.0, view_h, content_h);
            rd.scroll.set_offset((0.0, f64::from(off)));
            rd.anchor = Some((target, t - off));
        }
    } else if let Some((i, sy)) = rd.anchor {
        if let Some(t) = top_of(rd, i) { rd.scroll.set_offset((0.0, f64::from(tv::anchored(t, sy, view_h, content_h)))); }
    }
}

#[cfg(test)]
mod tests {
    /// The skeleton over a held page's ground has that ground's palette: dark bars on light mail
    /// in a dark app would not show as a skeleton.
    #[test]
    fn a_skeleton_over_a_held_page_takes_the_grounds_palette() {
        use super::*;
        let (light, dark) = (Colours::new(false).pal, Colours::new(true).pal);
        assert_eq!(skeleton_pal(&dark, Some([0xff, 0xff, 0xff])), light);
        assert_eq!(skeleton_pal(&light, Some([0x22, 0x22, 0x22])), dark);
        assert_eq!(skeleton_pal(&dark, None), dark, "no held page: the app's");
    }

    /// In Junk the toolbar's Spam button is Not spam; the label is the caller's, never held over.
    #[test]
    fn the_spam_button_says_not_spam_in_junk() {
        use super::*;
        assert_eq!(Tool::Spam.shown_label(true, true), Some("Not spam"));
        assert_eq!(Tool::Spam.shown_label(true, false), Some("Spam"));
        assert_eq!(Tool::Spam.label(), "Report spam");
    }

    /// A still is never stretched: a slot resized under a popup keeps the picture's own size.
    #[test]
    fn a_still_keeps_its_shape_when_the_slot_changes() {
        use super::*;
        let slot = Rect::new(10.0, 20.0, 400.0, 300.0);
        assert_eq!(still_rect(slot, 800, 600, 2.0), Rect::new(10.0, 20.0, 400.0, 300.0));
        // narrower and shorter slot (a panel opened beside it): same size, clipped by the caller
        let narrow = Rect::new(10.0, 20.0, 320.0, 200.0);
        assert_eq!(still_rect(narrow, 800, 600, 2.0), Rect::new(10.0, 20.0, 400.0, 300.0));
        // a picture at another density is fitted to the width, its shape kept
        let r = still_rect(slot, 400, 300, 2.0);
        assert_eq!((r.w, r.h), (400.0, 300.0));
        let r = still_rect(slot, 1600, 1000, 1.0);
        assert!((r.w / r.h - 1.6).abs() < 1e-4);
    }

    #[test]
    fn reader_bar_updates_the_thread_offset_and_drops_the_card_anchor() {
        use super::*;
        let mut reader = Reader::new();
        reader.shown = Shown::Ready;
        reader.geo.view = Rect::new(200.0, 20.0, 360.0, 400.0);
        reader.scroll.set_view((360.0, 400.0));
        reader.scroll.set_content((360.0, 2400.0));
        reader.anchor = Some((1, 0.0));
        reader.reveal_new = Some("new-message".into());
        reader.scroll_goal = Some(500.0);
        let extent = reader.scroll_extent();
        let bottom = super::super::kit::scroll::exercise_vertical_bar(&mut reader.bar, extent);
        reader.scroll_to(bottom);
        assert_eq!(reader.scroll.offset().1, 2000.0);
        assert!(reader.anchor.is_none() && reader.scroll_goal.is_none());
        assert!(reader.reveal_new.is_none());
    }

    #[test]
    fn the_reader_scrollbar_is_not_part_of_the_text_body() {
        use super::*;
        let mut reader = Reader::new();
        reader.shown = Shown::Ready;
        reader.geo.view = Rect::new(200.0, 20.0, 360.0, 400.0);
        reader.scroll.set_view((360.0, 400.0));
        reader.scroll.set_content((360.0, 2400.0));
        let (track, thumb) = reader.scroll_extent().bar().expect("a long message has a bar");
        // on the track, on the thumb: the bar; in the text beside it: not
        assert!(reader.over_bar(track.x + track.w / 2.0, track.y + track.h - 2.0));
        assert!(reader.over_bar(thumb.x + thumb.w / 2.0, thumb.y + thumb.h / 2.0));
        assert!(!reader.over_bar(track.x - 4.0, thumb.y + thumb.h / 2.0));
        assert!(!reader.over_bar(reader.geo.view.x + 40.0, 200.0));
        // a short message has no bar: its right edge is text
        reader.scroll.set_content((360.0, 300.0));
        assert!(!reader.over_bar(track.x + track.w / 2.0, track.y + track.h / 2.0));
    }

    #[test]
    fn reader_overflow_preserves_reply_and_orders_the_remaining_actions() {
        use super::*;
        let (shown, hidden) = toolbar_split(320.0, 0.0);
        assert_eq!(shown.first(), Some(&Tool::Reply));
        assert_eq!(hidden, &PRIORITY[shown.len()..]);
        assert_eq!(shown.len() + hidden.len(), PRIORITY.len());
        assert!(toolbar_split(620.0, 0.0).1.is_empty());
        assert!(toolbar_split(320.0, 90.0).1.len() > hidden.len());
    }
    use super::*;

    #[test]
    fn scrolled_reader_parts_and_web_children_are_clipped_to_the_viewport() {
        let view = Rect::new(600.0, 85.0, 300.0, 600.0);
        let clipped_at_top = Rect::new(615.0, 69.0, 55.0, 32.0);
        let below = Rect::new(650.0, 690.0, 55.0, 32.0);
        let mut reader = Reader::new();
        reader.geo.view = view;
        reader.geo.tools.push((Tool::More, Rect::new(615.0, 45.0, 55.0, 35.0)));
        reader.geo.parts = vec![(Part::Att(0), clipped_at_top), (Part::CardAtt(1, 0), below)];

        assert_eq!(reader.part_at(630.0, 75.0), None);
        assert_eq!(reader.part_at(630.0, 92.0), Some(Part::Att(0)));
        assert_eq!(reader.part_rect(Part::Att(0)), Some(Rect::new(615.0, 85.0, 55.0, 16.0)));
        assert_eq!(reader.part_at(660.0, 698.0), None);
        assert_eq!(reader.part_rect(Part::CardAtt(1, 0)), None);

        // The same clipping sets the actual native child bounds for links and Copy code.
        assert_eq!(clip_to_view(clipped_at_top, view).unwrap().y, view.y);
        assert_eq!(clip_to_view(below, view), None);
        assert_eq!(clip_to_view(Rect::new(580.0, 85.0, 40.0, 120.0), view),
            Some(Rect::new(600.0, 85.0, 20.0, 120.0)));
    }

    /// A page wider than the column (a fixed-width table, a long unbreakable line) stays inside its
    /// card: in a conversation inside the frame's border and padding, in a single message inside
    /// the reader, at the 520x480 and 1280x800 windows with the pane on and off.
    #[test]
    fn review_light_message_box_starts_at_the_banner() {
        let _prefs = crate::settings::CacheScope::new();
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let cols = Colours::new(true);
        let senders = super::super::senders::Look {
            access: crate::avatars::Access::read(), client: None, scope: String::new(),
            pictures: false, junk_folder: false, contacts_loading: false, high_contrast: false,
        };
        let look = Look {
            toolbar: ToolbarAt::Top, assistant_bar: None, back: false, focused: true,
            pointer_in: false, high_contrast: false, labels: false, quick_reply: false,
            blocked_tools: vec![], selection_actions: [("", false); 5], not_spam: false, idle: Idle::Choose, scope: None,
        };
        for always in [false, true] {
            crate::settings::set_pref("emailAlwaysLightMode", json!(always));
            for conv in [false, true] {
                let mut rd = Reader { head: Some(head_of(&json!({"id":"m"}), &[])), shown: Shown::Ready,
                    html: true, flip_light: !always, banners: vec![BannerView { key:"images".into(),
                        severity: Severity::Info, title:"Images".into(), message:String::new(),
                        actions:vec![], closable:false }], ..Default::default() };
                if conv { rd.conv = Some(Conv::new(vec![tv::Card { id:"m".into(), ..Default::default() }], "m")); }
                let mut bmp = mdshared_text::Bitmap::new(960, 800);
                let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
                draw(&mut p, &cols, &Metrics::DEFAULT, Rect::new(220.0, 0.0, 740.0, 800.0), &mut rd, &look, &senders);
                let banner = rd.geo.banners[0].1;
                let slot = rd.web_slot().unwrap();
                assert_eq!(slot.x, banner.x);
                assert!(slot.right() <= banner.right() + 0.01);
            }
        }
    }

    #[test]
    fn a_wide_page_stays_inside_its_card() {
        let msg = json!({
            "id": "wide", "subject": "Wide table",
            "from": [{"name": "Sender", "email": "sender@example.net"}],
            "to": [{"name": "Robin", "email": "robin@example.net"}],
            "htmlBody": [{"partId": "1", "type": "text/html"}],
            "bodyValues": {"1": {"value": format!("<table style=\"width:1158pt\"><tr><td>x</td></tr></table><p>{}</p>", "w".repeat(400))}},
        });
        let senders = super::super::senders::Look {
            access: crate::avatars::Access::read(), client: None, scope: String::new(),
            pictures: false, junk_folder: false, contacts_loading: false, high_contrast: false,
        };
        let cols = Colours::new(false);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        // (window, pane): 520 wide has the list or the message; 1280 has the pane (~740) or the message alone
        for text_scale in [1.0_f32, 2.0] {
        let m = Metrics { text_scale, text: Metrics::DEFAULT.text * text_scale, text_small: Metrics::DEFAULT.text_small * text_scale,
            text_subject: Metrics::DEFAULT.text_subject * text_scale, text_body: Metrics::DEFAULT.text_body * text_scale, ..Metrics::DEFAULT };
        for (w, h) in [(520.0_f32, 480.0_f32), (416.0, 480.0), (740.0, 800.0), (1280.0, 800.0)] {
            // x 0: the reader alone; x 300: the reader pane beside a list (a split pane)
            for (ax, conv, wide) in [(0.0_f32, true, true), (0.0, false, true), (300.0, true, true), (300.0, false, true), (0.0, true, false), (0.0, false, false), (300.0, true, false)] {
                let mut rd = Reader::new();
                let seq = rd.opening("wide", Some(&msg), &["robin@example.net".into()]);
                assert!(rd.landed(seq, "wide", Ok(&msg), &["robin@example.net".into()], true));
                rd.html = true;
                rd.shown = Shown::Ready;
                rd.show_still = false;
                rd.test_wide = wide;
                if conv {
                    let cards = ["earlier", "wide"].map(|id| tv::Card { id: id.into(), ..Default::default() });
                    rd.conv = Some(Conv::new(cards.to_vec(), "wide"));
                }
                let mut bmp = mdshared_text::Bitmap::new((ax + w) as u32, h as u32);
                let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
                let look = Look {
                    toolbar: ToolbarAt::Top, assistant_bar: None, back: false, focused: true,
                    pointer_in: false, high_contrast: false, labels: false, quick_reply: false,
                    blocked_tools: vec![], selection_actions: [("", false); 5], not_spam: false, idle: Idle::Choose, scope: None,
                };
                draw(&mut p, &cols, &m, Rect::new(ax, 0.0, w, h), &mut rd, &look, &senders);
                let view = rd.geo.view;
                let vw = view.w;
                let pad = if conv { 20.0 } else { 24.0 };
                let b = rd.geo.body;
                let what = format!("{w}x{h} x={ax} scale={text_scale} conv={conv} wide={wide}: body {b:?} view {view:?}");
                let expect = if wide {
                    // the card's inner area (border and padding left out) in a conversation, the reader less its margin otherwise
                    if conv { (pad + 15.0, vw - 2.0 * (pad + 15.0)) } else { (pad / 2.0, vw - pad) }
                } else {
                    // the text column, and the page's own margin to its left
                    let bx = if conv { pad + 59.0 } else { m.body_x.min((vw / 4.0).max(pad)) };
                    let bw = if conv { (vw - bx - (pad + 15.0)).max(80.0) } else { (vw - bx - pad).max(40.0) };
                    (bx - WEB_MARGIN, bw + WEB_MARGIN)
                };
                assert!((b.x - expect.0).abs() < 0.01 && (b.w - expect.1).abs() < 0.01, "{what}: expected x {} w {}", expect.0, expect.1);
                let slot = rd.web_slot().unwrap_or_else(|| panic!("{what}: no page slot"));
                assert!((slot.x - (view.x + expect.0)).abs() < 0.01 && (slot.w - expect.1).abs() < 0.01, "{what}: slot {slot:?}");
                if conv {
                    // never over the frame's 1 px border at pad
                    assert!(slot.x > view.x + pad + 1.0 && slot.right() < view.right() - pad - 1.0, "{what}: slot {slot:?}");
                }
                assert!(slot.x >= view.x && slot.right() <= view.right() + 0.01, "{what}: slot {slot:?}");
            }
        }
        }
        assert_eq!(wide_slot(true, 20.0, 600.0, 10.0, 50.0), Rect::new(35.0, 10.0, 530.0, 50.0));
    }

    /// The parts the header pushes for a head, as the window's hit test sees them.
    fn header_parts(head: &Head, card: Option<u16>, open: bool, date_right: f32, ready: bool) -> Vec<Part> {
        header_geometry(head, card, open, date_right, ready).into_iter().map(|(part, _)| part).collect()
    }

    fn header_geometry(head: &Head, card: Option<u16>, open: bool, date_right: f32, ready: bool) -> Vec<(Part, Rect)> {
        use super::*;
        let mut bmp = mdshared_text::Bitmap::new(600, 400);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let cols = Colours::new(false);
        let m = Metrics::default();
        let senders = super::super::senders::Look { access: crate::avatars::Access::read(), client: None, scope: String::new(),
            pictures: false, junk_folder: false, contacts_loading: false, high_contrast: false };
        let view = Rect::new(0.0, 0.0, 600.0, 400.0);
        let g = CardGeo { w: 600.0, pad: 20.0, bx: 70.0, bw: 500.0, view, focused: true, senders: &senders };
        let mut rd = Reader::new();
        rd.opening("a", None, &[]);
        if ready { rd.shown = Shown::Ready; }
        if open { rd.toggle_recipients(); }
        let card_details = card.filter(|_| ready).map(|_| rd.card_detail_key("earlier"));
        let line = FromLine { av: Rect::new(20.0, 20.0, 32.0, 32.0), tx: 70.0, date_right, card, card_details, visible: true };
        draw_sender_header(&mut p, &cols, &m, &mut rd, head, &g, line, |r| r);
        rd.geo.parts
    }

    #[test]
    fn earlier_expanded_message_offers_its_own_details() {
        let parts = header_geometry(&head_with("ann@example.test"), Some(0), false, 505.0, true);
        assert!(parts.iter().any(|(part, _)| matches!(part, Part::CardDetails(_))));

        let mut rd = Reader::new();
        rd.opening("main", None, &[]);
        let cards = ["earlier", "another", "main"].map(|id| tv::Card { id: id.into(), ..Default::default() });
        rd.conv = Some(Conv::new(cards.clone().to_vec(), "main"));
        let first = rd.card_detail_key("earlier");
        let second = rd.card_detail_key("another");
        rd.toggle_card_details(first);
        assert!(rd.recips_open.contains("earlier"));
        assert!(!rd.recips_open.contains("another") && !rd.recipients_open());
        rd.conv = Some(Conv::new(vec![cards[1].clone(), cards[0].clone(), cards[2].clone()], "main"));
        rd.toggle_card_details(second);
        rd.toggle_card_details(first);
        assert!(rd.recips_open.contains("another") && !rd.recips_open.contains("earlier"));
    }

    #[test]
    fn attachment_label_elides_the_basename_and_keeps_the_extension() {
        let width = |text: &str| text.chars().count() as f32;
        assert_eq!(attachment_label("Budget-2026.xlsx", 12.0, width), "Bud…026.xlsx");
        assert_eq!(attachment_label("invite.ics", 10.0, width), "invite.ics");
        assert_eq!(attachment_label("README", 5.0, width), "RE…ME");
        assert_eq!(attachment_label("a\u{301}bcdef.pdf", 8.0, width), "a\u{301}…f.pdf");
    }

    #[test]
    fn a_long_second_header_line_stops_before_the_action_buttons() {
        let head = Head { to: "recipient@example.test, ".repeat(15), ..head_with("ann@example.test") };
        let date_right = 505.0;
        let parts = header_geometry(&head, None, false, date_right, true);
        let line = parts.iter().find(|(part, _)| *part == Part::ToMe).unwrap().1;
        let link = parts.iter().find(|(part, _)| *part == Part::Details).unwrap().1;
        assert_eq!(link.y, line.y);
        assert!(line.right() <= link.x && link.right() <= date_right);
    }

    fn head_with(email: &str) -> Head {
        Head { from: "Ann".into(), email: email.into(), initials: "A".into(), to: "me".into(), cc: "Bob".into(),
            date: "Dec 11, 2026, 10:00".into(), ..Default::default() }
    }

    /// Only the open message's header has the sender and the "to me" hits; a conversation card's
    /// header collapses the card instead, and a sender with no usable address has no menu.
    #[test]
    fn the_header_hits_belong_to_the_open_message_with_a_valid_address() {
        let ok = head_with("ann@example.test");
        let parts = header_parts(&ok, None, false, 560.0, true);
        assert!(parts.contains(&Part::Sender) && parts.contains(&Part::ToMe) && parts.contains(&Part::Details));
        assert!(!header_parts(&ok, None, false, 560.0, false).contains(&Part::Sender));
        let parts = header_parts(&ok, Some(1), false, 560.0, true);
        assert!(!parts.contains(&Part::Sender) && !parts.contains(&Part::ToMe) && !parts.contains(&Part::Details), "{parts:?}");
        let parts = header_parts(&head_with("not an address"), None, false, 560.0, true);
        assert!(!parts.contains(&Part::Sender));
        assert!(parts.contains(&Part::ToMe));
        let hidden = Head { to: String::new(), cc: String::new(), bcc: "me".into(), ..ok };
        assert!(header_parts(&hidden, None, false, 560.0, true).contains(&Part::ToMe));
    }

    /// When the date takes most of the recipient line, the link uses the next available line.
    #[test]
    fn the_details_link_stays_visible_with_a_dropped_date() {
        let head = head_with("ann@example.test");
        for open in [false, true] {
            let parts = header_geometry(&head, None, open, 160.0, true);
            let link = parts.iter().find(|(p, _)| *p == Part::Details).unwrap().1;
            assert!(parts.iter().filter(|(p, _)| *p == Part::ToMe).all(|(_, r)| r.bottom() <= link.y));
            assert_eq!(link.x, 70.0);
        }
    }

    /// The recipients' folded state is per message: an open starts folded, one that was expanded
    /// comes back expanded, and nothing open has nothing expanded.
    #[test]
    fn the_recipients_fold_is_kept_per_open_message() {
        let mut reader = Reader::new();
        assert!(!reader.recipients_open());
        reader.opening("a", None, &[]);
        reader.toggle_recipients();
        assert!(reader.recipients_open());
        // another message opens folded; the first keeps its own state
        reader.opening("b", None, &[]);
        assert!(!reader.recipients_open());
        reader.toggle_recipients();
        reader.opening("a", None, &[]);
        assert!(reader.recipients_open(), "the first message's fold is kept");
        reader.toggle_recipients();
        assert!(!reader.recipients_open());
        // nothing open: no header, no state to read
        reader.clear(0);
        assert!(!reader.recipients_open());
    }

    /// The details' sections come from the message alone; the Authentication rows are the
    /// server's to give (the window fills them when the load lands).
    #[test]
    fn the_details_come_from_the_message() {
        let m = json!({
            "from": [{"name": "Ann", "email": "ann@x.test"}],
            "to": [{"email": "bob@y.test"}, {"name": "Me", "email": "me@x.test"}],
            "cc": [{"name": "Cy", "email": "cy@y.test"}],
            "sentAt": "2026-12-10T09:00:00Z", "receivedAt": "2026-12-10T09:00:05Z",
            "threadId": "T1", "messageId": ["<abc@x.test>"], "size": 1234,
            "subject": "Lunch",
            "headers": [
                {"name": "Content-Type", "value": "multipart/alternative; boundary=x"},
                {"name": "X-Spam-Status", "value": "No, score=1.3 required=5.0"},
            ],
        });
        let head = head_of(&m, &["me@x.test".to_string()]);
        assert_eq!(head.spam, None, "the window checks the origin before filling the verdict");
        let want = |v: &[(&str, &str)]| v.iter().map(|(k, x)| (k.to_string(), x.to_string())).collect::<Vec<_>>();
        let section = |name: &str| head.details.sections.iter().find(|(n, _)| *n == name).map(|(_, r)| r.clone()).unwrap_or_default();
        assert_eq!(head.details.sections.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
            [ROUTING, AUTHENTICATION, IDENTIFIERS, PROPERTIES, SPAM_ANALYSIS]);
        let routing = section(ROUTING);
        assert_eq!(routing[0], ("From".into(), "Ann\nann@x.test".into()));
        assert_eq!(routing[1], ("To".into(), "bob@y.test, Me <me@x.test>".into()));
        assert_eq!(routing[2], ("Cc".into(), "Cy\ncy@y.test".into()));
        assert_eq!(routing[3].0, "Sent");
        assert!(!routing[3].1.is_empty(), "the Date header's time is in the local form");
        assert_eq!(routing[4].0, "Received");
        assert_eq!(section(IDENTIFIERS), want(&[("Message ID", "abc@x.test"), ("Thread ID", "T1")]));
        assert_eq!(section(PROPERTIES), want(&[("Subject", "Lunch"), ("Size", "1 KB · multipart/alternative")]));
        assert!(section(AUTHENTICATION).is_empty());
        assert!(section(SPAM_ANALYSIS).is_empty());
        let mut d = head.details.clone();
        let spam = crate::spam::analyze(m["headers"].as_array().unwrap()).unwrap();
        d.set_security(want(&[("SPF", "Pass · x.test"), ("DMARC", "Pass · x.test")]), Some(&spam), None, false, false);
        assert_eq!(d.sections.iter().find(|(n, _)| *n == AUTHENTICATION).unwrap().1,
            want(&[("SPF", "Pass · x.test"), ("DMARC", "Pass · x.test"), ("Spam score", "1.3 · ham")]));
        assert_eq!(d.sections.iter().find(|(n, _)| *n == SPAM_ANALYSIS).unwrap().1, want(&[
            ("Verdict", "Clean"),
            ("Score", "1.30 (spam at 5.00)"),
            ("AI verdict", "Not run on this message"),
            ("Server header", "X-Spam-Status: No"),
        ]));
    }

    #[test]
    fn the_details_align_sections_and_wrap_checks_as_chips() {
        let mut bmp = mdshared_text::Bitmap::new(800, 500);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let m = Metrics::default();
        let trust = crate::auth::Trust { present: true, trusted: true, results: crate::auth::parse(
            "mx; spf=pass; spf=none smtp.helo=mx.test; dkim=fail; dmarc=softfail; iprev=mismatch policy.iprev=192.0.2.2",
        ) };
        let spam = crate::spam::analyze(&[json!({"name": "X-Spam-Status", "value": "No, score=-4.30 required=5.00"})]).unwrap();
        let mut d = details_of(&json!({"from": [{"email": "sender@example.test"}], "threadId": "thread"}));
        d.set_security(crate::auth::detail_rows(&trust), Some(&spam), None, false, false);
        let (items, _) = layout_details(&p, &Colours::new(false), &m, &d, 760.0, false);
        let label = |name| items.iter().find_map(|item| match item {
            DetailItem::Label { text, rect, .. } if *text == name => Some(*rect),
            _ => None,
        }).unwrap();
        assert_eq!(label(ROUTING).y, label(AUTHENTICATION).y);
        assert_eq!(label(IDENTIFIERS).y, label(PROPERTIES).y);
        assert!(label(SPAM_ANALYSIS).y > label(PROPERTIES).y);
        let value_item = |text| items.iter().find_map(|item| match item {
            DetailItem::Value { value, rect, chip, .. } if value.text == text => Some((*rect, *chip)),
            _ => None,
        }).unwrap();
        let from = value_item("sender@example.test").0;
        assert_eq!(from.y, label("From").y);
        assert!(from.x >= label("From").right());
        let check = |text| value_item(text).1.unwrap();
        let (spf, spf_rect) = check("SPF Pass");
        let (helo, helo_rect) = check("SPF (HELO) None · mx.test");
        let (dkim, _) = check("DKIM Fail");
        let (dmarc, _) = check("DMARC Soft fail");
        let (dns, dns_rect) = check("Reverse DNS Mismatch · 192.0.2.2");
        let (score, _) = check("Spam score −4.3 · ham");
        assert!(matches!(spf.severity, Some(Severity::Success)));
        assert!(helo.severity.is_none());
        assert!(matches!(dkim.severity, Some(Severity::Error)));
        assert!(matches!(dmarc.severity, Some(Severity::Warning)));
        assert!(matches!(dns.severity, Some(Severity::Warning)));
        assert_eq!(score.icon, Some(icons::SHIELD));
        assert_eq!(spf_rect.y, helo_rect.y);
        assert!(dns_rect.y > spf_rect.y);
        assert!(value_item("−4.30 (spam at 5.00)").0.right() > 400.0);
    }

    #[test]
    fn conversation_detail_values_wrap_inside_the_card_and_can_be_copied() {
        use mdshared_ui::keys::{KeyName, Mods};
        let msg = json!({"id": "main", "subject": "Lunch", "threadId": "t", "messageId": ["abc@x.test"],
            "to": [{"email": format!("{}@example.test", "a".repeat(100))}],
            "cc": [{"email": "cc@example.test"}]});
        let mut rd = Reader::new();
        let seq = rd.opening("main", Some(&msg), &[]);
        assert!(rd.landed(seq, "main", Ok(&msg), &[], false));
        rd.conv = Some(Conv::new(vec![tv::Card { id: "older".into(), ..Default::default() },
            tv::Card { id: "main".into(), ..Default::default() }], "main"));
        rd.head.as_mut().unwrap().details.set_security(vec![("SPF".into(), "Pass · x.test".into())], None, None, false, false);
        rd.toggle_recipients();
        let area = Rect::new(0.0, 0.0, 650.0, 800.0);
        draw_detail_test_pane(&mut rd, area);
        let id = rd.geo.detail_values.iter().find(|v| v.text == "abc@x.test").unwrap().rect;
        let spf = rd.geo.detail_values.iter().find(|v| v.text == "SPF Pass · x.test").unwrap().rect;
        assert!(spf.x >= id.right(), "the authentication chips occupy the right column");
        assert!(rd.geo.detail_values.iter().all(|v| v.rect.right() <= area.right() - 20.0 - 15.0));
        assert_eq!(rd.part_at(id.cx(), id.cy()), None);
        assert!(rd.press(id.cx(), id.cy(), Mods::default(), 1));
        assert!(rd.release());
        let mods = Mods { ctrl: true, ..Mods::default() };
        rd.selection_text().key(&KeyName::Char('a'), mods);
        assert!(matches!(rd.selection_text().key(&KeyName::Char('c'), mods), Some(seltext::Action::Copy(text)) if text == "abc@x.test"));
        assert!(rd.conv.as_ref().unwrap().is_open(1));
    }

    fn draw_detail_test_pane(rd: &mut Reader, area: Rect) {
        let mut bmp = mdshared_text::Bitmap::new(area.w as u32, area.h as u32);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let look = Look { toolbar: ToolbarAt::Top, assistant_bar: None, back: false, focused: true,
            pointer_in: false, high_contrast: false, labels: false, quick_reply: false,
            blocked_tools: vec![], selection_actions: [("", false); 5], not_spam: false, idle: Idle::Choose, scope: None };
        let senders = super::super::senders::Look { access: crate::avatars::Access::read(), client: None, scope: String::new(),
            pictures: false, junk_folder: false, contacts_loading: false, high_contrast: false };
        draw_pane(&mut p, &Colours::new(false), &Metrics::default(), area, rd, &look, &senders);
    }

    #[test]
    fn expanded_recipient_lists_preserve_later_recipients_for_display_and_copy() {
        use mdshared_ui::keys::{KeyName, Mods};
        let mut to: Vec<_> = (0..12).map(|i| json!({"email": format!("person-{i}@example.test")})).collect();
        to.push(json!({"name": "Last\u{202e}\n Name", "email": "last@example.test"}));
        let mut cc = to.clone();
        cc.last_mut().unwrap()["email"] = json!("last-cc@example.test");
        let msg = json!({"id": "mail", "to": to, "cc": cc});
        let mut rd = Reader::new();
        let seq = rd.opening("mail", Some(&msg), &[]);
        assert!(rd.landed(seq, "mail", Ok(&msg), &[], false));
        rd.toggle_recipients();
        draw_detail_test_pane(&mut rd, Rect::new(0.0, 0.0, 650.0, 850.0));
        for email in ["last@example.test", "last-cc@example.test"] {
            let value = rd.geo.detail_values.iter().find(|v| v.text.ends_with(&format!("<{email}>"))).unwrap();
            let rect = value.rect;
            let expected = value.text.clone();
            assert!(expected.ends_with(&format!("Last  Name <{email}>")));
            assert!(!expected.contains(['\n', '\u{202e}']));
            assert!(rd.press(rect.x + 3.0, rect.y + 3.0, Mods::default(), 1));
            rd.release();
            rd.selection_text().select_all();
            assert!(matches!(rd.selection_text().key(&KeyName::Char('c'), Mods { ctrl: true, ..Default::default() }), Some(seltext::Action::Copy(text)) if text == expected));
        }
    }

    #[test]
    fn redrawing_a_selected_long_recipient_list_paints_only_the_visible_selection() {
        use mdshared_ui::keys::Mods;
        let to: Vec<_> = (0..80).map(|i| json!({"email": format!("person-{i}@example.test")})).collect();
        let details = details_of(&json!({"to": to}));
        let m = Metrics::default();
        let normal = Colours::new(false);
        let mut contrast = Colours::new(false);
        contrast.pal = mdshared_ui::tokens::HIGH_CONTRAST_LIGHT;
        let mut bmp = mdshared_text::Bitmap::new(360, 400);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let area = Rect::new(0.0, 0.0, 340.0, 0.0);
        let (items, _) = layout_details(&p, &normal, &m, &details, area.w, false);
        let viewport = items.iter().find_map(|item| match item {
            DetailItem::Value { value, rect, layout, .. } if value.text.starts_with("person-0@") => {
                let lines = richtext::lines(layout, &value.text, p.scale);
                assert!(lines.len() > 20);
                // Expose just the middle of one wrapped line, with selected lines above and below.
                let line = &lines[8];
                Some(Rect::new(rect.x, rect.y + line.y + line.height / 3.0, rect.w, line.height / 3.0))
            }
            _ => None,
        }).unwrap();
        let senders = super::super::senders::Look { access: crate::avatars::Access::read(), client: None, scope: String::new(),
            pictures: false, junk_folder: false, contacts_loading: false, high_contrast: false };
        let g = CardGeo { w: area.w, pad: 0.0, bx: 0.0, bw: area.w, view: viewport, focused: true, senders: &senders };
        let mut rd = Reader::new();
        rd.geo.view = viewport;
        p.offset(3.0, 7.0);
        p.clip(viewport);
        draw_details(&mut p, &normal, &m, &mut rd, &items, area, &g, None, |r| r);
        assert!(rd.press(viewport.x + 2.0, viewport.cy(), Mods::default(), 1));
        rd.release();
        rd.selection_text().select_all();
        assert!(rd.selection_text().selected_text().ends_with("person-79@example.test"));

        let paints = [&normal, &contrast].map(|cols| {
            let (items, _) = layout_details(&p, cols, &m, &details, area.w, false);
            DETAIL_TEXT_PAINTS.set(0);
            draw_details(&mut p, cols, &m, &mut rd, &items, area, &g, None, |r| r);
            DETAIL_TEXT_PAINTS.get()
        });
        assert_eq!(paints, [1, 2], "one base paint, plus one visible highlight pass in high contrast");
    }

    #[test]
    fn resizing_selected_details_updates_the_keyboard_line_geometry() {
        use mdshared_ui::keys::Mods;
        let message_id = format!("{}@example.test", "abcdefghij".repeat(10));
        let msg = json!({"id": "mail", "messageId": [message_id]});
        let mut rd = Reader::new();
        let seq = rd.opening("mail", Some(&msg), &[]);
        assert!(rd.landed(seq, "mail", Ok(&msg), &[], false));
        rd.toggle_recipients();
        draw_detail_test_pane(&mut rd, Rect::new(0.0, 0.0, 850.0, 700.0));
        let value = rd.geo.detail_values.iter().find(|v| v.text == message_id).unwrap();
        let rect = value.rect;
        let wide_lines = value.lines.len();
        assert!(rd.press(rect.x + 2.0, rect.y + 2.0, Mods::default(), 1));
        rd.release();
        rd.selection_text().select_all();
        draw_detail_test_pane(&mut rd, Rect::new(0.0, 0.0, 290.0, 90.0));
        assert!(rd.geo.detail_values.iter().all(|v| v.text != message_id));
        let offscreen_caret = rd.detail_text.caret_line();
        draw_detail_test_pane(&mut rd, Rect::new(0.0, 0.0, 290.0, 700.0));
        let narrow_lines = rd.geo.detail_values.iter().find(|v| v.text == message_id).unwrap().lines.len();
        assert!(narrow_lines > wide_lines);
        assert_eq!(offscreen_caret, Some(narrow_lines - 1));
        assert_eq!(rd.detail_text.selected_text(), message_id);
    }

    #[test]
    fn landing_the_full_header_clears_the_listed_header_selection() {
        use mdshared_ui::keys::Mods;
        let mut rd = Reader::new();
        let listed = json!({"id": "mail", "subject": "Listed subject"});
        let seq = rd.opening("mail", Some(&listed), &[]);
        rd.toggle_recipients();
        draw_detail_test_pane(&mut rd, Rect::new(0.0, 0.0, 650.0, 650.0));
        let rect = rd.geo.detail_values.iter().find(|v| v.text == "Listed subject").unwrap().rect;
        assert!(rd.press(rect.x + 2.0, rect.y + 2.0, Mods::default(), 1));
        rd.selection_text().select_all();
        assert_eq!(rd.selection_text().selected_text(), "Listed subject");
        let full = json!({"id": "mail", "subject": "Full subject"});
        assert!(rd.landed(seq, "mail", Ok(&full), &[], false));
        assert!(!rd.selecting);
        assert!(rd.selection_text().selected_text().is_empty());
    }

    #[test]
    fn an_ai_review_can_display_on_its_own() {
        let mut d = details_of(&json!({}));
        let header = json!({"name": "X-Spam-AI", "value": "bulk_spam; tier=1; reason=\"repeated pitch\""});
        let ai = crate::spam::ai_review(&[header], None);
        d.set_security(vec![], None, ai, true, false);
        assert_eq!(d.sections.last().unwrap().1, vec![("AI verdict".into(), "BULK SPAM · repeated pitch".into())]);
        assert_eq!(d.ai_category.as_deref(), Some("BULK SPAM"));
        assert!(matches!(ai_tone("BULK SPAM"), Severity::Error));
        assert!(matches!(ai_tone("TRANSACTIONAL"), Severity::Success));
        assert!(matches!(ai_tone("UNSOLICITED SALES"), Severity::Warning));
    }

    /// Detail values are one line each: breaks and control characters are spaces, bidi controls
    /// go, and a long value is cut.
    #[test]
    fn detail_values_are_tidied() {
        assert_eq!(tidy("a\r\nb\tc\u{202e}d\u{0007}e"), "a  b cd e");
        let long = tidy(&"x".repeat(500));
        assert_eq!(long.chars().count(), 201);
        assert!(long.ends_with('\u{2026}'));
        let mut d = details_of(&json!({}));
        d.fill(SPAM_ANALYSIS, vec![("Verdict".into(), "Spam\nX-Injected: 1".into())]);
        assert_eq!(d.sections.last().unwrap().1, vec![("Verdict".to_string(), "Spam X-Injected: 1".to_string())]);
    }

    #[test]
    fn the_chip_shows_only_the_spam_verdict() {
        let head = |value| Head {
            spam: crate::spam::analyze(&[json!({"name": "X-Spam-Status", "value": value})]),
            ..Default::default()
        };
        assert_eq!(spam_chip(&head("No, score=1.3 required=5")), None);
        assert_eq!(spam_chip(&head("No, score=4 required=5")), None);
        assert_eq!(spam_chip(&head("Yes, score=8 required=5")), Some("Spam"));
        assert_eq!(spam_chip(&head("Yes")), Some("Spam"));
        assert_eq!(spam_chip(&Head::default()), None);
    }
    use serde_json::json;

    #[test]
    fn the_compact_toolbar_reserves_the_rightmost_slot_for_the_drawer() {
        let bar = Rect::new(104.0, 40.0, 416.0, 46.0);
        let tools = reserve_assistant_drawer(bar);
        let drawer = assistant_drawer_rect(bar);
        let more = Rect::new(tools.right() - TOOL_PAD - TOOL_BTN, drawer.y, TOOL_BTN, TOOL_BTN);
        assert_eq!(drawer.right(), bar.right() - TOOL_PAD);
        assert_eq!(more.right() + TOOL_GAP, drawer.x);
        let (_, hidden_before) = toolbar_split(bar.w, 76.0);
        let (_, hidden_after) = toolbar_split(tools.w, 76.0);
        assert!(hidden_after.len() > hidden_before.len());
        assert!(hidden_after.contains(&Tool::Spam));
    }

    #[test]
    fn a_toolbar_scrolled_out_of_its_pane_is_not_keyboard_visible() {
        let mut reader = Reader::new();
        let pane = Rect::new(300.0, 40.0, 400.0, 450.0);
        for (y, visible) in [(39.0, false), (40.0, true), (180.0, true), (480.0, false)] {
            reader.geo.tools = vec![(Tool::More, Rect::new(655.0, y, 32.0, 32.0))];
            assert_eq!(reader.tool_in_view(Tool::More, pane).is_some(), visible);
        }
    }

    #[test]
    fn the_same_message_landing_twice_keeps_its_page() {
        let m = Arc::new(json!({"id": "m1", "from": [{"name": "A", "email": "a@x.test"}], "subject": "s", "receivedAt": "2026-12-01T10:00:00Z",
            "htmlBody": [{"partId": "1", "type": "text/html"}], "bodyValues": {"1": {"value": "<p>hi</p>"}}}));
        let mut b = CardBody::loading(Head::default());
        b.landed(m.clone(), &[], true);
        b.html = true;
        b.page_h = Some(480.0);
        b.page_shown = true;
        // a second fetch of it (a Reply while it loaded) changes nothing of the page
        b.landed(m, &[], true);
        assert!(b.html);
        assert_eq!(b.page_h, Some(480.0));
        assert!(b.page_shown);
        // another message in the card's place starts over
        let other = Arc::new(json!({"id": "m2", "subject": "t", "receivedAt": "2026-12-01T10:00:00Z"}));
        b.landed(other, &[], true);
        assert!(!b.html);
        assert_eq!(b.page_h, None);
        assert!(!b.page_shown);
    }

    #[test]
    fn a_reply_folds_behind_its_attribution() {
        let t = "Sounds good.\n\nOn Mon, 3 Nov 2025, Ada <a@x.test> wrote:\n> Shall we?\n> Yes.\n";
        let at = fold_text(t).unwrap();
        assert_eq!(&t[..at], "Sounds good.\n\n");
        let w = "Hi\nOn Mon, 3 Nov 2025 at 10:00, Ada Fernwood\n<a@x.test> wrote:\n> q\n";
        assert!(w[fold_text(w).unwrap()..].starts_with("On Mon"));
        assert_eq!(fold_text("> only\n> quote\n"), None);
        assert_eq!(fold_text("no quote here\n"), None);
    }

    #[test]
    fn outlook_history_folds() {
        let t = "Thanks!\n\n________________________________\nFrom: Ada <a@x.test>\nSent: Monday\nTo: me\nSubject: Re: x\n\nbody\n";
        let at = fold_text(t).unwrap();
        assert!(t[at..].starts_with("____"));
        let o = "ok\n-----Original Message-----\nFrom: a\n";
        assert_eq!(&o[fold_text(o).unwrap()..], "-----Original Message-----\nFrom: a\n");
    }

    #[test]
    fn html_history_folds_and_forwards_do_not() {
        let g = "<div>Thanks</div><div class=\"gmail_quote\"><div class=\"gmail_attr\">On Mon, Ada wrote:</div><blockquote class=\"gmail_quote\" type=\"cite\"><div>old</div><blockquote>older</blockquote></blockquote></div><p>sig</p>";
        let f = fold_html(g);
        assert!(f.starts_with("<div>Thanks</div><details"), "{f}");
        assert!(f.contains("</div></details><p>sig</p>"), "{f}");
        let a = "<p>Yes</p><div>On Mon, Ada wrote:</div><blockquote type=\"cite\"><p>q</p></blockquote>";
        assert!(fold_html(a).contains("</summary><div>On Mon"));
        let o = "<p>Thanks</p><hr style=\"display:inline-block\"><div id=\"divRplyFwdMsg\"><b>From:</b> Ada</div><div>old text</div>";
        let f = fold_html(o);
        assert!(f.starts_with("<p>Thanks</p><details") && f.contains("</summary><hr") && f.ends_with("</details>"), "{f}");
        let ol = "<p>Thanks</p><p><b>From:</b> Ada<br><b>Sent:</b> Monday<br><b>To:</b> me<br><b>Subject:</b> x</p><p>old</p>";
        let f = fold_html(ol);
        assert!(f.starts_with("<p>Thanks</p><details") && f.contains("</summary><p><b>From:"), "{f}");
        let fwd = "<p>FYI</p><div class=\"gmail_quote\">---------- Forwarded message ---------<br>x</div>";
        assert_eq!(fold_html(fwd), fwd);
        let only = "<div class=\"gmail_quote\"><blockquote type=\"cite\">q</blockquote></div>";
        assert_eq!(fold_html(only), only);
        assert_eq!(fold_html("<p>plain</p>"), "<p>plain</p>");
    }

    /// The HTML fold's toggle shows its state: "Show quoted text" closed, "Hide quoted text" open
    /// (the card pill's wording), switched by the `details` element's own `open`, so a second
    /// click folds the quote again; the static label no longer names it whatever its state.
    #[test]
    fn the_html_fold_toggle_reads_hide_when_open() {
        let f = fold_html("<p>Yes</p><div>On Mon, Ada wrote:</div><blockquote type=\"cite\"><p>q</p></blockquote>");
        assert!(f.contains("<details class=\"mdq-fold\""), "{f}");
        assert!(!f.contains("<details open") && !f.contains("aria-label=\"Show quoted text\""), "starts folded, no fixed name: {f}");
        let summary = &f[f.find("<summary").unwrap()..f.find("</summary>").unwrap()];
        // the dots are not read out; each state has its own label
        let dots = "<span aria-hidden=\"true\">\u{2022}\u{2022}\u{2022}  </span>";
        assert!(summary.contains(&format!("<span class=\"mdq-show\">{dots}Show quoted text</span>")), "{summary}");
        assert!(summary.contains(&format!("<span class=\"mdq-hide\">{dots}Hide quoted text</span>")), "{summary}");
        // closed shows only "Show", open only "Hide" (the page's CSS, main.rs `page`)
        assert!(QUOTE_FOLD_CSS.contains("details.mdq-fold[open]>summary>.mdq-show"));
        assert!(QUOTE_FOLD_CSS.contains("details.mdq-fold:not([open])>summary>.mdq-hide{display:none"));
        assert!(QUOTE_FOLD_CSS.contains("summary:hover{"), "the toggle answers the pointer");
        // the body gets no stylesheet, colour or background (main.rs classes the body by them)
        let markup = f.to_ascii_lowercase();
        assert!(["<style", "color", "background", "<font", "<svg", "<body"].iter().all(|k| !markup.contains(k)), "{markup}");
        assert_eq!(f.matches("<details").count(), 1);
    }

    /// Outlook's own markup (made-up bodies): its head style is not text, a divRplyFwdMsg that holds
    /// the sender's text is not a quote, and a reply folds only its history, from the rule, the
    /// `appendonsend` div or the `border-top` separator.
    #[test]
    fn outlook_new_text_never_folds() {
        // the folded part holds whole elements: no wrapper's close tag ends the details early
        let balanced = |f: &str| {
            let folded = &f[f.find("</summary>").expect(f)..f.find("</details>").expect(f)];
            assert_eq!(folded.matches("<div").count(), folded.matches("</div").count(), "{f}");
            assert_eq!(folded.matches("<p").count() - folded.matches("<pre").count(), folded.matches("</p>").count(), "{f}");
        };
        let head = "<html><head><meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\"><style type=\"text/css\" style=\"display:none;\"> P {margin-top:0;margin-bottom:0;} </style><title>x</title></head>";
        // the whole message inside divRplyFwdMsg, no header block: nothing folds
        let own = format!("{head}<body dir=\"ltr\"><div id=\"divRplyFwdMsg\" dir=\"ltr\"><div style=\"font-family:Calibri\">Hello both, the figures are attached.</div><div>&nbsp;</div><div><b>Robin Ashgrove:</b> Finance</div></div></body></html>");
        assert_eq!(fold_html(&own), own);
        let clean = crate::mailview::sanitize_mail_html_opts(&own, false);
        assert_eq!(fold_html(&clean), clean, "sanitised: {clean}");
        assert!(clean.contains("figures are attached"));
        // only a header block before the quote, the style in the head: nothing folds either
        let only = format!("{head}<body><!-- note --><div>&nbsp;</div><div id=\"divRplyFwdMsg\" dir=\"ltr\"><font face=\"Calibri\"><b>From:</b> Ada &lt;ada@example.com&gt;<br><b>Sent:</b> Monday<br><b>Subject:</b> x</font></div><div>old</div></body></html>");
        assert_eq!(fold_html(&only), only);
        // Outlook on the web: the reply stays, the rule, appendonsend and history fold
        let web = format!("{head}<body dir=\"ltr\"><div class=\"elementToProof\">Sounds good.</div><div id=\"appendonsend\"></div><hr style=\"display:inline-block;width:98%\" tabindex=\"-1\"><div id=\"divRplyFwdMsg\" dir=\"ltr\"><font face=\"Calibri, sans-serif\"><b>From:</b> Ada &lt;ada@example.com&gt;<br><b>Sent:</b> Monday, March 2, 2026 3:00 PM<br><b>To:</b> Gus<br><b>Subject:</b> Plan</font><div>&nbsp;</div></div><div>old text</div></body></html>");
        let f = fold_html(&web);
        assert!(f.contains("Sounds good.</div><details") && f.contains("</summary><div id=\"appendonsend\">") && f.contains("old text</div></details></body>"), "{f}");
        let clean = crate::mailview::sanitize_mail_html_opts(&web, false);
        let f = fold_html(&clean);
        let (kept, folded) = f.split_once("<details").expect(&f);
        assert!(kept.contains("Sounds good.") && folded.contains("old text") && folded.contains("From:"), "{f}");
        // the sender's text in divRplyFwdMsg, a real header further in: only the header on folds
        let nested = format!("{head}<body><div id=\"divRplyFwdMsg\"><div>See below.</div><div><b>From:</b> Ada<br><b>Sent:</b> Monday<br><b>To:</b> Gus<br><b>Subject:</b> Plan</div><div>old</div></div></body></html>");
        let f = fold_html(&nested);
        assert!(f.contains("See below.</div><details") && f.contains("</summary><div><b>From:") && f.contains("old</div></details></div></body>"), "{f}");
        balanced(&f);
        // Outlook desktop: the header in a border-top div; the fold opens at that div
        let desk = format!("{head}<body lang=\"EN-GB\"><div class=\"WordSection1\"><p class=\"MsoNormal\">Will do.<o:p></o:p></p><p class=\"MsoNormal\"><o:p>&nbsp;</o:p></p><div><div style=\"border:none;border-top:solid #E1E1E1 1.0pt;padding:3.0pt 0cm 0cm 0cm\"><p class=\"MsoNormal\"><b>From:</b> Ada &lt;ada@example.com&gt;<br><b>Sent:</b> 02 March 2026 15:00<br><b>To:</b> Gus<br><b>Subject:</b> Plan<o:p></o:p></p></div></div><p class=\"MsoNormal\">old<o:p></o:p></p></div></body></html>");
        let f = fold_html(&desk);
        assert!(f.contains("&nbsp;</o:p></p><details") && f.contains("</summary><div><div style=\"border:none;border-top"), "{f}");
        assert!(f.contains("old<o:p></o:p></p></details></div></body>"), "{f}");
        balanced(&f);
        // a translated header block is a header too
        let de = format!("{head}<body><div>Passt.</div><hr><div id=\"divRplyFwdMsg\"><b>Von:</b> Ada<br><b>Gesendet:</b> Montag<br><b>Betreff:</b> Plan</div><div>alt</div></body></html>");
        assert!(fold_html(&de).contains("Passt.</div><details"));
        // Word's header labels in spans, and a head left open, count too
        let word = "<html><head><style>p{}</style><body><div>Passt.</div><hr><div id=\"divRplyFwdMsg\"><b><span lang=\"de\">Von:</span></b><span lang=\"de\"> Ada<br><b>Gesendet:</b> Montag</span></div><div>alt</div></body></html>";
        assert!(fold_html(word).contains("Passt.</div><details"), "{}", fold_html(word));
        assert_eq!(fold_html("<html><head><style>p{}</style><body><div id=\"divRplyFwdMsg\"><b>From:</b> Ada<br><b>Sent:</b> x</div><div>old</div></body></html>").matches("<details").count(), 0);
        // the rule above a bold From: block folds with it
        let rule = format!("{head}<body><p>Thanks</p><hr><p><b>From:</b> Ada<br><b>Sent:</b> Monday<br><b>To:</b> me<br><b>Subject:</b> x</p><p>old</p></body></html>");
        let f = fold_html(&rule);
        assert!(f.contains("Thanks</p><details") && f.contains("</summary><hr><p><b>From:") && f.contains("old</p></details></body>"), "{f}");
        balanced(&f);
        // a first divRplyFwdMsg with the sender's text, a second with the header
        let two = format!("{head}<body><div id=\"divRplyFwdMsg\"><div>My text</div></div><hr><div id=\"divRplyFwdMsg\"><b>From:</b> Ada<br><b>Sent:</b> Monday</div><div>old</div></body></html>");
        let f = fold_html(&two);
        assert!(f.contains("My text</div></div><details") && f.contains("</summary><hr>"), "{f}");
        balanced(&f);
        // a newsletter's style and misnested inline tags in the history stay inside the fold
        let news = format!("{head}<body><div class=\"WordSection1\"><p>Thanks</p><div style=\"border:none;border-top:solid #E1E1E1 1.0pt\"><p><b>From:</b> Ada<br><b>Sent:</b> Monday<br><b>To:</b> me<br><b>Subject:</b> x</p></div><style>q{{color:red}} div{{}}</style><p><font><b>bold</font></b> text</span></p><p>after style</p><script>if (a</div>) {{}}</script><p>last old</p></div></body></html>");
        let f = fold_html(&news);
        let folded = &f[f.find("</summary>").expect(&f)..f.find("</details>").expect(&f)];
        assert!(folded.contains("q{color:red}") && folded.contains("after style") && folded.contains("last old"), "{f}");
        assert!(f.contains("last old</p></details></div></body>"), "{f}");
        assert_eq!(folded.matches("<div").count(), folded.matches("</div").count() - 1, "the script's text holds one: {f}");
        // several style blocks (one upper case, one with a child selector), a comment holding a
        // close tag and an inline tag closed inside a div: the fold still ends at the wrapper's close
        let many = format!("{head}<body><div class=\"WordSection1\"><p>Thanks</p><div style=\"border:none;border-top:solid #E1E1E1 1.0pt\"><p><b>From:</b> Ada<br><b>Sent:</b> Monday<br><b>To:</b> me<br><b>Subject:</b> x</p></div><STYLE>div>p{{margin:0}}</STYLE><style>a>b{{}}</style><!-- </div> --><font><div>misnested</font> still old</div><p>tail old</p></div></body></html>");
        let f = fold_html(&many);
        let folded = &f[f.find("</summary>").expect(&f)..f.find("</details>").expect(&f)];
        assert!(folded.contains("still old</div>") && folded.contains("tail old") && folded.contains("div>p{margin:0}"), "{f}");
        assert!(f.contains("tail old</p></details></div></body>"), "{f}");
        // a sender line between the rule and the header stays out of the fold
        let line = format!("{head}<body><p>Thanks</p><hr>Sent from my desk<br><p><b>From:</b> Ada<br><b>Sent:</b> Monday<br><b>To:</b> me</p><p>old</p></body></html>");
        let f = fold_html(&line);
        assert!(f.contains("Sent from my desk<br><details"), "{f}");
        // a character of more than one byte across the header's look-ahead window: no panic
        let pre = "<p>Thanks</p><p>";
        let hdr = "<b>From:</b> Ada<br><b>Sent:</b> Monday<br>";
        let wide = format!("{pre}{hdr}{}\u{e9}<b>To:</b> me</p><p>old</p>", "a".repeat(899 - hdr.len()));
        assert!(!wide.is_char_boundary(pre.len() + 900));
        let _ = fold_html(&wide);
        let wide = format!("{pre}{hdr}<b>To:</b> me{}\u{e9}</p><p>old</p>", "a".repeat(899 - hdr.len() - 13));
        assert!(!wide.is_char_boundary(pre.len() + 900));
        assert!(fold_html(&wide).contains("Thanks</p><details"));
    }

    /// A typography change (text size, face, scale, width) is another layout: a selection never
    /// reuses lines made for the old one; the same inputs are the same layout.
    #[test]
    fn a_layout_key_follows_size_face_scale_and_width() {
        use super::*;
        let k = |scale, w, face, size, len| LayoutKey::new(scale, w, face, size, len);
        let base = k(1.0, 500.0, Face::Ui, 14.0, 90);
        assert_eq!(base, k(1.0, 500.0, Face::Ui, 14.0, 90));
        assert_ne!(base, k(1.0, 500.0, Face::Ui, 28.0, 90), "text size 200 %");
        assert_ne!(base, k(1.0, 500.0, Face::Mono, 14.0, 90));
        assert_ne!(base, k(1.5, 500.0, Face::Ui, 14.0, 90));
        assert_ne!(base, k(1.0, 499.0, Face::Ui, 14.0, 90));
        assert_ne!(base, k(1.0, 500.0, Face::Ui, 14.0, 91));
    }

    /// A selection drag held below the view scrolls the reader on each tick and the selection
    /// grows onto the text scrolled in; back inside, or let go, the ticks do nothing (the timer
    /// stops). Above the view it scrolls back up, and stops at the top (I5).
    #[test]
    fn a_drag_held_past_the_edge_scrolls_and_grows_the_selection() {
        use super::*;
        use mdshared_ui::keys::Mods;
        let mut rd = Reader::new();
        let text: String = (0..200).map(|i| format!("line {i}
")).collect();
        rd.body.set_text(&text);
        rd.shown = Shown::Ready;
        let mut bmp = mdshared_text::Bitmap::new(400, 400);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let pal = Colours::new(false).pal;
        rd.geo.lines = seltext::lines(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, 300.0, Face::Ui, 14.0, &rd.body);
        rd.body.set_lines(&rd.geo.lines);
        let h = rd.geo.lines.last().map(|l| l.y + l.height).unwrap();
        rd.geo.view = Rect::new(0.0, 0.0, 300.0, 200.0);
        rd.geo.body = Rect::new(0.0, 0.0, 300.0, h);
        rd.geo.content_h = h;
        rd.scroll.set_view((300.0, 200.0));
        rd.scroll.set_content((300.0, f64::from(h)));
        let off = |rd: &Reader| rd.scroll.offset().1;
        let len = |rd: &Reader| rd.body.selected_text().len();

        assert!(rd.press(10.0, 5.0, Mods::default(), 1));
        assert!(rd.drag(10.0, 150.0));
        assert_eq!(rd.edge_step(), 0.0, "inside the view: no edge scroll");
        assert!(!rd.edge_tick());
        let inside = len(&rd);
        assert!(inside > 0);

        assert!(rd.drag(10.0, 260.0));
        assert!(rd.edge_step() > 0.0, "below the view: it scrolls down");
        let mut last = (off(&rd), len(&rd));
        for _ in 0..5 {
            assert!(rd.edge_tick());
            let now = (off(&rd), len(&rd));
            assert!(now.0 > last.0 && now.1 > last.1, "each tick scrolls and the selection grows: {last:?} -> {now:?}");
            last = now;
        }

        // back inside the view: the next tick does nothing
        assert!(rd.drag(10.0, 100.0));
        assert!(!rd.edge_tick());
        assert_eq!(off(&rd), last.0);

        // above: it scrolls back up and stops at the top
        assert!(rd.drag(10.0, -100.0));
        assert!(rd.edge_step() < 0.0);
        let mut ticks = 0;
        while rd.edge_tick() { ticks += 1; assert!(ticks < 1000); }
        assert_eq!(off(&rd), 0.0);

        // let go below the view: nothing scrolls on
        assert!(rd.drag(10.0, 260.0));
        assert!(rd.edge_step() > 0.0);
        assert!(rd.release());
        let (o, n) = (off(&rd), len(&rd));
        assert_eq!(rd.edge_step(), 0.0);
        assert!(!rd.edge_tick());
        assert_eq!((off(&rd), len(&rd)), (o, n), "released: the selection and the view stay");
    }

    /// Shift with an arrow, Home or End refines a selection that exists; without one, or without
    /// Shift, the key is left to scroll.
    #[test]
    fn shift_keys_refine_an_existing_selection() {
        use super::*;
        use mdshared_ui::keys::{KeyName, Mods};
        let mut rd = Reader::new();
        rd.body.set_text("one two\nthree");
        let shift = Mods { shift: true, ..Mods::default() };
        assert!(!rd.refine_selection(&KeyName::Right, shift), "nothing selected: the key scrolls");
        rd.body.select_all();
        assert_eq!(rd.body.selected_text(), "one two\nthree");
        assert!(!rd.refine_selection(&KeyName::Left, Mods::default()), "no Shift: the key scrolls");
        assert!(!rd.refine_selection(&KeyName::PageDown, shift));
        assert!(rd.refine_selection(&KeyName::Left, shift));
        assert_eq!(rd.body.selected_text(), "one two\nthre");
        assert!(rd.refine_selection(&KeyName::Home, shift));
        assert_eq!(rd.body.selected_text(), "one two\n");
        assert!(rd.refine_selection(&KeyName::End, shift));
        assert!(rd.body.has_selection());
        // from an HTML message the page owns the selection
        rd.html = true;
        assert!(!rd.refine_selection(&KeyName::Left, shift));
        // a plain card's text is selected while the message itself is HTML: the keys still refine it
        let mut rd = Reader::new();
        rd.html = true;
        let mut b = CardBody::loading(Head::default());
        b.text.set_text("card text");
        b.text.select_all();
        rd.cards.insert("c1".into(), b);
        rd.sel_card = Some("c1".into());
        assert!(rd.refine_selection(&KeyName::Left, shift));
        assert_eq!(rd.cards["c1"].text.selected_text(), "card tex");
        // Ctrl with an arrow is not a refinement: left to scroll
        assert!(!rd.refine_selection(&KeyName::Left, Mods { ctrl: true, ..shift }));
    }

    #[test]
    fn the_pill_shows_and_folds_a_text_body_history() {
        let mut rd = Reader::new();
        let m = json!({"id": "1", "subject": "Re: x", "from": [{"name": "Ada", "email": "ada@example.com"}], "textBody": [{"partId": "a", "type": "text/plain"}],
            "bodyValues": {"a": {"value": "Yes.\n\nOn Mon, Ada wrote:\n> Shall we?\n"}}});
        let s = rd.opening("1", Some(&m), &[]);
        assert!(rd.landed(s, "1", Ok(&m), &[], false));
        assert_eq!(rd.body.text(), "Yes.");
        assert!(rd.toggle_quote());
        assert!(rd.body.text().contains("Shall we?"));
        assert!(rd.toggle_quote());
        assert_eq!(rd.body.text(), "Yes.");
    }

    #[test]
    fn the_quick_reply_names_everyone_it_answers() {
        assert_eq!(reply_names("Lena Sorrel", "me, Corin Vale", ""), "Lena Sorrel and Corin Vale");
        assert_eq!(reply_names("Ada", "me", ""), "Ada");
        assert_eq!(reply_names("Ada", "me, Bo", "Cy, Ada"), "Ada, Bo and Cy");
        assert_eq!(reply_names("", "me", ""), "");
    }

    #[test]
    fn a_late_load_never_shows_under_another_message() {
        let mut rd = Reader::new();
        let m1 = json!({"id": "1", "subject": "First", "from": [{"name": "Ada", "email": "ada@example.com"}], "textBody": [{"partId": "a", "type": "text/plain"}], "bodyValues": {"a": {"value": "one"}}});
        let m2 = json!({"id": "2", "subject": "Second", "from": [{"name": "Hana", "email": "hana@example.com"}], "textBody": [{"partId": "a", "type": "text/plain"}], "bodyValues": {"a": {"value": "two"}}});
        let s1 = rd.opening("1", Some(&m1), &[]);
        let s2 = rd.opening("2", Some(&m2), &[]);
        assert_eq!(rd.head.as_ref().map(|h| h.subject.as_str()), Some("Second"), "the header follows the open at once");
        // the first message's fetch lands after the second was opened: dropped
        assert!(!rd.landed(s1, "1", Ok(&m1), &[], true));
        assert_eq!(rd.shown, Shown::Loading);
        assert_eq!(rd.head.as_ref().unwrap().subject, "Second");
        assert!(rd.landed(s2, "2", Ok(&m2), &[], true));
        assert_eq!(rd.body.text(), "two");
        // the same message opened again: only the last open's load counts
        let s3 = rd.opening("2", Some(&m2), &[]);
        assert!(!rd.landed(s2, "2", Ok(&m2), &[], true), "an earlier open of the same message");
        assert!(rd.landed(s3, "2", Err("gone".into()), &[], true));
        assert_eq!(rd.shown, Shown::Failed("gone".into()));
        // closed (another folder): nothing lands
        let s4 = rd.opening("1", None, &[]);
        rd.clear(0);
        assert!(!rd.landed(s4, "1", Ok(&m1), &[], true));
        assert_eq!(rd.shown, Shown::Empty);
        rd.clear(3);
        assert_eq!(rd.shown, Shown::Many(3));
    }

    #[test]
    fn only_loaded_expanded_cards_intersecting_the_viewport_can_be_marked_read() {
        let mut rd = Reader::new();
        let cards = (0..6).map(|i| tv::Card {
            id: i.to_string(), received: i.to_string(), unread: true, ..Default::default()
        }).collect();
        rd.conv = Some(tv::Conv::new(cards, "5"));
        rd.guard.begin("5");
        rd.shown = Shown::Ready;
        for i in 0..5 {
            let mut body = CardBody::loading(Head::default());
            body.state = Shown::Ready;
            rd.cards.insert(i.to_string(), body);
        }
        rd.geo.view = Rect::new(100.0, 80.0, 350.0, 100.0);
        rd.scroll.set_view((350.0, 100.0));
        rd.scroll.set_content((350.0, 600.0));
        rd.geo.cards = (0..6).map(|i| {
            let top = i as f32 * 100.0;
            (i, top, top + 20.0, top + 100.0)
        }).collect();

        assert_eq!(rd.visible_unread_cards().collect::<Vec<_>>(), ["0"]);
        rd.scroll.set_offset((0.0, 150.0));
        assert_eq!(rd.visible_unread_cards().collect::<Vec<_>>(), ["1", "2"], "the visible body counts after its header scrolls out");
        rd.conv.as_mut().unwrap().open_quiet(1, false);
        rd.cards.get_mut("2").unwrap().state = Shown::Loading;
        assert!(rd.visible_unread_cards().next().is_none());
        rd.scroll.set_offset((0.0, 500.0));
        assert_eq!(rd.visible_unread_cards().collect::<Vec<_>>(), ["5"], "the main message obeys the same viewport rule");
        rd.conv.as_mut().unwrap().open_quiet(5, false);
        assert!(rd.visible_unread_cards().next().is_none());
    }

    #[test]
    fn a_scroll_key_that_takes_the_ringed_card_out_of_view_takes_the_ring_away() {
        let mut rd = Reader::new();
        let cards = (0..3).map(|i| tv::Card { id: i.to_string(), received: i.to_string(), ..Default::default() }).collect();
        let mut conv = tv::Conv::new(cards, "2");
        conv.focus = 0;
        rd.conv = Some(conv);
        rd.kb_focus = true;
        rd.geo.view = Rect::new(100.0, 80.0, 350.0, 200.0);
        rd.scroll.set_view((350.0, 200.0));
        rd.scroll.set_content((350.0, 1200.0));
        rd.geo.cards = vec![(0, 0.0, 30.0, 60.0), (1, 68.0, 98.0, 130.0), (2, 138.0, 170.0, 1200.0)];
        assert!(rd.ring_in_view());
        // a key scroll that keeps it in view keeps the ring
        rd.scroll_key(mdshared_ui::keys::KeyName::Down, Default::default());
        assert!(rd.kb_focus && rd.ring_in_view());
        // End: the ringed card is far above the view: the ring goes (as a wheel's would)
        rd.scroll_key(mdshared_ui::keys::KeyName::End, Default::default());
        assert!(!rd.ring_in_view());
        assert!(!rd.kb_focus, "the toolbar must not act on a card that cannot be seen");
    }

    /// Rounds 8 and 9: a press in a card's text makes it the keyboard menu's target only while that
    /// press is still the reader's latest gesture (the gesture count), the card is expanded and its
    /// text shows; the text itself stays selected.
    #[test]
    fn a_cards_text_is_the_menus_target_only_while_newest_expanded_and_in_view() {
        let mut rd = Reader::new();
        let cards = (0..3).map(|i| tv::Card { id: i.to_string(), received: i.to_string(), ..Default::default() }).collect();
        rd.conv = Some(tv::Conv::new(cards, "2"));
        rd.conv.as_mut().unwrap().open_quiet(0, true);
        let mut body = CardBody::loading(Head::default());
        body.lines.push(Line { range: 0..0, y: 0.0, height: 20.0, stops: vec![0.0], edges: vec![true] });
        rd.cards.insert("0".into(), body);
        rd.geo.view = Rect::new(100.0, 80.0, 350.0, 200.0);
        rd.scroll.set_view((350.0, 200.0));
        rd.scroll.set_content((350.0, 1200.0));
        rd.geo.cards = vec![(0, 0.0, 30.0, 160.0), (1, 168.0, 198.0, 600.0), (2, 608.0, 640.0, 1200.0)];
        rd.geo.card_bodies = vec![("0".into(), Rect::new(10.0, 40.0, 300.0, 110.0))];
        // a click in card 0's text (as `press` records it): the latest gesture, so the target
        let press = |rd: &mut Reader| { rd.sel_card = Some("0".into()); rd.bump_gesture(); rd.sel_stamp = Some(rd.gesture); };
        press(&mut rd);
        assert_eq!(rd.text_card(), Some("0"));
        // any later gesture (a header click, an expand or collapse, a wheel, a key): stale for good
        rd.bump_gesture();
        assert_eq!(rd.text_card(), None, "an older click is never the target again");
        assert_eq!(rd.sel_card.as_deref(), Some("0"), "its text stays selected for Ctrl+C");
        // Shift+arrows in that text: the latest gesture again
        rd.restamp_selection();
        assert_eq!(rd.text_card(), Some("0"));
        // the card collapsed (its header still shows): no target
        rd.conv.as_mut().unwrap().open_quiet(0, false);
        assert!(rd.card_id_in_view("0"));
        assert_eq!(rd.text_card(), None, "a collapsed card's header is not its text");
        rd.conv.as_mut().unwrap().open_quiet(0, true);
        assert_eq!(rd.text_card(), Some("0"));
        // its text scrolled away: no target
        rd.scroll.set_offset((0.0, 1000.0));
        assert_eq!(rd.text_card(), None);
        rd.scroll.set_offset((0.0, 0.0));
        // a keyboard ring: the ring is newer and wins
        rd.conv.as_mut().unwrap().focus = 1;
        rd.kb_focus = true;
        assert_eq!(rd.text_card(), None, "a ring set after the click wins");
    }

    #[test]
    fn a_point_on_a_card_names_that_card() {
        let mut rd = Reader::new();
        rd.geo.view = Rect::new(100.0, 80.0, 350.0, 300.0);
        rd.scroll.set_view((350.0, 300.0));
        rd.scroll.set_content((350.0, 600.0));
        rd.geo.cards = vec![(0, 0.0, 30.0, 40.0), (1, 48.0, 78.0, 88.0), (2, 96.0, 140.0, 500.0)];
        assert_eq!(rd.card_at(200.0, 80.0 + 60.0), Some(1), "a collapsed card's row");
        assert_eq!(rd.card_at(200.0, 80.0 + 100.0), Some(2), "the open card's header");
        assert_eq!(rd.card_at(200.0, 80.0 + 44.0), None, "the gap between cards");
        assert_eq!(rd.card_at(50.0, 80.0 + 60.0), None, "outside the reader");
        rd.scroll.set_offset((0.0, 40.0));
        assert_eq!(rd.card_at(200.0, 80.0 + 20.0), Some(1), "scrolled: content follows the scroll");
    }

    #[test]
    fn opening_a_similar_emails_group_marks_only_its_expanded_cards_read() {
        let _s = crate::settings::CacheScope::new();
        let pay = |id: &str, minute: u32, seen: bool| {
            let mut row = serde_json::json!({"id": id, "threadId": format!("t-{id}"), "from": [{"email": "no.reply@pay.example.net"}],
                "subject": "Payment edited", "receivedAt": format!("2024-06-15T12:{minute:02}:00Z"),
                "mailboxIds": {"inbox": true}, "keywords": {"$seen": seen}});
            crate::thread_rows::attach(&mut row, Vec::new(), "me@example.test");
            row
        };
        // newest first as listed: the newest and one older member unread, two read
        crate::mail::set_rows_for_test(true, vec![pay("n", 9, false), pay("u", 8, false), pay("r1", 7, true), pay("r2", 6, true)]);
        crate::mail::list_rows();
        let thread = crate::mail::similar_thread("n").expect("one group of four");
        // the cards as the reader makes them from the group (`thread_web::cards_of`)
        let cards = crate::msgload::thread_rows("n", &thread).into_iter().zip(&thread).map(|(t, m)| tv::Card {
            id: t.id, unread: t.unread, received: m["receivedAt"].as_str().unwrap_or("").into(), ..Default::default()
        }).collect();
        let mut rd = Reader::new();
        rd.conv = Some(tv::Conv::new(cards, "n"));
        rd.guard.begin("n");
        rd.shown = Shown::Ready;
        let conv = rd.conv.as_ref().unwrap();
        let open: Vec<&str> = conv.opened().into_iter().map(|i| conv.cards[i].id.as_str()).collect();
        assert_eq!(open, ["u", "n"], "the newest and the unread are open, the read ones one line each");
        for id in ["u", "r1", "r2"] {
            let mut body = CardBody::loading(Head::default());
            body.state = Shown::Ready;
            rd.cards.insert(id.into(), body);
        }
        // the whole stack in view
        rd.geo.view = Rect::new(100.0, 80.0, 350.0, 600.0);
        rd.scroll.set_view((350.0, 600.0));
        rd.scroll.set_content((350.0, 400.0));
        rd.geo.cards = (0..4).map(|i| { let top = i as f32 * 100.0; (i, top, top + 20.0, top + 100.0) }).collect();
        let mut marked: Vec<&str> = rd.visible_unread_cards().collect();
        marked.sort();
        assert_eq!(marked, ["n", "u"], "only the expanded cards are read by opening");
        // a card closed again before its delay ran stays unread
        let i = rd.conv.as_ref().unwrap().index_of("u").unwrap();
        rd.conv.as_mut().unwrap().open_quiet(i, false);
        assert_eq!(rd.visible_unread_cards().collect::<Vec<_>>(), ["n"]);
        crate::mail::forget_list();
    }

    #[test]
    fn the_mark_as_read_delay_is_honoured() {
        assert_eq!(mark_plan(0, true), MarkRead::Now);
        assert_eq!(mark_plan(3000, true), MarkRead::After(Duration::from_secs(3)));
        assert_eq!(mark_plan(-1, true), MarkRead::Never);
        assert_eq!(mark_plan(0, false), MarkRead::Never, "a read message is not marked again");
        assert_eq!(mark_plan(5000, false), MarkRead::Never);
        // a delayed mark applies only to the message still open when its time comes
        let mut g = OpenGuard::default();
        let mut pm = PendingMark::default();
        g.begin("a");
        pm.arm("a");
        assert_eq!(pm.fired(&g), Some("a".into()));
        assert_eq!(pm.fired(&g), None, "spent");
        pm.arm("a");
        g.begin("b");
        assert_eq!(pm.fired(&g), None, "the user moved on before the delay ran out");
        pm.arm("b");
        g.close();
        assert_eq!(pm.fired(&g), None);
        // reopened meanwhile: still open, so marked
        g.begin("c");
        pm.arm("c");
        g.begin("d");
        g.begin("c");
        assert_eq!(pm.fired(&g), Some("c".into()));
    }

    #[test]
    fn a_reader_fallback_emits_each_distinct_link_target_once() {
        let message = json!({"htmlBody": [{"type": "text/html", "partId": "main"}],
            "bodyValues": {"main": {"value": "<p><a href='https://example.test/?x=1&amp;y=2'><b>Latest</b> news</a> and <a href=https://example.test/status>https://example.test/status</a>.</p>"}}});
        assert_eq!(body_of(&message),
            ("Latest news (https://example.test/?x=1&y=2) and https://example.test/status.".into(), true));
    }

    #[test]
    fn html_mail_shows_its_text() {
        let mut alternatives = json!({"textBody": [{"partId": "1", "type": "text/plain"}], "htmlBody": [{"partId": "2", "type": "text/html"}],
            "bodyValues": {"1": {"value": "[Logo]<https://example.test>\nLatest news<https://example.test/latest>"},
                "2": {"value": "<p><img src=\"cid:logo\" alt=\"Logo\"><a href=\"https://example.test/latest\">Latest news</a></p>"}}});
        assert_eq!(body_of(&alternatives), ("Latest news (https://example.test/latest)".into(), true));
        alternatives["bodyValues"]["2"]["value"] = json!("");
        assert_eq!(body_of(&alternatives), (alternatives["bodyValues"]["1"]["value"].as_str().unwrap().into(), false));
        let html = json!({"textBody": [{"partId": "2", "type": "text/html"}], "htmlBody": [{"partId": "2", "type": "text/html"}],
            "bodyValues": {"2": {"value": "<html><style>p{color:red}</style><p>Rich &amp; bold</p><p>Two</p></html>"}}});
        let (t, from_html) = body_of(&html);
        assert!(from_html);
        assert_eq!(t, "Rich & bold\nTwo");
        assert_eq!(body_of(&json!({"preview": "only this"})), ("only this".into(), false));
    }

    #[test]
    fn the_header_names_me_and_lists_the_files() {
        let m = json!({"from": [{"name": "Ada Fernwood", "email": "ada@example.com"}], "to": [{"name": "Robin", "email": "robin@example.com"}, {"name": "", "email": "basil@example.org"}],
            "cc": [{"name": "Delia Marsh", "email": "delia@example.org"}], "subject": "", "keywords": {"$flagged": true},
            "attachments": [{"name": "a.pdf", "type": "application/pdf", "size": 2048}, {"name": "p.png", "type": "image/png", "cid": "<x>", "size": 10}, {"name": "b.xlsx", "type": "", "size": 1}]});
        let h = head_of(&m, &["ROBIN@example.com".into()]);
        assert_eq!(h.to, "me, basil@example.org");
        assert_eq!(h.cc, "Delia Marsh");
        assert_eq!(h.subject, "(no subject)");
        assert_eq!(h.initials, "AF");
        assert!(h.flagged);
        let a = atts_of(&m, true);
        assert_eq!(a.iter().map(|a| (a.name.as_str(), a.kind)).collect::<Vec<_>>(), vec![("a.pdf", AttKind::Pdf), ("b.xlsx", AttKind::Sheet)], "the inline picture is left out");
        assert_eq!(atts_of(&m, false).len(), 3);
        assert_eq!(AttKind::of("x.zip", "application/zip"), AttKind::Archive);
        assert_eq!(ToolbarAt::from_setting("below-subject"), ToolbarAt::BelowSubject);
        assert_eq!(ToolbarAt::from_setting("anything"), ToolbarAt::Top);
    }

    #[test]
    fn phishing_warning_wraps_fully_at_smallest_and_normal_widths() {
        let msg = json!({
            "id": "phish-wrap-test",
            "from": [{"name": "Security Alert", "email": "alert@example.test"}],
            "to": [{"name": "Robin", "email": "robin@example.com"}],
            "subject": "Verify your account",
            "keywords": {"$phishing": true},
            "preview": "Body text",
        });
        crate::reader::loaded_offline(&msg, "phish-wrap-test", None);
        let banners = crate::reader::current_banners();
        let phish = banners.iter().find(|b| b.id == "phish").expect("phishing banner");
        let (severity, title, message, actions) = crate::ui::actions::bar_of(phish);
        assert_eq!(title, "Phishing warning");
        assert!(message.contains("Its links are turned off."), "message={message:?}");
        let bar = InfoBar::new(severity, title.clone(), message.clone()).closable(false);
        let single_bar = InfoBar::new(severity, title.clone(), "Short.").closable(false);
        let title_only_bar = InfoBar::new(severity, title.clone(), "").closable(false);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let look = Look {
            toolbar: ToolbarAt::Top, assistant_bar: None, back: false, focused: false, pointer_in: false,
            high_contrast: false, labels: false, quick_reply: false, blocked_tools: Vec::new(),
            selection_actions: [("", false); 5], not_spam: false, idle: Idle::Blank, scope: None,
        };
        let sender_look = crate::ui::senders::Look {
            access: crate::avatars::Access::read(),
            client: None, scope: String::new(), pictures: false, junk_folder: false,
            contacts_loading: false, high_contrast: false,
        };
        for dark in [false, true] {
            let cols = Colours::new(dark);
            for (scale_label, font_size) in [("100%", "normal"), ("150%", "xx-large")] {
                let mut m = Metrics::DEFAULT;
                m.apply_readability(&crate::settings::Settings::with_prefs(json!({"fontSize": font_size}).as_object().unwrap().clone()));
                let pane_h: u32 = 480;
                // Normal 1280x800 reader pane (~740px) and narrow 520x480 reader pane widths (416px list-only, 260px tight).
                for pane_w in [740_u32, 416_u32, 260_u32] {
                    let mut bmp = mdshared_text::Bitmap::new(pane_w, pane_h);
                    let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
                    let mut rd = Reader {
                        head: Some(head_of(&msg, &["robin@example.com".into()])),
                        shown: Shown::Ready,
                        banners: vec![BannerView {
                            key: phish.id.clone(), severity, title: title.clone(),
                            message: message.clone(), actions: actions.clone(), closable: false,
                        }],
                        ..Default::default()
                    };
                    let area = Rect::new(0.0, 0.0, pane_w as f32, pane_h as f32);
                    draw(&mut p, &cols, &m, area, &mut rd, &look, &sender_look);

                    // Assert the banner's actual bounds placed by production reader_pane::draw.
                    let banner = rd.geo.banners.iter().find(|(k, _)| k == "phish")
                        .unwrap_or_else(|| panic!("pane_w={pane_w} {scale_label} dark={dark}: missing phishing banner rect")).1;
                    assert!(banner.x >= area.x && banner.right() <= area.right(),
                        "pane_w={pane_w} {scale_label} dark={dark}: banner {banner:?} overflows horizontally");
                    assert!(banner.y >= rd.geo.view.y && banner.bottom() <= rd.geo.view.bottom(),
                        "pane_w={pane_w} {scale_label} dark={dark}: banner {banner:?} overflows view {:?}", rd.geo.view);
                    let body_screen_y = rd.geo.view.y + rd.geo.body.y - rd.scroll.offset().1 as f32;
                    assert!(banner.bottom() <= body_screen_y,
                        "pane_w={pane_w} {scale_label} dark={dark}: banner bottom {} overlaps body top {body_screen_y}", banner.bottom());

                    let expected_h = bar.height(&mut p, banner.w);
                    let single_h = single_bar.height(&mut p, banner.w);
                    assert!((banner.h - expected_h).abs() <= 1.0,
                        "pane_w={pane_w} {scale_label} dark={dark}: banner height {} != expected {expected_h}", banner.h);
                    let title_w = p.measure(Face::Semibold, 13.0, &title);
                    let text_w = (banner.w - 48.0).max(0.0);
                    assert!(title_w <= text_w, "pane_w={pane_w} {scale_label}: title {title_w}px overflows {text_w}px");
                    if pane_w <= 416 {
                        assert!(banner.h > single_h,
                            "pane_w={pane_w} {scale_label} dark={dark}: expected wrapped height {} > single-line {single_h}", banner.h);
                    }

                    // Render a title-only InfoBar at the exact same banner rect and verify that
                    // the lower wrapped line band contains message ink distinct from the chrome/fill.
                    let mut ref_bmp = mdshared_text::Bitmap::new(pane_w, pane_h);
                    ref_bmp.clear(cols.pal.page);
                    {
                        let mut ref_p = Painter::new(&mut ref_bmp, &mut gfx, 1.0);
                        infobar::draw_infobar_with(&mut ref_p, &cols.pal, banner, &title_only_bar, infobar::Look::default());
                    }
                    let x0 = (banner.x + 36.0).ceil().max(0.0) as usize;
                    let x1 = (banner.right() - 10.0).floor().min(pane_w as f32) as usize;
                    let y0 = if banner.h > single_h {
                        (banner.bottom() - 22.0).max(banner.y + single_h - 6.0).ceil() as usize
                    } else {
                        (banner.bottom() - 24.0).max(banner.y + 24.0).ceil() as usize
                    };
                    let y1 = (banner.bottom() - 6.0).floor().min(pane_h as f32) as usize;
                    assert!(x0 < x1 && y0 < y1, "pane_w={pane_w} {scale_label}: empty last-line band x={x0}..{x1} y={y0}..{y1}");
                    let mut last_line_ink = 0usize;
                    let stride = pane_w as usize * 4;
                    for y in y0..y1 {
                        for x in x0..x1 {
                            let off = y * stride + x * 4;
                            if bmp.pixels[off..off + 3] != ref_bmp.pixels[off..off + 3] {
                                last_line_ink += 1;
                            }
                        }
                    }
                    assert!(last_line_ink > 0,
                        "pane_w={pane_w} {scale_label} dark={dark}: no message ink painted in last wrapped line band x={x0}..{x1} y={y0}..{y1} of {banner:?}");
                }
            }
        }
    }
    fn narrowing_a_scrolled_plain_text_message_keeps_the_top_line_at_standard_and_large_text() {
        let mut body = String::new();
        for i in 1..=28 {
            body.push_str(&format!(
                "{i}. Tool number {i} solves one focused job cleanly and stays out of the way while you read through a long newsletter paragraph at any window width.\n\n"
            ));
        }
        let msg = json!({
            "id": "nl-plain",
            "subject": "This week: twelve small tools worth a look",
            "from": [{"name": "The Example Digest", "email": "digest@news.example.net"}],
            "to": [{"name": "Robin", "email": "robin@example.net"}],
            "textBody": [{"partId": "1", "type": "text/plain"}],
            "bodyValues": {"1": {"value": body}},
        });
        let cols = Colours::new(false);
        let senders = super::super::senders::Look {
            access: crate::avatars::Access::read(), client: None, scope: String::new(),
            pictures: false, junk_folder: false, contacts_loading: false, high_contrast: false,
        };
        let mut gfx = mdshared_ui::gfx::Gfx::new();

        for text_scale in [1.0_f32, 1.5_f32] {
            let m = Metrics {
                text_scale,
                text: Metrics::DEFAULT.text * text_scale,
                text_small: Metrics::DEFAULT.text_small * text_scale,
                text_subject: Metrics::DEFAULT.text_subject * text_scale,
                text_body: Metrics::DEFAULT.text_body * text_scale,
                ..Metrics::DEFAULT
            };
            let mut rd = Reader::new();
            let seq = rd.opening("nl-plain", Some(&msg), &["robin@example.net".into()]);
            assert!(rd.landed(seq, "nl-plain", Ok(&msg), &["robin@example.net".into()], true));

            let mut draw_at = |rd: &mut Reader, w: f32, h: f32, back: bool| {
                let mut bmp = mdshared_text::Bitmap::new(w.ceil() as u32, h.ceil() as u32);
                let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
                let look = Look {
                    toolbar: ToolbarAt::Top, assistant_bar: None, back, focused: true,
                    pointer_in: false, high_contrast: false, labels: false, quick_reply: false,
                    blocked_tools: vec![], selection_actions: [("", false); 5], not_spam: false, idle: Idle::Choose, scope: None,
                };
                draw(&mut p, &cols, &m, Rect::new(0.0, 0.0, w, h), rd, &look, &senders);
            };

            // 1. Lay out wide (like 1280 px window's reader pane) and scroll to tool 5.
            draw_at(&mut rd, 640.0, 760.0, false);
            let marker = rd.body.text().find("5. Tool number 5").unwrap();
            let wide_line = rd.geo.lines.iter().find(|l| l.range.start <= marker && marker < l.range.end).unwrap();
            let expected_off = wide_line.range.start;
            let wide_y = rd.geo.body.y + wide_line.y;
            rd.scroll_to(f64::from(wide_y));
            draw_at(&mut rd, 640.0, 760.0, false);
            assert!(rd.line_anchor.is_none());

            // 2. Narrow through 800 px pane (320 px), 600 px full-width reader (495 px),
            //    and smallest window 520 x 480 full-width reader (415 x 440 px).
            for (w, h, back) in [(320.0, 760.0, false), (495.0, 760.0, true), (415.0, 440.0, true), (640.0, 760.0, false)] {
                draw_at(&mut rd, w, h, back);
                let (anchored_off, anchored_gap) = rd.line_anchor.expect("line anchor captured on resize");
                assert_eq!(anchored_off, expected_off, "anchor must track the original marker line");
                let cur_line = rd.geo.lines.iter().find(|l| l.range.start <= anchored_off && anchored_off < l.range.end).unwrap();
                let oy = rd.scroll.offset().1 as f32;
                let max_oy = (rd.geo.content_h - rd.geo.view.h).max(0.0);
                if oy < max_oy - 1.0 {
                    let screen_top = rd.geo.body.y + cur_line.y - oy;
                    assert!((screen_top - anchored_gap).abs() <= 1.5,
                        "scale={text_scale} w={w} h={h}: expected top {anchored_gap}, got {screen_top}");
                }
            }

            // 3. A fresh user scroll clears the anchor so the next resize anchors the new line.
            rd.scroll_to(0.0);
            assert!(rd.line_anchor.is_none());
            draw_at(&mut rd, 415.0, 440.0, true);
            assert_eq!(rd.scroll.offset().1, 0.0);
            assert!(rd.line_anchor.is_none());
        }
    }

    #[test]
    fn narrowing_near_the_bottom_captures_offset_before_clamping() {
        let mut body = String::new();
        for i in 1..=20 {
            body.push_str(&format!(
                "{i}. Tool number {i} solves one focused job cleanly and stays out of the way while you read through a long newsletter paragraph at any window width.\n\n"
            ));
        }
        let msg = json!({
            "id": "nl-bottom",
            "subject": "Long newsletter",
            "from": [{"name": "Digest", "email": "digest@example.net"}],
            "to": [{"name": "Robin", "email": "robin@example.net"}],
            "textBody": [{"partId": "1", "type": "text/plain"}],
            "bodyValues": {"1": {"value": body}},
        });
        let cols = Colours::new(false);
        let senders = super::super::senders::Look {
            access: crate::avatars::Access::read(), client: None, scope: String::new(),
            pictures: false, junk_folder: false, contacts_loading: false, high_contrast: false,
        };
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut rd = Reader::new();
        let seq = rd.opening("nl-bottom", Some(&msg), &["robin@example.net".into()]);
        assert!(rd.landed(seq, "nl-bottom", Ok(&msg), &["robin@example.net".into()], true));

        let mut draw_at = |rd: &mut Reader, w: f32, h: f32, back: bool| {
            let mut bmp = mdshared_text::Bitmap::new(w.ceil() as u32, h.ceil() as u32);
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            let look = Look {
                toolbar: ToolbarAt::Top, assistant_bar: None, back, focused: true,
                pointer_in: false, high_contrast: false, labels: false, quick_reply: false,
                blocked_tools: vec![], selection_actions: [("", false); 5], not_spam: false, idle: Idle::Choose, scope: None,
            };
            draw(&mut p, &cols, &Metrics::DEFAULT, Rect::new(0.0, 0.0, w, h), rd, &look, &senders);
        };

        // At 800 px window, the reader pane is ~320 px wide (tall wrapped text).
        draw_at(&mut rd, 320.0, 600.0, false);
        let narrow_max = (rd.geo.content_h - rd.geo.view.h).max(0.0);
        let marker = rd.body.text().find("14. Tool number 14").unwrap();
        let marker_line = rd.geo.lines.iter().find(|l| l.range.start <= marker && marker < l.range.end).unwrap();
        let expected_off = marker_line.range.start;
        let target_oy = (rd.geo.body.y + marker_line.y).min(narrow_max);
        rd.scroll_to(f64::from(target_oy));
        draw_at(&mut rd, 320.0, 600.0, false);

        // Narrowing window to 600 px gives the full-width reader ~495 px (shorter content!).
        // Even though max_oy shrinks below target_oy, the anchor must capture expected_off
        // BEFORE set_content clamps the old scroll offset.
        draw_at(&mut rd, 495.0, 600.0, true);
        let (anchored_off, _) = rd.line_anchor.expect("anchor captured before clamping");
        assert_eq!(anchored_off, expected_off, "NR-02: must capture pre-clamp line, not an earlier clamped line");
    }

    #[test]
    fn narrowing_a_scrolled_conversation_keeps_the_top_line_in_place() {
        let mut body = String::new();
        for i in 1..=14 {
            body.push_str(&format!(
                "{i}. Thread paragraph {i} keeps its exact reading position when a conversation reflows across 800 px and 600 px widths.\n\n"
            ));
        }
        let older = json!({
            "id": "t-1",
            "subject": "Re: Design notes",
            "from": [{"name": "Hana Ito", "email": "hana@example.net"}],
            "to": [{"name": "Robin", "email": "robin@example.net"}],
            "receivedAt": "2026-12-12T09:00:00Z",
            "preview": "Earlier message in the thread",
            "keywords": {"$seen": true},
        });
        let latest = json!({
            "id": "t-2",
            "subject": "Re: Design notes",
            "from": [{"name": "Delia Marsh", "email": "delia@example.net"}],
            "to": [{"name": "Robin", "email": "robin@example.net"}],
            "receivedAt": "2026-12-13T10:00:00Z",
            "textBody": [{"partId": "1", "type": "text/plain"}],
            "bodyValues": {"1": {"value": body}},
            "keywords": {"$seen": true},
        });
        let cols = Colours::new(false);
        let senders = super::super::senders::Look {
            access: crate::avatars::Access::read(), client: None, scope: String::new(),
            pictures: false, junk_folder: false, contacts_loading: false, high_contrast: false,
        };
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut rd = Reader::new();
        let seq = rd.opening("t-2", Some(&latest), &["robin@example.net".into()]);
        assert!(rd.landed(seq, "t-2", Ok(&latest), &["robin@example.net".into()], true));
        let conv = tv::Conv::new(vec![
            tv::Card { id: "t-1".into(), sender: "Hana Ito".into(), initials: "HI".into(), ..Default::default() },
            tv::Card { id: "t-2".into(), sender: "Delia Marsh".into(), initials: "DM".into(), ..Default::default() },
        ], "t-2");
        let _ = older;
        rd.conv = Some(conv);
        rd.open_scroll = false;

        let mut draw_at = |rd: &mut Reader, w: f32, h: f32, back: bool| {
            let mut bmp = mdshared_text::Bitmap::new(w.ceil() as u32, h.ceil() as u32);
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            let look = Look {
                toolbar: ToolbarAt::Top, assistant_bar: None, back, focused: true,
                pointer_in: false, high_contrast: false, labels: false, quick_reply: false,
                blocked_tools: vec![], selection_actions: [("", false); 5], not_spam: false, idle: Idle::Choose, scope: None,
            };
            draw(&mut p, &cols, &Metrics::DEFAULT, Rect::new(0.0, 0.0, w, h), rd, &look, &senders);
        };

        draw_at(&mut rd, 640.0, 600.0, false);
        let marker = rd.body.text().find("6. Thread paragraph 6").unwrap();
        let wide_line = rd.geo.lines.iter().find(|l| l.range.start <= marker && marker < l.range.end).unwrap();
        let expected_off = wide_line.range.start;
        rd.scroll_to(f64::from(rd.geo.body.y + wide_line.y));
        draw_at(&mut rd, 640.0, 600.0, false);
        assert!(rd.conv_anchor.is_none());

        for (w, h, back) in [(320.0, 600.0, false), (495.0, 600.0, true), (415.0, 440.0, true), (640.0, 600.0, false)] {
            draw_at(&mut rd, w, h, back);
            let Some(ConvAnchor::MainLine(anchored_off, anchored_gap)) = rd.conv_anchor else {
                panic!("expected MainLine conv anchor at {w}x{h}, got {:?}", rd.conv_anchor);
            };
            assert_eq!(anchored_off, expected_off, "NR-01: thread anchor must keep the exact marker line");
            let cur_line = rd.geo.lines.iter().find(|l| l.range.start <= anchored_off && anchored_off < l.range.end).unwrap();
            let oy = rd.scroll.offset().1 as f32;
            let max_oy = (rd.geo.content_h - rd.geo.view.h).max(0.0);
            if oy < max_oy - 1.0 {
                let screen_top = rd.geo.body.y + cur_line.y - oy;
                assert!((screen_top - anchored_gap).abs() <= 1.5,
                    "thread w={w} h={h}: expected top {anchored_gap}, got {screen_top}");
            }
        }

        // NR-01: DOM anchor offset from an HTML conversation card translates directly into
        // the native conversation scroll (body_y + dom_y).
        rd.conv_anchor = Some(ConvAnchor::CardDomY { card: 1, y: 180.0 });
        draw_at(&mut rd, 495.0, 600.0, true);
        let expected_scroll = (rd.geo.body.y + 180.0).clamp(0.0, (rd.geo.content_h - rd.geo.view.h).max(0.0));
        assert!((rd.scroll.offset().1 as f32 - expected_scroll).abs() <= 1.0,
            "CardDomY must translate to body_y + dom_y: got {}, want {expected_scroll}", rd.scroll.offset().1);

        // NR-08: An intentional new-message reveal clears conv_anchor so it never pulls back.
        rd.reveal_new = Some("t-1".into());
        draw_at(&mut rd, 495.0, 600.0, true);
        assert!(rd.conv_anchor.is_none(), "NR-08: reveal_new must clear conv_anchor");
    }
}
