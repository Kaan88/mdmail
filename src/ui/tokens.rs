//! The design tokens the pages draw with: sizes that `metrics.rs` does not carry (button and
//! field heights, radii, type sizes for titles and dialogs), the colours the pages add to the
//! palette, and the one file-type colour table. `tests::the_swept_pages_use_tokens` fails when a
//! swept page file draws with a raw colour, type size, corner radius or button height instead.
//! Sizes here are logical px, unscaled; a page that scales a size multiplies by `m.text_scale`.
use mdshared_ui::gfx::Rgb;
use mdshared_ui::theme::Palette;

/// The two button heights: the standard one and the compact one (toolbars, rows, segmented controls).
pub const BTN_H: f32 = 32.0;
pub const BTN_H_SMALL: f32 = 28.0;
/// A text field's height and a chip's.
pub const FIELD_H: f32 = 32.0;
pub const SEARCH_HIGHLIGHT_ALPHA: f32 = 0.20;

pub const CHIP_H: f32 = 18.0;
pub const CHIP_H_LARGE: f32 = 24.0;

pub const AI_CONNECTION_LIST_W: f32 = 256.0;
/// Room for the Form's API key field, its suffix buttons and their label.
pub const AI_CONNECTION_DETAILS_MIN_W: f32 = 450.0;
pub const AI_CONNECTION_ROW_H: f32 = 48.0;
pub const AI_PANE_GAP: f32 = 16.0;
pub const AI_ROW_INSET: f32 = 10.0;
pub const AI_ROW_GAP: f32 = 4.0;

/// Corner radii: a small chip or bar, a control or row (`Metrics::radius`), a card, a popup, a dialog.
pub const RADIUS_XS: f32 = 3.0;
pub const RADIUS_SM: f32 = 4.0;
pub const RADIUS: f32 = 5.0;
pub const RADIUS_CARD: f32 = 6.0;
pub const RADIUS_POPUP: f32 = 8.0;
pub const RADIUS_PILL: f32 = 14.0;
pub const RADIUS_TILE: f32 = 9.0;
pub const RADIUS_CHIP: f32 = 10.0;
pub const RADIUS_BAR: f32 = 1.5;
/// A two px rule, and the circle of a 34 px date disc.
pub const RADIUS_HAIR: f32 = 1.0;
pub const RADIUS_DOT: f32 = 3.5;
pub const RADIUS_DOT_LG: f32 = 5.5;
pub const RADIUS_TILE_LG: f32 = 13.0;
pub const RADIUS_TRACK: f32 = 2.0;
pub const RADIUS_ROUND_34: f32 = 17.0;

/// Type sizes. One page title, one dialog title.
pub const TEXT_PAGE_TITLE: f32 = 20.0;
pub const TEXT_DIALOG_TITLE: f32 = 17.0;
pub const TEXT_STAT: f32 = 24.0;
pub const TEXT_SECTION: f32 = 15.0;
pub const TEXT_HEAD: f32 = 14.0;
pub const TEXT_MENU: f32 = 13.5;
pub const TEXT: f32 = 13.0;
pub const TEXT_SECONDARY: f32 = 12.5;
pub const TEXT_SMALL: f32 = 12.0;
pub const TEXT_CAPTION: f32 = 11.5;
pub const TEXT_LABEL: f32 = 11.0;
pub const TEXT_LARGE_TITLE: f32 = 18.0;
pub const TEXT_TINY: f32 = 10.5;
/// The day number in the calendar header.
pub const TEXT_DATE_NUM: f32 = 22.0;
/// The initials in the contact editor's large avatar.
pub const TEXT_AVATAR_XL: f32 = 38.0;

/// White and the near-black that read on a coloured fill.
pub const INK_WHITE: Rgb = [255, 255, 255];
pub const INK_DARK: Rgb = [20, 20, 20];
/// The scrim colour behind a dialog.
pub const SCRIM: Rgb = [0, 0, 0];
/// A calendar without a colour, and the "accepted" green.
pub const CAL_DEFAULT: Rgb = [0x3b, 0x82, 0xf6];
pub const SUCCESS: Rgb = [0x2e, 0x8b, 0x57];
/// The starred / flagged mark.
pub const STAR: Rgb = [0xc2, 0x8a, 0x00];

/// The scrim's opacity behind a dialog, and behind a dialog opened over another.
pub fn scrim_alpha(dark: bool) -> f32 { if dark { 0.45 } else { 0.28 } }
pub fn scrim_nested_alpha(dark: bool) -> f32 { if dark { 0.35 } else { 0.2 } }

