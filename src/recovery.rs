//! Draft recovery: the text of a draft the server does not hold yet, kept on this machine so a
//! crash or a forced sign-in cannot take it.
//!
//! While a draft (the open composer, or a parked one, `parked`) holds content that is not on the
//! server, it is written to `<profile config>/recovery/drafts.json` (inside the profile's own
//! folder, never outside it): the recipients, subject, text, identity, threading ids and the
//! blob ids of attachments that finished uploading. Once the server holds it (a save landed, it
//! was sent or discarded) its entry goes. On the next start the window offers what is left for the
//! signed-in account: restored as parked drafts (saved to the server at once), or discarded. An
//! explicit sign-out forgets the account's entries. Nothing of a draft is ever logged.
//!
//! The file is written whole or not at all (`settings::write_file`).

use crate::jmap::{Attachment, Outgoing};
use std::collections::HashSet;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

type AttachmentRef = (String, String, String, usize);
type InlineRef = (String, String, String, String, usize);

/// Encoded image bytes held locally until the mail account has a MIME blob for them.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct LocalImage {
    cid: String,
    name: String,
    mime: String,
    data: String,
    error: Option<String>,
}

/// One recovered draft.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// This machine's name for it (`new_id`), the same for its whole life (parked, resumed).
    pub id: String,
    /// The login it belongs to (only that account is offered it).
    pub account: String,
    pub reassigned: bool,
    pub(crate) rich_origin: bool,
    incomplete_shape: bool,
    forward_cid_attachments: Vec<String>,
    /// "Reply", "New message", ... and the message it answers (empty for a new one).
    pub title: String,
    pub of: String,
    /// Qualified source row id (`unified::row_id`) of the answered/forwarded message for Put back.
    pub source_row_id: Option<String>,
    /// The sending identity's address and its place in the identity list, and a typed sender.
    pub from: String,
    pub from_index: usize,
    /// The identity's server id (two identities may share one address).
    pub from_id: String,
    pub from_override: Option<(String, String)>,
    pub sub_address: Option<String>,
    pub read_receipt: bool,
    pub request_dsn: bool,
    pub keywords: Vec<String>,
    pub(crate) assistant_origins: Vec<crate::assistant::tools::mail::MessageId>,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    pub draft_signature: Option<(usize, usize)>,
    body_origin_header: Option<String>,
    // None means a legacy entry or malformed metadata. It cannot replace a server draft.
    pub inline: Option<Vec<InlineRef>>,
    local_images: Vec<LocalImage>,
    pub in_reply_to: Vec<String>,
    pub references: Vec<String>,
    pub answering: Option<String>,
    pub forwarding: bool,
    /// (blob id, name, type, size) of the attachments already uploaded.
    pub attachments: Vec<AttachmentRef>,
    /// References from a different login. They remain local and are never uploaded as blobs.
    unavailable: Vec<AttachmentRef>,
    missing_files: Vec<(String, usize)>,
    pub draft_id: Option<String>,
    pub draft_account: Option<String>,
    pub priority: i8,
    pub classification: Option<crate::classification::Label>,
    /// When it was written (Unix ms).
    pub at: i64,
    /// The answered message's attachments could not be copied in (`Composer::missing`): why.
    pub missing: Option<String>,
}

impl Entry {
    /// The entry for a draft that would go out as `o`.
    pub fn from_outgoing(id: &str, account: &str, title: &str, of: &str, from_index: usize, o: &Outgoing) -> Entry {
        Entry {
            id: id.into(), account: account.into(), reassigned: false, title: title.into(), of: of.into(),
            source_row_id: None,
            rich_origin: o.rich_compose.unwrap_or_else(crate::compose::rich_editor_enabled),
            incomplete_shape: false,
            forward_cid_attachments: o.forward_cid_attachments.clone(),
            from: o.from.clone(), from_index, from_id: o.identity_id.clone().unwrap_or_default(), from_override: o.from_override.clone(),
            sub_address: o.sub_address.clone(), read_receipt: o.read_receipt, request_dsn: o.request_dsn, keywords: o.keywords.clone(), assistant_origins: o.assistant_origins.clone(),
            to: o.to.clone(), cc: o.cc.clone(), bcc: o.bcc.clone(), subject: o.subject.clone(), text: o.text.clone(),
            html: o.html.clone(),
            draft_signature: o.draft_signature,
            body_origin_header: crate::rte::origin::draft_header(&o.text, &o.body_origins),
            inline: Some(o.inline.iter().map(|(cid, part)| {
                (cid.clone(), part.blob_id.clone(), part.name.clone(), part.mime.clone(), part.size)
            }).collect()),
            local_images: Vec::new(),
            in_reply_to: o.in_reply_to.clone(), references: o.references.clone(), answering: o.answering.clone(), forwarding: o.forwarding,
            attachments: o.attachments.iter().map(|a| (a.blob_id.clone(), a.name.clone(), a.mime.clone(), a.size)).collect(),
            // an assistant revision's draft is the user's, never this entry's: a restored entry
            // becomes a draft of its own and leaves that one alone
            draft_id: o.replaces_draft.clone().filter(|_| !o.assistant_revision), draft_account: o.mail_account.clone(), priority: o.priority, classification: o.classification,
            at: chrono::Utc::now().timestamp_millis(),
            missing: o.missing_attachments.clone(), unavailable: Vec::new(), missing_files: o.missing_files.clone(),
        }
    }

