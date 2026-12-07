//! The running specimen (V4): every kit family in every state, drawn with the same calls the
//! pages make, so what it shows is what the pages show. The automation command `specimen on`
//! puts it over the content (`specimen off` takes it away); its last row follows the pointer, so
//! the hover and press motion can be watched. The tests at the foot compare its cells with the
//! toolkit's own drawing and with the pages' calls, pixel for pixel.
use super::{Ix, Role};
use crate::ui::tokens::{BTN_H, BTN_H_SMALL, RADIUS, TEXT_HEAD, TEXT_SMALL};
use mdshared_ui::controls::checkbox;
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::theme::Palette;

/// The states every family is shown in, left to right.
pub const STATES: [(&str, Ix); 6] = [
    ("Rest", Ix::REST),
    ("Hover", Ix { hovered: true, ..Ix::REST }),
    ("Pressed", Ix { hovered: true, pressed: true, ..Ix::REST }),
    ("Focused", Ix { focused: true, ..Ix::REST }),
    ("Disabled", Ix { disabled: true, ..Ix::REST }),
    ("Busy", Ix { busy: true, ..Ix::REST }),
];

/// The families, top to bottom.
pub const FAMILIES: [&str; 10] = ["Primary", "Secondary", "Subtle", "Danger", "Icon button", "Checkbox", "Toggle", "Row fill", "Nav button", "Scrollbar"];

const COL_W: f32 = 132.0;
const ROW_H: f32 = 44.0;
const LABEL_W: f32 = 112.0;

/// Where the cell of family `row` in state `col` is, in a specimen drawn in `area`.
pub fn cell(area: Rect, row: usize, col: usize) -> Rect {
    Rect::new(area.x + 16.0 + LABEL_W + col as f32 * COL_W, area.y + 52.0 + row as f32 * ROW_H, COL_W - 12.0, BTN_H)
}

/// The live row under the grid: one control of each kind whose state is the pointer's.
pub fn live_row(area: Rect) -> Rect { cell(area, FAMILIES.len(), 0) }

/// Draws one family's control in `r` in state `ix`, as the pages draw it. `k` names it.
pub fn draw_cell(p: &mut Painter, pal: &Palette, family: usize, r: Rect, ix: Ix, k: u64) {
    let small = Rect::new(r.x, r.y + (r.h - BTN_H_SMALL) / 2.0, r.w, BTN_H_SMALL);
    match family {
        0 => super::button(p, pal, k, r, None, "Send", Role::Primary, ix),
        1 => super::button(p, pal, k, r, None, "Cancel", Role::Secondary, ix),
        2 => super::button(p, pal, k, r, None, "More", Role::Subtle, ix),
        3 => super::button(p, pal, k, r, None, "Delete", Role::Danger, ix),
        4 => super::icon_button(p, pal, k, Rect::new(r.x, r.y, BTN_H, BTN_H), crate::ui::icons::EDIT, ix),
        5 => super::checkbox(p, pal, k, small, "Unread", checkbox::State::Checked, ix),
        6 => super::toggle(p, pal, k, Rect::new(r.x, r.y + (r.h - 20.0) / 2.0, 40.0, 20.0), true, ix),
        // a folder row and a rail button: the very calls the tree and the rail make
        7 => {
            super::row_fill(p, pal, k, r, false, ix);
            p.text(Face::Ui, TEXT_SMALL, r.x + 10.0, r.cy() - 1.0, "Inbox", pal.text, r.w - 20.0);
        }
        8 => {
            let b = Rect::new(r.x, r.y, BTN_H, BTN_H);
            super::nav_fill(p, pal, k, b, RADIUS, ix.hovered);
            p.icon(crate::ui::icons::EDIT, TEXT_HEAD, b.cx(), b.cy(), pal.muted);
        }
        _ => {
            let ext = super::scroll::Extent { area: Rect::new(r.x, r.y - 6.0, 12.0, r.h + 12.0), content: 400.0, view: 100.0, offset: 100.0 };
            let s = super::scroll::Scroll::new("specimen-bar");
            s.draw_keyed(p, pal, ext, ix.hovered, k);
        }
    }
}

