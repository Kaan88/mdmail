//! Composer: new / reply / reply-all / forward / edit draft, identities, Cc/Bcc,
//! attachments (upload), drafts, the checks before sending, and undo-send via EmailSubmission
//! HOLDFOR. The composer's own state (identities, attachments, threading, draft id) lives here;
//! its form fields are handed in as `Fields`.
use crate::jmap::{Attachment, Client, Outgoing};
use crate::rte::{self, model::{Block, Doc, Kind}};
use serde_json::Value;
use std::cell::RefCell;

#[derive(Default, Clone)]
struct State {
    recovery_mode: Option<bool>,
    /// "Plain text only" as it was when this composer opened: changing the setting applies to
    /// the next composer, never to a half-written one.
    plain_text_at_open: Option<bool>,
    attachments: Vec<Attachment>,
    /// Prefix already in the opened or last confirmed draft. Only additions after it can
    /// satisfy a missing part, including when a draft has several files of the same name.
    saved_attachment_count: usize,
    /// The draft an assistant revision opened here replaces: saves and the send replace it,
    /// Discard leaves it alone. Cleared once a save of this composer stored its own draft.
    assistant_replaces: Option<String>,
    draft_id: Option<String>,
    draft_account: Option<String>,
    answering: Option<String>,
    // Per draft, including when parked or restored after Undo send.
    original_participants: std::sync::Arc<std::collections::HashSet<String>>,
    forwarding: bool,
    assistant_origins: Vec<crate::assistant::tools::mail::MessageId>,
    in_reply_to: Vec<String>,
    references: Vec<String>,
    identities: Vec<String>,
    identity_ids: Vec<String>,
    identity_names: Vec<String>,
    /// The identity a template chose; it survives the identity list being fetched again.
    template_identity: Option<String>,
    /// (text, html) signature per identity.
    signatures: Vec<(String, String)>,
    kind_new: bool,
    signature: AutomaticSignature,
    /// Inline (cid) parts of the quoted original of a reply/forward, sent again when the quote keeps them.
    quoted_inline: Vec<(String, Attachment)>,
    linked_parts: Vec<String>,
    promoted_links: Vec<(String, usize)>,
    /// Once an embedded part becomes an ordinary attachment it stays detached, even
    /// if a later edit or a change of format brings back the original HTML reference.
    detached_inline: std::collections::HashSet<String>,
    removed_files: Vec<(usize, Attachment, bool)>,
    forward_cid_attachments: std::collections::HashSet<String>,
    /// Explicit removals are owned by the draft, outside the body undo history.
    removed_link_parts: std::collections::HashMap<String, Attachment>,
    saved_bodies: Option<std::sync::Arc<SavedBodies>>,
    reopened: bool,
    editable_copy: bool,
    /// Bulwark's sub-address tag: From goes out as `user{delimiter}tag@domain` of the identity.
    sub_tag: String,
    recovered_sub_address: Option<String>,
}

/// The fetched MIME alternatives and the editor projection at open. The projection can
/// normalize markup or omit content that the other MIME alternative alone contains.
struct SavedBodies {
    text: Option<String>,
    html: Option<String>,
    inline: Vec<(String, Attachment)>,
    origins: Vec<rte::model::OriginSpan>,
    text_at_open: String,
    html_at_open: String,
}

struct BodyProjection {
    text: String,
    html: Option<String>,
    origins: Vec<rte::model::OriginSpan>,
    inline: Vec<(String, Attachment)>,
}

impl SavedBodies {
    fn unchanged(&self, text: &str, html: &str) -> bool {
        self.text_at_open == text && self.html_at_open == html
    }

    fn edited_text(&self, text: String, origins: Vec<rte::model::OriginSpan>) -> (String, Vec<rte::model::OriginSpan>) {
        let Some(saved) = &self.text else { return (text, origins) };
        let saved = rte::quote::clean(saved);
        if saved == self.text_at_open { return (text, origins); }
        if text == self.text_at_open { return (saved, self.origins.clone()); }
        // Carry the editor's replacement into the saved plain part. The unchanged
        // prefix and suffix provide exact coordinates. When a replacement spans
        // the entire editor body, it also replaces the entire plain alternative.
        let (start, end, after) = rte::quote::edit_region(&self.text_at_open, &text);
        let (shared, old_tail, saved_tail) = rte::quote::edit_region(&self.text_at_open, &saved);
        if start == 0 && end == self.text_at_open.len() { return (text, origins); }
        let mut projected = saved;
        let mut projected_origins = self.origins.clone();
        let mut replace = |range: std::ops::Range<usize>, inserted: std::ops::Range<usize>| {
            rte::origin::edit(&mut projected_origins, (range.start, range.end, range.start + inserted.len()));
            rte::origin::append(&mut projected_origins, rte::origin::slice(&origins, inserted.clone()), range.start);
            projected_origins.sort_by_key(|span| span.range.start);
            projected.replace_range(range, &text[inserted]);
        };
        let tail = |point| saved_tail + point - old_tail;
        if end <= shared {
            replace(start..end, start..after);
        } else if start >= old_tail {
            replace(tail(start)..tail(end), start..after);
        } else if start <= shared && end >= old_tail {
            let html_only = &self.text_at_open[shared..old_tail];
            let mut retained = text[start..after].match_indices(html_only);
            if let Some((at, _)) = retained.next().filter(|_| !html_only.is_empty() && retained.next().is_none()) {
                // Changes on both sides of an unchanged HTML-only passage leave the
                // separate plain passage between them where it was.
                let at = start + at;
                replace(saved_tail..tail(end), at + html_only.len()..after);
                replace(start..shared, start..at);
            } else {
                replace(start..tail(end), start..after);
            }
        } else if start < shared {
            replace(start..shared, start..after);
        } else if end > old_tail {
            replace(saved_tail..tail(end), start..after);
        }
        // A partial edit wholly within HTML-specific wording has no corresponding
        // range in the independent text/plain alternative.
        (projected, projected_origins)
    }

    fn authored_html_edits(&self, doc: &Doc) -> String {
        let text = rte::html::to_text(doc);
        if text == self.text_at_open { return String::new(); }
        let (start, _, end) = rte::quote::edit_region(&self.text_at_open, &text);
        let start = text[..start].rfind('\n').map_or(0, |at| at + 1);
        let end = text[end..].find('\n').map_or(text.len(), |at| end + at);
        authored_projected_text(&text[start..end], &rte::origin::slice(&rte::origin::projected(doc), start..end))
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) enum AutomaticSignature {
    #[default]
    None,
    Inserted { identity: String, blocks: Vec<Block>, above: bool },
    Saved(String),
    Preserve,
}

impl State {
    fn project_body(&self, doc: &Doc, plain: bool) -> BodyProjection {
        let body = self.message_body(doc);
        let mut text = rte::html::to_text(&body);
        let mut origins = rte::origin::projected(&body);
        let mut current = self.message_inline(&body);
        let projection = (!plain || self.saved_bodies.is_some()).then(|| rte::html::export(&body));
        let mut html = if plain { None } else { projection.clone() };
        if let Some(saved) = &self.saved_bodies {
            let unchanged = projection.as_deref().is_some_and(|html| saved.unchanged(&text, html));
            if unchanged {
                if let Some(saved_text) = &saved.text {
                    text.clone_from(saved_text);
                    origins.clone_from(&saved.origins);
                }
                if !plain {
                    html.clone_from(&saved.html);
                    if html.is_some() {
                        current = saved.inline.iter().filter(|(cid, _)| !self.detached_inline.contains(cid)
                            && !self.removed_link_parts.contains_key(cid)).map(|(cid, original)| {
                            let file = current.iter().find(|(id, _)| id == cid).map(|(_, file)| file)
                                .or_else(|| self.promoted_links.iter().find(|(id, _)| id == cid).map(|(_, row)| &self.attachments[*row]))
                                .unwrap_or(original);
                            (cid.clone(), file.clone())
                        }).collect();
                    }
                }
            } else {
                (text, origins) = saved.edited_text(text, origins);
            }
        }
        if let Some(html) = &mut html {
            for cid in self.detached_inline.iter().chain(self.removed_link_parts.keys()) {
                *html = rte::html::replace_cid(html, cid, "");
            }
        } else {
            rte::origin::detach_images(&mut origins);
        }
        BodyProjection { text, html, origins, inline: current }
    }

    fn add_attachments(&mut self, parts: Vec<Attachment>) {
        for part in parts {
            // Uploads have no CID. Restore a removed association only when the
            // returned part identifies exactly one original attachment.
            let mut matches = self.quoted_inline.iter().filter(|(_, old)| same_uploaded_file(old, &part));
            if let Some((cid, _)) = matches.next() {
                if matches.next().is_none() && self.removed_link_parts.get(cid).is_some_and(|old| same_uploaded_file(old, &part)) {
                    self.removed_link_parts.remove(cid);
                    self.promoted_links.push((cid.clone(), self.attachments.len()));
                }
            }
            self.attachments.push(part);
        }
    }

    fn add_forward_attachment_rows(&mut self) {
        for (cid, part) in &self.quoted_inline {
            if self.forward_cid_attachments.contains(cid) && !self.removed_link_parts.contains_key(cid)
                && !self.promoted_links.iter().any(|(id, _)| id == cid) {
                self.promoted_links.push((cid.clone(), self.attachments.len()));
                self.attachments.push(part.clone());
            }
        }
    }

    fn inline_attachment_rows(&self, inline: &[(String, Attachment)]) -> Vec<String> {
        inline.iter().filter(|(cid, _)| self.forward_cid_attachments.contains(cid)
            && self.promoted_links.iter().any(|(id, _)| id == cid))
            .map(|(cid, _)| cid.clone()).collect()
    }

    fn retained_inline(&self, doc: &Doc) -> Vec<(String, Attachment)> {
        retained_inline_of(doc, &self.quoted_inline).into_iter()
            .filter(|(cid, part)| self.removed_link_parts.get(cid) != Some(part) && !self.detached_inline.contains(cid)).collect()
    }

    fn requires_inline(&self, doc: &Doc) -> bool {
        if self.reopened { return !self.retained_inline(doc).is_empty(); }
        body_link_cids(doc).any(|cid| !self.removed_link_parts.contains_key(cid.as_ref())
            && !self.detached_inline.contains(cid.as_ref())
            && self.quoted_inline.iter().any(|(id, _)| id == cid.as_ref()))
    }

    fn message_body<'a>(&self, doc: &'a Doc) -> std::borrow::Cow<'a, Doc> {
        if self.removed_link_parts.is_empty() { return std::borrow::Cow::Borrowed(doc); }
        let mut doc = doc.clone();
        rte::html::remove_cid_uses(&mut doc, |cid| self.removed_link_parts.contains_key(cid));
        std::borrow::Cow::Owned(doc)
    }

    fn message_inline(&self, doc: &Doc) -> Vec<(String, Attachment)> {
        let quoted = if rich_editor_enabled() { self.retained_inline(doc) } else { quoted_inline_of(doc, &self.quoted_inline) };
        outgoing_inline(rte::inline_images_of(doc), &quoted).into_iter()
            .filter(|(cid, _)| !self.removed_link_parts.contains_key(cid) && !self.detached_inline.contains(cid)).collect()
    }

    fn regular_attachments<'a>(&'a self, inline: &'a [(String, Attachment)]) -> impl Iterator<Item = (usize, &'a Attachment)> {
        self.attachments.iter().enumerate().filter(|(row, _)| {
            !self.promoted_links.iter().any(|(cid, i)| *i == *row && inline.iter().any(|(id, _)| id == cid))
        })
    }

    fn sync_plain_tray(&mut self, doc: &Doc, plain: bool) {
        // A recovered rich composer can still require its saved MIME links.
        // Its mode is resolved when the recovery entry supplies its HTML flag.
        if !plain || (self.plain_text_at_open.is_none() && self.reopened) { return; }
        self.detach_inline_parts(self.message_inline(doc));
    }

    fn detach_inline_parts(&mut self, parts: Vec<(String, Attachment)>) {
        for (cid, part) in parts {
            if !self.detached_inline.insert(cid.clone()) { continue; }
            if let Some(i) = self.promoted_links.iter().position(|(id, _)| id == &cid) {
                self.promoted_links.remove(i);
            } else {
                self.attachments.push(part);
            }
        }
        self.quoted_inline.retain(|(cid, _)| !self.detached_inline.contains(cid));
    }

    fn outgoing_attachments(&self, inline: &[(String, Attachment)], current: &[(String, Attachment)]) -> Vec<Attachment> {
        let rows = self.regular_attachments(inline).map(|(_, part)| part.clone());
        let unlisted = current.iter().filter(|(cid, _)| !inline.iter().any(|(id, _)| id == cid)
            && !self.promoted_links.iter().any(|(id, _)| id == cid)).map(|(_, part)| part.clone());
        rows.chain(unlisted).collect()
    }

    fn missing_attachments(&self, warning: Option<&str>, expected: &[(String, usize)], inline: &[(String, Attachment)])
        -> (Option<String>, Vec<(String, usize)>)
    {
        let added = self.regular_attachments(inline).filter(|(row, _)| *row >= self.saved_attachment_count).map(|(_, part)| part);
        crate::recovery::draft_missing(warning, expected, added)
    }
}

fn same_uploaded_file(a: &Attachment, b: &Attachment) -> bool {
    a.blob_id == b.blob_id && a.name == b.name && a.size == b.size
}

/// The composer's form fields: what the user edits around the body.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fields {
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    /// Position in the From list (`from_list`).
    pub from_index: i32,
    pub plain: bool,
    pub read_receipt: bool,
    /// Delivery notification (DSN), asked for this message.
    pub request_dsn: bool,
    /// Importance (G-077): 1 high, -1 low, 0 normal (no header).
    pub priority: i8,
    pub classification: Option<crate::classification::Label>,
    /// Bulwark "Edit sender…": From typed as a name and an address.
    pub from_custom: bool,
    pub from_name: String,
    pub from_email: String,
    /// The tag toggles, one per tag of `tag_ids` (the sidebar's tags, in that order).
    pub tag_on: Vec<bool>,
    pub tag_ids: Vec<String>,
    /// What is typed in To, Cc and Bcc and not a chip yet ([`check_send`] commits it).
    pub typed: [String; 3],
    /// The answered message's attachments could not be copied in (`Composer::missing`): why. Part
    /// of the content (`content_key`), so the draft and the recovered copy are written again
    /// when it comes or goes.
    pub missing_attachments: Option<String>,
    pub missing_files: Vec<(String, usize)>,
}

impl Fields {
    /// Put what is typed in To, Cc and Bcc into chips (before sending, Bulwark).
    pub fn commit_typed(&mut self) {
        for (field, typed) in [&mut self.to, &mut self.cc, &mut self.bcc].into_iter().zip(self.typed.iter_mut()) {
            *field = crate::chips::commit(field, typed);
            typed.clear();
        }
    }
}

thread_local! {
    static ST: RefCell<State> = RefCell::new(State::default());
    /// Counts failed draft saves (and saves that could not start), so a waiting quit knows at once.
    static SAVE_FAILS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub fn save_failures() -> u64 { SAVE_FAILS.with(|f| f.get()) }

/// A draft save could not even start (no account): counted like a failed one.
pub fn note_save_failed() { SAVE_FAILS.with(|f| f.set(f.get() + 1)); }

/// Nothing worth keeping: no recipients, subject or attachments, and a body that is empty
/// apart from the signature mdmail put there.
pub fn is_blank(fields: &[&str], body: &str, signatures: &[&str], attachments: usize) -> bool {
    if attachments > 0 || fields.iter().any(|f| !f.trim().is_empty()) { return false; }
    let mut rest = body.to_string();
    for s in signatures.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) { rest = rest.replace(s, ""); }
    rest.chars().all(|c| c.is_whitespace() || c == '-')
}

// The next reply quotes only this text (the body menu's "Reply quoting selection").
thread_local! {
    static QUOTE_NEXT: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// The next reply (or reply all) started quotes `text` alone, not the whole message; None takes
/// a pending one back (the reply did not start). Taken by [`start`] whatever it starts.
pub fn quote_only_next(text: Option<&str>) { QUOTE_NEXT.with(|q| *q.borrow_mut() = text.map(String::from)); }

/// Plain text as the quote's HTML: a block per line, escaped.
fn text_quote_html(text: &str) -> String {
    text.lines().map(|l| format!("<div>{}</div>", if l.is_empty() { "<br>".into() } else { rte::html::esc(l) })).collect()
}

fn source_paragraph(text: &str) -> Block {
    Block::with_text(Kind::Para, text, rte::model::Marks { origin: rte::model::TextOrigin::Imported, ..Default::default() })
}

fn source_quote(html: String, text: &str, open: bool, cite: bool) -> Block {
    let (text, images) = rte::origin::from_quote_html(&html, text, plain_text_only());
    let spans = if plain_text_only() { vec![rte::origin::imported(0..text.len())] }
        else { rte::origin::imported_with_images(&text, images) };
    let mut block = Block::new(Kind::Quoted { html, text, open, cite });
    block.quote_origins = Some(spans);
    block
}

/// The quoted original of `m` as HTML (cleaned) and text.
pub(crate) fn quoted_of(m: &Value) -> (String, String) {
    let text = text_of(m);
    let html = if is_plain_draft(m) { String::new() } else { cid_html(m) };
    if !html.trim().is_empty() {
        (rte::html::clean_quoted_html(&html), text)
    } else {
        (text_quote_html(&text), text)
    }
}

/// A quote or copy needs every text section. Inline media are carried by blob ID.
pub(crate) fn require_complete_body(message: &Value) -> Result<(), String> {
    let truncated = crate::jmap::text_body_values(message).any(|body| body["isTruncated"] == true);
    if !truncated && crate::jmap::text_body_values(message).all(|body| body["value"].is_string()) {
        return Ok(());
    }
    if let Some(error) = message["__bodyRefetchError"].as_str() {
        return Err(format!("The request for the full message body failed. {error}"));
    }
    if truncated && message["__bodyLimit"].as_u64() == Some(crate::jmap::TRUNCATED_BODY_REFETCH_MAX_BYTES) {
        return Err("A text section is too large. The server still cut it at the 8 MB limit.".into());
    }
    Err("The full message body could not be loaded. The server returned an incomplete copy.".into())
}

/// Bulwark formatRecipient: the bare address when there is no distinct name, otherwise
/// `Name <email>`, quoting (and escaping) the name only when it holds a special character.
pub fn format_recipient(name: &str, email: &str) -> String {
    let n = name.trim();
    if n.is_empty() || n.eq_ignore_ascii_case(email) { return email.to_string(); }
    if n.contains([',', '<', '>', '"', '@', ';', ':']) {
        format!("\"{}\" <{email}>", n.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        format!("{n} <{email}>")
    }
}

/// The subject of a reply: one "Re:", however many the original has ("Re: Re: x", "RE:", "Re[2]:",
/// "AW:", "SV:" ... all fold into one; Gmail and the others group a thread by the subject without them).
pub fn reply_subject(subj: &str) -> String { format!("Re: {}", strip_prefixes(subj, &["re", "aw", "sv", "antw", "vs", "odp", "res", "rv"])) }

/// The subject of a forward: one "Fwd:".
pub fn forward_subject(subj: &str) -> String { format!("Fwd: {}", strip_prefixes(subj, &["fwd", "fw", "wg", "tr", "rv", "enc"])) }

/// `subj` without leading "<word>:" / "<word>[n]:" prefixes of `words` (case-insensitive, any number).
fn strip_prefixes(subj: &str, words: &[&str]) -> String {
    let mut s = subj.trim();
    loop {
        let Some((head, rest)) = s.split_once(':') else { break };
        let w = head.trim().to_lowercase();
        let w = w.split('[').next().unwrap_or("");
        let counted = head.trim().contains('[') == head.trim().ends_with(']');
        if counted && words.contains(&w) { s = rest.trim_start(); } else { break; }
    }
    s.to_string()
}

/// How many ids a reply's References keeps: the thread's first and the newest ones (RFC 5322 3.6.4
/// leaves the cut to the client; an unbounded header grows with every round and mail servers refuse
/// long header lines).
const MAX_REFERENCES: usize = 12;

/// References of a reply: the parent's References (or, with none, its In-Reply-To: RFC 5322 3.6.4)
/// then its own Message-ID, each id once, the oldest cut when there are too many (the root stays).
pub fn thread_references(parent_refs: &[String], parent_in_reply_to: &[String], parent_id: Option<&str>) -> Vec<String> {
    let base = if parent_refs.is_empty() { parent_in_reply_to } else { parent_refs };
    let mut out: Vec<String> = vec![];
    for id in base.iter().map(String::as_str).chain(parent_id) {
        let id = id.trim().trim_matches(['<', '>']);
        if id.is_empty() { continue; }
        out.retain(|x| x != id);
        out.push(id.to_string());
    }
    if out.len() > MAX_REFERENCES {
        let root = out[0].clone();
        out.drain(..out.len() - (MAX_REFERENCES - 1));
        out.insert(0, root);
    }
    out
}

/// The HTML body with its original cid: image references (the reader swaps them for data: URIs).
fn cid_html(m: &Value) -> String {
    body_segments(m, "htmlBody").map(|(_, value, html)| if html { value.to_owned() } else { text_quote_html(value) })
        .collect::<Vec<_>>().join("\n")
}

/// The cid parts of `m` that `html` references (Bulwark collectInlineImageCids).
fn inline_parts(m: &Value, html: &str) -> Vec<(String, Attachment)> {
    inline_sources(m, html).into_iter().map(|(cid, part)| (cid, source_attachment(part, "image"))).collect()
}

fn source_attachment(part: &Value, fallback_name: &str) -> Attachment {
    Attachment {
        blob_id: part["blobId"].as_str().unwrap_or("").into(), name: part["name"].as_str().unwrap_or(fallback_name).into(),
        mime: part["type"].as_str().unwrap_or("application/octet-stream").into(), size: part["size"].as_u64().unwrap_or(0) as usize,
    }
}

fn inline_sources<'a>(message: &'a Value, html: &str) -> Vec<(String, &'a Value)> {
    let files = message_files(message);
    let refs: Vec<_> = body_segments(message, "htmlBody").filter(|(_, _, html)| *html)
        .map(|(id, source, _)| (id, rte::html::cid_references(source))).collect();
    let mut seen = std::collections::HashSet::new();
    rte::html::cid_references(html).into_iter().filter(|cid| seen.insert(cid.clone())).filter_map(|cid| {
        let parts: Vec<_> = files.iter().copied().filter(|p| p["cid"].as_str().map(rte::html::content_id) == Some(cid.as_str())).collect();
        if let [part] = parts.as_slice() { return Some((cid, *part)); }
        // A repeated CID can name different parts in different MIME alternatives. Bind it
        // relative to the HTML part that actually uses it, never the attachment array order.
        let mut selected = refs.iter().filter(|(_, uses)| uses.contains(&cid))
            .map(|(id, _)| scoped_inline_source(message, id, &parts));
        let part = selected.next()??;
        selected.all(|other| other.is_some_and(|p| std::ptr::eq(p, part))).then_some((cid, part))
    }).collect()
}

fn scoped_inline_source<'a>(message: &Value, html_id: &str, parts: &[&'a Value]) -> Option<&'a Value> {
    let mut path = Vec::new();
    if !mime_path(&message["bodyStructure"], html_id, &mut path) {
        // Some cached or synthetic messages have only the flattened alternatives.
        let listed = |key: &str, part: &Value| message[key].as_array().into_iter().flatten().any(|p| same_source_part(p, part));
        let mut candidates = parts.iter().copied().filter(|p| listed("htmlBody", p) && !listed("textBody", p));
        let part = candidates.next()?;
        return candidates.next().is_none().then_some(part);
    }
    let mut ranked: Vec<_> = parts.iter().copied().filter_map(|part| {
        let mut candidate = Vec::new();
        if !mime_path(&message["bodyStructure"], part["partId"].as_str()?, &mut candidate) { return None; }
        let depth = path.iter().zip(&candidate).take_while(|(a, b)| std::ptr::eq(**a, **b)).count();
        let ancestors = &path[..depth];
        // Crossing alternative branches would select a resource belonging to another body.
        if ancestors.last().is_some_and(|p| p["type"].as_str().is_some_and(|ty| ty.eq_ignore_ascii_case("multipart/alternative"))) { return None; }
        let related = ancestors.iter().rposition(|p| p["type"].as_str().is_some_and(|ty| ty.eq_ignore_ascii_case("multipart/related")));
        Some(((related, depth), part))
    }).collect();
    ranked.sort_unstable_by_key(|(score, _)| std::cmp::Reverse(*score));
    let &(score, part) = ranked.first()?;
    (ranked.get(1).map(|(next, _)| *next) != Some(score)).then_some(part)
}

fn mime_path<'a>(part: &'a Value, id: &str, path: &mut Vec<&'a Value>) -> bool {
    path.push(part);
    if part["partId"] == id || part["subParts"].as_array().into_iter().flatten().any(|child| mime_path(child, id, path)) {
        return true;
    }
    path.pop();
    false
}

fn same_source_part(a: &Value, b: &Value) -> bool {
    match (a["partId"].as_str(), b["partId"].as_str()) {
        (Some(a), Some(b)) => a == b,
        _ => a["blobId"].is_string() && ["blobId", "cid", "name", "type", "size"].iter().all(|key| a[*key] == b[*key]),
    }
}

/// Media can be listed only in the body alternatives. Keep referenced parts inline and
/// carry media with no HTML reference as a file so its blob still goes with the message.
fn message_files(m: &Value) -> Vec<&Value> {
    let media = ["htmlBody", "textBody"].into_iter()
        .flat_map(|key| m[key].as_array().into_iter().flatten())
        .filter(|part| !crate::jmap::is_text_body_part(part) && part["blobId"].is_string());
    let mut files: Vec<&Value> = Vec::new();
    for part in m["attachments"].as_array().into_iter().flatten().chain(media) {
        match files.iter().position(|other| same_source_part(other, part)) {
            Some(i) if files[i]["partId"].is_null() && part["partId"].is_string() => files[i] = part,
            Some(_) => {}
            None => files.push(part),
        }
    }
    files
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ComposeKind { New, Reply, ReplyAll, Forward }

pub(crate) fn text_of(m: &Value) -> String {
    text_alternative(m, rte::html::html_text_nested)
}

fn text_alternative(m: &Value, html_text: fn(&str) -> String) -> String {
    let render = |key| body_segments(m, key).map(|(_, value, html)| {
        if html { html_text(&rte::html::clean_quoted_html(value)) } else { value.to_owned() }
    }).collect::<Vec<_>>().join("\n");
    let text = render("textBody");
    if text.trim().is_empty() { render("htmlBody") } else { text }
}

fn saved_plain_part(m: &Value) -> Option<String> {
    for key in ["textBody", "htmlBody"] {
        let parts: Vec<_> = body_segments(m, key).collect();
        if !parts.is_empty() && parts.iter().all(|(_, _, html)| !html) {
            return Some(parts.iter().map(|(_, value, _)| *value).collect::<Vec<_>>().join("\n"));
        }
    }
    None
}

fn body_segments<'a>(m: &'a Value, key: &str) -> impl Iterator<Item = (&'a str, &'a str, bool)> {
    let html_body = key == "htmlBody";
    m[key].as_array().into_iter().flatten().filter_map(move |part| {
        if !crate::jmap::is_text_body_part(part) { return None; }
        let id = part["partId"].as_str()?;
        let value = m["__cidBodyValues"][id].as_str().or(m["bodyValues"][id]["value"].as_str())?;
        let html = part["type"].as_str().map_or_else(|| {
            let html_alternative = m["htmlBody"].as_array().into_iter().flatten()
                .any(|p| p["partId"] == id && p["type"].as_str().is_none_or(|ty| ty.eq_ignore_ascii_case("text/html")));
            let legacy_prefix = value.trim_start().get(..value.trim_start().len().min(9)).unwrap_or("").to_ascii_lowercase();
            html_body || html_alternative || ["<html", "<!doctype", "<body", "<div"].iter().any(|tag| legacy_prefix.starts_with(tag))
        }, |ty| ty.eq_ignore_ascii_case("text/html"));
        Some((id, value, html))
    })
}

