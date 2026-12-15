//! The kit: the one place a page draws a control, and the one place a control's hover and press
//! move (V4, V5, R9). Each piece wraps the toolkit's own control, takes one key that names it
//! (stable across frames: a row's id, a target, a button's name) and an [`Ix`], the control's
//! interaction state, and draws every state the same way wherever it stands. The specimen
//! (`kit::specimen`) draws every family in every state with these same calls.
//!
//! **Motion.** A hover or press fades over the toolkit's animator (`mdshared_ui::anim`) per
//! control: no saved pixels of the last frame and no shared slots, so any number of controls fade
//! at once, over native content and over the still of an HTML page alike. The kit keeps its own
//! animator for the window's thread, so a page's drawing needs no animator passed down: the window
//! opens the kit's frame with [`begin_frame`] (with its own animator's policy, so reduced motion
//! and Windows' "Show animations" turn the kit's motion off too) and closes it with [`end_frame`],
//! which says which rectangles are still moving and when the next frame is due. Outside a frame
//! (a test, an offscreen draw) every control is at rest: the specimen tests compare pixels.
//!
//! A control fading draws twice into its own rectangle (the state it leaves and the one it goes
//! to) and mixes the two ([`animate`]); at rest it draws once, pixel for pixel the toolkit's own
//! drawing. A frame that moved the content under the pointer (a scroll, another folder) asks for
//! [`snap`]: its hovers change at once, as the content did.
pub mod menu;
pub mod scroll;
pub mod specimen;

use mdshared_ui::anim::{fluent, Animator, Id, Motion};
use mdshared_ui::controls::{button, checkbox, icon_button, ChoiceLook};
use mdshared_ui::gfx::{Painter, Rect, Rgb};
use mdshared_ui::theme::Palette;
use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::time::Instant;

/// A hover fill coming and going: the Fluent fade (83 ms, linear), as the toolkit's own rows use.
pub const HOVER: Motion = fluent::FADE;
/// A press look coming and going.
pub const PRESS: Motion = fluent::FADE;

/// How a control is being used just now: the pointer over it, a press held on it, the keyboard
/// on it, not usable, working. The one place a control reads its state from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ix {
    pub hovered: bool,
    /// A press that began on it is held, and the pointer is still over it (L11: dragging off shows
    /// the rest look; letting go there does nothing).
    pub pressed: bool,
    pub focused: bool,
    pub disabled: bool,
    pub busy: bool,
}

impl Ix {
    pub const REST: Ix = Ix { hovered: false, pressed: false, focused: false, disabled: false, busy: false };
    pub fn hover(on: bool) -> Ix { Ix { hovered: on, ..Ix::REST } }
    /// Hovered, and pressed when `pressed` (a press shows only under the pointer).
    pub fn of(hovered: bool, pressed: bool) -> Ix { Ix { hovered, pressed: hovered && pressed, ..Ix::REST } }
    pub fn focused(mut self, on: bool) -> Ix { self.focused = on; self }
    pub fn disabled(mut self, on: bool) -> Ix { self.disabled = on; self }
    pub fn busy(mut self, on: bool) -> Ix { self.busy = on; self }
    /// The hover and press that show: none while disabled or busy.
    fn live(self) -> (bool, bool) {
        let live = !self.disabled && !self.busy;
        (live && self.hovered, live && self.hovered && self.pressed)
    }
}

/// What a button is for (V4): one look per role, the toolkit's kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role { Primary, Secondary, Subtle, Danger }

impl Role {
    pub fn kind(self) -> button::Kind {
        match self { Role::Primary => button::Kind::Primary, Role::Secondary => button::Kind::Secondary, Role::Subtle => button::Kind::Subtle, Role::Danger => button::Kind::Destructive }
    }
}

impl From<button::Kind> for Role {
    fn from(kind: button::Kind) -> Self {
        match kind {
            button::Kind::Primary => Self::Primary,
            button::Kind::Secondary => Self::Secondary,
            button::Kind::Subtle => Self::Subtle,
            button::Kind::Destructive => Self::Danger,
        }
    }
}

