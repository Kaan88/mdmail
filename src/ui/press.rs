//! One press rule for the buttons the app hit-tests by hand (the toolkit's own controls already
//! follow it): a left press over a button arms it; the release answers only if the pointer is
//! still over the same button; dragging off and releasing, Escape, a lost press or the window
//! losing focus cancel it. While armed, the button draws pressed (`Press::is`).

use mdshared_ui::host::{Button, Event};
use mdshared_ui::keys::KeyName;

/// What an event did to the armed button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pressed<T> {
    /// A press landed on a button: it is armed (draw it pressed).
    Armed(T),
    /// Released over the button it was armed on: act.
    Fire(T),
    /// The press ended with nothing to do (released elsewhere, Escape, press or focus lost).
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Press<T> { armed: Option<T> }

impl<T> Default for Press<T> { fn default() -> Self { Press { armed: None } } }

impl<T: Clone + PartialEq> Press<T> {
    pub const fn new() -> Self { Press { armed: None } }

    /// The button armed now, if any.
    pub fn armed(&self) -> Option<&T> { self.armed.as_ref() }

    /// Is `t` the armed button (draw it pressed)?
    pub fn is(&self, t: &T) -> bool { self.armed.as_ref() == Some(t) }

    /// Arms the button under a press (`None`: the press was on no button).
    pub fn arm(&mut self, hit: Option<T>) -> Option<T> { self.armed = hit.clone(); hit }

    /// A release at a place where `hit` is the button: the armed one answers if it is the same.
    pub fn release(&mut self, hit: Option<T>) -> Option<T> {
        let armed = self.armed.take()?;
        (hit.as_ref() == Some(&armed)).then_some(armed)
    }

    /// Forgets the armed button; true when there was one (its look needs drawing again).
    pub fn cancel(&mut self) -> bool { self.armed.take().is_some() }

    /// Escape while a button is armed cancels only the press: true when it did (the key is spent).
    pub fn escape(&mut self, event: &Event) -> bool {
        matches!(event, Event::Key(k) if k.name == Some(KeyName::Escape)) && self.cancel()
    }

    /// The whole rule for one event; `hit` says which button is at a point. `None`: the event
    /// is not about the press (a release with nothing armed is `None` too).
    pub fn event(&mut self, event: &Event, hit: impl Fn(f32, f32) -> Option<T>) -> Option<Pressed<T>> {
        self.event_with(event, hit, |_| false)
    }

    /// [`event`](Self::event), where the hits `repeatable` names also arm on a second or third click
    /// (a Dismiss cross clicked again and again).
    pub fn event_with(&mut self, event: &Event, hit: impl Fn(f32, f32) -> Option<T>, repeatable: impl Fn(&T) -> bool) -> Option<Pressed<T>> {
        match event {
            Event::Press { x, y, button: Button::Left, clicks } => {
                let h = hit(*x, *y).filter(|t| *clicks == 1 || repeatable(t));
                match self.arm(h) {
                    Some(t) => Some(Pressed::Armed(t)),
                    None => None,
                }
            }
            Event::Release { x, y, button: Button::Left } => {
                let had = self.armed.is_some();
                match self.release(hit(*x, *y)) {
                    Some(t) => Some(Pressed::Fire(t)),
                    None => had.then_some(Pressed::Cancelled),
                }
            }
            Event::PressLost { button: Button::Left } | Event::Focus(false) => self.cancel().then_some(Pressed::Cancelled),
            Event::Key(_) => self.escape(event).then_some(Pressed::Cancelled),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn press(x: f32, y: f32) -> Event { Event::Press { x, y, button: Button::Left, clicks: 1 } }
    pub fn release(x: f32, y: f32) -> Event { Event::Release { x, y, button: Button::Left } }
    fn at(x: f32, _y: f32) -> Option<u8> { if x < 10.0 { Some(1) } else if x < 20.0 { Some(2) } else { None } }

    #[test]
    fn press_and_release_on_the_same_button_acts_once() {
        let mut p = Press::new();
        assert_eq!(p.event(&press(5.0, 0.0), at), Some(Pressed::Armed(1)));
        assert!(p.is(&1));
        assert_eq!(p.event(&release(6.0, 0.0), at), Some(Pressed::Fire(1)));
        assert_eq!(p.event(&release(6.0, 0.0), at), None);
    }

    #[test]
    fn dragging_off_and_releasing_does_nothing() {
        let mut p = Press::new();
        p.event(&press(5.0, 0.0), at);
        assert_eq!(p.event(&release(15.0, 0.0), at), Some(Pressed::Cancelled));
        p.event(&press(5.0, 0.0), at);
        assert_eq!(p.event(&release(50.0, 0.0), at), Some(Pressed::Cancelled));
        assert_eq!(p.armed(), None);
    }

    #[test]
    fn escape_press_lost_and_focus_lost_cancel() {
        for ev in [Event::PressLost { button: Button::Left }, Event::Focus(false)] {
            let mut p = Press::new();
            p.event(&press(5.0, 0.0), at);
            assert_eq!(p.event(&ev, at), Some(Pressed::Cancelled));
            assert_eq!(p.event(&release(5.0, 0.0), at), None);
        }
        let mut p = Press::new();
        assert_eq!(p.event(&Event::PressLost { button: Button::Left }, at), None);
    }

    #[test]
    fn a_press_on_no_button_arms_nothing() {
        let mut p = Press::new();
        assert_eq!(p.event(&press(50.0, 0.0), at), None);
        assert_eq!(p.event(&release(5.0, 0.0), at), None);
    }
}
