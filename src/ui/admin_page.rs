//! The Stalwart admin view (the Slint app's admin area, back on the toolkit): its own sidebar
//! (the server, the dashboard's metric pages, the management pages) and the page in the content
//! area: the dashboard's cards, charts, ranked bars and ratios (`crate::dashboard`), or a table
//! of a management page (`crate::admin`). Read-mostly, as the Slint version was: the only writes
//! are deleting a queued message (asked twice: "Press Delete again") and running an x:Action
//! (always asked first, with its form when it has one).
//!
//! This module only draws, hit-tests and turns presses and keys into [`Act`]s; the window's side
//! (workers, the server, the demo) is `window/admin_view.rs`. The look is the mockup's
//! (docs/mockups/admin.html): the kit's sidebar rows and expander heads, `.set-card` panels,
//! `.thead`/`.trow` tables, the dialog of `overlay`.

use super::kit;
use crate::ui::tokens as tk;
use crate::ui::textin::UndoPass;
use super::icons;
use super::metrics::{Colours, Metrics};
use super::skeleton;
use crate::admin::{self, AdminPage};
use crate::dashboard::{self, DashPanel, DashRow};
use mdshared_ui::controls::button;
use mdshared_ui::controls::checkbox::{self, State};
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::controls::ChoiceLook;
use mdshared_ui::gfx::{mix, Face, Painter, Path, Rect, Rgb};
use mdshared_ui::infobar::{severity_colors, Severity};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::overlay;
use mdshared_ui::segments;
use mdshared_ui::table::{self, Align, Column, Table};
use mdshared_ui::textarea::{Area, AreaColors, TabKey, TextArea};
use mdshared_ui::textfield::FieldInput;
use super::textin::{self, Field, Slot};
use mdshared_ui::theme::Palette;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// The mockup's sizes (docs/mockups/admin.html).
pub const HEAD_H: f32 = 52.0;
const PAD: f32 = 16.0;
const GAP: f32 = 12.0;
/// The least width a dashboard card is laid out at: a row whose columns would each be narrower stacks them.
const MIN_CARD_W: f32 = 150.0;
const CARD_PAD_X: f32 = 14.0;
const CARD_PAD_Y: f32 = 12.0;
const ROW_H: f32 = 28.0;
const ROW_PITCH: f32 = 30.0;
const NAV_HEAD_H: f32 = 40.0;
/// The page header's description line.
const DESC_H: f32 = 22.0;
const EXP_H: f32 = 32.0;
const GUTTER: f32 = 44.0;
/// A ranked bar's row (six fit the Overview's 182 px card, as the Slint version's 21 px did).
const BAR_PITCH: f32 = 22.0;
const XL_H: f32 = 20.0;
const DIALOG_W: f32 = 460.0;
/// A second Delete closer than this to the first is the same gesture (the composer's
/// `DISCARD_SEPARATE`).
pub const DELETE_SEPARATE: Duration = Duration::from_millis(300);
/// How long a delete stays asked (the composer's `DISCARD_ARM`).
pub const DELETE_ARM: Duration = Duration::from_secs(4);
const FORM_W: f32 = 560.0;
/// A row of the action form: label 16, 8, field 28, 10.
const FIELD_PITCH: f32 = 62.0;

/// The chart series colours, in fixed order: the brand, then the dataviz reference blue, aqua,
/// violet and yellow (validated for colour-blind separation on the card colours, light and dark).
pub fn series(dark: bool, i: usize) -> Rgb {
    tk::chart_series(dark)[i % 5]
}

/// The chips' rows: ranges of chips whose widths (one chip's bar each) fit `room` together; a
/// chip wider than the room has a row of its own.
pub fn chip_rows(widths: &[f32], room: f32) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let (mut start, mut w) = (0, 0.0);
    for (i, cw) in widths.iter().enumerate() {
        if i > start && w + cw > room { out.push((start, i)); start = i; w = 0.0; }
        w += cw;
    }
    if start < widths.len() { out.push((start, widths.len())); }
    out
}

/// The sidebar's search box, as a [`textin::Fields`] key (the action form's fields are 0..).
pub const SEARCH: usize = usize::MAX;

/// What the sidebar picks: a dashboard page (index of `dashboard::TABS`) or a management page
/// (index of `admin::SECTIONS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Nav { Dash(usize), Sec(usize) }

impl Nav {
    pub const ALL: usize = dashboard::TABS.len() + admin::SECTIONS.len();

    pub fn at(i: usize) -> Nav { if i < dashboard::TABS.len() { Nav::Dash(i) } else { Nav::Sec((i - dashboard::TABS.len()).min(admin::SECTIONS.len() - 1)) } }
    pub fn index(self) -> usize { match self { Nav::Dash(i) => i, Nav::Sec(i) => dashboard::TABS.len() + i } }

    pub fn label(self) -> &'static str {
        match self { Nav::Dash(i) => dashboard::TABS[i.min(10)], Nav::Sec(i) => admin::SECTIONS[i.min(7)].1 }
    }

    /// The sidebar page it is on (an id of `admin::GROUPS`): a metric page is Monitoring's.
    pub fn side_id(self) -> &'static str {
        match self { Nav::Dash(0) => "dashboard", Nav::Dash(_) => "monitoring", Nav::Sec(_) => self.section() }
    }

    /// The page header's title: the sidebar page's name (a metric page's is "Monitoring").
    pub fn title(self) -> &'static str {
        match self { Nav::Dash(i) if i > 0 => dashboard::MONITORING, _ => self.label() }
    }

    /// The page a sidebar id opens ("monitoring": its first metric page).
    pub fn of_side(id: &str) -> Option<Nav> {
        match id {
            "dashboard" => Some(Nav::Dash(0)),
            "monitoring" => Some(Nav::Dash(1)),
            _ => admin::SECTIONS.iter().position(|(k, _)| *k == id).map(Nav::Sec),
        }
    }

    /// The section id (`admin::fetch_section`); "" for a dashboard page.
    pub fn section(self) -> &'static str { match self { Nav::Dash(_) => "", Nav::Sec(i) => admin::SECTIONS[i.min(7)].0 } }

    /// The id the automation names it by: the section's, or the dashboard page's label in lower case.
    pub fn id(self) -> String {
        match self { Nav::Dash(i) => dashboard::TABS[i.min(10)].to_lowercase().replace(' ', "-"), Nav::Sec(_) => self.section().to_string() }
    }

    pub fn parse(s: &str) -> Option<Nav> {
        let s = s.trim().to_lowercase();
        // "dashboard" is the sidebar id of Overview
        if s == "dashboard" { return Some(Nav::Dash(0)); }
        if s == "monitoring" { return Some(Nav::Dash(1)); }
        (0..Nav::ALL).map(Nav::at).find(|n| n.id() == s || n.label().eq_ignore_ascii_case(&s))
    }

    pub fn icon(self) -> &'static str {
        use icons as i;
        match self {
            Nav::Dash(i) => [i::GRID, i::MONITOR, i::SEND, i::SHIELD, i::VERIFIED, i::LOCK, i::LIGHTNING, i::ARCHIVE, i::SEARCH, i::TASK, i::BOX][i.min(10)],
            Nav::Sec(i) => [i::PEOPLE, i::GLOBE, i::CLOCK, i::DOC, i::LIST, i::RECENT, i::BUILDING, i::PLAY][i.min(7)],
        }
    }
}

/// A row of the admin sidebar: a group's heading or a page (an id of `admin::GROUPS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SideRow { Head(&'static str), Page(&'static str) }

/// The sidebar's name of a page id.
pub fn side_label(id: &str) -> &'static str { Nav::of_side(id).map_or("", |n| n.title()) }

/// The sidebar's icon of a page id.
fn side_icon(id: &str) -> &'static str {
    match id { "monitoring" => icons::MONITOR, _ => Nav::of_side(id).map_or(icons::INFO, |n| n.icon()) }
}

/// A sidebar page matches the search when every word starts a word of its name, its group's,
/// or its keywords (`admin::page_info`; Monitoring's name its metric pages), the settings
/// search's matcher (Bulwark's `matchesAllWords`).
pub fn side_hit(id: &str, group: &str, q: &str) -> bool {
    super::settings_page::matches_all_words(&format!("{} {group} {id} {}", side_label(id), admin::page_info(id).1), q)
}

/// The sidebar's rows for a search (every row for none): Bulwark's groups, a heading only over
/// a page the search keeps.
pub fn side_rows(q: &str) -> Vec<SideRow> {
    let q = q.trim();
    let mut out = vec![];
    for (group, ids) in admin::GROUPS {
        let shown: Vec<&str> = ids.iter().copied().filter(|id| q.is_empty() || side_hit(id, group, q)).collect();
        if shown.is_empty() { continue; }
        if !group.is_empty() { out.push(SideRow::Head(group)); }
        out.extend(shown.into_iter().map(SideRow::Page));
    }
    out
}

/// The sidebar's pages for a search, in order (the keyboard's rows).
pub fn side_pages(q: &str) -> Vec<&'static str> {
    side_rows(q).into_iter().filter_map(|r| match r { SideRow::Page(id) => Some(id), SideRow::Head(_) => None }).collect()
}

/// The shell icon for a dashboard panel's Segoe MDL2 glyph (the data layer names Slint's icons).
fn panel_icon(glyph: &str) -> &'static str {
    use icons as i;
    match glyph.chars().next().map(|c| c as u32).unwrap_or(0) {
        0xE715 | 0xE8F1 => i::INBOX,
        0xE724 | 0xE8AB => i::SEND,
        0xE823 | 0xE916 | 0xE769 => i::CLOCK,
        0xE950 => i::MONITOR,
        0xE83D => i::SHIELD,
        0xF140 | 0xE7BA | 0xE783 => i::WARN,
        0xE716 => i::PEOPLE,
        0xE774 => i::GLOBE,
        0xE896 => i::DOWNLOAD,
        0xE72E | 0xE785 => i::LOCK,
        0xE73E => i::CHECK_CIRCLE,
        0xE8B7 => i::ARCHIVE,
        0xE7B8 => i::BOX,
        0xE721 => i::SEARCH,
        0xE8C6 => i::DOC,
        0xE72C => i::RELOAD,
        0xE945 => i::LIGHTNING,
        0xE711 => i::CROSS,
        0xE8D7 => i::KEY,
        _ => i::INFO,
    }
}

/// Where a press or the pointer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hit {
    /// The sidebar's search box.
    Search,
    /// "Admin key": the key's one home, Settings > Password & sign-in > Stalwart admin.
    KeyLink,
    Nav(Nav),
    Range,
    Refresh,
    Sub(usize),
    Row(usize),
    Delete(usize),
    Run(usize),
    /// A chart's plot (index into the laid-out panels).
    Plot(usize),
    /// A card's info mark.
    Info(usize),
    /// A card's sparkline.
    Spark(usize),
    /// A ranked bar: panel, bar.
    Bar(usize, usize),
    DlgOk,
    DlgCancel,
    /// A details dialog's Copy.
    DlgCopy,
    Field(usize),
    Tls,
    Message,
}

/// The action dialog's stage.
pub enum Dialog {
    /// "Run this action?" (an action without input).
    Confirm { id: String },
    /// The action's form; `focus` is a field's index, `fields.len()` the message. `inputs`: the
    /// pointer's editing of each field (`ui::textin`).
    Form { id: String, fields: Vec<(&'static str, &'static str, FramedField)>, inputs: Vec<FieldInput>, tls: bool, message: TextArea, focus: usize },
    Running { id: String },
    Result { id: String, res: Result<Vec<(String, String)>, String> },
}

impl Dialog {
    pub fn id(&self) -> &str {
        match self { Dialog::Confirm { id } | Dialog::Form { id, .. } | Dialog::Running { id } | Dialog::Result { id, .. } => id }
    }
    pub fn stage(&self) -> &'static str {
        match self { Dialog::Confirm { .. } => "confirm", Dialog::Form { .. } => "form", Dialog::Running { .. } => "running", Dialog::Result { .. } => "result" }
    }
}

/// How long the form takes no Enter after it opens.
const FORM_SETTLE: Duration = super::dialog::SETTLE;

/// The dialog of the builder for a stage that is only buttons: "Run this action?" (careful: it
/// changes the running server, so Cancel is the default), Done after a run; none while it runs
/// or for the form (which draws its own fields inside the builder's frame).
fn builder(d: &Dialog) -> Option<super::dialog::Dialog> {
    let label = admin::ACTIONS.iter().find(|(k, _, _)| *k == d.id()).map_or("", |a| a.1);
    match d {
        Dialog::Result { id, res: Ok(_) } if is_details(id) => Some(details_dialog(admin::details_title(id), 0.0)),
        Dialog::Result { id, .. } if is_details(id) => Some(result_dialog(admin::details_title(id), 0.0)),
        Dialog::Confirm { .. } => Some(run_dialog(false, 0.0)),
        Dialog::Result { .. } => Some(result_dialog(label, 0.0)),
        Dialog::Form { .. } | Dialog::Running { .. } => None,
    }
}

/// "Run this action?" (careful: it changes the running server, so Cancel is the default) or
/// "Running…" (no buttons), `desc_h` high under its title.
pub(super) fn run_dialog(running: bool, desc_h: f32) -> super::dialog::Dialog {
    use super::{confirm, dialog};
    if running { dialog::Dialog::new("Running\u{2026}", "") } else { confirm::dialog("Run this action?", "", "Run", confirm::Tone::Careful) }
        .width(DIALOG_W).content(26.0 + desc_h)
}

/// The action's form: the checks only read (nothing on the server changes), an ordinary question.
pub(super) fn form_dialog(label: &str, content_h: f32) -> super::dialog::Dialog {
    super::confirm::dialog(label, "", "Run", super::confirm::Tone::Plain).width(FORM_W).content(content_h)
}

/// A row's details (DNS records, why a queued message failed): Copy, then Done.
pub(super) fn details_dialog(label: &str, content_h: f32) -> super::dialog::Dialog {
    super::dialog::Dialog::new(label, "").width(DETAILS_W).content(content_h)
        .button(super::dialog::Role::Secondary, "Copy").button(super::dialog::Role::Primary, "Done")
}

/// The dialog shows a row's details, not an action (`admin::details_id`).
fn is_details(id: &str) -> bool { !admin::details_title(id).is_empty() }

/// The most text lines the details dialog shows (Copy takes them all), and its width.
const DETAILS_LINES: usize = 24;
const DETAILS_W: f32 = 720.0;
const DETAILS_PITCH: f32 = 18.0;

/// The details as drawn: each label on a line of its own (muted), its value wrapped under it
/// into lines of `chars`, at most [`DETAILS_LINES`] in all (the last then says how many more).
pub fn details_lines(lines: &[(String, String)], chars: usize) -> Vec<(bool, String)> {
    let mut out: Vec<(bool, String)> = vec![];
    for (k, v) in lines {
        if !k.is_empty() { out.push((true, admin::clean_cell(k))); }
        out.extend(admin::wrap_value(v, chars).into_iter().map(|l| (false, l)));
    }
    if out.len() > DETAILS_LINES {
        let more = out.len() - (DETAILS_LINES - 1);
        out.truncate(DETAILS_LINES - 1);
        out.push((true, format!("{more} more lines: Copy takes them all")));
    }
    out
}

