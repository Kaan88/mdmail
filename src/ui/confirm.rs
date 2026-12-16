//! The ordinary confirmation and the unsaved-changes question, as dialogs of the builder
//! (`ui::dialog`): Cancel, then the named action on the right, in its tone's role.
use super::dialog::{Dialog, Look, Role};
use mdshared_ui::gfx::{Painter, Rect};
use mdshared_ui::theme::Palette;
use mdshared_ui::keys::KeyName;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Choice { #[default] Cancel, Action }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key { Move(Choice), Answer(Choice) }

impl Choice {
    /// The choice of a confirmation dialog's button (0: Cancel, 1: the action).
    pub fn from_index(i: usize) -> Choice { if i == 1 { Choice::Action } else { Choice::Cancel } }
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

/// How careful a confirmation is: which role its action has (V3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Delete, discard, empty, remove: the action is red; focus starts on Cancel.
    Destructive,
    /// A dangerous question that is not a deletion: Cancel is the accent and the default (D8).
    Careful,
    /// An ordinary question: the action is the accent and the default.
    Plain,
}

impl Tone {
    /// Where focus starts.
    pub fn default_choice(self) -> Choice { if self == Tone::Plain { Choice::Action } else { Choice::Cancel } }
}

/// The confirmation as a dialog: Cancel is button 0, the action button 1.
pub fn dialog(title: &str, body: &str, action: &str, tone: Tone) -> Dialog { dialog_with(title, body, "Cancel", action, tone) }

/// The confirmation with its cancel button named `cancel_label`.
pub fn dialog_with(title: &str, body: &str, cancel_label: &str, action: &str, tone: Tone) -> Dialog {
    let (cancel, act) = match tone {
        Tone::Destructive => (Role::Cancel, Role::Destructive),
        Tone::Careful => (Role::SafeDefault, Role::Secondary),
        Tone::Plain => (Role::Cancel, Role::Primary),
    };
    Dialog::new(title, body).button(cancel, cancel_label).button(act, action)
}

/// The unsaved-changes question: Cancel, Discard, Save (buttons 0, 1, 2).
pub fn save_dialog(title: &str, body: &str) -> Dialog { save_dialog_with(title, body, "Save") }

/// The unsaved-changes question with its keeping action named `save` (Done for a text that only
/// goes back into its form).
pub fn save_dialog_with(title: &str, body: &str, save: &str) -> Dialog {
    Dialog::new(title, body).button(Role::Cancel, "Cancel").button(Role::Destructive, "Discard").button(Role::Primary, save)
}

fn index(c: Choice) -> usize { if c == Choice::Action { 1 } else { 0 } }

fn save_index(c: SaveChoice) -> usize { match c { SaveChoice::Cancel => 0, SaveChoice::Discard => 1, SaveChoice::Save => 2 } }

/// The look of a confirmation's buttons: hover and press (`true`: the action), focus.
pub fn look(hover: Option<bool>, pressed: Option<bool>, focused: Choice) -> Look {
    let at = |b: bool| if b { 1 } else { 0 };
    Look { disabled: 0, hover: hover.map(at), pressed: pressed.map(at), focus: Some(index(focused)) }
}

/// The look of the unsaved-changes question's buttons.
pub fn save_look(hover: Option<SaveChoice>, pressed: Option<SaveChoice>, focused: SaveChoice) -> Look {
    Look { disabled: 0, hover: hover.map(save_index), pressed: pressed.map(save_index), focus: Some(save_index(focused)) }
}

/// Draws a confirmation at once (no presence); returns the Cancel and action hit rectangles.
pub fn draw(p: &mut Painter, pal: &Palette, win: Rect, font: f32, title: &str, body: &str,
    action: &str, tone: Tone, hover: Option<bool>, pressed: Option<bool>, focused: Choice) -> (Rect, Rect) {
    let r = dialog(title, body, action, tone).draw(p, pal, win, font, look(hover, pressed, focused), 1.0, crate::ui::kit::key(("confirm", title)));
    (r[0], r[1])
}

/// The unsaved-changes buttons' rectangles from the dialog's.
pub fn save_hits(rects: &[Rect]) -> Vec<(SaveChoice, Rect)> {
    [SaveChoice::Cancel, SaveChoice::Discard, SaveChoice::Save].into_iter().zip(rects.iter().copied()).collect()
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
