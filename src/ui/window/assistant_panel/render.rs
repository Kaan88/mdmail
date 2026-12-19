//! Layout and paint the core's Markdown block tree with the toolkit's native rich text.
use super::*;
use ai::markdown::{self, Align, Block, Inline};
use mdshared_ui::gfx::Brush;
use parley::{Alignment, AlignmentOptions, FontFamily, FontStyle, FontWeight, Layout, LayoutContext, LineHeight, StyleProperty};
use std::ops::Range;
use std::cell::Cell;
use std::rc::Rc;

thread_local! {
    static SHAPER: std::cell::RefCell<(parley::FontContext, LayoutContext<Brush>)> =
        std::cell::RefCell::new((mdshared_text::shared_fonts(), LayoutContext::new()));
}

#[derive(Clone, Default, Hash)]
struct Style {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    link: bool,
}

#[derive(Default)]
struct Rich {
    text: String,
    spans: Vec<(Range<usize>, Style)>,
    links: Vec<(Range<usize>, String)>,
}

impl Rich {
    fn run(&mut self, text: &str, style: Style) {
        let start = self.text.len();
        self.text.push_str(text);
        self.spans.push((start..self.text.len(), style));
    }

    fn inlines(&mut self, content: &[Inline], style: Style) {
        for part in content {
            match part {
                Inline::Text(s) => self.run(s, style.clone()),
                Inline::Code(s) => self.run(s, Style { code: true, ..style.clone() }),
                Inline::Strong(children) => self.inlines(children, Style { bold: true, ..style.clone() }),
                Inline::Emph(children) => self.inlines(children, Style { italic: true, ..style.clone() }),
                Inline::Strike(children) => self.inlines(children, Style { strike: true, ..style.clone() }),
                Inline::Link { href, content } => {
                    let start = self.text.len();
                    let valid = !style.link && transcript::safe_link(href);
                    self.inlines(content, Style { link: style.link || valid, ..style.clone() });
                    if valid { self.link(start, href); }
                }
                Inline::Image { alt, href } => {
                    let start = self.text.len();
                    let valid = !style.link && transcript::safe_link(href);
                    self.run(&format!("[img] {alt}"), Style { link: style.link || valid, ..style.clone() });
                    if valid { self.link(start, href); }
                }
                Inline::Break => self.run("\n", style.clone()),
            }
        }
    }

    fn link(&mut self, start: usize, href: &str) {
        if start < self.text.len() { self.links.push((start..self.text.len(), href.into())); }
    }
}

fn shift_range(range: &mut Range<usize>, edits: &[(Range<usize>, Range<usize>)]) -> bool {
    if edits.iter().any(|(old, _)| old.start < range.end && range.start < old.end) { return false; }
    let shift = |at: usize| edits.iter().rev().find(|(old, _)| old.end <= at)
        .map_or(at, |(old, new)| new.end + (at - old.end));
    *range = shift(range.start)..shift(range.end);
    true
}

#[derive(Clone, Copy)]
struct Shaping {
    scale: f32,
    font: Font,
    width: Option<f32>,
    align: Alignment,
    accent: Rgb,
}

impl Text {
    fn shape(&self) -> Layout<Brush> {
        let Shaping { scale, font, width, align, accent } = self.shaping;
        let rgb = |c: Rgb| [c[0], c[1], c[2], 0];
        SHAPER.with_borrow_mut(|(fonts, cx)| {
            let mut b = cx.ranged_builder(fonts, &self.text, scale, true);
            let family = if font.mono { crate::rte::layout::MONO_FONT } else { crate::rte::layout::BODY_FONT };
            b.push_default(StyleProperty::FontFamily(FontFamily::named(family)));
            b.push_default(StyleProperty::FontSize(font.size));
            b.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(1.4)));
            b.push_default(StyleProperty::Brush(rgb(font.ink)));
            if font.bold { b.push_default(StyleProperty::FontWeight(FontWeight::SEMI_BOLD)); }
            for (range, style) in &self.runs {
                if style.bold { b.push(StyleProperty::FontWeight(FontWeight::BOLD), range.clone()); }
                if style.italic { b.push(StyleProperty::FontStyle(FontStyle::Italic), range.clone()); }
                if style.strike { b.push(StyleProperty::Strikethrough(true), range.clone()); }
                if style.code { b.push(StyleProperty::FontFamily(FontFamily::named(crate::rte::layout::MONO_FONT)), range.clone()); }
                if style.link {
                    b.push(StyleProperty::Brush(rgb(accent)), range.clone());
                    b.push(StyleProperty::Underline(true), range.clone());
                }
            }
            let mut layout = b.build(&self.text);
            layout.break_all_lines(width.map(|w| w.max(1.0) * scale));
            layout.align(align, AlignmentOptions::default());
            layout
        })
    }
}

#[derive(Clone, Copy)]
struct Font {
    size: f32,
    ink: Rgb,
    bold: bool,
    mono: bool,
}

#[derive(Clone)]
pub(super) struct Text {
    pub layout: Option<Rc<Layout<Brush>>>,
    pub text: String,
    pub links: Vec<(Range<usize>, String)>,
    pub spans: Vec<mdshared_ui::seltext::rich::Span>,
    pub key: Option<u64>,
    cache_key: transcript::LayoutKey,
    shaping: Shaping,
    runs: Vec<(Range<usize>, Style)>,
    masks: Vec<Range<usize>>,
}

#[derive(Clone)]
pub(super) enum Shape {
    Text(Text),
    Fill(Rgb),
    Bubble,
    Frame { radius: f32, fill: Rgb, line: Rgb },
    Control { hit: Hit, label: String, kind: button::Kind, enabled: bool },
    Scroll { children: Rc<Vec<Item>>, extent: f32, horizontal: bool, ordered_lines: bool, key: Option<u64> },
}

#[derive(Clone)]
pub(super) struct Item {
    pub rect: Rect,
    pub shape: Shape,
    source: usize,
}

#[derive(Clone, Copy, Default)]
struct Prefix {
    bytes: usize,
    shapes: usize,
    height: f32,
    drafts: usize,
}

#[derive(Clone)]
struct FencePreview {
    syntax: markdown::Fence,
    body_start: usize,
    next_line: usize,
    scroll: usize,
    complete_items: usize,
    complete_height: f32,
    complete_extent: f32,
    source: usize,
    first_key: u32,
}

#[derive(Clone)]
pub(super) struct Page {
    pub items: Vec<Item>,
    pub height: f32,
    prefix: Prefix,
    answer_len: usize,
    fence: Option<FencePreview>,
    source: usize,
    revision: Option<(u64, bool)>,
    frozen: Option<Frozen>,
    projection: Option<(Vec<Item>, f32)>,
    selection_changed: bool,
    layouts_retained: bool,
    semantics: std::cell::OnceCell<RowSemantics>,
    semantic_prefix: std::cell::RefCell<SemanticPrefix>,
    #[cfg(test)]
    parses: usize,
    #[cfg(test)]
    fence_line_visits: usize,
    #[cfg(test)]
    pub semantic_builds: Cell<usize>,
    #[cfg(test)]
    semantic_work: Cell<SemanticWork>,
}

#[derive(Clone)]
pub(super) struct RowSemantics {
    pub text: String,
    pub links: Vec<(u64, u64, String)>,
    pub accessibility_text: std::cell::OnceCell<Rc<mdshared_ui::a11y::accesskit::Node>>,
}

#[derive(Clone, Default)]
struct SemanticText {
    text: String,
    links: Vec<(u64, u64, String)>,
    pieces: usize,
    has_key: bool,
}

#[derive(Clone, Copy, Default)]
struct SemanticWork {
    #[cfg(test)]
    pieces: usize,
    #[cfg(test)]
    scanned: usize,
}

impl SemanticText {
    fn collect(&mut self, items: &[Item], _work: &mut SemanticWork) {
        for item in items {
            match &item.shape {
                Shape::Text(text) if text.key.is_some() => {
                    if self.pieces != 0 { self.text.push('\n'); }
                    self.pieces += 1;
                    #[cfg(test)]
                    { _work.pieces += 1; }
                    self.text.push_str(&text.text);
                    let piece = text.key.unwrap();
                    self.links.extend(text.links.iter().enumerate().filter_map(|(i, (range, _))| {
                        Some((piece, i as u64, text.text.get(range.clone())?.to_owned()))
                    }));
                }
                Shape::Scroll { children, .. } => self.collect(children, _work),
                _ => {}
            }
        }
    }

    fn append(&mut self, items: &[Item], redactor: &ai::redact::Redactor, work: &mut SemanticWork) {
        let prior = self.text.len();
        self.collect(items, work);
        let max_key = redactor.max_key_bytes();
        if self.has_key || max_key == 0 || prior == self.text.len() { return; }
        let mut start = prior.saturating_sub(max_key - 1);
        while !self.text.is_char_boundary(start) { start -= 1; }
        let appended = &self.text[start..];
        #[cfg(test)]
        { work.scanned += appended.len(); }
        self.has_key = redactor.contains_key(appended);
    }
}

#[derive(Clone, Default)]
struct SemanticPrefix {
    buffer: SemanticText,
    shapes: usize,
    fence: Option<SemanticFence>,
}

#[derive(Clone)]
struct SemanticFence {
    source: usize,
    lines: usize,
    text_len: usize,
    link_len: usize,
    pieces: usize,
    has_key: bool,
}

impl SemanticPrefix {
    fn collect(&mut self, page: &Page, redactor: &ai::redact::Redactor, work: &mut SemanticWork) -> SemanticText {
        let fence = page.fence.as_ref();
        // A closed email fence can promote its preview to a card. Revisit its text
        // once, and keep the earlier Markdown prefix intact.
        if self.fence.as_ref().is_some_and(|old| fence.is_none_or(|new| old.source != new.source)) {
            let old = self.fence.take().unwrap();
            self.buffer.text.truncate(old.text_len);
            self.buffer.links.truncate(old.link_len);
            self.buffer.pieces = old.pieces;
            self.buffer.has_key = old.has_key;
        }
        let stable = page.prefix.shapes;
        self.buffer.append(&page.items[self.shapes..stable], redactor, work);
        self.shapes = stable;
        let Some(fence) = fence else {
            let mut result = self.buffer.clone();
            result.append(&page.items[stable..], redactor, work);
            return result;
        };
        let Shape::Scroll { children, .. } = &page.items[fence.scroll].shape else { unreachable!("open fence scroller"); };
        let completed = self.fence.get_or_insert_with(|| {
            let before = SemanticFence { source: fence.source, lines: 0, text_len: self.buffer.text.len(),
                link_len: self.buffer.links.len(), pieces: self.buffer.pieces, has_key: self.buffer.has_key };
            self.buffer.append(&page.items[stable..fence.scroll], redactor, work);
            before
        });
        self.buffer.append(&children[completed.lines..fence.complete_items], redactor, work);
        completed.lines = fence.complete_items;
        let mut result = self.buffer.clone();
        result.append(&children[completed.lines..], redactor, work);
        result
    }
}

#[derive(Clone)]
struct Frozen {
    items: Vec<Item>,
    range: Endpoints,
    value: String,
    first: usize,
    last: usize,
    source_end: usize,
    fence: Option<FencePreview>,
    projected_fence: Option<Box<Page>>,
}

impl Page {
    pub(super) fn new() -> Self {
        Self { items: vec![], height: 0.0, prefix: Prefix::default(), answer_len: 0, fence: None,
            source: 0, revision: None, frozen: None, projection: None, selection_changed: false, layouts_retained: true,
            semantics: Default::default(), semantic_prefix: Default::default(),
            #[cfg(test)]
            parses: 0,
            #[cfg(test)]
            fence_line_visits: 0,
            #[cfg(test)]
            semantic_builds: Cell::new(0),
            #[cfg(test)]
            semantic_work: Cell::new(SemanticWork::default()),
        }
    }

    pub fn shown(&self) -> &[Item] {
        self.projection.as_ref().map_or(&self.items, |(items, _)| items)
    }

    pub fn shown_height(&self) -> f32 {
        self.projection.as_ref().map_or(self.height, |(_, height)| *height)
    }