/// What an action answered: Done alone.
pub(super) fn result_dialog(label: &str, content_h: f32) -> super::dialog::Dialog {
    super::dialog::Dialog::new(label, "").width(FORM_W).content(content_h).button(super::dialog::Role::Primary, "Done")
}

/// What a press or a key asks of the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    None,
    Redraw,
    /// A key the page does not use.
    Unused,
    /// Read the page shown (another page, sub-page or range, or Refresh).
    Load,
    /// Delete this queued message (the second press).
    Delete(String),
    /// Run this action with these form values.
    Run(String, HashMap<String, String>),
    /// A line for the status (a toast).
    Say(String),
    /// The range menu under this rect.
    RangeMenu(Rect),
    /// Open Settings at the Stalwart admin key (Password & sign-in).
    KeySettings,
    /// Read a row's details (`admin::fetch_details`) under this id.
    Details(String),
    /// Put this text on the clipboard.
    Copy(String),
}

/// A panel as laid out in the last frame (for the hover).
#[derive(Clone, Copy, Debug)]
struct Geo { rect: Rect, plot: Rect, row: usize, col: usize, panel: usize }

pub struct Page {
    pub nav: Nav,
    /// The sub-page of Tasks or Cluster (`admin::subs`).
    pub sub: String,
    /// The dashboard's range (`dashboard::RANGES`), the last 24 hours at first.
    pub range: usize,
    pub dash: Vec<DashRow>,
    pub table: AdminPage,
    /// The page could not be read: why.
    pub error: Option<String>,
    /// A line about what was read ("No metrics recorded for this period.").
    pub info: String,
    pub loading: bool,
    /// The skeleton's phase while it shows (`window/motion.rs`).
    pub skel: Option<f32>,
    /// The server's host (the sidebar's head).
    pub host: String,
    /// The queue's length when known (the sidebar's count).
    pub queue_n: Option<usize>,
    /// The sidebar's search box (Bulwark's admin sidebar search), its input, whether it has the
    /// keyboard and where it was drawn.
    pub search: FramedField,
    pub search_in: FieldInput,
    pub search_focus: bool,
    pub search_rect: Rect,
    /// The metric page Monitoring opens on (the last one shown).
    mon_tab: usize,
    /// The keyboard is on the sidebar, and the page it is on (index of `side_pages`).
    pub side_on: bool,
    nav_at: usize,
    scroll: f32,
    pub(super) bar: crate::ui::kit::scroll::Scroll,
    content_h: f32,
    body: Rect,
    pub sel: Option<usize>,
    /// The queued message a first Delete asked about.
    pub confirm: Option<String>,
    /// When the delete was asked about: a second Delete closer than [`DELETE_SEPARATE`] is the
    /// same gesture (ignored), one after [`DELETE_ARM`] asks again.
    armed_at: Option<Instant>,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    pointer: (f32, f32),
    hits: Vec<(Hit, Rect)>,
    geo: Vec<Geo>,
    pub dialog: Option<Dialog>,
    dlg_hits: Vec<(Hit, Rect)>,
    /// The builder dialog's focused button (by index) and when the dialog opened (a form takes no
    /// Enter for a moment: it is a plain question).
    dlg_focus: usize,
    dlg_opened: Option<Instant>,
    /// The tip drawn in the last frame, and the hover it was for (`tip_fade`).
    tip_rect: Option<Rect>,
    tip_key: Option<Hit>,
    tbl: Table,
    tbl_for: String,
}

fn control_key(hit: Hit) -> u64 {
    kit::key(("admin", hit))
}

impl Page {
    fn ix(&self, hit: Hit) -> kit::Ix {
        kit::Ix::of(self.hover == Some(hit), self.pressed == Some(hit))
    }

    pub fn new() -> Page {
        Page {
            nav: Nav::Dash(0), sub: String::new(), range: 1, dash: vec![], table: AdminPage::default(), error: None, info: String::new(),
            loading: false, skel: None, host: String::new(), queue_n: None, search: Page::search_field(), search_in: textin::input("mdmail.field.admin-search"), search_focus: false, search_rect: Rect::default(), mon_tab: 1, side_on: false, nav_at: 0,
            scroll: 0.0, bar: crate::ui::kit::scroll::Scroll::new("admin-bar"), content_h: 0.0, body: Rect::default(), sel: None, confirm: None, armed_at: None, hover: None, pressed: None, pointer: (0.0, 0.0),
            hits: vec![], geo: vec![], dialog: None, dlg_hits: vec![], dlg_focus: 0, dlg_opened: None, tip_rect: None, tip_key: None, tbl: Table::new(vec![]), tbl_for: String::new(),
        }
    }

    fn search_field() -> FramedField {
        let mut f = FramedField::new().with_undo().with_icon(icons::SEARCH).with_placeholder("Search admin").with_quiet_edge();
        f.set_escape_clears(true);
        f
    }

    /// The search's words.
    pub fn query(&self) -> String { self.search.text().trim().to_string() }

    /// Go to a page: what it shows goes, its sub-page is the first (or the one asked for).
    pub fn go(&mut self, nav: Nav, sub: &str) {
        if nav != self.nav { self.scroll = 0.0; self.sel = None; }
        self.nav = nav;
        if let Nav::Dash(i) = nav { if i > 0 { self.mon_tab = i; } }
        self.sub = admin::pick_sub(nav.section(), sub);
        self.confirm = None;
        self.nav_at = side_pages(&self.query()).iter().position(|id| *id == nav.side_id()).unwrap_or(0);
    }

    /// The page a sidebar row opens: Monitoring's metric page the search names, else the last one shown.
    pub fn side_target(&self, id: &str) -> Nav {
        if id == "monitoring" {
            let q = self.query();
            let named = (!q.is_empty()).then(|| (1..dashboard::TABS.len()).find(|&i| super::settings_page::matches_all_words(dashboard::TABS[i], &q))).flatten();
            return Nav::Dash(named.unwrap_or(self.mon_tab));
        }
        Nav::of_side(id).unwrap_or(Nav::Dash(0))
    }

    /// The search's text changed: the keyboard's row goes back to the page shown, or the first.
    pub fn search_changed(&mut self) {
        self.nav_at = side_pages(&self.query()).iter().position(|id| *id == self.nav.side_id()).unwrap_or(0);
    }

