//! Privacy & security, Notifications, General and Desktop app. These pages need no module of
//! their own for their rows (the generic white-box machinery draws them); this holds what is
//! specific to them: which rows are Advanced, and the "Advanced" tag beside such a row.

use super::{Page, Painter};
use crate::settings;
use crate::ui_types::SettingRow;
use mdshared_ui::gfx::Rect;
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

/// The Advanced tags, in `body` (all of the form's body, or a part an open popup leaves
/// uncovered: `Page::draw_clear_of_popup`): `Page::draw_advanced_tag`.
pub(super) fn draw_advanced_tags(page: &Page, p: &mut Painter, pal: &Palette, body: Rect) {
    let id = page.tab_id();
    let clip = p.clip(body);
    for (i, _) in page.rows.iter().enumerate().filter(|(_, row)| advanced(id, row)) {
        if page.row_rect_of(i).is_some_and(|rect| rect.bottom() > body.y && rect.y < body.bottom()) {
            page.draw_advanced_tag(p, pal, i);
        }
    }
    p.restore(clip);
}
