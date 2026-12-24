//! The settings view (U8): the page list at the left of the content area, the page's rows at the
//! right in the toolkit's settings form (`mdshared_ui::settings::Form`, one page, no backdrop).
//! The pages and their rows are `settings::Settings::rows`, as the old app had them
//! (`docs/mockups/settings-shell.html`); a change is applied and saved at once through
//! `Settings::set`, as Bulwark does.
//!
//! Assistant setup keeps edits in memory until Save. The background mockup can draw the
//! setup page without opening the keystore or running a provider check.
// ime: the find box, the form's text rows and the lines editor are reported by `Shell::page_ime_rect`

use crate::settings::{self, Settings};
use crate::ui_types::{SettingRow, SettingTab};
use super::assistant_settings as ai;
use super::metrics::Metrics;
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::anim::{document, fluent, Animator};
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::controls::button;
use mdshared_ui::textarea::{Area, AreaColors, TabKey, TextArea};
use mdshared_ui::textfield::FieldInput;
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::settings::{ControlPress, FieldSuffix, Form, Outcome, Row, RowControls, Slot, Style, ThemeCard, ThemePreview, Value as FormValue};
use mdshared_ui::theme::Palette;
use mdshared_ui::toggle::{self, Toggle};
use mdshared_ui::menu::{Item, MarkedItem, Menu};
use serde_json::{json, Value};

mod account;
mod ai_split;
mod backup;
pub(in crate::ui) mod calendar;
mod catalog;
mod composing;
pub(crate) mod contacts;
pub(crate) mod delete;
pub(crate) mod filters;
mod list_reading;
pub(crate) mod folders;
mod footer;
mod look_pages;
mod registry;
mod small_pages;
#[cfg(test)]
mod window_tests;
mod security;
pub(crate) mod vacation;
#[cfg(test)]
mod flows_tests;
#[cfg(test)]
mod phase3_tests;
/// The settings search matcher (Bulwark's `matchesAllWords`), shared with the admin sidebar's search.
pub(crate) use catalog::matches_all_words;
pub mod commit;

/// The tests' fonts: the system's, or with `MDMAIL_TEST_UI_FONTS=<file>;<file>…` only those
/// files for every face. Linux runners draw the interface with DejaVu Sans, wider than Segoe UI:
/// `MDMAIL_TEST_UI_FONTS=…/DejaVuSans.ttf;…/DejaVuSans-Bold.ttf` measures as they do.
#[cfg(test)]
pub(crate) fn test_gfx() -> mdshared_ui::gfx::Gfx {
    use std::sync::OnceLock;
    static FONTS: OnceLock<Option<mdshared_text::FixedFonts>> = OnceLock::new();
    let fonts = FONTS.get_or_init(|| {
        let list = std::env::var("MDMAIL_TEST_UI_FONTS").ok().filter(|l| !l.trim().is_empty())?;
        let paths: Vec<std::path::PathBuf> = list.split(';').map(|p| std::path::PathBuf::from(p.trim())).collect();
        let refs: Vec<&std::path::Path> = paths.iter().map(|p| p.as_path()).collect();
        Some(mdshared_text::fixed_fonts(&refs).expect("MDMAIL_TEST_UI_FONTS: font files"))
    });
    match fonts {
        Some(fonts) => mdshared_ui::gfx::Gfx::with_fonts(fonts),
        None => mdshared_ui::gfx::Gfx::new(),
    }
}

/// Whether the tests draw with DejaVu Sans: named in `MDMAIL_TEST_UI_FONTS`, or the system's
/// fonts on Linux (its runners draw the interface with DejaVu Sans).
#[cfg(test)]
pub(crate) fn test_fonts_are_dejavu() -> bool {
    match std::env::var("MDMAIL_TEST_UI_FONTS").ok().filter(|l| !l.trim().is_empty()) {
        Some(list) => list.to_ascii_lowercase().contains("dejavusans"),
        None => cfg!(target_os = "linux"),
    }
}

/// The pages' test fixtures for the window's tests, which drive keys through its dispatcher.
#[cfg(test)]
pub(crate) mod test_pages {
    use super::*;

    /// Page `tab_id` with the shared fixture account's settings.
    pub(crate) fn page(tab_id: &str) -> Page { super::tests::white_boxes_fixture_page(tab_id) }

    /// Lays `p` out as the window does (focus and the menus' anchors need its rows placed).
    pub(crate) fn lay_out(p: &mut Page) {
        let mut gfx = test_gfx();
        super::window_tests::draw_in_window(p, &mut gfx, 1280, 800, false, &Metrics::DEFAULT);
    }

    /// The page with form `name` of `phase3_tests::ENDED_FORMS` open.
    pub(crate) fn ended_form(name: &str) -> Page { super::phase3_tests::open_ended_form(name) }

    /// Focuses row `key` of `p` (laid out first).
    pub(crate) fn focus(p: &mut Page, key: &str) {
        lay_out(p);
        let i = p.row_by_key(p.tab_id(), key).unwrap_or_else(|| panic!("{}: no row {key}", p.tab_id()));
        assert!(p.form.focus_row(p.control_id(i)), "{key}: focusable");
    }

    /// The key of the row the keyboard is on, `p` laid out first (a control asked to be focused
    /// is focused by its layout).
    pub(crate) fn focused_key(p: &mut Page) -> Option<String> {
        lay_out(p);
        p.form.focus_id().and_then(|id| p.form_row_index(id)).and_then(|i| p.rows.get(i)).map(|r| r.key.clone())
    }

    /// Every form of `phase3_tests::ENDED_FORMS`: its name, its commit's key and its Cancel's.
    pub(crate) fn ended_forms() -> Vec<(&'static str, &'static str, &'static str)> {
        super::phase3_tests::ENDED_FORMS.iter().map(|f| (f.name, f.commit, f.cancel)).collect()
    }

    /// Focuses text row `key` of `p` and types `text` into it, as the keyboard does.
    pub(crate) fn type_into(p: &mut Page, key: &str, text: &str) {
        focus(p, key);
        let id = p.control_id(p.row_by_key(p.tab_id(), key).unwrap());
        p.outcome(Outcome::Changed { id, value: FormValue::Text(text.into()) });
    }

    /// Types a name into a credential form's name field (its Create waits for one).
    pub(crate) fn name_credential(p: &mut Page, commit: &str) {
        if let Some(field) = commit.strip_suffix(".create").filter(|k| k.starts_with("server.sec.")) {
            type_into(p, &format!("{field}.desc"), "Laptop");
        }
    }

    /// The field of the form whose commit is row `commit`: the nearest one above it a key
    /// reaches (a text, a password, a switch or a choice with choices), `None` for a form
    /// without one.
    pub(crate) fn field_of(p: &Page, commit: &str) -> Option<String> {
        let i = p.row_by_key(p.tab_id(), commit)?;
        p.rows[..i].iter().rev().take_while(|r| r.kind != "section" || r.key.is_empty() && r.label.is_empty())
            .find(|r| !r.key.is_empty() && matches!(r.kind.as_str(), "text" | "password" | "toggle" | "select")
                && !(r.kind == "select" && r.options.is_empty()))
            .map(|r| r.key.clone())
    }

    /// Presses footer `key`'s `slot` (its Cancel or its commit) by the keyboard, as the m04
    /// tests do: the act it gives.
    pub(crate) fn press_footer(p: &mut Page, key: &str, slot: Slot) -> Act {
        lay_out(p);
        let fi = p.form_index(p.row_by_key(p.tab_id(), key).unwrap_or_else(|| panic!("{key}: no row"))).unwrap();
        let id = p.form.rows()[fi].id().unwrap();
        assert!(p.form.focus_row(id));
        let back = Mods { shift: slot == Slot::Cancel, ..Default::default() };
        for _ in 0..3 {
            if p.form.focus_slot() == Some((id, slot)) { break; }
            p.form.key(&KeyName::Tab, back, None);
        }
        assert_eq!(p.form.focus_slot(), Some((id, slot)), "{key}");
        let o = p.form.key(&KeyName::Enter, Mods::default(), None);
        p.outcome(o)
    }
}

/// The shaped text route of a pointer event: its time, the window's Gfx and the scale.
pub type TextPtr<'a> = Option<(std::time::Instant, &'a mut mdshared_ui::gfx::Gfx, f32)>;

/// The page list's width and its rows' height.
pub const NAV_W: f32 = 200.0;
const NAV_ROW: f32 = 34.0;
/// A group label's block (kit `.pane-label`: padding 12 above and 4 below an 11 px line of 14).
const NAV_HEAD: f32 = 30.0;
/// The page's title row, its side margin and the rows' column width at most.
const TITLE_H: f32 = 64.0;
const PAGE_PAD: f32 = 30.0;
use registry::metrics::{self as rd, COLUMN as COLUMN_W, SCROLLBAR_LANE};
/// The room two whole rows and their separation take: less than this under a page's header and
/// the header scrolls away with the rows.
const TOGETHER_ROWS: f32 = 2.0 * rd::CONTROL_ROW + 16.0;
/// A blank, non-focusable group gives inline forms a scrollable tail.
const FORM_TAIL: &str = "";
const AI_MEMORY_NOTE: &str = "ai.memory.about";
// The toolkit's dropdown text leaves room for the left inset and chevron.
const DROPDOWN_CHROME: f32 = 36.0;
/// The widest overflow menu a Settings row opens, for what an open one may cover.
const POPUP_MENU_MAX_W: f32 = 300.0;

fn scale_rect(r: Rect, factor: f32) -> Rect {
    Rect::new(r.x * factor, r.y * factor, r.w * factor, r.h * factor)
}

#[derive(PartialEq, Eq)]
struct WrappedSetting {
    key: String,
    label_rows: usize,
    help_rows: usize,
    pad_help: bool,
    /// The first of the label's rows above its control is a padded (help-height) row (`stacked_rows`).
    pad_label: bool,
    dropdown: bool,
    above_control: bool,
    wrap_choice: bool,
}

fn quantity_setting(key: &str) -> bool {
    settings::is_retention_key(key) || key.starts_with("calendar.alert:") || matches!(key,
        "dateFormat" | "dateLocale" | "timeFormat" | "firstDayOfWeek" | "externalContentPolicy" | "readReceiptResponse"
        | "fontSize" | "mailOverrideStyles" | "accentCustom" | "menuShadow" | "plainTextFont" | "readingWidth" | "mailTextScale" | "mailMinFontSize" | "toastDuration"
        | "mvUnreadSectionSize" | "emailsPerPage" | "markAsReadDelay" | "sendDelaySeconds"
        | "defaultEventLength" | "calendarDayStartHour" | "calendarDayEndHour" | "calendarHoverPreview")
}

/// The widest a drop-down may be in a form column `width` wide: inside its row's padding.
fn dropdown_room(width: f32) -> f32 {
    (width - 2.0 * mdshared_ui::settings::INLINE_ROW_PAD_X - 4.0).floor().max(40.0)
}

fn choice_index(row: &SettingRow) -> usize {
    (row.index.max(0) as usize).min(row.options.len().saturating_sub(1))
}

/// Where the option at `choice` of the options `before` is among the options `now`: the same
/// position when the options are unchanged, else the one option that says the same; `None` when
/// it is gone or not one of a kind (the row's own selection then stands).
fn same_choice(before: &[String], choice: usize, now: &[String]) -> Option<usize> {
    let label = before.get(choice)?;
    if before == now { return Some(choice); }
    let mut at = now.iter().enumerate().filter(|(_, option)| *option == label).map(|(i, _)| i);
    match (at.next(), at.next()) {
        (Some(i), None) => Some(i),
        _ => None,
    }
}

/// The inline form's style, as the settings mockups draw it (kit `.set-row`, `.seg.neutral`,
/// `.dropdown`). The sizes are fixed; the colours follow the palette, so they are given when it
/// is known (`draw_page`, every frame; a change of colour lays nothing out again).
fn form_style(pal: Option<&Palette>) -> Style {
    let mut style = Style::CLASSIC;
    style.backdrop = 0.0;
    style.caps_headings = false;
    // the mockups' grey pill (kit `.seg.neutral`), not the accent
    style.neutral_segments = true;
    style.on_pill = true;
    // round 3 (`.rd-row { padding: 11px 14px; min-height: 48px }`), the same on every page: a
    // row with a 31 px control is 53 high, one with a help line 56; the headings start where the mockups' do
    // already (no inset)
    style.row_pad_y = Some(rd::ROW_PAD_Y);
    style.row_pad_y_help = Some(rd::ROW_PAD_Y_HELP);
    // round 3's controls, switch, label and least row (`registry::metrics`)
    style.row_min_h = Some(rd::ROW_MIN);
    style.control_h = Some(rd::CONTROL_H);
    style.switch_size = Some((rd::SWITCH_W, rd::SWITCH_H));
    style.label_face = Some((rd::LABEL_FACE, rd::LABEL_SIZE));
    style.text_w = Some(rd::FIELD_W);
    // kit `.set-row .ctl .dropdown { min-width: 200px }`
    style.dropdown_width = Some(rd::DROPDOWN_MIN);
    // a layout preview's label area 34 high (the mock), one more than the toolkit's 16 + 6 + 11
    style.layout_label_h = Some(17.0);
    if let Some(pal) = pal {
        // kit `.seg`: --popup inside --popup-line; `.dropdown`: --field inside --line
        style.segment_track = Some((pal.popup, pal.popup_line));
        style.dropdown_colours = Some((pal.field, pal.line));
    }
    style
}

/// The section card corner radius shared by Appearance (`mdshared_ui::settings::Form`) and
/// every custom-drawn settings card.
pub(super) const CARD_RADIUS: f32 = mdshared_ui::settings::INLINE_CARD_RADIUS;
const FORM_HELP_SIZE: f32 = 11.5;
/// The toolkit's room between a label and its control (an inline row's label width).
const LABEL_GAP: f32 = 12.0;

/// The line a stacked label's Advanced tag takes under the label: the 16 px tag and 4 px above.
const STACKED_TAG_LINE: f32 = 20.0;

use registry::advanced_tag_width;
// Each in-card note row's height (the one row rule: `registry::metrics`).
const NOTE_ROW_HEIGHT: f32 = rd::NOTE_ROW;
const WRAPPED_HELP_TOP: f32 = 1.0;
const WRAPPED_HELP_BOTTOM: f32 = 5.0;

/// How many note rows a label standing above its control takes (with what stands with it: a
/// long choice, its Advanced tag, a help line above the control), `height` high: inside its
/// rows, at least [`STACK_TOP`] under their top and [`STACK_BOTTOM`] over their end, where the
/// control's row starts (its padding then keeps the label 13 px over the control). The one
/// measure of a stacked label on every page.
fn stacked_rows(height: f32) -> (usize, bool) {
    note_rows_for(height + STACK_TOP + STACK_BOTTOM)
}

/// The least rows that are `need` high together: plain note rows, or a padded (help-height)
/// row and plain ones after it, whichever is lower; and whether the first is padded.
fn note_rows_for(need: f32) -> (usize, bool) {
    if need <= 0.0 { return (0, false); }
    let plain = (need / NOTE_ROW_HEIGHT).ceil().max(1.0);
    let padded = ((need - rd::HELP_ROW) / NOTE_ROW_HEIGHT).ceil().max(0.0) + 1.0;
    if rd::HELP_ROW + (padded - 1.0) * NOTE_ROW_HEIGHT < plain * NOTE_ROW_HEIGHT { (padded as usize, true) } else { (plain as usize, false) }
}
/// A stacked label's least room above its first line in its rows, and under its last line
/// (it stands at the end of its rows, next to its control).
const STACK_TOP: f32 = 4.0;
/// AI Assistant's Save footer: its button and 8 px above and below.
const AI_FOOTER: f32 = rd::INLINE_BUTTON_H + 16.0;
/// A page shorter than this with a Save footer keeps its title on one line, raised.
const TIGHT_PAGE_H: f32 = 280.0;
const TIGHT_TITLE_RAISE: f32 = 14.0;
const STACK_BOTTOM: f32 = 2.0;
/// The least room an API key's field keeps for the key itself beside its Show word.
const KEY_TEXT_MIN: f32 = 96.0;

/// The rows a help paragraph `height` high takes under its control's row, and whether the first
/// is a padded (help-height) row: plain note rows, or a padded row and plain ones after it,
/// whichever is the least height that holds the paragraph with its room above and below (no
/// whole empty row under a paragraph that a padded row would hold).
fn boxed_help_rows(height: f32) -> (usize, bool) {
    if height <= 0.0 { return (0, false); }
    note_rows_for(height + WRAPPED_HELP_TOP + WRAPPED_HELP_BOTTOM)
}

/// The section card fill shared by Appearance (`mdshared_ui::settings::Form`) and every
/// custom-drawn settings card or overlay: white/field on light themes, bar on dark themes.
pub(super) fn card_fill(pal: &Palette) -> mdshared_ui::gfx::Rgb {
    if pal.dark { pal.bar } else { pal.field }
}

/// Draws a standalone card using the same corner radius, fill and border weight as
/// Appearance's section boxes.
pub(super) fn draw_card_box(p: &mut Painter, rect: Rect, fill: mdshared_ui::gfx::Rgb, line: mdshared_ui::gfx::Rgb) {
    p.frame(rect, CARD_RADIUS, fill, line);
}

/// Rounds the top two corners of a card that begins mid-group without disturbing the row's
/// interior text or controls.
pub(super) fn draw_card_top_edge(p: &mut Painter, pal: &Palette, card: Rect, fill: mdshared_ui::gfx::Rgb) {
    let r = CARD_RADIUS;
    for x in [card.x, card.right() - r] {
        let corner = Rect::new(x, card.y, r, r);
        let clip = p.clip(corner);
        p.fill(corner, pal.page);
        p.frame(card, r, fill, pal.line);
        p.restore(clip);
    }
    p.fill(Rect::new(card.x + r, card.y, (card.w - 2.0 * r).max(0.0), 1.0), pal.line);
}

/// Rounds the bottom two corners of a card that ends mid-group without disturbing the row's
/// interior text or controls.
pub(super) fn draw_card_bottom_edge(p: &mut Painter, pal: &Palette, card: Rect, fill: mdshared_ui::gfx::Rgb) {
    let r = CARD_RADIUS;
    for x in [card.x, card.right() - r] {
        let corner = Rect::new(x, card.bottom() - r, r, r);
        let clip = p.clip(corner);
        p.fill(corner, pal.page);
        p.frame(card, r, fill, pal.line);
        p.restore(clip);
    }
    p.fill(Rect::new(card.x + r, card.bottom() - 1.0, (card.w - 2.0 * r).max(0.0), 1.0), pal.line);
}

fn is_card_wrapped(row: &SettingRow) -> bool {
    matches!(row.kind.as_str(), "wrapped-label" | "wrapped-help" | "wrapped-memory" | "wrapped-above" | "wrapped-space")
        && row.text != "section"
}

fn is_plain_note(row: &SettingRow) -> bool {
    row.kind == "value" && row.text.is_empty() && row.desc.is_empty()
}

/// The help line of an action row (the toolkit draws `Row::help` on every row but an action;
/// `Form::describe_action` gives an action its line). Empty for none.
fn action_help(r: &SettingRow) -> String {
    match r.kind.as_str() {
        "textarea" if vacation::inline_editor(&r.key) => r.desc.clone(),
        "textarea" => lines_preview(&r.text, &r.desc),
        // the two-step setup's secret and link: the text itself, under the label
        "details" if matches!(r.key.as_str(), crate::security::TOTP_SECRET_KEY | crate::security::TOTP_URI_KEY) =>
            lines_preview(&r.text, &r.desc),
        "details" if r.key == "server.sec.shown" => r.desc.clone(),
        "details" if r.key == backup::STATUS => r.desc.clone(),
        "button" | "meter" | "identity" | "account-card" | "memory-note" | "contacts-item"
        | "folder-card" | "tag-card" | "calendar-days" => r.desc.clone(),
        _ => String::new(),
    }
}
/// The page title's size (tokens.css --text-display).

fn assistant_save_ink(pal: &Palette, ok: Option<bool>) -> mdshared_ui::gfx::Rgb {
    match ok {
        Some(false) => pal.danger,
        Some(true) if pal.dark => [125, 203, 146],
        Some(true) => [35, 115, 57],
        None => pal.muted,
    }
}

fn identity_items(flags: &[String]) -> Vec<MarkedItem<()>> {
    use crate::server_settings::{IDENT_DELETE, IDENT_SET_PRIMARY};
    let has = |f: &str| flags.iter().any(|x| x == f);
    let mut items = Vec::new();
    if has(IDENT_SET_PRIMARY) {
        items.push(Item::new((), "Set as primary").icon(crate::ui::icons::STAR).into());
    }
    // the row's red Delete, last: the shared delete dialog asks first (`server_settings::delete_prompt`)
    items.push(Item::new((), "Delete\u{2026}").icon(crate::ui::icons::DELETE).enabled(has(IDENT_DELETE)).danger());
    items
}

fn identity_action(row: &SettingRow, item: usize) -> Act {
    use crate::server_settings::{IDENT_DELETE, IDENT_SET_PRIMARY};
    let Some(id) = row.key.strip_prefix("server.ident.edit:") else { return Act::None };
    let has = |f: &str| row.options.iter().any(|x| x == f);
    if item == 0 && has(IDENT_SET_PRIMARY) {
        Act::Button(format!("server.ident.primary:{id}"))
    } else if item == usize::from(has(IDENT_SET_PRIMARY)) && has(IDENT_DELETE) {
        Act::Button(format!("server.ident.delete:{id}"))
    } else { Act::None }
}

/// Where to go when a user switches from one inline Settings editor to another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineEditorTarget {
    Contact(String),
    Folder(String),
    Calendar(calendar::Editor, String),
    CloseCalendar,
    /// Closing a changed editor (Escape, Cancel, ×): asked about like the calendar's, never dropped.
    CloseFolder,
    CloseContact,
    /// The multi-line editor open on page `.0`.
    CloseLines(String),
    /// A server form on page `page` whose own Save is `save` (a filter, a template, an address).
    CloseForm { page: &'static str, save: &'static str },
    /// The same form replaced by the press of `then` (another address, template or masked
    /// address opened, a masked address collapsed): pressed again after Save or Discard.
    /// `closes`: that press closes the form (its Cancel, the open masked address collapsed).
    ReplaceForm { page: &'static str, save: &'static str, then: String, closes: bool },
}

impl InlineEditorTarget {
    pub(super) fn page(&self) -> &str {
        match self {
            Self::Contact(_) | Self::CloseContact => settings::page::CONTACTS,
            Self::Folder(_) | Self::CloseFolder => settings::page::FOLDERS,
            Self::Calendar(..) | Self::CloseCalendar => settings::page::CALENDAR,
            Self::CloseLines(tab) => tab,
            Self::CloseForm { page, .. } | Self::ReplaceForm { page, .. } => page,
        }
    }

    /// Whether the question is about closing an editor (not replacing it with another).
    pub(in crate::ui) fn closes(&self) -> bool {
        matches!(self, Self::CloseCalendar | Self::CloseFolder | Self::CloseContact | Self::CloseLines(_) | Self::CloseForm { .. } | Self::ReplaceForm { closes: true, .. })
    }
}

/// What a change or a press asks of the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    None,
    Redraw,
    /// Back to the mail (Close, Escape).
    Close,
    /// A row's button, by its settings key.
    Button(String),
    /// A line for the status: what was refused or cannot be done.
    Say(String),
    /// A setting was saved: the window applies what it read at start (the theme, the density).
    Applied(String),
    /// A key the page does not use: the window's shortcuts may have it.
    Unused,
    CalendarSave(String, Value),
    ReplaceInline(InlineEditorTarget),
    /// A change on a server-backed page (`server_settings::edit`): the window writes it.
    Server(String, Value),
}

/// A chat transcript's Delete transcript… (by its id): the window asks before deleting.
pub const CHAT_DELETE: &str = "chat.delete:";

/// Said when a server row is changed before the page has read the server.
pub const SERVER_WAIT: &str = "Still reading this page from the server: try again in a moment.";

/// Said instead of [`SERVER_WAIT`] when the read failed: nothing is being read any more.
pub const SERVER_FAILED: &str = "This page could not be read from the server: use Retry on the page.";

/// The parts of pages whose rows come from the server, in part or whole (`server_settings::rows`),
/// each read by `server_settings::load` under its own name.
/// Opens Account scrolled to Your addresses (a fixed `catalog::deep_link` entry), for `open_id`.
pub const YOUR_ADDRESSES: &str = "your-addresses";

pub const SERVER_PARTS: [&str; 10] = ["account", "addresses", "composing", "security", "organize", "filters", "vacation", "recover", "calendars", "addressbooks"];

/// The server-backed parts of page `id` (`settings::PAGES`), in the page's order.
pub fn server_parts(id: &str) -> Vec<&'static str> {
    settings::page_def(id).map(|d| d.parts.iter().map(|p| p.tab).filter(|t| SERVER_PARTS.contains(t)).collect()).unwrap_or_default()
}

/// Whether page `id` shows rows from the server.
pub fn server_tab(id: &str) -> bool { !server_parts(id).is_empty() }


/// A multi-line row being edited: the text in a text area, with Save and Cancel under it.
pub struct Lines {
    /// The row's settings key and its page: a rebuilt page finds the row by them.
    pub key: String,
    pub tab: String,
    pub label: String,
    pub desc: String,
    pub area: TextArea,
    /// The server script this buffer was opened from, even if the page has reloaded since.
    pub script_before: Option<String>,
    pub saving: Option<std::sync::Arc<()>>,
    /// Where the text (inside its frame), its outer frame and the buttons were drawn.
    pub rect: Rect,
    pub(super) frame: Rect,
    pub save: Rect,
    pub cancel: Rect,
    pub hover: Option<bool>,
    header: LinesHeader,
    text_viewport: Option<(f32, f32, f32)>,
    /// The text the row held when the editor opened: anything else is unsaved.
    pub original: String,
    /// Typed into (a multi-line setting, not a read-only view).
    pub editable: bool,
    /// The account the page was opened for: a draft is never applied to another one.
    pub login: Option<String>,
    /// The page's server data had been read when the draft was put aside: saving it from
    /// another page does not wait for a read again.
    pub ready: bool,
}

impl Lines {
    /// Typed into and not saved yet.
    pub fn dirty(&self) -> bool { self.editable && unify(self.area.text()) != unify(&self.original) }

    /// A secret shown or typed in Settings (an app password, a two-step secret, a private key):
    /// never kept as a draft after Settings is left.
    pub fn secret(&self) -> bool { self.key.starts_with("server.sec.") && self.key != "server.sec.pk.key" }

    fn text_area(&mut self, p: &mut Painter, rect: Rect, text: f32, focused: bool) -> Area {
        let area = Area::new(rect, Face::Ui, text, p.scale);
        let viewport = (rect.w, rect.h, p.scale);
        if self.text_viewport.replace(viewport) != Some(viewport) && focused {
            if let Some(line) = self.area.caret_line_box(p.gfx, area) {
                let dy = reveal_delta(line, rect);
                if dy != 0.0 { self.area.wheel(p.gfx, area, (rect.cx(), rect.cy()), (0.0, -dy)); }
            }
        }
        area
    }
}

#[derive(Default)]
struct LinesHeader {
    rect: Rect,
    overflow: f32,
    /// The page's header scrolls away with the rows (`Page::wheel`) by up to this much: there
    /// is too little room under it for two rows.
    together: Option<f32>,
    /// The form control the keyboard was on when the header was last laid out.
    focus: Option<u32>,
    /// The text field being typed in when the header was last laid out, a hash of its text
    /// (never a copy: it may be a key) and the page's size and header height then: the header
    /// makes way when any of them changes (a new field, an edit, a resize or another text
    /// size), not on every frame the field keeps the keyboard (scrolling back up to the heading
    /// then holds).
    typing: Option<(u32, u64, [u32; 3])>,
    // Start with the editor's label and help in view. Scroll up to read the page heading.
    // Page headers (`from_top`) start at the top so the title and disclosure stay visible.
    from_end: f32,
    from_top: bool,
}

impl LinesHeader {
    fn from_top() -> Self { Self { from_top: true, ..Self::default() } }

    fn offset(&self) -> f32 {
        if self.from_top { self.from_end } else { self.overflow - self.from_end }
    }

    fn layout(&mut self, page: Rect, content_end: f32, visible_end: f32) {
        self.rect = Rect::new(page.x, page.y, page.w, visible_end - page.y);
        self.overflow = (content_end - visible_end).max(0.0);
        self.from_end = self.from_end.min(self.together.unwrap_or(self.overflow).max(self.overflow));
    }

    /// Scrolls the header with the rows: down, the header goes first; up, it comes back once
    /// the rows are at their top. The part of `dy` left for the rows.
    fn wheel_together(&mut self, dy: f32, rows_at_top: bool) -> Option<f32> {
        let max = self.together?;
        if dy > 0.0 && self.from_end < max {
            let take = dy.min(max - self.from_end);
            self.from_end += take;
            return Some(dy - take);
        }
        if dy < 0.0 && rows_at_top && self.from_end > 0.0 {
            self.from_end = (self.from_end + dy).max(0.0);
            return Some(0.0);
        }
        None
    }

    fn draw_bar(&self, p: &mut Painter, pal: &Palette) {
        if let Some((track, thumb)) = mdshared_ui::scroll::scrollbar(self.rect,
            self.rect.h + self.overflow, self.rect.h, self.offset()) {
            mdshared_ui::scroll::draw_scrollbar(p, pal, track, thumb, false);
        }
    }

    fn wheel(&mut self, x: f32, y: f32, dy: f32) -> bool {
        if !self.rect.contains(x, y) { return false; }
        let delta = if self.from_top { dy } else { -dy };
        let next = (self.from_end + delta).clamp(0.0, self.overflow);
        std::mem::replace(&mut self.from_end, next) != next
    }
}

struct LinesLayout {
    heading_y: f32,
    frame: Rect,
    save: Option<&'static str>,
    cancel: &'static str,
    hint: String,
    hint_rect: Rect,
    hint_stacked: bool,
}

/// A multi-line text that only fills in its section's form (the reply, an address, a template,
/// the AI page, a public key): its editor says Done, and the hint names the Save that stores it.
/// None for an editor whose Save writes (Trusted senders, the filter script).
fn nested_editor(key: &str) -> Option<&'static str> {
    Some(if key.starts_with("server.vacation.") || key.starts_with("server.ident.f.") { "Saved with the section's Save" }
        else if key.starts_with("server.tpl.") { "Saved with the template's Save" }
        else if key.starts_with("ai.") { "Saved with the page's Save" }
        else if key == "server.sec.pk.key" { "Added with Add public key" }
        else { return None })
}

/// Move only as far as necessary to fit a line or control in the scroll viewport.
fn reveal_delta(rect: Rect, viewport: Rect) -> f32 {
    if rect.y < viewport.y { (rect.y - viewport.y).floor() }
    else if rect.bottom() > viewport.bottom() { (rect.bottom() - viewport.bottom()).ceil() }
    else { 0.0 }
}

/// Line ends as the editor keeps them: a CRLF script or message is not "changed" on opening.
fn unify(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('\r') { text.replace("\r\n", "\n").into() } else { text.into() }
}

/// The device's trusted list after its editor's Save, as the address book path does it: what was
/// added and removed against the list the editor opened from (`opened`), applied to the list as it
/// is now (`now`). An address trusted or removed elsewhere meanwhile keeps that change.
fn rebase_trusted(opened: &str, typed: &str, now: &[String]) -> String {
    let opened = crate::trust::parse_list(&unify(opened));
    let (add, remove) = crate::trustbook::text_changes(&opened, typed);
    let mut out: Vec<String> = now.iter().filter(|a| !remove.contains(a)).cloned().collect();
    for a in add { if !out.contains(&a) { out.push(a); } }
    crate::trust::list_text(&out)
}

#[cfg(test)]
#[test]
fn a_stale_trusted_senders_editor_keeps_changes_made_meanwhile() {
    let now = vec!["ann@example.test".to_owned(), "agent@example.test".to_owned()];
    // opened with ann and bob; the assistant then trusted agent@ and stopped trusting bob@
    let saved = rebase_trusted("ann@example.test\r\nbob@example.test", "ann@example.test\nbob@example.test\ncarol@example.test", &now);
    let saved = crate::trust::parse_list(&saved);
    assert_eq!(saved, ["ann@example.test", "agent@example.test", "carol@example.test"]);
    // a line the user deleted goes, even if the list changed meanwhile
    let saved = crate::trust::parse_list(&rebase_trusted("ann@example.test\nbob@example.test", "bob@example.test", &now));
    assert_eq!(saved, ["agent@example.test"]);
}

/// A save of every draft in progress: the page and search to come back to, the drafts left.
/// `forms`: the server sections whose Save this run has already asked for.
struct SaveRun { back: String, query: String, ready: bool, queue: Vec<Lines>, forms: Vec<&'static str>, inline: Vec<&'static str>,
    /// The search an editor was opened from: given back when the save ends.
    search_return: Option<(String, String)> }

/// The pages that edit in place, in their saving order (`PageSpec::inline`).
fn inline_pages() -> impl Iterator<Item = &'static str> {
    let mut pages: Vec<(u8, &'static str)> = registry::SPECS.iter().filter_map(|s| s.inline.map(|i| (i.order, s.id))).collect();
    pages.sort_by_key(|&(order, _)| order);
    pages.into_iter().map(|(_, id)| id)
}

/// What Settings holds that is not saved: multi-line drafts and the AI page's form (with the
/// form as it was read). In memory only, and only for the account it was typed for.
#[derive(Default)]
pub struct Unsaved {
    login: Option<String>,
    drafts: Vec<Lines>,
    ai: Option<(crate::assistant::config::Settings, crate::assistant::config::Settings)>,
    inline: InlineDrafts,
}

#[derive(Default)]
struct InlineDrafts {
    contacts: contacts::View,
    folders: Option<(folders::View, String, String)>,
    calendar: calendar::Draft,
}

/// Keys whose value lives in the assistant's file or the keystore (`Settings::set` saves
/// `ai::Config` for them): never changed from a page built without the keystore.
pub fn needs_store(key: &str) -> bool {
    key.starts_with("ai.") || key == "admin.key"
}

/// Keys whose change reaches Windows (`desktop::setting_changed`).
pub fn needs_system(key: &str) -> bool { key == "desktop.startAtLogin" }

/// The pages shown: the AI and admin pages only with the keystore.
pub fn shown_tabs(all: Vec<SettingTab>, store: bool) -> Vec<SettingTab> {
    all.into_iter().filter(|t| store || !matches!(t.id.as_str(), crate::settings::page::AI)).collect()
}

/// What the session Settings shows offers (settings-plan.md §3 gates, L11). Read from the
/// account's JMAP session when Settings opens; `None` on the page (the demo, no session yet)
/// keeps every page: a page is only hidden once the session says it is missing, so a late
/// answer never takes a page away and puts it back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    pub sieve: bool,
    pub vacation: bool,
    pub calendars: bool,
    pub contacts: bool,
    pub files: bool,
    /// Stalwart's management capability (`urn:stalwart:jmap`), which the archive is read through.
    pub stalwart: bool,
    /// A browser (OAuth) sign-in: a missing Stalwart capability may be its scope, which signing
    /// in again with a password fixes, so Recover deleted items stays listed.
    pub oauth: bool,
}

impl Caps {
    /// Read from the shown account's `accountCapabilities` (Stalwart v1.2.4 lists
    /// `urn:stalwart:jmap` only there, never in the session-level capabilities).
    pub fn from_session(session: &serde_json::Value, account: &str, oauth: bool) -> Caps {
        let has = |cap: &str| crate::jmap::account_supports(session, cap, account)
            || (cap == "urn:stalwart:jmap" && crate::security::management_capability(session, account).is_some());
        Caps {
            sieve: has("urn:ietf:params:jmap:sieve"),
            vacation: has("urn:ietf:params:jmap:vacationresponse"),
            calendars: has(crate::calendar::CAL),
            contacts: has("urn:ietf:params:jmap:contacts"),
            files: has(crate::files::CAP),
            stalwart: has("urn:stalwart:jmap"),
            oauth,
        }
    }

    /// Why page `id` is left out of the list, or None when it is listed. Password & sign-in is
    /// never hidden (the admin key lives there; its own rows say why and offer to sign in again).
    /// `unlicensed`: the server answered that the archive needs an Enterprise licence.
    pub fn hidden_reason(&self, id: &str, unlicensed: bool) -> Option<&'static str> {
        use crate::settings::page;
        match id {
            page::FILTERS if !self.sieve => Some("This server does not offer mail filters (Sieve) to this account."),
            page::VACATION if !self.vacation && !self.sieve => Some("This server does not offer an automatic out-of-office reply to this account."),
            page::CALENDAR if !self.calendars => Some("This server does not offer calendars to this account."),
            page::CONTACTS if !self.contacts => Some("This server does not offer contacts to this account."),
            page::FILES if !self.files => Some("This server does not offer file storage to this account."),
            page::RECOVERY if unlicensed => Some(crate::server_settings::UNLICENSED),
            page::RECOVERY if !self.stalwart && !self.oauth => Some("This server does not keep deleted items for recovery."),
            _ => None,
        }
    }
}

/// The id bit of a note row and of a read-only value row (`form_row`): ids no control row has.
pub const NOTE_ID: u32 = 1 << 20;
pub const VALUE_ID: u32 = 1 << 21;
const AI_MODEL: u32 = 1 << 22;
const CHILD_ID: u32 = 1 << 23;
const EDITOR_ID: u32 = 1 << 24;
/// A model combo row (`ai.c.<id>.model`, `.claudeModel`, `.addModel`).
fn is_ai_model(key: &str) -> bool {
    matches!(ai::conn_field(key), Some((_, "model" | "claudeModel" | "addModel")))
}

/// A settings row as the form's row; `id` is its index in the page (with `NOTE_ID` or `VALUE_ID`
/// for a note or a read-only value), with a separate range for child marks. The Claude model ID is fixed.
pub fn form_row(id: u32, r: &SettingRow) -> Option<Row> {
    if let Some(row) = vacation::form_row(id, r) { return Some(row); }
    if r.kind == "vacation-forward-save" { return None; }
    let id = if catalog::dependency(&r.key).is_some() { id | CHILD_ID } else { id };
    Some(match r.kind.as_str() {
        "wrapped-filter-toolbar" | "wrapped-filter-space" => Row::header(" "),
        // an API key's Test connection under its field (`Page::tests_below`)
        "wrapped-ai-test" | "wrapped-ai-show" => Row::action(id, "", r.text.clone()),
        "wrapped-label" | "wrapped-help" | "wrapped-memory" | "wrapped-above" | "wrapped-space" if r.text == "section" => Row::header(" "),
        "wrapped-help" | "wrapped-label" | "wrapped-above" | "wrapped-memory" if r.text == "padded" => Row::text(VALUE_ID | id, String::new(), String::new()).help(" "),
        "wrapped-label" | "wrapped-help" | "wrapped-memory" | "wrapped-above" | "wrapped-space" | "folder-swatches" =>
            Row::text(NOTE_ID | id, String::new(), String::new()),
        "empty" => Row::text(VALUE_ID | id, String::new(), String::new()).help(" "),
        "section" | "filter-space" => Row::header(r.label.clone()),
        "filter-code" => return None,
        "toggle" | "account-folder" => Row::toggle(id, r.label.clone(), r.on).help(r.desc.clone()),
        "model" => Row::toggle(id, r.label.clone(), r.on),
        "select" if !r.options.is_empty() => {
            let opts: Vec<&str> = r.options.iter().map(|o| o.as_str()).collect();
            Row::choice(id, r.label.clone(), &opts, choice_index(r)).help(r.desc.clone())
        }
        "text" | "password" => {
            let field = ai::conn_field(&r.key).map(|(_, field)| field);
            let placeholder = match (r.key.as_str(), field) {
                (_, Some("base")) => "https://…/v1",
                (_, Some("key")) => "sk-…",
                (_, Some("model" | "addModel")) => "Model name",
                (_, Some("claudeModel")) => crate::assistant::config::DEFAULT_CLAUDE_MODEL,
                (_, Some("path")) => "Found automatically",
                ("server.sec.client.id", _) => "Client ID",
                ("server.sec.app.expires" | "server.sec.key.expires", _) => "YYYY-MM-DD",
                ("server.sec.app.ips" | "server.sec.key.ips", _) => "10.0.0.5, 192.168.1.0/24",
                ("ai.translateTo", _) => "English",
                (account::SEARCH_FOLDERS, _) => "Find a folder",
                (OTHER_ADDRESS_INPUT, _) => "you@example.com",
                _ => vacation::placeholder(&r.key),
            };
            let id = if is_ai_model(&r.key) { id | AI_MODEL } else { id };
            let row = Row::text(id, r.label.clone(), r.text.clone()).help(r.desc.clone()).placeholder(placeholder);
            if r.kind == "password" { row.secret() } else { row }
        }
        // a multi-line box comes later: the row says what it holds and opens nothing
        "textarea" => Row::action(id, r.label.clone(), if matches!(r.key.as_str(), crate::trust::TRUSTED_KEY | crate::trustbook::TEXT_KEY) { "Edit list\u{2026}" } else { "Edit\u{2026}" }).help(lines_preview(&r.text, &r.desc)),
        "details" if matches!(r.key.as_str(), crate::security::TOTP_SECRET_KEY | crate::security::TOTP_URI_KEY) =>
            Row::action(id, r.label.clone(), "Show").help(lines_preview(&r.text, &r.desc)),
        "details" if r.key == backup::STATUS => Row::action(id, r.label.clone(), "View details\u{2026}"),
        "details" => Row::action(id, r.label.clone(), if matches!(r.key.as_str(), crate::security::QR_KEY | "server.sec.shown") { "Show" } else { "View details" }),
        // a filter rule: on or off (its other parts are edited in the rule editor)
        "rule" => Row::toggle(id, r.label.clone(), r.on).help(r.desc.clone()),
        // an address: an action row with a help line, drawn by the form with its Edit button, its
        // Primary pill and its overflow button (`Form::show_with_controls`, `decorate`)
        // an account with nothing to do from its card (the shown account: its Sign out is the
        // page's own row) is a read-only card, not an empty button that takes Tab and does nothing
        "account-card" if account::card_is_static(r) => Row::text(VALUE_ID | id, r.label.clone(), String::new()).help(r.desc.clone()),
        "identity" | "account-card" | "contacts-item" => Row::action(id, r.label.clone(), r.text.clone()),
        "memory-note" => Row::action(id, r.label.clone(), "Delete").help(r.desc.clone()),
        "button" | "folder-card" | "tag-card" | "calendar-card" | "calendar-days" => Row::action(id, r.label.clone(), if r.text.is_empty() { "Open" } else { r.text.as_str() }),
        // a read-only value (the account's address): the label and its text, muted, no control
        // (`Form::show_as_value`, `decorate`); with no text it is a note ("Could not load from the
        // server", `Form::show_as_note`). Their ids are their own (`VALUE_ID`, `NOTE_ID`): the
        // form keeps a mark by id through `set_rows` and has no way to take one off, so a control
        // row that takes the place of a value (the server's rows coming in) is never read-only
        "value" if is_plain_note(r) => Row::text(NOTE_ID | id, r.label.clone(), String::new()),
        "value" => Row::text(VALUE_ID | id, r.label.clone(), r.text.clone()).help(r.desc.clone()),
        // a usage meter (Account > Storage usage): a row with its help line, its bar drawn over
        // the control by the page (`Page::draw_meters`, the mockups' `.progress`)
        "meter" => Row::action(id, r.label.clone(), "").help(r.desc.clone()),
        _ => return None,
    })
}

/// Without the keystore (the demo, the automation) the rows kept in it are not shown: the admin
/// key and its heading on Security.
pub fn without_store_rows(mut rows: Vec<SettingRow>, store: bool) -> Vec<SettingRow> {
    if !store {
        // the heading stays, with the reason: there is no key to enter and no Admin tab
        rows.retain(|r| r.key != "admin.key");
        for r in rows.iter_mut().filter(|r| r.kind == "section" && r.label == "Stalwart admin") {
            r.desc = "Admin needs the system keychain to keep an admin key. It is not available here (the demo or an automated run), so there is no Admin tab.".into();
        }
    }
    rows
}

/// A multi-line row's help: its first line and how many more, or its own help when empty.
fn lines_preview(text: &str, desc: &str) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    match lines.len() {
        0 => if desc.is_empty() { "Empty".into() } else { desc.to_string() },
        1 => lines[0].trim().to_string(),
        n => format!("{} (+{} more lines)", lines[0].trim(), n - 1),
    }
}

/// The line under a page's title (`docs/mockups/settings-*.html`).
pub fn subtitle(id: &str) -> &'static str { registry::spec(id).subtitle }

/// A page's icon in the list (the mockups' `set-item` icons, where the shell has one).
pub fn tab_icon(id: &str) -> &'static str { registry::spec(id).icon }

/// Whether `q` (lower case) names a page: by its label, or by an older name people still search
/// for (Filters were Rules).
pub fn page_matches(label: &str, q: &str) -> bool {
    catalog::matches_all_words(label, q) || (q.len() > 1 && catalog::matches_all_words(label, "filters") && catalog::matches_all_words("rules", q))
}

/// The rows of a page that match `q` (lower case), each with the section it is in; all of
/// them when `q` is empty or the page's own name matches.
pub fn filter_rows(rows: Vec<SettingRow>, q: &str, page: &str) -> Vec<SettingRow> {
    if q.is_empty() || page_matches(page, q) { return rows; }
    matching_rows(rows, q, &[], false)
}

fn matching_rows(rows: Vec<SettingRow>, q: &str, sections: &[&str], prefer_rows: bool) -> Vec<SettingRow> {
    let mut out = Vec::new();
    let mut section = None;
    let mut section_matches = false;
    let direct = prefer_rows && rows.iter().any(|row| row.kind != "section" && catalog::row_hit(row, q));
    let section_hit = |row: &SettingRow| catalog::matches_all_words(&row.label, q)
        || (!direct && sections.contains(&row.label.as_str()));
    let has_section_hit = rows.iter().any(|row| row.kind == "section" && section_hit(row));
    for row in rows {
        let hit = catalog::row_hit(&row, q);
        if row.kind == "section" {
            section_matches = section_hit(&row) || (!direct && !has_section_hit && hit);
            section = Some(row);
            if section_matches { out.extend(section.take()); }
        } else if section_matches || hit {
            out.extend(section.take());
            out.push(row);
        }
    }
    out
}

/// The value `Settings::set` takes for a form change of `r`.
pub fn stored_value(s: &Settings, r: &SettingRow, v: &FormValue) -> Value {
    match v {
        FormValue::Bool(on) => json!(if s.is_inverted(&r.key) { !on } else { *on }),
        FormValue::Choice(i) if r.key.starts_with("files:") => {
            crate::files_view::row_options(&r.key).and_then(|o| o.get(*i).map(|x| x.0.clone())).unwrap_or(Value::Null)
        }
        FormValue::Choice(i) => s.select_value(&r.key, *i as i32),
        FormValue::Number(n) => json!(n),
        FormValue::Text(t) => json!(t),
    }
}

/// A text row typed into and not yet applied: the form's id while the page is unchanged, and the
/// row's key and page, by which it is applied (a rebuilt page may have moved or dropped it).
#[derive(Clone)]
pub struct Typed {
    pub id: u32,
    pub key: String,
    pub tab: String,
    pub text: String,
}

impl std::fmt::Debug for Typed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Pending input can also come from password rows supplied by the server.
        f.debug_struct("Typed").field("id", &self.id).field("key", &self.key)
            .field("tab", &self.tab).field("text", &"<redacted>").finish()
    }
}

#[cfg(test)]
#[test]
fn assistant_rows_and_pending_edits_hide_keys_in_diagnostics() {
    let sentinel = "synthetic-debug-credential";
    let form = crate::assistant::config::Settings::from(crate::assistant::config::Slots { openai_key: sentinel.into(), anthropic_key: sentinel.into(), ..Default::default() });
    let rows = ai::rows(&form, &ai::View { all: true, ..Default::default() });
    assert!(rows.iter().any(|r| r.kind == "password"));
    assert!(!format!("{rows:?}").contains(sentinel));
    let pending = Typed { id: 0, key: "ai.c.openai.key".into(), tab: "ai".into(), text: sentinel.into() };
    assert!(!format!("{pending:?}").contains(sentinel));
    assert!(!format!("{form:?}").contains(sentinel));
}

fn row_of(kind: &str, key: String, label: &str, desc: &str, text: &str) -> SettingRow {
    SettingRow { kind: kind.into(), key, label: label.into(), desc: desc.into(), text: text.into(), ..Default::default() }
}

const OTHER_ADDRESSES_SECTION: &str = "other-address.section";
const OTHER_ADDRESS_INPUT: &str = "other-address.input";
const OTHER_ADDRESS_ADD: &str = "other-address.add";
const OTHER_ADDRESS_REMOVE: &str = "other-address.remove:";

/// The page's hand-hit buttons: they act on release over the one the press was on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SetHit { Nav(usize), Back, PageAccount, AiSave, AiSplit(ai_split::Hit), LinesSave, LinesCancel, Advanced, VacationEdit(usize), EditorClose }

#[derive(Default)]
struct AccountHeading {
    chooser: Rect,
    focused: bool,
    hovered: bool,
}

/// The settings view's state.
pub struct Page {
    pub tabs: Vec<SettingTab>,
    pub tab: usize,
    pub form: Form,
    form_tab: Option<usize>,
    /// The page's rows, by the form's id.
    pub rows: Vec<SettingRow>,
    disabled: std::collections::HashSet<String>,
    reveal_match: bool,
    security_focus: Option<String>,
    show_advanced: bool,
    calendar: calendar::View,
    advanced_rect: Rect,
    form_width: f32,
    fit_text_fields: bool,
    form_viewport: Option<(Rect, f32)>,
    form_heading: LinesHeader,
    account_heading: AccountHeading,
    match_flash: Option<usize>,
    scope_notes: std::collections::HashMap<String, catalog::Scope>,
    section_notes: std::collections::HashMap<String, catalog::Scope>,
    storage_statement: Option<catalog::StorageStatement>,
    storage_rect: Rect,
    storage_text_rect: Rect,
    /// The keystore may be read and written (a live session outside the automation).
    pub store: bool,
    /// The account page's lines.
    account: settings::Account,
    account_view: account::View,
    vacation_view: vacation::View,
    pub managed_accounts: Vec<SettingRow>,
    pub login: Option<String>,
    other_address_input: String,
    /// The new tag typed on the Folders page and the colour chosen for it, until Create makes it.
    pub tag_name: String,
    pub tag_colour: String,
    pub(crate) folders_view: folders::View,
    pub accounts_only: bool,
    /// The pointer is over this page in the list.
    pub hover: Option<usize>,
    /// A text row typed into and not yet applied: (id, text). Applied when the keyboard leaves
    /// it, on Enter and when the page or the view changes, not at each key.
    pending: Option<Typed>,
    nav: Vec<(usize, Rect)>,
    /// The list's scroll and its height when drawn.
    nav_scroll: f32,
    nav_area: Rect,
    nav_content: f32,
    nav_drag: Option<f32>,
    zoom: f32,
    wrapped: Vec<WrappedSetting>,
    /// The API key rows whose Test connection button goes under the field (`wrap_form_help`):
    /// the field and the button do not fit in the row together.
    tests_below: Vec<String>,
    /// The API key fields are too narrow to show their text beside their Show word (200% text in
    /// the smallest window): the word stands under the field, with Test connection.
    key_show_below: bool,
    /// The chosen page's row is scrolled into view at the next draw.
    nav_reveal: bool,
    /// The window is one pane wide (`layout::Responsive::single`), set before each draw: the list
    /// and the page take turns (the list first, a page's Back returns to it).
    pub single: bool,
    /// One pane wide: the list shows, not a page.
    back_list: bool,
    /// The list showed one pane wide and the page's rows were put away (applied, the open editor
    /// stashed, the form emptied): the page's rows are read again when a page shows.
    list_wiped: bool,
    /// The Back button over a page when one pane wide (after a draw).
    back: Rect,
    /// The page's title, drawn at the top left.
    pub title: String,
    /// How many lines the page's title took when last drawn (a long one wraps).
    title_lines: usize,
    /// Where the page's title ended when last drawn (its last line's bottom, as scrolled).
    title_end: f32,
    /// "Search settings" above the list, and whether the keyboard is in it.
    pub find: FramedField,
    pub find_input: FieldInput,
    pub find_focus: bool,
    find_escape: bool,
    /// Where the search field was drawn.
    pub find_rect: Rect,
    /// The search as last applied: the pages shown in the list (indexes into `tabs`).
    query: String,
    /// The system's contrast theme: the nav hover changes at once, and so does the form.
    hc: bool,
    shown: Vec<usize>,
    /// The server-backed rows' cache (a live session only; None in the demo and tests).
    pub srv: Option<crate::server_settings::Shared>,
    /// The session's capabilities (L11); None keeps every page.
    caps: Option<Caps>,
    /// The last input was the keyboard: a focus ring is shown.
    kb: bool,
    /// A multi-line row open for editing.
    pub lines: Option<Lines>,
    /// A button that asks to be pressed again to act (Reset), and until when.
    /// The page's server data has been read since it was shown: until then a server row's
    /// change is refused (it would be written over data the page has not seen).
    pub server_ready: bool,
    pub(super) server_loading: bool,
    pub(super) inbox_sync_supported: bool,
    deferred: Vec<Act>,
    /// When the Filters list was last read again on its own (`settings_filters_refresh`).
    pub(super) refreshed: Option<std::time::Instant>,
    pub ai_form: Option<crate::assistant::config::Settings>,
    /// The AI form as it was read or last saved: the form differs from it while unsaved.
    pub(super) ai_saved: Option<crate::assistant::config::Settings>,
    /// Multi-line editors typed into and not saved, put aside by a search or a page change
    /// (by settings key and page); one opens again when its row is shown.
    drafts: Vec<Lines>,
    save_run: Option<SaveRun>,
    pub ai_check: Option<(String, crate::assistant::sse::Cancel, std::sync::Arc<()>)>,
    pub(super) ai_feedback: std::collections::HashMap<String, (String, Option<bool>)>,
    /// The AI page's tab and selected connection.
    pub(super) ai_view: ai::View,
    ai_split: ai_split::Split,
    ai_reveal_focus: Option<u32>,
    ai_save: Rect,
    /// The × at a dedicated editor's heading (the template editor's; the filter editor keeps
    /// its own), where it was drawn and is pressed.
    editor_close: Rect,
    /// The pointer is over that × (its hover pill, as the filter editor's).
    editor_close_hover: bool,
    /// The row a dedicated editor was opened from (a filter, a template, or its New button),
    /// and its page (`load`).
    editor_opener: Option<(String, String)>,
    filters: filters::FilterList,
    contacts_view: contacts::View,
    editor_ids: std::collections::HashMap<String, u32>,
    /// Each row's control id (`update_form_rows`): its key's in `editor_ids`, else its place.
    row_ids: Vec<u32>,
    /// The page list entry or button a press is on, until the release.
    press: crate::ui::press::Press<SetHit>,
    sync_passphrase: zeroize::Zeroizing<String>,
    /// Text a field refused (the field model): kept in the field with its error until committed
    /// again or the page changes.
    refused: Vec<commit::Refused>,
    /// The search an editor was opened from: it shows again when the editor closes.
    /// (the query, the page of the editor)
    search_return: Option<(String, String)>,
    /// The text field the keyboard was last in (its page and key), before a press or a key took
    /// it elsewhere (a Cancel clicked, Tab to a button): keep editing puts the keyboard back there.
    last_text: Option<(String, String)>,
    /// The forms' footers on the page: each commit row and the Cancel it took in (`footer::join`).
    footers: Vec<footer::Footer>,
    /// Which footers take their short caption, as measured (`Page::fit_footers`).
    footer_fit: footer::Fit,
    /// The footers whose commit its page disabled, and why (`Page::hold_footers`).
    footer_hold: Vec<(String, String)>,
}

impl Page {
    pub fn new(store: bool, account: settings::Account) -> Page {
        let s = Settings::load();
        let mut tabs = shown_tabs(s.tab_models(), store);
        if !store && crate::ui::demo::mockups() && crate::automation::enabled() {
            tabs = s.tab_models();
        }
        let mut p = Page { tabs, tab: 0, form: Form::new("", vec![]), form_tab: None, rows: vec![], disabled: Default::default(), reveal_match: false, security_focus: None, show_advanced: true, calendar: Default::default(), advanced_rect: Rect::default(), form_width: COLUMN_W, fit_text_fields: false, form_viewport: None, form_heading: LinesHeader::from_top(), account_heading: Default::default(), match_flash: None, scope_notes: Default::default(), section_notes: Default::default(), storage_statement: None, storage_rect: Rect::default(), storage_text_rect: Rect::default(), store, account, account_view: Default::default(), vacation_view: Default::default(), managed_accounts: vec![], login: None, other_address_input: String::new(), tag_name: String::new(), tag_colour: "blue".into(), folders_view: Default::default(), accounts_only: false, hover: None, pending: None, nav: vec![], nav_scroll: 0.0, nav_area: Rect::default(), nav_content: 0.0, nav_drag: None, zoom: 1.0, wrapped: Vec::new(), tests_below: Vec::new(), key_show_below: false, title_end: 0.0, nav_reveal: true, single: false, back_list: true, list_wiped: false, back: Rect::default(), title: String::new(), title_lines: 1,
            find: FramedField::new().with_undo().with_icon(crate::ui::icons::SEARCH).with_placeholder("Search settings").with_quiet_edge(), find_input: crate::ui::textin::input("mdmail.field.settings-find"),
            find_focus: false, find_escape: false, find_rect: Rect::default(), query: String::new(), hc: false, shown: vec![], srv: None, caps: None, kb: false, lines: None, server_ready: false, server_loading: false, inbox_sync_supported: false, deferred: vec![],
            ai_form: None, ai_saved: None, drafts: vec![], save_run: None, ai_check: None, ai_feedback: Default::default(), ai_view: Default::default(), ai_split: Default::default(), ai_reveal_focus: None, ai_save: Rect::default(), editor_close: Rect::default(), editor_close_hover: false, editor_opener: None, filters: Default::default(), contacts_view: Default::default(), editor_ids: Default::default(), row_ids: Vec::new(), press: Default::default(), refreshed: None, sync_passphrase: Default::default(), refused: vec![],
            search_return: None, last_text: None, footers: Vec::new(), footer_fit: Default::default(), footer_hold: Vec::new() };
        p.find.set_escape_clears(true);
        p.shown = (0..p.tabs.len()).collect();
        p.load();
        p
    }

    /// The session's capabilities: pages it lacks leave the list (the one open stays until left).
    pub fn set_caps(&mut self, caps: Option<Caps>) {
        if self.caps == caps { return; }
        self.caps = caps;
        self.reshow();
    }

    /// Why page `id` is out of the list for this session, if it is.
    pub fn hidden_reason(&self, id: &str) -> Option<&'static str> {
        let caps = self.caps?;
        let unlicensed = self.srv.as_ref().is_some_and(|srv| {
            let k = srv.lock().unwrap_or_else(|e| e.into_inner());
            k.archive_unlicensed.as_deref().is_some_and(|a| a == k.account)
        });
        caps.hidden_reason(id, unlicensed)
    }

    /// Whether page `i` is listed without a search: not hidden, or the one open.
    fn listed(&self, i: usize) -> bool {
        i == self.tab || self.hidden_reason(&self.tabs[i].id).is_none()
    }

    /// The list without a search, again (the gates changed).
    fn reshow(&mut self) {
        if !self.query.is_empty() { return; }
        self.shown = (0..self.tabs.len()).filter(|&i| self.listed(i)).collect();
    }

    /// The page pinned under the list (About & updates) while no search is on.
    fn pinned_tab(&self) -> Option<usize> {
        if !self.query.is_empty() { return None; }
        self.tabs.iter().position(|t| t.id == settings::page::ABOUT)
    }

    /// The form row under `x, y` (inside the scrolling body), as the index `row_rect` takes.
    pub fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        let (x, y) = self.form_point(x, y);
        if !self.form.body_rect().contains(x, y) { return None; }
        (0..self.form.rows().len().saturating_sub(1)).find(|&i| self.form.rect_of_row(i).contains(x, y))
    }

    /// What besides row values a click can change: the focused row, the focus ring, the
    /// multi-line editor, an open dropdown. A click that leaves it as it was drew only its rows.
    pub fn click_state(&self) -> (Option<u32>, bool, bool, bool) {
        (self.form.focus_id(), self.kb, self.lines.is_some(), self.dropdown_open())
    }

    /// The form's rows now, copied.
    pub fn form_rows(&self) -> Vec<Row> { self.form.rows().to_vec() }

    /// The form's rows now.
    pub fn form_rows_ref(&self) -> &[Row] { self.form.rows() }

    /// Row `i` of the form as last drawn, scrolling included.
    pub fn row_rect(&self, i: usize) -> Rect { self.window_rect(self.form.rect_of_row(i)) }

    /// The form's scrolling body as last drawn, and its scrollbar's strip at the right edge.
    pub fn body_rect(&self) -> Rect { self.window_rect(self.form.body_rect()) }

    pub(super) fn form_text_scale(&self) -> f32 { self.zoom }

    pub(super) fn form_point(&self, x: f32, y: f32) -> (f32, f32) {
        (x / self.zoom, y / self.zoom)
    }

    pub(super) fn window_rect(&self, rect: Rect) -> Rect {
        scale_rect(rect, self.zoom)
    }

    pub(super) fn window_tip(&self, x: f32, y: f32) -> Option<mdshared_ui::tooltip::Over<String>> {
        let (x, y) = self.form_point(x, y);
        let mut tip = self.folder_tip(x, y).or_else(|| self.calendar_tip(x, y)).or_else(|| self.filter_tip(x, y))
            .or_else(|| self.editor_close_tip(x, y))?;
        tip.anchor = self.window_rect(tip.anchor);
        Some(tip)
    }

    /// Whether a dropdown's menu or a colour picker is open (the form says; only the menu's fade reads it).
    pub fn dropdown_open(&self) -> bool { self.form.popup_open() }

    /// Dismiss a form popup without choosing an item or moving focus.
    pub fn dismiss_popup(&mut self) -> bool {
        if !self.form.popup_open() { return false; }
        let _ = self.form.key_with_repeat(&KeyName::Escape, Mods::default(), None, false);
        !self.form.popup_open()
    }

    fn title_of(&self, id: &str) -> String { self.tabs.iter().find(|t| t.id == id).map(|t| t.label.clone()).unwrap_or_default() }

    /// The search field's text changed: the list keeps the pages with a match (in the page's
    /// name, or a row's label, help or choices), the page shows its matching rows, and the
    /// first page with a match opens when the one shown has none.
    pub fn search(&mut self, q: &str) {
        let q = q.trim().to_lowercase();
        if q == self.query { return; }
        self.flush_deferred();
        self.contacts_view.retain_draft();
        self.retain_folder_draft();
        // the editor's row may leave the page: a changed one is put aside and opens again
        // when its row is shown (`load`)
        self.stash_lines();
        self.hide_ai_keys();
        let was = self.tab;
        self.account_heading = AccountHeading::default();
        self.query = q;
        self.reveal_match = !self.query.is_empty() && !self.in_list();
        self.match_flash = None;
        self.ai_split.wide = false;
        self.ai_reveal_focus = None;
        self.shown = (0..self.tabs.len()).filter(|&i| {
            let t = &self.tabs[i];
            (self.query.is_empty() && self.listed(i)) || (!self.query.is_empty() && catalog::page_hit(&t.id, &t.label, &self.query))
                || (!self.accounts_only && catalog::page_has_rows(&t.id, &self.query, self.store))
                || (t.id == settings::page::ACCOUNT && self.managed_accounts.iter().any(|r| catalog::row_hit(r, &self.query)))
                || (t.id == settings::page::CONTACTS && self.contacts_rows(vec![], &Settings::load()).iter().any(|r| catalog::row_hit(r, &self.query)))
        }).collect();
        if !self.shown.contains(&self.tab) {
            if let Some(&i) = self.shown.first() { self.tab = i; }
        }
        if self.tab != was { self.server_ready = false; self.server_loading = false; self.drop_refused(); }
        self.form = Form::new("", vec![]);
        self.load();
        // the list changed (or the page did): its page is scrolled into view at the next draw,
        // as `open` asks, so clearing a search never leaves the page's row out of view
        self.nav_reveal = true;
    }

    /// Transfer keyboard focus from Search settings to the matching row.
    pub(super) fn enter_search_result(&mut self) -> bool {
        if self.query.is_empty() || self.shown.is_empty() { return false; }
        if self.in_list() && !self.open(self.tab) { return false; }
        self.kb = true;
        self.reveal_match = true;
        true
    }

    /// The pages the list shows (all, or those the search matched).
    pub fn shown(&self) -> &[usize] { &self.shown }

    pub(super) fn changes_dependents(&self, form_index: usize) -> bool {
        self.form.rows().get(form_index).and_then(Row::id).and_then(|id| self.form_row_index(id))
            .is_some_and(|i| {
                let key = self.rows[i].key.as_str();
                matches!(key, "signatureNewMailEnabled" | "signatureReplyForwardEnabled")
                    || self.rows.iter().any(|row| catalog::dependency(&row.key).is_some_and(|(parent, _)| key == parent))
            })
    }

    /// The page shown now.
    /// Whether the system's contrast theme is on (the form and the nav hover then change at once).
    /// Returns true when it changed, so the caller redraws.
    pub fn set_high_contrast(&mut self, on: bool) -> bool {
        self.hc = on;
        self.form.set_high_contrast(on)
    }

    /// How far the nav list and the page are scrolled: a change of it is new pixels, not a motion. In the side layout the list is not in the content region, so only the folded layout counts it (the list scrolls itself to reveal the page while it opens).
    pub fn scroll_key(&self, side: bool) -> (f32, f32) { (if side { 0.0 } else { self.nav_scroll }, self.form.scroll()) }

    pub fn tab_id(&self) -> &str { self.tabs.get(self.tab).map(|t| t.id.as_str()).unwrap_or("") }

    fn shows_page_account(&self) -> bool {
        catalog::account_page(self.tab_id()) && !self.account.email.is_empty()
            && self.managed_accounts.iter().filter(|r| r.key.starts_with("accounts.remove.")).nth(1).is_some()
    }

    fn editor_account_caption(&self) -> Option<String> {
        self.shows_page_account().then(|| format!("For {}", self.account.email))
    }

    /// The template editor is open: the page is only it, in its panel (`composing::prepare_rows`).
    pub(super) fn template_editor_open(&self) -> bool {
        self.tab_id() == settings::page::COMPOSING && self.rows.iter().any(|r| r.key == composing::EDITOR_HEADING)
    }

    /// The template editor holds typing its form has not taken yet: a field still being typed
    /// in (or its typing queued for the window), or the body's own editor open, shown or put
    /// aside (its typing stays in that editor until its Done). A save that went through then
    /// leaves the editor open (`server_settings::settle_template_save`).
    pub(in crate::ui) fn template_editor_busy(&self) -> bool {
        let template = |key: &str| key.starts_with("server.tpl.");
        self.pending.as_ref().is_some_and(|t| template(&t.key))
            || self.deferred.iter().any(|a| matches!(a, Act::Server(key, _) if template(key)))
            || self.lines.iter().chain(self.drafts.iter()).any(|l| l.key == composing::BODY)
    }

    /// The row of page `id` a dedicated editor opening now was opened from.
    fn dedicated_editor_opener(&self, id: &str) -> Option<String> {
        let k = self.srv.as_ref()?.lock().unwrap_or_else(|e| e.into_inner());
        match id {
            settings::page::FILTERS => Some(k.rule_editor.as_ref().and_then(|e| e.id()).map_or_else(|| filters::NEW.to_string(), str::to_string)),
            settings::page::COMPOSING => Some(if k.tpl_edit.is_empty() { composing::NEW.to_string() } else { format!("server.tpl.edit:{}", k.tpl_edit) }),
            _ => None,
        }
    }

    /// A dedicated editor (a filter's, a template's) is open.
    pub(in crate::ui) fn dedicated_editor_open(&self) -> bool {
        self.filter_editor_open() || self.template_editor_open()
    }

    /// The template editor's × at its heading's right, as the filter editor's (`draw_filters`).
    fn draw_editor_close(&mut self, p: &mut Painter, pal: &Palette, body: Rect) {
        self.editor_close = Rect::default();
        if !self.template_editor_open() || self.dropdown_open() { return; }
        let Some(r) = self.rows.iter().position(|r| r.key == composing::EDITOR_HEADING).and_then(|i| self.row_rect_of(i)) else { return };
        let rect = Rect::new(r.right() - registry::CLOSE_ROOM + 4.0, r.y, 28.0, 23.0);
        let clip = p.clip(body);
        if self.press.is(&SetHit::EditorClose) || self.editor_close_hover { p.rbox(rect, super::tokens::RADIUS, pal.hover); }
        p.icon(super::icons::CROSS, 14.0, rect.cx(), rect.cy(), pal.muted);
        p.restore(clip);
        let y = rect.y.max(body.y);
        self.editor_close = Rect::new(rect.x, y, rect.w, (rect.bottom().min(body.bottom()) - y).max(0.0));
    }

    /// The template editor's × under the pointer.
    fn over_editor_close(&self, x: f32, y: f32) -> bool {
        self.template_editor_open() && !self.dropdown_open() && self.editor_close.contains(x, y)
    }

    /// The hand over the template editor's ×, as over the filter editor's (`filter_cursor`).
    pub(in crate::ui) fn editor_close_cursor(&self, x: f32, y: f32) -> Option<mdshared_ui::cursor::Cursor> {
        self.over_editor_close(x, y).then_some(mdshared_ui::cursor::Cursor::Hand)
    }

    /// The template editor's ×'s tooltip, as the filter editor's (`filter_tip`).
    fn editor_close_tip(&self, x: f32, y: f32) -> Option<mdshared_ui::tooltip::Over<String>> {
        self.over_editor_close(x, y).then(|| mdshared_ui::tooltip::Over {
            key: "settings-editor-close".into(), text: "Close template editor".into(), anchor: self.editor_close })
    }

    pub(super) fn header_account_anchor(&self) -> Option<Rect> {
        let r = self.account_heading.chooser;
        (r.w > 0.0 && self.shows_page_account() && !self.in_list() && self.lines.is_none()
            && !self.dedicated_editor_open()).then_some(r)
    }

    pub(super) fn toggle_account_addresses(&mut self) {
        if self.tab_id() != settings::page::ACCOUNT { return; }
        let open = self.query.is_empty() && self.rows.iter().any(|r| r.kind == "identity" || r.key == "server.ident.new");
        self.account_view.set_addresses(!open);
        if !self.query.is_empty() {
            self.find.field_mut().set_text("");
            self.search("");
            self.account_view.reveal_addresses = true;
            return;
        }
        self.load();
    }

    pub(super) fn edit_account_name(&mut self) -> Option<String> {
        let key = self.rows.iter().find(|r| r.key == "account.name")?.options.first()?.clone();
        self.account_view.show_addresses();
        self.account_view.reveal_name = true;
        Some(key)
    }

    fn config(&self) -> crate::ai::Config {
        if self.store && self.tab_id() != crate::settings::page::AI { crate::ai::Config::load() } else { crate::ai::Config::load_local() }
    }

    /// (Re)reads the page's rows from the settings, keeping the form's scroll and focus when the
    /// page is the same.
    pub fn load(&mut self) {
        let s = Settings::load();
        self.show_advanced = s.bool(settings::SHOW_ADVANCED_KEY, true);
        let id = self.tab_id().to_string();
        if id == settings::page::AI && self.ai_form.is_none() {
            self.ai_form = Some(if self.store { crate::assistant::config::Settings::load() } else { ai::for_file() });
            self.ai_saved = self.ai_form.clone();
        }
        let mut rows = self.rows_of(&s, &id, &self.config());
        if id == settings::page::CONTACTS {
            rows = self.contacts_rows(rows, &s);
        }
        if id == settings::page::COMPOSING { composing::prepare_rows(&mut rows, self.srv.is_none()); }
        let scopes = catalog::Scopes::new(&s, self.inbox_sync_supported,
            self.managed_accounts.iter().filter(|r| r.key.starts_with("accounts.remove.")).count() > 1);
        // Decide the page's usual storage place and section/row exceptions before narrowing to search results.
        let ai_memory_tab = id == settings::page::AI && {
            let view = self.ai_view_now();
            !view.all && view.tab == ai::Tab::Memory
        };
        let page_scope = scopes.page_scope(&id, &rows);
        self.storage_statement = if self.accounts_only {
            None
        } else {
            scopes.page_statement(&id, ai_memory_tab, self.login.as_deref(), &self.account.email, &rows)
        };
        let (mut section_notes, mut row_notes) = scopes.partition_notes(&id, ai_memory_tab, page_scope, &rows);
        if id == settings::page::COMPOSING { composing::trim_notes(&mut section_notes, &mut row_notes); }
        if id == settings::page::ACCOUNT {
            self.account_view.rows(&mut rows, &self.query, &self.account.email, self.accounts_only);
            if self.query.is_empty() {
                if let Some(scope) = section_notes.remove("account:Sub-addressing") {
                    row_notes.insert("subAddressDelimiter".into(), scope);
                }
            }
        }
        self.disabled = rows.iter().filter_map(|r| {
            let (parent, _) = catalog::dependency(&r.key)?;
            catalog::parent_off(&rows, parent).then(|| r.key.clone())
        }).collect();
        if id == settings::page::VACATION { self.vacation_preview_data(&rows); }
        let label = self.title_of(&id);
        if id == settings::page::FOLDERS {
            rows = self.prepare_folder_rows(
                rows,
                scopes.folder_appearance_note(page_scope),
                scopes.tag_definitions_note(page_scope),
            );
        }
        let mut rows = if self.query.is_empty() || catalog::page_hit(&id, &label, &self.query) {
            rows
        } else {
            let sections: Vec<_> = catalog::sections(&id, &self.query).collect();
            let mut filtered = if id == settings::page::SECURITY {
                security::search_rows(rows, &self.query, &sections)
            } else {
                // Account's broad synonyms find a section when there is no matching row.
                // Other pages also use synonyms as links to complete workflows in a section.
                matching_rows(rows, &self.query, &sections, id == settings::page::ACCOUNT)
            };
            if filtered.is_empty() && !self.shown.is_empty() {
                let (heading, desc) = if self.server_loading {
                    ("Loading settings…", "Reading this page from your mail server.")
                } else {
                    (sections.first().copied().unwrap_or("Setting unavailable"),
                     "This setting is unavailable for the current account or device.")
                };
                filtered.push(row_of("section", String::new(), heading, desc, ""));
            }
            filtered
        };
        if id == settings::page::FOLDERS { self.folders_search_editor(&mut rows); }
        // "Available when … is on" only while the row is unavailable, on every page: once its
        // parent is on, the row is usable and the reason would be wrong
        for row in &mut rows {
            if let Some((_, reason)) = catalog::dependency(&row.key).filter(|_| self.disabled.contains(&row.key)) {
                row.desc = if row.desc.is_empty() { reason.into() } else { format!("{reason} {}", row.desc) };
            }
        }
        // a page this session lacks, opened by a search hit or a link, says so first
        if let Some(reason) = self.hidden_reason(&id).filter(|_| !self.accounts_only) {
            small_pages::unavailable(&id, reason, &mut rows);
        }
        // the dedicated editor shown (a filter's, a template's), by its heading's key: going
        // straight from one to the other is a change too (review N3)
        let editor_of = |rows: &[SettingRow]| rows.iter().find(|r| registry::editor_heading(&r.key)).map(|r| r.key.clone());
        let (was_editor, is_editor) = (editor_of(&self.rows), editor_of(&rows));
        let editor_changed = was_editor != is_editor;
        // the editor of this page closed (Cancel, Discard, or its Save went through; another
        // page shown leaves it as it is): the row it was opened from
        let editor_closed = editor_changed && is_editor.is_none()
            && was_editor.as_deref().and_then(registry::editor_page) == Some(id.as_str());
        let opener = if editor_closed { self.editor_opener.take().filter(|(page, _)| *page == id).map(|(_, key)| key) } else { None };
        // a dedicated editor opening: the row it was opened from, for the way back (M06: the
        // list keeps its place and the keyboard goes back to that row, as Contacts' does)
        if editor_changed && is_editor.is_some() { self.editor_opener = self.dedicated_editor_opener(&id).map(|key| (id.clone(), key)); }
        // A section heading has no activatable slot. Reset the form's retained numeric focus
        // and land at the heading, so the next Tab starts in this editor and Enter is inert.
        if editor_changed { self.reset_form(); }
        if id == settings::page::FILTERS && is_editor.is_none() {
            if self.query.is_empty() {
                let mut cards = Vec::new();
                for mut row in rows {
                    if row.kind == "section" && row.label == "Filters"
                        && row.desc.is_empty() && row.key.is_empty() { continue; }
                    if row.key == filters::CODE { row.kind = "filter-code".into(); }
                    let spaces = if row.kind == "rule" {
                        usize::from(row.filter_summary.is_some()) + usize::from(!row.text.is_empty())
                    } else { 0 };
                    cards.push(row);
                    cards.extend((0..spaces).map(|_| SettingRow { kind: "filter-space".into(), ..Default::default() }));
                }
                rows = cards;
            } else {
                let mut results = Vec::new();
                for row in rows {
                    let edit = (row.kind == "rule").then(|| row_of("button", format!("server.rule.edit:{}", row.key), "", "", "Edit filter"));
                    results.push(row);
                    results.extend(edit);
                }
                rows = results;
            }
        }
        if !self.show_advanced && self.query.is_empty() {
            if id == settings::page::VACATION && self.lines.as_ref().is_some_and(|l| vacation::advanced_key(&l.key)) {
                self.stash_lines();
            }
            registry::spec(&id).hide_advanced(&mut rows);
        }
        self.section_notes = section_notes;
        self.scope_notes = row_notes;
        (registry::spec(&id).prepare)(self, &mut rows);
        self.title = if self.accounts_only { "Manage accounts".into() } else { s.title(&id) };
        self.set_form_rows(rows);
        if editor_changed {
            self.form.jump_to_category(0);
        }
        self.restore_draft();
        // a filter or a template opened from a search result: the result shows again, the
        // keyboard on the one it was opened from
        if editor_closed { self.return_to_search(opener.clone()); }
        // back from a dedicated editor: the row it was opened from, focused and in view
        if let Some(key) = opener.filter(|_| self.query.is_empty()) { self.reveal_form_control(key); }
    }

    /// The open editor, when typed into (or saving), is put aside for its row; otherwise it closes.
    fn stash_lines(&mut self) {
        let Some(mut l) = self.lines.take() else { return };
        if !l.dirty() && l.saving.is_none() { return; }
        if l.tab == self.tab_id() { l.ready = self.server_ready; }
        self.drafts.retain(|d| !(d.tab == l.tab && d.key == l.key));
        self.drafts.push(l);
    }

    /// A draft put aside for a row of the page shown (and this account) opens again.
    fn restore_draft(&mut self) {
        if self.lines.is_some() { return; }
        let tab = self.tab_id().to_string();
        let at = self.drafts.iter().position(|d| d.tab == tab && d.login == self.login
            && self.rows.iter().any(|r| r.key == d.key && matches!(r.kind.as_str(), "textarea" | "filter-code")));
        if let Some(at) = at { self.lines = Some(self.drafts.remove(at)); }
    }

    /// The AI page's form differs from what was read or last saved (the fetched model list aside).
    pub fn ai_dirty(&self) -> bool {
        let (Some(form), Some(saved)) = (&self.ai_form, &self.ai_saved) else { return false };
        let plain = |s: &crate::assistant::config::Settings| {
            let mut s = s.clone();
            for c in &mut s.connections {
                c.model_list.clear();
                // a key typed again (to bind it to the address) is an edit, though its text is the same
                c.binding = matches!(c.binding, Some(crate::assistant::config::KeyBinding::Entered(_))).then(|| crate::assistant::config::KeyBinding::Entered(String::new()));
            }
            s
        };
        plain(form) != plain(saved)
    }

    /// The AI form was saved: it is the new baseline.
    pub(super) fn ai_was_saved(&mut self) { self.ai_saved = self.ai_form.clone(); }

    /// Typing that leaving Settings would lose: a changed editor, a draft put aside, the AI form,
    /// and a server section its own Save has not sent (the out-of-office message, the address
    /// form: an editor's Done puts its text there). A script or a form being saved is not
    /// counted (its save is on its way).
    pub fn has_unsaved(&self) -> bool {
        self.has_unsaved_other_than_inline() || inline_pages().any(|tab| self.inline_dirty_on(tab))
    }

    /// What a Save or Discard of all unsaved edits ([`has_unsaved`](Self::has_unsaved)) covers,
    /// each as "what (page)", in the order of the pages: said in the question before leaving.
    pub fn unsaved_list(&self) -> Vec<String> {
        let mut out: Vec<(usize, String)> = vec![];
        let mut add = |page: &str, what: &str| {
            let at = self.tabs.iter().position(|t| t.id == page).unwrap_or(usize::MAX);
            let item = format!("{what} ({})", self.title_of(page));
            if !out.iter().any(|(_, x)| *x == item) { out.push((at, item)); }
        };
        for l in self.lines.iter().filter(|l| l.dirty() && l.saving.is_none()).chain(self.drafts.iter().filter(|d| d.saving.is_none())) {
            add(&l.tab, &l.label);
        }
        if self.ai_dirty() { add(settings::page::AI, "Assistant settings"); }
        if let Some(cache) = &self.srv {
            for f in crate::server_settings::unsaved_forms(cache) { add(f.page, f.label); }
        }
        if let Some(what) = self.contacts_view.draft_label() { add(settings::page::CONTACTS, what); }
        if let Some(what) = self.folder_draft_label() { add(settings::page::FOLDERS, what); }
        if let Some(what) = self.calendar_draft_label() { add(settings::page::CALENDAR, what); }
        out.sort_by_key(|(at, _)| *at);
        out.into_iter().map(|(_, item)| item).collect()
    }

    pub(super) fn has_unsaved_other_than_inline(&self) -> bool {
        self.lines.as_ref().is_some_and(|l| l.dirty() && l.saving.is_none())
            || self.drafts.iter().any(|d| d.saving.is_none())
            || self.ai_dirty()
            || self.srv.as_ref().is_some_and(crate::server_settings::unsaved)
    }

    pub(super) fn inline_editor_dirty(&self) -> bool {
        self.inline_dirty_on(self.tab_id())
    }

    fn inline_dirty_on(&self, tab: &str) -> bool {
        registry::spec(tab).inline.is_some_and(|edits| (edits.dirty)(self))
    }

    /// The changed inline editor's Save (the unsaved question's, a save of every draft): one
    /// whose change is gone meanwhile writes nothing. Ctrl+S presses it changed or not.
    pub(super) fn save_inline_editor(&mut self) -> Act {
        if !self.inline_editor_dirty() { return Act::None; }
        self.spec().inline.map_or(Act::None, |edits| (edits.save)(self))
    }

    pub(super) fn discard_inline_editor(&mut self) {
        if let Some(edits) = self.spec().inline { (edits.discard)(self); }
    }

    /// Whether the editor a Save / Discard / Cancel question is about still holds unsaved typing.
    pub(in crate::ui) fn editor_dirty(&self, target: &InlineEditorTarget) -> bool {
        match target {
            InlineEditorTarget::CloseLines(_) => self.lines.as_ref().is_some_and(|l| l.dirty() && l.saving.is_none()),
            InlineEditorTarget::CloseForm { save, .. } | InlineEditorTarget::ReplaceForm { save, .. } => self.srv.as_ref()
                .is_some_and(|c| crate::server_settings::form_unsaved(c, save)),
            _ => self.inline_editor_dirty(),
        }
    }

    /// The question's Save: what the editor's own Save does.
    pub(in crate::ui) fn save_editor(&mut self, target: &InlineEditorTarget) -> Act {
        match target {
            InlineEditorTarget::CloseLines(_) => self.close_lines(true),
            InlineEditorTarget::CloseForm { save, .. } | InlineEditorTarget::ReplaceForm { save, .. } => Act::Button((*save).into()),
            _ => self.save_inline_editor(),
        }
    }

    /// The question's Discard: the editor closes without its typing.
    pub(in crate::ui) fn discard_editor(&mut self, target: &InlineEditorTarget) {
        match target {
            InlineEditorTarget::CloseLines(_) => { self.close_lines(false); }
            InlineEditorTarget::CloseForm { save, .. } | InlineEditorTarget::ReplaceForm { save, .. } => {
                if let Some(cache) = &self.srv { crate::server_settings::discard_form(cache, save); }
                self.load();
                self.return_to_search(None);
            }
            // closing takes the editor and its typing (the search it came from shows again)
            InlineEditorTarget::CloseFolder => { self.close_folders_editor(); }
            InlineEditorTarget::CloseContact => { self.close_contacts_editor(); }
            _ => self.discard_inline_editor(),
        }
    }

    /// The unsaved question was answered Cancel (keep editing): the keyboard goes back to the
    /// draft on the page shown (the open text editor, or the inline editor's field), out of the
    /// search field and off the button that asked.
    pub(in crate::ui) fn keep_editing(&mut self) {
        self.find_focus = false;
        self.press.cancel();
        if self.lines.is_some() { return; }
        if let Some(edits) = self.spec().inline { return (edits.refocus)(self); }
        // a server form (a filter, a template, an address): the field typed in last, when the
        // press that asked (its Cancel) took the keyboard to a button
        let tab = self.tab_id();
        if let Some((_, key)) = self.last_text.clone().filter(|(page, key)| page == tab && self.row_by_key(tab, key).is_some()) {
            self.reveal_form_control(key);
        }
    }

    /// Remembers the text field the keyboard is in, before an input moves it (`last_text`).
    fn note_text_focus(&mut self) {
        if self.find_focus || self.lines.is_some() { return; }
        let Some(i) = self.form.focused_text_id().and_then(|id| self.form_row_index(id)) else { return };
        let Some(r) = self.rows.get(i).filter(|r| !r.key.is_empty() && matches!(r.kind.as_str(), "text" | "password" | "textarea")) else { return };
        self.last_text = Some((self.tab_id().to_string(), r.key.clone()));
    }

    /// A press on a server form's page that would close or replace its unsaved typing (another
    /// address or template opened, Cancel, another masked address opened or this one collapsed):
    /// the question to ask first, with the press to go on with after Save or Discard.
    pub(in crate::ui) fn form_replacing(&self, key: &str) -> Option<InlineEditorTarget> {
        let cache = self.srv.as_ref()?;
        let (page, save) = crate::server_settings::form_replaced_by(cache, key)?;
        let closes = crate::server_settings::press_closes_form(cache, key);
        (page == self.tab_id()).then(|| InlineEditorTarget::ReplaceForm { page, save, then: key.to_string(), closes })
    }

    /// A press on Password & sign-in that would drop a changed password change, two-step
    /// form or encryption choice (its Cancel, Escape's Cancel, a new setup, another key
    /// picked): the form, asked Discard / Keep editing first (never Save).
    pub(in crate::ui) fn form_discard_only(&self, key: &str) -> Option<&'static str> {
        if self.tab_id() != settings::page::SECURITY { return None; }
        crate::server_settings::discard_only_replaced_by(self.srv.as_ref()?, key)
    }

    /// The first changed discard-only form, a typed New app password or New API key included
    /// (leaving Settings, quitting or changing accounts asks Discard / Keep editing about it first).
    pub(in crate::ui) fn discard_only_unsaved(&self) -> Option<&'static str> {
        crate::server_settings::discard_only_unsaved(self.srv.as_ref()?)
    }

    /// Keep editing a discard-only form: its page shown, the keyboard back in the field typed
    /// in last when it is one of the form's, else in `field`, its first.
    pub(in crate::ui) fn refocus_form(&mut self, field: &str) {
        self.find_focus = false;
        self.press.cancel();
        if self.tab_id() != settings::page::SECURITY {
            self.open_id(settings::page::SECURITY);
        }
        let prefix = field.rsplit_once('.').map_or(field, |(p, _)| p);
        let last = self.last_text.clone().filter(|(page, key)| page == settings::page::SECURITY
            && key.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('.'))).map(|(_, key)| key);
        self.load();
        self.reveal_form_control(last.unwrap_or_else(|| field.to_string()));
    }

    /// Escape, Cancel or × on the multi-line editor: a changed text asks Save / Discard / Cancel
    /// first; an unchanged one (or a read-only view) closes at once.
    pub(super) fn cancel_lines(&mut self) -> Act {
        let Some(l) = self.lines.as_ref() else { return Act::None };
        if l.dirty() && l.saving.is_none() { return Act::ReplaceInline(InlineEditorTarget::CloseLines(l.tab.clone())); }
        self.close_lines(false)
    }

    /// An editor opened from a search result leaves the search (the editor is the page's own,
    /// shown once); it comes back when the editor closes ([`return_to_search`](Self::return_to_search)).
    pub(super) fn leave_search_for_editor(&mut self) {
        if self.query.is_empty() { return; }
        self.search_return = Some((self.query.clone(), self.tab_id().to_string()));
        self.find.field_mut().set_text("");
        self.search("");
        self.find_focus = false;
    }

    /// The editor opened from a search result closed (Cancel, Discard or a Save that went
    /// through): the result shows again, unless another search was typed meanwhile or another
    /// page is shown. During a save of every draft it waits for the save's end (`end_save`).
    pub(super) fn return_to_search(&mut self, opener: Option<String>) {
        if self.save_run.is_some() { return; }
        let Some((q, page)) = self.search_return.take() else { return };
        if !self.query.is_empty() || page != self.tab_id() { return; }
        let tab = self.tab;
        self.find.field_mut().set_text(&q);
        self.search(&q);
        // the result is on the page the editor was on
        if self.tab != tab && self.shown.contains(&tab) { self.open(tab); }
        // the keyboard on the result the editor was opened from, by its key, while the results
        // still show it (the first match otherwise, as a search does)
        if let Some(key) = opener.filter(|key| self.rows.iter().any(|r| r.key == *key)) {
            self.reveal_match = false;
            self.reveal_form_control(key);
        }
    }

    /// Discards every unsaved edit (the asked Discard, or an account change).
    pub fn discard_unsaved(&mut self) {
        self.refused.clear();
        self.forget_ai_form();
        if self.lines.as_ref().is_some_and(|l| l.saving.is_none()) { self.lines = None; }
        self.drafts.retain(|d| d.saving.is_some());
        self.contacts_view.discard_draft();
        self.discard_folder_draft();
        self.calendar_discard_draft();
        if let Some(cache) = &self.srv { crate::server_settings::discard_unsaved(cache); }
        self.load();
    }

    /// Starts saving every draft, each on its own page (the search is cleared to reach it).
    /// The window then calls [`save_next_draft`](Self::save_next_draft) and handles each act at
    /// once (a script's save reads its editor), and [`end_save`](Self::end_save) after. Drafts
    /// typed for another account are dropped, never applied. The AI form is the window's to save.
    pub fn begin_save(&mut self) {
        self.stash_lines();
        let login = self.login.clone();
        let (saving, queue): (Vec<Lines>, Vec<Lines>) = std::mem::take(&mut self.drafts).into_iter()
            .filter(|d| d.login == login).partition(|d| d.saving.is_some());
        self.drafts = saving;
        let inline = inline_pages().filter(|tab| self.inline_dirty_on(tab)).collect();
        self.save_run = Some(SaveRun { back: self.tab_id().to_string(), query: self.query.clone(), ready: self.server_ready, queue, forms: vec![], inline,
            search_return: self.search_return.take() });
        if !self.query.is_empty() {
            self.query.clear();
            self.reshow();
        }
    }

    /// Saves the next draft: its act, for the window to handle now. None when all are done.
    /// A draft whose save is refused stays, with its text. After the drafts (an editor's Done
    /// may have put its text into one), each server section with unsent typing is saved by its
    /// own Save button, on its page.
    pub fn save_next_draft(&mut self) -> Option<Act> {
        // the one before: kept when refused (still changed) or saving
        self.stash_lines();
        let run = self.save_run.as_mut()?;
        if let Some(tab) = run.inline.pop() {
            if !self.open_id(tab) {
                return Some(Act::Say("The page for this draft is unavailable.".into()));
            }
            self.server_ready = self.srv.is_some();
            return Some(self.save_inline_editor());
        }
        let Some(d) = run.queue.pop() else { return self.save_next_form() };
        if !self.open_id(&d.tab) {
            let said = format!("{}: its page is not available, so it was not saved.", d.label);
            self.drafts.push(d);
            return Some(Act::Say(said));
        }
        // the page's data was read when the draft was typed: no new read is waited for
        if d.ready { self.server_ready = true; }
        // `open` may have reopened another draft: it goes back aside
        self.stash_lines();
        self.drafts.retain(|o| !(o.tab == d.tab && o.key == d.key));
        self.lines = Some(d);
        Some(self.close_lines(true))
    }

    /// The next server section to save ([`save_next_draft`](Self::save_next_draft)): its page is
    /// opened and its Save pressed, once per run. A refusal (a wrong address) is shown on the
    /// form, which then still counts as unsaved.
    fn save_next_form(&mut self) -> Option<Act> {
        let cache = self.srv.clone()?;
        let done = &self.save_run.as_ref()?.forms;
        let form = crate::server_settings::unsaved_forms(&cache).into_iter().find(|f| !done.contains(&f.save))?;
        self.save_run.as_mut()?.forms.push(form.save);
        if !self.open_id(form.page) {
            return Some(Act::Say(format!("{}: its page is not available, so it was not saved.", form.label)));
        }
        // `open` may have reopened a draft: it goes back aside
        self.stash_lines();
        // the section was typed against what the cache holds; its save checks the account itself
        self.server_ready = true;
        Some(Act::Button(form.save.into()))
    }

    /// Saving is over: back to the page and the search shown before, unless a server section
    /// pressed in this run is still unsaved (its check refused it): its page stays, with the
    /// reason on its form.
    pub fn end_save(&mut self) {
        self.stash_lines();
        let Some(run) = self.save_run.take() else { return };
        self.drafts.extend(run.queue);
        let stuck = self.srv.as_ref().and_then(|c| crate::server_settings::unsaved_forms(c).into_iter().find(|f| run.forms.contains(&f.save)));
        if let Some(form) = stuck {
            // a refused address opens at Your addresses, where its form is
            self.open_id(if form.save == "server.ident.save" { YOUR_ADDRESSES } else { form.page });
            self.load();
            return;
        }
        if !run.query.is_empty() { self.search(&run.query); }
        self.open_id(&run.back);
        if self.tab_id() == run.back { self.server_ready = run.ready; }
        self.load();
        // the search an editor came from: back once that editor closed in this save
        self.search_return = run.search_return;
        if self.search_return.as_ref().is_some_and(|(_, page)| !self.editor_open_on(page)) {
            // the row the closed editor was opened from (its reload above asked for it)
            let opener = self.security_focus.take();
            self.return_to_search(opener);
        }
    }

    /// Whether page `page`'s inline editor (folder or tag, address book, calendar, filter) is open.
    fn editor_open_on(&self, page: &str) -> bool {
        match page {
            settings::page::FOLDERS => self.folders_view.editor.is_some(),
            settings::page::CONTACTS => self.contacts_view.editing(),
            settings::page::CALENDAR => self.calendar_editing(),
            settings::page::FILTERS => self.srv.as_ref().is_some_and(|c| c.lock().unwrap_or_else(|e| e.into_inner()).rule_editor.is_some()),
            _ => false,
        }
    }

    /// Settings is left: drafts of secrets go, and a typed API key returns to the saved one.
    pub fn forget_typed_secrets(&mut self) {
        if self.lines.as_ref().is_some_and(Lines::secret) { self.lines = None; }
        self.drafts.retain(|d| !d.secret());
        if let (Some(form), Some(saved)) = (self.ai_form.as_mut(), self.ai_saved.as_ref()) {
            for c in &mut form.connections {
                // only onto the same connection at the same origin: never onto one added or moved since
                let origin = crate::assistant::config::origin_of(&c.base_url);
                let old = saved.conn(&c.id).filter(|o| o.kind == c.kind && crate::assistant::config::origin_of(&o.base_url) == origin);
                c.key = old.map(|o| o.key.clone()).unwrap_or_default();
                c.binding = old.and_then(|o| o.binding.clone());
            }
        }
    }

    /// What is unsaved, taken to move into the page that replaces this one.
    pub fn take_unsaved(&mut self) -> Unsaved {
        self.flush_deferred();
        self.stash_lines();
        let ai = if self.ai_dirty() { self.ai_form.clone().zip(self.ai_saved.clone()) } else { None };
        let inline = self.take_inline_drafts();
        Unsaved { login: self.login.clone(), drafts: std::mem::take(&mut self.drafts), ai, inline }
    }

    fn take_inline_drafts(&mut self) -> InlineDrafts {
        self.contacts_view.retain_draft();
        let folders = (self.folder_draft_save().is_some() || self.folders_view.saving.is_some()).then(|| {
            self.retain_folder_draft();
            (std::mem::take(&mut self.folders_view), std::mem::take(&mut self.tag_name), std::mem::take(&mut self.tag_colour))
        });
        InlineDrafts { contacts: std::mem::take(&mut self.contacts_view), folders, calendar: self.take_calendar_draft() }
    }

    /// What a page opened before kept, when it was typed for this account: dropped otherwise.
    pub fn adopt_unsaved(&mut self, u: Unsaved) {
        if u.login != self.login { return; }
        self.drafts = u.drafts.into_iter().filter(|d| d.login == self.login).collect();
        self.contacts_view = u.inline.contacts;
        if let Some((view, name, colour)) = u.inline.folders {
            self.folders_view = view;
            self.tag_name = name;
            self.tag_colour = colour;
        }
        self.adopt_calendar_draft(u.inline.calendar);
        if let Some((form, saved)) = u.ai {
            self.ai_form = Some(form);
            self.ai_saved = Some(saved);
        }
        self.load();
    }

    pub fn reset_form(&mut self) {
        self.form = Form::new("", vec![]);
        self.form_tab = None;
        self.editor_ids.clear();
        self.ai_reveal_focus = None;
        self.sync_passphrase = Default::default();
    }

    pub(super) fn take_sync_passphrase(&mut self) -> String {
        let pass = std::mem::take(&mut *self.sync_passphrase);
        self.reset_form();
        self.load();
        pass
    }

    /// The page's column at most (`registry`): one for every page, AI Assistant's wide one.
    fn column_limit(&self) -> f32 { self.spec().column }

    /// The left edge and width of this page's inline form column (clear of the scrollbar lane):
    /// the same inset and lane on every page.
    fn form_column_span(&self, page: Rect, pad: f32) -> (f32, f32) {
        let body_x = page.x + pad - 2.0;
        let body_w = (page.right() - rd::RIGHT_INSET - body_x).max(0.0);
        (body_x, (body_w - SCROLLBAR_LANE).clamp(1.0, self.column_limit()))
    }

    fn scope_help(&self, key: &str, description: &str) -> Option<String> {
        let saved_note = (key == crate::trustbook::TEXT_KEY).then(|| self.scope_notes.get(key)).flatten().map(|_| "Saved with your account when address book sync is on");
        let note = self.scope_notes.get(key)
            .or_else(|| key.strip_prefix("folders.tag.edit:").and_then(|id| self.scope_notes.get(&format!("tag.rename:{id}"))))?
            .note();
        let note = saved_note.unwrap_or(note);
        Some(if description.is_empty() { format!("{note}.") }
            else if description.starts_with(ai::KEY_REENTRY) { format!("{description} {note}.") }
            else { format!("{note}. {description}") })
    }

    pub(super) fn section_desc(&self, row: &SettingRow) -> String {
        let id = catalog::section_id(self.tab_id(), row);
        let Some(note) = self.section_notes.get(&id).map(|scope| scope.section_note()) else {
            return row.desc.clone();
        };
        if row.desc.is_empty() { note.to_owned() } else { format!("{note} {}", row.desc) }
    }

    fn wrap_key<'a>(&self, row: &'a SettingRow) -> Option<std::borrow::Cow<'a, str>> {
        if !row.key.is_empty() {
            Some(row.key.as_str().into())
        } else if !row.label.is_empty() && !row.kind.starts_with("wrapped-") {
            // a row without a key (a usage meter, a note) is named by its kind and words
            Some(format!("{}:{}", row.kind, row.label).into())
        } else {
            None
        }
    }

    fn wrapped_for(&self, key: &str) -> Option<&WrappedSetting> {
        self.wrapped.iter().find(|layout| layout.key == key)
    }

    fn wrapped_for_row(&self, row: &SettingRow) -> Option<&WrappedSetting> {
        let key = self.wrap_key(row)?;
        self.wrapped_for(&key)
    }

    fn is_wrapped_help(&self, row: &SettingRow) -> bool {
        self.wrapped_for_row(row).is_some_and(|layout| layout.help_rows > 0 || layout.above_control)
    }

    fn wrapped_help(&self, row: &SettingRow) -> String {
        if row.kind == "section" {
            return self.section_desc(row);
        }
        let help = if matches!(row.kind.as_str(), "textarea" | "details") { action_help(row) }
            else if row.key == vacation::FORWARD_TO { self.vacation_forward_help(row).into() }
            else { row.desc.clone() };
        self.scope_help(&row.key, &help).unwrap_or(help)
    }

    fn set_form_rows(&mut self, rows: Vec<SettingRow>) {
        self.update_form_rows(rows, false);
    }

    fn reflow_form(&mut self) {
        self.form_viewport = None;
        self.update_form_rows(self.rows.clone(), true);
    }

    /// The rows shown given again, changed in place (a row's kind, the spaces of a panel): their
    /// forms' Cancel rows are in their footers already, which stay as they are.
    pub(super) fn set_shown_rows(&mut self, rows: Vec<SettingRow>) {
        self.update_form_rows_joined(rows, false, true);
    }

    fn update_form_rows(&mut self, rows: Vec<SettingRow>, reflow: bool) {
        self.update_form_rows_joined(rows, reflow, reflow);
    }

    /// `joined`: the rows' Cancel rows are in the footers already (the rows shown, given again).
    fn update_form_rows_joined(&mut self, mut rows: Vec<SettingRow>, reflow: bool, joined: bool) {
        let tab = self.tab_id().to_string();
        let same_page = self.form_tab == Some(self.tab);
        rows.retain(|row| !row.kind.starts_with("wrapped-"));
        // every form ends with one footer row: Cancel, then its commit (`footer`)
        if !joined {
            let footers = footer::join(&mut rows);
            if footers != self.footers {
                self.footer_fit.decided.clear();
                self.footer_fit.short.retain(|k| footers.iter().any(|f| f.commit == *k));
            }
            self.footers = footers;
        }
        for layout in &self.wrapped {
            if let Some(i) = rows.iter().position(|row| self.wrap_key(row).as_deref() == Some(layout.key.as_str())) {
                if rows[i].kind == "rule" {
                    // after the rule's own spaces (its summary, its warning)
                    let own = rows[i + 1..].iter().take_while(|r| r.kind == "filter-space").count();
                    let at = i + 1 + own.min(usize::from(rows[i].filter_summary.is_some()) + usize::from(!rows[i].text.is_empty()));
                    rows.splice(at..at, (0..layout.help_rows).map(|_| SettingRow { kind: "wrapped-filter-space".into(), ..Default::default() }));
                    continue;
                }
                let section_tag = if rows[i].kind == "section" { "section" } else { "" };
                let block = |kind: &str, count: usize, text: &str, help: &str| {
                    let mut row = row_of(kind, String::new(), text, help, section_tag);
                    let padded = if kind == "wrapped-help" { layout.pad_help } else { layout.pad_label && kind != "wrapped-help" };
                    if padded && section_tag.is_empty() {
                        // The toolkit's help-height row reserves the extra padding while the
                        // paragraph is painted over the otherwise empty row.
                        row.text = "padded".into();
                    }
                    row.index = count as i32;
                    std::iter::once(row).chain((1..count).map(|_| row_of("wrapped-space", String::new(), "", "", section_tag))).collect::<Vec<_>>()
                };
                if is_plain_note(&rows[i]) && !layout.above_control && layout.label_rows > 0 {
                    let space = (1..layout.label_rows).map(|_| row_of("wrapped-space", String::new(), "", "", ""));
                    rows.splice(i + 1..i + 1, space);
                    continue;
                }
                let help = self.wrapped_help(&rows[i]);
                if layout.above_control {
                    let kind = if layout.key == ai::MEMORY_SYNC { "wrapped-memory" } else { "wrapped-above" };
                    rows.splice(i..i, block(kind, layout.label_rows, &rows[i].label, &help));
                } else {
                    if layout.help_rows > 0 {
                        rows.splice(i+1..i+1, block("wrapped-help", layout.help_rows, &help, ""));
                    }
                    if layout.label_rows > 0 {
                        let choice = if layout.wrap_choice { rows[i].options.get(choice_index(&rows[i])).map_or("", String::as_str) } else { "" };
                        rows.splice(i..i, block("wrapped-label", layout.label_rows, &rows[i].label, choice));
                    }
                }
            }
        }
        for key in &self.tests_below {
            if let Some((i, test)) = rows.iter().position(|r| &r.key == key).zip(ai::key_test(key)) {
                rows.insert(i + 1, row_of("wrapped-ai-test", test, "", "", "Test connection"));
                if self.key_show_below {
                    // the field's Show or Hide word, under it (`key_show_below`)
                    let shown = self.editor_ids.get(key).is_some_and(|&id| self.form.is_secret_shown(id));
                    rows.insert(i + 1, row_of("wrapped-ai-show", format!("{key}#show"), "", "", if shown { "Hide" } else { "Show" }));
                }
            }
        }
        if !same_page { self.editor_ids.clear(); }
        // A preview can arrive while another field still has local typing. When the
        // toolkit receives the same text under the same id it retains the field and caret.
        if let Some(pending) = self.pending.as_ref().filter(|p| !reflow && p.tab == tab) {
            if let Some(row) = rows.iter_mut().find(|row| row.key == pending.key && matches!(row.kind.as_str(), "text" | "password")) {
                row.text.clone_from(&pending.text);
            }
        }
        // Every keyed control's identity is its setting, on every page: wrapped copy, notes
        // and transient messages insert rows, so a row's index names another control after a
        // reflow (its value, focus and text history would land there). Keep it for the life
        // of the page.
        let mut next = self.editor_ids.values().max().map_or(EDITOR_ID, |id| id + 1);
        for row in rows.iter().filter(|r| !r.key.is_empty() && r.kind != "section") {
            self.editor_ids.entry(row.key.clone()).or_insert_with(|| {
                let id = next;
                next += 1;
                id
            });
        }
        // A key shown twice keeps its id on its first row only: two rows of one id would share
        // a value and focus. The others, and rows without a key, are named by their place.
        let mut used = std::collections::HashSet::new();
        let row_ids: Vec<u32> = rows.iter().enumerate().map(|(i, r)| match self.editor_ids.get(&r.key) {
            Some(&id) if r.kind != "section" && used.insert(id) => id,
            _ => i as u32,
        }).collect();
        for r in rows.iter_mut() {
            if let Some(x) = self.refused.iter().find(|x| x.tab == tab && x.key == r.key) { r.text = x.text.clone(); }
        }
        let focused_key = if same_page && registry::spec(&tab).keeps_focus {
            self.form.focus_id().and_then(|id| self.form_row_index(id)).and_then(|i| self.rows.get(i))
                .filter(|row| !row.key.is_empty() && (reflow || row.kind == "rule" || tab != settings::page::FILTERS)).map(|row| row.key.clone())
        } else { None };
        // The toolkit remembers text history by row id. Positional IDs can move to another
        // setting when a server refresh changes the rows.
        let ids_changed = self.rows.iter().zip(&rows).any(|(old, new)| {
            old.key != new.key || old.kind != new.kind
                || (old.key.is_empty() && old.label != new.label)
        });
        if !same_page {
        }
        if !same_page || ids_changed || self.rows.len() != rows.len() {
            let keep_landing = same_page && tab == settings::page::FILTERS && self.query.is_empty()
                && rows.iter().any(|r| r.kind == "rule");
            self.filters.invalidate(keep_landing);
            self.calendar.invalidate();
        }
        let (sources, mut controls): (Vec<usize>, Vec<Row>) = rows.iter().enumerate().filter(|(_, r)| !self.ai_split.wide || Self::in_ai_details_form(r))
            .filter_map(|(i, r)| {
                let id = row_ids[i];
                let row = (|| {
                // a rule's layout is its card's spaces only (`wrap_form_help`)
                if let Some(layout) = self.wrapped_for_row(r).filter(|_| r.kind != "rule") {
                    if layout.wrap_choice {
                        if let Some(Row::Choice { id, .. }) = form_row(id, r) {
                            return Some(Row::action(id, "", ""));
                        }
                    }
                    let mut render = r.clone();
                    if layout.label_rows > 0 { render.label.clear(); }
                    if layout.help_rows > 0 || layout.above_control {
                        return form_row(id, &render).map(|row| row.help(""));
                    }
                    return form_row(id, &render).map(|row| match self.scope_help(&r.key, &r.desc) {
                        Some(help) => row.help(help),
                        None => row,
                    });
                }
                let row = form_row(id, r)?;
                if matches!(row, Row::Toggle { .. } | Row::Text { .. } | Row::Choice { .. }) {
                    if let Some(help) = self.scope_help(&r.key, if r.kind == "model" { "" } else { &r.desc }) {
                        return Some(row.help(help));
                    }
                }
                Some(row)
                })()?;
                Some((i, row))
            }).unzip();
        if !controls.is_empty() { controls.push(Row::header(FORM_TAIL)); }
        if reflow && same_page {
            // Only the presentation changed. Pass each live value back under the same ID so
            // the toolkit moves the existing text field, including its caret and selection;
            // only to the same setting with the same kind of control. A read-only value is
            // always its own row's text (the form's value under its id may be another row's).
            let before: std::collections::HashMap<u32, (&str, &str)> = self.row_ids.iter().zip(&self.rows)
                .map(|(&id, r)| (id, (r.key.as_str(), r.kind.as_str()))).collect();
            let mut restore = Vec::new();
            for (row, &i) in controls.iter().zip(&sources) {
                let same = row.id().filter(|id| !rows[i].key.is_empty() && id & (VALUE_ID | NOTE_ID) == 0
                    && before.get(&row_ids[i]) == Some(&(rows[i].key.as_str(), rows[i].kind.as_str())));
                restore.push(same.and_then(|id| self.form.value(id)));
            }
            for (row, value) in controls.iter_mut().zip(restore) {
                match (row, value) {
                    (Row::Text { value, .. }, Some(FormValue::Text(text))) => *value = text,
                    (Row::Choice { value, .. }, Some(FormValue::Choice(choice))) => *value = choice,
                    (Row::Toggle { value, .. }, Some(FormValue::Bool(on))) => *value = on,
                    _ => {}
                }
            }
        }
        if !same_page || self.form.rows().is_empty() {
            let form = if self.ai_split.wide {
                // Form::new preselects its first control. The split list owns focus until
                // the user enters the details, including after selecting another connection.
                let mut form = Form::new("", vec![]);
                form.set_rows(controls);
                form
            } else {
                Form::new("", controls)
            };
            self.form_width = self.column_limit();
            self.fit_text_fields = false;
            self.form = form.inline(self.form_width).style(form_style(None));
            self.form.set_high_contrast(self.hc);
            self.form.set_undo(true);
        } else {
            if ids_changed && !reflow { self.form.set_undo(false); self.hide_ai_keys(); }
            self.form.set_rows(controls);
            if ids_changed && !reflow { self.form.set_undo(true); }
        }
        self.form_tab = Some(self.tab);
        self.rows = rows;
        self.row_ids = row_ids;
        self.decorate();
        if let Some(i) = focused_key.and_then(|key| self.rows.iter().position(|row| row.key == key)) {
            if let Some(id) = form_row(self.control_id(i), &self.rows[i]).and_then(|r| r.id()) {
                if self.form.focus_id() != Some(id) { self.form.focus_row(id); }
            }
        }
    }

    /// Page `id`'s rows: each part with what the server has for it, or a note without a server;
    /// the keystore's rows only with the keystore.
    fn rows_of(&self, s: &Settings, id: &str, cfg: &crate::ai::Config) -> Vec<SettingRow> {
        if self.accounts_only { return self.managed_accounts.clone(); }
        let srv = self.srv.clone();
        let mut rows = if id == settings::page::AI {
            // Search can read these rows before the AI page is opened. Never read keys for search.
            let scratch;
            let draft = if let Some(draft) = &self.ai_form { draft } else { scratch = ai::for_file(); &scratch };
            ai::rows(draft, &self.ai_view_now())
        } else {
            // a page this session lacks is not read from the server (Recover aside: its licence
            // answer is read again each time it opens), so its server parts show nothing under the note
            let unread = id != settings::page::RECOVERY && self.hidden_reason(id).is_some();
            s.rows_with(id, cfg, &self.account, &mut |part, rows| match &srv {
                _ if part == "addressbooks" && id == settings::page::CONTACTS => rows,
                Some(_) if unread => rows,
                Some(srv) => crate::app::with_server_rows(s, srv, part, rows),
                None => crate::app::with_offline_rows(part, rows),
            })
        };
        // the tags are mdmail's own rows, inside the Email tags section after its tree switch
        if id == settings::page::FOLDERS && !self.accounts_only {
            let login = self.login.clone().unwrap_or_else(crate::mail::view_login);
            let tags = s.tag_rows(&login, &self.tag_name, &self.tag_colour);
            let at = rows.iter().position(|r| r.key == "nestedTags").map_or(0, |i| i + 1);
            rows.splice(at..at, tags);
        }
        let memory_tab = { let view = self.ai_view_now(); view.all || view.tab == ai::Tab::Memory };
        if id == settings::page::AI && memory_tab && (self.login.is_none() || !self.store) {
            rows.push(row_of("section", String::new(), "Assistant memory", "", ""));
            rows.push(row_of("value", AI_MEMORY_NOTE.into(), "Sign in to see the notes and chats kept for an account.", "", ""));
        }
        if let Some(account) = self.login.as_deref().filter(|_| id == settings::page::AI && self.store && memory_tab) {
            let store = crate::assistant::memory::Store::profile();
            let row = |kind: &str, key: String, label: &str, desc: &str, text: &str| SettingRow {
                kind: kind.into(), key, label: label.into(), desc: desc.into(), text: text.into(), ..Default::default()
            };
            rows.push(row("section", String::new(), "Assistant memory", "These account notes are sent to your AI provider with later chats.", ""));
            match store.notes(account) {
                Ok(notes) if notes.is_empty() => rows.push(row("value", String::new(), "No saved notes.", "", "")),
                Ok(notes) => for (i, note) in notes.iter().enumerate() {
                    rows.push(row("memory-note", format!("memory.delete.{i}"), "Saved note", note, note));
                },
                Err(_) => rows.push(row("value", String::new(), "Could not read saved notes.", "", "")),
            }
            if let Ok(chats) = crate::assistant::chat_archive::list(account) {
                rows.push(row("section", String::new(), "Chat history", "Saved transcripts for this account.", ""));
                if chats.is_empty() { rows.push(row("value", String::new(), "No saved chats.", "", "")); }
                for chat in chats {
                    let Some(id) = chat["id"].as_str().filter(|id| crate::login_store::valid_id(id)) else { continue; };
                    let title: String = chat["messages"][0]["text"].as_str().unwrap_or("Chat").chars().take(70).collect();
                    rows.push(row("button", format!("chat.view.{id}"), &title, "", "View transcript"));
                }
            }
        }
        if id == settings::page::ACCOUNT {
            // Account > Email addresses: My other addresses between Your addresses and Sub-addressing
            if let Some(login) = &self.login {
                let at = rows.iter().position(|r| r.kind == "section" && r.label == "Sub-addressing").unwrap_or(rows.len());
                rows.splice(at..at, self.other_address_rows(s, login));
            }
            let signed_in = self.managed_accounts.iter().cloned();
            rows.splice(0..0, signed_in);
            if let Some(at) = rows.iter().position(|r| r.kind == "section" && r.label == "Account") {
                let multiple = self.managed_accounts.iter().filter(|r| r.key.starts_with("accounts.remove.")).count() > 1;
                let mut actions = Vec::new();
                if multiple {
                    actions.push(row_of("button", "settings.account".into(), "Selected account",
                        "Choose which signed-in account to configure below.", "Switch account\u{2026}"));
                }
                if let Some(primary) = rows.iter().find(|r| r.kind == "identity" && r.options.iter().any(|o| o == crate::server_settings::IDENT_PRIMARY)) {
                    let primary_addr = primary.desc.split(" · ").next().map(str::trim).unwrap_or("");
                    let has_name = !primary.label.trim().is_empty()
                        && primary.label != "(no name)"
                        && !primary.label.eq_ignore_ascii_case(&self.account.email)
                        && (primary_addr.is_empty() || !primary.label.eq_ignore_ascii_case(primary_addr));
                    let button_label = if has_name { primary.label.as_str() } else { "Add a name\u{2026}" };
                    let mut name = row_of("button", "account.name".into(), "Your name",
                        "People see this next to your address when you send mail.", button_label);
                    name.options.push(primary.key.clone());
                    actions.push(name);
                }
                rows.splice(at + 1..at + 1, actions);
            }
            if let Some(auth) = rows.iter_mut().find(|r| r.key == settings::account_detail::AUTH).filter(|r| !r.text.is_empty()) {
                auth.kind = "button".into();
                auth.key = "account.security".into();
                auth.label = "How you sign in".into();
            }
            if let Some(key) = self.managed_accounts.iter().find(|r| r.key.starts_with("accounts.remove.") && r.text == "Sign out") {
                let row = row_of("button", "account.sign-out".into(), "Sign out",
                    "Remove this account from this computer. Your mail stays on the server.", &key.text);
                let at = rows.iter().position(|r| r.kind == "section" && matches!(r.label.as_str(), "Your addresses" | "Sub-addressing")
                    || r.label == "Could not load from the server").unwrap_or(rows.len());
                rows.insert(at, row);
                // Sign out is offered once: here, not again in the shown account's card menu
                let card = key.key.clone();
                if let Some(card) = rows.iter_mut().find(|r| r.kind == "account-card" && r.key == card) { card.text.clear(); }
            }
            if let Some(at) = rows.iter().position(|r| r.label == "Could not load from the server") {
                if let Some(heading) = rows.iter().skip(at + 1).position(|r| r.kind == "section" && r.label == "Your addresses") {
                    let row = rows.remove(at + 1 + heading);
                    rows.insert(at, row);
                }
            }
            if self.waits_for_server() && !rows.iter().any(|r| r.kind == "section" && r.label == "Your addresses") {
                let at = rows.iter().position(|r| r.kind == "section" && r.label == "Sub-addressing").unwrap_or(rows.len());
                rows.insert(at, row_of("section", "".into(), "Your addresses", "Loading sending addresses from your mail server…", ""));
            }
            let folder_account = self.managed_accounts.iter().filter(|r| r.key.starts_with("accounts.remove.")).count() > 1;
            rows.extend(crate::shared_mail::settings_rows(s, &self.account.email, folder_account, self.account_view.folder_query()));
        }
        if id == settings::page::AI && self.store && crate::device_sync::status().keys_locked {
            for row in rows.iter_mut().filter(|row| row.kind == "password" && row.key.starts_with("ai.c.")) {
                row.desc.push_str(" Synced keys are locked on this device.");
            }
        }
        if !self.store {
            // device sync's own sections go with its rows, not left empty
            let mut sync_only = false;
            rows.retain(|row| {
                if row.kind == "section" { sync_only = catalog::DEVICE_SYNC_SECTIONS.contains(&row.label.as_str()); }
                !sync_only && !row.key.starts_with("deviceSync.")
            });
        }
        if id == settings::page::FOLDERS { self.add_folder_search_rows(&mut rows); }
        if id == settings::page::CALENDAR { calendar::catalog_rows(&mut rows, s); }
        without_store_rows(rows, self.store)
    }

    fn other_address_rows(&self, s: &Settings, login: &str) -> Vec<SettingRow> {
        let row = |kind: &str, key: String, label: &str, desc: &str, text: &str| SettingRow {
            kind: kind.into(), key, label: label.into(), desc: desc.into(), text: text.into(), ..Default::default()
        };
        let mut rows = vec![row("section", OTHER_ADDRESSES_SECTION.into(), "My other addresses",
            "Addresses that are also you, such as a personal Gmail. Reply all leaves them out.", "")];
        for address in crate::other_addresses::from_prefs(&s.prefs, login) {
            rows.push(row("button", format!("{OTHER_ADDRESS_REMOVE}{address}"), &address, "", "Remove"));
        }
        rows.push(row("text", OTHER_ADDRESS_INPUT.into(), "Email address", "", &self.other_address_input));
        rows.push(row("button", OTHER_ADDRESS_ADD.into(), "Save this address", "", "Add"));
        rows
    }

    pub(super) fn edit_other_addresses(&mut self, key: &str) -> Option<Result<(), String>> {
        let add = key == OTHER_ADDRESS_ADD;
        let address = if add { &self.other_address_input } else { key.strip_prefix(OTHER_ADDRESS_REMOVE)? };
        let login = self.login.as_deref().filter(|_| !self.accounts_only && self.tab_id() == crate::settings::page::ACCOUNT);
        let result = login.ok_or_else(|| "Sign in to manage your other addresses.".to_string())
            .and_then(|login| crate::other_addresses::edit(login, address, add));
        if result.is_ok() {
            if add { self.other_address_input.clear(); }
            self.load();
        }
        Some(result)
    }

    pub(super) fn tag_menu_pick(&mut self, login: &str, tag: &str, choice: usize) -> Act {
        if self.tab_id() != settings::page::FOLDERS || self.login.clone().unwrap_or_else(crate::mail::view_login) != login {
            return Act::None;
        }
        let shown = |key: String| self.row_by_key(settings::page::FOLDERS, &key).is_some();
        if !shown(format!("tag.rename:{tag}")) && !shown(format!("folders.tag.edit:{tag}")) { return Act::None; }
        if choice == usize::MAX { return Act::Button(format!("tag.delete:{tag}")); }
        let row = row_of("select", format!("tag.colour:{tag}"), "Colour", "", "");
        self.tag_apply(&row, FormValue::Choice(choice))
    }

    /// A change on the Email tags section's own rows: the new tag's name and colour (kept on the
    /// page until Create), a tag's rename and colour (saved for this login at once).
    fn tag_apply(&mut self, r: &SettingRow, v: FormValue) -> Act {
        let login = self.login.clone().unwrap_or_else(crate::mail::view_login);
        match (r.key.as_str(), &v) {
            (crate::settings::TAG_NEW_NAME, FormValue::Text(t)) => { self.tag_name = t.clone(); Act::Redraw }
            (crate::settings::TAG_NEW_COLOUR, FormValue::Choice(i)) => {
                if let Some(c) = crate::tags::PALETTE.get(*i) { self.tag_colour = (*c).to_string(); }
                Act::Redraw
            }
            _ => {
                let mut defs = crate::tags::defs_for(&login);
                let done = if let Some(id) = r.key.strip_prefix("tag.rename:") {
                    match &v { FormValue::Text(t) => crate::tags::rename(&mut defs, id, t), _ => Ok(()) }
                } else if let Some(id) = r.key.strip_prefix("tag.colour:") {
                    // a colour outside the palette (a custom one, offered as its own last choice)
                    // stays as it is
                    let current = defs.iter().find(|d| d.id == id).map(|d| d.color.clone()).unwrap_or_default();
                    let chosen = match &v {
                        FormValue::Choice(i) => crate::tags::PALETTE.get(*i).map(|c| (*c).to_string()).unwrap_or(current),
                        _ => current,
                    };
                    crate::tags::set_color(&mut defs, id, &chosen);
                    Ok(())
                } else { Ok(()) };
                match done {
                    Ok(()) => {
                        crate::tags::save_for(&login, &defs);
                        self.refused.retain(|x| x.key != r.key);
                        self.load();
                        Act::Applied(r.key.clone())
                    }
                    // a duplicate name or a blank one: said under the field, which keeps the text
                    Err(e) => match &v {
                        FormValue::Text(t) => self.refuse(&r.key, t, e),
                        _ => { self.load(); Act::Say(e) }
                    },
                }
            }
        }
    }

    /// Makes the tag typed on the Folders page: its id, or why not (empty, a name taken at that
    /// level, too long). The name is kept for another try when it fails.
    pub(super) fn create_tag(&mut self) -> Result<String, String> {        let login = self.login.clone().unwrap_or_else(crate::mail::view_login);
        let mut defs = crate::tags::defs_for(&login);
        let colour = self.custom_tag_colour(&self.tag_colour)?;
        let id = crate::tags::add_path(&mut defs, &self.tag_name, &colour)?;
        crate::tags::save_for(&login, &defs);
        self.tag_name.clear();
        self.load();
        Ok(id)
    }

    pub(super) fn delete_memory(&mut self, key: &str) -> Result<(), String> {
        let note = self.memory_note(key).ok_or("This note isn't shown any more.")?.to_string();
        self.delete_memory_note(&note)
    }

    /// The text of the saved note on row `key` (`memory.delete.N`), while it is shown.
    pub(super) fn memory_note(&self, key: &str) -> Option<&str> {
        self.rows.iter().find(|r| r.key == key && r.kind == "memory-note").map(|r| r.text.as_str())
    }

    /// Deletes the saved note with this text (asked about first: `Ask::SettingsDelete`), when
    /// it is still one of the shown account's notes on the AI page.
    pub(super) fn delete_memory_note(&mut self, note: &str) -> Result<(), String> {
        let account = self.login.as_deref().filter(|_| self.store && self.tab_id() == crate::settings::page::AI)
            .ok_or("Assistant memory is unavailable here.")?;
        if !self.rows.iter().any(|r| r.kind == "memory-note" && r.text == note) { return Err("This note isn't shown any more.".into()); }
        crate::assistant::memory::Store::profile().delete(account, note).map_err(|e| e.to_string())?;
        self.load();
        Ok(())
    }

    /// The title a chat transcript is listed under (its first message), while it is listed.
    pub(super) fn chat_title(&self, id: &str) -> Option<&str> {
        let key = format!("chat.view.{id}");
        self.rows.iter().find(|r| r.key == key).map(|r| r.label.as_str())
    }

    /// Deletes a saved chat (asked about first): its transcript closes if it is open.
    pub(super) fn delete_chat(&mut self, id: &str) -> Result<(), String> {
        let login = self.login.clone().filter(|_| self.store && self.tab_id() == crate::settings::page::AI)
            .ok_or("Chat history is unavailable here.")?;
        crate::assistant::chat_archive::remove(&login, id).map_err(|e| e.to_string())?;
        if self.lines.as_ref().is_some_and(|l| l.key == format!("chat.view.{id}")) { self.lines = None; }
        self.load();
        Ok(())
    }

    pub(super) fn open_chat_history(&mut self, id: &str) -> Result<(), String> {
        let login = self.login.as_deref().filter(|_| self.store && self.tab_id() == crate::settings::page::AI).ok_or("Chat history is unavailable here.")?;
        let chat = crate::assistant::chat_archive::list(login).map_err(|err| err.to_string())?.into_iter()
            .find(|chat| chat["id"] == id).ok_or("This transcript was removed.")?;
        let transcript = chat["messages"].as_array().into_iter().flatten().filter_map(|message| {
            let speaker = if message["role"] == "user" { "You" } else { "Assistant" };
            Some(format!("{speaker}\n{}", message["text"].as_str()?))
        }).collect::<Vec<_>>().join("\n\n");
        let area = crate::ui::caret::style(TextArea::with_text(&transcript)).read_only(true).tab_key(TabKey::MoveFocus)
            .menu_look(crate::ui::elevation::menu_look()).timer_name("mdmail.area.archive-chat");
        self.lines = Some(Lines { key: format!("chat.view.{id}"), tab: settings::page::AI.into(), label: "Chat transcript".into(), desc: String::new(),
            area, saving: None, script_before: None, rect: Rect::default(), frame: Rect::default(), save: Rect::default(), cancel: Rect::default(), hover: None, header: Default::default(), text_viewport: None,
            original: String::new(), editable: false, login: self.login.clone(), ready: false });
        Ok(())
    }

    /// The controls of action row `row`: an address's Edit, Primary pill and menu, the page's
    /// own (`PageSpec::controls`), and a form's end, Cancel then its commit (`footer`), on every
    /// page. None (`RowControls::new()`) for a plain action row.
    pub(super) fn action_controls(&self, row: &SettingRow) -> RowControls {
        let has = |f: &str| row.options.iter().any(|x| x == f);
        let mut c = RowControls::new();
        if row.kind == "account-card" {
            c = account::card_controls(row);
        } else if row.kind == "identity" {
            c = c.button(row.text.clone());
            if has(crate::server_settings::IDENT_PRIMARY) { c = c.pill("Primary"); }
            if has(crate::server_settings::IDENT_MORE) { c = c.more_items_full(identity_items(&row.options)); }
        }
        if let Some(controls) = (self.spec().controls)(self, row) { c = controls; }
        if let Some(controls) = self.footer_controls(row) { c = controls; }
        if row.kind == "wrapped-ai-show" {
            // the word follows the key above it however it was shown or hidden (this
            // button, Ctrl+Shift+U, the keys hidden on a reload)
            c = c.button(row.text.clone());
        }
        c
    }

    /// What the inline form draws beyond its rows: each group's description under its heading,
    /// the theme as cards and the mail layout as previews (the mockups' appearance page).
    fn decorate(&mut self) {
        // a narrow API key's Show or Hide button says what the key above it is now
        for k in 1..self.rows.len() {
            if self.rows[k].kind == "wrapped-ai-show" {
                let shown = self.form.is_secret_shown(self.control_id(k - 1));
                self.rows[k].text = if shown { "Hide" } else { "Show" }.into();
            }
        }
        // Keep Password & sign-in's taller end spacing from the redesigned form.
        if self.tab_id() == settings::page::SECURITY { self.form.describe_group(FORM_TAIL, " "); }
        for r in 0..self.rows.len() {
            let row = &self.rows[r];
            let control_id = self.control_id(r);
            let control = form_row(control_id, row);
            let wrap_choice = self.wrapped_for_row(row).is_some_and(|layout| layout.wrap_choice);
            if wrap_choice {
                if let Some(id) = control.as_ref().and_then(Row::id) {
                    self.form.show_with_controls(id, RowControls::new().dropdown_label("Change").more_reported());
                    self.form.describe_action(id, "");
                }
            }
            let wrapped_help = self.is_wrapped_help(row);
            if let Some(id) = control.as_ref().and_then(Row::id) {
                if catalog::dependency(&row.key).is_some() {
                    self.form.show_as_child(id);
                    let reason = self.disabled.contains(&row.key)
                        .then(|| if wrapped_help {
                            " ".into()
                        } else {
                            self.scope_help(&row.key, &row.desc).unwrap_or_else(|| row.desc.clone())
                        });
                    self.form.set_disabled(id, reason);
                }
                if matches!(control, Some(Row::Toggle { .. })) {
                    if matches!(row.kind.as_str(), "model" | "account-folder") {
                        self.form.show_as_checkbox(id);
                        self.form.set_row_code(id, if row.kind == "model" && !wrapped_help { &row.desc } else { "" });
                    } else {
                        self.form.show_as_switch(id);
                        self.form.set_row_code(id, "");
                    }
                }
                if matches!(control, Some(Row::Text { .. })) {
                    let suffix = if ai::key_test(&row.key).is_some() && self.key_show_below {
                        // its Show word is under it, beside Test connection
                        FieldSuffix::default()
                    } else if ai::key_test(&row.key).is_some() && self.tests_below.contains(&row.key) {
                        FieldSuffix::new().show_secret("Show", "Hide")
                    } else if ai::key_test(&row.key).is_some() {
                        FieldSuffix::new().show_secret("Show", "Hide").button("Test connection")
                    } else if row.key == "server.vacation.forwardTo" && self.vacation_forward_inline() {
                        FieldSuffix::new().button("Save forwarding")
                    } else if row.key.starts_with("tag.rename:") && (self.tab_id() != settings::page::FOLDERS || self.folders_view.editor.is_none()) {
                        FieldSuffix::new().button(row.options.get(row.index as usize).map_or("Colour", String::as_str))
                    } else { FieldSuffix::default() };
                    self.form.show_with_suffix(id, suffix);
                }
                self.form.set_status(id, self.row_status(row));
            }
            if row.kind == "section" {
                let desc = self.section_desc(row);
                if !desc.is_empty() {
                    self.form.describe_group(&row.label, if wrapped_help { "" } else { &desc });
                }
            }
            // an address: Edit, the Primary pill and the overflow button, drawn and stepped
            // through by the form (`RowControls`), including the overflow menu. Other action
            // rows have their mark taken off: marks are kept by
            // id through `set_rows`
            if matches!(control, Some(Row::Action { .. })) {
                let c = self.action_controls(row);
                self.form.show_with_controls(control.as_ref().and_then(Row::id).unwrap(), c);
            }
            if is_ai_model(&row.key) && row.kind == "text" {
                if let Some(cid) = control.as_ref().and_then(Row::id) {
                    let items = self.ai_model_items(&row.key);
                    self.form.show_as_combo(cid, items.iter().map(|(title, detail)| (title.as_str(), detail.as_str())));
                }
            }
            // a read-only value and a note (toolkit Form row marks)
            if matches!(row.kind.as_str(), "value" | "empty") || (row.kind.starts_with("wrapped-") && row.text == "padded")
                || (row.kind == "account-card" && account::card_is_static(row)) {
                if let Some(id) = control.as_ref().and_then(Row::id) {
                    if id & VALUE_ID != 0 { self.form.show_as_value(id); }
                    else { self.form.show_as_note(id); }
                }
            } else if matches!(row.kind.as_str(), "folder-swatches" | "vacation-space" | "vacation-template" | "vacation-preview")
                || is_card_wrapped(row)
            {
                self.form.show_as_note(NOTE_ID | control_id);
            }
            // every action row is told its line, an empty one too: the marks are kept by id
            // through `set_rows`, and the id may now be another row
            if matches!(control, Some(Row::Action { .. })) {
                let mut help = action_help(row);
                if wrapped_help {
                    help.clear();
                } else if !matches!(row.kind.as_str(), "folder-card" | "tag-card") {
                    help = self.scope_help(&row.key, &help).unwrap_or(help);
                }
                self.form.describe_action(control.as_ref().and_then(Row::id).unwrap(), help);
            }
        }
        (self.spec().decorate)(self);
        self.hold_footers();
        // a measured choice's presentation (`wrap_form_help`), on every page: segments while
        // they fit, else a drop-down (the toolkit would choose by its own threshold)
        for layout in self.wrapped.iter().filter(|layout| !layout.wrap_choice) {
            let id = self.row_by_key(self.tab_id(), &layout.key).filter(|&i| self.measured_choice(&self.rows[i]))
                .and_then(|i| form_row(self.control_id(i), &self.rows[i])).and_then(|row| row.id());
            if let Some(id) = id {
                if layout.dropdown { self.form.show_as_dropdown(id); }
                else { self.form.show_as_segments(id); }
            }
        }
        if let Some(id) = self.rows.iter().position(|r| r.kind == "select" && r.key == "theme").map(|i| self.control_id(i)) {
            // the mockups' pictures: the side column a shade off the pane (243 / 38), not the bar colour
            // the pictures show the accent chosen (the brand's own by default)
            let accent = crate::settings::str_pref(crate::settings::ACCENT_KEY, "theme");
            let custom = crate::settings::str_pref(crate::settings::ACCENT_CUSTOM_KEY, "");
            let colours = |theme: &str| crate::ui::metrics::Colours::resolve(theme, None, &accent, &custom).pal;
            let (mut light, mut dark) = (colours("light"), colours("dark"));
            light.bar = [243, 243, 243];
            dark.bar = [38, 38, 38];
            let (l, d) = (ThemePreview::of(&light), ThemePreview::of(&dark));
            // options, as the mockup lists them: System (light and dark side by side), Light, Dark, Warm, Cool
            self.form.show_as_theme_cards(id, vec![
                ThemeCard::split("System", l, d), ThemeCard::new("Light", l), ThemeCard::new("Dark", d),
                ThemeCard::new("Warm", ThemePreview::of(&colours("warm"))), ThemeCard::new("Cool", ThemePreview::of(&colours("cool"))),
            ]);
        }
    }

    /// Shows page `i` of the list.
    pub fn open(&mut self, i: usize) -> bool {
        // a hidden page opens too (a link, a search hit): it is listed while open, with its note
        if i >= self.tabs.len() || !(self.shown.contains(&i) || self.query.is_empty() && self.hidden_reason(&self.tabs[i].id).is_some()) { return false; }
        self.flush_deferred();
        self.stash_lines();
        self.account_heading = AccountHeading::default();
        if i != self.tab {
            // an editor opened from a search returns to it only from its own page
            self.search_return = None;
            self.contacts_view.retain_draft();
            self.retain_folder_draft();
            self.vacation_view = Default::default(); self.server_ready = false; self.server_loading = false; self.sync_passphrase = Default::default(); self.drop_refused();
        }
        self.tab = i;
        self.form_heading = LinesHeader::from_top();
        self.reshow();
        self.reveal_match = !self.query.is_empty();
        self.match_flash = None;
        self.ai_split.wide = false;
        self.ai_reveal_focus = None;
        self.back_list = false;
        self.list_wiped = false;
        self.form = Form::new("", vec![]);
        self.load();
        // the list scrolls to it at the next draw, when its height is known
        self.nav_reveal = true;
        true
    }

    /// Shows the page with this id (or the old id of a page it took in: "rules" opens Filters, and
    /// "rules/server.vacation.<key>" Out of office).
    pub fn open_id(&mut self, id: &str) -> bool {
        let (page, key) = id.split_once('/').unwrap_or((id, ""));
        let target = if key.is_empty() { page } else { key };
        // Without a keystore there is no admin key row. Leave the page accessible.
        if let Some((destination, label)) = catalog::deep_link(target).filter(|_| self.store || target != "admin") {
            let Some(i) = self.tabs.iter().position(|tab| tab.id == destination) else { return false };
            self.search("");
            if self.open(i) {
                // A page alias still opens the entire page. Scroll to the
                // corresponding control without narrowing the list of rows.
                if let Some(row) = catalog::alias_row(target) {
                    self.find.field_mut().set_text("");
                    self.reveal_form_control(row.into());
                    return true;
                }
                self.find.field_mut().set_text(&label);
                self.search(&label);
                self.back_list = false;
                self.reveal_match = true;
                return true;
            }
            return false;
        }
        let id = settings::page_def(page).map_or(page, |d| d.id);
        if id == settings::page::ACCOUNT && matches!(page, "addresses" | "identities") {
            self.account_view.show_addresses();
        }
        // `rules` (Rules & auto-reply) aliases Filters; its out-of-office keys went to Out of office
        let id = if id == settings::page::FILTERS && key.starts_with("server.vacation.") { settings::page::VACATION } else { id };
        match self.tabs.iter().position(|t| t.id == id) { Some(i) => self.open(i), None => false }
    }

    /// Applies a text typed and not yet applied, to the row with its key on its page; dropped
    /// when that row is gone.
    pub fn flush(&mut self) -> Act {
        let Some(t) = self.pending.take() else { return Act::None };
        match self.row_by_key(&t.tab, &t.key) {
            Some(i) => self.apply(self.control_id(i), FormValue::Text(t.text)),
            None => Act::None,
        }
    }

    /// Row `key`'s index on the page shown, when that page is `tab`.
    pub fn row_by_key(&self, tab: &str, key: &str) -> Option<usize> {
        if key.is_empty() || tab != self.tab_id() { return None; }
        self.rows.iter().position(|r| r.key == key)
    }

    fn form_row_index(&self, id: u32) -> Option<usize> {
        let base = if id & EDITOR_ID != 0 { id & !(NOTE_ID | VALUE_ID | CHILD_ID | AI_MODEL) } else { id & !(CHILD_ID | AI_MODEL) };
        if self.row_ids.len() == self.rows.len() {
            if let Some(i) = self.row_ids.iter().position(|&x| x == base) { return Some(i); }
        } else if id & EDITOR_ID != 0 {
            return self.rows.iter().position(|r| self.editor_ids.get(&r.key) == Some(&base));
        }
        // a row's place (the automation's `settings set N`, rows set without the form)
        (id & EDITOR_ID == 0).then_some(base as usize).filter(|&i| i < self.rows.len())
    }

    fn ai_model_items(&self, key: &str) -> Vec<(String, String)> {
        let Some((conn_id, _)) = ai::conn_field(key) else { return Vec::new() };
        let scratch;
        let form = if let Some(f) = &self.ai_form { f } else { scratch = ai::for_file(); &scratch };
        let Some(c) = form.conn(conn_id) else { return Vec::new() };
        c.known_models().into_iter().map(|m| {
            let title = if m.name.is_empty() { m.id.clone() } else { m.name };
            (title, m.id)
        }).collect()
    }

    /// Row `i`'s control as the form knows it: its id with the marks `form_row` adds (a
    /// dependent row's child mark): what `Form::focus_row` takes.
    pub(super) fn form_id(&self, i: usize) -> Option<u32> {
        form_row(self.control_id(i), self.rows.get(i)?).and_then(|row| row.id())
    }

    pub(super) fn control_id(&self, i: usize) -> u32 {
        self.row_ids.get(i).copied().filter(|_| self.row_ids.len() == self.rows.len()).unwrap_or(i as u32)
    }

    /// [`flush`](Self::flush) where the window does not hear the answer at once: kept for it
    /// (`take_deferred`), so a server row's typed text still goes out.
    fn flush_deferred(&mut self) {
        let a = self.flush();
        if !matches!(a, Act::None | Act::Redraw) { self.deferred.push(a); }
    }

    /// Text typed on the page that is not saved yet, or a text row or script being edited: a
    /// background read must not rebuild the rows under it.
    pub fn busy_typing(&self) -> bool {
        self.pending.is_some() || self.lines.is_some() || !self.deferred.is_empty()
            || (self.ai_form_has_focus() && self.form.focused_text_id().is_some()) || self.find_focus
    }

    /// What the page did that the window has not handled yet.
    pub fn take_deferred(&mut self) -> Vec<Act> { std::mem::take(&mut self.deferred) }

    pub fn forget_ai_form(&mut self) {
        self.cancel_ai_check();
        self.ai_form = None;
        self.ai_saved = None;
        self.hide_ai_keys();
        self.ai_feedback.clear();
        if self.tab_id() == crate::settings::page::AI {
            // a changed editor is put aside, not lost
            self.stash_lines();
            self.rows.clear();
            self.reset_form();
        }
    }

    /// The AI page's view: its tab and connection, or every row while a search is on.
    fn ai_view_now(&self) -> ai::View {
        ai::View { all: !self.query.is_empty(), ..self.ai_view.clone() }
    }

    /// A Connections button (select, add, make default, remove) on the form; false for another key.
    pub(super) fn ai_connection_button(&mut self, key: &str) -> bool {
        self.select_ai_connection(key, true)
    }

    fn select_ai_connection(&mut self, key: &str, focus_details: bool) -> bool {
        let Some(form) = self.ai_form.as_mut() else { return false };
        let previous = self.ai_view.selected(form).map(|c| c.id.clone());
        let Some(selected) = ai::button(form, key) else { return false };
        if key != ai::ADD && !key.starts_with(ai::SELECT) { self.cancel_ai_check(); }
        self.ai_view.selected = selected;
        self.ai_view.tab = ai::Tab::Connections;
        self.hide_ai_keys();
        let current = self.ai_form.as_ref().and_then(|form| self.ai_view.selected(form)).map(|c| &c.id);
        if self.ai_split.wide && current != previous.as_ref() { self.reset_form(); }
        self.load();
        // the keyboard goes to the connection's first row after Add or Edit
        if self.ai_split.wide { self.ai_split.reveal_selected(); }
        if focus_details && (key == ai::ADD || key.starts_with(ai::SELECT)) {
            if self.ai_split.wide && self.kb && !self.ai_form_has_focus() {
                self.focus_first_ai_detail();
                return true;
            }
            self.ai_split.focus = ai_split::Focus::Form;
            if let Some(i) = self.ai_view.selected.as_deref().and_then(|id| self.rows.iter().position(|r| r.key == ai::conn_key(id, "name"))) {
                if let Some(id) = self.form_id(i) { self.form.focus_row(id); }
            }
        } else if self.kb && key.starts_with(ai::MAKE_DEFAULT) {
            // The default description adds height above the button. Reveal it after layout.
            self.ai_reveal_focus = self.form.focus_id().filter(|&id| self.form_row_index(id).is_some_and(|i| self.rows[i].key == key));
        }
        true
    }

    pub(super) fn hide_ai_keys(&mut self) {
        if self.tab_id() != crate::settings::page::AI { return; }
        let keys: Vec<usize> = self.rows.iter().enumerate().filter(|(_, r)| r.kind == "password" && r.key.starts_with("ai.")).map(|(i, _)| i).collect();
        for i in keys { self.form.set_secret_shown(self.control_id(i), false); }
        if self.key_show_below { self.decorate(); }
    }

    fn row_status(&self, row: &SettingRow) -> Option<(String, mdshared_ui::menu::ChipTone)> {
        use mdshared_ui::menu::ChipTone;
        if let Some(x) = self.refused.iter().find(|x| x.tab == self.tab_id() && x.key == row.key) {
            return Some((x.message.clone(), ChipTone::Error));
        }
        let (message, ok) = self.ai_feedback.get(&ai::key_test(&row.key).unwrap_or_else(|| row.key.clone()))?;
        let tone = match ok { Some(true) => ChipTone::Success, Some(false) => ChipTone::Error, None => ChipTone::Neutral };
        let text = if row.desc.starts_with(ai::KEY_REENTRY) { format!("{} {message}", ai::KEY_REENTRY) } else { message.clone() };
        Some((text, tone))
    }

    pub(super) fn expire_ai_feedback(&mut self, key: &str) -> bool {
        // An earlier result timer may fire while another check of the same row is running.
        if !self.ai_feedback.get(key).is_some_and(|(_, result)| result.is_some()) { return false; }
        self.ai_feedback.remove(key);
        if self.tab_id() == crate::settings::page::AI {
            if let Some(index) = self.rows.iter().position(|r| ai::key_test(&r.key).unwrap_or_else(|| r.key.clone()) == key) {
                self.form.set_status(self.control_id(index), None);
            }
        }
        true
    }

    pub(super) fn set_ai_feedback(&mut self, key: String, message: &str, ok: Option<bool>) {
        if let Some(form) = &self.ai_form { self.ai_feedback.insert(key, (form.redact(message), ok)); }
    }

    pub fn cancel_ai_check(&mut self) {
        if let Some((key, cancel, _)) = self.ai_check.take() {
            cancel.cancel();
            self.ai_feedback.remove(&key);
        }
    }

    /// Applies a change of the form's row `id`.
    pub fn apply(&mut self, id: u32, v: FormValue) -> Act {
        let chosen = match (&v, self.form_row_index(id)) {
            (FormValue::Choice(c), Some(i)) if self.rows[i].kind == "select" && !self.disabled.contains(&self.rows[i].key) =>
                Some((self.rows[i].key.clone(), *c, self.rows[i].options.clone())),
            _ => None,
        };
        let act = self.apply_value(id, v);
        // A choice is shown from its row whenever it is not a drop-down the form holds (a long
        // choice under its label with Change, `wrap_form_help`): a change the page keeps in
        // memory without reading its rows again (an editor's draft) still moves the row's
        // selection, so the caption, the menu's check and a later resize show what was chosen.
        // The choice is found again by what it says, never by its old position: the handler may
        // have built the row again with other options (a "Choose a folder" placeholder gone), and
        // the old position then names another choice than the one stored.
        if let Some((key, choice, before)) = chosen.filter(|_| !matches!(act, Act::Say(_))) {
            if let Some(i) = self.rows.iter().position(|r| r.key == key && r.kind == "select") {
                if let Some(now) = same_choice(&before, choice, &self.rows[i].options) {
                    if choice_index(&self.rows[i]) != now {
                        self.rows[i].index = now as i32;
                        if self.wrapped_for(&key).is_some_and(|layout| layout.wrap_choice) { self.reflow_form(); }
                    }
                }
            }
        }
        act
    }

    fn apply_value(&mut self, id: u32, v: FormValue) -> Act {
        let Some(r) = self.form_row_index(id).map(|i| self.rows[i].clone()) else { return Act::None };
        if r.key.is_empty() || self.disabled.contains(&r.key) { return Act::None; }
        if let FormValue::Text(text) = &v {
            if self.tab_id() == settings::page::CONTACTS && self.edit_contacts_text(&r, text) { return Act::Redraw; }
        }
        if let Some(action) = self.folder_value(&r.key, &v) { return action; }
        if let Some(action) = self.calendar_apply(&r.key, &v) { return action; }
        if r.key == account::ALL_MAIL_VIEW || r.key.starts_with("all-mail:folder:") {
            return if matches!(v, FormValue::Bool(on) if on != r.on) { Act::Button(r.key) } else { Act::None };
        }
        if r.key == account::SEARCH_FOLDERS {
            if let FormValue::Text(query) = v { self.account_view.filter(&query); self.load(); }
            return Act::Redraw;
        }
        // the field model: a wrong value stays in its field with the error under it
        if let (Some(commit::Commit::Field), FormValue::Text(t)) = (commit::of(&r), &v) {
            if let Some(message) = commit::field_error(&r.key, t) { return self.refuse(&r.key, t, message); }
            self.refused.retain(|x| x.key != r.key);
        }
        if r.key.starts_with("deviceSync.") && !self.store { return Act::None; }
        if r.key == "deviceSync.passphrase" {
            if let FormValue::Text(value) = v { self.sync_passphrase = zeroize::Zeroizing::new(value); }
            return Act::Redraw;
        }
        // turning sync on pins the account shown in the dropdown, so a later login change
        // cannot move sync to another account (F21)
        if r.key == crate::device_sync::ENABLED && v == FormValue::Bool(true) {
            let stored = settings::str_pref(crate::device_sync::ACCOUNT, "");
            let choices = crate::device_sync::account_choices();
            if !choices.iter().any(|(key, _)| *key == stored) {
                if let Some((key, _)) = choices.into_iter().next() {
                    Settings::put(crate::device_sync::ACCOUNT, Some(json!(key)));
                }
            }
        }
        if r.key == crate::device_sync::ACCOUNT {
            if let FormValue::Choice(index) = v {
                let stored = settings::str_pref(crate::device_sync::ACCOUNT, "");
                let choices = crate::device_sync::account_choices();
                // the "Choose an account" placeholder comes first when nothing listed is pinned
                let placeholder = !choices.iter().any(|(key, _)| *key == stored);
                let index = if placeholder { (index as usize).checked_sub(1) } else { Some(index as usize) };
                if let Some((key, _)) = index.and_then(|i| choices.get(i)) {
                    Settings::put(&r.key, Some(json!(key)));
                    self.reset_form();
                    self.load();
                }
            }
            return Act::Redraw;
        }
        // the Email tags section's rows: the tags are mdmail's own, saved with the account's
        // settings (never a server setting), so they are written here
        if r.key.starts_with("tag.") { return self.tag_apply(&r, v); }
        if r.key == OTHER_ADDRESS_INPUT {
            if let FormValue::Text(text) = v { self.other_address_input = text; }
            return Act::Redraw;
        }
        // a server-backed row: the window writes it through server_settings
        let json_of = |v: &FormValue| match v {
            FormValue::Bool(b) => json!(b),
            FormValue::Choice(i) => json!(i),
            FormValue::Number(n) => json!(n),
            FormValue::Text(t) => json!(t),
        };
        let key = if r.kind == "rule" { format!("server.rule.toggle:{}", r.key) } else { r.key.clone() };
        if key.starts_with("server.") && self.waits_for_key(&key) {
            self.load();
            let message = if key.starts_with("server.sec.client.") { "The sign-in client settings are still loading or saving." } else { self.wait_text() };
            return Act::Say(message.into());
        }
        if key.starts_with("server.") { return Act::Server(key, json_of(&v)); }
        if r.key == ai::TAB && self.tab_id() == crate::settings::page::AI {
            if let FormValue::Choice(i) = v {
                if let Some((tab, _)) = ai::TABS.get(i) { self.ai_view.tab = *tab; }
                self.hide_ai_keys();
                self.load();
            }
            return Act::Redraw;
        }
        if needs_store(&r.key) && !self.store {
            self.load();
            return Act::Say("Not in the demo: this setting is kept with the AI key.".into());
        }
        if r.key.starts_with("ai.") && self.tab_id() == crate::settings::page::AI {
            let conn = ai::conn_field(&r.key).map(|(id, _)| id.to_string());
            // a change of the address (typed or from a preset) or the type forgets the typed key
            let state = |page: &Self| conn.as_deref().and_then(|id| page.ai_form.as_ref()?.conn(id)
                .map(|c| (c.base_url.trim().trim_end_matches('/').to_string(), c.kind, !c.key.is_empty())));
            let before = state(self);
            if self.ai_form.as_mut().is_some_and(|form| ai::edit(form, &r.key, v)) {
                let after = state(self);
                let resets_key = matches!((&before, &after), (Some((b, k, _)), Some((a, ka, _))) if b != a || k != ka);
                let cleared_key = resets_key && matches!((&before, &after), (Some((_, _, true)), Some((_, _, false))));
                // editing a connection found by a search opens it when the search is cleared
                let model_of = r.key.strip_prefix("ai.show-model.").and_then(|m| m.split_once(':')).map(|(id, _)| id.to_string());
                match conn.or(model_of) {
                    Some(id) => { self.ai_view.selected = Some(id); self.ai_view.tab = ai::Tab::Connections; }
                    None if r.key == "ai.memory" => self.ai_view.tab = ai::Tab::Memory,
                    None => self.ai_view.tab = ai::Tab::Assistant,
                }
                self.cancel_ai_check();
                self.ai_feedback.clear();
                if cleared_key {
                    self.ai_feedback.insert(ai::SAVE.into(), ("Address changed. Re-enter the API key for this address.".into(), None));
                }
                if resets_key {
                    self.hide_ai_keys();
                    self.form.set_undo(false);
                }
                self.load();
                if resets_key { self.form.set_undo(true); }
            }
            return Act::Redraw;
        }
        // registers with Windows: not from the demo or a test run
        if needs_system(&r.key) && !self.store {
            self.load();
            return Act::Say("The demo cannot change which apps start at sign-in.".into());
        }
        // Start with Windows: registered first, so a refusal leaves the setting as it was
        if needs_system(&r.key) {
            if let Err(e) = crate::desktop::setting_changed(&r.key, v == FormValue::Bool(true), true) { self.load(); return Act::Say(e); }
        }
        if r.key == "doNotDisturb" {
            Self::set_do_not_disturb(Some(self), v == FormValue::Bool(true));
            return Act::Applied(r.key);
        }
        let mut cfg = self.config();
        settings::with_live(|s| {
            let value = stored_value(s, &r, &v);
            s.set(&r.key, value, &mut cfg);
        });
        // Bulwark's desktop page: autostart is registered, a channel change checks again
        let said = if r.key.starts_with("desktop.") && !needs_system(&r.key) && self.store {
            let on = !matches!(v, FormValue::Bool(false));
            crate::desktop::setting_changed(&r.key, on, true).err()
        } else { None };
        if let Some(e) = said { self.load(); return Act::Say(e); }
        // a change can bring rows in or take them out (Start in the tray under Start with Windows)
        self.load();
        Act::Applied(r.key)
    }

    /// The field `key` refused `text`: the page is laid out again with the text in the field and
    /// `message` under it. Nothing is written.
    fn refuse(&mut self, key: &str, text: &str, message: String) -> Act {
        let tab = self.tab_id().to_string();
        self.refused.retain(|x| !(x.tab == tab && x.key == key));
        self.refused.push(commit::Refused { tab, key: key.to_string(), text: text.to_string(), message });
        self.load();
        Act::Redraw
    }

    /// The page is left with text its fields refused: the text goes, and the window is told
    /// (`take_deferred`) that it was not saved.
    pub fn drop_refused(&mut self) {
        for x in std::mem::take(&mut self.refused) {
            let label = self.rows.iter().find(|r| r.key == x.key).map(|r| r.label.clone())
                .filter(|l| !l.is_empty()).unwrap_or_else(|| "A setting".into());
            self.deferred.push(Act::Say(format!("{label} was not saved: {}", x.message)));
        }
    }

    /// What a field shows as its value: the refused text is not the saved one.
    pub fn refused_text(&self, key: &str) -> Option<&str> {
        self.refused.iter().find(|x| x.tab == self.tab_id() && x.key == key).map(|x| x.text.as_str())
    }

    /// The error under field `key`, when it refused what was typed (tests and the automation).
    pub fn field_error(&self, key: &str) -> Option<&str> {
        self.refused.iter().find(|x| x.tab == self.tab_id() && x.key == key).map(|x| x.message.as_str())
    }

    /// What the form said, as the window's act.
    fn outcome(&mut self, o: Outcome) -> Act {
        match o {
            Outcome::None => Act::None,
            Outcome::Unused => Act::Unused,
            Outcome::Redraw => Act::Redraw,
            Outcome::Changed { id, value: FormValue::Text(t) } => {
                if self.pending.as_ref().is_some_and(|p| p.id != id) { self.flush_deferred(); }
                let key = self.form_row_index(id).map(|i| self.rows[i].key.clone()).unwrap_or_default();
                if key.starts_with("server.rule.condition.") { return Act::Server(key, json!(t)); }
                if key == OTHER_ADDRESS_INPUT {
                    self.other_address_input = t;
                    return Act::Redraw;
                }
                if key == account::SEARCH_FOLDERS { return self.apply(id, FormValue::Text(t)); }
                if self.tab_id() == settings::page::CONTACTS { return self.apply(id, FormValue::Text(t)); }
                // a template's typing not applied yet is a change to the form as well: a save
                // on its way then keeps the editor open (its answer would close it, dropping it)
                if key.starts_with("server.tpl.") {
                    if let Some(cache) = &self.srv { crate::server_settings::template_typed(cache); }
                }
                self.pending = Some(Typed { id, key, tab: self.tab_id().to_string(), text: t });
                self.update_security_create();
                Act::Redraw
            }
            Outcome::Changed { id, value } => { self.flush_deferred(); self.apply(id, value) }
            Outcome::Action(id) => {
                // set_rows clears the completed press. Keep the row key and the slot first.
                let press = self.form.take_control_press();
                let Some(key) = self.form_row_index(id).map(|i| self.rows[i].key.clone()) else { return Act::None };
                let tab = self.tab_id().to_string();
                self.flush_deferred();
                // a form's footer: its Cancel presses the Cancel's key, a held commit says why
                if let Some(action) = self.footer_press(&key, press.as_ref().map(|press| press.slot)) { return action; }
                if let Some(action) = self.calendar_action(&key) { return action; }
                if tab == settings::page::VACATION && self.row_by_key(&tab, &key).is_some() {
                    if let Some(act) = self.vacation_action(&key, press) { return act; }
                }
                let Some(r) = self.row_by_key(&tab, &key).and_then(|i| self.rows.get(i)) else { return Act::None };
                if let Some(press) = press.filter(|press| press.slot == Slot::More)
                    .filter(|_| self.wrapped_for(&key).is_some_and(|layout| layout.wrap_choice)) {
                    let selected = choice_index(r);
                    if let Some(option) = press.item {
                        return if option != selected { self.apply(id, FormValue::Choice(option)) } else { Act::Redraw };
                    }
                    // The selected value is already visible above the trigger. Let the menu
                    // use the check-mark column for the option text in this compact layout.
                    let items = r.options.iter().enumerate().map(|(i, label)| Item::new(i, label)).collect();
                    self.form.open_reported_menu(id, items, Some(selected));
                    return Act::Redraw;
                }
                if let Some(test) = ai::key_test(&r.key) {
                    return if matches!(press, Some(ControlPress { slot: Slot::Button, .. })) {
                        Act::Button(test)
                    } else { Act::None };
                }
                if let Some(action) = self.folder_action(r, press) { return action; }
                if let Some(id) = key.strip_prefix("tag.rename:") {
                    return Act::Button(format!("tag.menu:{id}"));
                }
                if self.tab_id() == settings::page::CONTACTS && contacts::custom_action(r) {
                    return contacts::action(r, press.map(|p| (p.slot, p.item)));
                }
                if let Some(act) = composing::action(r, press) { return act; }
                match r.kind.as_str() {
                    "textarea" | "details" | "filter-code" => {
                        if r.key == filters::CODE { self.filters.invalidate(false); }
                        let mut area = crate::ui::caret::style(TextArea::with_text(&r.text)).tab_key(TabKey::MoveFocus).menu_look(crate::ui::elevation::menu_look()).timer_name("mdmail.area.settings-lines");
                        if r.kind == "details" {
                            area = area.read_only(true);
                            area.set_caret(0);
                        } else {
                            area.set_caret(r.text.len());
                        }
                        self.lines = Some(Lines { key: r.key.clone(), tab: self.tab_id().to_string(), label: r.label.clone(), desc: r.desc.clone(), area, script_before: (r.key == "server.sieve.text").then(|| r.text.clone()), saving: None, rect: Rect::default(), frame: Rect::default(), save: Rect::default(), cancel: Rect::default(), hover: None, header: Default::default(), text_viewport: None,
                            original: r.text.clone(), editable: r.kind != "details", login: self.login.clone(), ready: false });
                        Act::Redraw
                    }
                    "wrapped-ai-show" => {
                        // the Show or Hide word under a narrow key field: the key above it
                        let field = self.form_row_index(id).and_then(|i| i.checked_sub(1)).map(|k| self.control_id(k));
                        if let Some(field) = field { self.form.set_secret_shown(field, !self.form.is_secret_shown(field)); }
                        self.decorate();
                        Act::Redraw
                    }
                    "wrapped-ai-test" => Act::Button(r.key.clone()),
                    "button" | "memory-note" => Act::Button(if matches!(press, Some(ControlPress { slot: Slot::Pill, .. })) {
                        security::secondary_action(&r.key).unwrap_or_else(|| r.key.clone())
                    } else { r.key.clone() }),
                    "account-card" => account::card_action(r, press),
                    // An address's Edit button or chosen overflow action.
                    "identity" => match press {
                        Some(ControlPress { slot: Slot::Button, .. }) => Act::Button(r.key.clone()),
                        Some(ControlPress { slot: Slot::More, item: Some(item), .. }) => identity_action(r, item),
                        _ => Act::None,
                    },
                    _ => Act::None,
                }
            }
            Outcome::Closed => { self.flush_deferred(); self.drop_refused(); Act::Close }
        }
    }

    fn update_security_create(&mut self) {
        let Some(pending) = &self.pending else { return };
        let key = match pending.key.as_str() {
            "server.sec.app.desc" => "server.sec.app.create",
            "server.sec.key.desc" => "server.sec.key.create",
            _ => return,
        };
        let why = pending.text.trim().is_empty().then(|| "Enter a name to create it.".into());
        // its footer's Cancel still answers: the reason is held for the commit (`footer`), the
        // other credential's reason kept as it is
        self.hold_footer(key, why);
    }

    /// A live page whose server data has not been read since it was shown.
    pub fn waits_for_server(&self) -> bool { self.srv.is_some() && !self.server_ready }

    /// What a change made before the server data is here answers: still reading, or the read failed.
    pub fn wait_text(&self) -> &'static str {
        let failed = !self.server_loading && self.srv.as_ref().is_some_and(|c| !c.lock().unwrap_or_else(|e| e.into_inner()).error.is_empty());
        if failed { SERVER_FAILED } else { SERVER_WAIT }
    }

    pub fn waits_for_key(&self, key: &str) -> bool {
        if matches!(key, "server.sec.client.id" | "server.sec.client.secret" | "server.sec.client.remove-secret" | "server.sec.client.save") {
            return !self.srv.as_ref().is_some_and(|c| c.lock().unwrap_or_else(|e| e.into_inner()).sec.own_client_ready());
        }
        if !self.waits_for_server() { return false; }
        if key.starts_with("server.rule.") || key == "server.sieve.text" {
            return !self.srv.as_ref().is_some_and(|c| {
                let k = c.lock().unwrap_or_else(|e| e.into_inner());
                k.filters_loaded || k.demo
            });
        }
        if key.starts_with("server.vacation.") {
            return !self.srv.as_ref().is_some_and(|c| {
                let k = c.lock().unwrap_or_else(|e| e.into_inner());
                k.demo || crate::server_settings::vac_current(&k)
            });
        }
        true
    }

    /// Opens the editor of row `i` when it is a multi-line row (the automation's `lines N`).
    pub fn open_lines(&mut self, i: usize) -> Act {
        match self.rows.get(i) {
            Some(r) if matches!(r.kind.as_str(), "textarea" | "filter-code") || r.key == "server.sec.shown" => self.outcome(Outcome::Action(self.control_id(i))),
            _ => Act::None,
        }
    }

    /// Save (`keep`) or cancel the multi-line editor.
    pub fn close_lines(&mut self, keep: bool) -> Act {
        if self.lines.as_ref().is_some_and(|l| l.saving.is_some()) { return Act::None; }
        if keep && self.lines.as_ref().is_some_and(|l| l.key == "server.sieve.text") {
            if self.waits_for_server() { return Act::Say(self.wait_text().into()); }
            let l = self.lines.as_mut().unwrap();
            l.saving = Some(std::sync::Arc::new(()));
            return Act::Server(l.key.clone(), json!(l.area.text()));
        }
        let Some(l) = self.lines.take() else { return Act::None };
        if l.key == "deviceSync.status" { return Act::Redraw; }
        // a transcript is only read here: Done closes it (Delete transcript… asks first, `lines_secondary`)
        if l.key.starts_with("chat.view.") { return Act::Redraw; }
        // read-only text has nothing to save
        if !keep || !l.editable { return Act::Redraw; }
        let t = l.area.text().to_string();
        let Some(i) = self.row_by_key(&l.tab, &l.key) else {
            // the editor stays open with its text
            let said = format!("{}: the row is no longer on this page, so nothing was saved.", l.label);
            self.lines = Some(l);
            return Act::Say(said);
        };
        if l.key == crate::trustbook::TEXT_KEY {
            // compared with the list the editor opened from, not the page's last drawing
            let opened: Vec<String> = unify(&l.original).lines().map(str::trim).filter(|a| !a.is_empty()).map(String::from).collect();
            crate::trustbook::note_shown(&opened);
            crate::trustbook::set_pending(&t);
            // the editor and its text stay until the write succeeds (`finish_script_save`): a
            // refused or partly saved list is still there to correct
            let mut l = l;
            l.saving = Some(std::sync::Arc::new(()));
            self.lines = Some(l);
            return Act::Button(crate::trustbook::SAVE_KEY.into());
        }
        // the device's own list too: only what was typed against the list the editor opened from
        // changes, so a sender trusted or removed meanwhile (by the assistant) stays that way
        let t = if l.key == crate::trust::TRUSTED_KEY {
            rebase_trusted(&l.original, &t, &crate::trust::trusted_list(&crate::settings::snapshot()))
        } else { t };
        let a = self.apply(self.control_id(i), FormValue::Text(t));
        if matches!(a, Act::Say(_)) {
            // refused (the server data is not read yet, a wrong value): the editor stays
            self.stash_lines();
            self.lines = Some(l);
            return a;
        }
        // the form is laid out again with the new text
        self.load();
        a
    }

    /// The open multi-line editor when it only fills in its section's form: its label and the
    /// Save that stores it (`nested_editor`).
    pub(in crate::ui) fn nested_lines(&self) -> Option<(String, &'static str)> {
        let l = self.lines.as_ref()?;
        Some((l.label.clone(), nested_editor(&l.key)?))
    }

    /// The Trusted senders editor whose Save is on its way: its save token and typed text.
    pub(in crate::ui) fn trusted_save(&self) -> Option<(std::sync::Arc<()>, String)> {
        self.lines.iter().chain(self.drafts.iter()).find(|l| l.key == crate::trustbook::TEXT_KEY)
            .and_then(|l| Some((l.saving.clone()?, l.area.text().to_string())))
    }

    /// Finish only the save started by this editor, even if it has since been reopened.
    pub fn finish_script_save(&mut self, save: &std::sync::Arc<()>, saved_text: Option<&str>) -> bool {
        let mine = |l: &Lines| l.saving.as_ref().is_some_and(|s| std::sync::Arc::ptr_eq(s, save));
        if let Some(at) = self.drafts.iter().position(|d| mine(d)) {
            let d = &mut self.drafts[at];
            d.saving = None;
            if saved_text == Some(d.area.text()) { self.drafts.remove(at); }
            return true;
        }
        let Some(lines) = self.lines.as_mut().filter(|l| mine(l)) else { return false };
        lines.saving = None;
        if saved_text == Some(lines.area.text()) { self.close_lines(false); }
        true
    }

    /// The button at a point, including sidebar controls and editor actions.
    fn button_at(&self, x: f32, y: f32) -> Option<SetHit> {
        if let Some(i) = self.nav_at(x, y) { return Some(SetHit::Nav(i)); }
        if self.advanced_rect.contains(x, y) { return Some(SetHit::Advanced); }
        if self.single && !self.back_list && self.back.contains(x, y) { return Some(SetHit::Back); }
        if let Some(l) = self.lines.as_ref() {
            return if l.save.contains(x, y) { Some(SetHit::LinesSave) } else if l.cancel.contains(x, y) { Some(SetHit::LinesCancel) } else { None };
        }
        if !self.dropdown_open() {
            if self.header_account_anchor().is_some_and(|r| r.contains(x, y)) { return Some(SetHit::PageAccount); }
            if let Some(i) = self.vacation_editor_at(x, y) { return Some(SetHit::VacationEdit(i)); }
            if let Some(hit) = self.ai_split.at(x, y) { return Some(SetHit::AiSplit(hit)); }
            if self.template_editor_open() && self.editor_close.contains(x, y) { return Some(SetHit::EditorClose); }
        }
        (self.tab_id() == crate::settings::page::AI && !self.dropdown_open() && self.ai_save.contains(x, y)).then_some(SetHit::AiSave)
    }

    /// What a released button does.
    fn button_act(&mut self, h: SetHit) -> Act {
        match h {
            SetHit::Nav(i) => { if i != self.tab || self.back_list || !self.query.is_empty() { self.open(i); } self.back_list = false; Act::Redraw }
            SetHit::Back => { self.show_list(); Act::Redraw }
            SetHit::PageAccount => { self.flush_deferred(); Act::Button("settings.account".into()) }
            SetHit::AiSave => { self.flush_deferred(); Act::Button(ai::SAVE.into()) }
            SetHit::EditorClose => { self.flush_deferred(); Act::Button(composing::CANCEL.into()) }
            SetHit::AiSplit(hit) => self.ai_split_activate(hit),
            SetHit::LinesSave => self.close_lines(true),
            SetHit::LinesCancel => self.lines_secondary(),
            SetHit::VacationEdit(i) => self.open_lines(i),
            SetHit::Advanced => {
                self.flush_deferred();
                Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(!self.show_advanced)));
                self.load();
                Act::Redraw
            }
        }
    }

    fn focus_account_heading(&mut self, r: Rect) {
        self.flush_deferred();
        // Clear the toolkit form's focus ring before moving to the fixed header.
        self.form.press(r.cx(), r.cy(), Mods::default(), 1);
        self.account_heading.focused = true;
        self.kb = true;
    }

    /// The editor's second button: Cancel (asking first when the text changed), or on a chat
    /// transcript Delete transcript…, which the window asks about before anything is deleted.
    fn lines_secondary(&mut self) -> Act {
        match self.lines.as_ref().and_then(|l| l.key.strip_prefix("chat.view.")) {
            Some(id) => Act::Button(format!("{CHAT_DELETE}{id}")),
            None => self.cancel_lines(),
        }
    }

    /// A press while the editor is open: its buttons arm (the text area takes its own presses).
    pub fn lines_press(&mut self, x: f32, y: f32) -> Act {
        let Some(l) = self.lines.as_ref() else { return Act::None };
        let h = if l.save.contains(x, y) { Some(SetHit::LinesSave) } else if l.cancel.contains(x, y) { Some(SetHit::LinesCancel) } else { None };
        if self.press.arm(h).is_some() { Act::Redraw } else { Act::None }
    }

    /// The editor's text area as the toolkit wants it.
    pub fn lines_area(&self, text: f32, scale: f32) -> Option<Area> {
        self.lines.as_ref().filter(|l| !self.vacation_uses_inline_editor() || (l.rect.w > 0.0 && l.rect.h > 0.0))
            .map(|l| Area::new(l.rect, Face::Ui, text, scale))
    }

    /// The keyboard left a text row: apply what was typed.
    fn after_focus(&mut self) -> Act {
        match (&self.pending, self.form.focus_id()) {
            (Some(p), f) if f != Some(p.id) => self.flush(),
            _ => Act::None,
        }
    }

    /// Keep a search Escape from repeating into the form after the search loses its focus.
    pub(super) fn search_owns_key_repeat(&mut self, key: &KeyName, repeat: bool) -> bool {
        if repeat { return *key == KeyName::Escape && (self.find_focus || self.find_escape); }
        self.find_escape = *key == KeyName::Escape && self.find_focus;
        false
    }

    // ---------------- events ----------------

    pub fn key(&mut self, key: &KeyName, mods: Mods, typed: Option<&str>) -> Act {
        self.key_with_repeat(key, mods, typed, false)
    }

    /// The one key rule of every Settings form (Phase 3, M05): Ctrl+S saves the form the page has
    /// open, its typing included, as its own Save does: an editor in the rows (a folder, a tag,
    /// an address book, a calendar), changed or not, or a server form (an address, a template,
    /// a masked address): the form the keyboard is in, else the only one open
    /// (`server_settings::open_form_save`); the filter editor, AI Assistant and the text
    /// editors keep their own. The field's last typing goes first: it is queued
    /// (`take_deferred`), and the window applies it before the Save it returns. Enter in a
    /// field only takes the field's text; Escape closes, asking first when something is typed.
    fn form_save_key(&mut self, key: &KeyName, mods: Mods, repeat: bool) -> Option<Act> {
        if !mods.ctrl || mods.alt || mods.shift || !matches!(key, KeyName::Char('s' | 'S')) || self.dropdown_open() { return None; }
        if repeat { return Some(Act::None); }
        self.flush_deferred();
        if let Some(edits) = self.spec().inline.filter(|edits| (edits.open)(self)) { return Some((edits.save)(self)); }
        let focused = self.form.focus_id().and_then(|id| self.form_row_index(id)).and_then(|i| self.rows.get(i)).map(|r| r.key.clone());
        let save = self.srv.as_ref().and_then(|cache| crate::server_settings::open_form_save(cache, self.tab_id(), focused.as_deref()));
        // the page's own part of the commit first, as its press does (Use template closes the picker)
        if let Some(act) = save.filter(|_| self.tab_id() == settings::page::VACATION).and_then(|save| self.vacation_action(save, None)) {
            return Some(act);
        }
        // no form open: the key is taken (no other shortcut runs from a Settings page)
        Some(save.map_or(Act::Redraw, |save| Act::Button(save.into())))
    }

    /// Escape on a page with a form: the footer's Cancel of the form the keyboard is in
    /// (`server_settings::form_commit`, the map Ctrl+S goes by), or of the page's one footer
    /// while the keyboard is in no form. `None`: no footer to cancel (a form without one, as
    /// the out-of-office message's, or none open).
    fn escape_cancel(&mut self) -> Option<Act> {
        let focused = self.form.focus_id().and_then(|id| self.form_row_index(id)).and_then(|i| self.rows.get(i)).map(|r| r.key.clone());
        let in_form = focused.as_deref().and_then(|k| {
            if self.footer_of(k).is_some() { return Some(k.to_owned()); }
            self.srv.as_ref().and_then(|cache| crate::server_settings::form_commit(cache, k)).map(str::to_owned)
        });
        let commit = match in_form {
            Some(commit) => commit,
            None => match self.footers.as_slice() {
                [only] => only.commit.clone(),
                _ => return None,
            },
        };
        if self.rows.iter().all(|r| r.key != commit) { return None; }
        self.footer_press(&commit, Some(Slot::Cancel))
    }

    /// One pane wide with the list showing: no page is on screen, so its rows get no key or
    /// pointer (a background read may have filled the form again).
    fn in_list(&self) -> bool { self.single && (self.back_list || self.find_focus) }

    pub fn key_with_repeat(&mut self, key: &KeyName, mods: Mods, typed: Option<&str>, repeat: bool) -> Act {
        self.note_text_focus();
        if self.in_list() {
            // Enter or Down from the search field (the window sends Tab): the first page shown
            return match (key, self.shown.first().copied()) {
                (KeyName::Tab | KeyName::Enter | KeyName::Down, Some(i)) if !repeat && !self.lines.is_some() => { self.open(i); Act::Redraw }
                _ => Act::Unused,
            };
        }
        if let Some(action) = self.filter_key(key, mods, repeat) { return action; }
        // the template editor, as the filter editor: Escape is its Cancel (asking first when typed)
        if *key == KeyName::Escape && self.template_editor_open() && !self.dropdown_open() && self.lines.is_none() {
            self.flush_deferred();
            return if repeat { Act::None } else { Act::Button(composing::CANCEL.into()) };
        }
        if *key == KeyName::Escape && self.folder_cancel_pointer() { return Act::Redraw; }
        if !repeat && *key == KeyName::Escape && !self.dropdown_open() && self.tab_id() == settings::page::FOLDERS {
            // a changed folder or tag asks Save / Discard / Cancel; an unchanged one closes
            if self.folders_view.editor.is_some() { self.flush_deferred(); }
            if self.folder_draft_save().is_some() { return Act::ReplaceInline(InlineEditorTarget::CloseFolder); }
            if self.close_folders_editor() { return Act::Redraw; }
        }
        if let Some(action) = self.calendar_key(key, mods, repeat) { return action; }
        // Escape while a button is held only lets go of it
        if *key == KeyName::Escape && self.press.cancel() { return Act::Redraw; }
        // Ctrl+Page Up / Page Down go on to the page before or after, the editor put aside
        if self.lines.is_some() && !(mods.ctrl && matches!(key, KeyName::PageUp | KeyName::PageDown)) {
            return match key {
                KeyName::Escape if !repeat => self.cancel_lines(),
                KeyName::Escape => Act::None,
                KeyName::Enter if mods.ctrl && !self.lines.as_ref().is_some_and(|l| l.key.starts_with("chat.view.")) => self.close_lines(true),
                // Ctrl+S keeps the text as its Save or Done does, as in every form
                KeyName::Char('s' | 'S') if mods.ctrl && !mods.alt && !self.lines.as_ref().is_some_and(|l| l.key.starts_with("chat.view.")) =>
                    if repeat { Act::None } else { self.close_lines(true) },
                _ => Act::Unused,
            };
        }
        if !repeat && self.tab_id() == crate::settings::page::AI && mods.ctrl && !mods.alt && matches!(key, KeyName::Char('s' | 'S'))
            && (!self.dropdown_open() || self.form.close_combo()) {
            self.flush_deferred();
            return Act::Button(ai::SAVE.into());
        }
        if self.tab_id() == crate::settings::page::AI && self.ai_form_has_focus() && !self.dropdown_open() {
            if !repeat && self.form.focus_on_close() && matches!(key, KeyName::Enter | KeyName::Space) {
                self.flush_deferred();
                return Act::Button(ai::SAVE.into());
            }
            if !repeat && mods.ctrl && mods.shift && matches!(key, KeyName::Char('u' | 'U')) {
                let key_id = self.form.focused_text_id().filter(|&id| {
                    self.form_row_index(id).is_some_and(|i| ai::key_test(&self.rows[i].key).is_some())
                });
                if key_id.is_some_and(|id| self.form.set_secret_shown(id, !self.form.is_secret_shown(id))) {
                    self.decorate();
                    return Act::Redraw;
                }
            }
        }
        if let Some(act) = self.form_save_key(key, mods, repeat) { return act; }
        // Ctrl+PageUp / PageDown: the page before or after
        if mods.ctrl && matches!(key, KeyName::PageUp | KeyName::PageDown) {
            let n = self.shown.len();
            if n == 0 { return Act::None; }
            let at = self.shown.iter().position(|&i| i == self.tab).unwrap_or(0);
            let j = if *key == KeyName::PageDown { (at + 1) % n } else { (at + n - 1) % n };
            self.open(self.shown[j]);
            return Act::Redraw;
        }
        let chooser = self.header_account_anchor().filter(|_| !self.dropdown_open());
        if let Some(r) = chooser {
            if self.account_heading.focused {
                if matches!(key, KeyName::Enter | KeyName::Space | KeyName::Down) && !mods.ctrl && !mods.alt && !mods.control {
                    self.kb = true;
                    return if repeat { Act::None } else { self.button_act(SetHit::PageAccount) };
                }
                if *key != KeyName::Tab || mods.ctrl || mods.alt || mods.control { return Act::Unused; }
                self.account_heading.focused = false;
                if mods.shift { return Act::Unused; }
                self.kb = true;
                for i in 0..self.form.rows().len() {
                    if self.form.rows()[i].id().is_some_and(|id| self.form.focus_row(id)) {
                        self.form.key_with_repeat(key, mods, typed, false);
                        return Act::Redraw;
                    }
                }
                return Act::Unused;
            }
            if *key == KeyName::Tab && !mods.shift && !mods.ctrl && !mods.alt && !mods.control && !self.kb {
                self.focus_account_heading(r);
                return Act::Redraw;
            }
        }
        if !repeat && !self.dropdown_open() && self.tab_id() == settings::page::CONTACTS {
            if *key == KeyName::Escape && self.contacts_view.draft_save().is_some() { return Act::ReplaceInline(InlineEditorTarget::CloseContact); }
            if *key == KeyName::Escape && self.close_contacts_editor() { return Act::Redraw; }
            // Enter takes the name only (as in a folder's or a calendar's editor); Save or
            // Ctrl+S writes it
            if *key == KeyName::Enter {
                if let Some(act) = self.contact_editor_enter() { return act; }
            }
        }
        // Escape in a field showing refused text puts back the saved value
        if !repeat && *key == KeyName::Escape && !self.dropdown_open() && self.pending.is_none() {
            let tab = self.tab_id().to_string();
            let refused = self.form.focus_id().and_then(|id| self.form_row_index(id)).and_then(|i| self.rows.get(i)).map(|r| r.key.clone())
                .filter(|k| self.refused.iter().any(|x| x.tab == tab && &x.key == k));
            if let Some(k) = refused {
                self.refused.retain(|x| !(x.tab == tab && x.key == k));
                self.load();
                return Act::Redraw;
            }
        }
        // Escape in a text box puts back what was there before the typing
        if !repeat && *key == KeyName::Escape && !self.dropdown_open() && self.pending.is_some() && self.form.focus_id() == self.pending.as_ref().map(|p| p.id) {
            if let Some(p) = self.pending.take() { self.refused.retain(|x| !(x.tab == p.tab && x.key == p.key)); }
            self.load();
            return Act::Redraw;
        }
        // Escape in a form, or with the keyboard outside every form while one is open: the
        // form's Cancel, as its footer's (a changed form asks first where its Cancel does)
        if !repeat && *key == KeyName::Escape && !self.dropdown_open() {
            if let Some(act) = self.escape_cancel() { return act; }
        }
        self.kb = true;
        if let Some(action) = self.ai_split_key(key, mods, repeat) { return action; }
        if !self.ai_split.wide && self.query.is_empty() && self.tab_id() == crate::settings::page::AI
            && !self.dropdown_open() && !mods.ctrl && !mods.alt && !mods.control && !mods.shift && matches!(key, KeyName::Up | KeyName::Down) {
            if let Some(i) = self.form.focus_id().and_then(|id| self.form_row_index(id))
                .filter(|&i| self.rows.get(i).is_some_and(|r| r.key.starts_with(ai::SELECT))) {
                let next = if *key == KeyName::Up { i.saturating_sub(1) } else { i + 1 };
                if let Some(key) = self.rows.get(next).filter(|r| r.key.starts_with(ai::SELECT)).map(|r| r.key.clone()) {
                    self.select_ai_connection(&key, false);
                    if let Some(id) = self.form_id(next) { self.form.focus_row(id); }
                    return Act::Redraw;
                }
            }
        }
        let was_open = self.dropdown_open();
        let enter = *key == KeyName::Enter && self.pending.is_some();
        // Keep the old shortcut alongside the toolkit combo's Down and Alt+Down.
        let mods = if *key == KeyName::Down && mods.ctrl && !mods.alt && !mods.shift
            && self.form.focus_id().is_some_and(|id| id & AI_MODEL != 0)
        {
            Mods { ctrl: false, ..mods }
        } else { mods };
        let mut o = self.wrapped_choice_key(key, mods).unwrap_or_else(|| self.form.key_with_repeat(key, mods, typed, repeat));
        if self.ai_split_tab_boundary(&o, key, mods) { o = Outcome::Redraw; }
        // the form's Close button is not shown: Tab goes past it
        if *key == KeyName::Tab && self.form.focus_on_close() && self.tab_id() != settings::page::AI {
            o = self.form.key_with_repeat(key, mods, typed, repeat);
        }
        // the page is not a dialog: Escape does not leave it
        if o == Outcome::Closed { o = Outcome::Unused; }
        if let Some(r) = chooser.filter(|_| o == Outcome::Unused && *key == KeyName::Tab && mods.shift
            && !mods.ctrl && !mods.alt && !mods.control) {
            self.focus_account_heading(r);
            return Act::Redraw;
        }
        let a = self.outcome(o);
        let picked = *key == KeyName::Enter && was_open && !self.dropdown_open()
            && self.pending.as_ref().is_some_and(|p| p.key.ends_with(".addModel"));
        if enter || picked { let f = self.flush(); if f != Act::None { return f; } }
        match self.after_focus() { Act::None => a, b => b }
    }

    fn wrapped_choice_key(&self, key: &KeyName, mods: Mods) -> Option<Outcome> {
        if self.dropdown_open() || mods.ctrl || mods.alt || mods.control { return None; }
        let id = self.form.focus_id()?;
        let row = &self.rows[self.form_row_index(id)?];
        if !self.wrapped_for(&row.key).is_some_and(|layout| layout.wrap_choice) { return None; }
        let selected = choice_index(row);
        let last = row.options.len().saturating_sub(1);
        let choice = match key {
            KeyName::Left => selected.saturating_sub(1),
            KeyName::Right => (selected + 1).min(last),
            KeyName::Home => 0,
            KeyName::End => last,
            _ => return None,
        };
        Some(if choice == selected { Outcome::None } else { Outcome::Changed { id, value: FormValue::Choice(choice) } })
    }

    pub fn press(&mut self, x: f32, y: f32, mods: Mods, clicks: u8) -> Act { self.press_with(x, y, mods, clicks, None) }

    /// A press on the shaped text route (`Form::pointer_press`, with the event's time, the
    /// window's Gfx and the scale): a text row puts its caret where the press is, Shift extends
    /// the selection, a double click selects a word and a triple click everything, and a drag
    /// selects (edge scrolling: `Form::text_scroll_deadline`). `None` is the click-only route.
    pub fn press_with(&mut self, x: f32, y: f32, mods: Mods, clicks: u8, ptr: TextPtr<'_>) -> Act {
        self.note_text_focus();
        if !self.dropdown_open() {
            if let Some((track, thumb)) = self.nav_bar().filter(|(track, _)| track.contains(x, y)) {
                if thumb.contains(x, y) {
                    self.nav_drag = Some(y - thumb.y);
                } else {
                    let direction = if y < thumb.y { -1.0 } else { 1.0 };
                    self.wheel(track.cx(), y, direction * self.nav_area.h);
                }
                return Act::Redraw;
            }
        }
        let hit = self.button_at(x, y);
        self.account_heading.focused = hit == Some(SetHit::PageAccount);
        if self.account_heading.focused {
            self.form.press(x, y, mods, clicks);
            self.kb = false;
            self.press.arm(hit);
            return Act::Redraw;
        }
        // Sidebar controls act on release, even with an editor open beside them.
        if matches!(hit, Some(SetHit::Nav(_) | SetHit::Advanced)) {
            self.press.arm(hit);
            return Act::Redraw;
        }
        // One pane wide, Back leaves any editor as Out of office's does: its text is put aside
        // for its row (`show_list`), as a sidebar page change puts it aside, never dropped.
        let back = hit == Some(SetHit::Back);
        if self.lines.is_some() && !back { return self.lines_press(x, y); }
        if self.in_list() { return Act::None; }
        if matches!(hit, Some(SetHit::VacationEdit(_))) {
            self.press.arm(hit);
            return Act::Redraw;
        }
        if self.single && !self.back_list && self.back.contains(x, y) { self.press.arm(Some(SetHit::Back)); return Act::Redraw; }
        if let Some(action) = self.filter_press(x, y) { return action; }
        if self.folder_press(x, y) { return Act::Redraw; }
        if let Some(action) = self.calendar_press(x, y) { return action; }
        if matches!(hit, Some(SetHit::AiSave | SetHit::AiSplit(_) | SetHit::EditorClose)) { self.press.arm(hit); }
        else { self.press.cancel(); }
        // a press beside the card closes an open dropdown, never the view: the card is the page
        self.kb = false;
        if matches!(hit, Some(SetHit::AiSave)) || self.form.body_rect().contains(x, y) { self.ai_split.focus = ai_split::Focus::Form; }
        let was_open = self.dropdown_open();
        let o = match ptr {
            Some((now, gfx, scale)) => self.form.pointer_press((x, y), mods, clicks, now, gfx, scale),
            None => self.form.press(x, y, mods, clicks),
        };
        // A press may move focus. Commit the old row after the release, since a
        // commit can rebuild the form and clear the target that is still held.
        if self.press.armed().is_some() || o == Outcome::Closed {
            Act::Redraw
        } else {
            let picked = matches!(o, Outcome::Changed { .. }) && was_open && !self.dropdown_open();
            let a = self.outcome(o);
            if picked && self.pending.as_ref().is_some_and(|p| p.key.ends_with(".addModel")) {
                let f = self.flush();
                if f != Act::None { return f; }
            }
            a
        }
    }

    pub fn release(&mut self, x: f32, y: f32) -> Act { self.release_with(x, y, None) }

    /// The release on the route of [`press_with`](Self::press_with).
    pub fn release_with(&mut self, x: f32, y: f32, ptr: TextPtr<'_>) -> Act {
        if self.nav_drag.is_some() {
            self.drag_nav(y);
            self.nav_drag = None;
            return Act::Redraw;
        }
        if let Some(action) = self.filter_release(x, y) { return action; }
        if let Some(action) = self.folder_release(x, y) { return action; }
        if let Some(action) = self.calendar_release(x, y) { return action; }
        if self.press.armed().is_some() {
            let at = self.button_at(x, y);
            return match self.press.release(at) { Some(h) => self.button_act(h), None => Act::Redraw };
        }
        if self.lines.is_some() || self.in_list() { return Act::None; }
        let was_open = self.dropdown_open();
        let o = match ptr {
            Some((now, gfx, _)) => self.form.pointer_release((x, y), now, gfx),
            None => self.form.release(x, y),
        };
        let picked = matches!(o, Outcome::Changed { .. }) && was_open && !self.dropdown_open();
        let a = self.finish_pointer(o);
        if picked && self.pending.as_ref().is_some_and(|p| p.key.ends_with(".addModel")) {
            let f = self.flush();
            if f != Act::None { return f; }
        }
        a
    }

    pub(super) fn cancel_pointer(&mut self) -> Act {
        let held = self.press.cancel() | self.filters.cancel() | self.folder_cancel_pointer() | self.calendar.cancel()
            | self.nav_drag.take().is_some();
        let outcome = self.form.cancel();
        let a = self.finish_pointer(outcome);
        if held && a == Act::None { Act::Redraw } else { a }
    }

    fn finish_pointer(&mut self, outcome: Outcome) -> Act {
        let action = self.outcome(outcome);
        let pending = self.after_focus();
        if pending == Act::None { return action; }
        if matches!(action, Act::None | Act::Unused | Act::Redraw) { return pending; }
        if pending != Act::Redraw { self.deferred.push(pending); }
        action
    }

    /// A move on the route of [`press_with`](Self::press_with): a text drag extends its selection
    /// (anywhere in the window). Whether to draw again, and what a dragged control changed.
    pub fn pointer_move_with(&mut self, x: f32, y: f32, ptr: TextPtr<'_>) -> (bool, Act) {
        if self.drag_nav(y) { return (true, Act::None); }
        let Some((now, gfx, _)) = ptr else { return (self.pointer_move(x, y), Act::None) };
        if self.lines.is_some() { return (self.pointer_move(x, y), Act::None); }
        let o = self.form.pointer_motion((x, y), Mods::default(), now, gfx);
        let hover = self.hover_move(x, y);
        match o {
            Outcome::Redraw => (true, Act::None),
            Outcome::None | Outcome::Unused => (hover, Act::None),
            o => (true, self.outcome(o)),
        }
    }

    /// The edit menu of the text row at `x`, `y` (or the one with the keyboard for `None`): Cut,
    /// Copy, Paste and Select all, the row taking the keyboard. None off a text row.
    pub fn edit_menu(&mut self, at: Option<(f32, f32)>) -> Option<Vec<mdshared_ui::menu::Item<mdshared_ui::textarea::MenuAction>>> {
        if self.lines.is_some() || (at.is_none() && (!self.ai_form_has_focus() || self.account_heading.focused)) { return None; }
        let items = self.form.edit_menu(at)?;
        self.ai_split.focus = ai_split::Focus::Form;
        self.kb = at.is_none();
        Some(items)
    }

    /// A chosen item of [`edit_menu`](Self::edit_menu), applied to the row with the keyboard as
    /// typing would be.
    pub fn edit_action(&mut self, action: mdshared_ui::textarea::MenuAction) -> Act {
        let o = self.form.apply_edit_action(action);
        self.outcome(o)
    }

    /// Where the caret of the text row with the keyboard is, for Shift+F10's menu: the row's
    /// bottom left (the form keeps the caret's place to itself).
    pub fn edit_menu_anchor(&self) -> Option<Rect> { self.focused_text_row() }

    /// The page's own hovers (the page list, the address rows' buttons): whether one changed.
    fn hover_move(&mut self, x: f32, y: f32) -> bool {
        let h = self.nav_at(x, y);
        let changed = h != self.hover;
        self.hover = h;
        let card = self.filter_pointer(x, y) | self.calendar_pointer(x, y);
        let account = self.header_account_anchor().is_some_and(|r| r.contains(x, y));
        let account_changed = std::mem::replace(&mut self.account_heading.hovered, account) != account;
        let folder = self.folder_pointer(x, y);
        let close = self.over_editor_close(x, y);
        let close_changed = std::mem::replace(&mut self.editor_close_hover, close) != close;
        self.ai_split.pointer_move(x, y) || changed || card || account_changed || folder || close_changed
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        if self.drag_nav(y) { return true; }
        let changed = self.hover_move(x, y);
        if let Some(l) = self.lines.as_mut() {
            let on = if l.save.contains(x, y) { Some(true) } else if l.cancel.contains(x, y) { Some(false) } else { None };
            let moved = on != l.hover;
            l.hover = on;
            return changed || moved;
        }
        self.form.pointer_move(x, y) || changed
    }

    // ---------------- the address rows ----------------

    /// The form's index of row `i` of the page (rows without a form row are not counted).
    fn form_index(&self, i: usize) -> Option<usize> {
        let r = self.rows.get(i)?;
        if self.ai_split.wide && !Self::in_ai_details_form(r) { return None; }
        form_row(0, r)?;
        Some(self.rows.iter().take(i).filter(|r| (!self.ai_split.wide || Self::in_ai_details_form(r)) && form_row(0, r).is_some()).count())
    }

    pub(super) fn row_rect_for_key(&self, key: &str) -> Option<Rect> {
        self.row_rect_of(self.rows.iter().position(|row| row.key == key)?)
    }

    fn row_rect_of(&self, i: usize) -> Option<Rect> { self.form_index(i).map(|f| self.form.rect_of_row(f)) }

    pub(super) fn control_rect_of(&self, i: usize, slot: Option<Slot>) -> Option<Rect> {
        let fi = self.form_index(i)?;
        let rect = slot.map_or_else(|| self.form.control_rect(fi), |slot| self.form.slot_rect(fi, slot));
        (rect.w > 0.0 && rect.h > 0.0 && self.form.body_rect().contains(rect.cx(), rect.cy())).then_some(rect)
    }

    /// Scrolls the form as far as needed to bring row `i`'s control (or `slot`) into view, for
    /// a probe's press; false while the control is not laid out yet, or already in view.
    pub(super) fn reveal_control_of(&mut self, i: usize, slot: Option<Slot>) -> bool {
        let Some(fi) = self.form_index(i) else { return false };
        let rect = slot.map_or_else(|| self.form.control_rect(fi), |slot| self.form.slot_rect(fi, slot));
        let body = self.form.body_rect();
        if rect.w <= 0.0 || rect.h <= 0.0 || body.h <= 0.0 { return false; }
        let dy = reveal_delta(rect, body);
        dy != 0.0 && self.wheel(body.cx(), body.cy(), dy)
    }

    /// A server page's press that changed only the page (a form opened or closed, a template
    /// opened in its editor): the page shows it, the keyboard where the press leads. A
    /// template's editor is the page's own, as a filter's: a search it was opened from shows
    /// again when it closes (`load`).
    pub(in crate::ui) fn local_press_done(&mut self, key: &str) {
        if key == composing::NEW || key.starts_with("server.tpl.edit:") { self.leave_search_for_editor(); }
        self.load();
        self.security_action_done(key);
    }

    pub(super) fn security_action_done(&mut self, key: &str) {
        if let Some(field) = security::field_after(key) { self.reveal_form_control(field.into()); }
    }

    pub(super) fn reveal_form_control(&mut self, key: String) { self.security_focus = Some(key); }

    /// AI > Memory's Device sync link: Backup & sync's switch for assistant memory. It is an
    /// Advanced row: with Advanced settings hidden it is shown as a search shows it (for this
    /// visit; the Advanced preference is not changed). While sync is off, the switch that turns
    /// it on is focused instead, with the reason (returned for the status line).
    pub(super) fn open_memory_sync(&mut self) -> Option<&'static str> {
        const HISTORY: &str = "deviceSync.only.history";
        let backup = settings::page::BACKUP;
        self.find.field_mut().set_text("");
        self.search("");
        self.find_focus = false;
        if !self.open_id(backup) { return Some("Backup & sync is not available here."); }
        if !self.rows.iter().any(|r| r.key == crate::device_sync::ENABLED && r.on) {
            if self.row_by_key(backup, crate::device_sync::ENABLED).is_none() { return Some("Sync between devices is not available here."); }
            self.reveal_form_control(crate::device_sync::ENABLED.into());
            return Some("Turn on Sync between devices first: assistant memory syncs with it.");
        }
        if self.row_by_key(backup, HISTORY).is_none() {
            let label = crate::device_sync::SECTIONS.iter().find(|(s, _)| *s == "history").map_or("Assistant memory", |(_, l)| *l);
            self.find.field_mut().set_text(label);
            self.search(label);
            if self.tab_id() != backup { self.open_id(backup); }
        }
        self.reveal_form_control(HISTORY.into());
        None
    }

    pub(super) fn set_do_not_disturb(page: Option<&mut Self>, on: bool) {
        const KEY: &str = "doNotDisturb";
        Settings::put(KEY, Some(json!(on)));
        if let Some(page) = page {
            if let Some(row) = page.row_by_key(settings::page::NOTIFICATIONS, KEY) {
                page.rows[row].on = on;
                page.form.set_value(page.control_id(row), FormValue::Bool(on));
            }
        }
    }

    pub(super) fn security_copy_control(&self, key: &str) -> Option<(usize, Slot)> {
        let (row, slot) = security::copy_row(key)?;
        Some((self.row_by_key(settings::page::SECURITY, &row)?, slot))
    }

    /// The rectangle of the text row (one with a caret) the keyboard is on.
    fn focused_text_row(&self) -> Option<Rect> {
        if self.account_heading.focused { return None; }
        if !self.ai_form_has_focus() { return None; }
        let i = self.form_row_index(self.form.focused_text_id()?)?;
        self.rows.get(i).filter(|r| matches!(r.kind.as_str(), "text" | "password"))?;
        self.row_rect_of(i)
    }

    pub(super) fn combo_activation_key(&self, key: &KeyName, mods: Mods) -> bool {
        !self.find_focus && self.ai_form_has_focus()
            && self.form.focus_id().is_some_and(|id| id & AI_MODEL != 0)
            && !mods.ctrl && !mods.control
            && if mods.alt { matches!(key, KeyName::Down | KeyName::Up) } else { *key == KeyName::F(4) }
    }

    pub fn repeats_activation(&self, key: &KeyName) -> bool {
        let slot = self.form.focus_slot().map(|(_, slot)| slot);
        let kind = self.form.focus_id().and_then(|id| self.form_row_index(id)).map(|i| self.rows[i].kind.as_str());
        match key {
            KeyName::Enter | KeyName::Space => self.lines.is_some() || self.dropdown_open()
                || matches!(slot, Some(Slot::ShowSecret | Slot::Button))
            || matches!(kind, Some("button" | "toggle" | "model" | "select" | "rule" | "identity" | "textarea" | "folder-card" | "tag-card")),
            KeyName::Left | KeyName::Right | KeyName::Home | KeyName::End => self.lines.is_none() && !self.dropdown_open()
                && matches!(kind, Some("toggle" | "select" | "rule")),
            _ => false,
        }
    }

    /// The overflow menu of address row `i`, for the automation (`settings more N`).
    pub fn open_identity_menu(&mut self, i: usize) -> Act {
        match self.rows.get(i) {
            Some(r) if r.kind == "identity" && r.options.iter().any(|f| f == crate::server_settings::IDENT_MORE)
                && self.form.open_more(self.control_id(i)) => Act::Redraw,
            Some(r) if matches!(r.kind.as_str(), "contacts-item" | "folder-card" | "tag-card")
                && self.form.open_more(self.control_id(i)) => Act::Redraw,
            _ => Act::None,
        }
    }


    /// `dy` positive towards the end.
    pub fn wheel(&mut self, x: f32, y: f32, dy: f32) -> bool {
        if self.dropdown_open() { return self.form.wheel(x, y, dy); }
        if self.nav_area.contains(x, y) {
            let max = (self.nav_content - self.nav_area.h).max(0.0);
            let to = (self.nav_scroll + dy).clamp(0.0, max).round();
            let moved = to != self.nav_scroll;
            self.nav_scroll = to;
            return moved;
        }
        if !self.vacation_uses_inline_editor() {
            if let Some(lines) = &mut self.lines { return lines.header.wheel(x, y, dy); }
        }
        if let Some(rest) = self.form_heading.wheel_together(dy, self.form.scroll() <= 0.0) {
            if rest != 0.0 { self.form.wheel(x, y, rest); }
            return true;
        }
        if self.form_heading.rect.contains(x, y) && self.form_heading.overflow > 0.0 {
            return self.form_heading.wheel(x, y, dy);
        }
        if let Some(moved) = self.ai_split.wheel(x, y, dy) { return moved; }
        if self.ai_split.wide && !self.form.body_rect().contains(x, y) { return false; }
        self.form.wheel(x, y, dy)
    }

    fn nav_at(&self, x: f32, y: f32) -> Option<usize> {
        self.nav.iter().find(|(_, r)| r.contains(x, y)).map(|(i, _)| *i)
    }

    fn nav_bar(&self) -> Option<(Rect, Rect)> {
        let area = self.nav_area;
        if self.nav_content <= area.h || area.h < 24.0 { return None; }
        let track = Rect::new(area.right() - 13.0, area.y, 11.0, area.h);
        let h = (area.h * area.h / self.nav_content).max(24.0);
        let travel = (self.nav_scroll / (self.nav_content - area.h)).clamp(0.0, 1.0);
        Some((track, Rect::new(track.x, track.y + (track.h - h) * travel, track.w, h)))
    }

    pub(super) fn nav_cursor(&self, x: f32, y: f32) -> Option<mdshared_ui::cursor::Cursor> {
        use mdshared_ui::cursor::Cursor;
        if self.nav_drag.is_some() { return Some(Cursor::Grabbing); }
        self.nav_bar().and_then(|(_, thumb)| thumb.contains(x, y).then_some(Cursor::Grab))
    }

    fn drag_nav(&mut self, y: f32) -> bool {
        let Some((offset, (track, thumb))) = self.nav_drag.zip(self.nav_bar()) else { return false; };
        self.nav_scroll = mdshared_ui::scroll::offset_for_thumb(track, thumb.h, y - offset, self.nav_content, self.nav_area.h).round();
        true
    }

    /// The space above page `i`'s row in the list: a group label or a separator.
    fn nav_gap(&self, i: usize, filtered: bool) -> f32 {
        let h = &self.tabs[i].header;
        if filtered || h.is_empty() { 0.0 } else if h == "-" { 13.0 } else { NAV_HEAD }
    }

    /// Scrolls the list so page `i`'s row is whole in view (after a draw has sized the list).
    /// The request stays until it can be applied (a drawn list, no search).
    pub fn reveal_nav(&mut self, i: usize) {
        if self.nav_area.h <= 0.0 || !self.query.is_empty() { self.nav_reveal = true; return; }
        self.nav_reveal = false;
        if self.tabs.get(i).is_some_and(|t| t.id == settings::page::ABOUT) { return; }
        let mut y = 10.0;
        for &j in &self.shown {
            if self.tabs[j].id == settings::page::ABOUT { continue; }
            y += self.nav_gap(j, false);
            if j == i { break; }
            y += NAV_ROW;
        }
        let view = self.nav_area.h;
        // the group label stays with its first row
        let top = y - self.nav_gap(i, false);
        if top < self.nav_scroll { self.nav_scroll = top.max(0.0); }
        else if y + NAV_ROW > self.nav_scroll + view { self.nav_scroll = (y + NAV_ROW + 6.0 - view).max(0.0); }
        self.nav_scroll = self.nav_scroll.round();
    }

    /// Where page `i` is in the list (after a draw).
    pub fn nav_rect(&self, i: usize) -> Option<Rect> { self.nav.iter().find(|(j, _)| *j == i).map(|(_, r)| *r) }

    // ---------------- drawing ----------------

    /// Size the controls before laying out the heading. When space is tight, shrink the
    /// scrollable text box first and scroll the heading area independently if needed.
    fn layout_lines(&mut self, p: &mut Painter, page: Rect, pad: f32, top: f32, text: f32) -> Option<LinesLayout> {
        let (x, w) = self.form_column_span(page, pad);
        let l = self.lines.as_mut()?;
        let right = x + w;
        let chat = l.key.starts_with("chat.view.");
        // Done keeps a nested text for its section's own Save; Save only where it writes
        let nested = nested_editor(&l.key);
        let save = if chat { Some("Done") } else if !l.editable { None }
            else if l.saving.is_some() { Some("Saving…") } else if l.key == "server.sieve.text" { Some("Save and activate") }
            else if nested.is_some() { Some("Done") }
            else { Some("Save") };
        let cancel = if chat { "Delete transcript\u{2026}" } else if save.is_none() { "Done" } else { "Cancel" };
        let sw = save.map_or(0.0, |label| button::width(p, label, button::Kind::Primary).min(w));
        let cw = button::width(p, cancel, button::Kind::Secondary).min(w);
        let pair_w = if save.is_some() { sw + 8.0 + cw } else { cw };
        let stack_buttons = pair_w > w;
        let hint = if chat || save.is_none() { String::new() } else if l.key == "ai.instructions" {
            format!("{} characters · {}. Ctrl+Enter keeps it", l.area.text().chars().count(), nested.unwrap_or_default())
        } else if let Some(parent) = nested {
            format!("{parent}. Ctrl+Enter keeps it, Escape cancels")
        } else { "Ctrl+Enter applies, Escape cancels".into() };
        let hint_w = (w - pair_w - 14.0).max(0.0);
        let hint_stacked = !hint.is_empty() && p.measure(Face::Ui, text - 2.0, &hint) > hint_w;
        let hint_h = if hint_stacked { p.paragraph_height(Face::Ui, text - 2.0, w, &hint) + 4.0 } else { 0.0 };
        let button_h = if stack_buttons { 2.0 * button::HEIGHT + 4.0 } else { button::HEIGHT };
        let heading_h = if l.desc.is_empty() { 26.0 } else { 48.0 };
        let min_frame = if l.key == crate::security::QR_KEY { 84.0 } else { text * 1.5 + 8.0 };
        let compact = top + heading_h + min_frame + 32.0 + button_h + hint_h > page.bottom();
        let (heading_y, gap, bottom_pad) = if compact { (top - 14.0, 6.0, 8.0) } else { (top, 12.0, 20.0) };
        let footer_h = gap + button_h + hint_h + bottom_pad;
        let header_end = heading_y + heading_h;
        let frame_y = header_end.min(page.bottom() - footer_h - min_frame).max(page.y);
        let frame = Rect::new(x, frame_y, w, (page.bottom() - footer_h - frame_y).clamp(1.0, 520.0));
        let header = &mut l.header;
        header.layout(page, header_end, frame_y);
        let by = frame.bottom() + gap;
        l.save = if save.is_some() { Rect::new(right - sw, by, sw, button::HEIGHT) } else { Rect::default() };
        // a transcript's Delete transcript… stays away from Done, at the footer's left
        l.cancel = if stack_buttons { Rect::new(right - cw, by + button::HEIGHT + 4.0, cw, button::HEIGHT) }
            else if chat { Rect::new(x, by, cw, button::HEIGHT) }
            else { Rect::new(right - pair_w, by, cw, button::HEIGHT) };
        let hint_rect = if hint_stacked { Rect::new(x, by + button_h + 4.0, w, hint_h - 4.0) }
            else { Rect::new(x, by, hint_w, button::HEIGHT) };
        Some(LinesLayout { heading_y: heading_y - header.offset(), frame, save, cancel, hint, hint_rect, hint_stacked })
    }

    fn draw_lines(&mut self, p: &mut Painter, pal: &Palette, layout: LinesLayout, text: f32, caret_on: bool) {
        let Some(l) = self.lines.as_mut() else { return };
        let frame = layout.frame;
        l.frame = frame;
        p.frame(frame, 6.0, pal.pane, pal.accent);
        l.rect = Rect::new(frame.x + 10.0, frame.y + 6.0, (frame.w - 14.0).max(1.0), (frame.h - 8.0).max(1.0));
        if l.key == crate::security::QR_KEY {
            draw_qr(p, frame, l.area.text());
        } else {
            let area = l.text_area(p, l.rect, text, caret_on);
            l.area.draw_highlighted(p, area, &AreaColors::from_palette(pal), super::selection::highlight(pal, self.hc),
                caret_on, super::caret::on(caret_on, frame));
            l.area.draw_bars(p, pal, area, false);
        }
        let held = self.press.armed().copied();
        let look = |save| button::Look { hovered: l.hover == Some(save),
            pressed: l.hover == Some(save) && held == Some(if save { SetHit::LinesSave } else { SetHit::LinesCancel }),
            disabled: l.saving.is_some(), ..Default::default() };
        button::draw(p, pal, l.cancel, layout.cancel, button::Kind::Secondary, look(false));
        if let Some(save) = layout.save { button::draw(p, pal, l.save, save, button::Kind::Primary, look(true)); }
        let r = layout.hint_rect;
        if layout.hint_stacked {
            p.paragraph(Face::Ui, text - 2.0, r.x, r.y, r.w, &layout.hint, pal.muted);
        } else {
            p.text(Face::Ui, text - 2.0, r.x, r.cy(), &layout.hint, pal.muted, r.w);
        }
    }
    /// One pane wide: back to the list of pages (what a typed row had is applied first).
    fn show_list(&mut self) {
        self.flush_deferred();
        self.drop_refused();
        self.stash_lines();
        self.account_heading = AccountHeading::default();
        let _ = self.form.key_with_repeat(&KeyName::Escape, Mods::default(), None, false);
        self.back_list = true;
        self.back = Rect::default();
    }

    /// The list in `area`'s left column, the page in the rest (the side pane is folded). One pane
    /// wide, the list fills `area` or a page does, under a Back button.
    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, area: Rect, m: &Metrics, caret_on: bool, anim: &mut Animator) {
        self.with_text_scale(p, area, m, |page, p, area, m| page.draw_base(p, pal, area, m, caret_on, anim));
    }

    fn draw_base(&mut self, p: &mut Painter, pal: &Palette, area: Rect, m: &Metrics, caret_on: bool, anim: &mut Animator) {
        p.fill(area, pal.page);
        if self.single {
            if self.in_list() {
                self.ai_split.clear_rects();
                self.draw_list(p, pal, area, m.text, m.radius, caret_on, anim);
                // Only explicit Back navigation leaves the page. A focused search can move
                // with its list into the compact pane while the current page stays intact.
                if self.back_list && !self.list_wiped {
                    self.show_list();
                    self.form = Form::new("", vec![]);
                    self.list_wiped = true;
                }
                self.back = Rect::default();
                return;
            }
            self.nav.clear();
            self.nav_area = Rect::default();
            self.advanced_rect = Rect::default();
            self.find_rect = Rect::default();
            self.find_focus = false;
            let bar = Rect::new(area.x, area.y, area.w, button::HEIGHT + 16.0);
            let back = Rect::new(bar.x + 8.0, bar.y + 8.0, button::width_with_icon(p, "Settings", button::Kind::Subtle), button::HEIGHT);
            self.back = back;
            let look = button::Look { hovered: false, pressed: self.press.is(&SetHit::Back), ..Default::default() };
            button::draw_with_icon(p, pal, back, Some(super::icons::CHEV_LEFT), "Settings", button::Kind::Subtle, look);
            p.fill(Rect::new(bar.x, bar.bottom() - 1.0, bar.w, 1.0), pal.line);
            let page = Rect::new(area.x, bar.bottom(), area.w, (area.bottom() - bar.bottom()).max(0.0));
            self.draw_page_base(p, pal, page, m, caret_on, anim);
            return;
        }
        // the window widened over the list: the page it had is back
        if self.list_wiped { self.list_wiped = false; self.load(); }
        self.back_list = false;
        let nav = Rect::new(area.x, area.y, NAV_W.min(area.w * 0.4), area.h);
        p.fill(Rect::new(nav.right() - 1.0, nav.y, 1.0, nav.h), pal.line);
        self.draw_list(p, pal, nav, m.text, m.radius, caret_on, anim);
        let page = Rect::new(nav.right(), area.y, (area.right() - nav.right()).max(0.0), area.h);
        self.draw_page_base(p, pal, page, m, caret_on, anim);
    }

    /// The search field and the page list in `area` (the side pane, as in
    /// `docs/mockups/settings-shell.html`).
    pub fn draw_list(&mut self, p: &mut Painter, pal: &Palette, area: Rect, text: f32, radius: f32, caret_on: bool, anim: &mut Animator) {
        let fr = Rect::new(area.x + 6.0, area.y + 6.0, (area.w - 16.0).max(0.0), 28.0);
        self.find_rect = fr;
        let look = field::Look { focused: self.find_focus, ..field::Look::default() };
        let caret = super::caret::on(caret_on && self.find_focus, self.window_rect(fr));
        crate::ui::fieldstyle::draw_framed(p, pal, fr, &mut self.find, look, caret);
        let mut bottom = area.bottom();
        self.advanced_rect = Rect::default();
        if !self.accounts_only && area.w >= 96.0 && area.h >= 160.0 {
            let label = "Show advanced settings";
            // the pages' one switch (`registry::metrics`), 8 px in; the caption (11.5) 6 px before it
            let label_w = area.w - 20.0 - rd::SWITCH_W - 16.0;
            let size = super::tokens::TEXT_CAPTION;
            let wrapped = p.measure(Face::Ui, size, label) > label_w;
            let label_h = if wrapped { p.paragraph_height(Face::Ui, size, label_w, label) } else { 0.0 };
            let h = NAV_ROW.max(label_h + 12.0);
            bottom -= h;
            let r = Rect::new(area.x + 4.0, bottom, area.w - 12.0, h);
            self.advanced_rect = r;
            p.fill(Rect::new(r.x + 8.0, r.y, r.w - 16.0, 1.0), pal.line);
            if wrapped { p.paragraph(Face::Ui, size, r.x + 10.0, r.cy() - label_h / 2.0, label_w, label, pal.muted); }
            else { p.text(Face::Ui, size, r.x + 10.0, r.cy(), label, pal.muted, label_w); }
            let switch = Rect::new(r.right() - 8.0 - rd::SWITCH_W, (r.cy() - rd::SWITCH_H / 2.0).round(), rd::SWITCH_W, rd::SWITCH_H);
            let look = toggle::Look { pressed: self.press.is(&SetHit::Advanced), ..Default::default() };
            toggle::draw_toggle(p, pal, switch, &Toggle::new(self.show_advanced), look);
        }
        let nav = Rect::new(area.x, fr.bottom() + 6.0, area.w, (bottom - fr.bottom() - 6.0).max(0.0));
        self.nav_area = nav;
        self.nav.clear();
        self.nav_content = 0.0;
        if self.shown.is_empty() {
            return;
        }
        // a search shows the matching pages without the group headings
        let filtered = !self.query.is_empty();
        // About & updates is pinned under the list (the mockup), unless a search is on
        let pinned = (!filtered).then(|| self.tabs.iter().position(|t| t.id == settings::page::ABOUT)).flatten();
        let nav = match pinned {
            Some(_) => Rect::new(nav.x, nav.y, nav.w, (nav.h - NAV_ROW - 13.0).max(0.0)),
            None => nav,
        };
        if let Some(i) = pinned {
            let line = nav.bottom() + 6.0;
            p.fill(Rect::new(nav.x + 12.0, line, nav.w - 24.0, 1.0), pal.line);
            let r = Rect::new(nav.x + 4.0, line + 6.0, nav.w - 12.0, NAV_ROW);
            self.draw_nav_row(p, pal, i, r, text, radius, anim);
            self.nav.push((i, r));
        }
        self.nav_area = nav;
        if self.nav_reveal { self.reveal_nav(self.tab); }
        let clip = p.clip(nav);
        let top = nav.y + 10.0;
        // the chosen page's fill and accent bar glide to the page chosen (`fluent::MOVE`), held as
        // the row's place in the list, so scrolling the list moves it with the rows and is no motion
        let mut yy = top;
        let mut chosen: Option<f32> = None;
        for &i in &self.shown {
            if Some(i) == pinned { continue; }
            yy += self.nav_gap(i, filtered);
            if i == self.tab { chosen = Some(yy); }
            yy += NAV_ROW;
        }
        self.nav_content = yy - nav.y + 10.0;
        self.nav_scroll = self.nav_scroll.clamp(0.0, (self.nav_content - nav.h).max(0.0));
        if let Some(c) = chosen {
            let at = if self.hc { anim.set("settings-nav-y", c); c } else { anim.value("settings-nav-y", c, fluent::MOVE) };
            p.rbox(Rect::new(nav.x + 4.0, at - self.nav_scroll, nav.w - 12.0, NAV_ROW), radius, pal.on);
            p.rbox(Rect::new(nav.x + 8.0, at - self.nav_scroll + NAV_ROW / 2.0 - 8.0, 3.0, 16.0), 1.5, pal.accent);
        } else if let Some(r) = pinned.filter(|&i| i == self.tab).and_then(|_| self.nav.iter().find(|(j, _)| Some(*j) == pinned).map(|(_, r)| *r)) {
            anim.set("settings-nav-y", r.y + self.nav_scroll);
        }
        let mut y = top - self.nav_scroll;
        for &i in &self.shown {
            if Some(i) == pinned { continue; }
            let t = &self.tabs[i];
            if !filtered && !t.header.is_empty() && t.header != "-" {
                p.text(Face::Semibold, text - 2.0, nav.x + 16.0, y + 19.0, &t.header, pal.muted, nav.w - 24.0);
            } else if !filtered && t.header == "-" {
                p.fill(Rect::new(nav.x + 12.0, y + 6.0, nav.w - 24.0, 1.0), pal.line);
            }
            y += self.nav_gap(i, filtered);
            let r = Rect::new(nav.x + 4.0, y, nav.w - 12.0, NAV_ROW);
            y += NAV_ROW;
            if r.bottom() < nav.y || r.y > nav.bottom() { continue; }
            self.draw_nav_row(p, pal, i, r, text, radius, anim);
            // only a whole row takes a press (the automation's `settings nav` too)
            if r.y >= nav.y && r.bottom() <= nav.bottom() { self.nav.push((i, r)); }
        }
        p.restore(clip);
        // the list's scrollbar (kit `.sbar`): a thin thumb at the right while it overflows
        if let Some((_, thumb)) = self.nav_bar() {
            p.rbox(Rect::new(nav.right() - 6.0, thumb.y, 3.0, thumb.h), 1.5, pal.muted);
        }
    }

    /// One page in the list: its icon and name, the selection with its accent bar.
    fn draw_nav_row(&self, p: &mut Painter, pal: &Palette, i: usize, r: Rect, text: f32, radius: f32, anim: &mut Animator) {
        let t = &self.tabs[i];
        // the chosen row's fill is the gliding one drawn under the rows (the pinned row's own)
        if i == self.tab && self.pinned_tab() == Some(i) { p.rbox(r, radius, pal.on); p.rbox(Rect::new(r.x + 4.0, r.cy() - 8.0, 3.0, 16.0), 1.5, pal.accent); }
        // the hover fill fades in and out (`document::HOVER`)
        let want = self.hover == Some(i) && i != self.tab;
        let fill = if want && self.press.is(&SetHit::Nav(i)) { pal.press } else { pal.hover };
        let h = if self.hc { anim.forget(("settings-nav-hover", i)); if want { 1.0 } else { 0.0 } } else { anim.toggle(("settings-nav-hover", i), want, document::HOVER) };
        let indent = if t.indent > 0 { 14.0 } else { 0.0 };
        let ink = if i == self.tab { pal.text } else { pal.muted };
        p.rbox_a(r, radius, fill, h);
        p.icon(tab_icon(&t.id), 16.0, r.x + 22.0 + indent, r.cy(), ink);
        p.text(Face::Ui, text, r.x + 39.0 + indent, r.cy() - 1.0, &t.label, ink, r.w - 46.0 - indent);
    }

    /// The page inline, as the mockups: its title at the top left and the toolkit's inline form
    /// below it (rounded group cards, each heading above its card, an 820 px column), scrolling
    /// under the title.
    pub fn draw_page(&mut self, p: &mut Painter, pal: &Palette, page: Rect, m: &Metrics, caret_on: bool, anim: &mut Animator) {
        self.with_text_scale(p, page, m, |this, p, page, m| this.draw_page_base(p, pal, page, m, caret_on, anim));
    }

    pub(super) fn with_text_scale(&mut self, p: &mut Painter, area: Rect, m: &Metrics,
        draw: impl FnOnce(&mut Self, &mut Painter, Rect, &Metrics))
    {
        self.zoom = m.text_scale;
        let old = p.scale;
        // The shared form uses fixed logical font sizes. Scale its layout and painting together,
        // then use the inverse for input and logical damage rectangles returned to the window.
        p.scale *= self.zoom;
        let mut base = *m;
        base.text = m.text / self.zoom;
        base.text_small = m.text_small / self.zoom;
        base.text_display = m.text_display / self.zoom;
        base.text_scale = 1.0;
        draw(self, p, scale_rect(area, self.zoom.recip()), &base);
        p.scale = old;
    }

    fn draw_page_base(&mut self, p: &mut Painter, pal: &Palette, page: Rect, m: &Metrics, caret_on: bool, anim: &mut Animator) {
        p.fill(page, pal.page);
        self.ai_split.clear_rects();
        self.ai_save = Rect::default();
        self.account_heading.chooser = Rect::default();
        if self.shown.is_empty() {
            self.account_heading.focused = false;
            super::states::empty(p, pal, m, page, super::icons::SEARCH, None,
                "No settings match", "Try another word or clear the search.", super::states::Extra::None);
            return;
        }
        let filters = self.tab_id() == settings::page::FILTERS;
        let security = self.tab_id() == settings::page::SECURITY;
        let account = self.tab_id() == settings::page::ACCOUNT;
        let contacts = self.tab_id() == settings::page::CONTACTS;
        let folders = self.tab_id() == settings::page::FOLDERS;
        let vacation = self.tab_id() == settings::page::VACATION;
        let calendar = self.tab_id() == settings::page::CALENDAR;
        // a dedicated editor (a filter's, a template's) is drawn in its panel over the page
        let filter_editor = self.lines.is_none() && (filters && self.filter_editor_open() || self.template_editor_open());
        let pad = PAGE_PAD.min(page.w * 0.06).round();
        let (column_x, column_w) = self.form_column_span(page, pad);
        let column_right = column_x + column_w;
        // kit `.set-h1`: --text-display, 28 px; the subtitle 13 px muted, 28 below its centre
        let title_extra = ((m.text_display - Metrics::DEFAULT.text_display) * 1.15).max(0.0);
        let subtitle_extra = ((m.text - Metrics::DEFAULT.text) * 1.38).max(0.0);
        // the header's lines (the subtitle, the storage line) wrap no wider than the page's column
        let width = (page.w - 2.0 * pad).max(0.0).min(self.column_limit() + 1.0);
        let title_x = page.x + pad - 3.0;
        // a page with a Save footer in a short page (AI Assistant at 200% in the smallest
        // window): its title sits higher and on one line, so a control's room stays above Save
        let tight = self.tab_id() == settings::page::AI && page.h < TIGHT_PAGE_H;
        let title_y = page.y + 35.0 + title_extra / 2.0 - if tight { TIGHT_TITLE_RAISE } else { 0.0 };
        let mut title_width = width;
        let mut account_line = 0.0;
        let mut address_below = false;
        let mut chooser: Option<(Rect, String)> = None;
        let mut heading_address = None;
        let shows_account = self.shows_page_account();
        if shows_account && !filter_editor {
            let sieve_account = self.lines.as_ref().filter(|l| l.key == filters::CODE)
                .map(|_| format!("For {}", self.account.email));
            let editor_account = sieve_account.or_else(|| self.lines.as_ref().and_then(|_| self.editor_account_caption()));
            let address = editor_account.as_deref().unwrap_or(&self.account.email);
            let after_title = title_x + p.measure(Face::Semibold, m.text_display, &self.title) + 16.0;
            let right = column_right;
            let heading_w = (right - title_x).max(0.0);
            let address_width = p.measure(Face::Ui, m.text, address);
            let chooser_width = (address_width + 40.0).clamp(160.0, 260.0);
            if self.lines.is_none() && right - after_title >= chooser_width {
                let r = Rect::new(right - chooser_width, title_y - button::HEIGHT / 2.0, chooser_width, button::HEIGHT);
                // drawn with the header, where its scroll puts it (below)
                chooser = Some((r, address.to_owned()));
                title_width = (r.x - title_x - 12.0).max(0.0);
            } else if right - after_title >= address_width {
                heading_address = Some((after_title, title_y, right - after_title, address.to_owned()));
                title_width = (after_title - title_x - 8.0).max(0.0);
            } else {
                account_line = m.text * 1.5;
                heading_address = Some((title_x, page.y + 64.0 + title_extra, heading_w, address.to_owned()));
                address_below = true;
            }
        }
        // a title too long for its line wraps (at large text a page's name would end in "…");
        // what is under it moves down by its extra lines
        let title_size = if tight {
            // whole on one line: a size that fits, down to 70% of the title's
            let w = p.measure(Face::Semibold, m.text_display, &self.title);
            if w > title_width && w > 0.0 { (m.text_display * title_width / w).floor().max(m.text_display * 0.7) } else { m.text_display }
        } else { m.text_display };
        let title_line = p.paragraph_height(Face::Semibold, title_size, f32::INFINITY, &self.title);
        // (a single word longer than the line breaks inside: "Troubleshooting" at 200%)
        let title_wrap = if title_width > 0.0 && p.measure(Face::Semibold, title_size, &self.title).ceil() > title_width {
            (p.paragraph_height_wrapped(Face::Semibold, title_size, title_width, &self.title, mdshared_ui::gfx::Wrap::Anywhere) - title_line).max(0.0)
        } else { 0.0 };
        if address_below { if let Some(address) = heading_address.as_mut() { address.1 += title_wrap; } }
        let title_extra_below = title_extra + title_wrap;
        if self.account_heading.chooser.w == 0.0 { self.account_heading.focused = false; }
        let sub = if self.accounts_only { "Saved sign-ins on this device." } else { subtitle(self.tab_id()) };
        let wrapped_sub = if !sub.is_empty() && (self.tab_id() == settings::page::AI
            || p.measure(Face::Ui, m.text, sub).ceil() > width) {
            let line = p.paragraph_height(Face::Ui, m.text, f32::INFINITY, sub);
            let height = p.paragraph_height(Face::Ui, m.text, width, sub);
            Some((line, (height - line).max(0.0)))
        } else { None };
        let extra_lines = wrapped_sub.map_or(0.0, |(_, extra)| extra);
        let sub_centre = page.y + 64.0 + title_extra_below + account_line + subtitle_extra / 2.0;
        let sub_bottom = if sub.is_empty() {
            page.y + TITLE_H + title_extra_below + account_line
        } else if let Some((line, _)) = wrapped_sub {
            sub_centre + line / 2.0 + extra_lines
        } else {
            sub_centre + m.text * 0.6
        };
        let base_top = page.y + TITLE_H + title_extra_below + account_line + 4.0 + if sub.is_empty() { 0.0 } else { 28.0 + subtitle_extra + extra_lines };
        let stmt_icon = (m.text_small + 2.0).clamp(14.0, 20.0);
        let stmt_gap = 8.0;
        let stmt_text_x = title_x + stmt_icon + stmt_gap;
        let stmt_text_w = (width - stmt_icon - stmt_gap).max(1.0);
        let stmt_layout = self.storage_statement.as_ref().filter(|_| !self.accounts_only).map(|stmt| {
            let line_h = p.paragraph_height(Face::Ui, m.text_small, f32::INFINITY, &stmt.text);
            let para_h = p.paragraph_height(Face::Ui, m.text_small, stmt_text_w, &stmt.text);
            (line_h, para_h.max(stmt_icon))
        });
        let stmt_y = sub_bottom + if sub.is_empty() { -3.0 } else { 6.0 };
        let unscrolled_top = match stmt_layout {
            Some((_, h)) => (stmt_y + h + 8.0).max(base_top),
            None => base_top,
        };
        let lines_layout = if self.vacation_uses_inline_editor() { None } else { self.layout_lines(p, page, pad, unscrolled_top, m.text) };
        // Keep room to scroll over at least one full control, plus the AI form's fixed Save footer.
        let footer = if self.tab_id() == settings::page::AI { AI_FOOTER } else { 0.0 };
        let min_body = 60.0 + footer;
        // Too little room under the header for two whole rows (large text in a small window):
        // the header and the rows scroll together, the header first (`wheel`), so the rows
        // get the page as the header goes. Otherwise the header stays and scrolls alone.
        let together = lines_layout.is_none() && page.bottom() - footer - unscrolled_top < TOGETHER_ROWS;
        self.form_heading.together = together.then_some((unscrolled_top - page.y).max(0.0));
        // the keyboard moved into the rows (Tab), or a field is being typed in: the header
        // makes way for them
        let focus = self.form.focus_id().filter(|_| self.kb && !self.find_focus);
        let typing = self.form.focused_text_id().filter(|_| !self.find_focus).map(|id| {
            use std::hash::{Hash, Hasher};
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            if let Some(FormValue::Text(text)) = self.form.value(id) { text.hash(&mut hash); }
            (id, hash.finish(), [page.w.to_bits(), page.h.to_bits(), unscrolled_top.to_bits()])
        });
        let typed = typing.is_some() && typing != self.form_heading.typing;
        if together && ((focus.is_some() && focus != self.form_heading.focus) || typed) {
            self.form_heading.from_end = (unscrolled_top - page.y).max(0.0);
        }
        self.form_heading.focus = focus;
        self.form_heading.typing = typing;
        let body_top = if together {
            // the whole header at rest: the rows start under it and get its room as it
            // scrolls away. The AI page keeps room for a control above its Save footer; its
            // header then shows whole lines only (below).
            let least = if footer > 0.0 { min_body } else { 0.0 };
            let top = (unscrolled_top - self.form_heading.from_end.min(unscrolled_top - page.y)).min(page.bottom() - least);
            // at rest the page's title shows whole, even where that leaves the rows less than a
            // control's room above the Save footer (AI Assistant at 200% in the smallest window)
            let title_end = title_y + title_line / 2.0 + title_wrap + 2.0;
            let top = if footer > 0.0 && self.form_heading.from_end == 0.0 { top.max(title_end.min(page.bottom() - footer)) } else { top };
            top.max(page.y)
        } else {
            unscrolled_top.min(page.bottom() - min_body).max(page.y)
        };
        self.form_heading.layout(page, unscrolled_top, body_top);
        let header = self.lines.as_ref().map(|l| &l.header).filter(|_| lines_layout.is_some()).unwrap_or(&self.form_heading);
        let offset = header.offset();
        let (mut header_rect, header_cut) = (header.rect, header.overflow > 0.0 || offset > 0.0);
        // (a header taller than the page at rest, with no rows in view yet, runs to the page's
        // end as the rows would, a line cut there, rather than leaving the page blank under its
        // last whole part: 200% text in the smallest window)
        if header.overflow > 0.0 && lines_layout.is_none() && body_top < page.bottom() - footer - 0.5 {
            // the rows cover the header's end: end it after its last whole part (the title,
            // the address, the subtitle, the storage line), 8 px clear of the rows, never
            // through a line
            // (the title whole wherever it fits above the rows at all)
            let title_end = title_y + title_line / 2.0 + title_wrap - offset;
            let parts = [sub_bottom, stmt_layout.map_or(0.0, |(_, h)| stmt_y + h)];
            let end = parts.iter().map(|b| b - offset).filter(|&b| b <= header_rect.bottom() - 8.0)
                .fold(if title_end <= header_rect.bottom() - 1.0 { title_end } else { page.y }, f32::max);
            header_rect = Rect::new(header_rect.x, header_rect.y, header_rect.w, (end + 1.0 - header_rect.y).max(0.0));
        }
        // a header scrolled up with the rows stays above them, under the Back bar
        let clip = header_cut.then(|| p.clip(header_rect));
        if let Some((x, y, w, address)) = heading_address {
            p.text(Face::Ui, m.text, x, y - offset, &address, pal.muted, w);
        }
        if title_wrap > 0.0 {
            p.paragraph_wrapped(Face::Semibold, title_size, title_x, title_y - title_line / 2.0 - offset, title_width, &self.title, pal.text, mdshared_ui::gfx::Wrap::Anywhere);
        } else {
            p.text(Face::Semibold, title_size, title_x, title_y - offset, &self.title, pal.text, title_width);
        }
        self.title_lines = 1 + usize::from(title_wrap > 0.0) * ((title_wrap / title_line).round() as usize);
        self.title_end = title_y + title_line / 2.0 + title_wrap - offset;
        if let Some((r, address)) = chooser.take() {
            // it scrolls and clips with the header: it is pressed only where it shows
            let r = Rect::new(r.x, r.y - offset, r.w, r.h);
            let shown = if header_cut { header_rect } else { page };
            self.account_heading.chooser = if r.y >= shown.y && r.bottom() <= shown.bottom() { r } else { Rect::default() };
            super::calendar_dropdown::draw_field(p, pal, r, &address, None,
                self.account_heading.hovered || self.press.is(&SetHit::PageAccount),
                self.account_heading.focused && self.kb && caret_on && !self.find_focus);
        }
        if !sub.is_empty() {
            let centre = page.y + 64.0 + title_extra_below + account_line + subtitle_extra / 2.0 - offset;
            if let Some((line, _)) = wrapped_sub {
                p.paragraph(Face::Ui, m.text, title_x, centre - line / 2.0, width, sub, pal.muted);
            } else {
                p.text(Face::Ui, m.text, title_x, centre, sub, pal.muted, width);
            }
        }
        (self.storage_rect, self.storage_text_rect) = if let Some((stmt, (line_h, h))) = self.storage_statement.as_ref().zip(stmt_layout) {
            let y = stmt_y - offset;
            p.icon(stmt.icon, stmt_icon, title_x + stmt_icon / 2.0, y + line_h / 2.0, pal.muted);
            p.paragraph(Face::Ui, m.text_small, stmt_text_x, y, stmt_text_w, &stmt.text, pal.text);
            (
                scale_rect(Rect::new(title_x, y, width, h), self.zoom),
                scale_rect(Rect::new(stmt_text_x, y, stmt_text_w, h), self.zoom),
            )
        } else {
            (Rect::default(), Rect::default())
        };
        if let Some((layout, lines)) = lines_layout.zip(self.lines.as_ref()) {
            let (x, w, y) = (layout.frame.x, layout.frame.w, layout.heading_y);
            p.text(Face::Semibold, m.text, x, y + 8.0, &lines.label, pal.text, w);
            if !lines.desc.is_empty() { p.text(Face::Ui, m.text - 2.0, x, y + 28.0, &lines.desc, pal.muted, w); }
            if let Some(clip) = clip { p.restore(clip); }
            lines.header.draw_bar(p, pal);
            return self.draw_lines(p, pal, layout, m.text, caret_on && !self.find_focus);
        }
        if let Some(clip) = clip { p.restore(clip); }
        self.form_heading.draw_bar(p, pal);
        // the form's own scrollbar sits at this rectangle's right edge
        let body_x = page.x + pad - 2.0;
        let mut body = Rect::new(body_x, body_top - 2.0, (page.right() - rd::RIGHT_INSET - body_x).max(0.0), (page.bottom() - body_top + 2.0).max(0.0));
        let mut editor_palette = *pal;
        let pal = if filter_editor {
            p.fill_a(page, [0, 0, 0], 0.23);
            let w = (page.w - 26.0).clamp(1.0, 640.0);
            let shell = Rect::new(page.cx() - w / 2.0, page.y + 20.0, w, (page.h - 40.0).max(0.0));
            p.frame(shell, super::tokens::RADIUS_CARD, pal.popup, pal.popup_line);
            // The 266 px body fits the pinned form's `rd::FIELD_W` field, its row inset
            // and the scrollbar lane, with room before the field's left edge.
            let inset = ((shell.w - 266.0) / 2.0).clamp(4.0, 16.0);
            let account_caption = self.editor_account_caption();
            let caption = if account_caption.is_some() { m.text * 1.6 } else { 0.0 };
            let x = shell.x + inset;
            let w = (shell.w - 2.0 * inset).max(0.0);
            if let Some(account_caption) = account_caption {
                p.text(Face::Ui, m.text, x, shell.y + 12.0 + caption / 2.0, &account_caption, pal.muted, w);
            }
            body = Rect::new(x, shell.y + 12.0 + caption, w, (shell.h - 24.0 - caption).max(0.0));
            editor_palette.page = pal.popup;
            &editor_palette
        } else {
            pal
        };
        self.layout_ai_split(body.w, m.text_scale);
        // AI Assistant's Save, under its form: its room is kept here, the button placed once
        // the form is laid out (below)
        let ai_footer = (self.tab_id() == crate::settings::page::AI).then(|| {
            body.h = (body.h - AI_FOOTER).max(0.0);
            (body.x, body.bottom())
        });
        if self.ai_split.wide {
            // the tab strip and the connections beside their details take the wide column on
            // every tab; the forms under it the page's one column (below)
            body.w = body.w.min(rd::WIDE_COLUMN + SCROLLBAR_LANE);
            body = self.draw_ai_split(p, pal, body, m, self.kb && caret_on && !self.find_focus);
        }
        // The form keeps the full viewport for pointer, focus and its scrollbar. Only
        // the content column gets narrower.
        let form_width = (body.w - SCROLLBAR_LANE).clamp(1.0, self.column_limit());
        // The form's text field is `rd::FIELD_W` wide inside its row's padding and the card's
        // 1 px edges: the width-aware fields once that would not fit the row's insides.
        let fit_text_fields = form_width < rd::FIELD_W + 2.0 * mdshared_ui::settings::INLINE_ROW_PAD_X + 2.0;
        let field_width_changed = fit_text_fields != self.fit_text_fields;
        let restore = field_width_changed.then(|| (self.form.focus_id(), self.form.scroll()));
        if form_width != self.form_width || field_width_changed {
            self.form_width = form_width;
            let form = std::mem::replace(&mut self.form, Form::new("", vec![])).inline(form_width);
            self.form = match (field_width_changed, fit_text_fields) {
                (true, true) => form.category_pages(),
                (true, false) => form.single_page(),
                _ => form,
            };
            self.fit_text_fields = fit_text_fields;
            if calendar { self.calendar_decorate(); }
        }
        // the switches' knobs, the chosen segments, hover fills, the scrollbar and the open menu's rows
        // move by the toolkit's own motion (`Form::draw_animated`)
        // named by the page and the filter: another page's rows at the same index start at rest
        let id = ("settings-form", self.tab_id().to_string(), self.query.clone());
        // the colours of the segments and drop-downs follow the theme (no new layout)
        // one row rule and one drop-down width rule on every page (`registry::metrics`)
        let mut style = form_style(Some(pal));
        // a drop-down never leaves its row's padding (its card): set before the rows are
        // measured, so the wrapping below measures the width the form draws
        let dropdown_w = self.dropdown_width(p, form_width);
        style.dropdown_width = Some(dropdown_w);
        self.form.set_style(style);
        if vacation { self.vacation_layout(p, body, m.text); }
        self.fit_footers(p, body);
        self.wrap_form_help(p, body, form_width, fit_text_fields, dropdown_w);
        if let Some((focus, scroll)) = restore {
            self.form.layout(p, body);
            self.form.wheel(body.cx(), body.cy(), scroll - self.form.scroll());
            if let Some(id) = focus { self.form.focus_row(id); }
        }
        if contacts { self.reveal_contact_control(p, body); }
        if folders { self.reveal_folder_control(p, body); }
        if let Some(key) = self.security_focus.take() {
            if let Some(index) = self.row_by_key(self.tab_id(), &key) {
                self.form.layout(p, body);
                if let Some(id) = self.form_id(index) { self.form.focus_row(id); }
            }
        }
        if account && self.account_view.reveal_name {
            if let Some(i) = self.row_by_key(settings::page::ACCOUNT, "server.ident.f.name") {
                self.account_view.reveal_name = false;
                self.reveal_match = false;
                self.form.layout(p, body);
                if let Some(id) = self.form_id(i) { self.form.focus_row(id); }
            }
        }
        if account && std::mem::take(&mut self.account_view.reveal_addresses) {
            if let Some(i) = self.row_by_key(settings::page::ACCOUNT, account::ADDRESSES) {
                self.form.layout(p, body);
                if let Some(id) = self.form_id(i) { self.form.focus_row(id); }
            }
        }
        if let Some(id) = self.ai_reveal_focus.take().filter(|&id| self.form.focus_id() == Some(id)) {
            self.form.layout(p, body);
            self.form.focus_row(id);
        }
        if self.reveal_match {
            self.reveal_match = self.server_loading && self.rows.iter().any(|r| r.label == "Loading settings…");
            let preferred = security.then(|| security::search_target(&self.rows, &self.query)).flatten()
                .or_else(|| folders.then(|| self.folders_search_target()).flatten());
            let exact = account.then(|| self.rows.iter().position(|row| row.kind != "section"
                && (row.label.eq_ignore_ascii_case(&self.query) || row.text.eq_ignore_ascii_case(&self.query)))).flatten();
            let matched = preferred.or(exact).or_else(|| self.rows.iter().position(|row| row.kind != "section" && catalog::row_hit(row, &self.query)));
            let row = matched.or_else(|| self.rows.iter().position(|row| row.kind != "section")).unwrap_or_default();
            let index = self.form_index(row);
            self.form.layout(p, body);
            let control = index.and_then(|i| self.form.rows().get(i)).and_then(Row::id);
            if !self.find_focus {
                if let Some(id) = control { self.form.focus_row(id); }
            }
            if let Some(index) = index {
                self.match_flash = Some(index);
                anim.set("settings-search-result", 1.0);
            }
        }
        // the focused text row's caret (the find box has its own), redrawn alone
        let lines_caret = caret_on && !self.find_focus;
        let viewport = (body, p.scale);
        if self.form_viewport.replace(viewport) != Some(viewport) && lines_caret
            && !self.account_heading.focused && self.ai_form_has_focus() {
            if self.vacation_uses_inline_editor() {
                self.vacation_reveal_caret(p, body, m.text);
            } else if let Some(row) = self.form.focused_text_id().and_then(|id| self.form_row_index(id)) {
                self.form.layout(p, body);
                if let Some(i) = self.form_index(row) {
                    let mut field = self.form.control_rect(i);
                    if let Some(caption) = self.wrapped_for(&self.rows[row].key).filter(|layout| layout.label_rows > 0)
                        .and_then(|layout| row.checked_sub(layout.label_rows)).and_then(|i| self.row_rect_of(i)) {
                        let height = field.bottom() - caption.y;
                        if height <= body.h { field = Rect::new(field.x, caption.y, field.w, height); }
                    }
                    let dy = reveal_delta(field, body);
                    if dy != 0.0 { self.form.wheel(body.cx(), body.cy(), dy); }
                }
            }
        }
        let want = lines_caret && self.focused_text_row().is_some();
        let row = self.focused_text_row().map_or(Rect::default(), |r| super::caret::clip(r, body));
        let caret_on = super::caret::on(want, self.window_rect(row));
        if calendar { self.calendar_focus(p, body); }
        // Save stands right under the form's last box. Only a form longer than the page has it in a
        // strip of its own at the page's bottom, always in reach.
        let ai_under = ai_footer.and_then(|_| self.ai_form_end(p, body));
        if let Some((left, top)) = ai_footer.filter(|_| ai_under.is_none()) {
            p.fill(Rect::new(page.x, top, page.w, 1.0), pal.line);
            self.draw_ai_save(p, pal, m, body, left, top);
        }
        if !self.wrapped.is_empty() {
            // Section-level wrapped descriptions sit outside the toolkit's card fills. Paint them
            // before the form so any open dropdown paints over them as usual.
            self.form.layout(p, body);
            self.draw_wrapped_settings(p, pal, body, false);
        }
        self.form.draw_animated(p, pal, body, caret_on, anim, id);
        if !self.wrapped.is_empty() {
            self.draw_wrapped_settings(p, pal, body, true);
        }
        // Every overlay the page paints on the form is painted around an open drop-down or
        // menu (`draw_clear_of_popup`), never skipped: what is not under the popup keeps its
        // look while it is open. A painter that records where its parts are (calendar cards,
        // folder actions, filter cards, the out-of-office editor) clears that record first, so
        // one call per uncovered band records each part once.
        // on every page its section headings (an icon on each); then what the page paints
        // itself (`registry`: the filter editor's ×, cards over their rows); then its rows'
        // Advanced tags
        self.draw_clear_of_popup(p, body, |p, area| self.draw_section_headings(p, pal, area));
        if let Some(top) = ai_under {
            let under = Rect::new(body.x, body.y, body.w, body.h + AI_FOOTER);
            self.draw_clear_of_popup_mut(p, under, |page, p, _| page.draw_ai_save(p, pal, m, body, body.x, top));
        }
        let mut cx = registry::DrawCx { body, m, caret: lines_caret, filter_editor, anim: &mut *anim };
        (self.spec().draw)(self, p, pal, &mut cx);
        self.draw_clear_of_popup(p, body, |p, area| self.draw_row_tags(p, pal, area));
        // the row where this frame put it (Tab may have scrolled it into view): the blink redraws that
        if want {
            if let Some(r) = self.focused_text_row() { super::caret::on(true, self.window_rect(super::caret::clip(r, body))); }
        }
        self.draw_clear_of_popup(p, body, |p, _| {
            for (i, row) in self.rows.iter().enumerate().filter(|(_, r)| r.kind == "empty") {
                let Some(rect) = self.row_rect_of(i) else { continue };
                if rect.bottom() <= body.y || rect.y >= body.bottom() { continue; }
                let icon = match row.text.as_str() { "filter" => super::icons::FILTER, "archive" => super::icons::ARCHIVE, _ => super::icons::DOC };
                let inner = Rect::new(rect.x + 14.0, rect.y, (rect.w - 28.0).max(0.0), rect.h);
                super::states::inline_empty(p, pal, inner, icon, &row.label, &row.desc);
            }
        });
        // the meters cover the form's empty buttons: never over an open menu
        self.draw_clear_of_popup(p, body, |p, _| self.draw_meters(p, pal, body));
        self.draw_editor_close(p, pal, body);
        if let Some(index) = self.match_flash.filter(|_| !self.dropdown_open()) {
            let strength = anim.value("settings-search-result", 0.0, fluent::MOVE);
            if strength > 0.0 {
                let clip = p.clip(body);
                p.rbox_a(self.form.rect_of_row(index), super::tokens::RADIUS, pal.accent, strength * super::tokens::SEARCH_HIGHLIGHT_ALPHA);
                p.restore(clip);
            } else {
                self.match_flash = None;
            }
        }
    }

    /// The one drop-down width of every page (the toolkit has one per form): as wide as the
    /// widest choice of its measured drop-downs, at least the mockups' 200, at most the
    /// mockups' share of the row (`.rd-row > .c { max-width: 52% }`), never past the row's
    /// padding. A choice longer even than that wraps above a Change button (`wrap_form_help`).
    fn dropdown_width(&self, p: &mut Painter, width: f32) -> f32 {
        let widest = self.rows.iter().filter(|r| self.measured_choice(r))
            .flat_map(|r| &r.options).map(|s| p.measure(Face::Ui, 13.0, s).ceil() + DROPDOWN_CHROME).fold(0.0, f32::max);
        let share = ((width - 2.0 * mdshared_ui::settings::INLINE_ROW_PAD_X) * rd::CONTROL_SHARE).floor();
        widest.clamp(rd::DROPDOWN_MIN, share.max(rd::DROPDOWN_MIN)).min(dropdown_room(width))
    }

    /// Whether the presentation of choice `row` (segments or a drop-down, its label beside or
    /// above it) is measured here (`wrap_form_help`) rather than left to the toolkit: every
    /// choice, at every width, but those the page lays out itself (`PageSpec::own_choices`:
    /// pictures, swatches) and a choice whose help the page draws.
    fn measured_choice(&self, row: &SettingRow) -> bool {
        let spec = self.spec();
        row.kind == "select" && !row.options.is_empty()
            && !spec.own_choices.contains(&row.key.as_str())
            && !(self.tab_id() == settings::page::VACATION && vacation::draws_own_help(row))
    }

    /// Where AI Assistant's form ends, when all of it shows; none while it has to scroll. Beside
    /// the connections' list, the lower of the two (an empty form, or a list longer than it).
    fn ai_form_end(&mut self, p: &mut Painter, body: Rect) -> Option<f32> {
        self.form.layout(p, body);
        let end = (0..self.form.rows().len()).map(|i| self.form.rect_of_row(i).bottom()).fold(body.y, f32::max) + 1.0;
        let list = if self.ai_split.wide && self.ai_view.tab == ai::Tab::Connections { self.ai_split.card.bottom() } else { 0.0 };
        let end = end.max(list);
        (self.form.scroll() <= 0.0 && end <= body.bottom()).then_some(end)
    }

    /// AI Assistant's Save under its form (`top` the form's end or its strip's line, `left` where
    /// its words may start): the primary button at the right of the form's column, where every form's commit
    /// is (`footer`), its words on how the save went to its left, never past the strip's start.
    fn draw_ai_save(&mut self, p: &mut Painter, pal: &Palette, m: &Metrics, body: Rect, left: f32, top: f32) {
        let w = button::width(p, "Save", button::Kind::Primary).max(72.0).round();
        // the rows' right padding inside their box's 1 px edge (`Form`'s inline rows)
        let right = body.x + self.form_width - 1.0 - mdshared_ui::settings::INLINE_ROW_PAD_X;
        let x = (right - w).max(left).round();
        // the pages' one button height, 8 px above and below
        let rect = Rect::new(x, top + (AI_FOOTER - rd::INLINE_BUTTON_H) / 2.0, w, rd::INLINE_BUTTON_H);
        self.ai_save = rect;
        button::draw(p, pal, rect, "Save", button::Kind::Primary, button::Look { pressed: self.press.is(&SetHit::AiSave), ..Default::default() });
        if self.kb && !self.find_focus && self.ai_form_has_focus() && self.form.focus_on_close() {
            mdshared_ui::focus::draw_ring(p, pal, rect, 5.0);
        }
        if let Some((message, ok)) = self.ai_feedback.get(ai::SAVE) {
            let ink = assistant_save_ink(pal, *ok);
            let room = (rect.x - 12.0 - left).max(0.0);
            let shown = p.measure(Face::Ui, m.text, message).ceil().min(room);
            p.text(Face::Ui, m.text, rect.x - 12.0 - shown, rect.cy(), message, ink, room);
        }
    }

    fn wrap_form_help(&mut self, p: &mut Painter, body: Rect, width: f32, fit_text_fields: bool, dropdown_w: f32) {
        let spec = self.spec();
        // The form knows how much space its controls take, including trailing buttons and field suffixes.
        self.form.layout(p, body);
        if self.filter_card_list() { self.measure_filter_names(p, width); }
        let mut form_rows = 0;
        let layout: Vec<_> = self.rows.iter().filter_map(|row| {
            let fi = form_rows;
            form_rows += usize::from(form_row(0, row).is_some() && (!self.ai_split.wide || Self::in_ai_details_form(row)));
            // The wide AI split draws its tabs and connection list itself: they have no form row to wrap.
            if self.ai_split.wide && !Self::in_ai_details_form(row) { return None; }
            let key = row.key.as_str();
            let height = |p: &mut Painter, text: &str, size| {
                p.paragraph_height_wrapped(Face::Ui, size, (width - 30.0).max(1.0), text, mdshared_ui::gfx::Wrap::Anywhere)
            };
            if row.kind == "rule" {
                // a filter's card: its conflict warning wraps into spaces of its own
                if !self.filter_card_list() { return None; }
                // a space's pitch: its height and the gap the form keeps after a heading row
                let space = self.rows.iter().position(|r| r.kind == "filter-space")
                    .and_then(|i| self.row_rect_of(i)).map_or(41.0, |r| r.h + mdshared_ui::settings::INLINE_GROUP_GAP);
                // its name's lines when it wraps (`filters::filter_name_rows`), and a line of its
                // own for its Edit, ⋯ and switch on a narrow card
                let names = self.filters.name_rows(&row.key);
                let extra = self.warning_rows(p, row, width, space) + names + usize::from(filters::filter_actions_below(width));
                return (extra > 0).then(|| WrappedSetting { key: row.key.clone(), label_rows: 0, help_rows: extra,
                    pad_help: false, pad_label: false, dropdown: false, above_control: false, wrap_choice: false });
            }
            let filter_size = self.filter_size_input(key);
            if quantity_setting(key) || filter_size || self.measured_choice(row) {
                // One measure for every choice: segments while they fit in the row, else a
                // drop-down; the label beside the control while it fits there (with its
                // Advanced tag, 12 px clear of the control), else above it; a choice too long for
                // the drop-down wraps under the label with a Change button.
                let select = row.kind == "select";
                let segments = row.options.iter().map(|option| (p.measure(Face::Ui, 13.0, option) + 26.0).ceil().max(54.0)).sum::<f32>();
                // a page's choices that are always segments wherever they fit, or always a drop-down
                let forced_segments = spec.segments.contains(&key);
                let forced_dropdown = spec.dropdowns.contains(&key);
                let natural_dropdown = !forced_segments && (row.options.len() > 4 || segments > 330.0);
                // the segments and their 4 px frame inside the row's padding, in the card's 1 px edges
                let segments_fit = segments + 4.0 <= width - 2.0 - 2.0 * mdshared_ui::settings::INLINE_ROW_PAD_X;
                let dropdown = select && (forced_dropdown || natural_dropdown || !segments_fit);
                let control = if dropdown { dropdown_w } else if select { segments + 4.0 }
                    else if fit_text_fields { (width * 0.46).clamp(64.0, rd::FIELD_W) } else { rd::FIELD_W };
                let indent = if catalog::dependency(key).is_some() { 16.0 } else { 0.0 };
                let side = (width - control - 42.0 - indent).max(0.0);
                let label_fits = p.measure(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, &row.label) + self.advanced_tag_room(p, row) <= side;
                let wrap_choice = dropdown && row.options.iter()
                    .any(|option| p.measure(Face::Ui, 13.0, option) > control - DROPDOWN_CHROME);
                let help = self.wrapped_help(row);
                let help_fits = p.measure(Face::Ui, 11.5, &help).ceil() <= side;
                if !wrap_choice && label_fits && help_fits {
                    return select.then(|| WrappedSetting { key: row.key.clone(), label_rows: 0, help_rows: 0, pad_help: false, pad_label: false, dropdown, above_control: false, wrap_choice });
                }
                // Reserve room for the longest wrapped value, so changing the choice doesn't move the control.
                // measured in the width the stacked label is painted in (`stacked_text`): the
                // row's insides, from a dependent row's indent
                let pad = mdshared_ui::settings::INLINE_ROW_PAD_X;
                let label_left = if catalog::dependency(key).is_some() { mdshared_ui::settings::INLINE_CHILD_INDENT } else { pad };
                let label_w = (width - label_left - pad).max(1.0);
                let stacked_h = |p: &mut Painter, text: &str| p.paragraph_height_wrapped(Face::Ui, 13.0, label_w, text, mdshared_ui::gfx::Wrap::Anywhere);
                let value_height = if wrap_choice {
                    3.0 + row.options.iter().map(|option| stacked_h(p, option)).fold(0.0, f32::max)
                } else { 0.0 };
                let (help_rows, pad_help) = if help.is_empty() {
                    (0, false)
                } else {
                    let room = (width - 30.0 - indent).max(1.0);
                    boxed_help_rows(p.paragraph_height_wrapped(Face::Ui, FORM_HELP_SIZE, room, &help, mdshared_ui::gfx::Wrap::Anywhere))
                };
                // a stacked label's Advanced tag has its own line under it (`draw_advanced_tag`)
                let (label_rows, pad_label) = if label_fits && !wrap_choice { (0, false) }
                    else { stacked_rows(p.paragraph_height_wrapped(rd::LABEL_FACE, rd::LABEL_SIZE, label_w, &row.label, mdshared_ui::gfx::Wrap::Anywhere)
                        + value_height + self.stacked_tag_room(row)) };
                return Some(WrappedSetting {
                    key: row.key.clone(),
                    label_rows,
                    help_rows,
                    pad_help, pad_label,
                    dropdown,
                    above_control: false,
                    wrap_choice,
                });
            }
            if row.kind == "section" {
                let desc = self.section_desc(row);
                let available = registry::heading_width(row, width);
                let wrap = mdshared_ui::gfx::Wrap::Anywhere;
                let key = self.wrap_key(row)?.into_owned();
                // a title too long for its line (with its Advanced tag) wraps: its description
                // then goes under its lines, in the rows after the heading
                let title_extra = registry::heading_layout(p, &row.label, available, (spec.advanced)(row)).0 - rd::HEADING_LINE;
                let desc_wraps = p.measure(Face::Ui, 12.0, &desc).ceil() > available;
                let desc_h = if desc.is_empty() { 0.0 } else if desc_wraps { p.paragraph_height_wrapped(Face::Ui, 12.0, width, &desc, wrap) }
                    else { p.paragraph_height(Face::Ui, 12.0, f32::INFINITY, &desc) };
                return (desc_wraps || title_extra > 0.0).then(|| WrappedSetting {
                    key,
                    label_rows: 0,
                    help_rows: ((title_extra + desc_h + 4.0) / 39.0).ceil().max(1.0) as usize,
                    pad_help: false, pad_label: false,
                    dropdown: false,
                    above_control: false,
                    wrap_choice: false,
                });
            }
            let above_control = match self.tab_id() {
                settings::page::CALENDAR if row.kind == "calendar-card" => {
                    // a narrow card's Edit and ⋯ take a row of their own under its name
                    // (`calendar::card_actions_below`)
                    return calendar::card_actions_below(p, width).then(|| WrappedSetting {
                        key: row.key.clone(),
                        label_rows: 0,
                        help_rows: 1,
                        pad_help: false, pad_label: false,
                        dropdown: false,
                        above_control: false,
                        wrap_choice: false,
                    });
                }
                // a compact form that stacks every control's label (`PageSpec::stack_below`)
                _ if spec.stack_below.is_some_and(|below| width < below) && !key.is_empty() && key != ai::TAB
                    && (!self.ai_split.wide || Self::in_ai_details_form(row))
                    && (key == AI_MEMORY_NOTE || matches!(row.kind.as_str(), "button" | "textarea" | "text" | "password" | "toggle" | "memory-note" | "model")) => true,
                _ => return self.wrap_boxed_help(p, row, fi),
            };
            // (a choice takes every page's layout: `measured_choice`; none comes here)
            let dropdown = false;
            let action_width = |p: &mut Painter, label: &str| button::width(p, label, button::Kind::Secondary).max(80.0);
            let control = match row.kind.as_str() {
                "button" if above_control => action_width(p, &row.text),
                "textarea" if above_control => action_width(p, "Edit…"),
                "memory-note" => action_width(p, "Delete"),
                "text" | "password" => if fit_text_fields { (width * 0.46).clamp(64.0, rd::FIELD_W) } else { rd::FIELD_W },
                "value" => 0.0,
                _ => 42.0,
            };
            let side = (width - control - 48.0).max(0.0);
            let stack_label = p.measure(rd::LABEL_FACE, rd::LABEL_SIZE, &row.label) > side;
            let help = self.wrapped_help(row);
            let wrap_help = stack_label || p.measure(Face::Ui, 12.0, &help) > side;
            let blocks = stacked_rows;
            if above_control {
                let label_h = p.paragraph_height_wrapped(rd::LABEL_FACE, rd::LABEL_SIZE, (width - 30.0).max(1.0), &row.label, mdshared_ui::gfx::Wrap::Anywhere);
                let (label_rows, pad_label) = blocks(label_h + if help.is_empty() { 0.0 } else { height(p, &help, 12.0) + 3.0 });
                return wrap_help.then(|| WrappedSetting {
                    key: row.key.clone(),
                    label_rows,
                    help_rows: 0,
                    pad_help: false, pad_label,
                    dropdown,
                    above_control,
                    wrap_choice: false,
                });
            }
            (stack_label || wrap_help).then(|| WrappedSetting {
                key: row.key.clone(),
                label_rows: if stack_label { blocks(height(p, &row.label, 13.0)).0 } else { 0 },
                help_rows: if wrap_help { blocks(height(p, &help, 12.0)).0 } else { 0 },
                pad_help: false, pad_label: false,
                dropdown: false,
                above_control,
                wrap_choice: false,
            })
        }).collect();
        // an API key's field, its Show word and its Test connection button: the button goes
        // under the field when the three do not fit in the row's insides
        let button = button::width(p, "Test connection", button::Kind::Secondary).max(80.0);
        let field = if fit_text_fields { (width * 0.46).clamp(64.0, rd::FIELD_W) } else { rd::FIELD_W };
        // the Show word goes under the field too when it would leave the key too little room
        let word = p.measure(Face::Ui, 13.0, "Show").max(p.measure(Face::Ui, 13.0, "Hide")).ceil() + 16.0;
        let show_below = field - word < KEY_TEXT_MIN;
        let below: Vec<String> = self.rows.iter().filter(|r| ai::key_test(&r.key).is_some())
            .filter(|_| show_below || field + 8.0 + button > width - 2.0 * mdshared_ui::settings::INLINE_ROW_PAD_X)
            .map(|r| r.key.clone()).collect();
        if self.wrapped != layout || self.tests_below != below || self.key_show_below != show_below {
            self.wrapped = layout;
            self.tests_below = below;
            self.key_show_below = show_below;
            self.reflow_form();
        }
    }

    fn wrap_boxed_help(&self, p: &mut Painter, row: &SettingRow, fi: usize) -> Option<WrappedSetting> {
        if row.kind == "account-card" {
            // the card's caption (where the account is and how it signs in) wraps under its name
            let rect = self.form.rect_of_row(fi);
            let extra = account::card_layout(self, p, row, fi, rect).extra;
            if extra <= 0.0 { return None; }
            let (help_rows, pad_help) = boxed_help_rows(extra);
            return Some(WrappedSetting { key: self.wrap_key(row)?.into_owned(), label_rows: 0, help_rows, pad_help, pad_label: false,
                dropdown: false, above_control: false, wrap_choice: false });
        }
        let inline_editor = row.kind == "textarea" && self.tab_id() == settings::page::VACATION && vacation::inline_editor(&row.key);
        // (the template editor's Body: its placeholders wrap in the editor's panel)
        let trusted_list = row.kind == "textarea" && matches!(self.tab_id(), settings::page::PRIVACY | settings::page::COMPOSING);
        let own_help = self.tab_id() == settings::page::VACATION && vacation::draws_own_help(row);
        let (label_rows, pad_label) = if own_help { (0, false) } else { self.label_rows(p, row, fi) };
        if !(inline_editor || trusted_list || matches!(row.kind.as_str(), "value" | "toggle" | "select" | "button" | "details" | "text" | "password" | "meter" | "identity" | "contacts-item"))
            || own_help
        {
            // a row whose help the page draws (or that has none to wrap) still stacks its label
            if label_rows == 0 { return None; }
            return Some(WrappedSetting { key: self.wrap_key(row)?.into_owned(), label_rows, help_rows: 0,
                pad_help: false, pad_label, dropdown: false, above_control: false, wrap_choice: false });
        }
        let key = self.wrap_key(row)?.into_owned();
        let rect = self.form.rect_of_row(fi);
        let pad = mdshared_ui::settings::INLINE_ROW_PAD_X;
        if is_plain_note(row) {
            let width = (rect.w - 2.0 * pad).max(1.0);
            return (p.measure(Face::Ui, 13.0, &row.label).ceil() > width).then(|| {
                let h = p.paragraph_height_wrapped(Face::Ui, 13.0, width, &row.label, mdshared_ui::gfx::Wrap::Anywhere);
                WrappedSetting { key, label_rows: (h / NOTE_ROW_HEIGHT).ceil() as usize, help_rows: 0, pad_help: false, pad_label: false,
                    dropdown: false, above_control: false, wrap_choice: false }
            });
        }
        let help = self.wrapped_help(row);
        if help.is_empty() && label_rows == 0 { return None; }
        let left = if catalog::dependency(&row.key).is_some() { mdshared_ui::settings::INLINE_CHILD_INDENT } else { pad };
        let control = self.form.control_rect(fi);
        let right = if control.w > 0.0 {
            control.x - rect.x
        } else {
            let value = if row.kind == "value" { p.measure(Face::Ui, 13.0, &row.text).ceil() } else { 0.0 };
            (rect.w - pad) - value.min((rect.w - pad - left - 52.0).max(0.0))
        };
        // less the pill before the control and Out of office's badge there (the help's line
        // runs under them)
        let pill = self.form.slot_rect(fi, Slot::Pill);
        let pill_room = if pill.w > 0.0 { pill.w + 8.0 } else { 0.0 };
        let inline_width = (right - left - 12.0 - pill_room - self.vacation_label_room(p, row)).max(40.0);
        let help_fits = p.measure(Face::Ui, FORM_HELP_SIZE, &help).ceil() <= inline_width;
        if help_fits && label_rows == 0 { return None; }
        let width = (rect.w - left - pad).max(1.0);
        let height = p.paragraph_height_wrapped(Face::Ui, FORM_HELP_SIZE, width, &help, mdshared_ui::gfx::Wrap::Anywhere);
        // the help stays in the control's row while it fits there, next to the label above it
        // (Recover's item: its name, then its details beside Restore, measured as one block)
        let (help_rows, pad_help) = if help.is_empty() || help_fits { (0, false) } else { boxed_help_rows(height) };
        Some(WrappedSetting { key, label_rows, help_rows, pad_help, pad_label,
            dropdown: false, above_control: false, wrap_choice: false })
    }

    /// The control whose label row `i` is (a wrapped label stands just above it), if it is one.
    fn stacked_label_owner(&self, i: usize) -> Option<&SettingRow> {
        let row = self.rows.get(i)?;
        if !matches!(row.kind.as_str(), "wrapped-label" | "wrapped-memory" | "wrapped-above") { return None; }
        self.rows.get(i + row.index.max(1) as usize)
    }

    /// How many note rows row `row`'s label needs above its control (form row `fi`) when it
    /// cannot stand beside it: the label, its Advanced tag and the toolkit's pill, then 12 px,
    /// then the control, all inside the row's padding. 0 when it fits. The one measure of a
    /// control's label on every page (a choice's is `wrap_form_help`'s).
    fn label_rows(&self, p: &mut Painter, row: &SettingRow, fi: usize) -> (usize, bool) {
        // a read-only value with an Advanced tag: its label and tag stand above it when they
        // do not fit beside its text
        let tagged_value = row.kind == "value" && !row.text.is_empty() && self.shows_advanced_tag(row);
        if row.label.trim().is_empty()
            || !(tagged_value || matches!(row.kind.as_str(), "button" | "toggle" | "text" | "password" | "textarea" | "details" | "identity" | "contacts-item" | "meter" | "memory-note"))
        {
            return (0, false);
        }
        let rect = self.form.rect_of_row(fi);
        let pad = mdshared_ui::settings::INLINE_ROW_PAD_X;
        let control = if tagged_value {
            let value = p.measure(Face::Ui, 13.0, &row.text).ceil().min((rect.w - 80.0).max(0.0));
            Rect::new(rect.right() - pad - value, rect.y, value, rect.h)
        } else { self.form.control_rect(fi) };
        if control.w <= 0.0 { return (0, false); }
        let left = if catalog::dependency(&row.key).is_some() { mdshared_ui::settings::INLINE_CHILD_INDENT } else { pad };
        let pill = self.form.slot_rect(fi, Slot::Pill);
        let pill_room = if pill.w > 0.0 { pill.w + 8.0 } else { 0.0 }
            + self.vacation_label_room(p, row);
        let beside = control.x - rect.x - left - LABEL_GAP - pill_room;
        if p.measure(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, &row.label).ceil() + self.advanced_tag_room(p, row) <= beside { return (0, false); }
        let height = p.paragraph_height_wrapped(rd::LABEL_FACE, rd::LABEL_SIZE, (rect.w - left - pad).max(1.0), &row.label, mdshared_ui::gfx::Wrap::Anywhere)
            + self.stacked_tag_room(row);
        stacked_rows(height)
    }

    /// The line a stacked label's Advanced tag takes under it (0 for a row without one).
    fn stacked_tag_room(&self, row: &SettingRow) -> f32 {
        if self.shows_advanced_tag(row) { STACKED_TAG_LINE } else { 0.0 }
    }

    /// Whether row `row` (not a heading) shows the Advanced tag after its label on this page:
    /// an Advanced row outside an Advanced section (`PageSpec::tags_row`).
    pub(super) fn shows_advanced_tag(&self, row: &SettingRow) -> bool {
        let at = if row.key.is_empty() { None } else { self.rows.iter().position(|r| r.key == row.key) };
        at.is_some_and(|i| self.spec().tags_row(&self.rows, i))
    }

    /// The room an Advanced tag takes after a label (its width and the 8 px before it); 0 for
    /// a row without one.
    fn advanced_tag_room(&self, p: &mut Painter, row: &SettingRow) -> f32 {
        if self.shows_advanced_tag(row) { advanced_tag_width(p) + 8.0 } else { 0.0 }
    }

    /// Row `i`'s Advanced tag: after its label, or where the label was when the label stands
    /// above the control (`label_rows`); never over the control.
    pub(super) fn draw_advanced_tag(&self, p: &mut Painter, pal: &Palette, i: usize) {
        let row = &self.rows[i];
        let Some(rect) = self.row_rect_of(i) else { return };
        let left = rect.x + if catalog::dependency(&row.key).is_some() { mdshared_ui::settings::INLINE_CHILD_INDENT } else { mdshared_ui::settings::INLINE_ROW_PAD_X };
        let above = self.wrapped_for_row(row).map_or(0, |layout| layout.label_rows);
        let width = advanced_tag_width(p);
        let card = card_fill(pal);
        if above > 0 {
            // its own line under the label (and a long choice's text), in the label's rows
            let Some((x, top, h)) = self.stacked_text(p, i - above) else { return };
            registry::paint_advanced_tag(p, pal, x, top + h - rd::TAG_H / 2.0, card);
            return;
        }
        let pad = mdshared_ui::settings::INLINE_ROW_PAD_X;
        let inline_help = !self.is_wrapped_help(row) && (!row.desc.is_empty() || self.scope_notes.contains_key(&row.key));
        let x = left + p.measure(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, &row.label).ceil() + rd::TAG_GAP;
        let y = rect.cy() - if inline_help { 7.5 } else { 0.0 };
        let right = match self.form_index(i).map(|fi| self.form.control_rect(fi)).filter(|c| c.w > 0.0) {
            Some(c) => c.x - rd::TAG_GAP,
            // a read-only value: before its text
            None if row.kind == "value" && !row.text.is_empty() => {
                let value = p.measure(Face::Ui, 13.0, &row.text).ceil().min((rect.w - 80.0).max(0.0));
                rect.right() - pad - value - rd::TAG_GAP
            }
            None => rect.right() - pad,
        };
        if x + width > right { return; }
        registry::paint_advanced_tag(p, pal, x, y, card);
    }

    /// Where the text of the label standing above its control at row `i` (a `wrapped-label`,
    /// `wrapped-above` or `wrapped-memory` row, the first of its block) is painted: its left
    /// edge, its top and its height (with a long choice or a help line under it and an
    /// Advanced tag's line). It ends [`STACK_BOTTOM`] over the end of its rows, next to its control.
    fn stacked_text(&self, p: &mut Painter, i: usize) -> Option<(f32, f32, f32)> {
        let row = self.rows.get(i)?;
        let count = row.index.max(1) as usize;
        let block = self.row_rect_of(i)?;
        let owner = self.rows.get(i + count);
        let pad = mdshared_ui::settings::INLINE_ROW_PAD_X;
        let left = if owner.is_some_and(|r| catalog::dependency(&r.key).is_some()) { mdshared_ui::settings::INLINE_CHILD_INDENT } else { pad };
        let x = block.x + left;
        let w = (block.right() - pad - x).max(1.0);
        let wrap = mdshared_ui::gfx::Wrap::Anywhere;
        let mut h = p.paragraph_height_wrapped(rd::LABEL_FACE, rd::LABEL_SIZE, w, &row.label, wrap);
        if !row.desc.is_empty() {
            let size = if row.kind == "wrapped-label" { 13.0 } else { 12.0 };
            h += 3.0 + p.paragraph_height_wrapped(Face::Ui, size, w, &row.desc, wrap);
        }
        let tag = owner.map_or(0.0, |r| self.stacked_tag_room(r));
        // the end of its rows: where its control's row starts
        let top = match self.row_rect_of(i + count) {
            Some(owner) => (owner.y - STACK_BOTTOM - h - tag).max(block.y + 1.0),
            None => block.y + STACK_TOP,
        };
        Some((x, top, h + tag))
    }

    /// Draws a page's overlay on the form (heading icons, Advanced tags, accents): `draw` runs once
    /// for each part of `body` that an open popup leaves uncovered, clipped to it, so the overlay
    /// keeps its place while a drop-down or menu is open. With no popup it runs once, for `body`.
    pub(super) fn draw_clear_of_popup(&self, p: &mut Painter, body: Rect, mut draw: impl FnMut(&mut Painter, Rect)) {
        for band in self.popup_bands(p, body) {
            let clip = p.clip(band);
            draw(p, band);
            p.restore(clip);
        }
    }

    /// [`draw_clear_of_popup`](Self::draw_clear_of_popup) for a painter that records where it
    /// put its parts (hits, cards): it must clear its record when it starts, so a call for each
    /// uncovered band leaves one record of each part, as one call would.
    fn draw_clear_of_popup_mut(&mut self, p: &mut Painter, body: Rect, mut draw: impl FnMut(&mut Self, &mut Painter, Rect)) {
        for band in self.popup_bands(p, body) {
            let clip = p.clip(band);
            draw(self, p, band);
            p.restore(clip);
        }
    }

    /// The parts of `body` an open popup leaves uncovered: `body` itself with none open,
    /// nothing when where it is is unknown.
    fn popup_bands(&self, p: &mut Painter, body: Rect) -> Vec<Rect> {
        let bands = match self.popup_cover(p, body) {
            None => vec![body],
            Some(cover) => {
                let left = cover.x.clamp(body.x, body.right());
                let right = cover.right().clamp(body.x, body.right());
                let top = cover.y.clamp(body.y, body.bottom());
                let bottom = cover.bottom().clamp(body.y, body.bottom());
                vec![
                    Rect::new(body.x, body.y, body.w, top - body.y),
                    Rect::new(body.x, bottom, body.w, body.bottom() - bottom),
                    Rect::new(body.x, top, left - body.x, bottom - top),
                    Rect::new(right, top, body.right() - right, bottom - top),
                ]
            }
        };
        bands.into_iter().filter(|band| band.w > 0.0 && band.h > 0.0).collect()
    }

    /// What the open popup may cover, for [`draw_clear_of_popup`](Self::draw_clear_of_popup):
    /// a drop-down's list exactly; an overflow menu, whose items only the toolkit knows, as the
    /// widest menu right-aligned at its button over the body's height; anything else, all of
    /// `body`. `None` when no popup is open.
    pub(super) fn popup_cover(&self, p: &mut Painter, body: Rect) -> Option<Rect> {
        if !self.dropdown_open() { return None; }
        if let Some(rect) = self.choice_popup_rect(p, body) { return Some(rect.inset(-p.px())); }
        if let Some(rect) = self.model_list_rect(p, body) { return Some(rect.inset(-p.px())); }
        let more = self.form.focus_slot().filter(|(_, slot)| *slot == Slot::More)
            .and_then(|(id, _)| self.form_row_index(id))
            .and_then(|i| self.form_index(i).map(|fi| (i, self.form.slot_rect(fi, Slot::More))))
            .filter(|(_, anchor)| anchor.w > 0.0);
        Some(match more {
            // the menu as the toolkit places it (`Form::open_more_menu`): its items under the
            // button, right-aligned, kept in the body
            Some((i, anchor)) if let Some(rect) = self.more_menu_rect(p, &self.rows[i], anchor, body) => rect.inset(-p.px()),
            Some((_, anchor)) => {
                let x = (anchor.right() - POPUP_MENU_MAX_W).max(body.x);
                Rect::new(x, body.y, anchor.right() + 2.0 - x, body.h)
            }
            None => body,
        })
    }

    /// Where row `row`'s "⋯" menu opens from `anchor`, from the items its controls were given
    /// (`decorate`); None when the page did not give it a menu of its own.
    fn more_menu_rect(&self, p: &mut Painter, row: &SettingRow, anchor: Rect, body: Rect) -> Option<Rect> {
        fn place<T: Clone>(p: &mut Painter, items: Vec<MarkedItem<T>>, anchor: Rect, body: Rect) -> Option<Rect> {
            if items.is_empty() { return None; }
            let mut menu = Menu::new_marked(items, anchor.right(), anchor.bottom() + 4.0, true);
            menu.place_in(p, body);
            Some(menu.rect())
        }
        let has = |f: &str| row.options.iter().any(|x| x == f);
        match row.kind.as_str() {
            "account-card" => place(p, account::card_items(row), anchor, body),
            "identity" if has(crate::server_settings::IDENT_MORE) => place(p, identity_items(&row.options), anchor, body),
            "contacts-item" => place(p, contacts::more_items(row), anchor, body),
            "folder-card" | "tag-card" => place(p, folders::more_items(row), anchor, body),
            _ => place(p, composing::more_items(row)?, anchor, body),
        }
    }

    /// The editable model field's list: the same suggestions the form was given (`decorate`),
    /// opened under the field and placed in the body as the toolkit does.
    /// The whole list: a filtered one is shorter and lies inside it.
    fn model_list_rect(&self, p: &mut Painter, body: Rect) -> Option<Rect> {
        let id = self.form.focus_id().filter(|id| id & AI_MODEL != 0)?;
        let row_idx = self.form_row_index(id)?;
        let fi = self.form_index(row_idx)?;
        let field = self.form.control_rect(fi);
        let items = self.ai_model_items(&self.rows[row_idx].key);
        if items.is_empty() { return None; }
        // Cap the measurement sample so 500+ model lists don't re-shape every entry on each frame:
        // 50 items already fills the body height, and keeping the widest preserves width.
        let mut sample: Vec<&(String, String)> = items.iter().take(50).collect();
        if items.len() > 50 {
            if let Some(widest) = items[50..].iter().max_by_key(|(t, d)| t.len() + d.len()) {
                sample.push(widest);
            }
        }
        let mut combo = mdshared_ui::combo::ComboBox::default()
            .with_details(sample.into_iter().map(|(title, detail)| (title.as_str(), detail.as_str())))
            .with_check(true);
        if let Some(FormValue::Text(text)) = self.form.value(id) { combo.field_mut().set_text(&text); }
        combo.open(field);
        let menu = combo.menu_mut()?;
        menu.place_in(p, body);
        Some(menu.rect())
    }

    /// Match the toolkit's choice and reported-menu placement using the same menu layout.
    fn choice_popup_rect(&self, p: &mut Painter, body: Rect) -> Option<Rect> {
        let i = self.form_row_index(self.form.focus_id()?)?;
        let fi = self.form_index(i)?;
        let row = &self.rows[i];
        let mut menu = if self.wrapped_for_row(row).is_some_and(|layout| layout.wrap_choice) {
            let anchor = self.form.slot_rect(fi, Slot::More);
            let items = row.options.iter().enumerate().map(|(i, label)| Item::new(i, label)).collect();
            Menu::new(items, anchor.x, anchor.bottom() + 4.0, false).around(anchor).min_width(anchor.w)
        } else if let Row::Choice { options, value, .. } = self.form.rows().get(fi)? {
            let anchor = self.form.control_rect(fi);
            let items = options.iter().enumerate().map(|(i, label)| Item::new(i, label).checked(i == *value)).collect();
            Menu::new(items, anchor.right(), anchor.bottom() + 4.0, true)
        } else {
            return None;
        };
        menu.place_in(p, body);
        Some(menu.rect())
    }

    fn draw_wrapped_settings(&self, p: &mut Painter, pal: &Palette, body: Rect, in_card: bool) {
        let popup_open = in_card && self.dropdown_open();
        let known = popup_open.then(|| self.popup_cover(p, body)).flatten().filter(|cover| *cover != body);
        if known.is_some() {
            // The form has already painted the popup. Draw the underlying copy in the exposed
            // bands (the overlays' own: `popup_bands`), keeping each paragraph's original
            // position and line breaks.
            for band in self.popup_bands(p, body) {
                self.draw_wrapped_rows(p, pal, band, in_card, false);
            }
        } else {
            self.draw_wrapped_rows(p, pal, body, in_card, popup_open);
        }
    }

    fn draw_wrapped_rows(&self, p: &mut Painter, pal: &Palette, body: Rect, in_card: bool, unknown_popup: bool) {
        let clip = p.clip(body);
        let fill = card_fill(pal);
        let popup_anchor = unknown_popup.then(|| {
            let row_idx = self.form.focus_id().and_then(|id| self.form_row_index(id))?;
            let fi = self.form_index(row_idx)?;
            let ctrl = self.form.control_rect(fi);
            let options = self.rows.get(row_idx).map_or(4, |r| r.options.len().max(1));
            let menu_h = options as f32 * 30.0 + 16.0;
            (ctrl.w > 0.0 && ctrl.h > 0.0).then_some((ctrl, menu_h))
        }).flatten();
        for (i, row) in self.rows.iter().enumerate() {
            let note_rows = if in_card && is_plain_note(row) {
                self.wrapped_for_row(row).map_or(0, |layout| layout.label_rows)
            } else { 0 };
            // a label above its control is that control's: dim while the control is unavailable,
            // as the form dims a label beside it
            let label_ink = if self.stacked_label_owner(i).is_some_and(|owner| self.disabled.contains(&owner.key)) { pal.faint } else { pal.text };
            let (size, ink) = match row.kind.as_str() {
                "wrapped-label" | "wrapped-memory" | "wrapped-above" => (13.0, label_ink),
                "value" if note_rows > 0 => (13.0, pal.muted),
                "wrapped-help" if in_card => (FORM_HELP_SIZE, pal.muted),
                "wrapped-help" => (12.0, pal.muted),
                _ => continue,
            };
            if note_rows == 0 && is_card_wrapped(row) != in_card { continue; }
            // a narrow calendar card's row for its buttons is the card's (`draw_calendar`)
            if row.kind == "wrapped-help" && i > 0 && self.rows[i - 1].kind == "calendar-card" { continue; }
            // an account card paints its own wrapped caption (`account::draw_rows`)
            if row.kind == "wrapped-help" && i > 0 && self.rows[i - 1].kind == "account-card" { continue; }
            let Some(rect) = self.row_rect_of(i) else { continue; };
            let count = if note_rows > 0 { note_rows } else { row.index.max(1) as usize };
            let last = self.row_rect_of(i + count - 1).unwrap_or(rect);
            let section_desc = row.kind == "wrapped-help" && i > 0 && self.rows[i - 1].kind == "section";
            let top_y = if section_desc {
                // under the heading's title, on more lines when it wraps (`registry::heading_layout`)
                let heading = &self.rows[i - 1];
                self.row_rect_of(i - 1).map_or(rect.y, |h| {
                    let title = registry::heading_layout(p, &heading.label, registry::heading_width(heading, h.w), (self.spec().advanced)(heading)).0;
                    h.y + 21.0 + title - rd::HEADING_LINE
                })
            }
                else { rect.y };
            if last.bottom() <= body.y || top_y >= body.bottom() { continue; }
            let mut row_clip = None;
            if let Some((anchor, menu_h)) = popup_anchor {
                let opens_below = body.bottom() - anchor.bottom() >= menu_h + 4.0
                    || body.bottom() - anchor.bottom() >= anchor.y - body.y;
                if opens_below {
                    if last.bottom() > anchor.bottom() + 2.0 { continue; }
                } else if rect.y < anchor.y - 2.0 {
                    // The dropdown opens above the control at `anchor.x`: keep text strictly
                    // outside the popup's span painted.
                    let popup_top = (anchor.y - 4.0 - menu_h).max(body.y);
                    if last.bottom() > popup_top {
                        let avail_w = (anchor.x - 4.0 - rect.x).max(0.0);
                        if avail_w <= 14.0 { continue; }
                        row_clip = Some(p.clip(Rect::new(rect.x, rect.y, avail_w, last.bottom() - rect.y)));
                    }
                }
            } else if unknown_popup {
                continue;
            }
            let wrap = mdshared_ui::gfx::Wrap::Anywhere;
            if in_card {
                // Keep the wrapped text visually attached to its paired control row inside the card.
                if row.kind == "wrapped-help" {
                    p.fill(Rect::new(rect.x, rect.y - 1.0, rect.w, 2.0), fill);
                } else if note_rows == 0 {
                    p.fill(Rect::new(last.x, last.bottom() - 1.0, last.w, 2.0), fill);
                }
                for extra in 1..count {
                    if let Some(sub) = self.row_rect_of(i + extra) {
                        p.fill(Rect::new(sub.x, sub.y - 1.0, sub.w, 2.0), fill);
                    }
                }
            }
            let pad = mdshared_ui::settings::INLINE_ROW_PAD_X;
            let (x, y, width) = if section_desc {
                (rect.x, top_y, rect.w.max(1.0))
            } else if in_card && row.kind == "wrapped-help" {
                let left = if i > 0 && catalog::dependency(&self.rows[i - 1].key).is_some() {
                    mdshared_ui::settings::INLINE_CHILD_INDENT
                } else { pad };
                (rect.x + left, rect.y + WRAPPED_HELP_TOP, (rect.w - left - pad).max(1.0))
            } else if in_card && note_rows == 0 {
                // a label above its control ends 8 px above it (`stacked_text`), indented as a
                // dependent control's row is
                let (x, top, _) = self.stacked_text(p, i).unwrap_or((rect.x + pad, rect.y + STACK_TOP, 0.0));
                (x, top, (rect.right() - pad - x).max(1.0))
            } else if in_card {
                (rect.x + pad, rect.y + STACK_TOP, (rect.w - 2.0 * pad).max(1.0))
            } else {
                (rect.x + 10.0, rect.y + 3.0, (rect.w - 20.0).max(1.0))
            };
            if row.kind == "wrapped-help" && i > 0 && self.rows[i - 1].key == vacation::FORWARD_TO {
                let data = &self.rows[i - 1];
                let note = self.vacation_forward_help(data);
                let ink = if note == vacation::INVALID_FORWARD { super::tokens::danger_ink(pal) } else { ink };
                p.paragraph_wrapped(Face::Ui, size, x, y, width, &self.wrapped_help(data), ink, wrap);
            } else {
                // a label standing above its control in the rows' label face; a note in the text face
                let face = if matches!(row.kind.as_str(), "wrapped-label" | "wrapped-memory" | "wrapped-above") { rd::LABEL_FACE } else { Face::Ui };
                let size = if face == rd::LABEL_FACE { rd::LABEL_SIZE } else { size };
                p.paragraph_wrapped(face, size, x, y, width, &row.label, ink, wrap);
            }
            if !row.desc.is_empty() {
                let label_face = if matches!(row.kind.as_str(), "wrapped-label" | "wrapped-memory" | "wrapped-above") { rd::LABEL_FACE } else { Face::Ui };
                let height = p.paragraph_height_wrapped(label_face, if label_face == rd::LABEL_FACE { rd::LABEL_SIZE } else { size }, width, &row.label, wrap);
                let (size, ink) = if row.kind == "wrapped-label" { (13.0, label_ink) } else { (12.0, pal.muted) };
                p.paragraph_wrapped(Face::Ui, size, x, y + height + 3.0, width, &row.desc, ink, wrap);
            }
            if let Some(c) = row_clip { p.restore(c); }
        }
        p.restore(clip);
    }

    /// Draws each usage meter's bar (kit `.progress`, 220 px, 4 px high) over its row's button;
    /// a quota with no limit has its help line only.
    fn draw_meters(&self, p: &mut Painter, pal: &Palette, body: Rect) {
        let clip = p.clip(body);
        let fill = card_fill(pal);
        for (i, row) in self.rows.iter().enumerate() {
            if row.kind != "meter" { continue; }
            let Some(fi) = self.form_index(i) else { continue };
            let r = self.form.rect_of_row(fi);
            if r.bottom() < body.y || r.y > body.bottom() { continue; }
            let ctrl = self.form.control_rect(fi);
            // the empty button the toolkit drew (and its focus ring) is covered
            let cover_x = ctrl.x - 6.0;
            p.fill(Rect::new(cover_x, r.y + 3.0, (r.right() - 2.0 - cover_x).max(0.0), (r.h - 6.0).max(0.0)), fill);
            if let Some(bar) = meter_bar(r, row.index) { mdshared_ui::slider::draw_progress(p, pal, bar, row.index as f32 / 100.0); }
        }
        p.restore(clip);
    }
}

/// A QR code of `text` centred in `frame`: black modules on a white square with the four-module
/// quiet zone a scanner needs, whatever the theme. Nothing when the text does not fit a code.
fn draw_qr(p: &mut Painter, frame: Rect, text: &str) {
    let Some((n, modules)) = crate::security::qr_modules(text) else { return };
    let cells = (n + 8) as f32;
    let cell = (frame.w.min(frame.h) / cells).floor().max(1.0);
    let side = cell * cells;
    let x = (frame.x + (frame.w - side) / 2.0).round();
    let y = (frame.y + (frame.h - side) / 2.0).round();
    p.fill(Rect::new(x, y, side, side), [255, 255, 255]);
    for (i, dark) in modules.iter().enumerate() {
        if *dark { p.fill(Rect::new(x + cell * (4 + i % n) as f32, y + cell * (4 + i / n) as f32, cell, cell), [0, 0, 0]); }
    }
}

/// The bar of a usage meter in row `r` (`percent` < 0: no limit, no bar): 220 px wide at the
/// row's right, 14 px in (the identity rows' margin), 4 px high in the middle.
pub fn meter_bar(r: Rect, percent: i32) -> Option<Rect> {
    if percent < 0 { return None; }
    let w = METER_W.min((r.w - 28.0).max(0.0));
    Some(Rect::new(r.right() - 14.0 - w, (r.cy() - 2.0).round(), w, 4.0))
}

/// A usage meter's width (settings-accounts.html: `.progress` 220 px).
const METER_W: f32 = 220.0;

#[cfg(test)]
mod tests {

    #[test]
    fn assistant_memory_rows_show_the_active_accounts_note_and_delete_it() {
        use crate::assistant::memory;
        let store = memory::Store::profile();
        let account = settings::Account { email: "memory-ui-alice@example.test".into(),
            server: "https://memory-ui.example.test".into(), auth: "Test".into(), ..Default::default() };
        let key = crate::login_store::new_id();
        let other = crate::login_store::new_id();
        let note = "Use a short greeting.";
        let hidden = "Use a longer greeting.";
        store.add(&key, note).unwrap();
        store.add(&other, hidden).unwrap();
        let mut page = Page::new(true, account);
        page.login = Some(key.clone());
        assert!(page.open_id("ai"));
        assert!(!page.rows.iter().any(|r| r.kind == "memory-note"), "notes are on their own tab");
        let tab = page.row_by_key("ai", ai::TAB).unwrap();
        page.apply(tab as u32, FormValue::Choice(2));
        let row = page.rows.iter().find(|r| r.kind == "memory-note").unwrap();
        let action = row.key.clone();
        assert_eq!(row.text, note);
        assert!(!page.rows.iter().any(|r| r.text == hidden));
        page.delete_memory(&action).unwrap();
        assert!(store.notes(&key).unwrap().is_empty());
        assert_eq!(store.notes(&other).unwrap(), [hidden]);
        store.delete(&other, hidden).unwrap();
    }

    #[test]
    fn chat_history_says_when_no_chat_is_saved() {
        let key = crate::login_store::new_id();
        let mut page = Page::new(true, settings::Account::default());
        page.login = Some(key.clone());
        assert!(page.open_id("ai"));
        let tab = page.row_by_key("ai", ai::TAB).unwrap();
        page.apply(tab as u32, FormValue::Choice(2));
        let heading = page.rows.iter().position(|r| r.kind == "section" && r.label == "Chat history").expect("the heading with no chats");
        assert_eq!(page.rows.get(heading + 1).map(|r| r.label.as_str()), Some("No saved chats."));
        let chat = crate::login_store::new_id();
        crate::assistant::chat_archive::save(&key, &chat, vec![serde_json::json!({"text": "Hello there"})], || true).unwrap();
        page.load();
        assert!(page.rows.iter().any(|r| r.key == format!("chat.view.{chat}") && r.label == "Hello there"), "{:?}", page.rows);
        assert!(!page.rows.iter().any(|r| r.label == "No saved chats."));
        crate::assistant::chat_archive::remove(&key, &chat).unwrap();
    }

    use super::*;

    #[test]
    fn identity_overflow_keyboard_actions_and_confirmation() {
        use crate::server_settings::{IDENT_DELETE, IDENT_MORE, IDENT_SET_PRIMARY};
        let mut page = Page::new(false, settings::Account::default());
        page.rows = vec![SettingRow { kind: "identity".into(), key: "server.ident.edit:alias".into(),
            label: "Alias".into(), text: "Edit".into(),
            options: [IDENT_MORE, IDENT_SET_PRIMARY, IDENT_DELETE].into_iter().map(str::to_string).collect(),
            ..Default::default() }];
        page.form.set_rows(vec![form_row(0, &page.rows[0]).unwrap()]);
        page.decorate();
        let mut bmp = mdshared_text::Bitmap::new(1000, 700);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pal = super::super::metrics::Colours::new(false).pal;
        page.form.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, Rect::new(0.0, 0.0, 1000.0, 700.0), true);
        assert!(page.form.focus_row(0));
        let plain = Mods::default();
        page.form.key_with_repeat(&KeyName::Tab, plain, None, false);
        page.form.key_with_repeat(&KeyName::Tab, plain, None, false);
        assert_eq!(page.form.focus_slot(), Some((0, Slot::More)));
        assert_eq!(page.key(&KeyName::Enter, plain, None), Act::Redraw);
        assert_eq!(page.key(&KeyName::Enter, plain, None), Act::Button("server.ident.primary:alias".into()));
        assert_eq!(page.key(&KeyName::Enter, plain, None), Act::Redraw);
        page.key(&KeyName::Down, plain, None);
        // Delete is asked about once, by the shared dialog the window opens for this key: no
        // second trip through the menu
        assert_eq!(page.key(&KeyName::Enter, plain, None), Act::Button("server.ident.delete:alias".into()));
        let items = identity_items(&page.rows[0].options);
        assert_eq!(items.last(), Some(&Item::new((), "Delete\u{2026}").icon(crate::ui::icons::DELETE).enabled(true).danger()),
            "a red Delete… is the menu's last item");
        page.rows[0].options.retain(|v| v != IDENT_DELETE);
        assert_eq!(identity_action(&page.rows[0], 1), Act::None);
    }

    #[test]
    fn first_identity_click_survives_a_pending_text_change_and_form_rebuild() {
        let _scope = settings::CacheScope::new();
        let mut page = Page::new(false, settings::Account::default());
        page.srv = Some(crate::server_settings::demo_identities());
        assert!(page.open_id("addresses"));
        assert_eq!(page.tab_id(), settings::page::ACCOUNT, "the old id opens Account");
        let field = page.row_by_key(settings::page::ACCOUNT, "subAddressDelimiter").unwrap();
        let id = page.control_id(field);
        let identity = page.row_by_key(settings::page::ACCOUNT, "server.ident.edit:i2").unwrap();
        let fi = page.form_index(identity).unwrap();
        let mut bitmap = mdshared_text::Bitmap::new(1280, 1600);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pal = super::super::metrics::Colours::new(false).pal;
        page.form.draw(&mut Painter::new(&mut bitmap, &mut gfx, 1.0), &pal, Rect::new(0.0, 0.0, 1280.0, 1600.0), true);
        assert!(page.form.focus_row(id));
        let plain = Mods::default();
        page.key(&KeyName::Char('a'), Mods { ctrl: true, ..plain }, None);
        page.key(&KeyName::Char('x'), plain, Some("bad"));
        let button = page.form.slot_rect(fi, Slot::Button);
        assert!(button.w > 0.0);
        page.press(button.cx(), button.cy(), plain, 1);
        assert!(page.pending.is_some());
        assert_eq!(page.release(button.cx(), button.cy()), Act::Button("server.ident.edit:i2".into()));
        assert!(page.pending.is_none());
        // the refused delimiter is said under its field, which keeps the text (no toast)
        assert!(page.take_deferred().is_empty());
        assert!(page.field_error("subAddressDelimiter").is_some_and(|m| m.contains("delimiter")));
        let field = page.row_by_key(settings::page::ACCOUNT, "subAddressDelimiter").unwrap();
        assert_eq!(page.rows[field].text, "bad");
    }

    #[test]
    fn a_page_in_the_list_opens_on_release_over_it_only() {
        let mut page = Page::new(false, settings::Account::default());
        let other = (0..page.tabs.len()).find(|&i| i != page.tab).unwrap();
        page.nav = vec![(other, Rect::new(0.0, 0.0, 100.0, 30.0))];
        let plain = Mods::default();
        // press, drag off, release: nothing opens
        assert_eq!(page.press(5.0, 5.0, plain, 1), Act::Redraw);
        assert_ne!(page.tab, other, "a press alone opens nothing");
        assert_eq!(page.release(500.0, 500.0), Act::Redraw);
        assert_ne!(page.tab, other);
        // Escape and a lost press let go
        page.press(5.0, 5.0, plain, 1);
        assert_eq!(page.key(&KeyName::Escape, plain, None), Act::Redraw);
        page.release(5.0, 5.0);
        assert_ne!(page.tab, other);
        page.press(5.0, 5.0, plain, 1);
        assert_eq!(page.cancel_pointer(), Act::Redraw);
        page.release(5.0, 5.0);
        assert_ne!(page.tab, other);
        // press and release over it opens it
        page.press(5.0, 5.0, plain, 1);
        page.release(6.0, 6.0);
        assert_eq!(page.tab, other);
    }

    #[test]
    fn the_editors_buttons_act_on_release_over_them() {
        let mut page = Page::new(false, settings::Account::default());
        page.lines = Some(Lines { key: "k".into(), tab: page.tab_id().to_string(), label: "L".into(), desc: String::new(),
            area: TextArea::new(), script_before: None, saving: None, rect: Rect::default(), frame: Rect::default(),
            save: Rect::new(0.0, 0.0, 80.0, 30.0), cancel: Rect::new(100.0, 0.0, 80.0, 30.0), hover: None, header: Default::default(), text_viewport: None,
            original: String::new(), editable: true, login: None, ready: false });
        let plain = Mods::default();
        // Cancel: press, drag off onto Save, release: the editor stays
        page.press(110.0, 5.0, plain, 1);
        assert!(page.lines.is_some(), "a press alone closes nothing");
        assert_eq!(page.release(5.0, 5.0), Act::Redraw);
        assert!(page.lines.is_some());
        // press and release on Cancel closes it
        page.press(110.0, 5.0, plain, 1);
        page.release(112.0, 6.0);
        assert!(page.lines.is_none());
    }

    #[test]
    fn identity_overflow_pointer_escape_and_focus_after_reload() {
        let mut page = Page::new(false, settings::Account::default());
        page.srv = Some(crate::server_settings::demo_identities());
        assert!(page.open_id("addresses"));
        let i = page.rows.iter().position(|r| r.key == "server.ident.edit:i2").unwrap();
        let id = page.control_id(i);
        let fi = page.form_index(i).unwrap();
        let mut bmp = mdshared_text::Bitmap::new(1280, 1600);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pal = super::super::metrics::Colours::new(false).pal;
        let bounds = Rect::new(0.0, 0.0, 1280.0, 1600.0);
        page.form.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, bounds, true);
        let more = page.form.slot_rect(fi, Slot::More);
        assert_eq!(page.press(more.cx(), more.cy(), Mods::default(), 1), Act::Redraw);
        assert_eq!(page.release(more.cx(), more.cy()), Act::Redraw);
        assert!(page.dropdown_open());
        page.form.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, bounds, true);
        let mut menu = mdshared_ui::menu::Menu::new_marked(identity_items(&page.rows[i].options), more.right(), more.bottom() + 4.0, true);
        menu.place_in(&mut Painter::new(&mut bmp, &mut gfx, 1.0), bounds);
        let first = menu.row_rect(0);
        page.press(first.cx(), first.cy(), Mods::default(), 1);
        assert_eq!(page.release(first.cx(), first.cy()), Act::Button("server.ident.primary:i2".into()));
        assert_eq!(page.form.focus_slot(), Some((id, Slot::More)));
        page.load();
        assert_eq!(page.form.focus_slot(), Some((id, Slot::More)));
        page.form.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, bounds, true);
        assert_eq!(page.open_identity_menu(i), Act::Redraw);
        assert_eq!(page.key(&KeyName::Escape, Mods::default(), None), Act::Redraw);
        assert!(!page.dropdown_open());
        assert_eq!(page.form.focus_slot(), Some((id, Slot::More)));
        assert_eq!(page.open_identity_menu(i), Act::Redraw);
        assert!(page.dismiss_popup());
        assert!(!page.dropdown_open());
    }

    fn tab(id: &str) -> SettingTab { SettingTab { id: id.into(), label: id.into(), ..Default::default() } }

    fn claude_model_page() -> (Page, u32) {
        let mut page = Page::new(true, settings::Account::default());
        page.ai_form = Some(crate::assistant::config::Settings::from(crate::assistant::config::Slots {
            claude_model: "claude-sonnet-5-5".into(), default_provider: crate::assistant::config::Kind::Claude, ..Default::default()
        }));
        assert!(page.open_id("ai"));
        let model_id = page.form_id(page.row_by_key("ai", "ai.c.claude.claudeModel").unwrap()).unwrap();
        assert!(page.form.focus_row(model_id));

        let mut bitmap = mdshared_text::Bitmap::new(1280, 800);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let pal = super::super::metrics::Colours::new(false).pal;
        page.form.draw(&mut painter, &pal, Rect::new(0.0, 0.0, 1280.0, 800.0), true);
        (page, model_id)
    }

    /// Round 2, item 7 (code M5): the model field's list has the place the toolkit gives it,
    /// so the page's overlays are drawn around it like around any drop-down (before, its place
    /// was unknown and overlays around it were left out or estimated from the row's choices).
    #[test]
    fn the_model_list_has_its_real_place_for_the_overlays() {
        let (mut page, model_id) = claude_model_page();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pal = super::super::metrics::Colours::new(false).pal;
        let mut bmp = mdshared_text::Bitmap::new(1280, 800);
        let area = Rect::new(0.0, 0.0, 1280.0, 800.0);
        page.draw_page(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, area, &Metrics::DEFAULT, false, &mut Animator::new());
        let fi = page.form_index(page.form_row_index(model_id).unwrap()).unwrap();
        let field = page.form.control_rect(fi);
        // the arrow at the field's right opens the whole list
        page.press(field.right() - 8.0, field.cy(), Mods::default(), 1);
        page.release(field.right() - 8.0, field.cy());
        assert!(page.form.combo_open(model_id), "the list is open");
        page.draw_page(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, area, &Metrics::DEFAULT, false, &mut Animator::new());
        let body = page.form.body_rect();
        let cover = page.popup_cover(&mut Painter::new(&mut mdshared_text::Bitmap::new(1, 1), &mut gfx, 1.0), body).unwrap();
        assert_ne!(cover, body, "the list's place is known");
        // (a list wider than the field is moved left to stay in the body, as the toolkit does)
        assert!(cover.w < body.w && cover.x < field.right() && cover.right() > field.x
            && cover.x >= body.x - 2.0 && cover.right() <= body.right() + 2.0, "at the field, in the body: {cover:?} {field:?}");
        let models = crate::assistant::config::CLAUDE_MODELS.len() as f32;
        assert!(cover.h >= models * 20.0, "every model has its line ({cover:?})");
        assert!(cover.y >= field.bottom() - 1.0 || cover.bottom() <= field.y + 1.0, "beside the field, not over it");
    }

    #[test]
    fn held_escape_closes_the_model_list_without_discarding_the_edit() {
        let (mut page, model_id) = claude_model_page();
        let plain = Mods::default();
        let ctrl = Mods { ctrl: true, ..plain };
        page.key(&KeyName::Char('a'), ctrl, None);
        page.key(&KeyName::Char('s'), plain, Some("sonnet"));
        page.key(&KeyName::Down, plain, None);
        assert!(page.form.combo_open(model_id));
        assert_eq!(page.key_with_repeat(&KeyName::Escape, plain, None, false), Act::Redraw);
        assert!(!page.form.combo_open(model_id));
        assert_eq!(page.key_with_repeat(&KeyName::Escape, plain, None, true), Act::None);
        assert_eq!(page.pending.as_ref().unwrap().text, "sonnet");
        assert_eq!(page.key_with_repeat(&KeyName::Escape, plain, None, false), Act::Redraw);
        assert!(page.pending.is_none());
    }

    #[test]
    fn shown_api_key_stays_secret_and_its_button_checks_the_draft() {
        use crate::assistant::{fake::{FakeServer, Reply}, sse::Cancel};
        use mdshared_ui::textarea::MenuAction;

        let secret = "synthetic-provider-credential";
        let server = FakeServer::start(vec![Reply::json(401,
            r#"{"error":{"message":"synthetic-provider-credential denied"}}"#)]);
        let config = crate::assistant::config::Settings::from(crate::assistant::config::Slots {
            openai_base_url: server.base.clone(), openai_model: "draft-model".into(), ..Default::default()
        });
        let mut page = Page::new(true, settings::Account::default());
        page.ai_form = Some(config);
        assert!(page.open_id("ai"));
        let (key, test) = ("ai.c.openai.key", "ai.test.openai");
        let index = page.row_by_key("ai", key).unwrap();
        let id = page.control_id(index);
        let fi = page.form_index(index).unwrap();
        let mut bitmap = mdshared_text::Bitmap::new(1280, 800);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let pal = super::super::metrics::Colours::new(false).pal;
        page.form.draw(&mut painter, &pal, Rect::new(0.0, 0.0, 1280.0, 800.0), true);
        assert!(matches!(page.form.rows()[fi], Row::Text { secret: true, .. }));
        let show = page.form.slot_rect(fi, Slot::ShowSecret);
        assert!(show.w > 0.0);
        page.press(show.cx(), show.cy(), Mods::default(), 1);
        page.release(show.cx(), show.cy());
        assert!(page.form.is_secret_shown(id));
        assert!(page.form.focus_row(id));
        page.key(&KeyName::Char('a'), Mods { ctrl: true, ..Default::default() }, None);
        page.key(&KeyName::Char('x'), Mods::default(), Some(secret));
        assert!(page.pending.is_some());
        let menu = page.edit_menu(None).unwrap();
        assert!(!menu.iter().any(|item| item.enabled && matches!(item.id, MenuAction::Cut | MenuAction::Copy | MenuAction::Undo)));
        let button = page.form.slot_rect(fi, Slot::Button);
        assert!(button.w > 0.0);
        page.press(button.cx(), button.cy(), Mods::default(), 1);
        assert_eq!(page.release(button.cx(), button.cy()), Act::Button(test.into()));
        let (message, ok) = ai::Check::of(test).unwrap().run(page.ai_form.as_mut().unwrap(), &Cancel::new(), &mut |_| {}, None);
        page.set_ai_feedback(test.into(), &message, Some(ok));
        assert_eq!(page.ai_feedback.get(test), Some(&("401: ••• denied".into(), Some(false))));
        assert_eq!(server.requests().len(), 1);
        page.load();
        assert!(page.form.is_secret_shown(id));
        page.hide_ai_keys();
        assert!(!page.form.is_secret_shown(id));
    }

    #[test]
    fn multiline_editors_leave_held_escape_to_the_settings_guard() {
        use mdshared_ui::host::{Event, KeyPress};
        let mut page = Page::new(true, settings::Account::default());
        let mut gfx = crate::ui::settings_page::test_gfx();
        let area = Area::new(Rect::new(0.0, 0.0, 300.0, 200.0), Face::Ui, 13.0, 1.0);
        let mods = Mods::default();
        let escape = Event::Key(KeyPress { name: Some(KeyName::Escape), mods, text: None, repeat: true });
        for key in ["ai.instructions", "ai.prompts", "server.sieve.text"] {
            page.set_form_rows(vec![SettingRow { key: key.into(), kind: "textarea".into(), text: "Draft".into(), ..Default::default() }]);
            assert_eq!(page.open_lines(0), Act::Redraw);
            let lines = page.lines.as_mut().unwrap();
            let (outcome, _) = lines.area.route(&mut gfx, area, true, mods, std::time::Instant::now(), &escape);
            assert_eq!(outcome, mdshared_ui::textarea::Outcome::Unused);
            assert_eq!(page.key_with_repeat(&KeyName::Escape, mods, None, true), Act::None);
            assert_eq!(page.lines.as_ref().unwrap().area.text(), "Draft");
            assert_eq!(page.key_with_repeat(&KeyName::Escape, mods, None, false), Act::Redraw);
            assert!(page.lines.is_none());
        }
    }

    #[test]
    fn key_feedback_preserves_the_reentry_warning_and_expires_only_results() {
        use mdshared_ui::menu::ChipTone;
        let mut page = Page::new(true, settings::Account::default());
        page.ai_form = Some(crate::assistant::config::Settings::load_from(
            &json!({"assistant": {"openaiBaseUrl": "https://example.test/v1"}}),
            &|name| (name == "ai-openai-key").then(|| "synthetic-legacy-key".into()),
        ));
        assert!(page.open_id("ai"));
        let row = page.rows[page.row_by_key("ai", "ai.c.openai.key").unwrap()].clone();
        assert!(row.desc.starts_with(ai::KEY_REENTRY));
        let test = "ai.test.openai";
        page.set_ai_feedback(test.into(), "Testing…", None);
        assert!(!page.expire_ai_feedback(test));
        page.set_ai_feedback(test.into(), "synthetic-legacy-key denied", Some(false));
        assert_eq!(page.row_status(&row), Some((format!("{} ••• denied", ai::KEY_REENTRY), ChipTone::Error)));
        assert!(page.expire_ai_feedback(test));
        assert_eq!(page.row_status(&row), None);
        assert!(page.rows[page.row_by_key("ai", "ai.c.openai.key").unwrap()].desc.starts_with(ai::KEY_REENTRY));
    }

    #[test]
    fn search_consumes_held_escape_even_after_it_exits() {
        let mut page = Page::new(false, settings::Account::default());
        page.find_focus = true;
        assert!(page.search_owns_key_repeat(&KeyName::Escape, true));
        assert!(!page.search_owns_key_repeat(&KeyName::Escape, false));
        assert!(page.search_owns_key_repeat(&KeyName::Escape, true));
        page.find_focus = false;
        assert!(page.search_owns_key_repeat(&KeyName::Escape, true));
        assert!(!page.search_owns_key_repeat(&KeyName::Tab, false));
        assert!(!page.search_owns_key_repeat(&KeyName::Escape, true));
    }

    #[test]
    fn ctrl_s_closes_suggestions_and_saves_the_text_shown_in_the_model_field() {
        let (mut page, model_id) = claude_model_page();
        let plain = Mods::default();
        let ctrl = Mods { ctrl: true, ..plain };
        page.key(&KeyName::Char('a'), ctrl, None);
        page.key(&KeyName::Char('s'), plain, Some("sonnet"));
        assert!(page.form.combo_open(model_id));
        page.key(&KeyName::Down, plain, None);
        assert_eq!(page.key(&KeyName::Char('s'), ctrl, None), Act::Button(ai::SAVE.into()));
        assert!(!page.form.combo_open(model_id));
        assert!(page.pending.is_none());
        assert_eq!(page.ai_form.as_ref().unwrap().conn("claude").unwrap().model, "sonnet");
    }

    #[test]
    fn the_claude_model_combo_applies_ids_and_custom_text() {
        let (mut page, model_id) = claude_model_page();
        let mods = Mods::default();
        page.key(&KeyName::Down, mods, None);
        assert!(page.form.combo_open(model_id));
        page.key(&KeyName::Down, mods, None);
        page.key(&KeyName::Enter, mods, None);
        page.flush();
        assert_eq!(page.ai_form.as_ref().unwrap().conn("claude").unwrap().model, "claude-haiku-5-5");

        page.key(&KeyName::Char('a'), Mods { ctrl: true, ..mods }, None);
        page.key(&KeyName::Char('c'), mods, Some("custom-model"));
        page.key(&KeyName::Tab, mods, None);
        assert_eq!(page.ai_form.as_ref().unwrap().conn("claude").unwrap().model, "custom-model");
    }

    #[test]
    fn model_combo_works_for_all_kinds_and_stays_fast_with_500_models() {
        use crate::assistant::anthropic::ModelInfo;
        use crate::assistant::config::{Kind, Settings};
        let mut form = Settings::default();
        form.add_named("openai", Kind::OpenAi, "openrouter");
        let models: Vec<ModelInfo> = (0..500).map(|i| ModelInfo {
            id: format!("openrouter/model-{i:03}"),
            name: format!("Provider Model {i:03}"),
        }).collect();
        let o = form.conn_mut("openai").unwrap();
        o.model = "openrouter/model-000".into();
        o.model_list = models;
        form.add_named("anthropic", Kind::Anthropic, "");
        let mut page = Page::new(true, settings::Account::default());
        page.ai_form = Some(form);
        assert!(page.open_id("ai"));
        let model_row = page.row_by_key("ai", "ai.c.openai.model").unwrap();
        let model_id = page.form_id(model_row).unwrap();
        assert!(page.form.focus_row(model_id));
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pal = super::super::metrics::Colours::new(false).pal;
        let area = Rect::new(0.0, 0.0, 1280.0, 800.0);
        let mut bmp = mdshared_text::Bitmap::new(1280, 800);
        let mut anim = Animator::new();
        let started = std::time::Instant::now();
        page.draw_page(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, area, &Metrics::DEFAULT, false, &mut anim);
        let mods = Mods::default();
        page.key(&KeyName::Down, mods, None);
        assert!(page.form.combo_open(model_id), "OpenAI model combo opens with 500 models");
        page.draw_page(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, area, &Metrics::DEFAULT, false, &mut anim);
        let body = page.form.body_rect();
        let cover = page.popup_cover(&mut Painter::new(&mut mdshared_text::Bitmap::new(1, 1), &mut gfx, 1.0), body).unwrap();
        // Scrolling works while the 500-model combo is open
        assert!(page.wheel(cover.cx(), cover.cy(), 120.0));
        // Typing narrows the 500 models and picks the matching id
        page.key(&KeyName::Char('a'), Mods { ctrl: true, ..mods }, None);
        page.key(&KeyName::Char('4'), mods, Some("model-499"));
        assert!(page.form.combo_open(model_id));
        page.key(&KeyName::Down, mods, None);
        page.key(&KeyName::Enter, mods, None);
        page.flush();
        assert_eq!(page.ai_form.as_ref().unwrap().conn("openai").unwrap().model, "openrouter/model-499");
        // Unknown model typed by hand stays allowed
        page.key(&KeyName::Char('a'), Mods { ctrl: true, ..mods }, None);
        page.key(&KeyName::Char('u'), mods, Some("my-custom-unlisted-model"));
        page.key(&KeyName::Enter, mods, None);
        assert_eq!(page.ai_form.as_ref().unwrap().conn("openai").unwrap().model, "my-custom-unlisted-model");
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "500-model combo took {:?}", started.elapsed());
        // Anthropic model row is also a combo
        assert!(page.ai_connection_button("ai.select.anthropic"));
        let ant_id = page.form_id(page.row_by_key("ai", "ai.c.anthropic.model").unwrap()).unwrap();
        assert!(page.form.focus_row(ant_id));
        page.draw_page(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, area, &Metrics::DEFAULT, false, &mut anim);
        page.key(&KeyName::Down, mods, None);
        assert!(page.form.combo_open(ant_id));
    }

    #[test]
    fn openai_add_model_combo_adds_checkbox_and_unticking_removes_it() {
        use crate::assistant::anthropic::ModelInfo;
        use crate::assistant::config::{Kind, Settings};
        let mut form = Settings::default();
        form.add_named("openai", Kind::OpenAi, "openrouter");
        let o = form.conn_mut("openai").unwrap();
        o.model = "openai/gpt-4o-mini".into();
        o.model_list = vec![
            ModelInfo { id: "openai/gpt-4o-mini".into(), name: "GPT-4o mini".into() },
            ModelInfo { id: "openai/o3-mini".into(), name: "o3 mini".into() },
        ];
        let mut page = Page::new(true, settings::Account::default());
        page.ai_form = Some(form);
        assert!(page.open_id("ai"));
        let add_id = page.form_id(page.row_by_key("ai", "ai.c.openai.addModel").unwrap()).unwrap();
        assert!(page.form.focus_row(add_id));
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pal = super::super::metrics::Colours::new(false).pal;
        let mut bmp = mdshared_text::Bitmap::new(1280, 900);
        page.form.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, Rect::new(0.0, 0.0, 1280.0, 900.0), true);
        let mods = Mods::default();
        // Pick from combo via keyboard: immediately adds checkbox row and clears the input
        page.key(&KeyName::Char('o'), mods, Some("o3-mini"));
        assert!(page.form.combo_open(add_id));
        page.key(&KeyName::Down, mods, None);
        page.key(&KeyName::Enter, mods, None);
        assert_eq!(page.ai_form.as_ref().unwrap().conn("openai").unwrap().menu_models, ["openai/o3-mini"]);
        let row_idx = page.row_by_key("ai", "ai.show-model.openai:openai/o3-mini").expect("added checkbox row");
        assert!(page.rows[row_idx].on);
        assert_eq!(page.rows[page.row_by_key("ai", "ai.c.openai.addModel").unwrap()].text, "");
        // Unticking removes it
        page.apply(page.control_id(row_idx), FormValue::Bool(false));
        assert!(page.ai_form.as_ref().unwrap().conn("openai").unwrap().menu_models.is_empty());
        assert!(page.row_by_key("ai", "ai.show-model.openai:openai/o3-mini").is_none());
    }

    #[test]
    fn the_keystore_pages_need_the_keystore() {
        let all = vec![tab("general"), tab("ai"), tab("desktop")];
        let ids = |v: Vec<SettingTab>| v.into_iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids(shown_tabs(all.clone(), false)), ["general", "desktop"]);
        assert_eq!(ids(shown_tabs(all, true)), ["general", "ai", "desktop"]);
        assert!(needs_store("ai.key") && needs_store("admin.key"));
        assert!(!needs_store("desktop.closeToTray") && !needs_store(crate::notify::PREVIEW_KEY));
        assert!(needs_system("desktop.startAtLogin") && !needs_system("desktop.closeToTray"));
    }

    #[test]
    fn unused_keys_go_back_and_escape_cancels_a_typed_text() {
        let acc = settings::Account::default();
        let mut p = Page::new(false, acc);
        assert!(p.open_id(settings::page::SECURITY));
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        // the first row is a choice: Ctrl+Z is the window's
        assert_eq!(p.key(&KeyName::Char('z'), ctrl, None), Act::Unused);
        p.set_form_rows(vec![SettingRow { kind: "text".into(), key: "senderExample".into(), label: "Sender example".into(), ..Default::default() }]);
        let i = p.rows.iter().position(|r| r.key == "senderExample").expect("the text row");
        // the control's id is its setting's (`Page::control_id`), not its place
        let id = p.control_id(i);
        assert!(p.form.focus_row(id));
        p.pending = Some(Typed { id, key: "senderExample".into(), tab: settings::page::SECURITY.into(), text: "typed".into() });
        assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::Redraw);
        assert!(p.pending.is_none());
        assert_eq!(p.rows[i].text, "");
    }

    /// One pane wide the page list fills the view, a page shows under a Back button, and Back
    /// returns to the list (the page's rows answer no pointer while the list shows).
    #[test]
    fn one_pane_wide_the_list_and_a_page_take_turns() {
        let mut p = Page::new(false, settings::Account::default());
        p.single = true;
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut anim = Animator::new();
        let area = Rect::new(0.0, 0.0, 472.0, 440.0);
        let mut paint = |p: &mut Page| {
            let mut bmp = mdshared_text::Bitmap::new(520, 480);
            let mut pt = Painter::new(&mut bmp, &mut gfx, 1.0);
            p.draw(&mut pt, &mdshared_ui::theme::LIGHT, area, &crate::ui::metrics::Metrics::DEFAULT, true, &mut anim);
        };
        paint(&mut p);
        let privacy = p.tabs.iter().position(|t| t.id == settings::page::SECURITY).unwrap();
        let nav = p.nav_rect(privacy).expect("the list shows");
        assert!(nav.w > 400.0, "the list is the view's width: {nav:?}");
        assert!(p.back.w <= 0.0 && p.form.body_rect().w <= 0.0, "no page, no Back");
        p.press(nav.cx(), nav.cy(), Mods::default(), 1);
        p.release(nav.cx(), nav.cy());
        paint(&mut p);
        assert_eq!(p.tab_id(), settings::page::SECURITY);
        assert!(p.back.w > 0.0 && p.nav_rect(privacy).is_none(), "the page shows under a Back button");
        assert!(p.form.body_rect().w > 300.0, "the page is the view's width: {:?}", p.form.body_rect());
        let back = p.back;
        p.press(back.cx(), back.cy(), Mods::default(), 1);
        p.release(back.cx(), back.cy());
        paint(&mut p);
        assert!(p.nav_rect(privacy).is_some() && p.back.w <= 0.0, "back at the list");
        // two panes in a wide window: the list at the left, the page beside it
        p.single = false;
        paint(&mut p);
        assert!(p.nav_rect(privacy).is_some_and(|r| r.w < 250.0) && p.form.body_rect().w > 0.0);
        assert!(!p.form.rows().is_empty(), "widening over the list brings the page back, not an empty one");
        // Narrowing keeps the open page. Back is still available for the page list.
        p.single = true;
        paint(&mut p);
        assert!(p.nav_rect(privacy).is_none() && !p.form.rows().is_empty() && p.back.w > 0.0);
        p.single = false;
        paint(&mut p);
        assert!(!p.form.rows().is_empty());
    }

    /// A page opened by name while the window is narrow (a deep link) shows that page, and with
    /// the list showing the page's rows take no keys: Enter from the search opens the first page.
    #[test]
    fn narrow_deep_links_open_their_page_and_the_list_takes_no_row_keys() {
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut anim = Animator::new();
        let area = Rect::new(0.0, 0.0, 472.0, 440.0);
        let mut paint = |p: &mut Page| {
            let mut bmp = mdshared_text::Bitmap::new(520, 480);
            let mut pt = Painter::new(&mut bmp, &mut gfx, 1.0);
            p.draw(&mut pt, &mdshared_ui::theme::LIGHT, area, &crate::ui::metrics::Metrics::DEFAULT, true, &mut anim);
        };
        let mut p = Page::new(false, settings::Account::default());
        p.single = true;
        assert!(p.open_id(settings::page::SECURITY));
        paint(&mut p);
        assert_eq!(p.tab_id(), settings::page::SECURITY);
        assert!(p.back.w > 0.0 && !p.form.rows().is_empty(), "the page, not the list");
        // the list: a background read refills the form, yet no key or press reaches a row
        p.show_list();
        paint(&mut p);
        p.load();
        assert!(p.in_list());
        assert_eq!(p.key(&KeyName::Char('a'), Mods::default(), Some("a")), Act::Unused);
        assert!(p.form.focus_id().is_none() && p.pending.is_none(), "no hidden row took the key");
        let _ = p.press(1.0, 1.0, Mods::default(), 1);
        p.release(1.0, 1.0);
        assert!(p.form.focus_id().is_none());
        // Enter from the search (the window sends Tab) opens the first page the search shows
        p.search("privacy");
        let first = p.shown()[0];
        assert!(matches!(p.key(&KeyName::Tab, Mods::default(), None), Act::Redraw));
        paint(&mut p);
        assert_eq!(p.tab, first);
        assert!(p.back.w > 0.0, "the page shows under Back");
    }

    #[test]
    fn a_text_row_takes_the_pointer_where_it_lands_and_has_an_edit_menu() {
        use mdshared_ui::textarea::MenuAction;
        let acc = settings::Account::default();
        let mut p = Page::new(false, acc);
        assert!(p.open_id(settings::page::SECURITY));
        p.set_form_rows(vec![SettingRow { kind: "text".into(), key: "senderExample".into(), label: "Sender example".into(), ..Default::default() }]);
        let id = p.rows.iter().position(|r| r.key == "senderExample").expect("the text row");
        let fi = p.form_index(id).unwrap() as u32;
        // what typing would leave in the row (the control's id is its setting's, not its place)
        assert!(p.form.focus_row(p.control_id(id)));
        for c in "abuse desk example".chars() { let _ = p.key(&KeyName::Char(c), Mods::default(), Some(&c.to_string())); }
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut anim = Animator::new();
        {
            let mut bmp = mdshared_text::Bitmap::new(1280, 3000);
            let mut pt = Painter::new(&mut bmp, &mut gfx, 1.0);
            p.draw(&mut pt, &mdshared_ui::theme::LIGHT, Rect::new(0.0, 0.0, 1280.0, 3000.0), &crate::ui::metrics::Metrics::DEFAULT, true, &mut anim);
        }
        // the row's text box: where the form shows the I-beam in the row
        let row = p.form.rect_of_row(fi as usize);
        let y = row.cy();
        let left = (0..row.w as i32).map(|i| row.x + i as f32).find(|&x| p.form.pointer_cursor_at(x, y) == Some(mdshared_ui::cursor::Cursor::Text)).expect("a text box in the row");
        // A double click selects the first word and enables Cut. Delete the selection
        // without requiring access to the host clipboard in CI.
        let t0 = std::time::Instant::now();
        let at = left + 20.0;
        for k in 0..2u64 {
            p.press_with(at, y, Mods::default(), 1, Some((t0 + std::time::Duration::from_millis(80 * k), &mut gfx, 1.0)));
            p.release_with(at, y, Some((t0 + std::time::Duration::from_millis(80 * k + 10), &mut gfx, 1.0)));
        }
        let items = p.edit_menu(Some((at, y))).expect("the edit menu of a text row");
        assert!(items.iter().any(|item| item.id == MenuAction::Cut && item.enabled));
        assert!(items.iter().any(|item| item.id == MenuAction::Undo && item.enabled));
        assert!(items.iter().any(|item| item.id == MenuAction::Redo && !item.enabled));
        let _ = p.key(&KeyName::Delete, Mods::default(), None);
        assert_eq!(p.pending.as_ref().map(|t| t.text.as_str()), Some(" desk example"));
        let _ = p.edit_menu(Some((at, y))).expect("reopen the menu after Delete");
        let _ = p.edit_action(MenuAction::Undo);
        assert_eq!(p.pending.as_ref().map(|t| t.text.as_str()), Some("abuse desk example"));
        // no menu off the text boxes
        assert!(p.edit_menu(Some((row.x + 4.0, y))).is_none());
    }

    #[test]
    fn matching_text_and_form_id_cannot_move_undo_to_a_different_setting() {
        let acc = settings::Account::default();
        let mut page = Page::new(false, acc);
        page.tabs = vec![tab("first-page"), tab("second-page")];
        page.tab = 0;
        let row = |key: &str, text: &str| SettingRow {
            key: key.into(), kind: "text".into(), label: "Address".into(), text: text.into(), ..Default::default()
        };
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        for tab_change in [true, false] {
            page.set_form_rows(vec![row("first", "")]);
            assert!(page.form.focus_row(page.control_id(0)));
            page.key(&KeyName::Char('x'), Mods::default(), Some("x"));
            let before = page.edit_menu(None).expect("a text field's menu");
            assert!(before.iter().any(|item| item.id == mdshared_ui::textarea::MenuAction::Undo && item.enabled));
            page.pending = None;
            if tab_change { page.tab += 1; }
            page.set_form_rows(vec![row("second", "x")]);
            assert!(page.form.focus_row(page.control_id(0)));
            let after = page.edit_menu(None).expect("the new text field's menu");
            assert!(after.iter().any(|item| item.id == mdshared_ui::textarea::MenuAction::Undo && !item.enabled));
            page.key(&KeyName::Char('z'), ctrl, None);
            assert!(page.pending.is_none());
        }
    }

    #[test]
    fn typed_text_and_the_editor_follow_their_row_by_key() {
        let acc = settings::Account::default();
        let mut p = Page::new(false, acc);
        assert!(p.open_id(settings::page::SECURITY));
        // the page was rebuilt and the typed row is gone: nothing is applied anywhere
        p.pending = Some(Typed { id: 1, key: "server.gone".into(), tab: settings::page::SECURITY.into(), text: "x".into() });
        assert_eq!(p.flush(), Act::None);
        p.rows.push(SettingRow { kind: "textarea".into(), key: "exampleTextarea".into(), label: "Test field".into(), ..Default::default() });
        // text typed on another page is never applied to this one
        p.pending = Some(Typed { id: 1, key: "exampleTextarea".into(), tab: "general".into(), text: "x".into() });
        assert_eq!(p.flush(), Act::None);
        // the row moved: it is found by its key
        let at = p.rows.iter().position(|r| r.key == "exampleTextarea").unwrap();
        p.rows.insert(0, SettingRow { kind: "section".into(), label: "New".into(), ..Default::default() });
        assert_eq!(p.row_by_key(settings::page::SECURITY, "exampleTextarea"), Some(at + 1));
        // the editor of a row that left the page saves nothing, and a search closes it
        let i = p.rows.iter().position(|r| r.kind == "textarea").unwrap();
        assert_eq!(p.open_lines(i), Act::Redraw);
        p.lines.as_mut().unwrap().key = "gone".into();
        assert!(matches!(p.close_lines(true), Act::Say(_)));
        assert_eq!(p.lines.as_ref().map(|l| l.key.as_str()), Some("gone"), "a failed save keeps the editor and its text");
    }

    /// Settings' privacy page with its Trusted senders editor open and typed into.
    fn typed_trusted_senders(login: Option<&str>) -> (Page, String) {
        let mut p = Page::new(false, settings::Account::default());
        p.login = login.map(String::from);
        assert!(p.open_id(crate::settings::page::PRIVACY));
        let i = p.rows.iter().position(|r| r.kind == "textarea" && r.label == "Trusted senders").expect("the editor's row");
        let key = p.rows[i].key.clone();
        assert_eq!(p.open_lines(i), Act::Redraw);
        let typed = "new@example.test\nunsaved@example.test";
        p.lines.as_mut().unwrap().area = TextArea::with_text(typed);
        assert!(p.has_unsaved());
        (p, key)
    }

    fn open_text(p: &Page) -> Option<(&str, &str)> { p.lines.as_ref().map(|l| (l.key.as_str(), l.area.text())) }

    #[test]
    fn a_typed_editor_survives_a_search_that_hides_it() {
        let (mut p, key) = typed_trusted_senders(None);
        let typed = p.lines.as_ref().unwrap().area.text().to_string();
        // the search keeps the page and the row: the editor stays open with its text
        p.search("trusted");
        assert_eq!(open_text(&p), Some((key.as_str(), typed.as_str())));
        // a search the row does not match puts it aside, still unsaved
        p.search("zzzz no such setting");
        assert!(p.lines.is_none());
        assert!(p.has_unsaved(), "the draft is kept while the search hides it");
        // clearing the search brings it back with its text
        p.search("");
        p.open_id(crate::settings::page::PRIVACY);
        assert_eq!(open_text(&p), Some((key.as_str(), typed.as_str())));
    }

    #[test]
    fn a_typed_editor_survives_a_page_change() {
        let (mut p, key) = typed_trusted_senders(None);
        let typed = p.lines.as_ref().unwrap().area.text().to_string();
        assert!(p.open_id(crate::settings::page::GENERAL));
        assert!(p.lines.is_none());
        assert!(p.has_unsaved());
        assert!(p.open_id(crate::settings::page::PRIVACY));
        assert_eq!(open_text(&p), Some((key.as_str(), typed.as_str())));
        // an editor opened and not typed into closes as before
        p.lines.as_mut().unwrap().area = TextArea::with_text(&p.lines.as_ref().unwrap().original.clone());
        assert!(!p.has_unsaved());
        assert!(p.open_id(crate::settings::page::GENERAL));
        assert!(p.open_id(crate::settings::page::PRIVACY));
        assert!(p.lines.is_none());
    }

    #[test]
    fn leaving_and_reopening_settings_keeps_the_draft_for_the_same_account_only() {
        let (mut p, key) = typed_trusted_senders(Some("a@example.test"));
        let typed = p.lines.as_ref().unwrap().area.text().to_string();
        // the rail's Settings reads a fresh page: the same account's drafts move into it
        let mut again = Page::new(false, settings::Account::default());
        again.login = Some("a@example.test".into());
        again.open_id(crate::settings::page::PRIVACY);
        again.adopt_unsaved(p.take_unsaved());
        assert_eq!(open_text(&again), Some((key.as_str(), typed.as_str())));
        // another account's page never takes them
        let mut other = Page::new(false, settings::Account::default());
        other.login = Some("b@example.test".into());
        other.open_id(crate::settings::page::PRIVACY);
        other.adopt_unsaved(again.take_unsaved());
        assert!(other.lines.is_none());
        assert!(!other.has_unsaved());
    }

    #[test]
    fn an_account_change_cannot_apply_a_draft_to_the_other_account() {
        let (mut p, _) = typed_trusted_senders(Some("a@example.test"));
        assert!(p.open_id(crate::settings::page::GENERAL));
        // the page is now another account's: Save applies nothing of the first one's
        p.login = Some("b@example.test".into());
        p.begin_save();
        assert!(p.save_next_draft().is_none(), "nothing is applied");
        p.end_save();
        assert!(!p.open_id(crate::settings::page::PRIVACY) || p.lines.is_none(), "the draft does not open for the other account");
        // the account change itself drops them
        p.discard_unsaved();
        assert!(!p.has_unsaved());
        p.login = Some("a@example.test".into());
        p.open_id(crate::settings::page::PRIVACY);
        assert!(p.lines.is_none());
    }

    #[test]
    fn a_server_row_draft_is_saved_from_another_page() {
        let mut p = Page::new(false, settings::Account::default());
        let srv = crate::server_settings::demo_identities();
        crate::server_settings::button("server.ident.edit:i1", &srv);
        p.srv = Some(srv);
        assert!(p.open_id(crate::settings::page::ADDRESSES));
        p.server_ready = true;
        p.load();
        let i = p.rows.iter().position(|r| r.key == "server.ident.f.sig").expect("the signature editor");
        assert_eq!(p.open_lines(i), Act::Redraw);
        p.lines.as_mut().unwrap().area = TextArea::with_text("Robin\nNew line");
        // to another page: that page has not been read, the draft's own page had been
        assert!(p.open_id(crate::settings::page::GENERAL));
        assert!(!p.server_ready);
        p.begin_save();
        let act = p.save_next_draft().expect("the draft's save");
        assert!(matches!(&act, Act::Server(key, _) if key == "server.ident.f.sig"), "{act:?}");
        assert!(p.save_next_draft().is_none());
        p.end_save();
        assert_eq!(p.tab_id(), crate::settings::page::GENERAL, "back on the page shown");
        assert!(!p.has_unsaved());
    }

    /// A page with the out-of-office reply and the addresses in its server cache, as a live page
    /// has them once read.
    pub(crate) fn page_with_server_forms() -> Page {
        let mut p = Page::new(false, settings::Account::default());
        let srv = crate::server_settings::demo_identities();
        {
            let mut k = srv.lock().unwrap();
            // a live account's cache (the demo's shows no reply)
            (k.demo, k.account, k.vac_account) = (false, "demo".into(), "demo".into());
            k.vacation = Some(json!({"isEnabled": false, "subject": "Away", "textBody": "Back soon", "htmlBody": null, "fromDate": null, "toDate": null}));
        }
        p.srv = Some(srv);
        p
    }

    #[test]
    fn the_save_presses_each_server_section_s_own_save_after_the_drafts() {
        let mut p = page_with_server_forms();
        let srv = p.srv.clone().unwrap();
        assert!(!p.has_unsaved());
        // the message's editor: its Done only puts the text into the reply's section
        assert!(p.open_id(crate::settings::page::VACATION));
        p.server_ready = true;
        p.load();
        let i = p.rows.iter().position(|r| r.key == "server.vacation.textBody").expect("the message editor");
        p.open_lines(i);
        p.lines.as_mut().unwrap().area = TextArea::with_text("Back on Monday");
        let Act::Server(key, value) = p.close_lines(true) else { panic!("Done hands the text on") };
        assert!(crate::server_settings::edit(&key, &value, &srv).is_none(), "nothing is sent by Done");
        p.load();
        assert!(p.lines.is_none());
        assert!(p.has_unsaved(), "the message is not on the server yet");
        // and an address typed into
        crate::server_settings::button("server.ident.edit:i2", &srv);
        crate::server_settings::edit("server.ident.f.name", &json!("Robin (desk)"), &srv);
        // Save from another page: each section's page opens and its Save is pressed, once
        assert!(p.open_id(crate::settings::page::GENERAL));
        p.begin_save();
        assert_eq!(p.save_next_draft(), Some(Act::Button("server.vacation.saveMessage".into())));
        assert_eq!(p.tab_id(), crate::settings::page::VACATION);
        assert!(!p.waits_for_key("server.vacation.saveMessage"));
        assert_eq!(p.save_next_draft(), Some(Act::Button("server.ident.save".into())));
        assert_eq!(p.tab_id(), crate::settings::page::ACCOUNT);
        assert!(!p.waits_for_key("server.ident.save"), "the form's own data is in the cache");
        assert_eq!(p.save_next_draft(), None, "a Save the window could not send is not pressed again");
        // neither Save was sent (the window does that): the first section still unsaved stays shown
        p.end_save();
        assert_eq!(p.tab_id(), crate::settings::page::VACATION, "a section still unsaved keeps its page");
        // both sent (the window presses each Save): a Save from another page ends back there
        assert!(crate::server_settings::button("server.vacation.saveMessage", &srv).is_some());
        assert!(crate::server_settings::button("server.ident.save", &srv).is_some());
        assert!(p.open_id(crate::settings::page::GENERAL));
        p.begin_save();
        assert_eq!(p.save_next_draft(), None);
        p.end_save();
        assert_eq!(p.tab_id(), crate::settings::page::GENERAL, "back on the page shown");
        assert!(!p.has_unsaved());
    }

    #[test]
    fn a_refused_save_keeps_the_editor_and_its_text() {
        let mut p = Page::new(false, settings::Account::default());
        let srv = crate::server_settings::demo_identities();
        crate::server_settings::button("server.ident.edit:i1", &srv);
        p.srv = Some(srv);
        assert!(p.open_id(crate::settings::page::ADDRESSES));
        p.server_ready = true;
        p.load();
        let i = p.rows.iter().position(|r| r.key == "server.ident.f.sig").unwrap();
        p.open_lines(i);
        p.lines.as_mut().unwrap().area = TextArea::with_text("typed");
        // the page's server data is not read yet: the save is refused, the text stays
        p.server_ready = false;
        assert!(matches!(p.close_lines(true), Act::Say(_)));
        assert_eq!(p.lines.as_ref().map(|l| l.area.text()), Some("typed"));
    }

    #[test]
    fn crlf_text_is_not_changed_by_opening_it() {
        let mut l = Lines { key: "k".into(), tab: "t".into(), label: String::new(), desc: String::new(),
            area: TextArea::with_text("a\nb"), script_before: None, saving: None, rect: Rect::default(), frame: Rect::default(),
            save: Rect::default(), cancel: Rect::default(), hover: None, header: Default::default(), text_viewport: None, original: "a\r\nb".into(), editable: true, login: None, ready: false };
        assert!(!l.dirty());
        l.area = TextArea::with_text("a\nc");
        assert!(l.dirty());
    }

    #[test]
    fn the_ai_form_counts_as_unsaved_until_saved() {
        let mut p = Page::new(false, settings::Account::default());
        // the form as the AI page reads it (that page is not listed without the keystore)
        p.ai_form = Some(ai::for_file());
        p.ai_saved = p.ai_form.clone();
        assert!(!p.ai_dirty());
        p.ai_form.as_mut().unwrap().instructions = "Be brief.".into();
        assert!(p.has_unsaved());
        // a fetched model list alone is not an edit
        let mut q = Page::new(false, settings::Account::default());
        q.ai_form = Some(ai::for_file());
        q.ai_saved = q.ai_form.clone();
        for form in [q.ai_form.as_mut().unwrap(), q.ai_saved.as_mut().unwrap()] { form.add_named("anthropic", crate::assistant::config::Kind::Anthropic, ""); }
        q.ai_saved.as_mut().unwrap().connections[0].model_list = vec![crate::assistant::anthropic::ModelInfo { id: "claude-x".into(), name: "X".into() }];
        assert!(!q.ai_dirty());
        // a new page for the same account keeps it; saving makes it the baseline
        let mut again = Page::new(false, settings::Account::default());
        again.adopt_unsaved(p.take_unsaved());
        assert!(again.ai_dirty());
        again.ai_was_saved();
        assert!(!again.has_unsaved());
    }

    #[test]
    fn typing_the_same_key_again_counts_as_an_edit_only_when_it_rebinds_the_key() {
        use crate::assistant::config::{Kind, KeyBinding};
        let mut p = Page::new(false, settings::Account::default());
        let mut form = ai::for_file();
        let id = form.add_named("anthropic", Kind::Anthropic, "").unwrap();
        // a stored key whose origin is unknown must be entered again
        form.set_key(&id, "sk-same");
        form.conn_mut(&id).unwrap().binding = Some(KeyBinding::Saved { slot: "ai-anthropic-key".into(), origin: String::new() });
        p.ai_saved = Some(form.clone());
        p.ai_form = Some(form);
        assert!(!p.ai_dirty(), "an untouched field is not an edit");
        p.ai_form.as_mut().unwrap().set_key(&id, "sk-same");
        assert!(p.ai_dirty(), "re-entering the same key re-verifies its origin and can be saved");
    }

    #[test]
    fn device_sync_details_open_with_the_full_status() {
        let mut page = Page::new(false, settings::Account::default());
        assert!(page.open_id(settings::page::BACKUP));
        let key = "deviceSync.status";
        let status = format!("Could not send Inbox settings. {}\nNamespace values must be objects.", "Long error details. ".repeat(100));
        page.rows.retain(|row| row.key != key);
        let index = page.rows.len();
        page.rows.push(SettingRow {
            kind: "details".into(), key: key.into(), label: "Device sync status".into(),
            text: status.clone(), ..Default::default()
        });
        assert_eq!(page.outcome(Outcome::Action(index as u32)), Act::Redraw);
        assert_eq!(page.lines.as_ref().unwrap().area.text(), status);
        assert_eq!(page.close_lines(true), Act::Redraw);
        assert!(page.lines.is_none());
    }

    #[test]
    fn the_two_step_secret_opens_read_only_and_saves_nothing() {
        let mut page = Page::new(false, settings::Account::default());
        assert!(page.open_id(settings::page::SECURITY));
        let index = page.rows.len();
        page.rows.push(SettingRow { kind: "details".into(), key: crate::security::TOTP_SECRET_KEY.into(), label: "Secret key".into(),
            desc: "Type this into your authenticator app.".into(), text: "MZXW 6YTB OI".into(), ..Default::default() });
        assert!(matches!(form_row(0, &page.rows[index]), Some(Row::Action { .. })));
        // the secret shows under its label (an action row's line comes from `action_help`)
        assert_eq!(action_help(&page.rows[index]), "MZXW 6YTB OI");
        assert_eq!(page.outcome(Outcome::Action(index as u32)), Act::Redraw);
        let l = page.lines.as_ref().unwrap();
        assert!(!l.editable && l.secret(), "read-only, and never kept as a draft");
        assert_eq!(l.area.text(), "MZXW 6YTB OI", "the text is there to select");
        assert_eq!(page.close_lines(true), Act::Redraw, "Ctrl+Enter only closes it");
        assert!(page.lines.is_none());
    }

    #[test]
    fn the_two_step_qr_code_opens_in_the_viewer_and_is_drawn_dark_on_white() {
        let mut page = Page::new(false, settings::Account::default());
        assert!(page.open_id(settings::page::SECURITY));
        let uri = "otpauth://totp/Stalwart:ann%40example.test?issuer=Stalwart&secret=MZXW6YTBOI&algorithm=SHA1&digits=6&period=30";
        let index = page.rows.len();
        page.rows.push(SettingRow { kind: "details".into(), key: crate::security::QR_KEY.into(), label: "QR code".into(), text: uri.into(), ..Default::default() });
        assert!(matches!(form_row(0, &page.rows[index]), Some(Row::Action { .. })));
        assert_eq!(page.outcome(Outcome::Action(index as u32)), Act::Redraw);
        assert!(page.lines.as_ref().is_some_and(Lines::secret), "never kept as a draft after Settings is left");
        let mut bitmap = mdshared_text::Bitmap::new(900, 720);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let frame = Rect::new(100.0, 100.0, 400.0, 400.0);
        draw_qr(&mut Painter::new(&mut bitmap, &mut gfx, 1.0), frame, uri);
        let (n, _) = crate::security::qr_modules(uri).unwrap();
        let cell = (400.0 / (n + 8) as f32).floor();
        let x0 = (100.0 + (400.0 - cell * (n + 8) as f32) / 2.0).round();
        let px = |mx: f32, my: f32| { let i = ((my as usize) * 900 + mx as usize) * 4; bitmap.pixels[i] };
        assert_eq!(px(x0 + 1.0, x0 + 1.0), 255, "the quiet zone is white");
        assert_eq!(px(x0 + cell * 4.5, x0 + cell * 4.5), 0, "the first finder square's corner is dark");
        assert_eq!(page.close_lines(false), Act::Redraw);
        assert!(page.lines.is_none());
    }

    #[test]
    fn a_fresh_search_routes_unopened_settings_and_section_headings() {
        for (query, destination, label) in [
            ("app password", settings::page::SECURITY, "App passwords"),
            ("two-step", settings::page::SECURITY, "Two-step sign-in"),
            ("imap", settings::page::SECURITY, "Use your mail in other apps"),
            ("carddav", settings::page::SECURITY, "Use your mail in other apps"),
            ("export all mail", settings::page::BACKUP, "Save all mail as EML files"),
            ("mbox", settings::page::BACKUP, "Save all mail as MBOX files"),
            ("privacy", settings::page::PRIVACY, "Remote content"),
            ("remote content", settings::page::PRIVACY, "Remote content"),
            ("Starting and closing", settings::page::DESKTOP, "Starting and closing"),
            ("Theme", settings::page::APPEARANCE, "Light or dark"),
            ("new address", settings::page::ACCOUNT, "My other addresses"),
            ("add address", settings::page::ACCOUNT, "Your addresses"),
            ("Notification duration", settings::page::ACCESSIBILITY, "Notification duration"),
            ("In-app notices", settings::page::ACCESSIBILITY, "Notification duration"),
            ("Spaces", "reading", "Spaces in file names"),
        ] {
            let mut page = Page::new(false, settings::Account::default());
            page.search(query);
            assert_eq!(page.tab_id(), destination, "{query}");
            assert!(page.rows.iter().any(|row| row.label == label), "{query}: {:?}", page.rows);
        }
        for q in ["API address", "API key", "Base URL", "Test connection", "Thinking effort", "Saved prompts", "Path to claude", "Chat history"] {
            assert!(catalog::page_has_rows("ai", &q.to_lowercase(), true), "{q}");
        }
    }

    #[test]
    fn each_fixed_search_lands_on_the_control_it_names_or_on_nothing() {
        use settings::page;
        // a query, the page it opens and a row it shows there (before the server's rows are read,
        // a section's heading stands for them)
        for (query, destination, label) in [
            ("email templates", page::COMPOSING, "Email templates"),
            ("new template", page::COMPOSING, "Email templates"),
            ("server rules", page::FILTERS, "Server rules"),
            ("stop processing", page::FILTERS, "Filters"),
            ("rejection message", page::FILTERS, "Filters"),
            ("use template", page::VACATION, "Message"),
            ("out-of-office template", page::VACATION, "Message"),
            ("reply-only", page::ACCOUNT, "Your addresses"),
            ("replies only", page::ACCOUNT, "Your addresses"),
            ("recover drafts", page::ACCOUNT, "Recover drafts"),
            ("empty trash", page::MESSAGE_LIST, "Trash retention (days)"),
            ("dock bounce", page::NOTIFICATIONS, "Show system notifications"),
            ("swipe", "", ""),
            ("show for clean mail", "", ""),
            ("csv", "", ""),
            ("minimize to tray", "", ""),
            ("quiet hours", "", ""),
            ("source code", "", ""),
            ("beta channel", "", ""),
            ("template preview", "", ""),
            // no Switch account under Signed-in accounts: the word finds the switcher's own setting
            ("switch account", page::ACCOUNT, "Hide account switcher"),
        ] {
            let mut p = Page::new(false, settings::Account::default());
            p.search(query);
            if destination.is_empty() {
                assert!(p.shown().is_empty(), "{query}: {:?}", p.shown().iter().map(|&i| p.tabs[i].id.clone()).collect::<Vec<_>>());
                continue;
            }
            assert_eq!(p.tab_id(), destination, "{query}");
            assert!(p.rows.iter().any(|row| row.label == label), "{query}: {:?}", p.rows);
        }
        // the unread badge no longer answers for taskbar flashing, nor hover actions for swiping
        let mut p = Page::new(false, settings::Account::default());
        p.search("flash");
        assert!(p.rows.iter().all(|r| r.key != "faviconUnreadBadge"), "{:?}", p.rows);
        assert_eq!(catalog::sections(page::ACCOUNT, "switch account").count(), 0);
        // with removed drafts waiting, their own section and its Restore buttons are found
        let mut p = Page::new(false, settings::Account::default());
        let row = |kind: &str, key: &str, label: &str, text: &str| SettingRow { kind: kind.into(), key: key.into(), label: label.into(), text: text.into(), ..Default::default() };
        p.managed_accounts = vec![row("section", "", "Signed-in accounts", ""), row("button", "accounts.add", "Add another account", "Add account"),
            row("section", "", "Recover drafts", ""), row("value", "", "Lunch", "From a removed account"),
            row("button", "recovery.restore:d1:k1", "ann@example.test", "Restore here")];
        p.search("recover drafts");
        assert_eq!(p.tab_id(), page::ACCOUNT);
        assert!(p.rows.iter().any(|r| r.key == "recovery.restore:d1:k1"), "{:?}", p.rows);
        assert!(!p.rows.iter().any(|r| r.key == "accounts.add"), "{:?}", p.rows);
        // spam: the old page id opens Message list, where Spam's retention is; Reading has no spam setting
        assert_eq!(settings::page_def("spam").map(|d| d.id), Some(page::MESSAGE_LIST));
        let mut p = Page::new(false, settings::Account::default());
        p.search("spam");
        assert!(p.shown().iter().all(|&i| p.tabs[i].id != page::READING));
        // a typed "spam" shows Message list's spam rows, not the whole page as the old id would
        assert!(!catalog::page_hit(page::MESSAGE_LIST, "Message list", "spam"));
        assert!(catalog::page_hit(page::MESSAGE_LIST, "Message list", "retention"));
        assert!(p.open_id(page::MESSAGE_LIST));
        assert!(p.rows.iter().any(|r| r.key == "retentionJunkDays"), "{:?}", p.rows);
        assert!(!p.rows.iter().any(|r| r.key == "retentionTrashDays"), "{:?}", p.rows);
        // Server rules is not an admin setting: "admin" stays with Security's Stalwart admin
        assert!(catalog::sections(page::FILTERS, "admin").next().is_none());
        assert!(!subtitle(page::READING).contains("spam"));
        // Refresh on Security is under the masked address list, which is always drawn
        assert_eq!(catalog::sections(page::SECURITY, "refresh").collect::<Vec<_>>(), ["Masked addresses"]);
        // device sync's own sections: found with a settings store, not in the demo
        for q in ["this device only", "last sync"] {
            assert!(catalog::page_has_rows(page::BACKUP, q, true), "{q}");
            assert!(!catalog::page_has_rows(page::BACKUP, q, false), "{q}");
        }
        let mut demo = Page::new(false, settings::Account::default());
        assert!(demo.open_id(page::BACKUP));
        assert!(demo.rows.iter().all(|r| !(r.kind == "section" && catalog::DEVICE_SYNC_SECTIONS.contains(&r.label.as_str()))), "{:?}", demo.rows);
    }

    #[test]
    fn account_search_reveals_hidden_controls_and_uses_the_existing_keys() {
        let _scope = settings::CacheScope::new();
        Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(false)));
        crate::mail::install_mailboxes("demo", "demo", vec![
            json!({"id":"box", "name":"Inbox", "role":"inbox"}),
            json!({"id":"purchase", "name":"Receipts"}),
        ]);
        let mut p = Page::new(false, settings::Account {
            email: "robin@example.com".into(), username: "robin".into(), server: "https://mail.example.com".into(),
            auth: "Single sign-on".into(), ..Default::default()
        });
        p.srv = Some(crate::server_settings::demo_identities());
        p.open_id("account");
        for key in ["subAddressDelimiter", account::ALL_MAIL_VIEW, "server.ident.new", "hideAccountSwitcher"] {
            assert!(p.row_by_key(settings::page::ACCOUNT, key).is_none(), "{key}");
        }
        for (query, key) in [
            ("authentication", "account.security"),
            ("character before an address tag", "subAddressDelimiter"),
            ("sub-address delimiter", "subAddressDelimiter"),
            ("switch account", "hideAccountSwitcher"),
            ("delete address", account::ADDRESSES),
            ("replies only", "server.ident.offer:i2"),
            ("bcc", account::ADDRESSES),
            ("all mail view", account::ALL_MAIL_VIEW),
            ("use defaults", "all-mail:reset:"),
            ("include", "all-mail:folder:purchase"),
            ("unified starred", crate::unified::STARRED_PREF),
        ] {
            p.search(query);
            assert_eq!(p.tab_id(), settings::page::ACCOUNT, "{query}");
            assert!(p.row_by_key(settings::page::ACCOUNT, key).is_some(), "{query}: {key}");
        }
        p.search("");
        assert!(p.row_by_key(settings::page::ACCOUNT, "subAddressDelimiter").is_none());
        assert!(p.row_by_key(settings::page::ACCOUNT, "server.ident.new").is_none());
        crate::mail::install_mailboxes("", "", vec![]);
    }

    #[test]
    fn account_advanced_rows_follow_the_sidebar_switch_and_deep_links_can_reveal_them() {
        let _scope = settings::CacheScope::new();
        let mut p = Page::new(false, settings::Account {
            email: "robin@example.com".into(), server: "https://mail.example.com".into(), ..Default::default()
        });
        p.login = Some("demo".into());
        let tab = settings::page::ACCOUNT;
        assert!(p.open_id(tab));
        assert!(p.rows.iter().any(|r| r.label == "Mail server"));
        assert!(p.row_by_key(tab, OTHER_ADDRESSES_SECTION).is_some());

        let mut bitmap = mdshared_text::Bitmap::new(1200, 760);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let pal = super::super::metrics::Colours::new(false).pal;
        let mut anim = Animator::new();
        let area = Rect::new(0.0, 0.0, 1200.0, 760.0);
        p.draw(&mut painter, &pal, area, &Metrics::DEFAULT, false, &mut anim);
        let switch = p.advanced_rect;
        assert!(switch.w > 0.0);
        assert_eq!(p.press(switch.cx(), switch.cy(), Mods::default(), 1), Act::Redraw);
        assert_eq!(p.release(switch.cx(), switch.cy()), Act::Redraw);
        assert!(!p.rows.iter().any(account::advanced));
        assert!(!p.rows.iter().any(|r| r.key.starts_with("other-address.")));

        p.search("Mail server");
        assert_eq!(p.tab_id(), tab);
        assert!(p.rows.iter().any(|r| r.label == "Mail server" && r.text == "https://mail.example.com"));

        assert!(p.open_id("addresses/subAddressDelimiter"));
        let delimiter = p.row_by_key(tab, "subAddressDelimiter").unwrap();
        p.draw(&mut painter, &pal, area, &Metrics::DEFAULT, false, &mut anim);
        assert_eq!(p.form.focus_id(), Some(p.control_id(delimiter)));
        assert_eq!(Settings::load().prefs.get(settings::SHOW_ADVANCED_KEY), Some(&json!(false)));

        p.search("");
        assert!(p.row_by_key(tab, "subAddressDelimiter").is_none());
    }

    #[test]
    fn account_options_follow_the_unified_switch_and_filter_the_displayed_folders() {
        let _scope = settings::CacheScope::new();
        crate::mail::install_mailboxes("demo", "demo", vec![
            json!({"id":"box", "name":"Inbox", "role":"inbox"}),
            json!({"id":"purchase", "name":"Receipts"}),
        ]);
        let mut p = Page::new(false, settings::Account::default());
        assert!(p.open_id("account"));
        let id = p.row_by_key(settings::page::ACCOUNT, "enableUnifiedMailbox").unwrap() as u32;
        assert_eq!(p.apply(id, FormValue::Bool(true)), Act::Applied("enableUnifiedMailbox".into()));
        let find = p.row_by_key(settings::page::ACCOUNT, account::SEARCH_FOLDERS).unwrap() as u32;
        p.apply(find, FormValue::Text("rece".into()));
        assert!(p.row_by_key(settings::page::ACCOUNT, "all-mail:folder:box").is_none());
        assert!(p.row_by_key(settings::page::ACCOUNT, "all-mail:folder:purchase").is_some());
        crate::shared_mail::change("all-mail:exclude:");
        assert_eq!(crate::shared_mail::all_folder_ids(&Settings::load(), "demo", None), Some(vec![]));
        crate::shared_mail::change("all-mail:include:");
        assert_eq!(crate::shared_mail::all_folder_ids(&Settings::load(), "demo", None).unwrap().len(), 2);
        crate::shared_mail::change("all-mail:reset:");
        assert_eq!(crate::shared_mail::all_folder_ids(&Settings::load(), "demo", None), None);
        p.apply(id, FormValue::Bool(false));
        assert!(p.row_by_key(settings::page::ACCOUNT, account::SEARCH_FOLDERS).is_none());
        crate::mail::install_mailboxes("", "", vec![]);
    }

    #[test]
    fn redesigned_settings_pages_are_left_aligned_with_narrow_column_and_bottom_room() {
        let _scope = settings::CacheScope::new();
        let mut page = Page::new(false, settings::Account::default());
        let mut bitmap = mdshared_text::Bitmap::new(1200, 760);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let pal = super::super::metrics::Colours::new(false).pal;
        let mut anim = Animator::new();
        // every page in one column (`registry`); AI Assistant's wide column is its split's
        let redesigned: Vec<(&str, f32)> = registry::SPECS.iter().filter(|s| s.id != settings::page::AI)
            .map(|s| (s.id, s.column)).collect();
        assert!(redesigned.iter().all(|&(_, column)| column == rd::COLUMN));
        for width in [1200.0, 390.0] {
            let area = Rect::new(0.0, 0.0, width, 760.0);
            assert!(page.open_id(settings::page::GENERAL));
            page.draw_page(&mut painter, &pal, area, &Metrics::DEFAULT, false, &mut anim);
            let reference_x = page.form.column_rect().x;
            let expected_pad = PAGE_PAD.min(width * 0.06).round();
            assert!((reference_x - (area.x + expected_pad - 2.0)).abs() <= 1.0);
            for &(tab, limit) in &redesigned {
                assert!(page.open_id(tab), "open {tab}");
                page.draw_page(&mut painter, &pal, area, &Metrics::DEFAULT, false, &mut anim);
                let column = page.form.column_rect();
                assert!((column.x - reference_x).abs() <= 1.0, "{tab} at {width}px: column.x={} != {reference_x}", column.x);
                assert!(column.w <= limit, "{tab} at {width}px: column.w={} > {limit}", column.w);
                assert!(column.right() <= page.form.body_rect().right() - SCROLLBAR_LANE,
                    "{tab} at {width}px: column.right()={} overlaps scrollbar", column.right());
                if width > limit + 2.0 * PAGE_PAD + SCROLLBAR_LANE {
                    assert!((column.w - limit).abs() <= 1.0, "{tab} at {width}px: column.w={} != {limit}", column.w);
                }
                let last = page.form.rows().last();
                assert!(matches!(last, Some(Row::Header(title)) if title.is_empty()),
                    "{tab} at {width}px: missing room below the last setting");
            }
        }
    }

    #[test]
    fn settings_form_reserves_the_scrollbar_lane_and_scrolls_past_the_last_row() {
        let _scope = settings::CacheScope::new();
        let mut page = Page::new(false, settings::Account::default());
        let mut bitmap = mdshared_text::Bitmap::new(1200, 420);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let mut anim = Animator::new();
        for (width, dark) in [(1200.0, false), (390.0, true)] {
            let pal = super::super::metrics::Colours::new(dark).pal;
            for tab in [settings::page::NOTIFICATIONS, settings::page::FILTERS, settings::page::CONTACTS, settings::page::FOLDERS] {
                assert!(page.open_id(tab));
                // Exercise the same layout with a known last focusable row even without a server.
                page.set_form_rows((0..20).map(|i| row_of("toggle", format!("test.{i}"), "Setting", "", "")).collect());
                page.draw_page(&mut painter, &pal, Rect::new(0.0, 0.0, width, 420.0),
                    &Metrics::DEFAULT, true, &mut anim);
                let body = page.form.body_rect();
                assert!(page.form.column_rect().right() <= body.right() - SCROLLBAR_LANE);
                assert!(page.form.focus_row(page.control_id(18)));
                // The first Tab shows the existing focus if its ring is hidden.
                page.form.key_with_repeat(&KeyName::Tab, Mods::default(), None, false);
                page.form.key_with_repeat(&KeyName::Tab, Mods::default(), None, false);
                assert_eq!(page.form.focus_id(), Some(page.control_id(19)));
                let last = page.row_rect_of(19).unwrap();
                assert!(last.y >= body.y && last.bottom() <= body.bottom());

                assert!(page.wheel(body.cx(), body.cy(), 10_000.0));
                let last = page.row_rect_of(19).unwrap();
                assert!(body.bottom() - last.bottom() >= 24.0);
                assert!(page.row_at(last.cx(), last.bottom() + 24.0).is_none());
                assert!(!page.wheel(body.cx(), body.cy(), 10_000.0));
            }
        }
    }

    #[test]
    fn storage_help_marks_a_whole_differing_section_once_even_in_search() {
        let _scope = settings::CacheScope::new();
        let mut page = Page::new(false, settings::Account::default());
        page.inbox_sync_supported = true;
        assert!(page.open_id(settings::page::NOTIFICATIONS));
        assert_eq!(page.storage_statement.as_ref().map(|s| s.text.as_str()), Some("Saved with your account, synced to your devices."));
        // The whole "On this computer" section differs from the synced page, so it carries one
        // section-level note rather than repeating "Only on this computer." on every row inside it.
        let sec = |label: &str| row_of("section", String::new(), label, "", "");
        assert_eq!(page.section_desc(&sec("On this computer")), "Kept on this computer.");
        let row_help = |page: &Page, key| {
            let model = page.row_by_key(settings::page::NOTIFICATIONS, key).unwrap();
            let index = page.form_index(model).unwrap();
            let Row::Toggle { help, .. } = &page.form.rows()[index] else { panic!("expected a toggle") };
            help.clone()
        };
        assert!(!row_help(&page, crate::notify::DEVICE_KEY).starts_with("Only on this computer."));
        assert!(!row_help(&page, "emailNotificationsEnabled").starts_with("Only on this computer."));
        page.search("show system notifications");
        assert_eq!(page.tab_id(), settings::page::NOTIFICATIONS);
        assert!(page.rows.iter().any(|r| r.kind == "section" && r.label == "On this computer"));
        assert_eq!(page.section_desc(&sec("On this computer")), "Kept on this computer.");
    }

    #[test]
    fn disabled_notification_previews_keep_dependency_reason_under_device_section() {
        let _scope = settings::CacheScope::new();
        Settings::put(crate::notify::DEVICE_KEY, Some(json!(false)));
        let mut page = Page::new(false, settings::Account::default());
        page.inbox_sync_supported = true;
        assert!(page.open_id(settings::page::NOTIFICATIONS));
        assert_eq!(page.section_desc(&row_of("section", String::new(), "On this computer", "", "")), "Kept on this computer.");
        let preview = page.row_by_key(settings::page::NOTIFICATIONS, crate::notify::PREVIEW_KEY).unwrap();
        let id = page.form.rows()[page.form_index(preview).unwrap()].id().unwrap();
        let reason = page.form.disabled_reason(id).unwrap();
        assert!(reason.contains("Available when system notifications are on."));
        assert!(!reason.starts_with("Only on this computer."));
    }

    #[test]
    fn calendar_storage_statement_stays_stable_with_many_or_no_calendars() {
        let _scope = settings::CacheScope::new();
        let mut page = Page::new(false, settings::Account::default());
        let cache = crate::server_settings::Shared::default();
        {
            let mut k = cache.lock().unwrap();
            k.calendars = (0..8).map(|i| json!({
                "id": format!("c{i}"), "name": format!("Calendar {i}"), "color": "#2563eb",
                "isVisible": true, "isDefault": i == 0, "sortOrder": i * 10
            })).collect();
        }
        page.srv = Some(cache.clone());
        assert!(page.open_id(settings::page::CALENDAR));
        let cal_sec = page.rows.iter().find(|r| r.kind == "section" && r.label.starts_with("Your calendars")).cloned().expect("the calendars' heading");
        // With 8 account calendars and sync off, the page statement stays local and "Your calendars"
        // gets one section-level note; view/hour rows do not repeat "Only on this computer.".
        assert_eq!(page.storage_statement.as_ref().map(|s| (s.icon, s.text.as_str())),
            Some((crate::ui::icons::MONITOR, "Kept on this computer.")));
        assert!(page.section_desc(&cal_sec).starts_with("Saved with your account. "));
        for key in ["calendarViewMode", "defaultEventLength", "showWeekNumbers", "calendarHideNonWorkingDays", "enableCalendarTasks"] {
            assert!(!page.scope_notes.contains_key(key), "{key} should not repeat Only on this computer");
        }
        // With 0 calendars, the page statement is still identical.
        cache.lock().unwrap().calendars.clear();
        page.load();
        assert_eq!(page.storage_statement.as_ref().map(|s| (s.icon, s.text.as_str())),
            Some((crate::ui::icons::MONITOR, "Kept on this computer.")));
        // Turning Device sync on switches Calendar's statement to synced while keeping Your calendars noted.
        Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
        page.load();
        assert_eq!(page.storage_statement.as_ref().map(|s| (s.icon, s.text.as_str())),
            Some((crate::ui::icons::CLOUD, "Saved with your account, synced to your devices.")));
        assert!(page.section_desc(&cal_sec).starts_with("Saved with your account. "));
    }

    #[test]
    fn ai_memory_and_backup_storage_statements_reflect_sync_state() {
        let _scope = settings::CacheScope::new();
        let mut page = Page::new(true, settings::Account { email: "robin@example.test".into(), ..Default::default() });
        page.login = Some("robin".into());
        assert!(page.open_id(settings::page::AI));
        // Connections tab: deterministic from assistant sync (off -> local, on -> synced with local Claude path marked).
        assert_eq!(page.storage_statement.as_ref().map(|s| (s.icon, s.text.as_str())),
            Some((crate::ui::icons::MONITOR, "Kept on this computer.")));
        // Memory & history tab: always names Stalwart Files when Device sync is on, even while sync is off.
        page.ai_view.tab = ai::Tab::Memory;
        page.load();
        assert_eq!(page.storage_statement.as_ref().map(|s| (s.icon, s.text.as_str())), Some((
            crate::ui::icons::MONITOR,
            "Kept on this computer. Also synced through your account’s Stalwart Files when Device sync is on.",
        )));
        let mem_toggle = page.row_by_key(settings::page::AI, "ai.memory").unwrap();
        assert_eq!(page.rows[mem_toggle].desc, "Keep notes from chats separately for each account.");
        assert!(!page.scope_notes.contains_key("ai.memory"), "neither history nor assistant syncs");
        // The tab states storage once at the top: the Device sync row does not repeat it.
        let mem_sync = page.row_by_key(settings::page::AI, ai::MEMORY_SYNC).unwrap();
        assert_eq!(page.rows[mem_sync].label, "Sync for this account");
        assert!(page.rows[mem_sync].desc.is_empty());

        // M2: Selecting a different sync account names that account in both statement and Device sync row.
        Settings::put(crate::device_sync::ACCOUNT, Some(json!("work@example.test")));
        page.load();
        assert_eq!(page.storage_statement.as_ref().map(|s| s.text.as_str()),
            Some("Kept on this computer. Also synced through work@example.test’s Stalwart Files when Device sync is on."));
        let mem_sync = page.row_by_key(settings::page::AI, ai::MEMORY_SYNC).unwrap();
        assert!(page.rows[mem_sync].desc.is_empty());

        Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
        page.load();
        assert_eq!(page.storage_statement.as_ref().map(|s| s.text.as_str()),
            Some("Kept on this computer. Also synced through work@example.test’s Stalwart Files."));
        let mem_sync = page.row_by_key(settings::page::AI, ai::MEMORY_SYNC).unwrap();
        assert!(page.rows[mem_sync].desc.is_empty());
        assert!(!page.scope_notes.contains_key("ai.memory"), "both history and assistant sync");

        // M2 & M7: "This device only" for history excludes memory/chats while Device sync is on,
        // AND `ai.memory` (which still syncs with assistant prefs) gets its own Synced exception note.
        Settings::put("deviceSync.only.history", Some(json!(true)));
        page.load();
        assert_eq!(page.storage_statement.as_ref().map(|s| (s.icon, s.text.as_str())),
            Some((crate::ui::icons::MONITOR, "Kept on this computer. Excluded from Device sync on this device.")));
        let mem_sync = page.row_by_key(settings::page::AI, ai::MEMORY_SYNC).unwrap();
        assert!(page.rows[mem_sync].desc.is_empty());
        assert_eq!(page.scope_notes.get("ai.memory"), Some(&catalog::Scope::Synced));

        // M7 reverse: history syncs while assistant prefs are excluded -> `ai.memory` gets Device note.
        Settings::put("deviceSync.only.history", Some(json!(false)));
        Settings::put("deviceSync.only.assistant", Some(json!(true)));
        page.load();
        assert_eq!(page.scope_notes.get("ai.memory"), Some(&catalog::Scope::Device));

        // L4: Searching "saved note" shows the all-tabs view without mislabeling local notes as server-saved.
        Settings::put(crate::device_sync::ENABLED, Some(json!(false)));
        Settings::put("deviceSync.only.assistant", Some(json!(false)));
        page.search("saved note");
        assert_eq!(page.tab_id(), settings::page::AI);
        assert_ne!(page.section_desc(&row_of("section", String::new(), "Assistant memory", "", "")), "Saved with your account.");
        page.search("");

        // Backup & sync follows the switches live (Settings sync or Device sync).
        assert!(page.open_id(settings::page::BACKUP));
        assert_eq!(page.storage_statement.as_ref().map(|s| (s.icon, s.text.as_str())),
            Some((crate::ui::icons::MONITOR, "Kept on this computer.")));
        assert!(page.scope_notes.is_empty() && page.section_notes.is_empty());

        page.inbox_sync_supported = true;
        page.load();
        assert_eq!(page.storage_statement.as_ref().map(|s| (s.icon, s.text.as_str())),
            Some((crate::ui::icons::CLOUD, "Saved with your account, synced to your devices.")));
        assert!(page.scope_notes.is_empty() && page.section_notes.is_empty());

        Settings::put(crate::settings_sync::DISABLED_KEY, Some(json!(true)));
        page.load();
        assert_eq!(page.storage_statement.as_ref().map(|s| (s.icon, s.text.as_str())),
            Some((crate::ui::icons::MONITOR, "Kept on this computer.")));

        Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
        page.load();
        assert_eq!(page.storage_statement.as_ref().map(|s| (s.icon, s.text.as_str())),
            Some((crate::ui::icons::CLOUD, "Saved with your account, synced to your devices.")));
    }

    #[test]
    fn contacts_server_items_and_account_renamed_identity_section_keep_their_notes() {
        let _scope = settings::CacheScope::new();
        // M6: Contacts with server address books & categories (sync off) classifies them as Account,
        // NOT "Kept on this computer.".
        let mut page = Page::new(false, settings::Account::default());
        let cache = crate::server_settings::Shared::default();
        {
            let mut k = cache.lock().unwrap();
            k.books = vec![
                json!({"id":"b1", "name":"Personal", "isDefault":true}),
                json!({"id":"b2", "name":"Work", "isDefault":false}),
            ];
            k.contact_categories = Some(Ok(crate::contacts::categories::Snapshot::from_cards(vec![
                json!({"id":"k1", "addressBookIds":{"b1":true}, "keywords":{"Family":true, "Friends":true}}),
            ])));
        }
        page.srv = Some(cache.clone());
        assert!(page.open_id(settings::page::CONTACTS));
        page.server_ready = true;
        page.load();
        assert_eq!(page.storage_statement.as_ref().map(|s| (s.icon, s.text.as_str())),
            Some((crate::ui::icons::CLOUD, "Saved with your account.")));
        assert!(page.section_desc(&row_of("section", String::new(), "Contact list", "", ""))
            .starts_with("Kept on this computer."));

        // With 1 address book and 0 categories (2 local display prefs > 1 server book),
        // Address books is now a real section header above its white card, so the uniform
        // Account scope lifts to the Address books section description.
        {
            let mut k = cache.lock().unwrap();
            k.books.truncate(1);
            k.contact_categories = Some(Ok(crate::contacts::categories::Snapshot::from_cards(vec![
                json!({"id":"k1", "addressBookIds":{"b1":true}}),
            ])));
        }
        page.load();
        assert_eq!(page.storage_statement.as_ref().map(|s| (s.icon, s.text.as_str())),
            Some((crate::ui::icons::MONITOR, "Kept on this computer.")));
        let books_heading = page.rows.iter().find(|r| r.kind == "section" && r.label.starts_with("Address books"))
            .expect("Address books section header");
        assert!(page.section_desc(books_heading).starts_with("Saved with your account."),
            "Address books section should carry the account scope note: {}", page.section_desc(books_heading));

        // M8: Account page with one sending identity renames "Your addresses" -> "Email addresses",
        // yet the section note is preserved via its stable section_id.
        let mut acc_page = Page::new(false, settings::Account { email: "robin@example.test".into(), ..Default::default() });
        let acc_cache = crate::server_settings::Shared::default();
        {
            let mut k = acc_cache.lock().unwrap();
            k.identities = vec![json!({"id":"id1", "name":"Robin", "email":"robin@example.test"})];
        }
        acc_page.srv = Some(acc_cache);
        acc_page.server_ready = true;
        assert!(acc_page.open_id(settings::page::ACCOUNT));
        let renamed = acc_page.rows.iter().find(|r| r.kind == "section" && r.label == "Email addresses")
            .expect("single-identity Account section renamed to Email addresses");
        assert_eq!(renamed.key, account::IDENTITIES);
        assert!(acc_page.section_desc(renamed).starts_with("Saved with your account."),
            "renamed Email addresses section lost its note: {}", acc_page.section_desc(renamed));
    }

    #[test]
    fn folders_buttons_cards_and_real_writes_match_their_storage_scope() {
        let _scope = settings::CacheScope::new();
        let cache = crate::server_settings::Shared::default();
        {
            let mut k = cache.lock().unwrap();
            k.account = "robin".into();
            k.mailboxes = vec![
                json!({"id":"in", "name":"Inbox", "role":"inbox", "totalEmails":10, "unreadEmails":2, "isSubscribed":true}),
                json!({"id":"p", "name":"Projects", "role":null, "totalEmails":4, "unreadEmails":0, "isSubscribed":true}),
                json!({"id":"a", "name":"Archive", "role":"archive", "totalEmails":8, "unreadEmails":0, "isSubscribed":true}),
            ];
            k.tpl_state = 1;
            k.templates = vec![json!({"id":"t1", "name":"Weekly", "subject":"Status", "category":"Work"})];
            k.calendars = vec![json!({"id":"c1", "name":"Personal", "isVisible":true, "isDefault":true})];
            k.archived = vec![json!({"id":"r1", "subject":"Old mail", "from":[{"email":"a@example.test"}]})];
            k.sec.checked = true;
            k.sec.cap = Some("urn:stalwart:jmap");
            k.sec.password_session = true;
            k.sec.app_passwords = vec![crate::security::Credential {
                id: "a1".into(), description: "Phone".into(), created_at: None, expires_at: None, allowed_ips: vec![],
            }];
        }

        // M11 + M13: Folders & tags with default tags (7 local per-account tags) + 3 mailboxes and sync off:
        // page statement already covers local per-account storage, so Your folders adds no extra appearance note.
        let mut page = Page::new(false, settings::Account { email: "robin@example.test".into(), ..Default::default() });
        page.login = Some("robin".into());
        page.srv = Some(cache.clone());
        assert!(page.open_id(settings::page::FOLDERS));
        page.server_ready = true;
        page.load();
        assert_eq!(page.storage_statement.as_ref().map(|s| s.text.as_str()),
            Some("Kept on this computer for this account."));
        assert!(page.section_desc(&row_of("section", String::new(), "Standard folder roles", "", ""))
            .starts_with("Saved with your account."));
        let heading = page.rows.iter().find(|r| r.kind == "section" && r.key == folders::FOLDERS_HEADING).expect("Your folders heading");
        assert_eq!(heading.label, "Your folders  ·  3");
        assert_eq!(page.section_desc(heading),
            "Create, rename, move and delete folders. Click a folder icon to change it.");

        // M13: When server rows outnumber local rows (fewer tags) and sync is off, Folders says
        // "Saved with your account." and Your folders names what is local once in its section description;
        // folder cards themselves keep their plain message count (never prepending the storage note).
        crate::tags::save_for("robin", &[]);
        page.load();
        assert_eq!(page.storage_statement.as_ref().map(|s| s.text.as_str()),
            Some("Saved with your account."));
        let heading = page.rows.iter().find(|r| r.kind == "section" && r.key == folders::FOLDERS_HEADING).expect("Your folders heading");
        let full_local_desc = "Create, rename, move and delete folders. Click a folder icon to change it. Folder icons and counters are kept only on this computer.";
        assert_eq!(page.section_desc(heading), full_local_desc);
        // Verify the Your folders section description with its storage note wraps in full when
        // narrow (520x480) and at 150% text (content pane of 1280x800) without overflowing.
        {
            let mut gfx = crate::ui::settings_page::test_gfx();
            for (w, h, font_size) in [(520u32, 480u32, "medium"), (520, 480, "xx-large"), (956, 800, "xx-large")] {
                let mut m = Metrics::DEFAULT;
                m.apply_readability(&Settings::with_prefs(json!({"fontSize": font_size}).as_object().unwrap().clone()));
                let mut bmp = mdshared_text::Bitmap::new(w, h);
                let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
                page.draw_page(&mut p, &mdshared_ui::theme::LIGHT, Rect::new(0.0, 0.0, w as f32, h as f32), &m, false, &mut Animator::new());
                let hi = page.rows.iter().position(|r| r.kind == "section" && r.key == folders::FOLDERS_HEADING).expect("Your folders heading");
                let wrapped = page.rows.get(hi + 1).filter(|r| r.kind == "wrapped-help").expect("wrapped Your folders description");
                assert_eq!(wrapped.label, full_local_desc, "{w}x{h} {font_size}: full description must wrap");
                let hrect = page.row_rect_of(hi).unwrap();
                let count = wrapped.index.max(1) as usize;
                let last = page.row_rect_of(hi + count).unwrap();
                let needed = p.paragraph_height_wrapped(Face::Ui, 12.0, hrect.w, &wrapped.label, mdshared_ui::gfx::Wrap::Anywhere);
                assert!(hrect.y + 21.0 + needed <= last.bottom(),
                    "{w}x{h} {font_size}: wrapped description ({needed}px) overflows reserved space");
            }
        }
        let card = page.rows.iter().find(|r| r.kind == "folder-card" && r.key == "folder.counter:p")
            .expect("rendered folder-card for Projects");
        assert_eq!(card.desc, "4 messages");

        // Searching "move folder" produces the real production `folders.move:p` button row and classifies it as server Account.
        let mut search_rows = page.rows_of(&Settings::load(), settings::page::FOLDERS, &crate::ai::Config::load_local());
        page.add_folder_search_rows(&mut search_rows);
        let move_row = search_rows.iter().find(|r| r.key == "folders.move:p").expect("real folders.move:p row");
        assert_eq!(move_row.kind, "button");
        let loaded = Settings::load();
        let scopes = catalog::Scopes::new(&loaded, false, false);
        assert_eq!(scopes.row(move_row), Some(catalog::Scope::Account));

        // M13: Turning Device sync on switches the Your folders section description to the synced wording
        // (and excluding mail switches it back to local; when page statement already says synced, adds nothing).
        Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
        page.load();
        let heading = page.rows.iter().find(|r| r.kind == "section" && r.key == folders::FOLDERS_HEADING).expect("Your folders heading");
        assert_eq!(page.section_desc(heading),
            "Create, rename, move and delete folders. Click a folder icon to change it. Folder icons and counters are synced across your devices.");
        Settings::put("deviceSync.only.mail", Some(json!(true)));
        page.load();
        let heading = page.rows.iter().find(|r| r.kind == "section" && r.key == folders::FOLDERS_HEADING).expect("Your folders heading");
        assert_eq!(page.section_desc(heading),
            "Create, rename, move and delete folders. Click a folder icon to change it. Folder icons and counters are kept only on this computer.");
        Settings::put("deviceSync.only.mail", Some(json!(false)));
        crate::tags::save_for("robin", &crate::tags::defaults());
        page.load();
        assert_eq!(page.storage_statement.as_ref().map(|s| s.text.as_str()),
            Some("Saved with your account, synced to your devices."));
        let heading = page.rows.iter().find(|r| r.kind == "section" && r.key == folders::FOLDERS_HEADING).expect("Your folders heading");
        assert_eq!(page.section_desc(heading),
            "Create, rename, move and delete folders. Click a folder icon to change it.");
        Settings::put(crate::device_sync::ENABLED, Some(json!(false)));

        // L14: Recovery with listed restore buttons keeps no storage statement (restore actions do not decide it):
        // its line says which data it acts on.
        assert!(page.open_id(settings::page::RECOVERY));
        page.server_ready = true;
        page.load();
        assert!(page.rows.iter().any(|r| r.key == "server.restore:r1"));
        assert_eq!(page.storage_statement.as_ref().map(|s| s.text.as_str()), Some("Recoverable items live in your mail server\u{2019}s archive."));

        // L14: Password & sign-in with listed app-password / open / start action buttons does not invent or flip a statement.
        assert!(page.open_id(settings::page::SECURITY));
        page.server_ready = true;
        page.load();
        assert!(page.rows.iter().any(|r| r.key == "server.sec.revoke.app:a1"));
        assert_eq!(page.storage_statement, None);
        page.store = true;
        page.load();
        assert_eq!(page.storage_statement.as_ref().map(|s| (s.icon, s.text.as_str())),
            Some((crate::ui::icons::MONITOR, "Kept on this computer.")));
        page.store = false;

        // L12: Perform real production writes and verify they land in local prefs vs captured JMAP server requests.
        crate::mail::install_mailboxes("robin", "robin", vec![
            json!({"id":"p", "name":"Projects", "unreadEmails":0, "totalEmails":4}),
        ]);
        crate::ctxmenu::set_icon("p", "Star");
        crate::ctxmenu::set_count_mode("p", "all");
        crate::other_addresses::edit("robin", "me@other.test", true).unwrap();
        let saved = Settings::load();
        assert_eq!(crate::folders::appearance_map(saved.prefs.get(crate::folders::KEY_ICONS), "robin").and_then(|v| v["p"].as_str()), Some("Star"));
        assert_eq!(crate::folders::appearance_map(saved.prefs.get(crate::folders::KEY_COUNT_MODES), "robin").and_then(|v| v["p"].as_str()), Some("all"));
        assert_eq!(crate::other_addresses::from_prefs(&saved.prefs, "robin"), vec!["me@other.test"]);

        // L14: `other-address.remove:*` is a pure action button (None); `OTHER_ADDRESS_INPUT` classifies the section.
        let other_rows = page.other_address_rows(&saved, "robin");
        let remove_row = other_rows.iter().find(|r| r.key == "other-address.remove:me@other.test").expect("saved other address button");
        let add_input = other_rows.iter().find(|r| r.key == OTHER_ADDRESS_INPUT).expect("other address input");
        assert_eq!(remove_row.kind, "button");
        assert_eq!(scopes.row(remove_row), None);
        assert_eq!(scopes.row(add_input), Some(catalog::Scope::DeviceAccount));

        // Server writes: capture JMAP requests from real folder & server_settings writes.
        let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
        let sent_ref = sent.clone();
        let client = crate::jmap::Client::fake(
            "https://storage-audit.example.test",
            "robin",
            &[crate::calendar::CAL],
            move |calls| {
                sent_ref.lock().unwrap().push(calls.clone());
                let (method, args, tag) = (calls[0][0].as_str().unwrap(), &calls[0][1], &calls[0][2]);
                let updated: serde_json::Map<String, serde_json::Value> = args["update"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(k, _)| (k.clone(), serde_json::Value::Null))
                    .collect();
                Ok(vec![json!([method, {"updated": updated}, tag])])
            },
        );
        client.set_mailbox_subscribed("p", false).unwrap();
        client.move_mailbox("p", Some("in")).unwrap();
        let cal_job = crate::server_settings::edit("server.cal.visible:c1", &json!(false), &cache).expect("calendar visible job");
        cal_job(&client).unwrap();
        let calls = sent.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0][0][0], "Mailbox/set");
        assert_eq!(calls[0][0][1]["update"]["p"]["isSubscribed"], json!(false));
        assert_eq!(calls[1][0][0], "Mailbox/set");
        assert_eq!(calls[1][0][1]["update"]["p"]["parentId"], json!("in"));
        assert_eq!(calls[2][0][0], "Calendar/set");
        assert_eq!(calls[2][0][1]["update"]["c1"]["isVisible"], json!(false));
    }

    #[test]
    fn storage_statement_and_calendar_description_paint_within_bounds_across_sizes_and_themes() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let has_ink_in = |bmp: &mdshared_text::Bitmap, w: u32, h: u32, r: Rect, pal: &Palette| -> bool {
            let bg = [pal.page[2], pal.page[1], pal.page[0], 255];
            let x0 = (r.x.floor().max(0.0) as usize).min(w as usize);
            let x1 = (r.right().ceil().max(0.0) as usize).min(w as usize);
            let y0 = (r.y.floor().max(0.0) as usize).min(h as usize);
            let y1 = (r.bottom().ceil().max(0.0) as usize).min(h as usize);
            (y0..y1).any(|y| {
                let row = &bmp.pixels[(y * w as usize + x0) * 4..(y * w as usize + x1) * 4];
                row.as_chunks::<4>().0.iter().any(|&px| px != bg)
            })
        };

        // 1) Calendar: storage statement icon + text bounds separately, separation from subtitle & body,
        // left alignment, and wrapped Calendar section description at 520x480 / 150% in both themes.
        let mut cal_page = Page::new(false, settings::Account::default());
        assert!(cal_page.open_id(settings::page::CALENDAR));
        let cache = crate::server_settings::Shared::default();
        cache.lock().unwrap().calendars = vec![
            json!({"id":"c1", "name":"Personal", "color":"#2563eb", "isVisible":true, "isDefault":true, "sortOrder":1}),
            json!({"id":"c2", "name":"Work", "color":"#22c55e", "isVisible":true, "isDefault":false, "sortOrder":2}),
        ];
        cal_page.srv = Some(cache);
        cal_page.server_ready = true;
        cal_page.load();

        // 2) AI Assistant Memory & history: longer multi-line statement text bounds in both themes.
        let mut ai_page = Page::new(true, settings::Account { email: "robin@example.test".into(), ..Default::default() });
        ai_page.login = Some("robin".into());
        assert!(ai_page.open_id(settings::page::AI));
        ai_page.ai_view.tab = ai::Tab::Memory;
        ai_page.load();

        for dark in [false, true] {
            let pal = super::super::metrics::Colours::new(dark).pal;
            for (w, h, size) in [(520, 480, "medium"), (520, 480, "xx-large"), (1000, 700, "medium")] {
                let mut m = Metrics::DEFAULT;
                m.apply_readability(&Settings::with_prefs(json!({"fontSize": size}).as_object().unwrap().clone()));
                let area = Rect::new(0.0, 0.0, w as f32, h as f32);
                let zoom = m.text_scale;
                let pad = PAGE_PAD.min(area.w / zoom * 0.06).round();
                let expected_x = (pad - 3.0) * zoom;

                for (name, page) in [("calendar", &mut cal_page), ("ai_memory", &mut ai_page)] {
                    let mut bmp = mdshared_text::Bitmap::new(w, h);
                    bmp.clear(pal.page);
                    page.draw_page(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, area, &m, false, &mut Animator::new());
                    let body = page.body_rect();
                    let stmt = page.storage_rect;
                    let text_rect = page.storage_text_rect;
                    assert!(stmt.w > 0.0 && stmt.h > 0.0, "{name} dark={dark} {w}x{h} {size}: empty statement rect {stmt:?}");
                    assert!(text_rect.x > stmt.x + 10.0 * zoom && text_rect.w > 0.0,
                        "{name} dark={dark} {w}x{h} {size}: text rect should sit strictly right of icon ({text_rect:?} vs {stmt:?})");
                    assert!((stmt.x - expected_x).abs() <= 1.0,
                        "{name} dark={dark} {w}x{h} {size}: statement not left-aligned ({stmt:?} vs x={expected_x})");
                    assert!(stmt.y > 64.0 * zoom,
                        "{name} dark={dark} {w}x{h} {size}: statement overlaps subtitle ({stmt:?})");
                    // L5: Check painted ink inside the text-only rect (excluding the icon), clipped to the visible header.
                    let visible_text = Rect::new(text_rect.x, text_rect.y, text_rect.w, (body.y - text_rect.y).min(text_rect.h).max(0.0));
                    assert!(visible_text.h > 0.0, "{name} dark={dark} {w}x{h} {size}: statement text has no visible height");
                    assert!(has_ink_in(&bmp, w, h, visible_text, &pal),
                        "{name} dark={dark} {w}x{h} {size}: no ink painted inside statement text rect {visible_text:?}");
                    assert!(stmt.bottom() <= body.y + 1.0 || page.form_heading.together.is_some() || page.form_heading.overflow > 0.0,
                        "{name} dark={dark} {w}x{h} {size}: statement overlaps body ({stmt:?} vs {body:?}) with a header that does not scroll");

                    // M3 + L5: At 520x480 with 150% text, Calendar's combined section description wraps into
                    // reserved rows with ink inside its own bounds and stays clear of the New calendar row and first card.
                    if name == "calendar" && w == 520 && size == "xx-large" {
                        let heading_i = page.rows.iter().position(|r| r.kind == "section" && r.label.starts_with("Your calendars")).unwrap();
                        let help_i = heading_i + 1;
                        assert_eq!(page.rows[help_i].kind, "wrapped-help", "dark={dark}: Calendar section description should wrap at 520x480 xx-large");
                        assert!(page.rows[help_i].label.starts_with("Saved with your account. "));
                        let count = page.rows[help_i].index as usize;
                        // it starts under the heading's title, as every section's
                        // (`registry::heading_layout`), and goes on into its own rows
                        let heading = page.row_rect_of(heading_i).unwrap();
                        let first = scale_rect(Rect::new(heading.x, heading.y + 21.0, heading.w, heading.h), zoom);
                        let last = scale_rect(page.row_rect_of(help_i + count - 1).unwrap(), zoom);
                        let desc_rect = Rect::new(first.x, first.y, first.w, last.bottom() - first.y);
                        assert!(has_ink_in(&bmp, w, h, desc_rect, &pal), "dark={dark}: no ink painted inside wrapped Calendar description {desc_rect:?}");
                        // then New calendar, the box's first row (its label may stand above it), then the calendars
                        let new_i = page.rows.iter().position(|r| r.key == calendar::NEW).unwrap();
                        assert!(page.rows[help_i + count..new_i].iter().all(|r| r.kind == "wrapped-label"), "dark={dark}: New calendar follows the description");
                        let new_rect = scale_rect(page.row_rect_of(help_i + count).unwrap(), zoom);
                        assert!(new_rect.y >= last.bottom() - 1.0, "dark={dark}: New calendar overlaps wrapped description ({new_rect:?} vs {last:?})");
                        let card_i = page.rows.iter().position(|r| r.kind == "calendar-card").unwrap();
                        let card_rect = scale_rect(page.row_rect_of(card_i).unwrap(), zoom);
                        assert!(card_rect.y >= scale_rect(page.row_rect_of(new_i).unwrap(), zoom).bottom() - 1.0, "dark={dark}: first calendar card overlaps New calendar ({card_rect:?})");
                    }
                }
            }
        }
    }

    #[test]
    fn storage_statement_icon_ink_bounds_cover_cloud_and_monitor() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut page = Page::new(false, settings::Account::default());
        assert!(page.open_id(settings::page::CALENDAR));

        for (sync_on, expected_icon, expected_text) in [
            (true, crate::ui::icons::CLOUD, "Saved with your account, synced to your devices."),
            (false, crate::ui::icons::MONITOR, "Kept on this computer."),
        ] {
            Settings::put(crate::device_sync::ENABLED, Some(json!(sync_on)));
            page.load();
            assert_eq!(
                page.storage_statement.as_ref().map(|s| (s.icon, s.text.as_str())),
                Some((expected_icon, expected_text)),
            );
            for dark in [false, true] {
                let pal = super::super::metrics::Colours::new(dark).pal;
                let bg = [pal.page[2], pal.page[1], pal.page[0], 255];
                for size in ["medium", "xx-large"] {
                    let mut m = Metrics::DEFAULT;
                    m.apply_readability(&Settings::with_prefs(json!({"fontSize": size}).as_object().unwrap().clone()));
                    let (w, h) = (560u32, 480u32);
                    let mut bmp = mdshared_text::Bitmap::new(w, h);
                    bmp.clear(pal.page);
                    page.draw_page(
                        &mut Painter::new(&mut bmp, &mut gfx, 1.0),
                        &pal,
                        Rect::new(0.0, 0.0, w as f32, h as f32),
                        &m,
                        false,
                        &mut Animator::new(),
                    );
                    let zoom = m.text_scale;
                    let stmt = page.storage_rect;
                    let text_rect = page.storage_text_rect;
                    let x0 = (stmt.x.floor().max(0.0) as usize).min(w as usize);
                    let x1 = (text_rect.x.floor().max(0.0) as usize).min(w as usize);
                    let y0 = (stmt.y.floor().max(0.0) as usize).min(h as usize);
                    let y1 = (stmt.bottom().ceil().max(0.0) as usize).min(h as usize);
                    let (mut ix0, mut iy0, mut ix1, mut iy1) = (usize::MAX, usize::MAX, 0usize, 0usize);
                    let mut ink = 0usize;
                    for y in y0..y1 {
                        for x in x0..x1 {
                            let off = (y * w as usize + x) * 4;
                            if bmp.pixels[off..off + 4] != bg {
                                ix0 = ix0.min(x); iy0 = iy0.min(y);
                                ix1 = ix1.max(x); iy1 = iy1.max(y);
                                ink += 1;
                            }
                        }
                    }
                    assert!(ink > 0, "sync={sync_on} dark={dark} {size}: no ink in storage statement icon area");
                    let iw = (ix1 - ix0 + 1) as f32 / zoom;
                    let ih = (iy1 - iy0 + 1) as f32 / zoom;
                    assert!(iw >= 9.0, "sync={sync_on} dark={dark} {size}: icon ink width {iw:.2}px too narrow (expected full icon >= 9px, ink_px={ink})");
                    assert!(ih >= 6.5, "sync={sync_on} dark={dark} {size}: icon ink height {ih:.2}px too short (expected >= 6.5px, ink_px={ink})");
                }
            }
        }
    }

    #[test]
    fn saved_ai_note_text_changes_the_rendered_action_help() {
        let _scope = settings::CacheScope::new();
        let mut page = Page::new(true, settings::Account::default());
        assert!(page.open_id(settings::page::AI));
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pal = super::super::metrics::Colours::new(false).pal;
        let mut render = |note| {
            let row = row_of("memory-note", "memory.delete.0".into(), "Saved note", note, note);
            assert_eq!(action_help(&row), note);
            page.set_form_rows(vec![row]);
            let mut bmp = mdshared_text::Bitmap::new(600, 130);
            bmp.clear(pal.page);
            page.form.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, Rect::new(0.0, 0.0, 600.0, 130.0), false);
            bmp.pixels
        };
        assert_ne!(render("Always use short paragraphs."), render("Send the report on Monday."));
    }

    #[test]
    fn account_chooser_is_fixed_and_available_in_search_with_two_accounts() {
        let _scope = settings::CacheScope::new();
        let mut page = Page::new(false, settings::Account { email: "robin@example.test".into(), ..Default::default() });
        page.managed_accounts = (0..2).map(|i| row_of("account-card", format!("accounts.remove.{i}"), "", "", "")).collect();
        assert!(page.open_id(settings::page::FOLDERS));
        let mut bitmap = mdshared_text::Bitmap::new(900, 320);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pal = super::super::metrics::Colours::new(false).pal;
        let mut anim = Animator::new();
        let mut draw = |page: &mut Page| page.draw_page(&mut Painter::new(&mut bitmap, &mut gfx, 1.0), &pal,
            Rect::new(0.0, 0.0, 900.0, 320.0), &Metrics::DEFAULT, true, &mut anim);
        draw(&mut page);
        let chooser = page.header_account_anchor().unwrap();
        assert!(page.row_by_key(settings::page::FOLDERS, "settings.account").is_none());
        let body = page.form.body_rect();
        assert!(chooser.bottom() < body.y);
        assert!(page.wheel(body.cx(), body.cy(), 1000.0));
        draw(&mut page);
        assert_eq!(page.header_account_anchor(), Some(chooser));
        assert_eq!(page.press(chooser.cx(), chooser.cy(), Mods::default(), 1), Act::Redraw);
        assert_eq!(page.release(chooser.cx(), chooser.cy()), Act::Button("settings.account".into()));
        assert_eq!(page.key(&KeyName::Tab, Mods::default(), None), Act::Redraw);
        assert!(!page.account_heading.focused);
        assert_eq!(page.key(&KeyName::Tab, Mods { shift: true, ..Mods::default() }, None), Act::Redraw);
        assert!(page.account_heading.focused);
        assert_eq!(page.key(&KeyName::Enter, Mods::default(), None), Act::Button("settings.account".into()));

        page.search("show tags as a tree");
        assert_eq!(page.tab_id(), settings::page::FOLDERS);
        draw(&mut page);
        assert_eq!(page.header_account_anchor(), Some(chooser));
        page.managed_accounts.truncate(1);
        draw(&mut page);
        assert!(page.header_account_anchor().is_none());

        page.managed_accounts.push(row_of("account-card", "accounts.remove.1".into(), "", "", ""));
        page.search("");
        assert!(page.open_id(settings::page::CONTACTS));
        assert!(!page.rows.iter().any(|row| row.key == "settings.account"));
        draw(&mut page);
        let chooser = page.header_account_anchor().unwrap();
        assert!(chooser.bottom() < page.form.body_rect().y);
        page.search("import contacts");
        assert_eq!(page.tab_id(), settings::page::CONTACTS);
        draw(&mut page);
        assert_eq!(page.header_account_anchor(), Some(chooser));
    }

    #[test]
    fn search_reveals_the_form_row_when_the_source_contains_an_undrawn_row() {
        let mut page = Page::new(false, settings::Account::default());
        page.query = "needle".into();
        page.reveal_match = true;
        page.set_form_rows(vec![
            row_of("info", String::new(), "Undrawn", "", ""),
            row_of("toggle", "first".into(), "First", "", ""),
            row_of("toggle", "needle".into(), "Needle", "", ""),
        ]);
        assert!(page.form.focus_row(page.control_id(1)));
        let mut bitmap = mdshared_text::Bitmap::new(900, 720);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pal = super::super::metrics::Colours::new(false).pal;
        page.draw_page(&mut Painter::new(&mut bitmap, &mut gfx, 1.0), &pal,
            Rect::new(0.0, 0.0, 900.0, 720.0), &Metrics::DEFAULT, true, &mut Animator::new());
        assert_eq!(page.form.focus_id(), Some(page.control_id(2)));
    }

    #[test]
    fn dependent_rows_keep_their_geometry_and_leave_keyboard_focus_when_off() {
        let _scope = settings::CacheScope::new();
        let mut page = Page::new(false, settings::Account::default());
        assert!(page.open_id("calendar"));
        let child = page.row_by_key("calendar", "calendarDayEndHour").unwrap();
        let parent = page.row_by_key("calendar", "calendarLimitHours").unwrap();
        assert!(parent < child);
        let child_id = form_row(page.control_id(child), &page.rows[child]).unwrap().id().unwrap();
        assert!(page.form.disabled_reason(child_id).unwrap().contains("Limit visible hours"));
        assert!(!page.form.focus_row(child_id));
        for key in ["calendarDayStartHour", "workday:1"] {
            assert!(!page.disabled.contains(key), "{key} still affects the calendar");
        }
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut bmp = mdshared_text::Bitmap::new(900, 720);
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        let rect = Rect::new(0.0, 0.0, 900.0, 720.0);
        page.form.layout(&mut painter, rect);
        let before = (0..page.form.rows().len()).map(|i| page.form.rect_of_row(i)).collect::<Vec<_>>();
        assert_eq!(page.apply(parent as u32, FormValue::Bool(true)), Act::Applied("calendarLimitHours".into()));
        page.form.layout(&mut painter, rect);
        let after = (0..page.form.rows().len()).map(|i| page.form.rect_of_row(i)).collect::<Vec<_>>();
        assert_eq!(before, after);
        assert!(page.form.disabled_reason(child_id).is_none());
        assert!(page.form.focus_row(child_id));
        page.apply(parent as u32, FormValue::Bool(false));
        assert_ne!(page.form.focus_id(), Some(child_id));
    }

    #[test]
    fn system_notification_toggle_leaves_independent_rows_usable() {
        use crate::notify::{DEVICE_KEY, PREVIEW_KEY, TONE_KEY};
        let _scope = settings::CacheScope::new();
        let (mut page, master) = page_with(DEVICE_KEY);
        page.apply(master as u32, FormValue::Bool(false));
        for key in ["emailNotificationsEnabled", "emailNotificationSound", "pushNotifyInboxOnly",
            "calendarNotificationsEnabled", "calendarNotificationSound", "faviconUnreadBadge",
            "unreadBadgeAllAccounts", "doNotDisturb"] {
            let i = page.row_by_key("notifications", key).unwrap();
            let id = form_row(page.control_id(i), &page.rows[i]).unwrap().id().unwrap();
            assert!(page.form.focus_row(id), "{key}");
        }
        assert!(page.disabled.contains(PREVIEW_KEY), "the preview needs system notifications");
        assert!(catalog::dependency(TONE_KEY).is_none());
        let tone = page.row_by_key("notifications", TONE_KEY).unwrap();
        assert!(form_row(page.control_id(tone), &page.rows[tone]).unwrap().id().is_some_and(|id| page.form.focus_row(id)), "the tone stays usable");
        assert!(catalog::dependency("server.vacation.forwardKeep").is_none());
    }

    #[test]
    fn page_aliases_reveal_a_control_without_filtering_the_page() {
        let mut p = Page::new(true, settings::Account::default());
        for (alias, key) in [("retention", "retentionTrashDays"), ("admin", "admin.key")] {
            assert!(p.open_id(alias));
            assert!(p.query.is_empty());
            assert!(p.row_by_key(p.tab_id(), key).is_some());
            assert_eq!(p.security_focus.as_deref(), Some(key));
        }
    }

    #[test]
    fn moved_settings_keep_row_links() {
        let mut page = Page::new(false, settings::Account::default());
        for (link, destination, key) in [
            ("accessibility/mailTextScale", settings::page::ACCESSIBILITY, "mailTextScale"),
            ("appearance/fontSize", settings::page::ACCESSIBILITY, "fontSize"),
            ("accessibility/toastDuration", settings::page::ACCESSIBILITY, "toastDuration"),
            ("notifications/toastDuration", settings::page::ACCESSIBILITY, "toastDuration"),
            ("reading/plainTextFont", settings::page::ACCESSIBILITY, "plainTextFont"),
            ("composing/sendConfirmation", settings::page::ACCESSIBILITY, "sendConfirmation"),
            ("composing/signaturePosition", settings::page::COMPOSING, "signaturePosition"),
            ("addresses/signaturePosition", settings::page::COMPOSING, "signaturePosition"),
            ("addresses/subAddressDelimiter", settings::page::ACCOUNT, "subAddressDelimiter"),
            ("retention/confirmDelete", settings::page::ACCESSIBILITY, "confirmDelete"),
            ("message_list/confirmDelete", settings::page::ACCESSIBILITY, "confirmDelete"),
            ("message_list/showRowActionButton", settings::page::ACCESSIBILITY, "showRowActionButton"),
            ("retention/retentionTrashDays", settings::page::MESSAGE_LIST, "retentionTrashDays"),
            ("privacy/externalContentPolicy", settings::page::PRIVACY, "externalContentPolicy"),
        ] {
            assert!(page.open_id(link), "{link}");
            assert_eq!(page.tab_id(), destination, "{link}");
            assert!(page.rows.iter().any(|row| row.key == key), "{link}: {:?}", page.rows);
        }
    }

    #[test]
    fn api_keys_and_encryption_at_rest_show_and_are_found() {
        // they waited for an advanced flag nothing in this app sets: hidden for everyone
        let acc = settings::Account::default();
        let mut p = Page::new(false, acc);
        let srv: crate::server_settings::Shared = Default::default();
        {
            let mut k = srv.lock().unwrap();
            k.sec.cap = Some("urn:stalwart:jmap");
            (k.sec.api_keys_available, k.sec.crypto_available) = (true, true);
        }
        p.srv = Some(srv.clone());
        assert!(p.open_id(settings::page::SECURITY));
        let labels = |p: &Page| p.rows.iter().filter(|r| r.kind == "section").map(|r| r.label.clone()).collect::<Vec<_>>();
        for l in ["App passwords", "API keys", "Encryption at rest", "Public keys"] { assert!(labels(&p).contains(&l.to_string()), "{l}: {:?}", labels(&p)); }
        // the settings search finds them (server rows count, not only the schema's)
        p.search("api keys");
        assert_eq!(p.tab_id(), settings::page::SECURITY);
        assert!(labels(&p).contains(&"API keys".to_string()), "{:?}", labels(&p));
        p.search("encryption at rest");
        assert_eq!(p.tab_id(), settings::page::SECURITY);
        // without a server (the demo): shown, unavailable, with why
        let demo = crate::server_settings::offline_rows("security").unwrap();
        let unavailable: Vec<_> = demo.iter().filter(|r| r.kind == "value").map(|r| (r.label.as_str(), r.text.as_str())).collect();
        assert_eq!(unavailable, [("API keys", "Needs a server"), ("Encryption at rest", "Needs a server")]);
        // drawn as read-only values (Form row marks): no control, so no keyboard stop and no press
        let mut q = Page::new(false, settings::Account::default());
        assert!(q.open_id(settings::page::SECURITY));
        let values: Vec<u32> = q.form.rows().iter().filter_map(|r| match r { Row::Text { id, .. } if id & VALUE_ID != 0 => Some(*id), _ => None }).collect();
        assert!(!values.is_empty(), "the offline rows are values");
        for id in values { assert!(!q.form.focus_row(id), "a value row takes no keyboard"); }
        assert!(crate::server_settings::offline_rows("general").is_none());
    }

    #[test]
    fn the_folders_page_shows_the_tag_tree_switch() {
        // the server's folder rows replace the schema's page for "organize", so the tag rows
        // (Bulwark's Email tags section) are carried over; they used to be read and never shown
        let prefs = Settings::with_prefs(Default::default());
        let cfg = crate::ai::Config::default();
        let acc = settings::Account::default();
        for rows in [prefs.rows("folders", &cfg, &acc),
                     crate::app::with_server_rows(&prefs, &crate::server_settings::demo_identities(), "organize", prefs.source_rows("organize", &cfg, &acc))]
        {
            let i = rows.iter().position(|r| r.key == "nestedTags").expect("the switch is on the Folders page");
            assert_eq!(rows[i].label, "Show tags as a tree");
            assert_eq!(rows[i].kind, "toggle");
            assert_eq!(rows[i - 1].label, "Email tags", "in the section of the other tag rows");
            assert!(matches!(form_row(i as u32, &rows[i]), Some(Row::Toggle { .. })));
        }
        // a live page: the server's folders follow it, and the switch still shows
        let mut p = Page::new(false, acc);
        assert!(p.open_id("folders"));
        assert!(p.rows.iter().any(|r| r.key == "nestedTags"), "{:?}", p.rows.iter().map(|r| (r.kind.clone(), r.key.clone(), r.label.clone())).collect::<Vec<_>>());
    }

    /// The page showing `key`, and the row's index.
    fn page_with(key: &str) -> (Page, usize) {
        let mut p = Page::new(false, settings::Account::default());
        for id in p.tabs.iter().map(|t| t.id.clone()).collect::<Vec<_>>() {
            p.open_id(&id);
            if let Some(i) = p.rows.iter().position(|r| r.key == key) { return (p, i); }
        }
        panic!("no page shows {key}");
    }

    #[test]
    fn a_wrong_retention_stays_in_its_field_with_an_error_and_writes_nothing() {
        let _scope = crate::settings::CacheScope::new();
        let (mut p, i) = page_with("retentionTrashDays");
        assert_eq!(p.apply(i as u32, FormValue::Text("30".into())), Act::Applied("retentionTrashDays".into()));
        for bad in ["abc", "99999", "-5"] {
            let i = p.rows.iter().position(|r| r.key == "retentionTrashDays").unwrap();
            assert_eq!(p.apply(i as u32, FormValue::Text(bad.into())), Act::Redraw, "{bad}");
            assert!(p.field_error("retentionTrashDays").is_some());
            assert_eq!(p.rows[i].text, bad, "the typed text stays");
            assert_eq!(Settings::load().int("retentionTrashDays", 0), 30, "nothing written, nothing clamped");
        }
        // the text survives a rebuild of the page (another row changed)
        p.load();
        let i = p.rows.iter().position(|r| r.key == "retentionTrashDays").unwrap();
        assert_eq!(p.rows[i].text, "-5");
        assert!(p.field_error("retentionTrashDays").is_some());
        // a good value commits and clears the error
        assert_eq!(p.apply(i as u32, FormValue::Text("45".into())), Act::Applied("retentionTrashDays".into()));
        assert_eq!(p.field_error("retentionTrashDays"), None);
        assert_eq!(Settings::load().int("retentionTrashDays", 0), 45);
        // a page change drops a refused text
        let i = p.rows.iter().position(|r| r.key == "retentionTrashDays").unwrap();
        p.apply(i as u32, FormValue::Text("x".into()));
        let here = p.tab_id().to_string();
        let other = p.tabs.iter().map(|t| t.id.clone()).find(|t| *t != here).unwrap();
        p.open_id(&other);
        p.open_id(&here);
        assert_eq!(p.field_error("retentionTrashDays"), None);
    }

    #[test]
    fn leaving_a_page_with_refused_text_says_it_was_not_saved() {
        let _scope = crate::settings::CacheScope::new();
        let (mut p, i) = page_with("subAddressDelimiter");
        let here = p.tab_id().to_string();
        let other = p.tabs.iter().map(|t| t.id.clone()).find(|t| *t != here).unwrap();
        // typed and left by a page change: flushed, refused, and said
        p.pending = Some(Typed { id: i as u32, key: "subAddressDelimiter".into(), tab: here.clone(), text: "ab".into() });
        p.open_id(&other);
        assert!(matches!(p.take_deferred().as_slice(), [Act::Say(m)] if m.contains("not saved") && m.contains("delimiter")));
        assert_eq!(Settings::load().str("subAddressDelimiter", ""), "");
        // refused in place, then left one pane wide by Back
        p.open_id(&here);
        let i = p.rows.iter().position(|r| r.key == "subAddressDelimiter").unwrap();
        p.apply(i as u32, FormValue::Text("ab".into()));
        assert!(p.take_deferred().is_empty(), "inline only while on the page");
        p.show_list();
        assert!(matches!(p.take_deferred().as_slice(), [Act::Say(_)]));
        assert_eq!(p.field_error("subAddressDelimiter"), None);
        // left by a search that opens another page
        p.open_id(&here);
        let i = p.rows.iter().position(|r| r.key == "subAddressDelimiter").unwrap();
        p.apply(i as u32, FormValue::Text("ab".into()));
        let label = p.tabs.iter().find(|t| t.id == other).unwrap().label.clone();
        p.search(&label);
        if p.tab_id() != here { assert!(matches!(p.take_deferred().as_slice(), [Act::Say(_)])); }
        assert!(p.refused.iter().all(|x| x.tab == p.tab_id()));
    }

    #[test]
    fn escape_in_a_refused_field_puts_the_saved_value_back() {
        let _scope = crate::settings::CacheScope::new();
        let (mut p, i) = page_with("retentionJunkDays");
        assert!(matches!(p.apply(i as u32, FormValue::Text("7".into())), Act::Applied(_)));
        p.apply(i as u32, FormValue::Text("5000".into()));
        assert_eq!(p.rows[i].text, "5000");
        assert!(p.form.focus_row(p.control_id(i)));
        p.key(&KeyName::Escape, Mods::default(), None);
        assert_eq!(p.field_error("retentionJunkDays"), None);
        assert_eq!(p.rows[i].text, "7");
        assert!(p.take_deferred().is_empty());
    }

    #[test]
    fn a_wrong_delimiter_is_said_under_its_field_not_in_a_toast() {
        let _scope = crate::settings::CacheScope::new();
        let (mut p, i) = page_with("subAddressDelimiter");
        assert_eq!(p.apply(i as u32, FormValue::Text("ab".into())), Act::Redraw);
        assert_eq!(p.field_error("subAddressDelimiter"), Some("Enter one delimiter character, such as + or -."));
        assert_eq!(p.rows[i].text, "ab");
        assert!(p.form.rows().iter().any(|r| r.id() == Some(p.control_id(i))));
        p.discard_unsaved();
        assert_eq!(p.field_error("subAddressDelimiter"), None);
        assert!(matches!(p.apply(i as u32, FormValue::Text("-".into())), Act::Applied(_)));
    }

    #[test]
    fn every_control_row_on_every_page_declares_a_commit_model() {
        let _scope = crate::settings::CacheScope::new();
        let mut p = Page::new(false, settings::Account::default());
        for id in p.tabs.iter().map(|t| t.id.clone()).collect::<Vec<_>>() {
            p.open_id(&id);
            for (i, r) in p.rows.iter().enumerate() {
                let control = form_row(i as u32, r).and_then(|row| row.id()).is_some() && !matches!(r.kind.as_str(), "value" | "meter");
                assert_eq!(commit::of(r).is_some(), control, "{id}: {} ({})", r.key, r.kind);
                // a toggle or a choice outside a saved section applies at once; text is a field or a form
                match r.kind.as_str() {
                    "toggle" | "select" if !r.key.starts_with("ai.") && !r.key.starts_with("server.vacation.") && !r.key.starts_with("tag.new") && !r.key.starts_with("server.ident.f.") && !r.key.starts_with("server.rule.") =>
                        assert_eq!(commit::of(r), Some(commit::Commit::Immediate), "{id}: {}", r.key),
                    "text" | "password" => assert_ne!(commit::of(r), Some(commit::Commit::Immediate), "{id}: {}", r.key),
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn the_folders_page_makes_renames_and_deletes_tags() {
        let _scope = crate::settings::CacheScope::new();
        let login = "tag-page-login";
        let mut p = Page::new(false, settings::Account::default());
        p.login = Some(login.into());
        assert!(p.open_id("folders"));
        // Search lists each tag with its Edit button (the page's own editor): never a second,
        // editable copy of the names or of the New tag form (flows H05)
        p.search("folders & tags");
        let at = |p: &Page, k: &str| p.rows.iter().position(|r| r.key == k);
        // a fresh account starts with the seven colour tags (Bulwark's): the section lists them
        assert!(at(&p, crate::settings::TAG_NEW_NAME).is_none());
        assert!(at(&p, crate::settings::TAG_NEW_COLOUR).is_none());
        assert!(at(&p, crate::settings::TAG_NEW_CREATE).is_none());
        let fresh = crate::tags::defs_for(login);
        assert_eq!(fresh.len(), 7);
        assert!(at(&p, "folders.tag.edit:red").is_some() && at(&p, "folders.tag.edit:pink").is_some());
        assert!(!p.rows.iter().any(|r| r.key.starts_with("tag.rename:")));
        // a tag, then one nested under it
        p.tag_name = "Work".into();
        p.tag_colour = "teal".into();
        assert_eq!(p.create_tag().unwrap(), "work");
        assert_eq!(p.rows.iter().filter(|r| r.key.ends_with(":work")).count(), 1);
        p.tag_name = "Work/Clients".into();
        assert_eq!(p.create_tag().unwrap(), "work/clients");
        p.tag_name = "Work/Budget".into();
        assert_eq!(p.create_tag().unwrap(), "work/budget");
        let mine = |login: &str| crate::tags::defs_for(login).into_iter()
            .filter(|t| t.id == "work" || t.id == "work/clients" || t.id == "work/budget").collect::<Vec<_>>();
        assert_eq!(mine(login).iter().map(|t| (t.id.as_str(), t.label.as_str(), t.color.as_str())).collect::<Vec<_>>(),
            vec![("work", "Work", "teal"), ("work/clients", "Clients", "teal"), ("work/budget", "Budget", "teal")]);
        // Identical leaf names can share the table without sharing a path or an edit value.
        p.tag_name = "Home/Clients".into();
        assert_eq!(p.create_tag().unwrap(), "home/clients");
        for (id, path) in [("work/clients", "Work / Clients"), ("home/clients", "home / Clients")] {
            let row = &p.rows[at(&p, &format!("folders.tag.edit:{id}")).unwrap()];
            assert_eq!((&*row.label, &*row.text), (path, "Edit"));
            assert_eq!(crate::tags::defs_for(login).iter().find(|t| t.id == id).map(|t| t.label.as_str()), Some("Clients"));
        }
        // a name taken at that level is refused, and the typed name stays for a correction
        p.tag_name = "work/CLIENTS".into();
        assert!(p.create_tag().is_err());
        assert_eq!(p.tag_name, "work/CLIENTS");
        assert_eq!(crate::tags::defs_for(login).len(), 11);
        // rename and colour through a tag's rename row (saved at once)
        let rename = row_of("text", "tag.rename:work/clients".into(), "", "", "");
        // a sibling has that name: said under the field (the field model), which keeps the text
        assert_eq!(p.tag_apply(&rename, FormValue::Text("Budget".into())), Act::Redraw);
        assert!(p.field_error("tag.rename:work/clients").is_some());
        assert_eq!(p.refused_text("tag.rename:work/clients"), Some("Budget"));
        assert_eq!(crate::tags::defs_for(login).iter().find(|t| t.id == "work/clients").map(|t| t.label.as_str()), Some("Clients"));
        assert!(matches!(p.tag_apply(&rename, FormValue::Text("Customers".into())), Act::Applied(_)));
        assert_eq!(p.field_error("tag.rename:work/clients"), None);
        assert_eq!(crate::tags::defs_for(login).iter().find(|t| t.id == "work/clients").map(|t| t.label.as_str()), Some("Customers"));
        assert!(matches!(p.tag_menu_pick(login, "work", 4), Act::Applied(_)));
        assert!(matches!(p.tag_menu_pick("other-login", "work", usize::MAX), Act::None));
        assert_eq!(p.tag_menu_pick(login, "work", usize::MAX), Act::Button("tag.delete:work".into()));
        assert_eq!(crate::tags::defs_for(login).iter().find(|t| t.id == "work").map(|t| t.color.clone()), Some(crate::tags::PALETTE[4].to_string()));
        // delete (the window asks, then removes): the tag leaves the page's list only
        let mut defs = crate::tags::defs_for(login);
        crate::tags::remove(&mut defs, "work/clients").unwrap();
        crate::tags::remove(&mut defs, "work/budget").unwrap();
        crate::tags::remove(&mut defs, "work").unwrap();
        crate::tags::save_for(login, &defs);
        p.load();
        assert!(at(&p, "folders.tag.edit:work").is_none());
        assert!(at(&p, "folders.tag.edit:red").is_some(), "the colour tags are still there");
    }

    #[test]
    fn the_storage_meter_is_a_row_with_its_bar() {
        let _scope = settings::CacheScope::new();
        // the meter row was built (server_settings quota_rows) but form_row dropped it
        let srv = crate::server_settings::demo_identities();
        srv.lock().unwrap().quota = crate::ui::demo::mail_quota_objects(0);
        let rows = crate::server_settings::rows("account", &srv, &Settings::with_prefs(Default::default())).unwrap();
        let m = rows.iter().find(|r| r.kind == "meter").expect("the meter row");
        assert_eq!((m.label.as_str(), m.desc.as_str(), m.index), ("Storage usage", "2.1 GB of 10 GB used", 21));
        assert!(matches!(form_row(3, m), Some(Row::Action { .. })));
        assert_eq!(action_help(m), "2.1 GB of 10 GB used");
        // 220 px at the row's right, 4 px high, centred; none without a limit
        let r = Rect::new(100.0, 40.0, 700.0, 56.0);
        assert_eq!(meter_bar(r, 21), Some(Rect::new(800.0 - 14.0 - 220.0, 66.0, 220.0, 4.0)));
        assert_eq!(meter_bar(r, -1), None);
        // on the page: in the account's card, right above the server (settings-accounts mockup)
        let mut p = Page::new(false, settings::Account { email: "robin@example.com".into(), server: "Demo".into(), auth: "None".into(), ..settings::Account::default() });
        p.srv = Some(srv);
        assert!(p.open_id("account"));
        let at = |l: &str| p.rows.iter().position(|r| r.label == l).unwrap_or(usize::MAX);
        assert_eq!(at("Storage usage") + 1, at("Mail server"), "{:?}", p.rows.iter().map(|r| r.label.clone()).collect::<Vec<_>>());
    }

    #[test]
    fn a_dropped_script_save_clears_only_its_own_editor() {
        let mut p = Page::new(false, settings::Account::default());
        p.rows = vec![SettingRow { kind: "textarea".into(), key: "server.sieve.text".into(), label: "Script".into(), text: "keep;".into(), ..Default::default() }];
        assert_eq!(p.open_lines(0), Act::Redraw);
        assert!(matches!(p.close_lines(true), Act::Server(..)));
        let first = p.lines.as_ref().unwrap().saving.clone().unwrap();
        assert!(p.finish_script_save(&first, None));
        assert_eq!(p.lines.as_ref().unwrap().area.text(), "keep;");
        assert!(matches!(p.close_lines(true), Act::Server(..)));
        let second = p.lines.as_ref().unwrap().saving.clone().unwrap();
        assert!(!p.finish_script_save(&first, None));
        assert!(p.finish_script_save(&second, Some("keep;")));
        assert!(p.lines.is_none());
    }

    #[test]
    fn server_rows_wait_for_the_server() {
        let acc = settings::Account::default();
        let mut p = Page::new(false, acc);
        assert!(p.open_id("vacation"));
        assert_eq!(p.tab_id(), "vacation");
        p.srv = Some(Default::default());
        p.rows = vec![SettingRow { kind: "toggle".into(), key: "server.vacation.isEnabled".into(), label: "Automatic reply".into(), ..Default::default() }];
        assert!(p.waits_for_server());
        assert_eq!(p.apply(0, FormValue::Bool(true)), Act::Say(SERVER_WAIT.into()));
        p.rows = vec![SettingRow { kind: "rule".into(), key: "r1".into(), label: "Rule".into(), ..Default::default() }];
        assert_eq!(p.apply(0, FormValue::Bool(false)), Act::Say(SERVER_WAIT.into()));
        // read since shown: the change goes to the window
        p.server_ready = true;
        p.rows = vec![SettingRow { kind: "rule".into(), key: "r1".into(), label: "Rule".into(), ..Default::default() }];
        assert_eq!(p.apply(0, FormValue::Bool(false)), Act::Server("server.rule.toggle:r1".into(), json!(false)));
        // another page shown: it waits again
        assert!(p.open_id("organize"));
        assert_eq!(p.tab_id(), "folders");
        assert!(p.waits_for_server());
    }

    #[test]
    fn own_client_and_jmap_security_fail_independently() {
        use crate::{jmap::Client, security, server_settings};
        for local_ok in [false, true] {
            let mut client = Client::fake("http://127.0.0.1:1", "a", &[], move |calls| {
                if calls[0][0] == "x:AccountPassword/get" {
                    if local_ok { return Err("JMAP security unavailable".into()); }
                    return Ok(vec![
                        json!(["x:AccountPassword/get", {"list": [{}]}, "0"]),
                        json!(["x:AppPassword/query", {"ids": []}, "1"]),
                        json!(["x:ApiKey/query", {"ids": []}, "2"]),
                    ]);
                }
                Err("Fixture does not offer this method.".into())
            });
            client.session["accounts"]["a"]["accountCapabilities"][security::CAPABILITIES[0]] = json!({});
            let login = client.login_descriptor(&client.base, &client.username).new();
            client.bind_login(login, false);
            let mut page = Page::new(false, settings::Account::default());
            assert!(page.open_id(settings::page::SECURITY));
            let cache = server_settings::Shared::default();
            page.srv = Some(cache.clone());
            server_settings::set_account(&cache, &client.state_key());
            server_settings::claim_client(&cache, &client);

            let read = security::read_own_client_with(&client, &cache, move |_| {
                if local_ok { Ok(None) } else { Err("Credential store unavailable".into()) }
            }).unwrap();
            assert!(page.waits_for_key("server.sec.client.id"));
            read(&client, &cache).unwrap();
            server_settings::load("security", &client, &cache);
            page.server_ready = cache.lock().unwrap().error.is_empty();
            page.load();

            if local_ok {
                assert!(!page.server_ready);
                assert!(page.waits_for_key("server.sec.app.create"));
                assert!(!page.waits_for_key("server.sec.client.save"));
                let row = page.rows.iter().position(|r| r.key == "server.sec.client.id").unwrap();
                assert_eq!(page.apply(page.control_id(row), FormValue::Text("my-client".into())),
                    Act::Server("server.sec.client.id".into(), json!("my-client")));
                server_settings::edit("server.sec.client.id", &json!("my-client"), &cache);
                assert!(security::save_own_client_job(&mut cache.lock().unwrap().sec).is_some());
            } else {
                assert!(page.server_ready);
                assert!(!page.waits_for_key("server.sec.app.create"));
                assert!(page.rows.iter().any(|r| r.key == "server.sec.app.new"));
                assert!(page.waits_for_key("server.sec.client.save"));
                assert!(page.rows.iter().any(|r| r.key == "server.sec.client.reload"));
                assert!(page.rows.iter().any(|r| r.label == "Credential store unavailable"));
            }
        }
    }

    #[test]
    fn sidebar_advanced_switch_persists_across_pages_and_leaves_search_results_visible() {
        use crate::{jmap::Client, security as sec, server_settings};
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let scope = settings::CacheScope::new();
        let mut client = Client::fake("http://127.0.0.1:1", "a", &[], |_| unreachable!());
        client.bind_login(client.login_descriptor(&client.base, &client.username).new(), false);
        let cache = server_settings::Shared::default();
        sec::read_own_client_with(&client, &cache, |_| Ok(None)).unwrap()(&client, &cache).unwrap();

        let mut page = Page::new(false, settings::Account::default());
        assert!(page.show_advanced, "advanced settings are shown on a fresh profile");
        assert!(page.open_id(settings::page::GENERAL));
        let mut bitmap = mdshared_text::Bitmap::new(200, 720);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let pal = super::super::metrics::Colours::new(false).pal;
        let bounds = Rect::new(0.0, 0.0, 200.0, 720.0);
        page.draw_list(&mut painter, &pal, bounds, Metrics::DEFAULT.text, Metrics::DEFAULT.radius, false, &mut Animator::new());
        let footer = page.advanced_rect;
        assert_eq!(footer.bottom(), bounds.bottom());
        assert_eq!(page.press(footer.cx(), footer.cy(), Mods::default(), 1), Act::Redraw);
        assert_eq!(page.release(footer.cx(), footer.cy()), Act::Redraw);
        assert!(!page.show_advanced);
        let stored: Value = serde_json::from_str(&std::fs::read_to_string(scope.file()).unwrap()).unwrap();
        assert_eq!(stored[settings::SHOW_ADVANCED_KEY], false);

        let mut reopened = Page::new(false, settings::Account::default());
        assert!(!reopened.show_advanced);
        reopened.srv = Some(cache);
        assert!(reopened.open_id(settings::page::SECURITY));
        assert!(!reopened.rows.iter().any(|r| r.label == "Your own sign-in client" || r.key == "server.sec.client.id"));
        reopened.search("Client ID");
        assert_eq!(reopened.tab_id(), settings::page::SECURITY);
        assert!(reopened.rows.iter().any(|r| r.key == "server.sec.client.id"));
        reopened.search("");
        assert!(!reopened.rows.iter().any(|r| r.key == "server.sec.client.id"));
    }

    #[test]
    fn security_search_lands_on_the_own_client_fields_and_reconnect() {
        use crate::{jmap::Client, security as sec, server_settings};
        let mut client = Client::fake("http://127.0.0.1:1", "a", &[], |_| unreachable!());
        client.bind_login(client.login_descriptor(&client.base, &client.username).new(), false);
        let cache = server_settings::Shared::default();
        sec::read_own_client_with(&client, &cache, |_| Ok(None)).unwrap()(&client, &cache).unwrap();
        {
            let mut k = cache.lock().unwrap();
            k.masked_shown = true;
            k.masked_state = 2;
            k.masked_oauth = true;
            k.sec.cap = Some(sec::CAPABILITIES[0]);
            k.sec.api_keys_available = true;
            k.sec.crypto_available = true;
        }
        let mut page = Page::new(false, settings::Account::default());
        page.srv = Some(cache);
        assert!(page.open_id(settings::page::SECURITY));
        let mut bitmap = mdshared_text::Bitmap::new(990, 720);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let pal = super::super::metrics::Colours::new(false).pal;
        for (query, key) in [
            ("Client ID", "server.sec.client.id"), ("Client secret", "server.sec.client.secret"),
            ("Your own sign-in client", "server.sec.client.id"),
            ("Sign-in", "server.sec.client.again"), ("sign in again", "server.sec.client.again"),
        ] {
            assert!(catalog::page_has_rows(settings::page::SECURITY, query, false));
            page.search(query);
            assert_eq!(page.tab_id(), settings::page::SECURITY);
            assert!(page.enter_search_result());
            page.draw_page(&mut painter, &pal, Rect::new(0.0, 0.0, 990.0, 720.0), &Metrics::DEFAULT, false, &mut Animator::new());
            let focused = page.form.focus_id().and_then(|id| page.form_row_index(id));
            assert_eq!(focused.map(|i| page.rows[i].key.as_str()), Some(key), "{query}");
            if query == "sign in again" { assert!(!page.rows.iter().any(|r| r.key == "server.signin.again.masked")); }
        }
        for (query, key) in [
            ("change password", "server.sec.pw.open"), ("2fa", "server.sec.totp.start"),
            ("app name", "server.sec.app.new"), ("key name", "server.sec.key.new"),
            ("OpenPGP", "server.sec.pk.add"), ("refresh", "server.masked.refresh"),
        ] {
            page.search(query);
            assert!(page.rows.iter().any(|row| row.key == key), "{query}");
        }
    }

    #[test]
    fn the_filters_page_is_still_found_by_its_old_name() {
        assert!(page_matches("Filters & out of office", "filters"));
        assert!(page_matches("Filters & out of office", "rules"));
        assert!(page_matches("Filters & out of office", "rule"));
        assert!(!page_matches("Folders", "rules"));
        assert!(!page_matches("Filters & out of office", "r"));
    }

    #[test]
    fn lane5_old_rules_and_recover_links_open_the_split_pages() {
        let mut p = Page::new(false, settings::Account::default());
        assert!(p.open_id("rules"));
        assert_eq!(p.tab_id(), settings::page::FILTERS);
        assert!(p.open_id("rules/server.vacation.isEnabled"));
        assert_eq!(p.tab_id(), settings::page::VACATION);
        assert!(p.open_id("recover"));
        assert_eq!(p.tab_id(), settings::page::RECOVERY);
        assert!(p.open_id("recover-deleted-items"));
        assert_eq!(p.tab_id(), settings::page::RECOVERY);
        // each page reads only its own server part
        assert_eq!(server_parts(settings::page::FILTERS), ["filters"]);
        assert_eq!(server_parts(settings::page::VACATION), ["vacation"]);
        assert_eq!(server_parts(settings::page::RECOVERY), ["recover"]);
        assert!(server_parts(settings::page::MESSAGE_LIST).is_empty());
        // the old page's name still finds both halves
        p.search("rules & auto-reply");
        let shown: Vec<String> = p.shown().iter().map(|&i| p.tabs[i].id.clone()).collect();
        assert!(shown.contains(&settings::page::FILTERS.to_string()) && shown.contains(&settings::page::VACATION.to_string()), "{shown:?}");
    }

    fn narrow_ai_test_page() -> Page {
        let mut page = Page::new(false, settings::Account::default());
        page.tabs = vec![SettingTab { id: settings::page::AI.into(), label: "AI Assistant".into(), ..Default::default() }];
        page.shown = vec![0];
        page.tab = 0;
        page.ai_form = Some(Default::default());
        page.load();
        page
    }

    #[test]
    fn r7_1_retention_fields_keep_the_folder_label_and_days_with_the_input() {
        let _scope = settings::CacheScope::new();
        let mut page = Page::new(false, settings::Account::default());
        let tab = settings::page::MESSAGE_LIST;
        assert!(page.open_id(tab));
        let mut bmp = mdshared_text::Bitmap::new(1280, 800);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let mut failures = Vec::new();
        for (w, h, size) in [(820., 620., "xx-large"), (520., 610., "xx-large"), (520., 610., "huge")] {
            let mut metrics = Metrics::DEFAULT;
            metrics.apply_readability(&Settings::with_prefs(json!({"fontSize":size}).as_object().unwrap().clone()));
            page.single = w == 520.;
            page.draw(&mut p, &mdshared_ui::theme::LIGHT, Rect::new(104., 40., w - 104., h - 40.), &metrics, false, &mut Animator::new());
            for (key, caption) in [("retentionTrashDays", "Trash retention (days)"), ("retentionJunkDays", "Spam retention (days)")] {
                let row = page.row_by_key(tab, key).unwrap();
                let form_row = page.form_index(row).unwrap();
                let control = page.form.control_rect(form_row);
                let column = page.form.column_rect();
                let side = control.x - column.x - 26.0;
                let Row::Text { label, .. } = &page.form.rows()[form_row] else { panic!("{key} is not editable") };
                let fits_inline = label == caption && p.measure(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, caption) <= side;
                let stacked = page.rows[..row].iter().rposition(|r| r.kind == "wrapped-label" && r.label == caption)
                    .is_some_and(|i| i + page.rows[i].index as usize == row && page.row_rect_of(i).unwrap().bottom() <= control.y);
                if !(fits_inline || stacked) || control.x < column.x || control.right() > column.right() {
                    failures.push(format!("{key} at {w}×{h} / {size}: {side} logical pixels for {caption:?}, field={control:?}"));
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn r7_1_number_and_unit_choices_fit_at_large_text_sizes() {
        use settings::page::*;
        let _scope = settings::CacheScope::new();
        let mut bmp = mdshared_text::Bitmap::new(820, 620);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let mut failures = Vec::new();
        for (tab, keys) in [
            (GENERAL, &["dateFormat", "dateLocale", "timeFormat", "firstDayOfWeek"][..]),
            (ACCESSIBILITY, &["fontSize", "readingWidth", "mailTextScale", "mailMinFontSize", "toastDuration"][..]),
            (MESSAGE_LIST, &["mvUnreadSectionSize", "emailsPerPage"][..]),
            (READING, &["markAsReadDelay"][..]),
            (COMPOSING, &["sendDelaySeconds"][..]),
            (CALENDAR, &["defaultEventLength", "calendarDayStartHour", "calendarDayEndHour", "calendarHoverPreview",
                "calendar.alert:0:timed", "calendar.alert:1:all-day"][..]),
        ] {
            let mut page = Page::new(false, settings::Account::default());
            assert!(page.open_id(tab));
            if tab == CALENDAR {
                let mut rows = page.rows.clone();
                for (group, key) in ["calendar.alert:0:timed", "calendar.alert:1:all-day"].into_iter().enumerate() {
                    let mut row = row_of("select", key.into(), "Reminder", "", "");
                    row.options = calendar::presets(group).iter().map(|(label, _)| (*label).into()).collect();
                    row.options.push("Remove reminder".into());
                    rows.push(row);
                }
                page.set_form_rows(rows);
            }
            for size in ["xx-large", "huge"] {
                let mut metrics = Metrics::DEFAULT;
                metrics.apply_readability(&Settings::with_prefs(json!({"fontSize":size}).as_object().unwrap().clone()));
                for w in [520., 820.] {
                    page.single = w == 520.;
                    page.draw(&mut p, &mdshared_ui::theme::LIGHT, Rect::new(104., 40., w - 104., 570.), &metrics, false, &mut Animator::new());
                    p.scale = metrics.text_scale;
                    for key in keys {
                        let row = page.row_by_key(tab, key).unwrap_or_else(|| panic!("{tab}/{key}"));
                        let i = page.form_index(row).unwrap();
                        let control = page.form.control_rect(i);
                        let column = page.form.column_rect();
                        let label = &page.rows[row].label;
                        let side = control.x - column.x - 26.0;
                        let header = page.rows[..row].iter().rposition(|r| r.kind == "wrapped-label" && r.label == *label)
                            .filter(|&i| i + page.rows[i].index as usize == row && page.row_rect_of(i).unwrap().bottom() <= control.y);
                        let stacked = header.is_some();
                        if (!stacked && p.measure(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, label) > side) || control.x < column.x || control.right() > column.right() {
                            failures.push(format!("{key} at {w}px / {size}: clipped label or control ({control:?})"));
                        }
                        if !page.form.is_segmented(i) {
                            if let Some(header) = header.filter(|&j| !page.rows[j].desc.is_empty()) {
                                let setting = &page.rows[row];
                                assert_eq!(page.rows[header].desc, setting.options[choice_index(setting)]);
                                let caption = page.row_rect_of(header).unwrap();
                                let width = caption.w - 20.0;
                                let height = |p: &mut Painter, text: &str| p.paragraph_height_wrapped(Face::Ui, 13.0, width, text, mdshared_ui::gfx::Wrap::Anywhere);
                                let value_top = caption.y + height(&mut p, label) + 6.0;
                                let value_bottom = page.row_rect_of(row - 1).unwrap().bottom();
                                for option in &setting.options {
                                    if value_top + height(&mut p, option) > value_bottom {
                                        failures.push(format!("{key} at {w}px / {size}: wrapped {option:?} exceeds its reserved rows"));
                                    }
                                }
                            } else {
                                for option in &page.rows[row].options {
                                    if p.measure(Face::Ui, 13.0, option) > control.w - DROPDOWN_CHROME {
                                        failures.push(format!("{key} at {w}px / {size}: {option:?} clips at {} px", control.w));
                                    }
                                }
                            }
                        }
                    }
                    p.scale = 1.0;
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn general_date_controls_stack_and_stay_clear_of_labels_at_narrow_and_wide_widths() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let keys = ["dateFormat", "dateLocale", "timeFormat", "firstDayOfWeek"];
        for dark in [false, true] {
            let pal = super::super::metrics::Colours::new(dark).pal;
            for (scale_label, font_size) in [("100%", "normal"), ("150%", "xx-large")] {
                let mut metrics = Metrics::DEFAULT;
                metrics.apply_readability(&Settings::with_prefs(json!({"fontSize": font_size}).as_object().unwrap().clone()));
                for (win_w, win_h) in [(1280_u32, 800_u32), (520_u32, 480_u32)] {
                    let mut bmp = mdshared_text::Bitmap::new(win_w, win_h);
                    let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
                    let mut page = Page::new(false, settings::Account::default());
                    assert!(page.open_id(settings::page::GENERAL));
                    page.single = win_w == 520;
                    let area = Rect::new(104.0, 40.0, win_w as f32 - 104.0, win_h as f32 - 40.0);
                    page.draw(&mut p, &pal, area, &metrics, false, &mut Animator::new());
                    let column = page.form.column_rect();
                    p.scale = metrics.text_scale;
                    for key in keys {
                        let row = page.row_by_key(settings::page::GENERAL, key).unwrap();
                        let fi = page.form_index(row).unwrap();
                        let control = page.form.control_rect(fi);
                        let label = &page.rows[row].label;
                        assert!(control.x >= column.x && control.right() <= column.right(),
                            "{key} at {win_w}x{win_h} {scale_label} dark={dark}: control {control:?} outside column {column:?}");
                        let side = control.x - column.x - 26.0;
                        let stacked = page.rows[..row].iter().rposition(|r| r.kind == "wrapped-label" && r.label == *label)
                            .is_some_and(|i| i + page.rows[i].index as usize == row && page.row_rect_of(i).unwrap().bottom() <= control.y);
                        assert!(stacked || p.measure(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, label) <= side,
                            "{key} at {win_w}x{win_h} {scale_label} dark={dark}: label {label:?} overlaps control {control:?} (side={side})");
                        if !page.form.is_segmented(fi) {
                            for option in &page.rows[row].options {
                                assert!(p.measure(Face::Ui, 13.0, option) <= control.w - DROPDOWN_CHROME,
                                    "{key} at {win_w}x{win_h} {scale_label} dark={dark}: option {option:?} clipped in dropdown w={}", control.w);
                            }
                        }
                        if win_w == 520 && font_size == "xx-large" {
                            assert!(stacked, "{key} at 520x480 150%: expected stacked label");
                            let segments: f32 = page.rows[row].options.iter()
                                .map(|opt| (p.measure(Face::Ui, 13.0, opt) + 26.0).ceil().max(54.0)).sum();
                            if matches!(key, "dateFormat" | "dateLocale") || segments + 32.0 > column.w {
                                assert!(!page.form.is_segmented(fi), "{key} at 520x480 150%: expected responsive dropdown");
                            } else if page.form.is_segmented(fi) {
                                assert!(segments + 32.0 <= column.w,
                                    "{key} at 520x480 150%: segments ({segments}px) overflow column ({}px)", column.w);
                            }
                        }
                        if win_w == 1280 && font_size == "normal" {
                            assert!(!stacked, "{key} at 1280x800 100%: should remain inline");
                            if matches!(key, "dateFormat" | "timeFormat" | "firstDayOfWeek") {
                                assert!(page.form.is_segmented(fi), "{key} at 1280x800 100%: should remain segmented");
                            } else {
                                assert!(!page.form.is_segmented(fi), "{key} at 1280x800 100%: should remain dropdown");
                            }
                        }
                    }
                    p.scale = 1.0;
                }
            }
        }
    }

    #[test]
    fn account_chooser_aligns_with_narrow_column_right_edge() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let tabs = [
            settings::page::FOLDERS,
            settings::page::FILTERS,
            settings::page::SECURITY,
            settings::page::CALENDAR,
            settings::page::CONTACTS,
            settings::page::VACATION,
            settings::page::RECOVERY,
        ];
        for dark in [false, true] {
            let pal = super::super::metrics::Colours::new(dark).pal;
            for (scale_label, font_size) in [("100%", "normal"), ("150%", "xx-large")] {
                let mut metrics = Metrics::DEFAULT;
                metrics.apply_readability(&Settings::with_prefs(json!({"fontSize": font_size}).as_object().unwrap().clone()));
                for (win_w, win_h) in [(1280_u32, 800_u32), (520_u32, 480_u32)] {
                    let mut bmp = mdshared_text::Bitmap::new(win_w, win_h);
                    let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
                    let area = Rect::new(104.0, 40.0, win_w as f32 - 104.0, win_h as f32 - 40.0);
                    let mut page = Page::new(false, settings::Account { email: "robin@example.test".into(), ..Default::default() });
                    page.managed_accounts = (0..2).map(|i| row_of("account-card", format!("accounts.remove.{i}"), "", "", "")).collect();
                    page.single = win_w == 520;
                    assert!(page.open_id(settings::page::GENERAL));
                    page.draw(&mut p, &pal, area, &metrics, false, &mut Animator::new());
                    let ref_x = page.window_rect(page.form.column_rect()).x;
                    for tab in tabs {
                        assert!(page.open_id(tab), "open {tab}");
                        page.draw(&mut p, &pal, area, &metrics, false, &mut Animator::new());
                        let col = page.form.column_rect();
                        let col_win = page.window_rect(col);
                        assert!((col_win.x - ref_x).abs() <= 1.0,
                            "{tab} at {win_w}x{win_h} {scale_label} dark={dark}: column.x {} != {ref_x} (left-aligned)", col_win.x);
                        if let Some(chooser) = page.header_account_anchor() {
                            assert!((chooser.right() - col.right()).abs() <= 1.0,
                                "{tab} at {win_w}x{win_h} {scale_label} dark={dark}: chooser right {} != form column right {}",
                                chooser.right(), col.right());
                            assert!(chooser.bottom() < page.form.body_rect().y,
                                "{tab} at {win_w}x{win_h} {scale_label} dark={dark}: chooser overlaps body");
                            if win_w == 1280 && font_size == "normal" && tab != settings::page::RECOVERY {
                                let chooser_win = page.window_rect(chooser);
                                assert!(chooser_win.right() < area.right() - PAGE_PAD - 20.0,
                                    "{tab} at 1280x800 100%: chooser {} still anchored to full page right {}", chooser_win.right(), area.right());
                            }
                        } else if win_w == 1280 && font_size == "normal" {
                            panic!("{tab} at 1280x800 100% dark={dark}: expected visible account chooser");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn sieve_editor_shares_filters_column_geometry() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let shared = crate::server_settings::Shared::default();
        {
            let mut cache = shared.lock().unwrap();
            cache.demo = true;
            cache.filters_loaded = true;
            cache.rules = crate::rule_settings::demo_rules();
            cache.script_text = "keep;\n".into();
        }
        for dark in [false, true] {
            let pal = super::super::metrics::Colours::new(dark).pal;
            for (scale_label, font_size) in [("100%", "normal"), ("150%", "xx-large")] {
                let mut metrics = Metrics::DEFAULT;
                metrics.apply_readability(&Settings::with_prefs(json!({"fontSize": font_size}).as_object().unwrap().clone()));
                for (win_w, win_h) in [(1280_u32, 800_u32), (520_u32, 480_u32)] {
                    let mut bmp = mdshared_text::Bitmap::new(win_w, win_h);
                    let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
                    let area = Rect::new(104.0, 40.0, win_w as f32 - 104.0, win_h as f32 - 40.0);
                    let mut page = Page::new(false, settings::Account::default());
                    page.srv = Some(shared.clone());
                    page.server_ready = true;
                    page.single = win_w == 520;
                    assert!(page.open_id(settings::page::FILTERS));
                    page.draw(&mut p, &pal, area, &metrics, false, &mut Animator::new());
                    let filters_col = page.window_rect(page.form.column_rect());
                    let code_row = page.rows.iter().position(|r| r.key == filters::CODE).expect("sieve row");
                    assert_eq!(page.open_lines(code_row), Act::Redraw);
                    page.draw(&mut p, &pal, area, &metrics, false, &mut Animator::new());
                    let sieve_frame = page.window_rect(page.lines.as_ref().expect("sieve editor open").frame);
                    assert!((sieve_frame.x - filters_col.x).abs() <= 0.5,
                        "sieve at {win_w}x{win_h} {scale_label} dark={dark}: frame.x {} != filters column.x {}",
                        sieve_frame.x, filters_col.x);
                    assert!((sieve_frame.right() - filters_col.right()).abs() <= 0.5,
                        "sieve at {win_w}x{win_h} {scale_label} dark={dark}: frame.right {} != filters column.right {}",
                        sieve_frame.right(), filters_col.right());
                    assert!(sieve_frame.w > 0.0 && sieve_frame.h > 0.0);
                }
            }
        }
    }

    #[test]
    fn r7_1_quantity_dropdown_wraps_a_value_wider_than_the_field() {
        let _scope = settings::CacheScope::new();
        let tab = settings::page::ACCESSIBILITY;
        let key = "readingWidth";
        let option = "About 80 characters per line in the message pane";
        let mut page = Page::new(false, settings::Account::default());
        assert!(page.open_id(tab));
        let mut rows = page.rows.clone();
        let row = rows.iter_mut().find(|r| r.key == key).unwrap();
        let selected = choice_index(row);
        let next = (selected + 1) % row.options.len();
        row.options[selected] = option.into();
        let label = row.label.clone();
        page.set_form_rows(rows);
        page.single = true;

        let mut bitmap = mdshared_text::Bitmap::new(520, 620);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut p = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let mut metrics = Metrics::DEFAULT;
        metrics.apply_readability(&Settings::with_prefs(json!({"fontSize":"huge"}).as_object().unwrap().clone()));
        page.draw(&mut p, &mdshared_ui::theme::LIGHT, Rect::new(104., 40., 416., 570.), &metrics, false, &mut Animator::new());

        let row = page.row_by_key(tab, key).unwrap();
        let i = page.form_index(row).unwrap();
        let control = page.form.control_rect(i);
        p.scale = metrics.text_scale;
        assert!(p.measure(Face::Ui, 13.0, option) > control.w - DROPDOWN_CHROME, "exercise the overflow path");
        let header = page.rows[..row].iter().rposition(|r| r.kind == "wrapped-label" && r.label == label).unwrap();
        assert_eq!(page.rows[header].desc, option, "show the full selected option beside its setting label");
        let caption = page.row_rect_of(header).unwrap();
        let width = caption.w - 20.0;
        let wrap = mdshared_ui::gfx::Wrap::Anywhere;
        let value_height = p.paragraph_height_wrapped(Face::Ui, 13.0, width, option, wrap);
        assert!(value_height > p.paragraph_height_wrapped(Face::Ui, 13.0, f32::INFINITY, option, wrap));
        let label_height = p.paragraph_height_wrapped(Face::Ui, 13.0, width, &label, wrap);
        assert!(caption.y + label_height + 6.0 + value_height <= page.row_rect_of(row - 1).unwrap().bottom());

        let id = page.control_id(row);
        assert!(page.form.focus_row(id));
        let mods = Mods::default();
        assert_eq!(page.key(&KeyName::Enter, mods, None), Act::Redraw);
        assert!(page.dropdown_open());
        assert_eq!(page.key(&KeyName::Enter, mods, None), Act::Redraw, "the menu opens on the current choice");
        assert!(!page.dropdown_open());
        assert_eq!(page.key(&KeyName::Enter, mods, None), Act::Redraw);
        assert_eq!(page.key(&KeyName::Down, mods, None), Act::Redraw);
        assert_eq!(page.key(&KeyName::Enter, mods, None), Act::Applied(key.into()));
        assert_eq!(choice_index(&page.rows[page.row_by_key(tab, key).unwrap()]), next);
    }

    #[test]
    fn r6_1_settings_multiline_editors_keep_pointer_actions_at_minimum_height() {
        let _scope = settings::CacheScope::new();
        Settings::put(crate::trustbook::SETTING_KEY, Some(json!(false)));
        let mut bmp = mdshared_text::Bitmap::new(620, 610);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        let pal = mdshared_ui::theme::LIGHT;
        let mut failures = Vec::new();
        for size in ["xx-large", "huge"] {
            let mut metrics = Metrics::DEFAULT;
            metrics.apply_readability(&Settings::with_prefs(json!({"fontSize":size}).as_object().unwrap().clone()));
            let paint = |page: &mut Page, p: &mut Painter, h: f32| {
                page.draw(p, &pal, Rect::new(104., 40., 416., h - 40.), &metrics, true, &mut Animator::new());
            };
            for (tab, key) in [(settings::page::AI, "ai.instructions"), (settings::page::AI, "ai.prompts"),
                (settings::page::PRIVACY, crate::trust::TRUSTED_KEY)] {
                let mut page = if tab == settings::page::AI { narrow_ai_test_page() } else { Page::new(false, settings::Account::default()) };
                page.single = true;
                assert!(page.open_id(tab));
                page.store = true;
                page.ai_view.tab = ai::Tab::Assistant;
                page.load();
                for (open_h, done) in [(480., false), (610., true)] {
                    paint(&mut page, &mut painter, open_h);
                    if tab == settings::page::AI {
                        assert!(page.window_rect(page.ai_save).bottom() <= open_h);
                        // a control's room above Save, with the title whole above the rows
                        assert!(page.form.body_rect().h >= 60.0, "{size}: {:?}", page.form.body_rect());
                        assert!(page.title_end > 0.0 && page.form.body_rect().y + 0.5 >= page.title_end, "{size}: the title is whole above the rows");
                    }
                    let i = page.row_by_key(tab, key).unwrap_or_else(|| panic!("{tab}/{key}"));
                    assert_eq!(page.open_lines(i), Act::Redraw);
                    let draft = match key {
                        crate::trust::TRUSTED_KEY => "sender@example.test",
                        "ai.prompts" => "Example: Keep this draft",
                        _ => "Keep this draft",
                    };
                    page.lines.as_mut().unwrap().area.set_text(draft);
                    paint(&mut page, &mut painter, open_h);
                    paint(&mut page, &mut painter, 480.);
                    let lines = page.lines.as_ref().unwrap();
                    assert_eq!(lines.area.text(), draft);
                    let actions = [lines.cancel, lines.save].map(|r| page.window_rect(r));
                    let text = page.window_rect(lines.rect);
                    if text.h < metrics.text || text.bottom() > actions[1].y || actions.iter().any(|r| r.x < 104. || r.right() > 520. || r.y < 40. || r.bottom() > 480. || r.h <= 0.) {
                        failures.push(format!("{key} at {size}, opened at {open_h}: text={text:?}, actions={actions:?}"));
                    }
                    let r = actions[usize::from(done)];
                    let (x, y) = page.form_point(r.cx(), r.cy());
                    // an earlier size's Save may have stored this very text: then nothing is unsaved
                    let changed = page.lines.as_ref().unwrap().dirty();
                    page.press(x, y, Mods::default(), 1);
                    let act = page.release(x, y);
                    if !done && changed {
                        // Cancel on typed text reached its button: it asks before dropping the text
                        let close = InlineEditorTarget::CloseLines(tab.into());
                        assert_eq!(act, Act::ReplaceInline(close.clone()), "{key}: Cancel did not ask");
                        assert_eq!(page.lines.as_ref().map(|l| l.area.text()), Some(draft));
                        page.discard_editor(&close);
                    }
                    assert!(page.lines.is_none(), "{key} button did not close the editor");
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn r6_2_resize_reveals_the_focused_settings_field_and_keeps_its_selection() {
        let _scope = settings::CacheScope::new();
        let mut bmp = mdshared_text::Bitmap::new(1280, 800);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        let pal = mdshared_ui::theme::LIGHT;
        let mut larger = Metrics::DEFAULT;
        larger.apply_readability(&Settings::with_prefs(json!({"fontSize":"xx-large"}).as_object().unwrap().clone()));
        let mut largest = Metrics::DEFAULT;
        largest.apply_readability(&Settings::with_prefs(json!({"fontSize":"huge"}).as_object().unwrap().clone()));
        let mut failures = Vec::new();
        for (tab, key, draft, expected) in [
            (settings::page::MESSAGE_LIST, "retentionTrashDays", "30", "39"),
            (settings::page::MESSAGE_LIST, "retentionJunkDays", "30", "39"),
            (settings::page::ACCOUNT, OTHER_ADDRESS_INPUT, "address@example.test0", "address@example.test9"),
        ] {
            let mut page = Page::new(false, settings::Account::default());
            page.login = Some("demo".into());
            assert!(page.open_id(tab));
            let mut draw = |page: &mut Page, w: f32, h: f32, metrics: &Metrics| {
                page.single = w < 700.;
                page.draw(&mut painter, &pal, Rect::new(104., 40., w - 104., h - 40.), metrics, true, &mut Animator::new());
            };
            draw(&mut page, 1280., 800., &Metrics::DEFAULT);
            let i = page.row_by_key(tab, key).unwrap_or_else(|| panic!("{tab}/{key}"));
            let id = page.control_id(i);
            assert!(page.form.focus_row(id));
            let ctrl = Mods { ctrl: true, ..Default::default() };
            let shift = Mods { shift: true, ..Default::default() };
            page.key(&KeyName::Char('a'), ctrl, None);
            page.key(&KeyName::Char('3'), Mods::default(), Some(draft));
            page.key(&KeyName::Left, shift, None);
            for (w, h, metrics) in [(520., 800., &Metrics::DEFAULT), (520., 610., &Metrics::DEFAULT), (520., 610., &larger), (520., 480., &largest)] {
                draw(&mut page, w, h, metrics);
                let r = page.form.control_rect(page.form_index(page.row_by_key(tab, key).unwrap()).unwrap());
                let body = page.form.body_rect();
                if r.y < body.y || r.bottom() > body.bottom() || !body.contains(r.x + 10.0, r.cy()) {
                    failures.push(format!("{key} at {w}×{h} / {}: field={r:?}, body={body:?}", metrics.text_scale));
                }
                assert_eq!(page.form.focus_id(), Some(id));
            }
            page.key(&KeyName::Char('9'), Mods::default(), Some("9"));
            assert_eq!(page.form.value(id), Some(FormValue::Text(expected.into())), "{key}");
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn r5_1_reflow_keeps_editor_identity_draft_caret_and_selection() {
        let _scope = settings::CacheScope::new();
        let pal = mdshared_ui::theme::LIGHT;
        let mut bmp = mdshared_text::Bitmap::new(1280, 800);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let mut anim = Animator::new();
        let mut zoomed = Metrics::DEFAULT;
        zoomed.apply_readability(&Settings::with_prefs(json!({"fontSize":"xx-large"}).as_object().unwrap().clone()));
        let compact = Rect::new(104., 112., 416., 498.);
        let mut failures = Vec::new();
        for (kind, key) in [("text", "ai.translateTo"), ("password", "ai.c.openai.key"), ("text", "ai.c.claude.claudeModel")] {
            let mut page = narrow_ai_test_page();
            page.store = true;
            page.set_form_rows(vec![
                row_of("select", "ai.effort".into(), "Thinking effort", "Balance response time with how thoroughly the assistant reasons.", ""),
                row_of(kind, key.into(), "Language or model name", "Provide the default value for this connection or request.", "English"),
            ]);
            page.draw_page(&mut p, &pal, compact, &zoomed, false, &mut anim);
            let index = page.row_by_key(settings::page::AI, key).unwrap();
            let id = page.form.rows()[page.form_index(index).unwrap()].id().unwrap();
            assert!(page.form.focus_row(id), "{key}");
            let ctrl = Mods { ctrl: true, ..Default::default() };
            let shift = Mods { shift: true, ..Default::default() };
            page.key(&KeyName::Char('a'), ctrl, None);
            page.key(&KeyName::Char('T'), Mods::default(), Some("Turkish"));
            page.key(&KeyName::Left, shift, None);
            for (width, metrics) in [(486., &zoomed), (516., &zoomed), (1176., &Metrics::DEFAULT), (416., &zoomed)] {
                page.draw_page(&mut p, &pal, Rect { w: width, ..compact }, metrics, false, &mut anim);
                if page.form.focus_id() != Some(id) || page.form.value(id) != Some(FormValue::Text("Turkish".into())) {
                    failures.push(format!("{key} lost its field, focus or draft at {width}px"));
                    break;
                }
            }
            page.key(&KeyName::Char('!'), Mods::default(), Some("!"));
            if page.form.value(id) != Some(FormValue::Text("Turkis!".into())) {
                failures.push(format!("{key} lost its selection or caret"));
            }
        }
        assert!(failures.is_empty(), "{failures:?}");
    }

    #[test]
    fn r5_1_compact_and_wide_keep_choices_multiline_edits_and_the_search_field() {
        let _scope = settings::CacheScope::new();
        let mut page = narrow_ai_test_page();
        assert!(page.open_id(settings::page::AI));
        page.ai_view.tab = ai::Tab::Assistant;
        page.load();
        let pal = mdshared_ui::theme::LIGHT;
        let mut bmp = mdshared_text::Bitmap::new(1280, 800);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let mut zoomed = Metrics::DEFAULT;
        zoomed.apply_readability(&Settings::with_prefs(json!({"fontSize":"xx-large"}).as_object().unwrap().clone()));
        let mut paint = |page: &mut Page, compact| {
            page.single = compact;
            let (width, metrics) = if compact { (416., &zoomed) } else { (1176., &Metrics::DEFAULT) };
            page.draw(&mut p, &pal, Rect::new(104., 40., width, 570.), metrics, true, &mut Animator::new());
        };
        paint(&mut page, true);
        for (key, value) in [("ai.lookups", FormValue::Bool(false)), ("ai.effort", FormValue::Choice(2))] {
            let id = page.control_id(page.row_by_key(settings::page::AI, key).unwrap());
            assert!(page.form.focus_row(id));
            assert!(page.form.set_value(id, value.clone()));
            for compact in [false, true] {
                paint(&mut page, compact);
                assert!(page.ai_form_has_focus());
                assert_eq!(page.form.focus_id(), Some(id), "{key}");
                assert_eq!(page.form.value(id), Some(value.clone()), "{key}");
            }
        }

        let instructions = page.row_by_key(settings::page::AI, "ai.instructions").unwrap();
        assert_eq!(page.open_lines(instructions), Act::Redraw);
        let area = &mut page.lines.as_mut().unwrap().area;
        let draft = "Use short paragraphs.\nKeep salutations.";
        area.set_text(draft);
        area.select_range(4..9);
        for compact in [false, true] {
            paint(&mut page, compact);
            let lines = page.lines.as_ref().expect("the multiline editor stayed open");
            assert_eq!(lines.key, "ai.instructions");
            assert_eq!(lines.area.text(), draft);
            assert_eq!(lines.area.caret(), (9, 4));
        }

        page.close_lines(false);
        paint(&mut page, false);
        page.find_focus = true;
        let field = page.find.field_mut();
        field.set_text("Assistant");
        field.select_all();
        let selection = field.caret();
        for compact in [true, false] {
            paint(&mut page, compact);
            assert!(page.find_focus && page.find_rect.w > 0.);
            assert_eq!(page.find.field().text(), "Assistant");
            assert_eq!(page.find.field().caret(), selection);
        }
    }

    #[test]
    fn r5_3_assistant_header_reserves_and_paints_the_full_disclosure() {
        let pal = mdshared_ui::theme::LIGHT;
        let mut page = narrow_ai_test_page();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let disclosure = subtitle(settings::page::AI);
        for (w, h, size) in [(520, 480, "xx-large"), (520, 610, "normal"), (620, 620, "xx-large"), (1280, 800, "normal")] {
            let mut m = Metrics::DEFAULT;
            m.apply_readability(&Settings::with_prefs(json!({"fontSize":size}).as_object().unwrap().clone()));
            let mut bmp = mdshared_text::Bitmap::new(w, h);
            let area = Rect::new(104., 110., w as f32 - 104., h as f32 - 110.);
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            page.draw_page(&mut p, &pal, area, &m, false, &mut Animator::new());
            let body = page.body_rect();
            let zoom = m.text_scale;
            let pad = PAGE_PAD.min(area.w / zoom * 0.06).round();
            let width = area.w / zoom - 2.0 * pad;
            p.scale = zoom;
            let line = p.paragraph_height(Face::Ui, m.text / zoom, f32::INFINITY, disclosure);
            let text_y = area.y / zoom + 64.0 - line / 2.0;
            let bottom = (text_y + p.paragraph_height(Face::Ui, m.text / zoom, width, disclosure)) * zoom;
            assert!(body.y >= bottom && body.h > 0.0, "{w}×{h} at {size}: {body:?} starts before disclosure ends at {bottom}");
            let mut expected = mdshared_text::Bitmap::new(w, h);
            expected.clear(pal.page);
            let mut reference = Painter::new(&mut expected, &mut gfx, zoom);
            reference.paragraph(Face::Ui, m.text / zoom, area.x / zoom + pad - 3.0, text_y, width, disclosure, pal.muted);
            let from = (text_y * zoom).floor() as usize * w as usize * 4;
            let to = bottom.ceil() as usize * w as usize * 4;
            let left = area.x as usize * 4;
            let right = ((area.x / zoom + pad - 3.0 + width) * zoom).ceil().min(w as f32) as usize * 4;
            assert!(bmp.pixels[from..to].chunks_exact(w as usize * 4).zip(expected.pixels[from..to].chunks_exact(w as usize * 4))
                .all(|(actual, expected)| actual[left..right] == expected[left..right]), "{w}×{h} at {size}: disclosure ink differs");
        }
    }

    #[test]
    fn r5_4_thinking_effort_popup_keeps_uncovered_form_text_painted() {
        let mut page = narrow_ai_test_page();
        page.ai_view.tab = ai::Tab::Assistant;
        page.load();
        let mut m = Metrics::DEFAULT;
        m.apply_readability(&Settings::with_prefs(json!({"fontSize":"xx-large"}).as_object().unwrap().clone()));
        let mut gfx = crate::ui::settings_page::test_gfx();
        let paint = |page: &mut Page, gfx: &mut mdshared_ui::gfx::Gfx| {
            let mut bmp = mdshared_text::Bitmap::new(520, 800);
            page.draw_page(&mut Painter::new(&mut bmp, gfx, 1.0), &mdshared_ui::theme::LIGHT,
                Rect::new(104., 112., 416., 688.), &m, false, &mut Animator::new());
            bmp
        };
        let _ = paint(&mut page, &mut gfx);
        let effort = page.row_by_key(settings::page::AI, "ai.effort").unwrap();
        let id = page.control_id(effort);
        page.form.focus_row(id);
        let before = paint(&mut page, &mut gfx);
        let rect = page.control_rect_of(effort, None).unwrap();
        let label = page.rows[..effort].iter().rposition(|r| r.label == "Thinking effort").unwrap();
        let band = page.window_rect(page.row_rect_of(label).unwrap());
        page.press(rect.cx(), rect.cy(), Mods::default(), 1);
        page.release(rect.cx(), rect.cy());
        assert!(page.dropdown_open());
        let open = paint(&mut page, &mut gfx);
        let x = band.x as usize + 15;
        // the label's first line, where the stacked label is painted (`stacked_text`)
        let mut scratch = mdshared_text::Bitmap::new(1, 1);
        let (_, top, _) = page.stacked_text(&mut Painter::new(&mut scratch, &mut gfx, page.zoom), label).unwrap();
        let y = ((top * page.zoom) as usize).max(page.body_rect().y as usize);
        let region = |bmp: &mdshared_text::Bitmap| (y..y + 21)
            .flat_map(|y| bmp.pixels[(y * 520 + x) * 4..(y * 520 + x + 23) * 4].chunks_exact(4).map(|px| px[0]))
            .collect::<Vec<_>>();
        let pixels = region(&before);
        let ink = pixels.iter().copied().zip(region(&open)).filter(|(closed, _)| *closed < 150).collect::<Vec<_>>();
        assert!(!ink.is_empty(), "the band must cover visible heading ink");
        assert!(ink.iter().all(|(closed, open)| closed.abs_diff(*open) <= 12), "opening the menu erased text outside it");
    }

    #[test]
    fn pr70_set6_memory_sync_label_stays_clear_of_the_device_sync_button() {
        let _scope = settings::CacheScope::new();
        Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
        let mut page = narrow_ai_test_page();
        page.login = Some("account".into());
        page.ai_view.tab = ai::Tab::Memory;
        page.load();
        let mut bmp = mdshared_text::Bitmap::new(620, 620);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        for (w, h, size) in [(520., 610., "medium"), (620., 620., "xx-large")] {
            let mut m = Metrics::DEFAULT;
            m.apply_readability(&Settings::with_prefs(json!({"fontSize":size}).as_object().unwrap().clone()));
            page.draw_page(&mut p, &mdshared_ui::theme::LIGHT, Rect::new(104.0, 40.0, w - 104.0, h - 40.0),
                &m, false, &mut Animator::new());
            let index = page.row_by_key(settings::page::AI, ai::MEMORY_SYNC).unwrap();
            let button = page.form.control_rect(page.form_index(index).unwrap());
            assert!(page.storage_statement.as_ref().is_some_and(|s| s.text.contains("Stalwart Files")),
                "the tab's statement names the sync place once: {:?}", page.storage_statement.as_ref().map(|s| &s.text));
            assert!(page.rows[index].desc.is_empty(), "the row does not repeat the statement");
            let Some(i) = page.rows.iter().position(|r| r.kind == "wrapped-memory") else {
                // The label fits beside the button.
                let label = p.measure(Face::Ui, 13.0, &page.rows[index].label);
                let row = page.row_rect_of(index).unwrap();
                assert!(row.x + 14.0 + label <= button.x, "{w} px {size}: the label runs under Device sync");
                continue;
            };
            let storage = &page.rows[i];
            assert_eq!(storage.label, "Sync for this account");
            let first = page.row_rect_of(i).unwrap();
            let last = page.row_rect_of(i + storage.index as usize - 1).unwrap();
            let recorded_h = p.paragraph_height(Face::Ui, 13.0, first.w - 20.0, &storage.label)
                + p.paragraph_height(Face::Ui, 12.0, first.w - 20.0, &storage.desc) + 6.0;
            assert!(first.y + recorded_h <= button.y && last.bottom() <= button.y);
        }
    }

    #[test]
    fn pr70_3_advanced_footer_stays_clickable_at_large_text_size() {
        let _scope = settings::CacheScope::new();
        let mut page = Page::new(false, settings::Account::default());
        let mut bmp = mdshared_text::Bitmap::new(1280, 800);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let mut m = Metrics::DEFAULT;
        m.apply_readability(&Settings::with_prefs(json!({"fontSize":"xx-large"}).as_object().unwrap().clone()));
        let sidebar = Rect::new(50., 40., 234., 760.);
        page.with_text_scale(&mut p, sidebar, &m, |page, p, area, m| {
            page.draw_list(p, &mdshared_ui::theme::LIGHT, area, m.text, m.radius, false, &mut Animator::new());
        });
        let footer = page.advanced_rect;
        assert!(footer.w > 0.0 && footer.y >= page.nav_area.bottom());
        assert!(sidebar.contains(page.window_rect(footer).cx(), page.window_rect(footer).cy()));
        page.press(footer.cx(), footer.cy(), Mods::default(), 1);
        page.release(footer.cx(), footer.cy());
        assert!(!page.show_advanced);
    }

    #[test]
    fn r4_4_compact_ai_settings_wrap_scope_and_neighbouring_copy() {
        let _scope = settings::CacheScope::new();
        let mut page = narrow_ai_test_page();
        page.ai_view.tab = ai::Tab::Assistant;
        page.load();
        let mut bmp = mdshared_text::Bitmap::new(520, 610);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let mut m = Metrics::DEFAULT;
        m.apply_readability(&Settings::with_prefs(json!({"fontSize":"xx-large"}).as_object().unwrap().clone()));
        page.draw_page(&mut p, &mdshared_ui::theme::LIGHT, Rect::new(104., 40., 416., 570.), &m, false, &mut Animator::new());
        for key in ["ai.lookups", "ai.instructions", "ai.effort", "ai.translateTo", "ai.actions", "ai.prompts", "ai.visible"] {
            let index = page.row_by_key(settings::page::AI, key).unwrap();
            let row = &page.rows[index];
            if row.kind == "select" {
                // a choice takes every page's choice layout (`wrap_form_help`): its label above
                // it when it does not fit beside it, its help under it, both whole
                assert_compact_choice(&page, &mut p, index);
                continue;
            }
            let note = page.rows.iter().position(|r| r.kind.starts_with("wrapped-") && r.label == row.label)
                .unwrap_or_else(|| panic!("the full label for {key} must appear above its control"));
            let text = &page.rows[note];
            assert_eq!(text.desc, row.desc);
            let first = page.row_rect_of(note).unwrap();
            let last = page.row_rect_of(note + text.index as usize - 1).unwrap();
            let control = page.form.control_rect(page.form_index(index).unwrap());
            let h = p.paragraph_height(Face::Ui, 13., first.w - 20., &text.label)
                + p.paragraph_height(Face::Ui, 12., first.w - 20., &text.desc) + 6.;
            assert!(first.y + h <= control.y && last.bottom() <= control.y, "{key}");
        }
        let lookup = page.row_by_key(settings::page::AI, "ai.lookups").unwrap();
        page.store = true;
        assert_eq!(page.apply(page.control_id(lookup), FormValue::Bool(false)), Act::Redraw);
        page.store = false;
        assert!(!page.ai_form.as_ref().unwrap().lookups);

        page.ai_view.tab = ai::Tab::Connections;
        page.load();
        let compact = Rect::new(104., 40., 416., 570.);
        page.draw_page(&mut p, &mdshared_ui::theme::LIGHT, compact, &m, false, &mut Animator::new());
        let heading = page.row_by_key(settings::page::AI, ai::LIST_HEADING).unwrap();
        assert_eq!(page.rows[heading].desc, "The starred connection is the default.");
        let add = page.row_by_key(settings::page::AI, ai::ADD).unwrap();
        let add_row = &page.rows[add];
        assert!(add_row.desc.is_empty() && (page.wrapped_for_row(add_row).is_none()
            || page.rows[..add].iter().any(|r| r.kind == "wrapped-above" && r.label == "Add a connection")));

        page.ai_view.tab = ai::Tab::Memory;
        page.load();
        page.draw_page(&mut p, &mdshared_ui::theme::LIGHT, compact, &m, false, &mut Animator::new());
        assert!(page.rows.iter().any(|r| r.kind == "wrapped-above" && r.label == "Sign in to see the notes and chats kept for an account."));
    }

    #[test]
    fn r3_5_compact_actions_place_the_label_and_approval_note_above_the_choices() {
        let _scope = settings::CacheScope::new();
        let mut page = narrow_ai_test_page();
        page.ai_view.tab = ai::Tab::Assistant;
        page.load();
        let mut bmp = mdshared_text::Bitmap::new(520, 610);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let mut m = Metrics::DEFAULT;
        m.apply_readability(&Settings::with_prefs(json!({"fontSize":"xx-large"}).as_object().unwrap().clone()));
        page.draw_page(&mut p, &mdshared_ui::theme::LIGHT, Rect::new(104., 40., 416., 570.), &m, false, &mut Animator::new());
        let actions = page.row_by_key(settings::page::AI, "ai.actions").unwrap();
        assert_eq!(page.rows[actions].options, ["Off", "Ask first", "Automatic"]);
        assert_eq!(page.wrapped_help(&page.rows[actions]), "Sending and deleting always ask for approval.");
        // every page's choice layout: the label above the choices where it does not fit beside
        // them, the approval note whole under them
        assert_compact_choice(&page, &mut p, actions);
    }

    /// Choice `index` of a compact page: its label beside its control or standing above it,
    /// whole, ending above the control; its help beside it or whole in the rows under it.
    fn assert_compact_choice(page: &Page, p: &mut Painter, index: usize) {
        let row = &page.rows[index];
        let fi = page.form_index(index).unwrap();
        let control = page.form.control_rect(fi);
        let rect = page.form.rect_of_row(fi);
        let layout = page.wrapped_for_row(row);
        if let Some(l) = layout.filter(|l| l.label_rows > 0) {
            let first = index - l.label_rows;
            assert_eq!(page.rows[first].kind, "wrapped-label", "{}: its label stands above it", row.key);
            assert_eq!(page.rows[first].label, row.label);
            let (_, top, h) = page.stacked_text(p, first).unwrap();
            assert!(top >= page.row_rect_of(first).unwrap().y && top + h <= control.y, "{}: the label ends above its control", row.key);
        } else {
            let room = control.x - rect.x - mdshared_ui::settings::INLINE_ROW_PAD_X - 12.0;
            assert!(p.measure(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, &row.label) <= room + 0.5, "{}: the label fits beside its control", row.key);
        }
        let help = page.wrapped_help(row);
        if help.is_empty() { return; }
        if let Some(l) = layout.filter(|l| l.help_rows > 0) {
            let note = index + 1;
            assert_eq!(page.rows[note].kind, "wrapped-help", "{}: its help under it", row.key);
            let first = page.row_rect_of(note).unwrap();
            let last = page.row_rect_of(note + l.help_rows - 1).unwrap();
            let h = p.paragraph_height_wrapped(Face::Ui, FORM_HELP_SIZE, (first.w - 28.0).max(1.0), &help, mdshared_ui::gfx::Wrap::Anywhere);
            assert!(first.y + h <= last.bottom() + 0.5, "{}: its help ends inside its rows", row.key);
        } else {
            let room = control.x - rect.x - mdshared_ui::settings::INLINE_ROW_PAD_X - 12.0;
            assert!(p.measure(Face::Ui, FORM_HELP_SIZE, &help) <= room + 0.5, "{}: its help fits beside its control", row.key);
        }
    }

    #[test]
    fn pr70_4_assistant_tabs_use_a_dropdown_when_segments_cannot_fit() {
        let _scope = settings::CacheScope::new();
        let mut page = narrow_ai_test_page();
        let mut bmp = mdshared_text::Bitmap::new(620, 620);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let mut m = Metrics::DEFAULT;
        m.apply_readability(&Settings::with_prefs(json!({"fontSize":"xx-large"}).as_object().unwrap().clone()));
        for w in [520., 620.] {
            page.draw_page(&mut p, &mdshared_ui::theme::LIGHT, Rect::new(104.0, 40.0, w - 104.0, 560.0),
                &m, false, &mut Animator::new());
            let row = page.row_by_key(settings::page::AI, ai::TAB).unwrap();
            let index = page.form_index(row).unwrap();
            assert!(!page.form.is_segmented(index), "segments overflow at {w} px");
            assert_eq!(page.rows[row].options, ["Connections", "Assistant", "Memory & history"]);
            let r = page.form.control_rect(index);
            let column = page.form.column_rect();
            assert!(column.contains(r.x, r.cy()) && r.right() <= column.right());
        }
    }

    #[test]
    fn fixloop_set02_all_dnd_changes_refresh_the_same_switch_in_place() {
        let centre = include_str!("window/centre.rs");
        let arm = centre.split("CHit::Dnd => {").nth(1).unwrap().split("CHit::Settings").next().unwrap();
        assert!(arm.contains("set_do_not_disturb"));
        let _scope = settings::CacheScope::new();
        let mut page = Page::new(false, settings::Account::default());
        page.open_id(settings::page::NOTIFICATIONS);
        let i = page.row_by_key(settings::page::NOTIFICATIONS, "doNotDisturb").unwrap();
        let id = page.control_id(i);
        assert_eq!(page.apply(id, FormValue::Bool(true)), Act::Applied("doNotDisturb".into()));
        let mut bmp = mdshared_text::Bitmap::new(700, 350);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        page.draw_page(&mut p, &mdshared_ui::theme::LIGHT, Rect::new(0.0, 0.0, 700.0, 350.0),
            &Metrics::DEFAULT, false, &mut Animator::new());
        page.form.focus_row(id);
        let body = page.form.body_rect();
        assert!(page.wheel(body.cx(), body.cy(), 100.0));
        let scroll = page.form.scroll();
        Page::set_do_not_disturb(Some(&mut page), false);
        assert_eq!(Settings::load().prefs.get("doNotDisturb"), Some(&json!(false)));
        assert!(!page.rows[i].on);
        assert_eq!(page.form.value(id), Some(FormValue::Bool(false)));
        assert_eq!(page.form.scroll(), scroll);
        assert_eq!(page.form.focus_id(), Some(id));
    }

    #[test]
    fn fixloop_set03_inline_name_survives_search_page_change_and_settings_reopen() {
        let _scope = settings::CacheScope::new();
        let mut page = Page::new(false, settings::Account::default());
        page.login = Some("test".into());
        page.srv = Some(crate::server_settings::demo_identities());
        page.open_id(settings::page::CONTACTS);
        page.contacts_action("contacts.manage.newBook").unwrap();
        let key = "server.book.newname";
        let i = page.row_by_key(settings::page::CONTACTS, key).unwrap();
        page.apply(page.control_id(i), FormValue::Text("Personal archive 2026".into()));
        page.search("storage usage");
        page.search("");
        page.open_id(settings::page::CONTACTS);
        let i = page.row_by_key(settings::page::CONTACTS, key).expect("draft survived search and page change");
        assert_eq!(page.rows[i].text, "Personal archive 2026");
        let mut reopened = Page::new(false, settings::Account::default());
        reopened.login = page.login.clone();
        reopened.srv = page.srv.clone();
        reopened.open_id(settings::page::CONTACTS);
        reopened.adopt_unsaved(page.take_unsaved());
        let i = reopened.row_by_key(settings::page::CONTACTS, key).expect("draft survived reopening");
        assert_eq!(reopened.rows[i].text, "Personal archive 2026");
    }

    #[test]
    fn fixloop_set08_form_scale_and_calendar_two_line_geometry_follow_metrics() {
        let mut page = Page::new(false, settings::Account::default());
        page.open_id(settings::page::NOTIFICATIONS);
        let mut bmp = mdshared_text::Bitmap::new(1280, 800);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let mut metrics = Metrics::DEFAULT;
        let mut draw = |page: &mut Page, metrics: &Metrics| {
            page.draw_page(&mut p, &mdshared_ui::theme::LIGHT, Rect::new(286.0, 32.0, 994.0, 768.0),
                metrics, false, &mut Animator::new());
            let i = page.row_by_key(settings::page::NOTIFICATIONS, "doNotDisturb").unwrap();
            page.window_rect(page.row_rect_of(i).unwrap()).h
        };
        let before = draw(&mut page, &metrics);
        metrics.apply_readability(&Settings::with_prefs(json!({"fontSize":"xx-large"}).as_object().unwrap().clone()));
        assert!(draw(&mut page, &metrics) > before * 1.4);
    }

    #[test]
    fn fixloop_set09_hidden_assistant_advertises_pending_approval() {
        let panel = include_str!("window/assistant_panel.rs");
        assert!(panel.contains("Approval waiting"));
    }

    #[test]
    fn fixloop_set11_sidebar_scrollbar_drags_and_clicks_its_track() {
        let mut page = Page::new(false, settings::Account::default());
        page.nav_area = Rect::new(58.0, 60.0, 228.0, 400.0);
        page.nav_content = 900.0;
        page.press(280.0, 95.0, Mods::default(), 1);
        page.pointer_move(280.0, 200.0);
        page.release(280.0, 200.0);
        assert!(page.nav_scroll > 200.0);
        let before = page.nav_scroll;
        page.press(280.0, 450.0, Mods::default(), 1);
        page.release(280.0, 450.0);
        assert!(page.nav_scroll > before);
    }

    #[test]
    fn fixloop_set12_privacy_and_preview_help_use_wrapped_rows() {
        let _scope = settings::CacheScope::new();
        let mut page = Page::new(false, settings::Account::default());
        let mut bmp = mdshared_text::Bitmap::new(620, 620);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        page.open_id(settings::page::PRIVACY);
        page.draw_page(&mut p, &mdshared_ui::theme::LIGHT, Rect::new(108.0, 32.0, 512.0, 588.0),
            &Metrics::DEFAULT, false, &mut Animator::new());
        let index = page.row_by_key(settings::page::PRIVACY, "readReceiptResponse").unwrap();
        let row = page.row_rect_of(index).unwrap();
        let label = p.measure(Face::Ui, 13.0, &page.rows[index].label);
        let width = page.form.control_rect(page.form_index(index).unwrap()).x - row.x - 26.0;
        assert!(width >= label || page.rows.iter().any(|r| r.kind == "wrapped-label" && r.label == page.rows[index].label));
        Settings::put(crate::notify::DEVICE_KEY, Some(json!(false)));
        page.open_id(settings::page::NOTIFICATIONS);
        page.draw_page(&mut p, &mdshared_ui::theme::LIGHT, Rect::new(108.0, 32.0, 512.0, 588.0),
            &Metrics::DEFAULT, false, &mut Animator::new());
        let i = page.row_by_key(settings::page::NOTIFICATIONS, crate::notify::PREVIEW_KEY).unwrap();
        let id = page.form.rows()[page.form_index(i).unwrap()].id().unwrap();
        assert!(page.form.disabled_reason(id).is_some());
        assert!(page.rows.iter().any(|r| r.kind == "wrapped-help" && r.label.contains("Available when system notifications are on.")));
    }

    #[test]
    fn fixloop_set13_direct_row_matches_take_priority_over_section_synonyms() {
        let rows = vec![
            row_of("section", "".into(), "Account", "", ""),
            row_of("meter", "quota".into(), "Storage usage", "", ""),
            row_of("button", "logout".into(), "Sign out", "", "Sign out"),
        ];
        let result = matching_rows(rows.clone(), "storage usage", &["Account"], true);
        assert_eq!(result.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["Account", "Storage usage"]);
        assert_eq!(matching_rows(rows, "account space", &["Account"], true).len(), 3);
    }

    #[test]
    fn fixloop_set14_other_addresses_heading_is_advanced() {
        let p = Page::new(false, settings::Account::default());
        let rows = p.other_address_rows(&Settings::load(), "login");
        assert_eq!(rows.iter().filter(|r| account::advanced(r)).map(|r| r.key.as_str()).collect::<Vec<_>>(), [OTHER_ADDRESSES_SECTION]);
    }

    #[test]
    fn search_keeps_matching_rows_with_their_heading() {
        let r = |kind: &str, label: &str| SettingRow { kind: kind.into(), label: label.into(), ..Default::default() };
        let rows = vec![r("section", "Sound"), r("toggle", "Play a sound"), r("select", "Tone"), r("section", "Other"), r("toggle", "Badge")];
        let got: Vec<String> = filter_rows(rows.clone(), "tone", "Notifications").into_iter().map(|r| r.label).collect();
        assert_eq!(got, ["Sound", "Tone"]);
        assert_eq!(filter_rows(rows.clone(), "notif", "Notifications").len(), 5);
        assert!(filter_rows(rows, "zzz", "Notifications").is_empty());
        assert_eq!(lines_preview("a@x.org
b@x.org
", ""), "a@x.org (+1 more lines)");
    }

    #[test]
    fn rows_become_form_rows() {
        let r = |kind: &str| SettingRow { kind: kind.into(), key: "k".into(), label: "L".into(), options: vec!["a".into(), "b".into()], index: 5, ..Default::default() };
        assert!(matches!(form_row(0, &r("section")), Some(Row::Header(_))));
        assert!(matches!(form_row(1, &r("toggle")), Some(Row::Toggle { id: 1, .. })));
        // an index past the options is the last one
        assert!(matches!(form_row(2, &r("select")), Some(Row::Choice { value: 1, .. })));
        assert!(matches!(form_row(3, &r("password")), Some(Row::Text { secret: true, .. })));
        assert!(matches!(form_row(4, &r("textarea")), Some(Row::Action { .. })));
        assert!(form_row(5, &r("mystery")).is_none());
        // a read-only value and a note: text rows with ids of their own, marked by `decorate`
        let v = SettingRow { text: "robin@example.com".into(), ..r("value") };
        assert!(matches!(form_row(7, &v), Some(Row::Text { id, secret: false, .. }) if id == VALUE_ID | 7));
        assert!(matches!(form_row(8, &r("value")), Some(Row::Text { id, .. }) if id == NOTE_ID | 8));
        let empty = SettingRow { kind: "select".into(), ..Default::default() };
        assert!(form_row(6, &empty).is_none());
    }

    #[test]
    fn stored_values_follow_the_row() {
        let s = Settings::with_prefs(Default::default());
        let t = SettingRow { key: "desktop.closeToTray".into(), ..Default::default() };
        assert_eq!(stored_value(&s, &t, &FormValue::Bool(false)), json!(false));
        assert_eq!(stored_value(&s, &t, &FormValue::Text("x".into())), json!("x"));
    }

    #[test]
    fn the_desktop_and_notification_pages_have_their_switches() {
        let s = Settings::with_prefs(Default::default());
        let cfg = crate::ai::Config::default();
        let acc = settings::Account::default();
        let desk: Vec<String> = s.rows(settings::page::DESKTOP, &cfg, &acc).into_iter().map(|r| r.key).collect();
        assert!(desk.contains(&"desktop.closeToTray".to_string()));
        let notes = s.rows("notifications", &cfg, &acc);
        let at = |k: &str| notes.iter().position(|r| r.key == k);
        let preview = at(crate::notify::PREVIEW_KEY).expect("the preview switch");
        assert_eq!(at("doNotDisturb"), Some(1));
        assert_eq!(Some(preview), at(crate::notify::DEVICE_KEY).map(|i| i + 1));
        assert!(notes[preview].on);
        // every row of the two pages has a form row
        for (i, r) in notes.iter().enumerate() { assert!(form_row(i as u32, r).is_some(), "{}", r.key); }
    }

    #[test]
    fn held_setting_control_keys_leave_navigation_available() {
        let _settings = crate::settings::CacheScope::new();
        let mut page = Page::new(false, settings::Account::default());
        for (tab, key) in [("notifications", crate::notify::DEVICE_KEY), ("composing", "defaultReplyMode")] {
            assert!(page.open_id(tab));
            let row = page.control_id(page.row_by_key(tab, key).unwrap());
            assert!(page.form.focus_row(row));
            assert!(page.repeats_activation(&KeyName::Space));
            assert!(page.repeats_activation(&KeyName::Enter));
            assert!(page.repeats_activation(&KeyName::Right));
            assert!(!page.repeats_activation(&KeyName::Down));
            assert!(!page.repeats_activation(&KeyName::Tab));
        }
    }

    /// L11: the pages a session lacks leave the list; Password & sign-in never does; Recover
    /// deleted items stays for a browser sign-in; a search hit opens a hidden page with its note.
    #[test]
    fn pages_the_session_lacks_leave_the_list_and_a_search_still_opens_them() {
        use crate::settings::page;
        let listed = |p: &Page| p.shown().iter().map(|&i| p.tabs[i].id.clone()).collect::<Vec<_>>();
        // Stalwart v1.2.4's shape: the session lists no urn:stalwart:jmap; the account does
        let session = |caps: serde_json::Value| json!({"capabilities": {"urn:ietf:params:jmap:core": {}, "urn:ietf:params:jmap:mail": {}},
            "primaryAccounts": {"urn:ietf:params:jmap:mail": "a"}, "accounts": {"a": {"accountCapabilities": caps}}});
        let bare = Caps::from_session(&session(json!({"urn:ietf:params:jmap:mail": {}})), "a", false);
        assert_eq!(bare, Caps::default());
        let full = Caps::from_session(&session(json!({"urn:ietf:params:jmap:mail": {}, "urn:ietf:params:jmap:sieve": {}, "urn:ietf:params:jmap:vacationresponse": {},
            "urn:ietf:params:jmap:calendars": {}, "urn:ietf:params:jmap:contacts": {}, "urn:ietf:params:jmap:filenode": {}, "urn:stalwart:jmap": {}})), "a", false);
        assert!(full.stalwart && full.sieve && full.files);
        // a password session on such a server keeps Recover listed
        assert!(full.hidden_reason(page::RECOVERY, false).is_none());
        // another account's capabilities do not count for this one
        assert_eq!(Caps::from_session(&session(json!({"urn:stalwart:jmap": {}})), "b", false), Caps::default());
        for id in [page::FILTERS, page::VACATION, page::CALENDAR, page::CONTACTS, page::FILES, page::RECOVERY, page::SECURITY] {
            assert!(full.hidden_reason(id, false).is_none(), "{id}");
        }
        // the capability → page table
        for id in [page::FILTERS, page::VACATION, page::CALENDAR, page::CONTACTS, page::FILES, page::RECOVERY] {
            assert!(bare.hidden_reason(id, false).is_some(), "{id}");
        }
        assert!(bare.hidden_reason(page::SECURITY, false).is_none());
        // out of office also runs on a Sieve vacation script
        assert!(Caps { sieve: true, ..bare }.hidden_reason(page::VACATION, false).is_none());
        // a browser sign-in without the Stalwart scope keeps Recover (its page offers Sign in again)
        assert!(Caps { oauth: true, ..bare }.hidden_reason(page::RECOVERY, false).is_none());
        // no Enterprise licence hides it, whatever the sign-in
        assert!(full.hidden_reason(page::RECOVERY, true).is_some());

        let mut p = Page::new(false, settings::Account::default());
        let all = listed(&p);
        // not known yet (still loading, or the demo): every page stays
        p.set_caps(None);
        assert_eq!(listed(&p), all);
        p.set_caps(Some(bare));
        let shown = listed(&p);
        for id in [page::FILTERS, page::VACATION, page::CALENDAR, page::CONTACTS, page::FILES, page::RECOVERY] {
            assert!(!shown.iter().any(|s| s == id), "{id} listed");
        }
        assert!(shown.iter().any(|s| s == page::SECURITY));
        assert_eq!(shown.len(), all.len() - 6);
        // a search finds a hidden page and opens it with why
        p.search("filters");
        assert!(listed(&p).iter().any(|s| s == page::FILTERS));
        assert!(p.open_id(page::FILTERS));
        assert_eq!(p.tab_id(), page::FILTERS);
        assert_eq!(p.rows[0].label, "Not available on this server");
        // with a server cache, nothing of the unread server part (no endless Loading…)
        p.srv = Some(Default::default());
        p.load();
        assert!(!p.rows.iter().any(|r| r.key.starts_with("server.") || r.label.starts_with("Loading")), "{:?}", p.rows.iter().map(|r| &r.label).collect::<Vec<_>>());
        p.srv = None;
        // a link opens it too, listed while open, and it goes once left
        p.search("");
        assert!(p.open_id(page::CALENDAR));
        assert!(listed(&p).iter().any(|s| s == page::CALENDAR));
        assert_eq!(p.rows[0].label, "Not available on this server");
        assert!(p.open_id(page::GENERAL));
        assert!(!listed(&p).iter().any(|s| s == page::CALENDAR));
        // the same capabilities again change nothing; a full session lists everything
        p.set_caps(Some(full));
        assert_eq!(listed(&p), all);
        // the licence answer arrives while Recover is open: it stays until left (no flash)
        p.srv = Some(Default::default());
        assert!(p.open_id(page::RECOVERY));
        { let srv = p.srv.clone().unwrap(); let mut k = srv.lock().unwrap(); k.account = "a".into(); k.archive_unlicensed = Some("a".into()); }
        p.load();
        assert!(listed(&p).iter().any(|s| s == page::RECOVERY));
        // Recover says it in its own box: the one section, then the reason as a plain line
        assert_eq!((p.rows[0].label.as_str(), p.rows[1].label.as_str()), ("Recoverable items", crate::server_settings::UNLICENSED));
        assert!(p.open_id(page::GENERAL));
        assert!(!listed(&p).iter().any(|s| s == page::RECOVERY));
        // another account's answer does not hide it here
        p.srv.clone().unwrap().lock().unwrap().account = "b".into();
        assert!(p.open_id(page::GENERAL));
        assert!(p.hidden_reason(page::RECOVERY).is_none());
    }

    pub(super) fn white_boxes_fixture_page(tab_id: &str) -> Page {
        let mut page = Page::new(tab_id == settings::page::AI, settings::Account {
            email: "mail@kweb.ovh".into(),
            username: "mail@kweb.ovh".into(),
            kind: "Personal".into(),
            server: "https://mail.kweb.ovh".into(),
            auth: "Password".into(),
        });
        page.login = Some("mail@kweb.ovh".into());
        let mut acc0 = row_of("account-card", "accounts.remove.0".into(), "mail@kweb.ovh", "Current account · mail.kweb.ovh · Password", "Sign out");
        acc0.on = true;
        let acc1 = row_of("account-card", "accounts.remove.1".into(), "admin@class-compass.org", "Saved sign-in · mail.kweb.ovh · Single sign-on", "Remove");
        page.managed_accounts = vec![
            row_of("section", "".into(), "Signed-in accounts", "", ""),
            acc0,
            acc1,
            row_of("button", "accounts.add".into(), "Add another account", "", "Add account"),
        ];
        let cache = crate::server_settings::demo_identities();
        {
            let mut k = cache.lock().unwrap();
            k.demo = false;
            k.account = "mail@kweb.ovh".into();
            k.ids_loaded = true;
            k.identities = vec![
                json!({"id":"id1", "name":"mail@kweb.ovh", "email":"mail@kweb.ovh"}),
                json!({"id":"id2", "name":"Postmaster", "email":"postmaster@kweb.ovh"}),
            ];
            k.quota = vec![json!({"resourceType":"octets", "scope":"account", "used":672 * 1024 * 1024, "hardLimit":50i64 * 1024 * 1024 * 1024})];
            k.mailboxes = vec![
                json!({"id":"in", "role":"inbox", "name":"Inbox", "totalEmails":20, "unreadEmails":3}),
                json!({"id":"p", "name":"Projects", "totalEmails":12, "isSubscribed":false}),
                json!({"id":"c", "parentId":"p", "name":"Clients", "totalEmails":4}),
                json!({"id":"a", "name":"Archive", "role":"archive", "totalEmails":105}),
            ];
            k.calendars = crate::server_settings::sorted_calendars(&[
                json!({"id":"a", "name":"Personal", "color":"#3b82f6", "isDefault":true, "isVisible":true, "sortOrder":1}),
                json!({"id":"b", "name":"Work", "color":"#22c55e", "isDefault":false, "isVisible":true, "sortOrder":2}),
                json!({"id":"c", "name":"Weekend", "color":"#a855f7", "isDefault":false, "isVisible":false, "sortOrder":3}),
            ]);
            k.books = vec![
                json!({"id":"main", "name":"Personal", "isDefault":true}),
                json!({"id":"work", "name":"Work", "isDefault":false}),
            ];
            k.contact_categories = Some(Ok(crate::contacts::categories::Snapshot::from_cards(vec![
                json!({"id":"one", "keywords":{"Family":true}, "addressBookIds":{"main":true}}),
                json!({"id":"two", "keywords":{"Work":true}, "addressBookIds":{"work":true}}),
            ])));
            k.filters_loaded = true;
            k.rules = crate::rule_settings::demo_rules();
            k.vac_account = k.account.clone();
            k.vacation = Some(json!({
                "isEnabled": true, "subject": "Away", "textBody": "Back soon",
                "htmlBody": "<p>Back <strong>soon</strong></p>", "fromDate": null,
                "toDate": "2026-12-22T12:00:00Z",
            }));
            k.vac_filters = Some(crate::vacation::Filters { forward_available: true, audience_available: true, ..Default::default() });
            k.vac_domains = vec!["kweb.ovh".into()];
            k.sec.checked = true;
            k.sec.cap = Some(crate::security::CAPABILITIES[0]);
            k.sec.password_session = true;
            k.sec.api_keys_available = true;
            k.sec.crypto_available = true;
            k.sec.app_passwords = vec![crate::security::Credential {
                id: "app1".into(), description: "Phone Mail".into(), created_at: None, expires_at: None, allowed_ips: vec![],
            }];
            k.sec.api_keys = vec![crate::security::Credential {
                id: "key1".into(), description: "Automation".into(), created_at: None, expires_at: None, allowed_ips: vec![],
            }];
        }
        page.srv = Some(cache);
        assert!(page.open_id(tab_id), "open {tab_id}");
        page.server_ready = true;
        page.load();
        page
    }

    const PLAIN_PAGES: [&str; 4] = [settings::page::PRIVACY, settings::page::NOTIFICATIONS, settings::page::GENERAL, settings::page::DESKTOP];

    #[test]
    fn plain_pages_boxes_keep_text_off_their_edges_across_sizes_and_themes() {
        let _scope = settings::CacheScope::new();
        Settings::put(crate::device_sync::ENABLED, Some(json!(false)));
        let out = std::env::var_os("MDMAIL_SETTINGS_RENDER_OUT").map(std::path::PathBuf::from);
        let mut gfx = crate::ui::settings_page::test_gfx();
        for tab in PLAIN_PAGES {
            for (theme, dark) in [("light", false), ("dark", true)] {
                for (w, h) in [(580u32, 2000u32), (520u32, 480u32)] {
                    let mut page = white_boxes_fixture_page(tab);
                    let pal = super::super::metrics::Colours::new(dark).pal;
                    let mut bmp = mdshared_text::Bitmap::new(w, h);
                    let rect = Rect::new(0.0, 0.0, w as f32, h as f32);
                    let mut paint = |page: &mut Page, bmp: &mut mdshared_text::Bitmap| {
                        bmp.clear(pal.page);
                        page.draw_page(&mut Painter::new(bmp, &mut gfx, 1.0), &pal, rect, &Metrics::DEFAULT, false, &mut Animator::new());
                    };
                    paint(&mut page, &mut bmp);
                    let case = format!("{tab} {theme} {w}x{h}");
                    if let Some(out) = &out {
                        let height = if h == 2000 { (page.form.rect_of_row(page.form.rows().len() - 1).bottom() + 8.0).ceil().min(h as f32) as u32 } else { h };
                        super::super::shot::write_png(&out.join(format!("{tab}-{theme}-{w}x{h}.png")), w, height, &bmp.pixels).unwrap();
                    }
                    let col = page.form.column_rect();
                    let body = page.form.body_rect();
                    assert!(col.w > 0.0 && body.h > 16.0, "{case}: empty viewport");
                    // the column is left-aligned: it starts at the page's left padding, not centred
                    assert!(col.x < w as f32 * 0.2, "{case}: column starts at {}", col.x);
                    let card = card_fill(&pal);
                    let mut boxes = 0;
                    let mut groups = vec![];
                    for (group, _) in page.form.rows().iter().filter(|r| matches!(r, Row::Header(_))).enumerate() {
                        groups.push(page.form.group_rect(group));
                    }
                    loop {
                        for rect in groups.iter().filter(|r| r.w > 0.0 && r.y >= body.y && r.bottom() <= body.bottom()) {
                            boxes += 1;
                            let inside = Rect::new(rect.x + 3.0, rect.y + 3.0, 5.0, 5.0);
                            assert!(rect_has_rgb(&bmp, w, h, inside, card, 6), "{case}: box {rect:?} is not a white box");
                            for x in [rect.x + 2.0, rect.right() - 8.0] {
                                let edge = Rect::new(x, rect.y + 6.0, 6.0, (rect.h - 12.0).max(0.0));
                                for ink in [pal.text, pal.muted] {
                                    assert!(!rect_has_rgb(&bmp, w, h, edge, ink, 4), "{case}: text at box edge {edge:?}");
                                }
                            }
                        }
                        if !page.form.wheel(body.cx(), body.cy(), body.h - 16.0) { break; }
                        paint(&mut page, &mut bmp);
                        groups.clear();
                        for (group, _) in page.form.rows().iter().filter(|r| matches!(r, Row::Header(_))).enumerate() {
                            groups.push(page.form.group_rect(group));
                        }
                    }
                    assert!(boxes > 0, "{case}: no section box was painted");
                }
            }
        }
    }

    #[test]
    fn plain_pages_say_what_the_mockups_say() {
        let _scope = settings::CacheScope::new();
        assert_eq!(subtitle(settings::page::PRIVACY), "Control what messages can load and when mdmail sends receipts.");
        assert_eq!(subtitle(settings::page::NOTIFICATIONS), "Choose the mail and calendar alerts you receive.");
        // Phase 3 (L03): every page has its one purpose sentence (the mockup left this one out)
        assert_eq!(subtitle(settings::page::GENERAL), "Choose how dates and times are shown.");
        assert_eq!(subtitle(settings::page::DESKTOP), "Control how mdmail starts and handles links on this computer.");
        let labels = |tab: &str| -> Vec<String> {
            white_boxes_fixture_page(tab).rows.iter().filter(|r| !is_card_wrapped(r)).map(|r| r.label.clone()).collect()
        };
        // every control and action of the four feature inventories is still there, in the mockups' order
        assert_eq!(labels(settings::page::PRIVACY), ["Images & external content", "Remote content", "Trusted senders", "Sync with address book",
            "Read receipts", "Ask for a read receipt", "Request delivery notifications by default", "Respond to read-receipt requests",
            "Sender pictures", "Show sender logos", "Gravatar photos", "Show sender pictures in Spam", "Refresh sender icons"]);
        assert_eq!(labels(settings::page::NOTIFICATIONS), ["Do not disturb", "Pause notifications", "New mail", "Email notifications", "Inbox only",
            "Sound for new mail", "Unread count on the taskbar icon", "Count unread mail in all accounts", "Calendar notifications",
            "Event notifications", "Sound for reminders", "Sound", "Notification sound", "On this computer", "Show system notifications",
            "Show the message in notifications"]);
        assert_eq!(labels(settings::page::GENERAL), ["Dates & times", "Date format", "Date format region", "Time format", "First day of week"]);
        let desktop = labels(settings::page::DESKTOP);
        assert_eq!(&desktop[..6], ["Starting and closing", "Start when you sign in to your computer", "Start in the tray",
            "Keep running in the tray when closed", "Mail links and files", "How links open"]);
        // the mail link rows come before the calendar link rows
        let at = |label: &str| desktop.iter().position(|l| l == label);
        let mail = at("Use mdmail for mailto: links").or_else(|| at("mailto: links")).expect("mailto row");
        let calendar = desktop.iter().position(|l| l.contains("calendar links") || l.contains("Calendar links")).expect("calendar row");
        assert!(mail < calendar, "{desktop:?}");
        let page = white_boxes_fixture_page(settings::page::PRIVACY);
        let trusted = page.rows.iter().find(|r| r.kind == "textarea").unwrap();
        assert!(form_row(1, trusted) == Some(Row::action(1, "Trusted senders", "Edit list\u{2026}").help(lines_preview(&trusted.text, &trusted.desc))));
        let book = page.rows.iter().find(|r| r.key == crate::trustbook::SETTING_KEY).unwrap();
        assert!(book.desc.starts_with("Use the account\u{2019}s Trusted Senders address book"), "{}", book.desc);
    }

    #[test]
    fn plain_pages_wrapped_help_rows_have_even_spacing_and_the_read_receipt_choice_stays_on_one_line() {
        let _scope = settings::CacheScope::new();
        Settings::put(crate::device_sync::ENABLED, Some(json!(false)));
        let mut gfx = crate::ui::settings_page::test_gfx();
        // (the row's height with its wrapped help rows, the number of those help rows, one help row's height)
        let height_of = |page: &Page, key: &str| -> (f32, usize, f32) {
            let i = page.rows.iter().position(|r| r.key == key).unwrap_or_else(|| panic!("{key}"));
            let top = page.row_rect_of(i).unwrap();
            let (mut bottom, mut lines, mut line_h) = (top, 0, 0.0);
            let mut j = i + 1;
            while page.rows.get(j).is_some_and(|r| r.kind == "wrapped-help" && r.text != "section") {
                bottom = page.row_rect_of(j).unwrap();
                line_h = bottom.h;
                lines += 1;
                j += 1;
            }
            (bottom.bottom() - top.y, lines, line_h)
        };
        // a larger text size stands in for a platform whose font is wider: both the fitting and the
        // wrapping cases of every check below are met on some size
        for font_size in ["medium", "xx-large"] {
        let mut metrics = Metrics::DEFAULT;
        metrics.apply_readability(&Settings::with_prefs(json!({"fontSize": font_size}).as_object().unwrap().clone()));
        let draw = |page: &mut Page, gfx: &mut mdshared_ui::gfx::Gfx| {
            let pal = super::super::metrics::Colours::new(false).pal;
            let mut bmp = mdshared_text::Bitmap::new(580, 2400);
            bmp.clear(pal.page);
            page.draw_page(&mut Painter::new(&mut bmp, gfx, 1.0), &pal, Rect::new(0.0, 0.0, 580.0, 2400.0), &metrics, false, &mut Animator::new());
        };
        // how many lines a help wraps to depends on the platform font; what is left over once the
        // wrapped help rows are taken off (padding and the label line) does not, and is the same
        // for every row of such a box
        let overhead = |(height, lines, line_h): (f32, usize, f32)| height - lines as f32 * line_h;
        let mut page = white_boxes_fixture_page(settings::page::NOTIFICATIONS);
        Settings::put(crate::notify::DEVICE_KEY, Some(json!(true)));
        page.load();
        draw(&mut page, &mut gfx);
        let preview = height_of(&page, crate::notify::PREVIEW_KEY);
        let count = height_of(&page, "unreadBadgeAllAccounts");
        assert!(preview.1 > 0 && count.1 > 0, "both helps wrap in this narrow column: {preview:?} {count:?}");
        assert!((overhead(preview) - overhead(count)).abs() <= 1.0, "preview row {preview:?} vs count row {count:?}");
        // a row with the same help rows is as tall (one help row holds one or two short lines and is
        // padded taller for two, so the help rows' height must match too, not only their number)
        if preview.1 == count.1 && (preview.2 - count.2).abs() <= 1.0 { assert!((preview.0 - count.0).abs() <= 1.0, "{preview:?} {count:?}"); }
        let mut page = white_boxes_fixture_page(settings::page::PRIVACY);
        draw(&mut page, &mut gfx);
        let receipt = height_of(&page, "readReceiptResponse");
        let remote = height_of(&page, "externalContentPolicy");
        let i = page.rows.iter().position(|r| r.key == "readReceiptResponse").unwrap();
        let layout = page.wrapped_for_row(&page.rows[i]);
        assert!(layout.is_none_or(|l| l.dropdown), "the read-receipt choice is a drop-down");
        // the label is beside the drop-down exactly when it fits there (measured, not assumed)
        let row = page.row_rect_of(i).unwrap();
        let control = page.form.control_rect(page.form_index(i).unwrap());
        let label_w = Painter::new(&mut mdshared_text::Bitmap::new(8, 8), &mut gfx, 1.0).measure(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, &page.rows[i].label);
        let side = row.w - control.w - 42.0;
        let stacked = layout.is_some_and(|l| l.label_rows > 0);
        if label_w + 2.0 < side { assert!(!stacked, "label {label_w} fits beside the drop-down ({side} px) but is stacked"); }
        if label_w > side + 2.0 { assert!(stacked, "label {label_w} does not fit ({side} px) but is not stacked"); }
        if !stacked {
            // help directly under the label: no taller than Remote content, whose help wraps the same way
            assert!(overhead(receipt) <= overhead(remote) + 1.0, "read-receipt row {receipt:?}, Remote content {remote:?}");
        }
            }
    }

    #[test]
    fn plain_pages_advanced_row_follows_the_sidebar_switch_and_search() {
        let _scope = settings::CacheScope::new();
        let has = |page: &Page| page.rows.iter().any(|r| r.key == "showAvatarsInJunk");
        Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(true)));
        let mut page = white_boxes_fixture_page(settings::page::PRIVACY);
        assert!(has(&page));
        assert!(page.rows.iter().filter(|r| (registry::spec(settings::page::PRIVACY).advanced)(r)).count() == 1);
        Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(false)));
        page.load();
        assert!(!has(&page), "Advanced row hidden while the switch is off");
        for other in [settings::page::NOTIFICATIONS, settings::page::GENERAL, settings::page::DESKTOP] {
            assert!(!white_boxes_fixture_page(other).rows.iter().any(|r| (registry::spec(other).advanced)(r)), "{other} has no Advanced rows");
        }
        // every other privacy row stays
        for key in ["externalContentPolicy", "requestReadReceiptDefault", "requestDsnDefault", "readReceiptResponse", "senderFavicons", "gravatarAvatars", "avatars.refresh"] {
            assert!(page.rows.iter().any(|r| r.key == key), "{key}");
        }
        page.search("spam");
        assert!(page.open_id(settings::page::PRIVACY));
        assert!(has(&page), "search still finds the Advanced row");
        Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(true)));
        let mut page = white_boxes_fixture_page(settings::page::PRIVACY);
        // the tag is painted beside the label
        let mut bmp = mdshared_text::Bitmap::new(580, 1600);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pal = super::super::metrics::Colours::new(false).pal;
        bmp.clear(pal.page);
        page.draw_page(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, Rect::new(0.0, 0.0, 580.0, 1600.0), &Metrics::DEFAULT, false, &mut Animator::new());
        let i = page.rows.iter().position(|r| r.key == "showAvatarsInJunk").unwrap();
        let row = page.row_rect_of(i).unwrap();
        let tag = Rect::new(row.x + 14.0, row.y, row.w * 0.6, 40.0);
        assert!(rect_has_rgb(&bmp, 580, 1600, tag, registry::tag_fill(&pal, card_fill(&pal)), 3), "Advanced tag fill missing at {tag:?}");
    }

    fn pixel_rgb(bmp: &mdshared_text::Bitmap, w: u32, h: u32, x: i32, y: i32) -> [u8; 3] {
        let x = x.clamp(0, w as i32 - 1) as usize;
        let y = y.clamp(0, h as i32 - 1) as usize;
        let i = (y * w as usize + x) * 4;
        [bmp.pixels[i + 2], bmp.pixels[i + 1], bmp.pixels[i]]
    }

    pub(super) fn rect_has_rgb(bmp: &mdshared_text::Bitmap, w: u32, h: u32, r: Rect, target: [u8; 3], tol: u8) -> bool {
        let x0 = (r.x.floor().max(0.0) as i32).min(w as i32);
        let x1 = (r.right().ceil().max(0.0) as i32).min(w as i32);
        let y0 = (r.y.floor().max(0.0) as i32).min(h as i32);
        let y1 = (r.bottom().ceil().max(0.0) as i32).min(h as i32);
        let close = |a: [u8; 3], b: [u8; 3]| {
            a[0].abs_diff(b[0]) <= tol && a[1].abs_diff(b[1]) <= tol && a[2].abs_diff(b[2]) <= tol
        };
        (y0..y1).any(|y| (x0..x1).any(|x| close(pixel_rgb(bmp, w, h, x, y), target)))
    }

    #[test]
    fn white_boxes_keep_help_inside_their_padding() {
        let _scope = settings::CacheScope::new();
        Settings::put(crate::device_sync::ENABLED, Some(json!(false)));
        crate::tags::save_for("mail@kweb.ovh", &crate::tags::defaults());
        let out = std::env::var_os("MDMAIL_SETTINGS_RENDER_OUT").map(std::path::PathBuf::from);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let (w, h) = (580, 2400);
        for tab in [settings::page::ACCOUNT, settings::page::SECURITY, settings::page::FOLDERS,
            settings::page::VACATION, settings::page::CALENDAR, settings::page::CONTACTS, settings::page::FILTERS,
            settings::page::COMPOSING]
        {
            for (theme, dark) in [("light", false), ("dark", true)] {
                let mut page = white_boxes_fixture_page(tab);
                if tab == settings::page::SECURITY {
                    {
                        let mut cache = page.srv.as_ref().unwrap().lock().unwrap();
                        cache.sec.account = cache.account.clone();
                        cache.sec.mail_apps_read = true;
                    }
                    page.load();
                }
                let pal = super::super::metrics::Colours::new(dark).pal;
                let mut bmp = mdshared_text::Bitmap::new(w, h);
                bmp.clear(pal.page);
                page.draw_page(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal,
                    Rect::new(0.0, 0.0, w as f32, h as f32), &Metrics::DEFAULT, false, &mut Animator::new());
                if let Some(out) = &out {
                    let bottom = page.form.rect_of_row(page.form.rows().len() - 1).bottom();
                    let height = (bottom + 8.0).ceil().min(h as f32) as u32;
                    super::super::shot::write_png(&out.join(format!("{tab}-{theme}.png")), w, height, &bmp.pixels).unwrap();
                }

                let body = page.form.body_rect();
                let mut groups = page.form.rows().iter().filter(|r| matches!(r, Row::Header(_))).enumerate()
                    .map(|(group, _)| page.form.group_rect(group)).collect::<Vec<_>>();
                groups.extend(page.calendar.card_rects());
                let filter_cards = page.filters.card_rects();
                groups.extend(&filter_cards);
                for rect in groups.into_iter().filter(|r| r.w > 0.0 && r.y >= body.y && r.bottom() <= body.bottom()) {
                    for x in [rect.x + 2.0, rect.right() - 8.0] {
                        let edge = Rect::new(x, rect.y + 6.0, 6.0, (rect.h - 12.0).max(0.0));
                        for ink in [pal.text, pal.muted] {
                            assert!(!rect_has_rgb(&bmp, w, h, edge, ink, 4), "{tab} {theme}: text at box edge {edge:?}");
                        }
                    }
                }
                if tab == settings::page::SECURITY {
                    let i = page.rows.iter().position(|r| r.label == "Encryption at rest").unwrap();
                    assert_eq!(page.rows[i + 1].kind, "wrapped-help");
                    assert_eq!(page.rows[i + 1].label, page.section_desc(&page.rows[i]));
                    let note = page.rows.iter().find(|r| r.label.starts_with("Your mail server didn't share")).unwrap();
                    // a note too wide for its row wraps instead of being cut off; on a platform whose font fits it
                    // on one line it needs no wrap layout
                    let i = page.rows.iter().position(|r| std::ptr::eq(r, note)).unwrap();
                    let row_w = page.row_rect_of(i).unwrap().w;
                    let text_w = Painter::new(&mut bmp, &mut gfx, 1.0).measure(Face::Ui, 12.0, &note.label);
                    assert!(page.wrapped_for_row(note).is_some() || text_w <= row_w,
                        "{theme}: the note is {text_w} px wide in a {row_w} px row and does not wrap");
                }
                if tab == settings::page::FILTERS {
                    let i = page.rows.iter().position(|r| r.label == "No active script").unwrap();
                    let row = page.row_rect_of(i).unwrap();
                    assert!(row.h >= 46.0, "the 34px script icon needs room above and below it");
                    for rect in filter_cards {
                        let band = Rect::new(rect.x + 36.0, rect.bottom() - 6.0, rect.w - 72.0, 4.0);
                        assert!(!rect_has_rgb(&bmp, w, h, band, pal.muted, 4), "{theme}: Then line touches the bottom of {rect:?}");
                    }
                }
                if tab == settings::page::CONTACTS {
                    let order = page.row_rect_for_key("contacts.orderPreview").unwrap();
                    let sort = page.row_rect_for_key("sortContactsByLastName").unwrap();
                    assert_eq!(order.h, sort.h, "Order preview uses the same padding as the surrounding rows");
                }
                if tab == settings::page::FOLDERS {
                    let i = page.row_by_key(tab, "nestedTags").unwrap() + 1;
                    let help = &page.rows[i];
                    assert_eq!(help.kind, "wrapped-help");
                    let first = page.row_rect_of(i).unwrap();
                    let last = page.row_rect_of(i + help.index as usize - 1).unwrap();
                    let height = Painter::new(&mut bmp, &mut gfx, 1.0).paragraph_height_wrapped(
                        Face::Ui, FORM_HELP_SIZE, first.w - 2.0 * mdshared_ui::settings::INLINE_ROW_PAD_X,
                        &help.label, mdshared_ui::gfx::Wrap::Anywhere);
                    assert!(first.y + WRAPPED_HELP_TOP + height + WRAPPED_HELP_BOTTOM <= last.bottom(),
                        "{theme}: wrapped tag help needs padding above the divider");
                }
                if matches!(tab, settings::page::CALENDAR | settings::page::VACATION) {
                    let key = if tab == settings::page::CALENDAR { "defaultEventLength" } else { vacation::FORWARD_TO };
                    let i = page.row_by_key(tab, key).unwrap();
                    assert_eq!(page.rows[i + 1].kind, "wrapped-help", "{tab}/{key}");
                    assert_eq!(page.rows[i + 1].label, page.wrapped_help(&page.rows[i]));
                }
            }
        }
    }

    #[test]
    fn downward_dropdown_keeps_wrapped_help_beside_and_below_it() {
        let _scope = settings::CacheScope::new();
        let mut page = white_boxes_fixture_page(settings::page::CALENDAR);
        let (w, h) = (580, 2000);
        let body = Rect::new(0.0, 0.0, w as f32, h as f32);
        let pal = mdshared_ui::theme::LIGHT;
        let mut gfx = crate::ui::settings_page::test_gfx();
        let paint = |page: &mut Page, gfx: &mut mdshared_ui::gfx::Gfx| {
            let mut bmp = mdshared_text::Bitmap::new(w, h);
            page.draw_page(&mut Painter::new(&mut bmp, gfx, 1.0), &pal, body, &Metrics::DEFAULT, false, &mut Animator::new());
            bmp
        };
        let before = paint(&mut page, &mut gfx);
        let i = page.row_by_key(settings::page::CALENDAR, "defaultEventLength").unwrap();
        let anchor = page.control_rect_of(i, None).unwrap();
        page.press(anchor.cx(), anchor.cy(), Mods::default(), 1);
        page.release(anchor.cx(), anchor.cy());
        assert!(page.dropdown_open());
        let mut after = paint(&mut page, &mut gfx);
        let form_body = page.form.body_rect();
        let popup = page.choice_popup_rect(&mut Painter::new(&mut after, &mut gfx, 1.0), form_body).unwrap();
        assert!(popup.y >= anchor.bottom(), "exercise a dropdown that opens below its control");
        for beside in [true, false] {
            let band = page.rows.iter().enumerate().filter(|(_, r)| is_card_wrapped(r) && r.kind == "wrapped-help")
                .filter_map(|(i, _)| page.row_rect_of(i))
                .find(|r| if beside { r.y > popup.y && r.y + 20.0 < popup.bottom() }
                    else { r.y > popup.bottom() + 18.0 && r.bottom() < h as f32 })
                .expect("wrapped help outside the popup");
            let sample = Rect::new(band.x + 14.0, band.y + 2.0, 80.0, 16.0);
            assert!(sample.right() < popup.x);
            assert!(rect_has_rgb(&before, w, h, sample, pal.muted, 8));
            assert!(rect_has_rgb(&after, w, h, sample, pal.muted, 8), "wrapped help disappeared at {sample:?}");
        }
    }

    #[test]
    fn white_boxes_layout_on_all_seven_redesigned_pages_across_sizes_scales_and_themes() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pages = [
            settings::page::ACCOUNT,
            settings::page::SECURITY,
            settings::page::FOLDERS,
            settings::page::VACATION,
            settings::page::CALENDAR,
            settings::page::CONTACTS,
            settings::page::FILTERS,
            settings::page::COMPOSING,
        ];
        for &tab in &pages {
            for &(w, h) in &[(1280u32, 800u32), (520u32, 480u32)] {
                for &font_size in &["medium", "xx-large"] {
                    for &dark in &[false, true] {
                        let pal = super::super::metrics::Colours::new(dark).pal;
                        let card = card_fill(&pal);
                        assert_ne!(card, pal.page, "light and dark themes distinguish card_fill from page");
                        let mut m = Metrics::DEFAULT;
                        m.apply_readability(&Settings::with_prefs(json!({"fontSize": font_size}).as_object().unwrap().clone()));
                        let zoom = m.text_scale;
                        let mut page = white_boxes_fixture_page(tab);
                        // Account/Filters/Calendar have full-width page areas; simulate desktop right pane vs narrow single pane.
                        let page_rect = if w == 1280 {
                            Rect::new(NAV_W + 52.0, 32.0, w as f32 - NAV_W - 52.0, h as f32 - 32.0)
                        } else {
                            Rect::new(0.0, 0.0, w as f32, h as f32)
                        };
                        let mut bmp = mdshared_text::Bitmap::new(w, h);
                        let mut paint = |page: &mut Page, bmp: &mut mdshared_text::Bitmap| {
                            bmp.clear(pal.page);
                            page.draw_page(&mut Painter::new(bmp, &mut gfx, 1.0), &pal, page_rect, &m, false, &mut Animator::new());
                        };
                        paint(&mut page, &mut bmp);
                        let col = page.form.column_rect();
                        let body = page.form.body_rect();
                        let case = format!("{tab} {w}x{h} {font_size} dark={dark}");
                        assert!(col.w > 0.0 && body.h > 16.0, "{case}: empty viewport");
                        assert_eq!(page.form.scroll(), 0.0, "{case}: start at the top of the form");
                        let mut samples = Vec::new();

                        // 1) Collect Form sections (headers and their boxes) and verify alignment, containment,
                        //    non-overlap, uniform section gap, card fill colour, and full-width dividers.
                        let form_rows = page.form.rows();
                        let source_rows: Vec<_> = page.rows.iter().filter(|r| form_row(0, r).is_some()).collect();
                        let mut header_count = 0usize;
                        let mut prev_card_bottom: Option<f32> = None;
                        let mut saw_card = false;
                        for (fi, frow) in form_rows.iter().enumerate() {
                            if !matches!(frow, Row::Header(_)) { continue; }
                            let c = header_count;
                            header_count += 1;
                            // Skip the trailing scroll-tail header and non-section spacer headers
                            // (such as Filters' inter-card spacers and Calendar's wrapped section desc).
                            if fi + 1 == form_rows.len() { continue; }
                            let row = source_rows[fi];
                            let description = |r: &SettingRow| r.kind.starts_with("wrapped-") && r.text == "section";
                            if description(row) { continue; }
                            if row.kind != "section" {
                                prev_card_bottom = None;
                                continue;
                            }
                            let hr = page.form.rect_of_row(fi);
                            assert!((hr.x - col.x).abs() <= 1.0,
                                "{tab} {w}x{h} {font_size} dark={dark}: header {fi} left edge {} != col.x {}", hr.x, col.x);
                            // Check uniform INLINE_GROUP_GAP between the previous section box and this heading.
                            if let Some(prev_bottom) = prev_card_bottom.take() {
                                let gap = hr.y - prev_bottom;
                                assert!((gap - mdshared_ui::settings::INLINE_GROUP_GAP).abs() <= 1.5,
                                    "{tab} {w}x{h} {font_size} dark={dark}: section gap before header {fi} is {gap}, expected {}",
                                    mdshared_ui::settings::INLINE_GROUP_GAP);
                            }
                            // Wrapped descriptions are Header rows in the toolkit. The box
                            // belongs to the last such row, while its heading is still at fi.
                            let wrapped = source_rows[fi + 1..].iter().take_while(|r| description(r)).count();
                            let first_row = fi + wrapped + 1;
                            let group_box = page.form.group_rect(c + wrapped);
                            if form_rows.get(first_row).is_some_and(|r| !matches!(r, Row::Header(_))) {
                                assert!(group_box.w > 0.0 && group_box.h > 0.0,
                                    "{case}: no box under {}", row.label);
                            }
                            if group_box.w > 0.0 && group_box.h > 0.0 {
                                saw_card = true;
                                assert!((group_box.x - col.x).abs() <= 1.0 && (group_box.x - hr.x).abs() <= 1.0,
                                    "{tab} {w}x{h} {font_size} dark={dark}: group {c} box.x {} != heading.x {}", group_box.x, hr.x);
                                assert!((group_box.w - col.w).abs() <= 1.0,
                                    "{tab} {w}x{h} {font_size} dark={dark}: group {c} box.w {} != col.w {}", group_box.w, col.w);
                                prev_card_bottom = Some(group_box.bottom());

                                // Verify every row of this group lies inside its section box without overlap.
                                let mut prev_row_bottom: Option<f32> = None;
                                let mut paired_control = None;
                                let mut group_row_count = 0usize;
                                for (ri, rrow) in form_rows.iter().enumerate().skip(first_row) {
                                    if matches!(rrow, Row::Header(_)) { break; }
                                    let rr = page.form.rect_of_row(ri);
                                    let r = source_rows[ri];
                                    assert!(rr.x >= group_box.x - 0.5 && rr.right() <= group_box.right() + 0.5
                                        && rr.y >= group_box.y - 0.5 && rr.bottom() <= group_box.bottom() + 0.5,
                                        "{tab} {w}x{h} {font_size} dark={dark}: row {ri} {rr:?} outside box {group_box:?}");
                                    if let Some(pb) = prev_row_bottom {
                                        assert!(rr.y >= pb - 0.5,
                                            "{tab} {w}x{h} {font_size} dark={dark}: row {ri} overlaps previous ({rr:?} vs bottom {pb})");
                                        // Sample full-width dividers between ordinary rows.
                                        let div_y = rr.y - 1.0;
                                        let custom = is_card_wrapped(r) || matches!(r.kind.as_str(), "vacation-space" | "vacation-template" | "vacation-preview");
                                        if !custom && paired_control != Some(ri)
                                            && !matches!(tab, settings::page::CALENDAR | settings::page::FILTERS)
                                        {
                                            for x in [group_box.x + 3.0, group_box.right() - 8.0] {
                                                samples.push((Rect::new(x, div_y - 1.0, 5.0, 3.0), pal.line, 8,
                                                    format!("divider before {} ({ri})", r.label)));
                                            }
                                        }
                                    }
                                    // A wrapped label and its control share a row visually.
                                    if matches!(r.kind.as_str(), "wrapped-label" | "wrapped-memory" | "wrapped-above") {
                                        paired_control = Some(ri + r.index.max(1) as usize);
                                    }
                                    prev_row_bottom = Some(rr.bottom());
                                    group_row_count += 1;
                                }

                                if group_row_count > 0 {
                                    let sample = Rect::new(group_box.x + 3.0, group_box.y + 3.0, 6.0, 6.0);
                                    samples.push((sample, card, 6, format!("box fill under {}", row.label)));
                                }
                            }
                        }

                        // 2) Verify the Calendar box's full-width dividers and the individual Filters cards.
                        if tab == settings::page::CALENDAR {
                            let mut previous: Option<Rect> = None;
                            for cr in page.calendar.card_rects() {
                                saw_card = true;
                                assert!((cr.x - col.x).abs() <= 1.0 && (cr.w - col.w).abs() <= 1.0,
                                    "calendar {w}x{h} {font_size} dark={dark}: row {cr:?} misaligned with col {col:?}");
                                if let Some(prev) = previous {
                                    assert!((cr.y - prev.bottom()).abs() <= 0.5, "calendar rows should meet at their divider");
                                    for x in [cr.x + 2.0, cr.cx(), cr.right() - 5.0] {
                                        samples.push((Rect::new(x, cr.y - 1.0, 3.0, 1.5), pal.line, 8, "calendar divider".into()));
                                    }
                                }
                                samples.push((Rect::new(cr.x + 3.0, cr.y + 3.0, 5.0, 5.0), card, 6, "calendar box fill".into()));
                                previous = Some(cr);
                            }
                        }
                        if tab == settings::page::FILTERS {
                            let mut prev_card: Option<Rect> = None;
                            for cr in page.filters.card_rects() {
                                saw_card = true;
                                assert!((cr.x - col.x).abs() <= 1.0 && (cr.w - col.w).abs() <= 1.0,
                                    "filters {w}x{h} {font_size} dark={dark}: card {cr:?} misaligned with col {col:?}");
                                if let Some(prev) = prev_card {
                                    assert!(cr.y >= prev.bottom() - 0.5, "filter cards overlap: {prev:?} vs {cr:?}");
                                }
                                samples.push((Rect::new(cr.x + 3.0, cr.y + 3.0, 5.0, 5.0), card, 6, "filter card fill".into()));
                                prev_card = Some(cr);
                            }
                        }
                        assert!(saw_card && !samples.is_empty(), "{case}: no section boxes or cards found");

                        // Visit the complete page without changing the viewport width or text
                        // scale. The overlap lets each sample fit fully inside some frame.
                        loop {
                            let scroll = page.form.scroll();
                            samples.retain(|(rect, colour, tolerance, label)| {
                                let visible = Rect::new(rect.x, rect.y - scroll, rect.w, rect.h);
                                if visible.y < body.y || visible.bottom() > body.bottom() { return true; }
                                let sample = scale_rect(visible, zoom);
                                assert!(rect_has_rgb(&bmp, w, h, sample, *colour, *tolerance),
                                    "{case}: missing {label} at {sample:?}, scroll={scroll}");
                                false
                            });
                            if !page.form.wheel(body.cx(), body.cy(), body.h - 16.0) { break; }
                            paint(&mut page, &mut bmp);
                        }
                        assert!(samples.is_empty(), "{case}: scroll missed paint samples {samples:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn white_boxes_follow_all_five_themes_including_warm_cool_and_high_contrast() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let themes = [
            ("light", super::super::metrics::Colours::resolve("light", Some(false), "theme", "").pal, true),
            ("dark", super::super::metrics::Colours::resolve("dark", Some(true), "theme", "").pal, true),
            ("warm", super::super::metrics::Colours::resolve("warm", Some(false), "theme", "").pal, true),
            ("cool", super::super::metrics::Colours::resolve("cool", Some(false), "theme", "").pal, true),
            ("hc-light", mdshared_ui::tokens::HIGH_CONTRAST_LIGHT, false),
            ("hc-dark", mdshared_ui::tokens::HIGH_CONTRAST_DARK, false),
        ];
        for (name, pal, differs_from_page) in themes {
            let expected = card_fill(&pal);
            assert_eq!(expected != pal.page, differs_from_page, "theme {name}: card_fill={expected:?} page={:?}", pal.page);
            let mut page = white_boxes_fixture_page(settings::page::ACCOUNT);
            let (w, h) = (960u32, 800u32);
            let mut bmp = mdshared_text::Bitmap::new(w, h);
            bmp.clear(pal.page);
            page.draw_page(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, Rect::new(0.0, 0.0, w as f32, h as f32), &Metrics::DEFAULT, false, &mut Animator::new());
            let box0 = page.form.group_rect(0);
            assert!(box0.w > 0.0 && box0.h > 0.0, "theme {name}: missing first section box");
            let sample = Rect::new(box0.x + 4.0, box0.y + 4.0, 6.0, 6.0);
            assert!(rect_has_rgb(&bmp, w, h, sample, expected, 4),
                "theme {name}: section box fill does not match card_fill {expected:?}");
            let border = Rect::new(box0.x + 12.0, box0.y, 8.0, 2.0);
            assert!(rect_has_rgb(&bmp, w, h, border, pal.line, 8),
                "theme {name}: section box outline missing pal.line {:?}", pal.line);
        }
    }

    #[test]
    fn account_faults_fixed_buttons_section_gaps_and_wrapped_delimiter_help() {
        let _scope = settings::CacheScope::new();
        // Match 2.png: Inbox sync on and enough server identities that Account's page scope
        // is Account while `subAddressDelimiter` is Synced, producing the long
        // "Synced across your devices. One punctuation character, usually +, as in name+shopping@example.com." help line.
        Settings::put(crate::device_sync::ENABLED, Some(json!(false)));
        let mut page = white_boxes_fixture_page(settings::page::ACCOUNT);
        page.inbox_sync_supported = true;
        {
            let mut k = page.srv.as_ref().unwrap().lock().unwrap();
            k.identities = vec![
                json!({"id":"id1", "name":"mail@kweb.ovh", "email":"mail@kweb.ovh"}),
                json!({"id":"id2", "name":"Postmaster", "email":"postmaster@kweb.ovh"}),
                json!({"id":"id3", "name":"Billing", "email":"billing@kweb.ovh"}),
                json!({"id":"id4", "name":"Support", "email":"support@kweb.ovh"}),
                json!({"id":"id5", "name":"News", "email":"news@kweb.ovh"}),
            ];
        }
        page.load();

        // 1) Selected account button has clear action label (never repeats email), and Your name
        //    shows "Add a name…" when the identity has no distinct display name.
        let switcher = page.rows.iter().find(|r| r.key == "settings.account").expect("settings.account row");
        assert_eq!(switcher.text, "Switch account\u{2026}");
        assert_ne!(switcher.text, "mail@kweb.ovh");
        let name_row = page.rows.iter().find(|r| r.key == "account.name").expect("account.name row");
        assert_eq!(name_row.text, "Add a name\u{2026}");

        // When a real display name IS set, Your name shows that name.
        page.srv.as_ref().unwrap().lock().unwrap().identities[0]["name"] = json!("Robin Ashgrove");
        page.load();
        let name_row = page.rows.iter().find(|r| r.key == "account.name").expect("account.name row");
        assert_eq!(name_row.text, "Robin Ashgrove");

        // 2) "Character before an address tag" wraps its long synced help text inside its white box.
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pal = super::super::metrics::Colours::new(false).pal;
        let (w, h) = (960u32, 1600u32);
        let mut bmp = mdshared_text::Bitmap::new(w, h);
        bmp.clear(pal.page);
        page.draw_page(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, Rect::new(0.0, 0.0, w as f32, h as f32), &Metrics::DEFAULT, false, &mut Animator::new());
        let delim_i = page.row_by_key(settings::page::ACCOUNT, "subAddressDelimiter").expect("subAddressDelimiter");
        let help = page.wrapped_help(&page.rows[delim_i]);
        if page.rows.get(delim_i + 1).map(|r| r.kind.as_str()) == Some("wrapped-help") {
            let delim_rect = page.row_rect_of(delim_i).unwrap();
            let help_rect = page.row_rect_of(delim_i + 1).unwrap();
            // Both the field row and its wrapped help row sit inside the same white section box.
            let header_c = page.form.rows()[..page.form_index(delim_i).unwrap()]
                .iter().filter(|r| matches!(r, Row::Header(_))).count() - 1;
            let section_box = page.form.group_rect(header_c);
            assert!(delim_rect.y >= section_box.y && help_rect.bottom() <= section_box.bottom() + 0.5,
                "wrapped help {help_rect:?} must sit inside its section box {section_box:?}");
        } else {
            // a narrower interface font: the help fits whole beside the field, never cut with "…"
            let fi = page.form_index(delim_i).unwrap();
            let (rect, field) = (page.form.rect_of_row(fi), page.form.control_rect(fi));
            let room = field.x - rect.x - mdshared_ui::settings::INLINE_ROW_PAD_X - 12.0;
            let width = Painter::new(&mut bmp, &mut gfx, 1.0).measure(Face::Ui, FORM_HELP_SIZE, &help);
            assert!(width <= room + 0.5, "Character before an address tag should wrap its help line instead of truncating with ellipsis ({width} in {room})");
        }

        // 3) Uniform gap between Signed-in accounts box and the selected account heading.
        let signed_in_box = page.form.group_rect(0);
        let details_hdr_fi = page.form_index(page.rows.iter().position(|r| r.key == account::DETAILS).unwrap()).unwrap();
        let details_hdr = page.form.rect_of_row(details_hdr_fi);
        assert!((details_hdr.y - signed_in_box.bottom() - mdshared_ui::settings::INLINE_GROUP_GAP).abs() <= 1.5,
            "gap between Signed-in accounts and selected account heading should equal INLINE_GROUP_GAP");
    }

    #[test]
    fn advanced_badges_leave_space_after_their_labels() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        for (tab, keys) in [
            (settings::page::ACCOUNT, &["account.username", "hideAccountSwitcher"][..]),
            (settings::page::CALENDAR, &["calendar.link.caldav", "calendarFreeScroll"][..]),
        ] {
            let mut page = white_boxes_fixture_page(tab);
            let pal = super::super::metrics::Colours::new(false).pal;
            let card = card_fill(&pal);
            let (w, h) = (960u32, 1600u32);
            let mut bmp = mdshared_text::Bitmap::new(w, h);
            bmp.clear(pal.page);
            let measurements: Vec<(&str, f32, f32)> = {
                let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
                page.draw_page(&mut p, &pal, Rect::new(0.0, 0.0, w as f32, h as f32), &Metrics::DEFAULT, false, &mut Animator::new());
                keys.iter().map(|key| {
                    let i = page.row_by_key(tab, key).unwrap_or_else(|| panic!("missing {tab}/{key}"));
                    let rect = page.row_rect_of(i).unwrap();
                    let label_w = p.measure(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, &page.rows[i].label);
                    let label_end = rect.x + 14.0 + label_w;
                    let has_inline_help = !page.is_wrapped_help(&page.rows[i])
                        && (!page.rows[i].desc.is_empty() || page.scope_notes.contains_key(*key));
                    let label_y = rect.cy() - if has_inline_help { 7.5 } else { 0.0 };
                    (*key, label_end, label_y)
                }).collect()
            };
            for (key, label_end, label_y) in measurements {
                // Check a 4px-wide gap band right after the label end (label_end + 2..label_end + 6)
                // is pure card fill (not touched by the Advanced pill at label_end + 8).
                let gap = Rect::new(label_end + 2.0, label_y - 6.0, 4.0, 12.0);
                let x0 = gap.x.ceil() as u32;
                let x1 = gap.right().floor() as u32;
                let y0 = gap.y.ceil() as u32;
                let y1 = gap.bottom().floor() as u32;
                for y in y0..y1 {
                    for x in x0..x1 {
                        let off = ((y * w + x) * 4) as usize;
                        let px = [bmp.pixels[off + 2], bmp.pixels[off + 1], bmp.pixels[off]];
                        let diff = px[0].abs_diff(card[0]).max(px[1].abs_diff(card[1])).max(px[2].abs_diff(card[2]));
                        assert!(diff <= 14, "{tab}/{key}: Advanced pill collides with label at ({x},{y}) px={px:?} card={card:?}");
                    }
                }
                // And the pill itself is painted right after the 8px gap.
                assert!(rect_has_rgb(&bmp, w, h, Rect::new(label_end + 9.0, label_y - 6.0, 12.0, 12.0), registry::tag_fill(&pal, card), 16),
                    "{tab}/{key}: Advanced pill missing at expected offset after label");
            }
        }
    }

    #[test]
    fn email_tags_explain_definition_storage_once() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        Settings::put(crate::device_sync::ENABLED, Some(json!(false)));
        let mut page = white_boxes_fixture_page(settings::page::FOLDERS);
        // Force server-majority page scope ("Saved with your account.") with 2 tags + 4 folders.
        crate::tags::save_for(
            &page.login.clone().unwrap_or_else(crate::mail::view_login),
            &[
                crate::tags::TagDef { id: "red".into(), label: "Red".into(), color: "red".into() },
                crate::tags::TagDef { id: "blue".into(), label: "Blue".into(), color: "blue".into() },
            ],
        );
        page.load();
        assert_eq!(page.storage_statement.as_ref().map(|s| s.text.as_str()), Some("Saved with your account."));
        let tags_hdr = page.rows.iter().find(|r| r.kind == "section" && r.key == folders::TAGS_HEADING).expect("Email tags heading");
        assert_eq!(page.section_desc(tags_hdr),
            "Manage the tags saved with your messages. Tag names and colours are kept only on this computer.");
        let pal = super::super::metrics::Colours::new(false).pal;
        let (w, h) = (960u32, 1200u32);
        let mut bmp = mdshared_text::Bitmap::new(w, h);
        bmp.clear(pal.page);
        page.draw_page(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, Rect::new(0.0, 0.0, w as f32, h as f32), &Metrics::DEFAULT, false, &mut Animator::new());
        for (idx, tag_row) in page.rows.iter().enumerate().filter(|(_, r)| r.kind == "tag-card") {
            assert!(!tag_row.desc.contains("Only on this computer"),
                "tag row {} should not repeat storage note: {:?}", tag_row.label, tag_row.desc);
            let rect = page.row_rect_of(idx).unwrap();
            // the one row rule's single-line row (`registry::metrics`)
            assert!(rect.h <= rd::CONTROL_ROW + 0.5,
                "single-line tag row {} should use single-line height (got {})", tag_row.label, rect.h);
        }
        // Turning Device sync on switches the Email tags section description to synced wording.
        Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
        page.load();
        let tags_hdr = page.rows.iter().find(|r| r.kind == "section" && r.key == folders::TAGS_HEADING).expect("Email tags heading");
        assert_eq!(page.section_desc(tags_hdr),
            "Manage the tags saved with your messages. Tag names and colours are synced across your devices.");
        Settings::put(crate::device_sync::ENABLED, Some(json!(false)));
    }

    #[test]
    fn rd17_appearance_group_render() {
        let _scope = settings::CacheScope::new();
        let Some(out) = std::env::var_os("MDMAIL_SETTINGS_RENDER_OUT").map(std::path::PathBuf::from) else { return };
        let mut gfx = crate::ui::settings_page::test_gfx();
        for tab in [settings::page::APPEARANCE, settings::page::ACCESSIBILITY, settings::page::FILES] {
            for (theme, dark) in [("light", false), ("dark", true)] {
                for (w, h) in [(900u32, 2600u32), (520, 2600)] {
                    let mut page = white_boxes_fixture_page(tab);
                    let pal = super::super::metrics::Colours::new(dark).pal;
                    let mut bmp = mdshared_text::Bitmap::new(w, h);
                    for _ in 0..2 {
                        bmp.clear(pal.page);
                        page.draw_page(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal,
                            Rect::new(0.0, 0.0, w as f32, h as f32), &Metrics::DEFAULT, false, &mut Animator::new());
                    }
                    let bottom = page.form.rect_of_row(page.form.rows().len() - 1).bottom();
                    let height = (bottom + 8.0).ceil().min(h as f32) as u32;
                    super::super::shot::write_png(&out.join(format!("{tab}-{theme}-{w}.png")), w, height, &bmp.pixels).unwrap();
                }
            }
        }
    }

    const RD17_PAGES: [&str; 3] = [settings::page::APPEARANCE, settings::page::ACCESSIBILITY, settings::page::FILES];

    #[test]
    fn rd17_look_pages_box_each_section_and_keep_text_off_the_edges() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        for tab in RD17_PAGES {
            for (w, h) in [(900u32, 2600u32), (390, 2600)] {
                for dark in [false, true] {
                    let mut page = white_boxes_fixture_page(tab);
                    let pal = super::super::metrics::Colours::new(dark).pal;
                    let mut bmp = mdshared_text::Bitmap::new(w, h);
                    for _ in 0..2 {
                        bmp.clear(pal.page);
                        page.draw_page(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal,
                            Rect::new(0.0, 0.0, w as f32, h as f32), &Metrics::DEFAULT, false, &mut Animator::new());
                    }
                    let case = format!("{tab} {w} dark={dark}");
                    let col = page.form.column_rect();
                    let mut boxes = 0;
                    let headers = page.form.rows().iter().filter(|r| matches!(r, Row::Header(_))).count();
                    for group in 0..headers {
                        let rect = page.form.group_rect(group);
                        if rect.w <= 0.0 || rect.h <= 0.0 { continue; }
                        boxes += 1;
                        assert!((rect.x - col.x).abs() <= 1.0 && (rect.w - col.w).abs() <= 1.0, "{case}: box {rect:?} not in column {col:?}");
                        for x in [rect.x + 2.0, rect.right() - 8.0] {
                            let edge = Rect::new(x, rect.y + 6.0, 6.0, (rect.h - 12.0).max(0.0));
                            for ink in [pal.text, pal.muted] {
                                assert!(!rect_has_rgb(&bmp, w, h, edge, ink, 4), "{case}: text at box edge {edge:?}");
                            }
                        }
                    }
                    // every section of the mockup has its own box (Appearance's theme cards stand on the page)
                    let sections = page.rows.iter().filter(|r| r.kind == "section").count();
                    assert!(boxes + usize::from(tab == settings::page::APPEARANCE) >= sections, "{case}: {boxes} boxes for {sections} sections");
                    // no help is cut short with an ellipsis: a help that does not fit beside its control wraps
                    for (i, row) in page.rows.iter().enumerate().filter(|(_, r)| matches!(r.kind.as_str(), "toggle" | "select" | "button" | "text")) {
                        let Some(rect) = page.row_rect_of(i) else { continue };
                        let control = page.control_rect_of(i, None).map_or(rect.right(), |c| c.x);
                        let help = page.wrapped_help(row);
                        let width = Painter::new(&mut bmp, &mut gfx, 1.0).measure(Face::Ui, FORM_HELP_SIZE, &help);
                        assert!(page.is_wrapped_help(row) || width <= control - rect.x - 26.0 || help.is_empty(),
                            "{case}: {} help is {width} px beside a control at {control}", row.label);
                        // the label too: it wraps above its control instead of ending in an ellipsis
                        let label = Painter::new(&mut bmp, &mut gfx, 1.0).measure(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, &row.label);
                        let badge = if look_pages::advanced(row) { 80.0 } else { 0.0 };
                        let wrapped = page.wrapped_for_row(row).is_some_and(|l| l.label_rows > 0);
                        assert!(wrapped || label + badge <= control - rect.x - 22.0 || control <= rect.x,
                            "{case}: label {:?} is {label} px beside a control at {control}", row.label);
                    }
                }
            }
        }
    }

    #[test]
    fn rd17_advanced_rows_follow_the_sidebar_switch_and_search_finds_them() {
        let _scope = settings::CacheScope::new();
        let advanced = [
            (settings::page::APPEARANCE, "menuShadow", "menu shadow"),
            (settings::page::ACCESSIBILITY, "mailMinFontSize", "smallest text"),
            (settings::page::ACCESSIBILITY, "mailOverrideStyles", "my font and colours"),
        ];
        let mut gfx = crate::ui::settings_page::test_gfx();
        for shown in [true, false] {
            Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(shown)));
            for (tab, key, query) in advanced {
                let mut page = white_boxes_fixture_page(tab);
                assert_eq!(page.rows.iter().any(|r| r.key == key), shown, "{tab}/{key} shown={shown}");
                assert_eq!(page.rows.iter().any(|r| r.kind == "section" && r.label == "Shape"), shown && tab == settings::page::APPEARANCE);
                // the rest of the page stays
                assert!(page.rows.iter().any(|r| r.key == "fontSize" || r.key == "density"));
                page.search(query);
                assert!(page.rows.iter().any(|r| r.key == key), "{tab}/{key}: search finds it with the switch off");
            }
        }
        Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(true)));
        // the pill follows the label
        let (w, h) = (900u32, 2600u32);
        for tab in [settings::page::APPEARANCE, settings::page::ACCESSIBILITY] {
            let mut page = white_boxes_fixture_page(tab);
            let pal = super::super::metrics::Colours::new(false).pal;
            let mut bmp = mdshared_text::Bitmap::new(w, h);
            bmp.clear(pal.page);
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            page.draw_page(&mut p, &pal, Rect::new(0.0, 0.0, w as f32, h as f32), &Metrics::DEFAULT, false, &mut Animator::new());
            let spots: Vec<_> = page.rows.iter().enumerate().filter(|(_, r)| look_pages::advanced(r) && r.kind != "section" && r.key != "menuShadow").map(|(i, r)| {
                (r.label.clone(), page.row_rect_of(i).unwrap(), p.measure(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, &r.label))
            }).collect();
            assert!(!spots.is_empty() || tab == settings::page::APPEARANCE);
            for (label, rect, label_w) in spots {
                let pill = Rect::new(rect.x + 14.0 + label_w + 9.0, rect.y, 12.0, rect.h);
                assert!(rect_has_rgb(&bmp, w, h, pill, registry::tag_fill(&pal, card_fill(&pal)), 16), "{tab}/{label}: Advanced pill missing");
            }
        }
    }

    #[test]
    fn rd17_look_pages_keep_every_control_of_the_mockups() {
        let _scope = settings::CacheScope::new();
        let keys = |tab: &str| -> Vec<String> {
            white_boxes_fixture_page(tab).rows.iter().filter(|r| !r.key.is_empty() && !r.kind.starts_with("wrapped-")).map(|r| r.key.clone()).collect()
        };
        let appearance = keys(settings::page::APPEARANCE);
        for key in ["theme", "accent", "accentCustom", "density", "mailLayout", "toolbarPosition", "showToolbarLabels",
            "colorfulSidebarIcons", "showFolderTotalCount", "sidebarAccountHead", "menuShadow"] {
            assert!(appearance.iter().any(|k| k == key), "Appearance lost {key}");
        }
        let accessibility = keys(settings::page::ACCESSIBILITY);
        for key in ["fontSize", "plainTextFont", "readingWidth", "underlineLinks", "reduceMotion", "singleKeyShortcuts",
            "showRowActionButton", "mailViewMode", "mailTextScale", "mailMinFontSize", "mailOverrideStyles", "mailFitWidth",
            "toastDuration", "sendConfirmation", "confirmDelete", "confirmArchive", "unreadCountStyle", "a11y.reset"] {
            assert!(accessibility.iter().any(|k| k == key), "Accessibility lost {key}");
        }
        let files = keys(settings::page::FILES);
        for key in ["files:defaultViewMode", "files:defaultSortKey", "files:defaultSortDir", "files:showIcons",
            "files:coloredIcons", "files:showThumbnails", "files:showHiddenFiles"] {
            assert!(files.iter().any(|k| k == key), "Files lost {key}");
        }
        // Mail layout is a plain two-way choice row now, and the reset button asks first
        let page = white_boxes_fixture_page(settings::page::APPEARANCE);
        let layout = page.rows.iter().find(|r| r.key == "mailLayout").unwrap();
        assert_eq!(layout.options, ["Split pane", "Focused list"]);
        let page = white_boxes_fixture_page(settings::page::ACCESSIBILITY);
        assert_eq!(page.rows.iter().find(|r| r.key == "a11y.reset").unwrap().text, "Reset…");
        assert!(page.rows.iter().find(|r| r.key == "a11y.reset").unwrap().desc.starts_with("Restore this page"));
    }

    #[test]
    fn rd17_theme_cards_and_the_accent_colour_row_still_work_on_the_boxed_appearance_page() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut page = white_boxes_fixture_page(settings::page::APPEARANCE);
        let (w, h) = (900u32, 2000u32);
        let pal = super::super::metrics::Colours::new(false).pal;
        let mut bmp = mdshared_text::Bitmap::new(w, h);
        let mut paint = |page: &mut Page| {
            bmp.clear(pal.page);
            page.draw_page(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal, Rect::new(0.0, 0.0, w as f32, h as f32), &Metrics::DEFAULT, false, &mut Animator::new());
        };
        paint(&mut page);
        // the cards are a picture picker: Right moves the choice and the page says the theme changed
        let i = page.rows.iter().position(|r| r.key == "theme").unwrap();
        assert_eq!(page.rows[i].options, ["System", "Light", "Dark", "Warm", "Cool"]);
        page.form.focus_row(page.control_id(i));
        let was = Settings::load().str("theme", "dark");
        let act = page.key(&KeyName::Right, Mods::default(), None);
        assert!(matches!(act, Act::Applied(ref k) if k == "theme"), "{act:?}");
        assert_ne!(Settings::load().str("theme", "dark"), was);
        // the custom colour field only takes input when Custom colour is chosen
        let custom = |page: &Page| page.disabled.contains("accentCustom");
        page.load();
        assert!(custom(&page));
        Settings::put(settings::ACCENT_KEY, Some(json!("custom")));
        page.load();
        paint(&mut page);
        assert!(!custom(&page));
        let hex = page.rows.iter().find(|r| r.key == "accentCustom").unwrap();
        assert_eq!(hex.desc, "Enter a hex colour such as #0f7b5f.");
        Settings::put(settings::ACCENT_KEY, Some(json!("theme")));
        page.load();
        assert!(page.rows.iter().find(|r| r.key == "accentCustom").unwrap().desc.starts_with("Available when you choose"));
    }

    #[test]
    fn rd17_look_pages_draw_with_a_drop_down_open_and_keep_their_pills() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        for (tab, key) in [(settings::page::ACCESSIBILITY, "fontSize"), (settings::page::ACCESSIBILITY, "mailMinFontSize"),
            (settings::page::APPEARANCE, "accent")] {
            let mut page = white_boxes_fixture_page(tab);
            let (w, h) = (700u32, 2600u32);
            let pal = super::super::metrics::Colours::new(false).pal;
            let mut bmp = mdshared_text::Bitmap::new(w, h);
            let mut paint = |page: &mut Page, bmp: &mut mdshared_text::Bitmap| {
                bmp.clear(pal.page);
                page.draw_page(&mut Painter::new(bmp, &mut gfx, 1.0), &pal, Rect::new(0.0, 0.0, w as f32, h as f32), &Metrics::DEFAULT, false, &mut Animator::new());
            };
            paint(&mut page, &mut bmp);
            let before = bmp.pixels.clone();
            let i = page.row_by_key(tab, key).unwrap_or_else(|| panic!("{tab}/{key}"));
            let anchor = page.control_rect_of(i, None).unwrap();
            page.press(anchor.cx(), anchor.cy(), Mods::default(), 1);
            page.release(anchor.cx(), anchor.cy());
            assert!(page.dropdown_open(), "{tab}/{key}: the drop-down did not open");
            paint(&mut page, &mut bmp);
            // every Advanced pill of the closed page is still there while the menu is open, unless the menu covers it
            let spec = registry::spec(tab);
            let mut checked = 0;
            for (j, row) in page.rows.iter().enumerate() {
                // a tagged heading (on the page) or a tagged row (in its card)
                let tag = if row.kind == "section" && (spec.advanced)(row) { registry::tag_fill(&pal, pal.page) }
                    else if spec.tags_row(&page.rows, j) { registry::tag_fill(&pal, card_fill(&pal)) }
                    else { continue };
                let Some(rect) = page.row_rect_of(j) else { continue };
                // a label standing above its control has its tag under it, in the label's rows
                let above = page.wrapped_for_row(row).map_or(0, |l| l.label_rows);
                let top = page.row_rect_of(j - above).unwrap_or(rect);
                let strip = Rect::new(rect.x, top.y, 300.0, rect.bottom() - top.y);
                if page.choice_popup_rect(&mut Painter::new(&mut bmp, &mut gfx, 1.0), page.form.body_rect()).is_some_and(|m| m.y < strip.bottom() && strip.y < m.bottom() && m.x < strip.right()) { continue; }
                let was = rect_has_rgb(&mdshared_text::Bitmap { pixels: before.clone(), ..mdshared_text::Bitmap::new(w, h) }, w, h, strip, tag, 16);
                assert!(was, "{tab}/{}: the tag is drawn before {key} opens", row.label);
                assert!(rect_has_rgb(&bmp, w, h, strip, tag, 16), "{tab}/{}: pill lost while {key} is open", row.label);
                checked += 1;
            }
            assert!(checked > 0, "{tab}: some tag is checked");
        }
    }
}