/// Error text: the palette's danger, lifted on dark.
pub fn danger_ink(pal: &Palette) -> Rgb { if pal.dark { [0xff, 0x99, 0xa4] } else { pal.danger } }
/// The fill of a warning note.
pub fn warn_fill(dark: bool) -> Rgb { if dark { [0x33, 0x2a, 0x1c] } else { [0xff, 0xf7, 0xe6] } }

/// The fill of an informational chip (the search filter chips).
pub fn info_fill(dark: bool) -> Rgb { if dark { [0x1b, 0x2a, 0x33] } else { [0xee, 0xf5, 0xfc] } }

/// The Admin charts' series colours (Bulwark's chart palette), per theme.
pub fn chart_series(dark: bool) -> [Rgb; 5] {
    if dark {
        [[0xdc, 0x7b, 0x53], [0x33, 0x8c, 0xed], [0x00, 0xa8, 0x88], [0x98, 0x87, 0xef], [0xd2, 0x8e, 0x05]]
    } else {
        [[0xaf, 0x55, 0x3b], [0x25, 0x7d, 0xe0], [0x00, 0xb8, 0x94], [0x6a, 0x4c, 0xe2], [0xf2, 0xa6, 0x00]]
    }
}

/// The kinds of file the app gives a colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind { Pdf, Sheet, Image, Archive, Video, Other }

