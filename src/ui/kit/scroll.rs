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
    /// The host timer is set (cancelled once when nothing repeats).
    armed: bool,
}

impl Scroll {
    /// A bar whose track repeat runs on the host timer `name` (one name per surface).
    pub const fn new(name: &'static str) -> Scroll { Scroll { bar: BarPointer::new().timer_name(name), name, armed: false } }

    /// Takes one window event first: a press on the thumb holds it, a move drags it, a press on
    /// the track pages (and repeats while held), the release lets go. What changed is drawn
    /// again in `surface` alone (the rows the bar scrolls and the bar), not the whole window.
    pub fn event<M: 'static>(&mut self, cx: &mut Cx<'_, M>, ext: Extent, event: &Event, surface: Rect) -> Outcome {
        let out = self.route(ext, event, cx.now());
        self.arm(cx);
        if out.redraw { cx.request_redraw(surface); }
        out
    }

    /// The route of one event, without a window (the clock given).
    pub fn route(&mut self, ext: Extent, event: &Event, now: std::time::Instant) -> Outcome {
        use mdshared_ui::host::Button;
        let mut vp = ext.viewport();
        let bars = (ext.bar(), None);
        let out = match event {
            Event::Press { x, y, button: Button::Left, .. } => self.bar.press(&mut vp, bars, *x, *y, now),
            Event::Release { x, y, button: Button::Left } => self.bar.release(bars, *x, *y),
            Event::Press { x, y, .. } => self.bar.other_press_taken(bars, *x, *y),
            Event::Release { x, y, .. } => self.bar.other_release(bars, *x, *y),
            Event::PointerMove { x, y } => self.bar.pointer_move(&mut vp, bars, *x, *y),
            Event::PointerLeave => { let changed = self.bar.leave(); return Outcome { taken: false, redraw: changed, offset: None }; }
            Event::Focus(false) | Event::PressLost { .. } | Event::Scale(_) => { let changed = self.bar.cancel(); return Outcome { taken: false, redraw: changed, offset: None }; }
            _ => return Outcome::default(),
        };
        Outcome::of(out, &vp)
    }

    /// Sets or cancels the host timer of the track's repeat.
    fn arm<M: 'static>(&mut self, cx: &mut Cx<'_, M>) {
        match self.bar.deadline() {
            Some(at) => { self.armed = true; cx.timer_at(self.name, at); }
            None if self.armed => { self.armed = false; cx.cancel_timer(self.name); }
            None => {}
        }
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

    /// Answers the host's timer (the track's repeat); draws `surface` again when it moved.
    pub fn timer<M: 'static>(&mut self, cx: &mut Cx<'_, M>, ext: Extent, name: &str, surface: Rect) -> Outcome {
        if name != self.name { return Outcome::default(); }
        let mut vp = ext.viewport();
        let out = self.bar.tick(&mut vp, (ext.bar(), None), cx.now());
        self.arm(cx);
        let out = Outcome::of(out, &vp);
        if out.redraw { cx.request_redraw(surface); }
        out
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

    #[test]
    fn the_bar_routes_only_what_is_its_own() {
        use mdshared_ui::host::Button;
        let t = Instant::now();
        let mut s = Scroll::new("test-bar");
        let e = ext(0.0);
        let (_, thumb) = e.bar().unwrap();
        // a press on a row passes through, and so does a right click there
        assert!(!s.route(e, &Event::Press { x: 100.0, y: 50.0, button: Button::Left, clicks: 1 }, t).taken);
        assert!(!s.route(e, &Event::Release { x: 100.0, y: 50.0, button: Button::Left }, t).taken);
        assert!(!s.route(e, &Event::Press { x: 100.0, y: 50.0, button: Button::Right, clicks: 1 }, t).taken);
        assert!(!s.route(e, &Event::Release { x: 100.0, y: 50.0, button: Button::Right }, t).taken);
        // a thumb dragged off the bar keeps the pointer, and its release far away is the bar's
        assert!(s.route(e, &Event::Press { x: thumb.cx(), y: thumb.cy(), button: Button::Left, clicks: 1 }, t).taken);
        let out = s.route(e, &Event::PointerMove { x: 10.0, y: thumb.cy() + 50.0 }, t);
        assert!(out.taken && out.offset.is_some());
        let to = out.offset.unwrap();
        assert!(s.route(ext(to), &Event::Release { x: 10.0, y: 600.0, button: Button::Left }, t).taken);
        assert!(!s.holding());
        // after it, a row press passes through again
        assert!(!s.route(ext(to), &Event::Press { x: 100.0, y: 50.0, button: Button::Left, clicks: 1 }, t).taken);
    }

    #[test]
    fn cancel_lets_go_of_a_held_thumb() {
        let mut s = Scroll::new("test-bar");
        let e = ext(0.0);
        let (_, thumb) = e.bar().unwrap();
        assert!(s.press(e, thumb.cx(), thumb.cy(), Instant::now()).taken);
        s.cancel();
        assert!(!s.holding());
        assert!(s.pointer_move(e, thumb.cx(), thumb.cy() + 100.0).offset.is_none());
    }
}
