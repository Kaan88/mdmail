//! Byte ranges in a text projection, mapped directly from document runs and image nodes.
use super::model::{Block, Doc, Kind, OriginSpan, TextOrigin};
use std::ops::Range;
use base64::Engine;
use sha2::{Digest, Sha256};

pub(crate) const DRAFT_HEADER: &str = "X-Mdmail-Draft-Text-Origin";

pub(crate) fn draft_header(text: &str, spans: &[OriginSpan]) -> Option<String> {
    if spans.is_empty() { return None; }
    let bytes = serde_json::to_vec(&(Sha256::digest(text.as_bytes()).to_vec(), spans)).ok()?;
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    let chunks: Vec<_> = encoded.as_bytes().chunks(60).map(|chunk| std::str::from_utf8(chunk).unwrap()).collect();
    Some(format!("v1:{}", chunks.join(" ")))
}

pub(crate) fn read_draft_header(header: &str, text: &str) -> Option<Vec<OriginSpan>> {
    let encoded: String = header.trim().strip_prefix("v1:")?.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(encoded).ok()?;
    let (hash, spans): (Vec<u8>, Vec<OriginSpan>) = serde_json::from_slice(&bytes).ok()?;
    if hash != Sha256::digest(text.as_bytes()).as_slice() { return None; }
    let mut end = 0;
    for span in &spans {
        if span.range.start < end || span.range.is_empty()
            || !text.is_char_boundary(span.range.start) || !text.is_char_boundary(span.range.end) {
            return None;
        }
        end = span.range.end;
    }
    Some(spans)
}

pub(crate) fn imported(range: Range<usize>) -> OriginSpan {
    OriginSpan { range, origin: TextOrigin::Imported }
}

pub(crate) fn detach_images(spans: &mut [OriginSpan]) {
    for span in spans {
        if matches!(span.origin, TextOrigin::Image(_)) { span.origin = TextOrigin::Imported; }
    }
}

/// Update a projection after an edit. Inserted text is authored. Editing the label of an
/// image removes that node, while an edit at either edge leaves the node intact.
pub(crate) fn edit(spans: &mut Vec<OriginSpan>, (start, old_end, new_end): (usize, usize, usize)) {
    if start == old_end && start == new_end { return; }
    *spans = std::mem::take(spans).into_iter().flat_map(|span| {
        let a = span.range.start;
        let b = span.range.end;
        let relocated = |p| new_end + (p - old_end);
        let (left, right) = if b <= start {
            (Some(span), None)
        } else if a >= old_end {
            (Some(OriginSpan { range: relocated(a)..relocated(b), ..span }), None)
        } else if matches!(span.origin, TextOrigin::Image(_)) {
            (None, None)
        } else {
            ((a < start).then(|| imported(a..start)),
             (b > old_end).then(|| imported(new_end..relocated(b))))
        };
        [left, right].into_iter().flatten()
    }).collect();
}

pub(crate) fn slice(spans: &[OriginSpan], range: Range<usize>) -> Vec<OriginSpan> {
    let first = spans.partition_point(|span| span.range.end <= range.start);
    spans[first..].iter().take_while(|span| span.range.start < range.end).filter_map(|span| {
        let a = span.range.start.max(range.start);
        let b = span.range.end.min(range.end);
        (a < b && (!matches!(span.origin, TextOrigin::Image(_)) || span.range == (a..b)))
            .then(|| OriginSpan { range: a - range.start..b - range.start, origin: span.origin.clone() })
    }).collect()
}

pub(crate) fn append(spans: &mut Vec<OriginSpan>, extra: Vec<OriginSpan>, offset: usize) {
    spans.extend(extra.into_iter().map(|mut span| {
        span.range.start += offset;
        span.range.end += offset;
        span
    }));
}

pub(crate) fn imported_with_images(text: &str, images: Vec<OriginSpan>) -> Vec<OriginSpan> {
    let mut spans = Vec::new();
    let mut at = 0;
    for image in images {
        if at < image.range.start { spans.push(imported(at..image.range.start)); }
        at = image.range.end;
        spans.push(image);
    }
    if at < text.len() { spans.push(imported(at..text.len())); }
    spans
}

pub(crate) fn line_spans(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut pos = 0;
    text.split('\n').map(move |line| {
        let start = pos;
        pos += line.len() + 1;
        start..start + line.len()
    })
}

pub(crate) fn mark_block(block: &mut Block, spans: &[OriginSpan]) {
    for span in spans {
        block.map_marks(span.range.start, span.range.end, &|marks| marks.origin = span.origin.clone());
    }
}

pub(crate) fn plain_doc(text: &str, spans: &[OriginSpan]) -> Doc {
    let blocks = line_spans(text).map(|line| {
        let mut block = Block::para(&text[line.clone()]);
        mark_block(&mut block, &slice(spans, line));
        block
    }).collect();
    Doc { blocks }
}

pub(crate) fn image_cids(spans: &[OriginSpan]) -> impl Iterator<Item = &str> {
    spans.iter().filter_map(|span| match &span.origin {
        TextOrigin::Image(Some(cid)) => Some(cid.as_str()),
        _ => None,
    })
}

pub(crate) fn quote_origins(block: &Block, html: &str, text: &str) -> Vec<OriginSpan> {
    if let Some(spans) = &block.quote_origins { return spans.clone(); }
    if !html.contains("<img") { return imported_with_images(text, Vec::new()); }
    let (rendered, images) = super::html::html_quote_images(html);
    let images = if rendered == text { images } else { Vec::new() };
    imported_with_images(text, images)
}

