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
/// cursor of the page's own (no system id) is the arrow: the toolkit shows only its own set.
pub fn cursor_for(system_id: u32) -> Cursor {
    match system_id {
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
        _ => Cursor::Default,           // IDC_ARROW, IDC_HELP, a page's own picture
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