    #[cfg(test)]
    pub fn readable(&self) -> String {
        fn text<'a>(items: &'a [Item], output: &mut Vec<&'a str>) {
            for item in items {
                match &item.shape {
                    Shape::Text(t) if t.key.is_some() => output.push(&t.text),
                    Shape::Scroll { children, .. } => text(children, output),
                    _ => {}
                }
            }
        }
        let mut output = Vec::new();
        text(self.shown(), &mut output);
        output.join("\n")
    }

    pub fn semantics(&self, redactor: &ai::redact::Redactor) -> &RowSemantics {
        self.semantics.get_or_init(|| {
            #[cfg(test)]
            self.semantic_builds.set(self.semantic_builds.get() + 1);
            let mut work = SemanticWork::default();
            let shown = if self.projection.is_some() {
                let mut shown = SemanticText::default();
                shown.append(self.shown(), redactor, &mut work);
                shown
            } else {
                let mut prefix = self.semantic_prefix.borrow_mut();
                let shown = prefix.collect(self, redactor, &mut work);
                if !self.revision.is_some_and(|(_, streaming)| streaming) {
                    *prefix = SemanticPrefix::default();
                }
                shown
            };
            let SemanticText { mut text, links, has_key, .. } = shown;
            if has_key {
                #[cfg(test)]
                { work.scanned += text.len(); }
                text = redactor.outgoing_text(&text);
            }
            #[cfg(test)]
            self.semantic_work.set(work);
            RowSemantics { text, links, accessibility_text: Default::default() }
        })
    }

    pub fn needs_update(&self, revision: u64, streaming: bool, selected: bool) -> bool {
        self.revision != Some((revision, streaming)) || self.frozen.is_some() && (!selected || self.selection_changed)
    }

    pub fn selection_changed(&mut self) -> bool {
        self.selection_changed = self.frozen.is_some();
        self.selection_changed
    }

    pub fn has_frozen_selection(&self) -> bool { self.frozen.is_some() }

    pub fn keep_layouts(&mut self, cache: &std::cell::RefCell<transcript::Layouts>, keep: bool) {
        if self.layouts_retained == keep { return; }
        self.layouts_retained = keep;
        fn walk(items: &mut [Item], cache: &std::cell::RefCell<transcript::Layouts>, keep: bool) {
            for item in items {
                match &mut item.shape {
                    Shape::Text(text) if keep && text.layout.is_none() => {
                        text.layout = Some(cache.borrow_mut().get(text.cache_key, text.text.len(), || text.shape()));
                    }
                    Shape::Text(text) if !keep => text.layout = None,
                    Shape::Scroll { children, .. } => walk(Rc::make_mut(children).as_mut_slice(), cache, keep),
                    _ => {}
                }
            }
        }
        walk(&mut self.items, cache, keep);
        if let Some(frozen) = &mut self.frozen {
            walk(&mut frozen.items, cache, keep);
            if let Some(projected) = &mut frozen.projected_fence { projected.keep_layouts(cache, keep); }
        }
        if let Some((items, _)) = &mut self.projection { walk(items, cache, keep); }
    }

    fn push(&mut self, rect: Rect, shape: Shape) {
        self.items.push(Item { rect, shape, source: self.source });
        self.height = self.height.max(rect.bottom());
    }

    fn background(&mut self, rect: Rect, radius: f32, fill: Rgb, line: Rgb) {
        self.items.insert(0, Item { rect, shape: Shape::Frame { radius, fill, line }, source: self.source });
        self.height = self.height.max(rect.bottom());
    }

    fn control(&mut self, rect: Rect, hit: Hit, label: impl Into<String>, kind: button::Kind, enabled: bool) {
        self.push(rect, Shape::Control { hit, label: label.into(), kind, enabled });
    }
}

struct Flow<'a, 'p> {
    p: &'a mut Painter<'p>,
    pal: Palette,
    size: f32,
    row: usize,
    high_contrast: bool,
    draft_count: usize,
    reply: Option<&'a ReplyTarget>,
    draft_failure: Option<(usize, DraftAction, &'a str)>,
    row_id: u64,
    cache: Option<&'a std::cell::RefCell<transcript::Layouts>>,
    redactor: &'a ai::redact::Redactor,
    redacted: &'a Cell<bool>,
    source: usize,
    next_key: Cell<u32>,
}

impl Flow<'_, '_> {
    fn font(&self, size: f32, ink: Rgb) -> Font { Font { size, ink, bold: false, mono: false } }

    fn key(&self) -> u64 {
        let next = self.next_key.get();
        self.next_key.set(next + 1);
        ((self.source as u64) << 32) | u64::from(next)
    }

    fn block(&mut self, page: &mut Page, source: usize) {
        self.source = source;
        self.next_key.set(0);
        page.source = source;
    }

    fn text(&self, page: &mut Page, x: f32, y: f32, w: f32, content: &str, font: Font) {
        let mut rich = Rich::default();
        rich.run(content, Style::default());
        self.rich(page, x, y, Some(w), rich, font, Alignment::Start, false);
    }

    fn literal(&self, page: &mut Page, x: f32, y: f32, w: f32, content: &str, font: Font) {
        self.rich(page, x, y, Some(w), Rich { text: content.into(), ..Default::default() }, font, Alignment::Start, true);
    }

    fn shape(&self, rich: Rich, font: Font, width: Option<f32>, align: Alignment, selectable: bool) -> Text {
        self.shape_piece(rich, font, width, align, selectable, self.key())
    }

    fn shape_piece(&self, mut rich: Rich, font: Font, width: Option<f32>, align: Alignment, selectable: bool, key: u64) -> Text {
        let mut masks = Vec::new();
        if let Some((safe, edits)) = self.redactor.display_edits(&rich.text) {
            // Markdown can join runs into a key that was absent from the provider bytes.
            // Offsets into the original text no longer describe styles or link targets.
            rich.text = safe;
            rich.spans.retain_mut(|(range, _)| shift_range(range, &edits));
            rich.links.retain_mut(|(range, _)| shift_range(range, &edits));
            masks.extend(edits.into_iter().map(|(_, shown)| shown));
            self.redacted.set(true);
        }
        rich.links.retain(|(_, href)| {
            if !self.redactor.contains_key(href) { return true; }
            self.redacted.set(true);
            false
        });
        let scale = self.p.scale;
        let accent = self.pal.accent;
        let mut digest = std::collections::hash_map::DefaultHasher::new();
        use std::hash::{Hash, Hasher};
        (&rich.text, &rich.links, &rich.spans, font.size.to_bits(), font.ink, font.bold, font.mono,
            align as u8, accent, self.high_contrast).hash(&mut digest);
        let cache_key = transcript::LayoutKey::new(self.row_id, key, width.map(|w| w.max(1.0)), scale, digest.finish());
        let spans = rich.links.iter().enumerate().map(|(i, (range, _))| {
            mdshared_ui::seltext::rich::Span::new(range.clone(), i as u64)
        }).collect();
        let mut text = Text { layout: None, text: rich.text, links: rich.links, spans, key: selectable.then_some(key),
            cache_key, shaping: Shaping { scale, font, width, align, accent }, runs: rich.spans, masks };
        text.layout = Some(self.cache.map_or_else(|| Rc::new(text.shape()), |cache| {
            cache.borrow_mut().get(cache_key, text.text.len(), || text.shape())
        }));
        text
    }

    fn rich(&self, page: &mut Page, x: f32, y: f32, w: Option<f32>, rich: Rich, font: Font, align: Alignment, selectable: bool) {
        let text = self.shape(rich, font, w, align, selectable);
        let layout = text.layout.as_ref().unwrap();
        let height = (layout.height() / self.p.scale).ceil();
        let width = w.unwrap_or_else(|| (layout.full_width() / self.p.scale).ceil());
        page.push(Rect::new(x, y, width, height), Shape::Text(text));
    }

    fn prose(&self, page: &mut Page, x: f32, y: f32, w: f32, runs: &[Inline], font: Font, align: Alignment) {
        let mut rich = Rich::default();
        rich.inlines(runs, Style::default());
        self.rich(page, x, y, Some(w), rich, font, align, true);
    }

    fn blocks(&mut self, page: &mut Page, x: f32, mut y: f32, w: f32, blocks: &[Block]) {
        for block in blocks {
            let font = self.font(self.size, self.pal.text);
            match block {
                Block::Paragraph(runs) | Block::Text(runs) => self.prose(page, x, y, w, runs, font, Alignment::Start),
                Block::Plain(text) => self.literal(page, x, y, w, text, font),
                Block::Heading { level, content } => {
                    let size = self.size + f32::from(7 - level);
                    self.prose(page, x, y, w, content, Font { size, bold: true, ..font }, Alignment::Start);
                }
                Block::Quote(body) => {
                    self.blocks(page, x + 12.0, y + 2.0, w - 12.0, body);
                    page.push(Rect::new(x, y, 2.0, page.height - y + 2.0), Shape::Fill(self.pal.line));
                }
                Block::Rule => page.push(Rect::new(x, y + 4.0, w, 1.0), Shape::Fill(self.pal.line)),
                Block::List { ordered, start, items, .. } => {
                    let indent = (if *ordered { 32.0_f32 } else { 22.0 }).min((w - 70.0).max(4.0));
                    let mut top = y;
                    for (i, item) in items.iter().enumerate() {
                        let marker = match (item.task, ordered) {
                            (Some(true), _) => "☑".into(),
                            (Some(false), _) => "☐".into(),
                            (None, true) => format!("{}.", start.saturating_add(i as u64)),
                            _ => "•".into(),
                        };
                        if let Some((Block::Text(runs) | Block::Paragraph(runs), rest)) = item.content.split_first() {
                            let mut rich = Rich::default();
                            rich.run(&format!("{marker} "), Style::default());
                            rich.inlines(runs, Style::default());
                            self.rich(page, x + 1.0, top, Some(w - 1.0), rich, font, Alignment::Start, true);
                            self.blocks(page, x + indent, page.height + 8.0, w - indent, rest);
                        } else {
                            self.literal(page, x + 1.0, top, indent, &marker, font);
                            self.blocks(page, x + indent, top, w - indent, &item.content);
                        }
                        top = page.height + 2.0;
                    }
                }
                Block::Code { lang, text } => self.code(page, x, y, w, lang, text),
                Block::Table { aligns, head, rows } => self.table(page, x, y, w, aligns, head, rows),
                Block::Email(text) => self.draft(page, x, y, w, text),
            }
            y = page.height + 8.0;
        }
    }

    fn code(&self, page: &mut Page, x: f32, y: f32, w: f32, lang: &str, text: &str) {
        let key = self.key();
        let mut content = Page::new();
        let mut top = 6.0;
        if !lang.is_empty() {
            self.text(&mut content, 8.0, top, (w - 16.0).max(1.0), lang, self.font(self.size - 2.0, self.pal.muted));
            top = content.height + 3.0;
        }
        let mut extent = w;
        for line in text.split('\n') {
            let item = self.code_line(line, top);
            top = item.rect.bottom();
            extent = extent.max(item.rect.right() + 8.0);
            content.items.push(item);
        }
        self.scroller(page, x, y, w, top + 6.0, content, extent, true, true, Some(key));
    }

    fn code_line(&self, line: &str, y: f32) -> Item {
        let size = self.size - 1.0;
        let font = Font { mono: true, ..self.font(size, self.pal.text) };
        let scale = self.p.scale;
        let text = self.shape(Rich { text: line.into(), ..Default::default() }, font, None, Alignment::Start, true);
        let layout = text.layout.as_ref().unwrap();
        let height = (layout.height() / scale).max(1.4 * size).ceil();
        let width = (layout.full_width() / scale).ceil().max(1.0);
        Item { rect: Rect::new(8.0, y, width, height), shape: Shape::Text(text), source: self.source }
    }

