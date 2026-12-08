//! The shell's empty state (the mockups' shell-empty, `.empty`): a quiet 64 px tile with a glyph,
//! an 18 px heading and one sentence, centred in the pane's body. The mockup adds one action under
//! them; the block is placed as if it were there (171 px tall), so the tile and the text stand
//! where the mockup has them, and a pane without an action leaves that room empty.
use crate::ui::tokens as tk;
use super::metrics::Metrics;
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::theme::Palette;

/// The tile's side and corner radius (`--radius-dialog` 10 plus 6, the kit's `.empty .glyph`).
pub const TILE: f32 = 64.0;
pub const TILE_RADIUS: f32 = 16.0;
/// The block's height with an action, and where its parts stand in it (top of the tile = 0).
const BLOCK_H: f32 = 171.0;
const HEADING_AT: f32 = 93.0;
const TEXT_AT: f32 = 123.5;

/// The tile's rectangle for a body (what the pane's rows would fill).
pub fn tile(body: Rect) -> Rect {
    Rect::new((body.cx() - TILE / 2.0).floor(), (body.cy() - BLOCK_H / 2.0).round(), TILE, TILE)
}

/// Draws the empty state in `body`: the `glyph` (a 16 grid path) in the tile, `heading`, `text`.
pub fn draw(p: &mut Painter, pal: &Palette, m: &Metrics, body: Rect, glyph: &str, heading: &str, text: &str) {
    let t = tile(body);
    p.frame(t, TILE_RADIUS, pal.pane, pal.line);
    p.icon(glyph, 28.0, t.cx(), t.cy(), pal.muted);
    let w = (body.w - 48.0).max(0.0);
    p.text_center(Face::Semibold, tk::TEXT_LARGE_TITLE, Rect::new(body.x + 24.0, t.y + HEADING_AT - 12.0, w, 24.0), heading, pal.text);
    p.text_center(Face::Ui, m.text, Rect::new(body.x + 24.0, t.y + TEXT_AT - 10.0, w.min(320.0).max(0.0) + (w - w.min(320.0)) / 2.0, 20.0), text, pal.muted);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tile_stands_where_the_mockup_has_it() {
        // the list pane at 1280 x 800: 381 wide from 285 with its split line, the body under the head (41 + 40)
        let body = Rect::new(285.0, 81.0, 381.0, 719.0);
        let t = tile(body);
        assert_eq!((t.x, t.w, t.h), (443.0, 64.0, 64.0));
        assert_eq!(t.y, 355.0);
    }
}
