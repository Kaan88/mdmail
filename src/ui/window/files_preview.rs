//! Files' dark preview surface and its account-scoped thumbnail and preview workers. The same
//! surface previews a mail attachment over the reader (`preview_att_value`): the same kinds, caps
//! and safety, with Download and "Open in another app" acting on the attachment.

use super::*;
use crate::files_view::{self as model, Kind, Shown};
use crate::ui::webview::{self, FileFailure, LinkAct, MailWeb, Place, WebEvent};
use mdshared_md_core::model::{BlockKind, SpanKind, NONE};
use mdshared_md_render::{DocumentRenderer, Options as MdOptions, DARK, LIGHT};
use mdshared_ui::gfx::Wrap;
use mdshared_ui::theme::Palette;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Control { Close, Previous, Next, Download, Open, Details, Fit, Actual, ZoomIn, ZoomOut, Rotate, More, MarkdownWidth, Image(usize) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewAction { Details, Rotate }

fn compact_image_toolbar(width: f32) -> bool { width < 620.0 }

#[derive(Default)]
struct ImageView {
    /// Device pixels per source pixel. None follows the viewport.
    zoom: Option<f32>,
    pan: (f32, f32),
    drag: Option<(f32, f32)>,
}

impl ImageView {
    fn fit(area: Rect, size: (f32, f32), dpi: f32) -> f32 {
        (area.w / size.0).min(area.h / size.1) * dpi
    }

    fn dimensions(&self, area: Rect, size: (f32, f32), dpi: f32) -> (f32, f32) {
        let scale = self.zoom.unwrap_or_else(|| Self::fit(area, size, dpi)) / dpi;
        (size.0 * scale, size.1 * scale)
    }

    fn constrain(&mut self, area: Rect, size: (f32, f32), dpi: f32) {
        let (w, h) = self.dimensions(area, size, dpi);
        let dx = ((w - area.w) / 2.0).max(0.0);
        let dy = ((h - area.h) / 2.0).max(0.0);
        self.pan = (self.pan.0.clamp(-dx, dx), self.pan.1.clamp(-dy, dy));
    }

    fn rect(&self, area: Rect, size: (f32, f32), dpi: f32) -> Rect {
        let (w, h) = self.dimensions(area, size, dpi);
        Rect::new(area.cx() + self.pan.0 - w / 2.0, area.cy() + self.pan.1 - h / 2.0, w, h)
    }

    fn zoom_by(&mut self, area: Rect, size: (f32, f32), dpi: f32, factor: f32, anchor: (f32, f32)) {
        let fit = Self::fit(area, size, dpi);
        let old = self.zoom.unwrap_or(fit);
        let zoom = (old * factor).clamp(fit.min(0.25), fit.max(8.0));
        let ratio = zoom / old;
        let (x, y) = (anchor.0 - area.cx(), anchor.1 - area.cy());
        self.pan = (x - (x - self.pan.0) * ratio, y - (y - self.pan.1) * ratio);
        self.zoom = Some(zoom);
        self.constrain(area, size, dpi);
    }

    fn drag_to(&mut self, point: (f32, f32), area: Rect, size: (f32, f32), dpi: f32) {
        if let Some(last) = self.drag.replace(point) {
            self.pan.0 += point.0 - last.0;
            self.pan.1 += point.1 - last.1;
            self.constrain(area, size, dpi);
        }
    }
}

#[derive(Default)]
struct TextLayout {
    width: f32,
    height: f32,
    lines: Vec<(std::ops::Range<usize>, f32, f32)>,
}

/// A mail attachment the preview shows (opened from the reader): the message it is in and the
/// attachment as that message lists it (Download and Open act on it).
#[derive(Clone)]
pub(super) struct AttSource { msg: String, value: Value }

pub(super) struct FilePreview {
    /// The view the preview belongs to: Files, or Mail for an attachment's (it closes when the
    /// window shows another).
    home: RailItem,
    att: Option<AttSource>,
    login: String,
    key: String,
    name: String,
    sub: String,
    order: Vec<String>,
    seq: u64,
    shown: Option<Shown>,
    slot: Rect,
    use_web: bool,
    start_web: bool,
    navigation_posted: bool,
    /// The preview's own frame (its dark stage, "Loading preview…") was on screen before the view
    /// came over it: never a native view over the Files list behind (R5).
    shell_presented: bool,
    web_error: Option<String>,
    still: Option<crate::ui_types::Raster>,
    covered_still: Option<crate::ui_types::Raster>,
    cover_capture: Option<u64>,
    text_layout: TextLayout,
    fallback_text: Option<String>,
    text_draw_us: u128,
    /// The rendered Markdown page of an .md file (`Shown::Markdown`), kept between frames.
    md: Option<Md>,
    shot: Option<(u64, std::path::PathBuf, std::sync::mpsc::Sender<String>)>,
    scroll: f32,
    scroll_limit: f32,
    text_bar: kit::scroll::Scroll,
    text_extent: Option<kit::scroll::Extent>,
    image_view: ImageView,
    details: bool,
    hits: Vec<(Control, Rect)>,
    pressed: Option<Control>,
    /// The link last opened from the page and when (`repeated_link`).
    last_link: Option<(String, std::time::Instant)>,
}

/// How soon the same link from the preview's page counts as the same click.
const LINK_REPEAT: std::time::Duration = std::time::Duration::from_millis(500);

/// Whether `url` is the link just opened from the preview's page (the same address within
/// `LINK_REPEAT`): one click in a PDF can reach the app from the engine's navigation hook and
/// its new-window hook both, and opens once. Else it is noted as the last.
fn repeated_link(last: &mut Option<(String, std::time::Instant)>, url: &str, now: std::time::Instant) -> bool {
    if last.as_ref().is_some_and(|(u, at)| u == url && now.saturating_duration_since(*at) < LINK_REPEAT) { return true; }
    *last = Some((url.to_string(), now));
    false
}

impl FilePreview {
    fn new(login: String, key: String, name: String, sub: String, order: Vec<String>, seq: u64) -> Self {
        FilePreview {
            home: RailItem::Files, att: None,
            login, key, name, sub, order, seq, shown: None, slot: Rect::default(), use_web: false, start_web: false, navigation_posted: false, shell_presented: false,
            web_error: None, still: None, covered_still: None, cover_capture: None, text_layout: TextLayout::default(),
            fallback_text: None, text_draw_us: 0, md: None, shot: None,
            scroll: 0.0, scroll_limit: 0.0, text_bar: kit::scroll::Scroll::new("files-preview-bar"), text_extent: None, image_view: ImageView::default(), details: false, hits: vec![], pressed: None, last_link: None,
        }
    }

    fn gallery_step(&self, key: String, name: String, sub: String, seq: u64) -> Self {
        let mut next = Self::new(self.login.clone(), key, name, sub, self.order.clone(), seq);
        next.details = self.details;
        next.image_view.zoom = self.image_view.zoom;
        next
    }

    /// The preview's page was let go of (layers were turned off, `files_forget_layered`): the
    /// same file starts again in the page made in its place. `pdf`: a PDF's bytes taken back from
    /// the old page (they went to it when it started, `files_start_web`). True when the file
    /// can start again (a document keeps its page; a PDF needs its bytes); else the preview says
    /// it stopped. A capture asked of the old page never comes: it is answered now.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn restart_web(&mut self, pdf: Option<Vec<u8>>) -> bool {
        if let (Some(Shown::Pdf(bytes)), Some(back)) = (self.shown.as_mut(), pdf) {
            if bytes.is_empty() { *bytes = back; }
        }
        let ready = match &self.shown {
            Some(Shown::Pdf(bytes)) => !bytes.is_empty(),
            Some(Shown::Doc { .. }) => true,
            _ => false,
        };
        if let Some((_, _, reply)) = self.shot.take() { let _ = reply.send("error the Files preview was made again before the capture".into()); }
        self.cover_capture = None;
        self.covered_still = None;
        self.navigation_posted = false;
        // the new page comes over the preview's own frame first (R5)
        self.shell_presented = false;
        self.use_web = ready;
        self.start_web = ready;
        self.web_error = (!ready).then(|| "The preview stopped. Open the file again.".to_string());
        ready
    }

    /// What `files_start_web` hands the page: the document, or the PDF's bytes (moved out:
    /// the page keeps them until it goes, `MailWeb::take_file_pdf`).
    fn start_input(&mut self) -> Option<(Option<&str>, Option<Vec<u8>>)> {
        match self.shown.as_mut() {
            Some(Shown::Doc { page, .. }) => Some((Some(page.as_str()), None)),
            Some(Shown::Pdf(bytes)) => Some((None, Some(std::mem::take(bytes)))),
            _ => None,
        }
    }

    fn at(&self, x: f32, y: f32) -> Option<Control> {
        self.hits.iter().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h)
    }

    fn neighbour(&self, next: bool) -> Option<String> {
        let (prev, following) = model::neighbours(&self.order, &self.key);
        if next { following } else { prev }
    }

    fn image(&self) -> bool { matches!(self.shown, Some(Shown::Image(_))) }

    fn image_size(&self) -> Option<(f32, f32)> {
        let Some(Shown::Image(image)) = &self.shown else { return None; };
        Some((image.width() as f32, image.height() as f32))
    }

    fn can_grab(&self, point: (f32, f32), dpi: f32) -> bool {
        let Some(size) = self.image_size() else { return false; };
        let rect = self.image_view.rect(self.slot, size, dpi);
        self.slot.contains(point.0, point.1) && rect.contains(point.0, point.1)
            && (rect.w > self.slot.w + 0.5 || rect.h > self.slot.h + 0.5)
    }

    fn image_zoom(&mut self, dpi: f32, factor: f32, anchor: (f32, f32)) {
        if let Some(size) = self.image_size() {
            let anchor = if self.slot.contains(anchor.0, anchor.1) { anchor } else { (self.slot.cx(), self.slot.cy()) };
            self.image_view.zoom_by(self.slot, size, dpi, factor, anchor);
        }
    }

    /// The link under the point in a rendered Markdown page: its URL and the text it shows
    /// (the app asks about a link whose text names another address). The point mapped into the
    /// page's coordinates (the column, plus the scroll) and hit-tested in the renderer's
    /// layout. None on a cut file (the plain text view) or outside the page.
    fn md_link_at(&mut self, x: f32, y: f32) -> Option<(String, String)> {
        if !matches!(&self.shown, Some(Shown::Markdown(_, false))) { return None; }
        let md = self.md.as_mut()?;
        let (col, scale) = (md.col, md.scale);
        if !col.contains(x, y) { return None; }
        let options = md.options();
        let hit = md.renderer.hit_test(&md.doc, &options, (x - col.x + md.left) * scale, (y - col.y + self.scroll) * scale)?;
        let link = hit.link?;
        let url = md.doc.str(md.doc.links[link as usize].dest).to_string();
        let text = md_link_text(&md.doc, hit.block, link);
        Some((url, text))
    }

    /// The rendered Markdown page still has estimates to measure between frames.
    pub(super) fn refining(&self) -> bool {
        matches!(&self.shown, Some(Shown::Markdown(text, false)) if !text.is_empty())
            && self.md.as_ref().is_some_and(|md| md.refining)
    }

    pub(super) fn gallery_height(&self) -> f32 {
        if self.image() && self.order.len() > 1 { 84.0 } else { 0.0 }
    }

    fn wheel(&mut self, by: f32) {
        self.scroll = (self.scroll + by).clamp(0.0, self.scroll_limit);
    }

    fn scroll_wheel(&mut self, dx: f32, dy: f32, shift: bool) {
        if let Some(md) = self.md.as_mut().filter(|md| md.width > md.col.w) {
            md.scroll_horizontal(if shift && dx == 0.0 { -dy } else { -dx });
            if shift { return; }
        }
        self.wheel(-dy);
    }

    fn scale_label(&self, area: Rect, dpi: f32) -> Option<String> {
        let size = self.image_size()?;
        let zoom = self.image_view.zoom.unwrap_or_else(|| ImageView::fit(area, size, dpi));
        Some(format!("{:.0}%", zoom * 100.0))
    }

    fn draw(&mut self, p: &mut Painter, f: &Frame, pointer: (f32, f32), mut page: Option<&mut Page>, notice_height: f32, pal: &Palette) {
        self.hits.clear();
        self.text_extent = None;
        let window = Rect::new(0.0, 0.0, f.content.right(), f.content.bottom());
        // the window's title row stays its own (dimmed, not written over): the preview's header
        // starts under it
        let r = Rect::new(0.0, f.title.bottom(), window.w, (window.h - f.title.bottom()).max(0.0));
        let head = Rect::new(r.x, r.y, r.w, 52.0);
        let stage = Rect::new(r.x, head.bottom(), r.w, (r.h - head.h).max(1.0));
        let strip_h = self.gallery_height();
        let image = self.image();
        let lone_image = image && self.order.len() <= 1;
        let details = if self.details {
            (if image { stage.w * 0.32 } else { stage.w }).min(280.0)
        } else { 0.0 };
        let side_pad = if lone_image { 14.0 } else { 64.0 };
        let mut body = Rect::new(stage.x + side_pad, stage.y + 14.0, (stage.w - details - 2.0 * side_pad).max(1.0), (stage.h - strip_h - 28.0).max(1.0));
        if self.use_web { body.h = (r.bottom() - notice_height - body.y).clamp(0.0, body.h); }
        // a dark scrim over the dark theme, the page's own colour over the light one
        // (the title row is dimmed less: it stays readable, and its buttons are still the window's)
        let bar = Rect::new(0.0, 0.0, window.w, r.y);
        for (area, a) in [(bar, 0.6), (r, 0.94)] {
            if pal.dark { p.fill_a(area, [0, 0, 0], a); } else { p.fill_a(area, pal.page, a); }
        }
        p.icon(icons::IMAGE, 16.0, r.x + 26.0, head.cy(), pal.text);
        let pos = self.order.iter().position(|key| key == &self.key).map_or(1, |i| i + 1);
        let position = if self.att.is_some() { self.sub.clone() } else { format!("{pos} of {} · {}", self.order.len(), self.sub) };
        let compact = self.image() && compact_image_toolbar(r.w);
        let mut right = r.right() - 12.0;
        for (id, label, icon, w) in [
            (Control::Close, "Close", icons::CROSS, 32.0),
            (Control::More, "More actions", icons::MORE, 32.0),
            (Control::Details, "Details", icons::INFO, 32.0),
            (Control::Download, "Download", icons::DOWNLOAD, 32.0),
            (Control::Open, "Open in another app", icons::EXTERNAL, 32.0),
            (Control::Rotate, "Rotate", icons::RELOAD, 32.0),
            (Control::ZoomIn, "Zoom in", icons::PLUS, 32.0),
            (Control::ZoomOut, "Zoom out", "M3 8h10", 32.0),
            (Control::Actual, "100%", "", 52.0),
            (Control::Fit, "Fit", "", 42.0),
        ] {
            if !self.image() && !matches!(id, Control::Close | Control::Details | Control::Download | Control::Open) { continue; }
            // an attachment can also open in the system's app (a file in Files downloads)
            if id == Control::Open && self.att.is_none() { continue; }
            if (id == Control::More && !compact) || (compact && matches!(id, Control::Rotate | Control::Details)) { continue; }
            right -= w;
            self.button(p, pal, id, Rect::new(right, head.y + 12.0, w, 32.0), label, icon, pointer);
            right -= 6.0;
        }
        if let Some(md) = self.md.as_ref().filter(|md| md.has_tables && !md.tables_only) {
            let label = if md.wide { "Reading width" } else { "Wide tables" };
            let w = 120.0;
            right -= w;
            self.button(p, pal, Control::MarkdownWidth, Rect::new(right, head.y + 12.0, w, 32.0), label, "", pointer);
            right -= 6.0;
        }
        if let Some(label) = self.scale_label(body, p.scale) {
            let label = format!("Zoom {label}");
            p.text_right(Face::Ui, 12.0, right - 8.0, head.cy(), &label, pal.muted);
            right -= p.measure(Face::Ui, 12.0, &label) + 16.0;
        }
        let name_x = r.x + 43.0;
        let name_w = p.measure(Face::Semibold, 14.0, &self.name)
            .min((r.w * 0.30).max(40.0)).min((right - name_x).max(0.0));
        p.text(Face::Semibold, 14.0, name_x, head.cy(), &self.name, pal.text, name_w);
        if r.w >= 580.0 {
            let x = r.x + 53.0 + name_w;
            p.text(Face::Ui, 12.0, x, head.cy(), &position, pal.muted, (right - x).max(0.0));
        }
        self.slot = body;
        match &self.shown {
            Some(Shown::Image(image)) => {
                let size = (image.width() as f32, image.height() as f32);
                self.image_view.constrain(body, size, p.scale);
                let rect = self.image_view.rect(body, size, p.scale);
                let clip = p.clip(body);
                p.image(image.as_raw(), image.width(), image.height(), rect, 4.0, 1.0);
                p.restore(clip);
            }
            Some(Shown::Text(text, cut)) => {
                let note = if *cut { model::CUT_NOTE } else if text.is_empty() { "This file is empty." } else { "" };
                let start = std::time::Instant::now();
                self.text_extent = Some(Self::draw_text(p, pal, body, text, note, &mut self.scroll, &mut self.text_layout));
                self.text_draw_us = start.elapsed().as_micros();
            }
            Some(Shown::Markdown(text, cut)) => {
                // the toolkit's rendered page when the document is whole (the renderer lays a
                // whole page out); a cut file keeps the plain text view with its note, as does
                // a page the renderer cannot draw
                let extent = if !*cut && !text.is_empty() {
                    Self::draw_md(&mut self.md, p, pal, body, text, &mut self.scroll, &mut self.scroll_limit)
                } else { None };
                let note = if *cut { model::CUT_NOTE } else if text.is_empty() { "This file is empty." } else { "" };
                self.text_extent = Some(extent.unwrap_or_else(|| Self::draw_text(p, pal, body, text, note, &mut self.scroll, &mut self.text_layout)));
            }
            Some(Shown::Error(err)) => p.text_center(Face::Ui, 14.0, body, err, pal.text),
            Some(shown @ (Shown::Pdf(_) | Shown::Doc { .. })) if self.use_web => {
                // the stage colour, the view's own background too (`webview::file_stage_bg`): the
                // view shows it until the document has drawn, the colour that document starts in (R5)
                p.fill(body, crate::ui::webview::rgb_of(crate::ui::webview::file_stage_bg(matches!(shown, Shown::Pdf(_)))));
                p.text_center(Face::Ui, 14.0, body, "Loading preview…", [96, 96, 96]);
                if let Some(still) = self.still.as_ref().or(self.covered_still.as_ref()) { crate::ui::reader_pane::draw_still(p, still.as_raw(), still.width(), still.height(), body); }
            }
            Some(Shown::Doc { body: html, head, cut, .. }) => {
                let text = self.fallback_text.get_or_insert_with(|| model::doc_text(html, head.as_ref()));
                let error = if cfg!(target_os = "linux") { "WebKitGTK could not display this document." } else { "WebView2 could not display this document." };
                let note = if *cut { model::CUT_NOTE } else { error };
                self.text_extent = Some(Self::draw_text(p, pal, body, text, note, &mut self.scroll, &mut self.text_layout));
            }
            Some(Shown::Pdf(_)) => p.text_center(Face::Ui, 14.0, body, if cfg!(target_os = "linux") {
                "WebKitGTK could not display this PDF. Download it to open it."
            } else { "WebView2 could not display this PDF. Download it to open it." }, pal.text),
            None => p.text_center(Face::Ui, 14.0, body, "Loading preview…", pal.muted),
        }
        if let Some(extent) = self.text_extent {
            self.scroll_limit = (extent.content - extent.view).max(0.0) as f32;
            self.text_bar.draw(p, pal, extent, false);
        }
        if let Some(md) = &self.md {
            if let Some((track, thumb)) = md.horizontal_bar() {
                mdshared_ui::scroll::draw_hscrollbar(p, pal, track, thumb,
                    track.contains(pointer.0, pointer.1) || md.bar.held().is_some());
            }
        }
        let y = body.cy() - 20.0;
        for (control, next, x, icon) in [
            (Control::Previous, false, body.x - 64.0, icons::CHEV_LEFT),
            (Control::Next, true, body.right() + 24.0, icons::CHEV_RIGHT),
        ] {
            if lone_image { break; }
            let rect = Rect::new(x, y, 40.0, 40.0);
            let enabled = self.neighbour(next).is_some();
            let ix = kit::Ix::of(rect.contains(pointer.0, pointer.1), self.pressed == Some(control)).disabled(!enabled);
            let bg = kit::tint(kit::key(("file-preview", control)), rect, pal.popup, pal.hover, pal.press, ix);
            p.frame(rect, rect.h / 2.0, bg, pal.popup_line);
            p.icon(icon, 16.0, rect.cx(), rect.cy(), if enabled { pal.text } else { pal.faint });
            if enabled { self.hits.push((control, rect)); }
        }
        if details > 0.0 {
            let area = Rect::new(stage.right() - details, stage.y, details, stage.h);
            p.fill(area, pal.pane);
            let clip = p.clip(area);
            let x = area.x + 16.0;
            let w = (area.w - 32.0).max(1.0);
            p.text(Face::Semibold, 15.0, x, area.y + 28.0, "Details", pal.text, w);
            let name_y = area.y + 54.0;
            p.paragraph_wrapped(Face::Ui, 13.0, x, name_y, w, &self.name, pal.text, Wrap::Anywhere);
            let sub_y = name_y + p.paragraph_height_wrapped(Face::Ui, 13.0, w, &self.name, Wrap::Anywhere) + 7.0;
            p.text(Face::Ui, 12.0, x, sub_y + 7.0, &self.sub, pal.muted, w);
            if let Some(n) = files::node(&self.key) {
                let path = model::details(&self.key, &n);
                p.paragraph_wrapped(Face::Ui, 12.0, x, sub_y + 25.0, w, &path.path, pal.muted, Wrap::Anywhere);
            }
            p.restore(clip);
        }
        if strip_h > 0.0 {
            let mid = pos.saturating_sub(1);
            let count = ((stage.w - details - 24.0) / 70.0).clamp(1.0, 9.0) as usize;
            let start = mid.saturating_sub(count / 2).min(self.order.len().saturating_sub(count));
            let end = (start + count).min(self.order.len());
            let x = stage.x + (stage.w - details - (end - start) as f32 * 70.0) / 2.0;
            for i in start..end {
                let tile = Rect::new(x + (i - start) as f32 * 70.0, stage.bottom() - 66.0, 64.0, 48.0);
                let same = self.order[i] == self.key;
                p.frame(tile, 5.0, pal.pane, if same { pal.accent } else { pal.line });
                let image = page.as_mut().and_then(|page| files::node(&self.order[i]).and_then(|n| model::thumb_key(&n)).and_then(|key| page.thumbs.get(&key)).flatten());
                if let Some(image) = image {
                    files_page::draw_thumb_raster(p, &image, tile.inset(2.0));
                } else { p.icon(icons::IMAGE, 20.0, tile.cx(), tile.cy(), pal.muted); }
                self.hits.push((Control::Image(i), tile));
            }
        }
    }

    fn draw_text(p: &mut Painter, pal: &Palette, area: Rect, text: &str, note: &str, scroll: &mut f32, layout: &mut TextLayout) -> kit::scroll::Extent {
        let inset = area.inset(16.0);
        let col = Rect::new(inset.x, inset.y, (inset.w - kit::scroll::GUTTER).max(0.0), inset.h);
        let view_h = (col.h - if note.is_empty() { 0.0 } else { 26.0 }).max(0.0);
        if layout.width != col.w {
            layout.width = col.w;
            layout.height = 0.0;
            layout.lines.clear();
            // Break pathological single lines into bounded layout jobs. Prefer an existing
            // newline so ordinary text keeps its original line breaks.
            let mut start = 0;
            while start < text.len() {
                let mut end = (start + 4096).min(text.len());
                while !text.is_char_boundary(end) { end -= 1; }
                if end < text.len() {
                    if let Some(i) = text[start..end].rfind('\n').filter(|i| *i >= 2048) {
                        end = start + i + 1;
                    }
                }
                let chunk = &text[start..end];
                for line in p.paragraph_lines_wrapped(Face::Ui, 14.0, col.w, chunk, pal.text, Wrap::Anywhere) {
                    let range = start + line.range.start..start + line.range.end;
                    layout.lines.push((range, layout.height + line.y, line.height));
                }
                layout.height += p.paragraph_height_wrapped(Face::Ui, 14.0, col.w, chunk, Wrap::Anywhere);
                start = end;
            }
        }
        let limit = (layout.height - view_h).max(0.0);
        *scroll = scroll.min(limit);
        let clip = p.clip(Rect::new(col.x, col.y, col.w, view_h));
        let first = layout.lines.partition_point(|(_, y, height)| y + height < *scroll);
        for (range, y, height) in layout.lines[first..].iter().take_while(|(_, y, _)| *y <= *scroll + view_h) {
            let line = text[range.clone()].trim_end_matches('\n');
            p.text(Face::Ui, 14.0, col.x, col.y + y + height / 2.0 - *scroll, line, pal.text, col.w);
        }
        p.restore(clip);
        if !note.is_empty() { p.text(Face::Ui, 12.0, col.x, col.bottom() - 8.0, note, pal.muted, col.w); }
        kit::scroll::Extent::vertical(Rect::new(inset.x, inset.y, inset.w, view_h), layout.height, *scroll)
    }

    /// Draws an .md file as the toolkit's rendered Markdown page (mdview's renderer): laid out
    /// at the column's width, drawn at the window's scale, scrolled like the text view. The
    /// extent to scroll it by, or None when it did not draw (the plain text view shows then).
    fn draw_md(md: &mut Option<Md>, p: &mut Painter, pal: &Palette, body: Rect, text: &str, scroll: &mut f32, scroll_limit: &mut f32) -> Option<kit::scroll::Extent> {
        let scale = p.scale.max(1.0);
        let inset = body.inset(16.0);
        let width = (inset.w - kit::scroll::GUTTER).max(1.0);
        let theme = if pal.dark { DARK } else { LIGHT };
        if md.as_ref().is_none_or(|md| md.source != text) { *md = Some(Md::new(text)); }
        let md = md.as_mut().expect("just built");
        md.width = width;
        if md.wide {
            let min = *md.table_min.get_or_insert_with(|| table_min_width(p, &md.doc));
            md.width = width.max(min + theme.margin * 2.0).min(4096.0 / scale);
        }
        let view_h = (inset.h - if md.width > width { kit::scroll::GUTTER } else { 0.0 }).max(1.0);
        md.scale = scale;
        md.theme = theme;
        md.col = Rect::new(inset.x, inset.y, width, view_h);
        md.scroll_horizontal(0.0);
        let col = md.col;
        let options = md.options();
        // the page's own colour first: its last row can land between pixels (rounding)
        p.fill(body, theme.bg);
        let Md { doc, renderer, rgba, drawn, refining, left, anchor, .. } = md;
        // the page's remaining estimates are measured for a slice of the frame's time;
        // corrections keep what is on screen still, and `top` reports the adjusted offset
        *refining = renderer.refine(doc, &options, MD_REFINE);
        if let Some((block, within)) = anchor.take() {
            if let Some(top) = renderer.page_layout().and_then(|layout| layout.y_of(doc, block)) {
                *scroll = top / scale + within;
            }
        }
        let frame = renderer.view_frame(doc, &options, *scroll * scale, (view_h * scale).max(1.0));
        // the page's rows go out as RGBA, and the copies outlive the frame borrow
        swizzled(rgba, drawn, frame);
        let (top, bitmap_w, bitmap_h) = (frame.top, frame.bitmap.width, frame.bitmap.height);
        // the page decides the row it could draw (clamped, corrected): the scroll adopts it,
        // and the bar's track takes the whole document's height
        let total = renderer.page_layout().map_or(0.0, |page| page.total_height()) / scale;
        *scroll_limit = (total - view_h).max(0.0);
        *scroll = top / scale;
        let clip = p.clip(col);
        // the page's own pixel count back to logical px, on a device-pixel origin: one to one
        let origin = Rect::new(col.x - *left, col.y, col.w, col.h);
        p.image(rgba, bitmap_w, bitmap_h, page_rect(origin, bitmap_w, bitmap_h, scale), 0.0, 1.0);
        p.restore(clip);
        Some(kit::scroll::Extent::vertical(Rect::new(inset.x, inset.y, inset.w, view_h), total, *scroll))
    }

    fn button(&mut self, p: &mut Painter, pal: &Palette, id: Control, r: Rect, label: &str, icon: &str, pointer: (f32, f32)) {
        let ix = kit::Ix::of(r.contains(pointer.0, pointer.1), self.pressed == Some(id));
        if (id == Control::Fit && self.image_view.zoom.is_none()) || (id == Control::Actual && self.image_view.zoom == Some(1.0)) {
            p.rbox(r, tk::RADIUS, pal.on);
        }
        kit::button(p, pal, kit::key(("file-preview", id)), r, (!icon.is_empty()).then_some(icon), if icon.is_empty() { label } else { "" }, kit::Role::Subtle, ix);
        self.hits.push((id, r));
    }
}

