//! The opt-in compose body. The RTE editor owns the document and its history. Toolkit
//! layouts map its per-block UTF-8 positions to what is drawn in the viewport.
use std::{
    cell::{OnceCell, RefCell},
    collections::{hash_map::DefaultHasher, HashMap},
    hash::{Hash, Hasher},
    ops::Range,
    rc::Rc,
    sync::Arc,
};

use mdshared_ui::{
    gfx::{Gfx, Painter, Rect, Rgb},
    host::{Button, Cx, Event, KeyPress},
    keys::{KeyName, types_text},
    richtext::{
        block::{
            self, Affinity, BlockColors, BlockStyle, BlockText, Caret, Ink, RichBlock, RichLayouts, RunStyle,
            Span, Step,
        },
        ime::{self, ImeOutcome},
    },
    textarea::{Area, AreaColors, MenuAction, Outcome},
    theme::Palette,
};

use crate::rte::{
    editor::{EditKind, Editor},
    model::{Align, Block, Doc, ImageData, ImageSize, Kind, Pos, Sel},
    quote::clean,
};

thread_local! {
    // X11 and Wayland can request the copied data after the copy command returns.
    static CLIPBOARD: RefCell<Option<arboard::Clipboard>> = const { RefCell::new(None) };
}

fn with_clipboard<T>(action: impl FnOnce(&mut arboard::Clipboard) -> T) -> Option<T> {
    CLIPBOARD.with(|slot| {
        let mut clipboard = slot.borrow_mut();
        if clipboard.is_none() { *clipboard = arboard::Clipboard::new().ok(); }
        clipboard.as_mut().map(action)
    })
}

fn clipboard_can_paste((text, html, bitmap): (bool, bool, bool), plain: bool) -> bool {
    text || !plain && (html || bitmap)
}

pub(super) fn clipboard_paste_availability() -> (bool, bool) {
    #[cfg(windows)]
    let formats = crate::platform::clipboard_formats();
    #[cfg(not(windows))]
    let formats = with_clipboard(|clipboard| {
        let text = clipboard.get_text().is_ok();
        let html = !text && clipboard.get().html().is_ok();
        let bitmap = !text && !html && clipboard.get_image().is_ok();
        (text, html, bitmap)
    }).unwrap_or_default();
    (clipboard_can_paste(formats, false), clipboard_can_paste(formats, true))
}

// A rich clipboard fragment can hold a base64-encoded inline image as well as text.
const MAX_CLIPBOARD_HTML: usize = crate::jmap::DEFAULT_MAX_UPLOAD.div_ceil(3) * 4 + mdshared_ui::textarea::MAX_PASTE_BYTES;

#[derive(Debug, PartialEq, Eq)]
enum ClipboardHtml { None, Ready(String), Oversized }

#[cfg_attr(not(windows), allow(dead_code))]
fn classify_cf_html(raw: &[u8]) -> ClipboardHtml {
    match crate::rte::paste::prepare_cf_html(raw, MAX_CLIPBOARD_HTML) {
        Ok(Some(html)) => ClipboardHtml::Ready(html),
        Ok(None) => ClipboardHtml::None,
        Err(_) => ClipboardHtml::Oversized,
    }
}

fn read_clipboard_html(clipboard: &mut arboard::Clipboard) -> ClipboardHtml {
    #[cfg(windows)]
    if let Some(res) = crate::platform::with_clipboard_html(classify_cf_html) {
        return res;
    }
    match clipboard.get().html().ok().filter(|h| !h.trim().is_empty()) {
        Some(html) if html.len() <= MAX_CLIPBOARD_HTML => ClipboardHtml::Ready(html),
        Some(_) => ClipboardHtml::Oversized,
        None => ClipboardHtml::None,
    }
}

struct ClipboardSelection {
    html: String,
    plain: String,
    image: Option<ImageData>,
}

impl ClipboardSelection {
    fn publish(self) -> bool {
        #[cfg(windows)]
        if let Some(image) = self.image.as_ref() {
            if let Some(bytes) = image.bytes.as_ref() {
                if image.mime == "image/png" {
                    return crate::platform::copy_clipboard_png(&self.html, &self.plain, bytes);
                }
                if let Some(pixels) = crate::rte::image_pixels(image) {
                    use image::ImageEncoder;
                    let mut png = Vec::new();
                    if image::codecs::png::PngEncoder::new(&mut png).write_image(
                        pixels.as_raw(), pixels.width(), pixels.height(), image::ExtendedColorType::Rgba8,
                    ).is_ok() {
                        return crate::platform::copy_clipboard_png(&self.html, &self.plain, &png);
                    }
                }
            }
        }
        #[cfg(not(windows))]
        let _ = self.image;
        with_clipboard(|clipboard| clipboard.set_html(self.html, Some(self.plain)).is_ok()).unwrap_or(false)
    }
}

#[derive(Default)]
struct Projection {
    text: String,
    starts: Vec<usize>,
    revisions: Vec<u64>,
    /// Where each table cell sits: its table, column, table's column count and its row's blocks.
    cells: Vec<Option<CellSpan>>,
    /// Column widths in px for each table (`None` = unsized equal columns).
    table_widths: Vec<Option<Vec<u16>>>,
    /// Cached `(left, width)` per column for sized tables at the last editor `room` width.
    table_cols: RefCell<(f32, Vec<Vec<(f32, f32)>>)>,
    quote_regions: OnceCell<Arc<[String]>>,
    quote_key: u64,
}

#[derive(Clone, Copy)]
struct GhostInsertion<'a> {
    at: usize,
    text: &'a str,
    mask: bool,
}

impl Projection {
    fn new(doc: &Doc) -> Self {
        let mut out = Self::default();
        for (i, block) in doc.blocks.iter().enumerate() {
            if i != 0 {
                out.text.push('\n');
            }
            out.starts.push(out.text.len());
            for run in &block.runs {
                out.text.push_str(&run.text);
            }
            let mut hash = DefaultHasher::new();
            if let Kind::Image(image) = &block.kind {
                (&image.cid, image.width, image.height, image.size, &image.alt).hash(&mut hash);
            } else {
                block.hash(&mut hash);
            }
            out.revisions.push(hash.finish());
        }
        out.cells = vec![None; doc.blocks.len()];
        let mut i = 0;
        while i < doc.blocks.len() {
            let Some(range) = doc.table_range(i) else { i += 1; continue; };
            let (_, cols) = doc.table_dims(&range);
            let owners = doc.merge_owners(&range, cols);
            let cols_n = cols.max(1) as usize;
            let mut widths = vec![0u16; cols_n];
            for j in range.clone() {
                if let Kind::Cell { col, width, .. } = doc.blocks[j].kind {
                    if width > 0 && widths[col as usize] == 0 { widths[col as usize] = width; }
                }
            }
            let has_widths = widths.iter().any(|&w| w > 0);
            let mut wh = DefaultHasher::new();
            if has_widths { widths.hash(&mut wh); }
            let widths_hash = wh.finish();
            let table_idx = out.table_widths.len() as u32;
            out.table_widths.push(has_widths.then_some(widths));
            let row = |k: usize| match doc.blocks[k].kind { Kind::Cell { row, .. } => row, _ => u32::MAX };
            let (mut first, mut last) = (range.start, range.start);
            for j in range.clone() {
                if j > last {
                    first = j;
                    last = j;
                }
                if j == first {
                    while last + 1 < range.end && row(last + 1) == row(j) { last += 1; }
                }
                let (col, header) = match doc.blocks[j].kind { Kind::Cell { col, header, .. } => (col, header), _ => (0, false) };
                let owner = owners.get(&j).copied().unwrap_or(j);
                let (wide, high) = owners.get(&j).and_then(|_| doc.blocks[owner].merge).unwrap_or((1, 1));
                let width = if owner == j { wide } else { 1 };
                let bottom = owner + (high as usize - 1) * cols_n;
                out.cells[j] = Some(CellSpan { table_idx, col, cols: cols.max(1), first, last, header, owner, width, bottom });
                // a cell's width follows its table's column count and column widths
                let mut hash = DefaultHasher::new();
                (out.revisions[j], cols, widths_hash, width, owner == j).hash(&mut hash);
                out.revisions[j] = hash.finish();
            }
            i = range.end;
        }
        let mut hash = DefaultHasher::new();
        for (i, _) in crate::rte::spell::document_quote_blocks(doc) { out.revisions[i].hash(&mut hash); }
        out.quote_key = hash.finish();
        out
    }

    fn offset(&self, pos: Pos) -> usize {
        self.starts[pos.b] + pos.o
    }

    fn position(&self, offset: usize) -> Pos {
        let mut offset = offset.min(self.text.len());
        while !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        let b = self.starts.partition_point(|&start| start <= offset) - 1;
        Pos::new(b, offset - self.starts[b])
    }

    fn range(&self, block: usize) -> Range<usize> {
        self.starts[block]..self.starts.get(block + 1).map_or(self.text.len(), |start| start - 1)
    }
}

/// A table cell's place: its table index, column `col` of `cols`, in the row made of blocks `first..=last`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CellSpan { table_idx: u32, col: u32, cols: u32, first: usize, last: usize, header: bool, owner: usize, width: u8, bottom: usize }

/// Minimum width of a sized table column in px, so no column becomes unreadably narrow.
const MIN_COL_W: f32 = 32.0;

/// Compute `(left, width)` for each column of a sized table inside `avail` px. Takes its natural
/// width when it fits, shrinks in proportion when it does not, and keeps every column readable.
fn layout_table_columns(widths: &[u16], avail: f32) -> Vec<(f32, f32)> {
    let n = widths.len().max(1);
    let known: Vec<f32> = widths.iter().copied().filter(|&w| w > 0).map(f32::from).collect();
    if known.is_empty() {
        let w = avail / n as f32;
        return (0..n).map(|i| (i as f32 * w, w)).collect();
    }
    let avg = (known.iter().sum::<f32>() / known.len() as f32).clamp(MIN_COL_W, 120.0);
    let floor = MIN_COL_W.min(avail / n as f32);
    let mut col: Vec<f32> = widths.iter().map(|&w| if w > 0 { f32::from(w) } else { avg }.max(floor)).collect();
    let sum: f32 = col.iter().sum();
    if sum > avail {
        let mut pinned = vec![false; n];
        let mut budget = avail;
        loop {
            let free_sum: f32 = col.iter().enumerate().filter(|&(i, _)| !pinned[i]).map(|(_, &w)| w).sum();
            if free_sum <= 0.0 { break; }
            let scale = budget / free_sum;
            let mut newly_pinned = false;
            for i in 0..n {
                if !pinned[i] && col[i] * scale < floor {
                    col[i] = floor;
                    pinned[i] = true;
                    budget = (budget - floor).max(0.0);
                    newly_pinned = true;
                }
            }
            if !newly_pinned {
                for i in 0..n {
                    if !pinned[i] { col[i] *= scale; }
                }
                break;
            }
        }
    }
    let mut left = 0.0;
    col.into_iter().map(|w| { let l = left; left += w; (l, w) }).collect()
}

#[derive(Clone, Copy)]
struct Style {
    area: Area,
    colors: AreaColors,
    link: Rgb,
    /// What the text stands on.
    paper: Rgb,
}

/// The colour a run is shown in, when it is not the plain one. The message keeps the colours it has,
/// and most readers show them on white: on a dark page a colour too dark for it is lightened, and
/// text marked with a light colour is dark, as it will be there.
fn shown_ink(color: Option<Rgb>, highlight: Option<Rgb>, plain: Rgb, paper: Rgb) -> Option<Rgb> {
    use super::calendar_page::{contrast, readable_tint};
    const BLACK: Rgb = [0; 3];
    const WHITE: Rgb = [255; 3];
    if contrast(paper, WHITE) < contrast(paper, BLACK) { return color; }
    let under = highlight.unwrap_or(paper);
    if contrast(color.unwrap_or(plain), under) >= 4.5 { return color; }
    // both colours were picked together: white on a coloured label stays as it is
    if color.is_some() && highlight.is_some() { return color; }
    let ink = if contrast(under, WHITE) >= contrast(under, BLACK) { WHITE } else { BLACK };
    Some(color.map_or(ink, |color| readable_tint(color, ink, &[under])))
}

/// Border colour shown in the editor: unchanged on light paper; on dark paper a dark border on a
/// dark background is lightened so it stays visible while the sent HTML stays untouched.
fn shown_border(color: Rgb, bg: Option<Rgb>, paper: Rgb) -> Rgb {
    use super::calendar_page::contrast;
    const BLACK: Rgb = [0; 3];
    const WHITE: Rgb = [255; 3];
    if contrast(paper, WHITE) < contrast(paper, BLACK) { return color; }
    let under = bg.unwrap_or(paper);
    if contrast(color, under) >= 3.0 { return color; }
    let ink = if contrast(under, WHITE) >= contrast(under, BLACK) { WHITE } else { BLACK };
    let mut t = 0.1f32;
    while t < 1.0 {
        let out = mdshared_ui::gfx::mix(color, ink, t);
        if contrast(out, under) >= 3.0 { return out; }
        t += 0.1;
    }
    ink
}

/// Queue a cell's borders into `out` as `(rect, color, priority)`. Every `None` side gets a faint
/// 1 px editor-only guide line (priority 0) so borderless Excel/Word/web cells remain visible while
/// editing; real borders (priority 1..=3) sort after and draw over any guide at a shared seam.
fn cell_border_edges(
    rx: f32,
    y: f32,
    width: f32,
    row_h: f32,
    borders: [Option<crate::rte::model::Border>; 4],
    cell_bg: Option<Rgb>,
    palette: &Palette,
    out: &mut Vec<(Rect, Rgb, u8)>,
) {
    let guide = mdshared_ui::gfx::mix(palette.page, palette.line, 0.5);
    let edge = |side: usize, t: f32| match side {
        0 => Rect::new(rx, y, width + 1.0, t),
        1 => Rect::new(rx + width + 1.0 - t, y, t, row_h + 1.0),
        2 => Rect::new(rx, y + row_h + 1.0 - t, width + 1.0, t),
        _ => Rect::new(rx, y, t, row_h + 1.0),
    };
    for (side, border) in borders.into_iter().enumerate() {
        match border {
            Some(b) => out.push((edge(side, f32::from(b.width)), shown_border(b.color, cell_bg, palette.page), b.width)),
            None => out.push((edge(side, 1.0), guide, 0)),
        }
    }
}

struct Row {
    range: Range<usize>,
    x: f32,
    y: f32,
    layout: Rc<RichBlock>,
    /// A table cell's left and right edges: its text's marks stay inside them.
    clip: Option<(f32, f32)>,
}

pub(super) struct Frame {
    rows: Vec<Row>,
    pub(super) images: Vec<(usize, Rect, Option<ImageSize>)>,
    pub(super) caret: Rect,
    pub(super) candidate: Option<Rect>,
    /// Where a reply's "•••" pill goes: under the text (folded quote) or under the open quote.
    pub(super) pill_y: f32,
}

impl Frame {
    pub(super) fn visible(&self) -> Range<usize> {
        match (self.rows.first(), self.rows.last()) {
            (Some(first), Some(last)) => first.range.start..last.range.end,
            _ => 0..0,
        }
    }

    pub(super) fn rects(&self, ranges: &[Range<usize>]) -> Vec<Vec<Rect>> {
        let mut result = vec![Vec::new(); ranges.len()];
        for row in &self.rows {
            let first = ranges.partition_point(|range| range.end <= row.range.start);
            let end = ranges.partition_point(|range| range.start < row.range.end).max(first);
            let local: Vec<_> = ranges[first..end].iter().map(|range| local(range, &row.range)).collect();
            for (rects, output) in row.layout.range_rects(&local).into_iter().zip(&mut result[first..end]) {
                output.extend(rects.into_iter().filter_map(|r| clip_x(translate(r.rect, row.x, row.y), row.clip)));
            }
        }
        result
    }
}

fn local(range: &Range<usize>, row: &Range<usize>) -> Range<usize> {
    range.start.saturating_sub(row.start)..range.end.min(row.end).saturating_sub(row.start)
}

fn translate(r: Rect, x: f32, y: f32) -> Rect {
    Rect::new(r.x + x, r.y + y, r.w, r.h)
}

/// `r` cut to a cell's left and right edges (gone when nothing of it is inside).
fn clip_x(r: Rect, clip: Option<(f32, f32)>) -> Option<Rect> {
    let Some((left, right)) = clip else { return Some(r) };
    let (x, end) = (r.x.max(left), r.right().min(right));
    (end > x).then(|| Rect::new(x, r.y, end - x, r.h))
}

/// Selection rectangles include leading above and below the glyphs. Measure the shaped ghost's
/// pixel coverage in a small scratch bitmap with the surrounding text painted black on black.
fn ghost_ink_bounds(p: &mut Painter, layout: &RichBlock, x: f32, y: f32, view: Rect, bounds: Rect, size: f32) -> Option<Rect> {
    let scale = p.scale;
    let px = |value: f32| (value * scale).round() as i32;
    let pad = px(size * 0.5 + 2.0).max(2);
    let visible = (px(view.x), px(view.y), px(view.right()), px(view.bottom()));
    let (left, top, right, bottom) = (px(bounds.x), px(bounds.y), px(bounds.right()), px(bounds.bottom()));
    if left < visible.0 - pad || top < visible.1 - pad || right > visible.2 + pad || bottom > visible.3 + pad {
        return None;
    }
    let (left, top) = (left - pad, top - pad);
    let width = (right + pad - left).max(1);
    let height = (bottom + pad - top).max(1);
    let mut bitmap = mdshared_text::Bitmap::new(width as u32, height as u32);
    bitmap.clear([0; 3]);
    let mut probe = Painter::new(&mut bitmap, p.gfx, scale);
    probe.offset(-left as f32 / scale, -top as f32 / scale);
    block::draw_text(&mut probe, layout, x, y);
    let mut min = (left + width, top + height);
    let mut max = (left, top);
    for (i, pixel) in bitmap.pixels.chunks_exact(4).enumerate() {
        if pixel[..3] == [0; 3] { continue; }
        let (x, y) = (left + i as i32 % width, top + i as i32 / width);
        min = (min.0.min(x), min.1.min(y));
        max = (max.0.max(x + 1), max.1.max(y + 1));
    }
    if min.0 >= max.0 || min.1 >= max.1 || min.0 < visible.0 || min.1 < visible.1 || max.0 > visible.2 || max.1 > visible.3 {
        return None;
    }
    Some(Rect::new(min.0 as f32 / scale, min.1 as f32 / scale, (max.0 - min.0) as f32 / scale, (max.1 - min.1) as f32 / scale))
}

fn position(offset: usize, affinity: Affinity) -> Caret {
    Caret { offset, affinity }
}

fn rgb(hex: &str) -> Option<Rgb> {
    crate::rte::layout::parse_rgb(hex).map(|value| {
        let [_, r, g, b] = value.to_be_bytes();
        [r, g, b]
    })
}

enum Drag {
    Characters,
    Units { origin: Range<Pos>, unit: SelectionUnit },
    Thumb { grab: f32 },
}

#[derive(Clone, Copy)]
enum SelectionUnit {
    Word,
    Paragraph,
}

impl SelectionUnit {
    fn range(self, index: usize, row: &RichBlock, at: Caret) -> Range<Pos> {
        let bytes = match self {
            Self::Word => row.word_at(at.offset),
            Self::Paragraph => 0..row.text_len(),
        };
        Pos::new(index, bytes.start)..Pos::new(index, bytes.end)
    }
}

