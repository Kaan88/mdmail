//! Native rich-text composer: document model, editing commands with undo/redo,
//! HTML import/export, and layout through Parley. This module holds the open document and
//! its decoded inline images, the formatting state at the caret, the facts the right-click
//! menu needs, and the clipboard copy.
pub mod editor;
pub mod html;
pub mod layout;
pub mod model;
pub mod paste;
pub mod quote;
pub(crate) mod origin;
pub mod sanitize;
pub mod spell;

use crate::ui_types::Raster;
use editor::Editor;
use model::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Weak};

/// Work counter for tests: every parsing loop step adds one. A test can then bound the work by
/// input size, which is deterministic, instead of by elapsed time, which is not.
#[cfg(test)]
pub(crate) mod work {
    use std::cell::Cell;

    thread_local! {
        static STEPS: Cell<u64> = const { Cell::new(0) };
    }

    /// One more step of a parsing loop.
    pub(crate) fn step() { STEPS.with(|s| s.set(s.get().wrapping_add(1))); }

    /// The steps taken on this thread since [`reset`].
    pub(crate) fn steps() -> u64 { STEPS.with(|s| s.get()) }

    /// Count from zero again.
    pub(crate) fn reset() { STEPS.with(|s| s.set(0)); }
}

thread_local! {
    static ED: RefCell<Editor> = RefCell::new(Editor::default());
    /// Decoded inline images by `image_key`: pixels, natural width and height.
    static IMAGES: RefCell<ImageCache> = RefCell::new(ImageCache::default());
}

type DecodedImage = (Raster, u32, u32);
type ImageKey = [u8; 32];
const IMAGE_CACHE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
struct ImageCache {
    entries: HashMap<ImageKey, DecodedImage>,
    recent: std::collections::VecDeque<ImageKey>,
    bytes: usize,
    keys: HashMap<*const Vec<u8>, (Weak<Vec<u8>>, ImageKey)>,
}

impl ImageCache {
    fn key(&mut self, bytes: &Arc<Vec<u8>>) -> ImageKey {
        use sha2::{Digest, Sha256};
        let identity = Arc::as_ptr(bytes);
        if let Some((_, key)) = self.keys.get(&identity) { return *key; }
        let key = Sha256::digest(bytes.as_slice()).into();
        if self.keys.len() >= 128 { self.keys.clear(); }
        // The weak reference prevents address reuse without retaining the encoded bytes.
        self.keys.insert(identity, (Arc::downgrade(bytes), key));
        key
    }

    fn get(&mut self, key: &ImageKey) -> Option<DecodedImage> {
        let image = self.entries.get(key)?.clone();
        self.recent.retain(|old| old != key);
        self.recent.push_back(*key);
        Some(image)
    }

    fn insert(&mut self, key: ImageKey, image: DecodedImage) {
        let size = image.0.as_raw().len();
        if size > IMAGE_CACHE_BYTES { return; }
        if let Some(old) = self.entries.remove(&key) {
            self.bytes -= old.0.as_raw().len();
            self.recent.retain(|old| old != &key);
        }
        while self.bytes + size > IMAGE_CACHE_BYTES {
            let oldest = self.recent.pop_front().unwrap();
            self.bytes -= self.entries.remove(&oldest).unwrap().0.as_raw().len();
        }
        self.bytes += size;
        self.recent.push_back(key);
        self.entries.insert(key, image);
    }
}

// ---------------------------------------------------------------- document access

pub fn with<R>(f: impl FnOnce(&mut Editor) -> R) -> R { ED.with(|e| f(&mut e.borrow_mut())) }

/// Replace the composer document (opening a message); clears undo history. The version moves on
/// (never back to 0): the plain composer hands its text over through here on every edit, and the
/// autosave's quick fingerprint (`compose::cheap_key`) notices a change by the version, so a
/// reset version left body-only typing unsaved until another field changed.
pub fn set_doc(doc: Doc) {
    with(|e| { let v = e.version; e.load(doc); e.version = v.wrapping_add(1); e.set_caret(Pos::new(0, 0)); });
}

