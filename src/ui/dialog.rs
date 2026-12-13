//! The dialog builder (V3): one card with a title, a body and buttons declared by role. Every
//! confirmation draws through it, so a dialog's look, button order, focus and keys are decided
//! here and nowhere else.
//!
//! - **Roles.** `Primary` (the accent, the default), `Secondary` (plain), `Destructive` (red: only
//!   delete, discard, empty and remove), `Cancel` (plain; Escape answers it) and `SafeDefault`
//!   (the Cancel of a dangerous question drawn as the accent and focused first, D8).
//! - **Order.** Left to right: the cancel, secondaries, the destructive, the primary; all on the
//!   right of the footer.
//! - **Keys.** Tab and Shift+Tab go round; the arrows step without wrapping; Enter or Space (not a
//!   repeat) answers the focused button; Escape answers the cancel and does nothing else.
//! - **Focus.** It starts on the cancel when the dialog has a destructive or safe-default button,
//!   else on the primary.
//! - **Motion.** A dialog comes and goes with the kit's presence ([`presence`]): the scrim and
//!   card fade in from this frame's pixels under them, and a closed dialog is drawn from its copy
//!   ([`Dialog`] is plain data) until its exit has played. Its buttons' hover and press fade on the
//!   kit's animator.
use crate::ui::kit::{self, Ix};
use crate::ui::tokens as tk;
use mdshared_ui::anim::document::DIALOG;
use mdshared_ui::gfx::{Face, Painter, Rect, Wrap};
use mdshared_ui::keys::KeyName;
use mdshared_ui::overlay;
use mdshared_ui::theme::Palette;
use mdshared_ui::focus;

/// What a button is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role { Primary, Secondary, Destructive, Cancel, SafeDefault }

impl Role {
    /// The look of the role.
    pub fn kit(self) -> kit::Role {
        match self {
            Role::Primary | Role::SafeDefault => kit::Role::Primary,
            Role::Secondary | Role::Cancel => kit::Role::Secondary,
            Role::Destructive => kit::Role::Danger,
        }
    }
    fn rank(self) -> u8 {
        match self { Role::Cancel | Role::SafeDefault => 0, Role::Secondary => 1, Role::Destructive => 2, Role::Primary => 3 }
    }
    fn cancels(self) -> bool { matches!(self, Role::Cancel | Role::SafeDefault) }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Button { pub role: Role, pub label: String }

/// A dialog: what it says and the buttons it offers, in the order they stand (left to right).
#[derive(Clone, Debug, PartialEq)]
pub struct Dialog {
    pub title: String,
    pub body: String,
    pub buttons: Vec<Button>,
    pub width: f32,
    /// The room a dialog's own content takes under the title, in place of the body text (0: the
    /// body text sets the height). A dialog with content draws it through [`Dialog::frame`].
    pub content_h: f32,
    body_scroll: Option<(f32, bool)>,
    /// Drawn over another dialog or sheet: the lighter scrim.
    pub nested: bool,
    /// Escape answers the cancel (false: the window handles Escape itself).
    pub escapes: bool,
}

/// A dialog's chrome drawn: the card, the area left for its own content (under the title, above
/// the footer), the footer and the buttons' rectangles by index.
#[derive(Clone, Debug, Default)]
pub struct Frame { pub card: Rect, pub content: Rect, pub foot: Rect, pub buttons: Vec<Rect>, look: Look, key: u64 }

/// How long a plain question takes no key after it comes up (a key meant for what was there
/// before must not answer it).
pub const SETTLE: std::time::Duration = std::time::Duration::from_millis(500);

/// What the keyboard did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key { Move(usize), Answer(usize) }

/// How the buttons are being used this frame (by index).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look { pub hover: Option<usize>, pub pressed: Option<usize>, pub focus: Option<usize>, /// Buttons (by index, bit i) that cannot be pressed: drawn dimmed.
    pub disabled: u32 }

impl Dialog {
    pub fn new(title: impl Into<String>, body: impl Into<String>) -> Dialog {
        Dialog { title: title.into(), body: body.into(), buttons: Vec::new(), width: 420.0, content_h: 0.0, body_scroll: None, nested: false, escapes: true }
    }