/// The kit's state on the window's thread: its animator and what moved this frame.
struct State {
    anim: Animator,
    in_frame: bool,
    snap: bool,
    high_contrast: bool,
    moving: Option<Rect>,
    /// The keys whose hover or press was on at the last ask: kept through the frames that do not
    /// draw them (a window that repaints only what changed), so a control that is drawn again is
    /// not taken for new and faded in once more.
    on: HashMap<u64, bool>,
    seen: Vec<u64>,
    /// What the toolkit's own animated drawings touched this frame (`with_anim`): drawn again
    /// while anything still moves.
    asked: Option<Rect>,
}

impl State {
    fn new() -> State {
        State { anim: Animator::new(), in_frame: false, snap: false, high_contrast: false, moving: None, on: HashMap::new(), seen: Vec::new(), asked: None }
    }
}

thread_local! {
    static KIT: RefCell<State> = RefCell::new(State::new());
}

/// A key's number: the same key gives the same number in every frame.
pub fn key(k: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    k.hash(&mut h);
    h.finish()
}

/// Opens the kit's frame at `now`: `animates` is the window animator's answer (reduced motion
/// and the system's switch), `high_contrast` the window's (contrast themes change at once).
pub fn begin_frame(now: Instant, animates: bool, high_contrast: bool) {
    KIT.with(|k| {
        let mut k = k.borrow_mut();
        k.anim.set_policy(if animates && !high_contrast { mdshared_ui::anim::Policy::Always } else { mdshared_ui::anim::Policy::Never });
        k.anim.begin_frame(now);
        k.in_frame = true;
        k.snap = false;
        k.high_contrast = high_contrast;
        k.moving = None;
        k.asked = None;
        k.seen.clear();
    });
}

/// This frame's hovers and presses change at once (the content moved under the pointer).
pub fn snap() { KIT.with(|k| k.borrow_mut().snap = true); }

/// Closes the kit's frame: the rectangle still moving (to draw again) and when the next frame is
/// due, or `None` when everything is at rest.
pub fn end_frame() -> Option<(Rect, Instant)> {
    KIT.with(|k| {
        let mut k = k.borrow_mut();
        if !k.in_frame { return None; }
        k.in_frame = false;
        // the controls not drawn this frame keep their state (and the ones at rest go)
        let seen = std::mem::take(&mut k.seen);
        k.on.retain(|id, on| *on || seen.contains(id));
        let kept: Vec<u64> = k.on.keys().copied().filter(|id| !seen.contains(id)).collect();
        for id in kept { k.anim.keep(Id::new(id)); }
        let due = k.anim.end_frame();
        let asked = k.asked.take();
        let moving = match (k.moving.take(), asked.filter(|_| due.is_some())) {
            (Some(a), Some(b)) => Some(crate::ui::fx::union(a, b)),
            (a, b) => a.or(b),
        };
        match (moving, due) {
            (Some(r), Some(at)) => Some((r, at)),
            _ => None,
        }
    })
}

/// Whether the kit has anything moving (between `begin_frame` and `end_frame`).
pub fn moving() -> bool { KIT.with(|k| k.borrow().moving.is_some()) }

/// Whether a live frame allows motion (false under reduced motion or high contrast while drawing a
/// frame; true outside a frame so offscreen tests can still inspect animated states).
pub fn animates() -> bool {
    KIT.with(|k| {
        let k = k.borrow();
        !k.in_frame || (!k.high_contrast && k.anim.animates())
    })
}

/// Repaint a control whose progress is driven by its own clock.
pub fn redraw_at(r: Rect, at: Instant) {
    KIT.with(|k| {
        let mut k = k.borrow_mut();
        if !k.in_frame { return; }
        k.moving = Some(k.moving.map_or(r, |m| crate::ui::fx::union(m, r)));
        k.anim.wake_at(at);
    });
}

/// How far `id`'s flag is on its way to `on`, 0 to 1: at once outside a frame, in a snap frame,
/// under high contrast or with motion off; else faded by `motion`. A control first seen with the
/// flag on fades in (the pointer came onto it); `r` is named as moving while it runs.
pub fn flag(id: u64, on: bool, motion: Motion, r: Rect) -> f32 {
    KIT.with(|k| {
        let mut k = k.borrow_mut();
        let target = if on { 1.0f32 } else { 0.0 };
        if !k.in_frame { return target; }
        k.seen.push(id);
        k.on.insert(id, on);
        let aid = Id::new(id);
        if k.snap || k.high_contrast || !k.anim.animates() {
            k.anim.set(aid, target);
            let _ = k.anim.value(aid, target, motion);
            return target;
        }
        let v = k.anim.value_from(aid, 0.0f32, target, motion).clamp(0.0, 1.0);
        if !k.anim.settled(aid) {
            let r = r.inset(-2.0);
            k.moving = Some(k.moving.map_or(r, |m| crate::ui::fx::union(m, r)));
        }
        v
    })
}