pub fn doc() -> Doc { with(|e| e.doc.clone()) }
pub fn is_empty() -> bool { with(|e| e.doc.is_empty()) }
#[cfg(test)]
pub fn to_html() -> String { with(|e| html::export(&e.doc)) }
pub fn to_text() -> String { with(|e| html::to_text(&e.doc)) }

/// Insert blocks at the caret (templates, signatures), as one undo step.
pub fn insert_blocks(blocks: Vec<Block>) {
    for b in &blocks { if let Kind::Image(img) = &b.kind { register_image(img); } }
    with(|e| e.insert_blocks(blocks));
}

/// A template's `data:` images become inline (cid) images with their bytes, as Bulwark's
/// embedTemplateImages does, and are registered for drawing; one that cannot be decoded is dropped.
pub fn embed_template_images(blocks: &mut Vec<Block>) {
    blocks.retain_mut(|b| {
        let Kind::Image(img) = &mut b.kind else { return true };
        if img.cid.is_none() && img.src.starts_with("data:") {
            let Some((raster, w, h)) = img.bytes.as_deref().and_then(|bytes| decode_image(bytes)) else { return false };
            img.cid = Some(new_cid());
            img.src.clear();
            img.size = img.bytes.as_ref().map_or(0, |b| b.len());
            if img.name.is_empty() { img.name = "image".into(); }
            cache_image(img, (raster, w, h));
        } else {
            register_image(img);
        }
        true
    });
}

/// The document with a template's blocks inserted whole over `from..to` (the composer's selection
/// mapped into it). `None` when the range spans an image, the quote or a table.
pub(crate) fn template_doc(doc: &Doc, from: Pos, to: Pos, blocks: Vec<Block>) -> Option<Doc> {
    let (a, b) = (from.min(to), from.max(to));
    if a.b != b.b && doc.blocks[a.b..=b.b].iter().any(|k| k.kind.is_atomic() || k.kind.is_cell()) { return None; }
    let mut editor = Editor::new(doc.clone());
    editor.select(a, b);
    editor.insert_template_blocks(blocks);
    Some(editor.doc)
}

/// The document position of byte `point` of the composer's text `body`, which shows `projected`
/// (the document with inline images as markers). `None` where the text is not editable text
/// (an image, the folded quote, a table cell).
pub(crate) fn projected_pos(doc: &Doc, projected: &Doc, body: &str, point: usize) -> Option<Pos> {
    if crate::compose::rich_editor_enabled() {
        for (index, span) in quote::visible_blocks(projected, body) {
            let block = &doc.blocks[index];
            if !(span.start..=span.end).contains(&point) || block.kind.is_atomic() || block.kind.is_cell() { continue; }
            let (byte, _) = html::projected_offset(projected, index, point - span.start)?;
            return block.text().is_char_boundary(byte).then(|| Pos::new(index, byte));
        }
        return None;
    }
    let mut offset = 0;
    for (index, part) in html::text_parts(projected) {
        let part = quote::clean(&part);
        let block = &doc.blocks[index];
        let last = offset + part.len();
        if body.get(offset..last) != Some(part.as_str()) { return None; }
        if (offset..=last).contains(&point) {
            if block.kind.is_atomic() || block.kind.is_cell() { return None; }
            let raw = block.text();
            let from = point - offset;
            if from == 0 { return Some(Pos::new(index, 0)); }
            if from == part.len() { return Some(Pos::new(index, raw.len())); }
            let byte = from.checked_sub(part.strip_suffix(&raw)?.len())?;
            return raw.is_char_boundary(byte).then(|| Pos::new(index, byte));
        }
        offset = last + 1;
    }
    None
}

/// Text for the AI: the selection if any, else the editable body (without the quote).
pub fn ai_source() -> (String, bool) {
    with(|e| {
        if !e.sel.is_collapsed() { return (e.selected_text(), false); }
        let end = e.doc.blocks.iter().position(|b| matches!(b.kind, Kind::Quoted { .. })).unwrap_or(e.doc.blocks.len());
        let d = Doc { blocks: e.doc.blocks[..end].to_vec() };
        let t = if d.blocks.is_empty() { String::new() } else { html::to_text(&d) };
        (t, true)
    })
}

pub fn ai_replace(text: &str, whole: bool) { with(|e| e.replace_text(text, whole)); }