const QUOTE_INSET: f32 = 12.0;
const CODE_PAD_X: f32 = 13.0;
const CODE_PAD_Y: f32 = 8.0;
const CONTENT_MAX: f32 = 680.0;
const CELL_PAD_X: f32 = 8.0;
/// A cell's side padding: `CELL_PAD_X`, less in a narrow column (many columns, a narrow
/// window) so its text keeps room.
fn cell_pad(width: f32) -> f32 { CELL_PAD_X.min((width * 0.08).max(2.0)) }
const CELL_PAD_Y: f32 = 5.0;
/// Table cells are square: their borders meet.
const CELL_RADIUS: f32 = 0.0;

pub(super) struct RichBody {
    pub(super) editor: Editor,
    projected: Projection,
    layouts: RichLayouts,
    ime: ime::Composer,
    ime_cancel_pending: bool,
    oversized_paste: bool,
    clipboard_image_unavailable: bool,
    pasted_image: bool,
    image_blobs: HashMap<String, String>,
    downloaded_images: HashMap<String, Arc<Vec<u8>>>,
    image_failures: HashMap<String, String>,
    affinity: Affinity,
    heights: Vec<Option<f32>>,
    tops: Vec<f32>,
    geometry: Option<(f32, f32, f32)>,
    style: Option<Style>,
    scroll: f32,
    reveal: bool,
    last_pointer: Option<(f32, f32)>,
    drag: Option<Drag>,
}

impl RichBody {
    // The current stable composer handles atomic images, reply/forward islands, and signature
    // boundaries. Enable this surface only where every displayed block has direct RTE offsets.
    pub(super) fn supported(doc: &Doc) -> bool {
        // a reply's or forward's original is one atomic block of the document: drawn as its
        // text in quote ink, removed whole by Backspace or a selection, kept verbatim otherwise
        let quotes = doc.blocks.iter().filter(|b| matches!(b.kind, Kind::Quoted { .. })).count();
        !doc.blocks.is_empty() && quotes <= 1 && doc.blocks.iter().all(|b| match &b.kind {
            Kind::Quoted { .. } => true,
            Kind::Image(image) => !b.signature && image.cid.is_some()
                && (image.blob_id.is_some() || image.bytes.is_some()),
            // (a table cell is drawn in its column and edited like a paragraph)
            _ => crate::rte::model::rich_surface_supported(&Doc { blocks: vec![b.clone()] }),
        })
    }

    pub(super) fn new(doc: Doc) -> Self {
        Self::editable(doc)
    }

    /// The whole document.
    pub(super) fn full_doc(&self) -> Doc {
        let mut doc = self.editor.doc.clone();
        for block in &mut doc.blocks {
            if let Kind::Image(image) = &mut block.kind {
                if let Some(blob) = image.cid.as_ref().and_then(|cid| self.image_blobs.get(cid)) {
                    image.blob_id = Some(blob.clone());
                }
            }
        }
        doc
    }

    pub(super) fn has_image(&self, cid: Option<&str>, pending: bool) -> bool {
        self.editor.doc.blocks.iter().any(|block| matches!(&block.kind, Kind::Image(image)
            if image.cid.as_deref().is_some_and(|id| cid.is_none_or(|cid| cid == id)
                && (!pending || (image.bytes.is_some() && image.blob_id.is_none()
                    && !self.image_blobs.contains_key(id) && !self.image_failures.contains_key(id))))))
    }

    pub(super) fn unresolved_images(&self) -> impl Iterator<Item = (&ImageData, Option<&str>)> {
        self.editor.doc.blocks.iter().filter_map(|block| {
            let Kind::Image(image) = &block.kind else { return None };
            let cid = image.cid.as_ref()?;
            (image.bytes.is_some() && image.blob_id.is_none() && !self.image_blobs.contains_key(cid))
                .then(|| (image, self.image_failures.get(cid).map(String::as_str)))
        })
    }

    pub(super) fn failed_image_review(&self) -> impl Iterator<Item = (usize, &ImageData, &str)> {
        self.editor.doc.blocks.iter().filter_map(|block| match &block.kind {
            Kind::Image(image) => Some(image),
            _ => None,
        }).enumerate().filter_map(|(index, image)| {
            Some((index + 1, image, self.image_failure(image)?))
        })
    }

    fn image_failure(&self, image: &ImageData) -> Option<&str> {
        image.bytes.as_ref()?;
        let cid = image.cid.as_deref()?;
        if image.blob_id.is_some() || self.image_blobs.contains_key(cid) { return None; }
        self.image_failures.get(cid).map(String::as_str)
    }

    pub(super) fn send_body_without_failed_images(&self) -> Option<Doc> {
        let failed: std::collections::HashSet<&str> = self.unresolved_images()
            .filter_map(|(image, error)| error.and(image.cid.as_deref())).collect();
        if failed.is_empty() { return None; }
        let mut doc = self.full_doc();
        doc.blocks.retain(|block| !matches!(&block.kind, Kind::Image(image)
            if image.blob_id.is_none() && image.cid.as_deref().is_some_and(|cid| failed.contains(cid))));
        doc.fix();
        Some(doc)
    }

    pub(super) fn inline_previews(&self) -> Vec<(String, String, String)> {
        self.editor.doc.blocks.iter().filter_map(|block| {
            let Kind::Image(image) = &block.kind else { return None };
            let cid = image.cid.as_ref()?;
            if image.bytes.is_some() || self.downloaded_images.contains_key(cid) { return None; }
            Some((cid.clone(), image.blob_id.clone()?, image.mime.clone()))
        }).collect()
    }

    pub(super) fn set_inline_bytes(&mut self, cid: &str, bytes: Vec<u8>) {
        self.downloaded_images.insert(cid.to_string(), Arc::new(bytes));
        self.invalidate_image_height(cid);
    }

    fn invalidate_image_height(&mut self, cid: &str) {
        for (block, height) in self.editor.doc.blocks.iter().zip(&mut self.heights) {
            if matches!(&block.kind, Kind::Image(image) if image.cid.as_deref() == Some(cid)) { *height = None; }
        }
    }