/// The short type badge on a composer attachment chip: the extension, upper case, at most 4 letters.
fn file_badge(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((_, e)) if !e.is_empty() && e.len() <= 4 && e.chars().all(|c| c.is_ascii_alphanumeric()) => e.to_ascii_uppercase(),
        _ => "FILE".into(),
    }
}

/// The identity a reply should come from: one of the user's own identities the message was
/// addressed to (exact address first, then the address without its sub-address tag, using
/// Bulwark's subAddressDelimiter), as Bulwark's findReplyIdentityId.
fn reply_identity(ids: &[Value], received: &[String]) -> Option<usize> {
    let delim = crate::settings::str_pref("subAddressDelimiter", "+");
    let base = |e: &str| -> String {
        let e = e.trim().to_lowercase();
        match e.split_once('@') {
            Some((local, dom)) if !delim.is_empty() => format!("{}@{dom}", local.split(delim.as_str()).next().unwrap_or(local)),
            _ => e,
        }
    };
    let emails: Vec<String> = ids.iter().map(|i| i["email"].as_str().unwrap_or("").trim().to_lowercase()).collect();
    for a in received {
        if let Some(i) = emails.iter().position(|e| *e == a.trim().to_lowercase()) { return Some(i); }
    }
    for a in received {
        let b = base(a);
        // prefer the untagged identity for a base match
        let hits: Vec<usize> = emails.iter().enumerate().filter(|(_, e)| base(e) == b).map(|(i, _)| i).collect();
        if let Some(i) = hits.iter().copied().find(|&i| base(&emails[i]) == emails[i]).or(hits.first().copied()) { return Some(i); }
    }
    None
}

/// The addresses in the topmost header `name` of `m` (a sender can add headers of their own
/// under the ones the servers on the way added; only the top one is the last server's).
fn top_header_addresses(m: &Value, name: &str) -> Vec<String> {
    let headers = m["headers"].as_array().cloned().unwrap_or_default();
    let Some(h) = headers.iter().find(|h| h["name"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(name))) else { return Vec::new() };
    let mut out: Vec<String> = vec![];
    for t in h["value"].as_str().unwrap_or("").split(|c: char| c.is_whitespace() || ",;<>\"'".contains(c)) {
        let a = t.trim().trim_end_matches('.');
        if a.contains('@') && !out.iter().any(|x| x.eq_ignore_ascii_case(a)) { out.push(a.to_string()); }
    }
    out
}

/// The address a forward reached the user from (Gmail's "forward a copy": the mail was sent to
/// the user's Gmail address, which forwarded it here). Gmail adds `X-Forwarded-To: <where it
/// went>` and `X-Forwarded-For: <the Gmail address> <where it went>`. Those headers are the
/// sender's to write as well, so a forward counts only when its destination is the user's own
/// (`own`: the login, an identity, or the topmost Delivered-To); then the X-Forwarded-For
/// addresses other than that destination are the user's too. Only the topmost header of each
/// kind is read.
fn forwarded_from(m: &Value, own: &[String]) -> Vec<String> {
    let fwd_for = top_header_addresses(m, "x-forwarded-for");
    let mut dest = top_header_addresses(m, "x-forwarded-to");
    // (a forward that names no X-Forwarded-To: its X-Forwarded-For ends with the destination)
    if dest.is_empty() && fwd_for.len() >= 2 { dest = fwd_for.last().cloned().into_iter().collect(); }
    let is_own = |a: &str| own.iter().any(|o| o.eq_ignore_ascii_case(a.trim()));
    if dest.is_empty() || !dest.iter().all(|d| is_own(d)) { return Vec::new(); }
    fwd_for.into_iter().filter(|a| !dest.iter().any(|d| d.eq_ignore_ascii_case(a))).collect()
}

fn base_address(e: &str, delim: &str) -> String {
    let e = e.trim().to_lowercase();
    match e.split_once('@') {
        Some((local, dom)) if !delim.is_empty() => format!("{}@{dom}", local.split(delim).next().unwrap_or(local)),
        _ => e,
    }
}

fn matches_address_or_base(e: &str, target: &str, delim: &str) -> bool {
    let (e, target) = (e.trim().to_lowercase(), target.trim().to_lowercase());
    !e.is_empty() && !target.is_empty() && (e == target || base_address(&e, delim) == base_address(&target, delim))
}

/// Who Reply all to `m` goes to: (To, Cc) as (name, address). To is the Reply-To (else the
/// sender) and the original's To; Cc is its Cc. A message the user sent themselves is answered
/// to its own To and Cc (Gmail). Never back to the user: the login `me`, identities and other
/// addresses in `mine`, the alias the message was delivered to and the address a genuine forward reached
/// them from (`forwarded_from`). In someone else's shared mailbox (`shared_mailbox`, its address) that
/// mailbox takes the user's place (Bulwark #2194). The composer and the reply bar's placeholder both use it.
pub(crate) fn reply_all_recipients_in(m: &Value, me: &str, mine: &[String], shared_mailbox: Option<&str>) -> (Vec<(String, String)>, Vec<(String, String)>) {
    let pair = |x: &Value| (x["name"].as_str().unwrap_or("").to_string(), x["email"].as_str().unwrap_or("").to_string());
    let seen = |list: &Vec<(String, String)>, e: &str| list.iter().any(|(_, x)| x.eq_ignore_ascii_case(e.trim()));
    if let Some(shared) = shared_mailbox.map(str::trim).filter(|s| s.contains('@')) {
        let delim = crate::settings::str_pref("subAddressDelimiter", "+");
        let is_shared = |e: &str| matches_address_or_base(e, shared, &delim);
        let own = own_in(m, me, mine);
        let is_own = |e: &str| is_shared(e) || own.iter().any(|o| matches_address_or_base(e, o, &delim));
        let self_sent = sent_by_me_in(m, me, mine, Some(shared));
        let mut to: Vec<(String, String)> = vec![];
        let mut cc: Vec<(String, String)> = vec![];
        if self_sent {
            // Sent by the shared mailbox (Bulwark #2194): answer its recipients, dropping only the
            // mailbox itself so mail from the mailbox to the user's personal address keeps them.
            for x in m["to"].as_array().cloned().unwrap_or_default() {
                let e = x["email"].as_str().unwrap_or("");
                if !e.is_empty() && !is_shared(e) && !seen(&to, e) { to.push(pair(&x)); }
            }
            for x in m["cc"].as_array().cloned().unwrap_or_default() {
                let e = x["email"].as_str().unwrap_or("");
                if !e.is_empty() && !is_shared(e) && !seen(&to, e) && !seen(&cc, e) { cc.push(pair(&x)); }
            }
            return (to, cc);
        }
        // Incoming to the shared mailbox (including mail from the user's own personal address):
        // Reply-To/From goes into To unfiltered by the personal address; other To/Cc drop our own.
        let src = if m["replyTo"].as_array().is_some_and(|a| !a.is_empty()) { &m["replyTo"] } else { &m["from"] };
        for x in src.as_array().cloned().unwrap_or_default() {
            let e = x["email"].as_str().unwrap_or("");
            if !e.is_empty() && !is_shared(e) && !seen(&to, e) { to.push(pair(&x)); }
        }
        for x in m["to"].as_array().cloned().unwrap_or_default() {
            let e = x["email"].as_str().unwrap_or("");
            if !e.is_empty() && !is_own(e) && !seen(&to, e) { to.push(pair(&x)); }
        }
        for x in m["cc"].as_array().cloned().unwrap_or_default() {
            let e = x["email"].as_str().unwrap_or("");
            if !e.is_empty() && !is_own(e) && !seen(&to, e) && !seen(&cc, e) { cc.push(pair(&x)); }
        }
        return (to, cc);
    }
    let own = own_in(m, me, mine);
    let mine_addr = |e: &str| own.iter().any(|o| o == &e.trim().to_lowercase());
    let self_sent = sent_by_me(m, me, mine);
    let mut to: Vec<(String, String)> = vec![];
    let mut cc: Vec<(String, String)> = vec![];
    if !self_sent {
        let src = if m["replyTo"].as_array().is_some_and(|a| !a.is_empty()) { &m["replyTo"] } else { &m["from"] };
        for x in src.as_array().cloned().unwrap_or_default() {
            let e = x["email"].as_str().unwrap_or("");
            if !e.is_empty() && !mine_addr(e) && !seen(&to, e) { to.push(pair(&x)); }
        }
    }
    for x in m["to"].as_array().cloned().unwrap_or_default() {
        let e = x["email"].as_str().unwrap_or("");
        if !e.is_empty() && !mine_addr(e) && !seen(&to, e) { to.push(pair(&x)); }
    }
    // Mail between two of our own addresses: the copy in Sent (me@ -> info@, Bulwark #2194) is
    // answered to its recipients; one delivered here (a colleague writing as info@) to its sender.
    if self_sent && to.is_empty() {
        let delivered = trusted_delivery(m);
        let (list, own_end) = match &delivered {
            Some(at) => (&m["from"], vec![at.clone()]),
            None => (&m["to"], m["from"].as_array().map(|a| a.iter().filter_map(|x| x["email"].as_str().map(|e| e.trim().to_lowercase())).collect()).unwrap_or_default()),
        };
        for x in list.as_array().cloned().unwrap_or_default() {
            let e = x["email"].as_str().unwrap_or("");
            if !e.is_empty() && !own_end.contains(&e.trim().to_lowercase()) && !seen(&to, e) { to.push(pair(&x)); }
        }
    }
    for x in m["cc"].as_array().cloned().unwrap_or_default() {
        let e = x["email"].as_str().unwrap_or("");
        if !e.is_empty() && !mine_addr(e) && !seen(&to, e) && !seen(&cc, e) { cc.push(pair(&x)); }
    }
    (to, cc)
}

/// The address the receiving server delivered `m` to: the topmost header of the Delivered-To
/// family (Stalwart puts its own Delivered-To above everything the message came with, checked
/// on the local server; Postfix adds X-Original-To the same way). Lower ones, and other names
/// further down, are the sender's to write: they never make an address the user's.
fn trusted_delivery(m: &Value) -> Option<String> {
    const NAMES: [&str; 4] = ["delivered-to", "x-original-to", "x-delivered-to", "x-original-delivered-to"];
    let headers = m["headers"].as_array()?;
    let h = headers.iter().find(|h| h["name"].as_str().is_some_and(|x| NAMES.iter().any(|n| x.eq_ignore_ascii_case(n))))?;
    let v = h["value"].as_str().unwrap_or("");
    let addr = v.split_once('<').and_then(|(_, r)| r.split_once('>')).map(|(a, _)| a.to_string())
        .or_else(|| v.split(|c: char| c.is_whitespace() || ",;\"'".contains(c)).find(|t| t.contains('@')).map(String::from))?;
    let a = addr.trim().trim_end_matches('.').to_lowercase();
    a.contains('@').then_some(a)
}

#[cfg(test)]
fn reply_all_recipients(m: &Value, me: &str, mine: &[String]) -> (Vec<(String, String)>, Vec<(String, String)>) {
    reply_all_recipients_in(m, me, mine, None)
}

/// The user's own addresses as far as answering `m` goes (Reply and Reply all alike): the login,
/// every identity, the address the receiving server delivered it to (`trusted_delivery`) and the
/// address a genuine forward reached them from (`forwarded_from`), lowercased.
fn own_in(m: &Value, me: &str, mine: &[String]) -> Vec<String> {
    let mut own: Vec<String> = std::iter::once(me.trim().to_lowercase()).chain(mine.iter().map(|a| a.trim().to_lowercase()))
        .chain(trusted_delivery(m)).filter(|a| !a.is_empty()).collect();
    let fwd = forwarded_from(m, &own);
    own.extend(fwd.into_iter().map(|a| a.to_lowercase()));
    own
}

/// Whether `m` came in asking for answers at someone else's address, as a website's contact form
/// does (From the site's own address, Reply-To the visitor). The user's own sent copy does not
/// count: an identity's Reply-To can be another address of theirs.
fn delivered_for_other_reply_to(m: &Value, is_own: impl Fn(&str) -> bool) -> bool {
    trusted_delivery(m).is_some()
        && m["replyTo"].as_array().is_some_and(|a| a.iter().any(|x| x["email"].as_str().is_some_and(|e| !e.trim().is_empty() && !is_own(e))))
}

/// Whether the user (or, in a shared mailbox, that mailbox) sent `m` themselves.
fn sent_by_me_in(m: &Value, me: &str, mine: &[String], shared_mailbox: Option<&str>) -> bool {
    if let Some(shared) = shared_mailbox.map(str::trim).filter(|s| s.contains('@')) {
        let delim = crate::settings::str_pref("subAddressDelimiter", "+");
        let is_shared = |e: &str| matches_address_or_base(e, shared, &delim);
        let own = own_in(m, me, mine);
        let is_own = |e: &str| is_shared(e) || own.iter().any(|o| matches_address_or_base(e, o, &delim));
        return !delivered_for_other_reply_to(m, is_own) && m["from"].as_array().is_some_and(|a| a.iter().any(|x| x["email"].as_str().is_some_and(is_shared)));
    }
    sent_by_me(m, me, mine)
}

/// Whether the user sent `m` themselves (Reply and Reply all then answer its recipients).
fn sent_by_me(m: &Value, me: &str, mine: &[String]) -> bool {
    let own = own_in(m, me, mine);
    let is_own = |e: &str| !e.is_empty() && own.iter().any(|o| o.eq_ignore_ascii_case(e.trim()));
    !delivered_for_other_reply_to(m, is_own) && m["from"].as_array().is_some_and(|a| a.iter().any(|x| x["email"].as_str().is_some_and(is_own)))
}

/// Addresses in Delivered-To and the like (Bulwark deliveryAddresses), in header priority: they
/// choose the identity a reply is sent from (never who it goes to: `trusted_delivery`).
fn delivery_addresses(m: &Value) -> Vec<String> {
    const NAMES: [&str; 4] = ["delivered-to", "x-original-to", "x-delivered-to", "x-original-delivered-to"];
    let headers = m["headers"].as_array().cloned().unwrap_or_default();
    let mut out: Vec<String> = vec![];
    for n in NAMES {
        for h in headers.iter().filter(|h| h["name"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(n))) {
            let v = h["value"].as_str().unwrap_or("");
            let addr = v.split_once('<').and_then(|(_, r)| r.split_once('>')).map(|(a, _)| a.to_string())
                .or_else(|| v.split(|c: char| c.is_whitespace() || ",;\"'".contains(c)).find(|t| t.contains('@')).map(String::from));
            if let Some(a) = addr.map(|a| a.trim().trim_end_matches('.').to_string()).filter(|a| a.contains('@')) {
                if !out.iter().any(|x| x.eq_ignore_ascii_case(&a)) { out.push(a); }
            }
        }
    }
    out
}

/// What decides a reply's From (Bulwark email-composer + lib/reply-identity).
#[derive(Default, Clone)]
pub struct ReplyFrom {
    /// The original's sender, when the user sent it (keep sending as that identity).
    self_sent: Option<String>,
    /// To/Cc/Bcc of the original.
    recipients: Vec<String>,
    /// Delivered-To and friends.
    delivered: Vec<String>,
    /// Other addresses can match the user without becoming an inferred From override.
    other_addresses: Vec<String>,
    /// Forwards never take the catch-all match.
    forward: bool,
    /// Display names the original gave its recipients (lowercased address, name): the name a
    /// catch-all From override takes (Bulwark resolveReplyFrom overrideName).
    names: Vec<(String, String)>,
    /// A re-opened draft's From: its identity, or a From override when no identity has it.
    draft_from: Option<(String, String)>,
    /// Owner email of the shared mailbox holding the original, when applicable (Bulwark #2194).
    shared_mailbox: Option<String>,
}

impl ReplyFrom {
    /// A new message: no original to answer or forward and no draft's own sender. Reply-only
    /// addresses are not offered for it.
    pub(crate) fn is_new_mail(&self) -> bool {
        self.self_sent.is_none() && self.recipients.is_empty() && self.delivered.is_empty() && !self.forward && self.draft_from.is_none() && self.shared_mailbox.is_none()
    }
    pub(crate) fn draft_sender(&self) -> Option<&str> {
        self.draft_from.as_ref().map(|(_, address)| address.as_str())
    }
}

fn domain_of(e: &str) -> String { e.rsplit_once('@').map(|(_, d)| d.to_lowercase()).unwrap_or_default() }

/// Bulwark resolveReplyFrom's catch-all step (replyIdentityMatch "domain"): an address on one
/// of the user's domains that is no identity picks the first identity on that domain (the
/// anchor it is sent through) and becomes the From override. Returns (anchor, address).
fn catch_all_identity(emails: &[String], received: &[String]) -> Option<(usize, String)> {
    let owned: Vec<String> = emails.iter().map(|e| domain_of(e)).filter(|d| !d.is_empty()).collect();
    let hit = received.iter().find(|r| {
        let r = r.trim().to_lowercase();
        !emails.contains(&r) && owned.contains(&domain_of(&r))
    })?;
    let anchor = emails.iter().position(|e| domain_of(e) == domain_of(hit)).unwrap_or(0);
    Some((anchor, hit.trim().to_string()))
}

/// Identity for a reply/forward, in Bulwark's order: the identity that sent a self-sent
/// original; one of the user's own identities in To/Cc/Bcc; with autoSelectReplyIdentity (not
/// on forwards) a catch-all address on a user's domain (replyIdentityMatch "domain"), which
/// also rewrites From to that address; then Delivered-To; else None (the default identity).
/// The second value is the From override as (name, email).
pub(crate) fn resolve_reply_identity(ids: &[Value], r: &ReplyFrom, auto: bool, match_mode: &str) -> Option<(usize, Option<(String, String)>)> {
    let emails: Vec<String> = ids.iter().map(|i| i["email"].as_str().unwrap_or("").trim().to_lowercase()).collect();
    if let Some((name, email)) = &r.draft_from {
        // a draft keeps its sender: the identity with that name and address (two identities may
        // share an address), else the one with that address, else a From override
        let want = email.trim().to_lowercase();
        let named = ids.iter().position(|i| i["email"].as_str().unwrap_or("").trim().to_lowercase() == want && i["name"].as_str().unwrap_or("").trim() == name.trim());
        if let Some(i) = named.filter(|_| !name.trim().is_empty()) { return Some((i, None)); }
        return match reply_identity(ids, std::slice::from_ref(email)).filter(|&i| emails[i] == want) {
            Some(i) => Some((i, None)),
            None if email.contains('@') => {
                let anchor = emails.iter().position(|e| domain_of(e) == domain_of(email)).unwrap_or(0);
                Some((anchor, Some((name.clone(), email.trim().to_string()))))
            }
            None => None,
        };
    }
    if let Some(s) = &r.self_sent {
        if let Some(i) = reply_identity(ids, std::slice::from_ref(s)) { return Some((i, None)); }
        // In a shared mailbox, a self-sent message from an address the user cannot send as falls
        // back to the default identity rather than picking a recipient or catch-all override.
        if r.shared_mailbox.is_some() { return None; }
        if !ids.is_empty() && r.other_addresses.iter().any(|address| address.eq_ignore_ascii_case(s.trim())) {
            let i = catch_all_identity(&emails, std::slice::from_ref(s)).map_or(0, |(idx, _)| idx);
            return Some((i, None));
        }
    }
    if let Some(i) = reply_identity(ids, &r.recipients) { return Some((i, None)); }
    if auto && !r.forward && match_mode == "domain" && r.shared_mailbox.is_none() {
        if let Some((i, email)) = catch_all_identity(&emails, &r.recipients).or_else(|| catch_all_identity(&emails, &r.delivered)) {
            let normalized = email.to_lowercase();
            if r.other_addresses.contains(&normalized) {
                let mapped = reply_identity(ids, std::slice::from_ref(&email)).unwrap_or(i);
                return Some((mapped, None));
            }
            let name = r.names.iter().find(|(e, _)| *e == normalized).map(|(_, n)| n.clone()).unwrap_or_default();
            return Some((i, Some((name, email))));
        }
    }
    if let Some(i) = reply_identity(ids, &r.delivered) { return Some((i, None)); }
    // Shared mailbox fallback (e.g. Bcc'd mail omitting the group address): only if configured as an identity.
    r.shared_mailbox.as_ref().and_then(|s| reply_identity(ids, std::slice::from_ref(s))).map(|i| (i, None))
}

/// Take the identities just read for the composing account (`username`, `base`: the
/// signed-in login, to put its own first) and pick the one the message comes from. Returns
/// the From position and, for a catch-all match or a re-opened draft's own sender, the From
/// override as (name, email).
pub fn set_identities(username: &str, _base: &str, ids: &[Value], reply: &ReplyFrom) -> (usize, Option<(String, String)>) {
    // the user's order: the login's own first, the default sender in front (Bulwark)
    set_ordered_identities(&crate::identities::ordered(ids, username, None), reply)
}

pub fn set_ordered_identities(ids: &[Value], reply: &ReplyFrom) -> (usize, Option<(String, String)>) {
    let sigs: Vec<(String, String)> = ids.iter().map(|i| (i["textSignature"].as_str().unwrap_or("").to_string(), i["htmlSignature"].as_str().unwrap_or("").to_string())).collect();
    let list: Vec<String> = ids.iter().map(|i| {
        let (n, e) = (i["name"].as_str().unwrap_or(""), i["email"].as_str().unwrap_or(""));
        if n.is_empty() { e.to_string() } else { format!("{n} <{e}>") }
    }).collect();
    ST.with(|s| { let mut s = s.borrow_mut(); s.identities = list.clone(); s.identity_ids = ids.iter().map(|i| i["id"].as_str().unwrap_or("").to_string()).collect(); s.identity_names = ids.iter().map(|i| i["name"].as_str().unwrap_or("").to_string()).collect(); s.signatures = sigs; });
    // default to the first in the user's order (the default sender, else the signed-in
    // address's own identity), as Bulwark does
    let p = crate::settings::Settings::load();
    let resolved = resolve_reply_identity(ids, reply, p.bool("autoSelectReplyIdentity", false), &p.str("replyIdentityMatch", "domain"));
    let idx = resolved.as_ref().map(|r| r.0).unwrap_or(0);
    let idx = ST.with(|s| s.borrow().template_identity.clone()).and_then(|t| identity_position(&t)).unwrap_or(idx);
    // Bulwark: the catch-all rewrite (or a draft's own sender) turns From into a
    // name and an address to edit, sent through the anchor identity
    (idx, resolved.and_then(|r| r.1))
}

/// The From list as shown: each identity, with the sub-address tag applied when there is one
/// (Bulwark shows every option sub-addressed).
pub fn from_list() -> Vec<String> {
    let (list, tag) = ST.with(|s| { let s = s.borrow(); (s.identities.clone(), s.sub_tag.clone()) });
    let delim = crate::identities::delimiter();
    list.iter().map(|x| with_tag(x, &tag, &delim)).collect()
}

/// From as shown on the draft, including the exact subaddress recovered from a local copy.
pub fn shown_from(index: usize) -> String {
    let recovered = ST.with(|s| s.borrow().recovered_sub_address.clone());
    let label = from_list().get(index).cloned().unwrap_or_default();
    match recovered {
        Some(address) => match label.rsplit_once('<') {
            Some((name, _)) => format!("{name}<{address}>"),
            None => address,
        },
        None => label,
    }
}

/// "Name <user@x>" with the address sub-addressed by `tag`.
fn with_tag(entry: &str, tag: &str, delim: &str) -> String {
    if tag.is_empty() { return entry.to_string(); }
    match entry.rsplit_once('<') {
        Some((n, e)) => format!("{n}<{}>", crate::identities::generate_sub_address(e.trim_end_matches('>').trim(), tag, delim)),
        None => crate::identities::generate_sub_address(entry.trim(), tag, delim),
    }
}

/// The address of identity `from_index` of the From list (without a sub-address tag).
pub fn from_address(from_index: i32) -> String {
    let from = ST.with(|s| s.borrow().identities.get(from_index.max(0) as usize).cloned()).unwrap_or_default();
    from.rsplit_once('<').map(|(_, e)| e.trim_end_matches('>').trim().to_string()).unwrap_or_else(|| from.trim().to_string())
}

/// Where a From the user chose (`addr`, its address) is in a freshly read identity list: the
/// identity with that address, wherever the list now puts it; `None` when no identity has it
/// any more (then the reply's own pick applies, and the From row says so). Addresses compare
/// without case.
pub fn chosen_index(list: &[String], addr: &str) -> Option<usize> {
    let want = addr.trim().to_lowercase();
    if want.is_empty() { return None; }
    list.iter().position(|x| {
        let e = x.rsplit_once('<').map(|(_, e)| e.trim_end_matches('>').trim()).unwrap_or(x.trim());
        e.to_lowercase() == want
    })
}

/// The chosen identity in a freshly read list: by its server id (`id`, in `ids`) when it is
/// still there, which tells apart two identities that share one address; else by its address
/// (`chosen_index`); `None` when neither is found.
pub fn chosen_identity(list: &[String], ids: &[String], id: &str, addr: &str) -> Option<usize> {
    (!id.is_empty()).then(|| ids.iter().position(|x| x == id)).flatten().filter(|i| *i < list.len()).or_else(|| chosen_index(list, addr))
}

/// `chosen_identity` over the identities read now.
pub fn identity_by(id: &str, addr: &str) -> Option<usize> {
    let (list, ids) = ST.with(|s| { let s = s.borrow(); (s.identities.clone(), s.identity_ids.clone()) });
    chosen_identity(&list, &ids, id, addr)
}

/// The server id of identity `i` of the list read now ("" when unknown).
pub fn identity_id_at(i: usize) -> String { ST.with(|s| s.borrow().identity_ids.get(i).cloned().unwrap_or_default()) }

/// Set (or with "" remove) the sub-address tag of the message being written.
pub fn set_sub_tag(tag: &str) {
    ST.with(|s| {
        let mut state = s.borrow_mut();
        state.sub_tag = tag.to_owned();
        state.recovered_sub_address = None;
    });
}

/// The full From address kept with a recovered draft. It does not depend on whether identities
/// have loaded yet or the delimiter changed since the draft was written.
pub fn restore_sub_address(address: Option<String>) {
    ST.with(|s| s.borrow_mut().recovered_sub_address = address);
}

/// The sub-address tag of the message being written.
pub fn sub_tag() -> String { ST.with(|s| s.borrow().sub_tag.clone()) }

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct TemplateSenderState {
    sub_tag: String,
    recovered_sub_address: Option<String>,
    template_identity: Option<String>,
    signature: AutomaticSignature,
}

pub(crate) fn template_sender_state() -> TemplateSenderState {
    ST.with(|s| {
        let s = s.borrow();
        TemplateSenderState {
            sub_tag: s.sub_tag.clone(),
            recovered_sub_address: s.recovered_sub_address.clone(),
            template_identity: s.template_identity.clone(),
            signature: s.signature.clone(),
        }
    })
}

pub(crate) fn restore_template_sender(state: TemplateSenderState) {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.sub_tag = state.sub_tag;
        s.recovered_sub_address = state.recovered_sub_address;
        s.template_identity = state.template_identity;
        s.signature = state.signature;
    });
}

#[derive(Clone)]
pub(crate) struct SignatureChange {
    before: AutomaticSignature,
    after: AutomaticSignature,
}

