//! The reply/forward original while the composer's body is one plain text area.
//!
//! Bulwark (components/email/reply-quote-collapse.ts) folds the attribution line and the quoted
//! original of a reply behind a "•••" pill under the user's text; the pill opens it in place,
//! editable, and folds it again, and the folded part is still part of the message. A forward is
//! not folded there. This module is that, for a text area: `QuoteView` takes the quote out of the
//! text (folded) or leaves it in the text as `> ` lines (open), follows the user's edits so it
//! knows where the quote is, and builds the document that is sent: the original's own HTML while
//! the quote text is as it was, HTML derived from the edited lines (nested `>` as nested
//! blockquotes) when it was changed.
use super::html;
use super::model::{Block, Doc, Kind, OriginSpan, TextOrigin};
use super::origin;

/// What the quote was made of: its lead paragraphs (the "On ..., X wrote:" line; a forward's
/// separator and header), the original as HTML and as text, and whether it is a reply's.
#[derive(Clone, Debug, PartialEq)]
pub struct Origin {
    pub lead: Vec<String>,
    pub html: String,
    pub text: String,
    pub cite: bool,
}

/// The quote of a composer, and where it sits in the text area's text.
#[derive(Clone, Debug)]
pub struct QuoteView {
    pub origin: Origin,
    pub open: bool,
    /// Where the quote starts in the text (open) or would go back in (folded).
    at: usize,
    /// Where the open quote ends (`at` while folded).
    end: usize,
    /// The folded section's text, as it was folded (edits and all).
    hidden: String,
    /// Ranges relative to the quote section, whether it is visible or folded.
    spans: Vec<OriginSpan>,
    /// Origins of visible text outside the quote, in textarea coordinates.
    outside: Vec<OriginSpan>,
    /// The text area's text when the offsets were last made right.
    last: String,
    /// The last fold or unfold, before and after: an undo or redo of it brings the text back to
    /// one of the two, and the quote's state goes with it.
    toggled: Option<Box<(Snap, Snap)>>,
}

/// The quote's state at a text, for following undo and redo of a fold.
#[derive(Clone, Debug)]
struct Snap {
    text: String,
    open: bool,
    at: usize,
    end: usize,
    hidden: String,
    spans: Vec<OriginSpan>,
    outside: Vec<OriginSpan>,
}

#[derive(Clone, Copy)]
pub(crate) struct FoldAnchor {
    pub open: bool,
    at: usize,
    end: usize,
}

fn comparable_quote_lines(text: &str) -> impl Iterator<Item = (bool, &str)> {
    text.split('\n').map(|line| (line.starts_with('>'), strip_level(line)))
}

use super::html::is_attribution;

/// Text as the text area keeps it (toolkit `clean`): every line break (`\r\n`, `\r`, U+2028,
/// U+2029, U+0085) becomes `\n`, a tab stays, other control characters go. The quote's text is
/// made so before it is compared with what the text area gives back.
pub fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => { chars.next_if_eq(&'\n'); out.push('\n'); }
            '\n' | '\u{2028}' | '\u{2029}' | '\u{85}' => out.push('\n'),
            '\t' => out.push('\t'),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// A folded quote with text below it: the pill goes on a blank line between the two, so the text
/// below is shown below the pill, as it is sent.
fn with_gap(mut text: String, at: usize) -> String {
    let at = floor(&text, at);
    if !text[at..].trim().is_empty() && !text[at..].starts_with("\n\n") { text.insert(at, '\n'); }
    text
}

/// The end of the line `i` is on.
fn line_end(t: &str, i: usize) -> usize {
    let i = floor(t, i);
    t[i..].find('\n').map_or(t.len(), |k| i + k)
}

/// Text of `blocks` as `to_text` writes it, without losing the empty lines at the end.
fn blocks_text(blocks: &[Block]) -> String {
    if crate::compose::rich_editor_enabled() { return exact_blocks_text(blocks); }
    if blocks.is_empty() { return String::new(); }
    let trail = blocks.iter().rev().take_while(|b| b.kind == Kind::Para && b.is_empty()).count();
    if trail == blocks.len() { return "\n".repeat(blocks.len() - 1); }
    html::to_text(&Doc { blocks: blocks.to_vec() }) + &"\n".repeat(trail)
}

fn exact_blocks_text(blocks: &[Block]) -> String {
    clean(&html::text_parts(&Doc { blocks: blocks.to_vec() }).into_iter()
        .map(|(_, part)| part).collect::<Vec<_>>().join("\n"))
}

fn prefixed_reply_line(line: &str) -> String {
    if line.is_empty() { ">".into() } else { format!("> {line}") }
}

/// Both the rich preview and the plain MIME alternative keep the last line.
pub(crate) fn reply_lines(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split('\n').map(prefixed_reply_line)
}

fn render(o: &Origin) -> String {
    if o.cite {
        let lines: Vec<String> = if crate::compose::rich_editor_enabled() { reply_lines(&o.text).collect() }
            else { o.text.lines().map(prefixed_reply_line).collect() };
        if lines.is_empty() { ">".to_string() } else { lines.join("\n") }
    } else {
        o.text.clone()
    }
}

/// The section as it is before any edit: a line break, the lead, the quote.
fn expected(o: &Origin) -> String {
    let mut s = String::from("\n");
    for l in &o.lead { s.push_str(l); s.push('\n'); }
    s.push_str(&render(o));
    s
}

