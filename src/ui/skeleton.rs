//! Skeletons from the real layout: the loading state of a list is the list's own rows with
//! their text left out, so each bar sits where the loaded text will be (sender, subject,
//! preview, time on the lines of `list::draw_row`, the avatar tile where the avatar goes, the
//! day heading in its place) in every density, and nothing shifts when the rows arrive.
//!
//! The geometry is [`row_geo`], which `list::draw_row` draws its rows from too. The bars breathe
//! (a slow pulse of their fill, `Pulse`); the caller asks the animator for the phase, so a window
//! whose motion is reduced shows them still, and the drawing asks for nothing when no skeleton
//! shows. A skeleton only shows once a load has taken [`SHOW_AFTER`]: a fast load (or a cached
//! page) is never seen as a skeleton, and the rows then arrive in one frame.
use crate::ui::tokens as tk;
use super::metrics::{Colours, Metrics};
use mdshared_ui::anim::Periodic;
use super::states::mix;
use mdshared_ui::gfx::{Painter, Rect, Rgb};
use mdshared_ui::theme::Palette;
use std::time::Duration;

/// How long a load runs before its skeleton shows.
pub const SHOW_AFTER: Duration = Duration::from_millis(150);

/// The breathing of the bars: a pulse of 1.1 s there and back, still at its middle when motion
/// is reduced.
pub const PULSE: Periodic = Periodic::new(Duration::from_millis(1100)).ping_pong().still_at(0.5);

/// The pulse is drawn this often (ms): about 20 frames a second.
pub const PULSE_MS: u64 = 50;

/// Where the parts of a message row sit, for the row's own box `r` (the list's row rectangle).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowGeo {
    /// The row's box: inset 6 at the sides, with a 2 px gap under it (none in the one-line rows).
    pub b: Rect,
    /// A one-line row (`.mrow.dense`, below 40 px).
    pub dense: bool,
    /// The right edge of the text, the time's.
    pub right: f32,
    /// The middles of the sender, subject and preview lines (all the one line in a dense row).
    pub lines: [f32; 3],
    /// The avatar tile (empty in a dense row).
    pub avatar: Rect,
    /// Where the text starts (after the avatar; the one-line rows' sender).
    pub text_x: f32,
}

/// The kit's `.mrow`: padding 9 (13 relaxed), a 32 px avatar (40 relaxed) and three 19 px lines;
/// below 40 px the one-line `.mrow.dense`.
pub fn row_geo(r: Rect, m: &Metrics) -> RowGeo {
    let scale = m.text_scale.max(1.0);
    let dense = r.h < 40.0 * scale;
    let b = Rect::new(r.x + 6.0, r.y, r.w - 14.0, if dense { r.h } else { r.h - 2.0 });
    let right = b.right() - 10.0;
    if dense {
        return RowGeo { b, dense, right, lines: [b.cy(); 3], avatar: Rect::new(b.x + 14.0, b.cy(), 0.0, 0.0), text_x: b.x + 14.0 };
    }
    let relaxed = r.h >= 84.0 * scale;
    let pad = if relaxed { 13.0 } else { 9.0 };
    let line = 19.0 * scale;
    let y1 = b.y + pad + line / 2.0;
    let side = if relaxed { 40.0 } else { m.list_avatar };
    let avatar = Rect::new(b.x + 14.0, b.y + pad + 2.0, side, side);
    RowGeo { b, dense, right, lines: [y1, y1 + line, y1 + 2.0 * line], avatar, text_x: avatar.right() + 12.0 }
}

/// The fill of a skeleton shape: `--skeleton` (7% of the text colour over the page), breathing
/// between 5% and 10% with the pulse's phase.
pub fn fill(pal: &Palette, phase: f32) -> Rgb {
    mix(pal.text, pal.page, 0.05 + 0.05 * phase.clamp(0.0, 1.0))
}