impl SignatureChange {
    pub(crate) fn apply(&self, doc: &mut Doc, selection: &mut rte::model::Sel) -> bool {
        let splice = |doc: &mut Doc, selection: &mut rte::model::Sel, range: std::ops::Range<usize>, blocks: Vec<Block>| {
            for pos in [&mut selection.anchor, &mut selection.focus] {
                if pos.b >= range.end {
                    pos.b = pos.b - range.len() + blocks.len();
                } else if pos.b >= range.start {
                    *pos = rte::model::Pos::new(range.start, 0);
                }
            }
            doc.blocks.splice(range, blocks);
        };
        if let AutomaticSignature::Inserted { blocks, above, .. } = &self.before {
            let Some(start) = doc.blocks.windows(blocks.len()).position(|part| part == blocks) else { return false };
            let end = start + blocks.len();
            let range = if *above && doc.blocks.get(end).is_some_and(|b| b == &Block::para("")) { start..end + 1 }
                else if !above && start > 0 && doc.blocks[start - 1] == Block::para("") { start - 1..end }
                else { start..end };
            splice(doc, selection, range, Vec::new());
        }
        if let AutomaticSignature::Inserted { blocks, above, .. } = &self.after {
            let quote = doc.blocks.iter().position(|b| matches!(b.kind, Kind::Quoted { .. })).filter(|_| *above);
            let mut blocks = blocks.clone();
            let at = if let Some(quote) = quote {
                blocks.push(Block::para(""));
                if quote > 0 && !doc.blocks[quote - 1].is_empty() { quote - 1 } else { quote }
            } else {
                blocks.insert(0, Block::para(""));
                doc.blocks.len()
            };
            splice(doc, selection, at..at, blocks);
        }
        doc.fix();
        selection.anchor = doc.clamp(selection.anchor);
        selection.focus = doc.clamp(selection.focus);
        true
    }
}

fn signature_blocks((text, html): &(String, String), separator: bool) -> Vec<Block> {
    let has_html = !rte::html::html_text(html).trim().is_empty();
    if !has_html && text.trim().is_empty() { return Vec::new(); }
    let mut blocks = if separator { vec![Block::para("-- ")] } else { Vec::new() };
    blocks.extend(if has_html { rte::html::import(html) } else { rte::html::import_text(text.trim_end()) });
    for block in &mut blocks { block.signature = true; }
    blocks
}

fn saved_signature(doc: &Doc, sender: &str) -> AutomaticSignature {
    let Some(start) = doc.blocks.iter().position(|block| block.signature) else { return AutomaticSignature::Preserve };
    let end = start + doc.blocks[start..].iter().take_while(|block| block.signature).count();
    if doc.blocks[end..].iter().any(|block| block.signature) { return AutomaticSignature::Preserve; }
    let blocks = &doc.blocks[start..end];
    let above = doc.blocks[end..].iter().any(|block| matches!(block.kind, Kind::Quoted { .. }));
    ST.with(|s| {
        let s = s.borrow();
        // Leave the ownership undecided while the sender's identities are still loading.
        if s.identities.is_empty() { return AutomaticSignature::Saved(sender.into()); }
        let mut matches = s.identities.iter().enumerate().filter_map(|(index, address)| {
            let (_, address) = crate::recipients::split_mailbox(address);
            if !address.eq_ignore_ascii_case(sender) { return None; }
            let signature = s.signatures.get(index)?;
            let equal = [true, false].into_iter().any(|separator| signature_blocks(signature, separator) == blocks);
            equal.then(|| s.identity_ids.get(index).filter(|id| !id.is_empty()).cloned()
                .unwrap_or_else(|| s.identities[index].clone()))
        });
        match (matches.next(), matches.next()) {
            (Some(identity), None) => AutomaticSignature::Inserted { identity, blocks: blocks.to_vec(), above },
            _ => AutomaticSignature::Preserve,
        }
    })
}

/// Change an unedited automatic signature without changing the writer's text.
pub(crate) fn change_signature(from_index: i32) -> Option<SignatureChange> {
    let prefs = crate::settings::Settings::load();
    let (identity, signature, new, previous) = ST.with(|s| {
        let s = s.borrow();
        let index = usize::try_from(from_index).ok();
        let identity = index.and_then(|i| s.identity_ids.get(i).filter(|id| !id.is_empty()).or_else(|| s.identities.get(i))).cloned();
        let signature = index.and_then(|i| s.signatures.get(i)).cloned().unwrap_or_default();
        let new = s.kind_new || (s.reopened && s.in_reply_to.is_empty());
        (identity, signature, new, s.signature.clone())
    });
    let doc = rte::doc();
    let previous = match previous {
        AutomaticSignature::Saved(sender) => saved_signature(&doc, &sender),
        previous => previous,
    };
    match &previous {
        AutomaticSignature::Preserve | AutomaticSignature::Saved(_) => {
            ST.with(|s| s.borrow_mut().signature = previous);
            return None;
        }
        AutomaticSignature::Inserted { identity: original, blocks, .. } => {
            if identity.as_ref() == Some(original) {
                ST.with(|s| s.borrow_mut().signature = previous);
                return None;
            }
            if !doc.blocks.windows(blocks.len()).any(|part| part == blocks) {
                ST.with(|s| s.borrow_mut().signature = AutomaticSignature::Preserve);
                return None;
            }
        }
        AutomaticSignature::None => {}
    }
    let enabled = prefs.bool(if new { "signatureNewMailEnabled" } else { "signatureReplyForwardEnabled" }, true);
    let blocks = signature_blocks(&signature, prefs.bool("signatureSeparatorEnabled", true));
    let next = match identity {
        Some(identity) if enabled && !blocks.is_empty() => AutomaticSignature::Inserted {
            identity, blocks, above: prefs.str("signaturePosition", "below_quote") == "above_quote"
        },
        _ if matches!(previous, AutomaticSignature::Inserted { .. }) => AutomaticSignature::None,
        _ => return None,
    };
    ST.with(|s| s.borrow_mut().signature = next.clone());
    Some(SignatureChange { before: previous, after: next })
}

#[cfg(test)]
pub fn apply_signature(from_index: i32) -> bool {
    let Some(change) = change_signature(from_index) else { return false };
    let mut doc = rte::doc();
    change.apply(&mut doc, &mut Default::default());
    rte::set_doc(doc);
    true
}

/// The text of identity `i`'s signature (its HTML one as text when it has no text one).
pub fn signature_text(i: usize) -> String {
    let (text, html) = identity_signature(i).unwrap_or_default();
    if text.trim().is_empty() { rte::html::html_text(&html) } else { text }
}

/// The two forms of the signature, when the sender's identity is available.
pub(crate) fn identity_signature(i: usize) -> Option<(String, String)> {
    ST.with(|s| s.borrow().signatures.get(i).cloned())
}

/// Bulwark "Edit sender…": From becomes a name and an address to type, starting from identity
/// `from_index`'s: (name, email).
pub fn from_override_start(from_index: i32) -> (String, String) {
    let cur = ST.with(|s| s.borrow().identities.get(from_index.max(0) as usize).cloned()).unwrap_or_default();
    match cur.rsplit_once('<') {
        Some((n, e)) => (n.trim().to_string(), e.trim_end_matches('>').trim().to_string()),
        None => (String::new(), cur.trim().to_string()),
    }
}

/// A new composer: forget the previous one's state (the identity list stays: its addresses, ids,
/// names and signatures together, so an identity is found again by its id) and its confirmed
/// send warnings. Autosave is reset by the caller (`autosave::reset_leftover` when a save is
/// still in flight).
pub fn reset() {
    RECOVERY_MODE.with(|mode| mode.set(None));
    ST.with(|s| {
        let mut s = s.borrow_mut();
        let keep = (std::mem::take(&mut s.identities), std::mem::take(&mut s.identity_ids), std::mem::take(&mut s.identity_names), std::mem::take(&mut s.signatures));
        *s = State::default();
        (s.identities, s.identity_ids, s.identity_names, s.signatures) = keep;
    });
    rte::set_doc(Doc::default());
}

/// Bulwark replyUnderMessage (default on): a reply or forward docks under the message it
/// answers, which stays readable above it; a new message, a re-opened draft, or a reply with
/// no message open (or to a draft) takes the whole pane.
pub fn should_dock(setting: bool, is_new: bool, message_open: bool, is_draft: bool) -> bool {
    setting && !is_new && message_open && !is_draft
}

/// What a composer opens with: the fields to show (the body is already in the editor) and what
/// decides its From (for `set_identities`).
#[derive(Clone, Default)]
pub struct Opening {
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub reply: ReplyFrom,
}

/// Start a new message, a reply, reply-all or forward of `m`: resets the composer, puts the
/// quote into the editor and keeps the threading and carried attachments. `me`: the signed-in
/// login; `mine`: the login's sending identities.
pub fn start(kind: ComposeKind, m: Option<&Value>, me: &str, mine: &[String]) -> Opening {
    start_with_context(kind, m, me, mine, Vec::new(), None)
}

pub fn start_for_login(kind: ComposeKind, m: Option<&Value>, me: &str, mine: &[String], login: &str) -> Opening {
    start_for_login_in(kind, m, me, mine, login, None)
}

pub fn start_for_login_in(kind: ComposeKind, m: Option<&Value>, me: &str, mine: &[String], login: &str, shared_mailbox: Option<&str>) -> Opening {
    start_with_context(kind, m, me, mine, crate::other_addresses::for_login(login), shared_mailbox)
}

#[cfg(test)]
fn start_with_other_addresses(kind: ComposeKind, m: Option<&Value>, me: &str, mine: &[String], other_addresses: Vec<String>) -> Opening {
    start_with_context(kind, m, me, mine, other_addresses, None)
}

fn remember_participants(m: &Value) {
    let addresses = ["from", "replyTo", "to", "cc"].into_iter()
        .flat_map(|key| m[key].as_array().into_iter().flatten())
        .filter_map(|a| a["email"].as_str())
        .map(|email| email.trim().to_ascii_lowercase()).collect();
    ST.with(|s| s.borrow_mut().original_participants = std::sync::Arc::new(addresses));
}

pub(crate) fn original_participants() -> std::sync::Arc<std::collections::HashSet<String>> {
    ST.with(|s| s.borrow().original_participants.clone())
}

fn start_with_context(kind: ComposeKind, m: Option<&Value>, me: &str, mine: &[String], other_addresses: Vec<String>, shared_mailbox: Option<&str>) -> Opening {
    let only = QUOTE_NEXT.with(|q| q.borrow_mut().take()).filter(|t| !t.trim().is_empty());
    reset();
    pin_editor_mode(configured_editor_mode());
    ST.with(|s| { let mut s = s.borrow_mut(); s.kind_new = matches!(kind, ComposeKind::New); s.template_identity = None; });
    let mut o = Opening::default();
    let shared_clean = shared_mailbox.map(str::trim).filter(|s| s.contains('@')).map(String::from);
    // replies and forwards come from the identity the message reached (Bulwark)
    o.reply = match (&kind, m) {
        (ComposeKind::Reply | ComposeKind::ReplyAll | ComposeKind::Forward, Some(m)) => {
            remember_participants(m);
            let sender = m["from"][0]["email"].as_str().unwrap_or("").to_string();
            let all: Vec<Value> = ["to", "cc", "bcc"].iter().flat_map(|k| m[*k].as_array().cloned().unwrap_or_default()).collect();
            let delim = crate::settings::str_pref("subAddressDelimiter", "+");
            let is_self = match &shared_clean {
                Some(shared) => matches_address_or_base(&sender, shared, &delim),
                None => mine.iter().chain(&other_addresses).any(|a| a.eq_ignore_ascii_case(sender.trim())),
            };
            ReplyFrom {
                self_sent: is_self.then_some(sender),
                recipients: all.iter().filter_map(|x| x["email"].as_str().map(String::from)).collect(),
                delivered: delivery_addresses(m),
                other_addresses,
                forward: matches!(kind, ComposeKind::Forward),
                names: all.iter().filter_map(|x| Some((x["email"].as_str()?.trim().to_lowercase(), x["name"].as_str().unwrap_or("").trim().to_string()))).collect(),
                draft_from: None,
                shared_mailbox: shared_clean.clone(),
            }
        }
        _ => ReplyFrom::default(),
    };
    if let Some(m) = m {
        let me = me.to_lowercase();
        let subj = m["subject"].as_str().unwrap_or("").to_string();
        let who = { let (n, e) = (crate::mail::sender(m), m["from"][0]["email"].as_str().unwrap_or("")); if n.eq_ignore_ascii_case(e) || e.is_empty() { n } else { format!("{n} <{e}>") } };
        let date = crate::mail::parse_time(&m["receivedAt"]).map(|t| t.format("%a %d %b %Y, %H:%M").to_string()).unwrap_or_default();
        // the body menu's "Reply quoting selection": the selected text alone, shown open
        let only = only.filter(|_| matches!(kind, ComposeKind::Reply | ComposeKind::ReplyAll)).map(|t| t.trim_matches(['\r', '\n']).to_string());
        let (qhtml, qtext) = match &only { Some(t) => (text_quote_html(t), t.clone()), None => quoted_of(m) };
        let msgid = m["messageId"][0].as_str().map(String::from);
        let strs = |k: &str| -> Vec<String> { m[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default() };
        let refs = thread_references(&strs("references"), &strs("inReplyTo"), msgid.as_deref());
        let addr = |x: &Value| -> String {
            let (n, e) = (x["name"].as_str().unwrap_or(""), x["email"].as_str().unwrap_or(""));
            format_recipient(n, e)
        };
        match kind {
            ComposeKind::Forward => {
                let sources = inline_sources(m, &qhtml);
                let inline = sources.iter().map(|(cid, part)| (cid.clone(), source_attachment(part, "image"))).collect();
                o.subject = forward_subject(&subj);
                let blocks = vec![Block::para(""), source_paragraph("---------- Forwarded message ----------"),
                    source_paragraph(&format!("From: {who}\nDate: {date}\nSubject: {subj}")),
                    source_quote(qhtml, &qtext, true, false)];
                rte::set_doc(Doc { blocks });
                // carry the original attachments
                let show_disposition = rich_editor_enabled() || plain_text_only();
                let forward_cid_attachments = sources.iter().filter(|(_, part)| show_disposition && part["disposition"] == "attachment")
                    .map(|(cid, _)| cid.clone()).collect();
                let atts: Vec<Attachment> = message_files(m).into_iter()
                    .filter(|part| !sources.iter().any(|(_, selected)| std::ptr::eq(*part, *selected)))
                    .map(|part| source_attachment(part, "attachment")).collect();
                ST.with(|s| {
                    let mut s = s.borrow_mut();
                    s.attachments = atts;
                    s.saved_attachment_count = 0;
                    s.quoted_inline = inline;
                    s.forward_cid_attachments = forward_cid_attachments;
                    s.add_forward_attachment_rows();
                    s.forwarding = true;
                    s.answering = m["id"].as_str().filter(|_| m["__jmap"].is_null()).map(String::from);
                });
            }
            ComposeKind::Reply | ComposeKind::ReplyAll => {
                let own: Vec<_> = mine.iter().chain(&o.reply.other_addresses).cloned().collect();
                let fmt = |v: Vec<(String, String)>| -> Vec<String> { v.iter().map(|(n, e)| format_recipient(n, e)).collect() };
                let shared = shared_clean.as_deref();
                let (all_to, all_cc) = reply_all_recipients_in(m, &me, &own, shared);
                let sent = sent_by_me_in(m, &me, &own, shared);
                // Mail that came in from an own address (a colleague as info@, a contact form) is answered
                // from the address it reached, not from its writer's.
                if o.reply.self_sent.as_deref().is_some_and(|s| !sent || all_to.iter().any(|(_, e)| e.trim().eq_ignore_ascii_case(s.trim()))) {
                    o.reply.self_sent = None;
                }
                let (to, cc) = match kind {
                    ComposeKind::ReplyAll => (fmt(all_to), fmt(all_cc)),
                    // Reply to the user's own message goes to the people it went to (Gmail)
                    _ if sent => (fmt(all_to), Vec::new()),
                    _ => {
                        let src = if m["replyTo"].as_array().is_some_and(|a| !a.is_empty()) { &m["replyTo"] } else { &m["from"] };
                        (src.as_array().map(|a| a.iter().map(addr).collect::<Vec<String>>()).unwrap_or_default(), Vec::new())
                    }
                };
                o.to = to.join(", ");
                o.cc = cc.join(", ");
                o.subject = reply_subject(&subj);
                let inline = inline_parts(m, &qhtml);
                // the reply opens with the caret in the first paragraph; the second is the blank
                // line that keeps the typed text off the attribution, in the rich editor and in
                // the plain text area alike (Bulwark's gap above "On … wrote:")
                let blocks = vec![Block::para(""), Block::para(""), source_paragraph(&format!("On {date}, {who} wrote:")),
                    source_quote(qhtml, &qtext, only.is_some(), true)];
                rte::set_doc(Doc { blocks });
                ST.with(|s| {
                    let mut s = s.borrow_mut();
                    s.answering = m["id"].as_str().filter(|_| m["__jmap"].is_null()).map(String::from);
                    s.in_reply_to = msgid.into_iter().collect();
                    s.references = refs;
                    s.quoted_inline = inline;
                });
            }
            ComposeKind::New => {}
        }
    }
    sync_attachment_tray(plain_text_only());
    o
}

/// Forward `m` as a message/rfc822 attachment (Bulwark lib/forward-as-attachment.ts), after
/// `start(ComposeKind::Forward, ..)`: the message's own blob is attached by blobId (no download
/// or upload), the body starts empty. False when the message has no blob to attach.
pub fn attach_original(m: &Value, name: &str) -> bool {
    let Some(blob) = m["blobId"].as_str().filter(|b| !b.is_empty()).map(String::from) else { return false };
    rte::set_doc(Doc { blocks: vec![Block::para("")] });
    let att = Attachment { blob_id: blob, name: name.into(), mime: "message/rfc822".into(), size: m["size"].as_u64().unwrap_or(0) as usize };
    ST.with(|s| { let mut s = s.borrow_mut(); s.attachments = vec![att]; s.saved_attachment_count = 0; s.quoted_inline.clear(); });
    true
}

/// What a saved draft is made of when it is re-opened: the body HTML with its original
/// `cid:` image references, the inline parts those references name, and the other attachments.
struct DraftBody {
    html: String,
    inline: Vec<(String, Attachment)>,
    attachments: Vec<Attachment>,
}

/// Split a saved draft into body, inline images and attachments. The body keeps its `cid:`
/// references (the reader's data: copy of it is not used), so every image is bound to its part
/// by Content-ID, never by position (Bulwark email-composer.tsx:1245 keeps inline parts, cid and
/// all, and tests them by `cid:` reference, not by order).
/// Whether message `m` has no HTML body (JMAP then lists its text/plain part as htmlBody).
/// A draft with no body at all (an empty or missing htmlBody) counts as plain.
pub fn is_plain_draft(m: &Value) -> bool {
    m["htmlBody"].as_array().is_none_or(|parts|
        parts.iter().filter(|p| crate::jmap::is_text_body_part(p))
            .all(|p| p["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("text/plain"))))
}

/// Whether the composer can open draft `m`: a plain one, or an HTML one the composer itself made
/// from a reply (its quote is the blockquote `rte::html::export` writes: the composer takes it
/// out of the text, and the text it shows is the rest).
pub fn composer_draft(m: &Value) -> bool {
    let rich = crate::jmap::rich_draft_attachments(m).is_some() || configured_editor_mode();
    let _mode = RichEditorScope::for_mode(rich);
    composer_draft_with_editor(m, rich)
}

pub(crate) fn rich_editor_enabled() -> bool {
    EDITOR_MODE.with(|flag| flag.get()).or_else(|| RECOVERY_MODE.with(|flag| flag.get()))
        .unwrap_or_else(configured_editor_mode)
}

/// The preference for a new composer or a reader, outside an active recovery.
pub(crate) fn configured_editor_mode() -> bool {
    if let Some(value) = EDITOR_MODE.with(|flag| flag.get()) { return value; }
    rich_by_default(std::env::var("MDMAIL_RICH_COMPOSE").ok().as_deref(),
        crate::settings::bool_pref("plainTextMode", false))
}

/// The rich editor is the default, as in Bulwark (isHTML = !plainTextMode): "Plain text only"
/// turns it off. `MDMAIL_RICH_COMPOSE=0` (or `1`) still forces the mode for testing.
pub(crate) fn rich_by_default(env: Option<&str>, plain_text_mode: bool) -> bool {
    match env { Some("1") => true, Some("0") => false, _ => !plain_text_mode }
}

thread_local! {
    static EDITOR_MODE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static RECOVERY_MODE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

pub(crate) struct RichEditorScope(Option<bool>);

impl RichEditorScope {
    pub(crate) fn for_mode(rich: bool) -> Self { Self(EDITOR_MODE.with(|flag| flag.replace(Some(rich)))) }

    #[cfg(test)]
    pub(crate) fn enabled() -> Self { Self::for_mode(true) }
}

impl Drop for RichEditorScope {
    fn drop(&mut self) { EDITOR_MODE.with(|flag| flag.set(self.0)); }
}
pub(crate) fn composer_draft_with_editor(m: &Value, rich: bool) -> bool {
    if !rich { return legacy_composer_draft(m); }
    if crate::reader::displayed_truncated(m) { return false; }
    if is_plain_draft(m) { return true; }
    let html = cid_html(m);
    let cids = rte::html::image_cids(&html);
    let parts = inline_parts(m, &html);
    if cids.iter().any(|cid| !parts.iter().any(|(id, a)| id == cid && !a.blob_id.is_empty()
        && (a.mime.starts_with("image/") || (a.mime.eq_ignore_ascii_case("application/octet-stream")
            && (m["__cidImageMime"][cid].is_string() || raster_filename(&a.name)))))) {
        return false;
    }
    let doc = Doc { blocks: rte::html::import_with_quotes(&rte::html::clean_draft_html(&html)) };
    let retained = retained_inline_of(&doc, &parts);
    let mut seen = std::collections::HashSet::new();
    if parts.iter().any(|(cid, part)| part.blob_id.is_empty() || !seen.insert(cid.as_str())
        || !(retained.iter().any(|(id, _)| id == cid) || owns_inline_image(&doc, cid)))
        || body_link_cids(&doc).any(|cid| !seen.contains(cid.as_ref()))
        || doc.blocks.iter().any(|block| matches!(&block.kind, Kind::Quoted { html, .. }
            if rte::html::cid_references(html).iter().any(|cid| !seen.contains(cid.as_str())))) {
        return false;
    }
    // Accept the text formatting this writer can round-trip. Raw HTML equality also catches
    // unsupported tags, styles, and protected material hidden by the import or sanitizer.
    if rte::model::rich_compose_supported(&doc) && (rte::html::export(&doc) == html.trim()
        || rte::html::restore_draft_whitespace(&html, &crate::body_text(m).1, &doc).is_some()) {
        return true;
    }
    let plain = |b: &Block| b.kind == Kind::Para && b.align == rte::model::Align::Left
        && b.runs.iter().all(|run| run.marks.is_plain());
    // Historical mdmail reply drafts keep their original quote island intact. The exact
    // exporter wrapper and plain text around it are required, including when the quote has CIDs.
    if rte::html::plain_quote_draft(&html)
        && doc.blocks.iter().any(|b| matches!(b.kind, Kind::Quoted { .. }))
        && doc.blocks.iter().all(|b| plain(b) || matches!(b.kind, Kind::Quoted { .. })) {
        return true;
    }
    if parts.is_empty() || !rte::html::plain_image_draft(&html) { return false; }
    doc.blocks.iter().all(|b| plain(b) || matches!(&b.kind, Kind::Image(i)
        if i.cid.as_ref().is_some_and(|cid| parts.iter().any(|(id, _)| id == cid))))
        && cids.iter().all(|cid| owns_inline_image(&doc, cid))
}

fn legacy_composer_draft(m: &Value) -> bool {
    if crate::reader::displayed_truncated(m) { return false; }
    if is_plain_draft(m) { return true; }
    let html = cid_html(m);
    let cids = rte::html::image_cids(&html);
    let parts = inline_parts(m, &html);
    if cids.iter().any(|cid| !parts.iter().any(|(id, a)| id == cid && !a.blob_id.is_empty()
        && (a.mime.starts_with("image/") || (a.mime.eq_ignore_ascii_case("application/octet-stream")
            && (m["__cidImageMime"][cid].is_string() || raster_filename(&a.name)))))) {
        return false;
    }
    let blocks = rte::html::import_with_quotes(&rte::html::clean_draft_html(&html));
    let plain = |b: &Block| b.kind == Kind::Para && b.align == rte::model::Align::Left
        && b.runs.iter().all(|run| run.marks.is_plain());
    // Historical mdmail reply drafts keep their original quote island intact. The exact
    // exporter wrapper and plain text around it are required, including when the quote has CIDs.
    if rte::html::plain_quote_draft(&html)
        && blocks.iter().any(|b| matches!(b.kind, Kind::Quoted { .. }))
        && blocks.iter().all(|b| plain(b) || matches!(b.kind, Kind::Quoted { .. })) {
        return true;
    }
    if parts.is_empty() || !rte::html::plain_image_draft(&html) { return false; }
    blocks.iter().all(|b| plain(b) || matches!(&b.kind, Kind::Image(i)
        if i.cid.as_ref().is_some_and(|cid| parts.iter().any(|(id, _)| id == cid))))
        && cids.iter().all(|cid| blocks.iter().any(|b| matches!(&b.kind, Kind::Image(i) if i.cid.as_ref() == Some(cid))))
}

fn draft_body(m: &Value) -> DraftBody {
    // a plain-text draft: JMAP lists its text/plain part as the HTML body too; read as HTML its
    // line breaks would be lost
    let plain_only = is_plain_draft(m);
    let html = if plain_only { String::new() } else { cid_html(m) };
    let html = if html.trim().is_empty() && !plain_only { crate::body_text(m).0 } else { html };
    let sources = inline_sources(m, &html);
    let attachments = message_files(m).into_iter()
        .filter(|part| !sources.iter().any(|(_, selected)| std::ptr::eq(*part, *selected)))
        .map(|part| source_attachment(part, "attachment")).collect();
    let inline = sources.into_iter().map(|(cid, part)| (cid, source_attachment(part, "image"))).collect();
    DraftBody { html, inline, attachments }
}

fn draft_text_origins(m: &Value, text: &str) -> Vec<rte::model::OriginSpan> {
    let name = rte::origin::DRAFT_HEADER;
    let header = m[format!("header:{name}:asText")].as_str().map(str::to_owned)
        .or_else(|| m["headers"].as_array().and_then(|headers| crate::reader::header(headers, name)));
    if let Some(spans) = header.and_then(|header| rte::origin::read_draft_header(&header, text)) { return spans; }
    // Older plain forwards have no provenance header. Recognize mdmail's generated
    // envelope so the original source does not acquire authored placeholders on reopen.
    let envelope: Vec<_> = rte::origin::line_spans(text).collect();
    envelope.windows(4).find_map(|lines| {
        let line = |i: usize| &text[lines[i].clone()];
        (line(0) == "---------- Forwarded message ----------" && line(1).starts_with("From: ")
            && line(2).starts_with("Date: ") && line(3).starts_with("Subject: "))
            .then(|| vec![rte::origin::imported(lines[0].start..text.len())])
    }).unwrap_or_default()
}

fn remember_saved_bodies(m: &Value, html: String, inline: Vec<(String, Attachment)>, origins: Vec<rte::model::OriginSpan>) {
    rte::with(|editor| {
        let saved = SavedBodies {
            text: saved_plain_part(m),
            html: (!html.is_empty()).then_some(html),
            inline,
            origins,
            text_at_open: rte::html::to_text(&editor.doc),
            html_at_open: rte::html::export(&editor.doc),
        };
        ST.with(|s| s.borrow_mut().saved_bodies = Some(std::sync::Arc::new(saved)));
    });
}

fn project_draft_images(doc: &mut Doc) {
    for block in &mut doc.blocks {
        if let Kind::Quoted { text, .. } = &block.kind {
            if let Some(spans) = &mut block.quote_origins { rte::origin::detach_images(spans); }
            else { block.quote_origins = Some(rte::origin::imported_with_images(text, Vec::new())); }
            continue;
        }
        let Kind::Image(img) = &block.kind else { continue };
        let label = if img.alt.is_empty() { if img.name.is_empty() { "image" } else { &img.name } } else { &img.alt };
        let signature = block.signature;
        *block = Block::with_text(Kind::Para, &format!("[{label}]"), rte::model::Marks {
            origin: rte::model::TextOrigin::Imported, ..Default::default()
        });
        block.signature = signature;
    }
}

fn owns_inline_image(doc: &Doc, cid: &str) -> bool {
    doc.blocks.iter().any(|b| matches!(&b.kind, Kind::Image(i) if i.cid.as_deref() == Some(cid)))
}

fn body_link_cids(doc: &Doc) -> impl Iterator<Item = std::borrow::Cow<'_, str>> {
    doc.blocks.iter().flat_map(|b| &b.runs).filter_map(|run| rte::html::cid_url(run.marks.link.as_deref()?))
}

fn body_image_cids(doc: &Doc) -> impl Iterator<Item = &str> {
    doc.blocks.iter().flat_map(|block| {
        block.runs.iter().filter_map(|run| match &run.marks.origin {
            rte::model::TextOrigin::Image(Some(cid)) => Some(cid.as_str()),
            _ => None,
        }).chain(rte::origin::image_cids(block.quote_origins.as_deref().unwrap_or_default()))
    })
}

/// Keep MIME parts referenced by a body link or a quoted original, even if an editor
/// image also uses the part. The outgoing builder deduplicates the referenced parts.
fn retained_inline_of(doc: &Doc, inline: &[(String, Attachment)]) -> Vec<(String, Attachment)> {
    if inline.is_empty() { return Vec::new(); }
    let quoted: std::collections::HashSet<_> = doc.blocks.iter().filter_map(|b| {
        let Kind::Quoted { html, .. } = &b.kind else { return None; };
        Some(rte::html::cid_references(html))
    }).flatten().collect();
    let linked: std::collections::HashSet<_> = body_link_cids(doc)
        .chain(body_image_cids(doc).map(std::borrow::Cow::Borrowed)).collect();
    inline.iter().filter(|(cid, _)| quoted.contains(cid) || linked.contains(cid.as_str())).cloned().collect()
}

fn quoted_inline_of(doc: &Doc, inline: &[(String, Attachment)]) -> Vec<(String, Attachment)> {
    let is_image = |cid: &str| doc.blocks.iter().any(|b| matches!(&b.kind, Kind::Image(i) if i.cid.as_deref() == Some(cid)));
    let nodes: std::collections::HashSet<_> = body_image_cids(doc).collect();
    inline.iter().filter(|(cid, _)| !is_image(cid) && (nodes.contains(cid.as_str()) || doc.blocks.iter().any(|b| matches!(&b.kind,
        Kind::Quoted { html, .. } if rte::html::cid_references(html).contains(cid))))).cloned().collect()
}

/// The inline images a message goes out with: those of the editor that have an uploaded blob, then
/// the kept inline parts of a quoted original. Images still uploading have no blob and are left out.
fn outgoing_inline(images: Vec<(String, Option<String>, String, String, usize)>, quoted: &[(String, Attachment)]) -> Vec<(String, Attachment)> {
    let uploaded = images.into_iter().filter_map(|(cid, blob, mime, name, size)|
        Some((cid, Attachment { blob_id: blob?, name, mime, size })));
    crate::jmap::unique_inline(uploaded.chain(quoted.iter().cloned()))
}

/// Importance takes precedence when a producer sets both headers (Outlook and mdmail).
pub fn draft_priority(m: &Value) -> i8 {
    let headers = m["headers"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    match crate::reader::header(headers, "Importance").as_deref().map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("high") => return 1,
        Some("low") => return -1,
        Some("normal") => return 0,
        _ => {}
    }
    let p = crate::reader::header(headers, "X-Priority");
    match p.as_deref().map(str::trim).and_then(|v| v.as_bytes().first()) {
        Some(b'1' | b'2') => 1,
        Some(b'4' | b'5') => -1,
        _ => 0,
    }
}

/// Re-open a saved draft for editing: resets the composer and puts the draft into it. Returns the
/// fields and the inline images whose bytes are still to be downloaded for display
/// (`rte::set_image_bytes`).
pub fn start_draft(m: &Value) -> (Opening, Vec<(String, Attachment)>) {
    reset();
    // A saved reply may only carry the addresses retained in the draft.
    if m["inReplyTo"][0].is_string() { remember_participants(m); }
    let rich_attachments = crate::jmap::rich_draft_attachments(m);
    pin_editor_mode(rich_attachments.is_some() || configured_editor_mode());
    let _mode = rich_attachments.as_ref().map(|_| RichEditorScope::for_mode(true));
    ST.with(|s| s.borrow_mut().signature = AutomaticSignature::Preserve);
    let from = &m["from"][0];
    let draft_from = from["email"].as_str().map(|e| (from["name"].as_str().unwrap_or("").to_string(), e.to_string()));
    let join = |k: &str| m[k].as_array().map(|a| a.iter().map(|x| {
        let (n, e) = (x["name"].as_str().unwrap_or(""), x["email"].as_str().unwrap_or(""));
        format_recipient(n, e)
    }).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let o = Opening {
        to: join("to"), cc: join("cc"), bcc: join("bcc"),
        subject: m["subject"].as_str().unwrap_or("").to_string(),
        reply: ReplyFrom { draft_from, ..Default::default() },
    };
    let plan = draft_body(m);
    let saved_plain = saved_plain_part(m);
    let text = rte::quote::clean(&saved_plain.clone().unwrap_or_else(|| text_of(m)));
    let mut origins = draft_text_origins(m, &text);
    let plain = plain_text_only();
    let plain_body = plan.html.trim().is_empty() || (plain && saved_plain.is_some());
    if plain_body || plain { rte::origin::detach_images(&mut origins); }
    let blocks = if plain_body { rte::html::import_text(&text) } else { rte::html::import_with_quotes(&rte::html::clean_draft_html(&plan.html)) };
    let mut doc = Doc { blocks };
    if rich_editor_enabled() && !plain_body {
        if let Some(restored) = rte::html::restore_draft_whitespace(&plan.html, &crate::body_text(m).1, &doc) {
            doc = restored;
        }
    }
    if !origins.is_empty() { rte::origin::restore_saved(&mut doc, &text, &origins); }
    let header = crate::jmap::SIGNATURE_HEADER;
    let direct = m[format!("header:{header}:asText")].as_str().map(str::to_owned);
    let value = direct.or_else(|| crate::reader::header(m["headers"].as_array()?, header));
    if let Some((start, end)) = value.as_deref().and_then(|v| v.trim().split_once('-')) {
        if let (Ok(start), Ok(end)) = (start.parse(), end.parse()) {
            rte::html::restore_signature_lines(&mut doc, (start, end));
            if let Some((_, sender)) = &o.reply.draft_from {
                ST.with(|s| s.borrow_mut().signature = AutomaticSignature::Saved(sender.clone()));
            }
        }
    }
    let retained = if plain {
        project_draft_images(&mut doc);
        Vec::new()
    } else { bind_inline(&mut doc, &plan.inline) };
    // Only editor images need a preview download.
    let fetch = plan.inline.iter().filter(|(cid, _)| {
        if plain { false }
        else if rich_editor_enabled() { owns_inline_image(&doc, cid) }
        else { !retained.iter().any(|(id, _)| id == cid) }
    }).cloned().collect();
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.attachments = plan.attachments;
        s.quoted_inline = retained;
        if plain { s.detach_inline_parts(plan.inline.clone()); }
        if let Some(cids) = rich_attachments {
            s.forward_cid_attachments.extend(cids);
            s.add_forward_attachment_rows();
        }
        s.saved_attachment_count = s.attachments.len();
        s.reopened = true;
        s.draft_id = m["id"].as_str().map(String::from);
        s.draft_account = m["__draftAccount"].as_str().map(String::from);
        s.in_reply_to = m["inReplyTo"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        s.references = m["references"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    });
    let mut html = plan.html;
    if !plain && rich_editor_enabled() && rte::html::plain_image_draft(&html) {
        use rte::model::ImageSize;
        let mut migrated = false;
        for block in &mut doc.blocks {
            if let Kind::Image(image) = &mut block.kind {
                if image.blob_id.is_some() && ImageSize::from_width(image.width).is_none() {
                    image.width = ImageSize::Medium.width();
                    image.height = 0;
                    migrated = true;
                }
            }
        }
        if migrated { html = rte::html::export(&doc); }
    }
    commit_rich_document(doc);
    sync_attachment_tray(plain_text_only());
    remember_saved_bodies(m, html, plan.inline, origins);
    (o, fetch)
}

/// "Edit as new" on a sent message (Bulwark 1.22.2 composerDataForEditAsNew, #1781): a new
/// message filled in as `m` went out (From, recipients, subject, body, attachments). It is neither
/// the sent message, which must stay as it is (no draft id), nor a reply to it (no In-Reply-To or
/// References). Its attachments are still the sent message's parts (same account: no copy).
pub fn start_as_new(m: &Value) -> Opening {
    let o = start_copy(m, false);
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.draft_account = None;
        s.reopened = false;
        s.saved_attachment_count = 0;
        s.in_reply_to.clear();
        s.references.clear();
        s.answering = None;
        s.forwarding = false;
        s.kind_new = true;
        s.saved_bodies = None;
    });
    o
}

pub(crate) fn start_editable_copy(m: &Value) -> Opening {
    let opening = start_copy(m, true);
    ST.with(|s| s.borrow_mut().editable_copy = true);
    opening
}

fn start_copy(m: &Value, preserve_alternatives: bool) -> Opening {
    let plain_copy = !composer_draft(m);
    let (o, _) = start_draft(m);
    if plain_copy {
        let plan = draft_body(m);
        let saved_plain = saved_plain_part(m).map(|text| rte::quote::clean(&text));
        let text = if preserve_alternatives && saved_plain.is_some() && !plain_text_only() && !plan.html.is_empty() {
            rte::html::html_text_for_copy(&rte::html::clean_quoted_html(&plan.html))
        } else {
            saved_plain.clone().unwrap_or_else(|| text_alternative(m, rte::html::html_text_for_copy))
        };
        let text = rte::quote::clean(&text);
        let visible_origins = rte::origin::imported_with_images(&text, Vec::new());
        commit_rich_document(rte::origin::plain_doc(&text, &visible_origins));
        ST.with(|s| {
            let mut s = s.borrow_mut();
            s.attachments = plan.attachments;
            s.quoted_inline.clear();
            s.forward_cid_attachments.clear();
            s.promoted_links.clear();
            s.linked_parts.clear();
            s.detached_inline.clear();
            if plain_text_only_for(&s) { s.detach_inline_parts(plan.inline.clone()); }
            else {
                for (cid, part) in &plan.inline {
                    let index = s.attachments.len();
                    s.promoted_links.push((cid.clone(), index));
                    s.attachments.push(part.clone());
                }
            }
        });
        let plain_origins = rte::origin::imported_with_images(saved_plain.as_deref().unwrap_or(&text), Vec::new());
        remember_saved_bodies(m, plan.html, plan.inline, plain_origins);
    }
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.draft_id = None;
        s.saved_attachment_count = s.attachments.len();
    });
    o
}

fn plain_text_only_for(state: &State) -> bool {
    state.plain_text_at_open.unwrap_or_else(|| crate::settings::bool_pref("plainTextMode", false))
}

/// The composer opened a saved or recovered draft.
pub fn reopened() -> bool { ST.with(|s| s.borrow().reopened) }

pub(crate) fn uses_reopened_editor() -> bool {
    ST.with(|s| { let s = s.borrow(); s.reopened && !s.editable_copy })
}

pub(crate) fn draft_has_retained_inline(doc: &Doc) -> bool {
    ST.with(|s| s.borrow().requires_inline(doc))
}

pub(crate) fn keeps_saved_html() -> bool {
    ST.with(|s| {
        let state = s.borrow();
        state.saved_bodies.as_ref().is_some_and(|saved| saved.html.is_some()
            && (rich_editor_enabled() || rte::with(|editor| {
                let body = state.message_body(&editor.doc);
                saved.unchanged(&rte::html::to_text(&body), &rte::html::export(&body))
            })))
    })
}

pub(crate) fn has_linked_files() -> bool {
    ST.with(|s| !s.borrow().linked_parts.is_empty())
}

/// Move an attached file between a link and its attachment row as its uses change.
/// Explicitly removed parts stay removed even when the link is restored by Undo.
pub(crate) fn commit_rich_document(doc: Doc) {
    if rich_editor_enabled() {
        ST.with(|state| {
            let mut s = state.borrow_mut();
            if s.quoted_inline.is_empty() { return; }
            for cid in body_link_cids(&doc) {
                if s.detached_inline.contains(cid.as_ref()) { continue; }
                if !s.linked_parts.iter().any(|id| id == cid.as_ref()) && s.quoted_inline.iter().any(|(id, _)| id == cid.as_ref()) {
                    s.linked_parts.push(cid.into_owned());
                }
            }
            let retained = retained_inline_of(&doc, &s.quoted_inline);
            for cid in s.linked_parts.clone() {
                let used = retained.iter().any(|(id, _)| *id == cid) || owns_inline_image(&doc, &cid);
                let promoted = s.promoted_links.iter().position(|(id, _)| *id == cid);
                let display = (!used || s.forward_cid_attachments.contains(&cid)) && !s.removed_link_parts.contains_key(&cid);
                match (display, promoted) {
                    (false, Some(i)) => {
                        let (_, row) = s.promoted_links.remove(i);
                        remove_attachment_row(&mut s, row);
                    }
                    (true, None) => {
                        if let Some((_, part)) = s.quoted_inline.iter().find(|(id, _)| *id == cid).cloned() {
                            let row = s.attachments.len();
                            s.attachments.push(part);
                            s.promoted_links.push((cid, row));
                        }
                    }
                    _ => {}
                }
            }
        });
    }
    rte::set_doc(doc);
}

/// Bind the image blocks in an imported draft or recovery entry to its stored MIME parts.
pub fn bind_inline(doc: &mut Doc, inline: &[(String, Attachment)]) -> Vec<(String, Attachment)> {
    for block in &mut doc.blocks {
        let Kind::Image(image) = &mut block.kind else { continue };
        let Some((_, part)) = inline.iter().find(|(cid, _)| image.cid.as_ref() == Some(cid)) else { continue };
        image.blob_id = Some(part.blob_id.clone());
        image.mime = part.mime.clone();
        image.name = part.name.clone();
        image.size = part.size;
    }
    if rich_editor_enabled() { retained_inline_of(doc, inline) } else { quoted_inline_of(doc, inline) }
}

/// The message the composer would send (or save) now.
/// The assistant opened its revision of draft `id`: this composer's saves and its send replace
/// that draft, Discard leaves it. A new message keeps the draft's threading.
pub(crate) fn assistant_revision(id: &str, in_reply_to: Vec<String>, references: Vec<String>) {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.assistant_replaces = Some(id.to_owned());
        if s.in_reply_to.is_empty() { s.in_reply_to = in_reply_to; s.references = references; }
    });
}

