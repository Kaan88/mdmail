//! The window's motion: what moves, for how long and on which curve, over the toolkit's
//! animator (`mdshared_ui::anim`, which already honours "Reduce motion" in Settings > Accessibility
//! and Windows' "Show animations": with either off, nothing here begins and nothing is drawn
//! twice). The animator asks for a frame only while something runs, so an idle window costs
//! nothing and no animation ever waits for input.
//!
//! Content never cross-fades: another folder, message, view, layout or Settings page is on screen
//! in the frame after the input. What moves is a control's own state (a hover fill, a check, a
//! row closing its gap, the tab underline, new mail sliding in) and what comes and goes over the
//! content (a popup, a dialog, the list head's selection bar, the theme's colours). For the few
//! of those that are blends, the app draws only the new state; the region is saved from the last
//! frame's pixels at the start of the frame ([`Slot::begin`]) and the frame's new pixels are
//! blended with it for a moment ([`Slot::finish`]). `window/motion.rs` finds the changes. The
//! durations are the one table [`TABLE`], which the test at the foot of this file reads.
use mdshared_ui::anim::{fluent, Animator, Easing, PageEffect, PageTransition};
use mdshared_ui::gfx::{Painter, Rect};
use std::time::Duration;

/// A hover or press state taking over.
pub const HOVER_MS: u64 = 90;
/// The theme's colours changing (the content region blends from the old colours).
pub const THEME_MS: u64 = 170;
/// A popup, menu or dialog coming or going.
pub const POPUP_MS: u64 = 120;
/// A list row's avatar turning into its check (check mode) and its tint, and back.
pub const CHECK_MS: u64 = 160;
/// The list's head swapping to the selection bar and back (a cross-fade in place).
pub const HEAD_MS: u64 = 120;
/// New mail sliding in above a list that sat at its top.
pub const SLIDE_MS: u64 = 220;

/// Every duration above with what it is for and the range it must stay in (ms, inclusive):
/// short enough never to get in the way, and nothing over the slide's 220.
pub const TABLE: [(&str, u64, u64, u64); 6] = [
    ("hover", HOVER_MS, 60, 120),
    ("theme", THEME_MS, 100, 200),
    ("popup", POPUP_MS, 60, 200),
    ("check", CHECK_MS, 100, 200),
    ("head", HEAD_MS, 60, 200),
    ("slide", SLIDE_MS, 100, 250),
];

/// Ease-out: fast at first, settling (the Fluent "decelerate" curve).
pub const EASE_OUT: Easing = fluent::DECELERATE;

/// One region that cross-fades from what it showed to what it shows.
pub struct Slot {
    t: PageTransition,
    region: Option<Rect>,
}

impl Slot {
    pub fn new(name: &'static str, ms: u64) -> Slot {
        Slot { t: PageTransition::new(name).with_timing(Duration::from_millis(ms), EASE_OUT), region: None }
    }

    /// The region `r` changes now: its pixels of the last frame are kept to blend from. Call
    /// before the frame draws anything.
    pub fn begin(&mut self, anim: &mut Animator, p: &Painter, r: Rect) {
        if r.w < 1.0 || r.h < 1.0 { return self.cancel(anim); }
        self.t.begin(anim, p, r, PageEffect::Crossfade);
        self.region = self.t.running().then_some(r);
    }

    pub fn running(&self) -> bool { self.region.is_some() }

    pub fn cancel(&mut self, anim: &mut Animator) {
        self.t.cancel(anim);
        self.region = None;
    }

    /// Blends the saved pixels into the region, after the frame drew it. Some(region) while it
    /// still runs: the caller names it as animating so the next frame redraws just that.
    pub fn finish(&mut self, anim: &mut Animator, p: &mut Painter) -> Option<Rect> {
        let r = self.region?;
        if self.t.apply(anim, p, r) { Some(r) } else { self.region = None; None }
    }
}

/// The union of two rectangles.
pub fn union(a: Rect, b: Rect) -> Rect {
    let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
    let (x1, y1) = (a.right().max(b.right()), a.bottom().max(b.bottom()));
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

/// What a pointer move asks the window to draw again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Redraw {
    /// Nothing drawn changed.
    Nothing,
    /// Only this rectangle changed.
    Rect(Rect),
    /// More than a known rectangle changed (or it is not known where): the whole window.
    Whole,
}