    fn image_with_bytes<'a>(&self, image: &'a ImageData) -> std::borrow::Cow<'a, ImageData> {
        if image.bytes.is_none() {
            if let Some(bytes) = image.cid.as_ref().and_then(|cid| self.downloaded_images.get(cid)) {
                return std::borrow::Cow::Owned(ImageData { bytes: Some(bytes.clone()), ..image.clone() });
            }
        }
        std::borrow::Cow::Borrowed(image)
    }

    pub(super) fn note_image_blob(&mut self, cid: &str, blob: &str) {
        if self.image_failures.remove(cid).is_some() { self.invalidate_image_height(cid); }
        self.image_blobs.insert(cid.to_string(), blob.to_string());
    }

    pub(super) fn note_image_failure(&mut self, cid: &str, error: String) {
        self.image_failures.insert(cid.to_string(), error);
        self.invalidate_image_height(cid);
    }

    pub(super) fn inherit_image_state(&mut self, old: &mut Self) {
        let retained: std::collections::HashSet<&str> = self.editor.doc.blocks.iter().filter_map(|b| match &b.kind {
            Kind::Image(image) => image.cid.as_deref(),
            _ => None,
        }).collect();
        self.image_blobs = old.image_blobs.drain().filter(|(cid, _)| retained.contains(cid.as_str())).collect();
        self.image_failures = old.image_failures.drain().filter(|(cid, _)| retained.contains(cid.as_str())).collect();
        self.downloaded_images = old.downloaded_images.drain().filter(|(cid, _)| retained.contains(cid.as_str())).collect();
    }

    pub(super) fn resolve_failed_images(&mut self, remove: bool) {
        let failed: Vec<String> = self.unresolved_images().filter_map(|(image, error)| error.and(image.cid.clone())).collect();
        for cid in failed.into_iter().rev() {
            if remove { self.remove_image(&cid); }
            else {
                self.image_failures.remove(&cid);
                self.invalidate_image_height(&cid);
            }
        }
    }

    pub(super) fn remove_image(&mut self, cid: &str) {
        if let Some(index) = self.editor.doc.blocks.iter().position(|b| matches!(&b.kind, Kind::Image(i) if i.cid.as_deref() == Some(cid))) {
            self.editor.edit_text(Sel { anchor: Pos::new(index, 0), focus: Pos::new(index + 1, 0) }, "", EditKind::Other);
            self.changed();
        }
    }

    pub(super) fn select_image(&mut self, index: usize) -> bool {
        if !matches!(self.editor.doc.blocks.get(index).map(|b| &b.kind), Some(Kind::Image(_))) { return false; }
        self.editor.select(Pos::new(index + 1, 0), Pos::new(index, 0));
        self.reveal = false;
        true
    }

    pub(super) fn selected_image(&self) -> Option<usize> {
        let start = self.editor.sel.start();
        let end = self.editor.sel.end();
        (matches!(self.editor.doc.blocks[start.b].kind, Kind::Image(_))
            && end == Pos::new(start.b + 1, 0)).then_some(start.b)
    }

    pub(super) fn place_drop(&mut self, gfx: &mut Gfx, area: Area, (x, y): (f32, f32)) -> bool {
        let Some(style) = self.style.map(|style| Style { area, ..style }) else { return false; };
        let (index, _, at) = self.hit(gfx, style, x, y);
        self.move_to(index, at, false, None);
        true
    }

    pub(super) fn keep_scroll(&mut self) { self.reveal = false; }

    pub(super) fn spelling_quote_regions(&self) -> Arc<[String]> {
        self.projected.quote_regions.get_or_init(|| crate::rte::spell::document_quote_regions(&self.editor.doc).collect()).clone()
    }

    pub(super) fn spelling_quote_key(&self) -> u64 { self.projected.quote_key }

    fn quote_index(&self) -> Option<usize> {
        self.editor.doc.blocks.iter().position(|b| matches!(b.kind, Kind::Quoted { .. }))
    }

    /// The quote: whether it is open, whether it is a reply's (foldable).
    pub(super) fn quote_state(&self) -> Option<(bool, bool)> {
        self.quote_index().and_then(|i| match &self.editor.doc.blocks[i].kind {
            Kind::Quoted { open, cite, .. } => Some((*open || !*cite, *cite)),
            _ => None,
        })
    }

    /// The quote's place in `text()`: from the line break before its lead to its end.
    pub(super) fn quote_span(&self) -> Option<(usize, usize)> {
        let q = self.quote_index()?;
        let lead = crate::rte::quote::island_start(&self.editor.doc).unwrap_or(q);
        Some((self.projected.starts[lead].saturating_sub(1), self.projected.range(q).end))
    }

    pub(super) fn intersects_image(&self, range: &Range<usize>) -> bool {
        self.editor.doc.blocks.iter().enumerate().any(|(i, b)| {
            matches!(b.kind, Kind::Image(_)) && self.projected.starts[i] < range.end
                && self.projected.starts[i + 1] > range.start
        })
    }

    /// Fold or open the quote. Not an edit of the text: not an undo step.
    pub(super) fn set_quote_open(&mut self, want: bool) -> bool {
        let Some(q) = self.quote_index() else { return false; };
        let Kind::Quoted { open, cite: true, .. } = &mut self.editor.doc.blocks[q].kind else { return false; };
        if *open == want { return false; }
        *open = want;
        self.changed();
        self.heights.iter_mut().take(q + 1).for_each(|h| *h = None);
        true
    }

    /// "Remove quoted text": the lead and the quote go, as one undo step.
    pub(super) fn remove_quote(&mut self) -> bool {
        let Some(q) = self.quote_index() else { return false; };
        let lead = crate::rte::quote::island_start(&self.editor.doc).unwrap_or(q);
        self.apply_format(|e| e.edit_text(Sel { anchor: Pos::new(lead, 0), focus: Pos::new(q + 1, 0) }, "", EditKind::Other))
    }

    fn editable(doc: Doc) -> Self {
        let editor = Editor::new(doc).with_history_budget(mdshared_ui::textarea::MAX_UNDO_BYTES);
        let projected = Projection::new(&editor.doc);
        Self {
            heights: vec![None; projected.starts.len()],
            editor,
            projected,
            layouts: RichLayouts::new(),
            ime: ime::Composer::new(),
            ime_cancel_pending: false,
            oversized_paste: false,
            clipboard_image_unavailable: false,
            pasted_image: false,
            image_blobs: HashMap::new(),
            downloaded_images: HashMap::new(),
            image_failures: HashMap::new(),
            affinity: Affinity::Downstream,
            tops: Vec::new(),
            geometry: None,
            style: None,
            scroll: 0.0,
            reveal: true,
            last_pointer: None,
            drag: None,
        }
    }

    pub(super) fn text(&self) -> &str {
        &self.projected.text
    }

    pub(super) fn selection(&self) -> Range<usize> {
        self.projected.offset(self.editor.sel.start())..self.projected.offset(self.editor.sel.end())
    }

    pub(super) fn select(&mut self, range: Range<usize>) {
        self.editor.select(self.projected.position(range.start), self.projected.position(range.end));
        self.affinity = Affinity::Downstream;
        self.reveal = true;
    }

    pub(super) fn composing(&self) -> bool {
        self.ime.composition().is_some()
    }

    #[cfg(test)]
    pub(super) fn begin_test_ime(&mut self) {
        let preedit = mdshared_ui::textfield::Preedit::new("かな".into(), None);
        let outcome = self.ime.preedit(preedit, self.ime_site());
        assert_eq!(self.ime_outcome(outcome, EditKind::Other), Outcome::Redraw);
    }

    pub(super) fn discard_ime(&mut self) {
        if self.composing() {
            self.ime.cancel();
            self.layouts.end_composition();
            self.ime_cancel_pending = true;
        }
    }

    pub(super) fn take_ime_cancel(&mut self) -> bool {
        std::mem::take(&mut self.ime_cancel_pending)
    }

    fn cancel_ime<M: 'static>(&mut self, cx: &mut Cx<'_, M>) {
        self.discard_ime();
        if self.take_ime_cancel() {
            cx.cancel_ime_composition();
            cx.request_redraw_all();
        }
    }

    fn changed(&mut self) {
        self.discard_ime();
        let mut next = Projection::new(&self.editor.doc);
        if next.quote_key == self.projected.quote_key {
            next.quote_regions = std::mem::take(&mut self.projected.quote_regions);
        }
        self.heights.resize(next.starts.len(), None);
        for (i, (height, revision)) in self.heights.iter_mut().zip(&next.revisions).enumerate() {
            if self.projected.revisions.get(i) != Some(revision) {
                *height = None;
            }
        }
        self.projected = next;
        self.affinity = Affinity::Downstream;
        self.reveal = true;
    }

    pub(super) fn apply_format(&mut self, apply: impl FnOnce(&mut Editor)) -> bool {
        let version = self.editor.version;
        apply(&mut self.editor);
        if self.editor.version == version { return false; }
        self.editor.break_group();
        self.changed();
        true
    }

    pub(super) fn replace(&mut self, range: Range<usize>, text: &str) -> bool {
        self.edit(range, text, EditKind::Other, true)
    }

    fn edit(&mut self, range: Range<usize>, text: &str, kind: EditKind, allow_empty: bool) -> bool {
        let text = clean(text);
        if (!allow_empty && text.is_empty()) || (range.is_empty() && text.is_empty()) {
            return false;
        }
        let range =
            Sel { anchor: self.projected.position(range.start), focus: self.projected.position(range.end) };
        self.editor.edit_text(range, &text, kind);
        self.changed();
        true
    }

    fn ime_site(&self) -> (u64, Range<usize>) {
        let block = self.editor.sel.start().b;
        let base = self.projected.starts[block];
        let selected = self.selection();
        (block as u64, selected.start - base..selected.end - base)
    }

    fn ime_outcome(&mut self, outcome: ImeOutcome, kind: EditKind) -> Outcome {
        match outcome {
            ImeOutcome::Composing => {
                self.reveal = true;
                Outcome::Redraw
            }
            ImeOutcome::Ended { .. } => {
                self.layouts.end_composition();
                Outcome::Redraw
            }
            ImeOutcome::Committed { block, replace, text } => {
                self.layouts.end_composition();
                let base = self.projected.starts[block as usize];
                if self.edit(base + replace.start..base + replace.end, &text, kind, false) {
                    Outcome::Edited
                } else {
                    Outcome::Redraw
                }
            }
            _ => Outcome::Unused,
        }
    }

    /// When the selection spans paragraphs, compose in one temporary row over the selected
    /// bytes. The model and its history are unchanged until the input method commits.
    fn composition_rows(&self) -> Option<(usize, usize)> {
        let comp = self.ime.composition()?;
        let first = comp.block as usize;
        let end = self.projected.position(self.projected.starts[first] + comp.replace.end).b;
        Some((first, end))
    }

    fn row_gutter(&self, style: Style, index: usize) -> f32 {
        let b = &self.editor.doc.blocks[index];
        let inset = match b.kind {
            Kind::Bullet | Kind::Ordered => 28.0 + f32::from(b.indent) * 18.0,
            Kind::Quote => 16.0,
            _ => 0.0,
        };
        inset.min((style.area.rect.w - 32.0).max(0.0))
    }

    fn cell(&self, index: usize) -> Option<CellSpan> { self.projected.cells.get(index).copied().flatten() }

    /// A cell's column: its left edge and width in the body. A table with widths takes its natural
    /// width when it fits and shrinks in proportion when it does not; one without widths spans the
    /// text width (at most `CONTENT_MAX`) with equal columns.
    fn column(&self, style: Style, cell: CellSpan) -> (f32, f32) {
        let ti = cell.table_idx as usize;
        if self.projected.table_widths.get(ti).and_then(Option::as_ref).is_none() {
            let width = (style.area.rect.w - 8.0).min(CONTENT_MAX).max(1.0) / cell.cols as f32;
            return (cell.col as f32 * width, width * f32::from(cell.width));
        }
        let room = (style.area.rect.w - 8.0).max(1.0);
        let mut cache = self.projected.table_cols.borrow_mut();
        if (cache.0 - room).abs() > 0.25 || cache.1.len() != self.projected.table_widths.len() {
            cache.0 = room;
            cache.1 = self.projected.table_widths.iter().map(|w| match w {
                Some(widths) => layout_table_columns(widths, room),
                None => Vec::new(),
            }).collect();
        }
        let col = cell.col as usize;
        if let Some(span) = cache.1.get(ti).and_then(|cols| cols.get(col..col + cell.width as usize)) {
            return (span[0].0, span.iter().map(|&(_, w)| w).sum());
        }
        (0.0, room / cell.cols as f32)
    }

    /// The table cell in `index`'s row whose column holds `x` (from the body's left edge).
    fn cell_at_x(&self, style: Style, index: usize, x: f32) -> usize {
        let Some(cell) = self.cell(index) else { return index; };
        let hit = (cell.first..=cell.last).find(|&j| {
            let (left, width) = self.cell(j).map_or((0.0, 0.0), |c| self.column(style, c));
            x < left + width
        }).unwrap_or(cell.last);
        self.cell(hit).map_or(hit, |c| c.owner)
    }

    fn row_left(&self, style: Style, index: usize, layout: &RichBlock) -> f32 {
        if let Some(cell) = self.cell(index) { let (left, width) = self.column(style, cell); return left + cell_pad(width); }
        if self.in_code(index) { return CODE_PAD_X; }
        if layout.base_rtl() { 0.0 } else { self.row_gutter(style, index) }
    }

    fn in_code(&self, index: usize) -> bool { self.editor.doc.blocks[index].kind == Kind::Code }

    fn row_pad_y(&self, index: usize) -> f32 {
        if self.in_code(index) { CODE_PAD_Y } else if self.cell(index).is_some() { CELL_PAD_Y } else { 0.0 }
    }

    fn row_width(&self, style: Style, index: usize) -> f32 {
        if let Some(cell) = self.cell(index) { let width = self.column(style, cell).1; return (width - 2.0 * cell_pad(width)).max(1.0); }
        let room = style.area.rect.w - 8.0;
        if self.in_code(index) { (room.min(CONTENT_MAX) - 2.0 * CODE_PAD_X).max(1.0) }
        else { (room - self.row_gutter(style, index)).max(1.0) }
    }

    fn row_size(&self, style: Style, index: usize) -> f32 {
        let ratio = match self.editor.doc.blocks[index].kind {
            Kind::Heading(1) => 24.0 / 14.0,
            Kind::Heading(2) => 20.0 / 14.0,
            Kind::Heading(_) => 17.0 / 14.0,
            Kind::Code => 13.0 / 14.0,
            _ => 1.0,
        };
        style.area.size * ratio
    }

    fn layout_row(&mut self, gfx: &mut Gfx, style: Style, index: usize) -> (Rc<RichBlock>, Range<usize>) {
        self.layout_row_with_ghost(gfx, style, index, None)
    }

    fn layout_row_with_ghost(&mut self, gfx: &mut Gfx, style: Style, index: usize, ghost: Option<GhostInsertion<'_>>) -> (Rc<RichBlock>, Range<usize>) {
        let comp = self.ime.composition().filter(|c| c.block == index as u64 && ghost.is_none());
        let end = comp.map_or(index, |c| self.projected.position(self.projected.starts[index] + c.replace.end).b);
        let range = self.projected.starts[index]..self.projected.range(end).end;
        let paragraph = &self.editor.doc.blocks[index];
        let align = match paragraph.align {
            Align::Left => block::Align::Start,
            Align::Center => block::Align::Center,
            Align::Right => block::Align::End,
            Align::Justify => block::Align::Justify,
        };
        let heading = matches!(paragraph.kind, Kind::Heading(_));
        // a header cell is sent bold (`th`), so it is drawn bold
        let strong = heading || matches!(paragraph.kind, Kind::Cell { header: true, .. });
        let mask = ghost.is_some_and(|ghost| ghost.mask);
        let cell_bg = paragraph.kind.cell_look().and_then(|l| l.bg);
        let paper = style.paper;
        let (ink, link) = if mask {
            ([0; 3], [0; 3])
        } else {
            (
                shown_ink(None, cell_bg, style.colors.text, paper).unwrap_or(style.colors.text),
                shown_ink(None, cell_bg, style.link, paper).unwrap_or(style.link),
            )
        };
        let mut base = BlockStyle::new(self.row_size(style, index), ink, link)
            .line_height(if heading { 1.3 } else { super::composer::BODY_LINE })
            .align(align);
        if self.in_code(index) { base = base.mono().line_height(1.45); }
        let mut spans = Vec::new();
        let mut stamp = DefaultHasher::new();
        paper.hash(&mut stamp);
        for b in index..=end {
            self.projected.revisions[b].hash(&mut stamp);
            let mut at = self.projected.starts[b] - range.start;
            for run in &self.editor.doc.blocks[b].runs {
                let next = at + run.text.len();
                let m = &run.marks;
                if strong || !m.is_plain() {
                    let mut style = RunStyle::default();
                    if strong || m.bold {
                        style = style.bold();
                    }
                    if m.italic {
                        style = style.italic();
                    }
                    if m.underline {
                        style = style.underline();
                    }
                    if m.strike {
                        style = style.strike();
                    }
                    if m.code {
                        style = style.mono();
                    }
                    if let Some(size) = m.size {
                        style = style.size(f32::from(size));
                    }
                    if m.link.is_some() {
                        style = style.link(1).ink(Ink::Link);
                    }
                    let highlight = m.highlight.as_deref().and_then(rgb);
                    let under = highlight.or(cell_bg);
                    let plain = if m.link.is_some() { link } else { ink };
                    if let Some(color) = shown_ink(m.color.as_deref().and_then(rgb), under, plain, paper) {
                        style = style.ink(Ink::Rgb(color));
                    }
                    if let Some(highlight) = highlight {
                        style = style.highlight(highlight);
                    }
                    if mask { style = style.ink(Ink::Rgb([0; 3])); }
                    if let Some(ghost) = ghost {
                        if at < ghost.at { spans.push(Span::new(at..next.min(ghost.at), style)); }
                        if next > ghost.at {
                            let n = ghost.text.len();
                            spans.push(Span::new(at.max(ghost.at) + n..next + n, style));
                        }
                    } else {
                        spans.push(Span::new(at..next, style));
                    }
                }
                at = next;
            }
        }
        let width = self.row_width(style, index);
        if let Some(ghost) = ghost {
            let mut full = self.projected.text[range.clone()].to_string();
            full.insert_str(ghost.at, ghost.text);
            let color = if ghost.mask { [255; 3] } else { style.colors.placeholder };
            let paint = RunStyle::default().ink(Ink::Rgb(color));
            spans.push(Span::new(ghost.at..ghost.at + ghost.text.len(), paint));
            spans.sort_by_key(|span| span.range.start);
            (ghost.at, ghost.text, ghost.mask, color).hash(&mut stamp);
            let text = BlockText::new(&full, base).spans(&spans);
            let slot = if ghost.mask { 1 << 42 } else { 1 << 41 };
            let layout = self.layouts.layout(gfx, slot + index as u64, stamp.finish(), width, style.area.scale, &text);
            return (layout, range);
        }
        let text = BlockText::new(&self.projected.text[range.clone()], base).spans(&spans);
        let layout = if let Some(comp) = comp {
            self.layouts.compose(gfx, index as u64, stamp.finish(), width, style.area.scale, &text, comp)
        } else {
            self.layouts.layout(gfx, index as u64, stamp.finish(), width, style.area.scale, &text)
        };
        (layout, range)
    }

    /// The quote's own text, drawn in its row: the open quote as `> ` lines (a forward's as
    /// it is), the folded one as an empty line for the pill. The row itself has no text, so
    /// the caret and edits treat the quote as one block.
    fn quote_layout(&mut self, gfx: &mut Gfx, style: Style, index: usize, ink: Rgb) -> Option<Rc<RichBlock>> {
        const SHOWN: usize = 256 * 1024;
        let Kind::Quoted { text, open, cite, .. } = &self.editor.doc.blocks[index].kind else { return None; };
        let mut shown = if *cite && *open {
            crate::rte::quote::reply_lines(&clean(text)).collect::<Vec<_>>().join("\n")
        } else if *cite { String::new() } else { clean(text) };
        if shown.len() > SHOWN {
            let mut at = SHOWN;
            while !shown.is_char_boundary(at) { at -= 1; }
            shown.truncate(at);
            shown.push_str("\n…");
        }
        let base = BlockStyle::new(style.area.size, ink, style.link).line_height(super::composer::BODY_LINE);
        let width = (style.area.rect.w - 8.0 - QUOTE_INSET).max(1.0);
        let mut stamp = DefaultHasher::new();
        (self.projected.revisions[index], ink).hash(&mut stamp);
        let text = BlockText::new(&shown, base);
        Some(self.layouts.layout(gfx, (1 << 40) + index as u64, stamp.finish(), width, style.area.scale, &text))
    }

    fn row_height(&mut self, gfx: &mut Gfx, style: Style, index: usize) -> f32 {
        if let Kind::Image(image) = &self.editor.doc.blocks[index].kind {
            return image_preview_size(&self.image_with_bytes(image), style.area.rect.w).1 + self.image_row_spacing(image);
        }
        let ink = style.colors.placeholder;
        match self.quote_layout(gfx, style, index, ink) {
            Some(quote) => quote.height(),
            None => self.layout_row(gfx, style, index).0.height() + 2.0 * self.row_pad_y(index),
        }
    }

    fn height(&self, style: Style, i: usize) -> f32 {
        self.heights[i].unwrap_or_else(|| {
            if let Kind::Image(image) = &self.editor.doc.blocks[i].kind {
                return fitted_image_size(image, (3, 1), style.area.rect.w).1 + self.image_row_spacing(image);
            }
            let text = &self.projected.text[self.projected.range(i)];
            let size = self.row_size(style, i);
            let chars_per_line = (self.row_width(style, i) / (size * 0.55)).max(1.0);
            let lines =
                text.split('\n').map(|line| (line.len() as f32 / chars_per_line).ceil().max(1.0)).sum::<f32>();
            lines * size * super::composer::BODY_LINE + 2.0 * self.row_pad_y(i)
        })
    }

    fn image_row_spacing(&self, image: &ImageData) -> f32 {
        8.0 + if self.image_failure(image).is_some() { 22.0 } else { 0.0 }
    }

    fn update_tops(&mut self, style: Style, composition: Option<(usize, usize, f32)>) {
        let mut tops = std::mem::take(&mut self.tops);
        tops.clear();
        tops.push(0.0);
        let mut y = 0.0;
        for i in 0..self.heights.len() {
            // the cells of a table row share their top; the row is as tall as its tallest cell
            if let Some(cell) = self.cell(i) {
                if i == cell.last {
                    // a cell being composed in (an input method's text) is as tall as it is now
                    let height = |j| match composition { Some((start, _, h)) if j == start => h, _ => self.height(style, j) };
                    y += (cell.first..=cell.last).map(height).fold(0.0, f32::max);
                }
                tops.push(y);
                continue;
            }
            y += match composition {
                Some((start, _, h)) if i == start => h,
                Some((start, end, _)) if i > start && i <= end => 0.0,
                _ => self.height(style, i),
            };
            tops.push(y);
        }
        self.tops = tops;
    }

    /// The block at height `y`; in a table row, the row's first cell.
    fn row_at(&self, y: f32) -> usize {
        let index = self.tops[1..].partition_point(|&bottom| bottom <= y).min(self.heights.len() - 1);
        self.cell(index).map_or(index, |cell| cell.first)
    }

    /// The bottom of block `index`'s row (a table row's, for a cell).
    fn row_bottom(&self, index: usize) -> f32 {
        self.tops[self.cell(index).map_or(index, |cell| cell.last) + 1]
    }

    fn content_height(&self) -> f32 {
        self.tops.last().copied().unwrap_or_default()
    }

    fn scroll_to(&mut self, y: f32, area: Rect) {
        self.scroll = y.clamp(0.0, (self.content_height() - area.h).max(0.0));
    }

    fn caret(&self) -> (usize, Caret) {
        if let Some(comp) = self.ime.composition() {
            return (comp.block as usize, Caret::at(comp.replace.start));
        }
        let pos = self.editor.sel.focus;
        (pos.b, position(pos.o, self.affinity))
    }

    fn reveal_line(&mut self, index: usize, line: Rect, area: Rect) {
        let top = self.tops[index] + self.row_pad_y(index) + line.y;
        if top < self.scroll {
            self.scroll = top;
        } else if top + line.h > self.scroll + area.h {
            self.scroll = top + line.h - area.h;
        }
    }

    fn prepare(&mut self, gfx: &mut Gfx, style: Style) {
        let area = style.area.rect;
        let key = (area.w, style.area.size, style.area.scale);
        if self.geometry != Some(key) {
            self.geometry = Some(key);
            self.heights.fill(None);
            self.reveal = true;
        }
        let composition = self.composition_rows().map(|(start, end)| {
            let height = self.layout_row(gfx, style, start).0.height() + 2.0 * self.row_pad_y(start);
            (start, end, height)
        });
        let (index, caret) = self.caret();
        let caret_layout = self.layout_row(gfx, style, index).0;
        if composition.is_none() {
            self.heights[index] = Some(self.row_height(gfx, style, index));
        }
        self.update_tops(style, composition);
        let line = caret_layout.caret_line_box(caret);
        let reveal = std::mem::take(&mut self.reveal);
        if reveal {
            self.reveal_line(index, line, area);
        }
        self.scroll_to(self.scroll, area);
        let first = self.row_at(self.scroll);
        let mut y = self.tops[first];
        for i in first..self.heights.len() {
            if y >= self.scroll + area.h {
                break;
            }
            match composition {
                Some((start, _, h)) if i == start => y += h,
                Some((start, end, _)) if i > start && i <= end => {}
                _ => {
                    let h = self.row_height(gfx, style, i);
                    self.heights[i] = Some(h);
                    if self.cell(i).is_none_or(|cell| i == cell.last) { y += h; }
                }
            }
        }
        self.update_tops(style, composition);
        if reveal {
            self.reveal_line(index, line, area);
        }
        self.scroll_to(self.scroll, area);
    }

    pub(super) fn draw(
        &mut self,
        p: &mut Painter,
        area: Area,
        palette: &Palette,
        hc: bool,
        focused: bool,
        on: bool,
        hot: bool,
        find: &[Range<usize>],
    ) -> Frame {
        let style = Style { area, colors: AreaColors::from_palette(palette), link: palette.accent, paper: palette.page };
        self.style = Some(style);
        self.prepare(p.gfx, style);
        let view = area.rect;
        let clip = p.clip(view);
        let selected = self.selection();
        let (index, caret) = self.caret();
        let active = self.layout_row(p.gfx, style, index).0;
        let y = view.y + self.tops[index] + self.row_pad_y(index) - self.scroll;
        let active_x = view.x + self.row_left(style, index, &active);
        let rect = translate(active.caret_rect(caret), active_x, y);
        let candidate = ime::candidate_area(active.ime_area().map_or(rect, |r| translate(r, active_x, y)), view);
        let mut rows = Vec::new();
        let mut images = Vec::new();
        let mut table_borders: Vec<(Rect, Rgb, u8)> = Vec::new();
        let (selection_pal, hc) = super::selection::palette(palette, hc);
        let colors = BlockColors::from_palette(palette).high_contrast(&selection_pal, hc);
        let hidden = self.composition_rows();
        // A vertical merge can start above the visible row.
        let first = self.row_at(self.scroll);
        let start = self.cell(first).and_then(|row| (row.first..=row.last)
            .filter_map(|j| self.cell(j).map(|c| c.owner)).min()).unwrap_or(first);
        for i in start..self.heights.len() {
            let y = view.y + self.tops[i] - self.scroll;
            if y >= view.bottom() {
                break;
            }
            // every cell keeps its borders, also one whose text an input method is composing over
            if let Some(cell) = self.cell(i) {
                if cell.owner != i || self.row_bottom(cell.bottom) <= self.scroll { continue; }
                let (left, width) = self.column(style, cell);
                let row_h = self.row_bottom(cell.bottom) - self.tops[i];
                let rx = view.x + left;
                let look = self.editor.doc.blocks[i].kind.cell_look();
                let cell_bg = look.and_then(|l| l.bg);
                let fill = cell_bg.unwrap_or_else(|| {
                    if cell.header { mdshared_ui::gfx::mix(palette.page, palette.text, 0.05) } else { palette.page }
                });
                if let Some(borders) = look.and_then(|l| l.borders) {
                    if cell_bg.is_some() || cell.header {
                        p.fill(Rect::new(rx, y, width, row_h), fill);
                    }
                    // Queue faint guides (priority 0) and explicit borders (1..=3) so adjacent fills
                    // do not cover shared seams and real/thicker sides always draw over guides.
                    cell_border_edges(rx, y, width, row_h, borders, cell_bg, palette, &mut table_borders);
                } else {
                    let rect = Rect::new(rx, y, width + 1.0, row_h + 1.0);
                    p.frame(rect, CELL_RADIUS, fill, palette.line);
                }
            }
            if hidden.is_some_and(|(start, end)| i > start && i <= end) {
                continue;
            }
            let (layout, range) = self.layout_row(p.gfx, style, i);
            // a cell's text, its find and spelling marks stay inside the cell
            let cell_rect = self.cell(i).map(|cell| {
                let (left, width) = self.column(style, cell);
                Rect::new(view.x + left + 1.0, y, (width - 1.0).max(0.0), self.row_bottom(cell.bottom) - self.tops[i])
            });
            let cell_clip = cell_rect.map(|rect| p.clip(rect));
            let y = y + self.row_pad_y(i);
            let x = view.x + self.row_left(style, i, &layout);
            let gutter = self.row_gutter(style, i);
            let rtl = layout.base_rtl();
            let edge = if rtl { view.right() - 8.0 - gutter } else { x };
            match self.editor.doc.blocks[i].kind {
                Kind::Bullet | Kind::Ordered => {
                    let label = if self.editor.doc.blocks[i].kind == Kind::Ordered {
                        format!("{}.", self.editor.doc.ordinal(i))
                    } else {
                        "•".into()
                    };
                    let marker = layout.caret_line_box(Caret::at(0));
                    let mx = if rtl { edge + 2.0 } else { edge - 28.0 };
                    p.text_center(area.face, area.size, Rect::new(mx, y + marker.y, 26.0, marker.h), &label, palette.muted);
                }
                Kind::Quote => {
                    let bx = if rtl { edge + 7.0 } else { edge - 10.0 };
                    p.fill(Rect::new(bx, y, 2.0, layout.height()), palette.muted);
                }
                Kind::Code => {
                    let rect = Rect::new(view.x, y - CODE_PAD_Y, (view.w - 8.0).min(CONTENT_MAX),
                        layout.height() + 2.0 * CODE_PAD_Y - 3.0);
                    let fill = mdshared_ui::gfx::mix(palette.page, palette.text, 0.05);
                    p.frame(rect, super::tokens::RADIUS_CARD, fill, palette.line);
                }
                _ => {}
            }
            if !self.composing() {
                let first = find.partition_point(|r| r.end <= range.start);
                let last = find.partition_point(|r| r.start < range.end).max(first);
                let ranges: Vec<_> = find[first..last].iter().map(|r| local(r, &range)).collect();
                for (j, rects) in layout.range_rects(&ranges).into_iter().enumerate() {
                    let ink =
                        if find[first + j] == selected { style.colors.found_current } else { style.colors.found };
                    for r in rects {
                        p.fill(translate(r.rect, x, y), ink);
                    }
                }
            }
            let selection = [local(&selected, &range)];
            let selected = if self.composing() || selection[0].is_empty() { &[][..] } else { &selection[..] };
            if self.text().is_empty() && !self.composing() {
                p.text(
                    area.face,
                    area.size,
                    view.x,
                    y + layout.height() / 2.0,
                    "Write your message",
                    style.colors.placeholder,
                    view.w,
                );
            }
            if let Some(quote) = self.quote_layout(p.gfx, style, i, palette.muted) {
                let all = self.editor.sel.start() <= Pos::new(i, 0) && self.editor.sel.end() >= Pos::new(i + 1, 0);
                if all && !self.editor.sel.is_collapsed() {
                    p.fill(Rect::new(view.x, y, view.w - 8.0, quote.height()), palette.hover);
                }
                if quote.text_len() > 0 {
                    p.fill(Rect::new(view.x + 2.0, y, 2.0, quote.height()), palette.line);
                    block::draw(p, &quote, view.x + QUOTE_INSET, y, &colors, &[], None);
                }
            }
            if let Kind::Image(image) = &self.editor.doc.blocks[i].kind {
                let image = self.image_with_bytes(image);
                let (w, h) = image_preview_size(&image, view.w);
                let failed = self.image_failure(&image).is_some();
                let rect = Rect::new(x, y + if failed { 24.0 } else { 2.0 }, w, h);
                images.push((i, rect, ImageSize::from_width(image.width)));
                let all = self.editor.sel.start() <= Pos::new(i, 0) && self.editor.sel.end() >= Pos::new(i + 1, 0);
                let radius = super::tokens::RADIUS_SM;
                if all { p.rbox(rect.inset(-1.0), radius, palette.accent); }
                if failed {
                    p.icon(super::icons::IMAGE, 14.0, x + 7.0, y + 11.0, palette.danger);
                    let label = format!("Upload failed · {}", image.name);
                    p.text(area.face, super::tokens::TEXT_SMALL, x + 20.0, y + 11.0, &label, palette.danger, view.w - 28.0);
                }
                if let Some(pixels) = crate::rte::image_pixels(&image) {
                    p.image(pixels.as_raw(), pixels.width(), pixels.height(), rect, radius, 1.0);
                } else {
                    p.rbox(rect, radius, palette.hover);
                    p.icon(super::icons::IMAGE, 16.0, rect.cx(), rect.cy(), palette.muted);
                }
            }
            block::draw(p, &layout, x, y, &colors, selected, (focused && i == index).then_some((caret, on)));
            if let Some(clip) = cell_clip { p.restore(clip); }
            rows.push(Row { range, x, y, layout, clip: cell_rect.map(|r| (r.x, r.right())) });
        }
        if !table_borders.is_empty() {
            table_borders.sort_by_key(|(_, _, w)| *w);
            for (rect, color, _) in table_borders { p.fill(rect, color); }
        }
        let pill_y = match self.quote_index() {
            Some(q) => {
                let top = view.y + self.tops[q] - self.scroll;
                if matches!(self.editor.doc.blocks[q].kind, Kind::Quoted { open: false, .. }) { top } else { view.y + self.tops[q + 1] - self.scroll }
            }
            None => view.y + self.content_height() - self.scroll,
        };
        if let Some((track, thumb)) = self.bars(view) {
            mdshared_ui::scroll::draw_scrollbar(p, palette, track, thumb, hot || self.drag.is_some());
        }
        p.restore(clip);
        Frame { rows, images, caret: rect, candidate, pill_y }
    }

    fn bars(&self, view: Rect) -> Option<(Rect, Rect)> {
        mdshared_ui::scroll::scrollbar(view, self.content_height(), view.h, self.scroll)
    }

    pub(super) fn draw_ghost(&mut self, p: &mut Painter, frame: &Frame, shown: &str, palette: &Palette) -> bool {
        let Some(style) = self.style else { return false; };
        let (index, caret) = self.caret();
        let text = &self.projected.text[self.projected.range(index)];
        if caret.offset != text.len() && !text[caret.offset..].starts_with('\n') { return false; }
        let ghost = GhostInsertion { at: caret.offset, text: shown, mask: true };
        let (layout, _) = self.layout_row_with_ghost(p.gfx, style, index, Some(ghost));
        let view = style.area.rect;
        let x = view.x + self.row_left(style, index, &layout);
        let y = view.y + self.tops[index] + self.row_pad_y(index) - self.scroll;
        let ranges: Vec<_> = shown.char_indices().filter(|(_, ch)| !ch.is_whitespace()).map(|(at, ch)| {
            let start = caret.offset + at;
            start..start + ch.len_utf8()
        }).collect();
        let mut pieces = layout.range_rects(&ranges).into_iter().flatten().map(|part| translate(part.rect, x, y));
        let Some(first) = pieces.next() else { return false; };
        let bounds = pieces.fold(first, |r, s| {
            let (left, top) = (r.x.min(s.x), r.y.min(s.y));
            Rect::new(left, top, r.right().max(s.right()) - left, r.bottom().max(s.bottom()) - top)
        });
        let Some(ink) = ghost_ink_bounds(p, &layout, x, y, view, bounds, self.row_size(style, index)) else { return false; };
        let (layout, _) = self.layout_row_with_ghost(p.gfx, style, index, Some(GhostInsertion { mask: false, ..ghost }));
        let colors = BlockColors::from_palette(palette);
        let viewport_clip = p.clip(view);
        let mut painted = false;
        for line in layout.range_rects(&[caret.offset..caret.offset + shown.len()]).into_iter().flatten() {
            let rect = translate(line.rect, x, y);
            let (mut left, mut right) = (rect.x.max(ink.x), rect.right().min(ink.right()));
            let (top, bottom) = (rect.y.max(ink.y), rect.bottom().min(ink.bottom()));
            if rect.y < frame.caret.bottom() && rect.bottom() > frame.caret.y {
                if layout.base_rtl() { right = right.min(frame.caret.x); }
                else { left = left.max(frame.caret.x); }
            }
            if right <= left || bottom <= top { continue; }
            let clip = p.clip(Rect::new(left, top, right - left, bottom - top));
            block::draw(p, &layout, x, y, &colors, &[], None);
            p.restore(clip);
            painted = true;
        }
        p.restore(viewport_clip);
        painted
    }

    fn hit(&mut self, gfx: &mut Gfx, style: Style, x: f32, y: f32) -> (usize, Rc<RichBlock>, Caret) {
        self.prepare(gfx, style);
        let view = style.area.rect;
        let dy = y.clamp(view.y, view.bottom()) - view.y + self.scroll;
        let index = self.cell_at_x(style, self.row_at(dy), x - view.x);
        let block = self.layout_row(gfx, style, index).0;
        let at = block.hit_test(x - view.x - self.row_left(style, index, &block), dy - self.tops[index] - self.row_pad_y(index));
        (index, block, at)
    }

    pub(super) fn secondary_press(&mut self, gfx: &mut Gfx, area: Area, (x, y): (f32, f32)) -> Option<usize> {
        let style = Style { area, ..self.style? };
        let (i, _, at) = self.hit(gfx, style, x, y);
        let point = self.projected.offset(Pos::new(i, at.offset));
        let selection = self.selection();
        if selection.is_empty() || !(selection.start..=selection.end).contains(&point) {
            self.move_to(i, at, false, None);
        }
        Some(point)
    }

    fn move_to(&mut self, index: usize, at: Caret, extend: bool, goal: Option<f32>) {
        let pos = Pos::new(index, at.offset.min(self.editor.doc.blocks[index].len()));
        let anchor = if extend { self.editor.sel.anchor } else { pos };
        self.editor.select(anchor, pos);
        self.editor.goal_x = goal;
        self.affinity = at.affinity;
        self.reveal = true;
    }

    fn neighbor(&self, index: usize, step: Step) -> Option<(usize, Caret)> {
        match step {
            Step::To(caret) => Some((index, caret)),
            Step::Before if index > 0 => {
                Some((index - 1, position(self.editor.doc.blocks[index - 1].len(), Affinity::Upstream)))
            }
            Step::After if index + 1 < self.editor.doc.blocks.len() => Some((index + 1, Caret::at(0))),
            _ => None,
        }
    }

    fn navigate(&mut self, gfx: &mut Gfx, style: Style, name: &KeyName, ctrl: bool, shift: bool) -> Outcome {
        let (index, caret) = self.caret();
        let layout = self.layout_row(gfx, style, index).0;
        let mut goal = None;
        let target = match name {
            KeyName::Left | KeyName::Right => {
                let forward = (*name == KeyName::Right) != layout.base_rtl();
                if !shift && !self.editor.sel.is_collapsed() {
                    let edge = if forward { self.editor.sel.end() } else { self.editor.sel.start() };
                    Some((edge.b, Caret::at(edge.o)))
                } else {
                    let step = match (ctrl, forward, name) {
                        (true, true, _) => layout.word_after(caret.offset),
                        (true, false, _) => layout.word_before(caret.offset),
                        (_, _, KeyName::Left) => layout.left(caret),
                        _ => layout.right(caret),
                    };
                    self.neighbor(index, step)
                }
            }
            KeyName::Home if ctrl => Some((0, Caret::at(0))),
            KeyName::End if ctrl => {
                let end = self.editor.doc.end();
                Some((end.b, position(end.o, Affinity::Upstream)))
            }
            KeyName::Home => Some((index, layout.line_start(caret))),
            KeyName::End => Some((index, layout.line_end(caret))),
            KeyName::Up | KeyName::Down => {
                let left = self.row_left(style, index, &layout);
                let x = self.editor.goal_x.unwrap_or_else(|| left + layout.caret_rect(caret).x);
                goal = Some(x);
                let down = *name == KeyName::Down;
                let step = if down { layout.line_down(caret, x - left) } else { layout.line_up(caret, x - left) };
                // out of a table cell goes to the row above or below, not the cell beside it
                let (step, from) = match (step, self.cell(index)) {
                    (Step::After, Some(cell)) => (Step::After, cell.last),
                    (Step::Before, Some(cell)) => (Step::Before, cell.first),
                    (step, _) => (step, index),
                };
                self.neighbor(from, step).map(|(other, at)| {
                    if other == index {
                        (index, at)
                    } else {
                        let other = self.cell_at_x(style, other, x);
                        let next = self.layout_row(gfx, style, other).0;
                        let line = if down { 0 } else { next.lines().len().saturating_sub(1) };
                        (other, next.caret_on_line(line, x - self.row_left(style, other, &next)))
                    }
                })
            }
            KeyName::PageUp | KeyName::PageDown => {
                self.prepare(gfx, style);
                let x = self.row_left(style, index, &layout) + layout.caret_rect(caret).x;
                goal = Some(x);
                let y = self.tops[index] + self.row_pad_y(index) + layout.caret_rect(caret).y;
                let dy = if *name == KeyName::PageUp { -style.area.rect.h } else { style.area.rect.h };
                let y = (y + dy).clamp(0.0, self.content_height());
                // in a table row, the cell in the caret's column
                let other = self.cell_at_x(style, self.row_at(y), x);
                let layout = self.layout_row(gfx, style, other).0;
                let hit = layout.hit_test(x - self.row_left(style, other, &layout), y - self.tops[other] - self.row_pad_y(other));
                Some((other, hit))
            }
            _ => None,
        };
        if let Some((index, caret)) = target {
            self.move_to(index, caret, shift, goal);
        }
        Outcome::Redraw
    }

    fn delete(&mut self, gfx: &mut Gfx, style: Style, backward: bool, word: bool) -> bool {
        let mut range = self.selection();
        if range.is_empty() {
            let (index, at) = self.caret();
            let kind = &self.editor.doc.blocks[index].kind;
            if kind.is_atomic() && !backward {
                return self.edit(self.projected.starts[index]..self.projected.starts[index + 1], "", EditKind::Other, true);
            }
            if backward && at.offset == 0 && (kind.is_list() || matches!(kind, Kind::Heading(_) | Kind::Quote)) {
                self.editor.backspace(word);
                self.changed();
                return true;
            }
            let block = self.layout_row(gfx, style, index).0;
            let step = match (backward, word) {
                (true, true) => block.word_before(at.offset),
                (false, true) => block.word_after(at.offset),
                (true, false) if at.offset == 0 => Step::Before,
                (false, false) if at.offset == block.text_len() => Step::After,
                (true, false) => Step::To(Caret::at(block.grapheme_before(at.offset))),
                (false, false) => Step::To(Caret::at(block.grapheme_after(at.offset))),
            };
            let Some((i, edge)) = self.neighbor(index, step) else {
                return false;
            };
            // a table cell's edge: nothing is joined across it (no step to undo, nothing changed)
            if i != index && (self.editor.doc.blocks[index].kind.is_cell() || self.editor.doc.blocks[i].kind.is_cell()) {
                return false;
            }
            let offset = self.projected.offset(Pos::new(i, edge.offset));
            if backward {
                range.start = offset;
            } else {
                range.end = offset;
            }
        }
        self.edit(range, "", EditKind::Delete, true)
    }

    pub(super) fn menu(&mut self, action: MenuAction) -> Outcome {
        match action {
            MenuAction::Undo | MenuAction::Redo => {
                let changed = if action == MenuAction::Undo { self.editor.undo() } else { self.editor.redo() };
                if changed {
                    self.changed();
                    self.pasted_image |= self.has_image(None, true);
                }
                edit_outcome(changed)
            }
            MenuAction::SelectAll => {
                self.select(0..self.text().len());
                Outcome::Redraw
            }
            MenuAction::Copy | MenuAction::Cut => {
                let range = self.selection();
                if self.editor.selected_blocks().iter().any(|b| matches!(&b.kind, Kind::Image(i) if self.image_with_bytes(i).bytes.is_none())) {
                    self.clipboard_image_unavailable = true;
                    return Outcome::Redraw;
                }
                let Some(selection) = self.clipboard_selection() else { return Outcome::Taken; };
                if !selection.publish() {
                    return Outcome::Taken;
                }
                edit_outcome(action == MenuAction::Cut && self.replace(range, ""))
            }
            MenuAction::Paste => self.paste_clipboard(crate::compose::plain_text_only()),
        }
    }

    fn clipboard_selection(&self) -> Option<ClipboardSelection> {
        use base64::Engine;
        let range = self.selection();
        if range.is_empty() { return None; }
        let selected = self.editor.selected_blocks();
        let mut only = selected.iter().filter(|block| block.kind.is_atomic() || !block.is_empty());
        let image = only.next().and_then(|block| match &block.kind {
            Kind::Image(image) if only.next().is_none() => Some(self.image_with_bytes(image).into_owned()),
            _ => None,
        });
        let atomic = selected.iter().any(|block| block.kind.is_atomic());
        let blocks = selected.into_iter().map(|block| match &block.kind {
            Kind::Quoted { text, .. } => Block::para(text),
            Kind::Image(image) => {
                let image = self.image_with_bytes(image);
                let Some(bytes) = image.bytes.as_ref() else { return Block::para(&image.alt); };
                let src = format!("data:{};base64,{}", image.mime, base64::engine::general_purpose::STANDARD.encode(bytes.as_slice()));
                Block::new(Kind::Image(ImageData { src, cid: None, ..image.into_owned() }))
            }
            _ => block,
        }).collect();
        let (doc, cells) = copied_cells(Doc { blocks });
        let plain = if cells { tab_text(&doc) } else if atomic { crate::rte::html::to_text(&doc) } else { self.text()[range].to_string() };
        // A clipboard-only marker distinguishes our narrow grids from layout
        // tables on web pages. It never enters a saved or sent message.
        let mut html = crate::rte::html::export(&doc);
        if cells { html = html.replace("<table ", "<table data-mdmail-grid=1 "); }
        Some(ClipboardSelection { html, plain, image })
    }

    pub(super) fn paste_clipboard(&mut self, plain: bool) -> Outcome {
        #[cfg(windows)]
        if !clipboard_can_paste(crate::platform::clipboard_formats(), plain) { return Outcome::Taken; }
        with_clipboard(|clipboard| {
            if !plain {
                if self.editor.focus_block().kind == Kind::Code {
                    if let Ok(text) = clipboard.get_text() {
                        if !text.is_empty() { return self.paste_plain(&text); }
                    }
                }
                let html = read_clipboard_html(clipboard);
                if let ClipboardHtml::Ready(ref html) = html {
                    if self.paste_html(html) { return Outcome::Edited; }
                }
                // no HTML: a spreadsheet's tab-separated cells still paste as a table
                if matches!(html, ClipboardHtml::None) {
                    if let Some(table) = clipboard.get_text().ok().as_deref().and_then(tsv_table) {
                        return edit_outcome(self.insert_pasted(table, false));
                    }
                }
                if let Ok(image) = clipboard.get_image() {
                    if self.paste_image(image) { return Outcome::Edited; }
                }
                if let Ok(text) = clipboard.get_text() { return self.paste_plain(&text); }
                if self.oversized_paste || matches!(html, ClipboardHtml::Oversized) {
                    self.oversized_paste = true;
                    return Outcome::Redraw;
                }
                return Outcome::Taken;
            }
            clipboard.get_text().ok().map_or(Outcome::Taken, |text| self.paste_plain(&text))
        }).unwrap_or(Outcome::Taken)
    }

    /// The probes' paste: `raw` is what "HTML Format" holds (a saved copy from Word, Excel or a
    /// browser), taken the way `paste_clipboard` takes it, without touching the clipboard.
    pub(super) fn paste_clipboard_bytes(&mut self, raw: &[u8]) -> &'static str {
        match classify_cf_html(raw) {
            ClipboardHtml::Ready(html) => if self.paste_html(&html) { "pasted" } else { "nothing to paste" },
            ClipboardHtml::None => "no HTML",
            ClipboardHtml::Oversized => "too large",
        }
    }

    /// The probes' copy: the HTML a copy of the selection puts on the clipboard.
    pub(super) fn copied_html(&self) -> Option<String> { self.clipboard_selection().map(|copy| copy.html) }

    pub(super) fn paste_html(&mut self, html: &str) -> bool {
        let (blocks, has_image) = clipboard_blocks(html);
        if paste_bytes(&blocks) > mdshared_ui::textarea::MAX_PASTE_BYTES {
            self.oversized_paste = true;
            return false;
        }
        if !has_image && blocks.iter().all(|b| b.is_empty() && !b.kind.is_cell()) { return false; }
        if !has_image && self.editor.focus_block().kind == Kind::Code {
            let text = blocks.iter().map(Block::text).collect::<Vec<_>>().join("\n");
            return self.paste_plain(&text) == Outcome::Edited;
        }
        if has_image {
            let mut content = blocks.iter().filter(|b| b.kind.is_atomic() || !b.is_empty());
            if let Some(Block { kind: Kind::Image(image), .. }) = content.next() {
                if content.next().is_none() {
                    let image = image.clone();
                    self.pasted_image = self.apply_format(|editor| editor.insert_image(image));
                    return self.pasted_image;
                }
            }
        }
        self.insert_pasted(blocks, has_image)
    }

    /// Pasted blocks at the caret. A table goes in whole; inside a table cell its text does.
    fn insert_pasted(&mut self, blocks: Vec<Block>, has_image: bool) -> bool {
        let structure = blocks.first().is_some_and(|b| b.kind != Kind::Para || b.align != Align::Left);
        let changed = self.apply_format(|editor| {
            if structure {
                editor.insert_template_blocks(blocks);
            } else {
                editor.insert_blocks(blocks);
            }
        });
        self.pasted_image |= changed && has_image;
        changed
    }

    fn paste_image(&mut self, image: arboard::ImageData<'_>) -> bool {
        let Some(image) = crate::rte::clipboard_image(image) else { return false; };
        self.pasted_image = self.apply_format(|editor| editor.insert_image(image));
        self.pasted_image
    }

    pub(super) fn take_pasted_image(&mut self) -> bool { std::mem::take(&mut self.pasted_image) }


    pub(super) fn take_oversized_paste(&mut self) -> bool {
        std::mem::take(&mut self.oversized_paste)
    }

    pub(super) fn take_clipboard_image_unavailable(&mut self) -> bool {
        std::mem::take(&mut self.clipboard_image_unavailable)
    }

    pub(super) fn paste_plain(&mut self, text: &str) -> Outcome {
        if text.len() > mdshared_ui::textarea::MAX_PASTE_BYTES {
            self.oversized_paste = true;
            return Outcome::Redraw;
        }
        edit_outcome(self.edit(self.selection(), text, EditKind::Other, false))
    }

    /// Tab and Shift+Tab in a table: the next or previous cell, its text selected. Tab in the
    /// last cell adds a row and goes to its first cell; Shift+Tab in the first stays.
    fn tab_cell(&mut self, back: bool) -> Outcome {
        let index = self.editor.sel.focus.b;
        let Some(range) = self.editor.doc.table_range(index) else { return Outcome::Unused; };
        let next = if back {
            if index == range.start { return Outcome::Taken; }
            index - 1
        } else if index + 1 < range.end {
            index + 1
        } else {
            if !self.apply_format(|editor| { editor.table_op("row-below"); }) { return Outcome::Taken; }
            let first = self.cell(self.editor.sel.focus.b).map_or(self.editor.sel.focus.b, |cell| cell.first);
            self.editor.select(Pos::new(first, 0), Pos::new(first, 0));
            return Outcome::Edited;
        };
        let len = self.editor.doc.blocks[next].len();
        self.editor.select(Pos::new(next, 0), Pos::new(next, len));
        self.editor.goal_x = None;
        self.affinity = Affinity::Downstream;
        self.reveal = true;
        Outcome::Redraw
    }

    fn key(&mut self, gfx: &mut Gfx, style: Style, key: &KeyPress) -> Outcome {
        use KeyName::*;
        let mods = key.mods;
        if paste_plain_shortcut(key) { return self.paste_clipboard(true); }
        if let Some(action) = editing_shortcut(key) {
            return self.menu(action);
        }
        if mods.ctrl && !mods.alt {
            if let Some(Char(ch)) = key.name {
                if !mods.shift && ch.eq_ignore_ascii_case(&'f') {
                    return Outcome::Find;
                }
            }
        }
        match key.name.as_ref() {
            Some(name @ (Left | Right | Up | Down | Home | End | PageUp | PageDown)) if !mods.alt => {
                self.navigate(gfx, style, name, mods.ctrl, mods.shift)
            }
            Some(Backspace | Delete) if !mods.alt => {
                edit_outcome(self.delete(gfx, style, key.name == Some(Backspace), mods.ctrl))
            }
            Some(Enter) if !mods.ctrl && !mods.alt => {
                self.editor.enter(mods.shift);
                self.changed();
                Outcome::Edited
            }
            Some(Tab) if !mods.ctrl && !mods.control && !mods.alt && self.cell(self.editor.sel.focus.b).is_some() => {
                self.tab_cell(mods.shift)
            }
            Some(Tab) if !mods.ctrl && !mods.control && !mods.alt && !mods.shift
                && self.editor.focus_block().kind == Kind::Code =>
            {
                edit_outcome(self.edit(self.selection(), "    ", EditKind::Typing, false))
            }
            _ if types_text(mods) => key
                .text
                .as_deref()
                .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
                .map_or(Outcome::Unused, |text| {
                    let kind = if self.editor.sel.is_collapsed() { EditKind::Typing } else { EditKind::Other };
                    edit_outcome(self.edit(self.selection(), text, kind, false))
                }),
            _ => Outcome::Unused,
        }
    }

    fn start_selection(&mut self, index: usize, row: &RichBlock, at: Caret, extend: bool, clicks: u32) {
        self.move_to(index, at, extend, None);
        self.drag = match (extend, clicks) {
            (false, 2..) => {
                let unit = if clicks == 2 { SelectionUnit::Word } else { SelectionUnit::Paragraph };
                let origin = unit.range(index, row, at);
                self.editor.select(origin.start, origin.end);
                self.affinity = Affinity::Downstream;
                Some(Drag::Units { origin, unit })
            }
            _ => Some(Drag::Characters),
        };
    }

    fn extend_selection(&mut self, index: usize, row: &RichBlock, at: Caret) {
        if let Some(Drag::Units { origin, unit }) = &self.drag {
            let target = unit.range(index, row, at);
            let (anchor, focus) = if target.start < origin.start {
                (origin.end, target.start)
            } else {
                (origin.start, origin.end.max(target.end))
            };
            self.editor.select(anchor, focus);
            self.affinity = Affinity::Downstream;
        } else {
            self.move_to(index, at, true, None);
        }
        self.reveal = false;
    }

    pub(super) fn event<M: 'static>(
        &mut self,
        cx: &mut Cx<'_, M>,
        area: Area,
        focused: bool,
        event: &Event,
    ) -> Outcome {
        let focused = focused && !matches!(event, Event::Focus(false));
        let kind = if matches!(event, Event::Text(text) if text.chars().count() == 1)
            && !self.composing() && self.editor.sel.is_collapsed()
        {
            EditKind::Typing
        } else {
            EditKind::Other
        };
        let ime_at = self.ime_site();
        let ime = self.ime.on_event(cx, focused, event, ime_at);
        let ime = self.ime_outcome(ime, kind);
        if ime.taken() {
            cx.request_redraw(area.rect);
            if focused || matches!(event, Event::Text(_) | Event::Preedit(_) | Event::ImeDisabled) {
                return ime;
            }
        }
        if self.composing() {
            match event {
                Event::Key(key) if key.name == Some(KeyName::Escape) => {
                    self.cancel_ime(cx);
                    return Outcome::Redraw;
                }
                Event::Key(_) => return Outcome::Taken,
                Event::Press { button: Button::Left, .. } => self.cancel_ime(cx),
                _ => {}
            }
        }
        let Some(style) = self.style.map(|style| Style { area, ..style }) else {
            return Outcome::Unused;
        };
        let mods = cx.mods();
        let Some(gfx) = cx.gfx() else {
            return Outcome::Unused;
        };
        let view = area.rect;
        let out = match *event {
            Event::Key(ref key) if focused => self.key(gfx, style, key),
            Event::Press { x, y, button: Button::Left, clicks } if view.contains(x, y) => {
                self.last_pointer = Some((x, y));
                self.prepare(gfx, style);
                if let Some((track, thumb)) = self.bars(view).filter(|(track, _)| track.contains(x, y)) {
                    let grab = if thumb.contains(x, y) { y - thumb.y } else { thumb.h / 2.0 };
                    self.scroll_to(
                        mdshared_ui::scroll::offset_for_thumb(
                            track,
                            thumb.h,
                            y - grab,
                            self.content_height(),
                            view.h,
                        ),
                        view,
                    );
                    self.drag = Some(Drag::Thumb { grab });
                    Outcome::Redraw
                } else {
                    let (index, row, at) = self.hit(gfx, style, x, y);
                    self.start_selection(index, &row, at, mods.shift, clicks);
                    Outcome::Focus
                }
            }
            Event::PointerMove { x, y } => {
                self.last_pointer = Some((x, y));
                match self.drag {
                    Some(Drag::Characters | Drag::Units { .. }) => {
                        let dy = y - y.clamp(view.y, view.bottom());
                        self.scroll_to(self.scroll + dy.clamp(-48.0, 48.0), view);
                        let (index, row, at) = self.hit(gfx, style, x, y);
                        self.extend_selection(index, &row, at);
                        Outcome::Redraw
                    }
                    Some(Drag::Thumb { grab }) => {
                        if let Some((track, thumb)) = self.bars(view) {
                            self.scroll_to(
                                mdshared_ui::scroll::offset_for_thumb(
                                    track,
                                    thumb.h,
                                    y - grab,
                                    self.content_height(),
                                    view.h,
                                ),
                                view,
                            );
                        }
                        Outcome::Redraw
                    }
                    None => Outcome::Unused,
                }
            }
            Event::Release { button: Button::Left, .. } if self.drag.take().is_some() => Outcome::Redraw,
            Event::Focus(false) | Event::PressLost { .. } => {
                self.drag = None;
                self.last_pointer = None;
                Outcome::Unused
            }
            Event::PointerLeave => {
                self.last_pointer = None;
                Outcome::Unused
            }
            Event::Wheel { dy, .. } if self.last_pointer.is_some_and(|(x, y)| view.contains(x, y)) => {
                self.scroll_to(self.scroll - dy, view);
                self.reveal = false;
                Outcome::Redraw
            }
            _ => Outcome::Unused,
        };
        if out.redraw() {
            cx.request_redraw(view);
        }
        out
    }
}