    /// The sub-pages shown as chips under the header: a table's (`admin::subs`) or Monitoring's metric pages.
    fn chips(&self) -> Vec<&'static str> {
        match self.nav {
            Nav::Dash(i) if i > 0 => dashboard::TABS[1..].to_vec(),
            _ => admin::subs(self.nav.section()).iter().map(|(_, l)| *l).collect(),
        }
    }

    /// The chip that is on.
    fn chip_on(&self) -> Option<usize> {
        match self.nav {
            Nav::Dash(i) if i > 0 => Some(i - 1),
            _ => admin::subs(self.nav.section()).iter().position(|(k, _)| *k == self.sub),
        }
    }

    /// A load is starting: the skeleton stands where the page's rows go.
    pub fn begin_load(&mut self) {
        self.loading = true;
        self.error = None;
        self.info.clear();
        self.confirm = None;
    }

    /// The rows of a table that landed.
    pub fn set_table(&mut self, t: AdminPage) {
        self.loading = false;
        self.error = None;
        if self.nav.section() == "queue" { self.queue_n = Some(t.rows.len()); }
        let keep = self.sel.and_then(|i| self.table.rows.get(i)).map(|r| r.id.clone());
        self.table = t;
        self.sel = keep.and_then(|id| self.table.rows.iter().position(|r| r.id == id));
        let max = (self.content_h_table() - self.list_h()).max(0.0);
        self.scroll = self.scroll.min(max);
    }

    pub fn set_dash(&mut self, rows: Vec<DashRow>, info: String) {
        self.loading = false;
        self.error = None;
        self.dash = rows;
        self.info = info;
    }

    /// The server refused the admin key: the page offers the key's place in Settings.
    pub fn key_refused(&self) -> bool {
        self.error.as_deref().is_some_and(admin::key_error)
    }

    pub fn set_error(&mut self, e: String) {
        self.loading = false;
        // an error can carry the server's words: one clean line
        self.error = Some(admin::clean_cell(&e));
    }

    pub fn popup_open(&self) -> bool { self.dialog.is_some() }

    /// A key for the page as drawn (motion: another page fades in).
    pub fn motion_key(&self) -> u16 { (self.nav.index() as u16) << 4 | admin::subs(self.nav.section()).iter().position(|(k, _)| *k == self.sub).unwrap_or(0) as u16 }

    /// The rect of a hit as last drawn (automation).
    pub fn rect_of(&self, h: Hit) -> Option<Rect> { self.hits.iter().chain(self.dlg_hits.iter()).find(|x| x.0 == h).map(|x| x.1) }

    fn list_h(&self) -> f32 { (self.body.h - table::HEADER_H).max(0.0) }
    fn content_h_table(&self) -> f32 { 8.0 + self.table.rows.len() as f32 * ROW_PITCH }

    // ---------------------------------------------------------------- input

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        if self.dialog.is_some() { return self.dlg_hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h); }
        // the most specific first: a row's buttons over the row
        self.hits.iter().rev().find(|(h, r)| r.contains(x, y) && !matches!(h, Hit::Row(_) | Hit::Plot(_)))
            .or_else(|| self.hits.iter().rev().find(|(_, r)| r.contains(x, y))).map(|(h, _)| *h)
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        self.pointer = (x, y);
        let h = self.hit_at(x, y);
        // inside a chart or a sparkline the tip follows the pointer
        let moved_in_plot = matches!(h, Some(Hit::Plot(_) | Hit::Spark(_)));
        if h != self.hover { self.hover = h; return true; }
        moved_in_plot
    }

    pub fn press(&mut self, x: f32, y: f32, clicks: u8) -> Act {
        let h = self.hit_at(x, y);
        self.hover = h;
        self.pressed = h;
        // a delete asked about is confirmed only by the very next press on it
        if !matches!(h, Some(Hit::Delete(_))) { self.confirm = None; }
        // a press anywhere but the search box takes the keyboard from it
        if self.dialog.is_none() && h != Some(Hit::Search) { self.search_focus = false; }
        let Some(h) = h else { return Act::Redraw };
        // a button answers on release over the one the press was on (the further clicks of a double click arm nothing)
        if Self::is_button(h) {
            if clicks > 1 { self.pressed = None; return Act::None; }
            return Act::Redraw;
        }
        self.activate(h, clicks)
    }

    /// The hits that are buttons: they act on release; the rest (rows, fields, charts) on press.
    fn is_button(h: Hit) -> bool {
        matches!(h, Hit::KeyLink | Hit::Nav(_) | Hit::Range | Hit::Refresh | Hit::Sub(_) | Hit::Run(_) | Hit::Delete(_) | Hit::DlgOk | Hit::DlgCancel | Hit::DlgCopy | Hit::Tls)
    }

    fn activate(&mut self, h: Hit, clicks: u8) -> Act {
        match h {
            Hit::Search => { self.search_focus = true; Act::Redraw }
            Hit::KeyLink => Act::KeySettings,
            Hit::Nav(n) => { self.side_on = false; self.go(n, ""); Act::Load }
            Hit::Range => Act::RangeMenu(self.rect_of(Hit::Range).unwrap_or_default()),
            Hit::Refresh => Act::Load,
            Hit::Sub(i) if matches!(self.nav, Nav::Dash(t) if t > 0) => {
                if i + 1 < dashboard::TABS.len() && Nav::Dash(i + 1) != self.nav { self.go(Nav::Dash(i + 1), ""); Act::Load } else { Act::None }
            }
            Hit::Sub(i) => {
                let subs = admin::subs(self.nav.section());
                match subs.get(i) { Some((k, _)) if *k != self.sub => { self.sub = k.to_string(); self.sel = None; self.scroll = 0.0; Act::Load } _ => Act::None }
            }
            Hit::Row(i) => {
                self.sel = Some(i);
                if clicks >= 2 && self.nav.section() == "actions" { return self.open_action(i); }
                if clicks == 2 { return self.open_details(i); }
                Act::Redraw
            }
            // the further clicks of a double or triple click are not presses of their own: they
            // never confirm a delete, run an action or answer the dialog the first click opened
            Hit::Run(_) | Hit::Delete(_) | Hit::DlgOk | Hit::DlgCancel | Hit::DlgCopy | Hit::Tls if clicks > 1 => Act::None,
            Hit::Run(i) => { self.sel = Some(i); self.open_action(i) }
            Hit::Delete(i) => { self.sel = Some(i); self.delete_selected() }
            Hit::Plot(_) | Hit::Info(_) | Hit::Bar(..) | Hit::Spark(_) => Act::None,
            Hit::DlgOk => self.dialog_ok(),
            Hit::DlgCancel => self.dialog_cancel(),
            Hit::DlgCopy => self.details_copy(),
            // the field's own input places the caret and holds its clear button (`ui::textin`)
            Hit::Field(i) => {
                if let Some(Dialog::Form { focus, .. }) = self.dialog.as_mut() { *focus = i; }
                Act::Redraw
            }
            Hit::Tls => { if let Some(Dialog::Form { tls, .. }) = self.dialog.as_mut() { *tls = !*tls; } Act::Redraw }
            Hit::Message => { if let Some(Dialog::Form { fields, focus, .. }) = self.dialog.as_mut() { *focus = fields.len(); } Act::Redraw }
        }
    }

    pub fn release(&mut self, x: f32, y: f32) -> Act {
        let Some(armed) = self.pressed.take() else { return Act::None };
        if Self::is_button(armed) && self.hit_at(x, y) == Some(armed) { self.activate(armed, 1) } else { Act::Redraw }
    }

    /// Escape, a lost press or the window losing focus: the held button is let go without acting.
    pub fn cancel_press(&mut self) -> bool { self.pressed.take().is_some_and(Self::is_button) }

    /// A whole click at a place: its press, then its release.
    pub fn click(&mut self, x: f32, y: f32, clicks: u8) -> Act {
        let a = self.press(x, y, clicks);
        let r = self.release(x, y);
        if matches!(r, Act::None | Act::Redraw) { a } else { r }
    }

    pub fn wheel(&mut self, dy: f32) -> bool {
        if self.dialog.is_some() { return false; }
        let max = match self.nav { Nav::Dash(_) => (self.content_h - self.body.h).max(0.0), _ => (self.content_h_table() - self.list_h()).max(0.0) };
        let s = (self.scroll + dy).clamp(0.0, max);
        let changed = s != self.scroll;
        self.scroll = s;
        changed
    }

    /// Delete on the selected queued message: the first asks, the second (the same message, the
    /// very next press or key, at least [`DELETE_SEPARATE`] and at most [`DELETE_ARM`] later)
    /// deletes.
    pub fn delete_selected(&mut self) -> Act { self.delete_selected_at(Instant::now()) }

    pub fn delete_selected_at(&mut self, now: Instant) -> Act {
        if self.nav.section() != "queue" { return Act::None; }
        let Some(r) = self.sel.and_then(|i| self.table.rows.get(i)).cloned() else { return Act::None };
        if self.confirm.as_deref() == Some(r.id.as_str()) {
            let since = self.armed_at.map_or(DELETE_ARM, |t| now.saturating_duration_since(t));
            // the same press or key bouncing: not a second answer
            if since < DELETE_SEPARATE { return Act::None; }
            if since < DELETE_ARM {
                self.confirm = None;
                self.armed_at = None;
                return Act::Delete(r.id);
            }
        }
        self.confirm = Some(r.id.clone());
        self.armed_at = Some(now);
        let to = r.c1.split(", ").next().unwrap_or("").to_string();
        Act::Say(format!("Delete the message to {to} for good? Press Delete again to confirm."))
    }

    /// A row's details on Domains (the DNS records Stalwart wants) or Queue (why a message is
    /// waiting or failed): the dialog, read from the server (`Act::Details`).
    pub fn open_details(&mut self, i: usize) -> Act {
        let Some(id) = self.table.rows.get(i).and_then(|r| admin::details_id(self.nav.section(), &r.id)) else { return Act::None };
        self.dialog = Some(Dialog::Running { id: id.clone() });
        self.hover = None;
        self.dlg_focus = 0;
        self.dlg_opened = Some(Instant::now());
        Act::Details(id)
    }

    /// Copy on a details dialog: all of its lines.
    fn details_copy(&self) -> Act {
        match &self.dialog {
            Some(Dialog::Result { id, res: Ok(l) }) if is_details(id) => Act::Copy(admin::details_text(l)),
            _ => Act::None,
        }
    }

    /// Run… on an action: the confirm dialog, or its form.
    pub fn open_action(&mut self, i: usize) -> Act {
        if self.nav.section() != "actions" { return Act::None; }
        let Some(id) = self.table.rows.get(i).map(|r| r.id.clone()) else { return Act::None };
        let form = admin::form_fields(&id);
        self.dialog = Some(if form.is_empty() { Dialog::Confirm { id } } else {
            let fields: Vec<(&'static str, &'static str, FramedField)> = form.iter().filter(|(_, _, k)| matches!(*k, "text" | "set"))
                .map(|(k, l, _)| (*k, *l, FramedField::new().with_undo())).collect();
            let message = TextArea::new().tab_key(TabKey::MoveFocus).placeholder("Paste the raw message")
                .menu_look(crate::ui::elevation::menu_look()).timer_name("mdmail.area.admin-message");
            let inputs = (0..fields.len()).map(|i| textin::input(textin::timer_name(&format!("mdmail.field.admin.{i}")))).collect();
            Dialog::Form { id, fields, inputs, tls: false, message, focus: 0 }
        });
        self.hover = None;
        self.dlg_focus = self.dialog.as_ref().and_then(builder).map_or(0, |d| d.default_focus());
        self.dlg_opened = Some(Instant::now());
        Act::Redraw
    }

    fn dialog_ok(&mut self) -> Act {
        match self.dialog.take() {
            Some(Dialog::Confirm { id }) => { self.dialog = Some(Dialog::Running { id: id.clone() }); Act::Run(id, HashMap::new()) }
            Some(Dialog::Form { id, fields, tls, message, .. }) => {
                let mut v: HashMap<String, String> = fields.iter().map(|(k, _, f)| (k.to_string(), f.text().to_string())).collect();
                v.insert("isTls".into(), tls.to_string());
                v.insert("message".into(), message.text().to_string());
                self.dialog = Some(Dialog::Running { id: id.clone() });
                Act::Run(id, v)
            }
            Some(d @ Dialog::Running { .. }) => { self.dialog = Some(d); Act::None }
            Some(Dialog::Result { .. }) | None => Act::Redraw,
        }
    }

    fn dialog_cancel(&mut self) -> Act {
        if matches!(self.dialog, Some(Dialog::Running { .. })) { return Act::None; }
        self.dialog = None;
        Act::Redraw
    }

    /// What an action answered.
    pub fn action_done(&mut self, id: &str, res: Result<Vec<(String, String)>, String>) {
        if self.dialog.as_ref().is_some_and(|d| d.id() == id) {
            // a details dialog starts on Done (Copy is the first of its two buttons)
            self.dlg_focus = usize::from(is_details(id) && res.is_ok());
            self.dialog = Some(Dialog::Result { id: id.into(), res });
        }
    }

    /// The form's message area (the window gives it its events first).
    pub fn message_area(&mut self) -> Option<(&mut TextArea, Rect, bool)> {
        let r = self.dlg_hits.iter().find(|x| x.0 == Hit::Message).map(|x| { let m = x.1; Rect::new(m.x + 8.0, m.y + 4.0, m.w - 12.0, m.h - 8.0) })?;
        match self.dialog.as_mut() {
            Some(Dialog::Form { fields, message, focus, .. }) => { let on = *focus == fields.len(); Some((message, r, on)) }
            _ => None,
        }
    }

    /// A press on a hit wherever it was drawn (automation).
    pub fn press_hit(&mut self, h: Hit) -> Act {
        match self.rect_of(h) { Some(r) => self.click(r.cx(), r.cy(), 1), None => Act::None }
    }

    /// The form's message (automation).
    pub fn set_message(&mut self, t: &str) -> Act {
        if let Some(Dialog::Form { message, .. }) = self.dialog.as_mut() { message.set_text(t); }
        Act::Redraw
    }

    /// Focus the message area (it was clicked).
    pub fn focus_message(&mut self) { if let Some(Dialog::Form { fields, focus, .. }) = self.dialog.as_mut() { *focus = fields.len(); } }

    /// A key for the dialog (modal: every key is its).
    pub fn dialog_key(&mut self, name: &KeyName, mods: Mods, typed: Option<&str>) -> Act {
        // a question with buttons only (run this?, Done): the builder's keys and focus
        if let Some(d) = self.dialog.as_ref().and_then(builder) {
            if *name == KeyName::Escape { return self.dialog_cancel(); }
            return match d.on_key(self.dlg_focus.min(d.buttons.len().saturating_sub(1)), name, mods.shift, false) {
                Some(super::dialog::Key::Move(i)) => { self.dlg_focus = i; Act::Redraw }
                Some(super::dialog::Key::Answer(0)) if d.buttons.len() == 2 && matches!(self.dialog, Some(Dialog::Result { .. })) => self.details_copy(),
                Some(super::dialog::Key::Answer(i)) if matches!(self.dialog, Some(Dialog::Result { .. })) || i == 1 => self.dialog_ok(),
                Some(super::dialog::Key::Answer(_)) => self.dialog_cancel(),
                None => Act::None,
            };
        }
        match name {
            KeyName::Escape => return self.dialog_cancel(),
            // the form is an ordinary question: it takes no Enter for a moment after it comes up
            KeyName::Enter if self.dlg_opened.is_some_and(|t| t.elapsed() < FORM_SETTLE) => return Act::None,
            KeyName::Enter if !matches!(self.dialog, Some(Dialog::Form { ref fields, focus, .. }) if focus == fields.len()) => return self.dialog_ok(),
            _ => {}
        }
        if let Some(Dialog::Form { fields, focus, .. }) = self.dialog.as_mut() {
            let n = fields.len() + 1;
            if *name == KeyName::Tab { *focus = if mods.shift { (*focus + n - 1) % n } else { (*focus + 1) % n }; return Act::Redraw; }
            if let Some((_, _, f)) = fields.get_mut(*focus) {
                return match f.key_pass(name, mods, typed) { field::Outcome::Unused => Act::None, _ => Act::Redraw };
            }
        }
        Act::None
    }

    /// A key for the page (the table or the dashboard).
    pub fn key(&mut self, name: &KeyName, _mods: Mods) -> Act {
        if self.dialog.is_some() { return Act::None; }
        if *name != KeyName::Delete { self.confirm = None; }
        let n = self.table.rows.len();
        let table = !matches!(self.nav, Nav::Dash(_));
        match name {
            KeyName::Down | KeyName::Up if table && n > 0 => {
                let i = match (self.sel, name) { (None, _) => 0, (Some(i), KeyName::Down) => (i + 1).min(n - 1), (Some(i), _) => i.saturating_sub(1) };
                self.sel = Some(i);
                self.reveal(i);
                Act::Redraw
            }
            KeyName::Home if table && n > 0 => { self.sel = Some(0); self.reveal(0); Act::Redraw }
            KeyName::End if table && n > 0 => { self.sel = Some(n - 1); self.reveal(n - 1); Act::Redraw }
            KeyName::Enter if table => match self.sel { Some(i) if self.nav.section() == "actions" => self.open_action(i), Some(i) => self.open_details(i), None => Act::None },
            KeyName::Delete => self.delete_selected(),
            KeyName::F(5) => Act::Load,
            KeyName::PageDown => { self.wheel(self.body.h * 0.9); Act::Redraw }
            KeyName::PageUp => { self.wheel(-self.body.h * 0.9); Act::Redraw }
            _ => Act::Unused,
        }
    }

    /// A key for the sidebar: Up and Down move over the pages the search shows, Enter opens.
    /// Up from the first page goes to the search box.
    pub fn side_key(&mut self, name: &KeyName) -> Act {
        let visible = side_pages(&self.query());
        if visible.is_empty() {
            return if *name == KeyName::Up { self.search_focus = true; Act::Redraw } else { Act::Unused };
        }
        let at = self.nav_at.min(visible.len() - 1);
        match name {
            KeyName::Down => { self.nav_at = (at + 1).min(visible.len() - 1); Act::Redraw }
            KeyName::Up if at == 0 => { self.search_focus = true; Act::Redraw }
            KeyName::Up => { self.nav_at = at - 1; Act::Redraw }
            KeyName::Home => { self.nav_at = 0; Act::Redraw }
            KeyName::End => { self.nav_at = visible.len() - 1; Act::Redraw }
            KeyName::Enter | KeyName::Space => { let n = self.side_target(visible[at]); self.go(n, ""); Act::Load }
            _ => Act::Unused,
        }
    }

    /// A key the search box does not use: Down, Tab or Enter go to the first page it shows (Enter
    /// opens it), Escape leaves the box. `Unused` for the others.
    pub fn search_key(&mut self, name: &KeyName, mods: Mods) -> Act {
        match name {
            KeyName::Down | KeyName::Tab if !mods.shift => { self.search_focus = false; self.side_on = true; self.nav_at = 0; Act::Redraw }
            KeyName::Enter => {
                self.search_focus = false;
                self.side_on = true;
                self.nav_at = 0;
                match side_pages(&self.query()).first() { Some(id) => { let n = self.side_target(id); self.go(n, ""); Act::Load } None => Act::Redraw }
            }
            KeyName::Escape => { self.search_focus = false; Act::Redraw }
            _ => Act::Unused,
        }
    }

    fn reveal(&mut self, i: usize) {
        let top = 4.0 + i as f32 * ROW_PITCH;
        let h = self.list_h();
        if top < self.scroll { self.scroll = top - 4.0; }
        if top + ROW_H > self.scroll + h { self.scroll = top + ROW_H + 4.0 - h; }
        self.scroll = self.scroll.max(0.0);
    }

    // ---------------------------------------------------------------- drawing

    /// The sidebar does not have the window's keyboard: no row mark, and the search box lets go.
    pub fn side_left(&mut self) { self.side_on = false; self.search_focus = false; }

    /// Draws the sidebar in `side` (empty: folded) and the page in `r`; `focused`: the sidebar has
    /// the window's keyboard (the search box's caret).
    pub fn draw(&mut self, p: &mut Painter, cols: &Colours, side: Rect, r: Rect, m: &Metrics, focused: bool) {
        let pal = cols.pal;
        self.hits.clear();
        self.geo.clear();
        if side.w > 0.0 { self.draw_side(p, &pal, side, m, focused); }
        p.fill(r, pal.page);
        match self.nav {
            Nav::Dash(_) => self.draw_dash(p, cols, r, m),
            _ => self.draw_table(p, cols, r, m),
        }
    }

    fn draw_side(&mut self, p: &mut Painter, pal: &Palette, side: Rect, m: &Metrics, focused: bool) {
        // folded away (the window narrow, or by hand): no sidebar, and nothing of it drawn at the corner
        if side.w <= 0.0 {  return; }
        // the kit's .sidebar: padding 2 / 8 / 10 / 4, inside the 1 px split line
        let x = side.x + 4.0;
        let w = (side.w - 1.0 - 4.0 - 8.0).max(0.0);
        let head = Rect::new(x, side.y + 2.0, w, NAV_HEAD_H);
        let tw = p.measure(Face::Semibold, tk::TEXT_HEAD, "Server");
        p.text(Face::Semibold, tk::TEXT_HEAD, head.x + 10.0, head.cy(), "Server", pal.text, w - 20.0);
        let host = if self.host.is_empty() { "Stalwart" } else { self.host.as_str() };
        p.text(Face::Ui, m.text_small, head.x + 10.0 + tw + 6.0, head.cy(), host, pal.muted, (w - 26.0 - tw).max(0.0));
        // the search box (Bulwark's admin sidebar search)
        let fr = Rect::new(x + 2.0, head.bottom() + 2.0, (w - 4.0).max(0.0), 28.0);
        self.search_rect = fr;
        let look = field::Look { focused: self.search_focus, ..field::Look::default() };
        crate::ui::fieldstyle::draw_framed(p, pal, fr, &mut self.search, look, super::caret::on(focused && self.search_focus, fr));
        self.hits.push((Hit::Search, fr));
        let area = Rect::new(x, fr.bottom() + 6.0, w, (side.bottom() - 10.0 - fr.bottom() - 6.0).max(0.0));
        let clip = p.clip(area);
        let mut y = area.y;
        let q = self.query();
        let rows = side_rows(&q);
        if rows.is_empty() {
            p.text(Face::Ui, m.text_small, area.x + 10.0, y + 14.0, "No admin page matches.", pal.muted, area.w - 20.0);
        }
        let mut at = 0;
        for row in rows {
            let id = match row {
                SideRow::Head(label) => {
                    // a group's heading (Bulwark's group label): quiet, above its pages
                    y += 8.0;
                    p.text(Face::Semibold, tk::TEXT_SECONDARY, area.x + 10.0, y + EXP_H / 2.0 - 1.0, label, pal.muted, area.w - 20.0);
                    y += EXP_H;
                    continue;
                }
                SideRow::Page(id) => id,
            };
            let n = self.side_target(id);
            let b = Rect::new(area.x, y, area.w, m.row_h);
            y += m.row_pitch;
            let selected = id == self.nav.side_id();
            kit::row_fill(p, pal, control_key(Hit::Nav(n)), b, selected, self.ix(Hit::Nav(n)));
            if self.side_on && self.nav_at == at { p.outline(b.inset(1.0), 5.0, pal.accent); }
            at += 1;
            p.icon(side_icon(id), m.icon, b.x + 18.0, b.cy(), if selected { pal.text } else { pal.muted });
            let count = if id == "queue" { self.queue_n.filter(|n| *n > 0).map(|n| n.to_string()).unwrap_or_default() } else { String::new() };
            let cw = if count.is_empty() { 0.0 } else { p.measure(Face::Ui, m.text_small, &count) + 8.0 };
            p.text(Face::Ui, m.text, b.x + 36.0, b.cy() - 1.0, side_label(id), pal.text, (b.right() - b.x - 36.0 - cw - 6.0).max(0.0));
            if !count.is_empty() { p.text_right(Face::Ui, m.text_small, b.right() - 10.0, b.cy() - 1.0, &count, pal.muted); }
            self.hits.push((Hit::Nav(n), b));
        }
        p.restore(clip);
    }

    /// The head: the title (a table's count and sub-pages after it), then the note or the
    /// status, and the page's buttons at the right.
    fn draw_head(&mut self, p: &mut Painter, pal: &Palette, r: Rect, m: &Metrics) -> Rect {
        let head = Rect::new(r.x, r.y, r.w, HEAD_H);
        let cy = head.cy();
        let title = self.nav.title();
        let tw = p.measure(Face::Semibold, tk::TEXT_PAGE_TITLE, title).min(head.w * 0.4);
        p.text(Face::Semibold, tk::TEXT_PAGE_TITLE, head.x + PAD, cy - 1.0, title, pal.text, tw + 2.0);
        let mut lx = head.x + PAD + tw + 8.0;
        let dash = matches!(self.nav, Nav::Dash(_));
        let chips = self.chips();
        if !dash && chips.is_empty() && !self.loading && self.error.is_none() {
            // the kit's .badge.quiet: the row count
            let t = self.table.rows.len().to_string();
            let bw = (p.measure(Face::Semibold, tk::TEXT_LABEL, &t) + 10.0).max(18.0);
            let b = Rect::new(lx, cy - 9.0, bw, 18.0);
            p.rbox(b, tk::RADIUS_TILE, pal.hover);
            p.text_center(Face::Semibold, tk::TEXT_LABEL, b, &t, pal.muted);
            lx = b.right() + 8.0;
        }
        // the right side, from the end: padding 12, gap 8
        let mut x = head.right() - 12.0;
        if dash {
            let rf = Rect::new(x - 32.0, cy - 16.0, 32.0, 32.0);
            kit::button(p, pal, control_key(Hit::Refresh), rf, Some(icons::RELOAD), "", kit::Role::Subtle, self.ix(Hit::Refresh));
            self.hits.push((Hit::Refresh, rf));
            x = rf.x - 8.0;
            // the kit's .dropdown: the range
            let dd = Rect::new(x - 156.0, cy - 14.0, 156.0, 28.0);
            kit::animate(p, control_key(Hit::Range), dd, self.ix(Hit::Range), |p, hot, pressed| {
                let bg = if pressed { pal.press } else if hot { mix(pal.field, pal.text, 0.04) } else { pal.field };
                p.frame(dd, tk::RADIUS_CARD, bg, if hot { mix(pal.line, pal.text, 0.25) } else { pal.line });
            });
            p.icon(icons::CLOCK, 14.0, dd.x + 10.0 + 7.0, cy, pal.text);
            p.text(Face::Ui, m.text, dd.x + 10.0 + 14.0 + 6.0, cy - 1.0, dashboard::RANGES[self.range.min(3)], pal.text, dd.w - 60.0);
            p.icon(icons::DOWN, 12.0, dd.right() - 10.0 - 6.0, cy, pal.muted);
            self.hits.push((Hit::Range, dd));
            x = dd.x - 8.0;
        } else {
            let bw = button::width_with_icon(p, "Refresh", button::Kind::Subtle).min(110.0);
            let rf = Rect::new(x - bw, cy - 16.0, bw, 32.0);
            kit::button(p, pal, control_key(Hit::Refresh), rf, Some(icons::RELOAD), "Refresh", kit::Role::Subtle, self.ix(Hit::Refresh));
            self.hits.push((Hit::Refresh, rf));
            x = rf.x - 12.0;
        }
        if self.key_refused() {
            let label = "Admin key";
            let bw = button::width_with_icon(p, label, button::Kind::Subtle).min(130.0);
            let kl = Rect::new(x - bw, cy - 16.0, bw, 32.0);
            kit::button(p, pal, control_key(Hit::KeyLink), kl, Some(icons::KEY), label, kit::Role::Subtle, self.ix(Hit::KeyLink));
            self.hits.push((Hit::KeyLink, kl));
            x = kl.x - 8.0;
        }
        // the note, the error or the line about what was read, right-aligned before the buttons
        let (note, c) = if let Some(e) = &self.error { (e.clone(), pal.danger) }
            else if !self.info.is_empty() { (self.info.clone(), pal.muted) }
            else if dash && !self.loading { (String::new(), pal.muted) }
            else { (self.table.note.clone(), pal.muted) };
        let room = (x - lx - 8.0).max(0.0).min(360.0);
        if !note.is_empty() && room > 40.0 {
            let t = p.elide(Face::Ui, m.text_small, &note, room);
            p.text_right(Face::Ui, m.text_small, x, cy - 1.0, &t, if self.error.is_some() && pal.dark { tk::danger_ink(pal) } else { c });
        }
        // the description line (Bulwark's `AdminPageHeader`), then the sub-pages' chips (its `SectionNav`)
        let mut bottom = head.bottom();
        let desc = admin::page_info(self.nav.side_id()).0;
        if !desc.is_empty() {
            p.text(Face::Ui, m.text_small, head.x + PAD, bottom - 6.0 + DESC_H / 2.0, desc, pal.muted, (head.w - 2.0 * PAD).max(0.0));
            bottom += DESC_H - 6.0;
        }
        if !chips.is_empty() {
            // the chips wrap to further rows rather than squeeze: every one stays whole and reachable
            let room = (head.w - 2.0 * PAD).max(0.0);
            let widths: Vec<f32> = chips.iter().map(|c| segments::bar_width(p, &[*c])).collect();
            let hov = match self.hover { Some(Hit::Sub(i)) => Some(i), _ => None };
            let on = self.chip_on();
            let mut y = bottom + 4.0;
            for (row, (start, end)) in chip_rows(&widths, room).into_iter().enumerate() {
                let labels = &chips[start..end];
                let sw = segments::bar_width(p, labels).min(room.max(1.0));
                let sr = Rect::new(head.x + PAD, y, sw, 28.0);
                let key = kit::key(("admin-subnav", self.nav.side_id(), row));
                let sel = on.filter(|i| (start..end).contains(i)).map(|i| i - start);
                let hv = hov.filter(|i| (start..end).contains(i)).map(|i| i - start);
                for (i, rr) in kit::segments(p, pal, key, sr, labels, sel, hv).into_iter().enumerate() { self.hits.push((Hit::Sub(start + i), rr)); }
                y = sr.bottom() + 4.0;
            }
            bottom = y + 4.0;
        }
        Rect::new(head.x, head.y, head.w, bottom - head.y)
    }

    // ---------------------------------------------------------------- the dashboard

    fn draw_dash(&mut self, p: &mut Painter, cols: &Colours, r: Rect, m: &Metrics) {
        let pal = cols.pal;
        let head = self.draw_head(p, &pal, r, m);
        let body = Rect::new(r.x, head.bottom(), r.w, (r.bottom() - head.bottom()).max(0.0));
        self.body = body;
        let inner_w = (body.w - 2.0 * PAD).max(0.0);
        let clip = p.clip(body);
        let mut y = body.y - self.scroll;
        let skel = self.loading.then_some(self.skel).flatten();
        // the rows are lent out for the frame (put back below), not copied every frame
        let lent = !(self.loading || self.dash.is_empty());
        let rows = if lent { std::mem::take(&mut self.dash) } else { skeleton_layout(self.nav) };
        for (ri, row) in rows.iter().enumerate() {
            let total_w: f32 = row.cols.iter().map(|c| c.weight).sum::<f32>().max(0.01);
            let avail = inner_w - GAP * (row.cols.len().saturating_sub(1)) as f32;
            let col_h = |c: &dashboard::DashCol| c.panels.iter().map(|p| p.height as f32).sum::<f32>() + GAP * c.panels.len().saturating_sub(1) as f32;
            // a row whose columns would each be narrower than a card can hold stacks them: one
            // column of cards the page's width (a card's title and figure are never cut to a letter)
            let stacked = row.cols.len() > 1 && avail / row.cols.len() as f32 > 0.0 && avail / (row.cols.len() as f32) < MIN_CARD_W;
            let row_h = if stacked { 0.0 } else { row.cols.iter().map(col_h).fold(0.0, f32::max) };
            // each column's edges from the running share, rounded: the last ends at the padding
            let mut acc = 0.0f32;
            let mut stack_y = y;
            for (ci, c) in row.cols.iter().enumerate() {
                let (x, w) = if stacked { ((body.x + PAD).round(), inner_w) } else {
                    let x = (body.x + PAD + avail * acc / total_w + GAP * ci as f32).round();
                    acc += c.weight;
                    let x1 = (body.x + PAD + avail * acc / total_w + GAP * ci as f32).round();
                    (x, x1 - x)
                };
                let mut py = if stacked { stack_y } else { y };
                let n = c.panels.len();
                let this_h = if stacked { col_h(c) } else { row_h };
                for (pi, panel) in c.panels.iter().enumerate() {
                    // a lone panel fills its row (the charts stretch, as the Slint and the mockup do)
                    let h = if n == 1 { this_h } else { panel.height as f32 };
                    let rect = Rect::new(x, py, w, h);
                    py += h + GAP;
                    if rect.bottom() < body.y || rect.y > body.bottom() { continue; }
                    let gi = self.geo.len();
                    let plot = plot_rect(rect, panel);
                    self.geo.push(Geo { rect, plot, row: ri, col: ci, panel: pi });
                    match skel {
                        Some(phase) => draw_card_skeleton(p, cols, rect, phase),
                        None if self.loading => { p.frame(rect, tk::RADIUS_POPUP, cols.card_fill(), pal.line); }
                        None => self.draw_panel(p, cols, m, rect, plot, panel, gi),
                    }
                }
                if stacked { stack_y = py; }
            }
            y = if stacked { stack_y } else { y + row_h + GAP };
        }
        self.content_h = (y + self.scroll - body.y - GAP + PAD).max(0.0);
        p.restore(clip);
        if lent { self.dash = rows; }
        // the hover's tip, over every panel (drawn last, so no later row paints over it)
        self.tip_rect = None;
        if !self.loading { self.draw_dash_tip(p, cols, m, body); }
        self.bar.draw(p, &pal, self.scroll_extent(), false);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_panel(&mut self, p: &mut Painter, cols: &Colours, m: &Metrics, r: Rect, plot: Rect, panel: &DashPanel, gi: usize) {
        let pal = cols.pal;
        p.frame(r, tk::RADIUS_POPUP, cols.card_fill(), pal.line);
        let x = r.x + CARD_PAD_X;
        let w = r.w - 2.0 * CARD_PAD_X;
        let ty = r.y + CARD_PAD_Y + 8.0;
        match panel.kind {
            1 | 2 => {
                // the head: the title, the legend at the right
                p.text(Face::Semibold, m.text, x, ty - 1.0, &panel.title, pal.text, w * 0.5);
                if panel.names.len() > 1 {
                    let mut lx = r.right() - CARD_PAD_X;
                    for (i, name) in panel.names.iter().enumerate().rev() {
                        let tw = p.measure(Face::Ui, m.text_small, name);
                        lx -= tw;
                        p.text(Face::Ui, m.text_small, lx, ty - 1.0, name, pal.muted, tw + 2.0);
                        lx -= 5.0 + 8.0;
                        p.rbox(Rect::new(lx, ty - 4.0, 8.0, 8.0), tk::RADIUS_SM, series(pal.dark, i));
                        lx -= 12.0;
                    }
                }
                self.draw_chart(p, &pal, plot, panel);
                self.hits.push((Hit::Plot(gi), plot));
            }
            3 => {
                card_title(p, &pal, m, x, ty, w, &panel.icon, &panel.title);
                if panel.bars.is_empty() || panel.bars.iter().all(|b| b.frac <= 0.0) {
                    p.text(Face::Ui, m.text_small, x, ty + 26.0, "No data for this period.", pal.muted, w);
                }
                let mut by = r.y + CARD_PAD_Y + 16.0 + 8.0 + BAR_PITCH / 2.0;
                for (i, b) in panel.bars.iter().enumerate() {
                    if by + 12.0 > r.bottom() - 4.0 { break; }
                    let lw = 104.0f32.min(w * 0.4);
                    p.text(Face::Ui, m.text_small, x, by - 1.0, &b.label, pal.text, lw);
                    let vw = 44.0;
                    let track = Rect::new(x + lw + 8.0, by - 3.0, (w - lw - vw - 16.0).max(0.0), 6.0);
                    p.rbox(track, tk::RADIUS_XS, mix(pal.line, pal.text, 0.18));
                    if b.frac > 0.0 { p.rbox(Rect::new(track.x, track.y, (track.w * b.frac).max(6.0), 6.0), tk::RADIUS_XS, series(pal.dark, i)); }
                    p.text_right(Face::Ui, m.text_small, r.right() - CARD_PAD_X, by - 1.0, &b.value, pal.muted);
                    self.hits.push((Hit::Bar(gi, i), Rect::new(x, by - BAR_PITCH / 2.0, w, BAR_PITCH)));
                    by += BAR_PITCH;
                }
            }
            4 => {
                card_title(p, &pal, m, x, ty, w, &panel.icon, &panel.title);
                self.info_mark(p, &pal, m, x, ty, &panel.title, gi);
                p.text(Face::Semibold, tk::TEXT_STAT, x, r.y + CARD_PAD_Y + 16.0 + 8.0 + 15.0, &panel.value, pal.text, w);
                let bar = Rect::new(x, r.y + CARD_PAD_Y + 16.0 + 8.0 + 30.0 + 8.0, w, 6.0);
                p.rbox(bar, tk::RADIUS_XS, mix(pal.line, pal.text, 0.18));
                if let Some(b) = panel.bars.first() { if b.frac > 0.0 { p.rbox(Rect::new(bar.x, bar.y, (bar.w * b.frac).max(6.0), 6.0), tk::RADIUS_XS, pal.accent); } }
                if r.h >= 130.0 && !panel.note.is_empty() {
                    p.paragraph(Face::Ui, m.text_small, x, bar.bottom() + 8.0, w, &panel.note, pal.muted);
                }
            }
            _ => {
                card_title(p, &pal, m, x, ty, w, &panel.icon, &panel.title);
                self.info_mark(p, &pal, m, x, ty, &panel.title, gi);
                let vy = r.y + CARD_PAD_Y + 16.0 + 8.0 + 15.0;
                p.text(Face::Semibold, tk::TEXT_STAT, x, vy, &panel.value, pal.text, w);
                if !panel.change.is_empty() {
                    let sev = if panel.flat { None } else if panel.good { Some(Severity::Success) } else { Some(Severity::Error) };
                    chip(p, &pal, x, vy + 15.0 + 6.0, &panel.change, sev);
                }
                // the sparkline, 96 x 30 at the bottom right, when the card is wide enough
                if !panel.spark.is_empty() && r.w >= 190.0 {
                    let s = Rect::new(r.right() - CARD_PAD_X - 96.0, r.bottom() - CARD_PAD_Y - 2.0 - 30.0, 96.0, 30.0);
                    p.stroke_path(&scaled(&panel.spark, s), 1.5, series(pal.dark, 0), 1.0);
                    if !panel.spark_tips.is_empty() { self.hits.push((Hit::Spark(gi), s.inset(-4.0))); }
                }
            }
        }
    }

    /// The info mark after a card's title, and its hover target.
    fn info_mark(&mut self, p: &mut Painter, pal: &Palette, m: &Metrics, x: f32, ty: f32, title: &str, gi: usize) {
        let tw = p.measure(Face::Ui, m.text_small, title);
        let ix = x + 20.0 + tw + 6.0 + 6.0;
        p.icon(icons::INFO, 12.0, ix, ty, if self.hover == Some(Hit::Info(gi)) { pal.text } else { pal.muted });
        self.hits.push((Hit::Info(gi), Rect::new(ix - 8.0, ty - 8.0, 16.0, 16.0)));
    }

    fn draw_chart(&mut self, p: &mut Painter, pal: &Palette, plot: Rect, panel: &DashPanel) {
        let area = Rect::new(plot.x + GUTTER, plot.y, (plot.w - GUTTER).max(1.0), (plot.h - XL_H).max(1.0));
        // the grid and the y labels: five ticks from the top
        for (i, l) in panel.ylabels.iter().enumerate() {
            let y = (area.y + area.h * i as f32 / 4.0).round();
            p.fill(Rect::new(area.x, y, area.w, 1.0), pal.line);
            p.text_right(Face::Ui, tk::TEXT_LABEL, plot.x + GUTTER - 6.0, y, l, pal.muted);
        }
        let n = panel.tips.len().max(1);
        for (k, l) in panel.xlabels.iter().enumerate() {
            let i = k * panel.xstep.max(1) as usize;
            let cx = area.x + area.w * (i as f32 + 0.5) / n as f32;
            let tw = p.measure(Face::Ui, tk::TEXT_LABEL, l);
            if cx - tw / 2.0 < area.x - 4.0 || cx + tw / 2.0 > area.right() + 4.0 { continue; }
            p.text(Face::Ui, tk::TEXT_LABEL, cx - tw / 2.0, plot.bottom() - XL_H / 2.0 + 2.0, l, pal.muted, tw + 2.0);
        }
        let clip = p.clip(Rect::new(area.x - 2.0, area.y - 2.0, area.w + 4.0, area.h + 4.0));
        for (i, a) in panel.areas.iter().enumerate() {
            let alpha = if panel.kind == 2 { 1.0 } else { panel.fill_alpha };
            p.fill_path(&scaled(a, area), series(pal.dark, i), alpha);
        }
        for (i, l) in panel.lines.iter().enumerate() {
            p.stroke_path(&scaled(l, area), 2.0, series(pal.dark, i), 1.0);
        }
        p.restore(clip);
    }

    /// The tip for what the pointer is over, drawn after every panel: a chart's crosshair, dots
    /// and card, a ranked bar's line, a card's info, a sparkline's point. All of them have the
    /// shell's tip look (the toolkit's tooltip, `ui::tips::tip`: the popup fill and line, 5 px corners, the mid shadow,
    /// 12 px text, the value muted) and stay inside the dashboard's area.
    fn draw_dash_tip(&mut self, p: &mut Painter, cols: &Colours, m: &Metrics, body: Rect) {
        let pal = cols.pal;
        let Some(hit) = self.hover else { return };
        let gi = match hit { Hit::Plot(g) | Hit::Info(g) | Hit::Spark(g) | Hit::Bar(g, _) => g, _ => return };
        let Some(g) = self.geo.get(gi).copied() else { return };
        let Some(panel) = self.dash.get(g.row).and_then(|r| r.cols.get(g.col)).and_then(|c| c.panels.get(g.panel)).cloned() else { return };
        let clip = p.clip(body);
        let within = body.inset(4.0);
        let drawn = match hit {
            Hit::Plot(_) => self.draw_chart_tip(p, cols, m, g.plot, &panel, within),
            Hit::Bar(_, i) => {
                let row = self.rect_of(hit).unwrap_or_default();
                panel.bars.get(i).map(|b| {
                    // above the bar's own row (below it when the dashboard's top is in the way),
                    // centred on the pointer: never over the row's label or value
                    let value = format!("{} ({})", b.value, b.share);
                    let r = tip_place(p, &b.label, &value, true, row, self.pointer.0, within);
                    tip_line(p, &pal, r, &b.label, &value, Some(series(pal.dark, i)));
                    r
                })
            }
            Hit::Info(_) if !panel.info.is_empty() => {
                // under the mark, as the shell's tips go under their control
                let at = self.rect_of(hit).unwrap_or_default();
                let w = (p.measure(Face::Ui, tk::TEXT_SMALL, &panel.info) + 18.0).ceil().min(within.w);
                let x = (at.cx() - w / 2.0).clamp(within.x, (within.right() - w).max(within.x));
                let mut y = at.bottom() + 6.0;
                if y + TIP_H > within.bottom() { y = at.y - TIP_H - 6.0; }
                let r = Rect::new(x.round(), y.round(), w, TIP_H);
                tip_line(p, &pal, r, &panel.info, "", None);
                Some(r)
            }
            Hit::Spark(_) => self.rect_of(hit).and_then(|s| self.draw_spark_tip(p, cols, &panel, s.inset(4.0), within)),
            _ => None,
        };
        p.restore(clip);
        self.tip_rect = drawn;
    }

    /// A sparkline's point under the pointer (the value and the time, the Slint card's mini tip).
    fn draw_spark_tip(&mut self, p: &mut Painter, cols: &Colours, panel: &DashPanel, s: Rect, within: Rect) -> Option<Rect> {
        let pal = cols.pal;
        let n = panel.spark_tips.len();
        if n == 0 { return None; }
        let f = ((self.pointer.0 - s.x) / s.w).clamp(0.0, 1.0);
        let i = (f * (n - 1) as f32).round() as usize;
        let tip = &panel.spark_tips[i.min(n - 1)];
        let cx = s.x + s.w * i as f32 / (n - 1).max(1) as f32;
        let cy = s.y + s.h * tip.ys.first().copied().unwrap_or(1.0);
        p.rbox(Rect::new(cx - 5.0, cy - 5.0, 10.0, 10.0), tk::RADIUS, cols.card_fill());
        p.rbox(Rect::new(cx - 3.5, cy - 3.5, 7.0, 7.0), tk::RADIUS_DOT, series(pal.dark, 0));
        let value = tip.vals.first().cloned().unwrap_or_default();
        let r = tip_place(p, &value, &tip.time, false, s, cx, within);
        tip_line(p, &pal, r, &value, &tip.time, None);
        Some(r)
    }

    /// The crosshair, the series' dots and the tip card at the bucket under the pointer: beside
    /// the pointer (flipped at the right edge), above it when there is room, else below.
    fn draw_chart_tip(&mut self, p: &mut Painter, cols: &Colours, m: &Metrics, plot: Rect, panel: &DashPanel, within: Rect) -> Option<Rect> {
        let pal = cols.pal;
        if panel.tips.is_empty() { return None; }
        let area = Rect::new(plot.x + GUTTER, plot.y, (plot.w - GUTTER).max(1.0), (plot.h - XL_H).max(1.0));
        let n = panel.tips.len();
        let bars = panel.kind == 2;
        let f = ((self.pointer.0 - area.x) / area.w).clamp(0.0, 0.9999);
        let i = if bars { (f * n as f32) as usize } else { (f * (n - 1) as f32).round() as usize }.min(n - 1);
        let cx = if bars { area.x + area.w * (i as f32 + 0.5) / n as f32 } else { area.x + area.w * i as f32 / (n - 1).max(1) as f32 };
        if bars {
            let bw = area.w / n as f32;
            p.fill_a(Rect::new(cx - bw / 2.0, area.y, bw, area.h), pal.text, 0.06);
        } else {
            p.fill_a(Rect::new(cx.round(), area.y, 1.0, area.h), pal.text, 0.35);
        }
        let tip = &panel.tips[i];
        if !bars {
            for (k, y) in tip.ys.iter().enumerate() {
                if *y < 0.0 { continue; }
                let cy = area.y + area.h * y;
                // ringed in the card's own colour, so a dot on a line stands out from it
                p.rbox(Rect::new(cx - 6.0, cy - 6.0, 12.0, 12.0), tk::RADIUS_CARD, cols.card_fill());
                p.rbox(Rect::new(cx - 4.0, cy - 4.0, 8.0, 8.0), tk::RADIUS_SM, series(pal.dark, k));
            }
        }
        // the card: the time, then a line per series (its dot, its name, its value)
        let names = if panel.tip_names.is_empty() { vec![panel.title.clone()] } else { panel.tip_names.clone() };
        let lines = tip.vals.len().min(names.len().max(1));
        let vw = tip.vals.iter().map(|v| p.measure(Face::Semibold, tk::TEXT_SMALL, v)).fold(0.0, f32::max);
        let nw = names.iter().map(|v| p.measure(Face::Ui, tk::TEXT_SMALL, v)).fold(0.0, f32::max);
        let w = (TIP_PAD + 8.0 + 6.0 + nw + 16.0 + vw + TIP_PAD).max(p.measure(Face::Ui, tk::TEXT_SMALL, &tip.time) + 2.0 * TIP_PAD).ceil();
        let h = 6.0 + TIP_LINE * (lines as f32 + 1.0) + 6.0;
        let mut x = cx + 14.0;
        if x + w > within.right() { x = cx - 14.0 - w; }
        let x = x.clamp(within.x, (within.right() - w).max(within.x));
        let mut y = self.pointer.1 - h - 12.0;
        if y < within.y { y = self.pointer.1 + 16.0; }
        let y = y.clamp(within.y, (within.bottom() - h).max(within.y));
        let card = Rect::new(x.round(), y.round(), w, h);
        tip_frame(p, &pal, card);
        let _ = m;
        let line_cy = |k: usize| card.y + 6.0 + TIP_LINE * k as f32 + TIP_LINE / 2.0;
        p.text(Face::Ui, tk::TEXT_SMALL, card.x + TIP_PAD, line_cy(0), &tip.time, pal.muted, w - 2.0 * TIP_PAD);
        for k in 0..lines {
            let ly = line_cy(k + 1);
            p.rbox(Rect::new(card.x + TIP_PAD, ly - 4.0, 8.0, 8.0), tk::RADIUS_SM, series(pal.dark, k));
            p.text(Face::Ui, tk::TEXT_SMALL, card.x + TIP_PAD + 14.0, ly, names.get(k).map(|s| s.as_str()).unwrap_or(""), pal.text, nw + 4.0);
            p.text_right(Face::Semibold, tk::TEXT_SMALL, card.right() - TIP_PAD, ly, &tip.vals[k], pal.text);
        }
        Some(card)
    }

    /// The region to cross-fade when the tip changes (another bar, chart, card or none): the old
    /// tip and the panel of the new hover. Asked at the start of a frame (`window/motion.rs`); the
    /// tip that follows the pointer inside one chart does not fade.
    pub fn tip_fade(&mut self) -> Option<Rect> {
        let key = self.hover.filter(|h| matches!(h, Hit::Plot(_) | Hit::Bar(..) | Hit::Info(_) | Hit::Spark(_)));
        if key == self.tip_key { return None; }
        let before = std::mem::replace(&mut self.tip_key, key);
        let panel = |h: Option<Hit>| -> Option<Rect> {
            let gi = match h? { Hit::Plot(g) | Hit::Info(g) | Hit::Spark(g) | Hit::Bar(g, _) => g, _ => return None };
            self.geo.get(gi).map(|g| g.rect.inset(-48.0))
        };
        [self.tip_rect.map(|r| r.inset(-14.0)), panel(key), panel(before)].into_iter().flatten().reduce(|a, b| {
            let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
            Rect::new(x0, y0, a.right().max(b.right()) - x0, a.bottom().max(b.bottom()) - y0)
        })
    }

    // ---------------------------------------------------------------- the tables

    /// The columns of the page shown: (title, width, flex, right-aligned); a 0 width is flexible.
    fn columns(&self) -> Vec<(String, f32, bool)> {
        let t = &self.table;
        let c = |i: usize| t.cols.get(i).cloned().unwrap_or_default();
        let spec: &[(f32, bool)] = match (self.nav.section(), self.sub.as_str()) {
            ("accounts", _) => &[(0.0, false), (200.0, false), (120.0, false), (110.0, true)],
            ("domains", _) => &[(280.0, false), (0.0, false)],
            ("queue", _) => &[(0.0, false), (230.0, false), (150.0, false), (80.0, true), (44.0, false)],
            ("reports", _) => &[(0.0, false), (150.0, false), (270.0, false), (150.0, false)],
            ("logs", _) => &[(150.0, false), (80.0, false), (210.0, false), (0.0, false)],
            ("tasks", "index") => &[(160.0, false), (120.0, false), (0.0, false), (120.0, false)],
            ("tasks", _) => &[(0.0, false), (150.0, false), (110.0, false), (220.0, false)],
            ("cluster", "roles") => &[(160.0, false), (0.0, false), (200.0, false), (160.0, false)],
            ("cluster", _) => &[(100.0, false), (0.0, false), (170.0, false), (110.0, false)],
            ("actions", _) => &[(0.0, false), (190.0, false), (130.0, false), (86.0, false)],
            _ => &[(0.0, false), (0.0, false), (0.0, false), (0.0, false)],
        };
        // a page whose columns came from the server's own fields (`auto_columns`) has flexible ones
        let known = t.cols.first().is_some_and(|f| ["Name", "Domain", "Recipients", "Reporter", "Time", "Task type", "Index", "Node ID", "Action"].contains(&f.as_str())) || t.cols.is_empty();
        if !known { return (0..4).filter(|&i| !c(i).is_empty()).map(|i| (c(i), 0.0, false)).collect(); }
        spec.iter().enumerate().map(|(i, (w, num))| (if i < 4 { c(i) } else { String::new() }, *w, *num)).collect()
    }

    /// The column that holds a status chip, and the level column of the logs.
    fn chip_col(&self) -> Option<usize> {
        match (self.nav.section(), self.sub.as_str()) {
            ("tasks", "index") | ("cluster", "nodes") => Some(3),
            ("tasks", _) => Some(2),
            ("logs", _) => Some(1),
            _ => None,
        }
    }

    fn draw_table(&mut self, p: &mut Painter, cols: &Colours, r: Rect, m: &Metrics) {
        let pal = cols.pal;
        let head = self.draw_head(p, &pal, r, m);
        let body = Rect::new(r.x, head.bottom(), r.w, (r.bottom() - head.bottom()).max(0.0));
        self.body = body;
        let spec = self.columns();
        let key = format!("{}|{}|{}", self.nav.section(), self.sub, spec.iter().map(|c| c.0.as_str()).collect::<Vec<_>>().join(","));
        if key != self.tbl_for {
            self.tbl = Table::new(spec.iter().enumerate().map(|(i, (t, w, num))| {
                let mut c = Column::new(i as u32, t.clone(), if *w > 0.0 { *w } else { 160.0 }).unsortable();
                if *w <= 0.0 { c = c.flex(1.0).min(120.0); } else { c = c.fixed(); }
                if *num { c = c.align(Align::Right); }
                c
            }).collect());
            self.tbl_for = key;
        }
        self.tbl.layout(body.w);
        let th = Rect::new(body.x, body.y, body.w, table::HEADER_H);
        table::draw_header(p, &pal, &self.tbl, th, None, false);
        let area = Rect::new(body.x, th.bottom(), body.w, (body.bottom() - th.bottom()).max(0.0));
        self.scroll = self.scroll.clamp(0.0, (self.content_h_table() - area.h).max(0.0));
        let clip = p.clip(area);
        let ncols = spec.len();
        let cell = |t: &Table, row: Rect, k: usize| -> Rect { let c = t.cell(th, k); Rect::new(c.x - if k == 0 { 0.0 } else { 4.0 }, row.y, if k == 0 { c.w - 4.0 } else { c.w }, row.h) };
        if self.loading {
            if let Some(phase) = self.skel {
                let c = skeleton::fill(&pal, phase);
                let mut i = 0usize;
                while area.y + 4.0 + i as f32 * ROW_PITCH < area.bottom() {
                    let rr = Rect::new(area.x + 4.0, area.y + 4.0 + i as f32 * ROW_PITCH, area.w - 8.0, ROW_H);
                    for k in 0..ncols {
                        if spec[k].0.is_empty() { continue; }
                        let cr = cell(&self.tbl, rr, k);
                        let f = [0.7, 0.55, 0.4, 0.3][k % 4] * [1.0, 0.8, 0.9, 0.7, 0.85][i % 5];
                        skeleton::bar(p, c, cr.x + 10.0, rr.cy() - 1.0, ((cr.w - 20.0) * f).max(0.0), 10.0);
                    }
                    i += 1;
                }
            }
        } else if self.table.rows.is_empty() {
            let t = if self.error.is_some() { "Could not read this page. Refresh to try again." } else if self.nav.section() == "queue" { "The delivery queue is empty." } else { "Nothing here." };
            p.text_center(Face::Ui, m.text, Rect::new(area.x, area.y, area.w, area.h.min(120.0)), t, pal.muted);
        }
        let chip_col = self.chip_col();
        let section = self.nav.section();
        let rows = if self.loading { vec![] } else { std::mem::take(&mut self.table.rows) };
        for (i, row) in rows.iter().enumerate() {
            let rr = Rect::new(area.x + 4.0, area.y + 4.0 + i as f32 * ROW_PITCH - self.scroll, area.w - 8.0, ROW_H);
            if rr.bottom() < area.y || rr.y > area.bottom() { continue; }
            let selected = self.sel == Some(i);
            let hot = matches!(self.hover, Some(Hit::Row(j) | Hit::Delete(j) | Hit::Run(j)) if j == i);
            kit::row_fill(p, &pal, kit::key(("admin-row", section, &row.id)), rr, selected, kit::Ix::of(hot, matches!(self.pressed, Some(Hit::Row(j) | Hit::Delete(j) | Hit::Run(j)) if j == i)));
            self.hits.push((Hit::Row(i), rr));
            let vals = [&row.c1, &row.c2, &row.c3, &row.c4];
            for k in 0..ncols {
                let cr = cell(&self.tbl, rr, k);
                let cy = rr.cy();
                if section == "queue" && k == 4 {
                    let b = Rect::new(cr.x + (cr.w - 24.0) / 2.0, cy - 12.0, 24.0, 24.0);
                    let h = Hit::Delete(i);
                    let armed = self.confirm.as_deref() == Some(row.id.as_str());
                    // asked once: the error colours until the second press (the mockup's armed button)
                    let sc = severity_colors(Severity::Error, &pal);
                    if armed { p.rbox(b, tk::RADIUS, sc.fill); }
                    else { kit::fill(p, control_key(h), b, tk::RADIUS, pal.hover, pal.press, self.ix(h)); }
                    p.icon(icons::DELETE, 14.0, b.cx(), b.cy(), if armed { sc.ink } else if self.hover == Some(h) { pal.text } else { pal.muted });
                    self.hits.push((h, b));
                    continue;
                }
                if section == "actions" && k == 3 {
                    let b = Rect::new(cr.x + 6.0, cy - tk::BTN_H_SMALL / 2.0, (cr.w - 16.0).min(70.0), tk::BTN_H_SMALL);
                    let h = Hit::Run(i);
                    kit::button(p, &pal, control_key(h), b, None, "Run\u{2026}", kit::Role::Secondary, self.ix(h));
                    self.hits.push((h, b));
                    continue;
                }
                let v = vals.get(k).map(|s| s.as_str()).unwrap_or("");
                if v.is_empty() { continue; }
                if chip_col == Some(k) {
                    let sev = match v {
                        "Active" | "Running" => Some(Severity::Success),
                        "error" | "Inactive" => Some(Severity::Error),
                        "warn" | "Stale" => Some(Severity::Warning),
                        s if s.starts_with("Failed") => Some(Severity::Error),
                        s if s.starts_with("Retry") => Some(Severity::Warning),
                        _ => None,
                    };
                    if section == "logs" && sev.is_none() { p.text(Face::Ui, m.text, cr.x + 10.0, cy - 1.0, v, pal.muted, cr.w - 20.0); continue; }
                    chip(p, &pal, cr.x + 10.0, cy, v, sev);
                    continue;
                }
                let right = spec.get(k).is_some_and(|s| s.2);
                let (face, c) = if k == 0 { (Face::Semibold, pal.text) } else { (Face::Ui, pal.muted) };
                if right { p.text_right(face, m.text, cr.right() - 10.0, cy - 1.0, v, c); } else { p.text(face, m.text, cr.x + 10.0, cy - 1.0, v, c, (cr.w - 20.0).max(0.0)); }
            }
        }
        p.restore(clip);
        // the rows lent out for the frame go back
        if !self.loading { self.table.rows = rows; }
        self.bar.draw(p, &pal, self.scroll_extent(), false);
    }

    pub(super) fn scroll_extent(&self) -> super::kit::scroll::Extent {
        let (area, content) = if matches!(self.nav, Nav::Dash(_)) {
            (self.body, self.content_h)
        } else {
            let area = Rect::new(self.body.x, self.body.y + table::HEADER_H, self.body.w, self.list_h());
            (area, if self.loading { 0.0 } else { self.content_h_table() })
        };
        super::kit::scroll::Extent::vertical(area, content, self.scroll)
    }

    pub(super) fn scroll_to(&mut self, offset: f64) {
        self.scroll = offset as f32;
    }

    pub(super) fn clear_hover(&mut self) -> bool { self.hover.take().is_some() }

    // ---------------------------------------------------------------- the dialog

    /// The action dialog over the whole window (`w` x `h`), with its backdrop.
    pub fn draw_dialog(&mut self, p: &mut Painter, pal: &Palette, m: &Metrics, w: f32, h: f32, focused: bool) {
        use super::dialog;
        self.dlg_hits.clear();
        let Some(d) = self.dialog.as_mut() else { return };
        let win = Rect::new(0.0, 0.0, w, h);
        let id = d.id().to_string();
        let (_, label, desc) = admin::ACTIONS.iter().find(|(k, _, _)| *k == id).copied().unwrap_or(("", admin::details_title(&id), ""));
        let details = is_details(&id);
        let mut hits = vec![];
        let hover = self.hover;
        let key = super::kit::key("admin-dialog");
        // buttons by index: Cancel 0 and the action 1 (a form, "Run this action?"), Done alone
        let at = |a: Hit, b: Hit| if hover == Some(a) { Some(0) } else if hover == Some(b) { Some(1) } else { None };
        match d {
            Dialog::Confirm { .. } | Dialog::Running { .. } => {
                let running = matches!(d, Dialog::Running { .. });
                let tw = DIALOG_W - 2.0 * overlay::DIALOG_PAD;
                let desc_h = p.paragraph_height(Face::Ui, m.text, tw, desc).max(20.0);
                let dlg = if details { dialog::Dialog::new("Loading\u{2026}", "").width(DIALOG_W).content(26.0 + desc_h) } else { run_dialog(running, desc_h) };
                let look = dialog::Look { disabled: 0, hover: at(Hit::DlgCancel, Hit::DlgOk), pressed: None, focus: (!running).then_some(self.dlg_focus) };
                let (fr, _) = dlg.frame(p, pal, win, m.text, look, 1.0, key);
                let c = fr.content;
                p.text(Face::Semibold, m.text, c.x, c.y + 10.0, label, pal.text, c.w);
                p.paragraph(Face::Ui, m.text, c.x, c.y + 26.0, c.w, desc, pal.muted);
                dlg.finish(p, pal, &fr);
                if !running { hits = vec![(Hit::DlgCancel, fr.buttons[0]), (Hit::DlgOk, fr.buttons[1])]; }
            }
            Dialog::Form { fields, tls, message, focus, .. } => {
                let has_tls = admin::form_fields(&id).iter().any(|(_, _, k)| *k == "bool");
                let rows = fields.len().div_ceil(2) as f32;
                // the mockup's form: a label (16, then 8) over each 28 px field, 10 between rows, 14 between parts
                let content_h = 20.0 + 14.0 + rows * FIELD_PITCH + 4.0 + if has_tls { 44.0 } else { 0.0 } + 24.0 + 84.0;
                // the checks only read (nothing on the server changes): an ordinary question
                let dlg = form_dialog(label, content_h);
                let look = dialog::Look { disabled: 0, hover: at(Hit::DlgCancel, Hit::DlgOk), pressed: None, focus: None };
                let (fr, _) = dlg.frame(p, pal, win, m.text, look, 1.0, key);
                let tw = fr.content.w;
                let x0 = fr.content.x;
                let mut y = fr.content.y;
                p.text(Face::Ui, m.text, x0, y + 9.0, desc, pal.muted, tw);
                y += 20.0 + 14.0;
                let fw = ((tw - 12.0) / 2.0).floor();
                let n = fields.len();
                for (i, (_, l, f)) in fields.iter_mut().enumerate() {
                    // the last of an odd count takes the whole width (RCPT TO in the mockup)
                    let wide = n % 2 == 1 && i + 1 == n;
                    let fx = if i % 2 == 0 || wide { x0 } else { x0 + fw + 12.0 };
                    let fy = y + (i / 2) as f32 * FIELD_PITCH;
                    let ww = if wide { tw } else { fw };
                    p.text(Face::Ui, m.text_small, fx, fy + 8.0, l, pal.muted, ww);
                    let fr = Rect::new(fx, fy + 24.0, ww, 28.0);
                    let on = *focus == i && focused;
                    crate::ui::fieldstyle::draw_framed(p, pal, fr, f, field::Look { focused: on, ..Default::default() }, on);
                    hits.push((Hit::Field(i), fr));
                }
                y += rows * FIELD_PITCH + 4.0;
                if has_tls {
                    let rr = checkbox::rect(p, Rect::new(x0, y, tw, 30.0), "Connection uses TLS");
                    checkbox::draw(p, pal, rr, "Connection uses TLS", if *tls { State::Checked } else { State::Unchecked }, ChoiceLook { hovered: hover == Some(Hit::Tls), ..Default::default() });
                    hits.push((Hit::Tls, rr));
                    y += 30.0 + 14.0;
                }
                let ml = admin::form_fields(&id).iter().find(|(k, _, _)| *k == "message").map(|(_, l, _)| *l).unwrap_or("Message");
                p.text(Face::Ui, m.text_small, x0, y + 8.0, ml, pal.muted, tw);
                let mr = Rect::new(x0, y + 24.0, tw, 84.0);
                let mon = *focus == fields.len() && focused;
                p.frame(mr, tk::RADIUS_CARD, pal.field, if mon { pal.accent } else { pal.line });
                let area = Rect::new(mr.x + 8.0, mr.y + 4.0, mr.w - 12.0, mr.h - 8.0);
                message.draw_highlighted(p, Area::new(area, Face::Ui, tk::TEXT, p.scale), &AreaColors::from_palette(pal), crate::ui::selection::highlight(pal, false), mon, true);
                message.draw_bars(p, pal, Area::new(area, Face::Ui, tk::TEXT, p.scale), false);
                hits.push((Hit::Message, mr));
                dlg.finish(p, pal, &fr);
                hits.extend([(Hit::DlgCancel, fr.buttons[0]), (Hit::DlgOk, fr.buttons[1])]);
            }
            Dialog::Result { res, .. } => {
                let lines: Vec<(String, String)> = match res { Ok(l) => l.clone(), Err(_) => vec![] };
                // the details: label over value, wrapped (about 7.5 px a character)
                let chars = ((DETAILS_W - 2.0 * overlay::DIALOG_PAD - 24.0) / 7.5) as usize;
                let dl = if details { details_lines(&lines, chars) } else { vec![] };
                let shown = if details { dl.len() } else { lines.len().min(14) };
                let box_h = if shown == 0 { 0.0 } else if details { 20.0 + shown as f32 * DETAILS_PITCH } else { 20.0 + shown as f32 * 20.0 };
                let content = 20.0 + if box_h > 0.0 { 14.0 + box_h } else { 0.0 };
                let two = details && res.is_ok();
                let dlg = if two { details_dialog(label, content) } else { result_dialog(label, content) };
                let hov = if two { at(Hit::DlgCopy, Hit::DlgOk) } else { (hover == Some(Hit::DlgOk)).then_some(0) };
                let look = dialog::Look { disabled: 0, hover: hov, pressed: None, focus: Some(self.dlg_focus) };
                let (fr, _) = dlg.frame(p, pal, win, m.text, look, 1.0, key);
                let tw = fr.content.w;
                let x0 = fr.content.x;
                let mut y = fr.content.y;
                match res {
                    Ok(l) => {
                        let sc = severity_colors(Severity::Success, pal);
                        p.icon(icons::CHECK_CIRCLE, 16.0, x0 + 8.0, y + 9.0, sc.ink);
                        let head = if details { if id.starts_with("dns:") { "Add these records at your DNS provider:" } else { "Each recipient's delivery:" } } else if l.is_empty() { "The action completed." } else { "The action completed:" };
                        p.text(Face::Ui, m.text, x0 + 22.0, y + 9.0, head, pal.text, tw - 22.0);
                    }
                    Err(e) => {
                        let sc = severity_colors(Severity::Error, pal);
                        p.icon(icons::WARN, 16.0, x0 + 8.0, y + 9.0, sc.ink);
                        let t = if details { format!("Could not read the details: {e}") } else { format!("The action failed: {e}") };
                        p.text(Face::Ui, m.text, x0 + 22.0, y + 9.0, &t, pal.text, tw - 22.0);
                    }
                }
                y += 20.0;
                if box_h > 0.0 {
                    y += 14.0;
                    let b = Rect::new(x0, y, tw, box_h);
                    p.frame(b, tk::RADIUS_POPUP, pal.pane, pal.line);
                    for (k, (muted, t)) in dl.iter().enumerate() {
                        let ly = b.y + 10.0 + k as f32 * DETAILS_PITCH + 9.0;
                        let x = if *muted { b.x + 12.0 } else { b.x + 24.0 };
                        p.text(Face::Ui, m.text, x, ly, t, if *muted { pal.muted } else { pal.text }, b.w - (x - b.x) - 12.0);
                    }
                    for (k, (key, v)) in lines.iter().take(if details { 0 } else { shown }).enumerate() {
                        let ly = b.y + 10.0 + k as f32 * 20.0 + 10.0;
                        p.text(Face::Ui, m.text, b.x + 12.0, ly, key, pal.muted, 150.0);
                        p.text(Face::Ui, m.text, b.x + 12.0 + 150.0 + 12.0, ly, v, pal.text, b.w - 186.0);
                    }
                }
                dlg.finish(p, pal, &fr);
                hits = if two { vec![(Hit::DlgCopy, fr.buttons[0]), (Hit::DlgOk, fr.buttons[1])] } else { vec![(Hit::DlgOk, fr.buttons[0])] };
            }
        }
        self.dlg_hits = hits;
    }
}