/// Where a page bitmap of `bitmap_w` × `bitmap_h` device px draws one to one: the column's
/// origin snapped to a device pixel, sized from the bitmap's own pixel count. The painter
/// rounds a rectangle's edges to device px separately, so drawing into the column's own
/// rectangle would resample the page a pixel larger or smaller at a fractional scale.
fn page_rect(col: Rect, bitmap_w: u32, bitmap_h: u32, scale: f32) -> Rect {
    Rect::new(
        (col.x * scale).round() / scale,
        (col.y * scale).round() / scale,
        bitmap_w as f32 / scale,
        bitmap_h as f32 / scale,
    )
}

/// The drawn text of link `link` in `block`: its span in the block's spans (a link's URL is
/// not part of `Document::text`, its text is). Empty when there is none (a link of an image).
fn md_link_text(doc: &mdshared_md_core::Document, block: u32, link: u32) -> String {
    doc.blocks.get(block as usize).and_then(|block| {
        doc.spans[block.spans.usize()].iter()
            .find(|span| span.kind == SpanKind::Link(link))
            .map(|span| doc.text[span.start as usize..span.end as usize].to_string())
    }).unwrap_or_default()
}

/// How long one frame measures the rendered page's remaining estimates (`refine`); the rest
/// asks for the next one (`refining`).
const MD_REFINE: std::time::Duration = std::time::Duration::from_millis(4);