/// Runs `f` with the kit's animator (for a toolkit drawing that animates itself: a menu's rows, a
/// scrollbar's widening), naming `r` as moving when anything it asked for is still on its way.
pub fn with_anim<T>(r: Rect, f: impl FnOnce(&mut Animator) -> T) -> T {
    KIT.with(|k| {
        let mut k = k.borrow_mut();
        if k.in_frame && r.w > 0.0 && r.h > 0.0 {
            let r = r.inset(-2.0);
            k.asked = Some(k.asked.map_or(r, |m| crate::ui::fx::union(m, r)));
        }
        f(&mut k.anim)
    })
}

/// How present a thing that comes and goes is (a menu), 0 to 1: it enters by `enter` from 0 and
/// leaves by `exit`; at once outside a frame, under high contrast or with motion off.
pub fn presence(id: u64, shown: bool, enter: Motion, exit: Motion, r: Rect) -> f32 {
    KIT.with(|k| {
        let mut k = k.borrow_mut();
        let target = if shown { 1.0f32 } else { 0.0 };
        if !k.in_frame { return target; }
        let aid = Id::new(id);
        if k.high_contrast || !k.anim.animates() {
            k.anim.set(aid, target);
            let _ = k.anim.value(aid, target, enter);
            return target;
        }
        let v = k.anim.presence(aid, shown, enter, exit);
        if !k.anim.settled(aid) {
            let r = r.inset(-2.0);
            k.moving = Some(k.moving.map_or(r, |m| crate::ui::fx::union(m, r)));
        }
        v
    })
}

/// The hover and press of the control `key` in `area`, faded: `(hover, press)`, each 0 to 1.
pub fn hover_press(k: u64, area: Rect, ix: Ix) -> (f32, f32) {
    let (h, pr) = ix.live();
    let th = flag(k ^ 0x68, h, HOVER, area);
    let tp = flag(k ^ 0x70, pr, PRESS, area);
    (th, tp)
}

/// Forget an interaction whose control no longer exists in its surface.
pub fn forget_interaction(key: u64) {
    let _ = KIT.try_with(|kit| {
        let mut kit = kit.borrow_mut();
        for id in [key ^ 0x68, key ^ 0x70] {
            kit.on.remove(&id);
            kit.anim.forget(Id::new(id));
        }
    });
}

/// Draws a control whose drawing takes plain flags (`draw(p, hovered, pressed)`), its hover and
/// press faded: at rest one call, pixel for pixel; on the way the state it leaves and the one it
/// goes to are both drawn inside `area` (everything the control touches, its focus ring included)
/// and mixed.
pub fn animate(p: &mut Painter, k: u64, area: Rect, ix: Ix, mut draw: impl FnMut(&mut Painter, bool, bool)) {
    let (th, tp) = hover_press(k, area, ix);
    let edge = |t: f32| t <= 0.0 || t >= 1.0;
    if edge(th) && edge(tp) { return draw(p, th >= 1.0, tp >= 1.0); }
    // the press on its way over a hovered control, else the hover (with any settled press)
    let ((lh, lp), (uh, up), t) = if !edge(tp) { ((true, false), (true, true), tp) } else { ((false, false), (true, tp >= 1.0), th) };
    let ground = p.snapshot(area);
    draw(p, lh, lp);
    let lower = p.snapshot(area);
    p.fade(&ground, 0.0);
    draw(p, uh, up);
    p.fade(&lower, t);
}

/// A hover (and press) fill in `r`: `hover` under the pointer, `press` while pressed, nothing at
/// rest; faded. The fill of a row, a rail button, a toolbar button.
pub fn fill(p: &mut Painter, k: u64, r: Rect, radius: f32, hover: Rgb, press: Rgb, ix: Ix) {
    let (th, tp) = hover_press(k, r, ix);
    if th > 0.0 { p.rbox_a(r, radius, hover, th); }
    if tp > 0.0 { p.rbox_a(r, radius, press, tp); }
}

