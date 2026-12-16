//! Appearance, Accessibility and Files (0.17 redesign): the rows marked Advanced in the approved
//! mockups, hidden until the sidebar's "Show advanced settings" switch is on (search still finds
//! them), and the pill that marks them. The rest of the three pages is the generic form.

use super::*;

/// Appearance > Shape and its Menu shadow row; Accessibility > Smallest text in messages and
/// Use my font and colours in messages.
pub(super) fn advanced(row: &SettingRow) -> bool {
    matches!(row.key.as_str(), "menuShadow" | "mailMinFontSize" | "mailOverrideStyles")
        || (row.kind == "section" && row.label == "Shape")
}

/// The pages this module serves.
pub(super) fn handles(id: &str) -> bool {
    matches!(id, settings::page::APPEARANCE | settings::page::ACCESSIBILITY | settings::page::FILES)
}

pub(super) fn hide_advanced(rows: &mut Vec<SettingRow>) {
    rows.retain(|row| !advanced(row));
}

/// The Advanced pill after each such row's label (or section heading).
pub(super) fn draw_badges(page: &Page, p: &mut Painter, pal: &Palette, body: Rect) {
    if !matches!(page.tab_id(), settings::page::APPEARANCE | settings::page::ACCESSIBILITY) { return; }
    let clip = p.clip(body);
    for (i, row) in page.rows.iter().enumerate().filter(|(_, r)| advanced(r) && r.key != "menuShadow") {
        if row.kind != "section" {
            if page.row_rect_of(i).is_some_and(|rect| rect.bottom() > body.y && rect.y < body.bottom()) {
                page.draw_advanced_tag(p, pal, i);
            }
            continue;
        }
        // a label moved above its control sits in the first of its own rows
        let above = page.wrapped_for_row(row).map_or(0, |layout| layout.label_rows);
        let Some(rect) = i.checked_sub(above).and_then(|at| page.row_rect_of(at)).filter(|r| r.bottom() > body.y && r.y < body.bottom()) else { continue };
        let section = row.kind == "section";
        let label = if section { p.measure(Face::Semibold, 14.0, &row.label) } else { p.measure(Face::Ui, 13.5, &row.label) };
        let x = rect.x + if section { 0.0 } else { 14.0 } + label + 8.0;
        let inline_help = above == 0 && !page.is_wrapped_help(row) && (!row.desc.is_empty() || page.scope_notes.contains_key(&row.key));
        let y = if section { rect.y + 1.5 } else if above > 0 { rect.cy() - 12.0 } else { rect.cy() - if inline_help { 15.5 } else { 8.0 } };
        let width = p.measure(Face::Semibold, 10.0, "Advanced").ceil() + 12.0;
        let limit = if section { rect.right() }
            else if above > 0 { rect.right() - 14.0 }
            else { page.control_rect_of(i, None).map_or(rect.right(), |c| c.x) - 8.0 };
        let pill = Rect::new(x, y, width, 16.0);
        if x + width <= limit {
            p.rbox(pill, 4.0, pal.on);
            p.text(Face::Semibold, 10.0, x + 6.0, y + 8.0, "Advanced", pal.accent, width - 12.0);
        }
    }
    p.restore(clip);
}