/// A rendered `.md` preview: the toolkit's own Markdown page (mdview's renderer), kept between
/// frames so scrolling and hits reuse its text and image caches. The page is read-only; links
/// open through the app's safe handling (`files_preview_link`). The separate `mdview-engine`
/// binary that draws SVG, TeX and Mermaid is not shipped with mdmail, so those show as
/// placeholders (the renderer's README); the rest of the page renders.
struct Md {
    source: String,
    doc: mdshared_md_core::Document,
    renderer: DocumentRenderer,
    /// The layout options of the last draw: the column's width, the window's scale, the theme
    /// (the renderer re-lays the page out when they change).
    width: f32,
    scale: f32,
    theme: mdshared_md_render::Theme,
    /// The column the page was drawn in: where a link hit maps points into.
    col: Rect,
    /// The last frame's rows as straight RGBA for `Painter::image` (the page's bitmap is BGRA).
    rgba: Vec<u8>,
    /// The bitmap size and top `rgba` holds.
    drawn: (u32, u32, f32),
    /// The renderer still has estimates to measure between frames.
    refining: bool,
    has_tables: bool,
    tables_only: bool,
    wide: bool,
    table_min: Option<f32>,
    left: f32,
    anchor: Option<(u32, f32)>,
    bar: mdshared_ui::scroll::BarPointer,
}

impl Md {
    fn new(text: &str) -> Md {
        let doc = mdshared_md_core::parse(text);
        let has_tables = doc.blocks.iter().any(|block| block.kind == BlockKind::Table);
        let tables_only = has_tables && doc.children(NONE).all(|i| doc.blocks[i as usize].kind == BlockKind::Table);
        Md {
            source: text.to_owned(), doc,
            renderer: DocumentRenderer::new(),
            width: 1.0, scale: 1.0, theme: LIGHT, col: Rect::default(),
            rgba: vec![], drawn: (0, 0, 0.0), refining: false,
            has_tables, tables_only, wide: tables_only, table_min: None, left: 0.0, anchor: None,
            bar: mdshared_ui::scroll::BarPointer::new(),
        }
    }

    /// The options the page is laid out for: the column's width, the window's scale, the theme.
    fn options(&self) -> MdOptions {
        let mut theme = self.theme;
        if self.wide {
            theme.reading_width = f32::MAX;
            theme.name = if theme.name == LIGHT.name { "files-tables-light" } else { "files-tables-dark" };
        }
        MdOptions { width: self.width, scale: self.scale, theme, max_height: None, base_dir: None }
    }

    fn toggle_width(&mut self, top: f32) {
        self.anchor = self.renderer.page_layout().and_then(|page| page.block_at(top * self.scale))
            .map(|block| (block.block, (top - block.y / self.scale).max(0.0)));
        self.wide = !self.wide;
        self.left = 0.0;
        self.bar.cancel();
    }

    fn scroll_horizontal(&mut self, by: f32) {
        self.left = (self.left + by).clamp(0.0, (self.width - self.col.w).max(0.0));
    }

    fn horizontal_bar(&self) -> Option<(Rect, Rect)> {
        let area = Rect::new(self.col.x, self.col.y, self.col.w, self.col.h + kit::scroll::GUTTER);
        mdshared_ui::scroll::hscrollbar(area, self.width, self.col.w, self.left)
    }

    fn horizontal_event(&mut self, event: &Event, now: std::time::Instant) -> bool {
        let bars = (None, self.horizontal_bar());
        let mut view = mdshared_ui::viewport::Viewport::new((self.width.into(), 0.0), (self.col.w.into(), 0.0));
        view.offset.0 = self.left.into();
        let out = match *event {
            Event::Press { x, y, button: Button::Left, .. } => self.bar.press(&mut view, bars, x, y, now),
            Event::Release { x, y, button: Button::Left } => self.bar.release(bars, x, y),
            Event::PointerMove { x, y } => self.bar.pointer_move(&mut view, bars, x, y),
            Event::PressLost { .. } | Event::Focus(false) | Event::Scale(_) => { self.bar.cancel(); return false; }
            _ => return false,
        };
        self.left = view.offset.0 as f32;
        out.taken()
    }
}

/// Estimate the width at which the renderer can give each column its longest word. The
/// renderer owns the actual cell layout, including spanning cells and inline objects.
fn table_min_width(p: &mut Painter, doc: &mdshared_md_core::Document) -> f32 {
    let mut widest: f32 = 0.0;
    for table in doc.blocks.iter().enumerate().filter_map(|(i, b)| (b.kind == BlockKind::Table).then_some(i as u32)) {
        let mut columns = Vec::<f32>::new();
        for row in doc.children(table) {
            let mut col = 0;
            for cell in doc.children(row) {
                let BlockKind::TableCell { header, colspan, .. } = doc.blocks[cell as usize].kind else { continue; };
                let span = usize::from(colspan.max(1)).min(200 - col);
                if span == 0 { break; }
                let face = if header { Face::Semibold } else { Face::Ui };
                let mut longest: f32 = 0.0;
                for word in doc.block_text(cell).split_whitespace() {
                    longest = longest.max(p.measure(face, 15.0, word));
                }
                let right = col + span;
                if columns.len() < right { columns.resize(right, 30.0); }
                let asked = (longest + 30.0) / span as f32;
                for width in &mut columns[col..right] { *width = width.max(asked); }
                col = right;
            }
        }
        widest = widest.max(columns.iter().sum());
    }
    widest
}

