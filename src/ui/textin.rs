//! The pointer's editing of the single-line fields a page owns (the calendar editor, the task
//! field and panel, the RSVP note, the Files name, the shortcuts filter): a click puts the caret
//! where it lands, Shift+click extends the selection, a double click selects a word and a triple
//! click everything, a drag selects and scrolls the text past the box's ends, and a right click
//! opens Undo, Redo, Cut, Copy, Paste and Select all (`FieldInput::draw_menu`, with the toolkit's shadow). It is the toolkit's
//! `textfield::FieldInput` beside each field; this module routes a page's events to them.
//!
//! The page keeps its keys (its Enter, Tab, Escape, suggestion lists and digit filters) and decides
//! which field a press focuses: its own press runs first, and then [`after_press`] gives the press
//! to the field it focused, so the caret goes where the pointer is. [`before`] comes before the
//! page's own handling of every event: an open edit menu takes everything, a drag in a field takes
//! the moves, and Shift+F10 opens the menu at the caret. [`timer`] passes on the inputs' timers
//! (each input has a name of its own: [`input`]), [`draw_menus`] draws their menus last.
//!
//! The fields the window routes in full (search, its panel, the composer, sign-in, the contacts
//! page, the settings search) keep their `FramedField::on_event`; they take their inputs from
//! [`input`] too, so no two inputs share a timer (the first input asked would take another's
//! edge scroll).

use std::collections::HashSet;
use std::sync::Mutex;

use mdshared_ui::controls::field::FramedField;
use mdshared_ui::gfx::{Painter, Rect};
use mdshared_ui::host::{Button, Cx, Event};
use mdshared_ui::keys::KeyName;
use mdshared_ui::textfield::{FieldInput, FieldOutcome, TextField};
use mdshared_ui::theme::Palette;
use mdshared_ui::tokenfield::{self, TokenField};

/// Ctrl+Z, Ctrl+Shift+Z or Ctrl+Y that `f` has nothing to undo or redo for (no history yet, or
/// undo off): not the field's. A one-line field with undo (K-undo) would take it and do nothing,
/// so the window's own Ctrl+Z (a held send) never saw it: such a key goes on past the field.
pub fn idle_undo_key(f: &TextField, name: &KeyName, mods: mdshared_ui::keys::Mods) -> bool {
    if !mods.ctrl || mods.alt { return false; }
    match name {
        KeyName::Char('z') if mods.shift => !f.can_redo(),
        KeyName::Char('z') => !f.can_undo(),
        KeyName::Char('y') if !mods.shift => !f.can_redo(),
        _ => false,
    }
}

/// [`idle_undo_key`] of a host event (a key press).
pub fn idle_undo_event(f: &TextField, event: &Event) -> bool {
    matches!(event, Event::Key(k) if k.name.as_ref().is_some_and(|n| idle_undo_key(f, n, k.mods)))
}

/// The routes of a one-line framed field that leave an idle undo key ([`idle_undo_key`]) to the
/// page and the window: `FramedField::on_event` and `FramedField::key` otherwise.
pub trait UndoPass {
    fn on_event_pass<M: 'static>(&mut self, cx: &mut Cx<'_, M>, input: &mut FieldInput, r: Rect, focused: bool, event: &Event) -> FieldOutcome;
    fn key_pass(&mut self, name: &KeyName, mods: mdshared_ui::keys::Mods, typed: Option<&str>) -> mdshared_ui::controls::field::Outcome;
}

impl UndoPass for FramedField {
    fn on_event_pass<M: 'static>(&mut self, cx: &mut Cx<'_, M>, input: &mut FieldInput, r: Rect, focused: bool, event: &Event) -> FieldOutcome {
        if focused && !input.menu_open() && idle_undo_event(self.field(), event) { return FieldOutcome::Unused; }
        self.on_event(cx, input, r, focused, event)
    }

    fn key_pass(&mut self, name: &KeyName, mods: mdshared_ui::keys::Mods, typed: Option<&str>) -> mdshared_ui::controls::field::Outcome {
        if idle_undo_key(self.field(), name, mods) { return mdshared_ui::controls::field::Outcome::Unused; }
        self.key(name, mods, typed, true, false)
    }
}