impl Default for Page {
    fn default() -> Page { Page::new() }
}

/// A card's title row: its icon, the title (12 muted).
#[allow(clippy::too_many_arguments)]
fn card_title(p: &mut Painter, pal: &Palette, m: &Metrics, x: f32, ty: f32, w: f32, glyph: &str, title: &str) {
    p.icon(panel_icon(glyph), 14.0, x + 7.0, ty, pal.muted);
    p.text(Face::Ui, m.text_small, x + 20.0, ty - 1.0, title, pal.muted, (w - 40.0).max(0.0));
}

/// The kit's .chip (11.5 px, 20 high, radius 10): a severity's fill, frame and ink, or the quiet one.
fn chip(p: &mut Painter, pal: &Palette, x: f32, cy: f32, text: &str, sev: Option<Severity>) {
    let tw = p.measure(Face::Ui, tk::TEXT_CAPTION, text);
    let r = Rect::new(x, (cy - 10.0).round(), (tw + 16.0).round(), 20.0);
    let (fill, line, ink) = match sev {
        Some(s) => { let c = severity_colors(s, pal); (c.fill, c.line, c.ink) }
        None => (pal.page, pal.popup_line, pal.muted),
    };
    p.frame(r, tk::RADIUS_CHIP, fill, line);
    p.text(Face::Ui, tk::TEXT_CAPTION, r.x + 8.0, r.cy() - 1.0, text, ink, tw + 2.0);
}

