//! The title-row search's dropdown (mockup `mail-search-suggestions`: operator chips, People,
//! Recent searches, Advanced search) and the Filters panel (`mail-search-filters`), both built on
//! the query syntax `gsearch` already parses (`from:`, `has:attachment`, `is:unread`, `after:`...):
//! the panel only writes those terms into the search text, so no new search semantics.

use crate::ui::tokens as tk;
use crate::ui::textin::UndoPass;
use super::*;

impl Shell {
    /// Snippets belong to this exact list generation. Mark the batch in flight so a push or a
    /// later page cannot ask for the same rows again.
    pub(super) fn want_search_snippets(&mut self) {
        if self.searching.is_none() { return; }
        let Session::Live { client, .. } = &self.session else { return };
        let filter = mail::list_filter();
        let (scope, filter) = match filter["__sharedAccount"].as_str() {
            Some(account) => (Some(client.scoped(account)), filter["filter"].clone()),
            None => (None, filter),
        };
        if !crate::search_ui::wants_snippets(&filter) { return; }
        let ids = crate::search_ui::missing_snippets(mail::list_ids());
        if ids.is_empty() { return; }
        crate::search_ui::store_snippets(ids.iter().map(|id| (id.clone(), vec![], vec![])).collect());
        let (c, generation) = (client.clone(), mail::list_generation());
        std::thread::spawn(move || {
            let Ok(found) = crate::search_ui::fetch_snippets(scope.as_ref().unwrap_or(&c), &filter, &ids) else { return };
            if found.is_empty() { return; }
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) || mail::list_generation() != generation { return; }
                crate::search_ui::store_snippets(found);
                cx.request_redraw_all();
            });
        });
    }
}
use crate::gsearch;
use crate::ui::press::Pressed;
use crate::search_history::{self, Suggestion};
use crate::search_ui;
use mdshared_ui::controls::field::Look as FieldLook;
use mdshared_ui::controls::{button, checkbox, ChoiceLook};

/// The dropdown's width (kit: a 520 flyout) and its rows (menu.rs ROW, PAD, SEP; `.mhead`).
const POP_W: f32 = 520.0;
const ROW: f32 = 32.0;
const PAD: f32 = 5.0;
const SEP: f32 = 9.0;
const HEAD: f32 = 26.0;
const LEAD: f32 = 30.0;
/// The operator chips the dropdown offers (typing them is the other way).
/// The saved searches an empty search box lists.
const IDLE_SAVED: usize = 8;
const CHIPS: [&str; 5] = ["from:", "to:", "has:attachment", "is:unread", "after:"];

/// What a dropdown row stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum PopItem {
    Chip(usize),
    /// A suggestion, by its place in `SearchUi::rows`.
    Sugg(usize),
    /// The cross on a recent search.
    Remove(usize),
    /// A saved search, by its place in `SearchUi::saved`; its pencil and its cross.
    Saved(usize),
    SavedEdit(usize),
    SavedDelete(usize),
    Advanced,
}

/// Where the dropdown was last drawn (hit tests and keys use it).
#[derive(Clone, Debug, Default)]
pub(super) struct PopGeo {
    pub rect: Rect,
    pub items: Vec<(PopItem, Rect)>,
    /// The rows the arrow keys visit, in order.
    pub nav: Vec<PopItem>,
}

/// The Filters panel's size (Bulwark search-filter-panel): its padding, the title line, the
/// From/To, Subject/Body, Has the words, Date/Read and Before/size rows, the choices row, Save
/// as and the buttons (all as `draw_filters` steps through them).
const PANEL_W: f32 = 440.0;
const PANEL_TOP: f32 = 1.0 + 16.0 + 20.0 + 12.0;
const VALIDATION_H: f32 = 16.0;
const PANEL_FIELDS: f32 = 5.0 * 60.0 + VALIDATION_H + 42.0 + 48.0;
const PANEL_FOOT: f32 = 12.0 + 28.0 + 16.0 + 1.0;
const PANEL_H: f32 = PANEL_TOP + PANEL_FIELDS + PANEL_FOOT;
const EXTRA_ROW_H: f32 = 60.0 + VALIDATION_H;
const DATE_RANGES: [(&str, Option<i64>); 4] = [
    ("Any time", None), ("Past week", Some(7)), ("Past month", Some(30)), ("Past year", Some(365)),
];

/// The panel's text fields, in `Panel::fields` order. The first seven write an operator
/// (`FIELD_OPS`), Has the words writes free text and Save as names the saved search.
const F_FROM: usize = 0;
const F_TO: usize = 1;
const F_SUBJECT: usize = 2;
const F_BODY: usize = 3;
const F_BEFORE: usize = 4;
const F_LARGER: usize = 5;
const F_SMALLER: usize = 6;
const F_WORDS: usize = 7;
const F_NAME: usize = 8;
const N_FIELDS: usize = 9;
const N_OPS: usize = 7;
/// The operator each of the first seven fields writes.
const FIELD_OPS: [&str; N_OPS] = ["from", "to", "subject", "body", "before", "larger", "smaller"];
const FIELD_LABELS: [&str; N_OPS] = ["From", "To", "Subject", "Body", "Before", "Larger than (KB)", "Smaller than (KB)"];
const FIELD_IDS: [&str; N_FIELDS] = [
    "mdmail.field.filters-from", "mdmail.field.filters-to", "mdmail.field.filters-subject", "mdmail.field.filters-body",
    "mdmail.field.filters-before", "mdmail.field.filters-larger", "mdmail.field.filters-smaller", "mdmail.field.filters-words",
    "mdmail.field.filters-name",
];
const FIELD_HINTS: [&str; N_FIELDS] = [
    "Name or address", "Name or address", "Words in the subject", "Words in the body",
    "YYYY-MM-DD", "KB", "KB", "Words in the message", "Name it to save this search",
];
/// Tab order: down the panel as it is drawn.
const TAB_ORDER: [usize; N_FIELDS - 1] = [F_FROM, F_TO, F_SUBJECT, F_BODY, F_WORDS, F_BEFORE, F_LARGER, F_SMALLER];

/// Where the Filters panel's top left goes: just under `btn`, its right edge level with the
/// button's, kept inside the `win` window (flipped above the button when it does not fit below).
fn filters_panel_origin(btn: Rect, win: (f32, f32), size: (f32, f32)) -> (f32, f32) {
    const MARGIN: f32 = 8.0;
    const GAP: f32 = 4.0;
    let x = (btn.right() - size.0).min(win.0 - size.0 - MARGIN).max(MARGIN);
    let below = btn.bottom() + GAP;
    let y = if below + size.1 + MARGIN <= win.1 { below } else { (btn.y - GAP - size.1).max(MARGIN).min(below) };
    (x, y.min((win.1 - size.1 - MARGIN).max(MARGIN)).max(MARGIN))
}

/// A part of the Filters panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum PHit { Field(usize), Date, Read(State), Attach, Star(State), Untagged, Clear, Cancel, Save, Search }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum State { #[default] Any, On, Off, Conflicting }

impl State {
    fn add(&mut self, state: Self) {
        *self = if *self == Self::Any || *self == state { state } else { Self::Conflicting };
    }
}

/// The Filters panel's state.
pub(super) struct Panel {
    /// The text fields (`F_*`); the last names the saved search.
    fields: Vec<FramedField>,
    ins: Vec<FieldInput>,
    /// The saved search the panel edits (its id).
    editing: Option<String>,
    /// The field with the keyboard (`F_*`).
    focus: Option<usize>,
    /// 0 any time (or `custom`), 1 past week, 2 past month, 3 past year.
    date: u8,
    /// The exact date in the query, including a previously applied preset's bound.
    custom_after: Option<String>,
    /// On means unread, off means read.
    read: State,
    attach: bool,
    star: State,
    /// "No tags" (`is:untagged`).
    untagged: bool,
    /// The search text the panel opened on, and what its controls said then.
    raw: String,
    init: Controls,
    pub rect: Rect,
    fields_rect: Rect,
    scroll: f32,
    scroll_bar: kit::scroll::Scroll,
    geo: Vec<(PHit, Rect)>,
    hover: Option<PHit>,
    ring: bool,
    /// The button a press is on, until the release.
    press: crate::ui::press::Press<PHit>,
}

/// What the search's dropdown and panel keep.
#[derive(Default)]
pub(super) struct SearchUi {
    /// Escape or a pick put the dropdown away until the field is used again.
    pub closed: bool,
    /// The highlighted row (an index into `PopGeo::nav`; -1 none).
    pub active: i32,
    /// The row under the pointer: lit, but never the Enter target (only the arrow keys make one).
    hover: Option<PopItem>,
    rows: Vec<Suggestion>,
    /// The saved searches the dropdown lists (all when the box is empty, else those matching).
    saved: Vec<crate::saved_searches::Saved>,
    rows_for: Option<String>,
    pub geo: Option<PopGeo>,
    /// A press landed on the dropdown: its release is the dropdown's too.
    press: crate::ui::press::Press<PopItem>,
    was_focused: bool,
    pub panel: Option<Panel>,
}

impl SearchUi {
    pub fn new() -> SearchUi { SearchUi { active: -1, ..Default::default() } }
    /// The rectangle of whatever is open (the popup layer).
    pub fn rect(&self) -> Option<Rect> {
        self.panel.as_ref().map(|p| p.rect).or_else(|| self.geo.as_ref().map(|g| g.rect))
    }
    /// The painted filter controls can extend past the flyout on a very short window.
    pub fn cover(&self) -> Option<Rect> {
        self.panel.as_ref().map(|panel| panel.geo.iter().fold(panel.rect, |area, (_, part)| union(area, *part)))
            .or_else(|| self.geo.as_ref().map(|geo| geo.rect))
    }

    pub fn panel_menu_open(&self) -> bool {
        self.panel.as_ref().is_some_and(|p| p.ins.iter().any(|i| i.menu_open()))
    }

    pub(super) fn edit_menu_rects(&self) -> impl Iterator<Item = Rect> + '_ {
        self.panel.iter().flat_map(|p| p.ins.iter().filter_map(|i| i.edit_menu_bounds()))
    }
    /// Sources changed under the rows (a recent search removed).
    pub(super) fn stale(&mut self) { self.rows_for = None; }
}

/// One labelled text field of the Filters panel at (`x`, `y`), `w` wide; its box.
#[allow(clippy::too_many_arguments)]
fn draw_panel_field(p: &mut Painter, pal: &mdshared_ui::theme::Palette, small: f32, x: f32, y: f32, w: f32, label: &str, field: &mut FramedField, focused: bool, ring: bool) -> Rect {
    p.text(Face::Ui, small, x, y + 8.0, label, pal.muted, w);
    let r = Rect::new(x, y + 20.0, w, 28.0);
    let look = FieldLook { focused, ..FieldLook::default() };
    super::super::fieldstyle::draw_blinking(p, pal, r, field, look, ring);
    r
}