/// Draws the specimen in `area`: a title, the states across, the families down, then the live
/// row (`pointer` and `pressed` are the window's).
pub fn draw(p: &mut Painter, pal: &Palette, area: Rect, pointer: (f32, f32), pressed: bool) {
    p.fill(area, pal.page);
    p.text(Face::Semibold, TEXT_HEAD, area.x + 16.0, area.y + 20.0, "Kit specimen", pal.text, area.w - 32.0);
    for (c, (name, _)) in STATES.iter().enumerate() {
        let r = cell(area, 0, c);
        p.text(Face::Ui, TEXT_SMALL, r.x, area.y + 40.0, name, pal.muted, COL_W - 12.0);
    }
    for (row, fam) in FAMILIES.iter().enumerate() {
        let r = cell(area, row, 0);
        p.text(Face::Ui, TEXT_SMALL, area.x + 16.0, r.cy() - 1.0, fam, pal.muted, LABEL_W - 8.0);
        for (c, (_, ix)) in STATES.iter().enumerate() {
            draw_cell(p, pal, row, cell(area, row, c), *ix, super::key(("specimen", row, c)));
        }
    }
    // the live row: each family once, lit by the pointer
    let live = live_row(area);
    p.text(Face::Ui, TEXT_SMALL, area.x + 16.0, live.cy() - 1.0, "Live", pal.muted, LABEL_W - 8.0);
    for fam in 0..FAMILIES.len() {
        let r = Rect::new(live.x + (fam % 6) as f32 * COL_W, live.y + (fam / 6) as f32 * ROW_H, COL_W - 12.0, BTN_H);
        let over = r.contains(pointer.0, pointer.1);
        draw_cell(p, pal, fam, r, Ix::of(over, pressed), super::key(("specimen-live", fam)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdshared_ui::controls::button;

    fn shot(draw: impl FnOnce(&mut Painter)) -> Vec<u8> {
        let mut bmp = mdshared_text::Bitmap::new(240, 60);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        {
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            p.fill(Rect::new(0.0, 0.0, 240.0, 60.0), mdshared_ui::theme::LIGHT.page);
            draw(&mut p);
        }
        bmp.pixels.clone()
    }

    #[test]
    fn the_kit_at_rest_is_the_toolkit_pixel_for_pixel() {
        let pal = mdshared_ui::theme::LIGHT;
        let r = Rect::new(20.0, 14.0, 100.0, BTN_H);
        for (_, ix) in STATES {
            let look = button::Look { hovered: ix.hovered, pressed: ix.pressed, focused: ix.focused, disabled: ix.disabled || ix.busy, ..Default::default() };
            let kit = shot(|p| super::super::button(p, &pal, 1, r, None, "Send", Role::Primary, ix));
            let tk = shot(|p| button::draw(p, &pal, r, "Send", button::Kind::Primary, look));
            assert!(kit == tk, "{ix:?}");
        }
    }

    #[test]
    fn a_specimen_cell_is_the_pages_call() {
        // the specimen draws each family with the same call a page makes, so the same control
        // in the same state is the same pixels wherever it stands
        let pal = mdshared_ui::theme::DARK;
        let r = Rect::new(20.0, 14.0, 120.0, BTN_H);
        for fam in 0..FAMILIES.len() {
            for (_, ix) in STATES {
                let spec = shot(|p| draw_cell(p, &pal, fam, r, ix, 7));
                let again = shot(|p| draw_cell(p, &pal, fam, r, ix, 8));
                assert!(spec == again, "family {fam} {ix:?}");
            }
        }
        let page = shot(|p| super::super::fill(p, 3, r, RADIUS, pal.hover, pal.press, Ix::hover(true)));
        let direct = shot(|p| p.rbox(r, RADIUS, pal.hover));
        assert!(page == direct, "a lit fill at rest is the plain fill");
    }

    #[test]
    fn the_specimens_rows_are_what_the_tree_and_the_rail_drew_before_the_kit() {
        // the tree drew `pane::draw_row_fill`, the rail `p.rbox(.., pal.hover)`: the kit's calls
        // that replaced them (and that the specimen shows) are the same pixels at rest
        let pal = mdshared_ui::theme::DARK;
        let r = Rect::new(20.0, 14.0, 120.0, BTN_H);
        for (hot, pressed, selected) in [(false, false, false), (true, false, false), (true, true, false), (false, false, true), (true, false, true)] {
            let kit = shot(|p| super::super::row_fill(p, &pal, 9, r, selected, Ix::of(hot, pressed)));
            let old = shot(|p| mdshared_ui::pane::draw_row_fill(p, &pal, r, hot, hot && pressed, selected));
            assert!(kit == old, "row {hot} {pressed} {selected}");
        }
        let b = Rect::new(20.0, 14.0, BTN_H, BTN_H);
        for hot in [false, true] {
            let kit = shot(|p| super::super::nav_fill(p, &pal, 9, b, RADIUS, hot));
            let old = shot(|p| if hot { p.rbox(b, RADIUS, pal.hover) });
            assert!(kit == old, "rail {hot}");
        }
        // and a specimen cell is the page's call under another name
        let spec = shot(|p| draw_cell(p, &pal, 7, r, Ix::hover(true), 1));
        let page = shot(|p| { super::super::row_fill(p, &pal, 2, r, false, Ix::hover(true)); p.text(Face::Ui, TEXT_SMALL, r.x + 10.0, r.cy() - 1.0, "Inbox", pal.text, r.w - 20.0); });
        assert!(spec == page);
    }

    #[test]
    fn half_way_a_hover_is_neither_rest_nor_lit_and_a_settled_one_asks_for_no_frame() {
        use std::time::{Duration, Instant};
        let pal = mdshared_ui::theme::LIGHT;
        let r = Rect::new(20.0, 14.0, 100.0, BTN_H);
        let rest = shot(|p| super::super::button(p, &pal, 77, r, None, "Cancel", Role::Secondary, Ix::REST));
        let lit = shot(|p| super::super::button(p, &pal, 77, r, None, "Cancel", Role::Secondary, Ix::hover(true)));
        let t0 = Instant::now();
        let frame = |at: Instant, ix: Ix| {
            super::super::begin_frame(at, true, false);
            let s = shot(|p| super::super::button(p, &pal, 77, r, None, "Cancel", Role::Secondary, ix));
            (s, super::super::end_frame())
        };
        let (_, _) = frame(t0, Ix::REST);
        let (_, due) = frame(t0 + Duration::from_millis(16), Ix::hover(true));
        assert!(due.is_some());
        let (mid, due) = frame(t0 + Duration::from_millis(56), Ix::hover(true));
        assert!(due.is_some());
        assert!(mid != rest && mid != lit, "half way is a mix");
        let mut at = t0 + Duration::from_millis(56);
        for _ in 0..6 { at += Duration::from_millis(40); let _ = frame(at, Ix::hover(true)); }
        let (end, due) = frame(at + Duration::from_millis(40), Ix::hover(true));
        assert!(end == lit);
        assert!(due.is_none(), "a settled hover asks for no further frame");
    }

    #[test]
    fn every_state_looks_different_from_rest() {
        let pal = mdshared_ui::theme::LIGHT;
        let r = Rect::new(20.0, 14.0, 100.0, BTN_H);
        let rest = shot(|p| super::super::button(p, &pal, 1, r, None, "Cancel", Role::Secondary, Ix::REST));
        for (name, ix) in &STATES[1..] {
            let s = shot(|p| super::super::button(p, &pal, 1, r, None, "Cancel", Role::Secondary, *ix));
            assert!(s != rest, "{name} looks like rest");
        }
    }
}