/// How far past a hovered control's rectangle its hover fill, focus ring or rounding can reach.
pub const HOVER_REACH: f32 = 4.0;

/// The redraw for the hover moving from `old` to `new` (`None`: over nothing). `rect` says where
/// a target is drawn: `Ok(Some(r))` its rectangle, `Ok(None)` a target that looks the same
/// hovered (nothing to draw), `Err(())` one whose reach is not known (the whole window). Both
/// the target left and the one entered are drawn again, grown by [`HOVER_REACH`].
pub fn hover_redraw<H>(old: Option<&H>, new: Option<&H>, rect: impl Fn(&H) -> Result<Option<Rect>, ()>) -> Redraw {
    let mut all: Option<Rect> = None;
    for h in [old, new].into_iter().flatten() {
        match rect(h) {
            Err(()) => return Redraw::Whole,
            Ok(None) => {}
            Ok(Some(r)) if r.w > 0.0 && r.h > 0.0 && r.x.is_finite() && r.y.is_finite() => {
                let r = r.inset(-HOVER_REACH);
                all = Some(all.map_or(r, |a| union(a, r)));
            }
            Ok(Some(_)) => return Redraw::Whole,
        }
    }
    all.map_or(Redraw::Nothing, Redraw::Rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hover_move_draws_the_target_left_and_the_target_entered_and_only_them() {
        let a = Rect::new(10.0, 10.0, 50.0, 20.0);
        let b = Rect::new(10.0, 40.0, 50.0, 20.0);
        let r = |h: &u8| Ok(Some(if *h == 1 { a } else { b }));
        let Redraw::Rect(both) = hover_redraw(Some(&1), Some(&2), r) else { panic!("a rectangle") };
        // both, grown a little, and nothing like a window
        assert!(both.x <= a.x - HOVER_REACH && both.y <= a.y - HOVER_REACH);
        assert!(both.right() >= b.right() + HOVER_REACH && both.bottom() >= b.bottom() + HOVER_REACH);
        assert!(both.w < 80.0 && both.h < 80.0);
        // entering from nothing draws the target alone
        assert_eq!(hover_redraw(None, Some(&1), r), Redraw::Rect(a.inset(-HOVER_REACH)));
    }

    #[test]
    fn a_hover_that_looks_the_same_draws_nothing_and_an_unknown_reach_the_window() {
        let known = |h: &u8| if *h == 0 { Err(()) } else { Ok(None) };
        assert_eq!(hover_redraw(Some(&1), Some(&2), known), Redraw::Nothing);
        assert_eq!(hover_redraw(Some(&1), Some(&0), known), Redraw::Whole);
        // an empty or broken rectangle is not trusted
        assert_eq!(hover_redraw(None, Some(&1), |_| Ok(Some(Rect::default()))), Redraw::Whole);
    }

    #[test]
    fn a_still_animator_begins_nothing() {
        use mdshared_ui::anim::{Clock, ManualClock, Policy};
        use mdshared_ui::gfx::Gfx;
        let clock = ManualClock::new();
        let mut a = Animator::new();
        a.set_policy(Policy::Never);
        a.begin_frame(clock.now());
        let mut bmp = mdshared_text::Bitmap::new(40, 40);
        let mut gfx = Gfx::new();
        let p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let mut s = Slot::new("t", THEME_MS);
        s.begin(&mut a, &p, Rect::new(0.0, 0.0, 20.0, 20.0));
        assert!(!s.running());
    }

    #[test]
    fn union_covers_both() {
        let u = union(Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(20.0, 5.0, 10.0, 10.0));
        assert_eq!((u.x, u.y, u.w, u.h), (0.0, 0.0, 30.0, 15.0));
    }

    #[test]
    fn the_curves_are_short_enough_to_never_get_in_the_way() {
        for (what, ms, lo, hi) in TABLE { assert!((lo..=hi).contains(&ms), "{what}: {ms} ms is not in {lo}..={hi}"); }
    }

    #[test]
    fn the_table_names_every_duration_once() {
        let src = include_str!("fx.rs");
        let consts = src.lines().filter(|l| l.starts_with("pub const ") && l.contains("_MS: u64")).count();
        assert_eq!(consts, TABLE.len(), "a duration is missing from TABLE, or TABLE names one twice");
        for (i, (a, ..)) in TABLE.iter().enumerate() { assert!(TABLE[i + 1..].iter().all(|(b, ..)| a != b)); }
    }
}