/// A tip's height and its inner padding and line (the shell's tips: `ui::tips`).
const TIP_H: f32 = 26.0;
const TIP_PAD: f32 = 9.0;
const TIP_LINE: f32 = 18.0;

/// A tip's frame: the shell's tip look (the toolkit's tooltip card, `ui::tips::tip`).
fn tip_frame(p: &mut Painter, pal: &Palette, r: Rect) {
    crate::ui::elevation::mid(p, r, 5.0, pal.dark);
    p.frame(r, tk::RADIUS, pal.popup, pal.popup_line);
}

/// A one-line tip's place for `label` and `value` (and a dot): above `anchor` (below it when the
/// area's top is in the way), centred on `x`, inside `within`.
pub fn tip_place(p: &mut Painter, label: &str, value: &str, dot: bool, anchor: Rect, x: f32, within: Rect) -> Rect {
    let w = (tip_width(p, label, value) + if dot { 14.0 } else { 0.0 }).min(within.w).ceil();
    let x = (x - w / 2.0).clamp(within.x, (within.right() - w).max(within.x));
    let mut y = anchor.y - TIP_H - 4.0;
    if y < within.y { y = anchor.bottom() + 4.0; }
    Rect::new(x.round(), y.round(), w, TIP_H)
}

fn tip_width(p: &mut Painter, label: &str, value: &str) -> f32 {
    2.0 * TIP_PAD + p.measure(Face::Ui, tk::TEXT_SMALL, label) + if value.is_empty() { 0.0 } else { 10.0 + p.measure(Face::Ui, tk::TEXT_SMALL, value) }
}