/// A field's input: the rounded menu at the menu shadow (`elevation::menu_look`) and a host timer
/// of its own, `name` (see [`timer_name`] for names made at run time).
pub fn input(name: &'static str) -> FieldInput {
    FieldInput::new().undo_rows(true).menu_look(super::elevation::menu_look()).timer_name(name)
}

/// A timer name made at run time (the contacts editor's rows), kept for the life of the process:
/// each distinct name is stored once.
pub fn timer_name(name: &str) -> &'static str {
    static NAMES: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    let set = names.get_or_insert_with(HashSet::new);
    if let Some(n) = set.get(name) { return n; }
    let n: &'static str = Box::leak(name.to_string().into_boxed_str());
    set.insert(n);
    n
}

/// One field as last drawn.
pub enum Field<'a> {
    /// A framed field (its clear button is the frame's).
    Framed(&'a mut FramedField),
    /// A token field (the calendar's guests) and its layout: only presses on its text are the
    /// input's; a token and its remove button stay the page's.
    Token(&'a mut TokenField, tokenfield::Layout),
    /// A bare text field drawn in `text` (the shortcuts filter): the frame is the slot's `r`.
    Bare(&'a mut TextField, mdshared_ui::textfield::FieldHit),
}

/// A field, its input and its frame as last drawn, under the page's name for it.
pub struct Slot<'a, K> {
    pub key: K,
    pub field: Field<'a>,
    pub input: &'a mut FieldInput,
    pub r: Rect,
}

/// The single-line fields of a page.
pub trait Fields {
    type Key: Copy + PartialEq;
    /// The field a press at `x`, `y` lands on now: none while a popup of the page's covers it.
    fn text_at(&self, x: f32, y: f32) -> Option<Self::Key>;
    /// The field that has the page's keyboard.
    fn text_focus(&self) -> Option<Self::Key>;
    /// The fields shown, each with its input and rectangle as last drawn.
    fn text_slots(&mut self) -> Vec<Slot<'_, Self::Key>>;
    /// Field `k`'s text was changed by its input (the menu's Cut or Paste, the clear button).
    fn text_edited(&mut self, k: Self::Key);
    /// One of the fields has its edit menu open (it has the pointer: `popup::Popups::field_menu`).
    fn text_menu_open(&self) -> bool;
}

/// Whether the event is the pointer's or the window's own (what every input hears).
fn pointer_event(event: &Event) -> bool {
    matches!(event, Event::PointerMove { .. } | Event::Release { .. } | Event::Wheel { .. } | Event::Focus(false) | Event::PressLost { .. } | Event::Scale(_))
}

fn shift_f10(event: &Event) -> bool {
    matches!(event, Event::Key(k) if k.name == Some(KeyName::F(10)) && k.mods.shift && !k.mods.ctrl && !k.mods.alt)
}

/// The input of one slot hears `event`.
fn give<M: 'static, K>(cx: &mut Cx<'_, M>, s: &mut Slot<'_, K>, focused: bool, event: &Event) -> FieldOutcome {
    let scale = cx.scale();
    match &mut s.field {
        Field::Framed(f) => f.on_event(cx, s.input, s.r, focused, event),
        Field::Token(tf, lay) => {
            // a press on a token or its remove button is the page's: the input hears it as one elsewhere
            let off_text = match *event {
                Event::Press { x, y, button: Button::Left, .. } => !s.input.menu_open() && lay.hit(tf, s.r, x, y) != tokenfield::Hit::Text,
                _ => false,
            };
            let area = if off_text { tokenfield::Layout::default().input_area(Rect::default(), scale) } else { lay.input_area(s.r, scale) };
            s.input.on_event(cx, tf.field_mut(), area, focused, event)
        }
        Field::Bare(f, hit) => {
            let area = mdshared_ui::textfield::FieldArea::new(s.r, mdshared_ui::textfield::FieldHit { scale, ..*hit });
            s.input.on_event(cx, f, area, focused, event)
        }
    }
}