/// The page's BGRA rows into `rgba` as straight RGBA, opaque (the painter's picture format).
/// A frame that kept the viewport's size converts only what changed: the rows the content
/// moved carry over whole (`Frame::shift`), the band painted now converts (`Frame::band`),
/// and an unchanged frame keeps the copy as it is. A new size converts the whole frame.
fn swizzled(rgba: &mut Vec<u8>, drawn: &mut (u32, u32, f32), frame: &mdshared_md_render::Frame) {
    let (width, height) = (frame.bitmap.width, frame.bitmap.height);
    let pixels = frame.bitmap.pixels.as_chunks::<4>().0;
    // the kept rows are this frame's size: carry and convert, not the viewport again
    if drawn.0 == width && drawn.1 == height && rgba.len() == frame.bitmap.pixels.len() && width > 0 {
        drawn.2 = frame.top;
        // row `r` of this frame was row `r + shift` of the kept one: carry the overlap whole
        if frame.shift != 0 {
            let shift = frame.shift as i64;
            let stride = width as usize * 4;
            let first = (-shift).max(0) as usize;
            let last = (height as i64 - shift).clamp(0, height as i64) as usize;
            if first < last {
                let from = (first as i64 + shift) as usize * stride;
                let to = (last as i64 + shift) as usize * stride;
                rgba.copy_within(from..to, first * stride);
            }
        }
        if let Some((first, rows)) = frame.band {
            let out = rgba.as_chunks_mut::<4>().0;
            let first = first as usize * width as usize;
            let end = (first + rows as usize * width as usize).min(pixels.len());
            for (px, out) in pixels[first..end].iter().zip(out[first..end].iter_mut()) {
                *out = [px[2], px[1], px[0], 255];
            }
            return;
        }
        // `band` None: the renderer lost the frame it kept, so nothing can be reused
    }
    rgba.clear();
    rgba.reserve(frame.bitmap.pixels.len());
    for px in pixels {
        rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
    }
    *drawn = (width, height, frame.top);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr68_5_markdown_wheel_keeps_both_axes() {
        let mut preview = pdf_preview(1);
        preview.shown = Some(Shown::Markdown("Demo".into(), false));
        preview.md = Some(Md::new("Demo"));
        let md = preview.md.as_mut().unwrap();
        md.width = 1600.0;
        md.col.w = 650.0;
        preview.scroll_limit = 2000.0;
        for _ in 0..3 { preview.scroll_wheel(-1.0, -240.0, false); }
        assert_eq!(preview.scroll, 720.0);
        assert_eq!(preview.md.as_ref().unwrap().left, 3.0);
        preview.scroll_wheel(0.0, -240.0, true);
        assert_eq!(preview.scroll, 720.0);
        assert_eq!(preview.md.as_ref().unwrap().left, 243.0);
    }

    fn att_preview(shown: Shown) -> FilePreview {
        let mut p = FilePreview::new("me".into(), "attachment:m1:b1".into(), "q3.pdf".into(), "180 KB · PDF file".into(), vec!["attachment:m1:b1".into()], 1);
        p.home = RailItem::Mail;
        p.att = Some(AttSource { msg: "m1".into(), value: json!({"name": "q3.pdf", "blobId": "b1"}) });
        p.shown = Some(shown);
        p
    }

    #[test]
    fn an_attachment_preview_draws_without_files_and_offers_open_and_download() {
        for shown in [Shown::Text("hello".into(), false), Shown::Image(Arc::new(image::RgbaImage::new(640, 480)))] {
            let mut preview = att_preview(shown);
            let mut bmp = mdshared_text::Bitmap::new(900, 600);
            let mut gfx = mdshared_ui::gfx::Gfx::new();
            let (side, list) = crate::ui::layout::splitters(&Metrics::DEFAULT);
            let frame = crate::ui::layout::frame(900.0, 600.0, &Metrics::DEFAULT, &side, &list, None);
            preview.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &frame, (0.0, 0.0), None, 0.0, &mdshared_ui::theme::DARK);
            let has = |c: Control| preview.hits.iter().any(|(id, _)| *id == c);
            assert!(has(Control::Close) && has(Control::Download) && has(Control::Open));
            // one file: no gallery, no stepping
            assert!(!has(Control::Previous) && !has(Control::Next) && !preview.hits.iter().any(|(id, _)| matches!(id, Control::Image(_))));
            assert_eq!(preview.gallery_height(), 0.0);
        }
        // a file in Files downloads; it has no Open button
        let mut file = pdf_preview(1);
        file.shown = Some(Shown::Text("x".into(), false));
        file.use_web = false;
        let mut bmp = mdshared_text::Bitmap::new(900, 600);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let (side, list) = crate::ui::layout::splitters(&Metrics::DEFAULT);
        let frame = crate::ui::layout::frame(900.0, 600.0, &Metrics::DEFAULT, &side, &list, None);
        file.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &frame, (0.0, 0.0), Some(&mut Page::new(false)), 0.0, &mdshared_ui::theme::DARK);
        assert!(!file.hits.iter().any(|(id, _)| *id == Control::Open));
    }

    #[test]
    fn attachments_preview_what_files_previews_within_its_caps() {
        let att = |name: &str, ty: &str, size: u64| json!({"name": name, "type": ty, "size": size, "blobId": "b1"});
        for yes in [att("q3.pdf", "application/octet-stream", 10), att("a.jpg", "image/jpeg", 10), att("t.csv", "text/csv", 10),
            att("c.vcf", "text/vcard", 10), att("i.ics", "text/calendar", 10), att("m.eml", "message/rfc822", 10), att("main.rs", "", 10),
            att("README.md", "", 10), att("page.html", "text/html", 10)] {
            assert!(att_can_preview(&yes), "{yes}");
        }
        for no in [att("a.docx", "", 10), att("a.xlsx", "", 10), att("v.mp4", "video/mp4", 10), att("logo.svg", "image/svg+xml", 10),
            att("invoice.pdf.hta", "application/octet-stream", 10), att("big.pdf", "application/pdf", model::MAX_IMAGE_BYTES + 1),
            json!({"name": "a.pdf", "type": "application/pdf", "size": 10})] {
            assert!(!att_can_preview(&no), "{no}");
        }
        // a file inside a winmail.dat is decoded again, but a message in one cannot go to the server's parser
        assert!(att_can_preview(&json!({"name": "a.pdf", "size": 10, "tnef": {"parent": "p", "index": 0}})));
        assert!(!att_can_preview(&json!({"name": "a.eml", "size": 10, "tnef": {"parent": "p", "index": 0}})));
    }

    #[test]
    fn the_demo_previews_its_attachments() {
        assert!(matches!(load_att_preview(None, &json!({"blobId": "demo-pdf-1"}), "Q3-agenda-draft.pdf", "application/pdf", Kind::Pdf), Shown::Pdf(b) if b.starts_with(b"%PDF-")));
        assert!(matches!(load_att_preview(None, &json!({"blobId": "demo-blob-0"}), "lake-house.jpg", "image/jpeg", Kind::Image), Shown::Image(_)));
        assert!(matches!(load_att_preview(None, &json!({"blobId": "demo-blob-1"}), "notes.txt", "text/plain", Kind::Text), Shown::Text(t, false) if t.contains("notes.txt")));
        assert!(matches!(load_att_preview(None, &json!({"blobId": "demo-ics-1"}), "invite.ics", "text/calendar", Kind::Calendar), Shown::Markdown(md, false) if md.contains("Design review")));
    }

    #[test]
    fn pr68_8_custom_scale_is_visible_at_600_pixels() {
        let mut preview = pdf_preview(1);
        preview.shown = Some(Shown::Image(Arc::new(image::RgbaImage::new(1280, 800))));
        preview.image_view.zoom = Some(0.37);
        let mut bmp = mdshared_text::Bitmap::new(600, 550);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let (side, list) = crate::ui::layout::splitters(&Metrics::DEFAULT);
        let frame = crate::ui::layout::frame(600.0, 550.0, &Metrics::DEFAULT, &side, &list, None);
        preview.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &frame, (0.0, 0.0),
            Some(&mut Page::new(false)), 0.0, &mdshared_ui::theme::LIGHT);
        assert_eq!(preview.scale_label(preview.slot, 1.0).as_deref(), Some("37%"));
        assert!(preview.hits.iter().any(|(id, _)| *id == Control::More));
        assert!(!preview.hits.iter().any(|(id, _)| matches!(id, Control::Details | Control::Rotate)));
    }

    #[test]
    fn pr68_r4_4_details_draw_the_end_of_long_names_and_paths() {
        let paint = |filename: &str, folder: &str, width: usize| {
            let mut nodes = demo::files(0).unwrap();
            nodes.iter_mut().find(|n| n["id"] == "fo-1").unwrap()["name"] = json!(filename);
            nodes.iter_mut().find(|n| n["id"] == "fd-offsite").unwrap()["name"] = json!(folder);
            files::install(nodes, "demo0");
            let mut preview = FilePreview::new("me".into(), "fo-1".into(), filename.into(), "2 MB".into(),
                vec!["fo-1".into()], 1);
            preview.shown = Some(Shown::Image(Arc::new(image::RgbaImage::new(640, 480))));
            preview.details = true;
            let mut bmp = mdshared_text::Bitmap::new(width as u32, 480);
            let mut gfx = mdshared_ui::gfx::Gfx::new();
            let (side, list) = crate::ui::layout::splitters(&Metrics::DEFAULT);
            let frame = crate::ui::layout::frame(width as f32, 480.0, &Metrics::DEFAULT, &side, &list, None);
            preview.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &frame, (0.0, 0.0),
                Some(&mut Page::new(false)), 0.0, &mdshared_ui::theme::LIGHT);
            let pane = (width as f32 * 0.32).min(280.0) as usize;
            bmp.pixels.chunks_exact(width * 4).skip(124)
                .flat_map(|line| line[(width - pane + 12) * 4..].to_vec()).collect::<Vec<_>>()
        };
        let stem = "long-meeting-photograph-of-the-offsite-lake-house";
        let first = format!("{stem}-A.jpg");
        let second = format!("{stem}-B.jpg");
        let parent = "an-unbroken-folder-name-for-the-annual-offsite-meeting-A";
        let other_parent = "an-unbroken-folder-name-for-the-annual-offsite-meeting-B";
        for width in [520, 800] {
            let baseline = paint(&first, parent, width);
            assert!(baseline != paint(&second, parent, width), "filename suffix was clipped at {width}");
            assert!(baseline != paint(&first, other_parent, width), "folder suffix was clipped at {width}");
        }
    }

    #[test]
    fn pr68_r4_5_gallery_steps_keep_details_and_zoom_mode() {
        let mut preview = FilePreview::new("me".into(), "a".into(), "a.jpg".into(), "2 MB".into(),
            vec!["a".into(), "b".into()], 1);
        preview.details = true;
        preview.image_view.pan = (21.0, 42.0);
        preview.image_view.drag = Some((9.0, 12.0));
        for zoom in [None, Some(1.0), Some(1.56)] {
            preview.image_view.zoom = zoom;
            let next = preview.gallery_step(preview.neighbour(true).unwrap(), "b.jpg".into(), "3 MB".into(), 2);
            assert!(next.details);
            assert_eq!(next.image_view.zoom, zoom);
            assert_eq!(next.image_view.pan, (0.0, 0.0));
            assert!(next.image_view.drag.is_none());
            assert_eq!((next.name.as_str(), next.sub.as_str()), ("b.jpg", "3 MB"));
            let previous = next.gallery_step(next.neighbour(false).unwrap(), "a.jpg".into(), "2 MB".into(), 3);
            assert!(previous.details);
            assert_eq!(previous.image_view.zoom, zoom);
        }
    }

    #[test]
    fn pr68_r3_5_lone_image_keeps_room_for_fit_with_details_at_minimum_width() {
        let mut preview = pdf_preview(1);
        preview.shown = Some(Shown::Image(Arc::new(image::RgbaImage::new(1280, 800))));
        preview.use_web = false;
        preview.details = true;
        let mut bmp = mdshared_text::Bitmap::new(520, 480);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let (side, list) = crate::ui::layout::splitters(&Metrics::DEFAULT);
        let frame = crate::ui::layout::frame(520.0, 480.0, &Metrics::DEFAULT, &side, &list, None);
        preview.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &frame, (0.0, 0.0),
            Some(&mut Page::new(false)), 0.0, &mdshared_ui::theme::LIGHT);
        assert!(preview.slot.w >= 320.0, "image has only {} px", preview.slot.w);
        assert!(!preview.hits.iter().any(|(id, _)| matches!(id, Control::Previous | Control::Next)));
    }

    #[test]
    fn cal_10_image_opens_in_fit_mode_not_at_actual_size() {
        let area = Rect::new(0.0, 0.0, 600.0, 400.0);
        let size = (1200.0, 800.0);
        let mut view = ImageView::default();
        assert_eq!(view.rect(area, size, 2.0), area);
        view.zoom = Some(1.0);
        assert_eq!(view.rect(area, size, 1.0).w, 1200.0);
        assert_eq!(view.rect(area, size, 2.0).w, 600.0);
        let anchor = (410.0, 270.0);
        let before = view.rect(area, size, 1.0);
        view.zoom_by(area, size, 1.0, 1.25, anchor);
        let after = view.rect(area, size, 1.0);
        assert_eq!((anchor.0 - before.x) / before.w, (anchor.0 - after.x) / after.w);
        view.drag = Some(anchor);
        view.drag_to((10000.0, 10000.0), area, size, 1.0);
        assert_eq!(view.rect(area, size, 1.0).x, area.x);
        assert_eq!(view.rect(area, size, 1.0).y, area.y);
    }

    #[test]
    fn cal_15_narrow_markdown_table_keeps_whole_header_words() {
        let mut bmp = mdshared_text::Bitmap::new(520, 300);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let area = Rect::new(0.0, 0.0, 520.0, 300.0);
        let text = "| Identification | Screenshot | Classification | Description | Recommendation | Verification | Destination | Implementation |\n|---|---|---|---|---|---|---|---|\n| One | Two | Three | Four | Five | Six | Seven | Eight |";
        let mut preview = None;
        let extent = FilePreview::draw_md(&mut preview, &mut p, &mdshared_ui::theme::LIGHT, area, text, &mut 0.0, &mut 0.0).unwrap();
        assert!(extent.content < 175.0, "a two-row table should fit vertically, got {}", extent.content);
        assert!(preview.unwrap().horizontal_bar().is_some());
        let mixed = format!("A paragraph in the original reading width.\n\n{text}");
        let mut preview = Some(Md::new(&mixed));
        let mut top = 0.0;
        FilePreview::draw_md(&mut preview, &mut p, &mdshared_ui::theme::LIGHT, area, &mixed, &mut top, &mut 0.0);
        let md = preview.as_mut().unwrap();
        assert_eq!(md.options().theme.reading_width, LIGHT.reading_width);
        md.toggle_width(top);
        FilePreview::draw_md(&mut preview, &mut p, &mdshared_ui::theme::LIGHT, area, &mixed, &mut top, &mut 0.0);
        let md = preview.as_mut().unwrap();
        assert!(md.horizontal_bar().is_some());
        md.scroll_horizontal(120.0);
        assert_eq!(md.left, 120.0);
    }

    /// One click in a PDF that reaches the app from two hooks opens once; another link, or the
    /// same one clicked again later, opens.
    #[test]
    fn a_link_from_two_hooks_opens_once() {
        let t = std::time::Instant::now();
        let mut last = None;
        assert!(!repeated_link(&mut last, "https://e.example/a", t));
        assert!(repeated_link(&mut last, "https://e.example/a", t + std::time::Duration::from_millis(40)), "the second hook");
        assert!(!repeated_link(&mut last, "https://e.example/b", t + std::time::Duration::from_millis(60)), "another link");
        assert!(!repeated_link(&mut last, "https://e.example/a", t + std::time::Duration::from_millis(80)), "back to a after b");
        assert!(!repeated_link(&mut last, "https://e.example/a", t + std::time::Duration::from_millis(80) + LINK_REPEAT), "clicked again later");
    }

    fn pdf_preview(seq: u64) -> FilePreview {
        let mut p = FilePreview::new("me".into(), "f1".into(), "a.pdf".into(), String::new(), vec!["f1".into()], seq);
        p.shown = Some(Shown::Pdf(b"%PDF-1.7 bytes".to_vec()));
        p.use_web = true;
        p.start_web = true;
        p
    }

    /// M4: a PDF open in the preview when the layers go: its bytes come back from the old page
    /// and the same file starts again in the new one.
    #[test]
    fn a_fallback_with_a_pdf_open_starts_the_same_pdf_again() {
        let mut p = pdf_preview(7);
        // it started: the bytes went to the page
        let (page, pdf) = p.start_input().expect("a PDF starts");
        assert!(page.is_none());
        let handed = pdf.expect("the bytes");
        assert_eq!(handed, b"%PDF-1.7 bytes");
        p.start_web = false;
        p.navigation_posted = true;
        p.shell_presented = true;
        let (tx, rx) = std::sync::mpsc::channel();
        p.shot = Some((3, std::path::PathBuf::from("x.png"), tx));
        // the fallback: the bytes taken back from the page
        assert!(p.restart_web(Some(handed)));
        assert!(p.use_web && p.start_web && !p.navigation_posted && !p.shell_presented);
        assert!(p.web_error.is_none());
        assert!(matches!(&p.shown, Some(Shown::Pdf(b)) if b == b"%PDF-1.7 bytes"));
        assert!(rx.try_recv().is_ok_and(|r| r.starts_with("error")), "the capture is answered");
        // and starts again with the same bytes
        assert_eq!(p.start_input().and_then(|s| s.1).as_deref(), Some(&b"%PDF-1.7 bytes"[..]));
    }

    #[test]
    fn a_fallback_before_the_pdf_started_keeps_its_bytes() {
        let mut p = pdf_preview(8);
        // not handed to the page yet: nothing comes back, the bytes are the preview's still
        assert!(p.restart_web(None));
        assert!(p.start_web);
        assert!(matches!(&p.shown, Some(Shown::Pdf(b)) if !b.is_empty()));
    }

    #[test]
    fn a_fallback_with_a_document_open_starts_its_page_again() {
        let mut p = pdf_preview(9);
        p.shown = Some(Shown::Doc { page: "<p>doc</p>".into(), body: "doc".into(), head: None, cut: false });
        let _ = p.start_input();
        p.start_web = false;
        assert!(p.restart_web(None));
        assert!(p.start_web);
        assert_eq!(p.start_input().and_then(|s| s.0.map(str::to_string)).as_deref(), Some("<p>doc</p>"));
    }

    #[test]
    fn a_pdf_whose_bytes_are_lost_says_it_stopped() {
        let mut p = pdf_preview(10);
        let _ = p.start_input();
        p.start_web = false;
        assert!(!p.restart_web(None));
        assert!(!p.use_web && !p.start_web);
        assert!(p.web_error.as_deref().is_some_and(|e| e.contains("stopped")));
    }

    #[test]
    fn preview_text_wraps_before_the_scrollbar_track() {
        let mut bmp = mdshared_text::Bitmap::new(400, 240);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        let mut layout = TextLayout::default();
        let mut scroll = 0.0;
        let text = "A long text preview wraps before the scrollbar. ".repeat(100);
        let extent = FilePreview::draw_text(&mut painter, &mdshared_ui::theme::LIGHT,
            Rect::new(0.0, 0.0, 400.0, 240.0), &text, "", &mut scroll, &mut layout);
        let (track, _) = extent.bar().expect("the text overflows");
        assert_eq!(extent.area.x + layout.width, track.x);
    }

    /// An .md file's page lays out and hits without a window: the renderer is headless, and the
    /// link a click opens is read out of the parsed document the same way the preview does.
    #[test]
    fn a_markdown_document_lays_out_and_carries_its_link() {
        let doc = mdshared_md_core::parse("# Head\n\nBody [guide](https://example.com/guide).\n");
        let options = MdOptions { width: 400.0, ..MdOptions::light() };
        let mut renderer = DocumentRenderer::new();
        renderer.layout(&doc, &options);
        let frame = renderer.view_frame(&doc, &options, 0.0, 200.0);
        assert_eq!(frame.top, 0.0);
        assert!(renderer.page_layout().is_some_and(|page| page.total_height() > 0.0));
        assert!(renderer.refine(&doc, &options, MD_REFINE) || !renderer.estimating());
        assert_eq!(doc.links.len(), 1);
        assert_eq!(doc.str(doc.links[0].dest), "https://example.com/guide");
    }

    /// The page's BGRA rows reach the painter as straight RGBA: B and R swap, opaque.
    #[test]
    fn a_page_bitmap_swizzles_to_rgba() {
        let doc = mdshared_md_core::parse("Text");
        let options = MdOptions { width: 200.0, ..MdOptions::light() };
        let mut renderer = DocumentRenderer::new();
        let frame = renderer.view_frame(&doc, &options, 0.0, 40.0);
        let (width, height, top) = (frame.bitmap.width, frame.bitmap.height, frame.top);
        let swizzle = |frame: &mdshared_md_render::Frame| {
            let mut rgba = vec![];
            let mut drawn = (0, 0, 0.0);
            swizzled(&mut rgba, &mut drawn, frame);
            (rgba, drawn)
        };
        let (rgba, drawn) = swizzle(&frame);
        assert_eq!(rgba.len(), frame.bitmap.pixels.len());
        assert_eq!(drawn.0, width);
        assert_eq!(drawn.1, height);
        assert!((drawn.2 - top).abs() < 0.01);
        for (px, out) in frame.bitmap.pixels.as_chunks::<4>().0.iter().zip(rgba.as_chunks::<4>().0) {
            assert_eq!(out, &[px[2], px[1], px[0], 255]);
        }
        // drawing the same rows again produces the same copy
        let (again, _) = swizzle(&frame);
        assert_eq!(again, rgba);
    }

    /// A frame that kept the viewport's size converts only its band (the carried rows and the
    /// painted band agree with a whole conversion byte for byte), and an unchanged frame
    /// converts nothing at all.
    #[test]
    fn a_page_frame_converts_its_band_not_the_whole_viewport() {
        let doc = mdshared_md_core::parse(&"A paragraph with a little text.\n\n".repeat(120));
        let options = MdOptions { width: 300.0, ..MdOptions::light() };
        let mut renderer = DocumentRenderer::new();
        let mut rgba = vec![];
        let mut drawn = (0, 0, 0.0);
        let top = {
            let first = renderer.view_frame(&doc, &options, 0.0, 100.0);
            swizzled(&mut rgba, &mut drawn, &first);
            assert_eq!(rgba.len(), first.bitmap.pixels.len());
            first.top
        };
        // a scroll down keeps the viewport's size: the frame carries its rows and paints a band
        let top = {
            let scrolled = renderer.view_frame(&doc, &options, top + 16.0, 100.0);
            assert_ne!(scrolled.band, Some((0, 0)));
            let whole = whole_of(&scrolled);
            swizzled(&mut rgba, &mut drawn, &scrolled);
            assert_eq!(rgba, whole, "carry and band match a whole conversion");
            assert_eq!(drawn, (scrolled.bitmap.width, scrolled.bitmap.height, scrolled.top));
            scrolled.top
        };
        // a scroll up carries the other way round
        let top = {
            let up = renderer.view_frame(&doc, &options, top - 16.0, 100.0);
            assert_ne!(up.band, Some((0, 0)));
            let whole = whole_of(&up);
            swizzled(&mut rgba, &mut drawn, &up);
            assert_eq!(rgba, whole, "the carry back matches a whole conversion");
            up.top
        };
        // the same view again converts nothing
        {
            let same = renderer.view_frame(&doc, &options, top, 100.0);
            assert_eq!(same.band, Some((0, 0)));
            rgba[3] = 7;
            swizzled(&mut rgba, &mut drawn, &same);
            assert_eq!(rgba[3], 7, "an unchanged frame keeps the copy");
        }
    }

    /// A frame's rows converted whole (what a band conversion must agree with).
    fn whole_of(frame: &mdshared_md_render::Frame) -> Vec<u8> {
        let mut rgba = vec![];
        let mut drawn = (0, 0, 0.0);
        swizzled(&mut rgba, &mut drawn, frame);
        rgba
    }

    /// The page's draw rectangle puts every bitmap pixel on one device pixel at any scale,
    /// starting on the column's own first device pixel (the painter rounds a rectangle's
    /// edges separately, so the column's own rectangle would resample the page).
    #[test]
    fn a_page_draws_one_to_one_at_a_fractional_scale() {
        let col = Rect::new(20.3, 12.7, 300.0, 200.0);
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            // the renderer's bitmap size: the width rounded, the rows ceiling (raster_size)
            let bitmap_w = (col.w * scale).round() as u32;
            let bitmap_h = (col.h * scale).ceil() as u32;
            let r = page_rect(col, bitmap_w, bitmap_h, scale);
            // every edge lands on a device pixel
            let edge = |v: f32| (v * scale).round() as i64;
            assert_eq!(edge(r.x), edge(col.x), "left, scale {scale}");
            assert_eq!(edge(r.y), edge(col.y), "top, scale {scale}");
            // and the rectangle measures the bitmap exactly
            assert_eq!(edge(r.x + r.w) - edge(r.x), bitmap_w as i64, "width, scale {scale}");
            assert_eq!(edge(r.y + r.h) - edge(r.y), bitmap_h as i64, "height, scale {scale}");
            // within a device pixel of the column's own corners
            assert!((edge(r.x + r.w) - edge(col.x + col.w)).abs() <= 1, "right, scale {scale}");
            assert!((edge(r.y + r.h) - edge(col.y + col.h)).abs() <= 1, "bottom, scale {scale}");
        }
    }

    /// A link's drawn text is what the document shows, not where it goes: the click's warning
    /// compares the two.
    #[test]
    fn a_markdown_link_reports_the_text_it_shows() {
        let doc = mdshared_md_core::parse("See [https://bank.com](https://evil.example) here.\n");
        assert_eq!(doc.links.len(), 1);
        assert!(!doc.text.contains("evil.example"), "the destination is not drawn text");
        let block = doc.blocks.iter()
            .position(|b| doc.spans[b.spans.usize()].iter().any(|span| span.kind == SpanKind::Link(0)))
            .expect("the link's block") as u32;
        assert_eq!(md_link_text(&doc, block, 0), "https://bank.com");
        assert_eq!(md_link_text(&doc, u32::MAX, 0), "", "a block the doc does not have");
    }
}