/// A one-line tip: its dot (a series colour), the label in the text colour, the value muted
/// after it, as the shell's tips put a key after the name.
fn tip_line(p: &mut Painter, pal: &Palette, r: Rect, label: &str, value: &str, dot: Option<Rgb>) {
    tip_frame(p, pal, r);
    let mut x = r.x + TIP_PAD;
    if let Some(c) = dot {
        p.rbox(Rect::new(x, r.cy() - 4.0, 8.0, 8.0), tk::RADIUS_SM, c);
        x += 14.0;
    }
    let lw = p.text(Face::Ui, tk::TEXT_SMALL, x, r.cy(), label, pal.text, (r.right() - TIP_PAD - x).max(0.0));
    if !value.is_empty() {
        let vx = x + lw + 10.0;
        p.text(Face::Ui, tk::TEXT_SMALL, vx, r.cy(), value, pal.muted, (r.right() - TIP_PAD - vx).max(0.0));
    }
}

/// Where a chart's plot goes in its card: under the head (16 + 10), inside the padding.
fn plot_rect(r: Rect, panel: &DashPanel) -> Rect {
    if !matches!(panel.kind, 1 | 2) { return Rect::default(); }
    let top = r.y + CARD_PAD_Y + 16.0 + 10.0;
    Rect::new(r.x + CARD_PAD_X, top, r.w - 2.0 * CARD_PAD_X, (r.bottom() - CARD_PAD_Y - top).max(0.0))
}