/// The assistant reopened its revision of a draft with `start_draft`: the draft becomes the one
/// this composer replaces, not its own (Discard leaves it).
pub(crate) fn assistant_take_over() {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(id) = s.draft_id.take() { s.assistant_replaces = Some(id); }
    });
}

/// Keep the body's signature as it is: the identity's signature is not added again.
pub(crate) fn preserve_signature() { ST.with(|s| s.borrow_mut().signature = AutomaticSignature::Preserve); }

/// The draft an open assistant revision replaces, until a save of this composer stored its own.
pub(crate) fn assistant_replaces() -> Option<String> { ST.with(|s| s.borrow().assistant_replaces.clone()) }

/// The attachments this composer has now (a forward's carried ones included).
pub(crate) fn attachments_now() -> Vec<Attachment> { ST.with(|s| s.borrow().attachments.clone()) }

pub(crate) fn assistant_origins(origins: Vec<crate::assistant::tools::mail::MessageId>) {
    ST.with(|s| s.borrow_mut().assistant_origins = origins);
}

pub fn outgoing(f: &Fields) -> Outgoing {
    rte::with(|editor| outgoing_for_body(f, &editor.doc))
}

fn outgoing_for_body(f: &Fields, doc: &Doc) -> Outgoing {
    ST.with(|s| {
        let s = s.borrow();
        let from = usize::try_from(f.from_index).ok().and_then(|i| s.identities.get(i)).cloned().unwrap_or_default();
        let from_email = from.rsplit_once('<').map(|(_, e)| e.trim_end_matches('>').to_string()).unwrap_or(from);
        let BodyProjection { text, html, inline: current, origins: body_origins } = s.project_body(doc, f.plain);
        let inline = if html.is_none() { &[][..] } else { current.as_slice() };
        let attachments = s.outgoing_attachments(inline, &current);
        let (missing_attachments, missing_files) = s.missing_attachments(f.missing_attachments.as_deref(), &f.missing_files, inline);
        Outgoing {
            operation_scope: None,
            rich_compose: Some(rich_editor_enabled()),
            forward_cid_attachments: s.inline_attachment_rows(inline),
            body_origins,
            mail_account: s.draft_account.clone(),
            from: from_email,
            // contact groups go out as their members, IDN domains in ASCII form
            to: crate::recipients::expand_for_send(&f.to),
            cc: crate::recipients::expand_for_send(&f.cc),
            bcc: crate::recipients::expand_for_send(&f.bcc),
            subject: f.subject.clone(),
            text,
            inline: if html.is_none() { Vec::new() } else { current },
            html,
            // the quote's own images go with it only while the quote is in the message
            attachments,
            in_reply_to: s.in_reply_to.clone(),
            references: s.references.clone(),
            answering: s.answering.clone(),
            forwarding: s.forwarding,
            replaces_draft: s.draft_id.clone().or_else(|| s.assistant_replaces.clone()),
            identity_id: usize::try_from(f.from_index).ok().and_then(|i| s.identity_ids.get(i)).cloned().filter(|x| !x.is_empty()),
            missing_attachments,
            missing_files,
            draft_signature: rte::html::signature_lines(doc),
            reviewed_blobs: false,
            assistant_revision: s.draft_id.is_none() && s.assistant_replaces.is_some(),
            hold_seconds: 0,
            send_at: None,
            scheduled_filing: None,
            read_receipt: f.read_receipt,
            request_dsn: f.request_dsn,
            priority: f.priority.clamp(-1, 1),
            classification: f.classification,
            // the composer's tag menu lists the sidebar's tags, in that order
            keywords: f.tag_ids.iter().zip(&f.tag_on).filter(|(_, on)| **on).map(|(id, _)| format!("$label:{id}"))
                .collect(),
            assistant_origins: s.assistant_origins.clone(),
            from_override: (f.from_custom && f.from_email.contains('@'))
                .then(|| (f.from_name.trim().to_string(), f.from_email.trim().to_string())),
            // a typed sender replaces the tag (Bulwark: the helper is hidden with the override)
            sub_address: if f.from_custom { None } else {
                s.recovered_sub_address.clone().or_else(|| {
                    if s.sub_tag.is_empty() { return None; }
                    let base = s.identities.get(f.from_index as usize).cloned().unwrap_or_default();
                    let base = base.rsplit_once('<').map(|(_, e)| e.trim_end_matches('>').trim().to_string()).unwrap_or(base);
                    Some(crate::identities::generate_sub_address(&base, &s.sub_tag, &crate::identities::delimiter()))
                }).filter(|a| a.contains('@'))
            },
        }
    })
}

/// A cheap fingerprint of the composer (editor version and the fields), to notice changes.
pub fn cheap_key(f: &Fields) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    rte::with(|e| e.version).hash(&mut h);
    (&f.to, &f.cc, &f.bcc, &f.subject).hash(&mut h);
    (f.from_index, f.plain, f.read_receipt, f.request_dsn, f.priority, f.classification).hash(&mut h);
    (f.from_custom, &f.from_name, &f.from_email).hash(&mut h);
    ST.with(|s| { let s = s.borrow(); (&s.sub_tag, &s.recovered_sub_address).hash(&mut h); });
    (&f.tag_on, &f.missing_attachments, &f.missing_files).hash(&mut h);
    ST.with(|s| {
        let s = s.borrow();
        for attachment in &s.attachments { (&attachment.name, &attachment.mime, attachment.size, &attachment.blob_id).hash(&mut h); }
        for (cid, attachment) in &s.quoted_inline { (cid, &attachment.blob_id).hash(&mut h); }
    });
    h.finish()
}

/// What a draft would hold, hashed (Bulwark compares this before each autosave).
/// Part blob IDs distinguish different bytes with the same attachment metadata.
pub fn content_key(f: &Fields) -> u64 {
    use std::hash::{Hash, Hasher};
    let o = outgoing(f);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&o.from, &o.to, &o.cc, &o.bcc, &o.subject, o.html.as_ref().unwrap_or(&o.text)).hash(&mut h);
    (&o.from_override, &o.sub_address, &o.identity_id).hash(&mut h);
    for attachment in &o.attachments { (&attachment.name, &attachment.mime, attachment.size, &attachment.blob_id).hash(&mut h); }
    for (cid, attachment) in &o.inline { (cid, &attachment.blob_id).hash(&mut h); }
    o.body_origins.hash(&mut h);
    if o.rich_compose == Some(true) {
        for (_, attachment) in &o.inline { (&attachment.name, &attachment.mime, attachment.size).hash(&mut h); }
        o.forward_cid_attachments.hash(&mut h);
    }
    (&o.keywords, (o.read_receipt, o.request_dsn), o.priority, o.classification, &o.missing_attachments, &o.missing_files, o.draft_signature).hash(&mut h);
    h.finish()
}

/// What a draft opened again says when its answered message's attachments were not copied in.
pub const MISSING_AGAIN: &str = "the attachments of the message this answers were not copied into this account when it was written";

fn missing_header(m: &Value) -> Option<&str> {
    m[format!("header:{}:asText", crate::jmap::MISSING_HEADER)].as_str()
        .or_else(|| m["headers"].as_array()?.iter()
            .find(|h| h["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(crate::jmap::MISSING_HEADER)))?["value"].as_str())
        .map(str::trim).filter(|value| !value.is_empty())
}

pub fn missing_files(m: &Value) -> Vec<(String, usize)> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    let Some(encoded) = missing_header(m).and_then(|header| header.strip_prefix("v1:")) else { return Vec::new(); };
    let encoded: String = encoded.split_ascii_whitespace().collect();
    URL_SAFE_NO_PAD.decode(encoded).ok()
        .and_then(|json| serde_json::from_slice(&json).ok()).unwrap_or_default()
}

/// The draft's missing-file warning. Older markers carry only a generic warning.
pub fn missing_mark(m: &Value) -> Option<String> {
    missing_header(m)?;
    Some(crate::recovery::attachment_warning(&missing_files(m)).unwrap_or_else(|| MISSING_AGAIN.into()))
}

/// Upload files to attach (picked or dropped), retaining each successful file and reporting
/// each failure. Add the successful files with `add_attachments`.
pub fn upload_files(c: &Client, files: Vec<std::path::PathBuf>) -> (Vec<Attachment>, Option<String>) {
    let limit = c.max_upload();
    attachments_from_paths(files, |path, mime| {
        use std::io::Read;
        let (file, meta) = crate::local_file::open(path).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        if meta.len() > limit as u64 { return Err(ATTACHMENT_TOO_LARGE.into()); }
        file.take((limit as u64).saturating_add(1)).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        if bytes.len() > limit { return Err(ATTACHMENT_TOO_LARGE.into()); }
        c.upload(bytes, mime)
    })
}

const ATTACHMENT_TOO_LARGE: &str = "larger than the server allows";

pub(crate) fn demo_attachments(files: Vec<std::path::PathBuf>) -> (Vec<Attachment>, Option<String>) {
    attachments_from_paths(files, |path, _| {
        let size = crate::local_file::metadata(path).map_err(|e| e.to_string())?.len();
        if size > crate::jmap::DEFAULT_MAX_UPLOAD as u64 { return Err(ATTACHMENT_TOO_LARGE.into()); }
        Ok(("demo".into(), size as usize))
    })
}

fn attachments_from_paths(
    files: Vec<std::path::PathBuf>,
    mut attach: impl FnMut(&std::path::Path, &str) -> Result<(String, usize), String>,
) -> (Vec<Attachment>, Option<String>) {
    let mut added = Vec::new();
    let mut failed = Vec::new();
    for path in files {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
        let mime = mime_for(&name);
        match attach(&path, mime) {
            Ok((blob_id, size)) => added.push(Attachment { blob_id, name, mime: mime.into(), size }),
            Err(e) => failed.push(format!("{name} ({e})")),
        }
    }
    (added, (!failed.is_empty()).then(|| failed.join(", ")))
}

pub fn add_attachments(v: Vec<Attachment>) { ST.with(|s| s.borrow_mut().add_attachments(v)); }

pub fn confirm_saved_attachments() {
    ST.with(|s| { let mut s = s.borrow_mut(); s.saved_attachment_count = s.attachments.len(); });
}

/// The answered message's parts that are blobs of its own account: the attachments a forward
/// carries and the inline pictures of the quote. Taken out of the composer (they are put back by
/// [`put_carried`] once they are blobs of the account that sends).
pub fn take_carried() -> (Vec<Attachment>, Vec<(String, Attachment)>) {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        // A forwarded CID attachment is one source part. Copy it once, with
        // the other CID parts, and re-create its attachment row on return.
        let mut rows: Vec<_> = s.promoted_links.iter().filter_map(|(cid, row)| {
            s.forward_cid_attachments.contains(cid).then_some(*row)
        }).collect();
        rows.sort_unstable();
        for row in rows.into_iter().rev() {
            s.promoted_links.retain(|(_, i)| *i != row);
            remove_attachment_row(&mut s, row);
        }
        s.saved_attachment_count = 0;
        (std::mem::take(&mut s.attachments), std::mem::take(&mut s.quoted_inline))
    })
}

/// Parts of [`take_carried`] back in the composer, as blobs of the account that sends.
pub fn put_carried(atts: Vec<Attachment>, inline: Vec<(String, Attachment)>) {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.attachments.extend(atts);
        s.quoted_inline.extend(inline);
        s.add_forward_attachment_rows();
    })
}

/// The answered message is another account's (a unified row of another login or a shared
/// account): sending marks nothing here as answered or forwarded (its id here is another message).
pub fn not_answering() { ST.with(|s| s.borrow_mut().answering = None); }

/// The message the open composer answers (a reply or forward), if any.
pub fn answering() -> Option<String> { ST.with(|s| s.borrow().answering.clone()) }

/// The In-Reply-To a reopened draft answers, when it does not yet know its original: what to
/// look up (`Client::answered_original`) so that sending it marks and files that original.
pub fn unresolved_reply() -> Option<String> {
    ST.with(|s| { let s = s.borrow(); (s.answering.is_none() && s.reopened).then(|| s.in_reply_to.first().cloned()).flatten() })
}

/// The lookup of `in_reply_to` found `original`: the composer, if it still replies to that
/// message (a save in between gives the draft a new id, so the reply's In-Reply-To says which)
/// and still answers nothing, now answers it.
/// `draft_account`: the draft's account the lookup ran in, which the composer must still hold.
pub fn restore_answering(in_reply_to: &str, draft_account: Option<&str>, original: String) {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        if s.answering.is_none() && s.reopened && s.in_reply_to.first().map(String::as_str) == Some(in_reply_to)
            && s.draft_account.as_deref() == draft_account {
            s.answering = Some(original);
        }
    });
    sync_attachment_tray(plain_text_only());
}