    /// Adds a button; buttons stand by role, whatever order they were declared in.
    pub fn button(mut self, role: Role, label: impl Into<String>) -> Dialog {
        self.buttons.push(Button { role, label: label.into() });
        self.buttons.sort_by_key(|b| b.role.rank());
        self
    }

    /// Wider or narrower than the usual 420.
    pub fn width(mut self, w: f32) -> Dialog { self.width = w; self }

    /// Reserves `h` for the dialog's own content under the title (the body text is not drawn).
    pub fn content(mut self, h: f32) -> Dialog { self.content_h = h; self }

    pub fn scrolling_body(mut self, offset: f32, scrollbar_active: bool) -> Dialog {
        self.body_scroll = Some((offset, scrollbar_active));
        self
    }

    /// Over another dialog or sheet: the lighter scrim.
    pub fn nested(mut self) -> Dialog { self.nested = true; self }

    /// Escape is not one of the buttons' answers: the window takes it (the upload conflict, where
    /// it gives the whole upload up).
    pub fn no_escape(mut self) -> Dialog { self.escapes = false; self }

    /// The button with `role`, by index.
    pub fn find(&self, role: Role) -> Option<usize> { self.buttons.iter().position(|b| b.role == role) }

    /// The button Escape answers.
    pub fn cancel(&self) -> Option<usize> { self.buttons.iter().position(|b| b.role.cancels()) }

    /// Where focus starts: on the safe answer of a dangerous question (the `SafeDefault` button,
    /// else the cancel), else on the primary.
    pub fn default_focus(&self) -> usize {
        let careful = self.buttons.iter().any(|b| matches!(b.role, Role::Destructive | Role::SafeDefault));
        let first = if careful { self.find(Role::SafeDefault).or_else(|| self.cancel()) } else { self.find(Role::Primary) };
        first.or_else(|| self.cancel()).unwrap_or(0)
    }

    /// The keyboard at `focus`: `back` is Shift.
    pub fn on_key(&self, focus: usize, key: &KeyName, back: bool, repeat: bool) -> Option<Key> {
        let n = self.buttons.len();
        if n == 0 { return None; }
        let focus = focus.min(n - 1);
        Some(match key {
            KeyName::Tab => Key::Move(if back { (focus + n - 1) % n } else { (focus + 1) % n }),
            KeyName::Left | KeyName::Up => Key::Move(focus.saturating_sub(1)),
            KeyName::Right | KeyName::Down => Key::Move((focus + 1).min(n - 1)),
            KeyName::Escape if self.escapes => Key::Answer(self.cancel()?),
            KeyName::Enter | KeyName::Space if !repeat => Key::Answer(focus),
            _ => return None,
        })
    }

    /// The height the title adds at text size `font` (0 at the default size).
    pub fn title_extra(font: f32) -> f32 { ((17.0 * font / super::metrics::Metrics::DEFAULT.text - 17.0) * 1.25).max(0.0) }

    /// The room above the content: the title's, or just the padding for a dialog with no title
    /// (the editors, whose first row is the title field).
    fn head(&self, title_extra: f32) -> f32 { if self.title.is_empty() { overlay::DIALOG_PAD } else { 56.0 + title_extra } }

    /// The card and the footer's top, for a window `win` and text size `font`.
    fn card(&self, p: &mut Painter, win: Rect, font: f32) -> (Rect, f32, f32) {
        let base = overlay::dialog_card(self.width, 0.0, win.w, win.h);
        let width = self.body_width(base.w - 2.0 * overlay::DIALOG_PAD);
        let title_size = 17.0 * font / super::metrics::Metrics::DEFAULT.text;
        let title_extra = ((title_size - 17.0) * 1.25).max(0.0);
        let body_h = if self.content_h > 0.0 { self.content_h } else { p.paragraph_height_wrapped(Face::Ui, font, width, &self.body, Wrap::Anywhere).max(20.0) };
        let height = self.head(title_extra) + body_h + 20.0 + overlay::DIALOG_FOOTER;
        let c = overlay::dialog_card(self.width, height, win.w, win.h);
        (Rect::new(c.x + win.x, c.y + win.y, c.w, c.h), title_size, title_extra)
    }