/// Before the page's own handling of `event`: an open edit menu takes every event, a drag in a
/// field takes the moves, and Shift+F10 opens the focused field's menu. True when the event was
/// a field's and goes no further. A left release is never taken here, so the page still ends
/// its own press. `keyed`: the page has the window's keyboard.
pub fn before<M: 'static, F: Fields + ?Sized>(cx: &mut Cx<'_, M>, page: &mut F, keyed: bool, event: &Event) -> bool {
    let focus = page.text_focus();
    let mut edited = None;
    let mut taken = false;
    {
        let mut slots = page.text_slots();
        if let Some(s) = slots.iter_mut().find(|s| s.input.menu_open()) {
            let on = keyed && focus == Some(s.key);
            let o = give(cx, s, on, event);
            if o == FieldOutcome::Edited { edited = Some(s.key); }
            taken = o.taken();
        } else if pointer_event(event) {
            for s in slots.iter_mut() {
                let on = keyed && focus == Some(s.key);
                let o = give(cx, s, on, event);
                if o == FieldOutcome::Edited { edited = Some(s.key); }
                if o.taken() { taken = true; break; }
            }
        } else if keyed && shift_f10(event) {
            if let Some(s) = slots.iter_mut().find(|s| Some(s.key) == focus) {
                taken = give(cx, s, true, event).taken();
            }
        }
    }
    if let Some(k) = edited { page.text_edited(k); }
    if taken { super::caret::restart(); }
    taken && !matches!(event, Event::Release { .. })
}

/// After the page's own press: when it left the keyboard on the field the press landed on
/// (`at`, [`Fields::text_at`] before the press), that field's input places the caret, counts the
/// click or opens its menu (a right press). Every other field hears the press as one elsewhere,
/// which ends its drag and its run of clicks.
pub fn after_press<M: 'static, F: Fields + ?Sized>(cx: &mut Cx<'_, M>, page: &mut F, at: Option<F::Key>, keyed: bool, event: &Event) -> FieldOutcome {
    if !matches!(event, Event::Press { .. }) { return FieldOutcome::Unused; }
    let target = at.filter(|k| page.text_focus() == Some(*k));
    let mut out = FieldOutcome::Unused;
    let mut edited = None;
    {
        let mut slots = page.text_slots();
        for s in slots.iter_mut() {
            let mine = Some(s.key) == target;
            if !mine && matches!(event, Event::Press { button: Button::Left | Button::Right, x, y, .. } if s.r.contains(*x, *y)) {
                // a press inside a field the page did not focus (one under a popup): not its
                continue;
            }
            let o = give(cx, s, mine && keyed, event);
            if mine {
                if o == FieldOutcome::Edited { edited = Some(s.key); }
                out = o;
            }
        }
    }
    if let Some(k) = edited { page.text_edited(k); }
    out
}

/// A host timer: true when it was one of the page's inputs'.
pub fn timer<M: 'static, F: Fields + ?Sized>(cx: &mut Cx<'_, M>, page: &mut F, name: &str) -> bool {
    let scale = cx.scale();
    for s in page.text_slots() {
        if s.input.timer() != name { continue; }
        let o = match s.field {
            Field::Framed(f) => f.on_timer(cx, s.input, s.r, name),
            Field::Token(tf, lay) => s.input.on_timer(cx, tf.field_mut(), lay.input_area(s.r, scale), name),
            Field::Bare(f, hit) => s.input.on_timer(cx, f, mdshared_ui::textfield::FieldArea::new(s.r, mdshared_ui::textfield::FieldHit { scale, ..hit }), name),
        };
        if o.taken() { return true; }
    }
    false
}

/// Draws the open edit menus of the page's fields, over everything (after the page and its popups).
pub fn draw_menus<F: Fields + ?Sized>(page: &mut F, p: &mut Painter, pal: &Palette, window: Rect) {
    for s in page.text_slots() { s.input.draw_menu(p, pal, window); }
}

/// The pointer's cursor at `x`, `y`: the I-beam over a field a press would edit and all through a
/// field's drag, the arrow over an open edit menu, `None` elsewhere (the caller's choice).
pub fn cursor<F: Fields + ?Sized>(page: &mut F, x: f32, y: f32) -> Option<mdshared_ui::cursor::Cursor> {
    use mdshared_ui::cursor::Cursor;
    let over = page.text_at(x, y).is_some();
    let slots = page.text_slots();
    if slots.iter().any(|s| s.input.menu_open()) { return Some(Cursor::Default); }
    (over || slots.iter().any(|s| s.input.is_dragging())).then_some(Cursor::Text)
}