fn editing_shortcut(key: &KeyPress) -> Option<MenuAction> {
    use KeyName::*;
    let mods = key.mods;
    if mods.alt {
        return None;
    }
    match (key.name.as_ref()?, mods.ctrl, mods.shift) {
        (Delete, false, true) => Some(MenuAction::Cut),
        (Char(ch), true, shift) => match (ch.to_ascii_lowercase(), shift) {
            ('z', false) => Some(MenuAction::Undo),
            ('z', true) | ('y', false) => Some(MenuAction::Redo),
            ('a', false) => Some(MenuAction::SelectAll),
            ('x', false) => Some(MenuAction::Cut),
            ('c', false) => Some(MenuAction::Copy),
            ('v', false) => Some(MenuAction::Paste),
            _ => None,
        },
        _ => None,
    }
}

/// Clipboard HTML as blocks a draft may take: an image only with its own bytes (never the
/// original CID or a resource the HTML refers to), no quote or rule objects, the other blocks
/// as text, lists, code or table cells, with unsafe links dropped. Also whether an image came.
/// Only a grid stays a table (two rows and two columns or more; from Excel also one row or one
/// column): a single cell, or a web page's one-column layout table, comes as paragraphs.
fn clipboard_blocks(html: &str) -> (Vec<Block>, bool) {
    let (fragment, excel) = crate::rte::paste::clean_or_fallback(html);
    let grid = excel || html.contains("<table data-mdmail-grid=1 ") || html.contains("<table data-mdmail-grid=\"1\" ");
    finalize_clipboard_blocks(crate::rte::html::import(&fragment), grid)
}