/// Map a range in the composer's plain preview back into the visible document blocks.
pub(crate) fn replace_projected(
    doc: &Doc, projected: &Doc, body: &str, range: std::ops::Range<usize>, text: &str,
) -> Option<Doc> {
    if !crate::compose::rich_editor_enabled() { return legacy_replace_projected(doc.clone(), projected, body, range, text); }
    // An image marker must be rebuilt as an image with its blob, not inserted
    // as an ordinary run that only happens to match the visible text.
    if image_markers().is_match(text) { return None; }
    let mut start = None;
    let mut end = None;
    for (index, span) in quote::visible_blocks(projected, body) {
        let block = &doc.blocks[index];
        let mapped = |point: usize| {
            if !(span.start..=span.end).contains(&point) || block.kind.is_atomic() || block.kind.is_cell() {
                return None;
            }
            let (byte, past_link) = html::projected_offset(projected, index, point - span.start)?;
            block.text().is_char_boundary(byte).then(|| (Pos::new(index, byte), past_link))
        };
        start = start.or_else(|| mapped(range.start));
        end = end.or_else(|| mapped(range.end));
        if start.is_some() && end.is_some() { break; }
    }
    let ((a, past_link), (b, _)) = (start?, end?);
    let touched = &doc.blocks[a.b..=b.b];
    if touched.iter().any(|b| b.kind.is_atomic() || b.kind.is_cell())
        || (a.b != b.b && touched.iter().any(model::Block::has_body_formatting)) { return None; }
    let mut editor = Editor::new(doc.clone());
    editor.replace_suggestion(a, b, text, past_link);
    Some(editor.doc)
}

fn legacy_replace_projected(
    doc: Doc, projected: &Doc, body: &str, range: std::ops::Range<usize>, text: &str,
) -> Option<Doc> {
    let mut offset = 0;
    let mut start = None;
    let mut end = None;
    for (index, part) in html::text_parts(projected) {
        let part = quote::clean(&part);
        let block = &doc.blocks[index];
        let last = offset + part.len();
        let mapped = |point: usize| {
            if !(offset..=last).contains(&point) || block.kind.is_atomic() || block.kind.is_cell() {
                return None;
            }
            let raw = block.text();
            let from = point - offset;
            if from == 0 { return Some(Pos::new(index, 0)); }
            if from == part.len() { return Some(Pos::new(index, raw.len())); }
            let prefix = part.strip_suffix(&raw)?.len();
            let byte = from.checked_sub(prefix)?;
            raw.is_char_boundary(byte).then(|| Pos::new(index, byte))
        };
        if body.get(offset..last) != Some(part.as_str()) { break; }
        start = start.or_else(|| mapped(range.start));
        end = end.or_else(|| mapped(range.end));
        if start.is_some() && end.is_some() { break; }
        offset = last + 1;
    }
    let (a, b) = (start?, end?);
    if doc.blocks[a.b..=b.b].iter().any(|b| b.kind.is_atomic() || b.kind.is_cell()) { return None; }
    let mut editor = Editor::new(doc);
    editor.replace_suggestion(a, b, text, false);
    Some(editor.doc)
}

pub fn undo() { with(|e| e.undo()); }

/// The HTML source of the editable part of the document (the source view).
pub fn source() -> String { with(|e| html::source(&e.doc)) }

/// Re-import the edited HTML source into the document; `first`: the first edit of this source
/// session (one undo step for the whole session).
pub fn apply_source(src: &str, first: bool) {
    let d = with(|e| html::apply_source(&e.doc, src));
    for b in &d.blocks { if let Kind::Image(img) = &b.kind { register_image(img); } }
    with(|e| e.replace_doc(d, first));
}

/// Switch the document to plain text: its formatting is dropped (Bulwark togglePlainTextMode).
pub fn to_plain() {
    let blocks = html::import_text(&to_text());
    with(|e| { e.plain = true; e.checkpoint(editor::EditKind::Other); e.doc = Doc { blocks }; e.doc.fix(); let last = e.doc.blocks.len() - 1; let end = e.doc.blocks[last].text().len(); e.set_caret(Pos::new(last, end)); e.version += 1; });
}

// ---------------------------------------------------------------- images