/// The colour `rest` takes toward `hover` and `press` as the control is used, faded: for a
/// control whose rest look is itself a fill (Compose's accent, a selected row).
pub fn tint(k: u64, r: Rect, rest: Rgb, hover: Rgb, press: Rgb, ix: Ix) -> Rgb {
    let (th, tp) = hover_press(k, r, ix);
    let mix = crate::ui::states::mix;
    mix(press, mix(hover, rest, th), tp)
}

/// A navigation button's or toolbar button's hover fill (the rail, the reader's tools, a tree
/// section heading): the hover colour, no press fill.
pub fn nav_fill(p: &mut Painter, pal: &Palette, k: u64, r: Rect, radius: f32, hovered: bool) {
    fill(p, k, r, radius, pal.hover, pal.hover, Ix::hover(hovered));
}

/// A list or tree row's fill (hover, press, selected), its hover and press faded.
pub fn row_fill(p: &mut Painter, pal: &Palette, k: u64, r: Rect, selected: bool, ix: Ix) {
    animate(p, k, r, ix, |p, h, pr| mdshared_ui::pane::draw_row_fill(p, pal, r, h, pr, selected));
}

fn button_look(ix: Ix, hovered: bool, pressed: bool) -> button::Look {
    button::Look { hovered, pressed, focused: ix.focused, disabled: ix.disabled || ix.busy, ..Default::default() }
}

/// A button with a label (`icon` before it when given), in its role.
pub fn button(p: &mut Painter, pal: &Palette, k: u64, r: Rect, icon: Option<&str>, label: &str, role: Role, ix: Ix) {
    animate(p, k, r.inset(-4.0), ix, |p, h, pr| {
        let look = button_look(ix, h, pr);
        if icon.is_some() { button::draw_with_icon(p, pal, r, icon, label, role.kind(), look); } else { button::draw(p, pal, r, label, role.kind(), look); }
    });
}

/// A square icon button (the toolkit's subtle box).
pub fn icon_button(p: &mut Painter, pal: &Palette, k: u64, r: Rect, icon: &str, ix: Ix) {
    animate(p, k, r.inset(-4.0), ix, |p, h, pr| icon_button::draw(p, pal, r, icon, button_look(ix, h, pr)));
}

/// A checkbox with its label.
pub fn checkbox(p: &mut Painter, pal: &Palette, k: u64, r: Rect, label: &str, state: checkbox::State, ix: Ix) {
    animate(p, k, r.inset(-4.0), ix, |p, h, pr| {
        checkbox::draw(p, pal, r, label, state, ChoiceLook { hovered: h, pressed: pr, focused: ix.focused, disabled: ix.disabled || ix.busy, high_contrast: false });
    });
}

/// An on/off switch: the knob slides when the value turns over, the hover fades.
pub fn toggle(p: &mut Painter, pal: &Palette, k: u64, r: Rect, on: bool, ix: Ix) {
    use mdshared_ui::toggle as tg;
    let t = mdshared_ui::toggle::Toggle::new(on);
    animate(p, k, r.inset(-4.0), ix, |p, h, pr| {
        let look = tg::Look { hovered: h, pressed: pr, focused: ix.focused, disabled: ix.disabled || ix.busy };
        with_anim(r, |a| tg::draw_toggle_animated(p, pal, a, Id::new(k), r, &t, look));
    });
}

