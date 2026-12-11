//! The arithmetic a page shown as a composition layer needs (Windows, `win_layer.rs`): the
//! pointer's point in the page, the buttons and keys held, the wheel's data, the cursor the page
//! asks for, and the page's own background as the shell posts it.
//! Nothing here calls the system, so it is tested on every system.
#![cfg_attr(not(windows), allow(dead_code))]

use mdshared_ui::cursor::Cursor;
use mdshared_ui::host::{Button, WHEEL_LINE};

/// A mouse button as WebView2's `SendMouseInput` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Btn { Left, Right, Middle, X1, X2 }

/// What one `SendMouseInput` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseKind { Move, Leave, Down(Btn), Double(Btn), Up(Btn), Wheel, HWheel }

pub fn btn(b: Button) -> Btn {
    match b {
        Button::Left => Btn::Left,
        Button::Right => Btn::Right,
        Button::Middle => Btn::Middle,
        Button::Back => Btn::X1,
        Button::Forward => Btn::X2,
    }
}

/// A press: the second press of a double click is the system's double click (Windows sends
/// `WM_LBUTTONDBLCLK` in place of the second `WM_LBUTTONDOWN`, and Chromium counts a third press
/// after it itself); the first and the third are plain presses.
pub fn press_kind(b: Button, clicks: u32) -> MouseKind {
    let b = btn(b);
    if clicks == 2 { MouseKind::Double(b) } else { MouseKind::Down(b) }
}

// The MK_ flags (`COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS`).
pub const MK_LBUTTON: u32 = 0x1;
pub const MK_RBUTTON: u32 = 0x2;
pub const MK_SHIFT: u32 = 0x4;
pub const MK_CONTROL: u32 = 0x8;
pub const MK_MBUTTON: u32 = 0x10;
pub const MK_XBUTTON1: u32 = 0x20;
pub const MK_XBUTTON2: u32 = 0x40;

/// The flag of a button held.
pub fn held_bit(b: Btn) -> u32 {
    match b {
        Btn::Left => MK_LBUTTON,
        Btn::Right => MK_RBUTTON,
        Btn::Middle => MK_MBUTTON,
        Btn::X1 => MK_XBUTTON1,
        Btn::X2 => MK_XBUTTON2,
    }
}

/// The keys of one event: the buttons held (after the event) and Ctrl and Shift.
pub fn keys(held: u32, ctrl: bool, shift: bool) -> u32 {
    held | if ctrl { MK_CONTROL } else { 0 } | if shift { MK_SHIFT } else { 0 }
}

/// The mouse data of a button event: which X button (`XBUTTON1` 1, `XBUTTON2` 2), else 0.
pub fn x_data(kind: MouseKind) -> u32 {
    match kind {
        MouseKind::Down(Btn::X1) | MouseKind::Up(Btn::X1) | MouseKind::Double(Btn::X1) => 1,
        MouseKind::Down(Btn::X2) | MouseKind::Up(Btn::X2) | MouseKind::Double(Btn::X2) => 2,
        _ => 0,
    }
}

/// The wheel's data for `v` logical px of the toolkit's wheel (a notch is `WHEEL_LINE` px):
/// `WHEEL_DELTA` (120) a notch, as the system gives a windowed page, so a page scrolls as far
/// a notch as it did as a child window. A signed value in the u32 the call takes.
pub fn wheel_data(v: f32) -> u32 {
    if !v.is_finite() { return 0; }
    ((v / WHEEL_LINE * 120.0).round().clamp(-32_000.0, 32_000.0) as i32) as u32
}

/// The toolkit's wheel (`dx` across, `dy` down, positive when the content should move right or
/// down) as the page's wheel events: (kind, data) for each axis that moved. A positive
/// `WM_MOUSEWHEEL` scrolls up (the content moves down), a positive `WM_MOUSEHWHEEL` scrolls right
/// (the content moves left).
pub fn wheel_events(dx: f32, dy: f32) -> Vec<(MouseKind, u32)> {
    let mut out = Vec::new();
    if dy != 0.0 && wheel_data(dy) != 0 { out.push((MouseKind::Wheel, wheel_data(dy))); }
    if dx != 0.0 && wheel_data(-dx) != 0 { out.push((MouseKind::HWheel, wheel_data(-dx))); }
    out
}