fn image_key(img: &ImageData) -> Option<ImageKey> {
    let bytes = img.bytes.as_ref()?;
    Some(IMAGES.with(|cache| cache.borrow_mut().key(bytes)))
}

fn cache_image(img: &ImageData, decoded: DecodedImage) {
    if let Some(key) = image_key(img) {
        IMAGES.with(|m| m.borrow_mut().insert(key, decoded));
    }
}

fn decode_image(bytes: &[u8]) -> Option<(Raster, u32, u32)> {
    let im = crate::picture::decode(bytes, image::Limits::default()).ok()?.to_rgba8();
    let (w, h) = im.dimensions();
    Some((Arc::new(im), w, h))
}

pub fn register_image(img: &ImageData) {
    decoded_image(img);
}

fn decoded_image(img: &ImageData) -> Option<DecodedImage> {
    let key = image_key(img)?;
    if let Some(image) = IMAGES.with(|m| m.borrow_mut().get(&key)) { return Some(image); }
    let image = decode_image(img.bytes.as_ref()?)?;
    IMAGES.with(|m| m.borrow_mut().insert(key, image.clone()));
    Some(image)
}

pub fn image_dims(img: &ImageData) -> Option<(u32, u32)> {
    decoded_image(img).map(|(_, w, h)| (w, h))
}

/// The decoded pixels of an image of the document, once known.
pub fn image_pixels(img: &ImageData) -> Option<Raster> {
    decoded_image(img).map(|(raster, _, _)| raster)
}

/// Inline images of the document as (cid, blob id, mime, name, size); images still uploading have no blob id.
pub fn inline_images() -> Vec<(String, Option<String>, String, String, usize)> {
    with(|e| inline_images_of(&e.doc))
}

pub(crate) fn inline_images_of(doc: &Doc) -> Vec<(String, Option<String>, String, String, usize)> {
    doc.blocks.iter().filter_map(|b| match &b.kind {
        Kind::Image(i) if i.cid.is_some() => Some((i.cid.clone().unwrap(), i.blob_id.clone(), i.mime.clone(), i.name.clone(), i.bytes.as_ref().map(|b| b.len()).unwrap_or(i.size))),
        _ => None,
    }).collect()
}

/// Record the uploaded blob of an inline image (undo history keeps the old value harmlessly).
pub fn set_image_blob(cid: &str, blob: &str) {
    with(|e| {
        for b in &mut e.doc.blocks {
            if let Kind::Image(i) = &mut b.kind { if i.cid.as_deref() == Some(cid) { i.blob_id = Some(blob.to_string()); } }
        }
    });
}

/// Inline images still without an uploaded blob: (cid, bytes, mime).
pub fn pending_inline_images() -> Vec<(String, Vec<u8>, String)> {
    with(|e| e.doc.blocks.iter().filter_map(|b| match &b.kind {
        Kind::Image(i) if i.blob_id.is_none() && i.cid.is_some() => Some((i.cid.clone()?, i.bytes.as_ref()?.to_vec(), i.mime.clone())),
        _ => None,
    }).collect())
}

/// Take an inline image out of the document (its upload failed).
pub fn remove_inline_image(cid: &str) {
    with(|e| { e.doc.blocks.retain(|b| !matches!(&b.kind, Kind::Image(i) if i.cid.as_deref() == Some(cid))); e.doc.fix(); e.version += 1; });
}

/// Fill in the attachment data of an inline image of a re-opened draft.
pub fn set_image_info(cid: &str, blob: &str, mime: &str, name: &str) {
    with(|e| {
        for b in &mut e.doc.blocks {
            if let Kind::Image(i) = &mut b.kind {
                if i.cid.as_deref() == Some(cid) { i.blob_id = Some(blob.into()); i.mime = mime.into(); i.name = name.into(); }
            }
        }
    });
}

/// Give the next data: image of a re-opened draft its original cid attachment back.
pub fn adopt_data_image(cid: &str, blob: &str, mime: &str, name: &str) {
    with(|e| {
        for b in &mut e.doc.blocks {
            if let Kind::Image(i) = &mut b.kind {
                if i.cid.is_none() && i.src.starts_with("data:") {
                    i.cid = Some(cid.into()); i.blob_id = Some(blob.into()); i.mime = mime.into(); i.name = name.into();
                    return;
                }
            }
        }
    });
}