impl Shell {
    pub(super) fn files_preview(&mut self, cx: &mut Cx<'_, Msg>, key: &str) {
        let Some(node) = files::node(key) else { return };
        let name = node["name"].as_str().unwrap_or("File").to_string();
        let mime = files::mime(&node);
        let size = node["size"].as_u64().unwrap_or(0);
        let kind = model::preview_start(&name, &mime, size);
        let mut order = self.files.preview.as_ref().map(|p| p.order.clone()).unwrap_or_else(|| {
            self.files.page.as_ref().into_iter().flat_map(|p| &p.rows).filter(|row| {
                if row.folder { return false; }
                files::node(&row.id).is_some_and(|n| {
                    if matches!(kind, Ok(Kind::Image)) {
                        matches!(model::preview_start(&row.name, &files::mime(&n), n["size"].as_u64().unwrap_or(0)), Ok(Kind::Image))
                    } else { model::opens_in_app(&n) }
                })
            }).map(|row| row.id.clone()).collect()
        });
        if !order.iter().any(|id| id == key) { order.push(key.into()); }
        let login = self.files.preview.as_ref().map(|preview| preview.login.clone())
            .or_else(|| self.files.page.as_ref().map(|page| page.login.clone()))
            .unwrap_or_else(|| self.rec_account());
        self.files.preview_seq = self.files.preview_seq.wrapping_add(1);
        let seq = self.files.preview_seq;
        let sub = model::preview_sub(&name, &mime, size);
        let preview = if let Some(previous) = self.files.preview.as_ref()
            .filter(|p| matches!(kind, Ok(Kind::Image)) && p.order.iter().any(|id| id == key)) {
            previous.gallery_step(key.into(), name, sub, seq)
        } else {
            FilePreview::new(login, key.into(), name, sub, order, seq)
        };
        self.files_close_preview(cx);
        files::note_recent(&preview.login, key);
        self.files.preview = Some(preview);
        let kind = match kind {
            Ok(kind) => kind,
            Err(e) => { self.files_preview_landed(cx, seq, Shown::Error(e.into())); return; }
        };
        let Some(blob) = node["blobId"].as_str().filter(|id| !id.is_empty()).map(str::to_owned) else {
            self.files_preview_landed(cx, seq, Shown::Error("This file has no download data.".into()));
            return;
        };
        if let Session::Live { client, .. } = &self.session {
            let c = client.clone();
            let account = files::acc_of(&node);
            std::thread::spawn(move || {
                let shown = guarded_load(|| model::load_preview(&c, &account, &blob, &mime, kind));
                post::hop(move |sh, cx| { if sh.is_live(&c) { sh.files_preview_landed(cx, seq, shown); } });
            });
        } else {
            let name = node["name"].as_str().unwrap_or("");
            let shown = match kind {
                Kind::Image => demo::files_picture(name).map(Shown::Image)
                    .unwrap_or_else(|| model::preview_bytes(&demo_file_bytes(&blob, name), &mime, kind)),
                Kind::Eml => model::eml_preview(&json!({
                    "subject": "Offsite travel arrangements",
                    "from": [{"name": "Robin Ashgrove", "email": "robin@example.com"}],
                    "to": [{"name": "Travel Team", "email": "travel@example.com"}],
                    "htmlBody": [{"partId": "1", "type": "text/html"}],
                    "bodyValues": {"1": {"value": "<p>The travel plan is attached to the Files folder.</p>"}}
                })),
                _ => model::preview_bytes(&demo_file_bytes(&blob, name), &mime, kind),
            };
            self.files_preview_landed(cx, seq, shown);
        }
        cx.request_redraw_all();
    }

    fn files_create_web(&mut self, cx: &mut Cx<'_, Msg>, _pdf: bool) -> Result<(), String> {
        #[cfg(any(target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader"))))]
        let web = MailWeb::create_file(cx, _pdf)?;
        #[cfg(not(any(target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader")))))]
        let web = MailWeb::create_file(cx)?;
        self.files.preview_web = Some(web);
        self.files.preview_web_starts += 1;
        Ok(())
    }

    fn files_discard_web(&mut self, cx: &mut Cx<'_, Msg>) {
        if let Some(web) = self.files.preview_web.take() { web.forget(cx); }
        self.files.preview_web_place = Place::Hidden;
        cx.cancel_timer(FILES_CLEAR_TIMER);
    }

    fn files_preview_landed(&mut self, cx: &mut Cx<'_, Msg>, seq: u64, shown: Shown) {
        if self.files.preview.as_ref().is_none_or(|p| p.seq != seq || p.home != self.view) { return; }
        let wants_web = matches!(shown, Shown::Doc { .. } | Shown::Pdf(_));
        let mut error = None;
        if wants_web {
            if self.files.preview_web.as_ref().and_then(MailWeb::file_failure).is_some() {
                self.files_discard_web(cx);
            }
            if self.files.preview_web.is_none() { error = self.files_create_web(cx, matches!(shown, Shown::Pdf(_))).err(); }
            // the view is reused (Windows): its background is this file's stage colour
            if let Some(web) = self.files.preview_web.as_ref() { web.set_background(webview::file_stage_bg(matches!(shown, Shown::Pdf(_)))); }
        }
        if let Some(preview) = self.files.preview.as_mut() {
            preview.use_web = wants_web && error.is_none();
            preview.start_web = preview.use_web;
            preview.web_error = error;
            preview.shown = Some(shown);
        }
        cx.request_redraw_all();
    }