/// Refresh ordinary rows for inline files when the composer projects the body as plain text.
pub(crate) fn sync_attachment_tray(plain: bool) {
    rte::with(|editor| ST.with(|state| state.borrow_mut().sync_plain_tray(&editor.doc, plain)));
}

/// The composer's attachments as (name, size as shown, type badge).
pub fn attachment_rows() -> Vec<(String, String, String)> {
    ST.with(|s| s.borrow().attachments.iter().map(|a| (a.name.clone(), crate::human_size(a.size as u64), file_badge(&a.name))).collect())
}

/// The name of composer attachment `i`.
pub fn attachment_name(i: usize) -> Option<String> {
    ST.with(|s| s.borrow().attachments.get(i).map(|a| a.name.clone()))
}

/// Rename composer attachment `i` (Bulwark renameAttachment): the new name goes out with the
/// message and into the draft; the content and its type stay as they are.
pub fn rename_attachment(i: usize, name: &str) {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(a) = s.attachments.get_mut(i) { a.name = name.to_string(); }
        if let Some(cid) = s.promoted_links.iter().find(|(_, row)| *row == i).map(|(id, _)| id.clone()) {
            if let Some((_, part)) = s.quoted_inline.iter_mut().find(|(id, _)| *id == cid) { part.name = name.into(); }
        }
    });
}

fn remove_attachment_row(s: &mut State, row: usize) {
    s.attachments.remove(row);
    if row < s.saved_attachment_count { s.saved_attachment_count -= 1; }
    for (_, i) in &mut s.promoted_links { if *i > row { *i -= 1; } }
}

pub fn remove_attachment(i: usize) {
    let plain = plain_text_only();
    ST.with(|s| {
        let mut s = s.borrow_mut();
        if i < s.attachments.len() {
            if let Some(n) = s.promoted_links.iter().position(|(_, row)| *row == i) {
                let (cid, _) = s.promoted_links.remove(n);
                let part = s.attachments[i].clone();
                s.removed_link_parts.insert(cid, part);
            }
            if plain {
                let removed = (i, s.attachments[i].clone(), i < s.saved_attachment_count);
                s.removed_files.push(removed);
            }
            remove_attachment_row(&mut s, i);
        }
    });
}

pub(crate) fn undo_attachment_removal() -> bool {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        let Some((index, file, saved)) = s.removed_files.pop() else { return false };
        let index = if saved { index.min(s.saved_attachment_count) } else { index.min(s.attachments.len()) };
        s.attachments.insert(index, file);
        if saved { s.saved_attachment_count += 1; }
        for (_, row) in &mut s.promoted_links { if *row >= index { *row += 1; } }
        true
    })
}

fn raster_filename(name: &str) -> bool {
    matches!(mime_for(name), "image/png" | "image/jpeg" | "image/gif" | "image/webp")
}

pub fn raster_mime(bytes: &[u8]) -> Option<&'static str> {
    match image::guess_format(bytes).ok()? {
        image::ImageFormat::Png => Some("image/png"),
        image::ImageFormat::Jpeg => Some("image/jpeg"),
        image::ImageFormat::Gif => Some("image/gif"),
        image::ImageFormat::WebP => Some("image/webp"),
        _ => None,
    }
}

pub fn mime_for(name: &str) -> &'static str {
    mime_guess::from_path(name).first_raw().unwrap_or("application/octet-stream")
}

/// Bulwark lib/placeholder-check findUnfilledPlaceholders (English words): template fields
/// ({{name}}), bracketed fill-ins ([TIME], [Your Name], [insert date]), TODO-style markers
/// and circle stand-ins (〇〇). The subject is only checked for template fields.
pub fn find_placeholders(subject: &str, body: &str) -> Vec<String> {
    let mut found: Vec<String> = vec![];
    let mut add = |s: &str| { if !found.iter().any(|f| f == s) { found.push(s.to_string()); } };
    fn templates(t: &str, add: &mut dyn FnMut(&str)) {
        let mut rest = t;
        while let Some(i) = rest.find("{{") {
            let after = &rest[i + 2..];
            let Some(j) = after.find("}}") else { break };
            let inner = &after[..j];
            let name = inner.split(':').next().unwrap_or("").trim();
            if !inner.contains('\n') && !inner.contains('{') && !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || "_.-".contains(c)) {
                add(&rest[i..i + 2 + j + 2]);
            }
            rest = &after[j + 2..];
        }
    }
    templates(subject, &mut add);
    templates(body, &mut add);
    // brackets: plain, full-width and lenticular
    let chars: Vec<(usize, char)> = body.char_indices().collect();
    let mut k = 0;
    while k < chars.len() {
        let (start, c) = chars[k];
        if matches!(c, '[' | '［' | '【') {
            if let Some(e) = (k + 1..chars.len().min(k + 45)).find(|&e| matches!(chars[e].1, ']' | '］' | '】' | '[' | '［' | '【' | '\n')) {
                if matches!(chars[e].1, ']' | '］' | '】') {
                    let end = chars[e].0 + chars[e].1.len_utf8();
                    let inner: String = chars[k + 1..e].iter().map(|x| x.1).collect();
                    let link = body[end..].starts_with('(');
                    if !link && is_fill_in(&inner, c == '[') { add(&body[start..end]); k = e + 1; continue; }
                }
            }
        }
        k += 1;
    }
    for w in body.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
        if ["TODO", "TBD", "TBA", "TBC", "FIXME", "XXX"].contains(&w) { add(w); }
    }
    let circles: String = body.chars().filter(|c| matches!(c, '〇' | '○' | '◯')).collect();
    if circles.chars().count() >= 2 {
        // only runs of two or more
        let mut run = String::new();
        for ch in body.chars().chain(std::iter::once(' ')) {
            if matches!(ch, '〇' | '○' | '◯') { run.push(ch); } else { if run.chars().count() >= 2 { add(&run.clone()); } run.clear(); }
        }
    }
    found
}

/// [CAPS], [Title Words] (1-3 capitalised words) or a prompt like [your name] / [insert date].
fn is_fill_in(inner: &str, ascii_bracket: bool) -> bool {
    let n = inner.chars().count();
    let caps = ascii_bracket && (2..=30).contains(&n)
        && inner.chars().next().is_some_and(|c| c.is_uppercase() || c.is_ascii_digit())
        && inner.chars().last().is_some_and(|c| c.is_uppercase() || c.is_ascii_digit())
        && inner.chars().all(|c| c.is_uppercase() || c.is_ascii_digit() || " _./-".contains(c))
        && inner.chars().filter(|c| c.is_uppercase()).count() >= 2;
    let words: Vec<&str> = inner.split(' ').collect();
    let title = ascii_bracket && (1..=3).contains(&words.len()) && words.iter().all(|w| {
        let mut cs = w.chars();
        cs.next().is_some_and(|c| c.is_uppercase()) && cs.clone().count() >= 1 && cs.all(|c| c.is_lowercase() || "'’-".contains(c))
    });
    let lower = inner.to_lowercase();
    let prompt = n <= 46 && ["your ", "insert ", "enter ", "add "].iter().any(|p| lower.starts_with(p) && lower.len() > p.len());
    caps || title || prompt
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SendWarning { Confirm, Subject, Placeholder(Vec<String>), Attachment }

/// Composer checks Bulwark runs before sending (attachment reminder, empty subject, placeholders).
fn pre_send_warnings(o: &Outgoing, prefs: &crate::settings::Settings, at: Option<i64>, placeholder_body: &str) -> Vec<SendWarning> {
    let mut warnings = Vec::new();
    // Picking a time is the confirmation for scheduled send.
    if at.is_none() && prefs.bool("sendConfirmation", false) {
        warnings.push(SendWarning::Confirm);
    }
    if prefs.bool("emptySubjectWarningEnabled", true) && o.subject.trim().is_empty() {
        warnings.push(SendWarning::Subject);
    }
    // Only what the user wrote, excluding the quoted original.
    let body = o.text.lines().filter(|l| !l.starts_with('>')).collect::<Vec<_>>().join("\n");
    if prefs.bool("placeholderWarningEnabled", true) {
        let found = find_placeholders(&o.subject, placeholder_body);
        if !found.is_empty() {
            warnings.push(SendWarning::Placeholder(found));
        }
    }
    if prefs.bool("attachmentReminderEnabled", true) && o.attachments.is_empty() {
        let body = body.to_lowercase();
        if ["attached", "attachment", "enclosed", "anbei", "ekte", "ek'te", "pièce jointe", "adjunto"].iter().any(|k| body.contains(k)) {
            warnings.push(SendWarning::Attachment);
        }
    }
    warnings
}

fn authored_placeholder_text(doc: &Doc) -> String {
    use rte::model::TextOrigin;
    let mut body = String::new();
    for block in &doc.blocks {
        if let Kind::Quoted { text, .. } = &block.kind {
            if let Some(spans) = &block.quote_origins {
                let mut at = 0;
                for span in spans {
                    body.push_str(&text[at..span.range.start]);
                    body.push('\n');
                    at = span.range.end;
                }
                body.push_str(&text[at..]);
            }
        } else {
            for run in &block.runs {
                if run.marks.origin == TextOrigin::Authored { body.push_str(&run.text); }
                else { body.push('\n'); }
            }
        }
        body.push('\n');
    }
    body
}

fn authored_projected_text(text: &str, spans: &[rte::model::OriginSpan]) -> String {
    let mut authored = String::new();
    let mut end = 0;
    for span in spans {
        if let Some(gap) = text.get(end..span.range.start) {
            authored.push_str(gap);
            authored.push('\n');
            end = span.range.end;
        }
    }
    authored.push_str(text.get(end..).unwrap_or_default());
    authored
}

/// What a press of Send (or a scheduled time) leads to.
#[derive(Clone)]
pub(crate) enum SendCheck {
    /// A draft save is on its way: the send is queued behind it (it replaces that draft).
    Queued,
    /// Validation failed. Show this in the status line.
    Stop(String),
    Recipient(usize, String),
    /// Validated submission and all warnings that still need approval.
    Go(Outgoing, u64, Vec<SendWarning>),
}

pub const RECIPIENT_REQUIRED: &str = "Add at least one recipient.";

pub(crate) fn invalid_recipient_message(field: &str) -> Option<String> {
    let bad = crate::recipients::invalid_addresses(&crate::recipients::parse_list(field));
    (!bad.is_empty()).then(|| format!("Not a valid address: {}", bad.join(", ")))
}

/// Validate recipients and gather all warnings for a send or schedule attempt.
#[cfg(test)]
pub(crate) fn check_send(f: &mut Fields, prefs: &crate::settings::Settings, at: Option<i64>) -> SendCheck {
    check_send_with_body(f, prefs, at, None)
}

/// `body` is a send-only projection when failed inline images need omission approval.
pub(crate) fn check_send_with_body(f: &mut Fields, prefs: &crate::settings::Settings, at: Option<i64>, body: Option<&Doc>) -> SendCheck {
    if crate::autosave::in_flight() {
        // the draft is being saved: send once it is, so the send replaces that draft
        crate::autosave::queue(match at { Some(t) => crate::autosave::Queued::Schedule(t), None => crate::autosave::Queued::Send });
        return SendCheck::Queued;
    }
    let inline = || body.map_or_else(rte::inline_images, rte::inline_images_of);
    if !f.plain && inline().iter().any(|i| i.1.is_none()) {
        return SendCheck::Stop("Wait for the images to finish uploading.".into());
    }
    f.commit_typed();
    for (index, field) in [&f.to, &f.cc, &f.bcc].into_iter().enumerate() {
        if let Some(message) = invalid_recipient_message(field) {
            return SendCheck::Recipient(index, message);
        }
    }
    let mut o = match body {
        Some(doc) => outgoing_for_body(f, doc),
        None => outgoing(f),
    };
    if crate::jmap::parse_addresses(&format!("{},{},{}", o.to, o.cc, o.bcc)).is_empty() {
        return SendCheck::Recipient(0, RECIPIENT_REQUIRED.into());
    }
    // the composer starts with the "by default" settings ticked (`Composer::new`), so a message unticked stays unticked
    if let Some(h) = o.html.as_mut() { *h = rte::html::without_marks(h); }
    let authored = if prefs.bool("placeholderWarningEnabled", true) {
        let saved = ST.with(|s| s.borrow().saved_bodies.clone().filter(|body| body.text.is_some()));
        if let Some(saved) = saved {
            let mut authored = authored_projected_text(&o.text, &o.body_origins);
            if o.html.is_some() {
                authored.push('\n');
                authored.push_str(&body.map_or_else(|| rte::with(|editor| saved.authored_html_edits(&editor.doc)), |doc| saved.authored_html_edits(doc)));
            }
            authored
        } else {
            body.map_or_else(|| rte::with(|editor| authored_placeholder_text(&editor.doc)), authored_placeholder_text)
        }
    } else { String::new() };
    let warnings = pre_send_warnings(&o, prefs, at, &authored);
    let delay = prefs.prefs.get("sendDelaySeconds").and_then(|v| v.as_u64()).unwrap_or(5);
    o.send_at = at;
    // undo send holds a message sent now; a scheduled one is held until its time instead
    if at.is_none() { o.hold_seconds = delay; }
    SendCheck::Go(o, delay, warnings)
}

/// The toast after a scheduled send was accepted.
pub fn scheduled_toast(at: i64) -> String {
    let when = chrono::DateTime::from_timestamp_millis(at).map(|d| d.with_timezone(&chrono::Local))
        .map(|d| crate::schedule::label(d, crate::settings::str_pref("timeFormat", "24h") == "12h", chrono::Local::now()))
        .unwrap_or_default();
    format!("Scheduled to send at {when}")
}

/// What an explicit save (or Close, `close`) does with content `key`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveStep {
    /// A save is on its way: this one is queued behind it.
    Queued,
    /// Closed before anything was typed: nothing is kept (Bulwark).
    Nothing,
    /// Autosave already stored all of it.
    AlreadySaved,
    /// Save now.
    Save,
}

pub fn save_step(close: bool, key: u64, untouched: bool) -> SaveStep {
    if crate::autosave::in_flight() {
        crate::autosave::queue(crate::autosave::Queued::Save(close));
        return SaveStep::Queued;
    }
    let has_draft = ST.with(|s| s.borrow().draft_id.is_some());
    if close && untouched { return SaveStep::Nothing; }
    if has_draft && crate::autosave::is_saved(key) { return SaveStep::AlreadySaved; }
    SaveStep::Save
}

/// What settling the identity (the list just read) does to the autosave's view of a composer
/// nothing was typed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settle {
    /// The server's copy (if any) already has this From: the new content counts as unedited and
    /// as saved.
    Rebase,
    /// The last save went out with no From (the server chose the identity): leave the baseline
    /// and the saved content as they are, so the new From is a change the next save writes.
    SaveAgain,
}

pub fn settle_after_identities(saved_without_from: bool) -> Settle {
    if saved_without_from { Settle::SaveAgain } else { Settle::Rebase }
}

/// A save of this composer stored draft `id` (the next save replaces it). `gen`: the autosave
/// generation the save began in (`autosave::begin_save`); a save of a composer that was replaced
/// meanwhile is not this composer's draft (false: ignored).
pub fn set_draft_id(id: &str, gen: u64) -> bool {
    if crate::autosave::gen() != gen { return false; }
    ST.with(|s| { let mut s = s.borrow_mut(); s.draft_id = Some(id.to_string()); s.assistant_replaces = None; });
    true
}

/// Discard: the draft to destroy on the server, forgotten here.
pub fn take_draft_id() -> Option<String> {
    ST.with(|s| {
        let mut state = s.borrow_mut();
        state.draft_account = None;
        state.draft_id.take()
    })
}

pub(crate) fn draft_account() -> Option<String> { ST.with(|s| s.borrow().draft_account.clone()) }