/// What a term of the search text is to the Filters panel.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind { Keep, Words, Op(usize), After, Attach, Read, Star, Untagged }

#[derive(Clone, Debug, PartialEq)]
struct Extra { token: usize, kind: Kind, value: String }

/// The panel's controls as values: `ops` are the operator fields (`FIELD_OPS`).
#[derive(Clone, Debug, Default, PartialEq)]
struct Controls {
    ops: [String; N_OPS],
    words: String,
    after: Option<String>,
    read: State,
    star: State,
    attach: bool,
    untagged: bool,
    extra: Vec<Extra>,
}

/// Whether `v` is a value the operator field `i` can write (a date for Before, a size for the
/// size fields, anything not empty for the rest).
fn op_value_ok(i: usize, v: &str) -> bool {
    let v = v.trim();
    match FIELD_OPS[i] {
        "before" => gsearch::valid_date(v),
        "larger" | "smaller" => gsearch::size_bytes(v).is_some(),
        _ => !v.is_empty(),
    }
}

fn classify(t: &gsearch::Token) -> Kind {
    let v = t.value.trim().to_lowercase();
    match t.key.as_deref() {
        None => Kind::Words,
        Some(k) if FIELD_OPS.contains(&k) => {
            let i = FIELD_OPS.iter().position(|o| *o == k).unwrap_or(0);
            if op_value_ok(i, &t.value) { Kind::Op(i) } else { Kind::Keep }
        }
        Some("after") if gsearch::valid_date(t.value.trim()) => Kind::After,
        Some("has") => match v.as_str() { "attachment" | "attachments" | "file" => Kind::Attach, "notag" | "notags" => Kind::Untagged, _ => Kind::Keep },
        Some("is") => match v.as_str() { "unread" | "read" => Kind::Read, "starred" | "flagged" | "unstarred" => Kind::Star, "untagged" => Kind::Untagged, _ => Kind::Keep },
        Some(k) if !gsearch::OPERATORS.contains(&k) => Kind::Words,
        _ => Kind::Keep,
    }
}

impl Controls {
    /// The controls for the search text `raw`.
    fn of(raw: &str) -> Controls {
        let mut c = Controls::default();
        let mut words: Vec<String> = Vec::new();
        for (token, t) in gsearch::tokenize(raw).into_iter().enumerate() {
            let kind = classify(&t);
            match kind {
                Kind::Words => words.push(t.original.clone()),
                Kind::Op(i) if c.ops[i].is_empty() => c.ops[i] = t.value.trim().to_owned(),
                Kind::After if c.after.is_none() => c.after = Some(t.value.trim().to_owned()),
                Kind::Read => c.read.add(if t.value.trim().eq_ignore_ascii_case("unread") { State::On } else { State::Off }),
                Kind::Star => c.star.add(if t.value.trim().eq_ignore_ascii_case("unstarred") { State::Off } else { State::On }),
                Kind::Attach if !c.attach => c.attach = true,
                Kind::Untagged if !c.untagged => c.untagged = true,
                _ => {
                    let value = if matches!(kind, Kind::Op(_) | Kind::After) { t.value } else { t.original };
                    c.extra.push(Extra { token, kind, value });
                }
            }
        }
        c.words = words.join(" ");
        c
    }
}

/// `raw` with the terms the panel owns (words, the operator fields, `after:`, `has:attachment`,
/// `is:unread|read`, `is:starred`, `is:untagged`) replaced where `cur` differs from `init`,
/// removed when emptied, added at the end when there was none; every other term stays exactly
/// once, in place.
fn compose(raw: &str, init: &Controls, cur: &Controls) -> String {
    let changed = |k: Kind| match k {
        Kind::Keep => false,
        Kind::Words => cur.words.trim() != init.words.trim(),
        Kind::Op(i) => cur.ops[i as usize].trim() != init.ops[i as usize].trim(),
        Kind::After => cur.after != init.after,
        Kind::Read => cur.read != init.read,
        Kind::Star => cur.star != init.star,
        Kind::Attach => cur.attach != init.attach,
        Kind::Untagged => cur.untagged != init.untagged,
    };
    let want = |k: Kind| -> Option<String> {
        match k {
            Kind::Words => Some(cur.words.trim().to_string()).filter(|w| !w.is_empty()),
            Kind::Op(i) => {
                let v = cur.ops[i as usize].trim();
                op_value_ok(i as usize, v).then(|| format!("{}:{}", FIELD_OPS[i as usize], gsearch::field_value(v)))
            }
            Kind::After => cur.after.as_ref().map(|a| format!("after:{a}")),
            Kind::Read => match cur.read { State::On => Some("is:unread".into()), State::Off => Some("is:read".into()), _ => None },
            Kind::Star => match cur.star { State::On => Some("is:starred".into()), State::Off => Some("is:unstarred".into()), _ => None },
            Kind::Attach => cur.attach.then(|| "has:attachment".to_string()),
            Kind::Untagged => cur.untagged.then(|| "is:untagged".to_string()),
            Kind::Keep => None,
        }
    };
    let all: Vec<Kind> = std::iter::once(Kind::Words)
        .chain((0..N_OPS).map(Kind::Op))
        .chain([Kind::After, Kind::Read, Kind::Star, Kind::Attach, Kind::Untagged])
        .collect();
    let mut done = vec![false; all.len()];
    let mut out: Vec<String> = Vec::new();
    let mut extras = init.extra.iter().zip(&cur.extra).peekable();
    for (token, t) in gsearch::tokenize(raw).into_iter().enumerate() {
        let k = classify(&t);
        if extras.peek().is_some_and(|(old, _)| old.token == token) {
            let (old, new) = extras.next().unwrap();
            if matches!(k, Kind::Attach | Kind::Untagged) && changed(k) { continue; }
            let value = new.value.trim();
            if value == old.value.trim() { out.push(t.original); }
            else if !value.is_empty() {
                out.push(match k {
                    Kind::Op(i) => format!("{}:{}", FIELD_OPS[i], gsearch::field_value(value)),
                    Kind::After => format!("after:{value}"),
                    _ => value.to_owned(),
                });
            }
            continue;
        }
        match all.iter().position(|x| *x == k) {
            Some(s) if changed(k) => {
                if !done[s] { done[s] = true; if let Some(w) = want(k) { out.push(w); } }
            }
            _ => out.push(t.original),
        }
    }
    for (s, k) in all.iter().enumerate() {
        if !done[s] && changed(*k) { if let Some(w) = want(*k) { out.push(w); } }
    }
    out.join(" ")
}