/// A point of the window (logical px) in the page: device px from the page's top-left corner
/// (`origin`, device px of the window), rounded as the painter rounds.
pub fn view_point(x: f32, y: f32, origin: (i32, i32), scale: f32) -> (i32, i32) {
    ((x * scale).round() as i32 - origin.0, (y * scale).round() as i32 - origin.1)
}

/// The cursor the page asks for (`SystemCursorId`, an `IDC_` number) as the toolkit's. A
/// cursor the toolkit has no name for is the arrow here (see [`named_cursor`]).
pub fn cursor_for(system_id: u32) -> Cursor { named_cursor(system_id).unwrap_or(Cursor::Default) }

/// The toolkit's cursor for a system cursor id, or none where it has no name for it (a page's
/// own picture, `cursor: url(...)`, which has no system id; IDC_HELP): that one is shown by
/// WebView2's own handle (`Cx::set_raw_cursor`, Windows).
pub fn named_cursor(system_id: u32) -> Option<Cursor> {
    Some(match system_id {
        32512 => Cursor::Default,       // IDC_ARROW
        32513 => Cursor::Text,          // IDC_IBEAM
        32649 => Cursor::Hand,          // IDC_HAND
        32514 => Cursor::Wait,          // IDC_WAIT
        32650 => Cursor::Progress,      // IDC_APPSTARTING
        32515 => Cursor::Crosshair,     // IDC_CROSS
        32644 => Cursor::ResizeEw,      // IDC_SIZEWE
        32645 => Cursor::ResizeNs,      // IDC_SIZENS
        32642 => Cursor::ResizeNwse,    // IDC_SIZENWSE
        32643 => Cursor::ResizeNesw,    // IDC_SIZENESW
        32646 => Cursor::Move,          // IDC_SIZEALL
        32648 => Cursor::NotAllowed,    // IDC_NO
        _ => return None,
    })
}

/// Where a page's mouse event is: at the event's point, or far outside every page (a press the
/// window lost: its button-up there completes no click, `Route` M2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum At { Here, Away }

/// A point far outside any page, device px from its corner: within the 16 bits a window
/// message's point has, beyond any screen.
pub const AWAY: (i32, i32) = (-30_000, -30_000);

/// One pointer event as the pages' router takes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PtrIn {
    Move,
    Press { button: Button, clicks: u32 },
    Release(Button),
    Wheel { dx: f32, dy: f32 },
    /// The pointer left the window (not the window's own leave as it enters a page).
    Leave,
    /// The window lost a held press (it lost the keyboard, a system menu took the mouse).
    PressLost(Button),
    /// The window lost the keyboard.
    FocusLost,
}

/// What the window does for one routed event, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PtrOut<P> {
    /// A mouse event to page `P`: its kind, data, where, and the page's buttons held after it.
    Send { page: P, kind: MouseKind, data: u32, at: At, held: u32 },
    /// The window sees the pointer leave (it went into a page, as into a child window).
    WindowLeave,
    /// The cursor is the page's.
    Cursor(P),
    /// The keyboard goes into the page (a press in it).
    Focus(P),
}