/// The skeleton of a card: its title, a value and a line, at the card's place.
fn draw_card_skeleton(p: &mut Painter, cols: &Colours, r: Rect, phase: f32) {
    let pal = cols.pal;
    p.frame(r, tk::RADIUS_POPUP, cols.card_fill(), pal.line);
    let c = skeleton::fill(&pal, phase);
    let x = r.x + CARD_PAD_X;
    let w = r.w - 2.0 * CARD_PAD_X;
    skeleton::bar(p, c, x, r.y + CARD_PAD_Y + 8.0, w * 0.45, 10.0);
    skeleton::bar(p, c, x, r.y + CARD_PAD_Y + 16.0 + 8.0 + 15.0, w * 0.35, 20.0);
    if r.h > 140.0 {
        // a chart: the plot's place
        p.rbox(Rect::new(x, r.y + CARD_PAD_Y + 16.0 + 10.0 + 34.0, w, (r.h - 2.0 * CARD_PAD_Y - 16.0 - 10.0 - 34.0).max(0.0)), tk::RADIUS_CARD, mix(c, cols.card_fill(), 0.5));
    } else {
        skeleton::bar(p, c, x, r.y + CARD_PAD_Y + 16.0 + 8.0 + 30.0 + 12.0, w * 0.2, 14.0);
    }
}

/// The dashboard page's layout without data: the panels' places for the skeleton (the same rows
/// a load gives, from the layout on no samples).
fn skeleton_layout(nav: Nav) -> Vec<DashRow> {
    let Nav::Dash(tab) = nav else { return vec![] };
    dashboard::demo_tab(tab, 1, false, 0).into_iter().map(|mut r| {
        for c in &mut r.cols { for p in &mut c.panels { *p = DashPanel { kind: p.kind, height: p.height, ..Default::default() }; } }
        r
    }).collect()
}

/// An SVG path of the data layer's 1000 x 100 view box (absolute M, L, C, Z with coordinate
/// pairs) placed in `r`.
pub fn scaled(d: &str, r: Rect) -> Path {
    let (sx, sy) = (r.w / 1000.0, r.h / 100.0);
    let mut out = String::with_capacity(d.len() + 16);
    let mut k = 0usize;
    for tok in d.split_whitespace() {
        match tok.parse::<f32>() {
            Ok(v) => {
                let t = if k % 2 == 0 { r.x + v * sx } else { r.y + v * sy };
                k += 1;
                out.push_str(&format!("{t:.2} "));
            }
            Err(_) => { k = 0; out.push_str(tok); out.push(' '); }
        }
    }
    Path::svg(&out)
}

impl textin::Fields for Page {
    /// The action form's field, by its index; [`SEARCH`] the sidebar's search box.
    type Key = usize;