    fn body_width(&self, available: f32) -> f32 {
        available - if self.body_scroll.is_some() { kit::scroll::GUTTER } else { 0.0 }
    }

    pub fn body_extent(&self, p: &mut Painter, win: Rect, font: f32) -> kit::scroll::Extent {
        let (card, _, extra) = self.card(p, win, font);
        let top = card.y + self.head(extra);
        let body = Rect::new(card.x + overlay::DIALOG_PAD, top, card.w - 2.0 * overlay::DIALOG_PAD,
            (card.bottom() - overlay::DIALOG_FOOTER - 8.0 - top).max(0.0));
        self.body_extent_in(p, body, font)
    }

    fn body_extent_in(&self, p: &mut Painter, body: Rect, font: f32) -> kit::scroll::Extent {
        let height = p.paragraph_height_wrapped(Face::Ui, font, self.body_width(body.w), &self.body, Wrap::Anywhere);
        let offset = self.body_scroll.map_or(0.0, |(offset, _)| offset).clamp(0.0, (height - body.h).max(0.0));
        kit::scroll::Extent::vertical(body, height, offset)
    }

    /// The buttons' rectangles, by index, given the footer's rectangle.
    fn place(&self, p: &mut Painter, foot: Rect) -> Vec<Rect> {
        let y = foot.y + (overlay::DIALOG_FOOTER - tk::BTN_H) / 2.0;
        let mut right = foot.right() - overlay::DIALOG_PAD;
        let mut out = vec![Rect::default(); self.buttons.len()];
        for (i, b) in self.buttons.iter().enumerate().rev() {
            let w = overlay::dialog_button_w(p, &b.label);
            out[i] = Rect::new(right - w, y, w, tk::BTN_H);
            right = out[i].x - 8.0;
        }
        out
    }

    /// Draws the dialog's chrome over `win` at presence `t` (0 to 1): the scrim, the card, the
    /// title and the buttons. The caller draws its own content in `content` afterwards, which
    /// is faded under the caller's own `p.fade` when `t` < 1. Empty when it is not there at all.
    pub fn frame(&self, p: &mut Painter, pal: &Palette, win: Rect, font: f32, look: Look, t: f32, key: u64) -> (Frame, Option<mdshared_ui::anim::Snapshot>) {
        if t <= 0.0 { return (Frame::default(), None); }
        let ground = (t < 1.0).then(|| p.snapshot(win));
        let alpha = if self.nested { tk::scrim_nested_alpha(pal.dark) } else { tk::scrim_alpha(pal.dark) };
        p.fill_a(win, tk::SCRIM, alpha);
        let (card, title_size, title_extra) = self.card(p, win, font);
        (self.frame_at(p, pal, card, title_size, title_extra, look, key), ground)
    }

    /// Draw the same heading and footer on a card positioned by its surface.
    pub(super) fn frame_at(&self, p: &mut Painter, pal: &Palette, card: Rect, title_size: f32, title_extra: f32, look: Look, key: u64) -> Frame {
        let foot = super::elevation::dialog_card(p, pal, card);
        let x = card.x + overlay::DIALOG_PAD;
        let width = card.w - 2.0 * overlay::DIALOG_PAD;
        if !self.title.is_empty() { p.text(Face::Semibold, title_size, x, card.y + 34.0 + title_extra / 2.0, &self.title, pal.text, width); }
        let body_y = card.y + self.head(title_extra);
        let content = Rect::new(x, body_y, width, (foot.y - body_y - 8.0).max(0.0));
        let rects = self.place(p, foot);
        Frame { card, content, foot, buttons: rects, look, key }
    }

    /// Draws the buttons of a frame, after the caller's content (so content that does not fit a
    /// short window never covers them).
    pub fn finish(&self, p: &mut Painter, pal: &Palette, f: &Frame) {
        for (i, (b, r)) in self.buttons.iter().zip(&f.buttons).enumerate() {
            let ix = Ix { disabled: f.look.disabled >> i & 1 == 1, ..Ix::of(f.look.hover == Some(i), f.look.pressed == Some(i)) };
            kit::button(p, pal, kit::key((f.key, i, &b.label)), *r, None, &b.label, b.role.kit(), ix);
            if f.look.focus == Some(i) { focus::draw_ring(p, pal, *r, 6.0); }
        }
    }