/// Keep the downloaded bytes of an inline image for display.
pub fn set_image_bytes(cid: &str, bytes: Vec<u8>) {
    let bytes = Arc::new(bytes);
    with(|editor| {
        for block in &mut editor.doc.blocks {
            if let Kind::Image(image) = &mut block.kind {
                if image.cid.as_deref() == Some(cid) && image.bytes.is_none() {
                    image.bytes = Some(bytes.clone());
                }
            }
        }
    });
}

fn new_cid() -> String {
    let mut r = [0u8; 8];
    let _ = getrandom::fill(&mut r);
    format!("img{}@mdmail", r.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// Remove internal composer image markers.
pub fn strip_image_markers(text: &str) -> std::borrow::Cow<'_, str> {
    image_markers().replace_all(text, "")
}

pub fn image_markers() -> &'static regex::Regex {
    static MARKERS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"▧[\u{fe00}-\u{fe0f}]+").unwrap()
    });
    &MARKERS
}

/// Insert an image (pasted, dropped or picked) at the caret as a cid image. Returns the new cid,
/// which the caller uploads and then records with `set_image_blob`.
pub fn insert_image_bytes(bytes: Vec<u8>, mime: &str, name: &str) -> Result<String, String> {
    let Some((im, w, h)) = decode_image(&bytes) else { return Err("This image format is not supported.".into()) };
    let img = cid_image(bytes, mime, name, im, w, h);
    let cid = img.cid.clone().unwrap();
    with(|e| e.insert_image(img));
    Ok(cid)
}

pub(crate) fn dropped_image(bytes: Vec<u8>, name: &str) -> Option<ImageData> {
    let mime = image::guess_format(&bytes).ok()?.to_mime_type();
    let (pixels, w, h) = decode_image(&bytes)?;
    Some(cid_image(bytes, mime, name, pixels, w, h))
}

pub(crate) fn clipboard_image(image: arboard::ImageData<'_>) -> Option<ImageData> {
    use image::ImageEncoder;
    let (w, h) = (u32::try_from(image.width).ok()?, u32::try_from(image.height).ok()?);
    if w == 0 || h == 0 || image.bytes.len() > crate::jmap::DEFAULT_MAX_UPLOAD { return None; }
    let rgba = image::RgbaImage::from_raw(w, h, image.bytes.into_owned())?;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png).write_image(rgba.as_raw(), w, h, image::ExtendedColorType::Rgba8).ok()?;
    if png.len() > crate::jmap::DEFAULT_MAX_UPLOAD { return None; }
    Some(cid_image(png, "image/png", "Clipboard image.png", Arc::new(rgba), w, h))
}

pub(crate) fn clipboard_encoded_image(source: &ImageData) -> Option<ImageData> {
    let bytes = source.bytes.as_ref()?;
    if bytes.len() > crate::jmap::DEFAULT_MAX_UPLOAD { return None; }
    let mime = image::guess_format(bytes).ok()?.to_mime_type();
    let (pixels, w, h) = decode_image(bytes)?;
    let name = if source.alt.is_empty() { "Clipboard image" } else { &source.alt };
    let mut image = cid_image(bytes.clone(), mime, name, pixels, w, h);
    if source.width > 0 { image.width = source.width; }
    if source.height > 0 { image.height = source.height; }
    Some(image)
}

fn cid_image(bytes: impl Into<Arc<Vec<u8>>>, mime: &str, name: &str, im: Raster, w: u32, h: u32) -> ImageData {
    let bytes = bytes.into();
    let cid = new_cid();
    // Size belongs to the HTML. The original image bytes travel in the MIME part.
    let (dw, dh) = (model::ImageSize::Medium.width(), 0);
    let img = ImageData { src: String::new(), cid: Some(cid), blob_id: None, mime: mime.into(), name: name.into(), size: bytes.len(), width: dw, height: dh, bytes: Some(bytes), alt: name.into() };
    cache_image(&img, (im, w, h));
    img
}