    pub(crate) fn keep_local_images<'a>(&mut self, images: impl Iterator<Item = (&'a crate::rte::model::ImageData, Option<&'a str>)>) {
        use base64::Engine;
        self.local_images = images.filter_map(|(image, error)| Some(LocalImage {
            cid: image.cid.clone()?,
            name: image.name.clone(),
            mime: image.mime.clone(),
            data: base64::engine::general_purpose::STANDARD.encode(image.bytes.as_ref()?.as_slice()),
            error: error.map(str::to_string),
        })).collect();
    }

    pub(crate) fn local_image_failures(&self) -> impl Iterator<Item = (&str, &str)> {
        self.local_images.iter().filter_map(|image| Some((image.cid.as_str(), image.error.as_deref()?)))
    }

    fn restore_local_images(&self, doc: &mut crate::rte::model::Doc) {
        use base64::Engine;
        for block in &mut doc.blocks {
            let crate::rte::model::Kind::Image(image) = &mut block.kind else { continue };
            if image.blob_id.is_some() { continue; }
            let Some(local) = self.local_images.iter().find(|local| image.cid.as_deref() == Some(local.cid.as_str())) else { continue };
            if local.data.len() > crate::jmap::DEFAULT_MAX_UPLOAD.div_ceil(3) * 4 { continue; }
            let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&local.data) else { continue };
            if bytes.is_empty() || bytes.len() > crate::jmap::DEFAULT_MAX_UPLOAD { continue; }
            image.size = bytes.len();
            image.bytes = Some(std::sync::Arc::new(bytes));
            image.name.clone_from(&local.name);
            image.mime.clone_from(&local.mime);
        }
    }

    pub fn attachments(&self) -> Vec<Attachment> {
        if self.reassigned { return Vec::new(); }
        if !self.rich_origin {
            return self.attachments.iter().map(|(b, n, m, s)| Attachment {
                blob_id: b.clone(), name: n.clone(), mime: m.clone(), size: *s
            }).collect();
        }
        self.attachments.iter().filter_map(|(blob, name, mime, size)| recover_attachment(blob, name, mime, *size)).collect()
    }

    fn legacy_document(&self) -> (crate::rte::model::Doc, Vec<(String, Attachment)>, bool) {
        use crate::rte::{html, model::{Doc, Kind}};
        let plain = || {
            let mut doc = Doc::from_text(&self.text);
            if let Some(lines) = self.draft_signature { html::restore_signature_lines(&mut doc, lines); }
            doc
        };
        if self.reassigned {
            let doc = self.html.as_deref().map_or_else(plain, |source| {
                let mut doc = Doc { blocks: html::import_with_quotes(&html::clean_draft_html(source)) };
                self.restore_local_images(&mut doc);
                doc.blocks.retain(|block| !matches!(&block.kind, Kind::Image(image) if image.bytes.is_none()));
                if let Some(lines) = self.draft_signature { html::restore_signature_lines(&mut doc, lines); }
                doc
            });
            return (doc, Vec::new(), true);
        }
        let fallback = || (plain(), Vec::new(), false);
        let Some(parts) = self.inline.as_ref() else { return fallback() };
        if self.attachments.iter().any(|(blob, _, mime, _)| blob.is_empty() || mime.is_empty()) { return fallback(); }
        let Some(source) = self.html.as_deref() else {
            return (plain(), Vec::new(), parts.is_empty());
        };
        let cids = html::cid_references(source);
        let mut ids = HashSet::new();
        if parts.iter().any(|(cid, blob, _, mime, _)| {
            cid.is_empty() || blob.is_empty() || mime.is_empty()
                || !cids.contains(cid) || !ids.insert(cid.as_str())
        }) { return fallback(); }
        let inline: Vec<_> = parts.iter().map(|(cid, blob, name, mime, size)| (
            cid.clone(), Attachment { blob_id: blob.clone(), name: name.clone(), mime: mime.clone(), size: *size }
        )).collect();
        let cleaned = html::clean_draft_html_with_cids(source, |cid| ids.contains(cid));
        let mut doc = Doc { blocks: html::import_with_quotes(&cleaned) };
        if let Some(lines) = self.draft_signature { html::restore_signature_lines(&mut doc, lines); }
        let quoted = crate::compose::bind_inline(&mut doc, &inline);
        if inline.iter().any(|(cid, _)| !quoted.iter().any(|(q, _)| q == cid)
            && !doc.blocks.iter().any(|b| matches!(&b.kind, Kind::Image(i) if i.cid.as_ref() == Some(cid) && i.blob_id.is_some()))) {
            return fallback();
        }
        (doc, quoted, true)
    }

    /// Rebuild the editor document and determine whether the saved server version can be replaced.
    pub fn document(&self) -> (crate::rte::model::Doc, Vec<(String, Attachment)>, bool) {
        self.restore_document(&mut HashSet::new())
    }

    fn text_origins(&self) -> Vec<crate::rte::model::OriginSpan> {
        let mut spans = self.body_origin_header.as_deref()
            .and_then(|header| crate::rte::origin::read_draft_header(header, &self.text)).unwrap_or_default();
        if self.html.is_none() { crate::rte::origin::detach_images(&mut spans); }
        spans
    }

    fn restore_document(&self, omitted_quotes: &mut HashSet<String>) -> (crate::rte::model::Doc, Vec<(String, Attachment)>, bool) {
        let _mode = crate::compose::RichEditorScope::for_mode(self.rich_origin);
        let (mut doc, related, complete) = self.restore_body(omitted_quotes);
        let spans = self.text_origins();
        if !spans.is_empty() {
            crate::rte::origin::restore(&mut doc, &self.text, &spans);
        }
        (doc, related, complete)
    }

    fn restore_body(&self, omitted_quotes: &mut HashSet<String>) -> (crate::rte::model::Doc, Vec<(String, Attachment)>, bool) {
        let _mode = crate::compose::RichEditorScope::for_mode(self.rich_origin);
        if !self.rich_origin { return self.legacy_document(); }
        use crate::rte::{html, model::{Doc, Kind}};
        let plain = || {
            let mut doc = Doc::from_text(&self.text);
            if let Some(lines) = self.draft_signature { html::restore_signature_lines(&mut doc, lines); }
            doc
        };
        if self.reassigned {
            let doc = self.html.as_deref().map_or_else(plain, |source| {
                let mut doc = Doc { blocks: html::import_with_quotes(&html::clean_draft_html(source)) };
                doc.blocks.retain(|block| !matches!(block.kind, Kind::Image(_)));
                if let Some(lines) = self.draft_signature { html::restore_signature_lines(&mut doc, lines); }
                doc
            });
            return (doc, Vec::new(), true);
        }
        let attachments_complete = self.attachments.iter().all(|(blob, _, mime, _)| !blob.is_empty() && !mime.is_empty());
        let Some(source) = self.html.as_deref() else {
            return (plain(), Vec::new(), !self.incomplete_shape && attachments_complete && self.inline.as_ref().is_some_and(Vec::is_empty));
        };
        let cids = html::rich_cid_references(source);
        let parts = self.inline.as_deref().unwrap_or_default();
        let mut ids = HashSet::new();
        let inline: Vec<_> = parts.iter().filter_map(|(cid, blob, name, mime, size)| {
            let cid = html::content_id(cid);
            let part = recover_attachment(blob, name, mime, *size)?;
            if cid.is_empty() || !cids.iter().any(|id| id == cid) || !ids.insert(cid) { return None; }
            Some((cid.to_owned(), part))
        }).collect();
        let mut doc = Doc { blocks: html::import_with_quotes(&html::clean_draft_html(source)) };
        if let Some(lines) = self.draft_signature { html::restore_signature_lines(&mut doc, lines); }
        let mut quoted = crate::compose::bind_inline(&mut doc, &inline);
        self.restore_local_images(&mut doc);
        let rendered = html::rich_cid_references(&html::export(&doc));
        quoted.retain(|(cid, _)| rendered.contains(cid));
        let mut owned: HashSet<String> = quoted.iter().map(|(cid, _)| cid.clone()).collect();
        owned.extend(doc.blocks.iter().filter_map(|b| {
            let Kind::Image(image) = &b.kind else { return None; };
            let cid = image.cid.as_ref()?;
            ((image.blob_id.is_some() || image.bytes.is_some()) && rendered.contains(cid)).then(|| cid.clone())
        }));
        if rendered.iter().any(|cid| !owned.contains(cid)) || cids.iter().any(|cid| !owned.contains(cid)) {
            // An absent reference in the original quote can be discarded. A recorded
            // but invalid part or a CID used by the draft itself still protects the server copy.
            for block in &doc.blocks {
                if let Kind::Quoted { html: original, .. } = &block.kind {
                    omitted_quotes.extend(html::rich_cid_references(original).into_iter().filter(|cid| {
                        !owned.contains(cid) && parts.iter().all(|(id, ..)| html::content_id(id) != cid)
                    }));
                }
            }
            for block in &doc.blocks {
                if let Kind::Image(image) = &block.kind {
                    if let Some(cid) = &image.cid { omitted_quotes.remove(cid); }
                }
                for run in &block.runs {
                    if let Some(cid) = run.marks.link.as_deref().and_then(html::rich_cid_url) {
                        omitted_quotes.remove(cid.as_ref());
                    }
                }
            }
            if !omitted_quotes.is_empty() {
                for block in &mut doc.blocks {
                    if let Kind::Quoted { html: original, text, .. } = &mut block.kind {
                        *original = html::clean_quote_html_with_cids(original, |cid| !omitted_quotes.contains(cid));
                        *text = html::remove_cid_suffixes(text, omitted_quotes);
                    }
                }
            }
            html::remove_cid_uses(&mut doc, |cid| !owned.contains(cid));
        }
        let complete = !self.incomplete_shape && self.inline.is_some() && inline.len() == parts.len()
            && attachments_complete
            && parts.iter().all(|(_, _, _, mime, _)| !mime.is_empty())
            && cids.iter().all(|cid| owned.contains(cid) || omitted_quotes.contains(cid))
            && inline.iter().all(|(cid, _)| owned.contains(cid));
        (doc, quoted, complete)
    }

    /// What a save of a recovered draft sends.
    pub fn to_outgoing(&self) -> Outgoing {
        let _mode = crate::compose::RichEditorScope::for_mode(self.rich_origin);
        let mut omitted_quotes = HashSet::new();
        let (mut doc, quoted, complete) = self.restore_document(&mut omitted_quotes);
        for block in &mut doc.blocks {
            if block.kind == crate::rte::model::Kind::Para {
                for run in &mut block.runs {
                    if let std::borrow::Cow::Owned(text) = crate::rte::strip_image_markers(&run.text) {
                        run.text = text;
                    }
                }
            }
        }
        let images = doc.blocks.iter().filter_map(|b| {
            let crate::rte::model::Kind::Image(i) = &b.kind else { return None };
            Some((i.cid.clone()?, Attachment { blob_id: i.blob_id.clone()?, name: i.name.clone(), mime: i.mime.clone(), size: i.size }))
        });
        let inline = if self.html.is_some() { crate::jmap::unique_inline(images.chain(quoted)) } else { Vec::new() };
        let mut attachments = self.attachments();
        if self.rich_origin && !self.reassigned {
            let mut used = HashSet::new();
            for (cid, blob, name, mime, size) in self.inline.iter().flatten() {
                let cid = crate::rte::html::content_id(cid);
                let Some(part) = recover_attachment(blob, name, mime, *size) else { continue; };
                if inline.iter().any(|(retained, bound)| retained == cid && bound == &part) && used.insert(cid) { continue; }
                attachments.push(part);
            }
        }
        let html = self.html.as_ref().filter(|_| complete || self.rich_origin).map(|_| crate::rte::html::export(&doc));
        let mut text = crate::rte::strip_image_markers(&self.text);
        if self.rich_origin {
            let retained = html.as_deref().map(crate::rte::html::rich_cid_references).unwrap_or_default();
            let dangling = self.html.as_deref().map(crate::rte::html::rich_cid_references).unwrap_or_default()
                .into_iter().chain(self.inline.iter().flatten().map(|(cid, ..)| crate::rte::html::content_id(cid).to_owned()))
                .filter(|cid| !retained.contains(cid)).collect::<HashSet<_>>();
            if !dangling.is_empty() {
                text = std::borrow::Cow::Owned(crate::rte::html::remove_cid_suffixes(&text, &dangling));
            }
        }
        let forward_cid_attachments = self.forward_cid_attachments.iter()
            .filter(|cid| inline.iter().any(|(id, _)| id == *cid)).cloned().collect();
        let local: HashSet<_> = doc.blocks.iter().filter_map(|block| match &block.kind {
            crate::rte::model::Kind::Image(image) if image.bytes.is_some() => image.cid.as_deref(),
            _ => None,
        }).collect();
        let missing_files = self.files_for_restore(&omitted_quotes, &local);
        let body_origins = if text == self.text { self.text_origins() } else { Vec::new() };
        Outgoing {
            operation_scope: Some(self.id.clone()),
            rich_compose: Some(self.rich_origin),
            mail_account: (!self.reassigned).then(|| self.draft_account.clone()).flatten(),
            html,
            forward_cid_attachments,
            body_origins,
            inline,
            from: self.from.clone(), to: self.to.clone(), cc: self.cc.clone(), bcc: self.bcc.clone(),
            subject: self.subject.clone(), text: text.into_owned(), attachments,
            in_reply_to: self.in_reply_to.clone(), references: self.references.clone(), answering: (!self.reassigned).then(|| self.answering.clone()).flatten(),
            forwarding: self.forwarding, replaces_draft: self.draft_id.clone().filter(|_| complete && !self.reassigned), priority: self.priority, classification: self.classification,
            from_override: self.from_override.clone(), sub_address: self.sub_address.clone(),
            read_receipt: self.read_receipt, request_dsn: self.request_dsn, keywords: self.keywords.clone(), assistant_origins: self.assistant_origins.clone(),
            identity_id: (!self.reassigned && !self.from_id.is_empty()).then(|| self.from_id.clone()),
            missing_attachments: attachment_warning(&missing_files).or_else(|| self.missing.clone()), missing_files,
            draft_signature: crate::rte::html::signature_lines(&doc),
            ..Default::default()
        }
    }

    fn unavailable(&self) -> Vec<AttachmentRef> {
        let mut refs = self.unavailable.clone();
        if self.reassigned {
            refs.extend(self.attachments.iter().cloned());
            refs.extend(self.inline.iter().flatten().map(|(_, blob, name, mime, size)| (blob.clone(), name.clone(), mime.clone(), *size)));
        }
        refs
    }

    fn files_for_restore(&self, omitted_quotes: &HashSet<String>, local: &HashSet<&str>) -> Vec<(String, usize)> {
        let _mode = crate::compose::RichEditorScope::for_mode(self.rich_origin);
        let mut files = self.missing_files.clone();
        if self.reassigned {
            files.extend(self.attachments.iter().map(|(_, name, _, size)| (name.clone(), *size)));
            files.extend(self.inline.iter().flatten().map(|(_, _, name, _, size)| (name.clone(), *size)));
        } else if self.rich_origin {
            files.extend(self.attachments.iter().filter(|(blob, ..)| blob.is_empty())
                .map(|(_, name, _, size)| (missing_name(name), *size)));
            files.extend(self.inline.iter().flatten().filter(|(_, blob, ..)| blob.is_empty())
                .map(|(cid, _, name, _, size)| (missing_name(if name.is_empty() { cid } else { name }), *size)));
            if let Some(html) = self.html.as_deref() {
                let mut seen = HashSet::new();
                for cid in crate::rte::html::rich_cid_references(html) {
                    if !omitted_quotes.contains(&cid) && !local.contains(cid.as_str())
                        && self.inline.iter().flatten().all(|(id, ..)| crate::rte::html::content_id(id) != cid)
                        && seen.insert(cid.clone()) { files.push((cid, 0)); }
                }
            }
        }
        files
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id, "account": self.account, "reassigned": self.reassigned, "richOrigin": self.rich_origin,
            "incompleteShape": self.incomplete_shape, "forwardCidAttachments": self.forward_cid_attachments,
            "unavailable": self.unavailable, "missingFiles": self.missing_files,
            "title": self.title, "of": self.of, "sourceRowId": self.source_row_id,
            "from": self.from, "fromIndex": self.from_index, "fromId": self.from_id,
            "fromOverride": self.from_override.as_ref().map(|(n, e)| json!([n, e])),
            "subAddress": self.sub_address, "readReceipt": self.read_receipt, "requestDsn": self.request_dsn, "keywords": self.keywords, "assistantOrigins": self.assistant_origins,
            "to": self.to, "cc": self.cc, "bcc": self.bcc, "subject": self.subject, "text": self.text,
            "inReplyTo": self.in_reply_to, "references": self.references, "answering": self.answering, "forwarding": self.forwarding,
            "attachments": self.attachments.iter().map(|(b, n, m, s)| json!([b, n, m, s])).collect::<Vec<_>>(),
            "html": self.html, "inline": self.inline, "localImages": self.local_images, "draftSignature": self.draft_signature,
            "bodyOrigin": self.body_origin_header,
            "draftId": self.draft_id, "draftAccount": self.draft_account, "priority": self.priority, "at": self.at, "missingAttachments": self.missing,
            "classification": self.classification.map(crate::classification::Label::name),
        })
    }

    fn from_json(v: &Value) -> Option<Entry> {
        let origin = v.get("richOrigin").and_then(Value::as_bool);
        let entry = Self::decode(v, origin == Some(true))?;
        if origin.is_some() || !crate::compose::configured_editor_mode() || entry.reassigned
            || !entry.needs_partial_recovery(v) {
            return Some(entry);
        }
        Self::decode(v, true)
    }

    /// Old records have no origin. Keep the legacy result whenever it owns every usable
    /// part and all URL references. Check the raw rows because legacy decoding is atomic.
    fn needs_partial_recovery(&self, v: &Value) -> bool {
        use crate::rte::{html, model::Kind};
        let _mode = crate::compose::RichEditorScope::for_mode(false);
        let (doc, quoted, complete) = self.legacy_document();
        let bound = |cid: &str, blob: Option<&str>| {
            quoted.iter().any(|(id, part)| id == cid && blob.is_none_or(|blob| part.blob_id == blob))
                || doc.blocks.iter().any(|block| matches!(&block.kind, Kind::Image(image)
                    if image.cid.as_deref() == Some(cid) && image.blob_id.as_deref()
                        .is_some_and(|id| blob.is_none_or(|blob| blob == id))))
        };
        v["attachments"].as_array().is_some_and(|parts| {
            self.attachments.len() < parts.len() && parts.iter().any(|part| part[0].as_str().is_some_and(|id| !id.is_empty()))
        }) || v["inline"].as_array().is_some_and(|parts| parts.iter().any(|part| {
            part[1].as_str().filter(|blob| !blob.is_empty())
                .is_some_and(|blob| !bound(part[0].as_str().unwrap_or_default(), Some(blob)))
        })) || self.html.as_deref().is_some_and(|source| {
            html::rich_cid_references(source).iter().any(|cid| !complete || !bound(cid, None))
        })
    }

    fn decode(v: &Value, partial: bool) -> Option<Entry> {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let list = |k: &str| v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        // Round 9 kept already-saved copies in the draft file.
        if v["savedCopy"] == true { return None; }
        let id = v["id"].as_str()?.to_string();
        let attachments: Option<Vec<AttachmentRef>> = if partial {
            v["attachments"].as_array().map(|parts| parts.iter().map(|part| {
                serde_json::from_value(part.clone()).unwrap_or_else(|_| (
                    part[0].as_str().unwrap_or("").into(), part[1].as_str().unwrap_or("").into(), String::new(), part[3].as_u64().unwrap_or(0) as usize
                ))
            }).collect())
        } else {
            serde_json::from_value(v["attachments"].clone()).ok()
        };
        let unavailable: Vec<AttachmentRef> = serde_json::from_value(v["unavailable"].clone()).unwrap_or_default();
        let missing_files = serde_json::from_value(v["missingFiles"].clone()).unwrap_or_else(|_| {
            unavailable.iter().map(|(_, name, _, size)| (name.clone(), *size)).collect()
        });
        Some(Entry {
            id, account: s("account"), reassigned: v["reassigned"] == true,
            rich_origin: partial,
            incomplete_shape: partial && !recovery_shape_valid(v),
            forward_cid_attachments: if partial { list("forwardCidAttachments") } else { Vec::new() },
            title: s("title"), of: s("of"),
            source_row_id: v["sourceRowId"].as_str().filter(|s| !s.is_empty()).map(String::from),
            from: s("from"),
            from_index: v["fromIndex"].as_u64().unwrap_or(0) as usize,
            from_id: s("fromId"),
            from_override: v["fromOverride"].as_array().and_then(|a| Some((a.first()?.as_str()?.to_string(), a.get(1)?.as_str()?.to_string()))),
            sub_address: v["subAddress"].as_str().map(String::from),
            read_receipt: v["readReceipt"].as_bool().unwrap_or(false), request_dsn: v["requestDsn"].as_bool().unwrap_or(false), keywords: list("keywords"), assistant_origins: serde_json::from_value(v["assistantOrigins"].clone()).unwrap_or_default(),
            to: s("to"), cc: s("cc"), bcc: s("bcc"), subject: s("subject"), text: s("text"),
            in_reply_to: list("inReplyTo"), references: list("references"),
            answering: v["answering"].as_str().map(String::from), forwarding: v["forwarding"].as_bool().unwrap_or(false),
            attachments: attachments.clone().unwrap_or_else(|| if partial { vec![AttachmentRef::default()] } else { Vec::new() }),
            unavailable, missing_files,
            html: v["html"].as_str().map(String::from),
            local_images: serde_json::from_value(v["localImages"].clone()).unwrap_or_default(),
            draft_signature: serde_json::from_value(v["draftSignature"].clone()).ok(),
            body_origin_header: v["bodyOrigin"].as_str().map(str::to_owned),
            inline: if partial {
                v["inline"].as_array().map(|parts| {
                    // Keep the other entries even when one record is unreadable.
                    // An empty record marks a partial recovery and prevents replacing the server draft.
                    let inline: Vec<_> = parts.iter().map(|part| serde_json::from_value(part.clone()).unwrap_or_else(|_| (
                        part[0].as_str().unwrap_or("").into(), part[1].as_str().unwrap_or("").into(),
                        part[2].as_str().unwrap_or("").into(), String::new(), part[4].as_u64().unwrap_or(0) as usize
                    ))).collect();
                    inline
                })
            } else {
                (attachments.is_some() && v.get("html").is_some_and(|html| html.is_null() || html.is_string()))
                    .then(|| serde_json::from_value(v["inline"].clone()).ok()).flatten()
            },
            draft_id: v["draftId"].as_str().map(String::from),
            draft_account: v["draftAccount"].as_str().map(String::from),
            priority: v["priority"].as_i64().unwrap_or(0).clamp(-1, 1) as i8,
            classification: v["classification"].as_str().and_then(crate::classification::Label::from_name),
            at: v["at"].as_i64().unwrap_or(0),
            missing: v["missingAttachments"].as_str().map(String::from),
        })
    }
}

