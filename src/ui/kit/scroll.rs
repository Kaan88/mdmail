//! `kit::scroll`: one scrollbar for every native surface that scrolls (V6). The toolkit's bar
//! geometry (`scroll::scrollbar`) and pointer (`BarPointer`): the thumb drags, a press on the
//! track pages and repeats while held, the bar widens under the pointer and while held (faded on
//! the kit's animator). The surface keeps its own offset; each call takes it as it is and gives
//! back the one the pointer asked for.
use mdshared_ui::gfx::{Painter, Rect};
use mdshared_ui::host::{Cx, Event};
use mdshared_ui::scroll::{self, BarOutcome, BarPointer};
use mdshared_ui::theme::Palette;
use mdshared_ui::viewport::Viewport;

/// Where a surface's bar runs, and what it scrolls: `area` is the strip the track lies in (its
/// right edge is the bar's), `content` and `view` the heights, `offset` how far it is scrolled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extent {
    pub area: Rect,
    pub content: f64,
    pub view: f64,
    pub offset: f64,
}

impl Extent {
    /// The track and thumb, or none when everything fits.
    pub fn bar(&self) -> Option<(Rect, Rect)> {
        scroll::scrollbar(self.area, self.content as f32, self.view as f32, self.offset as f32)
    }

    fn viewport(&self) -> Viewport {
        let mut vp = Viewport::new((0.0, self.content), (0.0, self.view));
        vp.offset.1 = self.offset;
        vp
    }
}

/// What the bar did with an event: whether it was the bar's (do not pass it on), and the offset
/// the surface is to take, when the pointer moved it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Outcome {
    pub taken: bool,
    pub redraw: bool,
    pub offset: Option<f64>,
}

impl Outcome {
    fn of(out: BarOutcome, vp: &Viewport) -> Outcome {
        Outcome { taken: out.taken(), redraw: out.redraw(), offset: out.scrolled.then_some(vp.offset.1) }
    }
}

/// One surface's scrollbar: the pointer's state on it (hovered, held, repeating).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scroll {
    bar: BarPointer,
    name: &'static str,
}

impl Scroll {
    /// A bar whose track repeat runs on the host timer `name` (one name per surface).
    pub const fn new(name: &'static str) -> Scroll { Scroll { bar: BarPointer::new().timer_name(name), name } }

    /// Takes one window event first: a press on the thumb holds it, a move drags it, a press on
    /// the track pages (and repeats while held), the release lets go.
    pub fn event<M: 'static>(&mut self, cx: &mut Cx<'_, M>, ext: Extent, event: &Event) -> Outcome {
        let mut vp = ext.viewport();
        let out = self.bar.input_event(cx, &mut vp, (ext.bar(), None), event);
        Outcome::of(out, &vp)
    }

    /// The same without a window (the clock given): for tests and the shots.
    pub fn press(&mut self, ext: Extent, x: f32, y: f32, now: std::time::Instant) -> Outcome {
        let mut vp = ext.viewport();
        let out = self.bar.press(&mut vp, (ext.bar(), None), x, y, now);
        Outcome::of(out, &vp)
    }
    pub fn pointer_move(&mut self, ext: Extent, x: f32, y: f32) -> Outcome {
        let mut vp = ext.viewport();
        let out = self.bar.pointer_move(&mut vp, (ext.bar(), None), x, y);
        Outcome::of(out, &vp)
    }
    pub fn release(&mut self, ext: Extent, x: f32, y: f32) -> Outcome {
        let vp = ext.viewport();
        let out = self.bar.release((ext.bar(), None), x, y);
        Outcome::of(out, &vp)
    }

    /// Answers the host's timer (the track's repeat).
    pub fn timer<M: 'static>(&mut self, cx: &mut Cx<'_, M>, ext: Extent, name: &str) -> Outcome {
        if name != self.name { return Outcome::default(); }
        let mut vp = ext.viewport();
        let out = self.bar.on_timer(cx, &mut vp, (ext.bar(), None), name);
        Outcome::of(out, &vp)
    }

    /// Whether the thumb or the track is held (the surface's own hover waits).
    pub fn holding(&self) -> bool { self.bar.held().is_some() }

    /// Drops a press (Escape, the surface went away).
    pub fn cancel(&mut self) { let _ = self.bar.cancel(); }

    /// Draws the bar: thin at rest, wide under the pointer (`near`: the pointer is over the
    /// surface, as the old bars showed) or while held.
    pub fn draw(&self, p: &mut Painter, pal: &Palette, ext: Extent, near: bool) {
        self.draw_keyed(p, pal, ext, near, super::key(self.name));
    }

    /// [`draw`](Self::draw) under the name `k` (several bars of one kind on screen at once).
    pub fn draw_keyed(&self, p: &mut Painter, pal: &Palette, ext: Extent, near: bool, k: u64) {
        let Some((track, thumb)) = ext.bar() else { return };
        let active = self.bar.active().0 || self.bar.held().is_some() || near;
        super::with_anim(track, |a| scroll::draw_scrollbar_animated(p, pal, a, mdshared_ui::anim::Id::new(k), track, thumb, active));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn ext(offset: f64) -> Extent { Extent { area: Rect::new(300.0, 0.0, 10.0, 400.0), content: 4000.0, view: 400.0, offset } }

    #[test]
    fn the_thumb_drags_and_the_track_pages() {
        let mut s = Scroll::new("test-bar");
        let e = ext(0.0);
        let (track, thumb) = e.bar().unwrap();
        // a press on the thumb holds it; a move down drags the offset with it
        assert!(s.press(e, thumb.cx(), thumb.cy(), Instant::now()).taken);
        assert!(s.holding());
        let out = s.pointer_move(e, thumb.cx(), thumb.cy() + 100.0);
        assert!(out.taken);
        let to = out.offset.expect("dragged");
        assert!(to > 500.0, "{to}");
        assert!(s.release(ext(to), thumb.cx(), thumb.cy() + 100.0).taken);
        assert!(!s.holding());
        // a press on the track below the thumb pages down by about the view
        let e = ext(0.0);
        let out = s.press(e, thumb.cx(), track.bottom() - 2.0, Instant::now());
        assert!(out.taken);
        let to = out.offset.expect("paged");
        assert!((to - 400.0).abs() < 1.0, "{to}");
        let _ = s.release(ext(to), thumb.cx(), track.bottom() - 2.0);
    }

    #[test]
    fn a_surface_that_fits_has_no_bar_and_takes_nothing() {
        let mut s = Scroll::new("test-bar");
        let e = Extent { area: Rect::new(0.0, 0.0, 10.0, 400.0), content: 300.0, view: 400.0, offset: 0.0 };
        assert!(e.bar().is_none());
        assert!(!s.press(e, 5.0, 5.0, Instant::now()).taken);
    }
}