fn finalize_clipboard_blocks(mut blocks: Vec<Block>, excel: bool) -> (Vec<Block>, bool) {
    use crate::rte::html::safe_html_link;
    let mut i = 0;
    while i < blocks.len() {
        let Some(table) = blocks[i].kind.table() else { i += 1; continue; };
        let start = i;
        let (mut rows, mut cols) = (0, 0);
        while let Some(Kind::Cell { table: t, row, col, .. }) = blocks.get(i).map(|b| &b.kind) {
            if *t != table { break; }
            (rows, cols) = (rows.max(row + 1), cols.max(col + 1));
            i += 1;
        }
        let filled = blocks[start..i].iter().filter(|b| !b.is_empty()).count();
        if (rows < 2 || cols < 2) && !(excel && filled != 1) {
            // one merged cell: its value without the empty places it covers
            if excel && filled == 1 {
                let value = blocks[start..i].iter().find(|b| !b.is_empty()).cloned();
                blocks.splice(start..i, value);
                i = start + 1;
            }
            // one cell (a number copied from a spreadsheet) is text for the line it goes into,
            // whatever its alignment
            let single = i - start == 1;
            for block in &mut blocks[start..i] {
                drop_dark_cell_ink(block);
                block.kind = Kind::Para;
                block.merge = None;
                if single { block.align = Align::Left; }
            }
        }
    }
    let mut has_image = false;
    blocks.retain_mut(|block| {
        if let Kind::Image(image) = &mut block.kind {
            let Some(new) = crate::rte::clipboard_encoded_image(image) else { return false; };
            *image = new;
            has_image = true;
            return true;
        }
        if block.kind.is_atomic() { return false; }
        if !matches!(block.kind, Kind::Para | Kind::Heading(_) | Kind::Bullet | Kind::Ordered | Kind::Quote | Kind::Code | Kind::Cell { .. }) {
            block.kind = Kind::Para;
        }
        block.signature = false;
        for run in &mut block.runs {
            run.text = clean(&run.text);
            if run.marks.link.as_ref().is_some_and(|link| !safe_html_link(link)
                || link.split_once(':').is_some_and(|(scheme, _)| scheme.trim().eq_ignore_ascii_case("cid"))) {
                run.marks.link = None;
            }
        }
        true
    });
    (blocks, has_image)
}

/// Copied blocks with their table cells made to stand alone: text from inside one cell is a
/// paragraph; several cells of a table are a table of their own, its first copied row and
/// column made the first. Also whether a table remains.
fn copied_cells(mut doc: Doc) -> (Doc, bool) {
    let mut tables = false;
    let mut i = 0;
    while i < doc.blocks.len() {
        let Some(range) = doc.table_range(i) else { i += 1; continue; };
        if range.len() == 1 {
            // one cell's text is text: it takes the alignment of the line it is pasted into
            // (a right-aligned number would split a sentence into its own paragraph)
            drop_dark_cell_ink(&mut doc.blocks[i]);
            doc.blocks[i].kind = Kind::Para;
            doc.blocks[i].align = Align::Left;
        } else {
            tables = true;
            let at = |b: &Block| match b.kind { Kind::Cell { row, col, .. } => (row, col), _ => (0, 0) };
            let row0 = doc.blocks[range.clone()].iter().map(|b| at(b).0).min().unwrap_or(0);
            let col0 = doc.blocks[range.clone()].iter().map(|b| at(b).1).min().unwrap_or(0);
            for block in &mut doc.blocks[range.clone()] {
                if let Kind::Cell { row, col, .. } = &mut block.kind { *row -= row0; *col -= col0; }
            }
            // the gaps a partial copy leaves (the first row's earlier cells) become empty cells
            let grid = doc.table_grid(&range);
            doc.set_table(range.clone(), grid);
        }
        i = doc.table_range(i).map_or(i + 1, |r| r.end);
    }
    (doc, tables)
}

/// When a cell with a kept dark background turns into an ordinary paragraph (e.g. a single copied
/// cell or a layout table), drop light text colours that relied on that dark cell background.
fn drop_dark_cell_ink(block: &mut Block) {
    if block.kind.cell_look().and_then(|l| l.bg).is_none() { return; }
    for run in &mut block.runs {
        if run.marks.highlight.is_none()
            && run.marks.color.as_deref().and_then(rgb).is_some_and(|c| super::calendar_page::contrast(c, [255; 3]) < 3.0)
        {
            run.marks.color = None;
        }
    }
}

/// Copied blocks as text, a table's rows as tab-separated cells (as a spreadsheet copies them).
fn tab_text(doc: &Doc) -> String {
    let mut lines = Vec::new();
    let mut i = 0;
    while i < doc.blocks.len() {
        if let Some(range) = doc.table_range(i) {
            for row in doc.table_grid(&range) {
                lines.push(row.iter().map(|cell| cell.text().replace(['\t', '\n'], " ")).collect::<Vec<_>>().join("\t"));
            }
            i = range.end;
        } else {
            lines.push(doc.blocks[i].text());
            i += 1;
        }
    }
    lines.join("\n")
}

fn paste_bytes(blocks: &[Block]) -> usize { blocks.iter().flat_map(|b| &b.runs).map(|r| r.text.len()).sum() }

/// Tab-separated text copied from a spreadsheet, as a table (see `import_tsv`).
fn tsv_table(text: &str) -> Option<Vec<Block>> {
    if text.len() > mdshared_ui::textarea::MAX_PASTE_BYTES { return None; }
    crate::rte::html::import_tsv(&clean(text))
}

fn paste_plain_shortcut(key: &KeyPress) -> bool {
    key.mods.ctrl && key.mods.shift && !key.mods.alt && matches!(key.name, Some(KeyName::Char('v' | 'V')))
}

fn image_preview_size(image: &ImageData, room: f32) -> (f32, f32) {
    let dimensions = crate::rte::image_dims(image)
        .or_else(|| (image.width > 0 && image.height > 0).then_some((image.width, image.height)))
        .unwrap_or((3, 1));
    fitted_image_size(image, dimensions, room)
}

fn fitted_image_size(image: &ImageData, (w, h): (u32, u32), room: f32) -> (f32, f32) {
    let desired = if image.width == 0 { ImageSize::Medium.width() } else { image.width };
    let width = (desired as f32).min((room - 12.0).max(1.0));
    (width, width * h as f32 / w as f32)
}

/// This toolkit pin omits Insert from KeyName. Route its two clipboard chords as their
/// regular equivalents through the same composer keyboard path.
pub(super) fn insert_shortcut(
    logical: &winit::keyboard::Key,
    mods: mdshared_ui::keys::Mods,
    repeat: bool,
) -> Option<KeyPress> {
    use winit::keyboard::{Key, NamedKey};
    if *logical != Key::Named(NamedKey::Insert) || mods.alt || mods.control {
        return None;
    }
    let name = match (mods.ctrl, mods.shift) {
        (true, false) => 'c',
        (false, true) => 'v',
        _ => return None,
    };
    Some(KeyPress {
        name: Some(KeyName::Char(name)),
        mods: mdshared_ui::keys::Mods { ctrl: true, ..Default::default() },
        text: None,
        repeat,
    })
}