/// The one file-type colour table (the mockups' `.fc-*`): the reader's attachment cards, the
/// composer's file tiles and the Files view's icons all read it.
pub fn file_colour(kind: FileKind) -> Rgb {
    match kind {
        FileKind::Pdf => [0xc4, 0x31, 0x4b],
        FileKind::Sheet => [0x49, 0x82, 0x05],
        FileKind::Image => [0x87, 0x64, 0xb8],
        FileKind::Archive => [0x98, 0x6f, 0x0b],
        FileKind::Video => [0xca, 0x50, 0x10],
        FileKind::Other => [0x0f, 0x6c, 0xbd],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// The swept page files, and the one allowed exception list: (file, text on the line).
    const SWEPT: &[&str] = &[
        "calendar_page.rs", "calendar_editor.rs", "cal_dialogs.rs", "calendar_dropdown.rs",
        "admin_page.rs",
        "files_page.rs",
        "contacts_page.rs", "contacts_page/editor.rs", "settings_page/ai_split.rs",
        "code_dialog.rs", "confirm.rs", "composer_dialog.rs",
        "list.rs", "folder_tree.rs", "reader_pane.rs", "thread_view.rs", "composer.rs", "composer_format.rs", "composer_rich.rs", "composer_spell.rs", "composer_writing.rs", "window.rs", "window/list_head.rs", "window/centre.rs", "window/dock.rs", "window/status.rs", "window/toasts.rs", "window/reading.rs", "window/composing.rs", "window/overlays.rs", "window/tips.rs", "window/winmenu.rs", "window/folder_menu.rs", "window/reader_actions.rs", "window/thread_web.rs", "window/textboxes.rs", "window/scheduled.rs", "window/undoing.rs", "window/searching.rs", "desk.rs", "body_menu.rs", "popup.rs", "empty.rs", "skeleton.rs", "kit/mod.rs", "kit/menu.rs", "kit/scroll.rs", "kit/specimen.rs",
    ];
    /// Justified exceptions: a colour that is data, not design (an event colour mixes, the
    /// toolkit takes a literal icon-button radius).
    const ALLOW: &[(&str, &str)] = &[];

    fn is_num(s: &str) -> bool {
        let s = s.trim();
        !s.is_empty() && s.chars().next().unwrap().is_ascii_digit() && s.chars().all(|c| c.is_ascii_digit() || c == '.')
    }

    /// The comma-separated arguments of the call that opens at `open` (a `(`), at depth one.
    fn args(line: &str, open: usize) -> Vec<String> {
        let (mut depth, mut cur, mut out) = (0i32, String::new(), Vec::new());
        for c in line[open..].chars() {
            match c {
                '(' | '[' | '{' => { depth += 1; if depth > 1 { cur.push(c); } }
                ')' | ']' | '}' => { depth -= 1; if depth == 0 { out.push(cur.trim().to_string()); return out; } cur.push(c); }
                ',' if depth == 1 => { out.push(cur.trim().to_string()); cur.clear(); }
                _ => cur.push(c),
            }
        }
        out.push(cur.trim().to_string());
        out
    }

    fn swept_lines() -> Vec<(String, usize, String)> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui");
        let mut v = Vec::new();
        for f in SWEPT {
            let src = std::fs::read_to_string(dir.join(f)).unwrap();
            let lines: Vec<&str> = src.lines().collect();
            // skip each `#[cfg(test)] mod x { .. }` (brace-matched) or `mod x;`, and keep scanning
            let (mut skip_depth, mut in_test) = (0i32, false);
            let mut test_next = false;
            for (i, l) in lines.iter().enumerate() {
                let code = l.split("//").next().unwrap_or("");
                if in_test {
                    skip_depth += code.matches('{').count() as i32 - code.matches('}').count() as i32;
                    if skip_depth <= 0 { in_test = false; }
                    continue;
                }
                if l.trim() == "#[cfg(test)]" { test_next = true; continue; }
                if test_next {
                    test_next = false;
                    let t = l.trim_start();
                    if t.starts_with("mod ") || t.starts_with("pub mod ") || t.starts_with("pub(super) mod ") {
                        if !code.contains('{') { continue; }
                        skip_depth = code.matches('{').count() as i32 - code.matches('}').count() as i32;
                        in_test = skip_depth > 0;
                        continue;
                    }
                }
                v.push((f.to_string(), i + 1, code.to_string()));
            }
        }
        v
    }

    fn colour_literal(code: &str) -> bool {
        let b = code.as_bytes();
        for (i, c) in code.char_indices() {
            if c != '[' || (i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_' || b[i - 1] == b']' || b[i - 1] == b')')) { continue; }
            if let Some(end) = code[i..].find(']') {
                let parts: Vec<&str> = code[i + 1..i + end].split(',').collect();
                if parts.len() == 3 && parts.iter().all(|p| { let p = p.trim(); p.starts_with("0x") || (!p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) }) { return true; }
            }
        }
        false
    }

    #[test]
    fn the_swept_pages_use_tokens() {
        let mut bad = Vec::new();
        for (f, n, code) in swept_lines() {
            let allowed = ALLOW.iter().any(|(af, t)| *af == f && code.contains(t));
            if allowed { continue; }
            if colour_literal(&code) { bad.push(format!("{f}:{n}: raw colour: {}", code.trim())); }
            for call in ["p.text(", "p.text_center(", "p.text_right(", "p.measure(", "p.paragraph(", "p.paragraph_height(", "Area::new("] {
                let mut from = 0;
                while let Some(at) = code[from..].find(call) {
                    let open = from + at + call.len() - 1;
                    let a = args(&code, open);
                    let size = if call == "Area::new(" { a.get(2) } else { a.get(1) };
                    if size.map_or(false, |s| is_num(s) || s.split('*').next().map_or(false, |x| is_num(x))) {
                        bad.push(format!("{f}:{n}: raw type size: {}", code.trim()));
                    }
                    from = open + 1;
                }
            }
            for call in ["p.rbox(", "p.frame(", "p.rbox_a(", "p.rframe("] {
                let mut from = 0;
                while let Some(at) = code[from..].find(call) {
                    let open = from + at + call.len() - 1;
                    let a = args(&code, open);
                    if a.get(1).map_or(false, |s| is_num(s)) { bad.push(format!("{f}:{n}: raw radius: {}", code.trim())); }
                    from = open + 1;
                }
            }
            // a button's rect: its height is one of the two tokens
            for name in ["save", "cancel", "ok", "okr", "cr", "br", "today", "retry", "copy", "button", "seg"] {
                if let Some(rest) = code.trim_start().strip_prefix(&format!("let {name} = Rect::new(")) {
                    let open = code.len() - rest.len() - 1;
                    let a = args(&code, open);
                    if !a.last().map_or(false, |h| h == "BTN_H" || h == "ICON_BTN" || h == "BTN_H_SMALL" || h == "tk::BTN_H" || h == "tk::BTN_H_SMALL") {
                        bad.push(format!("{f}:{n}: button height is not a token: {}", code.trim()));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "literals outside the tokens:\n{}", bad.join("\n"));
    }

    #[test]
    fn two_button_heights() {
        let heights = [BTN_H, BTN_H_SMALL];
        assert_eq!(heights, [32.0, 28.0]);
        // every `let <button> = Rect::new` in the swept pages ends in one of them (the lint above),
        // and the toolkit's own button text size is the body size
        assert!(BTN_H > BTN_H_SMALL && FIELD_H == BTN_H);
    }

    #[test]
    fn one_file_colour_table() {
        use FileKind::*;
        let all = [Pdf, Sheet, Image, Archive, Video, Other];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] { assert_ne!(file_colour(*a), file_colour(*b)); }
        }
        assert_eq!(file_colour(Image), [0x87, 0x64, 0xb8]);
    }
}