    fn begin_fence(&self, page: &mut Page, syntax: markdown::Fence, start: usize, w: f32) {
        let key = self.key();
        let mut content = Page::new();
        if !syntax.lang.is_empty() {
            self.text(&mut content, 8.0, 6.0, (w - 16.0).max(1.0), &syntax.lang, self.font(self.size - 2.0, self.pal.muted));
        }
        let complete_items = content.items.len();
        let complete_height = if complete_items == 0 { 6.0 } else { content.height + 3.0 };
        let scroll = page.items.len() + 1;
        let top = if page.items.is_empty() { 0.0 } else { page.height + 8.0 };
        self.scroller(page, 0.0, top, w, complete_height + 6.0, content, w, true, true, Some(key));
        page.fence = Some(FencePreview { syntax, body_start: start, next_line: start, scroll, complete_items,
            complete_height, complete_extent: w, source: self.source, first_key: self.next_key.get() });
    }

    fn append_fence(&mut self, page: &mut Page, source: &str, streaming: bool, promote_email: bool) -> bool {
        let Some(mut fence) = page.fence.take() else { return false; };
        self.block(page, fence.source);
        let caption = usize::from(!fence.syntax.lang.is_empty());
        self.next_key.set(fence.first_key + (fence.complete_items - caption) as u32);
        let item = &mut page.items[fence.scroll];
        let Shape::Scroll { children, extent, .. } = &mut item.shape else { unreachable!("fence preview is a scroller"); };
        let children = Rc::make_mut(children);
        children.truncate(fence.complete_items);
        let w = item.rect.w;
        let mut top = fence.complete_height;
        let mut widest = fence.complete_extent;
        let mut end = None;
        loop {
            #[cfg(test)]
            { page.fence_line_visits += 1; }
            let raw = &source[fence.next_line..];
            let (line, advance) = next_fence_line(raw, streaming);
            if (advance.is_some() || !streaming) && fence.syntax.closes(line) {
                end = Some((fence.next_line, fence.next_line + advance.unwrap_or(raw.len())));
                break;
            }
            // A partial delimiter might grow into a code line. It stays out of the preview
            // until the next chunk settles it, and never exposes a draft action.
            if fence.syntax.closes(line) { break; }
            let body = fence.syntax.body_line(line);
            let (restored, unsettled_tag) = restore_fence_line(source, &fence, &body, advance, streaming);
            let item = self.code_line(&restored, top);
            top = item.rect.bottom();
            widest = widest.max(item.rect.right() + 8.0);
            children.push(item);
            let Some(advance) = advance.filter(|_| !unsettled_tag) else { break; };
            fence.next_line += advance;
            fence.complete_items = children.len();
            fence.complete_height = top;
            fence.complete_extent = widest;
        }
        if end.is_some() && children.len() == usize::from(!fence.syntax.lang.is_empty()) {
            let item = self.code_line("", top);
            top = item.rect.bottom();
            children.push(item);
        }
        *extent = widest;
        item.rect.h = top + 6.0 + bar_band(w, widest);
        let rect = item.rect;
        page.items[fence.scroll - 1].rect = rect;
        page.height = rect.bottom();
        let Some((closing, next)) = end else {
            if streaming { page.fence = Some(fence); }
            return true;
        };
        if promote_email && fence.syntax.lang == "email" {
            // An open email fence is a code preview. Its finished card switches to wrapped
            // prose and gains actions, so this transition builds the draft layout once.
            let body = visible_text(&source[fence.body_start..closing]).replace("\r\n", "\n").replace('\r', "\n");
            let body = body.strip_suffix('\n').unwrap_or(&body);
            let body = body.split('\n').map(|line| fence.syntax.body_line(line)).collect::<Vec<_>>().join("\n");
            page.items.truncate(fence.scroll - 1);
            page.height = page.prefix.height;
            self.next_key.set(0);
            self.draft(page, rect.x, rect.y, w, &body);
        }
        page.prefix = Prefix { bytes: next, shapes: page.items.len(), height: page.height, drafts: self.draft_count };
        false
    }

    fn table(&mut self, page: &mut Page, x: f32, y: f32, w: f32, aligns: &[Align], head: &[Vec<Inline>], rows: &[Vec<Vec<Inline>>]) {
        let key = self.key();
        let all = || std::iter::once(head).chain(rows.iter().map(Vec::as_slice));
        let widths: Vec<_> = (0..head.len()).map(|col| {
            all().filter_map(|r| r.get(col))
                .map(|cell| self.p.measure(Face::Ui, self.size, &markdown::inline_text(cell)) + 16.0)
                .fold(72.0, f32::max).min(320.0)
        }).collect();
        let extent: f32 = widths.iter().sum();
        let mut content = Page::new();
        for (i, cells) in all().enumerate() {
            let top = content.height;
            let mut left = 0.0;
            let first = content.items.len();
            for ((cell, width), align) in cells.iter().zip(&widths).zip(aligns) {
                let a = match align { Align::Center => Alignment::Center, Align::Right => Alignment::Right, _ => Alignment::Left };
                self.prose(&mut content, left + 8.0, top + 5.0, width - 16.0, cell,
                    Font { bold: i == 0, ..self.font(self.size, self.pal.text) }, a);
                left += width;
            }
            let bottom = content.height + 5.0;
            if i == 0 {
                content.items.insert(first, Item { rect: Rect::new(0.0, top, extent, bottom - top), shape: Shape::Fill(self.pal.bar), source: self.source });
            }
            content.push(Rect::new(0.0, bottom, extent, 1.0), Shape::Fill(self.pal.line));
        }
        let mut left = 0.0;
        for width in widths.iter().take(widths.len().saturating_sub(1)) {
            left += width;
            content.push(Rect::new(left, 0.0, 1.0, content.height), Shape::Fill(self.pal.line));
        }
        self.scroller(page, x, y, w.min(extent), content.height, content, extent, true, false, Some(key));
    }

    #[allow(clippy::too_many_arguments)]
    fn scroller(&self, page: &mut Page, x: f32, y: f32, w: f32, h: f32, content: Page, extent: f32, horizontal: bool, ordered_lines: bool, key: Option<u64>) {
        let r = Rect::new(x, y, w, h + if horizontal { bar_band(w, extent) } else { 0.0 });
        page.push(r, Shape::Frame { radius: 5.0, fill: self.pal.field, line: self.pal.line });
        page.push(r, Shape::Scroll { children: Rc::new(content.items), extent, horizontal, ordered_lines, key });
    }

    fn draft(&mut self, page: &mut Page, x: f32, y: f32, w: f32, text: &str) {
        let n = self.draft_count;
        self.draft_count += 1;
        let first_item = page.items.len();
        let mut body_y = y + 8.0;
        if let Some(target) = self.reply {
            let action = if target.forward { "Forward" } else { "Reply" };
            let sender = if target.sender.is_empty() { "(unknown sender)" } else { &target.sender };
            let label = format!("{action} to: {}\nFrom: {sender}\nAccount: {}", target.subject, target.account_name);
            self.text(page, x + 10.0, body_y, w - 20.0, &label, self.font(self.size - 1.0, self.pal.muted));
            body_y = page.height + 8.0;
        }
        self.literal(page, x + 10.0, body_y, w - 20.0, text, self.font(self.size, self.pal.text));
        let split = page.height + 8.0;
        let mut top = split + 6.0;
        let mut left = x + 8.0;
        for (action, title, primary) in [
            (DraftAction::Reply, "Open as reply", true), (DraftAction::ReplyAll, "Reply all", false),
            (DraftAction::Forward, "Open as forward", true),
            (DraftAction::New, "New message", self.reply.is_none()), (DraftAction::Copy, "Copy", false),
        ] {
            match action {
                DraftAction::Reply | DraftAction::ReplyAll if !self.reply.is_some_and(|t| !t.forward) => continue,
                DraftAction::Forward if !self.reply.is_some_and(|t| t.forward) => continue,
                _ => {}
            }
            let failure = self.draft_failure.filter(|(which, button, _)| *which == n && *button == action);
            let label = failure.map_or_else(|| title.to_owned(), |(_, _, msg)| format!("Failed: {msg}"));
            let kind = if primary { button::Kind::Primary } else { button::Kind::Subtle };
            let width = (self.p.measure(Face::Semibold, 12.0, &label) + 18.0).min(w - 16.0);
            if left + width > x + w - 8.0 { left = x + 8.0; top += 29.0; }
            page.control(Rect::new(left, top, width, 26.0), Hit::Draft(self.row, n, action), label, kind, true);
            left += width + 4.0;
        }
        page.push(Rect::new(x + 1.0, split, w - 2.0, 1.0), Shape::Fill(self.pal.line));
        let rect = Rect::new(x, y, w, page.height - y + 6.0);
        page.items.insert(first_item, Item { rect, shape: Shape::Frame { radius: 8.0, fill: self.pal.field, line: self.pal.line }, source: self.source });
        page.height = rect.bottom();
    }

    fn mail_transfer(&mut self, page: &mut Page, w: f32, change: &tools::mail::MailChange, status: &UndoStatus, error: Option<&str>, font: Font) {
        let pal = self.pal;
        self.text(page, 10.0, 7.0, w - 20.0, &change.summary, font);
        if let Some(error) = error {
            self.text(page, 10.0, page.height + 4.0, w - 20.0, error, Font { ink: pal.danger, ..font });
        }
        if let Some(label) = status.label() {
            self.text(page, 10.0, page.height + 4.0, w - 20.0, label, font);
        }
        if status.available() && change.can_undo() {
            let y = page.height + 4.0;
            page.control(Rect::new(10.0, y, 60.0, 23.0), Hit::Undo(self.row), "Undo", button::Kind::Subtle, true);
            page.control(Rect::new(78.0, y, 75.0, 23.0), Hit::DismissUndo(self.row), "Dismiss", button::Kind::Subtle, true);
        }
        page.background(Rect::new(0.0, 0.0, w, page.height + 7.0), 8.0, pal.page, pal.line);
    }

    fn approval(&mut self, page: &mut Page, w: f32, card: &Approval, approved: Option<bool>, automatic: bool, links_open: bool) {
        let pal = self.pal;
        let pending = !automatic && approved.is_none();
        let (fill, line) = if pending {
            (if self.high_contrast { pal.page } else { pal.on }, if card.danger { pal.danger } else { pal.accent })
        } else { (pal.page, pal.line) };
        let label = if automatic { format!("Did: {}", card.description) } else { card.description.clone() };
        self.text(page, 10.0, 8.0, w - 20.0, &label, self.font(self.size, if automatic { pal.muted } else { pal.text }));
        // the account it acts on, as the compact card shows it
        if let Some(account) = card.account.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            self.text(page, 10.0, page.height + 4.0, w - 20.0, &format!("Account: {account}"), self.font(self.size - 1.0, pal.muted));
        }
        if let Some(details) = &card.details {
            let mut content = Page::new();
            self.text(&mut content, 6.0, 5.0, w - 34.0, details, self.font(self.size - 1.0, pal.text));
            let extent = content.height + 5.0;
            self.scroller(page, 10.0, page.height + 7.0, w - 20.0, extent.min(240.0), content, extent, false, false, None);
        }
        if let Some(links) = &card.html_links {
            let label = if links_open { "⌄  HTML links" } else { "›  HTML links" };
            page.control(Rect::new(10.0, page.height + 6.0, w - 20.0, 23.0),
                Hit::HtmlLinks(self.row), label, button::Kind::Subtle, true);
            if links_open {
                let mut content = Page::new();
                self.text(&mut content, 6.0, 5.0, w - 34.0, links, self.font(self.size - 1.0, pal.text));
                let extent = content.height + 5.0;
                self.scroller(page, 10.0, page.height + 3.0, w - 20.0, extent.min(140.0), content, extent, false, false, None);
            }
        }
        if pending {
            let kind = if card.danger { button::Kind::Destructive } else { button::Kind::Primary };
            let label = if card.confirm_label.is_empty() { "Do it" } else { &card.confirm_label };
            let width = (self.p.measure(Face::Semibold, 12.0, label) + 22.0).min(w - 80.0);
            let y = page.height + 8.0;
            page.control(Rect::new(10.0, y, width, 28.0), Hit::Approve(self.row), label, kind, true);
            page.control(Rect::new(16.0 + width, y, 50.0, 28.0), Hit::Skip(self.row), "Skip", button::Kind::Subtle, true);
        } else if let Some(approved) = approved {
            self.text(page, 10.0, page.height + 6.0, w - 20.0, if approved { "Approved" } else { "Skipped" }, self.font(self.size - 1.0, pal.muted));
        }
        page.background(Rect::new(0.0, 0.0, w, page.height + 8.0), 8.0, fill, line);
    }
}

