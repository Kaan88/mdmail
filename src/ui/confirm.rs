//! The ordinary confirmation card: Cancel, then the named action on the right.
use crate::ui::tokens as tk;
use mdshared_ui::gfx::{Face, Painter, Rect, Wrap};
use mdshared_ui::controls::button;
use mdshared_ui::overlay;
use mdshared_ui::theme::Palette;
use mdshared_ui::{focus, keys::KeyName};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Choice { #[default] Cancel, Action }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key { Move(Choice), Answer(Choice) }

impl Choice {
    pub fn on_key(self, key: &KeyName, repeat: bool) -> Option<Key> {
        use Choice::{Action, Cancel};
        Some(match key {
            KeyName::Tab => Key::Move(if self == Cancel { Action } else { Cancel }),
            KeyName::Left | KeyName::Up => Key::Move(Cancel),
            KeyName::Right | KeyName::Down => Key::Move(Action),
            KeyName::Escape => Key::Answer(Cancel),
            KeyName::Enter | KeyName::Space if !repeat => Key::Answer(self),
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SaveChoice { #[default] Cancel, Discard, Save }

impl SaveChoice {
    pub fn step(self, backwards: bool) -> Self {
        let choices = [Self::Cancel, Self::Discard, Self::Save];
        let at = choices.iter().position(|choice| *choice == self).unwrap();
        choices[(at + if backwards { 2 } else { 1 }) % choices.len()]
    }
}

/// Returns the Cancel and action hit rectangles, in that order.
pub fn draw(p: &mut Painter, pal: &Palette, win: Rect, font: f32, title: &str, body: &str,
    action: &str, hover: Option<bool>, pressed: Option<bool>, focused: Choice) -> (Rect, Rect) {
    let foot = draw_card(p, pal, win, font, title, body);
    let y = foot.y + (overlay::DIALOG_FOOTER - 32.0) / 2.0;
    let aw = overlay::dialog_button_w(p, action);
    let ok = Rect::new(foot.right() - overlay::DIALOG_PAD - aw, y, aw, tk::BTN_H);
    let cw = overlay::dialog_button_w(p, "Cancel");
    let cancel = Rect::new(ok.x - 8.0 - cw, y, cw, tk::BTN_H);
    overlay::draw_dialog_button(p, pal, cancel, "Cancel", false, hover == Some(false), pressed == Some(false));
    if action == "Archive" {
        overlay::draw_dialog_button(p, pal, ok, action, true, hover == Some(true), pressed == Some(true));
    } else {
        button::draw(p, pal, ok, action, button::Kind::Destructive,
            button::Look { hovered: hover == Some(true), pressed: pressed == Some(true), ..Default::default() });
    }
    focus::draw_ring(p, pal, if focused == Choice::Action { ok } else { cancel }, 6.0);
    (cancel, ok)
}

fn draw_card(p: &mut Painter, pal: &Palette, win: Rect, font: f32, title: &str, body: &str) -> Rect {
    p.fill_a(win, tk::SCRIM, tk::scrim_alpha(pal.dark));
    let base = overlay::dialog_card(420.0, 0.0, win.w, win.h);
    let width = base.w - 2.0 * overlay::DIALOG_PAD;
    let title_size = 17.0 * font / super::metrics::Metrics::DEFAULT.text;
    let title_extra = ((title_size - 17.0) * 1.25).max(0.0);
    let body_top = 56.0 + title_extra;
    let body_h = p.paragraph_height_wrapped(Face::Ui, font, width, body, Wrap::Anywhere).max(20.0);
    let height = body_top + body_h + 20.0 + overlay::DIALOG_FOOTER;
    let c = overlay::dialog_card(420.0, height, win.w, win.h);
    let card = Rect::new(c.x + win.x, c.y + win.y, c.w, c.h);
    let foot = super::elevation::dialog_card(p, pal, card);
    let x = card.x + overlay::DIALOG_PAD;
    p.text(Face::Semibold, title_size, x, card.y + 34.0 + title_extra / 2.0, title, pal.text, width);
    let body_y = card.y + body_top;
    let clip = p.clip(Rect::new(x, body_y, width, (foot.y - body_y - 8.0).max(0.0)));
    p.paragraph_wrapped(Face::Ui, font, x, body_y, width, body, pal.text, Wrap::Anywhere);
    p.restore(clip);
    foot
}

pub fn draw_save(p: &mut Painter, pal: &Palette, win: Rect, font: f32, title: &str, body: &str,
    hover: Option<SaveChoice>, pressed: Option<SaveChoice>, focused: SaveChoice) -> [(SaveChoice, Rect); 3] {
    use SaveChoice::{Cancel, Discard, Save};
    let foot = draw_card(p, pal, win, font, title, body);
    let y = foot.y + (overlay::DIALOG_FOOTER - 32.0) / 2.0;
    let mut right = foot.right() - overlay::DIALOG_PAD;
    [(Save, "Save", button::Kind::Primary), (Discard, "Discard", button::Kind::Destructive), (Cancel, "Cancel", button::Kind::Secondary)]
        .map(|(choice, label, kind)| {
            let w = overlay::dialog_button_w(p, label);
            let rect = Rect::new(right - w, y, w, 32.0);
            right = rect.x - 8.0;
            button::draw(p, pal, rect, label, kind, button::Look { hovered: hover == Some(choice), pressed: pressed == Some(choice), ..Default::default() });
            if focused == choice { focus::draw_ring(p, pal, rect, 6.0); }
            (choice, rect)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_moves_between_buttons_and_answers_only_once() {
        use Choice::{Action, Cancel};
        assert_eq!(Cancel.on_key(&KeyName::Enter, false), Some(Key::Answer(Cancel)));
        assert_eq!(Cancel.on_key(&KeyName::Tab, false), Some(Key::Move(Action)));
        assert_eq!(Action.on_key(&KeyName::Tab, false), Some(Key::Move(Cancel)));
        assert_eq!(Cancel.on_key(&KeyName::Right, false), Some(Key::Move(Action)));
        assert_eq!(Action.on_key(&KeyName::Left, false), Some(Key::Move(Cancel)));
        assert_eq!(Action.on_key(&KeyName::Space, false), Some(Key::Answer(Action)));
        assert_eq!(Action.on_key(&KeyName::Enter, true), None);
        assert_eq!(Action.on_key(&KeyName::Space, true), None);
        assert_eq!(Action.on_key(&KeyName::Escape, false), Some(Key::Answer(Cancel)));
    }
}