#[test]
fn pr69_5_local_recovery_restores_failed_image_bytes_and_error() {
    let _rich = crate::compose::RichEditorScope::enabled();
    let image = crate::rte::clipboard_image(arboard::ImageData { width: 1, height: 1, bytes: vec![5, 6, 7, 255].into() }).unwrap();
    let cid = image.cid.clone().unwrap();
    let doc = crate::rte::model::Doc { blocks: vec![crate::rte::model::Block::new(crate::rte::model::Kind::Image(image.clone()))] };
    let out = Outgoing { html: Some(crate::rte::html::export(&doc)), rich_compose: Some(true), ..Default::default() };
    let mut entry = Entry::from_outgoing("local-image", "account", "Draft", "", 0, &out);
    entry.keep_local_images([(&image, Some("Upload refused"))].into_iter());
    let restored = Entry::from_json(&entry.to_json()).unwrap();
    let (doc, _, _) = restored.document();
    let crate::rte::model::Kind::Image(image_back) = &doc.blocks[0].kind else { panic!("image lost") };
    assert_eq!(image_back.bytes, image.bytes);
    assert_eq!(restored.local_image_failures().collect::<Vec<_>>(), [(cid.as_str(), "Upload refused")]);
    assert!(restored.to_outgoing().missing_files.is_empty());
}