/// The pointer among the pages shown as layers: which page is under it, which page a held press
/// belongs to, and which buttons the window itself holds. Nothing here calls the system.
///
/// - A press in a page keeps the pointer there until every button is up (`held`).
/// - A press the window takes (no page under it, a popup or a dialog open) keeps the pointer
///   the window's until every one of its buttons is up (`win_buttons`): a scrollbar thumb, a
///   divider or a text selection dragged over a page goes on, and the page sees nothing (no
///   move, no wheel, no leave) until the drag ends.
/// - A held press the window lost ends in the page with a button-up far outside it, so it
///   completes no click (a link held while the user switched windows is not followed). So does
///   a held press released while a popup or a dialog is open (it opened over the press).
/// - The rest of a double click whose first press was the window's (it closed a popup over
///   the page) is dropped, release and all: no lone double click selects a word in the page.
/// - While a popup or a dialog is open, the wheel is the window's, a held press in a page or not
///   (an open menu owns the wheel anywhere: `ui::popup::Popups::owns`). Moves of a held press
///   still reach its page (a selection dragged on goes on under a popup that opened meanwhile).
#[derive(Debug)]
pub struct Route<P> {
    over: Option<P>,
    held: Option<P>,
    buttons: u32,
    win_buttons: u32,
    /// The last press was the window's (a press beside the pages, or one that closed a popup).
    window_pressed: bool,
    /// Buttons whose press was dropped (the second press of a double click whose first was the
    /// window's): their release is dropped too.
    dropped: u32,
}

impl<P> Default for Route<P> {
    fn default() -> Self { Self { over: None, held: None, buttons: 0, win_buttons: 0, window_pressed: false, dropped: 0 } }
}

impl<P: Copy + PartialEq> Route<P> {
    /// The page under the pointer (it got the last move).
    pub fn over(&self) -> Option<P> { self.over }
    /// The page a held press started in.
    pub fn held(&self) -> Option<P> { self.held }
    /// The page's buttons held.
    pub fn buttons(&self) -> u32 { self.buttons }
    /// The window's own buttons held (a drag that started outside the pages).
    pub fn win_buttons(&self) -> u32 { self.win_buttons }

    /// One event: `at` the page under its point where nothing of the window's lies over it,
    /// `popup` whether a popup or a dialog is open. True (with what to do) when the event is a
    /// page's and the window does nothing more with it.
    pub fn route(&mut self, ev: PtrIn, at: Option<P>, popup: bool) -> (bool, Vec<PtrOut<P>>) {
        let mut out = Vec::new();
        let send = |page: P, kind: MouseKind, at: At, held: u32| PtrOut::Send { page, kind, data: x_data(kind), at, held };
        let taken = match ev {
            PtrIn::Move => {
                if let Some(h) = self.held {
                    out.push(send(h, MouseKind::Move, At::Here, self.buttons));
                    out.push(PtrOut::Cursor(h));
                    true
                } else if self.win_buttons != 0 {
                    // a drag of the window's: the window's, wherever it goes
                    false
                } else {
                    let was = self.over;
                    if at != was {
                        if let Some(o) = was { out.push(send(o, MouseKind::Leave, At::Here, self.buttons)); }
                        self.over = at;
                        if was.is_none() && at.is_some() { out.push(PtrOut::WindowLeave); }
                    }
                    match at {
                        Some(a) => {
                            out.push(send(a, MouseKind::Move, At::Here, self.buttons));
                            out.push(PtrOut::Cursor(a));
                            true
                        }
                        None => false,
                    }
                }
            }
            PtrIn::Press { button, clicks } => {
                let kind = press_kind(button, clicks);
                let bit = held_bit(btn(button));
                // a button pressed again was let go of unseen (its release never came): the
                // window no longer holds it
                self.win_buttons &= !bit;
                self.dropped &= !bit;
                if let Some(h) = self.held {
                    self.buttons |= bit;
                    out.push(send(h, kind, At::Here, self.buttons));
                    true
                } else if popup || self.win_buttons != 0 {
                    // a press while a popup is open is the window's (it closes the popup), and
                    // so is another button during the window's own drag
                    self.win_buttons |= bit;
                    self.window_pressed = true;
                    false
                } else if let Some(a) = at {
                    if clicks >= 2 && self.window_pressed {
                        // the rest of a double click whose first press was the window's (it
                        // closed a popup over the page): not a lone double click in the page,
                        // which would select a word; dropped, and its release with it
                        self.dropped |= bit;
                        return (true, out);
                    }
                    self.window_pressed = false;
                    self.held = Some(a);
                    self.buttons |= bit;
                    out.push(send(a, kind, At::Here, self.buttons));
                    out.push(PtrOut::Focus(a));
                    true
                } else {
                    self.win_buttons |= bit;
                    self.window_pressed = true;
                    false
                }
            }
            PtrIn::Release(button) => {
                let bit = held_bit(btn(button));
                if self.dropped & bit != 0 {
                    self.dropped &= !bit;
                    true
                } else if self.win_buttons & bit != 0 {
                    self.win_buttons &= !bit;
                    false
                } else if let Some(h) = self.held {
                    if popup {
                        // a popup opened over the held press: called off, as a lost one (no
                        // click in the page under the popup)
                        self.call_off(h, button, &mut out);
                    } else {
                        self.buttons &= !bit;
                        out.push(send(h, MouseKind::Up(btn(button)), At::Here, self.buttons));
                        if self.buttons == 0 { self.held = None; }
                    }
                    true
                } else {
                    false
                }
            }
            PtrIn::Wheel { dx, dy } => {
                let to = match self.held {
                    _ if popup => None,
                    Some(h) => Some(h),
                    None if self.win_buttons != 0 => None,
                    None => at,
                };
                match to {
                    Some(p) => {
                        for (kind, data) in wheel_events(dx, dy) {
                            out.push(PtrOut::Send { page: p, kind, data, at: At::Here, held: self.buttons });
                        }
                        true
                    }
                    None => false,
                }
            }
            PtrIn::Leave => {
                if let Some(o) = self.over.take() { out.push(send(o, MouseKind::Leave, At::Here, self.buttons)); }
                false
            }
            PtrIn::PressLost(button) => {
                let bit = held_bit(btn(button));
                self.win_buttons &= !bit;
                self.dropped &= !bit;
                if let Some(h) = self.held { self.call_off(h, button, &mut out); }
                false
            }
            PtrIn::FocusLost => {
                // the host tells each lost press (`PressLost`); a drag of the window's ends here
                self.win_buttons = 0;
                self.dropped = 0;
                false
            }
        };
        (taken, out)
    }

