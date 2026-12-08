//! `kit::menu`: a menu comes and goes with the toolkit's own motion (R9). The menu draws its own
//! pixels faded and moved into place (`Menu::draw_entering_with`, `anim::pop`), from the pixels
//! under it in this frame, so it opens the same way over native content and over the still of an
//! HTML message: nothing is blended from the last frame. Its rows' hover fades
//! (`Menu::draw_in_animated`). A menu that closed is drawn from a copy of its levels as it was
//! last placed until its exit has played ([`Leaving`]).
use mdshared_ui::anim::{fluent, Id};
use mdshared_ui::gfx::{Painter, Rect};
use mdshared_ui::menu::{Entrance, Menu};
use mdshared_ui::theme::Palette;

/// How present the window's menu is, 0 to 1: it enters by the Fluent entrance (167 ms,
/// decelerating) and leaves by the exit (167 ms, accelerating); at once outside a frame or with
/// motion off. `bounds` is everything it touches at any point of the way.
pub fn presence(k: u64, shown: bool, bounds: Rect) -> f32 {
    super::presence(k, shown, fluent::ENTER, fluent::EXIT, bounds)
}

/// Starts `k`'s presence over (a menu that replaced another where it stood enters afresh).
pub fn restart(k: u64) { super::with_anim(Rect::default(), |a| a.forget(Id::new(k))); }

/// Draws an open menu at presence `t`, dropping into place, its rows' hover faded.
pub fn draw_open<T: Clone>(p: &mut Painter, pal: &Palette, area: Rect, menu: &mut Menu<T>, t: f32, k: u64) {
    let bounds = menu.presence_bounds();
    menu.draw_entering_with(p, area, t, Entrance::Drop, |p, m| {
        super::with_anim(bounds, |a| m.draw_in_animated(p, pal, area, a, Id::new(k).with("rows")));
    });
}

/// The levels of a menu that closed, as last placed, while its exit plays.
pub struct Leaving<T> {
    pub levels: Vec<Menu<T>>,
}

impl<T: Clone> Leaving<T> {
    /// Everything the levels touch on the way out.
    pub fn bounds(&self) -> Rect {
        self.levels.iter().map(Menu::presence_bounds).reduce(crate::ui::fx::union).unwrap_or_default()
    }

    /// Draws the levels at presence `t` (falling toward 0).
    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, area: Rect, t: f32) {
        for m in self.levels.iter_mut() { m.draw_in_presence(p, pal, area, t); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_menu_enters_and_leaves_over_frames_and_is_at_rest_outside_one() {
        let b = Rect::new(0.0, 0.0, 100.0, 100.0);
        let k = super::super::key("menu-test");
        assert_eq!(presence(k, true, b), 1.0);
        let t0 = Instant::now();
        super::super::begin_frame(t0, true, false);
        restart(k);
        let first = presence(k, true, b);
        assert!(first < 1.0, "{first}");
        assert!(super::super::end_frame().is_some());
        let mut at = t0;
        for _ in 0..12 { at += Duration::from_millis(40); super::super::begin_frame(at, true, false); let _ = presence(k, true, b); let _ = super::super::end_frame(); }
        super::super::begin_frame(at + Duration::from_millis(16), true, false);
        assert_eq!(presence(k, true, b), 1.0);
        let _ = super::super::end_frame();
        super::super::begin_frame(at + Duration::from_millis(48), true, false);
        let _ = presence(k, false, b);
        let _ = super::super::end_frame();
        super::super::begin_frame(at + Duration::from_millis(96), true, false);
        let going = presence(k, false, b);
        assert!(going > 0.0 && going < 1.0, "{going}");
        let _ = super::super::end_frame();
    }
}