#[test]
fn recovery_entry_round_trips_source_row_id_without_altering_of() {
    let out = Outgoing::default();
    let shared_row = crate::unified::row_id("alice-login", Some("acc-shared-team"), "m-same");
    let mut entry = Entry::from_outgoing("rec-source-row", "alice-login", "Forward", "m-same", 0, &out);
    entry.source_row_id = Some(shared_row.clone());
    let restored = Entry::from_json(&entry.to_json()).unwrap();
    assert_eq!(restored.of, "m-same");
    assert_eq!(restored.source_row_id.as_deref(), Some(shared_row.as_str()));
}

fn recovery_shape_valid(v: &Value) -> bool {
    fn is<T: serde::de::DeserializeOwned>(v: &Value) -> bool { serde_json::from_value::<T>(v.clone()).is_ok() }
    let fields = |keys: &[&str], check: fn(&Value) -> bool| {
        keys.iter().all(|key| v.get(key).is_none_or(check))
    };
    v.get("html").is_some_and(|html| html.is_null() || html.is_string())
        && is::<Vec<AttachmentRef>>(&v["attachments"])
        && is::<Vec<InlineRef>>(&v["inline"])
        && ["id", "account", "from", "to", "cc", "bcc", "subject", "text"].iter().all(|key| v[*key].is_string())
        && fields(&["title", "of", "fromId"], Value::is_string)
        && fields(&["subAddress", "answering", "draftId", "draftAccount", "missingAttachments", "classification"], is::<Option<String>>)
        && fields(&["reassigned", "richOrigin", "readReceipt", "forwarding", "savedCopy"], Value::is_boolean)
        && fields(&["keywords", "inReplyTo", "references", "forwardCidAttachments"], is::<Vec<String>>)
        && fields(&["unavailable"], is::<Vec<AttachmentRef>>)
        && fields(&["missingFiles"], is::<Vec<(String, usize)>>)
        && fields(&["fromOverride"], is::<Option<(String, String)>>)
        && fields(&["draftSignature"], is::<Option<(usize, usize)>>)
        && fields(&["fromIndex"], is::<usize>)
        && fields(&["priority", "at"], Value::is_i64)
        && v.get("incompleteShape").is_none_or(|value| value == false)
}

fn missing_name(name: &str) -> String {
    if name.is_empty() { "Unavailable attachment".into() } else { name.into() }
}

fn recover_attachment(blob: &str, name: &str, mime: &str, size: usize) -> Option<Attachment> {
    (!blob.is_empty()).then(|| Attachment {
        blob_id: blob.into(), name: missing_name(name), size,
        mime: if mime.is_empty() { "application/octet-stream".into() } else { mime.into() },
    })
}

/// A new entry name: unique on this machine (process, time, a counter).
pub fn new_id() -> String {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!("{}-{}-{}", std::process::id(), chrono::Utc::now().timestamp_millis(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst))
}

/// The store of the current profile.
fn path() -> PathBuf { crate::account_data_dir().join("recovery").join("drafts.json") }

pub(crate) fn read_at(p: &Path) -> Vec<Entry> { read_checked(p).unwrap_or_default() }

fn saved_marks_path(path: &Path) -> PathBuf { path.with_file_name("saved-drafts.json") }

fn saved_marks(path: &Path) -> std::io::Result<Map<String, Value>> {
    match std::fs::read_to_string(saved_marks_path(path)) {
        Ok(text) => serde_json::from_str(&text).map_err(std::io::Error::other),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(error) => Err(error),
    }
}

/// Use the recorded revision, since later unsaved edits can reuse the same recovery ID.
fn saved_mark_key(record: &Value) -> String {
    use sha2::Digest;
    crate::hex_lower(sha2::Sha256::digest(record.to_string().as_bytes()))
}

fn saved_record(record: &Value, marks: &Map<String, Value>) -> bool {
    record["savedCopy"] == true || (!marks.is_empty() && marks.contains_key(&saved_mark_key(record)))
}

fn read_checked(p: &Path) -> std::io::Result<Vec<Entry>> {
    let marks = saved_marks(p)?;
    let items = read_items_at(p)?;
    Ok(items.iter().filter(|record| !saved_record(record, &marks)).filter_map(Entry::from_json).collect())
}

fn read_items_at(p: &Path) -> std::io::Result<Vec<Value>> {
    let text = match std::fs::read_to_string(p) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error),
    };
    let mut value: Value = serde_json::from_str(&text).map_err(std::io::Error::other)?;
    value.get_mut("drafts").and_then(Value::as_array_mut).map(std::mem::take)
        .ok_or_else(|| std::io::Error::other("Draft recovery entries are missing."))
}

fn write_items_at(p: &Path, items: Vec<Value>) -> std::io::Result<()> {
    if items.is_empty() {
        return match std::fs::remove_file(p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
    }
    crate::settings::write_file(p, &Map::from_iter([("drafts".into(), Value::Array(items))]))
}

fn write_at(p: &Path, all: &[Entry]) -> std::io::Result<()> {
    write_items_at(p, all.iter().map(Entry::to_json).collect())
}

pub(crate) fn put_at(p: &Path, mut e: Entry) -> std::io::Result<()> {
    let mut all = read_checked(p)?;
    match all.iter_mut().find(|x| x.id == e.id) {
        Some(previous) if previous.account != e.account => {
            return Err(std::io::Error::other("The recovered draft changed accounts."));
        }
        Some(previous) => {
            e.unavailable = previous.unavailable();
            *previous = e;
        }
        None => all.push(e),
    }
    write_at(p, &all)
}

pub fn attachment_warning(missing: &[(String, usize)]) -> Option<String> {
    let names = missing.iter().map(|(name, _)| name).map(|name| {
        name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>()
    }).collect::<Vec<_>>();
    match names.as_slice() {
        [] => None,
        [name] => Some(format!("Attachment {name} needs re-adding")),
        _ => Some(format!("Attachments {} need re-adding", names.join(", "))),
    }
}

/// Each newly attached file fulfils at most one missing part with the same name and size.
fn note_attachments<'a>(missing: &mut Vec<(String, usize)>, added: impl IntoIterator<Item = &'a Attachment>) {
    for part in added.into_iter().filter(|part| !part.blob_id.is_empty()) {
        if let Some(i) = missing.iter().position(|(name, size)| *name == part.name && *size == part.size) {
            missing.remove(i);
        }
    }
}

/// Calculate the missing-file header from the attachments that will actually be saved.
pub fn draft_missing<'a>(warning: Option<&str>, expected: &[(String, usize)], added: impl IntoIterator<Item = &'a Attachment>)
    -> (Option<String>, Vec<(String, usize)>)
{
    if expected.is_empty() { return (warning.map(str::to_owned), Vec::new()); }
    let mut missing = expected.to_vec();
    note_attachments(&mut missing, added);
    (attachment_warning(&missing), missing)
}

fn remove_at(p: &Path, id: &str) -> std::io::Result<()> {
    let all = read_checked(p)?;
    if !all.iter().any(|x| x.id == id) { return Ok(()); }
    write_at(p, &all.into_iter().filter(|x| x.id != id).collect::<Vec<_>>())
}