pub(crate) fn set_draft_location(draft: &crate::jmap::DraftLocation, gen: u64) {
    if set_draft_id(&draft.id, gen) {
        ST.with(|s| s.borrow_mut().draft_account = Some(draft.account.clone()));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_rich_editor_is_the_default_and_plain_text_only_turns_it_off() {
        use super::*;
        assert!(rich_by_default(None, false));
        assert!(!rich_by_default(None, true));
        assert!(rich_by_default(Some("1"), true));
        assert!(!rich_by_default(Some("0"), false));
        assert!(rich_by_default(Some(""), false));
        if std::env::var_os("MDMAIL_RICH_COMPOSE").is_none() {
            let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
            let _prefs = crate::settings::CacheScope::new();
            crate::settings::set_pref("plainTextMode", serde_json::json!(false));
            assert!(configured_editor_mode());
            crate::settings::set_pref("plainTextMode", serde_json::json!(true));
            assert!(!configured_editor_mode(), "the setting applies without a restart");
            let _rich = RichEditorScope::for_mode(true);
            assert!(configured_editor_mode(), "an open composer keeps its own mode");
        }
    }

    #[test]
    fn attachment_upload_names_each_failure_and_keeps_later_files_with_duplicate_basenames() {
        use super::*;
        let root = std::env::temp_dir().join(format!("mdmail-attach-{}", crate::recovery::new_id()));
        let nested = root.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        let files = [root.join("notes.txt"), root.join("over.txt"), root.join("fail.txt"), nested.join("notes.txt")];
        for (path, bytes) in files.iter().zip(["first", "this is over the limit", "fail", "second"]) {
            std::fs::write(path, bytes).unwrap();
        }
        let c = Client::fake("https://upload.example.test", "drafts", &[], |calls| {
            assert_eq!(calls[0][0], "blob/upload");
            assert_eq!(calls[0][1]["accountId"], "drafts");
            assert_eq!(calls[0][1]["type"], "text/plain");
            let text = calls[0][1]["text"].as_str().unwrap();
            if text == "fail" { return Err("upload failed".into()); }
            assert!(matches!(text, "first" | "second"));
            Ok(vec![serde_json::json!(["blob/upload", {"blobId": text}, "u"])])
        });
        c.set_live_session(serde_json::json!({"capabilities": {"urn:ietf:params:jmap:core": {"maxSizeUpload": 6}}}));
        let (attached, error) = upload_files(&c, files.to_vec());
        for path in files { std::fs::remove_file(path).unwrap(); }
        std::fs::remove_dir(nested).unwrap();
        std::fs::remove_dir(root).unwrap();
        assert_eq!(attached.iter().map(|a| (a.name.as_str(), a.blob_id.as_str(), a.size)).collect::<Vec<_>>(),
            [("notes.txt", "first", 5), ("notes.txt", "second", 6)]);
        assert_eq!(error.as_deref(), Some("over.txt (larger than the server allows), fail.txt (upload failed)"));
    }

    #[test]
    fn only_plain_equivalent_cid_drafts_enter_the_plain_composer() {
        let mut message = serde_json::json!({
            "htmlBody": [{"partId":"h","type":"text/html"}],
            "attachments": [{"cid":"logo@example.test","blobId":"b1","type":"image/png"}]
        });
        let logo = "<img src=\"cid:logo@example.test\" alt=\"Logo\">";
        for (body, allowed) in [
            (format!("<p>Welcome</p><p>{logo}</p>"), true),
            (format!("<p><strong>Welcome</strong></p><p>{logo}</p>"), false),
            (format!("<p style=\"padding-left:24px\">Welcome</p>{logo}"), false),
            (format!("<p><a href=\"https://example.test\">Welcome</a></p>{logo}"), false),
            (format!("<table><tr><td>Welcome {logo}</td></tr></table>"), false),
            (format!("<h2>Welcome</h2><ul><li>One</li></ul>{logo}"), false),
            (format!("<blockquote type=\"cite\">Welcome</blockquote>{logo}"), false),
        ] {
            message["bodyValues"]["h"]["value"] = serde_json::json!(body);
            assert_eq!(composer_draft(&message), allowed, "{body}");
        }
        message["bodyValues"]["h"]["value"] = serde_json::json!(logo);
        message["attachments"] = serde_json::json!([]);
        assert!(!composer_draft(&message), "the missing image cannot round-trip");
    }

    #[test]
    fn a_plain_text_draft_keeps_its_lines() {
        let m = serde_json::json!({
            "id": "d1", "subject": "Hi", "to": [{"name": "", "email": "a@example.org"}],
            "textBody": [{"partId": "1", "type": "text/plain"}], "htmlBody": [{"partId": "1", "type": "text/plain"}],
            "bodyValues": {"1": {"value": "line one
line two

> quoted"}},
        });
        let (o, _) = start_draft(&m);
        assert_eq!(o.to, "a@example.org");
        let t = crate::rte::to_text();
        assert!(t.contains("line one
line two"), "{t:?}");
        assert_eq!(take_draft_id().as_deref(), Some("d1"));
    }

    #[test]
    fn a_draft_with_no_body_is_plain() {
        assert!(super::is_plain_draft(&serde_json::json!({"htmlBody": []})));
        assert!(super::is_plain_draft(&serde_json::json!({"subject": "x"})));
        assert!(!super::is_plain_draft(&serde_json::json!({"htmlBody": [{"partId": "1", "type": "text/html"}]})));
    }

    #[test]
    fn an_html_only_message_is_quoted_as_text_not_markup() {
        let m = serde_json::json!({
            "textBody": [{"partId": "1", "type": "text/html"}],
            "htmlBody": [{"partId": "1", "type": "text/html"}],
            "bodyValues": {"1": {"value": "<html><body><p>Hello <b>there</b></p></body></html>"}},
        });
        let (_, text) = super::quoted_of(&m);
        assert!(!text.contains('<'), "{text}");
        assert!(text.contains("Hello"), "{text}");
        // a real plain alternative is kept as it is
        let m = serde_json::json!({
            "textBody": [{"partId": "1", "type": "text/plain"}],
            "htmlBody": [{"partId": "2", "type": "text/html"}],
            "bodyValues": {"1": {"value": "Plain <words> here"}, "2": {"value": "<p>Plain</p>"}},
        });
        assert_eq!(super::quoted_of(&m).1, "Plain <words> here");
    }

    #[test]
    fn blank_drafts() {
        use super::is_blank;
        assert!(is_blank(&["", " ", "", ""], "", &[], 0));
        // only the signature mdmail inserted
        assert!(is_blank(&["", "", "", ""], "\n\n-- \nAda Lovelace\nExample Ltd\n", &["Ada Lovelace\nExample Ltd"], 0));
        assert!(!is_blank(&["ada@example.org", "", "", ""], "", &[], 0));
        assert!(!is_blank(&["", "", "", "Hi"], "", &[], 0));
        assert!(!is_blank(&["", "", "", ""], "Hello\n-- \nAda", &["Ada"], 0));
        assert!(!is_blank(&["", "", "", ""], "", &[], 1));
    }
    use super::*;
    use serde_json::json;

    #[test]
    fn round6_reopened_plain_forward_preserves_source_origin() {
        let _prefs = crate::settings::CacheScope::new();
        let _legacy = RichEditorScope::for_mode(false);
        crate::settings::set_pref("plainTextMode", json!(true));
        let source = json!({"subject":"Timeline", "htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":"<p>Original: {{project_code}}</p><img src=\"cid:p@test\" alt=\"Timeline\">"}},
            "attachments":[{"cid":"p@test","blobId":"photo","name":"timeline.png","type":"image/png"}]});
        start(ComposeKind::Forward, Some(&source), "", &[]);
        let mut fields = Fields { to:"pat@example.org".into(), subject:"Update".into(), plain:true, ..Default::default() };
        let mut saved = crate::jmap::build_email_object(&outgoing(&fields), &json!({"email":"me@example.org"}), "drafts", true, "me@example.org").unwrap();
        saved["textBody"] = json!([{"partId":"t","type":"text/plain"}]);
        saved["attachments"] = json!([saved["bodyStructure"]["subParts"][1].clone()]);
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        for plain in [true, false] {
            let _mode = RichEditorScope::for_mode(!plain);
            crate::settings::set_pref("plainTextMode", json!(plain));
            start_draft(&saved);
            assert!(matches!(check_send(&mut fields, &prefs, None), SendCheck::Go(ref out, _, ref warnings)
                if out.to == "pat@example.org" && out.html.is_none() && out.text.contains("{{project_code}}")
                    && out.attachments.len() == 1 && out.attachments[0].blob_id == "photo" && warnings.is_empty()));
            let mut doc = rte::doc();
            let source = doc.blocks.iter_mut().find(|block| block.text().starts_with("Original:")).unwrap();
            source.insert("Original: ".len(), "[Timeline] {{writer_code}} ", &Default::default());
            commit_rich_document(doc);
            assert!(matches!(check_send(&mut fields, &prefs, None), SendCheck::Go(_, _, warnings)
                if warnings == [SendWarning::Placeholder(vec!["{{writer_code}}".into(), "[Timeline]".into()])]));
        }
    }

    #[test]
    fn round6_authored_block_quote_still_checks_placeholders() {
        let _mode = RichEditorScope::enabled();
        start(ComposeKind::New, None, "", &[]);
        commit_rich_document(Doc { blocks: vec![Block::with_text(Kind::Quote, "Offer valid until {{deadline}}.", Default::default())] });
        let mut fields = Fields { to:"pat@example.org".into(), subject:"Announcement".into(), ..Default::default() };
        let prefs = crate::settings::Settings::with_prefs(Default::default());
        assert!(matches!(check_send(&mut fields, &prefs, None), SendCheck::Go(_, _, warnings)
            if warnings == [SendWarning::Placeholder(vec!["{{deadline}}".into()])]));
    }

    #[test]
    fn recipients_round_trip() {
        assert_eq!(format_recipient("", "a@b.c"), "a@b.c");
        assert_eq!(format_recipient("a@b.c", "a@b.c"), "a@b.c");
        assert_eq!(format_recipient("Jane Doe", "j@d.o"), "Jane Doe <j@d.o>");
        let odd = format_recipient("Doe, \"J\"", "j@d.o");
        assert_eq!(odd, "\"Doe, \\\"J\\\"\" <j@d.o>");
        let back = crate::jmap::parse_addresses(&format!("{odd}, x@y.z"));
        assert_eq!(back.len(), 2);
        assert_eq!(back[0]["name"], "Doe, \"J\"");
        assert_eq!(back[0]["email"], "j@d.o");
    }

    #[test]
    fn quoted_inline_parts_use_cid_html() {
        let m = json!({"htmlBody": [{"partId": "1"}], "bodyValues": {"1": {"value": "<img src=\"data:image/png;base64,AA\">"}},
            "__cidBodyValues": {"1": "<img src=\"cid:i1@x\">"},
            "attachments": [{"cid": "<i1@x>", "blobId": "B1", "type": "image/png", "name": "a.png", "size": 3}, {"blobId": "B2", "name": "doc.pdf"}]});
        let h = cid_html(&m);
        assert!(h.contains("cid:i1@x"));
        let p = inline_parts(&m, &h);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].0, "i1@x");
        assert_eq!(p[0].1.blob_id, "B1");
    }

    /// A saved draft as the reader hands it over: the body shows data: copies of the images,
    /// `__cidBodyValues` keeps the cid: original. The parts are listed in another order than the
    /// body mentions them, so a match by position would swap the two images.
    fn saved_draft() -> Value {
        json!({"id": "D1", "htmlBody": [{"partId": "1"}],
            "bodyValues": {"1": {"value": "<p>Hi</p><img src=\"data:image/png;base64,QkJC\"><img src=\"data:image/png;base64,QUFB\">"}},
            "__cidBodyValues": {"1": "<p>Hi</p><img src=\"cid:b-2@example.test\"><img src=\"cid:a-1@example.test\">"},
            "attachments": [
                {"cid": "<a-1@example.test>", "blobId": "BLOB-A", "type": "image/png", "name": "a.png", "size": 3, "disposition": "inline"},
                {"cid": "<b-2@example.test>", "blobId": "BLOB-B", "type": "image/png", "name": "b.png", "size": 3, "disposition": "inline"},
                {"blobId": "BLOB-PDF", "type": "application/pdf", "name": "doc.pdf", "size": 10, "disposition": "attachment"}]})
    }

    /// The steps of `start_draft`, in the same order and through the same functions; the third
    /// item is what `start_draft` keeps as `quoted_inline`.
    fn reopen(m: &Value) -> (DraftBody, Doc, Vec<(String, Attachment)>) {
        let plan = draft_body(m);
        let doc = Doc { blocks: rte::html::import_with_quotes(&rte::html::clean_draft_html(&plan.html)) };
        let quoted = retained_inline_of(&doc, &plan.inline);
        rte::with(|e| e.load(doc.clone()));
        for (cid, a) in &plan.inline { rte::set_image_info(cid, &a.blob_id, &a.mime, &a.name); }
        (plan, doc, quoted)
    }

    #[test]
    fn reopened_draft_restores_inline_images_by_cid() {
        let (plan, _, quoted) = reopen(&saved_draft());
        assert!(quoted.is_empty());
        // the cid: references stay in the body, the inline parts are not listed as attachments
        assert!(plan.html.contains("cid:a-1@example.test") && plan.html.contains("cid:b-2@example.test"));
        assert!(!plan.html.contains("data:image"), "the data: copy is not what gets edited");
        assert_eq!(plan.attachments.len(), 1);
        assert_eq!(plan.attachments[0].blob_id, "BLOB-PDF");
        // the editor holds both images, each bound to its own part, in body order
        let imgs = rte::inline_images();
        let got: Vec<(&str, Option<&str>, &str)> = imgs.iter().map(|(c, b, _, n, _)| (c.as_str(), b.as_deref(), n.as_str())).collect();
        assert_eq!(got, vec![
            ("b-2@example.test", Some("BLOB-B"), "b.png"),
            ("a-1@example.test", Some("BLOB-A"), "a.png"),
        ]);
    }

    #[test]
    fn editing_a_recovered_draft_keeps_the_saved_sub_address_without_identities() {
        reset();
        restore_sub_address(Some("ann+budget@example.test".into()));
        let mut fields = Fields { subject: "Original".into(), ..Fields::default() };
        assert_eq!(outgoing(&fields).sub_address.as_deref(), Some("ann+budget@example.test"));
        fields.subject = "Edited".into();
        assert_eq!(shown_from(0), "ann+budget@example.test");
        assert_eq!(outgoing(&fields).sub_address.as_deref(), Some("ann+budget@example.test"));
        fields.from_custom = true;
        assert!(outgoing(&fields).sub_address.is_none());
    }

    #[test]
    fn the_from_list_shows_the_sub_address() {
        assert_eq!(with_tag("Ann <ann@example.test>", "shop", "+"), "Ann <ann+shop@example.test>");
        assert_eq!(with_tag("ann@example.test", "shop", "-"), "ann-shop@example.test");
        assert_eq!(with_tag("Ann <ann@example.test>", "", "+"), "Ann <ann@example.test>");
    }

    #[test]
    fn common_attachment_content_types() {
        for (extension, mime) in [
            ("odt", "application/vnd.oasis.opendocument.text"), ("HEIC", "image/heic"),
            ("7z", "application/x-7z-compressed"), ("mov", "video/quicktime"),
            ("json", "application/json"), ("md", "text/markdown"),
            ("mp4", "video/mp4"), ("mp3", "audio/mpeg"),
        ] {
            assert_eq!(mime_for(&format!("file.{extension}")), mime);
        }
    }

    #[test]
    fn resending_a_reopened_draft_keeps_cid_and_attachment() {
        let (plan, _, quoted) = reopen(&saved_draft());
        assert!(quoted.is_empty());
        let o = Outgoing {
            from: "ann@example.test".into(), to: "bob@example.test".into(), subject: "Pics".into(), text: rte::to_text(),
            html: Some(rte::to_html()), inline: outgoing_inline(rte::inline_images(), &[]), attachments: plan.attachments.clone(),
            ..Default::default()
        };
        let html = o.html.clone().unwrap();
        assert!(html.contains("src=\"cid:a-1@example.test\"") && html.contains("src=\"cid:b-2@example.test\""), "{html}");
        let e = crate::jmap::build_email_object(&o, &json!({"id": "i1", "email": "ann@example.test"}), "MB", true, "ann@example.test").unwrap();
        let related = &e["bodyStructure"]["subParts"][0]["subParts"][1];
        assert_eq!(related["type"], "multipart/related");
        let parts = related["subParts"].as_array().unwrap();
        assert_eq!(parts.len(), 3, "the html part and both images");
        let find = |cid: &str| parts.iter().find(|p| p["cid"] == cid).unwrap_or_else(|| panic!("part {cid} missing"));
        assert_eq!((find("a-1@example.test")["blobId"].as_str(), find("a-1@example.test")["disposition"].as_str()), (Some("BLOB-A"), Some("inline")));
        assert_eq!((find("b-2@example.test")["blobId"].as_str(), find("b-2@example.test")["name"].as_str()), (Some("BLOB-B"), Some("b.png")));
        // the real attachment stays an attachment
        assert_eq!(e["bodyStructure"]["type"], "multipart/mixed");
        assert_eq!(e["bodyStructure"]["subParts"][1]["blobId"], "BLOB-PDF");
        assert_eq!(e["bodyStructure"]["subParts"][1]["disposition"], "attachment");
    }

    #[test]
    fn reopened_reply_draft_keeps_its_quoted_inline_image() {
        // a saved reply: the quote holds a cid image, the part sits in multipart/related
        let m = json!({"id": "D2", "htmlBody": [{"partId": "1"}],
            "bodyValues": {"1": {"value": "<p>Thanks</p><blockquote type=\"cite\"><img src=\"data:image/png;base64,QUFB\"></blockquote>"}},
            "__cidBodyValues": {"1": "<p>Thanks</p><blockquote type=\"cite\"><img src=\"cid:q@example.test\"></blockquote>"},
            "attachments": [{"cid": "<q@example.test>", "blobId": "BLOB-Q", "type": "image/png", "name": "q.png", "size": 3, "disposition": "inline"}]});
        let (plan, _, quoted) = reopen(&m);
        assert!(plan.attachments.is_empty(), "the quoted image is not an attachment");
        assert_eq!(quoted.len(), 1);
        assert_eq!((quoted[0].0.as_str(), quoted[0].1.blob_id.as_str()), ("q@example.test", "BLOB-Q"));
        // the editor itself holds no image, so the part reaches the message only through quoted_inline
        assert!(rte::inline_images().is_empty());
        let inline = outgoing_inline(rte::inline_images(), &quoted);
        let o = Outgoing {
            from: "ann@example.test".into(), to: "bob@example.test".into(), subject: "Re: Pics".into(), text: rte::to_text(),
            html: Some(rte::to_html()), inline, attachments: plan.attachments.clone(), ..Default::default()
        };
        assert!(o.html.as_deref().unwrap().contains("cid:q@example.test"));
        let e = crate::jmap::build_email_object(&o, &json!({"id": "i1", "email": "ann@example.test"}), "MB", true, "ann@example.test").unwrap();
        let dump = e["bodyStructure"].to_string();
        assert!(dump.contains("multipart/related") && dump.contains("BLOB-Q") && dump.contains("q@example.test"), "{dump}");
        assert!(!dump.contains("\"disposition\":\"attachment\""), "{dump}");
    }

    #[test]
    fn draft_with_raw_cid_body_and_plain_data_image() {
        // a draft opened without the reader's rewrite (a cancelled send): cid: is already in the body
        let m = json!({"htmlBody": [{"partId": "1"}],
            "bodyValues": {"1": {"value": "<img src=\"cid:x@example.test\"><img src=\"data:image/png;base64,QUFB\">"}},
            "attachments": [{"cid": "<x@example.test>", "blobId": "BX", "type": "image/png", "name": "x.png", "size": 1},
                            {"cid": "<unused@example.test>", "blobId": "BU", "type": "image/png", "name": "u.png", "size": 1, "disposition": "inline"}]});
        let (plan, doc, _) = reopen(&m);
        assert_eq!(plan.inline.len(), 1);
        assert_eq!(plan.inline[0].0, "x@example.test");
        // a part the body no longer mentions stays an attachment; a pasted data: image is never given a stranger's cid
        assert_eq!(plan.attachments.len(), 1);
        assert_eq!(plan.attachments[0].blob_id, "BU");
        let imgs: Vec<_> = doc.blocks.iter().filter_map(|b| match &b.kind { Kind::Image(i) => Some(i.clone()), _ => None }).collect();
        assert_eq!(imgs.len(), 2);
        assert_eq!(imgs[0].cid.as_deref(), Some("x@example.test"));
        assert!(imgs[1].cid.is_none() && imgs[1].bytes.is_some());
    }

    fn ids() -> Vec<Value> {
        vec![json!({"email": "me@a.com"}), json!({"email": "info@b.org"}), json!({"email": "me+news@a.com"})]
    }

    #[test]
    fn unified_reply_all_uses_other_addresses_from_the_messages_login() {
        let active = "active-login";
        let source = "source-login";
        let prefs = json!({(crate::other_addresses::KEY): {
            (active): ["active-extra@example.test"], (source): ["source-extra@example.test"]
        }});
        let m = json!({"from":[{"email":"sender@example.test"}],"to":[
            {"email":"active-extra@example.test"}, {"email":"source-extra@example.test"}
        ]});
        let prefs = prefs.as_object().unwrap();
        let row = crate::unified::row_id(source, Some("shared"), "message");
        let opening = |id| {
            let login = crate::other_addresses::login_for_message(id, active);
            let own = crate::other_addresses::from_prefs(prefs, login);
            start_with_other_addresses(ComposeKind::ReplyAll, Some(&m), "active@example.test", &[], own)
        };
        assert_eq!(opening(&row).to, "sender@example.test, active-extra@example.test");
        assert_eq!(opening("message").to, "sender@example.test, source-extra@example.test");
    }

    #[test]
    fn a_listed_self_sent_subaddress_selects_the_sender_over_my_identity_in_to() {
        let ids = [json!({"email":"other@example.org"}), json!({"email":"me@example.net"})];
        let message = json!({"from":[{"email":"Me+tag@example.net"}],"to":[{"email":"other@example.org"}]});
        for kind in [ComposeKind::Reply, ComposeKind::Forward] {
            let opening = start_with_other_addresses(kind, Some(&message), "me@example.net", &["me@example.net".into()], vec!["me+tag@example.net".into()]);
            assert_eq!(resolve_reply_identity(&ids, &opening.reply, false, ""), Some((1, None)));
        }
    }

    #[test]
    fn listed_subaddresses_and_catchalls_select_the_mapped_sending_identity() {
        let identities = vec![
            json!({"email":"default@default.test"}),
            json!({"email":"first@work.test"}),
            json!({"email":"team@work.test"}),
        ];
        for (address, expected) in [("team+list@work.test", 2), ("catchall@work.test", 1)] {
            for delivered in [false, true] {
                let mut r = ReplyFrom { other_addresses: vec![address.into()], ..Default::default() };
                if delivered { r.delivered.push(address.into()); } else { r.recipients.push(address.into()); }
                assert_eq!(resolve_reply_identity(&identities, &r, true, "domain"), Some((expected, None)));
            }
        }
    }

    #[test]
    fn other_addresses_match_the_sender_and_recipients_without_changing_from() {
        let me = "me@server.test";
        let other = "personal@example.com";
        let identities = vec![json!({"id": "default", "email": me}), json!({"id": "work", "email": "alias@example.com"})];
        let sending = vec![me.into(), "alias@example.com".into()];
        set_ordered_identities(&identities, &ReplyFrom::default());
        let original_from_list = from_list();
        let mut m = json!({"from":[{"email":"sender@else.test"}],
            "to":[{"email":"someone@else.test"},{"email":"PERSONAL@example.com"}],
            "replyTo":[{"email":"redirect@else.test"}]});
        let reply = start_with_other_addresses(ComposeKind::ReplyAll, Some(&m), me, &sending, vec![other.into()]);
        assert_eq!(reply.to, "redirect@else.test, someone@else.test");
        // The other address shares an identity's domain, but must not become a catch-all From.
        assert_eq!(resolve_reply_identity(&identities, &reply.reply, true, "domain"), Some((1, None)));
        let mut delivery = m.clone();
        delivery["to"] = json!([{"email":"someone@else.test"}]);
        delivery["headers"] = json!([{"name":"Delivered-To","value":other}]);
        let delivered = start_with_other_addresses(ComposeKind::ReplyAll, Some(&delivery), me, &sending, vec![other.into()]);
        assert_eq!(resolve_reply_identity(&identities, &delivered.reply, true, "domain"), Some((1, None)));
        assert_eq!(set_ordered_identities(&identities, &reply.reply), (0, None));
        assert_eq!(from_list(), original_from_list);

        m["from"] = json!([{"email":other}]);
        let mine = vec![other.into()];
        assert!(sent_by_me(&m, me, &mine));
        assert_eq!(start_with_other_addresses(ComposeKind::Reply, Some(&m), me, &sending, mine.clone()).to, "someone@else.test");
        assert_eq!(start_with_other_addresses(ComposeKind::ReplyAll, Some(&m), me, &sending, mine).to, "someone@else.test");
    }

    #[test]
    fn reply_identity_order() {
        let r = |rec: &[&str], del: &[&str], fwd: bool| ReplyFrom {
            self_sent: None, recipients: rec.iter().map(|s| s.to_string()).collect(),
            delivered: del.iter().map(|s| s.to_string()).collect(), forward: fwd, ..Default::default()
        };
        let idx = |x: Option<(usize, Option<(String, String)>)>| x.map(|v| v.0);
        // own identity in the recipients, always
        assert_eq!(resolve_reply_identity(&ids(), &r(&["x@y.z", "INFO@b.org"], &[], false), false, "exact"), Some((1, None)));
        // sub-address tag: the untagged identity wins
        assert_eq!(idx(resolve_reply_identity(&ids(), &r(&["me+shop@a.com"], &[], false), false, "exact")), Some(0));
        // catch-all on a user's domain only with the setting and domain matching; it rewrites From
        assert_eq!(resolve_reply_identity(&ids(), &r(&["Sales@b.org"], &[], false), true, "domain"), Some((1, Some(("".into(), "Sales@b.org".into())))));
        assert_eq!(resolve_reply_identity(&ids(), &r(&["sales@b.org"], &[], false), true, "exact"), None);
        assert_eq!(resolve_reply_identity(&ids(), &r(&["sales@b.org"], &[], false), false, "domain"), None);
        // the name the sender gave the alias comes along
        let mut named = r(&["sales@b.org"], &[], false);
        named.names = vec![("sales@b.org".into(), "B Sales".into())];
        assert_eq!(resolve_reply_identity(&ids(), &named, true, "domain"), Some((1, Some(("B Sales".into(), "sales@b.org".into())))));
        // a catch-all address only in Delivered-To also becomes the override
        assert_eq!(resolve_reply_identity(&ids(), &r(&["list@x.net"], &["help@a.com"], false), true, "domain"), Some((0, Some(("".into(), "help@a.com".into())))));
        // never on a forward
        assert_eq!(resolve_reply_identity(&ids(), &r(&["sales@b.org"], &[], true), true, "domain"), None);
        // Delivered-To after the headers
        assert_eq!(resolve_reply_identity(&ids(), &r(&["list@x.net"], &["info@b.org"], false), false, "exact"), Some((1, None)));
        // self-sent: keep the sending identity
        let s = ReplyFrom { self_sent: Some("info@b.org".into()), recipients: vec!["me@a.com".into()], ..Default::default() };
        assert_eq!(idx(resolve_reply_identity(&ids(), &s, false, "exact")), Some(1));
        // a draft keeps its identity, or its own sender as the override
        let d = |e: &str| ReplyFrom { draft_from: Some(("Name".into(), e.into())), ..Default::default() };
        assert_eq!(resolve_reply_identity(&ids(), &d("info@b.org"), false, "exact"), Some((1, None)));
        assert_eq!(resolve_reply_identity(&ids(), &d("alias@b.org"), false, "exact"), Some((1, Some(("Name".into(), "alias@b.org".into())))));
    }

    #[test]
    fn reply_dock_choice() {
        assert!(should_dock(true, false, true, false));
        assert!(!should_dock(false, false, true, false));
        assert!(!should_dock(true, true, true, false));
        assert!(!should_dock(true, false, false, false));
        assert!(!should_dock(true, false, true, true));
    }

    #[test]
    fn placeholders() {
        let f = |s: &str, b: &str| find_placeholders(s, b);
        assert_eq!(f("Hi {{ name }}", "Meet at [TIME] with [Your Name], TODO: agenda"), vec!["{{ name }}", "[TIME]", "[Your Name]", "TODO"]);
        assert_eq!(f("", "see [insert date here] and 〇〇様"), vec!["[insert date here]", "〇〇"]);
        // ordinary brackets, links and lowercase words are text
        assert!(f("", "[Yours truly] [Anlage 2] [link](http://x) [A] todo xxxl").is_empty());
        assert!(f("{{bad name}}", "").is_empty());
    }

    #[test]
    fn scheduled_warnings_keep_subject_review_but_skip_immediate_send_confirmation() {
        let prefs = crate::settings::Settings::with_prefs([("sendConfirmation".into(), true.into())].into_iter().collect());
        let mut o = Outgoing::default();
        o.to = "a@b.c".into();
        o.text = "Hello".into();
        assert_eq!(pre_send_warnings(&o, &prefs, None, &o.text), [SendWarning::Confirm, SendWarning::Subject]);
        assert_eq!(pre_send_warnings(&o, &prefs, Some(1_000), &o.text), [SendWarning::Subject]);
    }

    #[test]
    fn delivered_to_headers() {
        let m = json!({"headers": [
            {"name": "X-Original-To", "value": " a@b.c"},
            {"name": "Delivered-To", "value": "Someone <d@e.f>"},
            {"name": "delivered-to", "value": "a@b.c"},
        ]});
        assert_eq!(delivery_addresses(&m), vec!["d@e.f".to_string(), "a@b.c".to_string()]);
    }

    /// The owner's case: their Gmail forwards to an alias on the server, so the Gmail address is
    /// in To and the alias in X-Forwarded-To; neither is answered (nothing is hard-coded: the
    /// headers say which addresses are the user's).
    fn forwarded_mail() -> Value {
        json!({
            "from": [{"name": "Krish Sender", "email": "krish@vendor.test"}],
            "to": [{"name": "", "email": "owner@gmail.test"}],
            "cc": [{"name": "DL-OPS", "email": "dl-ops@vendor.test"}, {"name": "", "email": "OWNER@gmail.test"}],
            "headers": [
                {"name": "X-Forwarded-For", "value": " owner@gmail.test gmail-owner@alias.test"},
                {"name": "X-Forwarded-To", "value": " gmail-owner@alias.test"},
                {"name": "Delivered-To", "value": "gmail-owner@alias.test"},
            ],
            "subject": "Task", "receivedAt": "2026-12-01T10:00:00Z",
        })
    }

    #[test]
    fn forwarded_headers_are_read() {
        let own = vec!["gmail-owner@alias.test".to_string()];
        assert_eq!(forwarded_from(&forwarded_mail(), &own), vec!["owner@gmail.test".to_string()]);
        assert_eq!(top_header_addresses(&json!({"headers": [{"name": "x-forwarded-to", "value": "<a@b.c>, d@e.f."}]}), "X-Forwarded-To"), vec!["a@b.c".to_string(), "d@e.f".to_string()]);
        assert!(forwarded_from(&json!({}), &own).is_empty());
        // no X-Forwarded-To: the X-Forwarded-For's last address is where it went
        let m = json!({"headers": [{"name": "X-Forwarded-For", "value": "owner@gmail.test gmail-owner@alias.test"}]});
        assert_eq!(forwarded_from(&m, &own), vec!["owner@gmail.test".to_string()]);
    }

    /// The headers are the sender's to write too: a forward whose destination is not the user's
    /// counts for nothing, and only the topmost header of each kind is read.
    #[test]
    fn a_forged_forward_cannot_drop_a_recipient() {
        let me = "me@server.test";
        let mine = vec![me.to_string()];
        let boss = |headers: Value| json!({
            "from": [{"name": "Mallory", "email": "mallory@evil.test"}],
            "to": [{"name": "Me", "email": me}],
            "cc": [{"name": "Boss", "email": "boss@corp.test"}],
            "headers": headers,
        });
        let cc_of = |m: &Value| reply_all_recipients(m, me, &mine).1.into_iter().map(|(_, e)| e).collect::<Vec<_>>();
        // "forwarded to the boss": not the user's address, nothing is dropped
        assert_eq!(cc_of(&boss(json!([{"name": "X-Forwarded-To", "value": "boss@corp.test"}]))), ["boss@corp.test"]);
        assert_eq!(cc_of(&boss(json!([{"name": "X-Forwarded-For", "value": "boss@corp.test someone@else.test"}]))), ["boss@corp.test"]);
        // a forged pair under the real (topmost) headers is not read
        let m = boss(json!([
            {"name": "Delivered-To", "value": me},
            {"name": "X-Forwarded-To", "value": "nobody@else.test"},
            {"name": "X-Forwarded-For", "value": "x@else.test nobody@else.test"},
            {"name": "X-Forwarded-To", "value": me},
            {"name": "X-Forwarded-For", "value": "boss@corp.test me@server.test"},
        ]));
        assert_eq!(cc_of(&m), ["boss@corp.test"]);
    }

    /// Delivery headers are trusted only at the top (the receiving server's): a sender's own
    /// X-Original-To or a lower Delivered-To naming someone else drops nobody.
    #[test]
    fn a_forged_delivery_header_cannot_drop_a_recipient() {
        let me = "me@server.test";
        let msg = |headers: Value| json!({
            "from": [{"name": "Mallory", "email": "mallory@evil.test"}],
            "to": [{"name": "Me", "email": me}],
            "cc": [{"name": "Boss", "email": "boss@corp.test"}],
            "headers": headers,
        });
        let cc_of = |m: &Value| reply_all_recipients(m, me, &[]).1.into_iter().map(|(_, e)| e).collect::<Vec<_>>();
        // as Stalwart delivers it: its own Delivered-To on top, the sender's forgeries under it
        assert_eq!(cc_of(&msg(json!([{"name": "Delivered-To", "value": me}, {"name": "X-Original-To", "value": "boss@corp.test"}]))), ["boss@corp.test"]);
        assert_eq!(cc_of(&msg(json!([{"name": "Delivered-To", "value": me}, {"name": "Delivered-To", "value": "boss@corp.test"}]))), ["boss@corp.test"]);
        assert_eq!(cc_of(&msg(json!([{"name": "Return-Path", "value": "<x@evil.test>"}, {"name": "Delivered-To", "value": me}, {"name": "X-Delivered-To", "value": "boss@corp.test"}]))), ["boss@corp.test"]);
        // the alias the server delivered to is the user's: it is left out (the owner's case)
        let m = json!({"from": [{"email": "a@x.test"}], "to": [{"email": "alias@server.test"}], "cc": [{"email": "c@x.test"}],
            "headers": [{"name": "Delivered-To", "value": "alias@server.test"}]});
        let (to, cc) = reply_all_recipients(&m, me, &[]);
        assert_eq!(to.iter().map(|(_, e)| e.as_str()).collect::<Vec<_>>(), ["a@x.test"]);
        assert_eq!(cc.iter().map(|(_, e)| e.as_str()).collect::<Vec<_>>(), ["c@x.test"]);
    }

    /// The owner's chain, as the local Stalwart writes it (checked: mail to an account's alias gets
    /// `Delivered-To: <the alias>` on top, and the alias is one of the account's identities):
    /// Gmail forwards the owner's Gmail mail to their alias here. Reply all leaves the Gmail
    /// address out whether the top Delivered-To names the alias or the primary address.
    #[test]
    fn the_owners_gmail_forward_chain() {
        let (alias, primary, gmail) = ("gmail-owner@kweb.test", "owner@kweb.test", "owner@gmail.test");
        let chain = |top: &str| json!({
            "from": [{"name": "Krish", "email": "krish@vendor.test"}],
            "to": [{"name": "", "email": gmail}],
            "cc": [{"name": "DL-OPS", "email": "dl-ops@vendor.test"}],
            "headers": [
                {"name": "Return-Path", "value": "<krish@vendor.test>"},
                {"name": "Delivered-To", "value": top},
                {"name": "X-Forwarded-To", "value": alias},
                {"name": "X-Forwarded-For", "value": format!("{gmail} {alias}")},
                {"name": "Delivered-To", "value": gmail},
            ],
        });
        let all = |m: &Value, mine: &[String]| { let (t, c) = reply_all_recipients(m, primary, mine); t.into_iter().chain(c).map(|(_, e)| e).collect::<Vec<_>>() };
        // Stalwart names the alias it was sent to
        assert_eq!(all(&chain(alias), &[primary.to_string()]), ["krish@vendor.test", "dl-ops@vendor.test"]);
        // a server that names the primary address: the alias is an identity of the account
        assert_eq!(all(&chain(primary), &[primary.to_string(), alias.to_string()]), ["krish@vendor.test", "dl-ops@vendor.test"]);
        // neither the top Delivered-To nor an identity is the forward's destination: not trusted
        assert_eq!(all(&chain(primary), &[primary.to_string()]), ["krish@vendor.test", gmail, "dl-ops@vendor.test"]);
    }

    /// Reply knows the user's own message the way Reply all does: from an alias the server
    /// delivered to as well, not only the login and the identities.
    #[test]
    fn reply_and_reply_all_agree_on_what_is_mine() {
        let m = json!({
            "from": [{"name": "Me", "email": "alias@server.test"}],
            "to": [{"name": "Ann", "email": "ann@x.test"}],
            "headers": [{"name": "Delivered-To", "value": "alias@server.test"}],
            "subject": "s", "receivedAt": "2026-12-01T10:00:00Z",
        });
        assert!(sent_by_me(&m, "me@server.test", &[]));
        let o = start(ComposeKind::Reply, Some(&m), "me@server.test", &[]);
        assert_eq!(o.to, "Ann <ann@x.test>");
        let o = start(ComposeKind::ReplyAll, Some(&m), "me@server.test", &[]);
        assert_eq!(o.to, "Ann <ann@x.test>");
    }

    /// Reply all to the user's own message goes to the people it went to (Gmail), never to the user.
    #[test]
    fn reply_all_to_my_own_message_goes_to_its_recipients() {
        let m = json!({
            "from": [{"name": "Me", "email": "me@server.test"}],
            "to": [{"name": "Ann", "email": "ann@x.test"}, {"name": "Me", "email": "ME@server.test"}],
            "cc": [{"name": "Bo", "email": "bo@x.test"}],
        });
        let (to, cc) = reply_all_recipients(&m, "me@server.test", &[]);
        assert_eq!(to.iter().map(|(_, e)| e.as_str()).collect::<Vec<_>>(), ["ann@x.test"]);
        assert_eq!(cc.iter().map(|(_, e)| e.as_str()).collect::<Vec<_>>(), ["bo@x.test"]);
    }

    /// A reply keeps a blank line between the typed text and the "On … wrote:" line: the caret
    /// opens in the first paragraph, the second stays empty (the rich editor and the plain text
    /// area project it the same way).
    #[test]
    fn a_reply_leaves_a_blank_line_above_the_attribution() {
        let m = json!({
            "from": [{"name": "Ann", "email": "ann@x.test"}],
            "to": [{"name": "Me", "email": "me@server.test"}],
            "subject": "s", "receivedAt": "2026-12-01T10:00:00Z",
            "textBody": [{"partId": "1", "type": "text/plain"}], "bodyValues": {"1": {"value": "old"}},
        });
        start(ComposeKind::Reply, Some(&m), "me@server.test", &[]);
        let doc = rte::doc();
        let attr = doc.blocks.iter()
            .position(|b| b.text().starts_with("On ") && b.text().ends_with(" wrote:"))
            .expect("the reply has its attribution line");
        assert!(attr >= 2, "the attribution sits under the caret paragraph and a blank one");
        assert!(doc.blocks[..attr].iter().all(|b| b.kind == rte::model::Kind::Para && b.is_empty()));
        let text = rte::to_text();
        assert!(text.starts_with("\n\nOn "), "the plain text keeps the gap: {text:?}");
    }

    #[test]
    fn reply_all_leaves_out_the_address_the_mail_was_forwarded_from() {
        let m = forwarded_mail();
        // signed in as the alias's account, which has no identity for the Gmail address
        let (to, cc) = reply_all_recipients(&m, "me@server.test", &["me@server.test".to_string()]);
        let to: Vec<&str> = to.iter().map(|(_, e)| e.as_str()).collect();
        let cc: Vec<&str> = cc.iter().map(|(_, e)| e.as_str()).collect();
        assert_eq!(to, ["krish@vendor.test"]);
        assert_eq!(cc, ["dl-ops@vendor.test"]);
        // the composer gets the same people
        let o = start(ComposeKind::ReplyAll, Some(&m), "me@server.test", &["me@server.test".to_string()]);
        assert_eq!(o.to, "Krish Sender <krish@vendor.test>");
        assert_eq!(o.cc, "DL-OPS <dl-ops@vendor.test>");
        // without the headers the Gmail address would have been answered
        let mut plain = m.clone();
        plain["headers"] = json!([]);
        let (to, _) = reply_all_recipients(&plain, "me@server.test", &[]);
        assert!(to.iter().any(|(_, e)| e == "owner@gmail.test"));
    }

    #[test]
    fn reply_all_keeps_reply_to_and_drops_duplicates() {
        let m = json!({
            "from": [{"name": "A", "email": "a@x.test"}],
            "replyTo": [{"name": "List", "email": "list@x.test"}],
            "to": [{"name": "List", "email": "LIST@x.test"}, {"name": "B", "email": "b@x.test"}, {"name": "Me", "email": "me@x.test"}],
            "cc": [{"name": "B", "email": "b@x.test"}, {"name": "C", "email": "c@x.test"}],
        });
        let (to, cc) = reply_all_recipients(&m, "me@x.test", &[]);
        assert_eq!(to.iter().map(|(_, e)| e.as_str()).collect::<Vec<_>>(), ["list@x.test", "b@x.test"]);
        assert_eq!(cc.iter().map(|(_, e)| e.as_str()).collect::<Vec<_>>(), ["c@x.test"]);
    }

    /// Mail from one of the user's own addresses that was delivered here is not their own sent copy:
    /// the answer goes to whoever wrote it, never back to the user.
    #[test]
    fn mail_from_an_own_address_that_came_in_is_answered_to_its_writer() {
        let (me, info) = ("me@example.com", "info@example.com");
        let mine = vec![me.to_string(), info.to_string()];
        let both = |m: &Value| [ComposeKind::Reply, ComposeKind::ReplyAll].map(|k| start(k, Some(m), me, &mine).to);
        let ids = [json!({"email": info}), json!({"email": me})];
        let from = |m: &Value| [ComposeKind::Reply, ComposeKind::ReplyAll].map(|k| {
            let i = resolve_reply_identity(&ids, &start(k, Some(m), me, &mine).reply, true, "domain").unwrap().0;
            ids[i]["email"].as_str().unwrap()
        });
        let came_in = json!([{"name": "Delivered-To", "value": me}]);
        // a colleague writes as info@
        let m = json!({"from": [{"email": info}], "to": [{"email": me}], "headers": came_in});
        assert_eq!(both(&m), [info, info]);
        assert_eq!(from(&m), [me, me]);
        // a website's contact form: the visitor gets the answer
        let m = json!({"from": [{"email": info}], "to": [{"email": me}], "replyTo": [{"email": "visitor@other.test"}], "headers": came_in});
        assert_eq!(both(&m), ["visitor@other.test", "visitor@other.test"]);
        assert_eq!(from(&m), [me, me]);
        // the same form read in the shared mailbox
        let o = start_for_login_in(ComposeKind::Reply, Some(&m), me, &mine, me, Some(info));
        assert_eq!(o.to, "visitor@other.test");
        // the user's own sent copy, from an address with a Reply-To: still its recipients
        let m = json!({"from": [{"email": me}], "to": [{"email": "ann@other.test"}], "replyTo": [{"email": "me@elsewhere.test"}]});
        assert_eq!(both(&m), ["ann@other.test", "ann@other.test"]);
        assert_eq!(from(&m), [me, me]);
        // sent as info@ to the own address: the copy in Sent keeps its sender
        let sent = json!({"from": [{"email": info}], "to": [{"email": me}]});
        assert_eq!((both(&sent), from(&sent)), ([me.to_string(), me.to_string()], [info, info]));
        // a note to oneself has nobody else to answer
        let m = json!({"from": [{"email": me}], "to": [{"email": me}], "headers": came_in});
        assert_eq!(both(&m), ["", ""]);
    }

    #[test]
    fn shared_mailbox_and_own_mailbox_replies_table() {
        let me = "me@example.com";
        let shared = "info@example.com";
        let ids_with_shared = vec![
            json!({"id": "me", "email": me}),
            json!({"id": "alias", "email": "alias@example.com"}),
            json!({"id": "info", "email": shared}),
        ];
        let ids_without_shared = vec![
            json!({"id": "me", "email": me}),
            json!({"id": "alias", "email": "alias@example.com"}),
        ];
        let mine_with = vec![me.into(), "alias@example.com".into(), shared.into()];
        let mine_without = vec![me.into(), "alias@example.com".into()];
        let addrs = |list: &[&str]| Value::Array(list.iter().map(|e| json!({"email": e})).collect());
        let msg = |from: &str, to: &[&str], cc: &[&str], headers: Value| json!({
            "from": [{"email": from}], "to": addrs(to), "cc": addrs(cc),
            "headers": headers, "subject": "s", "receivedAt": "2026-12-01T10:00:00Z",
        });

        struct Case {
            name: &'static str,
            kind: ComposeKind,
            shared: Option<&'static str>,
            allow_shared: bool,
            message: Value,
            to: &'static str,
            cc: &'static str,
            from_idx: Option<usize>,
            override_email: Option<&'static str>,
        }
        let cases = [
            // (a) Personal -> shared mailbox, opened in shared mailbox: incoming to shared mailbox.
            Case {
                name: "shared: personal-to-shared Reply (allowed)",
                kind: ComposeKind::Reply, shared: Some(shared), allow_shared: true,
                message: msg(me, &[shared], &[], json!([{"name": "Delivered-To", "value": shared}])),
                to: me, cc: "", from_idx: Some(2), override_email: None,
            },
            Case {
                name: "shared: personal-to-shared Reply All (allowed)",
                kind: ComposeKind::ReplyAll, shared: Some(shared), allow_shared: true,
                message: msg(me, &[shared, "alice@other.test"], &["bob@other.test"], json!([{"name": "Delivered-To", "value": shared}])),
                to: "me@example.com, alice@other.test", cc: "bob@other.test", from_idx: Some(2), override_email: None,
            },
            Case {
                name: "shared: personal-to-shared Reply (disallowed sender must not be chosen)",
                kind: ComposeKind::Reply, shared: Some(shared), allow_shared: false,
                message: msg(me, &[shared], &[], json!([{"name": "Delivered-To", "value": shared}])),
                to: me, cc: "", from_idx: None, override_email: None,
            },
            Case {
                name: "shared: personal-to-shared Reply All (disallowed)",
                kind: ComposeKind::ReplyAll, shared: Some(shared), allow_shared: false,
                message: msg(me, &[shared, "alice@other.test"], &["bob@other.test"], json!([])),
                to: "me@example.com, alice@other.test", cc: "bob@other.test", from_idx: None, override_email: None,
            },
            // (b) Sent AS shared mailbox, opened in shared mailbox: self-sent for the shared mailbox.
            Case {
                name: "shared: sent-as-shared Reply (not one of my identities)",
                kind: ComposeKind::Reply, shared: Some(shared), allow_shared: false,
                message: msg(shared, &["customer@other.test", "coworker@example.com"], &["colleague@other.test"], json!([])),
                to: "customer@other.test, coworker@example.com", cc: "", from_idx: None, override_email: None,
            },
            Case {
                name: "shared: sent-as-shared Reply All (not one of my identities)",
                kind: ComposeKind::ReplyAll, shared: Some(shared), allow_shared: false,
                message: msg(shared, &["customer@other.test"], &["colleague@other.test"], json!([])),
                to: "customer@other.test", cc: "colleague@other.test", from_idx: None, override_email: None,
            },
            Case {
                name: "shared: sent-as-shared Reply (allowed identity)",
                kind: ComposeKind::Reply, shared: Some(shared), allow_shared: true,
                message: msg(shared, &["customer@other.test"], &["colleague@other.test"], json!([])),
                to: "customer@other.test", cc: "", from_idx: Some(2), override_email: None,
            },
            Case {
                name: "shared: sent-as-shared plus-address Reply All (disallowed)",
                kind: ComposeKind::ReplyAll, shared: Some(shared), allow_shared: false,
                message: msg("info+sales@example.com", &["customer@other.test", shared], &["colleague@other.test"], json!([])),
                to: "customer@other.test", cc: "colleague@other.test", from_idx: None, override_email: None,
            },
            Case {
                name: "shared: sent-as-shared to personal address keeps personal in To",
                kind: ComposeKind::Reply, shared: Some(shared), allow_shared: false,
                message: msg(shared, &[me], &[], json!([])),
                to: me, cc: "", from_idx: None, override_email: None,
            },
            // Incoming external mail in shared mailbox (including Bcc'd mail).
            Case {
                name: "shared: external Reply All drops shared and personal",
                kind: ComposeKind::ReplyAll, shared: Some(shared), allow_shared: false,
                message: msg("customer@other.test", &[shared, "alice@other.test"], &[me, "bob@other.test"], json!([])),
                to: "customer@other.test, alice@other.test", cc: "bob@other.test", from_idx: Some(0), override_email: None,
            },
            Case {
                name: "shared: external Reply All without personal in Cc falls back to default (no override)",
                kind: ComposeKind::ReplyAll, shared: Some(shared), allow_shared: false,
                message: msg("customer@other.test", &[shared, "alice@other.test"], &["bob@other.test"], json!([])),
                to: "customer@other.test, alice@other.test", cc: "bob@other.test", from_idx: None, override_email: None,
            },
            Case {
                name: "shared: Bcc'd mail picks shared identity when allowed",
                kind: ComposeKind::Reply, shared: Some(shared), allow_shared: true,
                message: msg("customer@other.test", &["list@lists.test"], &[], json!([])),
                to: "customer@other.test", cc: "", from_idx: Some(2), override_email: None,
            },
            Case {
                name: "shared: Bcc'd mail falls back to default when disallowed",
                kind: ComposeKind::Reply, shared: Some(shared), allow_shared: false,
                message: msg("customer@other.test", &["list@lists.test"], &[], json!([])),
                to: "customer@other.test", cc: "", from_idx: None, override_email: None,
            },
            // Unchanged own-mailbox cases.
            Case {
                name: "own: personal-to-shared in personal Sent stays self-sent",
                kind: ComposeKind::Reply, shared: None, allow_shared: true,
                message: msg(me, &[shared], &[], json!([])),
                to: shared, cc: "", from_idx: Some(0), override_email: None,
            },
            Case {
                name: "own: alias Reply All picks alias and drops it",
                kind: ComposeKind::ReplyAll, shared: None, allow_shared: false,
                message: msg("customer@other.test", &["alias@example.com", "alice@other.test"], &["bob@other.test"], json!([])),
                to: "customer@other.test, alice@other.test", cc: "bob@other.test", from_idx: Some(1), override_email: None,
            },
            Case {
                name: "own: plus address Reply All picks base identity and drops delivered plus",
                kind: ComposeKind::ReplyAll, shared: None, allow_shared: false,
                message: msg("customer@other.test", &["me+shop@example.com"], &["bob@other.test"], json!([{"name": "Delivered-To", "value": "me+shop@example.com"}])),
                to: "customer@other.test", cc: "bob@other.test", from_idx: Some(0), override_email: None,
            },
            Case {
                name: "own: forwarded mail drops forwarded-from address",
                kind: ComposeKind::ReplyAll, shared: None, allow_shared: false,
                message: msg("customer@other.test", &["owner@gmail.test"], &["bob@other.test"], json!([
                    {"name": "Delivered-To", "value": "alias@example.com"},
                    {"name": "X-Forwarded-To", "value": "alias@example.com"},
                    {"name": "X-Forwarded-For", "value": "owner@gmail.test alias@example.com"},
                ])),
                to: "customer@other.test", cc: "bob@other.test", from_idx: Some(1), override_email: None,
            },
            Case {
                name: "own: catch-all domain override still works in own mailbox",
                kind: ComposeKind::Reply, shared: None, allow_shared: false,
                message: msg("customer@other.test", &["sales@example.com"], &[], json!([])),
                to: "customer@other.test", cc: "", from_idx: Some(0), override_email: Some("sales@example.com"),
            },
        ];

        for c in cases {
            let (ids, mine) = if c.allow_shared { (&ids_with_shared, &mine_with) } else { (&ids_without_shared, &mine_without) };
            let o = start_with_context(c.kind, Some(&c.message), me, mine, Vec::new(), c.shared);
            assert_eq!((o.to.as_str(), o.cc.as_str()), (c.to, c.cc), "{}: recipients", c.name);
            let resolved = resolve_reply_identity(ids, &o.reply, true, "domain");
            assert_eq!(resolved.as_ref().map(|r| r.0), c.from_idx, "{}: from index", c.name);
            assert_eq!(resolved.as_ref().and_then(|r| r.1.as_ref()).map(|(_, e)| e.as_str()), c.override_email, "{}: override", c.name);
        }
    }
}

#[cfg(test)]
mod gate_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn round5_placeholders_skip_forwarded_and_generated_image_text() {
        let _prefs = crate::settings::CacheScope::new();
        let message = json!({"subject":"Read the diagram", "htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":"<form><input></form><p>Read {{source_value}}.</p><img alt=\"Diagram\" src=\"cid:p@photo\">"}},
            "attachments":[{"cid":"p@photo","blobId":"p","type":"image/png","name":"photo.png"}]});
        for rich in [true, false] {
            let _editor = RichEditorScope::for_mode(rich);
            for forward in [true, false] {
                let mut source = message.clone();
                if !forward { source["bodyValues"]["h"]["value"] = json!("<form><input></form><p>Read this.</p><img alt=\"Diagram\" src=\"cid:p@photo\">"); }
                let opening = if forward { start(ComposeKind::Forward, Some(&source), "", &[]) } else { start_editable_copy(&source) };
                let mut fields = Fields { to: "pat@example.org".into(), subject: opening.subject, plain: !rich, ..Default::default() };
                let prefs = crate::settings::Settings::with_prefs(json!({"attachmentReminderEnabled":false}).as_object().unwrap().clone());
                assert!(matches!(check_send(&mut fields, &prefs, None), SendCheck::Go(o, _, warnings)
                    if o.text.contains("Diagram") && warnings.is_empty()));
                let mut doc = rte::doc();
                doc.blocks.insert(0, Block::para("[Diagram] {{writer_value}}"));
                commit_rich_document(doc);
                assert!(matches!(check_send(&mut fields, &prefs, None), SendCheck::Go(_, _, warnings)
                    if warnings == [SendWarning::Placeholder(vec!["{{writer_value}}".into(), "[Diagram]".into()])]));
            }
        }
    }

    #[test]
    fn round4_plain_forward_carries_referenced_media_once() {
        let m = json!({"subject":"Photos", "htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":"<p>Look</p><img src=\"cid:front@photo\">"}},
            "attachments":[{"partId":"2","cid":"front@photo","blobId":"a","name":"front.png","type":"image/png"},
                {"partId":"3","blobId":"b","name":"back.png","type":"image/png"}]});
        for rich in [false, true] {
            let _editor = RichEditorScope::for_mode(rich);
            start(ComposeKind::Forward, Some(&m), "", &[]);
            let html = outgoing(&Fields::default());
            assert_eq!(html.inline[0].1.name, "front.png");
            assert_eq!(html.attachments.len(), 1);
            sync_attachment_tray(true);
            assert_eq!(attachment_rows().len(), 2);
            let out = outgoing(&Fields { plain: true, ..Default::default() });
            assert!(out.html.is_none() && out.inline.is_empty());
            let mut names = out.attachments.iter().map(|p| p.name.as_str()).collect::<Vec<_>>();
            names.sort_unstable();
            assert_eq!(names, ["back.png", "front.png"]);
        }
    }

    #[test]
    fn round4_html_segments_become_readable_text_in_source_order() {
        let html_parts = json!([{"partId":"h","type":"text/html"}, {"partId":"p","type":"image/png","cid":"photo@demo","blobId":"image","name":"photo.png"}]);
        let mut m = json!({"subject":"Agenda", "inReplyTo":["thread@demo"],
            "textBody":html_parts, "htmlBody":html_parts,
            "bodyValues":{"h":{"value":"<form><input></form><p>Approve the agenda.</p><img src=\"cid:photo@demo\">"},
                "a":{"value":"Before <literal>"}, "z":{"value":"After"}}});
        m["textBody"].as_array_mut().unwrap().insert(0, json!({"partId":"a","type":"text/plain"}));
        m["textBody"].as_array_mut().unwrap().push(json!({"partId":"z","type":"text/plain"}));
        let readable = |text: &str| text.lines().filter(|line| !matches!(*line, "[image]" | "> [image]")).collect::<Vec<_>>().join("\n");
        let text = "Before <literal>\nApprove the agenda.\nAfter";
        for rich in [true, false] {
            let _editor = RichEditorScope::for_mode(rich);
            start(ComposeKind::Forward, Some(&m), "", &[]);
            let out = outgoing(&Fields { plain: !rich, ..Default::default() });
            assert!(readable(&out.text).contains(text), "{}", out.text);
            assert_eq!(out.html.is_some(), rich);
            start_editable_copy(&m);
            let copy = outgoing(&Fields { plain: true, ..Default::default() });
            assert_eq!(readable(&copy.text), text);
            assert_eq!(copy.in_reply_to, ["thread@demo"]);
            assert_eq!(copy.attachments[0].name, "photo.png");
        }
    }

    #[test]
    fn round4_duplicate_cid_resolves_in_the_selected_mime_entity() {
        let _editor = RichEditorScope::enabled();
        let mut m = json!({"subject":"Photos", "htmlBody":[{"partId":"2.1","type":"text/html"}],
            "textBody":[{"partId":"1.1","type":"text/plain"}],
            "bodyValues":{"2.1":{"value":"<img src=\"cid:shared@photo\">"},"1.1":{"value":"Photo"}},
            "bodyStructure":{"type":"multipart/alternative","subParts":[
                {"type":"multipart/related","subParts":[{"partId":"1.1"},{"partId":"1.2"}]},
                {"type":"multipart/related","subParts":[{"partId":"2.1"},{"partId":"2.2"}]}]},
            "attachments":[{"partId":"1.2","blobId":"thumb","cid":"shared@photo","name":"thumbnail.png","type":"image/png"},
                {"partId":"2.2","blobId":"detail","cid":"shared@photo","name":"detail.png","type":"image/png"}]});
        for _ in 0..2 {
            start(ComposeKind::Forward, Some(&m), "", &[]);
            let out = outgoing(&Fields::default());
            assert_eq!(out.inline.iter().map(|(_, p)| p.blob_id.as_str()).collect::<Vec<_>>(), ["detail"]);
            assert_eq!(out.attachments.iter().map(|p| p.blob_id.as_str()).collect::<Vec<_>>(), ["thumb"]);
            assert!(out.html.unwrap().contains("cid:shared@photo"));
            m["attachments"].as_array_mut().unwrap().reverse();
        }
    }

    #[test]
    fn round4_equal_blobs_with_distinct_part_ids_stay_separate() {
        let _editor = RichEditorScope::enabled();
        let parts = json!([{"partId":"a","blobId":"same","type":"image/png","name":"before.png"},
            {"partId":"b","blobId":"same","type":"image/png","name":"after.png"}]);
        let m = json!({"textBody":parts,"htmlBody":parts,
            "attachments":[{"blobId":"same","type":"image/png","name":"before.png"}]});
        start(ComposeKind::Forward, Some(&m), "", &[]);
        let names = || outgoing(&Fields::default()).attachments.into_iter().map(|p| p.name).collect::<Vec<_>>();
        assert_eq!(names(), ["before.png", "after.png"]);
        start_draft(&m);
        assert_eq!(names(), ["before.png", "after.png"]);
        start_as_new(&m);
        assert_eq!(names(), ["before.png", "after.png"]);
    }

    #[test]
    fn round3_body_list_media_survives_forward_draft_and_edit_as_new() {
        let _editor = RichEditorScope::enabled();
        let message = serde_json::json!({
            "id":"source", "subject":"Two sections", "to":[{"email":"pat@example.org"}],
            "textBody":[{"partId":"first","type":"text/plain"},
                {"partId":"photo","type":"image/jpeg","blobId":"jpeg-blob","name":"inline.jpg","size":123},
                {"partId":"last","type":"text/plain"}],
            "htmlBody":[{"partId":"first","type":"text/plain"},
                {"partId":"photo","type":"image/jpeg","blobId":"jpeg-blob","name":"inline.jpg","size":123},
                {"partId":"last","type":"text/plain"}],
            "bodyValues":{"first":{"value":"First section"}, "last":{"value":"Final instruction"}}
        });
        assert!(require_complete_body(&message).is_ok());
        assert!(composer_draft(&message));
        let forward = start(ComposeKind::Forward, Some(&message), "", &[]);
        assert!(forward.subject.contains("Two sections"));
        check_body_and_media();
        start_draft(&message);
        check_body_and_media();
        start_as_new(&message);
        check_body_and_media();

        fn check_body_and_media() {
            let output = outgoing(&Fields::default());
            assert!(output.text.contains("First section") && output.text.contains("Final instruction"), "{}", output.text);
            assert_eq!(output.attachments.iter().map(|part| part.blob_id.as_str()).collect::<Vec<_>>(), ["jpeg-blob"]);
        }
        let mut partial = message;
        partial["bodyValues"]["last"]["isTruncated"] = serde_json::json!(true);
        assert!(require_complete_body(&partial).is_err());
    }

    #[test]
    fn rereview_editable_reply_copy_keeps_thread_and_account() {
        let message = serde_json::json!({
            "id":"source", "__draftAccount":"owner",
            "inReplyTo":["original@example.org"], "references":["ancestor@example.org", "original@example.org"],
            "htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":"<form><input></form><p>Reply</p>"}}
        });
        start_editable_copy(&message);
        assert_eq!(unresolved_reply().as_deref(), Some("original@example.org"));
        restore_answering("original@example.org", Some("owner"), "original-id".into());
        let outgoing = outgoing(&Fields::default());
        assert_eq!(outgoing.in_reply_to, ["original@example.org"]);
        assert_eq!(outgoing.references, ["ancestor@example.org", "original@example.org"]);
        assert_eq!(outgoing.answering.as_deref(), Some("original-id"));
        assert_eq!(outgoing.mail_account.as_deref(), Some("owner"));
        assert!(outgoing.replaces_draft.is_none());
    }

    #[test]
    fn rereview_incomplete_secondary_parts_cannot_be_used_in_composition() {
        let message = serde_json::json!({
            "id":"partial",
            "textBody":[{"partId":"t","type":"text/plain"}, {"partId":"end","type":"text/plain"}],
            "bodyValues":{"t":{"value":"Start of reply"}, "end":{"value":"Incomplete ending","isTruncated":true}}
        });
        assert!(!crate::reader::displayed_truncated(&message));
        assert!(require_complete_body(&message).is_err());
        let mut complete = message.clone();
        complete["bodyValues"]["end"]["isTruncated"] = serde_json::json!(false);
        assert!(require_complete_body(&complete).is_ok());
    }

    #[test]
    fn rereview_saved_signature_range_can_change_identity_but_preserves_edits() {
        let ids = [
            serde_json::json!({"id":"personal","email":"me@example.org","textSignature":"Personal"}),
            serde_json::json!({"id":"work","email":"me@work.example","textSignature":"Work"}),
        ];
        for (signature, replaced) in [("Personal", true), ("My own sign-off", false)] {
            let message = serde_json::json!({
                "id":"draft", "from":[{"email":"me@example.org"}],
                "header:X-Mdmail-Draft-Signature:asText":"2-4",
                "textBody":[{"partId":"t","type":"text/plain"}],
                "bodyValues":{"t":{"value":format!("Hello\n\n-- \n{signature}")}}
            });
            let (opening, _) = start_draft(&message);
            set_ordered_identities(&ids, &opening.reply);
            assert_eq!(apply_signature(1), replaced);
            assert!(rte::to_text().contains(if replaced { "Work" } else { signature }));
        }
    }

    #[test]
    fn one_attempt_collects_every_send_warning() {
        let prefs = crate::settings::Settings::with_prefs(serde_json::Map::new());
        let outgoing = Outgoing { text: "Hi {{name}}, please see the attached agenda.".into(), ..Default::default() };
        assert_eq!(pre_send_warnings(&outgoing, &prefs, None, &outgoing.text), [
            SendWarning::Subject, SendWarning::Placeholder(vec!["{{name}}".into()]), SendWarning::Attachment,
        ]);
    }

    #[test]
    fn sender_formatting_and_attachment_bytes_change_the_confirmation_version() {
        reset();
        let mut fields = Fields { plain: false, ..Default::default() };
        let before = content_key(&fields);
        fields.from_custom = true;
        fields.from_email = "different@example.org".into();
        assert_ne!(content_key(&fields), before);
        rte::set_doc(Doc::from_text("Hi"));
        let before = content_key(&fields);
        rte::set_doc(Doc { blocks: rte::html::import("<p><b>Hi</b></p>") });
        assert_ne!(content_key(&fields), before);
    }

    #[test]
    fn edit_as_new_uses_the_text_alternative_and_keeps_every_file() {
        let message = serde_json::json!({
            "id": "sent",
            "to": [{"name": "Ada", "email": "ada@example.org"}],
            "htmlBody": [{"partId": "h", "type": "text/html"}],
            "textBody": [{"partId": "t", "type": "text/plain"}],
            "bodyValues": {"h": {"value": "<form><input></form><p>HTML edition</p>"}, "t": {"value": "Text edition"}},
            "attachments": [
                {"blobId": "file", "name": "agenda.txt", "type": "text/plain", "size": 42},
                {"blobId": "image", "name": "chart.png", "type": "image/png", "size": 60, "cid": "chart"}
            ]
        });
        let opening = start_as_new(&message);
        assert_eq!(opening.to, "Ada <ada@example.org>");
        let out = outgoing(&Fields::default());
        assert_eq!(out.text.trim(), "Text edition");
        assert_eq!(out.attachments.len(), 2);
        assert!(out.replaces_draft.is_none());
    }

    #[test]
    fn a_signature_made_of_tables_stays_whole_when_inserted_swapped_and_reopened() {
        // an Outlook-style signature (a table and a disclaimer) and one of two tables: no line to
        // type on is put inside either, in both editors, so From still swaps them after a reopen
        let ids = [
            serde_json::json!({"id":"work","email":"me@example.org",
                "htmlSignature":"<table><tr><td>Ada Lovelace</td><td>CEO</td></tr></table><p>Confidential notice</p>"}),
            serde_json::json!({"id":"lab","email":"me@lab.example",
                "htmlSignature":"<table><tr><td>Logo</td></tr></table><table><tr><td>Bea Lab</td></tr></table>"}),
        ];
        let contiguous = |doc: &Doc| {
            let first = doc.blocks.iter().position(|b| b.signature).unwrap();
            let last = doc.blocks.iter().rposition(|b| b.signature).unwrap();
            doc.blocks[first..=last].iter().all(|b| b.signature)
        };
        for rich in [true, false] {
            let _mode = RichEditorScope::for_mode(rich);
            start(ComposeKind::New, None, "", &[]);
            rte::set_doc(Doc { blocks: vec![Block::para("Hello")] });
            set_identities("me@example.org", "", &ids, &ReplyFrom::default());
            assert!(apply_signature(0), "rich {rich}");
            let doc = rte::doc();
            assert!(contiguous(&doc), "rich {rich}: {:?}", doc.blocks);
            assert!(doc.blocks.iter().any(|b| b.text() == "Confidential notice"));
            // From changes: the table signature is swapped for the two-table one, and back
            assert!(apply_signature(1), "rich {rich}");
            let doc = rte::doc();
            assert!(contiguous(&doc), "rich {rich}: {:?}", doc.blocks);
            assert!(doc.blocks.iter().any(|b| b.text() == "Bea Lab"));
            assert!(!doc.blocks.iter().any(|b| b.text() == "Ada Lovelace" || b.text() == "Confidential notice"));
            assert!(apply_signature(0), "rich {rich}");
            let doc = rte::doc();
            assert!(contiguous(&doc));
            assert!(!doc.blocks.iter().any(|b| b.text() == "Bea Lab" || b.text() == "Logo"));
            // saved as a draft and reopened, the signature is still the automatic one (the text
            // editor does not keep an HTML signature through a draft, tables or not)
            if !rich {
                let paragraphs = [
                    serde_json::json!({"id":"work","email":"me@example.org","htmlSignature":"<p>Ada Lovelace CEO</p><p>Confidential notice</p>"}),
                    serde_json::json!({"id":"lab","email":"me@lab.example","htmlSignature":"<p>Logo</p><p>Bea Lab</p>"}),
                ];
                let reopened_swaps = |ids: &[serde_json::Value]| {
                    start(ComposeKind::New, None, "", &[]);
                    rte::set_doc(Doc { blocks: vec![Block::para("Hello")] });
                    set_identities("me@example.org", "", ids, &ReplyFrom::default());
                    assert!(apply_signature(0));
                    let out = outgoing(&Fields::default());
                    let (start_line, end_line) = out.draft_signature.expect("signature lines");
                    let message = serde_json::json!({
                        "id":"draft", "from":[{"email":"me@example.org"}],
                        "header:X-Mdmail-Draft-Signature:asText": format!("{start_line}-{end_line}"),
                        "htmlBody":[{"partId":"h","type":"text/html"}],
                        "textBody":[{"partId":"t","type":"text/plain"}],
                        "bodyValues":{"h":{"value": out.html.clone().unwrap()}, "t":{"value": out.text.clone()}}
                    });
                    let (opening, _) = start_draft(&message);
                    set_ordered_identities(ids, &opening.reply);
                    apply_signature(1)
                };
                assert_eq!(reopened_swaps(&ids), reopened_swaps(&paragraphs));
                continue;
            }
            let out = outgoing(&Fields::default());
            let (start_line, end_line) = out.draft_signature.expect("signature lines");
            let message = serde_json::json!({
                "id":"draft", "from":[{"email":"me@example.org"}],
                "header:X-Mdmail-Draft-Signature:asText": format!("{start_line}-{end_line}"),
                "htmlBody":[{"partId":"h","type":"text/html"}],
                "textBody":[{"partId":"t","type":"text/plain"}],
                "bodyValues":{"h":{"value": out.html.clone().unwrap()}, "t":{"value": out.text.clone()}}
            });
            let (opening, _) = start_draft(&message);
            set_ordered_identities(&ids, &opening.reply);
            assert!(contiguous(&rte::doc()), "rich {rich}: {:?}", rte::doc().blocks);
            assert!(apply_signature(1), "rich {rich}: a reopened table signature still follows From");
            let doc = rte::doc();
            assert!(doc.blocks.iter().any(|b| b.text() == "Bea Lab"));
            assert!(!doc.blocks.iter().any(|b| b.text() == "Confidential notice"));
            assert!(doc.blocks.iter().any(|b| b.text() == "Hello"));
        }
    }

    #[test]
    fn automatic_signature_follows_identity_until_user_edits_it() {
        let opening = start(ComposeKind::New, None, "", &[]);
        assert!(opening.to.is_empty());
        rte::set_doc(Doc { blocks: vec![Block::para("Written before identities load")] });
        let identities = [
            serde_json::json!({"id":"personal","email":"me@example.org","textSignature":"Personal"}),
            serde_json::json!({"id":"work","email":"me@work.example","textSignature":"Work"}),
        ];
        set_identities("me@example.org", "", &identities, &ReplyFrom::default());
        assert!(apply_signature(0));
        assert!(apply_signature(1));
        let mut doc = rte::doc();
        assert!(doc.blocks.iter().any(|b| b.text() == "Work"));
        assert!(!doc.blocks.iter().any(|b| b.text() == "Personal"));
        let signature = doc.blocks.iter_mut().find(|b| b.text() == "Work").unwrap();
        *signature = Block::para("My edited sign-off");
        signature.signature = true;
        rte::set_doc(doc);
        assert!(!apply_signature(0));
        assert!(rte::doc().blocks.iter().any(|b| b.text() == "My edited sign-off"));
    }

    #[test]
    fn send_commits_typed_recipients_and_holds_for_undo() {
        let mut f = Fields { subject: "Hi".into(), plain: true, from_index: -1, typed: ["bob@example.org".into(), String::new(), String::new()], ..Default::default() };
        let prefs = crate::settings::Settings::with_prefs(serde_json::Map::new());
        match check_send(&mut f, &prefs, None) {
            SendCheck::Go(o, delay, warnings) => {
                assert!(warnings.is_empty());
                assert_eq!(o.hold_seconds, delay, "undo send holds it");
                assert!(o.to.contains("bob@example.org"), "{}", o.to);
            }
            SendCheck::Stop(s) => panic!("stopped: {s}"),
            SendCheck::Recipient(_, s) => panic!("recipient: {s}"),
            SendCheck::Queued => panic!("queued"),
        }
        assert!(f.typed[0].is_empty() && f.to.contains("bob@example.org"), "the typed address became a chip");
        // a scheduled send is held until its time, not for undo
        f.subject = "Hi again".into();
        if let SendCheck::Go(o, _, _) = check_send(&mut f, &prefs, Some(4_000_000_000_000)) { assert_eq!(o.hold_seconds, 0); assert!(o.send_at.is_some()); }
    }

    #[test]
    fn each_new_send_attempt_requires_send_confirmation() {
        let mut f = Fields { subject: "Hi".into(), plain: true, from_index: -1, typed: ["bob@example.org".into(), String::new(), String::new()], ..Default::default() };
        let mut p = serde_json::Map::new();
        p.insert("sendConfirmation".into(), serde_json::json!(true));
        let prefs = crate::settings::Settings::with_prefs(p);
        for _ in 0..2 {
            assert!(matches!(check_send(&mut f, &prefs, None), SendCheck::Go(_, _, warnings) if warnings == [SendWarning::Confirm]));
        }
    }

    #[test]
    fn a_draft_id_from_a_replaced_composer_is_ignored() {
        let gen = crate::autosave::gen();
        assert!(set_draft_id("d1", gen));
        assert!(!set_draft_id("d2", gen + 1));
        assert_eq!(take_draft_id().as_deref(), Some("d1"));
    }

    #[test]
    fn same_name_type_and_size_attachment_replacement_changes_both_keys() {
        reset();
        let f = Fields::default();
        let attachment = |blob_id: &str| Attachment {
            blob_id: blob_id.into(), name: "report.txt".into(), mime: "text/plain".into(), size: 12,
        };
        add_attachments(vec![attachment("original-bytes")]);
        let original = (cheap_key(&f), content_key(&f));
        ST.with(|s| s.borrow_mut().attachments = vec![attachment("different-bytes")]);
        assert_ne!(cheap_key(&f), original.0);
        assert_ne!(content_key(&f), original.1);
        reset();
    }

}