#[test]
fn pr69_r3_12_reused_content_id_displays_each_drafts_encoded_pixels() {
    let image = |pixels: [u8; 4]| {
        let mut image = clipboard_image(arboard::ImageData {
            width: 1, height: 1, bytes: pixels.to_vec().into(),
        }).unwrap();
        image.cid = Some("image001@example.test".into());
        image
    };
    let blue = [0, 0, 255, 255];
    let yellow = [255, 220, 0, 255];
    let a = image(blue);
    let b = image(yellow);
    assert_eq!(image_pixels(&a).unwrap().get_pixel(0, 0).0, blue);
    assert_eq!(image_pixels(&b).unwrap().get_pixel(0, 0).0, yellow);
    assert_eq!(image_pixels(&a).unwrap().get_pixel(0, 0).0, blue);
}

#[test]
fn pr69_9_decoded_clipboard_images_are_evicted() {
    let (w, h) = (2048, 1024);
    let old = clipboard_image(arboard::ImageData {
        width: w as usize, height: h as usize, bytes: vec![0; (w * h * 4) as usize].into(),
    }).unwrap();
    let key = image_key(&old).unwrap();
    assert!(IMAGES.with(|cache| cache.borrow_mut().get(&key)).is_some());
    assert!(image_pixels(&ImageData { bytes: None, ..old.clone() }).is_none());
    for index in 0..9 {
        cid_image(vec![index], "image/png", "next.png", Arc::new(image::RgbaImage::new(w, h)), w, h);
    }
    assert!(IMAGES.with(|cache| cache.borrow_mut().get(&key)).is_none(), "the first decoded raster should have been evicted");
    assert_eq!(image_pixels(&old).unwrap().dimensions(), (w, h), "the live draft can re-decode the PNG");
}

/// Whether a dropped file should be embedded rather than attached.
pub fn inline_drop(mime: &str, plain: bool) -> bool {
    !plain && mime.starts_with("image/") && mime != "image/svg+xml"
}

/// Width after dragging an image's corner by dx (min 24 px, max the editor width).
pub fn new_width(w0: f32, dx: f32, max: f32) -> f32 { (w0 + dx).round().clamp(24.0, max.max(24.0)) }

// ---------------------------------------------------------------- formatting state, spelling, context menu

/// The formatting at the caret (what a toolbar shows as pressed).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RteState {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub code: bool,
    pub color: String,
    pub highlight: bool,
    pub size: i32,
    pub block: String,
    pub align: String,
    pub in_table: bool,
    pub link: String,
    pub has_sel: bool,
    pub can_undo: bool,
    pub can_redo: bool,
}

pub fn state(e: &Editor) -> RteState {
    let m = e.current_marks();
    let fb = e.focus_block();
    let block = match &fb.kind {
        Kind::Para => "p".to_string(), Kind::Heading(l) => format!("h{l}"), Kind::Quote => "quote".into(), Kind::Code => "code".into(),
        Kind::Bullet => "bullet".into(), Kind::Ordered => "ordered".into(), Kind::Cell { .. } => "cell".into(), Kind::Image(_) => "image".into(),
        Kind::Quoted { .. } => "quoted".into(), Kind::Rule => "rule".into(),
    };
    let link = e.current_link().unwrap_or_default();
    RteState {
        bold: m.bold, italic: m.italic, underline: m.underline, strike: m.strike, code: m.code,
        color: m.color.clone().unwrap_or_default(), highlight: m.highlight.is_some(),
        size: m.size.map(|s| s as i32).unwrap_or(0),
        block, align: fb.align.css().into(), in_table: fb.kind.is_cell(),
        link, has_sel: !e.sel.is_collapsed(),
        can_undo: e.can_undo(), can_redo: e.can_redo(),
    }
}