/// Map from unprefixed quoted source to its visible, prefixed lines.
pub(crate) fn project_quote(text: &str, spans: &[OriginSpan], projected: &str) -> Vec<OriginSpan> {
    if text == projected { return spans.to_vec(); }
    if spans == [imported(0..text.len())] { return vec![imported(0..projected.len())]; }
    let mut out = Vec::new();
    for (source, display) in line_spans(text).zip(line_spans(projected)) {
        let len = source.len();
        if projected[display.clone()].ends_with(&text[source.clone()]) {
            append(&mut out, slice(spans, source), display.end - len);
        }
    }
    out
}

pub(crate) fn unproject_quote(projected: &str, spans: &[OriginSpan], text: &str) -> Vec<OriginSpan> {
    if text == projected { return spans.to_vec(); }
    if !text.is_empty() && spans == [imported(0..projected.len())] { return vec![imported(0..text.len())]; }
    let mut out = Vec::new();
    for (display, source) in line_spans(projected).zip(line_spans(text)) {
        if projected[display.clone()].ends_with(&text[source.clone()]) {
            append(&mut out, slice(spans, display.end - source.len()..display.end), source.start);
        }
    }
    out
}

/// Project origins onto the text/plain MIME alternative.
pub(crate) fn projected(doc: &Doc) -> Vec<OriginSpan> {
    let mut spans = Vec::new();
    let mut at = 0;
    let mut body_end = 0;
    for (i, part) in super::html::text_parts(doc) {
        let visible = part.trim_end_matches('\n');
        if !visible.is_empty() { body_end = at + visible.len(); }
        let block = &doc.blocks[i];
        match &block.kind {
            Kind::Quoted { html, text, .. } => append(&mut spans,
                project_quote(text, &quote_origins(block, html, text), &part), at),
            Kind::Image(img) => spans.push(OriginSpan { range: at..at + part.len(), origin: TextOrigin::Image(img.cid.clone()) }),
            _ => {
                let mut end = at;
                for run in &block.runs {
                    // The plain projection of a CID link can add an address after the run.
                    // Match runs sequentially within this block, never across MIME parts.
                    let Some(skip) = part[end - at..].find(&run.text) else { break; };
                    let start = end + skip;
                    end = start + run.text.len();
                    if run.marks.origin != TextOrigin::Authored {
                        spans.push(OriginSpan { range: start..end, origin: run.marks.origin.clone() });
                    }
                }
            }
        }
        at += part.len() + 1;
    }
    slice(&spans, 0..body_end)
}

pub(crate) fn has_annotations(doc: &Doc) -> bool {
    doc.blocks.iter().any(|block| block.quote_origins.is_some()
        || block.runs.iter().any(|run| run.marks.origin != TextOrigin::Authored))
}

/// Reapply an origin projection to a server draft whose text part matches the export.
pub(crate) fn restore(doc: &mut Doc, text: &str, spans: &[OriginSpan]) {
    if super::html::to_text(doc) != text { return; }
    apply_projection(doc, spans, None);
}

/// Keep the origins of matching text without replacing the rich editor's view of
/// a quote with its distinct plain alternative.
pub(crate) fn restore_saved(doc: &mut Doc, saved: &str, spans: &[OriginSpan]) {
    let rendered = super::html::to_text(doc);
    let (start, saved_end, rendered_end) = super::quote::edit_region(saved, &rendered);
    if saved == rendered {
        apply_projection(doc, spans, None);
    } else {
        let mut matching = slice(spans, 0..start);
        append(&mut matching, slice(spans, saved_end..saved.len()), rendered_end);
        apply_projection(doc, &matching, Some(start..rendered_end));
    }
}

fn apply_projection(doc: &mut Doc, spans: &[OriginSpan], independent: Option<Range<usize>>) {
    let mut offset = 0;
    for (i, part) in super::html::text_parts(doc) {
        let block = &mut doc.blocks[i];
        let end = offset + part.len();
        let spans = slice(spans, offset..end);
        if let Kind::Quoted { text, .. } = &block.kind {
            if !independent.as_ref().is_some_and(|range| range.start < end && range.end > offset) {
                block.quote_origins = Some(unproject_quote(&part, &spans, text));
            }
        } else if !block.kind.is_atomic() {
            for run in &mut block.runs { run.marks.origin = TextOrigin::Authored; }
            let mut run_offset = 0;
            let mut projection_offset = 0;
            let mut local = Vec::new();
            for run in &block.runs {
                let Some(skip) = part[projection_offset..].find(&run.text) else { break };
                let start = projection_offset + skip;
                projection_offset = start + run.text.len();
                append(&mut local, slice(&spans, start..projection_offset), run_offset);
                run_offset += run.text.len();
            }
            mark_block(block, &local);
        }
        offset = end + 1;
    }
}

pub(crate) fn from_quote_html(html: &str, preferred: &str, append_unplaced_images: bool) -> (String, Vec<OriginSpan>) {
    let mut text = super::quote::clean(preferred);
    if !html.contains("<img") { return (text, Vec::new()); }
    let (projected, mut images) = super::html::html_quote_images(html);
    if projected == text { return (text, images); }
    if !append_unplaced_images { return (text, Vec::new()); }
    // An independent text MIME alternative has no image positions. Keep its text, then
    // add the image nodes from the HTML alternative in source order.
    for image in &mut images {
        if !text.is_empty() { text.push('\n'); }
        let start = text.len();
        text.push_str(&projected[image.range.clone()]);
        image.range = start..text.len();
    }
    (text, images)
}