/// One level of `>` off a quote line.
fn strip_level(l: &str) -> &str {
    let r = l.strip_prefix('>').unwrap_or(l);
    r.strip_prefix(' ').unwrap_or(r)
}

/// HTML for quote lines whose own level is off: plain lines as divs, lines still marked `>` as a
/// nested blockquote (so "> > x" keeps its nesting).
pub fn quote_html(lines: &[String]) -> String {
    quote_html_with_images(&lines.join("\n"), &[])
}

fn quote_html_with_images(text: &str, spans: &[OriginSpan]) -> String {
    let open = format!("<blockquote class=\"gmail_quote\" type=\"cite\" style=\"{}\">", html::QUOTE_STYLE);
    let mut out = String::new();
    let mut depth = 0usize;
    for range in origin::line_spans(text) {
        #[cfg(test)]
        super::work::step();
        // the line's level: its leading `>` marks (levels past the cap flatten into the deepest)
        let line = &text[range.clone()];
        let (mut l, mut level) = (line, 0usize);
        while l.starts_with('>') { l = strip_level(l); level += 1; }
        let level = level.min(html::MAX_QUOTE_DEPTH);
        while depth < level { out.push_str(&open); depth += 1; }
        while depth > level { out.push_str("</blockquote>"); depth -= 1; }
        let mut inner = String::new();
        let mut at = 0;
        let line_origin = origin::slice(spans, range.end - l.len()..range.end);
        for span in line_origin {
            if let TextOrigin::Image(Some(cid)) = span.origin {
                inner.push_str(&html::esc(&l[at..span.range.start]));
                inner.push_str(&html::origin_image_html(&cid, &l[span.range.clone()]));
                at = span.range.end;
            }
        }
        inner.push_str(&html::esc(&l[at..]));
        out.push_str(&format!("<div>{}</div>", if l.is_empty() { "<br>" } else { &inner }));
    }
    for _ in 0..depth { out.push_str("</blockquote>"); }
    out
}

fn lift_origins(quote: &Origin, block: &Block) -> Vec<OriginSpan> {
    let prefix = 1 + quote.lead.iter().map(|line| line.len() + 1).sum::<usize>();
    let mut spans = vec![origin::imported(0..prefix)];
    let rendered = render(quote);
    let source = origin::quote_origins(block, &quote.html, &quote.text);
    origin::append(&mut spans, origin::project_quote(&quote.text, &source, &rendered), prefix);
    spans
}

fn outside_origins(prefix: &[Block], tail: &[Block], tail_at: usize) -> Vec<OriginSpan> {
    let mut spans = origin::projected(&Doc { blocks: prefix.to_vec() });
    origin::append(&mut spans, origin::projected(&Doc { blocks: tail.to_vec() }), tail_at);
    spans
}