/// Where an input method's candidate window goes for a one-line framed field drawn in `r`: its
/// text rectangle (as the search, the composer and sign-in report it). None for a field not drawn
/// yet or a secret: an input method must not see (or keep) a password.
pub fn framed_ime(f: &FramedField, r: Rect) -> Option<Rect> {
    (r.w > 0.0 && r.h > 0.0 && !f.field().is_secret()).then(|| f.text_rect(r))
}

thread_local! {
    /// The last caret `area_ime` measured, with the area it was in: the sync after a frame has no
    /// Gfx to measure with, and keeps that caret rather than falling back to the whole box.
    static AREA_CARET: std::cell::Cell<Option<(Rect, Rect)>> = const { std::cell::Cell::new(None) };
}

/// The caret of a text area drawn in `area`, measured with the window's own Gfx. Without one (the
/// sync at the end of a frame) the caret last measured in the same area, else the area's text
/// rectangle. None for an area not drawn yet.
pub fn area_ime<M: 'static>(cx: &mut Cx<'_, M>, ta: &mut mdshared_ui::textarea::TextArea, area: mdshared_ui::textarea::Area) -> Option<Rect> {
    if area.rect.w <= 0.0 || area.rect.h <= 0.0 { return None; }
    if let Some(c) = cx.gfx().and_then(|g| ta.caret_rect(g, area)) {
        AREA_CARET.with(|l| l.set(Some((area.rect, c))));
        return Some(c);
    }
    Some(AREA_CARET.with(|l| l.get()).filter(|(a, _)| *a == area.rect).map_or(area.rect, |(_, c)| c))
}

/// The input method's rectangle for the page's field with the keyboard ([`Fields::text_focus`]):
/// None when no field has it, it is not drawn, or it is a secret. Every page that routes its
/// boxes through this module reports its caret through this one rule (I4).
pub fn ime_rect<F: Fields + ?Sized>(page: &mut F, scale: f32) -> Option<Rect> {
    let k = page.text_focus()?;
    let slots = page.text_slots();
    let s = slots.iter().find(|s| s.key == k)?;
    if s.r.w <= 0.0 || s.r.h <= 0.0 { return None; }
    match &s.field {
        Field::Framed(f) => framed_ime(f, s.r),
        Field::Token(tf, lay) => (!tf.field().is_secret()).then(|| lay.input_area(s.r, scale).text().area),
        Field::Bare(f, hit) => (!f.is_secret()).then(|| if hit.area.w > 0.0 { hit.area } else { s.r }),
    }
}

/// Ends every drag and closes every menu (the page is left): true when a menu closed.
pub fn cancel_inputs<F: Fields + ?Sized>(page: &mut F) -> bool {
    let mut any = false;
    for s in page.text_slots() { any |= s.input.cancel(); }
    any
}

/// [`cancel_inputs`], and the inputs' host timers are cancelled (a drag's edge scroll, a menu's
/// submenu delay): the page's view is no longer shown.
pub fn cancel<M: 'static, F: Fields + ?Sized>(cx: &mut Cx<'_, M>, page: &mut F) -> bool {
    let mut any = false;
    for s in page.text_slots() {
        any |= s.input.cancel();
        let _ = cx.cancel_timer(s.input.timer());
    }
    any
}