/// A bar of height `h` centred on `cy`.
pub fn bar(p: &mut Painter, c: Rgb, x: f32, cy: f32, w: f32, h: f32) {
    if w < 1.0 { return; }
    p.rbox(Rect::new(x, (cy - h / 2.0).round(), w, h), (h / 2.0).min(4.0), c);
}

/// The bars' widths as shares of the room, row by row (so the rows do not look stamped).
const SENDER: [f32; 6] = [0.42, 0.30, 0.50, 0.36, 0.46, 0.28];
const SUBJECT: [f32; 6] = [0.80, 0.62, 0.72, 0.88, 0.56, 0.76];
const PREVIEW: [f32; 6] = [0.94, 0.82, 0.90, 0.70, 0.96, 0.86];

/// One skeleton row in `r`, the `i`th of the list.
pub fn row(p: &mut Painter, cols: &Colours, m: &Metrics, r: Rect, i: usize, phase: f32) {
    let c = fill(&cols.pal, phase);
    let g = row_geo(r, m);
    let h = if g.dense { if r.h < 30.0 { 8.0 } else { 9.0 } } else { 10.0 };
    let time_w = 34.0;
    let k = i % 6;
    if g.dense {
        let y = g.lines[0];
        bar(p, c, g.right - time_w, y, time_w, h);
        let col = 160.0_f32.min(g.right - time_w - 12.0 - g.text_x).max(0.0);
        bar(p, c, g.text_x, y, col * (0.5 + 0.4 * SENDER[k]), h);
        let sx = g.text_x + col + 12.0;
        let room = (g.right - time_w - 12.0 - 12.0 - sx).max(0.0);
        bar(p, c, sx, y, room * (0.35 + 0.25 * SUBJECT[k]), h);
        return;
    }
    p.rbox(g.avatar, (g.avatar.w * 0.23).round(), c);
    let room = (g.right - g.text_x).max(0.0);
    bar(p, c, g.text_x, g.lines[0], (room - time_w - 12.0) * SENDER[k], h);
    bar(p, c, g.right - time_w, g.lines[0], time_w, h);
    bar(p, c, g.text_x, g.lines[1], room * SUBJECT[k], h);
    bar(p, c, g.text_x, g.lines[2], room * PREVIEW[k], h);
}

/// The list's skeleton in `area` (the list's body): the headings and rows of `shape` (a group's
/// heading, none without date groups, and its row count) laid out as `MessageList` lays the real
/// list, as far as the area goes. The shape is the folder's last known page when there is one.
pub fn list(p: &mut Painter, cols: &Colours, m: &Metrics, area: Rect, row_h: f32, head_h: f32, shape: &[(Option<String>, usize)], phase: f32) {
    let pal = cols.pal;
    let clip = p.clip(area);
    p.fill(area, pal.page);
    let mut y = area.y;
    let mut i = 0;
    'groups: for (heading, n) in shape {
        if let Some(h) = heading {
            super::list::draw_heading(p, &pal, m, Rect::new(area.x, y, area.w, head_h), h);
            y += head_h;
        }
        for _ in 0..*n {
            if y >= area.bottom() { break 'groups; }
            row(p, cols, m, Rect::new(area.x, y, area.w, row_h), i, phase);
            y += row_h;
            i += 1;
        }
        if y >= area.bottom() { break; }
    }
    p.restore(clip);
}

/// The reader's body: the paragraphs' bars from `y` down, `x` to `x + w`, on the body text's
/// line pitch.
pub fn body(p: &mut Painter, pal: &Palette, x: f32, mut y: f32, w: f32, line: f32, phase: f32) {
    let c = fill(pal, phase);
    for f in [0.95, 0.88, 0.92, 0.6, 0.0, 0.9, 0.84, 0.7] {
        bar(p, c, x, y + line / 2.0, w * f, 10.0);
        y += line;
    }
}