/// The part of `old` that changed: where it starts and where it ends in `old` and in `new`.
pub fn edit_region(old: &str, new: &str) -> (usize, usize, usize) {
    let p = old.chars().zip(new.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum::<usize>();
    let (o, n) = (&old[p..], &new[p..]);
    let s = o.chars().rev().zip(n.chars().rev()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum::<usize>();
    (p, old.len() - s, new.len() - s)
}

/// A boundary after the text changed in `[p, oe)` (old) which became `[p, ne)` (new). The start of
/// the quote stays with the text after it when something is typed right at it, the end with the
/// text before it.
fn shift(b: usize, (p, oe, ne): (usize, usize, usize), start: bool) -> usize {
    if start {
        if b < p { b } else if b >= oe { b + ne - oe } else { p }
    } else if b <= p { b } else if b >= oe { b + ne - oe } else { ne }
}

fn floor(t: &str, mut i: usize) -> usize {
    i = i.min(t.len());
    while !t.is_char_boundary(i) { i -= 1; }
    i
}

pub(super) fn quote_blocks(blocks: &[Block]) -> Option<(usize, usize)> {
    let qi = blocks.iter().position(|b| matches!(b.kind, Kind::Quoted { .. }))?;
    let cite = matches!(blocks[qi].kind, Kind::Quoted { cite: true, .. });
    let para = |i: usize| blocks[i].kind == Kind::Para && !blocks[i].signature;
    let mut lead = qi;
    if cite {
        if qi > 0 && para(qi - 1) && is_attribution(&blocks[qi - 1].text()) { lead -= 1; }
    } else if qi > 0 && para(qi - 1) && blocks[qi - 1].text().starts_with("From:") {
        lead -= 1;
        if qi > 1 && para(qi - 2) && blocks[qi - 2].text().starts_with("----------") { lead -= 1; }
    }
    Some((lead, qi))
}

/// Where a reply's or forward's original starts (its lead paragraphs, then the quote): the rich
/// composer edits the blocks before it and keeps this part as it is.
pub(crate) fn island_start(doc: &Doc) -> Option<usize> {
    quote_blocks(&doc.blocks).map(|(lead, _)| lead)
}

pub(crate) fn unformatted_reply_prefix(doc: &Doc) -> Option<usize> {
    let (lead, _) = quote_blocks(&doc.blocks)?;
    let own = &doc.blocks[..lead];
    (!own.iter().any(|b| b.has_formatting() || b.signature)).then(|| blocks_text(own).len())
}

/// A burst before a large quote can wait for autosave if the quoted island and
/// formatting boundaries are untouched.
pub(crate) fn can_defer_reply_edit(doc: &Doc, old: &str, new: &str) -> bool {
    if let Some(prefix) = unformatted_reply_prefix(doc) {
        return old.get(prefix..).is_some_and(|tail| new.ends_with(tail));
    }
    let Some((lead, _)) = quote_blocks(&doc.blocks) else { return false; };
    let [block] = &doc.blocks[..lead] else { return false; };
    let [run] = block.runs.as_slice() else { return false; };
    if block.signature || !matches!(block.kind, Kind::Para | Kind::Heading(_))
        || run.marks.link.is_some() || run.text.contains('\n') { return false; }
    let Some(tail) = old.strip_prefix(&run.text) else { return false; };
    let Some(prefix) = new.strip_suffix(tail) else { return false; };
    !prefix.is_empty() && !prefix.contains('\n')
}

/// Byte ranges of visible blocks on either side of the quote, in the same projection as lift.
pub(super) fn visible_blocks(doc: &Doc, text: &str) -> Vec<(usize, std::ops::Range<usize>)> {
    if !crate::compose::rich_editor_enabled() { return legacy_visible_blocks(doc, text); }
    let mut out = Vec::new();
    let mut append = |blocks: &[Block], index: usize, mut offset: usize| {
        for (part, value) in html::text_parts(&Doc { blocks: blocks.to_vec() }) {
            let value = clean(&value);
            let end = offset + value.len();
            if text.get(offset..end) == Some(value.as_str()) { out.push((index + part, offset..end)); }
            offset = end + 1;
        }
    };
    if let Some((lead, quote)) = quote_blocks(&doc.blocks) {
        append(&doc.blocks[..lead], 0, 0);
        let tail = &doc.blocks[quote + 1..];
        if !tail.is_empty() {
            let tail_text = exact_blocks_text(tail);
            let tail_at = text.strip_suffix(&tail_text).map_or_else(|| QuoteView::lift_parts(doc, true).2, str::len);
            append(tail, quote + 1, tail_at);
        }
    } else {
        append(&doc.blocks, 0, 0);
    }
    out
}

fn legacy_visible_blocks(doc: &Doc, text: &str) -> Vec<(usize, std::ops::Range<usize>)> {
    let mut out = Vec::new();
    let mut append = |blocks: &[Block], index: usize, mut offset: usize| {
        for (part, value) in html::text_parts(&Doc { blocks: blocks.to_vec() }) {
            let end = offset + clean(&value).len();
            if offset <= text.len() { out.push((index + part, offset..end.min(text.len()))); }
            offset = end + 1;
        }
    };
    if let Some((lead, quote)) = quote_blocks(&doc.blocks) {
        append(&doc.blocks[..lead], 0, 0);
        let tail = &doc.blocks[quote + 1..];
        let len = clean(&blocks_text(tail)).trim_end_matches('\n').len();
        append(tail, quote + 1, text.len().saturating_sub(len));
    } else {
        append(&doc.blocks, 0, 0);
    }
    out
}

/// A plain edit can change generated text or join formatted blocks. Keep the original
/// blocks that still occupy complete paragraphs outside that edit.
pub(crate) fn restore_unchanged_formatting(
    doc: &mut Doc, projected: &Doc, body: &str, before: &Doc, old_projection: &Doc, old: &str,
    (start, end, after): (usize, usize, usize),
) -> bool {
    let current = visible_blocks(projected, body);
    let mut restore = Vec::new();
    let mut lost_formatting = false;
    for (index, span) in visible_blocks(old_projection, old) {
        let block = &before.blocks[index];
        if !block.signature && !block.has_body_formatting() { continue; }
        let shifted = if span.end <= start { Some(span.clone()) }
            else if span.start >= end { Some(span.start + after - end..span.end + after - end) }
            else { None };
        let range = shifted.and_then(|wanted| {
            let first = current.partition_point(|(_, part)| part.start < wanted.start);
            let last = first + current[first..].partition_point(|(_, part)| part.end < wanted.end);
            let (a, first_span) = current.get(first)?;
            let (b, last_span) = current.get(last)?;
            if first_span.start != wanted.start || last_span.end != wanted.end
                || body.get(wanted) != old.get(span) { return None; }
            let after_last = doc.table_range(*b).map_or(b + 1, |r| r.end);
            Some(*a..after_last)
        });
        if let Some(range) = range {
            let end = before.table_range(index).map_or(index + 1, |r| r.end);
            restore.push((range, index..end));
        } else {
            lost_formatting |= block.has_formatting();
        }
    }
    let mut shift = 0;
    for (range, original) in restore {
        let first = range.start.saturating_add_signed(shift);
        let last = range.end.saturating_add_signed(shift);
        let old_len = doc.blocks.len();
        let items = before.blocks[original.clone()].iter().cloned();
        let plain = doc.blocks.splice(first..last, items).collect::<Vec<_>>();
        if doc.blocks[first].kind == Kind::Ordered && doc.ordinal(first) != before.ordinal(original.start) {
            lost_formatting |= doc.blocks[first].has_formatting();
            doc.blocks.splice(first..first + original.len(), plain);
        }
        shift += doc.blocks.len() as isize - old_len as isize;
    }
    lost_formatting
}

pub(crate) fn signature_bytes(doc: &Doc, text: &str) -> Option<std::ops::Range<usize>> {
    if !doc.blocks.iter().any(|block| block.signature) { return None; }
    let mut blocks = visible_blocks(doc, text).into_iter().filter(|(i, _)| doc.blocks[*i].signature);
    let (_, first) = blocks.next()?;
    let end = blocks.last().map_or(first.end, |(_, part)| part.end);
    Some(first.start..end)
}

pub(crate) fn mark_signature_bytes(doc: &mut Doc, projected: &Doc, text: &str, signature: std::ops::Range<usize>) {
    for (i, part) in visible_blocks(projected, text) {
        if part.start < signature.end && part.end > signature.start { doc.blocks[i].signature = true; }
    }
}

/// Follow protected signature content through an ordinary edit of the text area.
pub(crate) fn shift_signature(mut signature: std::ops::Range<usize>, edit: (usize, usize, usize)) -> std::ops::Range<usize> {
    let (p, old_end, new_end) = edit;
    signature.start = if p <= signature.start && signature.start < old_end { p } else { shift(signature.start, edit, true) };
    signature.end = if p < signature.end && signature.end <= old_end { new_end } else { shift(signature.end, edit, false) };
    signature
}

impl QuoteView {
    pub(crate) fn snapshot_bytes(&self) -> usize {
        let lead = self.origin.lead.iter().map(|line| line.len() + std::mem::size_of::<String>()).sum::<usize>();
        let toggled = self.toggled.as_ref().map_or(0, |pair| {
            std::mem::size_of::<(Snap, Snap)>() + pair.0.text.len() + pair.0.hidden.len()
                + pair.1.text.len() + pair.1.hidden.len()
        });
        std::mem::size_of::<Self>() + lead + self.origin.html.len() + self.origin.text.len()
            + self.hidden.len() + self.last.len() + toggled
    }

    /// Takes the quote out of `doc`: the text for the text area (the quote folded away when
    /// the document has it folded) and the quote's view, if the document has one.
    pub fn lift(doc: &Doc) -> (String, Option<QuoteView>) {
        if !crate::compose::rich_editor_enabled() { return Self::legacy_lift(doc); }
        let (text, quote, _) = Self::lift_parts(doc, false);
        (text, quote)
    }

    /// The plain surface uses the full projection during edits. An atomic last block
    /// has an editable placeholder from Doc::fix, shown only if the textarea has that line.
    pub(crate) fn project_for_textarea(doc: &Doc, body: &str) -> (String, Option<QuoteView>) {
        let (mut text, mut quote, tail_at) = Self::lift_parts(doc, true);
        if doc.blocks.last().is_some_and(|b| b.kind == Kind::Para && b.is_empty())
            && doc.blocks.iter().rev().nth(1).is_some_and(|b| b.kind.is_atomic() || b.kind.is_cell())
            && text.strip_suffix('\n') == Some(body) {
            return Self::lift(doc);
        }
        if let Some(view) = &mut quote {
            if !view.open && tail_at == view.at + 2 && text.len() == body.len() + 1
                && text.get(..view.at) == body.get(..view.at) && text.get(tail_at - 1..) == body.get(view.at..) {
                text.remove(view.at);
                view.last.clone_from(&text);
            }
            if view.open && view.origin.cite && text != body {
                let after = &text[view.end..];
                if let Some(actual) = body.strip_prefix(&text[..view.at]).and_then(|rest| rest.strip_suffix(after)) {
                    if comparable_quote_lines(actual).eq(comparable_quote_lines(&text[view.at..view.end])) {
                        view.end = view.at + actual.len();
                        text.clear();
                        text.push_str(body);
                        view.last.clone_from(&text);
                    }
                }
            }
        }
        (text, quote)
    }

    pub(crate) fn normalized_prefix(&self, body: &str) -> bool {
        if !self.open || !self.origin.cite { return false; }
        let (_, section, _) = self.parts(body);
        let canonical = expected(&self.origin);
        section != canonical && comparable_quote_lines(section).eq(comparable_quote_lines(&canonical))
    }

    /// The tail offset comes from the quote's own projection, including its gap,
    /// independently of any edits or trailing line breaks in the textarea.
    fn lift_parts(doc: &Doc, preserve_tail: bool) -> (String, Option<QuoteView>, usize) {
        let blocks = &doc.blocks;
        let Some((ls, qi)) = quote_blocks(blocks) else {
            let text = blocks_text(blocks);
            return (if preserve_tail { text } else { text.trim_end_matches('\n').to_owned() }, None, 0);
        };
        let Kind::Quoted { html: qhtml, text: qtext, open, cite } = blocks[qi].kind.clone() else { unreachable!() };
        let origin = Origin { lead: blocks[ls..qi].iter().map(|b| clean(&b.text())).collect(), html: qhtml, text: clean(&qtext), cite };
        let a = blocks_text(&blocks[..ls]);
        let mut tail = &blocks[qi + 1..];
        if !preserve_tail {
            while tail.last().is_some_and(|b| b.kind == Kind::Para && b.is_empty()) { tail = &tail[..tail.len() - 1]; }
        }
        let tail_body = blocks_text(tail);
        let tail_text = if tail.is_empty() { String::new() } else { format!("\n{tail_body}") };
        let open = open || !cite;
        let section = expected(&origin);
        let (text, end, hidden) = if open {
            (format!("{a}{section}{tail_text}"), a.len() + section.len(), String::new())
        } else {
            (with_gap(format!("{a}{tail_text}"), a.len()), a.len(), section)
        };
        let tail_at = text.len() - tail_body.len();
        let spans = lift_origins(&origin, &blocks[qi]);
        let outside = outside_origins(&blocks[..ls], tail, tail_at);
        let q = QuoteView { origin, open, at: a.len(), end, hidden, spans, outside, last: text.clone(), toggled: None };
        (text, Some(q), tail_at)
    }

    fn legacy_lift(doc: &Doc) -> (String, Option<QuoteView>) {
        let blocks = &doc.blocks;
        let Some((ls, qi)) = quote_blocks(blocks) else {
            return (html::to_text(doc), None);
        };
        let Kind::Quoted { html: qhtml, text: qtext, open, cite } = blocks[qi].kind.clone() else { unreachable!() };
        let origin = Origin { lead: blocks[ls..qi].iter().map(|b| clean(&b.text())).collect(), html: qhtml, text: clean(&qtext), cite };
        let a = blocks_text(&blocks[..ls]);
        let mut tail = &blocks[qi + 1..];
        while tail.last().is_some_and(|b| b.kind == Kind::Para && b.is_empty()) { tail = &tail[..tail.len() - 1]; }
        let tail_text = if tail.iter().all(|b| b.kind == Kind::Para && b.is_empty()) { String::new() } else { format!("\n{}", blocks_text(tail)) };
        let open = open || !cite;
        let section = expected(&origin);
        let (text, end, hidden) = if open {
            (format!("{a}{section}{tail_text}"), a.len() + section.len(), String::new())
        } else {
            (with_gap(format!("{a}{tail_text}"), a.len()), a.len(), section)
        };
        let spans = lift_origins(&origin, &blocks[qi]);
        let tail_at = text.len() - tail_text.len().saturating_sub(1);
        let outside = outside_origins(&blocks[..ls], tail, tail_at);
        let q = QuoteView { origin, open, at: a.len(), end, hidden, spans, outside, last: text.clone(), toggled: None };
        (text, Some(q))
    }

    /// The quote's place in `text`: where it starts and ends (open), or where it would go back
    /// in (folded: start and end are the same).
    pub fn span(&self, text: &str) -> (usize, usize) {
        let (a, s, _) = self.parts(text);
        (a.len(), if self.open { a.len() + s.len() } else { a.len() })
    }

    pub(crate) fn fold_anchor(&self, text: &str) -> FoldAnchor {
        let (at, end) = self.span(text);
        FoldAnchor { open: self.open, at, end }
    }

    pub(crate) fn restore_anchor(&mut self, anchor: FoldAnchor, text: &str) {
        if anchor.open {
            self.hidden.clear();
        } else if self.hidden.is_empty() {
            self.hidden = expected(&self.origin);
        }
        self.open = anchor.open;
        self.at = floor(text, anchor.at);
        self.end = floor(text, anchor.end).max(self.at);
        self.last = text.into();
        self.toggled = None;
    }

    /// Whether the reply's quote can be folded behind the pill (a forward's is not).
    pub fn foldable(&self) -> bool { self.origin.cite }

    /// Brings the offsets up to date with `text`, the text area's text now.
    pub fn track(&mut self, text: &str) {
        if text == self.last { return; }
        // an undo or redo of the last fold or unfold: the state of that text comes back with it
        if let Some(t) = self.toggled.take() {
            let hit = [&t.0, &t.1].into_iter().find(|s| s.text == text).cloned();
            if let Some(s) = hit {
                (self.open, self.at, self.end, self.hidden) = (s.open, s.at, s.end, s.hidden);
                self.spans = s.spans;
                self.outside = s.outside;
                self.last = text.to_string();
                self.toggled = Some(t);
                return;
            }
        }

        let r = edit_region(&self.last, text);
        self.shift_edit(text, r);
        self.last.clear();
        self.last.push_str(text);
    }

    /// Follow a replacement whose range was captured before the text area edited it.
    pub fn track_replacement(&mut self, text: &str, old_len: usize, replaced: std::ops::Range<usize>, end: usize) {
        if self.last.len() != old_len || !self.last.is_char_boundary(replaced.start)
            || !self.last.is_char_boundary(replaced.end) {
            self.track(text);
            return;
        }
        self.toggled = None;
        let start = replaced.start;
        self.shift_edit(text, (start, replaced.end, end));
        self.last.replace_range(replaced, &text[start..end]);
    }

    fn shift_edit(&mut self, text: &str, r: (usize, usize, usize)) {
        let old_at = self.at;
        // an edit that starts above the open quote and ends inside it: all the changed text is
        // the user's, whole lines of it, and the quote starts after them
        let crossed = self.open && r.0 < self.at && self.at < r.1;
        // the quote starts at a line's end, never inside a line of the user's text
        let at = floor(text, shift(self.at, r, true));
        self.at = if crossed { line_end(text, r.2) } else { line_end(text, at) };
        self.end = if self.open { floor(text, shift(self.end, r, false)).max(self.at) } else { self.at };
        if self.open {
            origin::append(&mut self.outside, std::mem::take(&mut self.spans), old_at);
            self.outside.sort_by_key(|span| span.range.start);
            origin::edit(&mut self.outside, r);
            let quote_end = self.at + self.parts(text).1.len();
            self.spans = origin::slice(&self.outside, self.at..quote_end);
            let mut outside = origin::slice(&self.outside, 0..self.at);
            origin::append(&mut outside, origin::slice(&self.outside, quote_end..text.len()), quote_end);
            self.outside = outside;
        } else {
            origin::edit(&mut self.outside, r);
        }
    }

    /// Where the folded quote sits when text follows it: the pill belongs there, on the blank line
    /// after the text before it.
    pub fn gap_at(&self, text: &str) -> Option<usize> {
        if self.open || !self.origin.cite { return None; }
        let at = floor(text, self.at);
        (!text[at..].trim().is_empty()).then_some(at)
    }

    fn snap(&self, text: &str) -> Snap {
        Snap { text: text.to_string(), open: self.open, at: self.at, end: self.end, hidden: self.hidden.clone(),
            spans: self.spans.clone(), outside: self.outside.clone() }
    }

    /// The text before the section, the section, the text after it.
    fn parts<'a>(&'a self, text: &'a str) -> (&'a str, &'a str, &'a str) {
        let at = floor(text, self.at);
        if !self.open { return (&text[..at], &self.hidden, &text[at..]); }
        let mut end = floor(text, self.end).max(at);
        // what follows the quote starts on a line of its own: text typed onto the quote's last line is its
        if end < text.len() && !text[end..].starts_with('\n') {
            end = text[end..].find('\n').map_or(text.len(), |i| end + i);
        }
        (&text[..at], &text[at..end], &text[end..])
    }

    /// Whether an open quote still has quote lines (a reply whose lines were all deleted is plain
    /// text from then on).
    pub fn alive(&self, text: &str) -> bool {
        if !self.origin.cite || !self.open { return true; }
        self.parts(text).1.lines().any(|l| l.starts_with('>'))
    }

    /// Folds the open quote away (`text` is the text area's text now): the new text for the
    /// text area and where a caret at `caret` goes.
    pub fn fold(&mut self, text: &str, caret: usize) -> (String, usize) {
        self.track(text);
        if !self.open || !self.origin.cite { return (text.to_string(), caret); }
        let before = self.snap(text);
        let (a, s, b) = self.parts(text);
        let at = a.len();
        let new = with_gap(format!("{a}{b}"), at);
        let caret = caret.min(at);
        let projection = (at, at + s.len(), new.len() - b.len());
        self.hidden = s.to_string();
        origin::edit(&mut self.outside, projection);
        self.at = at;
        self.end = at;
        self.open = false;
        self.last = new.clone();
        self.toggled = Some(Box::new((before, self.snap(&new))));
        (new, caret)
    }

    /// Puts the folded quote back into the text, where it was folded from.
    pub fn unfold(&mut self, text: &str, caret: usize) -> (String, usize) {
        self.track(text);
        if self.open || !self.origin.cite { return (text.to_string(), caret); }
        let before = self.snap(text);
        let at = floor(text, self.at);
        // the blank line the pill stood on goes with it
        let rest = &text[at..];
        let rest = if !rest.trim().is_empty() && rest.starts_with("\n\n") { &rest[1..] } else { rest };
        let new = format!("{}{}{}", &text[..at], self.hidden, rest);
        origin::edit(&mut self.outside, (at, text.len() - rest.len(), new.len() - rest.len()));
        self.end = at + self.hidden.len();
        self.hidden.clear();
        self.at = at;
        self.open = true;
        self.last = new.clone();
        self.toggled = Some(Box::new((before, self.snap(&new))));
        (new, caret)
    }

    /// The document that goes out for `text`, the text area's text now.
    pub fn doc(&self, text: &str) -> Doc {
        let mut v = self.clone();
        v.track(text);
        let (a, s, b) = v.parts(text);
        let mut blocks = origin::plain_doc(a, &origin::slice(&v.outside, 0..a.len())).blocks;
        blocks.extend(v.section_blocks(s));
        if !b.is_empty() {
            let tail = b.strip_prefix('\n').unwrap_or(b);
            blocks.extend(origin::plain_doc(tail, &origin::slice(&v.outside, text.len() - tail.len()..text.len())).blocks);
        }
        let mut d = Doc { blocks };
        d.fix();
        d
    }

    fn section_blocks(&self, s: &str) -> Vec<Block> {
        let o = &self.origin;
        let body = s.strip_prefix('\n').unwrap_or(s);
        let spans = origin::slice(&self.spans, s.len() - body.len()..s.len());
        if !o.cite {
            if s != expected(o) { return origin::plain_doc(body, &spans).blocks; }
            let quoted_at = body.len() - o.text.len();
            let mut v = Vec::new();
            let mut offset = 0;
            for line in &o.lead {
                let mut lead = Block::para(line);
                origin::mark_block(&mut lead, &origin::slice(&spans, offset..offset + line.len()));
                v.push(lead);
                offset += line.len() + 1;
            }
            let mut quoted = Block::new(Kind::Quoted { html: o.html.clone(), text: o.text.clone(), open: true, cite: false });
            quoted.quote_origins = Some(origin::slice(&spans, quoted_at..body.len()));
            v.push(quoted);
            return v;
        }
        let lines: Vec<&str> = body.split('\n').collect();
        let ranges: Vec<_> = origin::line_spans(body).collect();
        let Some(i) = lines.iter().position(|l| l.starts_with('>')) else { return origin::plain_doc(body, &spans).blocks };
        let j = lines[i..].iter().position(|l| !l.starts_with('>')).map_or(lines.len(), |n| i + n);
        let mut v = if i == 0 { Vec::new() } else {
            let end = ranges[i - 1].end;
            origin::plain_doc(&body[..end], &origin::slice(&spans, 0..end)).blocks
        };
        let mut qtext = String::new();
        let mut source = Vec::new();
        for (line, range) in lines[i..j].iter().zip(&ranges[i..j]) {
            if range.start != ranges[i].start { qtext.push('\n'); }
            let stripped = strip_level(line);
            origin::append(&mut source, origin::slice(&spans, range.end - stripped.len()..range.end), qtext.len());
            qtext.push_str(stripped);
        }
        let unchanged = if crate::compose::rich_editor_enabled() { qtext == o.text }
            else { qtext.trim_end() == o.text.trim_end() || (qtext.trim().is_empty() && o.text.trim().is_empty()) };
        let (qhtml, qtext) = if unchanged {
            (o.html.clone(), o.text.clone())
        } else {
            (quote_html_with_images(&qtext, &source), qtext)
        };
        let mut quoted = Block::new(Kind::Quoted { html: qhtml, text: qtext, open: self.open, cite: true });
        quoted.quote_origins = Some(source);
        v.push(quoted);
        if j < lines.len() {
            let tail = ranges[j].start..body.len();
            v.extend(origin::plain_doc(&body[tail.clone()], &origin::slice(&spans, tail)).blocks);
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply_doc(open: bool) -> Doc {
        let mut d = Doc { blocks: vec![Block::para(""), Block::para("On Mon 2 Mar 2026, 09:00, Ada <ada@example.org> wrote:"),
            Block::new(Kind::Quoted { html: "<p>Lunch at one?</p><blockquote>older</blockquote>".into(), text: "Lunch at one?\n> older".into(), open, cite: true })] };
        d.fix();
        d
    }

    #[test]
    fn a_folded_reply_leaves_only_the_users_text() {
        let (t, q) = QuoteView::lift(&reply_doc(false));
        assert_eq!(t, "");
        let q = q.unwrap();
        assert!(!q.open && q.foldable());
        let text = html::to_text(&q.doc("Sure.")) ;
        assert_eq!(text, "Sure.\nOn Mon 2 Mar 2026, 09:00, Ada <ada@example.org> wrote:\n> Lunch at one?\n> > older");
        let h = html::export(&q.doc("Sure."));
        assert!(h.contains("<p>Lunch at one?</p><blockquote>older</blockquote>"), "{h}");
        assert!(h.contains("<blockquote class=\"gmail_quote\" type=\"cite\""));
    }

    #[test]
    fn open_shows_the_lines_and_unedited_keeps_the_original_html() {
        let (t, q) = QuoteView::lift(&reply_doc(true));
        assert_eq!(t, "\nOn Mon 2 Mar 2026, 09:00, Ada <ada@example.org> wrote:\n> Lunch at one?\n> > older");
        let q = q.unwrap();
        let h = html::export(&q.doc(&t));
        assert!(h.contains("<p>Lunch at one?</p><blockquote>older</blockquote>"));
    }

    #[test]
    fn open_edit_collapse_again() {
        let (t, mut q) = QuoteView::lift(&reply_doc(false));
        let mut q = q.take().unwrap();
        let (t, caret) = q.unfold(&t, 0);
        assert!(q.open && t.contains("> Lunch at one?"));
        // the user types above the quote and trims a line of it
        let t = t.replacen('\n', "Hi\n", 1);
        q.track(&t);
        let t = t.replace("> Lunch at one?\n", "");
        q.track(&t);
        let d = q.doc(&t);
        let h = html::export(&d);
        assert!(!h.contains("Lunch at one?"), "{h}");
        assert!(h.contains("older"), "{h}");
        assert!(h.contains("<blockquote class=\"gmail_quote\" type=\"cite\""));
        assert_eq!(html::to_text(&d), "Hi\nOn Mon 2 Mar 2026, 09:00, Ada <ada@example.org> wrote:\n> > older");
        // folded again: the edit stays
        let (t2, _) = q.fold(&t, caret);
        assert_eq!(t2, "Hi");
        assert!(!q.open);
        assert_eq!(html::to_text(&q.doc("Hi!")), "Hi!\nOn Mon 2 Mar 2026, 09:00, Ada <ada@example.org> wrote:\n> > older");
    }

    #[test]
    fn deleting_every_quote_line_ends_the_quote() {
        let (_, q) = QuoteView::lift(&reply_doc(true));
        let q = q.unwrap();
        assert!(!q.alive("\nOn Mon 2 Mar 2026, 09:00, Ada <ada@example.org> wrote:"));
        let d = q.doc("thanks\nOn Mon 2 Mar 2026, 09:00, Ada <ada@example.org> wrote:");
        assert!(!d.blocks.iter().any(|b| matches!(b.kind, Kind::Quoted { .. })));
    }

    #[test]
    fn nested_lines_make_nested_blockquotes() {
        let h = quote_html(&["a".into(), "> b".into(), "> > c".into(), "d".into()]);
        assert!(h.starts_with("<div>a</div><blockquote"));
        assert_eq!(h.matches("<blockquote").count(), 2);
        assert!(h.ends_with("<div>d</div>"));
    }

    #[test]
    fn tracking_follows_edits_above_and_below() {
        let (t, q) = QuoteView::lift(&reply_doc(false));
        let mut q = q.unwrap();
        // typing where the quote goes back in stays before it
        let t = format!("{t}Hello");
        q.track(&t);
        let (open, _) = q.unfold(&t, 5);
        assert!(open.starts_with("Hello\nOn Mon"), "{open}");
    }

    #[test]
    fn a_signature_below_the_quote_stays_below() {
        let mut d = reply_doc(false);
        d.blocks.insert(d.blocks.len() - 1, Block::para(""));
        d.blocks.insert(d.blocks.len() - 1, Block::para("-- "));
        d.blocks.insert(d.blocks.len() - 1, Block::para("Robin"));
        let (t, q) = QuoteView::lift(&d);
        assert_eq!(t, "\n\n-- \nRobin");
        let q = q.unwrap();
        let out = html::to_text(&q.doc("Yes\n\n-- \nRobin"));
        assert!(out.starts_with("Yes\nOn Mon"), "{out}");
        assert!(out.ends_with("> > older\n\n-- \nRobin"), "{out}");
    }

    #[test]
    fn a_forward_stays_open_and_unedited_keeps_its_html() {
        let mut d = Doc { blocks: vec![Block::para(""), Block::para("---------- Forwarded message ----------"), Block::para("From: A\nDate: d\nSubject: s"),
            Block::new(Kind::Quoted { html: "<p>orig <b>x</b></p>".into(), text: "orig x".into(), open: true, cite: false })] };
        d.fix();
        let (t, q) = QuoteView::lift(&d);
        let q = q.unwrap();
        assert!(q.open && !q.foldable());
        assert_eq!(t, "\n---------- Forwarded message ----------\nFrom: A\nDate: d\nSubject: s\norig x");
        assert!(html::export(&q.doc(&t)).contains("<p>orig <b>x</b></p>"));
        let edited = t.replace("orig x", "orig y");
        let out = q.doc(&edited);
        assert!(!out.blocks.iter().any(|b| matches!(b.kind, Kind::Quoted { .. })));
        assert!(html::to_text(&out).contains("orig y"));
    }

    const ATTR: &str = "On Mon 2 Mar 2026, 09:00, Ada <ada@example.org> wrote:";

    #[test]
    fn a_paste_over_a_selection_spanning_the_quotes_start_keeps_the_users_line_whole() {
        let (t, q) = QuoteView::lift(&reply_doc(true));
        let mut q = q.unwrap();
        let t = format!("Hi{t}");
        q.track(&t);
        // "i", the line break and "On" replaced by "ey"
        let t = t.replacen("i\nOn", "ey", 1);
        q.track(&t);
        let out = html::to_text(&q.doc(&t));
        assert!(out.starts_with("Hey Mon 2 Mar 2026, 09:00, Ada <ada@example.org> wrote:\n> Lunch at one?"), "{out}");
        assert!(!out.lines().any(|l| l == "H" || l.starts_with("ey ")), "{out}");
    }

    #[test]
    fn an_edit_from_above_into_the_quote_leaves_every_user_character_visible() {
        let (t, q) = QuoteView::lift(&reply_doc(true));
        let mut q = q.unwrap();
        let t = format!("Hello world{t}");
        q.track(&t);
        // one diff: from the middle of the user's line to the middle of the quote's first line
        let a = t.find("ello").unwrap();
        let b = t.find("at one").unwrap();
        let t = format!("{}ullo {}", &t[..a], &t[b..]);
        q.track(&t);
        let (folded, _) = q.fold(&t, 0);
        assert!(folded.starts_with("Hullo at one?"), "{folded}");
        let out = html::to_text(&q.doc(&folded));
        assert_eq!(out.matches("at one?").count(), 1, "{out}");
        assert!(out.contains("> > older"), "{out}");
    }

    #[test]
    fn a_folded_quote_with_text_below_has_its_pill_on_a_blank_line_between() {
        let mut d = reply_doc(false);
        d.blocks.insert(d.blocks.len() - 1, Block::para(""));
        d.blocks.insert(d.blocks.len() - 1, Block::para("-- "));
        d.blocks.insert(d.blocks.len() - 1, Block::para("Robin"));
        let (t, q) = QuoteView::lift(&d);
        let mut q = q.unwrap();
        assert_eq!(q.gap_at(&t), Some(0));
        // text typed below the open quote: folded, it stays below the pill's blank line
        let (open, _) = q.unfold(&t, 0);
        let typed = format!("{open}\nbelow");
        q.track(&typed);
        let (folded, _) = q.fold(&typed, 0);
        let at = q.gap_at(&folded).expect("the pill has a line of its own");
        assert!(folded[at..].starts_with("\n\n"), "{folded:?}");
        assert!(folded[at..].ends_with("below"), "{folded:?}");
        let out = html::to_text(&q.doc(&folded));
        assert!(out.find(ATTR).unwrap() < out.find("below").unwrap(), "{out}");
        // opening it again takes the blank line back
        let (open2, _) = q.unfold(&folded, 0);
        assert!(!open2.contains("\n\n\n"), "{open2:?}");
    }

    #[test]
    fn undoing_or_redoing_a_fold_brings_the_quote_state_back() {
        let (t, q) = QuoteView::lift(&reply_doc(false));
        let mut q = q.unwrap();
        let (open, _) = q.unfold(&t, 0);
        let (folded, _) = q.fold(&open, 0);
        assert!(!q.open);
        // undo: the open text is back
        q.track(&open);
        assert!(q.open && html::to_text(&q.doc(&open)).matches("Lunch at one?").count() == 1);
        // redo: folded again
        q.track(&folded);
        assert!(!q.open && html::to_text(&q.doc(&folded)).matches("Lunch at one?").count() == 1);
    }

    #[test]
    fn the_quotes_text_is_the_text_areas() {
        assert_eq!(clean("a\r\nb\rc\u{2028}d\u{85}e\x0cf\tg"), "a\nb\nc\nd\nef\tg");
    }
}