    /// A held press of page `h` is called off: the button-up lands outside the page (no click).
    fn call_off(&mut self, h: P, button: Button, out: &mut Vec<PtrOut<P>>) {
        let kind = MouseKind::Up(btn(button));
        self.buttons &= !held_bit(btn(button));
        out.push(PtrOut::Send { page: h, kind, data: x_data(kind), at: At::Away, held: self.buttons });
        if self.buttons == 0 {
            self.held = None;
            // the page's pointer is gone too: the next move over it enters it again
            out.push(PtrOut::Send { page: h, kind: MouseKind::Leave, data: 0, at: At::Away, held: 0 });
            if self.over == Some(h) { self.over = None; }
        }
    }
}

/// A colour the shell posted with `ready:` (`#rrggbb`, `rgb(r, g, b)` or `rgba(r, g, b, 1)`):
/// None for anything else, a translucent colour included (then the colour mdmail chose stands).
pub fn css_rgb(s: &str) -> Option<[u8; 3]> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix('#') {
        if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) { return None; }
        let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
        return Some([byte(0)?, byte(2)?, byte(4)?]);
    }
    let inner = s.strip_prefix("rgba(").or_else(|| s.strip_prefix("rgb("))?.strip_suffix(')')?;
    let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
    if !(parts.len() == 3 || parts.len() == 4) { return None; }
    if parts.len() == 4 {
        let a: f32 = parts[3].parse().ok()?;
        if a < 1.0 { return None; }
    }
    let ch = |p: &str| p.parse::<f32>().ok().filter(|v| v.is_finite() && (0.0..=255.0).contains(v)).map(|v| v.round() as u8);
    Some([ch(parts[0])?, ch(parts[1])?, ch(parts[2])?])
}