    /// Draws the dialog over `win` at presence `t` (0 to 1); returns the buttons' rectangles by
    /// index (empty when it is not there at all).
    pub fn draw(&self, p: &mut Painter, pal: &Palette, win: Rect, font: f32, look: Look, t: f32, key: u64) -> Vec<Rect> {
        let (f, ground) = self.frame(p, pal, win, font, look, t, key);
        if f.buttons.is_empty() && f.card.w == 0.0 { return Vec::new(); }
        if self.content_h <= 0.0 {
            let clip = p.clip(f.content);
            let scroll = self.body_scroll.map(|(_, active)| (self.body_extent_in(p, f.content, font), active));
            let offset = scroll.map_or(0.0, |(extent, _)| extent.offset as f32);
            p.paragraph_wrapped(Face::Ui, font, f.content.x, f.content.y - offset, self.body_width(f.content.w), &self.body, pal.text, Wrap::Anywhere);
            if let Some((extent, active)) = scroll {
                if let Some((track, thumb)) = extent.bar() {
                    mdshared_ui::scroll::draw_scrollbar(p, pal, track, thumb, active);
                }
            }
            p.restore(clip);
        }
        self.finish(p, pal, &f);
        if let Some(g) = ground { p.fade(&g, t); }
        f.buttons
    }
}

/// How present the dialog `key` is, 0 to 1: it enters by the toolkit's dialog entrance and
/// leaves by its exit; at once outside a frame, under high contrast or with motion off.
pub fn presence(key: u64, shown: bool, win: Rect) -> f32 {
    kit::presence(key, shown, DIALOG.enter, DIALOG.exit, win)
}

/// Starts `key`'s presence over (another dialog replaced it).
pub fn restart(key: u64) { kit::menu::restart(key); }

/// A dialog that stays on screen after it closed, until its exit has played.
#[derive(Clone, Debug, Default)]
pub struct Shown {
    last: Option<Dialog>,
}

impl Shown {
    /// Draws `open` (the dialog now open, if any) at its presence; a dialog that just closed is
    /// drawn from its copy, fading out. Returns the open dialog's button rectangles.
    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, win: Rect, font: f32, key: u64, open: Option<&Dialog>, look: Look) -> Vec<Rect> {
        match open {
            Some(d) => {
                if self.last.as_ref().is_some_and(|l| l.title != d.title) { restart(key); }
                self.last = Some(d.clone());
                let t = presence(key, true, win);
                d.draw(p, pal, win, font, look, t, key)
            }
            None => {
                if let Some(d) = self.last.as_ref() {
                    let t = presence(key, false, win);
                    if t > 0.0 { d.draw(p, pal, win, font, Look::default(), t, key); } else { self.last = None; }
                }
                Vec::new()
            }
        }
    }

    /// A closed dialog is still fading out.
    pub fn leaving(&self) -> bool { self.last.is_some() }

    /// Forget the copy (the window's content was swapped under it).
    pub fn clear(&mut self) { self.last = None; }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_stand_by_role_and_focus_starts_safe() {
        let d = Dialog::new("t", "b").button(Role::Destructive, "Delete").button(Role::Cancel, "Cancel");
        assert_eq!(d.buttons[0].label, "Cancel");
        assert_eq!(d.default_focus(), 0);
        let d = Dialog::new("t", "b").button(Role::Primary, "Copy").button(Role::Cancel, "Cancel");
        assert_eq!(d.default_focus(), 1);
        assert_eq!(d.on_key(1, &KeyName::Escape, false, false), Some(Key::Answer(0)));
        assert_eq!(d.on_key(1, &KeyName::Enter, false, true), None);
        assert_eq!(d.on_key(0, &KeyName::Tab, true, false), Some(Key::Move(1)));
        assert_eq!(d.on_key(0, &KeyName::Left, false, false), Some(Key::Move(0)));
    }
}