fn edit_outcome(changed: bool) -> Outcome {
    if changed { Outcome::Edited } else { Outcome::Taken }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdshared_ui::{gfx::Face, textfield::Preedit};

    #[test]
    fn all_three_heading_levels_have_distinct_display_sizes() {
        let _rich = crate::compose::RichEditorScope::enabled();
        use crate::rte::model::Block;
        let blocks = (1..=3).map(|n| Block::with_text(Kind::Heading(n), "Başlık", Default::default())).collect();
        let body = RichBody::new(Doc { blocks });
        let style = style();
        let sizes = [0, 1, 2].map(|i| body.row_size(style, i));
        assert!(sizes[0] > sizes[1] && sizes[1] > sizes[2] && sizes[2] > style.area.size);
    }

    #[test]
    fn backspace_at_a_formatted_block_start_unstyles_without_merging() {
        let _rich = crate::compose::RichEditorScope::enabled();
        use crate::rte::model::Block;
        let mut gfx = Gfx::new();
        for kind in [Kind::Heading(2), Kind::Quote, Kind::Bullet, Kind::Ordered] {
            let mut doc = Doc { blocks: vec![Block::with_text(kind.clone(), "Önce", Default::default()),
                Block::with_text(kind.clone(), "Sonra", Default::default())] };
            if kind.is_list() { doc.blocks[1].indent = 1; }
            let mut body = RichBody::new(doc.clone());
            body.editor.set_caret(Pos::new(1, 0));
            assert!(body.delete(&mut gfx, style(), true, false));
            assert_eq!(body.text(), "Önce\nSonra");
            assert_eq!(body.editor.sel.focus, Pos::new(1, 0));
            if kind.is_list() {
                assert_eq!(body.editor.doc.blocks[1].kind, kind);
                assert_eq!(body.editor.doc.blocks[1].indent, 0);
                assert!(body.delete(&mut gfx, style(), true, false));
                assert_eq!(body.editor.doc.blocks[1].kind, Kind::Para);
                assert!(body.editor.undo());
            } else {
                assert_eq!(body.editor.doc.blocks[1].kind, Kind::Para);
            }
            assert!(body.editor.undo());
            assert_eq!(body.editor.doc, doc);
        }
    }

    #[test]
    fn unit_drag_keeps_the_initial_click_selection_and_extends_in_both_directions() {
        let mut body = RichBody::new(Doc::from_text("alpha beta gamma\nsecond row"));
        let mut gfx = Gfx::new();
        let style = style();
        let first = body.layout_row(&mut gfx, style, 0).0;
        let second = body.layout_row(&mut gfx, style, 1).0;
        let at = Caret::at(8);
        let caret = first.caret_rect(at);
        let jitter = first.hit_test(caret.x + 1.0, caret.cy());

        body.start_selection(0, &first, at, false, 2);
        assert_eq!(&body.text()[body.selection()], "beta");
        body.extend_selection(0, &first, jitter);
        assert_eq!(&body.text()[body.selection()], "beta");
        body.extend_selection(0, &first, Caret::at(12));
        assert_eq!(&body.text()[body.selection()], "beta gamma");
        body.extend_selection(0, &first, Caret::at(1));
        assert_eq!(&body.text()[body.selection()], "alpha beta");

        body.start_selection(0, &first, at, false, 3);
        body.extend_selection(0, &first, jitter);
        assert_eq!(&body.text()[body.selection()], "alpha beta gamma");
        body.extend_selection(1, &second, Caret::at(2));
        assert_eq!(body.selection(), 0..body.text().len());
        body.start_selection(1, &second, Caret::at(2), false, 3);
        body.extend_selection(0, &first, at);
        assert_eq!(body.selection(), 0..body.text().len());
    }

    #[test]
    fn a_programmatic_edit_requests_native_ime_cancel_once() {
        let mut body = RichBody::new(Doc::from_text("original"));
        let composing = body.ime.preedit(Preedit::new("かな".into(), None), body.ime_site());
        body.ime_outcome(composing, EditKind::Other);
        assert!(body.composing());
        assert!(!body.take_ime_cancel());
        assert!(body.replace(0..8, "replacement"));
        assert!(!body.composing());
        assert!(body.take_ime_cancel());
        assert!(!body.take_ime_cancel());
        assert_eq!(body.text(), "replacement");
    }

    #[test]
    fn measuring_a_paragraph_above_the_caret_reveals_the_corrected_line() {
        let text = format!("{}\nlast line", "wide words ".repeat(25));
        let mut body = RichBody::new(Doc::from_text(&text));
        let mut gfx = Gfx::new();
        let style = style();
        let area = style.area.rect;
        body.geometry = Some((area.w, style.area.size, style.area.scale));
        body.heights[0] = Some(12.0); // A one-line estimate before the first paragraph wraps.
        body.select(text.len()..text.len());
        body.prepare(&mut gfx, style);
        let (index, at) = body.caret();
        let line = body.layout_row(&mut gfx, style, index).0.caret_line_box(at);
        let top = body.tops[index] + line.y - body.scroll;
        assert!(body.tops[index] > area.h);
        assert!(top >= 0.0 && top + line.h <= area.h + 0.01, "{top}, {line:?}");
    }

    #[test]
    fn insert_and_delete_clipboard_chords_use_the_regular_menu_actions() {
        use mdshared_ui::keys::Mods;
        use winit::keyboard::{Key, NamedKey};
        let insert = Key::Named(NamedKey::Insert);
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        let shift = Mods { shift: true, ..Mods::default() };
        assert_eq!(
            insert_shortcut(&insert, ctrl, false).as_ref().and_then(editing_shortcut),
            Some(MenuAction::Copy)
        );
        assert_eq!(
            insert_shortcut(&insert, shift, false).as_ref().and_then(editing_shortcut),
            Some(MenuAction::Paste)
        );
        assert!(insert_shortcut(&insert, Mods::default(), false).is_none());
        let delete = KeyPress { name: Some(KeyName::Delete), mods: shift, text: None, repeat: false };
        assert_eq!(editing_shortcut(&delete), Some(MenuAction::Cut));
        assert_eq!(editing_shortcut(&KeyPress { mods: Mods::default(), ..delete }), None);
    }

    #[test]
    fn comp15_paste_as_plain_text_has_its_own_shortcut() {
        use mdshared_ui::keys::Mods;
        let paste = KeyPress { name: Some(KeyName::Char('v')), mods: Mods { ctrl: true, ..Mods::default() }, text: None, repeat: false };
        let plain = KeyPress { mods: Mods { shift: true, ..paste.mods }, ..paste.clone() };
        assert_eq!(editing_shortcut(&paste), Some(MenuAction::Paste));
        assert_ne!(editing_shortcut(&plain), editing_shortcut(&paste));
        assert!(paste_plain_shortcut(&plain));
    }

    #[test]
    fn code_keys_and_paste_keep_literal_whitespace_and_switch_back_to_body() {
        use crate::ui::composer_format::{style_label, Format};
        use mdshared_ui::keys::Mods;
        let mut body = RichBody::new(Doc::default());
        let mut gfx = Gfx::new();
        let style = style();
        for ch in ['`', '`', '`', ' '] {
            let key = KeyPress { name: Some(KeyName::Char(ch)), text: Some(ch.to_string()), mods: Mods::default(), repeat: false };
            assert_eq!(body.key(&mut gfx, style, &key), Outcome::Edited);
        }
        assert_eq!(style_label(&body.editor), "Code");
        assert_eq!(body.paste_plain("  if x < y {\r\n\treturn x;"), Outcome::Edited);
        for name in [KeyName::Enter, KeyName::Tab] {
            let key = KeyPress { name: Some(name), text: None, mods: Mods::default(), repeat: false };
            assert_eq!(body.key(&mut gfx, style, &key), Outcome::Edited);
        }
        assert!(body.paste_html("<pre>literal &amp; spaces  \n</pre>"));
        let expected = "  if x < y {\n\treturn x;\n\t    literal & spaces  \n";
        assert_eq!(body.editor.focus_block().text(), expected);
        assert_eq!(crate::rte::html::to_text(&body.full_doc()), expected);
        let blocks = crate::rte::html::import(&crate::rte::html::export(&body.full_doc()));
        assert_eq!(blocks[0].kind, Kind::Code);
        assert_eq!(blocks[0].text(), expected);
        assert!(body.apply_format(|e| Format::Heading(0).apply(e)));
        assert_eq!(style_label(&body.editor), "Body");
        assert_eq!(body.editor.focus_block().text(), expected);
    }

    #[test]
    fn comp15_clipboard_html_round_trips_links_and_drops_unsafe_content() {
        let _mode = crate::compose::RichEditorScope::enabled();
        let mut source = RichBody::new(Doc { blocks: crate::rte::html::import(
            r#"<p><a href="https://example.com/agenda"><strong>Agenda</strong></a></p>"#,
        ) });
        source.select(0..6);
        let ClipboardSelection { html, plain, .. } = source.clipboard_selection().unwrap();
        assert_eq!(plain, "Agenda");
        assert!(html.contains(r#"href="https://example.com/agenda""#));
        let mut body = RichBody::new(Doc::from_text("See "));
        body.select(4..4);
        assert!(body.paste_html(&html));
        assert!(body.paste_html(r#"<script>do not paste</script><p><img src="https://example.com/pixel"><a href="javascript:alert(1)"> safe text</a></p>"#));
        let html = crate::rte::html::export(&body.full_doc());
        assert!(html.contains(r#"href="https://example.com/agenda""#));
        assert!(html.contains("<strong>Agenda</strong>"));
        assert!(html.contains("safe text"));
        for stripped in ["do not paste", "<img", "javascript:"] { assert!(!html.contains(stripped), "{html}"); }
        let mut text = RichBody::new(Doc::default());
        assert_eq!(text.paste_plain(&plain), Outcome::Edited);
        assert_eq!(text.text(), "Agenda");
        assert!(!crate::rte::html::export(&text.full_doc()).contains("href="));
    }

    #[test]
    fn comp15_bitmap_is_an_inline_png_and_its_upload_survives_undo_redo() {
        let mut body = RichBody::new(Doc::default());
        assert!(body.paste_image(arboard::ImageData {
            width: 2, height: 1, bytes: vec![255, 0, 0, 255, 0, 0, 255, 255].into(),
        }));
        assert!(body.take_pasted_image());
        let doc = body.full_doc();
        let [(cid, blob, mime, name, _)] = &crate::rte::inline_images_of(&doc)[..] else { panic!("expected one inline image") };
        assert!(blob.is_none());
        assert_eq!((mime.as_str(), name.as_str()), ("image/png", "Clipboard image.png"));
        assert_eq!(body.menu(MenuAction::Undo), Outcome::Edited);
        assert!(crate::rte::inline_images_of(&body.full_doc()).is_empty());
        body.note_image_blob(cid, "uploaded-clipboard-image");
        assert_eq!(body.menu(MenuAction::Redo), Outcome::Edited);
        assert!(!body.has_image(None, true));
        let doc = body.full_doc();
        assert_eq!(crate::rte::inline_images_of(&doc)[0].1.as_deref(), Some("uploaded-clipboard-image"));
        assert!(crate::rte::html::export(&doc).contains(&format!("cid:{cid}")));
        body.remove_image(cid);
        assert!(crate::rte::inline_images_of(&body.full_doc()).is_empty());
    }

    #[test]
    fn pr69_3_clipboard_range_ending_at_a_folded_quote_excludes_it() {
        let _mode = crate::compose::RichEditorScope::enabled();
        let doc = Doc { blocks: vec![Block::para("My reply"), Block::new(Kind::Quoted {
            html: "<p>Hidden message</p>".into(), text: "Hidden message".into(), open: false, cite: true,
        }), Block::para("")] };
        let mut body = RichBody::new(doc);
        body.select(0..9);
        let ClipboardSelection { html, plain, .. } = body.clipboard_selection().unwrap();
        assert!(!html.contains("Hidden message"), "{html}");
        assert_eq!(crate::rte::html::html_text(&html).trim_end(), plain.trim_end());
        assert!(body.replace(0..9, ""));
        assert!(body.full_doc().blocks.iter().any(|b| matches!(&b.kind, Kind::Quoted { text, .. } if text == "Hidden message")));
    }

    #[test]
    fn pr69_4_selected_png_round_trips_from_cut_to_an_inline_part() {
        let _mode = crate::compose::RichEditorScope::enabled();
        let mut body = RichBody::new(Doc::default());
        let pixels = vec![255, 0, 0, 255, 0, 0, 255, 255];
        assert!(body.paste_image(arboard::ImageData { width: 2, height: 1, bytes: pixels.clone().into() }));
        body.select(0..1);
        let ClipboardSelection { html, image, .. } = body.clipboard_selection().unwrap();
        assert!(image.is_some());
        assert!(body.replace(0..1, ""));
        assert!(crate::rte::inline_images_of(&body.full_doc()).is_empty());
        assert!(body.paste_html(&html));
        let doc = body.full_doc();
        let images = crate::rte::inline_images_of(&doc);
        assert_eq!(images.len(), 1);
        let cid = &images[0].0;
        let Kind::Image(image) = &doc.blocks[0].kind else { panic!("expected the pasted image") };
        assert_eq!(crate::rte::image_pixels(image).unwrap().as_raw(), &pixels);
        body.note_image_blob(cid, "moved-image");
        crate::rte::set_doc(body.full_doc());
        let out = crate::compose::outgoing(&crate::compose::Fields { plain: false, ..Default::default() });
        assert_eq!(out.inline[0].1.blob_id, "moved-image");
    }

    #[test]
    fn pr69_7_bitmap_and_html_enable_paste_without_enabling_plain_paste() {
        for formats in [(false, true, false), (false, false, true)] {
            assert!(clipboard_can_paste(formats, false));
            assert!(!clipboard_can_paste(formats, true));
        }
        assert!(clipboard_can_paste((true, false, false), true));
        assert!(!clipboard_can_paste((false, false, false), false));
    }

    #[test]
    fn projection_round_trips_paragraph_separators_soft_breaks_and_utf8() {
        use crate::rte::model::Block;
        let doc = Doc { blocks: vec![Block::para("a\né"), Block::para(""), Block::para("👩‍🔬z")] };
        let p = Projection::new(&doc);
        assert_eq!(p.text, "a\né\n\n👩‍🔬z");
        for (byte, _) in p.text.char_indices().chain([(p.text.len(), '\0')]) {
            assert_eq!(p.offset(p.position(byte)), byte);
        }
        assert_eq!(p.position(3), Pos::new(0, 2));
        assert_eq!(p.position(5), Pos::new(1, 0));
    }

    #[test]
    fn ime_cancel_preserves_a_multiblock_selection_and_commit_is_one_undo() {
        let mut body = RichBody::new(Doc::from_text("abc\ndef\nghi"));
        body.select(1..6);
        let composing = body.ime.preedit(Preedit::new("かな".into(), Some((0, 3))), body.ime_site());
        assert_eq!(body.ime_outcome(composing, EditKind::Other), Outcome::Redraw);
        assert_eq!(body.composition_rows(), Some((0, 1)));
        assert_eq!(body.text(), "abc\ndef\nghi");
        assert!(!body.editor.can_undo());
        let style = style();
        let mut gfx = Gfx::new();
        let (layout, range) = body.layout_row(&mut gfx, style, 0);
        assert_eq!(range, 0..7);
        assert!(layout.is_composed());
        assert!(layout.ime_area().is_some());
        let canceled = body.ime.cancel();
        assert_eq!(body.ime_outcome(canceled, EditKind::Other), Outcome::Redraw);
        assert_eq!(body.selection(), 1..6);
        assert!(!body.editor.can_undo());

        let composing = body.ime.preedit(Preedit::new("かな".into(), None), body.ime_site());
        body.ime_outcome(composing, EditKind::Other);
        let ended = body.ime.preedit(None, body.ime_site());
        body.ime_outcome(ended, EditKind::Other);
        let committed = body.ime.commit("仮名", body.ime_site());
        assert_eq!(body.ime_outcome(committed, EditKind::Other), Outcome::Edited);
        assert_eq!(body.text(), "a仮名f\nghi");
        assert_eq!(body.menu(MenuAction::Undo), Outcome::Edited);
        assert_eq!(body.text(), "abc\ndef\nghi");
        assert_eq!(body.selection(), 1..6);
        assert!(!body.editor.can_undo());
        assert_eq!(body.menu(MenuAction::Redo), Outcome::Edited);
        assert_eq!(body.text(), "a仮名f\nghi");
    }

    fn style() -> Style {
        Style {
            area: Area::new(Rect::new(10.0, 10.0, 140.0, 100.0), Face::Ui, 14.0, 1.0),
            colors: AreaColors::from_palette(&mdshared_ui::theme::LIGHT),
            link: [0, 0, 0],
            paper: mdshared_ui::theme::LIGHT.page,
        }
    }

    #[test]
    fn pr69_r3_16_backspace_before_a_folded_quote_preserves_it() {
        let mut body = RichBody::new(Doc { blocks: vec![Block::para("My reply"), Block::new(Kind::Quoted {
            html: "<p>Original message</p>".into(), text: "Original message".into(), open: false, cite: true,
        }), Block::para("")] });
        let mut gfx = Gfx::new();
        let at = body.projected.starts[1];
        body.select(at..at);
        assert!(body.delete(&mut gfx, style(), true, false));
        assert!(crate::rte::html::export(&body.full_doc()).contains("Original message"));
        assert_eq!(body.editor.sel.focus, Pos::new(0, "My reply".len()));
        let at = body.projected.starts[body.quote_index().unwrap()];
        body.select(at..at);
        assert!(body.delete(&mut gfx, style(), false, false));
        assert!(!crate::rte::html::export(&body.full_doc()).contains("Original message"));
    }

    #[test]
    fn rereview_42_07_an_indented_ghost_that_fits_the_rich_row_is_visible() {
        use crate::rte::model::Block;
        let mut gfx = Gfx::new();
        let text = "The meeting works";
        let mut row = Block::with_text(Kind::Bullet, text, Default::default());
        row.indent = 1;
        let mut accepted = row.clone();
        accepted.runs[0].text.push('!');
        let mut accepted = RichBody::new(Doc { blocks: vec![accepted] });
        let mut preview = RichBody::new(Doc { blocks: vec![row] });
        preview.editor.set_caret(Pos::new(0, text.len()));

        // The narrowest viewport for the accepted row depends on the platform's font.
        let mut style = style();
        let mut wraps = 1;
        let mut fits = style.area.rect.w.ceil() as u32;
        let mut single_line = |width: u32| {
            style.area.rect.w = width as f32;
            accepted.layout_row(&mut gfx, style, 0).0.lines().len() == 1
        };
        while !single_line(fits) {
            wraps = fits;
            fits *= 2;
            assert!(fits <= 4096, "accepted text never fit on a single line");
        }
        while fits - wraps > 1 {
            let width = wraps + (fits - wraps) / 2;
            if single_line(width) { fits = width; } else { wraps = width; }
        }

        style.area.rect.w = fits as f32;
        let height = accepted.layout_row(&mut gfx, style, 0).0.height().ceil() as u32;
        let mut bmp = mdshared_text::Bitmap::new(fits + 8, height);
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        let palette = &mdshared_ui::theme::LIGHT;
        for width in fits..=fits + 8 {
            style.area.rect = Rect::new(0.0, 0.0, width as f32, height as f32);
            let layout = accepted.layout_row(painter.gfx, style, 0).0;
            assert_eq!(layout.lines().len(), 1, "accepted text at width {width}");
            let frame = preview.draw(&mut painter, style.area, palette, false, true, false, false, &[]);
            assert!(preview.draw_ghost(&mut painter, &frame, "!", palette), "width {width}");
        }
    }

    #[test]
    fn third_review_42_03_ghost_is_visible_at_the_caret_before_a_soft_break() {
        use crate::rte::model::Block;
        let mut body = RichBody::new(Doc { blocks: vec![Block::para("The meeting works\nSee you there.")] });
        body.editor.set_caret(Pos::new(0, "The meeting works".len()));
        let mut gfx = Gfx::new();
        let mut bmp = mdshared_text::Bitmap::new(220, 100);
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        let palette = &mdshared_ui::theme::LIGHT;
        let frame = body.draw(&mut painter, style().area, palette, false, true, false, false, &[]);
        assert!(body.draw_ghost(&mut painter, &frame, "!", palette));
    }

    #[test]
    fn third_review_42_03_clipping_to_the_line_gap_cannot_make_a_ghost_visible() {
        let mut body = RichBody::new(Doc::from_text("The meeting works"));
        body.editor.set_caret(Pos::new(0, "The meeting works".len()));
        let mut gfx = Gfx::new();
        let mut bmp = mdshared_text::Bitmap::new(240, 50);
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        let palette = &mdshared_ui::theme::LIGHT;
        let area = Area::new(Rect::new(0.0, 0.0, 230.0, 1.0), Face::Ui, 14.0, 1.0);
        let frame = body.draw(&mut painter, area, palette, false, true, false, false, &[]);
        assert!(!body.draw_ghost(&mut painter, &frame, ".", palette));
    }

    #[test]
    fn block_movement_extends_selection_and_deletion_uses_graphemes() {
        let mut body = RichBody::new(Doc::from_text("aé\n👩‍🔬z"));
        let mut gfx = Gfx::new();
        let style = style();
        body.select(3..3);
        body.navigate(&mut gfx, style, &KeyName::Right, false, true);
        assert_eq!(body.selection(), 3..4);
        body.navigate(&mut gfx, style, &KeyName::Right, false, true);
        assert_eq!(body.selection(), 3..15);
        body.select(15..15);
        assert!(body.delete(&mut gfx, style, true, false));
        assert_eq!(body.text(), "aé\nz");
        body.menu(MenuAction::Undo);
        assert_eq!(body.selection(), 15..15);
        assert_eq!(body.text(), "aé\n👩‍🔬z");
    }

    #[test]
    fn rtl_arrows_are_visual_and_home_end_are_logical() {
        let text = "אבג";
        let mut body = RichBody::new(Doc::from_text(text));
        let mut gfx = Gfx::new();
        let style = style();
        body.select(2..2);

        for (key, offset) in [
            (KeyName::Home, 0),
            (KeyName::Left, 2),
            (KeyName::Left, 4),
            (KeyName::Right, 2),
            (KeyName::End, text.len()),
            (KeyName::Right, 4),
            (KeyName::Home, 0),
        ] {
            body.navigate(&mut gfx, style, &key, false, false);
            assert_eq!(body.selection(), offset..offset, "{key:?}");
        }
    }

    #[test]
    fn mixed_direction_home_and_end_stop_at_the_middle_lines_logical_offsets() {
        use crate::rte::model::Block;

        let mut gfx = Gfx::new();
        let style = style();
        for (surrounding, mixed, rtl) in [("abc", "abc אבג", false), ("אבג", "אבג xyz", true)] {
            let text = format!("{surrounding}\n{mixed}\n{surrounding}");
            let mut body = RichBody::new(Doc { blocks: vec![Block::para(&text)] });
            let layout = body.layout_row(&mut gfx, style, 0).0;
            assert_eq!(layout.base_rtl(), rtl);
            assert_eq!(layout.lines().len(), 3);
            let line = &layout.lines()[1];
            let start = surrounding.len() + 1;
            let end = start + mixed.len();
            assert_eq!(line.range.start, start);
            assert_eq!(line.content_end, end);

            let inside = start + surrounding.len();
            for (key, offset) in [(KeyName::Home, start), (KeyName::End, end)] {
                body.select(inside..inside);
                body.navigate(&mut gfx, style, &key, false, false);
                assert_eq!(body.selection(), offset..offset, "{mixed:?} {key:?}");
            }
        }
    }

    #[test]
    fn undo_groups_typing_and_retains_only_the_configured_history() {
        let mut body = RichBody::new(Doc::from_text(""));
        for c in ["a", "b"] {
            assert!(body.edit(body.selection(), c, EditKind::Typing, false));
        }
        assert_eq!(body.text(), "ab");
        assert!(body.replace(body.selection(), " pasted"));
        body.menu(MenuAction::Undo);
        assert_eq!(body.text(), "ab");
        body.menu(MenuAction::Undo);
        assert_eq!(body.text(), "");

        body.editor = Editor::new(Doc::from_text("abc")).with_history_budget(1);
        body.changed();
        assert!(body.replace(0..0, "1"));
        assert!(body.replace(0..0, "2"));
        body.menu(MenuAction::Undo);
        assert_eq!(body.text(), "1abc");
        assert!(!body.editor.can_undo());
    }

    #[test]
    fn a_pasted_table_is_drawn_in_columns_and_tab_arrows_and_delete_work_in_it() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut gfx = Gfx::new();
        let style = Style { area: Area::new(Rect::new(10.0, 10.0, 300.0, 400.0), Face::Ui, 14.0, 1.0), ..style() };
        let mut body = RichBody::new(Doc::from_text("Order:"));
        body.select(6..6);
        assert!(body.paste_html("<table><tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>"));
        assert!(RichBody::supported(&body.editor.doc));
        let texts: Vec<_> = body.editor.doc.blocks.iter().map(|b| (b.kind.is_cell(), b.text())).collect();
        assert_eq!(texts, [(false, "Order:".into()), (true, "a".into()), (true, "b".into()), (true, "c".into()),
            (true, "d".into()), (false, String::new())]);
        // a row's cells share their top and sit side by side; the next row is below
        body.prepare(&mut gfx, style);
        assert_eq!(body.tops[1], body.tops[2]);
        assert!(body.tops[3] > body.tops[1] && body.tops[5] > body.tops[3]);
        let a = body.layout_row(&mut gfx, style, 1).0;
        let b = body.layout_row(&mut gfx, style, 2).0;
        assert!(body.row_left(style, 2, &b) > body.row_left(style, 1, &a) + body.row_width(style, 1));
        // a click in the second column of the first row lands in its cell
        let (x, y) = (style.area.rect.x + body.row_left(style, 2, &b) + 2.0, style.area.rect.y + body.tops[2] + 8.0);
        assert_eq!(body.hit(&mut gfx, style, x, y).0, 2);
        let key = |name, shift| KeyPress { name: Some(name), mods: mdshared_ui::keys::Mods { shift, ..Default::default() }, text: None, repeat: false };
        // Tab: the next cell, its text selected; Shift+Tab back
        body.editor.select(Pos::new(1, 1), Pos::new(1, 1));
        assert_eq!(body.key(&mut gfx, style, &key(KeyName::Tab, false)), Outcome::Redraw);
        assert_eq!((body.editor.sel.anchor, body.editor.sel.focus), (Pos::new(2, 0), Pos::new(2, 1)));
        body.key(&mut gfx, style, &key(KeyName::Tab, true));
        assert_eq!(body.editor.sel.focus.b, 1);
        // Down goes to the cell below, then out under the table; Up comes back by column
        body.editor.select(Pos::new(2, 1), Pos::new(2, 1));
        for (name, index) in [(KeyName::Down, 4), (KeyName::Down, 5), (KeyName::Up, 4), (KeyName::Up, 2), (KeyName::Up, 0)] {
            body.navigate(&mut gfx, style, &name, false, false);
            assert_eq!(body.editor.sel.focus.b, index, "{name:?}");
        }
        // typing goes into the cell
        body.editor.select(Pos::new(3, 1), Pos::new(3, 1));
        let at = body.selection().start;
        assert!(body.replace(at..at, "!"));
        assert_eq!(body.editor.doc.blocks[3].text(), "c!");
        // Tab in the last cell adds a row
        body.editor.select(Pos::new(4, 1), Pos::new(4, 1));
        assert_eq!(body.key(&mut gfx, style, &key(KeyName::Tab, false)), Outcome::Edited);
        assert_eq!(body.editor.doc.blocks.iter().filter(|b| b.kind.is_cell()).count(), 6);
        assert_eq!(body.editor.sel.focus, Pos::new(5, 0));
        // what is sent keeps the table
        let html = crate::rte::html::export(&body.full_doc());
        assert_eq!(html.matches("<tr>").count(), 3, "{html}");
        // a selection over the whole table deletes it
        body.editor.select(Pos::new(1, 0), Pos::new(7, 0));
        assert!(body.delete(&mut gfx, style, true, false));
        assert!(!body.editor.doc.blocks.iter().any(|b| b.kind.is_cell()), "{:?}", body.editor.doc);
        assert_eq!(body.text(), "Order:\n");
    }

    /// "Order:" and a 2x2 table (a b / c d) in a 300-wide body.
    fn table_body() -> (RichBody, Gfx, Style) {
        let mut body = RichBody::new(Doc::from_text("Order:"));
        body.select(6..6);
        assert!(body.paste_html("<table><tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>"));
        let style = Style { area: Area::new(Rect::new(10.0, 10.0, 300.0, 400.0), Face::Ui, 14.0, 1.0), ..style() };
        (body, Gfx::new(), style)
    }

    fn cells(body: &RichBody) -> Vec<String> {
        body.editor.doc.blocks.iter().filter(|b| b.kind.is_cell()).map(Block::text).collect()
    }

    #[test]
    fn spelling_marks_of_a_long_word_stay_inside_its_narrow_cell() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let sku = "SKU-ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789ABCDEFGHIJ";
        let mut body = RichBody::new(Doc::from_text(""));
        assert!(body.paste_html(&format!("<table><tr><td>{sku}</td><td>next</td><td>last</td></tr><tr><td>a</td><td>b</td><td>c</td></tr></table>")));
        let mut gfx = Gfx::new();
        let mut bmp = mdshared_text::Bitmap::new(260, 200);
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        let palette = &mdshared_ui::theme::LIGHT;
        let area = Area::new(Rect::new(0.0, 0.0, 240.0, 200.0), Face::Ui, 14.0, 1.0);
        let frame = body.draw(&mut painter, area, palette, false, true, false, false, &[]);
        let text = body.text();
        let (word, next) = (text.find(sku).unwrap(), text.find("next").unwrap());
        // the misspelled word's marks (the wavy line and its right-click area) and "next"
        let rects = frame.rects(&[word..word + sku.len(), next..next + 4]);
        let next_left = rects[1].iter().map(|r| r.x).fold(f32::MAX, f32::min);
        assert!(!rects[0].is_empty());
        for r in &rects[0] { assert!(r.right() <= next_left, "{r:?} runs into the next column at {next_left}"); }
    }

    #[test]
    fn lines_pasted_into_a_cell_stay_in_that_cell_and_are_sent_as_breaks() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let (mut body, _gfx, _style) = table_body();
        body.editor.select(Pos::new(3, 1), Pos::new(3, 1));
        // Ctrl+Shift+V, or text copied from Notepad
        assert_eq!(body.paste_plain("one\r\ntwo"), Outcome::Edited);
        assert_eq!(cells(&body), ["a", "b", "cone\ntwo", "d"]);
        let html = crate::rte::html::export(&body.full_doc());
        assert_eq!(html.matches("<td").count(), 4, "{html}");
        assert!(html.contains("cone<br>two</td>"), "{html}");
        let text = crate::rte::html::to_text(&body.full_doc());
        assert!(text.contains("cone") && text.contains("two") && text.contains("| d"), "{text}");
        // typing in a cell is undone and redone a step at a time
        body.editor.select(Pos::new(4, 1), Pos::new(4, 1));
        let at = body.selection().start;
        assert!(body.replace(at..at, "!"));
        assert_eq!(cells(&body)[3], "d!");
        assert_eq!(body.menu(MenuAction::Undo), Outcome::Edited);
        assert_eq!(cells(&body), ["a", "b", "cone\ntwo", "d"]);
        assert_eq!(body.menu(MenuAction::Undo), Outcome::Edited);
        assert_eq!(cells(&body), ["a", "b", "c", "d"]);
        assert_eq!(body.menu(MenuAction::Redo), Outcome::Edited);
        assert_eq!(body.menu(MenuAction::Redo), Outcome::Edited);
        assert_eq!(cells(&body), ["a", "b", "cone\ntwo", "d!"]);
    }

    #[test]
    fn copying_in_a_table_copies_only_what_is_selected() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut body = RichBody::new(Doc::from_text(""));
        assert!(body.paste_html("<table><tr><td>Item</td><td>Qty</td></tr><tr><td>Apples</td><td>3</td></tr><tr><td>Pears</td><td>12</td></tr></table>"));
        let index = |body: &RichBody, text: &str| body.editor.doc.blocks.iter().position(|b| b.text() == text).unwrap();
        // a word inside one cell is a paragraph's text
        let apples = index(&body, "Apples");
        body.editor.select(Pos::new(apples, 1), Pos::new(apples, 4));
        let copied = body.clipboard_selection().unwrap();
        assert_eq!(copied.plain, "ppl");
        assert!(!copied.html.contains("<td") && copied.html.contains("ppl"), "{}", copied.html);
        // several cells are a table of their own, from its first copied row and column
        let (three, twelve) = (index(&body, "3"), index(&body, "12"));
        body.editor.select(Pos::new(three, 0), Pos::new(twelve, 2));
        let copied = body.clipboard_selection().unwrap();
        assert_eq!(copied.plain, "\t3\nPears\t12");
        let pasted = crate::rte::html::import(&copied.html);
        assert_eq!(pasted.iter().filter(|b| b.kind.is_cell()).count(), 4, "{}", copied.html);
        assert_eq!(copied.html.matches("<tr>").count(), 2, "{}", copied.html);
    }

    #[test]
    fn backlog_internal_single_axis_tables_survive_copy_and_reopen() {
        let _rich = crate::compose::RichEditorScope::enabled();
        for html in ["<tr><td>A</td><td>B</td></tr>", "<tr><td>A</td></tr><tr><td>B</td></tr>"] {
            let mut body = RichBody::new(Doc::from_text(""));
            assert!(body.paste_html(html));
            let a = body.editor.doc.blocks.iter().position(|b| b.text() == "A").unwrap();
            let b = body.editor.doc.blocks.iter().position(|b| b.text() == "B").unwrap();
            body.editor.select(Pos::new(a, 0), Pos::new(b, 1));
            let copied = body.clipboard_selection().unwrap();
            let (blocks, _) = clipboard_blocks(&copied.html);
            assert_eq!(blocks.iter().filter(|b| b.kind.is_cell()).count(), 2);
            let reopened = crate::rte::html::import(&crate::rte::html::export(&Doc { blocks }));
            assert_eq!(reopened.iter().filter(|b| b.kind.is_cell()).count(), 2);
        }
    }

    #[test]
    fn backlog_empty_excel_grid_beats_a_clipboard_picture() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut body = RichBody::new(Doc::from_text(""));
        assert!(body.paste_html("<tr><td></td><td></td></tr><tr><td></td><td></td></tr>"));
        assert_eq!(body.editor.doc.blocks.iter().filter(|b| b.kind.is_cell()).count(), 4);
    }

    #[test]
    fn one_row_or_column_copied_in_excel_is_a_table_and_one_value_is_text() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let paste = |html: &str| {
            let mut body = RichBody::new(Doc::from_text("The total is  today."));
            body.editor.select(Pos::new(0, 13), Pos::new(0, 13));
            assert!(body.paste_html(html), "{html}");
            body.editor.doc.clone()
        };
        let grid = |doc: &Doc| {
            let first = doc.blocks.iter().position(|b| b.kind.is_cell())?;
            let range = doc.table_range(first)?;
            Some((doc.table_dims(&range), doc.blocks[range].iter().map(|b| b.text()).collect::<Vec<_>>()))
        };
        let texts = |list: &[&str]| list.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        // the row Excel may add for its column widths is not one of the copied rows
        let widths = "<![if supportMisalignedColumns]>\r\n <tr height=0 style='display:none'>\r\n  <td width=64></td>\r\n  <td width=64></td>\r\n  \
            <td width=64></td>\r\n </tr>\r\n <![endif]>\r\n";
        let row = "\r\n <col width=64 span=3 style='width:48pt'>\r\n <tr height=20>\r\n  <td height=20 align=right>1</td>\r\n  <td>Qty</td>\r\n  <td>Note</td>\r\n </tr>\r\n";
        let column = "\r\n <col width=64 style='width:48pt'>\r\n <tr height=20>\r\n  <td height=20>Item</td>\r\n </tr>\r\n <tr height=20>\r\n  <td height=20>Pears</td>\r\n </tr>\r\n";
        for html in [row.to_string(), format!("{row}{widths}")] {
            assert_eq!(grid(&paste(&html)), Some(((1, 3), texts(&["1", "Qty", "Note"]))), "{html}");
        }
        assert_eq!(grid(&paste(column)), Some(((2, 1), texts(&["Item", "Pears"]))));
        // one value, its cell merged over three columns or not, goes into the sentence
        for html in ["<td height=20 align=right>1,234</td>\r\n".to_string(),
            format!("\r\n <col width=64 span=3>\r\n <tr height=20>\r\n  <td colspan=3 height=20>1,234</td>\r\n </tr>\r\n{widths}")] {
            let doc = paste(&html);
            assert_eq!(doc.blocks.iter().map(|b| b.text()).collect::<Vec<_>>(), ["The total is 1,234 today."], "{html}");
        }
        // a web page's layout table of one row or column stays paragraphs
        for html in ["<table><tr><td>One</td><td>row</td></tr></table>", "<table><tr><td>a</td></tr><tr><td>b</td></tr></table>"] {
            assert_eq!(grid(&paste(html)), None, "{html}");
        }
    }

    #[test]
    fn one_right_aligned_cell_pastes_into_a_sentence() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut body = RichBody::new(Doc::from_text(""));
        assert!(body.paste_html("<table><tr><td>Item</td><td>Sum</td></tr><tr><td>Total</td><td style=\"text-align:right\">1,234</td></tr></table>"));
        let number = body.editor.doc.blocks.iter().position(|b| b.text() == "1,234").unwrap();
        assert_eq!(body.editor.doc.blocks[number].align, Align::Right);
        body.editor.select(Pos::new(number, 0), Pos::new(number, 5));
        let copied = body.clipboard_selection().unwrap();
        let mut body = RichBody::new(Doc::from_text("The total is  today."));
        body.editor.select(Pos::new(0, 13), Pos::new(0, 13));
        assert!(body.paste_html(&copied.html));
        let texts: Vec<_> = body.editor.doc.blocks.iter().map(|b| b.text()).collect();
        assert_eq!(texts, ["The total is 1,234 today."]);
        assert_eq!(body.editor.doc.blocks[0].align, Align::Left);
        // one cell copied from a spreadsheet (a table of one cell) goes in the same way
        let mut body = RichBody::new(Doc::from_text("The total is  today."));
        body.editor.select(Pos::new(0, 13), Pos::new(0, 13));
        assert!(body.paste_html("<table><tr><td style=\"text-align:right\">1,234</td></tr></table>"));
        let texts: Vec<_> = body.editor.doc.blocks.iter().map(|b| b.text()).collect();
        assert_eq!(texts, ["The total is 1,234 today."]);
    }

    #[test]
    fn a_table_pasted_into_an_empty_message_or_above_a_signature_keeps_lines_to_type_on() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let table = "<table><tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>";
        let mut body = RichBody::new(Doc::from_text(""));
        assert!(body.paste_html(table));
        let kinds: Vec<_> = body.editor.doc.blocks.iter().map(|b| b.kind.is_cell()).collect();
        assert_eq!(kinds, [false, true, true, true, true, false]);
        assert!(body.editor.doc.blocks[0].is_empty());
        // the caret is after the table
        assert_eq!(body.editor.sel.focus, Pos::new(5, 0));
        // with a signature below the empty first line
        let mut signature = Block::para("Robin");
        signature.signature = true;
        let mut body = RichBody::new(Doc { blocks: vec![Block::para(""), signature] });
        body.select(0..0);
        assert!(body.paste_html(table));
        let blocks = &body.editor.doc.blocks;
        let kinds: Vec<_> = blocks.iter().map(|b| (b.kind.is_cell(), b.signature, b.text())).collect();
        assert_eq!(kinds, [(false, false, String::new()), (true, false, "a".into()), (true, false, "b".into()),
            (true, false, "c".into()), (true, false, "d".into()), (false, false, String::new()), (false, true, "Robin".into())]);
        assert_eq!(body.editor.sel.focus, Pos::new(5, 0));
    }

    #[test]
    fn backspace_and_delete_stop_at_a_cells_edge() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let (mut body, mut gfx, style) = table_body();
        let version = body.editor.doc.clone();
        let undo = body.editor.can_undo();
        // Backspace at the start of "b", Delete at the end of "a", Backspace at the start of the
        // line after the table and Delete at the end of the line before it change nothing
        for (at, backward) in [(Pos::new(2, 0), true), (Pos::new(1, 1), false), (Pos::new(5, 0), true), (Pos::new(0, 6), false)] {
            body.editor.select(at, at);
            assert!(!body.delete(&mut gfx, style, backward, false), "{at:?}");
            assert!(!body.delete(&mut gfx, style, backward, true), "{at:?} word");
            assert_eq!(body.editor.doc, version);
            assert_eq!(body.editor.sel.focus, at);
        }
        assert_eq!(body.editor.can_undo(), undo);
        // inside a cell they still delete
        body.editor.select(Pos::new(2, 1), Pos::new(2, 1));
        assert!(body.delete(&mut gfx, style, true, false));
        assert_eq!(cells(&body), ["a", "", "c", "d"]);
    }

    #[test]
    fn page_down_keeps_the_column_and_a_composing_cell_grows_with_its_text() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let (mut body, mut gfx, tall) = table_body();
        body.prepare(&mut gfx, tall);
        // a page as tall as a table row
        let row = body.tops[3] - body.tops[1];
        let style = Style { area: Area::new(Rect::new(10.0, 10.0, 300.0, row), Face::Ui, 14.0, 1.0), ..tall };
        body.editor.select(Pos::new(2, 0), Pos::new(2, 0));
        let _ = body.navigate(&mut gfx, style, &KeyName::PageDown, false, false);
        assert_eq!(body.editor.sel.focus.b, 4, "the cell below in the same column");
        // an input method's long text in a cell: the row is as tall as the text being composed
        body.editor.select(Pos::new(3, 1), Pos::new(3, 1));
        let style = Style { area: Area::new(Rect::new(10.0, 10.0, 300.0, 400.0), Face::Ui, 14.0, 1.0), ..style };
        body.prepare(&mut gfx, style);
        let before = body.tops[5] - body.tops[3];
        let composing = body.ime.preedit(Preedit::new("かなかなかなかなかなかなかなかなかなかなかなかなかなかな".into(), None), body.ime_site());
        body.ime_outcome(composing, EditKind::Other);
        body.prepare(&mut gfx, style);
        let composed = body.layout_row(&mut gfx, style, 3).0.height();
        assert!(body.tops[5] - body.tops[3] >= composed && composed > before, "{} {composed} {before}", body.tops[5] - body.tops[3]);
    }

    #[test]
    fn many_columns_keep_their_text_inside_their_cells() {
        let _rich = crate::compose::RichEditorScope::enabled();
        for cols in [6usize, 12] {
            let row = format!("<tr>{}</tr>", "<td>Wordy</td>".repeat(cols));
            let mut body = RichBody::new(Doc::from_text(""));
            assert!(body.paste_html(&format!("<table>{row}{row}</table>")));
            let mut gfx = Gfx::new();
            // a 520-wide window at 150%: about 340 logical px of body
            let style = Style { area: Area::new(Rect::new(0.0, 0.0, 340.0, 300.0), Face::Ui, 14.0, 1.5), ..style() };
            body.prepare(&mut gfx, style);
            for i in 1..=cols {
                let cell = body.cell(i).unwrap();
                let (left, width) = body.column(style, cell);
                let layout = body.layout_row(&mut gfx, style, i).0;
                let text_left = body.row_left(style, i, &layout);
                assert!(text_left >= left && text_left + body.row_width(style, i) <= left + width + 0.01, "{cols} {i}");
                assert!(body.row_width(style, i) >= width * 0.8, "{cols}: padding leaves the text room");
            }
        }
    }

    #[test]
    fn paste_html_cleans_word_cf_html_google_docs_and_web_computed_styles() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let word = "Version:0.9\r\nStartHTML:0000000097\r\nEndHTML:0000000500\r\nStartFragment:0000000210\r\nEndFragment:0000000480\r\n\
            <html><head><style>p.MsoNormal{font-size:11pt;color:windowtext;} .Hi{color:#c00000;font-weight:bold;}</style></head><body>\
            <!--StartFragment--><p class=MsoHeading1>Title<o:p></o:p></p>\
            <p class=MsoListParagraph style='mso-list:l0 level1 lfo1'><![if !supportLists]><span style='mso-list:Ignore'>·&nbsp;</span><![endif]><span class=Hi>Gr&uuml;&szlig;e</span><o:p></o:p></p>\
            <!--EndFragment--></body></html>";
        let mut body = RichBody::new(Doc::default());
        assert!(body.paste_html(word));
        let blocks = &body.editor.doc.blocks;
        assert_eq!(blocks[0].kind, Kind::Heading(1));
        assert_eq!(blocks[0].text(), "Title");
        assert_eq!(blocks[1].kind, Kind::Bullet);
        assert_eq!(blocks[1].text(), "Grüße");
        assert!(blocks[1].runs[0].marks.bold);
        assert_eq!(blocks[1].runs[0].marks.color.as_deref(), Some("#c00000"));

        // Hidden-only HTML pastes nothing (returns false so clipboard falls through cleanly)
        let mut body = RichBody::new(Doc::default());
        assert!(!body.paste_html(r#"<div style="display:none">secret</div><button>OK</button>"#));
    }

    #[test]
    fn review_10_mdmail_own_copy_round_trips_identically_through_clipboard_blocks() {
        use crate::rte::model::{Marks, Run};
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut b1 = Block::with_text(Kind::Bullet, "Bullet 1", Marks::default());
        b1.indent = 0;
        let mut b2 = Block::with_text(Kind::Bullet, "Bullet 2", Marks::default());
        b2.indent = 1;
        let mut o1 = Block::with_text(Kind::Ordered, "Order 1", Marks::default());
        o1.indent = 0;
        let mut o2 = Block::with_text(Kind::Ordered, "Order 2", Marks::default());
        o2.indent = 1;
        let mut right_p = Block::para("Right  two\ttab\nline2");
        right_p.align = Align::Right;
        let mut center_p = Block::para("Centered");
        center_p.align = Align::Center;
        let mut justify_p = Block::para("Justified");
        justify_p.align = Align::Justify;
        let mut styled_p = Block::new(Kind::Para);
        styled_p.runs = vec![
            Run { text: "plain-link ".into(), marks: Marks { link: Some("https://example.test/a".into()), ..Default::default() } },
            Run { text: "colored-link ".into(), marks: Marks { link: Some("https://example.test/b".into()), color: Some("#c00000".into()), ..Default::default() } },
            Run { text: "hl ".into(), marks: Marks { highlight: Some("#fef08a".into()), ..Default::default() } },
            Run { text: "s10 ".into(), marks: Marks { size: Some(10), ..Default::default() } },
            Run { text: "s13 ".into(), marks: Marks { size: Some(13), ..Default::default() } },
            Run { text: "s15 ".into(), marks: Marks { size: Some(15), ..Default::default() } },
            Run { text: "s16 ".into(), marks: Marks { size: Some(16), ..Default::default() } },
            Run { text: "s20 ".into(), marks: Marks { size: Some(20), ..Default::default() } },
            Run { text: "nearblack ".into(), marks: Marks { color: Some("#222222".into()), ..Default::default() } },
            Run { text: "white ".into(), marks: Marks { color: Some("#ffffff".into()), ..Default::default() } },
            Run { text: "biusc".into(), marks: Marks { bold: true, italic: true, underline: true, strike: true, code: true, ..Default::default() } },
        ];
        // Table with header row and a merged cell representation (spanned empty neighbor cell)
        let mut table_blocks = vec![
            Block::with_text(Kind::cell(0, 0, 0, true), "Col A", Marks::default()),
            Block::with_text(Kind::cell(0, 0, 1, true), "Col B", Marks::default()),
            Block::with_text(Kind::cell(0, 1, 0, false), "Merged", Marks::default()),
            Block::with_text(Kind::cell(0, 1, 1, false), "", Marks::default()),
        ];
        table_blocks[2].align = Align::Right;

        let mut blocks = vec![
            Block::with_text(Kind::Heading(1), "H1", Marks::default()),
            Block::with_text(Kind::Heading(2), "H2", Marks::default()),
            Block::with_text(Kind::Heading(3), "H3", Marks::default()),
            Block::with_text(Kind::Quote, "Quoted line", Marks::default()),
            Block::with_text(Kind::Code, "let a = 1;\n  let b = 2;", Marks::default()),
            b1, b2, o1, o2,
            Block::para(""),
            right_p, center_p, justify_p, styled_p,
            Block::para(""),
            Block::para("After empty"),
        ];
        blocks.append(&mut table_blocks);

        let exported = crate::rte::html::export(&Doc { blocks });
        // Also check Windows CF_HTML-wrapped, macOS arboard-wrapped, and merged-cell mdmail copies
        let cf_wrapped = format!("Version:1.0\r\nStartHTML:0000000097\r\nEndHTML:0000000097\r\nStartFragment:0000000097\r\nEndFragment:0000000097\r\n<html><body><!--StartFragment-->{exported}<!--EndFragment--></body></html>");
        let macos_wrapped = format!("<html><head><meta charset=\"utf-8\"></head><body class=\"paste\">{exported}</body></html>");
        let merged_own = format!(
            "{}<table><tr><th>H1</th><th>H2</th></tr><tr><td colspan=\"2\">Wide</td></tr></table></div>",
            crate::rte::html::BODY_WRAPPER
        );
        for sample in [exported.as_str(), cf_wrapped.as_str(), macos_wrapped.as_str(), merged_own.as_str()] {
            let (legacy_frag, legacy_excel) = crate::rte::clipboard_source(sample);
            let expected = finalize_clipboard_blocks(crate::rte::html::import(&legacy_frag), legacy_excel);
            let actual = clipboard_blocks(sample);
            assert_eq!(actual, expected, "mdmail own copy differed on paste");
        }
        // Spot-check that sizes 13/15/16, near-black and white colours survived untouched
        let (got, _) = clipboard_blocks(&exported);
        let styled = got.iter().find(|b| b.text().contains("nearblack")).unwrap();
        for (txt, sz) in [("s10", 10), ("s13", 13), ("s15", 15), ("s16", 16), ("s20", 20)] {
            assert!(styled.runs.iter().any(|r| r.text.contains(txt) && r.marks.size == Some(sz)), "{txt}: {:?}", styled.runs);
        }
        assert!(styled.runs.iter().any(|r| r.text.contains("nearblack") && r.marks.color.as_deref() == Some("#222222")));
        assert!(styled.runs.iter().any(|r| r.text.contains("white") && r.marks.color.as_deref() == Some("#ffffff")));
    }

    /// Only on GitHub's machines: anywhere else it would replace what the user has copied.
    #[cfg(windows)]
    #[test]
    fn the_windows_clipboard_gives_back_the_whole_html() {
        if std::env::var_os("GITHUB_ACTIONS").is_none() { return; }
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut body = RichBody::new(Doc::default());
        assert!(body.paste_html("<h1>Müller</h1><p>Plain <b>bold</b></p><ul><li>One</li></ul>"));
        let html = crate::rte::html::export(&body.editor.doc);
        let mut clipboard = arboard::Clipboard::new().unwrap();
        clipboard.set_html(html.as_str(), Some("plain")).unwrap();
        let raw = crate::platform::with_clipboard_html(|raw| String::from_utf8(raw.to_vec()).unwrap()).expect("HTML Format");
        assert!(raw.contains("StartFragment:") && raw.contains(&html), "{raw}");
        let ClipboardHtml::Ready(read) = read_clipboard_html(&mut clipboard) else { panic!("no HTML read") };
        assert_eq!(clipboard_blocks(&read), clipboard_blocks(&html));
    }

    #[test]
    fn pasted_colours_are_readable_on_the_dark_page() {
        use crate::ui::calendar_page::contrast;
        let (dark, light) = (mdshared_ui::theme::DARK, mdshared_ui::theme::LIGHT);
        let (yellow, heading, red) = ([255, 255, 0], [0x2f, 0x54, 0x96], [0xc0, 0, 0]);
        // marked words, as from Word: dark on the yellow
        let ink = shown_ink(None, Some(yellow), dark.text, dark.page).expect("an ink of its own");
        assert!(contrast(ink, yellow) >= 4.5);
        for color in [heading, red, [0x05, 0x63, 0xc1]] {
            let shown = shown_ink(Some(color), None, dark.text, dark.page).unwrap();
            assert!(contrast(shown, dark.page) >= 4.5 && shown != color, "{shown:?}");
            // on the light page every colour is what the message says
            assert_eq!(shown_ink(Some(color), None, light.text, light.page), Some(color));
        }
        assert_eq!(shown_ink(None, Some(yellow), light.text, light.page), None);
        assert_eq!(shown_ink(None, None, dark.text, dark.page), None);
        // a label keeps the pair of colours it came with
        assert_eq!(shown_ink(Some([255; 3]), Some([0xff, 0x80, 0]), dark.text, dark.page), Some([255; 3]));
    }

    #[test]
    fn review_11_empty_windows_html_format_falls_back_to_tsv_table() {
        let _rich = crate::compose::RichEditorScope::enabled();
        for empty in [
            b"".as_slice(),
            b"\0\0",
            b"   \r\n",
            b"Version:0.9\r\nStartHTML:0000000097\r\nEndHTML:0000000145\r\nStartFragment:0000000120\r\nEndFragment:0000000120\r\n<html><body><!--StartFragment--><!--EndFragment--></body></html>",
        ] {
            assert_eq!(classify_cf_html(empty), ClipboardHtml::None);
        }
        // When ClipboardHtml::None is returned, the TSV fallback builds a 2x2 table
        let mut body = RichBody::new(Doc::default());
        let table = tsv_table("Item\tQty\nApples\t3").expect("TSV grid");
        assert!(body.insert_pasted(table, false));
        assert_eq!(cells(&body), ["Item", "Qty", "Apples", "3"]);
    }

    #[test]
    fn table_column_widths_natural_proportional_shrink_floor_and_unsized() {
        let approx = |a: f32, b: f32| (a - b).abs() < 0.05;
        // Natural width when it fits the editor
        let natural = layout_table_columns(&[64, 64, 80], 600.0);
        assert!(approx(natural[0].0, 0.0) && approx(natural[0].1, 64.0));
        assert!(approx(natural[1].0, 64.0) && approx(natural[1].1, 64.0));
        assert!(approx(natural[2].0, 128.0) && approx(natural[2].1, 80.0));
        // Shrinks in proportion when it does not fit
        let shrunk = layout_table_columns(&[400, 200, 200], 400.0);
        assert!(approx(shrunk[0].1, 200.0) && approx(shrunk[1].1, 100.0) && approx(shrunk[2].1, 100.0));
        // Keeps a readable floor on narrow columns while fitting inside avail
        let floored = layout_table_columns(&[10, 1000], 500.0);
        assert!(approx(floored[0].1, MIN_COL_W) && approx(floored[1].1, 500.0 - MIN_COL_W));
        assert!(approx(floored[1].0 + floored[1].1, 500.0));
        // Very narrow column in a fitting table still stays readable
        let narrow_fit = layout_table_columns(&[8, 120], 600.0);
        assert!(approx(narrow_fit[0].1, MIN_COL_W) && approx(narrow_fit[1].1, 120.0));
        // Unsized table keeps equal columns capped at CONTENT_MAX as today
        let plain = RichBody::new(Doc { blocks: vec![
            Block::with_text(Kind::cell(0, 0, 0, false), "A", Default::default()),
            Block::with_text(Kind::cell(0, 0, 1, false), "B", Default::default()),
        ] });
        let style = Style {
            area: Area::new(Rect::new(0.0, 0.0, 900.0, 400.0), mdshared_ui::gfx::Face::Ui, 14.0, 1.0),
            colors: AreaColors::from_palette(&mdshared_ui::theme::LIGHT),
            link: mdshared_ui::theme::LIGHT.accent,
            paper: mdshared_ui::theme::LIGHT.page,
        };
        let first = plain.editor.doc.blocks.iter().position(|b| b.kind.is_cell()).unwrap();
        let c0 = plain.column(style, plain.cell(first).unwrap());
        let c1 = plain.column(style, plain.cell(first + 1).unwrap());
        assert!(approx(c0.1, CONTENT_MAX / 2.0) && approx(c1.0, CONTENT_MAX / 2.0));
        // Sized table takes its natural width when it fits and shrinks when narrow
        let sized = RichBody::new(Doc { blocks: vec![
            Block::with_text(Kind::Cell { table: 0, row: 0, col: 0, header: false, width: 200, look: None }, "A", Default::default()),
            Block::with_text(Kind::Cell { table: 0, row: 0, col: 1, header: false, width: 100, look: None }, "B", Default::default()),
        ] });
        let f = sized.editor.doc.blocks.iter().position(|b| b.kind.is_cell()).unwrap();
        assert!(approx(sized.column(style, sized.cell(f).unwrap()).1, 200.0));
        assert!(approx(sized.column(style, sized.cell(f + 1).unwrap()).1, 100.0));
        let narrow = Style { area: Area::new(Rect::new(0.0, 0.0, 158.0, 400.0), mdshared_ui::gfx::Face::Ui, 14.0, 1.0), ..style };
        assert!(approx(sized.column(narrow, sized.cell(f).unwrap()).1, 100.0));
        assert!(approx(sized.column(narrow, sized.cell(f + 1).unwrap()).1, 50.0));
    }

    #[test]
    fn cell_colours_and_borders_keep_contrast_in_dark_mode() {
        use crate::ui::calendar_page::contrast;
        let (dark, light) = (mdshared_ui::theme::DARK, mdshared_ui::theme::LIGHT);
        let (yellow, light_blue, navy, dark_red, black, white) = (
            [255, 255, 0], [0xd9, 0xe2, 0xf3], [0x1f, 0x38, 0x64], [0x9c, 0x00, 0x06], [0, 0, 0], [255, 255, 255],
        );
        // Plain text on light cell fills switches to dark ink in dark mode
        for bg in [yellow, light_blue] {
            let ink = shown_ink(None, Some(bg), dark.text, dark.page).expect("dark ink on light cell");
            assert!(contrast(ink, bg) >= 4.5, "{ink:?} on {bg:?}");
        }
        // White text on dark navy cell stays white
        assert_eq!(shown_ink(Some(white), Some(navy), dark.text, dark.page), Some(white));
        // Dark red text on uncoloured cell is lightened in dark mode, unchanged in light mode
        let tint = shown_ink(Some(dark_red), None, dark.text, dark.page).unwrap();
        assert!(contrast(tint, dark.page) >= 4.5);
        assert_eq!(shown_ink(Some(dark_red), None, light.text, light.page), Some(dark_red));
        // Black borders on dark page are lightened so they show, while on yellow cells or light mode they stay black
        let b_dark = shown_border(black, None, dark.page);
        assert!(contrast(b_dark, dark.page) >= 3.0 && b_dark != black, "{b_dark:?}");
        assert_eq!(shown_border(black, Some(yellow), dark.page), black);
        assert_eq!(shown_border(black, None, light.page), black);
    }

    #[test]
    fn merged_cells_share_width_and_hit_target_until_a_covered_slot_is_edited() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut body = RichBody::new(Doc::default());
        assert!(body.paste_html("<table><tr><td colspan=2>Title</td><td rowspan=2>Side</td></tr><tr><td>A</td><td>B</td></tr></table>"));
        let start = body.editor.doc.blocks.iter().position(|b| b.kind.is_cell()).unwrap();
        let style = style();
        let (_, width) = body.column(style, body.cell(start).unwrap());
        let (_, single) = body.column(style, body.cell(start + 3).unwrap());
        assert!((width - 2.0 * single).abs() < 0.1);
        assert_eq!(body.cell_at_x(style, start, 1.5 * single), start);
        assert_eq!(body.cell_at_x(style, start + 3, 2.5 * single), start + 2);
        body.editor.doc.blocks[start + 1].insert(0, "Added", &Default::default());
        let sent = crate::rte::html::export(&body.editor.doc);
        assert!(sent.contains("Added") && !sent.contains("colspan") && sent.contains("rowspan"));
    }

    #[test]
    fn copied_excel_table_inside_mdmail_keeps_widths_and_looks() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let excel = "Version:1.0\r\nStartHTML:0000000105\r\nEndHTML:0000000900\r\nStartFragment:0000000250\r\nEndFragment:0000000800\r\n\
            <html><head><style><!--td{border:none;}.h{background:#4472C4;color:white;font-weight:700;border-bottom:2px solid #000000;}--></style></head>\
            <body><table><!--StartFragment--><col width=150><col width=75>\
            <tr><td class=h>Item</td><td class=h>Qty</td></tr>\
            <tr><td>Apples</td><td align=right>3</td></tr>\
            <!--EndFragment--></table></body></html>";
        let mut a = RichBody::new(Doc::default());
        assert!(a.paste_html(excel));
        a.select(0..a.text().len());
        let copied = a.copied_html().expect("copied html");
        let mut b = RichBody::new(Doc::default());
        assert!(b.paste_html(&copied));
        let cells_of = |body: &RichBody| body.editor.doc.blocks.iter().filter(|x| x.kind.is_cell()).cloned().collect::<Vec<_>>();
        assert_eq!(cells_of(&b), cells_of(&a));
        assert_eq!(cells_of(&b)[0].kind.cell_width(), 150);
        assert_eq!(cells_of(&b)[1].kind.cell_width(), 75);
        assert_eq!(cells_of(&b)[0].kind.cell_look().and_then(|l| l.bg), Some([0x44, 0x72, 0xc4]));
    }

    #[test]
    fn borderless_cells_get_faint_editor_guides_under_real_borders_without_changing_export() {
        use crate::rte::model::{Border, CellLook};
        let _rich = crate::compose::RichEditorScope::enabled();
        for pal in [&mdshared_ui::theme::LIGHT, &mdshared_ui::theme::DARK] {
            let guide = mdshared_ui::gfx::mix(pal.page, pal.line, 0.5);
            // Borderless Excel cell: all 4 sides get 1 px faint guides at priority 0
            let mut edges = Vec::new();
            cell_border_edges(0.0, 0.0, 80.0, 24.0, [None; 4], None, pal, &mut edges);
            assert_eq!(edges.len(), 4);
            assert!(edges.iter().all(|(_, c, prio)| *c == guide && *prio == 0));

            // Shared seam: left cell has a 2 px right border, right cell has border-left:none ->
            // after sorting by priority, the real border draws after (over) the faint guide.
            let mut seam = Vec::new();
            let real = Some(Border { width: 2, color: [0, 0, 0] });
            cell_border_edges(0.0, 0.0, 80.0, 24.0, [None, real, None, None], None, pal, &mut seam);
            cell_border_edges(80.0, 0.0, 80.0, 24.0, [None; 4], None, pal, &mut seam);
            seam.sort_by_key(|(_, _, w)| *w);
            assert_eq!(seam.last().unwrap().2, 2);
            assert_eq!(seam.last().unwrap().1, shown_border([0, 0, 0], None, pal.page));
        }
        // Sent HTML still emits border:none (no editor guide lines in exported mail)
        let look = Some(Arc::new(CellLook { borders: Some([None; 4]), ..Default::default() }));
        let doc = Doc { blocks: vec![
            Block::with_text(Kind::Cell { table: 0, row: 0, col: 0, header: false, width: 80, look: look.clone() }, "A", Default::default()),
            Block::with_text(Kind::Cell { table: 0, row: 0, col: 1, header: false, width: 80, look }, "B", Default::default()),
        ] };
        let html = crate::rte::html::export(&doc);
        assert!(html.contains("border:none;") && !html.contains("1px solid"), "{html}");
    }
}
