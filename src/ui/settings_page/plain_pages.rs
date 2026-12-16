//! Privacy & security, Notifications, General and Desktop app. These pages need no module of
//! their own for their rows (the generic white-box machinery draws them); this holds what is
//! specific to them: which rows are Advanced, and the "Advanced" tag beside such a row.

use super::{Page, Painter};
use crate::settings;
use crate::ui_types::SettingRow;
use mdshared_ui::gfx::{Face, Rect};
use mdshared_ui::theme::Palette;

/// Whether `row` of page `id` is Advanced: hidden until "Show advanced settings" is on (search
/// still finds it).
pub(super) fn advanced(id: &str, row: &SettingRow) -> bool {
    id == settings::page::PRIVACY && row.key == "showAvatarsInJunk"
}

pub(super) fn hide_advanced(id: &str, rows: &mut Vec<SettingRow>) {
    rows.retain(|row| !advanced(id, row));
}

/// The pages this module draws the tag for.
pub(super) fn handles(id: &str) -> bool {
    matches!(id, settings::page::PRIVACY | settings::page::NOTIFICATIONS | settings::page::GENERAL | settings::page::DESKTOP)
}

/// The "Advanced" tag after an Advanced row's label, or below it when the label's line is full.
/// The Advanced tags, in `body` (all of the form's body, or a part an open popup leaves
/// uncovered: `Page::draw_clear_of_popup`).
pub(super) fn draw_advanced_tags(page: &Page, p: &mut Painter, pal: &Palette, body: Rect) {
    let id = page.tab_id();
    let clip = p.clip(body);
    for (i, row) in page.rows.iter().enumerate().filter(|(_, row)| advanced(id, row)) {
        if page.wrapped_for_row(row).is_some_and(|layout| layout.label_rows > 0) { continue; }
        let Some(rect) = page.row_rect_of(i) else { continue };
        if rect.bottom() <= body.y || rect.y >= body.bottom() { continue; }
        let left = rect.x + 14.0;
        let right = page.control_rect_of(i, None).map_or(rect.right(), |r| r.x) - 8.0;
        let size = 10.0;
        let width = p.measure(Face::Semibold, size, "Advanced").ceil() + 12.0;
        let label_x = left + p.measure(Face::Ui, 13.5, &row.label) + 8.0;
        let inline_help = !page.is_wrapped_help(row) && (!row.desc.is_empty() || page.scope_notes.contains_key(&row.key));
        let label_y = rect.cy() - if inline_help { 7.5 } else { 0.0 };
        if right - left < width { continue; }
        let (x, y) = if label_x + width <= right { (label_x, label_y) } else { (right - width, rect.cy() + 9.0) };
        let tag = Rect::new(x, y - 8.0, width, 16.0);
        p.rbox(tag, 4.0, pal.on);
        p.text(Face::Semibold, size, tag.x + 6.0, y, "Advanced", pal.accent, tag.w - 12.0);
    }
    p.restore(clip);
}