fn bar_band(width: f32, extent: f32) -> f32 {
    if extent > width + 0.5 { mdshared_ui::seltext::rich::BAR_BAND } else { 0.0 }
}

fn step_argument(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(step_argument).collect::<Vec<_>>().join(", "),
        v => v.to_string(),
    }
}

pub(super) fn blocks(text: &str) -> Vec<Block> { markdown::parse(&visible_text(text)) }

// Match the line breaks that the Markdown parser normalizes.
fn line_offsets(text: &str) -> impl Iterator<Item = usize> + '_ {
    let bytes = text.as_bytes();
    bytes.iter().enumerate().filter_map(|(i, byte)| match byte {
        b'\n' => Some(i + 1),
        b'\r' if bytes.get(i + 1) != Some(&b'\n') => Some(i + 1),
        _ => None,
    })
}

fn after_lines(text: &str, lines: usize) -> usize {
    lines.checked_sub(1).and_then(|n| line_offsets(text).nth(n)).unwrap_or(0)
}

fn next_fence_line(raw: &str, streaming: bool) -> (&str, Option<usize>) {
    let Some(at) = raw.find(['\r', '\n']) else { return (raw, None); };
    let bytes = raw.as_bytes();
    let after = at + 1;
    let end = match (bytes[at], bytes.get(after)) {
        (b'\r', Some(b'\n')) => Some(after + 1),
        (b'\r', None) if streaming => None, // the next chunk may supply the LF
        _ => Some(after),
    };
    (&raw[..at], end)
}