/// The open composer is a new message (not a reply or forward).
/// The composer's own state (threading, attachments, draft id, identities), kept aside: undo
/// send reopens the message with the state it was sent with.
#[derive(Clone, Default)]
pub struct Snapshot(State);

pub fn snapshot() -> Snapshot { ST.with(|s| Snapshot(s.borrow().clone())) }

pub fn restore(snap: Snapshot) {
    RECOVERY_MODE.with(|mode| mode.set(snap.0.recovery_mode));
    ST.with(|s| *s.borrow_mut() = snap.0);
}

impl Snapshot {
    /// The server draft this state saves over (a parked draft's, `parked`).
    pub fn draft_id(&self) -> Option<&str> { self.0.draft_id.as_deref() }
    /// A save of the parked draft stored it as `id`: the next save replaces that one.
    pub fn set_draft_id(&mut self, id: &str) { self.0.draft_id = Some(id.to_string()); self.0.assistant_replaces = None; }
    /// The draft a parked assistant revision replaces once it is saved.
    pub(crate) fn assistant_replaces(&self) -> Option<&str> { self.0.assistant_replaces.as_deref() }

    pub(crate) fn clear_draft_id(&mut self) { self.0.draft_id = None; }

    pub(crate) fn draft_account(&self) -> Option<&str> { self.0.draft_account.as_deref() }
    /// Files that finished uploading after the composer was parked go into its state.
    pub fn add_attachments(&mut self, v: Vec<Attachment>) { self.0.add_attachments(v); }
    pub(crate) fn refresh_parked_body(&mut self, doc: &Doc, out: &mut Outgoing) {
        let plain = out.html.is_none() && self.0.plain_text_at_open == Some(true);
        self.0.sync_plain_tray(doc, plain);
        let wants_html = !plain && (out.html.is_some() || self.0.requires_inline(doc));
        let body = self.0.project_body(doc, !wants_html);
        out.text = body.text;
        out.body_origins = body.origins;
        out.html = body.html;
        out.inline = if out.html.is_some() { body.inline.clone() } else { Vec::new() };
        out.forward_cid_attachments = self.0.inline_attachment_rows(&out.inline);
        out.attachments = self.0.outgoing_attachments(&out.inline, &body.inline);
    }
    pub fn attachment_count(&self) -> usize { self.0.attachments.len() }
    pub fn missing_attachments(&self, warning: Option<&str>, expected: &[(String, usize)], inline: &[(String, Attachment)])
        -> (Option<String>, Vec<(String, usize)>)
    {
        self.0.missing_attachments(warning, expected, inline)
    }
    pub fn confirm_saved_attachments(&mut self) { self.0.saved_attachment_count = self.0.attachments.len(); }
}