/// `ready:` from the shell: the show and, when the shell said it, the page's own background
/// (`ready:5:rgb(1, 2, 3)`); an older `ready:5` has none.
pub fn parse_ready(spec: &str) -> Option<(u64, Option<[u8; 3]>)> {
    match spec.split_once(':') {
        Some((n, bg)) => Some((n.parse().ok()?, css_rgb(bg))),
        None => Some((spec.parse().ok()?, None)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_a_double_click_and_a_third_press() {
        assert_eq!(press_kind(Button::Left, 1), MouseKind::Down(Btn::Left));
        assert_eq!(press_kind(Button::Left, 2), MouseKind::Double(Btn::Left));
        assert_eq!(press_kind(Button::Left, 3), MouseKind::Down(Btn::Left));
        assert_eq!(press_kind(Button::Back, 1), MouseKind::Down(Btn::X1));
        assert_eq!(x_data(MouseKind::Up(Btn::X2)), 2);
        assert_eq!(x_data(MouseKind::Down(Btn::Left)), 0);
        assert_eq!(keys(MK_LBUTTON | MK_RBUTTON, true, false), 0x1 | 0x2 | 0x8);
        assert_eq!(keys(0, false, true), MK_SHIFT);
    }

    #[test]
    fn a_wheel_notch_is_the_systems_delta() {
        assert_eq!(wheel_data(WHEEL_LINE), 120);
        assert_eq!(wheel_data(-WHEEL_LINE) as i32, -120);
        assert_eq!(wheel_data(WHEEL_LINE / 2.0), 60);
        assert_eq!(wheel_data(f32::NAN), 0);
        // the toolkit's sign: positive dy moves the content down (scroll up): a positive wheel
        assert_eq!(wheel_events(0.0, WHEEL_LINE), vec![(MouseKind::Wheel, 120)]);
        // positive dx moves the content right (scroll left): a negative horizontal wheel
        assert_eq!(wheel_events(WHEEL_LINE, 0.0), vec![(MouseKind::HWheel, (-120i32) as u32)]);
        assert!(wheel_events(0.0, 0.0).is_empty());
        assert!(wheel_events(0.0, 0.1).is_empty(), "less than half a unit sends nothing");
    }

    #[test]
    fn a_point_in_the_page_is_device_px_from_its_corner() {
        assert_eq!(view_point(110.0, 60.0, (150, 75), 1.5), (15, 15));
        assert_eq!(view_point(100.0, 50.0, (100, 50), 1.0), (0, 0));
        // outside the page (a drag that left it): negative, as the system gives a captured mouse
        assert_eq!(view_point(90.0, 40.0, (100, 50), 1.0), (-10, -10));
    }

    #[test]
    fn the_pages_cursors() {
        assert_eq!(cursor_for(32513), Cursor::Text);
        assert_eq!(cursor_for(32649), Cursor::Hand);
        assert_eq!(cursor_for(32512), Cursor::Default);
        assert_eq!(cursor_for(0), Cursor::Default);
        // the arrow is named; a page's own picture (no system id) and help are shown by handle
        assert_eq!(named_cursor(32512), Some(Cursor::Default));
        assert_eq!(named_cursor(0), None);
        assert_eq!(named_cursor(32651), None);
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Pg { Reader, Card }

    fn press(b: Button) -> PtrIn { PtrIn::Press { button: b, clicks: 1 } }

    fn sends(out: &[PtrOut<Pg>]) -> Vec<(Pg, MouseKind, At)> {
        out.iter().filter_map(|o| match *o { PtrOut::Send { page, kind, at, .. } => Some((page, kind, at)), _ => None }).collect()
    }

    #[test]
    fn a_press_in_a_page_keeps_the_pointer_there_until_it_is_up() {
        let mut r = Route::default();
        let (t, out) = r.route(PtrIn::Move, Some(Pg::Reader), false);
        assert!(t);
        assert_eq!(out, vec![
            PtrOut::WindowLeave,
            PtrOut::Send { page: Pg::Reader, kind: MouseKind::Move, data: 0, at: At::Here, held: 0 },
            PtrOut::Cursor(Pg::Reader),
        ]);
        let (t, out) = r.route(press(Button::Left), Some(Pg::Reader), false);
        assert!(t);
        assert!(out.contains(&PtrOut::Focus(Pg::Reader)));
        assert_eq!(r.held(), Some(Pg::Reader));
        // dragged out of the page (a selection): still the page's
        let (t, out) = r.route(PtrIn::Move, None, false);
        assert!(t);
        assert_eq!(sends(&out), vec![(Pg::Reader, MouseKind::Move, At::Here)]);
        let (t, out) = r.route(PtrIn::Release(Button::Left), None, false);
        assert!(t);
        assert_eq!(sends(&out), vec![(Pg::Reader, MouseKind::Up(Btn::Left), At::Here)]);
        assert_eq!(r.held(), None);
    }

    /// M1: a scrollbar thumb, a divider or a text selection dragged from the window over a page.
    #[test]
    fn a_drag_of_the_windows_goes_on_over_a_page() {
        let mut r = Route::default();
        assert!(!r.route(PtrIn::Move, None, false).0);
        let (t, out) = r.route(press(Button::Left), None, false);
        assert!(!t && out.is_empty());
        assert_eq!(r.win_buttons(), MK_LBUTTON);
        // over the message: the window's, no leave, no move to the page, `over` untouched
        for _ in 0..3 {
            let (t, out) = r.route(PtrIn::Move, Some(Pg::Reader), false);
            assert!(!t, "the drag stays the window's");
            assert!(out.is_empty(), "{out:?}");
            assert_eq!(r.over(), None);
        }
        // over a card too, and the wheel during the drag
        assert!(!r.route(PtrIn::Move, Some(Pg::Card), false).0);
        assert!(!r.route(PtrIn::Wheel { dx: 0.0, dy: WHEEL_LINE }, Some(Pg::Card), false).0);
        // a second button during the drag is the window's as well
        assert!(!r.route(press(Button::Right), Some(Pg::Card), false).0);
        assert!(!r.route(PtrIn::Release(Button::Right), Some(Pg::Card), false).0);
        // released over the page: the window's release; the next move enters the page
        assert!(!r.route(PtrIn::Release(Button::Left), Some(Pg::Card), false).0);
        assert_eq!(r.win_buttons(), 0);
        let (t, out) = r.route(PtrIn::Move, Some(Pg::Card), false);
        assert!(t);
        assert_eq!(out[0], PtrOut::WindowLeave);
        assert_eq!(sends(&out), vec![(Pg::Card, MouseKind::Move, At::Here)]);
    }

    #[test]
    fn a_window_drag_that_was_over_a_page_leaves_it_alone() {
        // the pointer over the page, a popup open: the press is the window's (it closes it)
        let mut r = Route::default();
        r.route(PtrIn::Move, Some(Pg::Reader), false);
        assert!(!r.route(press(Button::Left), Some(Pg::Reader), true).0);
        // the drag goes on over the page and off it: nothing is sent, the page stays `over`
        let (t, out) = r.route(PtrIn::Move, None, false);
        assert!(!t && out.is_empty());
        assert_eq!(r.over(), Some(Pg::Reader));
        // the drag's end is lost (the window lost the keyboard): the window's buttons go
        let (t, out) = r.route(PtrIn::PressLost(Button::Left), None, false);
        assert!(!t && out.is_empty());
        assert_eq!(r.win_buttons(), 0);
        // a focus loss clears whatever the window held
        r.route(press(Button::Left), None, false);
        r.route(PtrIn::FocusLost, None, false);
        assert_eq!(r.win_buttons(), 0);
        // a release that never came: the same button pressed again over the page is the page's
        r.route(press(Button::Left), None, false);
        assert_eq!(r.win_buttons(), MK_LBUTTON);
        assert!(r.route(press(Button::Left), Some(Pg::Reader), false).0, "not stuck with the window");
        assert_eq!((r.win_buttons(), r.held()), (0, Some(Pg::Reader)));
    }

    /// M2: a press held on a link while the window loses the keyboard completes no click.
    #[test]
    fn a_lost_press_ends_outside_the_page() {
        let mut r = Route::default();
        r.route(PtrIn::Move, Some(Pg::Reader), false);
        r.route(press(Button::Left), Some(Pg::Reader), false);
        let (t, out) = r.route(PtrIn::PressLost(Button::Left), Some(Pg::Reader), false);
        assert!(!t);
        assert_eq!(sends(&out), vec![(Pg::Reader, MouseKind::Up(Btn::Left), At::Away), (Pg::Reader, MouseKind::Leave, At::Away)]);
        assert!(!sends(&out).iter().any(|s| s.2 == At::Here), "nothing at the link");
        assert_eq!((r.held(), r.buttons(), r.over()), (None, 0, None));
        // the next move over the page enters it again
        let (t, out) = r.route(PtrIn::Move, Some(Pg::Reader), false);
        assert!(t);
        assert!(out.contains(&PtrOut::WindowLeave));
        // two buttons held: each lost one ends away, the page keeps the pointer until the last
        r.route(press(Button::Left), Some(Pg::Reader), false);
        r.route(press(Button::Right), Some(Pg::Reader), false);
        let (_, out) = r.route(PtrIn::PressLost(Button::Left), None, false);
        assert_eq!(sends(&out), vec![(Pg::Reader, MouseKind::Up(Btn::Left), At::Away)]);
        assert_eq!(r.held(), Some(Pg::Reader));
        let (_, out) = r.route(PtrIn::PressLost(Button::Right), None, false);
        assert_eq!(sends(&out).first(), Some(&(Pg::Reader, MouseKind::Up(Btn::Right), At::Away)));
        assert_eq!(r.held(), None);
    }

    /// A double click whose first press closed a popup over the page: the second press is not a
    /// lone double click in the page (no word selected), and its release goes nowhere.
    #[test]
    fn a_double_click_begun_on_a_popup_does_not_reach_the_page() {
        let mut r = Route::default();
        // the first press closes the menu over the page: the window's
        assert!(!r.route(press(Button::Left), Some(Pg::Reader), true).0);
        assert!(!r.route(PtrIn::Release(Button::Left), Some(Pg::Reader), false).0);
        // the second, the menu gone: dropped, with its release
        let (t, out) = r.route(PtrIn::Press { button: Button::Left, clicks: 2 }, Some(Pg::Reader), false);
        assert!(t && out.is_empty(), "{out:?}");
        assert_eq!(r.held(), None);
        let (t, out) = r.route(PtrIn::Release(Button::Left), Some(Pg::Reader), false);
        assert!(t && out.is_empty());
        // a third press of the same run is dropped too; the next fresh click is the page's
        assert!(r.route(PtrIn::Press { button: Button::Left, clicks: 3 }, Some(Pg::Reader), false).1.is_empty());
        r.route(PtrIn::Release(Button::Left), Some(Pg::Reader), false);
        let (t, out) = r.route(press(Button::Left), Some(Pg::Reader), false);
        assert!(t);
        assert_eq!(sends(&out), vec![(Pg::Reader, MouseKind::Down(Btn::Left), At::Here)]);
        r.route(PtrIn::Release(Button::Left), Some(Pg::Reader), false);
        // a double click wholly in the page is one
        let (_, out) = r.route(PtrIn::Press { button: Button::Left, clicks: 2 }, Some(Pg::Reader), false);
        assert_eq!(sends(&out), vec![(Pg::Reader, MouseKind::Double(Btn::Left), At::Here)]);
    }

    /// M5: an open menu owns the wheel anywhere, the page beside it included.
    #[test]
    fn the_wheel_beside_an_open_menu_is_the_menus() {
        let mut r = Route::default();
        r.route(PtrIn::Move, Some(Pg::Reader), false);
        assert!(!r.route(PtrIn::Wheel { dx: 0.0, dy: WHEEL_LINE }, Some(Pg::Reader), true).0);
        let (t, out) = r.route(PtrIn::Wheel { dx: 0.0, dy: WHEEL_LINE }, Some(Pg::Reader), false);
        assert!(t);
        assert_eq!(sends(&out), vec![(Pg::Reader, MouseKind::Wheel, At::Here)]);
        // a press in the page holds it: the wheel goes there whatever is under the pointer
        r.route(press(Button::Left), Some(Pg::Reader), false);
        assert!(r.route(PtrIn::Wheel { dx: 0.0, dy: WHEEL_LINE }, None, false).0);
    }

    /// A popup that opens while a press in a page is held: the wheel is the popup's, and the
    /// release completes no click in the page under it.
    #[test]
    fn a_popup_over_a_held_press_takes_the_wheel_and_calls_the_press_off() {
        let mut r = Route::default();
        r.route(PtrIn::Move, Some(Pg::Reader), false);
        r.route(press(Button::Left), Some(Pg::Reader), false);
        // the popup opens: the wheel is the window's, a move still the page's
        let (t, out) = r.route(PtrIn::Wheel { dx: 0.0, dy: WHEEL_LINE }, Some(Pg::Reader), true);
        assert!(!t && out.is_empty(), "{out:?}");
        let (t, out) = r.route(PtrIn::Move, None, true);
        assert!(t);
        assert_eq!(sends(&out), vec![(Pg::Reader, MouseKind::Move, At::Here)]);
        // the release: away from the page, nothing at the link
        let (t, out) = r.route(PtrIn::Release(Button::Left), Some(Pg::Reader), true);
        assert!(t);
        assert_eq!(sends(&out), vec![(Pg::Reader, MouseKind::Up(Btn::Left), At::Away), (Pg::Reader, MouseKind::Leave, At::Away)]);
        assert_eq!((r.held(), r.buttons(), r.over()), (None, 0, None));
        // the popup gone, a whole click in the page is one again
        r.route(press(Button::Left), Some(Pg::Reader), false);
        let (_, out) = r.route(PtrIn::Release(Button::Left), Some(Pg::Reader), false);
        assert_eq!(sends(&out), vec![(Pg::Reader, MouseKind::Up(Btn::Left), At::Here)]);
    }

    #[test]
    fn leaving_the_window_leaves_the_page() {
        let mut r = Route::default();
        r.route(PtrIn::Move, Some(Pg::Card), false);
        let (t, out) = r.route(PtrIn::Leave, None, false);
        assert!(!t);
        assert_eq!(sends(&out), vec![(Pg::Card, MouseKind::Leave, At::Here)]);
        assert_eq!(r.over(), None);
        // from one page to another: the first hears it left, the window sees no leave
        r.route(PtrIn::Move, Some(Pg::Card), false);
        let (_, out) = r.route(PtrIn::Move, Some(Pg::Reader), false);
        assert!(!out.contains(&PtrOut::WindowLeave));
        assert_eq!(sends(&out), vec![(Pg::Card, MouseKind::Leave, At::Here), (Pg::Reader, MouseKind::Move, At::Here)]);
    }

    #[test]
    fn the_page_background_the_shell_posts() {
        assert_eq!(css_rgb("rgb(32, 32, 32)"), Some([32, 32, 32]));
        assert_eq!(css_rgb("rgba(251, 251, 251, 1)"), Some([251, 251, 251]));
        assert_eq!(css_rgb("rgba(0, 0, 0, 0)"), None);
        assert_eq!(css_rgb("rgba(0, 0, 0, 0.5)"), None);
        assert_eq!(css_rgb("#1E1e1e"), Some([0x1e, 0x1e, 0x1e]));
        assert_eq!(css_rgb("transparent"), None);
        assert_eq!(css_rgb("rgb(300, 0, 0)"), None);
        assert_eq!(css_rgb("color(srgb 1 0 0)"), None);
        assert_eq!(parse_ready("7"), Some((7, None)));
        assert_eq!(parse_ready("7:rgb(1, 2, 3)"), Some((7, Some([1, 2, 3]))));
        assert_eq!(parse_ready("7:rgba(1, 2, 3, 0)"), Some((7, None)));
        assert_eq!(parse_ready("x:rgb(1, 2, 3)"), None);
    }
}
