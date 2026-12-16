//! Layout and painting of the controls around the composer editor.

use super::*;

const PROOF: &str = "M1.5 10l3-7 3 7M2.7 7.5h3.6M7.5 11l2 2 5-5";

pub(super) struct AttachmentCard {
    pub row: usize,
    x: f32,
    width: f32,
    size_width: f32,
}

pub(super) fn attachment_layout(p: &mut Painter, m: &Metrics, width: f32, atts: &[(String, String, String)]) -> Vec<AttachmentCard> {
    let mut row = 0;
    let mut x = 0.0;
    atts.iter().map(|(name, size, _)| {
        let size_width = p.measure(Face::Ui, m.text_small, size).ceil();
        let name_width = p.measure(Face::Ui, m.text_small, name).ceil();
        let width_of_card = (64.0 + name_width + size_width).min(width);
        if x + width_of_card > width && x > 0.0 {
            row += 1;
            x = 0.0;
        }
        let card = AttachmentCard { row, x, width: width_of_card, size_width };
        x += width_of_card + 6.0;
        card
    }).collect()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_attachment_tray(p: &mut Painter, cols: &Colours, m: &Metrics, area: Rect,
    atts: &[(String, String, String)], tray: &[AttachmentCard], c: &mut Composer, look: &Look)
{
    if tray.is_empty() { return; }
    let pal = &cols.pal;
    hairline(p, pal, area.x, area.y, area.w);
    for (i, file) in tray.iter().enumerate() {
        if !(c.att_first..c.att_first + c.att_visible).contains(&file.row) { continue; }
        let (name, size, badge) = &atts[i];
        let r = Rect::new(c.att_view.x + file.x, c.att_view.y + (file.row - c.att_first) as f32 * ATT_ROW_H, file.width, 29.0);
        p.frame(r, tk::RADIUS_CARD, cols.card_fill(), pal.line);
        let (tile, glyph) = file_tile(badge);
        let tr = Rect::new(r.x + 4.0, r.cy() - 10.0, 20.0, 20.0);
        let (tile, ink) = if look.high_contrast { (pal.accent, pal.on_accent) } else { (tile, tk::INK_WHITE) };
        p.rbox(tr, tk::RADIUS_SM, tile);
        p.icon(glyph, 13.0, tr.cx(), tr.cy(), ink);
        let part = Part::AttRemove(i as u16);
        let close = Rect::new(r.right() - 26.0, r.cy() - 11.0, 22.0, 22.0);
        let name_x = tr.right() + 6.0;
        let size_x = (close.x - file.size_width - 3.0).max(name_x);
        let name_w = (size_x - name_x - 5.0).max(0.0);
        let shown = mid_ellipsis(p, m.text_small, name, name_w);
        p.text(Face::Ui, m.text_small, name_x, r.cy(), &shown, pal.text, name_w);
        p.text(Face::Ui, m.text_small, size_x, r.cy(), size, pal.muted, (close.x - size_x).max(0.0));
        if look.hover == Some(part) { p.rbox(close, tk::RADIUS_SM, pal.hover); }
        p.icon(icons::CROSS, 10.0, close.cx(), close.cy(), pal.muted);
        c.parts.push((part, close));
    }
    if let Some((track, thumb)) = c.attachment_bar() {
        mdshared_ui::scroll::draw_scrollbar(p, pal, track, thumb, c.att_pointer.active().0);
    }
}

pub(super) fn draw_format_row(p: &mut Painter, pal: &Palette, m: &Metrics, area: Rect,
    c: &mut Composer, look: &Look, lk: impl Fn(Part) -> button::Look) -> f32
{
    if !look.compact {
        if c.format_allowed() {
            if let Some(rich) = c.rich_body.as_ref() {
                let h = composer_format::draw_bar(p, pal, area, look, &rich.editor, &mut c.parts);
                hairline(p, pal, area.x, area.y + h - 1.0, area.w);
                return h;
            }
        }
        return 0.0;
    }
    let y = area.cy();
    let has_format = c.format_allowed() && c.rich_body.is_some();
    let right = area.right() - 8.0;
    let mut start_tools = right - if has_format { 60.0 } else { 30.0 };
    let mut left = area.x + 4.0;
    if !look.popped_out {
        let title_w = p.measure(Face::Semibold, m.text, &c.title).ceil();
        let title_w = if has_format { title_w.min((start_tools - left - 279.0).max(28.0)) } else { title_w };
        p.icon(title_glyph(&c.title, &c.of), 16.0, left + 12.0, y, pal.accent);
        p.text(Face::Semibold, m.text, left + 26.0, y, &c.title, pal.text, title_w);
        left += 32.0 + title_w;
        if has_format { p.fill(Rect::new(left, y - 9.0, 1.0, 18.0), pal.line); }
    }
    if let Some(rich) = c.rich_body.as_ref().filter(|_| has_format) {
        composer_format::draw_bar(p, pal, Rect::new(left, area.y, start_tools - left, area.h), look, &rich.editor, &mut c.parts);
        if let Some(link) = c.rect(Part::Format(Format::Link)) {
            let separator = link.right() + 4.0;
            p.fill(Rect::new(separator, y - 9.0, 1.0, 18.0), pal.line);
            start_tools = separator + 5.0;
        }
    }
    for (i, part) in [Part::Proofread, Part::FormatMore].into_iter().take(if has_format { 2 } else { 1 }).enumerate() {
        let r = Rect::new(start_tools + 30.0 * i as f32, y - 14.0, 28.0, 28.0);
        let (glyph, on) = if part == Part::Proofread { (PROOF, c.proofreading) } else { (icons::MORE, false) };
        tool(p, pal, &mut c.parts, r, part, glyph, if on { pal.accent } else { pal.text }, lk(part));
    }
    hairline(p, pal, area.x, area.bottom() - 1.0, area.w);
    area.h
}

pub(super) struct Footer {
    pub top: f32,
    send: Rect,
    tools: Vec<(Part, Rect)>,
    extra_note: Option<(Rect, f32)>,
    save: Option<Rect>,
}

pub(super) fn status(c: &Composer) -> (&str, bool) {
    if c.recovery_failed { (crate::recovery::WRITE_FAILED, true) }
    else if c.note_error && !c.note.is_empty() { (&c.note, true) }
    else if let Some(missing) = c.missing.as_deref() { (missing, true) }
    else { (&c.note, false) }
}

impl Footer {
    pub(super) fn layout(p: &mut Painter, m: &Metrics, area: Rect, c: &Composer, look: &Look) -> Self {
        let file_in = c.offers_file_in();
        let tool_count = if file_in { 7.0 } else { 6.0 };
        let minimum_tools = ROW_PAD * 2.0 + SEND_W + 1.0 + CARET_W + 16.0 + ICON_BTN
            + tool_count * (ICON_BTN + 4.0) - 4.0;
        let small = look.compact || area.w < minimum_tools;
        let h = if small { COMPACT_FOOT_H } else { FOOT_H };
        let bar_top = area.bottom() - h;
        let by = (bar_top + (h - button::HEIGHT) / 2.0).round();
        let send = Rect::new(area.x + ROW_PAD, by, SEND_W, button::HEIGHT);
        let right = area.right() - ROW_PAD;
        let mut tools = Vec::new();
        let closer = if small && look.compact {
            (!look.popped_out).then_some(Part::Close)
        } else if small { None } else { Some(Part::Discard) };
        let status_right = if let Some(part) = closer {
            tools.push((part, Rect::new(right - ICON_BTN, by, ICON_BTN, ICON_BTN)));
            right - ICON_BTN - 8.0
        } else { right };
        let left = if small {
            let attach = Rect::new(send.right() + 12.0, by, ICON_BTN, ICON_BTN);
            let more_w = p.measure(Face::Ui, m.text_small, "More").ceil() + 48.0;
            let more = Rect::new(attach.right() + 4.0, by, more_w, ICON_BTN);
            tools.extend([(Part::Attach, attach), (Part::More, more)]);
            more.right() + 8.0
        } else {
            let schedule = Rect::new(send.right() + 1.0, by, CARET_W, button::HEIGHT);
            tools.push((Part::Schedule, schedule));
            let mut x = schedule.right() + 16.0;
            let mut label_space = (area.w - minimum_tools - p.measure(Face::Ui, m.text_small, &c.save_note) - 20.0).max(0.0);
            for part in [Part::Attach, Part::FromFiles, Part::Templates, Part::Priority, Part::Options, Part::FileIn, Part::Proofread] {
                if part == Part::FileIn && !file_in { continue; }
                let label = tool_label(c, part);
                let label_w = if label.is_empty() { 0.0 } else { p.measure(Face::Ui, m.text, label).ceil().min(140.0) + 6.0 };
                let extra = if label_w <= label_space { label_w } else { 0.0 };
                label_space -= extra;
                let r = Rect::new(x, by, ICON_BTN + extra, ICON_BTN);
                tools.push((part, r));
                x = r.right() + 4.0;
            }
            x + 8.0
        };

        let (note, _) = status(c);
        let save_width = p.measure(Face::Ui, m.text_small, &c.save_note).ceil() + 1.0;
        let note_width = p.measure(Face::Ui, m.text_small, note).ceil() + 1.0;
        let show_save = !c.save_note.is_empty() && c.warn.is_none();
        let show_note = !note.is_empty() && c.warn.is_none();
        let row_room = status_right - left;
        let save_in_bar = show_save && save_width <= row_room;
        let note_in_bar = show_note && note_width + if save_in_bar { save_width + 12.0 } else { 0.0 } <= row_room;
        let wide = |width| Rect::new(area.x + ROW_PAD, 0.0, width, m.text_small + 7.0);
        let mut top = bar_top;
        let save = show_save.then(|| {
            if save_in_bar { Rect::new(status_right - save_width, by, save_width, ICON_BTN) }
            else {
                let r = wide(save_width.min(area.w - 2.0 * ROW_PAD));
                top -= r.h;
                Rect::new(right - r.w, top, r.w, r.h)
            }
        });
        let extra_note = show_note.then(|| {
            if note_in_bar {
                let edge = save.filter(|_| save_in_bar).map_or(status_right, |r| r.x - 12.0);
                (Rect::new(edge - note_width, by, note_width, ICON_BTN), 0.0)
            } else {
                let mut r = wide(area.w - 2.0 * ROW_PAD);
                let lines = p.paragraph_height_wrapped(Face::Ui, m.text_small, r.w, note, Wrap::Anywhere);
                // Long server messages still have a tooltip and leave the editor usable.
                r.h = (lines + 8.0).min(2.0 * (m.text_small + 7.0));
                top -= r.h;
                r.y = top;
                (r, lines)
            }
        });
        Self { top, send, tools, extra_note, save }
    }

    pub(super) fn draw(&self, p: &mut Painter, pal: &Palette, m: &Metrics, c: &mut Composer,
        lk: impl Fn(Part) -> button::Look)
    {
        c.footer_top = self.top;
        c.save_rect = self.save;
        let area = Rect::new(self.send.x - ROW_PAD, self.top, c.att_view.w + ROW_PAD + 5.0, 1.0);
        hairline(p, pal, area.x, area.y, area.w);
        let split = self.tools.iter().any(|(part, _)| *part == Part::Schedule);
        let sr = self.send;
        if split {
            button::draw_corners(p, pal, sr, "", button::Kind::Primary, lk(Part::Send), button::Corners::LEFT);
        } else {
            button::draw(p, pal, sr, "", button::Kind::Primary, lk(Part::Send));
        }
        let send_label = c.busy.unwrap_or("Send");
        let tw = p.measure(Face::Semibold, m.text, send_label);
        let ink = if c.busy.is_some() { pal.faint } else { pal.on_accent };
        if c.busy.is_none() {
            let gx = sr.cx() - (button::LEADING_ICON + button::LEADING_GAP + tw) / 2.0;
            p.icon(icons::SEND, button::LEADING_ICON, gx + button::LEADING_ICON / 2.0, sr.cy(), ink);
            p.text(Face::Semibold, m.text, gx + button::LEADING_ICON + button::LEADING_GAP, sr.cy(), send_label, ink, tw + 1.0);
        } else {
            let room = sr.w - 12.0;
            p.text(Face::Semibold, m.text, sr.cx() - tw.min(room) / 2.0, sr.cy(), send_label, ink, room);
        }
        c.parts.push((Part::Send, sr));

        if let Some(r) = self.save {
            p.text(Face::Ui, m.text_small, r.x, r.cy(), &c.save_note, if c.save_error { tk::danger_ink(pal) } else { pal.muted }, r.w);
        }
        let (note, error) = status(c);
        if let Some((r, lines)) = self.extra_note {
            let ink = if error { tk::danger_ink(pal) } else { pal.muted };
            if lines == 0.0 { p.text(Face::Ui, m.text_small, r.x, r.cy(), note, ink, r.w); }
            else if lines + 8.0 <= r.h {
                p.paragraph_wrapped(Face::Ui, m.text_small, r.x, r.y + 4.0, r.w, note, ink, Wrap::Anywhere);
            } else {
                p.text(Face::Ui, m.text_small, r.x, r.cy(), note, ink, r.w);
                c.parts.push((Part::Status, r));
            }
        }
        let tool_ink = if c.busy.is_some() { pal.faint } else { pal.text };
        for &(part, r) in &self.tools {
            if part == Part::Schedule {
                button::draw_corners(p, pal, r, "", button::Kind::Primary, lk(part), button::Corners::RIGHT);
                p.icon(icons::DOWN, 12.0, r.cx(), r.cy(), ink);
                c.parts.push((part, r));
                continue;
            }
            let (glyph, on) = match part {
                Part::Close => (icons::CROSS, false),
                Part::Discard => (icons::DELETE, false),
                Part::Attach => (icons::CLIP, false),
                Part::More => (icons::MORE, c.read_receipt || c.request_dsn || c.priority != 0 || c.file_in.is_some()),
                Part::FromFiles => (icons::FOLDER, false),
                Part::Templates => (TEMPLATE_ICON, false),
                Part::Priority => (FLAG, c.priority != 0),
                Part::Options => (icons::SLIDERS, c.read_receipt || c.request_dsn),
                Part::FileIn => (icons::MOVE_TO, c.file_in.is_some()),
                Part::Proofread => (PROOF, c.proofreading),
                _ => unreachable!(),
            };
            let ink = if on { pal.accent } else { tool_ink };
            tool(p, pal, &mut c.parts, r, part, glyph, ink, lk(part));
            if part == Part::More {
                p.text(Face::Ui, m.text_small, r.x + 29.0, r.cy(), "More", ink, r.w - 44.0);
                p.icon(icons::DOWN, 10.0, r.right() - 9.0, r.cy(), ink);
            } else if r.w > ICON_BTN {
                p.text(Face::Ui, m.text, r.x + ICON_BTN - 2.0, r.cy(), tool_label(c, part), ink, r.w - ICON_BTN);
            }
        }
    }
}

fn tool_label(c: &Composer, part: Part) -> &str {
    match part {
        Part::Priority => c.priority_label(),
        Part::FileIn => c.file_in.as_ref().map_or("", |(_, name)| name.as_str()),
        _ => "",
    }
}

#[allow(clippy::too_many_arguments)]
fn tool(p: &mut Painter, pal: &Palette, parts: &mut Vec<(Part, Rect)>, r: Rect,
    part: Part, glyph: &str, ink: Rgb, look: button::Look)
{
    button::draw(p, pal, r, "", button::Kind::Subtle, look);
    p.icon(glyph, 16.0, r.x + r.w.min(ICON_BTN) / 2.0, r.cy(), ink);
    parts.push((part, r));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_names_use_the_whole_tray_before_they_truncate() {
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut bitmap = mdshared_text::Bitmap::new(520, 480);
        let mut p = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let width = 436.0;
        let m = Metrics::DEFAULT;
        let atts = [
            ("one-venue-confirmation.pdf".into(), "510 KB".into(), "PDF".into()),
            ("two-venue-confirmation.pdf".into(), "410 KB".into(), "PDF".into()),
            ("a".repeat(100) + ".pdf", "370 KB".into(), "PDF".into()),
        ];
        let cards = attachment_layout(&mut p, &m, width, &atts);
        let name_width = p.measure(Face::Ui, m.text_small, &atts[0].0).ceil();
        assert!(cards[0].width > width / 2.0 && cards[0].width < width);
        assert_eq!(cards[0].width - cards[0].size_width - 64.0, name_width);
        assert_eq!(cards.iter().map(|card| card.row).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!(cards[2].width, width);
    }
}