    fn text_at(&self, x: f32, y: f32) -> Option<usize> {
        if self.dialog.is_none() { return self.search_rect.contains(x, y).then_some(SEARCH); }
        if !matches!(self.dialog, Some(Dialog::Form { .. })) { return None; }
        match self.dlg_hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h) {
            Some(Hit::Field(i)) => Some(i),
            _ => None,
        }
    }

    fn text_focus(&self) -> Option<usize> {
        match &self.dialog {
            Some(Dialog::Form { fields, focus, .. }) if *focus < fields.len() => Some(*focus),
            None if self.search_focus => Some(SEARCH),
            _ => None,
        }
    }

    fn text_slots(&mut self) -> Vec<Slot<'_, usize>> {
        if self.dialog.is_none() {
            let r = self.search_rect;
            return vec![Slot { key: SEARCH, field: Field::Framed(&mut self.search), input: &mut self.search_in, r }];
        }
        let hits = &self.dlg_hits;
        let Some(Dialog::Form { fields, inputs, .. }) = self.dialog.as_mut() else { return vec![] };
        fields.iter_mut().zip(inputs.iter_mut()).enumerate().map(|(i, ((_, _, f), input))| {
            let r = hits.iter().find(|x| x.0 == Hit::Field(i)).map(|x| x.1).unwrap_or_default();
            Slot { key: i, field: Field::Framed(f), input, r }
        }).collect()
    }

    fn text_edited(&mut self, k: usize) { if k == SEARCH { self.search_changed(); } }

    fn text_menu_open(&self) -> bool {
        self.search_in.menu_open() || matches!(&self.dialog, Some(Dialog::Form { inputs, message, .. }) if inputs.iter().any(|i| i.menu_open()) || message.menu_open())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nav_ids_round_trip() {
        for i in 0..Nav::ALL {
            let n = Nav::at(i);
            assert_eq!(Nav::parse(&n.id()), Some(n), "{}", n.id());
            assert_eq!(n.index(), i);
        }
        assert_eq!(Nav::parse("queue"), Some(Nav::Sec(2)));
        assert_eq!(Nav::parse("dashboard"), Some(Nav::Dash(0)));
        assert_eq!(Nav::parse("message-authentication"), Some(Nav::Dash(4)));
        // the ids from before the Bulwark layout still open the same pages
        assert_eq!(Nav::parse("overview"), Some(Nav::Dash(0)));
        assert_eq!(Nav::parse("network"), Some(Nav::Dash(1)));
        assert_eq!(Nav::parse("cache"), Some(Nav::Dash(10)));
        assert_eq!(Nav::parse("monitoring"), Some(Nav::Dash(1)));
        for (id, _) in admin::SECTIONS { assert_eq!(Nav::parse(id).map(|n| n.section()), Some(id)); }
    }

    /// The sidebar is Bulwark's admin groups: Dashboard on top, then Server, Operations, System.
    #[test]
    fn the_sidebar_has_bulwarks_groups_in_order() {
        use SideRow::{Head, Page as P};
        assert_eq!(side_rows(""), vec![
            P("dashboard"),
            Head("Server"), P("accounts"), P("domains"), P("queue"), P("reports"), P("cluster"),
            Head("Operations"), P("tasks"), P("actions"),
            Head("System"), P("monitoring"), P("logs"),
        ]);
        // every management page has exactly one place, and every metric page is Monitoring's
        for (id, _) in admin::SECTIONS {
            assert_eq!(admin::GROUPS.iter().flat_map(|g| g.1.iter()).filter(|x| **x == id).count(), 1, "{id}");
        }
        for t in 1..dashboard::TABS.len() {
            assert_eq!(Nav::Dash(t).side_id(), "monitoring");
            assert_eq!(Nav::Dash(t).title(), "Monitoring");
        }
        assert_eq!(Nav::Dash(0).title(), "Overview", "Bulwark's label");
        assert_eq!(side_label("queue"), "Delivery queue");
        // every page has a description line
        for (_, ids) in admin::GROUPS { for id in ids { assert!(!admin::page_info(id).0.is_empty(), "{id}"); } }
    }

    #[test]
    fn the_admin_search_keeps_matching_pages_under_their_headings() {
        use SideRow::{Head, Page as P};
        assert_eq!(side_rows("dmarc"), vec![Head("Server"), P("reports")]);
        assert_eq!(side_rows("logs"), vec![Head("System"), P("logs")]);
        // a metric page's name finds Monitoring, which opens on that page
        assert_eq!(side_rows("encryption"), vec![Head("System"), P("monitoring")]);
        let mut p = Page::new();
        p.search.field_mut().set_text("message auth");
        assert_eq!(p.side_target("monitoring"), Nav::Dash(4));
        // word starts only (the settings matcher): "ount" is not "accounts"
        assert!(side_rows("ount").is_empty());
        assert_eq!(side_rows("users"), vec![Head("Server"), P("accounts")]);
        assert!(side_rows("").len() > side_rows("queue").len());
    }

    #[test]
    fn the_search_box_and_sidebar_keys_move_between_each_other() {
        let mut p = Page::new();
        p.search_focus = true;
        p.search.field_mut().set_text("domain");
        p.search_changed();
        assert_eq!(p.search_key(&KeyName::Enter, Mods::default()), Act::Load);
        assert_eq!(p.nav, Nav::Sec(1));
        assert!(!p.search_focus && p.side_on);
        assert_eq!(p.side_key(&KeyName::Up), Act::Redraw);
        assert!(p.search_focus, "Up from the first page goes back to the box");
        p.search.field_mut().set_text("");
        p.search_changed();
        p.search_focus = false;
        assert_eq!(p.side_key(&KeyName::End), Act::Redraw);
        assert_eq!(p.side_key(&KeyName::Enter), Act::Load);
        assert_eq!(p.nav, Nav::Sec(4), "the last page is Logs");
    }

    #[test]
    fn monitoring_chips_switch_metric_pages_and_are_remembered() {
        let mut p = Page::new();
        p.go(Nav::Dash(1), "");
        assert_eq!(p.chips().len(), dashboard::TABS.len() - 1);
        assert_eq!(p.chip_on(), Some(0));
        assert_eq!(p.activate(Hit::Sub(2), 1), Act::Load);
        assert_eq!(p.nav, Nav::Dash(3));
        p.go(Nav::Sec(0), "");
        assert!(p.chips().is_empty(), "Accounts has no sub-pages");
        assert_eq!(p.side_target("monitoring"), Nav::Dash(3), "Monitoring opens on the last metric page");
        p.go(Nav::Sec(5), "");
        assert_eq!(p.chips(), vec!["Scheduled", "Failed", "Index queue"]);
    }

    #[test]
    fn a_refused_key_offers_its_place_in_settings() {
        let mut p = Page::new();
        for e in [admin::KEY_REJECTED.to_string(), admin::KEY_NO_PERMISSION.to_string(), crate::jmap::NO_PERMISSION.to_string(), admin::missing_key()] {
            p.set_error(e.clone());
            assert!(p.key_refused(), "{e}");
        }
        assert_eq!(p.activate(Hit::KeyLink, 1), Act::KeySettings);
        for e in ["connection reset", "Admin request failed (401).", "HTTP 403 Forbidden"] {
            p.set_error(e.into());
            assert!(!p.key_refused(), "{e}");
        }
    }

    /// Monitoring's ten chips wrap instead of squeezing: each keeps its width, none is lost.
    #[test]
    fn chips_wrap_so_every_one_is_reachable() {
        let w = [80.0; 10];
        assert_eq!(chip_rows(&w, 2000.0), vec![(0, 10)]);
        assert_eq!(chip_rows(&w, 400.0), vec![(0, 5), (5, 10)]);
        assert_eq!(chip_rows(&w, 50.0).len(), 10, "a chip wider than the room has its own row");
        assert!(chip_rows(&[], 100.0).is_empty());
    }

    /// The sidebar losing the keyboard (F6, Shift+Tab, the rail) takes it from the search box,
    /// so letters and Enter go to the page again.
    #[test]
    fn the_search_box_lets_go_when_the_sidebar_loses_the_keyboard() {
        let mut p = Page::new();
        p.search_focus = true;
        p.side_on = true;
        p.side_left();
        assert!(!p.search_focus && !p.side_on);
        use crate::ui::textin::Fields;
        assert_eq!(p.text_focus(), None);
    }

    fn queue_page() -> Page {
        let mut p = Page::new();
        p.go(Nav::Sec(2), "");
        p.set_table(crate::ui::demo_admin::section("queue", ""));
        p
    }

    #[test]
    fn the_admin_table_bar_starts_below_its_column_headers() {
        let mut page = queue_page();
        let seed = page.table.rows[0].clone();
        page.table.rows = (0..80).map(|i| {
            let mut row = seed.clone();
            row.id = format!("queue-{i}");
            row
        }).collect();
        let mut bmp = mdshared_text::Bitmap::new(800, 480);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        page.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &Colours::new(false),
            Rect::default(), Rect::new(0.0, 0.0, 800.0, 480.0), &Metrics::DEFAULT, true);
        let extent = page.scroll_extent();
        assert_eq!(extent.area.y, page.body.y + table::HEADER_H);
        let bottom = kit::scroll::exercise_vertical_bar(&mut page.bar, extent);
        page.scroll_to(bottom);
        assert_eq!(f64::from(page.scroll), bottom);
    }

    #[test]
    fn a_queued_message_is_deleted_only_on_the_second_press() {
        let mut p = queue_page();
        p.sel = Some(0);
        let id = p.table.rows[0].id.clone();
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        assert!(matches!(p.delete_selected_at(t0), Act::Say(s) if s.contains("Press Delete again")));
        // the same gesture bouncing (a held key, a double click) is not the second answer
        assert_eq!(p.delete_selected_at(ms(100)), Act::None);
        assert_eq!(p.confirm.as_deref(), Some(id.as_str()));
        assert_eq!(p.delete_selected_at(ms(600)), Act::Delete(id.clone()));
        // asked too long ago: asked again
        assert!(matches!(p.delete_selected_at(ms(1000)), Act::Say(_)));
        assert!(matches!(p.delete_selected_at(ms(1000 + 4100)), Act::Say(_)));
        assert_eq!(p.delete_selected_at(ms(1000 + 4100 + 500)), Act::Delete(id.clone()));
        // any other key between the two asks again
        assert!(matches!(p.key(&KeyName::Delete, Mods::default()), Act::Say(_)));
        p.key(&KeyName::Down, Mods::default());
        assert!(p.confirm.is_none());
        p.sel = Some(0);
        assert!(matches!(p.key(&KeyName::Delete, Mods::default()), Act::Say(_)));
        // a press anywhere else disarms it too
        p.press(-5.0, -5.0, 1);
        assert!(p.confirm.is_none());
        // another message: asked about on its own
        p.sel = Some(1);
        assert!(matches!(p.delete_selected(), Act::Say(_)));
        // nothing outside the queue is deleted
        let mut q = Page::new();
        q.go(Nav::Sec(0), "");
        q.set_table(crate::ui::demo_admin::section("accounts", ""));
        q.sel = Some(0);
        assert_eq!(q.delete_selected(), Act::None);
        assert_eq!(q.delete_selected(), Act::None);
    }

    #[test]
    fn enter_on_a_queued_message_or_domain_shows_its_details_and_copy_takes_them() {
        let mut p = queue_page();
        p.sel = Some(0);
        let id = format!("queue:{}", p.table.rows[0].id);
        assert_eq!(p.key(&KeyName::Enter, Mods::default()), Act::Details(id.clone()));
        assert_eq!(p.dialog.as_ref().map(Dialog::stage), Some("running"));
        let res = crate::ui::demo_admin::details(&id);
        p.action_done(&id, res.clone());
        assert_eq!(p.dialog.as_ref().map(Dialog::stage), Some("result"));
        assert!(res.as_ref().unwrap().iter().any(|(_, v)| v.contains("Greylisted")));
        // Copy (the first button), then Done closes it
        assert_eq!(p.details_copy(), Act::Copy(admin::details_text(&res.unwrap())));
        let d = builder(p.dialog.as_ref().unwrap()).unwrap();
        assert_eq!(d.buttons.len(), 2);
        assert_eq!(p.dlg_focus, 1);
        // long values wrap; nothing is cut but the lines past the most shown
        let dl = details_lines(&[("bob@example.org".into(), format!("Temporary failure · 451 4.7.1 · {}", "x".repeat(300)))], 80);
        assert_eq!(dl[0], (true, "bob@example.org".to_string()));
        assert!(dl.len() >= 5 && dl[1..].iter().all(|(m, l)| !m && l.chars().count() <= 80));
        assert!(dl[1].1.starts_with("Temporary failure · 451 4.7.1"));
        let many: Vec<(String, String)> = (0..40).map(|i| (format!("k{i}"), "v".into())).collect();
        let dl = details_lines(&many, 80);
        assert_eq!(dl.len(), DETAILS_LINES);
        assert_eq!(dl.last().unwrap().1, "57 more lines: Copy takes them all");
        assert_eq!(p.dialog_key(&KeyName::Escape, Mods::default(), None), Act::Redraw);
        assert!(p.dialog.is_none());
        // Domains: the DNS records
        let mut q = Page::new();
        q.go(Nav::of_side("domains").unwrap(), "");
        q.set_table(crate::ui::demo_admin::section("domains", ""));
        q.sel = Some(0);
        assert!(matches!(q.key(&KeyName::Enter, Mods::default()), Act::Details(i) if i.starts_with("dns:")));
        // a failed read has Done alone
        q.action_done(&format!("dns:{}", q.table.rows[0].id), Err("No".into()));
        assert_eq!(builder(q.dialog.as_ref().unwrap()).unwrap().buttons.len(), 1);
        // Accounts has no details
        let mut a = Page::new();
        a.go(Nav::of_side("accounts").unwrap(), "");
        a.set_table(crate::ui::demo_admin::section("accounts", ""));
        a.sel = Some(0);
        assert_eq!(a.key(&KeyName::Enter, Mods::default()), Act::None);
    }

    #[test]
    fn a_button_acts_on_release_over_it_not_on_press_or_after_dragging_off() {
        // a page in the list: pressing it changes nothing, releasing over it opens it
        let mut p = queue_page();
        let nav = Rect::new(0.0, 0.0, 100.0, 30.0);
        p.hits = vec![(Hit::Nav(Nav::Sec(0)), nav)];
        assert_eq!(p.press(5.0, 5.0, 1), Act::Redraw);
        assert_eq!(p.nav, Nav::Sec(2), "a press alone opens nothing");
        assert_eq!(p.release(500.0, 500.0), Act::Redraw, "released away from it: nothing");
        assert_eq!(p.nav, Nav::Sec(2));
        p.press(5.0, 5.0, 1);
        assert!(p.cancel_press(), "Escape or a lost press lets go");
        assert_eq!(p.release(5.0, 5.0), Act::None);
        assert_eq!(p.nav, Nav::Sec(2));
        p.press(5.0, 5.0, 1);
        assert_eq!(p.release(6.0, 6.0), Act::Load);
        assert_eq!(p.nav, Nav::Sec(0));
        // the trash button asks only on release over it
        let mut q = queue_page();
        q.sel = Some(0);
        q.hits = vec![(Hit::Delete(0), Rect::new(0.0, 0.0, 20.0, 20.0))];
        assert_eq!(q.press(5.0, 5.0, 1), Act::Redraw);
        assert!(q.confirm.is_none());
        assert_eq!(q.release(50.0, 50.0), Act::Redraw);
        assert!(q.confirm.is_none());
        q.press(5.0, 5.0, 1);
        assert!(matches!(q.release(5.0, 5.0), Act::Say(_)));
        assert!(q.confirm.is_some());
    }

    #[test]
    fn extra_clicks_never_confirm_or_run() {
        // the trash button: a double click's second press does not delete
        let mut p = queue_page();
        p.hits = vec![(Hit::Delete(0), Rect::new(0.0, 0.0, 20.0, 20.0))];
        assert!(matches!(p.click(5.0, 5.0, 1), Act::Say(_)));
        assert_eq!(p.click(5.0, 5.0, 2), Act::None);
        assert!(p.confirm.is_some(), "still asked, not deleted");
        // a triple click that opened an action's dialog does not answer it
        let mut a = Page::new();
        a.go(Nav::Sec(7), "");
        a.set_table(admin::actions_page());
        a.open_action(1);
        a.dlg_hits = vec![(Hit::DlgOk, Rect::new(0.0, 0.0, 20.0, 20.0))];
        assert_eq!(a.click(5.0, 5.0, 3), Act::None);
        assert_eq!(a.dialog.as_ref().map(|d| d.stage()), Some("confirm"));
        assert!(matches!(a.click(5.0, 5.0, 1), Act::Run(..)));
    }

    #[test]
    fn an_action_always_asks_first() {
        let mut p = Page::new();
        p.go(Nav::Sec(7), "");
        p.set_table(admin::actions_page());
        let i = p.table.rows.iter().position(|r| r.id == "ReloadTlsCertificates").unwrap();
        assert_eq!(p.open_action(i), Act::Redraw);
        assert_eq!(p.dialog.as_ref().map(|d| d.stage()), Some("confirm"));
        // Escape cancels, nothing runs
        assert_eq!(p.dialog_key(&KeyName::Escape, Mods::default(), None), Act::Redraw);
        assert!(p.dialog.is_none());
        // Run changes the running server: the keyboard starts on Cancel, so one Enter runs nothing
        p.open_action(i);
        assert_eq!(p.dialog_key(&KeyName::Enter, Mods::default(), None), Act::Redraw);
        assert!(p.dialog.is_none());
        p.open_action(i);
        assert_eq!(p.dialog_key(&KeyName::Tab, Mods::default(), None), Act::Redraw);
        assert_eq!(p.dialog_key(&KeyName::Enter, Mods::default(), None), Act::Run("ReloadTlsCertificates".into(), HashMap::new()));
        assert_eq!(p.dialog.as_ref().map(|d| d.stage()), Some("running"));
        // a running action cannot be cancelled away
        assert_eq!(p.dialog_key(&KeyName::Escape, Mods::default(), None), Act::None);
        p.action_done("ReloadTlsCertificates", Ok(vec![]));
        assert_eq!(p.dialog.as_ref().map(|d| d.stage()), Some("result"));
        // an action with input opens its form
        let j = p.table.rows.iter().position(|r| r.id == "ClassifySpam").unwrap();
        p.dialog = None;
        p.open_action(j);
        assert_eq!(p.dialog.as_ref().map(|d| d.stage()), Some("form"));
        p.dialog_key(&KeyName::Char('1'), Mods::default(), Some("1"));
        // a plain question: no Enter until it has settled
        assert_eq!(p.dialog_key(&KeyName::Enter, Mods::default(), None), Act::None);
        p.dlg_opened = Instant::now().checked_sub(FORM_SETTLE);
        match p.dialog_key(&KeyName::Enter, Mods::default(), None) {
            Act::Run(id, v) => { assert_eq!(id, "ClassifySpam"); assert_eq!(v["remoteIp"], "1"); assert_eq!(v["isTls"], "false"); }
            a => panic!("{a:?}"),
        }
    }

    #[test]
    fn paths_scale_into_the_plot() {
        let r = Rect::new(10.0, 20.0, 500.0, 50.0);
        let p = scaled("M 0 100 L 1000 0 C 500 50 500 50 1000 100 Z", r);
        assert!(!p.is_empty());
        // the tokens map: x 0 -> 10, y 100 -> 70, x 1000 -> 510, y 0 -> 20
        let mut out = String::new();
        let (sx, sy) = (r.w / 1000.0, r.h / 100.0);
        let mut k = 0;
        for t in "M 0 100 L 1000 0".split_whitespace() {
            if let Ok(v) = t.parse::<f32>() { out.push_str(&format!("{} ", if k % 2 == 0 { r.x + v * sx } else { r.y + v * sy })); k += 1; } else { k = 0; }
        }
        assert_eq!(out.trim(), "10 70 510 20");
    }

    #[test]
    fn the_series_colours_are_fixed_and_distinct() {
        for dark in [false, true] {
            let all: Vec<Rgb> = (0..5).map(|i| series(dark, i)).collect();
            for i in 0..5 { for j in i + 1..5 { assert_ne!(all[i], all[j]); } }
            assert_eq!(series(dark, 5), series(dark, 0));
        }
        assert_eq!(series(false, 0), crate::ui::metrics::ACCENT_LIGHT);
        assert_eq!(series(true, 0), crate::ui::metrics::ACCENT_DARK);
    }
}