/// Restoration can see whitespace on either side of the slash, including a line break.
/// Keep an ambiguous trailing slash provisional until its tag arrives.
fn restore_fence_line(source: &str, fence: &FencePreview, line: &str, advance: Option<usize>, streaming: bool) -> (String, bool) {
    const ESCAPED_SLASH: &str = r"\/";
    if !line.contains(ESCAPED_SLASH) { return (line.to_owned(), false); }

    let previous_opens = line.trim_start().starts_with(ESCAPED_SLASH)
        && source[fence.body_start..fence.next_line].trim_end().ends_with('<');
    let before = if previous_opens { "<" } else { "" };
    let Some(advance) = advance else {
        let with_prefix = visible_text(&format!("{before}{line}"));
        return (with_prefix[before.len()..].into(), false);
    };
    let reaches_next = line.trim_end().strip_suffix(ESCAPED_SLASH)
        .is_some_and(|head| head.trim_end().ends_with('<') || (previous_opens && head.trim().is_empty()));
    if !reaches_next {
        let with_prefix = visible_text(&format!("{before}{line}"));
        return (with_prefix[before.len()..].into(), false);
    }

    // The longest tag name is shorter than this suffix. Only the backslash occurs
    // on the line being shaped, so the appended lookahead is discarded.
    let after = &source[fence.next_line + advance..];
    let sample = after.trim_start().chars().take(16).collect::<String>();
    let restored = visible_text(&format!("{before}{line}\n{sample}"));
    let shown = restored[before.len()..].split_once('\n').map_or(&restored[before.len()..], |(first, _)| first);
    let unsettled = streaming && shown.trim_end().ends_with(ESCAPED_SLASH)
        && sample.chars().count() < 16 && sample.len() == after.trim_start().len()
        && sample.chars().all(|c| c.is_alphabetic() || c == '-');
    (shown.into(), unsettled)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn update_answer(p: &mut Painter, pal: Palette, i: usize, page: &mut Page, row: &Row,
    w: f32, size: f32, hc: bool, streaming: bool, draft_failure: Option<(usize, DraftAction, &str)>) {
    update(p, pal, i, 0, None, &Default::default(), page, row, w, size, hc, streaming, draft_failure);
}

#[allow(clippy::too_many_arguments)]
fn update(p: &mut Painter, pal: Palette, i: usize, row_id: u64, cache: Option<&std::cell::RefCell<transcript::Layouts>>,
    redactor: &ai::redact::Redactor, page: &mut Page, row: &Row, w: f32, size: f32, hc: bool, streaming: bool,
    draft_failure: Option<(usize, DraftAction, &str)>) -> bool {
    let Row::Answer { text, reply } = row else { return false; };
    page.answer_len = text.len();
    let redacted = Cell::new(false);
    let mut flow = Flow { p, pal, size, row: i, high_contrast: hc, draft_count: page.prefix.drafts, reply: reply.as_ref(), draft_failure,
        row_id, cache, redactor, redacted: &redacted, source: 0, next_key: Cell::new(0) };
    if flow.append_fence(page, text, streaming, true) { return redacted.get(); }
    let start = page.prefix;
    page.items.truncate(start.shapes);
    page.height = start.height;
    let tail = &text[start.bytes..];
    #[cfg(test)]
    { page.parses += 1; }
    let markdown::LayoutParse { blocks, block_lines, stable_lines, stable_blocks, open_fence } =
        markdown::parse_for_layout(&visible_text(tail), streaming);
    let stable_bytes = start.bytes + after_lines(tail, stable_lines);
    let mut lines = line_offsets(tail);
    let mut line = 0;
    let mut offset = 0;
    for (n, (block, source_line)) in blocks.iter().zip(block_lines).enumerate() {
        if source_line > line {
            offset = lines.nth(source_line - line - 1).unwrap_or(offset);
            line = source_line;
        }
        flow.block(page, start.bytes + offset);
        let top = if page.items.is_empty() { 0.0 } else { page.height + 8.0 };
        flow.blocks(page, 0.0, top, w, std::slice::from_ref(block));
        if n + 1 == stable_blocks {
            page.prefix = Prefix { bytes: stable_bytes, shapes: page.items.len(), height: page.height, drafts: flow.draft_count };
        }
    }
    if let Some((line, syntax)) = open_fence {
        let body_start = start.bytes + after_lines(tail, line);
        if body_start == text.len() && text.ends_with('\r') { return redacted.get(); }
        flow.block(page, start.bytes + after_lines(tail, line - 1));
        flow.begin_fence(page, syntax, body_start, w);
        flow.append_fence(page, text, streaming, true);
    }
    redacted.get()
}

pub(super) fn draft_text(text: &str, index: usize) -> Option<String> {
    fn gather(blocks: Vec<Block>, drafts: &mut Vec<String>) {
        for block in blocks {
            match block {
                Block::Email(text) => drafts.push(text),
                Block::Quote(body) => gather(body, drafts),
                Block::List { items, .. } => for item in items { gather(item.content, drafts); },
                _ => {}
            }
        }
    }
    let mut drafts = vec![];
    gather(blocks(text), &mut drafts);
    drafts.into_iter().nth(index)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn row(p: &mut Painter, pal: Palette, i: usize, row: &Row, w: f32, size: f32, hc: bool,
    draft_failure: Option<(usize, DraftAction, &str)>) -> Page {
    make_row(p, pal, i, 0, None, &Default::default(), row, w, size, hc, draft_failure)
}

#[allow(clippy::too_many_arguments)]
fn make_row(p: &mut Painter, pal: Palette, i: usize, row_id: u64, cache: Option<&std::cell::RefCell<transcript::Layouts>>,
    redactor: &ai::redact::Redactor, row: &Row, w: f32, size: f32, hc: bool, draft_failure: Option<(usize, DraftAction, &str)>) -> Page {
    let mut page = Page::new();
    if matches!(row, Row::Answer { .. }) {
        update(p, pal, i, row_id, cache, redactor, &mut page, row, w, size, hc, false, draft_failure);
        return page;
    }
    let redacted = Cell::new(false);
    let mut flow = Flow { p, pal, size, row: i, high_contrast: hc, draft_count: 0, reply: None, draft_failure,
        row_id, cache, redactor, redacted: &redacted, source: 0, next_key: Cell::new(0) };
    let font = flow.font(size, pal.text);
    let small = flow.font(size - 1.0, pal.muted);
    match row {
        Row::User { text, passage } => {
            let max = w * 0.88;
            let measured = text.lines().map(|line| flow.p.measure(Face::Ui, size, line)).fold(0.0, f32::max);
            let width = if passage.is_empty() { (measured + 21.0).clamp(48.0, max) } else { max };
            let x = w - width;
            if !passage.is_empty() {
                let sample = context::one_line(passage);
                let short = sample.chars().take(80).collect::<String>();
                let label = format!("About: “{short}{}”", if short.len() < sample.len() { "…" } else { "" });
                let label = flow.p.elide(Face::Ui, small.size, &label, width - 20.0);
                flow.text(&mut page, x + 10.0, 6.0, width - 20.0, &label, small);
            }
            let y = if passage.is_empty() { 6.0 } else { page.height + 2.0 };
            flow.literal(&mut page, x + 10.0, y, width - 20.0, text, font);
            page.height += 6.0;
            page.items.insert(0, Item { rect: Rect::new(x, 0.0, width, page.height), shape: Shape::Bubble, source: 0 });
        }
        Row::Answer { .. } => unreachable!("answer rows have an incremental layout"),
        Row::Step { call, result, expanded, undo_status } => {
            if let Some((_, label)) = &result.navigation {
                page.control(Rect::new(0.0, 0.0, w, 23.0), Hit::Navigate(i), label, button::Kind::Subtle, true);
                return page;
            }
            if let Some(change) = &result.mail_change {
                let error = result.is_error.then(|| result.content.strip_prefix(&format!("{}. ", change.summary)).unwrap_or(&result.content));
                flow.mail_transfer(&mut page, w, change, undo_status, error, small);
                return page;
            }
            let name = step_label(&call.name);
            let mut label = if call.name == "search_mail" && !result.is_error { format!("{name} · {} found", result.found.len()) } else { name.into() };
            if result.is_error { label.push_str(" · failed"); }
            page.control(Rect::new(0.0, 0.0, w, 23.0), Hit::Step(i), format!("{}  {label}", if *expanded { "⌄" } else { "›" }), button::Kind::Subtle, true);
            if *expanded {
                if result.found.is_empty() {
                    let mut details = call.args.as_object().map_or_else(|| call.args.to_string(), |args| {
                        args.iter().map(|(key, v)| format!("{key}: {}", step_argument(v))).collect::<Vec<_>>().join(" · ")
                    });
                    details = visible_text(&details);
                    if result.is_error {
                        details.push('\n');
                        details.push_str(&visible_text(&result.content));
                    }
                    let y = page.height + 2.0;
                    flow.text(&mut page, 15.0, y, w - 15.0, &details, if result.is_error { Font { ink: pal.danger, ..small } } else { small });
                } else {
                    for (n, found) in result.found.iter().take(20).enumerate() {
                        let subject = found.header["subject"].as_str().filter(|s| !s.is_empty()).unwrap_or("(no subject)");
                        let from = &found.header["from"][0];
                        let sender = from["name"].as_str().filter(|s| !s.is_empty()).or_else(|| from["email"].as_str()).unwrap_or("");
                        let label = if sender.is_empty() { subject.to_owned() } else { format!("{subject} — {sender}") };
                        page.control(Rect::new(15.0, page.height, w - 15.0, 23.0), Hit::Found(i, n), visible_text(&label), button::Kind::Subtle, true);
                    }
                }
            }
        }
        Row::MailTransfer { change, undo_status } => flow.mail_transfer(&mut page, w, change, undo_status, None, small),
        Row::Approval { card, approved, automatic, links_open } => flow.approval(&mut page, w, card, *approved, *automatic, *links_open),
        Row::UndoHistory => flow.text(&mut page, 0.0, 0.0, w, "Undo from previous chats", small),
        Row::Error(error) => {
            flow.text(&mut page, 10.0, 6.0, w - 20.0, error, Font { ink: pal.danger, ..small });
            page.background(Rect::new(0.0, 0.0, w, page.height + 6.0), 8.0, pal.page, pal.danger);
        }
        Row::Copy { .. } => page.control(Rect::new(0.0, 0.0, 64.0, 23.0), Hit::Copy(i), "Copy", button::Kind::Subtle, true),
    }
    page
}

/// Keep the presentation that owns the selected endpoints while the canonical parse advances.
#[allow(clippy::too_many_arguments)]
pub(super) fn measure(p: &mut Painter, pal: Palette, index: usize, entry: &mut log::Entry,
    cache: &std::cell::RefCell<transcript::Layouts>, redactor: &ai::redact::Redactor, width: f32, size: f32, hc: bool, streaming: bool,
    dragging: bool, failure: Option<(usize, DraftAction, &str)>) -> (f32, bool) {
    let style = (width, size, p.scale, pal, hc);
    let old_style = entry.style;
    entry.style = Some(style);
    let Some(view) = &mut entry.rich else {
        if old_style != Some(style) || entry.page.is_none() {
            entry.page = Some(make_row(p, pal, index, entry.id, Some(cache), redactor, &entry.row, width, size, hc, failure));
        }
        let page = entry.page.as_mut().unwrap();
        page.keep_layouts(cache, true);
        return (page.height, false);
    };
    let selected = view.has_selection();
    if entry.page.as_ref().is_some_and(|page| old_style == Some(style) && !page.needs_update(entry.revision, streaming, selected || dragging)) {
        let page = entry.page.as_mut().unwrap();
        page.keep_layouts(cache, true);
        return (page.shown_height(), false);
    }
    let mut page = entry.page.take().unwrap_or_else(Page::new);
    page.semantics.take();
    let old_scale = old_style.map_or(p.scale, |(_, _, scale, _, _)| scale);
    let mut snapshot = selected.then(|| selection_snapshot(view, &page, old_scale)).flatten();
    let mut frozen = page.frozen.take().filter(|old| {
        snapshot.as_ref().map_or(dragging, |(now, _)| now.range == old.range && now.value == old.value)
    });
    page.projection = None;
    page.selection_changed = false;
    let raw_mask_at = entry.raw_mask_at.take();
    if old_style != Some(style) || raw_mask_at.is_some() { page = Page::new(); }
    let mut redacted = raw_mask_at.is_some();
    if let Row::Answer { text, .. } = &entry.row {
        if page.revision != Some((entry.revision, streaming)) {
            redacted |= update(p, pal, index, entry.id, Some(cache), redactor, &mut page, &entry.row, width, size, hc, streaming, failure);
        }
        if let Some(at) = raw_mask_at {
            frozen = None;
            // Reparse the sanitized source. A saved projection spanning the edited source
            // cannot be restored, but RichView can retain endpoints that still select the same bytes.
            let canonical = transcript::RowFlow::new(&page.items, 0.0, 0.0);
            if snapshot.as_ref().is_some_and(|(old, _)| old.source_end > at) {
                if snapshot.as_ref().is_some_and(|(old, _)| view.selected_text(&canonical.flow(p.scale)) != old.value) {
                    view.clear_selection();
                }
                snapshot = None;
            }
        }
        if redacted {
            view.cancel();
            if snapshot.is_none() { frozen = None; }
            cache.borrow_mut().forget(entry.id);
            let canonical = transcript::RowFlow::new(&page.items, 0.0, 0.0);
            if snapshot.as_ref().is_some_and(|(before, scopes)| {
                canonical.texts.iter().any(|(piece, _)| !piece.masks.is_empty()
                    && scopes.iter().any(|(key, _)| Some(*key) == piece.key))
                    && view.selected_text(&canonical.flow(p.scale)) != before.value
            }) {
                view.clear_selection();
                frozen = None;
                snapshot = None;
            } else {
                for keep in frozen.iter_mut().chain(snapshot.iter_mut().map(|(keep, _)| keep)) {
                    replace_masked_pieces(&mut keep.items, &canonical);
                    keep.projected_fence = None;
                }
            }
        }
        if frozen.is_none() {
            if let Some((before, scopes)) = snapshot {
                let range = before.range;
                let geometry = transcript::RowFlow::new(&page.items, 0.0, 0.0);
                let flow = geometry.flow(p.scale);
                let actual = selection_scrollers(&geometry, range);
                if view.selection(&flow) != Some(range) || actual != scopes || view.selected_text(&flow) != before.value {
                    frozen = Some(before);
                }
            }
        }
        if let Some(keep) = &mut frozen {
            if old_style != Some(style) {
                let prior = old_style.map_or(width, |(prior, ..)| prior);
                reflow_saved(p, pal, index, entry.id, cache, redactor, &mut keep.items, width - prior, size, hc);
                keep.projected_fence = None;
            }
            let (items, height, projection_redacted) =
                project_frozen(p, pal, index, entry.id, cache, redactor, &page.items, keep, text, width, size, hc, streaming);
            if projection_redacted {
                view.cancel();
                redacted = true;
                let shown = transcript::RowFlow::new(&items, 0.0, 0.0);
                if view.selected_text(&shown.flow(p.scale)) != keep.value {
                    view.clear_selection();
                    frozen = None;
                }
            }
            if frozen.is_some() { page.projection = Some((items, height)); }
        }
    } else {
        page = make_row(p, pal, index, entry.id, Some(cache), redactor, &entry.row, width, size, hc, failure);
    }
    page.frozen = frozen;
    page.revision = Some((entry.revision, streaming));
    page.keep_layouts(cache, true);
    let height = page.shown_height();
    entry.page = Some(page);
    (height, redacted)
}

type Endpoints = ((u64, usize), (u64, usize));

fn selection_scrollers(geometry: &transcript::RowFlow<'_>, (a, b): Endpoints) -> Vec<(u64, Option<u64>)> {
    let first = geometry.texts.iter().position(|(t, _)| t.key == Some(a.0));
    let last = geometry.texts.iter().position(|(t, _)| t.key == Some(b.0));
    first.zip(last).and_then(|(first, last)| geometry.texts.get(first..=last)).unwrap_or_default()
        .iter().filter_map(|(text, scroll)| Some((text.key?, *scroll))).collect()
}

fn selection_snapshot(view: &mdshared_ui::seltext::rich::RichView, page: &Page, scale: f32)
    -> Option<(Frozen, Vec<(u64, Option<u64>)>)> {
    let geometry = transcript::RowFlow::new(page.shown(), 0.0, 0.0);
    let flow = geometry.flow(scale);
    let range = view.selection(&flow)?;
    let first = (range.0.0 >> 32) as usize;
    let last = (range.1.0 >> 32) as usize;
    let source_end = page.shown().iter().find(|item| item.source > last).map_or(page.answer_len, |item| item.source);
    let scopes = selection_scrollers(&geometry, range);
    let pieces = scopes.iter().map(|(key, _)| *key).collect();
    let items = selected_items(page.shown(), first, last, &pieces);
    let fence = page.fence.as_ref().or_else(|| page.frozen.as_ref()?.fence.as_ref())
        .filter(|fence| fence.source == last).cloned();
    let frozen = Frozen { items, range, value: view.selected_text(&flow), first, last, source_end, fence, projected_fence: None };
    Some((frozen, scopes))
}

/// Keep only the affected text in a scroller. Its unselected lines come from the current parse.
fn selected_items(items: &[Item], first: usize, last: usize, pieces: &HashSet<u64>) -> Vec<Item> {
    items.iter().filter(|item| (first..=last).contains(&item.source)).map(|item| {
        let Shape::Scroll { children, extent, horizontal, ordered_lines, key } = &item.shape else {
            return item.clone();
        };
        let children = children.iter().filter(|child| match &child.shape {
            Shape::Text(text) => text.key.is_some_and(|key| pieces.contains(&key)),
            _ => false,
        }).cloned().collect();
        Item { rect: item.rect, source: item.source,
            shape: Shape::Scroll { children: Rc::new(children), extent: *extent, horizontal: *horizontal, ordered_lines: *ordered_lines, key: *key } }
    }).collect()
}

fn replace_masked_pieces(items: &mut [Item], canonical: &transcript::RowFlow<'_>) {
    for item in items {
        match &mut item.shape {
            Shape::Text(text) if text.key.is_some() => {
                if let Some((masked, _)) = canonical.texts.iter().find(|(candidate, _)| {
                    candidate.key == text.key && !candidate.masks.is_empty()
                }) {
                    *text = (*masked).clone();
                }
            }
            Shape::Scroll { children, .. } => replace_masked_pieces(Rc::make_mut(children).as_mut_slice(), canonical),
            _ => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn reflow_saved(p: &mut Painter, pal: Palette, row: usize, row_id: u64, cache: &std::cell::RefCell<transcript::Layouts>,
    redactor: &ai::redact::Redactor, items: &mut [Item], width_delta: f32, size: f32, hc: bool) {
    fn reflow(flow: &Flow<'_, '_>, items: &mut [Item], width_delta: f32) {
        // Align items that shared a baseline before moving the subsequent lines.
        let mut shifts = std::collections::BTreeMap::new();
        for item in items.iter_mut() {
            match &mut item.shape {
                Shape::Text(text) => {
                    let width = text.shaping.width.map(|w| (w + width_delta).max(1.0));
                    let rich = Rich { text: text.text.clone(), links: text.links.clone(), spans: text.runs.clone() };
                    let mut shaped = flow.shape_piece(rich, text.shaping.font, width, text.shaping.align,
                        text.key.is_some(), text.key.unwrap_or_else(|| flow.key()));
                    shaped.masks.clone_from(&text.masks);
                    let layout = shaped.layout.as_deref().unwrap();
                    let h = (layout.height() / flow.p.scale).ceil().max(if width.is_none() { item.rect.h } else { 0.0 });
                    let delta = h - item.rect.h;
                    let change = shifts.entry(item.rect.y.to_bits()).or_insert(delta);
                    *change = change.max(delta);
                    item.rect.h = h;
                    item.rect.w = width.unwrap_or_else(|| (layout.full_width() / flow.p.scale).ceil().max(1.0));
                    *text = shaped;
                }
                Shape::Scroll { children, .. } => {
                    item.rect.w = (item.rect.w + width_delta).max(1.0);
                    reflow(flow, Rc::make_mut(children).as_mut_slice(), 0.0);
                }
                Shape::Frame { .. } | Shape::Fill(_) => item.rect.w = (item.rect.w + width_delta).max(1.0),
                _ => {}
            }
        }
        let mut shifts: Vec<_> = shifts.into_iter().map(|(y, delta)| (f32::from_bits(y), delta)).collect();
        shifts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut sum = 0.0;
        for (_, delta) in &mut shifts { sum += *delta; *delta = sum; }
        for item in items {
            let before = shifts.partition_point(|(y, _)| *y < item.rect.y);
            if before > 0 { item.rect.y += shifts[before - 1].1; }
        }
    }
    let redacted = Cell::new(false);
    let flow = Flow { p, pal, size, row, high_contrast: hc, draft_count: 0, reply: None, draft_failure: None,
        row_id, cache: Some(cache), redactor, redacted: &redacted, source: 0, next_key: Cell::new(0xc000_0000) };
    reflow(&flow, items, width_delta);
}

#[allow(clippy::too_many_arguments)]
fn project_frozen(p: &mut Painter, pal: Palette, row: usize, row_id: u64, cache: &std::cell::RefCell<transcript::Layouts>,
    redactor: &ai::redact::Redactor, canonical: &[Item], frozen: &mut Frozen, source: &str, width: f32, size: f32, hc: bool, streaming: bool) -> (Vec<Item>, f32, bool) {
    fn add_group(page: &mut Page, source: &[Item]) {
        let Some(top) = source.iter().map(|item| item.rect.y).min_by(f32::total_cmp) else { return; };
        let delta = if page.items.is_empty() { 0.0 } else { page.height + 8.0 } - top;
        for mut item in source.iter().cloned() {
            item.rect.y += delta;
            page.height = page.height.max(item.rect.bottom());
            page.items.push(item);
        }
    }
    let mut result = Page::new();
    let start = canonical.partition_point(|item| item.source < frozen.first);
    let end = canonical.partition_point(|item| item.source <= frozen.last);
    let new_boundary = canonical.get(end).map_or(source.len(), |item| item.source);
    add_group(&mut result, &canonical[..start]);
    let redacted = Cell::new(false);
    let mut flow = Flow { p, pal, size, row, high_contrast: hc, draft_count: 0, reply: None, draft_failure: None,
        row_id, cache: Some(cache), redactor, redacted: &redacted, source: frozen.last,
        next_key: Cell::new(0x8000_0000 | (frozen.source_end as u32 & 0x3fff_ffff)) };
    if let Some(fence) = &frozen.fence {
        let old_block = frozen.items.iter().find_map(|item| match &item.shape {
            Shape::Scroll { children, .. } if item.source == frozen.last => Some(children),
            _ => None,
        });
        let before = frozen.items.partition_point(|item| item.source < frozen.last);
        add_group(&mut result, &frozen.items[..before]);
        let preview = frozen.projected_fence.get_or_insert_with(|| {
            let mut preview = Box::new(Page::new());
            flow.block(&mut preview, frozen.last);
            flow.begin_fence(&mut preview, fence.syntax.clone(), fence.body_start, width);
            preview
        });
        if preview.fence.is_some() && (preview.answer_len != new_boundary || preview.revision.is_none_or(|(_, live)| live != streaming)) {
            flow.append_fence(preview, &source[..new_boundary], streaming, false);
            preview.answer_len = new_boundary;
            preview.revision = Some((0, streaming));
            let n = preview.items.len();
            let item = &mut preview.items[n - 1];
            if let (Some(old_block), Shape::Scroll { children, extent, .. }) = (old_block, &mut item.shape) {
                let top = item.rect.y;
                restore_selected_children(Rc::make_mut(children), old_block, extent);
                if let Some(last) = children.last() {
                    item.rect.h = last.rect.bottom() + 6.0 + bar_band(width, *extent);
                    preview.height = top + item.rect.h;
                    preview.items[n - 2].rect.h = preview.items[n - 1].rect.h;
                }
            }
        }
        add_group(&mut result, &preview.items);
    } else {
        let mut group = frozen.items.clone();
        for item in &mut group {
            let Shape::Scroll { children, extent, key, .. } = &mut item.shape else { continue; };
            if let Some((current, width)) = canonical[start..end].iter().find_map(|item| match &item.shape {
                Shape::Scroll { children, extent, key: new_key, .. } if new_key == key => Some((children, extent)),
                _ => None,
            }) {
                let affected = std::mem::replace(children, current.clone());
                *extent = extent.max(*width);
                restore_selected_children(Rc::make_mut(children), &affected, extent);
            }
        }
        add_group(&mut result, &group);
        let added = visible_text(source.get(frozen.source_end..new_boundary).unwrap_or(""));
        if !added.is_empty() {
            result.source = frozen.last;
            let top = result.height + 8.0;
            flow.literal(&mut result, 0.0, top, width, &added, flow.font(size, pal.text));
        }
    }
    add_group(&mut result, &canonical[end..]);
    (result.items, result.height, redacted.get())
}

fn restore_selected_children(children: &mut Vec<Item>, affected: &[Item], extent: &mut f32) {
    let key = |item: &Item| match &item.shape { Shape::Text(text) => text.key, _ => None };
    let mut left: HashMap<_, _> = affected.iter().filter_map(|item| Some((key(item)?, item))).collect();
    for item in children.iter_mut() {
        let Some(old) = key(item).and_then(|key| left.remove(&key)) else { continue; };
        if let (Shape::Text(shown), Shape::Text(previous)) = (&item.shape, &old.shape) {
            if shown.text.starts_with(&previous.text) { continue; }
            let y = item.rect.y;
            *item = old.clone();
            item.rect.y = y;
            *extent = extent.max(item.rect.right() + 8.0);
        }
    }
    let mut missing = left.into_values().cloned().collect::<Vec<_>>();
    missing.sort_by(|a, b| a.rect.y.total_cmp(&b.rect.y).then_with(|| a.rect.x.total_cmp(&b.rect.x)));
    for item in &missing { *extent = extent.max(item.rect.right() + 8.0); }
    children.extend(missing);
}


#[cfg(test)]
#[test]
fn chunk_append_preserves_shaped_prefix_and_extends_only_the_open_block() {
    let mut bitmap = mdshared_text::Bitmap::new(420, 380);
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut p = Painter::new(&mut bitmap, &mut gfx, 1.0);
    let pal = mdshared_ui::theme::LIGHT;
    let first = "Finished paragraph.\r\n\r\n~~~rust\r\nlet value =";
    let mut row = Row::Answer { text: first.into(), reply: None };
    let mut page = Page::new();
    update_answer(&mut p, pal, 0, &mut page, &row, 356.0, 13.0, false, true, None);
    assert_eq!(page.prefix.shapes, 1);
    assert_eq!(page.prefix.bytes, "Finished paragraph.\r\n\r\n".len());
    let Shape::Text(prefix) = &mut page.items[0].shape else { panic!("plain paragraph"); };
    prefix.text = "retained shape".into();
    let Row::Answer { text, .. } = &mut row else { unreachable!() };
    text.push_str(" 42;\r\n~~~\r\n\r\nNext block.");
    update_answer(&mut p, pal, 0, &mut page, &row, 356.0, 13.0, false, true, None);
    assert!(matches!(&page.items[0].shape, Shape::Text(t) if t.text == "retained shape"));
    assert!(page.prefix.shapes > 1);
    assert_eq!(page.height, row_page(&mut p, &row).height);

    fn row_page(p: &mut Painter, answer: &Row) -> Page {
        self::row(p, mdshared_ui::theme::LIGHT, 0, answer, 356.0, 13.0, false, None)
    }
}


#[cfg(test)]
#[test]
fn long_open_code_and_email_fences_retain_shaped_lines_across_chunks() {
    let mut bitmap = mdshared_text::Bitmap::new(420, 380);
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut p = Painter::new(&mut bitmap, &mut gfx, 1.0);
    let pal = mdshared_ui::theme::LIGHT;
    for lang in ["rust", "email"] {
        let mut row = Row::Answer { text: format!("~~~{lang}\r\n{}Part", "stable line\r\n".repeat(100)), reply: None };
        let mut page = Page::new();
        update_answer(&mut p, pal, 0, &mut page, &row, 356.0, 13.0, false, true, None);
        let preview = page.fence.as_ref().unwrap();
        assert_eq!(preview.complete_items, 101);
        let offset = preview.next_line;
        let Shape::Scroll { children, .. } = &mut page.items[preview.scroll].shape else { panic!("preview"); };
        let Shape::Text(first_line) = &mut Rc::make_mut(children)[1].shape else { panic!("first line"); };
        first_line.text = "retained layout".into();

        append(&mut row, "ial\r");
        update_answer(&mut p, pal, 0, &mut page, &row, 356.0, 13.0, false, true, None);
        assert_eq!(page.fence.as_ref().unwrap().next_line, offset);
        append(&mut row, "\nAnother line\r\n~~~");
        update_answer(&mut p, pal, 0, &mut page, &row, 356.0, 13.0, false, true, None);
        let preview = page.fence.as_ref().unwrap();
        let Shape::Scroll { children, .. } = &page.items[preview.scroll].shape else { panic!("preview"); };
        assert_eq!(preview.complete_items, 103);
        assert!(matches!(&children[1].shape, Shape::Text(t) if t.text == "retained layout"));
        assert!(matches!(&children[101].shape, Shape::Text(t) if t.text == "Partial"));
        assert!(matches!(&children[102].shape, Shape::Text(t) if t.text == "Another line"));
        update_answer(&mut p, pal, 0, &mut page, &row, 356.0, 13.0, false, false, None);
        assert!(page.fence.is_none());
        if lang == "email" {
            assert!(page.items.iter().any(|i| matches!(i.shape, Shape::Control { hit: Hit::Draft(0, 0, DraftAction::New), .. })));
        } else {
            let Shape::Scroll { children, .. } = &page.items[1].shape else { panic!("closed code"); };
            assert!(matches!(&children[1].shape, Shape::Text(t) if t.text == "retained layout"));
        }
        assert_eq!(page.height, self::row(&mut p, pal, 0, &row, 356.0, 13.0, false, None).height);
    }

    fn append(row: &mut Row, text: &str) {
        let Row::Answer { text: old, .. } = row else { unreachable!() };
        old.push_str(text);
    }
}


#[cfg(test)]
#[test]
fn streamed_code_restores_an_escaped_tag_across_lines_and_chunks() {
    let mut bitmap = mdshared_text::Bitmap::new(420, 380);
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut p = Painter::new(&mut bitmap, &mut gfx, 1.0);
    let pal = mdshared_ui::theme::LIGHT;
    let mut page = Page::new();
    let mut row = Row::Answer { text: "~~~text\r\n<\r\n  \\/\r\n".into(), reply: None };
    update_answer(&mut p, pal, 0, &mut page, &row, 356.0, 13.0, false, true, None);
    assert_eq!(page.fence.as_ref().unwrap().complete_items, 2);
    if let Row::Answer { text, .. } = &mut row { text.push_str(" attachment_backup>\r\n~~~"); }
    update_answer(&mut p, pal, 0, &mut page, &row, 356.0, 13.0, false, false, None);
    let Shape::Scroll { children, .. } = &page.items[1].shape else { panic!("closed code"); };
    assert!(matches!(&children[2].shape, Shape::Text(t) if t.text == "  /"));
}

#[cfg(test)]
mod rich_tests {
    use super::*;
    use mdshared_ui::{keys::KeyName, seltext::rich::{Outcome, RichView, Target}};

    fn select_word(log: &mut Log, word: &str, scale: f32) {
        let entry = &mut log.rows[0];
        let page = entry.page.as_mut().unwrap();
        let item = page.shown().iter().find(|item| matches!(&item.shape, Shape::Text(t) if t.text.contains(word))).unwrap();
        let Shape::Text(text) = &item.shape else { unreachable!() };
        let start = text.text.find(word).unwrap();
        let layout = text.layout.as_deref().unwrap();
        let cursor = |i| parley::Cursor::from_byte_index(layout, i, parley::Affinity::Downstream);
        let fragment = parley::Selection::new(cursor(start), cursor(start + word.len())).geometry(layout)[0].0;
        let x = item.rect.x + (fragment.x0 + fragment.x1) as f32 / (2.0 * scale);
        let y = item.rect.y + (fragment.y0 + fragment.y1) as f32 / (2.0 * scale);
        let geometry = transcript::RowFlow::new(page.shown(), 0.0, 0.0);
        let flow = geometry.flow(scale);
        let view = entry.rich.as_mut().unwrap();
        view.press(&flow, x, y, Mods::default(), 2, std::time::Instant::now());
        view.release(&flow, x, y);
        assert_eq!(view.selected_text(&flow), word);
        page.selection_changed();
    }

    #[test]
    fn second_selection_replaces_the_old_frozen_range() {
        painter_test(|p| {
            let mut log = Log::default();
            log.event(AnswerEvent::Text("**Thursday".into()), None);
            measure_answer(p, &mut log, 270.0);
            select_word(&mut log, "Thursday", p.scale);
            log.event(AnswerEvent::Text("**\n\n**Friday".into()), None);
            measure_answer(p, &mut log, 270.0);
            assert!(log.rows[0].page.as_ref().unwrap().has_frozen_selection());

            select_word(&mut log, "Friday", p.scale);
            log.event(AnswerEvent::Text("**".into()), None);
            log.event(AnswerEvent::Done, None);
            measure_answer(p, &mut log, 270.0);
            let entry = &log.rows[0];
            let page = entry.page.as_ref().unwrap();
            let geometry = transcript::RowFlow::new(page.shown(), 0.0, 0.0);
            assert_eq!(entry.rich.as_ref().unwrap().selected_text(&geometry.flow(p.scale)), "Friday");
            assert!(page.readable().starts_with("Thursday\n"));
        }, 1.0);
    }

    #[test]
    fn second_selection_in_the_same_streaming_paragraph_survives_resize() {
        painter_test(|p| {
            let mut log = Log::default();
            log.event(AnswerEvent::Text("**Thursday".into()), None);
            measure_answer(p, &mut log, 270.0);
            select_word(&mut log, "Thursday", p.scale);
            log.event(AnswerEvent::Text("** Friday".into()), None);
            measure_answer(p, &mut log, 270.0);
            select_word(&mut log, "Friday", p.scale);
            measure_answer(p, &mut log, 195.0);
            let entry = &mut log.rows[0];
            let geometry = transcript::RowFlow::new(entry.page.as_ref().unwrap().shown(), 0.0, 0.0);
            let view = entry.rich.as_mut().unwrap();
            let copy = view.key(&geometry.flow(p.scale), &KeyName::Char('c'), Mods { ctrl: true, ..Default::default() });
            assert!(matches!(copy, Outcome::Copy(ref text) if text == "Friday"), "{copy:?}");
        }, 1.0);
    }

    #[test]
    fn streamed_literal_mask_in_a_later_paragraph_preserves_copy() {
        painter_test(|p| {
            let mut log = Log::default();
            log.set_redactor(ai::redact::Redactor::new(["literal-review-key-2026"]));
            log.event(AnswerEvent::Text("**Thursday**\n\nThe token starts literal-review".into()), None);
            measure_answer(p, &mut log, 270.0);
            select_word(&mut log, "Thursday", p.scale);
            log.event(AnswerEvent::Text("-key-2026 and ends here.".into()), None);
            measure_answer(p, &mut log, 270.0);
            let entry = &mut log.rows[0];
            let page = entry.page.as_ref().unwrap();
            assert_eq!(page.readable(), "Thursday\nThe token starts [redacted key] and ends here.");
            let geometry = transcript::RowFlow::new(page.shown(), 0.0, 0.0);
            let copy = entry.rich.as_mut().unwrap().key(&geometry.flow(p.scale), &KeyName::Char('c'),
                Mods { ctrl: true, ..Default::default() });
            assert!(matches!(copy, Outcome::Copy(text) if text == "Thursday"));
        }, 1.0);
    }

    #[test]
    fn raw_mask_drops_frozen_fence_offsets_while_a_press_has_no_selection() {
        painter_test(|p| {
            let long = "é".repeat(96);
            let head = format!("{long}\n\n~~~email\nTarget\n");
            let key = format!("{head}~~~\n\nEndingPhrase");
            let mut log = Log::default();
            log.set_redactor(ai::redact::Redactor::new([key.as_str()]));
            log.event(AnswerEvent::Text(head), None);
            measure_answer(p, &mut log, 270.0);
            {
                let entry = &mut log.rows[0];
                let page = entry.page.as_mut().unwrap();
                let (scroll, line) = page.shown().iter().find_map(|item| match &item.shape {
                    Shape::Scroll { children, .. } => children.iter().find_map(|line|
                        matches!(&line.shape, Shape::Text(text) if text.text == "Target").then_some((item.rect, line.rect))),
                    _ => None,
                }).unwrap();
                let geometry = transcript::RowFlow::new(page.shown(), 0.0, 0.0);
                let flow = geometry.flow(p.scale);
                let view = entry.rich.as_mut().unwrap();
                let (x, y) = (scroll.x + line.x + 12.0, scroll.y + line.cy());
                view.press(&flow, x, y, Mods::default(), 2, std::time::Instant::now());
                view.release(&flow, x, y);
                assert_eq!(view.selected_text(&flow), "Target");
            }
            log.event(AnswerEvent::Text("~~~\n\nEnding".into()), None);
            measure_answer(p, &mut log, 270.0);
            let entry = &mut log.rows[0];
            let page = entry.page.as_ref().unwrap();
            let saved = page.frozen.as_ref().and_then(|frozen| frozen.projected_fence.as_ref()).expect("held email preview");
            assert!(saved.answer_len > 96);
            let geometry = transcript::RowFlow::new(page.shown(), 0.0, 0.0);
            let view = entry.rich.as_mut().unwrap();
            view.clear_selection();
            assert!(view.press(&geometry.flow(p.scale), 10.0, 8.0, Mods::default(), 1, std::time::Instant::now()).taken());
            assert!(!view.has_selection());
            log.event(AnswerEvent::Text("Phrase".into()), None);
            let entry = &mut log.rows[0];
            assert_eq!(entry.raw_mask_at, Some(0));
            let (_, redacted) = measure(p, mdshared_ui::theme::LIGHT, 0, entry, &log.layouts, &log.redactor,
                270.0, 13.0, false, true, true, None);
            assert!(redacted);
            let page = entry.page.as_ref().unwrap();
            assert!(!page.has_frozen_selection());
            assert_eq!(page.readable(), "[redacted key]");
        }, 1.0);
    }

    #[test]
    fn streaming_accessibility_reuses_completed_paragraphs_and_fence_lines() {
        painter_test(|p| {
            for fence in [false, true] {
                let mut log = Log::default();
                log.set_redactor(ai::redact::Redactor::new(["synthetic-benchmark-credential"]));
                let content = if fence { format!("~~~text\n{}Working", "Completed code line\n".repeat(500)) }
                    else { format!("{}Working", "Completed paragraph\n\n".repeat(500)) };
                log.event(AnswerEvent::Text(content), None);
                measure_answer(p, &mut log, 270.0);
                let page = log.rows[0].page.as_ref().unwrap();
                let first = page.semantics(&log.redactor);
                assert_eq!(first.text, page.readable());
                let baseline = page.semantic_work.get();
                assert_eq!(baseline.pieces, 501);
                let mut pieces = 0;
                let mut scanned = 0;
                let mut full_pieces = 0;
                let mut full_scan = 0;
                for _ in 0..12 {
                    log.event(AnswerEvent::Text(if fence { "\nWorking".into() } else { "\n\nWorking".into() }), None);
                    measure_answer(p, &mut log, 270.0);
                    let page = log.rows[0].page.as_ref().unwrap();
                    let whole = page.readable();
                    full_pieces += whole.lines().count();
                    full_scan += whole.len();
                    assert_eq!(page.semantics(&log.redactor).text, whole);
                    let work = page.semantic_work.get();
                    pieces += work.pieces;
                    scanned += work.scanned;
                }
                println!("fence={fence}: 12 chunks visited {pieces}/{full_pieces} pieces and scanned {scanned}/{full_scan} bytes");
                assert_eq!(pieces, 24);
                assert!(scanned < baseline.scanned / 6);
                if fence {
                    log.event(AnswerEvent::Text("\n~~~\n\nDone".into()), None);
                    log.event(AnswerEvent::Done, None);
                    measure_answer(p, &mut log, 270.0);
                    let page = log.rows[0].page.as_ref().unwrap();
                    assert_eq!(page.semantics(&log.redactor).text, page.readable());
                }
            }
        }, 1.0);
    }

    #[test]
    fn accessibility_prefix_scans_across_a_new_piece_boundary() {
        painter_test(|p| {
            let mut log = Log::default();
            log.set_redactor(ai::redact::Redactor::new(["secret-part\nother-half"]));
            log.event(AnswerEvent::Text("**secret-part**\n\nPlaceholder".into()), None);
            measure_answer(p, &mut log, 270.0);
            let page = log.rows[0].page.as_ref().unwrap();
            assert_eq!(page.semantics(&log.redactor).text, "secret-part\nPlaceholder");
            let mut second = Log::default();
            second.set_redactor(ai::redact::Redactor::new(["secret-part\nother-half"]));
            second.event(AnswerEvent::Text("**secret-part**\n\nother-".into()), None);
            measure_answer(p, &mut second, 270.0);
            second.rows[0].page.as_ref().unwrap().semantics(&second.redactor);
            second.event(AnswerEvent::Text("half".into()), None);
            measure_answer(p, &mut second, 270.0);
            let page = second.rows[0].page.as_ref().unwrap();
            assert_eq!(page.semantics(&second.redactor).text, "[redacted key]");
        }, 1.0);
    }

    #[test]
    fn newly_assembled_key_masks_only_its_text_without_removing_a_disjoint_selection_or_link() {
        painter_test(|p| {
            let mut log = Log::default();
            log.set_redactor(ai::redact::Redactor::new(["preview-key-alpha-2026"]));
            log.event(AnswerEvent::Text("**Thursday".into()), None);
            measure_answer(p, &mut log, 270.0);
            select_word(&mut log, "Thursday", p.scale);
            log.event(AnswerEvent::Text("**\n\n[**preview-key**-alpha".into()), None);
            measure_answer(p, &mut log, 270.0);
            assert!(log.rows[0].page.as_ref().unwrap().has_frozen_selection());
            log.event(AnswerEvent::Text("-2026](https://example.test/hidden) [Other link](https://example.test/safe)".into()), None);
            measure_answer(p, &mut log, 270.0);
            let entry = &mut log.rows[0];
            let page = entry.page.as_ref().unwrap();
            let geometry = transcript::RowFlow::new(page.shown(), 0.0, 0.0);
            let view = entry.rich.as_mut().unwrap();
            let flow = geometry.flow(p.scale);
            let copy = view.key(&flow, &KeyName::Char('c'), Mods { ctrl: true, ..Default::default() });
            assert!(matches!(copy, Outcome::Copy(text) if text == "Thursday"));
            assert!(!page.readable().contains("preview-key"));
            assert!(page.readable().contains("[redacted key] Other link"));
            let links = view.targets(&flow);
            assert_eq!(links.len(), 1);
            let safe = &links[0];
            let rect = safe.rects[0];
            view.press(&flow, rect.cx(), rect.cy(), Mods::default(), 1, std::time::Instant::now());
            let Outcome::Activated(target) = view.release(&flow, rect.cx(), rect.cy()) else { panic!("ordinary link"); };
            assert_eq!(geometry.presented_href(target, "https://example.test/safe"), Some("https://example.test/safe"));
        }, 1.0);
    }

    #[test]
    fn selection_snapshot_retains_one_piece_in_a_long_scroller() {
        painter_test(|p| {
            let mut log = Log::default();
            log.event(AnswerEvent::Text(format!("~~~email\n{}Target", "unchanged line\n".repeat(500))), None);
            measure_answer(p, &mut log, 270.0);
            let entry = &mut log.rows[0];
            let page = entry.page.as_ref().unwrap();
            let scroll = page.shown().iter().find(|item| matches!(item.shape, Shape::Scroll { .. })).unwrap();
            let Shape::Scroll { children, .. } = &scroll.shape else { unreachable!() };
            assert!(children.len() > 500);
            let line = children.last().unwrap();
            let x = scroll.rect.x + line.rect.x + 13.0;
            let y = scroll.rect.y + line.rect.cy();
            let geometry = transcript::RowFlow::new(page.shown(), 0.0, 0.0);
            let flow = geometry.flow(p.scale);
            let view = entry.rich.as_mut().unwrap();
            view.press(&flow, x, y, Mods::default(), 2, std::time::Instant::now());
            view.release(&flow, x, y);
            let (snapshot, _) = selection_snapshot(view, page, p.scale).unwrap();
            assert_eq!(snapshot.value, "Target");
            let saved: usize = snapshot.items.iter().map(|item| match &item.shape {
                Shape::Scroll { children, .. } => children.len(),
                _ => 0,
            }).sum();
            assert_eq!(saved, 1);
            log.event(AnswerEvent::Text("\n~~~\n\nAn update".into()), None);
            measure_answer(p, &mut log, 270.0);
            let projected_visits = |log: &Log| log.rows[0].page.as_ref().unwrap().frozen.as_ref().unwrap()
                .projected_fence.as_ref().unwrap().fence_line_visits;
            let visits = projected_visits(&log);
            assert!(visits >= 500);
            for suffix in [" continues.", "\n\nLater streamed paragraph.", "\n\nAnother paragraph."] {
                let shapes = log.layouts.borrow().shapes();
                log.event(AnswerEvent::Text(suffix.into()), None);
                measure_answer(p, &mut log, 270.0);
                assert_eq!(projected_visits(&log), visits);
                assert!(log.layouts.borrow().shapes() - shapes <= 4);
            }
            log.event(AnswerEvent::Done, None);
            measure_answer(p, &mut log, 270.0);
            let page = log.rows[0].page.as_ref().unwrap();
            assert!(page.readable().starts_with(&"unchanged line\n".repeat(500)));
        }, 1.0);
    }

    #[test]
    fn sibling_lists_keep_distinct_link_hit_targets() {
        painter_test(|p| {
            let mut log = Log::default();
            log.event(AnswerEvent::Text("- [Read](https://a.test)\n+ [Pay](https://b.test)".into()), None);
            log.event(AnswerEvent::Done, None);
            measure_answer(p, &mut log, 270.0);
            let entry = &mut log.rows[0];
            let geometry = transcript::RowFlow::new(entry.page.as_ref().unwrap().shown(), 0.0, 0.0);
            let flow = geometry.flow(p.scale);
            let view = entry.rich.as_mut().unwrap();
            let targets = view.targets(&flow);
            assert_eq!(targets.len(), 2);
            assert_ne!(targets[0].target, targets[1].target);
            let pay = &targets[1];
            let (x, y) = (pay.rects[0].cx(), pay.rects[0].cy());
            view.press(&flow, x, y, Mods::default(), 1, std::time::Instant::now());
            let mdshared_ui::seltext::rich::Outcome::Activated(target) = view.release(&flow, x, y) else { panic!("Pay did not activate") };
            assert_eq!(geometry.link(target), Some(("Pay", "https://b.test")));
        }, 1.0);
    }

    fn painter_test(check: impl FnOnce(&mut Painter<'_>), scale: f32) {
        let mut bitmap = mdshared_text::Bitmap::new(680, 440);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        check(&mut Painter::new(&mut bitmap, &mut gfx, scale));
    }

    fn measure_answer(p: &mut Painter, log: &mut Log, width: f32) {
        let entry = &mut log.rows[0];
        let (height, _) = measure(p, mdshared_ui::theme::LIGHT, 0, entry, &log.layouts, &log.redactor, width, 13.0, false, log.streaming == Some(0), false, None);
        log.feed.set_height(0, height);
    }

    fn display(log: &Log, scale: f32) -> (String, Vec<(String, String)>) {
        let entry = &log.rows[0];
        let page = entry.page.as_ref().unwrap();
        let view = entry.rich.as_ref().unwrap();
        let geometry = transcript::RowFlow::new(page.shown(), 0.0, 0.0);
        let links = view.targets(&geometry.flow(scale)).into_iter().filter_map(|at| {
            let (label, href) = geometry.link(at.target)?;
            Some((label.into(), href.into()))
        }).collect();
        (page.readable(), links)
    }

    #[test]
    fn final_pieces_match_for_whole_and_split_markdown() {
        let answer = concat!("**Thursday** and `monospace` 😊 e\u{301} שלום and ",
            "[**a styled** label](https://example.test).\r\n\r\n",
            "3. three\r\n   - nested\r\n\r\n",
            "~~~text\r\n\tline  \r\n<\r\n  \\/\r\n attachment_backup>\r\n\r\n~~~\r\n\r\n",
            "```email\r\nDraft body\r\n```\r\n\r\n```email\r\nUnfinished");
        painter_test(|p| {
            let mut whole = Log::default();
            whole.event(AnswerEvent::Text(answer.into()), None);
            whole.event(AnswerEvent::Done, None);
            measure_answer(p, &mut whole, 210.0);
            let mut split = Log::default();
            for ch in answer.chars() {
                split.event(AnswerEvent::Text(ch.to_string()), None);
                measure_answer(p, &mut split, 210.0);
            }
            split.event(AnswerEvent::Done, None);
            measure_answer(p, &mut split, 210.0);
            let (shown, links) = display(&whole, p.scale);
            assert_eq!(display(&split, p.scale), (shown.clone(), links.clone()));
            assert_eq!(links, [("a styled label".into(), "https://example.test".into())]);
            assert!(shown.contains("Thursday and monospace 😊 e\u{301} שלום"));
            assert!(shown.contains("3. three\n• nested"));
            assert!(shown.contains("\tline  \n<\n  /\n attachment_backup>\n"));
            assert!(shown.ends_with("Draft body\nUnfinished"));
            let controls = whole.rows[0].page.as_ref().unwrap().shown().iter()
                .filter(|item| matches!(item.shape, Shape::Control { hit: Hit::Draft(..), .. })).count();
            assert_eq!(controls, 2);
        }, 1.0);
    }

    #[test]
    fn copy_joins_unwrapped_code_lines_verbatim_at_both_scales() {
        for scale in [1.0, 1.5] {
            painter_test(|p| {
                let body = format!("\talpha  \n\n{}\n", "long ".repeat(45));
                let page = row(p, mdshared_ui::theme::LIGHT, 0,
                    &Row::Answer { text: format!("~~~text\n{body}\n~~~"), reply: None }, 160.0, 13.0, false, None);
                let mut view = RichView::new().select_across(true);
                let geometry = transcript::RowFlow::new(page.shown(), 12.0, 20.0);
                let flow = geometry.flow(scale);
                assert!(view.select_all(&flow));
                assert_eq!(view.selected_text(&flow), body);
                let scroll = view.wheel(&flow, 120.0, 46.0, -20.0, 12.0, false);
                assert!(scroll.moved);
                assert_eq!(scroll.rest.1, 12.0);
            }, scale);
        }
    }

    #[test]
    fn selection_keeps_literal_bytes_until_the_delimiter_can_be_reparsed() {
        painter_test(|p| {
            let mut log = Log::default();
            log.event(AnswerEvent::Text("**Thursday".into()), None);
            measure_answer(p, &mut log, 270.0);
            let entry = &mut log.rows[0];
            let page = entry.page.as_ref().unwrap();
            let geometry = transcript::RowFlow::new(page.shown(), 0.0, 0.0);
            let flow = geometry.flow(p.scale);
            let text = geometry.texts[0].0;
            let layout = text.layout.as_deref().unwrap();
            let cursor = |index| parley::Cursor::from_byte_index(layout, index, parley::Affinity::Downstream);
            let word = parley::Selection::new(cursor(2), cursor(10));
            let fragment = word.geometry(layout)[0].0;
            let view = entry.rich.as_mut().unwrap();
            let now = std::time::Instant::now();
            let (x, y) = ((fragment.x0 + fragment.x1) as f32 / 2.0, (fragment.y0 + fragment.y1) as f32 / 2.0);
            view.press(&flow, x, y, Mods::default(), 2, now);
            view.release(&flow, x, y);
            assert_eq!(view.selected_text(&flow), "Thursday");
            log.event(AnswerEvent::Text("**\n\nLater paragraph".into()), None);
            log.event(AnswerEvent::Done, None);
            measure_answer(p, &mut log, 220.0);
            let entry = &mut log.rows[0];
            let page = entry.page.as_ref().unwrap();
            assert!(page.readable().ends_with("Later paragraph"));
            let geometry = transcript::RowFlow::new(page.shown(), 0.0, 0.0);
            assert_eq!(entry.rich.as_ref().unwrap().selected_text(&geometry.flow(p.scale)), "Thursday");
            entry.rich.as_mut().unwrap().clear_selection();
            measure_answer(p, &mut log, 220.0);
            assert_eq!(display(&log, p.scale).0, "Thursday\nLater paragraph");
        }, 1.0);
    }

    #[test]
    fn one_wrapped_target_with_styled_and_unicode_text_is_hit_at_scale_one_and_a_half() {
        painter_test(|p| {
            let mut log = Log::default();
            log.event(AnswerEvent::Text("[**Very long** linked label éclair 👩‍💻 שלום](mailto:person@example.test)".into()), None);
            measure_answer(p, &mut log, 78.0);
            let entry = &mut log.rows[0];
            let geometry = transcript::RowFlow::new(entry.page.as_ref().unwrap().shown(), 91.0, 57.0);
            let flow = geometry.flow(p.scale);
            let view = entry.rich.as_mut().unwrap();
            let targets = view.targets(&flow);
            assert_eq!(targets.len(), 1);
            let at = &targets[0];
            assert_eq!(geometry.presented_href(at.target, "mailto:person@example.test"), Some("mailto:person@example.test"));
            assert!(geometry.presented_href(at.target, "mailto:old@example.test").is_none());
            assert!(at.rects.len() > 1);
            let rect = at.rects[1];
            let (x, y) = (rect.x + rect.w / 2.0, rect.cy());
            let now = std::time::Instant::now();
            view.press(&flow, x, y, Mods::default(), 1, now);
            assert_eq!(view.release(&flow, x, y), mdshared_ui::seltext::rich::Outcome::Activated(at.target));
            assert!(matches!(at.target, Target::Link { .. }));
            view.press(&flow, x, y, Mods::default(), 1, now);
            view.pointer_move(&flow, at.rects.last().unwrap().right() - 1.0, at.rects.last().unwrap().cy(), now);
            assert!(view.has_selection());
            assert!(!matches!(view.release(&flow, x, y), mdshared_ui::seltext::rich::Outcome::Activated(_)));
            assert!(view.select_all(&flow));
            assert_eq!(view.selected_text(&flow), "Very long linked label éclair 👩‍💻 שלום");
        }, 1.5);
    }

    #[test]
    fn a_selected_email_preview_defers_its_draft_controls_and_keeps_other_blocks_live() {
        painter_test(|p| {
            let mut log = Log::default();
            log.event(AnswerEvent::Text("~~~email\n\tReview text  ".into()), None);
            measure_answer(p, &mut log, 240.0);
            let entry = &mut log.rows[0];
            let geometry = transcript::RowFlow::new(entry.page.as_ref().unwrap().shown(), 0.0, 0.0);
            entry.rich.as_mut().unwrap().select_all(&geometry.flow(p.scale));
            log.event(AnswerEvent::Text("\nNext line\n~~~\n\nApprove this? This is ordinary model text.".into()), None);
            measure_answer(p, &mut log, 195.0);
            let entry = &mut log.rows[0];
            let page = entry.page.as_ref().unwrap();
            let geometry = transcript::RowFlow::new(page.shown(), 0.0, 0.0);
            assert_eq!(entry.rich.as_ref().unwrap().selected_text(&geometry.flow(p.scale)), "\tReview text  ");
            assert_eq!(page.readable(), "\tReview text  \nNext line\nApprove this? This is ordinary model text.");
            assert!(!page.shown().iter().any(|item| matches!(item.shape, Shape::Control { .. })));
            entry.rich.as_mut().unwrap().clear_selection();
            measure_answer(p, &mut log, 195.0);
            let page = log.rows[0].page.as_ref().unwrap();
            assert!(page.shown().iter().any(|item| matches!(item.shape, Shape::Control { hit: Hit::Draft(..), .. })));
            assert!(!page.shown().iter().any(|item| matches!(item.shape, Shape::Control { hit: Hit::Approve(_) | Hit::Skip(_), .. })));
        }, 1.5);
    }

    #[test]
    fn open_fence_only_shapes_the_growing_line_and_eviction_preserves_selected_bytes() {
        painter_test(|p| {
            let mut log = Log::default();
            log.event(AnswerEvent::Text(format!("~~~text\n{}part", "completed code\n".repeat(310))), None);
            measure_answer(p, &mut log, 225.0);
            let count = log.layouts.borrow().shapes();
            let parses = log.rows[0].page.as_ref().unwrap().parses;
            log.event(AnswerEvent::Text("ial".into()), None);
            measure_answer(p, &mut log, 225.0);
            assert_eq!(log.layouts.borrow().shapes() - count, 1);
            assert_eq!(log.rows[0].page.as_ref().unwrap().parses, parses);
            let entry = &mut log.rows[0];
            let page = entry.page.as_mut().unwrap();
            let geometry = transcript::RowFlow::new(page.shown(), 0.0, 0.0);
            let view = entry.rich.as_mut().unwrap();
            view.select_all(&geometry.flow(p.scale));
            let copied = view.selected_text(&geometry.flow(p.scale));
            page.keep_layouts(&log.layouts, false);
            for id in 0..3200 {
                let key = transcript::LayoutKey::new(0, id, None, p.scale, 0);
                log.layouts.borrow_mut().get(key, 0, Layout::new);
            }
            page.keep_layouts(&log.layouts, true);
            let geometry = transcript::RowFlow::new(page.shown(), 0.0, 0.0);
            view.relayout(&geometry.flow(p.scale));
            assert_eq!(view.selected_text(&geometry.flow(p.scale)), copied);
        }, 1.0);
    }
}