/// A segmented choice: the selection slides, the hover fades (the toolkit's bar). Returns the
/// segments' rectangles.
pub fn segments(p: &mut Painter, pal: &Palette, k: u64, r: Rect, labels: &[&str], selected: Option<usize>, hovered: Option<usize>) -> Vec<Rect> {
    with_anim(r, |a| mdshared_ui::segments::draw_selector_animated(p, pal, a, Id::new(k), r, labels, selected, hovered))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn outside_a_frame_every_control_is_at_rest() {
        assert_eq!(flag(key("a"), true, HOVER, Rect::new(0.0, 0.0, 10.0, 10.0)), 1.0);
        assert_eq!(flag(key("a"), false, HOVER, Rect::new(0.0, 0.0, 10.0, 10.0)), 0.0);
        assert!(end_frame().is_none());
    }

    #[test]
    fn a_hover_fades_in_and_any_number_fade_at_once() {
        let t0 = Instant::now();
        let r = Rect::new(0.0, 0.0, 20.0, 20.0);
        begin_frame(t0, true, false);
        for i in 0..5 { let _ = flag(key(("h", i)), false, HOVER, r); }
        assert!(end_frame().is_none());
        // five controls lit in one frame: all five set off, and all five are on their way on
        // the next (no two-slot limit)
        begin_frame(t0 + Duration::from_millis(16), true, false);
        for i in 0..5 { let _ = flag(key(("h", i)), true, HOVER, r); }
        assert!(end_frame().is_some());
        begin_frame(t0 + Duration::from_millis(48), true, false);
        let v: Vec<f32> = (0..5).map(|i| flag(key(("h", i)), true, HOVER, r)).collect();
        assert!(end_frame().is_some());
        assert!(v.iter().all(|t| *t > 0.0 && *t < 1.0), "{v:?}");
        // and arrive
        let mut at = t0 + Duration::from_millis(48);
        for _ in 0..10 { at += Duration::from_millis(40); begin_frame(at, true, false); for i in 0..5 { let _ = flag(key(("h", i)), true, HOVER, r); } let _ = end_frame(); }
        begin_frame(at + Duration::from_millis(40), true, false);
        assert!((0..5).all(|i| flag(key(("h", i)), true, HOVER, r) == 1.0));
        let _ = end_frame();
    }

    #[test]
    fn a_snap_frame_and_reduced_motion_change_at_once() {
        let t0 = Instant::now();
        let r = Rect::new(0.0, 0.0, 20.0, 20.0);
        begin_frame(t0, true, false);
        snap();
        assert_eq!(flag(key("s"), true, HOVER, r), 1.0);
        assert!(end_frame().is_none());
        begin_frame(t0, false, false);
        assert_eq!(flag(key("r"), true, HOVER, r), 1.0);
        assert!(end_frame().is_none());
    }

    #[test]
    fn hover_and_press_fade_out_and_stop_scheduling_frames() {
        let mut now = Instant::now();
        let area = Rect::new(0.0, 0.0, 40.0, 28.0);
        let key = key("settling-control");
        begin_frame(now, true, false);
        snap();
        assert_eq!(hover_press(key, area, Ix::of(true, true)), (1.0, 1.0));
        assert!(end_frame().is_none());

        now += Duration::from_millis(16);
        begin_frame(now, true, false);
        hover_press(key, area, Ix::REST);
        assert!(end_frame().is_some());
        now += Duration::from_millis(32);
        begin_frame(now, true, false);
        let (hover, press) = hover_press(key, area, Ix::REST);
        assert!(hover > 0.0 && hover < 1.0 && press > 0.0 && press < 1.0);
        assert!(end_frame().is_some());
        for _ in 0..12 {
            now += Duration::from_millis(16);
            begin_frame(now, true, false);
            hover_press(key, area, Ix::REST);
            end_frame();
        }
        begin_frame(now + Duration::from_millis(16), true, false);
        assert_eq!(hover_press(key, area, Ix::REST), (0.0, 0.0));
        assert!(end_frame().is_none());
    }

    #[test]
    fn a_lit_control_not_drawn_for_a_frame_does_not_fade_in_again() {
        let t0 = Instant::now();
        let r = Rect::new(0.0, 0.0, 20.0, 20.0);
        begin_frame(t0, true, false);
        snap();
        let _ = flag(key("kept"), true, HOVER, r);
        let _ = end_frame();
        // a frame that draws something else
        begin_frame(t0 + Duration::from_millis(16), true, false);
        let _ = end_frame();
        begin_frame(t0 + Duration::from_millis(32), true, false);
        assert_eq!(flag(key("kept"), true, HOVER, r), 1.0);
        let _ = end_frame();
    }

    #[test]
    fn a_disabled_or_busy_control_shows_no_hover() {
        assert_eq!(Ix::of(true, true).disabled(true).live(), (false, false));
        assert_eq!(Ix::of(true, true).busy(true).live(), (false, false));
        assert_eq!(Ix::of(false, true).live(), (false, false));
        assert_eq!(Ix::of(true, true).live(), (true, true));
    }
}