fn confirm_saved_at(p: &Path, id: &str, draft: &str,
    remove: impl FnOnce(&Path, &str) -> std::io::Result<()>) -> std::io::Result<()>
{
    if remove(p, id).is_ok() { return Ok(()); }
    let items = read_items_at(p)?;
    let Some(record) = items.iter().find(|record| record["id"] == id) else { return Ok(()); };
    let mut marks = saved_marks(p)?;
    marks.insert(saved_mark_key(record), json!(draft));
    // A file open without delete sharing may also refuse replacement. Store the mark beside it.
    crate::settings::write_file(&saved_marks_path(p), &marks)
}

/// The server confirmed this revision. A failed removal leaves a durable marker which recovery
/// readers skip, even if startup cannot yet clean up the marked record.
pub fn confirm_saved(id: &str, draft: &str) -> std::io::Result<()> {
    if id.is_empty() { return Ok(()); }
    let path = path();
    let _lock = lock_at(&path)?;
    confirm_saved_at(&path, id, draft, remove_at)
}

fn prune_saved_at(path: &Path) -> std::io::Result<()> {
    let marks_path = saved_marks_path(path);
    if !path.try_exists()? && !marks_path.try_exists()? { return Ok(()); }
    let _lock = lock_at(path)?;
    let mut items = read_items_at(path)?;
    let marks = saved_marks(path)?;
    let before = items.len();
    items.retain(|record| !saved_record(record, &marks));
    if before != items.len() { write_items_at(path, items)?; }
    match std::fs::remove_file(marks_path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub fn prune_saved() -> std::io::Result<()> { prune_saved_at(&path()) }

#[cfg(test)]
fn forget_at(p: &Path, account: &str) {
    let all = read_at(p);
    if !all.iter().any(|x| x.account == account) { return; }
    let _ = write_at(p, &all.into_iter().filter(|x| x.account != account).collect::<Vec<_>>());
}

pub(crate) const CLEANUP_FAILED: &str = "Draft saved, but local recovery could not be updated.";

pub(crate) const WRITE_FAILED: &str = "Could not save draft recovery. Retrying…";

/// Writes (or replaces) entry `e`.
pub fn put(e: Entry) -> std::io::Result<()> {
    if !crate::login_store::valid_id(&e.account) {
        return Err(std::io::Error::other("Draft recovery needs a login ID."));
    }
    let path = path();
    let _lock = lock_at(&path)?;
    put_at(&path, e)
}
/// The server holds draft `id` now, or it is gone on purpose: its entry goes.
pub fn remove(id: &str) { let _ = remove_checked(id); }
pub(crate) fn remove_checked(id: &str) -> std::io::Result<()> {
    if id.is_empty() { return Ok(()); }
    let path = path();
    let _lock = lock_at(&path)?;
    remove_at(&path, id)
}

pub(crate) fn lock_at(path: &Path) -> std::io::Result<std::fs::File> {
    let dir = path.parent().ok_or_else(|| std::io::Error::other("Draft recovery folder is missing."))?;
    std::fs::create_dir_all(dir)?;
    let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join("drafts.lock"))?;
    file.lock()?;
    Ok(file)
}
/// What is left for `account`, oldest first, less the drafts this window holds (`live` ids).
pub fn left_for(account: &str, live: &[String]) -> Vec<Entry> {
    left_at(&path(), account, live)
}

fn left_at(path: &Path, account: &str, live: &[String]) -> Vec<Entry> {
    let mut v: Vec<Entry> = read_at(path).into_iter().filter(|e| e.account == account && !live.contains(&e.id)).collect();
    v.sort_by_key(|e| e.at);
    v
}

pub fn unsent_count(login: &str) -> std::io::Result<usize> {
    Ok(read_checked(&path())?.iter().filter(|draft| draft.account == login).count())
}

pub fn removal_warning(count: usize) -> String {
    format!("{count} unsent drafts are saved only on this computer.\nThey'll stay in Recover drafts.")
}

fn removed_at(path: &Path, inventory: &[crate::oauth::LoginId]) -> std::io::Result<Vec<Entry>> {
    let mut drafts = read_checked(path)?;
    drafts.retain(|draft| !inventory.iter().any(|row| row.key == draft.account));
    drafts.sort_by_key(|draft| draft.at);
    Ok(drafts)
}

pub fn removed() -> std::io::Result<(Vec<Entry>, Vec<crate::oauth::LoginId>)> {
    crate::oauth::with_inventory(|rows| Ok((removed_at(&path(), rows)?,
        rows.iter().filter(|row| row.verified_descriptor()).cloned().collect())))
        .map_err(|_| std::io::Error::other("Could not verify saved accounts."))?
}

fn restore_at(path: &Path, id: &str, login: &str, inventory: &[crate::oauth::LoginId]) -> std::io::Result<bool> {
    let Some(target) = inventory.iter().find(|row| row.key == login && row.verified_descriptor()) else { return Ok(false); };
    let _lock = lock_at(path)?;
    let mut drafts = read_checked(path)?;
    let Some(draft) = drafts.iter_mut().find(|draft| draft.id == id
        && !inventory.iter().any(|row| row.key == draft.account)) else { return Ok(false); };
    // Preserve the record. Server-specific references are omitted only when preparing the message for a different login.
    draft.account.clone_from(&target.key);
    draft.reassigned = true;
    write_at(path, &drafts)?;
    Ok(true)
}

pub fn restore_removed(id: &str, login: &str) -> std::io::Result<bool> {
    crate::oauth::with_inventory(|rows| restore_at(&path(), id, login, rows))
        .map_err(|_| std::io::Error::other("Could not verify saved accounts."))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mdmail-recovery-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("recovery").join("drafts.json")
    }

    fn sample(id: &str, account: &str) -> Entry {
        let o = Outgoing {
            from: "robin@example.com".into(), to: "Ada <ada@example.com>".into(), subject: "Re: Lunch".into(), text: "Yes, Friday.\n\n> Lunch?".into(),
            in_reply_to: vec!["<m1@x>".into()], references: vec!["<m0@x>".into(), "<m1@x>".into()], answering: Some("e1".into()),
            attachments: vec![Attachment { blob_id: "b1".into(), name: "a.pdf".into(), mime: "application/pdf".into(), size: 12 }],
            replaces_draft: Some("d7".into()), priority: 1, from_override: Some(("Robin".into(), "r@x.org".into())),
            ..Default::default()
        };
        let o = Outgoing { identity_id: Some("ident-b".into()), ..o };
        Entry::from_outgoing(id, account, "Reply", "e1", 2, &o)
    }

    #[test]
    fn a_failed_recovery_delete_marks_the_confirmed_save_and_startup_never_offers_it() {
        let path = tmp("confirmed-delete-failure");
        let login = crate::login_store::new_id();
        put_at(&path, sample("saved", &login)).unwrap();
        put_at(&path, sample("unsaved", &login)).unwrap();
        #[cfg(windows)]
        let blocked = {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_SHARE_READ alone: the source is readable, but cannot be replaced or deleted.
            let blocked = std::fs::OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
            confirm_saved_at(&path, "saved", "server-draft", remove_at).unwrap();
            assert!(prune_saved_at(&path).is_err(), "the mark survives a failed startup cleanup");
            blocked
        };
        #[cfg(not(windows))]
        confirm_saved_at(&path, "saved", "server-draft", |_, _| {
            Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "fixture deletion failed"))
        }).unwrap();

        let items = read_items_at(&path).unwrap();
        assert_eq!(saved_marks(&path).unwrap()[&saved_mark_key(&items[0])], "server-draft");
        assert_eq!(left_at(&path, &login, &[]).iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>(), ["unsaved"]);
        assert_eq!(removed_at(&path, &[]).unwrap().len(), 1);
        #[cfg(windows)]
        drop(blocked);
        prune_saved_at(&path).unwrap();
        let items = read_items_at(&path).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"], "unsaved");
        assert!(!saved_marks_path(&path).exists());
    }

    #[test]
    fn a_confirmed_save_followed_by_webmail_deletion_is_not_offered_after_restart() {
        let path = tmp("save-delete-restart");
        let login = crate::login_store::new_id();
        let mut draft = sample("recovery", &login);
        draft.from = "ann@example.test".into();
        draft.from_override = None;
        draft.reassigned = true;
        draft.attachments = vec![("foreign-blob".into(), "budget.pdf".into(), "application/pdf".into(), 12)];
        put_at(&path, draft.clone()).unwrap();
        assert_eq!(left_at(&path, &login, &[]).len(), 1);

        let server = std::sync::Arc::new(std::sync::Mutex::new(None));
        let remote = server.clone();
        let client = crate::jmap::Client::fake("https://fixture.example.test", "A", &[], move |calls| {
            Ok(calls.as_array().unwrap().iter().map(|call| match call[0].as_str().unwrap() {
                "Email/get" if call[2] == "state" => json!([call[0], {"state":"initial", "list":[]}, call[2]]),
                "Identity/get" => json!(["Identity/get", {"list":[{"id":"i","email":"ann@example.test"}]}, call[2]]),
                "Mailbox/get" => json!(["Mailbox/get", {"list":[{"id":"d","role":"drafts"}]}, call[2]]),
                "Email/set" if call[1]["create"].is_object() => {
                    let mut draft = call[1]["create"]["d"].clone();
                    draft["id"] = json!("server-draft");
                    *remote.lock().unwrap() = Some(draft);
                    json!(["Email/set", {"created":{"d":{"id":"server-draft"}}}, call[2]])
                }
                "Email/set" => {
                    assert_eq!(call[1]["destroy"], json!(["server-draft"]));
                    *remote.lock().unwrap() = None;
                    json!(["Email/set", {"destroyed":["server-draft"]}, call[2]])
                }
                method => panic!("unexpected fixture method {method}"),
            }).collect())
        });
        let outgoing = draft.to_outgoing();
        assert_eq!(client.save_draft(&outgoing, None, &Default::default()).unwrap(), "server-draft");
        remove_at(&path, &draft.id).unwrap();
        let sent = crate::jmap::build_email_object(&outgoing, &json!({"id":"i","email":"ann@example.test"}), "sent", false, "ann@example.test").unwrap();
        assert!(crate::compose::missing_mark(&sent).is_none());
        let saved = server.lock().unwrap().clone().unwrap();
        let header = saved[format!("header:{}:asText", crate::jmap::MISSING_HEADER)].as_str().unwrap();
        let from_server = json!({"headers":[{"name": crate::jmap::MISSING_HEADER, "value": format!(" {}\r\n  {}", &header[..10], &header[10..])}]});
        let mut names = crate::compose::missing_files(&from_server);
        assert_eq!(names, [("budget.pdf".into(), 12)]);
        assert_eq!(crate::compose::missing_mark(&saved).as_deref(), Some("Attachment budget.pdf needs re-adding"));
        assert!(!saved.to_string().contains("foreign-blob"));
        note_attachments(&mut names, &[Attachment { blob_id:"new-blob".into(), name:"budget.pdf".into(), mime:"application/pdf".into(), size:12 }]);
        assert!(names.is_empty());

        client.destroy(&["server-draft".into()]).unwrap();
        assert!(server.lock().unwrap().is_none());
        assert!(left_at(&path, &login, &[]).is_empty());
        assert!(removed_at(&path, &[]).unwrap().is_empty());
    }

    #[test]
    fn round_nine_saved_copies_are_never_recovery_candidates() {
        let path = tmp("round-nine-copy");
        let login = crate::login_store::new_id();
        let mut saved = sample("saved", &login).to_json();
        saved["savedCopy"] = json!(true);
        crate::settings::write_file(&path, json!({"drafts":[saved, sample("unsaved", &login).to_json()]})
            .as_object().unwrap()).unwrap();
        let found = left_at(&path, &login, &[]);
        assert_eq!(found.iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>(), ["unsaved"]);
        assert_eq!(removed_at(&path, &[]).unwrap(), found);
    }

    #[test]
    fn removed_account_drafts_are_offered_once_and_only_restore_to_a_verified_login() {
        let path = tmp("removed-restore");
        let account = |key: &str, server: &str| crate::oauth::LoginId::from_entry(&json!({
            "loginId": key, "user": "mail", "server": server, "kind": "password", "accountIds": ["1"]
        }));
        let removed = crate::login_store::new_id();
        let good = account(&crate::login_store::new_id(), "https://mx.example.test/other");
        let broken = account(&crate::login_store::new_id(), "");
        let inventory = vec![good.clone(), broken.clone()];
        let mut original = sample("previous", &removed);
        original.classification = crate::classification::Label::from_name("Confidential");
        assert!(original.classification.is_some());
        original.html = Some("<p><strong>Confidential update</strong></p>".into());
        original.read_receipt = true;
        put_at(&path, original.clone()).unwrap();
        put_at(&path, sample("incorrect-username-key", "mail")).unwrap();
        put_at(&path, sample("current", &good.key)).unwrap();
        assert_eq!(removed_at(&path, &inventory).unwrap().iter().map(|d| d.id.as_str()).collect::<Vec<_>>(),
            ["previous", "incorrect-username-key"]);
        assert!(put(sample("invalid", "mail")).is_err());
        assert!(!restore_at(&path, "previous", &broken.key, &inventory).unwrap());
        assert!(!restore_at(&path, "current", &good.key, &inventory).unwrap());
        assert!(restore_at(&path, "previous", &good.key, &inventory).unwrap());
        let restored = read_checked(&path).unwrap().into_iter().find(|draft| draft.id == "previous").unwrap();
        let mut expected = original;
        expected.account = good.key.clone();
        expected.reassigned = true;
        assert_eq!(restored, expected);
        let outgoing = restored.to_outgoing();
        assert!(outgoing.html.unwrap().contains("<strong>Confidential update</strong>"));
        assert_eq!(outgoing.classification, expected.classification);
        assert_eq!(outgoing.priority, 1);
        assert!(outgoing.read_receipt);
        assert!(outgoing.replaces_draft.is_none() && outgoing.answering.is_none() && outgoing.identity_id.is_none());
        assert!(outgoing.attachments.is_empty());
        assert!(outgoing.missing_attachments.unwrap().contains("a.pdf"));
        assert_eq!(removed_at(&path, &inventory).unwrap().len(), 1);
        assert_eq!(removal_warning(2).lines().collect::<Vec<_>>(), ["2 unsent drafts are saved only on this computer.", "They'll stay in Recover drafts."]);
    }

    #[test]
    fn an_unwritable_recovery_path_returns_failure_and_accepts_the_same_entry_on_retry() {
        let path = tmp("write-retry");
        let dir = path.parent().unwrap();
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        std::fs::write(dir, "block the recovery directory").unwrap();
        let entry = sample("retry", "a@x");
        assert!(put_at(&path, entry.clone()).is_err());
        assert!(!path.is_file());
        std::fs::remove_file(dir).unwrap();
        put_at(&path, entry.clone()).unwrap();
        assert_eq!(read_at(&path)[0].id, entry.id);
    }

    #[test]
    fn a_missing_quoted_picture_keeps_rich_html_and_replaces_the_same_draft() {
        for rich_origin in [false, true] {
            missing_quoted_picture(rich_origin);
        }
    }

    fn missing_quoted_picture(rich_origin: bool) {
        let _off_after_restart = crate::compose::RichEditorScope::for_mode(false);
        let mut out = sample("img", "a").to_outgoing();
        out.rich_compose = Some(rich_origin);
        out.html = Some(concat!(
            "<p><strong>Edited</strong></p><blockquote type=\"cite\">",
            "<div background=\"cid:missing\" style=\"color:red;background-image:url(cid:missing)\">Quoted</div>",
            "<img src=\"cid:missing\"><img src=\"cid:keep\"></blockquote>"
        ).into());
        out.inline = vec![("keep".into(), Attachment {
            blob_id: "image-blob".into(), name: "logo.png".into(), mime: "image/png".into(), size: 123,
        })];
        let path = tmp(if rich_origin { "missing-quote-image-rich" } else { "missing-quote-image" });
        let entry = Entry::from_outgoing("img", "a", "Reply", "e1", 0, &out);
        put_at(&path, entry).unwrap();
        let recovered = read_at(&path)[0].to_outgoing();
        assert_eq!(recovered.replaces_draft.as_deref(), Some("d7"));
        assert_eq!(recovered.rich_compose, Some(rich_origin));
        assert!(recovered.missing_files.is_empty());
        assert!(recovered.missing_attachments.is_none());
        let html = recovered.html.unwrap();
        assert!(html.contains("<strong>Edited</strong>"));
        assert!(html.contains("color:red") && html.contains("Quoted"));
        assert!(html.contains("cid:keep") && !html.contains("cid:missing"));
        assert_eq!(recovered.inline.len(), 1);
        assert_eq!(recovered.inline[0].0, "keep");
        assert_eq!(recovered.inline[0].1.blob_id, "image-blob");
    }

    #[test]
    fn image_recovery_keeps_the_blocks_and_checks_every_part_before_replacing() {
        let mut out = sample("img", "a").to_outgoing();
        out.html = Some("<p>Edited</p><img src=\"cid:logo@example.test\">".into());
        out.inline = vec![("logo@example.test".into(), Attachment {
            blob_id: "image-blob".into(), name: "logo.png".into(), mime: "image/png".into(), size: 123,
        })];
        let entry = Entry::from_outgoing("img", "a", "Draft", "", 0, &out);
        let path = tmp("image");
        put_at(&path, entry.clone()).unwrap();
        let out = read_at(&path).remove(0).to_outgoing();
        assert_eq!(out.replaces_draft.as_deref(), Some("d7"));
        assert_eq!(out.inline[0].1.size, 123);
        assert!(out.html.unwrap().contains("cid:logo@example.test"));
        let mut bad = entry.to_json();
        bad["inline"][0][1] = json!("");
        assert!(Entry::from_json(&bad).unwrap().to_outgoing().replaces_draft.is_none());
        bad.as_object_mut().unwrap().remove("inline");
        assert!(Entry::from_json(&bad).unwrap().to_outgoing().replaces_draft.is_none());
    }

    #[test]
    fn crash_recovery_keeps_valid_inline_parts_and_html_when_another_blob_is_missing() {
        let mut out = sample("partial-image", "account").to_outgoing();
        out.rich_compose = Some(true);
        out.html = Some(r#"<p><strong>Edited</strong> cid:literal</p><img src="CID:team&#39;s-chart@example.test"><img src="cid:chart%2FQ1@example.test"><img src="cid:missing" alt="Missing chart">"#.into());
        out.inline = [
            ("team's-chart@example.test", "team-blob"),
            ("chart/Q1@example.test", "quarter-blob"),
            ("missing", ""),
        ].into_iter().map(|(cid, blob)| (cid.into(), Attachment {
            blob_id: blob.into(), name: "Chart.png".into(), mime: "image/png".into(), size: 5,
        })).collect();
        {
            let _rich = crate::compose::RichEditorScope::enabled();
            let mut entry = Entry::from_outgoing("partial-image", "account", "Draft", "", 0, &out).to_json();
            entry["inline"][2] = json!({"unreadable":true});
            let entry = Entry::from_json(&entry).unwrap();
            let path = tmp("partial-image");
            put_at(&path, entry).unwrap();
            let saved = read_at(&path).remove(0).to_outgoing();
            assert!(saved.replaces_draft.is_none());
            let body = saved.html.as_deref().unwrap();
            assert!(body.contains("<strong>Edited</strong>") && body.contains("Missing chart") && !body.contains("cid:missing"));
            let wire = crate::jmap::build_email_object(&saved, &json!({"email":"sender@example.test"}), "drafts", true, "sender@example.test").unwrap();
            let mixed = &wire["bodyStructure"]["subParts"];
            let parts = &mixed[0]["subParts"][1]["subParts"];
            assert_eq!(parts[1]["blobId"], "team-blob");
            assert_eq!(parts[2]["blobId"], "quarter-blob");
            assert_eq!(parts.as_array().unwrap().len(), 3);
            assert_eq!(mixed[1]["blobId"], "b1");
        }
    }

    #[test]
    fn a_recovered_empty_blob_requires_the_missing_attachment_warning() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut out = sample("broken-contract", "account").to_outgoing();
        out.html = Some("<p><strong>Contract draft</strong></p>".into());
        out.attachments.push(Attachment { name: "Contract.pdf".into(), mime: "application/pdf".into(),
            size: 15, ..Default::default() });
        let path = tmp("broken-contract");
        put_at(&path, Entry::from_outgoing("broken-contract", "account", "Draft", "", 0, &out)).unwrap();
        let recovered = read_at(&path).remove(0).to_outgoing();
        assert_eq!(recovered.missing_files, [("Contract.pdf".into(), 15)]);
        assert!(recovered.missing_attachments.as_deref().unwrap().contains("Contract.pdf"));
        assert_eq!(recovered.attachments.iter().map(|part| part.blob_id.as_str()).collect::<Vec<_>>(), ["b1"]);
        assert!(recovered.replaces_draft.is_none());
    }

    #[test]
    fn a_rich_origin_link_keeps_its_mime_part_after_a_restart_with_the_flag_off() {
        let _default = crate::compose::RichEditorScope::for_mode(false);
        let mut out = sample("linked-contract", "account").to_outgoing();
        out.rich_compose = Some(true);
        out.html = Some(r#"<p><a href="cid:contract">Read Contract.pdf</a></p>"#.into());
        out.forward_cid_attachments.push("contract".into());
        out.inline.push(("contract".into(), Attachment { blob_id: "contract-blob".into(),
            name: "Contract.pdf".into(), mime: "application/pdf".into(), size: 15 }));
        let path = tmp("linked-contract");
        put_at(&path, Entry::from_outgoing("linked-contract", "account", "Draft", "", 0, &out)).unwrap();
        let recovered = read_at(&path).remove(0).to_outgoing();
        assert!(recovered.missing_files.is_empty());
        assert_eq!(recovered.forward_cid_attachments, ["contract"]);
        assert_eq!(recovered.replaces_draft.as_deref(), Some("d7"));
        assert!(recovered.html.as_deref().unwrap().contains("Read Contract.pdf"));
        assert!(recovered.html.as_deref().unwrap().contains("cid:contract"));
        let wire = crate::jmap::build_email_object(&recovered, &json!({"email":"self@example.test"}), "drafts", true, "self@example.test").unwrap();
        let part = &wire["bodyStructure"]["subParts"][0]["subParts"][1]["subParts"][1];
        assert_eq!(part["blobId"], "contract-blob");
        assert_eq!(part["name"], "Contract.pdf");
        assert_eq!(part["disposition"], "inline");
    }

    #[test]
    fn default_origin_and_unmarked_records_take_the_legacy_recovery_path_with_the_flag_off() {
        let _default = crate::compose::RichEditorScope::for_mode(false);
        let mut out = sample("default-origin", "account").to_outgoing();
        out.rich_compose = Some(false);
        out.html = Some(r#"<p>Literal cid:unused</p><p><a href="cid:signature-file">Card</a></p>"#.into());
        out.inline.push(("signature-file".into(), Attachment { blob_id:"signature-blob".into(),
            name:"Card.pdf".into(), mime:"application/pdf".into(), size:5 }));
        let entry = Entry::from_outgoing("default-origin", "account", "Draft", "", 0, &out);
        let mut stored = entry.to_json();
        assert_eq!(stored["richOrigin"], false);
        for explicit in [true, false] {
            if !explicit { stored.as_object_mut().unwrap().remove("richOrigin"); }
            let recovered = Entry::from_json(&stored).unwrap().to_outgoing();
            assert_eq!(recovered.rich_compose, Some(false));
            assert!(recovered.html.is_none() && recovered.inline.is_empty());
            assert!(recovered.missing_files.is_empty() && recovered.replaces_draft.is_none());
            assert_eq!(recovered.attachments[0].blob_id, "b1");
        }

        let mut intact = sample("old-intact", "account").to_json();
        intact.as_object_mut().unwrap().remove("richOrigin");
        let recovered = Entry::from_json(&intact).unwrap().to_outgoing();
        assert_eq!(recovered.rich_compose, Some(false));
        assert_eq!(recovered.replaces_draft.as_deref(), Some("d7"));
        assert_eq!(recovered.attachments[0].blob_id, "b1");
    }

    #[test]
    fn flag_off_unmarked_reply_keeps_a_percent_escaped_cid_verbatim() {
        use crate::rte::{html, model::{Block, Doc, Kind}};
        let _default = crate::compose::RichEditorScope::for_mode(false);
        let doc = Doc { blocks: vec![Block::para("Thanks"), Block::new(Kind::Quoted {
            html: r#"<p>Original <img src="cid:a%2Fb"></p>"#.into(), text: "Original".into(), open: false, cite: true,
        })] };
        let out = Outgoing {
            html: Some(html::export(&doc)), text: html::to_text(&doc), replaces_draft: Some("saved-reply".into()),
            inline: vec![("a%2Fb".into(), Attachment { blob_id: "chart-blob".into(), name: "Chart.png".into(),
                mime: "image/png".into(), size: 16 })], ..Default::default()
        };
        let mut record = Entry::from_outgoing("old-reply", "account", "Reply", "", 0, &out).to_json();
        record.as_object_mut().unwrap().remove("richOrigin");
        let recovered = Entry::from_json(&record).unwrap().to_outgoing();
        assert_eq!(recovered.rich_compose, Some(false));
        assert_eq!(recovered.replaces_draft.as_deref(), Some("saved-reply"));
        assert!(recovered.missing_files.is_empty());
        let wire = crate::jmap::build_email_object(&recovered, &json!({"email":"self@example.test"}), "drafts", true, "self@example.test").unwrap();
        assert!(wire["bodyValues"]["h"]["value"].as_str().unwrap().contains("cid:a%2Fb"));
        assert_eq!(wire["bodyValues"]["t"]["value"], out.text);
        let part = &wire["bodyStructure"]["subParts"][1]["subParts"][1];
        assert_eq!(part["cid"], "a%2Fb");
        assert_eq!(part["blobId"], "chart-blob");
    }

    #[test]
    fn flag_on_unmarked_recovery_retains_usable_linked_files_and_reports_unbound_references() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let out = Outgoing { html: Some(r#"<p><a href="CID:contract%2FQ1">Read Contract.pdf</a> <a href="cid:missing">Other file</a></p>"#.into()),
            text: "Read Contract.pdf <CID:contract%2FQ1> Other file <cid:missing>".into(), replaces_draft: Some("older-draft".into()),
            inline: vec![("contract/Q1".into(), Attachment { blob_id: "contract-blob".into(),
                name: "Contract.pdf".into(), mime: "application/pdf".into(), size: 15 })], ..Default::default() };
        let mut record = Entry::from_outgoing("old-rich", "account", "Draft", "", 0, &out).to_json();
        record.as_object_mut().unwrap().remove("richOrigin");
        let recovered = Entry::from_json(&record).unwrap().to_outgoing();
        assert_eq!(recovered.rich_compose, Some(true));
        assert!(recovered.replaces_draft.is_none());
        assert_eq!(recovered.missing_files, [("missing".into(), 0)]);
        let wire = crate::jmap::build_email_object(&recovered, &json!({"email":"self@example.test"}), "drafts", true, "self@example.test").unwrap();
        let part = &wire["bodyStructure"]["subParts"][1]["subParts"][1];
        assert_eq!(part["blobId"], "contract-blob");
        assert_eq!(part["cid"], "contract/Q1");
        assert!(!wire["bodyValues"]["h"]["value"].as_str().unwrap().contains("cid:missing"));
        assert_eq!(wire["bodyValues"]["t"]["value"], "Read Contract.pdf <CID:contract%2FQ1> Other file");

        record["html"] = json!(r#"<p><a href="cid:contract%2FQ1">Read Contract.pdf</a></p>"#);
        record["text"] = json!("Read Contract.pdf <cid:contract%2FQ1>");
        let recovered = Entry::from_json(&record).unwrap().to_outgoing();
        assert_eq!(recovered.replaces_draft.as_deref(), Some("older-draft"));
        assert_eq!(recovered.inline[0].1.blob_id, "contract-blob");
        assert!(recovered.missing_files.is_empty());
    }

    #[test]
    fn invalid_rich_record_shape_preserves_the_server_draft_even_if_parts_can_be_recovered() {
        let out = Outgoing { rich_compose: Some(true), replaces_draft: Some("server-draft".into()),
            text: "Recovered copy".into(), attachments: vec![Attachment { blob_id:"contract-blob".into(),
                name:"Contract.pdf".into(), mime:"application/pdf".into(), size:15 }], ..Default::default() };
        let original = Entry::from_outgoing("bad-shape", "account", "Draft", "", 0, &out).to_json();
        assert_eq!(Entry::from_json(&original).unwrap().to_outgoing().replaces_draft.as_deref(), Some("server-draft"));
        for (field, value) in [("html", None), ("html", Some(json!(false))), ("text", None), ("subject", Some(json!(34))),
            ("references", Some(json!(["thread", false]))), ("attachments", Some(json!([["contract-blob", "Contract.pdf", "application/pdf", true]])))] {
            let mut malformed = original.clone();
            let object = malformed.as_object_mut().unwrap();
            if let Some(value) = value { object.insert(field.into(), value); } else { object.remove(field); }
            let restored = Entry::from_json(&malformed).unwrap();
            let resaved = Entry::from_json(&restored.to_json()).unwrap();
            for entry in [restored, resaved] {
                let recovered = entry.to_outgoing();
                assert!(recovered.replaces_draft.is_none(), "{field}");
                let wire = crate::jmap::build_email_object(&recovered, &json!({"email":"self@example.test"}), "drafts", true, "self@example.test").unwrap();
                assert_eq!(wire["bodyValues"]["t"]["value"], if field == "text" { "" } else { "Recovered copy" });
                assert_eq!(wire["bodyStructure"]["subParts"][1]["blobId"], "contract-blob");
            }
        }
    }

    #[test]
    fn rich_recovery_accounts_for_every_part_across_flag_changes() {
        fn mime_parts(value: &Value, files: &mut Vec<(String, String, String)>) {
            if let Some(blob) = value["blobId"].as_str() {
                files.push((value["name"].as_str().unwrap().into(), blob.into(), value["disposition"].as_str().unwrap().into()));
            }
            for child in value["subParts"].as_array().into_iter().flatten() { mime_parts(child, files); }
        }
        let mut seed = 19_681u64;
        for trial in 0..64 {
            let mut out = Outgoing { rich_compose:Some(true), replaces_draft:Some("server".into()),
                text:"Draft with literal cid:unused".into(), ..Default::default() };
            let mut source = "<p>Draft with literal cid:unused</p>".to_string();
            let mut expected = Vec::new();
            let mut missing = Vec::new();
            let mut known = Vec::new();
            let mut expected_text = out.text.clone();
            for row in 0..24 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let kind = (seed >> 32) % 4;
                let available = (seed >> 36) % 3 != 0;
                let encoded = (seed >> 39) % 2 == 0;
                let name = format!("Part {row}.{}", if kind == 0 { "png" } else { "pdf" });
                let blob = if available { format!("part-blob-{row}") } else { String::new() };
                let id = if encoded { format!("chart/{row}@example.test") } else { format!("chart{row}@example.test") };
                let url = if encoded { id.replace('/', "%2F") } else { id.clone() };
                let mime = if kind == 0 { "image/png" } else { "application/pdf" };
                let part = Attachment { blob_id:blob.clone(), name:name.clone(), mime:mime.into(), size:row+1 };
                match kind {
                    0 => source.push_str(&format!(r#"<p><img src="CID:{url}" alt="Picture {row}"></p>"#)),
                    1 => {
                        source.push_str(&format!(r#"<p><a href="cid:{url}">File {row}</a></p>"#));
                        let label = format!("\nFile {row}");
                        out.text.push_str(&label);
                        expected_text.push_str(&label);
                        let suffix = format!(" <cid:{url}>");
                        out.text.push_str(&suffix);
                        if available { expected_text.push_str(&suffix); }
                    }
                    _ => {}
                }
                if kind == 3 { out.attachments.push(part); }
                else {
                    if available && (seed >> 44) % 5 == 0 {
                        out.inline.push((id.clone(), part.clone()));
                        expected.push((name.clone(), blob.clone(), "attachment".into()));
                    }
                    out.inline.push((id.clone(), part));
                }
                if available {
                    expected.push((name, blob, (if kind < 2 { "inline" } else { "attachment" }).into()));
                } else {
                    missing.push((name, row+1));
                    if kind < 2 { known.push(id); }
                }
            }
            out.html = Some(source);
            let entry = Entry::from_outgoing("mixed-parts", "account", "Draft", "", 0, &out);
            let mut json = entry.to_json();
            // A corrupt MIME field must not erase a usable blob from the record.
            for record in json["inline"].as_array_mut().unwrap() {
                if record[1].as_str().is_some_and(|blob| !blob.is_empty()) { record[3] = json!(null); break; }
            }
            let _mode = crate::compose::RichEditorScope::for_mode(trial % 2 == 0);
            let recovered = Entry::from_json(&json).unwrap().to_outgoing();
            let wire = crate::jmap::build_email_object(&recovered, &json!({"email":"self@example.test"}), "drafts", true, "self@example.test").unwrap();
            let mut actual = Vec::new();
            mime_parts(&wire["bodyStructure"], &mut actual);
            actual.sort();
            expected.sort();
            assert_eq!(actual, expected, "restored parts in mix {trial}");
            let mut reported = recovered.missing_files;
            reported.sort();
            missing.sort();
            assert_eq!(reported, missing, "missing parts in mix {trial}");
            let refs = crate::rte::html::rich_cid_references(recovered.html.as_deref().unwrap());
            assert!(known.iter().all(|id| !refs.contains(id)));
            assert_eq!(wire["bodyValues"]["t"]["value"], expected_text, "plain text in mix {trial}");
        }
    }

    #[test]
    fn an_entry_survives_the_file_and_comes_back_as_the_same_outgoing() {
        let p = tmp("round");
        let e = sample("one", "robin@example.com");
        put_at(&p, e.clone()).unwrap();
        let back = read_at(&p);
        assert_eq!(back, vec![e.clone()]);
        let o = back[0].to_outgoing();
        assert_eq!((o.to.as_str(), o.subject.as_str(), o.text.as_str()), ("Ada <ada@example.com>", "Re: Lunch", "Yes, Friday.\n\n> Lunch?"));
        assert_eq!(o.references, vec!["<m0@x>".to_string(), "<m1@x>".to_string()]);
        assert_eq!((o.answering.as_deref(), o.replaces_draft.as_deref(), o.priority), (Some("e1"), Some("d7"), 1));
        assert_eq!(o.attachments.len(), 1);
        assert_eq!(o.attachments[0].blob_id, "b1");
        assert_eq!(o.from_override, Some(("Robin".to_string(), "r@x.org".to_string())));
    }

    /// v31-xacct: a reply whose answered message's attachments were not copied in keeps that
    /// mark in the recovered draft (its Send still asks); an old file without it reads as none.
    #[test]
    fn a_missing_attachments_mark_survives_recovery() {
        let p = tmp("missing");
        let mut e = sample("one", "robin@example.com");
        e.missing = Some("plan.pdf: no answer".into());
        put_at(&p, e.clone()).unwrap();
        let restored = &read_at(&p)[0];
        assert_eq!(restored.missing.as_deref(), Some("plan.pdf: no answer"));
        assert_eq!(restored.to_outgoing().missing_attachments.as_deref(), restored.missing.as_deref());
        let p2 = tmp("missing-old");
        put_at(&p2, sample("two", "a@x")).unwrap();
        assert_eq!(read_at(&p2)[0].missing, None);
    }

    #[test]
    fn writing_again_replaces_and_a_saved_draft_leaves_no_file() {
        let p = tmp("replace");
        let mut e = sample("one", "a@x");
        put_at(&p, e.clone()).unwrap();
        e.text = "newer".into();
        put_at(&p, e.clone()).unwrap();
        put_at(&p, sample("two", "a@x")).unwrap();
        let all = read_at(&p);
        assert_eq!(all.len(), 2);
        assert_eq!(all.iter().find(|x| x.id == "one").unwrap().text, "newer");
        remove_at(&p, "one").unwrap();
        remove_at(&p, "two").unwrap();
        assert!(read_at(&p).is_empty());
        assert!(!p.exists(), "nothing left: no file");
    }

    #[test]
    fn a_sign_out_forgets_only_that_account() {
        let p = tmp("forget");
        put_at(&p, sample("one", "a@x")).unwrap();
        put_at(&p, sample("two", "b@y")).unwrap();
        forget_at(&p, "a@x");
        let all = read_at(&p);
        assert_eq!(all.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec!["two"]);
    }

    #[test]
    fn a_broken_file_is_no_drafts_and_ids_are_unique() {
        let p = tmp("broken");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "{not json").unwrap();
        assert!(read_at(&p).is_empty());
        assert_ne!(new_id(), new_id());
    }

    /// The store is the profile's: under its config folder, never another place.
    #[test]
    fn the_store_is_inside_the_profile_folder() {
        assert!(path().starts_with(crate::account_data_dir()));
    }
}