    fn files_clear_web(&mut self, cx: &mut Cx<'_, Msg>) {
        if cfg!(any(target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader")))) {
            // Each WebKit view has its own in-memory store and owns the current PDF.
            // Drop it on close so neither the page nor its data can be reused.
            self.files_discard_web(cx);
            return;
        }
        let deadline = cx.now() + std::time::Duration::from_secs(2);
        if self.files.preview_web.as_mut().is_some_and(|web| web.clear_file(deadline)) {
            cx.timer_at(FILES_CLEAR_TIMER, deadline);
        }
    }

    pub(in crate::ui::window) fn files_clear_timeout(&self, cx: &mut Cx<'_, Msg>) {
        if self.files.preview_web.as_ref().is_some_and(|web| web.expire_file_clear(cx.now())) {
            cx.request_redraw_all();
        }
    }

    fn files_start_web(&mut self, cx: &mut Cx<'_, Msg>, seq: u64) {
        let Some(preview) = self.files.preview.as_mut().filter(|p| p.seq == seq && p.start_web) else { return };
        preview.navigation_posted = false;
        let Some(web) = self.files.preview_web.as_mut() else { return };
        if self.files.preview_web_place != Place::Shown || !web.file_visible()
            || (!cx.focused() && !crate::automation::enabled()) { return; }
        preview.start_web = false;
        // a mail attachment's page fetches nothing from the web, whatever its CSP says
        let remote = preview.att.is_none();
        let Some((page, pdf)) = preview.start_input() else { return };
        let result = web.show_file(seq, page, pdf, remote);
        if let Err(error) = result {
            self.files_web_event(cx, webview::file_tag(seq), WebEvent::FileNavigationFailed(error));
        } else {
            cx.request_redraw_all();
        }
    }

    pub(crate) fn files_web_event(&mut self, cx: &mut Cx<'_, Msg>, tag: u32, event: WebEvent) {
        if event.is_user_input() && self.ai_cancel_link_check() { cx.request_redraw_all(); }
        if self.page_event_in_switch(cx, &event) { return; }
        if self.files.preview.as_ref().is_none_or(|p| crate::ui::webview::file_tag(p.seq) != tag || p.home != self.view) { return; }
        if matches!(event, WebEvent::Input) && self.page_took_pointer(cx) { return; }
        if matches!(event, WebEvent::Link(_) | WebEvent::RiskyLink(..)) && (self.popups().any() || (webview::layers_active() && self.modal_open())) { return; }
        // a key from the page while a dialog or menu is over it (the "Open anyway?" question) is the
        // dialog's: Escape closes the question, not the preview behind it
        if let WebEvent::Key { name, mods, repeat } = &event {
            let (name, mods, repeat) = (name.clone(), *mods, *repeat);
            if self.popups().any() || self.modal_open() {
                if let Some(web) = self.files.preview_web.as_ref() { web.focus(false); }
                let press = crate::ui::window::reading::replay_web_key_press(name, mods, repeat);
                self.run_with_web_key_replay(|sh| sh.event(cx, Event::Key(press)));
                cx.request_redraw_all();
                return;
            }
        }
        match event {
            WebEvent::Key { name, mods, repeat: false }
                if webview::preview_undo_key(&name, mods) && self.preview_undo_is_latest(self.files_undo_at()) => { self.undo_last(cx); }
            WebEvent::Shell => if let Some(web) = self.files.preview_web.as_mut() { web.shell_loaded(); },
            WebEvent::Ready(seq) => if let Some(web) = self.files.preview_web.as_mut() { web.reveal(seq, false); },
            WebEvent::Key { name: KeyName::Escape, repeat: false, .. } => self.files_close_preview(cx),
            WebEvent::Key { name, repeat: false, .. } if matches!(name, KeyName::Left | KeyName::Right) => {
                self.files_preview_control(cx, if name == KeyName::Left { Control::Previous } else { Control::Next });
            }
            // a document's link, or one clicked in a PDF (the engine hands it over instead of
            // loading it in the preview)
            WebEvent::Link(url) if self.files.preview.as_ref().is_some_and(|p| matches!(p.shown, Some(Shown::Doc { .. } | Shown::Pdf(_)))) => {
                self.files_preview_link(cx, &url, "");
            }
            // a link whose text names another address: an attachment's asks first ("Open this
            // link?"), as the reader's does; a file in Files keeps the plain way
            WebEvent::RiskyLink(url, text) if self.files.preview.as_ref().is_some_and(|p| matches!(p.shown, Some(Shown::Doc { .. }))) => {
                let text = if self.files.preview.as_ref().is_some_and(|p| p.att.is_some()) { text } else { String::new() };
                self.files_preview_link(cx, &url, &text);
            }
            WebEvent::Preview(seq, result) => {
                let Some(preview) = self.files.preview.as_mut() else { return; };
                if preview.cover_capture == Some(seq) {
                    preview.cover_capture = None;
                    if self.files.preview_web_place == Place::Parked {
                        preview.covered_still = result.ok().and_then(|png| image::load_from_memory(&png).ok())
                            .map(|image| Arc::new(image.into_rgba8()));
                        cx.request_redraw_all();
                    }
                    return;
                }
                if preview.shot.as_ref().is_none_or(|shot| shot.0 != seq) { return; }
                let (_, path, reply) = preview.shot.take().unwrap();
                match result.and_then(|png| image::load_from_memory(&png).map_err(|e| e.to_string())) {
                    Ok(image) => {
                        preview.still = Some(Arc::new(image.into_rgba8()));
                        self.shots.push((path, reply));
                        if !self.timers.is_armed(Timer::Shot) { self.timers.arm(Timer::Shot, cx.now()); }
                    }
                    Err(error) => { let _ = reply.send(format!("error could not capture Files preview: {error}")); }
                }
            }
            WebEvent::FileNavigationFailed(error) => {
                self.files_clear_web(cx);
                if let Some(preview) = self.files.preview.as_mut() { preview.use_web = false; preview.web_error = Some(error); }
            }
            _ => {}
        }
        cx.request_redraw_all();
    }

    /// Opens a link clicked in the preview's page (a document or a PDF) or in its rendered
    /// Markdown: the app's own safe handling. A rendered page's click brings the text the link
    /// shows, so `link_warning` can catch one that names another address; a document page's
    /// links were already checked by the engine with their text before they arrive here (an
    /// unchecked one comes as `RiskyLink`, not `Link`), so their text is not at hand. One
    /// click that reaches the app from two hooks opens once (`repeated_link`).
    fn files_preview_link(&mut self, cx: &mut Cx<'_, Msg>, url: &str, text: &str) {
        if let Some(p) = self.files.preview.as_mut() {
            if repeated_link(&mut p.last_link, url, std::time::Instant::now()) { return; }
        }
        // an attachment's links are off when its message's are (marked as phishing, links
        // turned off); a file in Files has no message
        let off = self.files.preview.as_ref().and_then(|p| p.att.as_ref()).is_some_and(|a| self.att_links_off(&a.msg));
        match webview::link_action(url, off) {
            // (automation opens no browser; a link that asks first still asks)
            LinkAct::Browser(u) if crate::automation::enabled() && webview::link_warning(url, text).is_none() => {
                self.status = format!("Automation: browser open requested for {u}").into();
            }
            LinkAct::Compose(_) => { self.files_close_preview(cx); self.follow_link_with(cx, url, false); }
            _ => self.follow_checked_link(cx, url, text, off),
        }
        self.files_blur_for_question();
    }

    /// A question ("Open anyway?", "Open this link?") came up over the preview: its page lets go
    /// of the keyboard, so the keys go to the question.
    fn files_blur_for_question(&self) {
        if self.rx.risky.is_some() {
            if let Some(web) = self.files.preview_web.as_ref() { web.focus(false); }
        }
    }

    pub(super) fn files_close_preview(&mut self, cx: &mut Cx<'_, Msg>) {
        self.files_clear_web(cx);
        if let Some(preview) = self.files.preview.take() {
            if let Some((_, _, reply)) = preview.shot { let _ = reply.send("error Files preview closed before capture".into()); }
            // an attachment's preview never took the focus from the reader
            if preview.home == RailItem::Files { self.focus.focus(Fid::Files); }
            cx.request_redraw_all();
        }
    }

    pub(in crate::ui::window) fn files_shot_waits(&mut self, path: std::path::PathBuf, reply: &std::sync::mpsc::Sender<String>) -> bool {
        if self.files.preview_web_place != Place::Shown { return false; }
        let Some(preview) = self.files.preview.as_mut().filter(|p| p.use_web && !p.start_web && p.shot.is_none()) else { return false };
        let Some(seq) = self.files.preview_web.as_mut().and_then(|web| web.preview().ok()) else { return false };
        preview.shot = Some((seq, path, reply.clone()));
        true
    }

    pub(in crate::ui::window) fn files_shot_done(&mut self) {
        if let Some(preview) = self.files.preview.as_mut() { preview.still = None; }
    }

    /// The preview is up in the view on screen (Files', or an attachment's over the reader).
    pub(in crate::ui::window) fn files_has_preview(&self) -> bool {
        self.files.preview.as_ref().is_some_and(|p| p.home == self.view)
    }

    /// A popup meets the preview's slot (or one that closed still fades over it: `web_before_draw`
    /// keeps the cover until the fade is done, v32-flicker).
    fn files_preview_covered(&self, slot: Rect) -> bool { self.rx.web_cover.covers(slot) }

    fn files_capture_cover(&mut self, cx: &mut Cx<'_, Msg>, covered: bool) {
        let Some(preview) = self.files.preview.as_mut() else { return; };
        // the frame the preview comes back in still draws its still: `prime_show` writes that frame
        // under the view, and WebView2 takes a frame to draw again after it was parked (a white
        // placeholder flashed there, v32-flicker); it goes once the view was shown
        if !covered && self.files.preview_web_place != Place::Parked {
            preview.covered_still = None;
            preview.cover_capture = None;
        } else if self.files.preview_web_place == Place::Shown && !preview.start_web
            && preview.covered_still.is_none() && preview.cover_capture.is_none() {
            if let Some(web) = self.files.preview_web.as_mut() {
                let shot = if cx.child_window_capabilities().synchronous_capture { web.capture(cx) } else { None };
                // the window's own pixels under the preview, before the host parks it (`MailWeb::prime`)
                if let Some(i) = shot.as_ref() { web.prime(i); }
                preview.covered_still = shot.and_then(|(w, h, rgba)| image::RgbaImage::from_raw(w, h, rgba)).map(Arc::new);
                if preview.covered_still.is_none() { preview.cover_capture = web.preview().ok(); }
            }
        }
    }

    pub(in crate::ui::window) fn files_before_draw(&mut self, cx: &mut Cx<'_, Msg>) {
        // the preview goes with its view; an attachment's also with its message (another one
        // opened, the reader closed or covered by the composer)
        let gone = self.signed_out() || match self.files.preview.as_ref() {
            Some(p) => p.home != self.view || p.att.as_ref().is_some_and(|a| !self.att_preview_wanted(&a.msg)),
            None => self.view != RailItem::Files,
        };
        if gone {
            self.files_close_preview(cx);
            return;
        }
        if let Some(failure) = self.files.preview_web.as_ref().and_then(MailWeb::file_failure) {
            self.files_discard_web(cx);
            // A different file is still waiting for the previous view to clear. Its bytes
            // have not been handed to WebView2 yet, so it can start in a fresh child.
            let waiting = self.files.preview.as_ref().is_some_and(|p| p.start_web);
            let error = if failure == FileFailure::Clear && waiting {
                let pdf = self.files.preview.as_ref().is_some_and(|p| matches!(p.shown, Some(Shown::Pdf(_))));
                self.files_create_web(cx, pdf).err()
            } else {
                Some(format!("{} stopped while displaying this preview.", webview::ENGINE))
            };
            if let Some(preview) = self.files.preview.as_mut().filter(|p| p.use_web) {
                preview.navigation_posted = false;
                if let Some(error) = error {
                    preview.use_web = false;
                    preview.start_web = false;
                    if let Some((_, _, reply)) = preview.shot.take() {
                        let _ = reply.send(format!("error could not capture Files preview: {error}"));
                    }
                    preview.web_error = Some(error);
                }
            }
        }
        if let Some(preview) = &self.files.preview {
            let covered = self.files_preview_covered(preview.slot);
            self.files_capture_cover(cx, covered);
        }
    }

    /// Whether the Files preview's page was live (WebView2's, shown) in the last frame and its
    /// slot meets `r`: a fade from the last frame's pixels there would start from the placeholder
    /// under the page, not from the page (v32-flicker).
    pub(in crate::ui::window) fn live_files_page_meets(&self, r: Rect) -> bool {
        self.files_has_preview() && self.files.preview_web_place == Place::Shown
            && self.files.preview.as_ref().is_some_and(|p| p.slot.x < r.right() && r.x < p.slot.right() && p.slot.y < r.bottom() && r.y < p.slot.bottom())
    }

    /// Layers (Windows): during the draw, right after the preview's own overlay, its page where
    /// it shows (the frames `files_place_preview` shows it in after the frame).
    #[cfg(windows)]
    pub(in crate::ui::window) fn put_files_layer(&self, cx: &mut Cx<'_, Msg>, p: &mut Painter) {
        let Some(web) = self.files.preview_web.as_ref().filter(|w| w.layered()) else { return };
        let Some(preview) = self.files.preview.as_ref() else { return };
        let use_web = !self.signing_out && web.file_clear_ready() && preview.use_web && preview.still.is_none();
        let coming = self.files.preview_web_place == Place::Shown || preview.shell_presented;
        if use_web && coming && webview::placement(preview.slot, true, false) == Place::Shown { web.put(cx, p, preview.slot); }
    }

    pub(in crate::ui::window) fn files_web(&self) -> Option<&MailWeb> { self.files.preview_web.as_ref() }

    /// The file the Files preview shows now (its preview's number), while it is up.
    pub(in crate::ui::window) fn files_preview_shown_seq(&self) -> Option<u64> {
        self.files.preview.as_ref().filter(|p| p.home == self.view).map(|p| p.seq)
    }

    /// Layers were turned off (a layer failed, a screen reader started): a layered preview page
    /// goes, and the file it showed starts again in a windowed page made in its place (a PDF's
    /// bytes are taken back from the old page first).
    #[cfg(windows)]
    pub(in crate::ui::window) fn files_forget_layered(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        if !self.files.preview_web.as_ref().is_some_and(MailWeb::layered) { return false; }
        let seq = self.files.preview.as_ref().filter(|p| p.use_web).map(|p| p.seq);
        let pdf = seq.and_then(|seq| self.files.preview_web.as_ref().and_then(|web| web.take_file_pdf(seq)));
        self.files_discard_web(cx);
        let Some(p) = self.files.preview.as_mut().filter(|p| p.use_web) else { return true };
        if !p.restart_web(pdf) { return true; }
        let is_pdf = matches!(p.shown, Some(Shown::Pdf(_)));
        let error = self.files_create_web(cx, is_pdf).err();
        if let Some(web) = self.files.preview_web.as_ref() { web.set_background(webview::file_stage_bg(is_pdf)); }
        if let (Some(p), Some(e)) = (self.files.preview.as_mut(), error) {
            p.use_web = false;
            p.start_web = false;
            p.web_error = Some(e);
        }
        true
    }

    pub(in crate::ui::window) fn files_place_preview(&mut self, cx: &mut Cx<'_, Msg>, bmp: &mdshared_text::Bitmap, damage: Rect) {
        let slot = self.files.preview.as_ref().map_or(Rect::default(), |p| p.slot);
        let covered = self.files_preview_covered(slot);
        if covered { self.files_capture_cover(cx, true); }
        if let Some(web) = &self.files.preview_web {
            let use_web = !self.signing_out && web.file_clear_ready() && self.files.preview.as_ref().is_some_and(|p| p.use_web);
            // layers: a still shows only for a screenshot (the page is not in the frame's pixels)
            let covered = covered || (web.layered() && self.files.preview.as_ref().is_some_and(|p| p.still.is_some()));
            let mut place = webview::placement(slot, use_web, covered);
            // coming on screen: this frame's pixels under it first (`MailWeb::prime_show`), or the
            // Files list behind shows through the preview until WebView2 has drawn (v32-flicker).
            // Only from a draw call that drew the whole slot (the frame may come in pieces): else
            // the view waits where it was for a frame that draws the slot
            // coming on screen: the preview's own frame was presented first (R5)
            if place == Place::Shown && self.files.preview_web_place != Place::Shown {
                if let Some(p) = self.files.preview.as_mut().filter(|p| !p.shell_presented) {
                    p.shell_presented = true;
                    place = self.files.preview_web_place;
                    cx.request_redraw(slot);
                }
            }
            if cx.child_window_capabilities().reveal && !web.layered() && place == Place::Shown && self.files.preview_web_place != Place::Shown {
                let whole = damage.x <= slot.x + 0.5 && damage.y <= slot.y + 0.5 && damage.right() >= slot.right() - 0.5 && damage.bottom() >= slot.bottom() - 0.5;
                if whole { web.prime_show(slot, cx.scale(), bmp); } else { place = self.files.preview_web_place; cx.request_redraw(slot); }
            }
            if place != Place::Shown && self.files.preview_web_place == Place::Shown {
                web.focus(false);
            }
            web.place(cx, slot, place);
            self.files.preview_web_place = place;
            // back from parked with its still drawn once more (`files_capture_cover`): the next
            // frame lets the still go, so the next park takes a new one
            if place == Place::Shown && self.files.preview.as_ref().is_some_and(|p| p.covered_still.is_some()) { cx.request_redraw(slot); }
            if place == Place::Shown && (cx.focused() || crate::automation::enabled()) {
                if let Some(p) = self.files.preview.as_mut().filter(|p| p.start_web && !p.navigation_posted) {
                    p.navigation_posted = true;
                    let seq = p.seq;
                    // The host applies the child placement after draw returns. A posted callback
                    // starts navigation only once the native visibility adapter confirms it.
                    post::hop(move |sh, cx| sh.files_start_web(cx, seq));
                }
            }
        }
        self.files_next_thumb(cx);
    }

    fn files_next_thumb(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.view != RailItem::Files || self.files.thumb_work.is_some() { return; }
        let prefs = model::settings();
        if !prefs.show_thumbnails { return; }
        let now = cx.now();
        self.files.thumb_retry.retain(|_, at| *at > now);
        if let Some(at) = self.files.thumb_retry.values().min().copied() {
            self.timers.arm_in(Timer::FilesThumb, now, at.saturating_duration_since(now));
        }
        let Some(page) = self.files.page.as_mut() else { return };
        let ids = page.visible_images();
        let visible = self.files.preview.as_ref().filter(|p| p.image()).map(|p| {
            p.hits.iter().filter_map(|(hit, _)| match hit { Control::Image(i) => p.order.get(*i).cloned(), _ => None }).collect::<Vec<_>>()
        });
        let ids = visible.as_deref().unwrap_or(&ids);
        let Some((cache_key, node)) = ids.iter().filter_map(|id| {
            let node = files::node(id)?;
            let cache_key = model::thumb_key(&node)?;
            (!page.thumbs.contains(&cache_key) && !self.files.thumb_retry.contains_key(&cache_key) && model::node_can_thumb(&node, &prefs)).then_some((cache_key, node))
        }).next() else { return };
        let name = node["name"].as_str().unwrap_or("").to_string();
        let blob = node["blobId"].as_str().unwrap_or("").to_string();
        let mime = files::mime(&node);
        let account = files::acc_of(&node);
        if let Session::Live { client, .. } = &self.session {
            self.files.thumb_work = Some(cache_key.clone());
            let c = client.clone();
            std::thread::spawn(move || {
                let result = model::fetch_thumb(&c, &account, &blob, &name, &mime);
                post::hop(move |sh, cx| {
                    if !sh.is_live(&c) || sh.files.thumb_work.as_deref() != Some(&cache_key) { return; }
                    sh.files.thumb_work = None;
                    if matches!(result, Err(false)) {
                        let now = cx.now();
                        sh.files.thumb_retry.insert(cache_key, now + Timer::FilesThumb.delay());
                        let delay = sh.files.thumb_retry.values().min().unwrap().saturating_duration_since(now);
                        sh.timers.arm_in(Timer::FilesThumb, now, delay);
                    } else if let Some(page) = sh.files.page.as_mut() {
                        let image = result.ok();
                        let bytes = image.as_ref().map_or(0, model::raster_bytes);
                        page.thumbs.insert(cache_key, image, bytes);
                    }
                    cx.request_redraw_all();
                });
            });
        } else {
            let image = if let Some(image) = demo::files_picture(&name) { Some(image) } else { model::thumbnail(&name, &mime, &demo_file_bytes(&blob, &name)) };
            let bytes = image.as_ref().map_or(0, model::raster_bytes);
            page.thumbs.insert(cache_key, image, bytes);
            cx.request_redraw_all();
        }
    }

    pub(super) fn draw_files_preview(&mut self, p: &mut Painter, f: &Frame, toast_height: f32) {
        let files_home = self.files.preview.as_ref().is_some_and(|p| p.home == RailItem::Files);
        let notice_height = if toast_height > 0.0 { self.files_toast_offset() + toast_height }
            else if files_home && self.files_can_undo() { FILES_STATUS_INSET + 8.0 } else { 0.0 };
        let Some(preview) = self.files.preview.as_mut() else { return };
        // a file's preview draws its gallery's thumbnails from the Files page; an attachment has none
        let page = if files_home { let Some(page) = self.files.page.as_mut() else { return }; Some(page) } else { None };
        preview.draw(p, f, self.pointer, page, notice_height, &self.col.pal);
    }

    pub(super) fn files_preview_command(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> String {
        if let Some(path) = name.strip_prefix("fixture ").filter(|_| self.demo && crate::automation::enabled()) {
            return self.files_fixture_preview(cx, path);
        }
        if let Some(key) = name.strip_prefix("key ").filter(|_| self.demo && crate::automation::enabled()) {
            let Some(p) = self.files.preview.as_ref().filter(|p| p.use_web && !p.start_web) else { return "error preview unavailable".into(); };
            let vk = match key { "escape" => 0x1B, "left" => 0x25, "right" => 0x27, "f5" => 0x74, "f12" => 0x7B, "ctrl-p" => 0x50, "ctrl-s" => 0x53, "ctrl-z" => 0x5A, _ => return "error unknown key".into() };
            let Some((name, mods)) = webview::file_accel_key(vk, key.starts_with("ctrl-"), false, false, self.preview_undo_is_latest(self.files_undo_at())) else { return "error key not handled".into() };
            self.files_web_event(cx, webview::file_tag(p.seq), WebEvent::Key { name, mods, repeat: false });
            return "ok".into();
        }
        // `web-link URL [TEXT]`: a link clicked in the preview's page, as the page reports it (with
        // the text it shows: one the page found worth a question)
        if let Some(rest) = name.strip_prefix("web-link ").filter(|_| self.demo && crate::automation::enabled()) {
            let Some(p) = self.files.preview.as_ref() else { return "error no preview".into(); };
            let tag = webview::file_tag(p.seq);
            let (url, text) = rest.trim().split_once(' ').map_or((rest.trim(), ""), |(u, t)| (u, t.trim()));
            let event = if text.is_empty() { WebEvent::Link(url.into()) } else { WebEvent::RiskyLink(url.into(), text.into()) };
            self.files_web_event(cx, tag, event);
            return "ok".into();
        }
        if matches!(name, "fixture-link" | "fixture-submit") && self.demo && crate::automation::enabled() {
            let Some(web) = self.files.preview_web.as_ref() else { return "error no WebView".into(); };
            if name == "fixture-link" {
                web.script("for(const f of document.querySelectorAll('iframe')){const a=f.contentDocument?.querySelector('a');if(a && f.getBoundingClientRect().width>0){a.click();break;}}");
            } else {
                web.script("for(const f of document.querySelectorAll('iframe')){const form=f.contentDocument?.querySelector('form');if(form && f.getBoundingClientRect().width>0){form.requestSubmit();break;}}");
            }
            return "ok".into();
        }
        match name {
            "close" => self.files_close_preview(cx),
            "next" => self.files_preview_control(cx, Control::Next),
            "prev" => self.files_preview_control(cx, Control::Previous),
            #[cfg(any(target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader"))))]
            "loaded" => return json!({
                "web_loaded": self.files.preview_web.as_ref().is_some_and(MailWeb::file_loaded),
                "placement": format!("{:?}", self.files.preview_web_place),
            }).to_string(),
            "state" => return self.files.preview.as_ref().map(|p| json!({
                "key": p.key, "name": p.name, "web": p.use_web, "web_error": p.web_error, "attachment": p.att.is_some(),
                "web_started": p.use_web && !p.start_web, "views": self.files.preview_web_starts,
                "scroll": p.scroll, "scroll_limit": p.scroll_limit, "text_draw_us": p.text_draw_us,
                "placement": format!("{:?}", self.files.preview_web_place),
                "slot_bottom": p.slot.bottom(), "covered_still": p.covered_still.is_some(),
                "download_rect": p.hits.iter().find(|(control, _)| *control == Control::Download).map(|(_, r)| [r.cx(), r.cy()]),
                "kind": match p.shown { None => "loading", Some(Shown::Image(_)) => "image", Some(Shown::Text(..)) => "text",
                    Some(Shown::Markdown(..)) => "markdown", Some(Shown::Doc { .. }) => "document", Some(Shown::Pdf(_)) => "pdf", Some(Shown::Error(_)) => "error" }
            }).to_string()).unwrap_or_else(|| "closed".into()),
            _ => return "error preview command".into(),
        }
        "ok".into()
    }

    // Use only demo fixtures staged beside the automation screenshots. Normal Files continues
    // through the account-scoped worker and the server's EML parser.
    fn files_fixture_preview(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> String {
        use std::io::Read;
        let Some(root) = std::env::var_os("MDMAIL_SHOTS_DIR").and_then(|p| std::fs::canonicalize(p).ok()) else {
            return "error no screenshot fixture directory".into();
        };
        let Ok(path) = std::fs::canonicalize(name) else { return "error no fixture".into(); };
        if path == root || !path.starts_with(&root) { return "error fixture outside screenshot directory".into(); }
        let label = path.file_name().unwrap_or_default().to_string_lossy().to_string();
        let mime = crate::compose::mime_for(&label);
        let Ok(meta) = std::fs::metadata(&path) else { return "error fixture metadata".into(); };
        if !meta.is_file() || meta.len() > model::MAX_IMAGE_BYTES { return "error invalid fixture size".into(); }
        let Ok(kind) = model::preview_start(&label, mime, meta.len()) else { return "error unsupported fixture".into(); };
        self.files_close_preview(cx);
        self.files.preview_seq = self.files.preview_seq.wrapping_add(1);
        let seq = self.files.preview_seq;
        self.files.preview = Some(FilePreview::new(self.rec_account(), "automation-fixture".into(), label,
            crate::human_size(meta.len()), vec!["automation-fixture".into()], seq));
        std::thread::spawn(move || {
            let limit = if matches!(kind, Kind::Text | Kind::Markdown | Kind::Csv | Kind::Calendar) { model::TEXT_SHOW_BYTES as u64 + 1 } else { model::MAX_IMAGE_BYTES };
            let mut bytes = Vec::new();
            let shown = match std::fs::File::open(path).and_then(|f| f.take(limit).read_to_end(&mut bytes)) {
                Ok(_) if kind == Kind::Eml => {
                    let body = bytes.windows(4).position(|separator| separator == b"\r\n\r\n")
                        .map_or(&[][..], |i| &bytes[i + 4..]);
                    let shown = String::from_utf8_lossy(&body[..body.len().min(model::TEXT_SHOW_BYTES)]);
                    model::eml_preview(&json!({
                        "subject": "Files preview fixture",
                        "htmlBody": [{"partId": "1", "type": "text/html"}],
                        "bodyValues": {"1": {"value": shown, "isTruncated": body.len() > model::TEXT_SHOW_BYTES}}
                    }))
                }
                Ok(_) => model::preview_bytes(&bytes, mime, kind),
                Err(error) => Shown::Error(error.to_string()),
            };
            post::hop(move |sh, cx| sh.files_preview_landed(cx, seq, shown));
        });
        cx.request_redraw_all();
        "ok".into()
    }

    pub(super) fn files_preview_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if self.files.preview.is_some() && matches!(event, Event::Key(k) if !k.repeat
            && k.name.as_ref().is_some_and(|name| webview::preview_undo_key(name, k.mods)))
            && self.preview_undo_is_latest(self.files_undo_at())
        {
            self.undo_last(cx);
            return true;
        }
        let Some(preview) = self.files.preview.as_mut() else { return false };
        if preview.md.as_mut().is_some_and(|md| md.horizontal_event(event, cx.now())) {
            cx.request_redraw_all();
            return true;
        }
        if let Some(mut extent) = preview.text_extent {
            extent.offset = f64::from(preview.scroll);
            let out = preview.text_bar.event(cx, extent, event, preview.slot);
            if let Some(offset) = out.offset { preview.scroll = offset as f32; }
            if out.taken { return true; }
        }
        let mut link = None;
        let action = match event {
            Event::Press { x, y, button: Button::Left, .. } => {
                preview.pressed = preview.at(*x, *y);
                if preview.pressed.is_none() && preview.can_grab((*x, *y), cx.scale()) {
                    preview.image_view.drag = Some((*x, *y));
                    cx.set_cursor(Cursor::Grabbing);
                }
                None
            }
            Event::Release { x, y, button: Button::Left } => {
                if preview.image_view.drag.take().is_some() {
                    cx.set_cursor(if preview.can_grab((*x, *y), cx.scale()) { Cursor::Grab } else { Cursor::Default });
                }
                let control = preview.pressed.take().filter(|at| Some(*at) == preview.at(*x, *y));
                // a rendered Markdown page's link, when the click was not on a header button
                if control.is_none() { link = preview.md_link_at(*x, *y); }
                control
            }
            Event::Focus(false) | Event::PressLost { .. } => {
                preview.pressed = None;
                preview.image_view.drag = None;
                cx.set_cursor(Cursor::Default);
                None
            }
            Event::Wheel { dx, dy, .. } => {
                if preview.image() && preview.slot.contains(self.pointer.0, self.pointer.1) && *dy != 0.0 {
                    preview.image_zoom(cx.scale(), 1.25_f32.powf((dy / 120.0).clamp(-8.0, 8.0)), self.pointer);
                    cx.set_cursor(if preview.image_view.drag.is_some() { Cursor::Grabbing }
                        else if preview.can_grab(self.pointer, cx.scale()) { Cursor::Grab } else { Cursor::Default });
                } else { preview.scroll_wheel(*dx, *dy, cx.mods().shift); }
                None
            }
            Event::Key(k) if !k.repeat => match k.name {
                Some(KeyName::Escape) => Some(Control::Close),
                Some(KeyName::Left) => Some(Control::Previous),
                Some(KeyName::Right) => Some(Control::Next),
                Some(KeyName::Up) => { preview.wheel(-42.0); None }
                Some(KeyName::Down) => { preview.wheel(42.0); None }
                Some(KeyName::PageUp) => { preview.wheel(-preview.slot.h * 0.8); None }
                Some(KeyName::PageDown) => { preview.wheel(preview.slot.h * 0.8); None }
                Some(KeyName::Char('+')) => Some(Control::ZoomIn),
                Some(KeyName::Char('-')) => Some(Control::ZoomOut),
                _ => None,
            },
            Event::PointerMove { x, y } => {
                let cursor = if let Some(size) = preview.image_size().filter(|_| preview.image_view.drag.is_some()) {
                    preview.image_view.drag_to((*x, *y), preview.slot, size, cx.scale());
                    Cursor::Grabbing
                } else if preview.can_grab((*x, *y), cx.scale()) {
                    Cursor::Grab
                } else if preview.md_link_at(*x, *y).is_some() { Cursor::Hand } else { Cursor::Default };
                cx.set_cursor(cursor);
                None
            }
            Event::Press { .. } | Event::Release { .. } | Event::Key(_) | Event::Text(_) => None,
            _ => return false,
        };
        if let Some(action) = action { self.files_preview_control(cx, action); }
        if let Some((url, text)) = link { self.files_preview_link(cx, &url, &text); }
        cx.request_redraw_all();
        true
    }

    pub(in crate::ui::window) fn files_preview_bar_timer(&mut self, cx: &mut Cx<'_, Msg>, name: &str) {
        let blocked = self.popups().any() || self.modal_open() || !self.files_has_preview();
        let Some(preview) = self.files.preview.as_mut() else { return };
        if blocked { preview.text_bar.block(cx); return; }
        let Some(mut extent) = preview.text_extent else { return };
        extent.offset = f64::from(preview.scroll);
        let out = preview.text_bar.timer(cx, extent, name, preview.slot);
        if let Some(offset) = out.offset { preview.scroll = offset as f32; }
    }

    fn files_preview_control(&mut self, cx: &mut Cx<'_, Msg>, action: Control) {
        let Some(preview) = self.files.preview.as_mut() else { return };
        match action {
            Control::Close => self.files_close_preview(cx),
            Control::Previous | Control::Next | Control::Image(_) => {
                let next = if let Control::Image(i) = action { preview.order.get(i).cloned() } else { preview.neighbour(action == Control::Next) };
                if let Some(id) = next.filter(|id| id != &preview.key) { self.files_preview(cx, &id); }
            }
            Control::Download if preview.att.is_some() => {
                let Some(att) = preview.att.clone() else { return };
                self.save_att_value(cx, att.value);
            }
            Control::Open => {
                let Some(att) = preview.att.clone() else { return };
                self.open_att_value(cx, &att.msg, att.value);
                self.files_blur_for_question();
            }
            Control::Download => {
                if self.files.page.as_ref().is_some_and(|p| p.busy.is_some()) { return; }
                let key = preview.key.clone();
                let login = preview.login.clone();
                self.files_download(cx, &login, &key);
            }
            Control::Details => preview.details = !preview.details,
            Control::More => {
                let Some((_, anchor)) = preview.hits.iter().find(|(id, _)| *id == Control::More) else { return };
                let items = vec![
                    Item::new(Pick::FilePreview(preview.seq, PreviewAction::Details), "Details").checked(preview.details),
                    Item::new(Pick::FilePreview(preview.seq, PreviewAction::Rotate), "Rotate"),
                ];
                let mut menu = Menu::new(items, anchor.x, anchor.bottom(), false).around(*anchor).min_width(160.0);
                menu.set_high_contrast(cx.high_contrast());
                self.menu = Some(menu.into());
            }
            Control::ZoomIn => preview.image_zoom(cx.scale(), 1.25, self.pointer),
            Control::ZoomOut => preview.image_zoom(cx.scale(), 1.0 / 1.25, self.pointer),
            Control::Fit => preview.image_view = ImageView::default(),
            Control::Actual => preview.image_view = ImageView { zoom: Some(1.0), ..ImageView::default() },
            Control::MarkdownWidth => if let Some(md) = preview.md.as_mut() { md.toggle_width(preview.scroll); },
            Control::Rotate => if let Some(Shown::Image(image)) = preview.shown.as_mut() {
                *image = Arc::new(image::imageops::rotate90(image.as_ref()));
                preview.image_view.pan = (0.0, 0.0);
            },
        }
    }

    pub(in crate::ui::window) fn files_preview_menu_chose(&mut self, cx: &mut Cx<'_, Msg>, seq: u64, action: PreviewAction) {
        if self.files.preview.as_ref().is_none_or(|preview| preview.seq != seq) { return; }
        self.files_preview_control(cx, match action {
            PreviewAction::Details => Control::Details,
            PreviewAction::Rotate => Control::Rotate,
        });
        cx.request_redraw_all();
    }

    /// Message `msg`'s attachment `a` (the open message's, or a conversation card's) in the
    /// preview, over the reader. False when it has no preview here (a kind left to another app, too
    /// large, or its account not connected): the caller opens or saves it as before.
    pub(in crate::ui::window) fn preview_att_value(&mut self, cx: &mut Cx<'_, Msg>, msg: &str, a: Value) -> bool {
        let name = crate::attachments::save_name(&a);
        let mime = a["type"].as_str().unwrap_or("").to_string();
        let size = a["size"].as_u64().unwrap_or(0);
        let Some(kind) = att_preview_kind(&name, &mime, size, &a) else { return false };
        if self.view != RailItem::Mail { return false; }
        // through the message's own login and account (the demo reads its own files)
        let client = match &self.session {
            Session::Live { .. } => match self.row_client(msg) { Some(c) => Some(c), None => return false },
            _ if self.demo => None,
            _ => return false,
        };
        self.files_close_preview(cx);
        self.files.preview_seq = self.files.preview_seq.wrapping_add(1);
        let seq = self.files.preview_seq;
        let key = format!("attachment:{msg}:{}", a["blobId"].as_str().unwrap_or(""));
        let mut preview = FilePreview::new(self.rec_account(), key.clone(), name.clone(), model::preview_sub(&name, &mime, size), vec![key], seq);
        preview.home = RailItem::Mail;
        preview.att = Some(AttSource { msg: msg.to_string(), value: a.clone() });
        self.files.preview = Some(preview);
        self.rx.last = format!("preview {name}");
        match client {
            Some(c) => {
                std::thread::spawn(move || {
                    let shown = guarded_load(|| load_att_preview(Some(c.as_ref()), &a, &name, &mime, kind));
                    post::hop(move |sh, cx| sh.files_preview_landed(cx, seq, shown));
                });
            }
            None => {
                let shown = guarded_load(|| load_att_preview(None, &a, &name, &mime, kind));
                self.files_preview_landed(cx, seq, shown);
            }
        }
        cx.request_redraw_all();
        true
    }

    /// An attachment's preview stays while its message is on screen: the open message, or a card
    /// of its conversation, in a reader the composer does not cover.
    fn att_preview_wanted(&self, msg: &str) -> bool {
        self.reader_shown() && (self.reader.guard.is_open(msg) || self.card_is_here(msg))
    }
}

/// Whether attachment `a` previews in the app.
pub(in crate::ui::window) fn att_can_preview(a: &Value) -> bool {
    att_preview_kind(&crate::attachments::save_name(a), a["type"].as_str().unwrap_or(""), a["size"].as_u64().unwrap_or(0), a).is_some()
}

/// The kind attachment `a` previews as: the Files preview's, within its caps. None when it is left
/// to another app, too large, has nothing to download, or is a message inside a winmail.dat (the
/// server parses a message only from a blob of its own).
fn att_preview_kind(name: &str, mime: &str, size: u64, a: &Value) -> Option<Kind> {
    let kind = model::preview_start(name, mime, size).ok()?;
    let inner = a.get("tnef").is_some() || a.get("smime").is_some();
    let blob = a["blobId"].as_str().is_some_and(|b| !b.is_empty());
    if (kind == Kind::Eml && inner) || (!blob && !inner) { return None; }
    Some(kind)
}

/// Loads an attachment's preview (blocking: a worker). A file inside a winmail.dat is decoded
/// from it again (`tnef::fetch`, the parent capped); anything else goes through the Files
/// preview's capped download, or the server's parser for a message or a calendar. The demo
/// (`c` None) shows its own made-up files. Its page never loads remote content: an attachment is
/// untrusted, whatever the reader's policy for message bodies.
fn load_att_preview(c: Option<&jmap::Client>, a: &Value, name: &str, mime: &str, kind: Kind) -> Shown {
    let blob = a["blobId"].as_str().unwrap_or("");
    match c {
        Some(c) if a.get("tnef").is_some() || a.get("smime").is_some() => match crate::tnef::fetch(c, a) {
            Ok(bytes) => model::preview_bytes_with(&bytes, mime, kind, false),
            Err(e) => Shown::Error(e),
        },
        Some(c) => model::load_preview_with(c, &c.account, blob, mime, kind, false),
        None => match kind {
            Kind::Image => demo::files_picture(name).map(Shown::Image)
                .unwrap_or_else(|| model::preview_bytes_with(&demo_file_bytes(blob, name), mime, kind, false)),
            Kind::Eml => model::eml_preview_with(&json!({
                "subject": "Offsite travel arrangements",
                "from": [{"name": "Robin Ashgrove", "email": "robin@example.com"}],
                "to": [{"name": "Travel Team", "email": "travel@example.com"}],
                "htmlBody": [{"partId": "1", "type": "text/html"}],
                "bodyValues": {"1": {"value": "<p>The travel plan is attached.</p>"}}
            }), false),
            Kind::Calendar => model::calendar_preview(&[json!({
                "@type": "Event", "title": "Design review", "start": "2026-12-17T10:00:00", "duration": "PT1H",
                "locations": {"l1": {"name": "Room 3.14"}},
                "description": "Let's go through the new reader together. Bring your notes."
            })]),
            _ => model::preview_bytes_with(&demo_file_bytes(blob, name), mime, kind, false),
        },
    }
}

/// A preview's load on its worker, a panic in a decoder or parser (an untrusted file) included:
/// that shows as an error instead of leaving the preview loading.
fn guarded_load(load: impl FnOnce() -> Shown) -> Shown {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(load))
        .unwrap_or_else(|_| Shown::Error("This file could not be read for a preview. Download it to open it.".into()))
}