/// The contacts list's skeleton in `area`: a letter heading's bar, then rows at the list's pitch
/// (a 32 px tile, the name and the address on the two lines of `contacts_page::draw_list`).
pub fn contact_rows(p: &mut Painter, cols: &Colours, area: Rect, head_h: f32, row_h: f32, pitch: f32, phase: f32) {
    let c = fill(&cols.pal, phase);
    let clip = p.clip(area);
    let mut y = area.y;
    bar(p, c, area.x + 16.0, y + head_h / 2.0, 14.0, 9.0);
    y += head_h;
    let mut i = 0;
    while y < area.bottom() {
        let b = Rect::new(area.x + 6.0, y, area.w - 12.0, row_h);
        let av = Rect::new(b.x + 10.0, b.cy() - 16.0, 32.0, 32.0);
        p.rbox(av, (av.w * 0.23).round(), c);
        let tx = av.right() + 10.0;
        let room = (b.right() - tx - 8.0).max(0.0);
        bar(p, c, tx, b.cy() - 9.0, room * SENDER[i % 6] * 1.3, 10.0);
        bar(p, c, tx, b.cy() + 9.0, room * SUBJECT[i % 6], 9.0);
        y += pitch;
        i += 1;
    }
    p.restore(clip);
}

/// The contact detail's skeleton from (`x`, `y`), `w` wide: the 80 px tile, the name and the
/// line under it, the button row and the first cards (`contacts_page::draw_contact`).
pub fn contact_detail(p: &mut Painter, cols: &Colours, x: f32, y: f32, w: f32, phase: f32) {
    let c = fill(&cols.pal, phase);
    let card = mix(cols.pal.text, cols.pal.page, 0.035);
    let av = Rect::new(x, y, 80.0, 80.0);
    p.rbox(av, (av.w * 0.23).round(), c);
    let tx = av.right() + 18.0;
    bar(p, c, tx, y + 18.0, (x + w - tx) * 0.4, 20.0);
    bar(p, c, tx, y + 42.0, (x + w - tx) * 0.3, 10.0);
    let by = av.bottom() + 16.0;
    p.rbox(Rect::new(x, by, 84.0, 28.0), tk::RADIUS_CARD, c);
    p.rbox(Rect::new(x + 92.0, by, 72.0, 28.0), tk::RADIUS_CARD, c);
    let cy = by + 28.0 + 16.0;
    let half = ((w - 16.0) / 2.0).floor();
    p.rbox(Rect::new(x, cy, half, 120.0), tk::RADIUS_POPUP, card);
    p.rbox(Rect::new(x + half + 16.0, cy, half, 120.0), tk::RADIUS_POPUP, card);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_of_every_density_sit_inside_their_row() {
        let m = Metrics::default();
        for h in [26.0, 32.0, 78.0, 86.0] {
            let r = Rect::new(0.0, 100.0, 400.0, h);
            let g = row_geo(r, &m);
            for y in g.lines { assert!(y > r.y && y < r.bottom(), "{h}: {y}"); }
            assert_eq!(g.dense, h < 40.0);
            if !g.dense {
                assert!(g.avatar.bottom() <= g.b.bottom());
                assert!(g.lines[2] + 9.5 <= g.b.bottom() + 0.01, "{h}: the third line fits the row");
            }
        }
    }

    #[test]
    fn the_pulse_ticks_slowly() {
        assert!(PULSE_MS >= 33, "no more than about 30 frames a second");
    }

    #[test]
    fn regular_rows_are_the_kits() {
        let g = row_geo(Rect::new(0.0, 0.0, 380.0, 78.0), &Metrics::default());
        assert_eq!(g.lines, [18.5, 37.5, 56.5]);
        assert_eq!((g.avatar.x, g.avatar.y, g.avatar.w), (20.0, 11.0, 32.0));
        assert_eq!(g.text_x, 64.0);
    }

    #[test]
    fn the_pulse_stands_still_when_motion_is_reduced() {
        use mdshared_ui::anim::{Animator, Clock, ManualClock, Policy};
        let clock = ManualClock::new();
        let mut a = Animator::new();
        a.set_policy(Policy::Never);
        a.begin_frame(clock.now());
        assert_eq!(PULSE.phase(&mut a, "skel"), 0.5);
    }
}