/// What a recovered draft (`recovery`) brings back of `compose`'s state: its threading, its
/// uploaded attachments and the server draft it saves over. Everything else starts as a new
/// composer's would; the identities are read again when it opens.
pub struct Recovered {
    pub in_reply_to: Vec<String>,
    pub references: Vec<String>,
    pub answering: Option<String>,
    pub forwarding: bool,
    pub attachments: Vec<Attachment>,
    pub draft_id: Option<String>,
    pub draft_account: Option<String>,
    pub quoted_inline: Vec<(String, Attachment)>,
}

/// Sets `compose`'s state to a recovered draft's (the open composer's, if any, must be put
/// aside with `snapshot` first and given back with `restore`).
pub fn set_recovered(r: Recovered) {
    RECOVERY_MODE.with(|mode| mode.set(None));
    ST.with(|s| {
        let mut s = s.borrow_mut();
        let ids = (s.identities.clone(), s.identity_ids.clone(), s.identity_names.clone(), s.signatures.clone());
        *s = State::default();
        (s.identities, s.identity_ids, s.identity_names, s.signatures) = ids;
        s.kind_new = r.answering.is_none() && !r.forwarding;
        s.in_reply_to = r.in_reply_to;
        s.references = r.references;
        s.answering = r.answering;
        s.forwarding = r.forwarding;
        s.attachments = r.attachments;
        s.saved_attachment_count = s.attachments.len();
        s.draft_id = r.draft_id;
        s.draft_account = r.draft_account;
        s.quoted_inline = r.quoted_inline;
        s.reopened = true;
        // the text already holds its signature
        s.signature = AutomaticSignature::Preserve;
    });
}

pub(crate) fn set_recovery_mode(rich: bool) {
    ST.with(|state| state.borrow_mut().recovery_mode = Some(rich));
    RECOVERY_MODE.with(|mode| mode.set(Some(rich)));
}

/// An opening composer keeps the editor and "Plain text only" it opened with until it closes.
fn pin_editor_mode(rich: bool) {
    set_recovery_mode(rich);
    let plain = crate::settings::bool_pref("plainTextMode", false);
    ST.with(|state| state.borrow_mut().plain_text_at_open = Some(plain));
}

/// "Plain text only" for the open composer (the live setting when none is open).
pub(crate) fn plain_text_only() -> bool {
    ST.with(|state| state.borrow().plain_text_at_open)
        .unwrap_or_else(|| crate::settings::bool_pref("plainTextMode", false))
}

pub(crate) fn clear_recovery_mode() {
    ST.with(|state| { let mut state = state.borrow_mut(); state.recovery_mode = None; state.plain_text_at_open = None; });
    RECOVERY_MODE.with(|mode| mode.set(None));
}

pub(crate) fn restore_inline_attachment_rows(cids: &[String]) {
    ST.with(|state| {
        let mut state = state.borrow_mut();
        state.forward_cid_attachments.extend(cids.iter().cloned());
        state.add_forward_attachment_rows();
        state.saved_attachment_count = state.attachments.len();
    });
}

/// Forget the identity list (another account's, or one about to be read again).
pub fn clear_identities() {
    ST.with(|s| { let mut s = s.borrow_mut(); s.identities.clear(); s.identity_ids.clear(); s.identity_names.clear(); s.signatures.clear(); });
}

pub fn is_new_message() -> bool { ST.with(|s| s.borrow().kind_new) }

/// The sender's name for {{sender_name}}: the custom sender's, else the selected identity's.
pub fn sender_name(f: &Fields) -> String {
    if f.from_custom { return f.from_name.trim().to_string(); }
    ST.with(|s| s.borrow().identity_names.get(f.from_index.max(0) as usize).cloned()).unwrap_or_default().trim().to_string()
}

/// A template picked this identity: kept when the identities are fetched again. Returns its
/// From position when the identities are known already.
pub fn choose_identity(id: &str) -> Option<usize> {
    // remembered even when the identities are not fetched yet: set_identities applies it then
    ST.with(|s| s.borrow_mut().template_identity = Some(id.to_string()));
    identity_position(id)
}

/// Position of identity `id` in the composing account's From list.
pub fn identity_position(id: &str) -> Option<usize> { ST.with(|s| s.borrow().identity_ids.iter().position(|x| x == id)) }

#[cfg(test)]
mod parked_state_tests {
    use super::*;

    /// A file that finished uploading after its composer was parked goes into the parked
    /// state, and a save of that state (after a resume) carries it.
    #[test]
    fn a_late_attachment_reaches_the_parked_state_and_its_next_save() {
        reset();
        add_attachments(vec![Attachment { blob_id: "b1".into(), name: "one.pdf".into(), mime: "application/pdf".into(), size: 3 }]);
        let mut snap = snapshot();
        reset();
        assert!(attachment_rows().is_empty(), "the next composer starts clean");
        snap.add_attachments(vec![Attachment { blob_id: "b2".into(), name: "two.png".into(), mime: "image/png".into(), size: 4 }]);
        assert_eq!(snap.attachment_count(), 2);
        restore(snap);
        let o = outgoing(&Fields::default());
        assert_eq!(o.attachments.iter().map(|a| a.blob_id.as_str()).collect::<Vec<_>>(), vec!["b1", "b2"]);
        reset();
    }

    /// A From chosen by address keeps its identity when the list is read again in another order,
    /// and is let go when that identity is gone.
    #[test]
    fn a_chosen_from_follows_its_address_through_a_reload() {
        let before = vec!["Robin <robin@example.com>".to_string(), "Work <robin@work.example>".to_string()];
        assert_eq!(chosen_index(&before, "robin@work.example"), Some(1));
        // an identity inserted before it: the index moves with it
        let inserted = vec!["New <new@example.com>".to_string(), before[0].clone(), before[1].clone()];
        assert_eq!(chosen_index(&inserted, "Robin@Work.Example"), Some(2));
        // the identity removed: nothing matches (the window falls back and says so)
        let removed = vec![before[0].clone()];
        assert_eq!(chosen_index(&removed, "robin@work.example"), None);
        assert_eq!(chosen_index(&before, ""), None);
        assert_eq!(chosen_index(&["bare@example.com".to_string()], "bare@example.com"), Some(0));
        // two identities on one address (Alice Test, Alice Sales): the id tells them apart
        let shared = vec!["Alice Test <alice@x>".to_string(), "Alice Sales <alice@x>".to_string()];
        let ids = vec!["a".to_string(), "b".to_string()];
        assert_eq!(chosen_identity(&shared, &ids, "b", "alice@x"), Some(1));
        let swapped = vec![shared[1].clone(), shared[0].clone()];
        assert_eq!(chosen_identity(&swapped, &["b".to_string(), "a".to_string()], "b", "alice@x"), Some(0));
        // the id gone, the address still served: that identity
        assert_eq!(chosen_identity(&shared[..1], &ids[..1], "b", "alice@x"), Some(0));
        assert_eq!(chosen_identity(&shared[..1], &ids[..1], "z", "other@x"), None);
    }

    /// Typing in the body alone changes the autosave's quick fingerprint: the body reaches the
    /// editor through `rte::set_doc`, which used to reset the version, so body-only edits went
    /// unsaved (and unrecovered) until another field changed.
    #[test]
    fn a_body_only_edit_moves_the_quick_fingerprint() {
        let f = Fields { to: "a@b.c".into(), ..Default::default() };
        rte::set_doc(rte::model::Doc::from_text("first"));
        let a = cheap_key(&f);
        rte::set_doc(rte::model::Doc::from_text("first and more"));
        let b = cheap_key(&f);
        assert_ne!(a, b);
        rte::set_doc(rte::model::Doc::default());
    }

    /// A composer opened and closed earlier this session leaves the identity list read; a
    /// recovered draft restored then finds its identity by id (not by its old place): `reset`
    /// kept the ids with the addresses.
    #[test]
    fn a_restore_after_an_earlier_composer_finds_the_identity_by_id() {
        let ids = vec![
            serde_json::json!({"id": "n", "name": "New", "email": "alice@x.test"}),
            serde_json::json!({"id": "b", "name": "Alice Test", "email": "alice@x.test"}),
            serde_json::json!({"id": "c", "name": "Alice Sales", "email": "alice@x.test"}),
        ];
        set_identities("nobody@login.test", "", &ids, &ReplyFrom::default());
        reset();
        assert_eq!(ST.with(|s| s.borrow().identity_ids.len()), 3, "reset keeps the ids with the list");
        set_recovered(Recovered { in_reply_to: vec![], references: vec![], answering: None, forwarding: false, attachments: vec![], draft_id: None, draft_account: None, quoted_inline: vec![] });
        let i = identity_by("c", "alice@x.test").unwrap();
        assert_eq!(identity_id_at(i), "c");
        assert_eq!(from_list()[i], "Alice Sales <alice@x.test>");
        reset();
        clear_identities();
    }

    /// Switching between two identities that share an address is an edit (autosave, Close and
    /// parking see it), and a reopened draft takes the identity named in its From.
    #[test]
    fn two_identities_on_one_address_are_told_apart() {
        let ids = vec![
            serde_json::json!({"id": "b", "name": "Alice Test", "email": "alice@x.test"}),
            serde_json::json!({"id": "c", "name": "Alice Sales", "email": "alice@x.test"}),
        ];
        reset();
        set_identities("nobody@login.test", "", &ids, &ReplyFrom::default());
        let test = identity_by("b", "").unwrap();
        let sales = identity_by("c", "").unwrap();
        let f = |i: usize| Fields { to: "bob@x.test".into(), from_index: i as i32, ..Default::default() };
        assert_ne!(content_key(&f(test)), content_key(&f(sales)), "the identity is part of the content");
        // reopening a draft written as Alice Sales: that identity, not the first on the address
        let reply = ReplyFrom { draft_from: Some(("Alice Sales".into(), "alice@x.test".into())), ..Default::default() };
        let (idx, over) = set_identities("nobody@login.test", "", &ids, &reply);
        assert_eq!(identity_id_at(idx), "c");
        assert!(over.is_none());
        let reply = ReplyFrom { draft_from: Some(("Alice Test".into(), "alice@x.test".into())), ..Default::default() };
        assert_eq!(identity_id_at(set_identities("nobody@login.test", "", &ids, &reply).0), "b");
        // a name no identity has: the first with the address, as before
        let reply = ReplyFrom { draft_from: Some(("Someone".into(), "alice@x.test".into())), ..Default::default() };
        assert!(set_identities("nobody@login.test", "", &ids, &reply).1.is_none());
        reset();
        clear_identities();
    }

    /// A reply parked (or autosaved) before the identities came was saved with no From, so the
    /// server put its first identity on it. When the list arrives and picks the alias the mail
    /// was sent to, that From must still be saved: the autosave stays due and Close saves, where
    /// a draft whose saved copy already had its From is not saved again.
    #[test]
    fn a_from_settled_after_a_from_less_save_is_still_saved() {
        let (before, after) = (11u64, 12u64);
        // the copy on the server was saved before the identities: content `before`
        crate::autosave::reset();
        crate::autosave::start(before, 1, true);
        assert_eq!(settle_after_identities(true), Settle::SaveAgain);
        // nothing moves: the settled From (`after`) is due and not "already saved"
        assert!(crate::autosave::due(after, Some(before), Some(before), crate::autosave::QUIET, false));
        assert!(!crate::autosave::is_saved(after));
        // a draft reopened with its own From: rebased, nothing to save
        crate::autosave::reset();
        crate::autosave::start(before, 1, true);
        assert_eq!(settle_after_identities(false), Settle::Rebase);
        crate::autosave::rebase(after);
        assert!(crate::autosave::is_saved(after));
        assert!(crate::autosave::unedited(after));
        crate::autosave::reset();
    }

    /// A recovered draft's state: its threading, files and draft id, the identities kept.
    #[test]
    fn a_recovered_draft_gets_its_threading_and_keeps_the_identities() {
        reset();
        ST.with(|s| s.borrow_mut().identities = vec!["Robin <robin@example.com>".into()]);
        set_recovered(Recovered {
            in_reply_to: vec!["<m1@x>".into()], references: vec!["<m0@x>".into(), "<m1@x>".into()], answering: Some("e1".into()),
            forwarding: false, attachments: vec![Attachment { blob_id: "b9".into(), ..Default::default() }], draft_id: Some("d3".into()), draft_account: None, quoted_inline: vec![],
        });
        let o = outgoing(&Fields::default());
        assert_eq!(o.in_reply_to, vec!["<m1@x>".to_string()]);
        assert_eq!(o.answering.as_deref(), Some("e1"));
        assert_eq!(o.replaces_draft.as_deref(), Some("d3"));
        assert_eq!(o.attachments.len(), 1);
        assert_eq!(o.from, "robin@example.com");
        assert!(!is_new_message());
        reset();
        ST.with(|s| s.borrow_mut().identities.clear());
    }

    /// The reader shows the files inside a winmail.dat, but a forward, a reply's draft and a
    /// reopened draft carry the winmail.dat itself, by its real blob id (the stand-ins have none).
    #[test]
    fn forwarding_a_winmail_dat_message_carries_the_original_winmail_dat_blob() {
        reset();
        let mut m = serde_json::json!({"id": "M1", "blobId": "BMSG", "subject": "Notes", "sentAt": "2026-12-01T10:00:00Z",
            "from": [{"name": "Ann", "email": "ann@barbican.test"}], "to": [{"email": "me@barbican.test"}]});
        crate::tnef::demo_message(&mut m);
        assert_eq!(crate::tnef::shown_attachments(&m)[0]["name"], "Notes.txt", "the reader lists the file inside");
        assert!(crate::tnef::shown_attachments(&m)[0]["blobId"].is_null());
        assert_eq!(m["attachments"][0]["blobId"], "demo-tnef", "the server's list is kept");
        start(ComposeKind::Forward, Some(&m), "me@barbican.test", &[]);
        let atts = ST.with(|s| s.borrow().attachments.clone());
        assert_eq!(atts.len(), 1);
        assert_eq!((atts[0].blob_id.as_str(), atts[0].name.as_str()), ("demo-tnef", "winmail.dat"));
        assert_eq!(draft_body(&m).attachments.iter().map(|a| a.blob_id.as_str()).collect::<Vec<_>>(), ["demo-tnef"]);
        reset();
    }

    /// v31-xacct: a forward of another account's message carries the original's attachments as
    /// blobs of that account; the window takes them out, carries them and puts them back as blobs
    /// of the sending account, and nothing is marked forwarded here (its id is another message).
    #[test]
    fn a_missing_attachments_mark_is_part_of_the_content() {
        let f = Fields { to: "a@b.c".into(), subject: "Re: x".into(), ..Default::default() };
        let marked = Fields { missing_attachments: Some("plan.pdf".into()), ..f.clone() };
        assert_ne!(content_key(&f), content_key(&marked), "the draft and its recovered copy are written again");
        assert_eq!(outgoing(&marked).missing_attachments.as_deref(), Some("plan.pdf"));
    }

    #[test]
    fn a_reopened_reply_draft_gets_its_original_back() {
        reset();
        let d = serde_json::json!({"id": "d1", "subject": "Re: Plan", "inReplyTo": ["m1@x"], "references": ["m1@x"],
            "keywords": {"$draft": true}, "textBody": [], "bodyValues": {}});
        start_draft(&d);
        assert_eq!(answering(), None);
        assert_eq!(unresolved_reply().as_deref(), Some("m1@x"));
        restore_answering("other@x", None, "o9".into());
        assert_eq!(answering(), None, "a lookup for another message changes nothing");
        restore_answering("m1@x", Some("shared-acc"), "o8".into());
        assert_eq!(answering(), None, "a lookup in another account changes nothing");
        restore_answering("m1@x", None, "o1".into());
        assert_eq!(answering().as_deref(), Some("o1"));
        assert_eq!(unresolved_reply(), None);
        assert_eq!(outgoing(&Fields::default()).answering.as_deref(), Some("o1"));
        reset();
        start_draft(&serde_json::json!({"id": "d2", "subject": "Hi", "keywords": {"$draft": true}}));
        assert_eq!(unresolved_reply(), None, "a new message's draft answers nothing");
    }

    #[test]
    fn another_accounts_forward_takes_its_blobs_out_and_back() {
        reset();
        let m = serde_json::json!({"id": "b7", "subject": "Plan", "sentAt": "2026-12-01T10:00:00Z",
            "from": [{"email": "carol@barbican.test"}], "to": [{"email": "bob@barbican.test"}],
            "attachments": [{"blobId": "BOB-BLOB", "name": "plan.pdf", "type": "application/pdf", "size": 10}]});
        start(ComposeKind::Forward, Some(&m), "alice@barbican.test", &[]);
        assert_eq!(ST.with(|s| s.borrow().answering.clone()).as_deref(), Some("b7"));
        not_answering();
        let (atts, inline) = take_carried();
        assert_eq!(atts.iter().map(|a| a.blob_id.as_str()).collect::<Vec<_>>(), ["BOB-BLOB"]);
        assert!(inline.is_empty());
        assert_eq!(snapshot().attachment_count(), 0, "nothing of the other account's is sent while it is carried");
        let carried: Vec<Attachment> = atts.into_iter().map(|mut a| { a.blob_id = "ALICE-BLOB".into(); a }).collect();
        put_carried(carried, inline);
        let st = ST.with(|s| s.borrow().clone());
        assert_eq!(st.attachments.iter().map(|a| a.blob_id.as_str()).collect::<Vec<_>>(), ["ALICE-BLOB"]);
        assert_eq!(st.answering, None);
        reset();
    }
}
