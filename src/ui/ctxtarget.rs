//! The one right-click rule and the one target mark of the five lists (the mail list, the folder
//! tree, Contacts, Calendar, Files).
//!
//! The rule: a right click (or Shift+F10 / the Menu key on the cursor's item) on an item of the
//! selection targets the selection; on any other item it targets that item alone, and the
//! selection, the cursor and what the reader or details show stay as they are. The target wears
//! [`mark`] for as long as its menu is open.
use mdshared_ui::gfx::{mix, Painter, Rect};
use mdshared_ui::theme::Palette;

/// What a context menu acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The whole selection (the item is part of it).
    Selection,
    /// The item alone (it is outside the selection).
    Item,
}

/// The rule: `in_selection` says whether the item under the pointer (or the cursor) is selected.
pub fn context_target(in_selection: bool) -> Target {
    if in_selection { Target::Selection } else { Target::Item }
}

/// The mark of a row or card a menu is open for (outside the selection): an accent outline.
pub fn mark(p: &mut Painter, pal: &Palette, b: Rect, radius: f32) {
    p.outline(b.inset(0.5), radius, mark_color(pal));
}

/// The mark's colour (the mail list frames its row with the same one).
pub fn mark_color(pal: &Palette) -> mdshared_ui::gfx::Rgb { mix(pal.page, pal.accent, 0.6) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rule_is_one_function() {
        assert_eq!(context_target(true), Target::Selection);
        assert_eq!(context_target(false), Target::Item);
    }
}