/// A text area's drag and menu end and its timer is cancelled (its view is no longer shown).
pub fn cancel_area<M: 'static>(cx: &mut Cx<'_, M>, ta: &mut mdshared_ui::textarea::TextArea) -> bool {
    let _ = cx.cancel_timer(ta.timer());
    ta.cancel()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every one-line field the app makes undoes and redoes (Ctrl+Z, Ctrl+Y): a `FramedField::new()`,
    /// `FramedField::default()` or `TextField::new()` in the sources turns undo on in the statement
    /// that makes it (`.with_undo()` or `.set_undo(true)` before the statement ends), or, when that
    /// statement binds it (`let f = TextField::new();`), in the very next one (`f.set_undo(true);`).
    /// Comments and string literals do not count. A line that says `// no undo:` with why is let
    /// through. Secret fields record nothing anyway (the toolkit's rule), so they need no exception.
    #[test]
    fn every_one_line_field_has_undo() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() { walk(&p, out); } else if p.extension().is_some_and(|x| x == "rs") { out.push(p); }
            }
        }
        let mut files = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let mut missing = Vec::new();
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            let code = code_only(&text);
            let lines: Vec<&str> = text.lines().collect();
            for made in ["FramedField::new()", "FramedField::default()", "TextField::new()"] {
                let mut from = 0;
                while let Some(at) = code[from..].find(made).map(|i| i + from) {
                    from = at + made.len();
                    // a path that only ends in the name (`my::TextField::new()` is still one; `XTextField` is not)
                    if code[..at].chars().last().is_some_and(|c| c.is_alphanumeric() || c == '_') { continue; }
                    let line = code[..at].matches('\n').count();
                    if lines.get(line).is_some_and(|l| l.contains("// no undo:")) { continue; }
                    if !field_has_undo(&code, at) { missing.push(format!("{}:{}", f.strip_prefix(env!("CARGO_MANIFEST_DIR")).unwrap_or(&f).display(), line + 1)); }
                }
            }
        }
        assert!(missing.is_empty(), "one-line fields without undo: {missing:?}");
    }

    /// `text` with comments and the insides of string and char literals blanked (newlines kept, so
    /// offsets and line numbers stay).
    fn code_only(text: &str) -> String {
        let b: Vec<char> = text.chars().collect();
        let mut out = String::with_capacity(text.len());
        let mut i = 0;
        let blank = |c: char| if c == '\n' { '\n' } else { ' ' };
        while i < b.len() {
            let c = b[i];
            if c == '/' && b.get(i + 1) == Some(&'/') {
                while i < b.len() && b[i] != '\n' { out.push(' '); i += 1; }
            } else if c == '/' && b.get(i + 1) == Some(&'*') {
                let mut depth = 0;
                while i < b.len() {
                    if b[i] == '/' && b.get(i + 1) == Some(&'*') { depth += 1; out.push_str("  "); i += 2; continue; }
                    if b[i] == '*' && b.get(i + 1) == Some(&'/') { depth -= 1; out.push_str("  "); i += 2; if depth == 0 { break } continue; }
                    out.push(blank(b[i])); i += 1;
                }
            } else if c == 'r' && (b.get(i + 1) == Some(&'#') || b.get(i + 1) == Some(&'"')) && !(i > 0 && (b[i - 1].is_alphanumeric() || b[i - 1] == '_')) {
                // a raw string: r"..", r#".."#, r##".."##
                let mut j = i + 1;
                let mut hashes = 0;
                while b.get(j) == Some(&'#') { hashes += 1; j += 1; }
                if b.get(j) != Some(&'"') { out.push(c); i += 1; continue; }
                for _ in i..=j { out.push(' '); }
                i = j + 1;
                while i < b.len() {
                    if b[i] == '"' && (0..hashes).all(|k| b.get(i + 1 + k) == Some(&'#')) { for _ in 0..=hashes { out.push(' '); } i += 1 + hashes; break; }
                    out.push(blank(b[i])); i += 1;
                }
            } else if c == '"' {
                out.push(' '); i += 1;
                while i < b.len() && b[i] != '"' { if b[i] == '\\' { out.push(' '); i += 1; } if i < b.len() { out.push(blank(b[i])); i += 1; } }
                out.push(' '); i += 1;
            } else if c == '\'' && (b.get(i + 2) == Some(&'\'') || (b.get(i + 1) == Some(&'\\') && b[i + 2..].iter().take(10).any(|x| *x == '\''))) {
                // a char literal ('"', '\'', '\u{1f}'); a lifetime ('a) stays
                out.push(' '); i += 1;
                while i < b.len() && b[i] != '\'' { if b[i] == '\\' { out.push(' '); i += 1; } if i < b.len() { out.push(' '); i += 1; } }
                out.push(' '); i += 1;
            } else { out.push(c); i += 1; }
        }
        out
    }

    /// Whether the field made at `at` in `code` (`code_only`) turns undo on in its own statement,
    /// or (bound by `let`) in the next one.
    fn field_has_undo(code: &str, at: usize) -> bool {
        let b = code.as_bytes();
        let (mut depth, mut end) = (0i32, at);
        while end < b.len() {
            match b[end] {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => { if depth == 0 { break } depth -= 1; }
                b';' | b',' if depth == 0 => break,
                _ => {}
            }
            end += 1;
        }
        let stmt = &code[at..end];
        if stmt.contains(".with_undo()") || stmt.contains(".set_undo(true)") { return true; }
        // `let [mut] name = ...::new();` then `name.set_undo(true);`
        if b.get(end) != Some(&b';') { return false; }
        // a path before the type (`mdshared_ui::textfield::TextField::new()`) is part of the call
        let before = code[..at].trim_end_matches(|c: char| c.is_alphanumeric() || c == '_' || c == ':').trim_end();
        let Some(lhs) = before.strip_suffix('=') else { return false };
        let lhs = lhs.trim_end();
        let name: String = lhs.chars().rev().take_while(|c| c.is_alphanumeric() || *c == '_').collect::<Vec<_>>().into_iter().rev().collect();
        let head = lhs[..lhs.len() - name.len()].trim_end();
        if name.is_empty() || !(head.ends_with("let") || head.ends_with("let mut")) { return false; }
        code[end + 1..].trim_start().starts_with(&format!("{name}.set_undo(true);"))
    }

    /// The guard reads statements, not lines: undo turned on after the statement ends, in a
    /// comment or in a string does not count, `FramedField::default()` counts.
    #[test]
    fn the_undo_guard_reads_whole_statements() {
        let has = |src: &str| { let c = code_only(src); let at = c.find("Field::").map(|i| c[..i].rfind(|ch: char| !(ch.is_alphanumeric() || ch == '_')).map_or(0, |j| j + 1)).unwrap(); field_has_undo(&c, at) };
        assert!(has("let f = FramedField::new().with_undo().with_placeholder(\"x\");"));
        assert!(has("let f = FramedField::new()\n    .with_placeholder(\"x\")\n    .with_undo();"));
        assert!(has("let mut f = TextField::new(); f.set_undo(true);"));
        assert!(has("Sheet { filter: { let mut f = TextField::new(); f.set_undo(true); f }, x: 1 }"));
        assert!(!has("let f = FramedField::new(); let g = 1; f.set_undo(true);"), "not the next statement");
        assert!(!has("let f = FramedField::new(); // .with_undo()"), "a comment");
        assert!(!has("let f = FramedField::new().with_placeholder(\".with_undo()\");"), "a string");
        assert!(!has("let f = FramedField::default();\nlet g = FramedField::new().with_undo();"), "the next field's undo is not this one's");
        assert!(!has("S { a: FramedField::new(), b: FramedField::new().with_undo() }"), "the next field in a struct literal");
    }

    /// A page of three boxes: a framed one, a bare one and a secret.
    struct Three { framed: FramedField, bare: TextField, secret: FramedField, ins: [FieldInput; 3], focus: Option<u8> }

    impl Fields for Three {
        type Key = u8;
        fn text_at(&self, _: f32, _: f32) -> Option<u8> { None }
        fn text_focus(&self) -> Option<u8> { self.focus }
        fn text_slots(&mut self) -> Vec<Slot<'_, u8>> {
            let [a, b, c] = &mut self.ins;
            let hit = mdshared_ui::textfield::FieldHit { area: Rect::new(12.0, 40.0, 80.0, 20.0), face: mdshared_ui::gfx::Face::Ui, size: 13.0, scale: 1.0 };
            vec![
                Slot { key: 0, field: Field::Framed(&mut self.framed), input: a, r: Rect::new(10.0, 10.0, 200.0, 28.0) },
                Slot { key: 1, field: Field::Bare(&mut self.bare, hit), input: b, r: Rect::new(10.0, 40.0, 100.0, 20.0) },
                Slot { key: 2, field: Field::Framed(&mut self.secret), input: c, r: Rect::new(10.0, 70.0, 200.0, 28.0) },
            ]
        }
        fn text_edited(&mut self, _: u8) {}
        fn text_menu_open(&self) -> bool { false }
    }

    /// Every box of a page that routes through this module reports a rectangle for the input
    /// method while it has the keyboard (its text, inside its frame); none when no box has the
    /// keyboard, and never a secret (I4).
    #[test]
    fn the_box_with_the_keyboard_reports_its_caret_to_the_input_method() {
        let mut secret = FramedField::new().with_undo();
        secret.field_mut().set_secret(true);
        let mut bare = TextField::new();
        bare.set_undo(true);
        let mut page = Three { framed: FramedField::new().with_undo(), bare, secret, ins: [input("mdmail.field.t0"), input("mdmail.field.t1"), input("mdmail.field.t2")], focus: None };
        assert_eq!(ime_rect(&mut page, 1.0), None, "no box has the keyboard");
        page.focus = Some(0);
        let r = ime_rect(&mut page, 1.0).expect("the framed box");
        let frame = Rect::new(10.0, 10.0, 200.0, 28.0);
        assert!(r.w > 0.0 && r.x >= frame.x && r.right() <= frame.right() && r.y >= frame.y && r.bottom() <= frame.bottom(), "{r:?} inside {frame:?}");
        assert_eq!(Some(r), framed_ime(&page.framed, frame));
        page.focus = Some(1);
        assert_eq!(ime_rect(&mut page, 1.0), Some(Rect::new(12.0, 40.0, 80.0, 20.0)), "a bare box: its text rectangle");
        page.focus = Some(2);
        assert_eq!(ime_rect(&mut page, 1.0), None, "a secret is never the input method's");
        assert_eq!(framed_ime(&page.framed, Rect::default()), None, "a box not drawn yet");
    }

    /// Every source file that makes a text box (a one-line field, a token field, a text area or
    /// a field's input) reports its caret to the input method (`ime_rect`, `framed_ime`,
    /// `area_ime`, an `..._ime(` of its own, `set_ime_focus`, or a `textin::Fields` impl that
    /// `Shell::page_ime_rect` asks), or says in a `// ime:` line where it is reported or why it
    /// never is. A new box without one fails here (I4).
    #[test]
    fn every_text_box_reports_its_caret() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() { walk(&p, out); } else if p.extension().is_some_and(|x| x == "rs") { out.push(p); }
            }
        }
        let mut files = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let makes = ["textin::input(", "FieldInput::new(", "TextArea::new(", "TextArea::with_text(", "FramedField::new(", "FramedField::default(", "TextField::new(", "TextField::default(", "TokenField::new("];
        let reports = ["ime_rect", "framed_ime", "area_ime", "set_ime_focus", "ime_area", "_ime(", "// ime: ", "Fields for "];
        let mut missing = Vec::new();
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            let code = code_only(&text);
            if !makes.iter().any(|m| code.contains(m)) { continue; }
            if !reports.iter().any(|r| text.contains(r)) { missing.push(f.strip_prefix(env!("CARGO_MANIFEST_DIR")).unwrap_or(&f).display().to_string()); }
        }
        assert!(missing.is_empty(), "text boxes with no input method caret: {missing:?}");
        // the pages' and overlays' boxes are all asked by the one window rule
        let shell = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui/window/textboxes.rs")).unwrap();
        for page in ["palette_ime", "tag_new_ime", "ov.sheet", "sx.panel", "c.dialog", "files.picker", "cal.page", "files.page", "contacts.page", "settings_page", "admin.page", "focused_text_id", "lines_area", "find_rect"] {
            assert!(shell.contains(page), "page_ime_rect does not ask {page}");
        }
    }

    #[test]
    fn a_timer_name_made_at_run_time_is_kept_once() {
        let a = timer_name("mdmail.field.test.1");
        let b = timer_name(&format!("mdmail.field.test.{}", 1));
        assert!(std::ptr::eq(a, b), "the same name is stored once");
        assert_ne!(timer_name("mdmail.field.test.2"), a);
        assert_eq!(input("mdmail.field.test.3").timer(), "mdmail.field.test.3");
    }
}