/// The search text with operator chip `chip` added, or None when the text already has that term.
fn chip_added(text: &str, chip: &str) -> Option<String> {
    let (key, val) = chip.split_once(':').unwrap_or((chip, ""));
    let has = gsearch::tokenize(text).iter().any(|t| t.key.as_deref() == Some(key)
        && (val.is_empty() || t.value.trim().eq_ignore_ascii_case(val)));
    if has { return None; }
    let t = text.trim_end();
    Some(if t.is_empty() { chip.to_string() } else { format!("{t} {chip}") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_first_subject_preserves_the_visible_second_predicate() {
        let mut panel = Panel::new("in:spam subject:first subject:second");
        panel.fields[F_SUBJECT].field_mut().set_text("invoice");
        assert_eq!(panel.query(0).as_deref(), Some("in:spam subject:invoice subject:second"));
        assert_eq!(panel.fields[N_FIELDS].text(), "in:spam");
        assert_eq!(panel.fields[N_FIELDS + 1].text(), "second");
        let query = panel.query(0).unwrap();
        let message = |id, subject| serde_json::json!({"id":id,"subject":subject,"mailboxIds":{"spam":true},"keywords":{}});
        assert_editor_scope(&query, vec![message("wanted", "invoice second"), message("first-only", "invoice"),
            message("second-only", "first second")], "wanted");
        panel.fields[N_FIELDS + 1].field_mut().set_text("third");
        assert_eq!(panel.query(0).as_deref(), Some("in:spam subject:invoice subject:third"));
    }

    #[test]
    fn switching_unstarred_to_starred_replaces_the_state() {
        let mut panel = Panel::new("subject:invoice is:unstarred is:read");
        assert_eq!(panel.star, State::Off);
        panel.star = State::On;
        assert_eq!(panel.query(0).as_deref(), Some("subject:invoice is:starred is:read"));
        panel.read = State::Any;
        let query = panel.query(0).unwrap();
        let message = |id, subject, starred| serde_json::json!({"id":id,"subject":subject,"mailboxIds":{"inbox":true},"keywords":{"$flagged":starred}});
        assert_editor_scope(&query, vec![message("wanted", "invoice", true), message("unstarred", "invoice", false),
            message("other-subject", "newsletter", true)], "wanted");
        panel.star = State::Any;
        assert_eq!(panel.query(0).as_deref(), Some("subject:invoice"));
        let mut panel = Panel::new("is:flagged is:unstarred is:read is:unread");
        assert_eq!(panel.star, State::Conflicting);
        assert_eq!(panel.read, State::Conflicting);
        panel.star = State::Off;
        panel.read = State::On;
        assert_eq!(panel.query(0).as_deref(), Some("is:unstarred is:unread"));
    }

    fn assert_editor_scope(query: &str, messages: Vec<serde_json::Value>, wanted: &str) {
        assert_editor_ids(query, messages, &[wanted]);
    }

    fn assert_editor_ids(query: &str, messages: Vec<serde_json::Value>, wanted: &[&str]) {
        use crate::mail_scope::{LocalView, Request};
        use serde_json::json;
        let (source, writes) = crate::unified::scope_tests::fixture("editor-account", "fixture",
            vec![json!({"id":"inbox","role":"inbox"}), json!({"id":"spam","role":"junk"})], messages);
        let request = Request { query: gsearch::parse(query), local: Some(LocalView::Account), ..Default::default() };
        let (page, _) = mail::fetch_view(&source.client, json!({}), 50, &[], None, false, request).unwrap();
        assert_eq!(page.emails.iter().filter_map(|m| m["id"].as_str()).collect::<Vec<_>>(), wanted);
        page.mail_scope.unwrap().prepare(&Default::default()).unwrap().write();
        assert_eq!(*writes.lock().unwrap(), wanted.iter().map(|id| ("editor-account".into(), (*id).into())).collect::<Vec<_>>());
    }

    #[test]
    fn filters_submit_the_current_field_before_debounce() {
        let mut shell = Shell::new(true);
        shell.searching = Some(ActiveSearch { text: "in:spam is:unread".into(), scope: SearchScope::Account, date_preset: None });
        shell.search.field_mut().set_text("in:spam is:unread subject:no-such-phrase");
        let mut panel = shell.filters_panel();
        let query = panel.query(0).unwrap();
        assert_editor_ids(&query, vec![serde_json::json!({"id":"spam-control","subject":"invoice","mailboxIds":{"spam":true},"keywords":{}})], &[]);
        assert_eq!(panel.fields[F_SUBJECT].text(), "no-such-phrase");
    }

    #[test]
    fn subject_paste_keeps_literal_quotes_and_backslashes_in_one_predicate() {
        use serde_json::json;
        let phrase = r#"Your "invoice" for November \ Finance"#;
        let mut panel = Panel::new("");
        panel.fields[F_SUBJECT].field_mut().set_text(phrase);
        let query = panel.query(0).unwrap();
        let parsed = gsearch::parse(&query);
        assert_eq!(parsed.text, "");
        assert_eq!(parsed.field_values("subject").collect::<Vec<_>>(), [phrase]);
        assert_eq!(Panel::new(&query).fields[F_SUBJECT].text(), phrase);
        assert_editor_ids(&query, vec![
            json!({"id":"title","subject":phrase,"mailboxIds":{"inbox":true},"keywords":{}}),
            json!({"id":"body-control","subject":"Your report","body":phrase,"mailboxIds":{"inbox":true},"keywords":{}}),
        ], &["title"]);
    }

    #[test]
    fn filters_clear_removes_all_editable_predicates_but_keeps_saved_name() {
        let mut panel = Panel::saved("in:spam tag:Blue is:unread subject:one subject:two after:2020-01-01", "saved", "Keep name");
        panel.clear();
        assert_eq!(panel.query(0).as_deref(), Some(""));
        assert_eq!(panel.name_text(), "Keep name");
        assert!(panel.fields[N_FIELDS..].iter().all(|field| field.text().is_empty()));
        assert_editor_ids(&panel.query(0).unwrap(), vec![
            serde_json::json!({"id":"plain-inbox","mailboxIds":{"inbox":true},"keywords":{}}),
            serde_json::json!({"id":"tagged-spam","mailboxIds":{"spam":true},"keywords":{"$color:blue":true}}),
        ], &["plain-inbox"]);
    }

    fn roundtrip(raw: &str) -> String { let c = Controls::of(raw); compose(raw, &c, &c) }

    #[test]
    fn the_filters_panel_sits_under_its_button_and_stays_on_screen() {
        let btn = Rect::new(515.0, 44.0, 80.0, 28.0);
        let (x, y) = filters_panel_origin(btn, (1280.0, 800.0), (PANEL_W, PANEL_H));
        assert_eq!((x, y), (btn.right() - PANEL_W, btn.bottom() + 4.0));
        let (x, _) = filters_panel_origin(Rect::new(10.0, 44.0, 80.0, 28.0), (1280.0, 800.0), (PANEL_W, PANEL_H));
        assert_eq!(x, 8.0);
        let (x, _) = filters_panel_origin(Rect::new(1250.0, 44.0, 80.0, 28.0), (1280.0, 800.0), (PANEL_W, PANEL_H));
        assert_eq!(x + PANEL_W, 1280.0 - 8.0);
        let (_, y) = filters_panel_origin(btn, (1280.0, 300.0), (PANEL_W, PANEL_H));
        assert!(y >= 8.0);
        // the buttons fit inside the card
        assert!(PANEL_H >= 17.0 + 32.0 + 5.0 * 60.0 + 42.0 + 60.0 + 28.0 + 16.0);
    }

    #[test]
    fn the_panel_keeps_terms_it_does_not_own_once_and_in_place() {
        let raw = "in:projects is:unstarred is:anything to: invoice";
        assert_eq!(roundtrip(raw), raw);
        for raw in ["from:ada after:2026-11-01 has:attachment is:unread contract", "subject:\"q3 plan\" foo:bar from: x after:soon", ""] {
            assert_eq!(roundtrip(raw), raw);
        }
    }

    #[test]
    fn the_panel_changes_only_its_own_terms() {
        let raw = "in:projects from:ada to: invoice is:anything";
        let init = Controls::of(raw);
        let mut cur = init.clone();
        cur.ops[F_FROM as usize] = "Hana Ito".into();
        cur.attach = true;
        cur.read = State::On;
        assert_eq!(compose(raw, &init, &cur), "in:projects from:\"Hana Ito\" to: invoice is:anything is:unread has:attachment");
        cur.ops[F_FROM as usize].clear();
        cur.words = "budget".into();
        assert_eq!(compose(raw, &init, &cur), "in:projects to: budget is:anything is:unread has:attachment");
    }

    #[test]
    fn the_panel_writes_to_subject_body_before_size_and_no_tags() {
        let raw = "to:ada larger:2mb is:untagged invoice";
        let init = Controls::of(raw);
        assert_eq!(init.ops[F_TO as usize], "ada");
        assert_eq!(init.ops[F_LARGER as usize], "2mb");
        assert!(init.untagged);
        assert_eq!(roundtrip(raw), raw);
        let mut cur = init.clone();
        cur.ops[F_TO as usize] = "Hana Ito".into();
        cur.ops[F_SUBJECT as usize] = "q3 plan".into();
        cur.ops[F_BODY as usize] = "wire".into();
        cur.ops[F_BEFORE as usize] = "2026-12-01".into();
        cur.ops[F_SMALLER as usize] = "500".into();
        cur.ops[F_LARGER as usize].clear();
        cur.untagged = false;
        assert_eq!(compose(raw, &init, &cur), "to:\"Hana Ito\" invoice subject:\"q3 plan\" body:wire before:2026-12-01 smaller:500");
        // a value the operator cannot take is not written
        cur.ops[F_BEFORE as usize] = "soon".into();
        cur.ops[F_SMALLER as usize] = "lots".into();
        assert_eq!(compose(raw, &init, &cur), "to:\"Hana Ito\" invoice subject:\"q3 plan\" body:wire");
        assert_eq!(gsearch::parse(&compose(raw, &init, &init)).mail.min_size, Some(2 * 1024 * 1024));
    }

    #[test]
    fn a_chip_does_not_add_a_term_that_is_there() {
        assert_eq!(chip_added("invoice", "is:unread").as_deref(), Some("invoice is:unread"));
        assert_eq!(chip_added("is:unread invoice", "is:unread"), None);
        assert_eq!(chip_added("from:ada", "from:"), None);
        assert_eq!(chip_added("", "has:attachment").as_deref(), Some("has:attachment"));
    }
}

impl Panel {
    /// The panel for the search text `raw`: its terms fill the controls.
    fn new(raw: &str) -> Panel {
        let init = Controls::of(raw);
        let mut fields: Vec<FramedField> = (0..N_FIELDS).map(|i| FramedField::new().with_undo().with_placeholder(FIELD_HINTS[i])).collect();
        for (i, v) in init.ops.iter().enumerate() { fields[i].field_mut().set_text(v); }
        fields[F_WORDS].field_mut().set_text(&init.words);
        let mut ins: Vec<_> = FIELD_IDS.iter().map(|id| crate::ui::textin::input(id)).collect();
        for (index, extra) in init.extra.iter().enumerate() {
            let mut field = FramedField::new().with_undo();
            field.field_mut().set_text(&extra.value);
            fields.push(field);
            ins.push(crate::ui::textin::input(crate::ui::textin::timer_name(&format!("mdmail.field.filters-extra-{index}"))));
        }
        Panel {
            fields, ins, focus: Some(F_WORDS), editing: None,
            date: 0, custom_after: init.after.clone(),
            read: init.read, attach: init.attach, star: init.star, untagged: init.untagged,
            raw: raw.to_string(), init, rect: Rect::default(), fields_rect: Rect::default(), scroll: 0.0,
            scroll_bar: kit::scroll::Scroll::new("mdmail.scroll.filters"),
            geo: Vec::new(), hover: None, ring: false, press: Default::default(),
        }
    }

    /// The panel for editing the saved search `id`: its search fills the controls, its name the name field.
    fn saved(raw: &str, id: &str, name: &str) -> Panel {
        let mut p = Panel::new(raw);
        p.fields[F_NAME as usize].field_mut().set_text(name);
        p.editing = Some(id.to_string());
        p
    }

    fn name_text(&self) -> &str { self.fields[F_NAME as usize].text() }

    fn date_label(&self) -> String {
        if self.date == 0 {
            if let Some(d) = &self.custom_after { return format!("After {d}"); }
        }
        DATE_RANGES[self.date as usize].0.into()
    }

    fn invalid_hint(&self, field: usize) -> Option<&'static str> {
        let kind = if field < N_OPS { Kind::Op(field) }
            else { self.init.extra.get(field.checked_sub(N_FIELDS)?)?.kind };
        let text = self.fields[field].text().trim();
        if text.is_empty() { return None; }
        match kind {
            Kind::After => (!gsearch::valid_date(text)).then_some("Use YYYY-MM-DD"),
            Kind::Op(F_BEFORE) => (!op_value_ok(F_BEFORE, text)).then_some("Use YYYY-MM-DD"),
            Kind::Op(op @ (F_LARGER | F_SMALLER)) => (!op_value_ok(op, text)).then_some("Enter a size in KB"),
            _ => None,
        }
    }

    fn focus_field(&mut self, field: usize) {
        self.focus = Some(field);
        if let Some((_, r)) = self.geo.iter().find(|(hit, _)| *hit == PHit::Field(field)) {
            let above = r.y - 20.0 - self.fields_rect.y;
            let padding = if self.invalid_hint(field).is_some() { VALIDATION_H } else { 4.0 };
            let below = r.bottom() + padding - self.fields_rect.bottom();
            let delta = if above < 0.0 { above } else { below.max(0.0) };
            self.scroll = (self.scroll + delta).clamp(0.0, self.scroll_limit());
        }
    }

    fn field_order(&self) -> impl Iterator<Item = usize> + use<> {
        TAB_ORDER.into_iter().chain(N_FIELDS..self.fields.len()).chain(std::iter::once(F_NAME))
    }

    fn extra_height(&self) -> f32 { self.init.extra.len() as f32 * EXTRA_ROW_H }

    fn scroll_limit(&self) -> f32 { (PANEL_FIELDS + self.extra_height() - self.fields_rect.h).max(0.0) }

    fn scroll_extent(&self) -> kit::scroll::Extent {
        let area = self.fields_rect;
        let gutter = kit::scroll::GUTTER;
        let track = Rect::new(area.right() - gutter, area.y, gutter, area.h);
        kit::scroll::Extent::vertical(track, PANEL_FIELDS + self.extra_height(), self.scroll)
    }

    /// What the controls say now (`now`: seconds since the epoch).
    fn controls(&self, now: i64) -> Controls {
        let days = DATE_RANGES[self.date as usize].1;
        let after = self.custom_after.clone().or_else(|| {
            let days = days?;
            chrono::DateTime::<chrono::Utc>::from_timestamp(now, 0)
                .map(|t| (t.date_naive() - chrono::Duration::days(days)).format("%Y-%m-%d").to_string())
        });
        let ops: [String; N_OPS] = std::array::from_fn(|i| self.fields[i].text().trim().to_string());
        let extra = self.init.extra.iter().zip(&self.fields[N_FIELDS..]).map(|(old, field)| Extra {
            value: field.text().trim().to_owned(), ..old.clone()
        }).collect();
        Controls { ops, words: self.fields[F_WORDS].text().trim().to_string(), after, read: self.read, star: self.star, attach: self.attach, untagged: self.untagged, extra }
    }

    /// The search text for the controls: the terms they own are changed in place, all others stay.
    fn query(&mut self, now: i64) -> Option<String> {
        if let Some(field) = self.field_order().find(|&f| self.invalid_hint(f).is_some()) {
            self.ring = true;
            self.focus_field(field);
            return None;
        }
        Some(compose(&self.raw, &self.init, &self.controls(now)))
    }

    fn clear(&mut self) {
        for field in self.fields.iter_mut().take(F_NAME) { field.field_mut().set_text(""); }
        for field in &mut self.fields[N_FIELDS..] { field.field_mut().set_text(""); }
        self.date = 0; self.custom_after = None; self.read = State::Any; self.attach = false; self.star = State::Any; self.untagged = false;
    }

    /// The input method's rectangle: the box with the panel's keyboard (`textin::framed_ime`).
    pub(super) fn ime_rect(&mut self) -> Option<Rect> {
        let (f, _, r) = self.focused_field()?;
        crate::ui::textin::framed_ime(f, r)
    }

    fn focused_field(&mut self) -> Option<(&mut FramedField, &mut FieldInput, Rect)> {
        let which = self.focus?;
        let r = self.geo.iter().find(|(h, _)| *h == PHit::Field(which)).map(|(_, r)| *r)?;
        let (f, i) = (self.fields.get_mut(which as usize)?, self.ins.get_mut(which as usize)?);
        Some((f, i, r))
    }

    fn at(&self, x: f32, y: f32) -> Option<PHit> {
        self.geo.iter().find(|(hit, r)| r.contains(x, y) && (matches!(hit,
            PHit::Clear | PHit::Save | PHit::Cancel | PHit::Search) || self.fields_rect.contains(x, y)))
            .map(|(h, _)| *h)
    }
}

impl Shell {
    // ---------------- the dropdown ----------------

    /// Whether the dropdown should be showing: the search has the keyboard, in the mail view.
    pub(super) fn pop_wanted(&self, cx: &Cx<'_, Msg>) -> bool {
        self.has_folders() && !self.signed_out() && self.view == RailItem::Mail && self.sx.panel.is_none() && !self.sx.closed
            && !self.search_input.menu_open() && self.frame(cx).search.is_some() && self.focus.is_focused(Fid::Search) && (cx.focused() || self.background)
    }

    /// After every event: a search that just got the keyboard shows its dropdown again.
    pub(super) fn sx_after(&mut self, cx: &Cx<'_, Msg>) {
        let on = self.focus.is_focused(Fid::Search);
        // a search that gets the keyboard re-reads the saved searches (device sync may have changed them)
        if on && !self.sx.was_focused { self.sx.closed = false; self.sx.active = -1; self.sx.stale(); }
        self.sx.was_focused = on;
        if !self.pop_wanted(cx) { self.sx.geo = None; self.sx.press.cancel(); }
    }

    fn refresh_rows(&mut self) {
        let text = self.search.text().to_string();
        let key = format!("{}\n{}", self.rec_account(), text);
        if self.sx.rows_for.as_deref() == Some(key.as_str()) { return; }
        let mut cands = crate::contacts::people();
        cands.extend(mail::senders());
        self.sx.rows = search_ui::suggestions(&self.rec_account(), &text, &cands);
        self.sx.saved = crate::saved_searches::matching(&crate::saved_searches::load(&self.rec_account()), &text);
        // an idle box lists only the first few; the rest are found by typing
        if text.trim().is_empty() { self.sx.saved.truncate(IDLE_SAVED); }
        self.sx.rows_for = Some(key);
    }

    /// Draws the dropdown or the Filters panel (the popup layer, after the menus).
    pub(super) fn draw_search_pop(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame) {
        if self.sx.panel.is_some() { return self.draw_filters(cx, p, f); }
        self.sx.geo = None;
        let Some(field) = f.search.filter(|_| self.pop_wanted(cx)) else { return };
        self.refresh_rows();
        let (pal, m) = (self.col.pal, self.m);
        let (w, _) = cx.size();
        let left = field.x + 3.0;
        let top = field.bottom() + 3.0;
        let width = POP_W.min(w - left - 8.0);
        let (ix, iw) = (left + 1.0, width - 2.0);
        let mut items: Vec<(PopItem, Rect)> = Vec::new();
        let mut y = top + 1.0 + PAD;
        // the operator chips
        struct ChipAt { r: Rect, text: &'static str }
        let mut chips: Vec<ChipAt> = Vec::new();
        let mut x = ix + 12.0;
        y += 6.0;
        for (i, c) in CHIPS.iter().enumerate() {
            let cw = (p.measure(Face::Ui, tk::TEXT_CAPTION, c) + 16.0 + 2.0).round();
            if x + cw > ix + iw - 12.0 && x > ix + 12.0 { x = ix + 12.0; y += 24.0; }
            let r = Rect::new(x, y, cw, 20.0);
            chips.push(ChipAt { r, text: c });
            items.push((PopItem::Chip(i), r));
            x += cw + 4.0;
        }
        y += 20.0 + 8.0;
        // the rows: people, then recent searches (the data lists recent first)
        let people: Vec<usize> = (0..self.sx.rows.len()).filter(|i| matches!(self.sx.rows[*i], Suggestion::Person { .. })).collect();
        let recent: Vec<usize> = (0..self.sx.rows.len()).filter(|i| matches!(self.sx.rows[*i], Suggestion::Recent(_))).collect();
        struct RowAt { item: PopItem, r: Rect, x_r: Option<Rect> }
        enum Layout { Sep(f32), Head(&'static str, f32), Row(RowAt) }
        let mut lay: Vec<Layout> = Vec::new();
        let mut nav: Vec<PopItem> = Vec::new();
        lay.push(Layout::Sep(y)); y += SEP;
        if !self.sx.saved.is_empty() {
            lay.push(Layout::Head("Saved searches", y)); y += HEAD;
            for i in 0..self.sx.saved.len() {
                let r = Rect::new(ix + PAD, y, iw - 2.0 * PAD, ROW);
                let x_r = Some(Rect::new(r.right() - 36.0, r.y, 36.0, ROW));
                lay.push(Layout::Row(RowAt { item: PopItem::Saved(i), r, x_r }));
                nav.push(PopItem::Saved(i));
                y += ROW;
            }
        }
        for (title, group) in [("People", &people), ("Recent searches", &recent)] {
            if group.is_empty() { continue; }
            lay.push(Layout::Head(title, y)); y += HEAD;
            for &i in group.iter() {
                let r = Rect::new(ix + PAD, y, iw - 2.0 * PAD, ROW);
                let x_r = matches!(self.sx.rows[i], Suggestion::Recent(_)).then(|| Rect::new(r.right() - 36.0, r.y, 36.0, ROW));
                lay.push(Layout::Row(RowAt { item: PopItem::Sugg(i), r, x_r }));
                nav.push(PopItem::Sugg(i));
                y += ROW;
            }
        }
        lay.push(Layout::Sep(y)); y += SEP;
        let adv = Rect::new(ix + PAD, y, iw - 2.0 * PAD, ROW);
        lay.push(Layout::Row(RowAt { item: PopItem::Advanced, r: adv, x_r: None }));
        nav.push(PopItem::Advanced);
        y += ROW + PAD + 1.0;
        let rect = Rect::new(left, top, width, y - top);
        // the card
        crate::ui::elevation::mid(p, rect, 8.0, pal.dark);
        p.frame(rect, tk::RADIUS_POPUP, pal.popup, pal.popup_line);
        for c in &chips {
            p.frame(c.r, tk::RADIUS_CHIP, pal.page, pal.popup_line);
            p.text_center(Face::Ui, tk::TEXT_CAPTION, c.r, c.text, pal.muted);
        }
        let keyed = if self.sx.active >= 0 { nav.get(self.sx.active as usize).copied() } else { None };
        let pointed = self.sx.hover.filter(|h| rect.contains(self.pointer.0, self.pointer.1) && nav.contains(h));
        for l in &lay {
            match l {
                Layout::Sep(sy) => p.fill(Rect::new(ix, (sy + SEP / 2.0).floor(), iw, 1.0), pal.popup_line),
                Layout::Head(t, hy) => { p.text(Face::Semibold, m.text_label, ix + 14.0, hy + HEAD / 2.0, t, pal.muted, iw - 28.0); }
                Layout::Row(row) => {
                    let r = row.r;
                    if keyed == Some(row.item) || pointed == Some(row.item) {
                        p.rbox(r, tk::RADIUS, if pointed == Some(row.item) && self.sx.press.is(&row.item) { pal.press } else { pal.hover });
                    }
                    let lead = Rect::new(r.x, r.y, LEAD, r.h);
                    let (mut tx, cy) = (r.x + LEAD, r.cy());
                    let mut hint = String::new();
                    let mut hint_max: Option<f32> = None;
                    match row.item {
                        PopItem::Sugg(i) => match &self.sx.rows[i] {
                            Suggestion::Person { name, email } => {
                                let shown = if name.trim().is_empty() { email.as_str() } else { name.as_str() };
                                let letter = shown.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
                                mlist::draw_tile(p, &self.col, Rect::new(lead.cx() - 10.0, lead.cy() - 10.0, 20.0, 20.0), shown, &letter);
                                tx += p.text(Face::Ui, m.text, tx, cy, "Search mail from ", pal.text, (r.right() - 12.0 - tx).max(0.0));
                                let avail = (r.right() - 12.0 - tx).max(0.0);
                                let name_full = p.measure(Face::Semibold, m.text, shown);
                                let email_full = if shown != email.as_str() { p.measure(Face::Ui, m.text_small, email) } else { 0.0 };
                                let (name_w, email_w) = person_row_widths(avail, name_full, email_full);
                                p.text(Face::Semibold, m.text, tx, cy, shown, pal.text, name_w);
                                if shown != email.as_str() && email_w > 0.0 {
                                    hint = email.clone();
                                    hint_max = Some(email_w);
                                }
                            }
                            Suggestion::Recent(q) => {
                                p.icon(icons::RECENT, 16.0, lead.cx(), lead.cy(), pal.muted);
                                p.text(Face::Ui, m.text, tx, cy, q, pal.text, (r.right() - tx - 40.0).max(0.0));
                            }
                        },
                        PopItem::Saved(i) => {
                            let s = &self.sx.saved[i];
                            p.icon(icons::SEARCH, 16.0, lead.cx(), lead.cy(), pal.muted);
                            // the cross and the pencil sit at the right end
                            let room = (r.right() - tx - 36.0 - 32.0 - 12.0).max(0.0);
                            let used = p.text(Face::Semibold, m.text, tx, cy, &s.name, pal.text, room * 0.6);
                            p.text(Face::Ui, m.text_small, tx + used + 8.0, cy, &s.query, pal.faint, (room - used - 8.0).max(0.0));
                        }
                        _ => {
                            p.icon(icons::SLIDERS, 16.0, lead.cx(), lead.cy(), pal.muted);
                            hint = "Ctrl+Shift+F".into();
                            let hw = p.measure(Face::Ui, m.text_small, &hint);
                            p.text(Face::Ui, m.text, tx, cy, "Search filters\u{2026}", pal.text, (r.right() - 12.0 - hw - 8.0 - tx).max(0.0));
                        }
                    }
                    if let Some(xr) = row.x_r {
                        let lit = xr.contains(self.pointer.0, self.pointer.1);
                        p.icon(icons::CROSS, 10.0, xr.right() - 18.0, xr.cy(), if lit { pal.text } else { pal.faint });
                        match row.item {
                            PopItem::Sugg(i) => items.push((PopItem::Remove(i), xr)),
                            PopItem::Saved(i) => {
                                items.push((PopItem::SavedDelete(i), xr));
                                let er = Rect::new(xr.x - 32.0, xr.y, 32.0, xr.h);
                                let lit = er.contains(self.pointer.0, self.pointer.1);
                                p.icon(icons::EDIT, 14.0, er.cx(), er.cy(), if lit { pal.text } else { pal.faint });
                                items.push((PopItem::SavedEdit(i), er));
                            }
                            _ => {}
                        }
                    }
                    if !hint.is_empty() {
                        if let Some(max_w) = hint_max {
                            let w = p.measure(Face::Ui, m.text_small, &hint).min(max_w);
                            p.text(Face::Ui, m.text_small, r.right() - 12.0 - w, cy, &hint, pal.faint, max_w);
                        } else {
                            p.text_right(Face::Ui, m.text_small, r.right() - 12.0, cy, &hint, pal.faint);
                        }
                    }
                    // (the cross goes first in `items` so it wins the hit test over its row)
                    items.push((row.item, r));
                }
            }
        }
        // crosses before rows: the hit test takes the first match
        items.sort_by_key(|(i, _)| match i { PopItem::Remove(_) | PopItem::SavedDelete(_) | PopItem::SavedEdit(_) => 0, PopItem::Chip(_) => 1, _ => 2 });
        self.sx.geo = Some(PopGeo { rect, items, nav });
    }

    /// A press or release on the dropdown, a key for it.
    pub(super) fn sx_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if self.sx.panel.is_some() { return self.panel_event(cx, event); }
        let Some(geo) = self.sx.geo.clone() else { return false };
        match event {
            // Escape while a row is held only lets go of it
            Event::Key(_) if self.sx.press.escape(event) => { cx.request_redraw_all(); true }
            Event::Key(k) => {
                let n = geo.nav.len() as i32;
                match &k.name {
                    Some(KeyName::Down) => { self.sx.active = search_ui::moved_active(self.sx.active, 1, n); }
                    Some(KeyName::Up) => { self.sx.active = search_ui::moved_active(self.sx.active, -1, n); }
                    Some(KeyName::Escape) => { self.sx.closed = true; self.sx.active = -1; }
                    Some(KeyName::Enter) => {
                        let item = if self.sx.active >= 0 { geo.nav.get(self.sx.active as usize).copied() } else { None };
                        match item {
                            Some(i) => self.pop_pick(cx, i),
                            // Enter on the text: the search runs and the dropdown goes
                            None => { self.sx.closed = true; return false; }
                        }
                    }
                    _ => return false,
                }
                cx.request_redraw_all();
                true
            }
            Event::PointerMove { x, y } => {
                if !geo.rect.contains(*x, *y) { return false; }
                self.sx.hover = geo.items.iter().find(|(_, r)| r.contains(*x, *y)).map(|(it, _)| *it).filter(|it| !matches!(it, PopItem::Remove(_) | PopItem::Chip(_) | PopItem::SavedDelete(_) | PopItem::SavedEdit(_)));
                cx.set_cursor(Cursor::Default);
                self.drop_hover(cx);
                cx.request_redraw_all();
                true
            }
            // a row is chosen on release over the one the press was on
            Event::Press { x, y, button: Button::Left, .. } if geo.rect.contains(*x, *y) => {
                self.sx.press.event_with(event, |x, y| geo.items.iter().find(|(_, r)| r.contains(x, y)).map(|(it, _)| *it), |it| matches!(it, PopItem::Remove(_) | PopItem::SavedDelete(_) | PopItem::SavedEdit(_)));
                cx.request_redraw_all();
                true
            }
            Event::Release { .. } | Event::PressLost { .. } | Event::Focus(false) if self.sx.press.armed().is_some() => {
                if let Some(Pressed::Fire(it)) = self.sx.press.event_with(event, |x, y| geo.items.iter().find(|(_, r)| r.contains(x, y)).map(|(it, _)| *it), |it| matches!(it, PopItem::Remove(_) | PopItem::SavedDelete(_) | PopItem::SavedEdit(_))) { self.pop_pick(cx, it); }
                cx.request_redraw_all();
                true
            }
            Event::Press { x, y, .. } if geo.rect.contains(*x, *y) => true,
            Event::Wheel { .. } if geo.rect.contains(self.pointer.0, self.pointer.1) => true,
            _ => false,
        }
    }

    /// A dropdown row chosen (a press, or Enter on the highlighted one).
    fn pop_pick(&mut self, cx: &mut Cx<'_, Msg>, item: PopItem) {
        match item {
            PopItem::Chip(i) => {
                // a term the text has already is not added twice
                let Some(new) = chip_added(self.search.text(), CHIPS[i]) else { return };
                self.search.field_mut().set_text(&new);
                self.sx.stale();
                // a whole term runs at once; a half one waits for its value
                if !CHIPS[i].ends_with(':') { self.run_search(cx, false); }
            }
            PopItem::Sugg(i) => {
                let Some(s) = self.sx.rows.get(i).cloned() else { return };
                let q = search_ui::suggestion_query(&s);
                self.search.field_mut().set_text(&q);
                self.sx.closed = true;
                self.sx.active = -1;
                self.run_search(cx, true);
            }
            PopItem::Remove(i) => {
                if let Some(Suggestion::Recent(q)) = self.sx.rows.get(i).cloned() {
                    if !self.demo { search_history::remove(&self.rec_account(), &q); }
                    self.sx.rows.remove(i);
                    self.sx.stale();
                }
            }
            PopItem::Saved(i) => {
                let Some(s) = self.sx.saved.get(i).cloned() else { return };
                self.search.field_mut().set_text(&s.query);
                self.sx.closed = true;
                self.sx.active = -1;
                self.run_search(cx, true);
            }
            PopItem::SavedEdit(i) => {
                let Some(s) = self.sx.saved.get(i).cloned() else { return };
                self.sx.panel = Some(Panel::saved(&s.query, &s.id, &s.name));
                self.sx.closed = true;
                self.sx.geo = None;
                self.focus.blur();
            }
            PopItem::SavedDelete(i) => {
                let Some(s) = self.sx.saved.get(i).cloned() else { return };
                self.sx.closed = true;
                self.sx.geo = None;
                self.ask_open(super::folder_menu::Ask::SavedSearchDelete { login: self.rec_account(), id: s.id, name: s.name });
            }
            PopItem::Advanced => self.open_filters(cx),
        }
    }

    // ---------------- the Filters panel ----------------

    /// Opens the panel on the running search (or what is typed).
    pub(super) fn open_filters(&mut self, cx: &mut Cx<'_, Msg>) {
        self.run_search(cx, false);
        self.sx.panel = Some(self.filters_panel());
        self.sx.closed = true;
        self.sx.geo = None;
        self.focus.blur();
        cx.request_redraw_all();
    }

    fn filters_panel(&self) -> Panel {
        let raw = self.search.text();
        let mut panel = Panel::new(raw);
        if let Some(preset) = self.search_preset_for(raw) {
            panel.date = preset;
        }
        panel
    }

    pub(super) fn close_filters(&mut self, cx: &mut Cx<'_, Msg>) {
        self.sx.panel = None;
        cx.request_redraw_all();
    }

    fn apply_filters(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(panel) = self.sx.panel.as_mut() else { return };
        let now = if self.demo { self.demo_now } else { chrono::Utc::now().timestamp() };
        let Some(q) = panel.query(now) else { return cx.request_redraw_all(); };
        let preset = (panel.date != 0).then_some(panel.date);
        self.sx.panel = None;
        self.search.field_mut().set_text(&q);
        self.run_search(cx, true);
        if let Some(search) = self.searching.as_mut() { search.date_preset = preset; }
        cx.request_redraw_all();
    }

    /// A Filters button answers (released over the one it was pressed on).
    fn panel_press(&mut self, cx: &mut Cx<'_, Msg>, h: PHit) {
        let Some(panel) = self.sx.panel.as_mut() else { return };
        match h {
            PHit::Date => {
                let Some((_, anchor)) = panel.geo.iter().find(|(hit, _)| *hit == PHit::Date) else { return };
                let custom = panel.date == 0 && panel.custom_after.is_some();
                let mut items: Vec<_> = DATE_RANGES.iter().enumerate().map(|(i, (label, _))|
                    Item::new(Pick::SearchDate(Some(i as u8)), *label).checked(!custom && i == panel.date as usize))
                    .collect();
                if custom { items.push(Item::new(Pick::SearchDate(None), panel.date_label()).checked(true)); }
                let mut menu = Menu::new(items, anchor.x, anchor.bottom(), false).around(*anchor).min_width(anchor.w);
                menu.set_high_contrast(cx.high_contrast());
                self.menu = Some(menu.into());
            }
            PHit::Read(n) => panel.read = n,
            PHit::Attach => panel.attach = !panel.attach,
            PHit::Star(n) => panel.star = n,
            PHit::Untagged => panel.untagged = !panel.untagged,
            PHit::Clear => panel.clear(),
            PHit::Cancel => { self.sx.panel = None; }
            PHit::Search => { self.apply_filters(cx); }
            PHit::Save => { self.save_panel_search(cx); return; }
            PHit::Field(_) => {}
        }
        cx.request_redraw_all();
    }

    pub(super) fn pick_search_date(&mut self, cx: &mut Cx<'_, Msg>, date: Option<u8>) {
        if let (Some(panel), Some(date)) = (self.sx.panel.as_mut(), date) {
            panel.date = date;
            panel.custom_after = None;
            cx.request_redraw_all();
        }
    }

    /// The panel's Save search (or Update saved search): its search text under the name, then it runs.
    fn save_panel_search(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(panel) = self.sx.panel.as_mut() else { return };
        let now = if self.demo { self.demo_now } else { chrono::Utc::now().timestamp() };
        let Some(query) = panel.query(now) else { return cx.request_redraw_all(); };
        let (name, editing) = (panel.name_text().to_string(), panel.editing.clone());
        if self.demo { self.status = "Saved searches are not kept in the demo.".as_info(); return cx.request_redraw_all(); }
        let login = self.rec_account();
        let done = match &editing {
            Some(id) => crate::saved_searches::update(&login, id, &name, &query),
            None => crate::saved_searches::add(&login, &name, &query),
        };
        match done {
            Ok(()) => {
                self.status = if editing.is_some() { "Saved search updated" } else { "Search saved" }.into();
                self.sx.stale();
                self.apply_filters(cx);
            }
            Err(e) => { self.status = e.as_warning(); cx.request_redraw_all(); }
        }
    }

    fn panel_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        let btn = self.head_rect(list_head::HeadPart::Filters);
        let Some(panel) = self.sx.panel.as_mut() else { return false };
        let extent = panel.scroll_extent();
        let out = panel.scroll_bar.event(cx, extent, event, panel.rect);
        if let Some(offset) = out.offset { panel.scroll = offset as f32; }
        if out.taken {
            panel.hover = None;
            panel.press.cancel();
            return true;
        }
        match event {
            Event::PointerMove { x, y } => {
                let h = panel.at(*x, *y);
                if h != panel.hover { panel.hover = h; cx.request_redraw_all(); }
                // a drag inside a field goes on
                if let Some((f, i, r)) = panel.focused_field() { f.on_event_pass(cx, i, r, true, event); }
                if panel.rect.contains(*x, *y) { self.drop_hover(cx); return true; }
                false
            }
            Event::Press { x, y, button, clicks } => {
                if !panel.rect.contains(*x, *y) {
                    // a press beside the panel closes it; on the Filters button that is its toggle
                    let on_btn = btn.is_some_and(|b| b.contains(*x, *y));
                    self.sx.panel = None;
                    cx.request_redraw_all();
                    return on_btn;
                }
                let hit = panel.at(*x, *y);
                if *button != Button::Left {
                    if let Some(PHit::Field(which)) = hit {
                        panel.focus = Some(which);
                        if let Some((f, i, r)) = panel.focused_field() { f.on_event_pass(cx, i, r, true, event); }
                    }
                    return true;
                }
                let _ = clicks;
                match hit {
                    Some(PHit::Field(which)) => {
                        panel.focus = Some(which);
                        panel.ring = false;
                        if let Some((f, i, r)) = panel.focused_field() { f.on_event_pass(cx, i, r, true, event); }
                    }
                    // the buttons act on release over the one the press was on
                    Some(h) => { panel.press.arm(Some(h)); }
                    None => { panel.focus = None; }
                }
                cx.request_redraw_all();
                true
            }
            Event::Release { x, y, button } => {
                if let Some((f, i, r)) = panel.focused_field() { f.on_event_pass(cx, i, r, true, event); }
                if *button == Button::Left {
                    let at = panel.at(*x, *y);
                    if let Some(h) = panel.press.release(at) { self.panel_press(cx, h); return true; }
                }
                cx.request_redraw_all();
                true
            }
            Event::PressLost { .. } | Event::Focus(false) => {
                if panel.press.cancel() { cx.request_redraw_all(); return true; }
                false
            }
            Event::Text(_) | Event::Preedit(_) | Event::ImeEnabled | Event::ImeDisabled => {
                if let Some((f, i, r)) = panel.focused_field() { f.on_event_pass(cx, i, r, true, event); cx.request_redraw_all(); }
                true
            }
            Event::Wheel { dy, .. } => {
                if panel.rect.contains(self.pointer.0, self.pointer.1) {
                    panel.scroll = (panel.scroll - dy).clamp(0.0, panel.scroll_limit());
                    panel.hover = None;
                    panel.press.cancel();
                    cx.request_redraw_all();
                }
                true
            }
            Event::Key(k) => {
                panel.ring = true;
                if let Some((f, i, r)) = panel.focused_field() {
                    let o = f.on_event_pass(cx, i, r, true, event);
                    if o.taken() { cx.request_redraw_all(); return true; }
                }
                match &k.name {
                    Some(KeyName::Escape) => { if !panel.press.cancel() { self.sx.panel = None; } }
                    Some(KeyName::Enter) if !k.repeat => {
                        let save = panel.focus == Some(F_NAME) || panel.editing.is_some() || !panel.name_text().trim().is_empty();
                        if save { self.save_panel_search(cx); } else { self.apply_filters(cx); }
                        return true;
                    }
                    Some(KeyName::Tab) => {
                        let order: Vec<_> = std::iter::once(None).chain(panel.field_order().map(Some)).collect();
                        let at = order.iter().position(|o| *o == panel.focus).unwrap_or(0);
                        let n = if k.mods.shift { (at + order.len() - 1) % order.len() } else { (at + 1) % order.len() };
                        if let Some(field) = order[n] { panel.focus_field(field); }
                        else { panel.focus = None; }
                    }
                    _ => return true,
                }
                cx.request_redraw_all();
                true
            }
            _ => false,
        }
    }

    /// Draws the panel (kit `.flyout`: 16 padding, 12 between the parts) under the Filters button.
    fn draw_filters(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame) {
        let (pal, m) = (self.col.pal, self.m);
        let (w, h) = cx.size();
        let anchor = self.head_rect(list_head::HeadPart::Filters);
        let Some(panel) = self.sx.panel.as_mut() else { return };
        let fp = (panel.focus, panel.ring);
        let height = PANEL_H + panel.extra_height();
        let pw = PANEL_W.min(w - 16.0);
        // under the Filters button, its right edge to the panel's (kept in the window)
        let (x, y) = match anchor {
            Some(btn) => filters_panel_origin(btn, (w, h), (pw, height)),
            None => {
                let y = (f.list.y + m.pane_head + 3.0).min((h - height - 8.0).max(8.0));
                ((f.list.x + 8.0).min(w - pw - 8.0), y)
            }
        };
        let ix = x + 1.0 + 16.0;
        let iw = pw - 2.0 - 32.0;
        let mut cy = y + 1.0 + 16.0;
        let mut geo: Vec<(PHit, Rect)> = Vec::new();
        let rect = Rect::new(x, y, pw, height.min(h - y - 8.0));
        crate::ui::elevation::mid(p, rect, 8.0, pal.dark);
        p.frame(rect, tk::RADIUS_POPUP, pal.popup, pal.popup_line);
        let footer_y = rect.bottom() - PANEL_FOOT;
        let fields_y = y + PANEL_TOP;
        panel.fields_rect = Rect::new(x + 1.0, fields_y, pw - 2.0, (footer_y - fields_y).max(0.0));
        panel.scroll = panel.scroll.min(panel.scroll_limit());
        let (px, py) = (self.pointer.0, self.pointer.1);
        let hover = panel.hover;
        // title and Clear
        p.text(Face::Semibold, tk::TEXT_HEAD, ix, cy + 10.0, "Filters", pal.text, 200.0);
        let cw = p.measure(Face::Ui, m.text_small, "Clear");
        let clear = Rect::new(ix + iw - cw, cy, cw, 20.0);
        p.text(Face::Ui, m.text_small, clear.x, clear.cy(), "Clear", pal.accent, cw + 1.0);
        if hover == Some(PHit::Clear) { p.fill(Rect::new(clear.x, clear.bottom() - 4.0, cw, 1.0), pal.accent); }
        geo.push((PHit::Clear, clear.inset(-4.0)));
        cy = fields_y - panel.scroll;
        let clip = p.clip(panel.fields_rect);
        // the text fields, in rows: From | To, Subject | Body, Has the words
        let col = (iw - 12.0) / 2.0;
        let rows: [&[(usize, &str)]; 3] = [&[(F_FROM, "From"), (F_TO, "To")], &[(F_SUBJECT, "Subject"), (F_BODY, "Body")], &[(F_WORDS, "Has the words")]];
        for row in rows {
            let cw = (iw - 12.0 * (row.len() as f32 - 1.0)) / row.len() as f32;
            for (k, (which, label)) in row.iter().enumerate() {
                let fx = ix + k as f32 * (cw + 12.0);
                let r = draw_panel_field(p, &pal, m.text_small, fx, cy, cw, label, &mut panel.fields[*which as usize], fp.0 == Some(*which), fp.1);
                geo.push((PHit::Field(*which), r));
            }
            cy += 48.0 + 12.0;
        }
        // Date range menu and Read segment.
        p.text(Face::Ui, m.text_small, ix, cy + 8.0, "Date", pal.muted, col);
        let d = Rect::new(ix, cy + 20.0, col, 28.0);
        geo.push((PHit::Date, d));
        p.frame(d, tk::RADIUS_CARD, if hover == Some(PHit::Date) { if panel.press.is(&PHit::Date) { pal.press } else { pal.hover } } else { pal.field }, super::super::fieldstyle::rest_edge(&pal, false));
        p.text(Face::Ui, m.text, d.x + 10.0, d.cy(), &panel.date_label(), pal.text, d.w - 36.0);
        p.icon(icons::DOWN, 12.0, d.right() - 16.0, d.cy(), pal.muted);
        let rx = ix + col + 12.0;
        let read_label = if panel.read == State::Conflicting { "Read and Unread" } else { "Read" };
        p.text(Face::Ui, m.text_small, rx, cy + 8.0, read_label, pal.muted, col);
        let sr = Rect::new(rx, cy + 20.0, col, 28.0);
        p.frame(sr, tk::RADIUS_CARD, pal.popup, pal.popup_line);
        let sw = (sr.w - 2.0) / 3.0;
        for (i, (state, label)) in [(State::Any, "Any"), (State::On, "Unread"), (State::Off, "Read")].into_iter().enumerate() {
            let r = Rect::new(sr.x + 1.0 + i as f32 * sw, sr.y + 1.0, sw, sr.h - 2.0);
            let hit = PHit::Read(state);
            geo.push((hit, r));
            let on = panel.read == state;
            if on { p.rbox(r, tk::RADIUS, pal.accent); } else if hover == Some(hit) { p.rbox(r, tk::RADIUS, if panel.press.is(&hit) { pal.press } else { pal.hover }); }
            p.text_center(if on { Face::Semibold } else { Face::Ui }, m.text, r, label, if on { pal.on_accent } else { pal.text });
        }
        cy += 48.0 + 12.0;
        // Before (a date) and the size bounds in KB
        let c3 = (iw - 24.0) / 3.0;
        for (k, (which, label)) in [(F_BEFORE, "Before"), (F_LARGER, "Larger than (KB)"), (F_SMALLER, "Smaller than (KB)")].into_iter().enumerate() {
            let fx = ix + k as f32 * (c3 + 12.0);
            let r = draw_panel_field(p, &pal, m.text_small, fx, cy, c3, label, &mut panel.fields[which as usize], fp.0 == Some(which), fp.1);
            if let Some(hint) = panel.invalid_hint(which) {
                p.text(Face::Ui, m.text_small, fx, r.bottom() + 9.0, hint, pal.danger, c3);
            }
            geo.push((PHit::Field(which), r));
        }
        cy += 48.0 + 12.0 + VALIDATION_H;
        // the choices, side by side
        for (k, label, hit, on) in [(0, "Has attachment", PHit::Attach, panel.attach), (2, "No tags", PHit::Untagged, panel.untagged)] {
            let row = Rect::new(ix + k as f32 * (c3 + 12.0), cy, c3, 30.0);
            let r = checkbox::rect(p, row, label);
            geo.push((hit, r));
            let look = ChoiceLook { hovered: r.contains(px, py), pressed: r.contains(px, py) && panel.press.is(&hit), ..ChoiceLook::default() };
            checkbox::draw(p, &pal, r, label, if on { checkbox::State::Checked } else { checkbox::State::Unchecked }, look);
        }
        let sx = ix + c3 + 12.0;
        let star_label = if panel.star == State::Conflicting { "Starred and Unstarred" } else { "Starred" };
        p.text(Face::Ui, m.text_small, sx, cy - 1.0, star_label, pal.muted, c3);
        let sr = Rect::new(sx, cy + 8.0, c3, 26.0);
        p.frame(sr, tk::RADIUS_CARD, pal.popup, pal.popup_line);
        let sw = (sr.w - 2.0) / 3.0;
        for (i, (state, label)) in [(State::Any, "Any"), (State::On, "On"), (State::Off, "Off")].into_iter().enumerate() {
            let r = Rect::new(sr.x + 1.0 + i as f32 * sw, sr.y + 1.0, sw, sr.h - 2.0);
            let hit = PHit::Star(state);
            geo.push((hit, r));
            let on = panel.star == state;
            if on { p.rbox(r, tk::RADIUS, pal.accent); } else if hover == Some(hit) { p.rbox(r, tk::RADIUS, if panel.press.is(&hit) { pal.press } else { pal.hover }); }
            p.text_center(if on { Face::Semibold } else { Face::Ui }, m.text, r, label, if on { pal.on_accent } else { pal.text });
        }
        cy += 30.0 + 12.0;
        for (index, extra) in panel.init.extra.iter().enumerate() {
            let which = N_FIELDS + index;
            let label = match extra.kind { Kind::Op(i) => FIELD_LABELS[i], Kind::After => "After", _ => "Restriction" };
            let r = draw_panel_field(p, &pal, m.text_small, ix, cy, iw, label, &mut panel.fields[which], fp.0 == Some(which), fp.1);
            if let Some(hint) = panel.invalid_hint(which) {
                p.text(Face::Ui, m.text_small, ix, r.bottom() + 9.0, hint, pal.danger, iw);
            }
            geo.push((PHit::Field(which), r));
            cy += EXTRA_ROW_H;
        }
        // the name a search is saved under
        let nr = draw_panel_field(p, &pal, m.text_small, ix, cy, iw, "Save as", &mut panel.fields[F_NAME as usize], fp.0 == Some(F_NAME), fp.1);
        geo.push((PHit::Field(F_NAME), nr));
        p.restore(clip);
        panel.scroll_bar.draw(p, &pal, panel.scroll_extent(), panel.fields_rect.contains(px, py));
        // Save search, Cancel and Search
        if panel.scroll_limit() > 0.0 {
            p.fill(Rect::new(x + 1.0, footer_y, pw - 2.0, 1.0), pal.popup_line);
        }
        cy = footer_y + 12.0;
        let save_label = if panel.editing.is_some() { "Update saved search" } else { "Save search" };
        let vw = button::width(p, save_label, button::Kind::Secondary);
        let sw = button::width(p, "Search", button::Kind::Primary);
        let cw = button::width(p, "Cancel", button::Kind::Secondary);
        let search = Rect::new(ix + iw - sw, cy, sw, 28.0);
        let cancel = Rect::new(search.x - 8.0 - cw, cy, cw, tk::BTN_H_SMALL);
        let save = Rect::new(ix, cy, vw, tk::BTN_H_SMALL);
        geo.push((PHit::Save, save));
        button::draw(p, &pal, save, save_label, button::Kind::Secondary, button::Look { hovered: save.contains(px, py), pressed: save.contains(px, py) && panel.press.is(&PHit::Save), ..Default::default() });
        geo.push((PHit::Search, search));
        geo.push((PHit::Cancel, cancel));
        button::draw(p, &pal, cancel, "Cancel", button::Kind::Secondary, button::Look { hovered: cancel.contains(px, py), pressed: cancel.contains(px, py) && panel.press.is(&PHit::Cancel), ..Default::default() });
        button::draw(p, &pal, search, "Search", button::Kind::Primary, button::Look { hovered: search.contains(px, py), pressed: search.contains(px, py) && panel.press.is(&PHit::Search), ..Default::default() });
        panel.rect = rect;
        panel.geo = geo;
        let full = Rect::new(0.0, 0.0, w, h);
        for i in panel.ins.iter_mut() { i.draw_menu(p, &pal, full); }
    }

    /// The panel's fields' timers (caret blink, double click).
    pub(super) fn panel_timer(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> bool {
        let Some(panel) = self.sx.panel.as_mut() else { return false };
        let extent = panel.scroll_extent();
        let out = panel.scroll_bar.timer(cx, extent, name, panel.rect);
        if let Some(offset) = out.offset { panel.scroll = offset as f32; }
        if out.taken { return true; }
        let mut taken = false;
        for which in 0..panel.fields.len() {
            let Some(r) = panel.geo.iter().find(|(h, _)| *h == PHit::Field(which)).map(|(_, r)| *r) else { continue };
            let (f, i) = (&mut panel.fields[which], &mut panel.ins[which]);
            if f.on_timer(cx, i, r, name).taken() { taken = true; }
        }
        taken
    }

    // ---------------- the results' chips ----------------

    /// The chips of the running search (operators typed or set in the panel).
    pub(super) fn result_chips(&self) -> Vec<search_ui::SearchChip> {
        if self.search_pending() { return search_ui::chips_for(&gsearch::parse(self.search.text())); }
        if self.searching.is_none() { return Vec::new(); }
        search_ui::chips_for(&mail::list_request().query)
    }

    /// The height the chip row takes under the results' head (0 without chips).
    pub(super) fn chip_row_h(&self) -> f32 {
        if self.conn_stale() { 28.0 }
        else if !self.result_chips().is_empty() { 28.0 }
        else if self.retention_note().is_some() { 28.0 } else { 0.0 }
    }

    /// The open Trash or Junk's retention line (Bulwark's notice, or the offer to turn it on):
    /// its role and the note; None elsewhere, while searching, or with no days set.
    pub(super) fn retention_note(&self) -> Option<(&'static str, crate::retention::Note)> {
        if self.searching.is_some() { return None; }
        let role = mail::mailbox_role(self.open.as_deref()?);
        let role = crate::retention::ROLES.iter().find(|r| r.0 == role)?.0;
        let (account, _) = self.retention_account()?;
        let n = crate::retention::note(&settings::Settings::load(), &crate::retention::consent(), &account, role);
        (n != crate::retention::Note::None).then_some((role, n))
    }

    /// The retention line under the head of Trash and Junk (Bulwark retention-notice): quiet
    /// text, and "Turn on" when deleting is offered.
    pub(super) fn draw_retention_note(&mut self, p: &mut Painter, row: Rect) {
        let Some((_, note)) = self.retention_note() else { return };
        let (pal, m) = (self.col.pal, self.m);
        let clip = p.clip(row);
        let text = note.text();
        let x = row.x + 14.0;
        let tw = p.measure(Face::Ui, m.text_small, &text);
        p.text(Face::Ui, m.text_small, x, row.cy(), &text, pal.muted, (row.right() - x - 8.0).max(0.0));
        if matches!(note, crate::retention::Note::Offer(_)) {
            let label = "Turn on";
            let lw = p.measure(Face::Semibold, m.text_small, label);
            let r = Rect::new(x + tw + 8.0, row.y, lw, row.h);
            let part = list_head::HeadPart::RetentionOn;
            p.text(Face::Semibold, m.text_small, r.x, r.cy(), label, pal.accent, lw + 1.0);
            if self.hover == Some(Target::ListHead(part)) { p.fill(Rect::new(r.x, r.cy() + 7.0, lw, 1.0), pal.accent); }
            self.head_geo.push((part, r.inset(-3.0)));
        }
        p.restore(clip);
    }

    /// A chip removed, or all of them: the search text without those terms, run again.
    pub(super) fn chip_removed(&mut self, cx: &mut Cx<'_, Msg>, part: list_head::HeadPart) {
        let new = match part {
            list_head::HeadPart::ClearAll => search_ui::without_all_operators(self.search.text()),
            list_head::HeadPart::Chip(i) => {
                let chips = self.result_chips();
                let Some(chip) = chips.get(i) else { return };
                return self.remove_search_term(cx, chip.term);
            }
            _ => return,
        };
        self.search.field_mut().set_text(&new);
        self.run_search(cx, false);
    }

    pub(super) fn remove_search_term(&mut self, cx: &mut Cx<'_, Msg>, term: gsearch::ChipTerm) {
        let new = term.remove(self.search.text());
        self.search.field_mut().set_text(&new);
        self.run_search(cx, false);
    }

    pub(super) fn chip_overflow_menu(&mut self, cx: &mut Cx<'_, Msg>, rect: Rect) {
        let mut items: Vec<_> = self.result_chips().iter().enumerate()
            .filter(|(i, _)| self.head_rect(list_head::HeadPart::Chip(*i)).is_none())
            .map(|(_, chip)| Item::new(Pick::SearchChip(chip.term), menu::escape_access(&chip_text(chip))).icon(icons::CROSS))
            .collect();
        if self.head_rect(list_head::HeadPart::ClearAll).is_none() {
            items.push(Item::new(Pick::ClearSearchFilters, "Clear filters").sep());
        }
        self.mail_menu(cx, (rect.x, rect.bottom()), Vec::new(), items, true);
    }

    /// The chip row, under the head: removable chips and a clear action.
    pub(super) fn draw_chip_row(&mut self, p: &mut Painter, row: Rect) {
        let chips = self.result_chips();
        if chips.is_empty() { return; }
        let (pal, m) = (self.col.pal, self.m);
        let (fill, ink) = (tk::info_fill(pal.dark), pal.accent);
        let line = mix(ink, fill, 0.45);
        let clip = p.clip(row);
        let clear = "Clear filters";
        let tw = p.measure(Face::Ui, m.text_small, clear);
        let more_width = p.measure(Face::Ui, m.text_small, &format!("+{} filters", chips.len())).ceil() + 18.0;
        let right = row.right() - 14.0;
        let mut x = row.x + 14.0;
        let texts: Vec<_> = chips.iter().map(chip_text).collect();
        let widths: Vec<_> = texts.iter().map(|text| (p.measure(Face::Ui, tk::TEXT_CAPTION, text) + 32.0).round()).collect();
        let pin_account = chips[0].term == crate::gsearch::ChipTerm::Operator("account");
        let room = (right - tw - x).max(0.0);
        let show_clear = !pin_account || widths.iter().map(|w| w + 4.0).sum::<f32>() <= room
            || widths[0] + 4.0 + more_width <= room;
        let clear_x = if show_clear { right - tw } else { right };
        let (shown, hidden) = fit_filter_chips(&widths, (clear_x - x).max(0.0), more_width, pin_account);
        for (i, w) in shown.into_iter().enumerate() {
            let r = Rect::new(x, row.y, w, 20.0);
            let part = list_head::HeadPart::Chip(i);
            p.frame(r, tk::RADIUS_CHIP, fill, line);
            p.text(Face::Ui, tk::TEXT_CAPTION, r.x + 9.0, r.cy(), &texts[i], ink, (w - 30.0).max(0.0));
            let lit = self.hover == Some(Target::ListHead(part));
            p.icon(icons::CROSS, 10.0, r.right() - 13.0, r.cy(), if lit { pal.text } else { ink });
            self.head_geo.push((part, r));
            x += w + 4.0;
        }
        if hidden > 0 {
            let r = Rect::new(x, row.y, more_width - 4.0, 20.0);
            let label = format!("+{hidden} filters");
            p.frame(r, tk::RADIUS_CHIP, fill, line);
            p.text(Face::Ui, m.text_small, r.x + 4.0, r.cy(), &label, ink, r.w - 7.0);
            self.head_geo.push((list_head::HeadPart::FilterOverflow, r));
            x += more_width;
        }
        if show_clear || hidden == 0 {
            let r = Rect::new((right - tw).min(x + 2.0), row.y, tw, 20.0);
            let part = list_head::HeadPart::ClearAll;
            p.text(Face::Ui, m.text_small, r.x, r.cy(), clear, pal.accent, tw + 1.0);
            if self.hover == Some(Target::ListHead(part)) { p.fill(Rect::new(r.x, r.cy() + 7.0, tw, 1.0), pal.accent); }
            self.head_geo.push((part, r.inset(-3.0)));
        }
        p.restore(clip);
    }
}

fn chip_text(chip: &search_ui::SearchChip) -> String {
    match (chip.value.as_str(), chip.label.as_str()) {
        ("" | "Yes", label) => label.to_owned(),
        (value, label) => format!("{label}: {value}"),
    }
}

fn fit_filter_chips(widths: &[f32], available: f32, overflow: f32, pin_account: bool) -> (Vec<f32>, usize) {
    if widths.iter().map(|w| w + 4.0).sum::<f32>() <= available { return (widths.to_vec(), 0); }
    let mut room = (available - overflow).max(0.0);
    let mut shown = Vec::new();
    for (i, &width) in widths.iter().enumerate() {
        let width = if i == 0 && pin_account { width.min((room - 4.0).max(0.0)) } else { width };
        if width <= 0.0 || width + 4.0 > room { break; }
        shown.push(width);
        room -= width + 4.0;
    }
    let hidden = widths.len() - shown.len();
    (shown, hidden)
}

fn person_row_widths(avail: f32, name_full: f32, email_full: f32) -> (f32, f32) {
    const GAP: f32 = 12.0;
    const MIN_EMAIL: f32 = 24.0;
    if avail <= 0.0 { return (0.0, 0.0); }
    if email_full <= 0.0 { return (avail, 0.0); }
    if name_full + GAP + email_full <= avail { return (name_full, email_full); }
    let room = (avail - GAP).max(0.0);
    if room < MIN_EMAIL { return (avail, 0.0); }
    let (name_w, email_w) = if name_full <= room * 0.5 {
        (name_full, room - name_full)
    } else if email_full <= room * 0.5 {
        (room - email_full, email_full)
    } else {
        let nw = (room * 0.45).floor();
        (nw, room - nw)
    };
    if email_w < MIN_EMAIL { (avail, 0.0) } else { (name_w, email_w) }
}

#[test]
fn filter_overflow_keeps_account_visible_and_reveals_every_hidden_chip() {
    let widths = [190.0, 100.0, 70.0, 75.0, 60.0];
    assert_eq!(fit_filter_chips(&widths, 215.0, 65.0, true), (vec![146.0], 4));
    assert_eq!(fit_filter_chips(&widths, 540.0, 65.0, true), (widths.to_vec(), 0));
}

#[test]
fn search_filters_panel_pins_footer_and_scrolls_fields_at_smallest_and_normal_sizes() {
    let btn = Rect::new(340.0, 44.0, 76.0, 28.0);
    for (w, h, expects_scroll) in [(520.0, 480.0, true), (1280.0, 800.0, false)] {
        let mut panel = Panel::new("");
        let pw = PANEL_W.min(w - 16.0);
        let (x, y) = filters_panel_origin(btn, (w, h), (pw, PANEL_H));
        let rect = Rect::new(x, y, pw, PANEL_H.min(h - y - 8.0));
        let footer_y = rect.bottom() - PANEL_FOOT;
        let fields_y = y + PANEL_TOP;
        panel.rect = rect;
        panel.fields_rect = Rect::new(x + 1.0, fields_y, pw - 2.0, (footer_y - fields_y).max(0.0));
        let limit = panel.scroll_limit();
        assert_eq!(limit > 0.0, expects_scroll, "size {w}x{h}: limit={limit}");
        // Footer buttons sit inside the window and below fields_rect.
        let btn_y = footer_y + 12.0;
        let save = Rect::new(x + 17.0, btn_y, 96.0, tk::BTN_H_SMALL);
        let search = Rect::new(x + pw - 17.0 - 72.0, btn_y, 72.0, 28.0);
        let cancel = Rect::new(search.x - 8.0 - 72.0, btn_y, 72.0, tk::BTN_H_SMALL);
        for (hit, r) in [(PHit::Save, save), (PHit::Cancel, cancel), (PHit::Search, search)] {
            assert!(r.y >= panel.fields_rect.bottom(), "{hit:?} overlaps fields at {w}x{h}");
            assert!(r.bottom() <= h && r.x >= 0.0 && r.right() <= w, "{hit:?} outside {w}x{h}: {r:?}");
        }
        // Save as sits at the bottom of PANEL_FIELDS; scrolling to scroll_limit brings it into fields_rect.
        let save_as_top = fields_y + (PANEL_FIELDS - 48.0) - limit;
        let save_as_field = Rect::new(x + 17.0, save_as_top + 20.0, pw - 34.0, 28.0);
        panel.scroll = limit;
        panel.geo = vec![
            (PHit::Field(F_NAME), save_as_field),
            (PHit::Save, save),
            (PHit::Cancel, cancel),
            (PHit::Search, search),
        ];
        assert!(save_as_field.y >= panel.fields_rect.y && save_as_field.bottom() <= panel.fields_rect.bottom(),
            "Save as clipped at {w}x{h}: {save_as_field:?} vs {:?}", panel.fields_rect);
        assert_eq!(panel.at(save_as_field.cx(), save_as_field.cy()), Some(PHit::Field(F_NAME)));
        assert_eq!(panel.at(save.cx(), save.cy()), Some(PHit::Save));
        assert_eq!(panel.at(cancel.cx(), cancel.cy()), Some(PHit::Cancel));
        assert_eq!(panel.at(search.cx(), search.cy()), Some(PHit::Search));
    }
}

#[test]
fn people_search_rows_never_overlap_name_and_long_address() {
    let mut bmp = mdshared_text::Bitmap::new(600, 40);
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
    let m = Metrics::DEFAULT;
    let name = "Alexandra Montgomery-Whitaker";
    let email = "alexandra.montgomery.whitaker@long-corporate-domain.example.org";
    let prefix_w = p.measure(Face::Ui, m.text, "Search mail from ");
    let name_full = p.measure(Face::Semibold, m.text, name);
    let email_full = p.measure(Face::Ui, m.text_small, email);
    // 520x480 dropdown width (~340px) and 1280x800 dropdown width (POP_W = 540px).
    for row_w in [320.0_f32, 380.0, POP_W - 2.0 * PAD - 2.0] {
        let tx = LEAD + prefix_w;
        let avail = (row_w - 12.0 - tx).max(0.0);
        let (name_w, email_w) = person_row_widths(avail, name_full, email_full);
        assert!(name_w > 0.0, "row_w={row_w}: name hidden");
        if email_w > 0.0 {
            let name_end = tx + name_w;
            let email_start = row_w - 12.0 - email_full.min(email_w);
            assert!(email_start >= name_end + 12.0 - 0.5,
                "row_w={row_w}: email starts at {email_start} before name ends at {name_end}");
        }
    }
}