/// Misspelled words of the document as (block, start, end): the word being typed is not flagged
/// until the caret leaves it, code and links are never flagged.
pub fn spell_hits(e: &Editor) -> Vec<(usize, usize, usize)> {
    let mut hits = vec![];
    let mut names = spell::Names::new();
    spell::add_document_quoted_senders(&mut names, &e.doc);
    let caret = e.sel.is_collapsed().then_some(e.sel.focus);
    for (i, b) in e.doc.blocks.iter().enumerate() {
        if !matches!(b.kind, Kind::Para | Kind::Heading(_) | Kind::Quote | Kind::Bullet | Kind::Ordered | Kind::Cell { .. }) || b.is_empty() { continue; }
        let text = b.text();
        for (s, en) in spell::misspelled(&text, &names) {
            if caret.is_some_and(|c| c.b == i && c.o >= s && c.o <= en) { continue; }
            let m = b.marks_at(s + 1);
            if m.code || m.link.is_some() { continue; }
            hits.push((i, s, en));
        }
    }
    hits
}

/// What the editor's right-click menu needs to know.
#[derive(Default)]
pub struct CtxInfo {
    pub has_sel: bool,
    pub in_table: bool,
    pub image: bool,
    pub link: Option<String>,
    pub spell: Option<(String, Vec<String>)>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub code: bool,
    pub highlight: bool,
    pub block: String,
    pub align: String,
}

/// `word`: the misspelled word under the pointer, if any (its suggestions are looked up).
pub fn ctx_info(word: Option<&str>) -> CtxInfo {
    let spell = word.map(|w| (w.to_string(), spell::suggestions(w)));
    with(|e| {
        let st = state(e);
        CtxInfo {
            has_sel: st.has_sel, in_table: st.in_table, image: matches!(e.focus_block().kind, Kind::Image(_)),
            link: e.current_link(), spell, can_undo: st.can_undo, can_redo: st.can_redo,
            bold: st.bold, italic: st.italic, underline: st.underline, strike: st.strike, code: st.code, highlight: st.highlight,
            block: st.block, align: st.align,
        }
    })
}

// ---------------------------------------------------------------- clipboard

/// Copy the selection to the clipboard as HTML with a text fallback (and delete it for a cut).
/// False when nothing is selected.
pub fn copy(cut: bool) -> bool {
    let (frag, text) = with(|e| (e.selected_blocks(), e.selected_text()));
    if frag.is_empty() { return false; }
    let d = Doc { blocks: frag };
    let html = html::export(&d);
    let plain = if text.is_empty() { html::to_text(&d) } else { text };
    if let Ok(mut cb) = arboard::Clipboard::new() { let _ = cb.set_html(html, Some(plain)); }
    if cut { with(|e| e.backspace(false)); }
    true
}

/// Strip the CF_HTML header and keep the copied fragment.
#[cfg(test)]
pub fn clipboard_fragment(h: &str) -> String { clipboard_source(h).0 }

/// The copied fragment without its CF_HTML header, and whether it is a range of spreadsheet cells
/// (`orphan_cells`: no web page's or Word's copy starts inside a table).
pub fn clipboard_source(h: &str) -> (String, bool) {
    let fragment = match (h.find("<!--StartFragment-->"), h.find("<!--EndFragment-->")) {
        (Some(a), Some(b)) if a < b => &h[a + 20..b],
        _ if h.starts_with("Version:") => h.find('<').map_or(h, |p| &h[p..]),
        _ => h,
    };
    orphan_cells(fragment).map_or_else(|| (fragment.to_string(), false), |table| (table, true))
}

/// Excel opens its fragment inside the table, so the fragment (all Windows hands over) starts
/// with the table's `<col>`s and rows (a copied range) or with a cell (one cell) whose `<table>`
/// and `<tr>` were left outside. Put them back.
pub(crate) fn orphan_cells(fragment: &str) -> Option<String> {
    // only a fragment whose first tag (past white space and comments) is a part of a table
    static FIRST: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?is)\A(?:\s|<!--.*?-->)*<(colgroup|col|thead|tbody|tfoot|tr|td|th)[\s>/]").unwrap()
    });
    // the row of no height Excel may add at the end to carry the column widths: not a copied row
    static WIDTHS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?is)<!\[if supportMisalignedColumns\]>.*?<!\[endif\]>").unwrap()
    });
    let first = FIRST.captures(fragment)?;
    let fragment = WIDTHS.replace_all(fragment, "");
    if matches!(first[1].to_ascii_lowercase().as_str(), "td" | "th") {
        Some(format!("<table><tr>{fragment}</table>"))
    } else {
        Some(format!("<table>{fragment}</table>"))
    }
}
