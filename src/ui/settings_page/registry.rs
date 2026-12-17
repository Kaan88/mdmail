//! One entry per Settings page (`settings::PAGES`): everything the shared page machinery needs to
//! know about a page, in one place. The column, which rows are Advanced, the section icons, the
//! choices that are always a drop-down or segments, and the page's own steps (arranging its
//! rows, decorating the form, painting what the form does not) are read from here; nothing else
//! keeps a list of pages. A test fails when a page has no entry, or two.
//!
//! The measurements are the round 3 mockups' (`docs/mockups/rd-settings-r3.css`), the same on
//! every page: [`metrics`].

use super::*;
use crate::ui::icons;
use mdshared_ui::glyph;

/// The shared measurements of every Settings page (round 3: `rd-settings-r3.css`).
pub(super) mod metrics {
    /// The content column at most: `.rd-col { max-width: 796px; padding: 26px }`, every page.
    pub const COLUMN: f32 = 744.0;
    /// AI Assistant's tab strip and its connections beside their details at most
    /// (`.rd-col.r3-wide { max-width: 1020px }`): the same on all its tabs, its forms in [`COLUMN`].
    pub const WIDE_COLUMN: f32 = 968.0;
    /// The room between the column and the page's right edge, and the scrollbar's lane in it.
    pub const RIGHT_INSET: f32 = 8.0;
    pub const SCROLLBAR_LANE: f32 = 14.0;
    /// A row's padding above and below, and its least height (`.rd-row { padding: 11px 14px;
    /// min-height: 48px }`): a switch row is 48 high, a row with a 31 px control 53, one with a
    /// help line 56.
    pub const ROW_PAD_Y: f32 = 11.0;
    pub const ROW_PAD_Y_HELP: f32 = 11.0;
    pub const ROW_MIN: f32 = 48.0;
    /// A row's control: drop-downs, segments, fields and buttons (`select, .r3-field
    /// { min-height: 31px }`), and a field's default width (`.r3-field { width: min(210px, 100%) }`).
    pub const CONTROL_H: f32 = 31.0;
    pub const FIELD_W: f32 = 210.0;
    /// A row's label: 13 px semibold (`.rd-row > .l > b`), beside its control or above it.
    pub const LABEL_FACE: mdshared_ui::gfx::Face = mdshared_ui::gfx::Face::Semibold;
    pub const LABEL_SIZE: f32 = 13.0;
    /// The toolkit's least row (a note row holds one line in it).
    const LEAST_ROW: f32 = 34.0;
    /// The toolkit's label line in a row.
    const LABEL_LINE: f32 = 18.0;
    /// A note row's height (the rows a wrapped label or help paragraph takes): the label line
    /// and the row padding, at least the toolkit's least row.
    pub const NOTE_ROW: f32 = if 2.0 * ROW_PAD_Y + LABEL_LINE > LEAST_ROW { 2.0 * ROW_PAD_Y + LABEL_LINE } else { LEAST_ROW };
    /// A plain row with a control and a row with a help line.
    pub const CONTROL_ROW: f32 = if 2.0 * ROW_PAD_Y + CONTROL_H > ROW_MIN { 2.0 * ROW_PAD_Y + CONTROL_H } else { ROW_MIN };
    pub const HELP_ROW: f32 = if 2.0 * ROW_PAD_Y_HELP + 34.0 > ROW_MIN { 2.0 * ROW_PAD_Y_HELP + 34.0 } else { ROW_MIN };
    /// A section heading: a 16 px icon, 8 px, then the 14 px semibold title on a 19 px line
    /// (`.rd-sec > header h2 { gap: 8px }`).
    pub const HEADING_ICON: f32 = 16.0;
    pub const HEADING_GAP: f32 = 8.0;
    pub const HEADING_TITLE: f32 = 14.0;
    pub const HEADING_LINE: f32 = 19.0;
    /// The Advanced tag (`.tag-adv`): 10 px semibold accent on a 12% accent tint, 5 px either
    /// side, 16 high, 4 px corners, 8 px after its label or title.
    pub const TAG_TEXT: f32 = 10.0;
    pub const TAG_PAD_X: f32 = 5.0;
    pub const TAG_H: f32 = 16.0;
    pub const TAG_RADIUS: f32 = 4.0;
    pub const TAG_TINT: f32 = 0.12;
    pub const TAG_GAP: f32 = 8.0;
    /// Every switch, the form's and those a page draws itself (`.r3-switch { width: 34px;
    /// height: 18px }`).
    pub const SWITCH_W: f32 = 34.0;
    pub const SWITCH_H: f32 = 18.0;
    /// Every button a page draws in its rows is as high as the form's own.
    pub const INLINE_BUTTON_H: f32 = CONTROL_H;
    /// A drop-down's least width (kit `.set-row .ctl .dropdown { min-width: 200px }`).
    pub const DROPDOWN_MIN: f32 = 200.0;
    /// The most of a row's inside its control takes (`.rd-row > .c { max-width: 52% }`).
    pub const CONTROL_SHARE: f32 = 0.52;
}

/// What a page's own painter is given.
pub(super) struct DrawCx<'a> {
    pub body: Rect,
    pub m: &'a Metrics,
    pub caret: bool,
    pub filter_editor: bool,
    pub anim: &'a mut Animator,
}

/// One Settings page's entry.
pub(super) struct PageSpec {
    pub id: &'static str,
    /// The line under the page's title (empty for none) and the page's icon in the list.
    pub subtitle: &'static str,
    pub icon: &'static str,
    /// The page's own line under its subtitle, for a page that acts on data rather than keeps
    /// settings (its icon and words); `None` for the storage line of where its settings are kept.
    pub statement: Option<(&'static str, &'static str)>,
    /// Whether the page edits in place (rows it saves itself: a book, a folder, a calendar),
    /// and how its open editor is asked about, saved (its Save, Ctrl+S, the unsaved question's
    /// Save), discarded and focused again: one entry, so a page with an editor cannot miss its
    /// unsaved-changes handling.
    pub inline: Option<&'static InlineEdits>,
    /// Whether the page keeps its focused row across a reload of its rows (a server refresh).
    pub keeps_focus: bool,
    /// The content column at most ([`metrics::COLUMN`] on every page).
    pub column: f32,
    /// The rows and section headings that are Advanced: hidden while "Show advanced settings"
    /// is off (a heading with its whole section), and tagged while shown (a section on its
    /// heading, a row after its label). By setting key or section key, never by visible words.
    pub advanced: fn(&SettingRow) -> bool,
    /// Section icons by heading (its words before a " · " count) or section key. A heading not
    /// listed (an account, a connection, a search's heading) takes the page's own icon.
    pub icons: &'static [(&'static str, &'static str)],
    /// Choices always shown as a drop-down, and always as segments, measured as every choice.
    pub dropdowns: &'static [&'static str],
    pub segments: &'static [&'static str],
    /// Choices the page lays out itself (pictures, swatches): not measured.
    pub own_choices: &'static [&'static str],
    /// Below this column width every control's label stands above it (AI Assistant's compact
    /// form); `None` stacks a label only when it does not fit beside its control.
    pub stack_below: Option<f32>,
    /// The page's own arrangement of its rows, after the search and Advanced.
    pub prepare: fn(&mut Page, &mut Vec<SettingRow>),
    /// Buttons, pills and menus of an action row the page gives it.
    pub controls: fn(&Page, &SettingRow) -> Option<RowControls>,
    /// What the page sets on the form after the shared decoration.
    pub decorate: fn(&mut Page),
    /// What the page paints over the form (cards, previews, accents), around an open popup.
    pub draw: fn(&mut Page, &mut Painter, &Palette, &mut DrawCx),
}

/// A page's editor that opens in its rows ([`PageSpec::inline`]).
pub(super) struct InlineEdits {
    /// The page's place in the save run's list (Contacts 0, Folders 1, Calendar 2); the run
    /// takes them from its end (`save_next_draft` pops), so they are saved Calendar, Folders,
    /// Contacts.
    pub order: u8,
    /// The open editor holds a change its Save would write.
    pub dirty: fn(&Page) -> bool,
    /// An editor is open in the rows, changed or not (Ctrl+S then presses its Save).
    pub open: fn(&Page) -> bool,
    /// What its Save does, changed or not (also Ctrl+S, and the unsaved question's Save): an
    /// unchanged or empty one says why, as its button does.
    pub save: fn(&mut Page) -> Act,
    /// Closes it without its change (the unsaved question's Discard).
    pub discard: fn(&mut Page),
    /// Puts the keyboard back in its field (the unsaved question's Cancel).
    pub refocus: fn(&mut Page),
}

fn contacts_save(page: &mut Page) -> Act { page.contacts_view.editor_save().map_or(Act::None, |key| Act::Button(key.into())) }
fn contacts_discard(page: &mut Page) { page.contacts_view.discard_draft(); page.load(); }
fn folders_save(page: &mut Page) -> Act { page.folder_editor_save().map_or(Act::None, |key| Act::Button(key.into())) }
fn folders_discard(page: &mut Page) { page.discard_folder_draft(); page.load(); }

const CONTACTS_INLINE: InlineEdits = InlineEdits { order: 0, dirty: |p| p.contacts_view.draft_save().is_some(), open: |p| p.contacts_view.editing(),
    save: contacts_save, discard: contacts_discard, refocus: Page::refocus_contact_editor };
const FOLDERS_INLINE: InlineEdits = InlineEdits { order: 1, dirty: |p| p.folder_draft_save().is_some(), open: |p| p.folders_view.editor.is_some(),
    save: folders_save, discard: folders_discard, refocus: Page::refocus_folder_editor };
const CALENDAR_INLINE: InlineEdits = InlineEdits { order: 2, dirty: Page::calendar_draft_dirty, open: Page::calendar_editing,
    save: Page::calendar_save, discard: |p| { p.calendar_cancel_editor(); }, refocus: Page::refocus_calendar_editor };

fn none(_: &SettingRow) -> bool { false }
fn no_prepare(_: &mut Page, _: &mut Vec<SettingRow>) {}
fn no_controls(_: &Page, _: &SettingRow) -> Option<RowControls> { None }
fn no_decorate(_: &mut Page) {}
fn no_draw(_: &mut Page, _: &mut Painter, _: &Palette, _: &mut DrawCx) {}

const PLAIN: PageSpec = PageSpec {
    id: "",
    subtitle: "",
    icon: icons::GEAR,
    statement: None,
    inline: None,
    keeps_focus: false,
    column: metrics::COLUMN,
    advanced: none,
    icons: &[],
    dropdowns: &[],
    segments: &[],
    own_choices: &[],
    stack_below: None,
    prepare: no_prepare,
    controls: no_controls,
    decorate: no_decorate,
    draw: no_draw,
};

// ---- per-page steps ----

fn security_advanced(row: &SettingRow) -> bool { row.kind == "section" && row.label == security::OWN_CLIENT }
fn privacy_advanced(row: &SettingRow) -> bool { row.key == "showAvatarsInJunk" }
fn folders_advanced(row: &SettingRow) -> bool {
    (row.kind == "section" && row.key == folders::ROLES_SECTION)
        || row.key == folders::SCAN || row.key.starts_with(folders::ADOPT) || row.key == "folders.scan.status"
}
fn vacation_advanced(row: &SettingRow) -> bool { vacation::advanced_key(&row.key) }
fn contacts_advanced(row: &SettingRow) -> bool { row.key == contacts::CARDDAV }

fn security_prepare(_: &mut Page, rows: &mut Vec<SettingRow>) { security::prepare_rows(rows); }
fn backup_prepare(page: &mut Page, rows: &mut Vec<SettingRow>) { backup::prepare_rows(rows, !page.query.is_empty()); }
fn vacation_prepare(page: &mut Page, rows: &mut Vec<SettingRow>) {
    let searching = !page.query.is_empty();
    page.prepare_vacation(rows, searching);
}
fn calendar_prepare(page: &mut Page, rows: &mut Vec<SettingRow>) { page.calendar_rows(rows); }

fn security_controls(page: &Page, row: &SettingRow) -> Option<RowControls> { let _ = page; security::controls(row) }
fn contacts_controls(page: &Page, row: &SettingRow) -> Option<RowControls> { page.contacts_controls(row) }
fn folders_controls(page: &Page, row: &SettingRow) -> Option<RowControls> { page.folder_controls(row) }
fn calendar_controls(page: &Page, row: &SettingRow) -> Option<RowControls> { page.calendar_controls(row) }
fn composing_controls(_: &Page, row: &SettingRow) -> Option<RowControls> { composing::controls(row) }

fn security_decorate(page: &mut Page) { security::decorate(page); }
fn contacts_decorate(page: &mut Page) { contacts::decorate(page); }
fn calendar_decorate(page: &mut Page) { page.calendar_decorate(); }

fn account_draw(page: &mut Page, p: &mut Painter, pal: &Palette, cx: &mut DrawCx) {
    let body = cx.body;
    page.draw_clear_of_popup(p, body, |p, _| account::draw_rows(page, p, pal, body));
}
fn security_draw(page: &mut Page, p: &mut Painter, pal: &Palette, cx: &mut DrawCx) {
    page.draw_clear_of_popup(p, cx.body, |p, area| security::draw_details(page, p, pal, area));
}
fn folders_draw(page: &mut Page, p: &mut Painter, pal: &Palette, cx: &mut DrawCx) {
    let body = cx.body;
    page.draw_clear_of_popup_mut(p, body, |page, p, _| page.draw_folders(p, pal, body));
}
fn filters_draw(page: &mut Page, p: &mut Painter, pal: &Palette, cx: &mut DrawCx) {
    let body = cx.body;
    if cx.filter_editor { page.draw_clear_of_popup(p, body, |p, _| page.draw_filter_preview_link(p, pal)); }
    let (text, small) = (cx.m.text, cx.m.text_small);
    let anim = &mut *cx.anim;
    page.draw_clear_of_popup_mut(p, body, |page, p, _| page.draw_filters(p, pal, text, small, anim));
}
fn vacation_draw(page: &mut Page, p: &mut Painter, pal: &Palette, cx: &mut DrawCx) {
    let (body, m, caret) = (cx.body, cx.m, cx.caret);
    page.draw_clear_of_popup_mut(p, body, |page, p, _| page.vacation_draw(p, pal, body, m, caret));
}
fn calendar_draw(page: &mut Page, p: &mut Painter, pal: &Palette, cx: &mut DrawCx) {
    let glide = cx.anim.animates();
    let m = cx.m;
    page.draw_clear_of_popup_mut(p, cx.body, |page, p, _| page.draw_calendar(p, pal, m, glide));
}

// ---- section icons ----

const ACCOUNT_ICONS: &[(&str, &str)] = &[
    ("Signed-in accounts", icons::PEOPLE), (account::DETAILS, icons::USER), ("Account", icons::USER),
    (account::IDENTITIES, icons::MAIL), ("Email addresses", icons::MAIL), ("Your addresses", icons::MAIL),
    ("Edit address", icons::EDIT), ("Add address", icons::PLUS), (OTHER_ADDRESSES_SECTION, icons::PEOPLE),
    ("Sub-addressing", icons::TAG), ("Multiple accounts", icons::LAYERS), ("Lists in the sidebar", icons::SIDEBAR),
    (account::FOLDERS, icons::FOLDER), ("Standard folders", icons::FOLDER), ("Your folders", icons::FOLDER),
    ("Storage", glyph::DRIVE),
];
const SECURITY_ICONS: &[(&str, &str)] = &[
    ("Sign-in", icons::KEY), (security::OWN_CLIENT, icons::GEAR), ("Use your mail in other apps", icons::MONITOR),
    ("App passwords", icons::KEY), ("API keys", glyph::CODE), ("Masked addresses", icons::MAIL),
    ("Encryption at rest", icons::LOCK), ("Public keys", icons::KEY), ("Stalwart admin", icons::SHIELD),
];
const PRIVACY_ICONS: &[(&str, &str)] = &[
    ("Images & external content", icons::SHIELD), ("Read receipts", icons::MAIL), ("Sender pictures", icons::USER),
    ("Trusted senders", icons::PEOPLE),
];
const NOTIFICATIONS_ICONS: &[(&str, &str)] = &[
    ("Do not disturb", glyph::MOON), ("New mail", icons::MAIL), ("Calendar notifications", icons::CALENDAR),
    ("Sound", glyph::SPEAKER), ("On this computer", icons::MONITOR),
];
const GENERAL_ICONS: &[(&str, &str)] = &[("Dates & times", icons::CLOCK)];
const DESKTOP_ICONS: &[(&str, &str)] = &[("Starting and closing", icons::MONITOR), ("Mail links and files", glyph::LINK)];
const APPEARANCE_ICONS: &[(&str, &str)] = &[
    ("Light or dark", icons::PALETTE), ("Colour", icons::PALETTE), ("Text & motion", glyph::CASE),
    ("Layout", icons::LIST), ("Sidebar", icons::SIDEBAR), ("Shape", icons::SLIDERS),
];
const ACCESSIBILITY_ICONS: &[(&str, &str)] = &[
    ("Text and reading", glyph::CASE), ("Colour and contrast", icons::EYE), ("Motion", glyph::ANIMATION),
    ("Keyboard and focus", glyph::KEYBOARD), ("Pointer and touch", icons::SLIDERS), ("Mail", icons::MAIL),
    ("Timing and mistakes", icons::CLOCK), ("Alerts and distractions", icons::BELL), ("Reset", icons::RELOAD),
];
const MESSAGE_LIST_ICONS: &[(&str, &str)] = &[
    ("Display", icons::LIST), ("Quick actions", icons::LIGHTNING), ("Deleting & archiving", icons::ARCHIVE),
    (list_reading::RETENTION, icons::CLOCK), ("Loading & search", icons::SEARCH),
];
const READING_ICONS: &[(&str, &str)] = &[
    ("Opening messages", icons::MAIL), ("Message display", icons::EYE), ("Attachments", icons::CLIP),
    ("Downloads", icons::DOWNLOAD), (list_reading::ENGINE, glyph::CHIP),
];
const COMPOSING_ICONS: &[(&str, &str)] = &[
    (composing::TEMPLATES, icons::MAIL), ("Writing", icons::EDIT), ("Proofreading", glyph::CASE),
    ("Replying", glyph::UNDO), ("Signatures", icons::NOTE), ("Before sending", icons::CLOCK),
    ("Edit template", icons::EDIT), ("New template", icons::PLUS),
];
const FOLDERS_ICONS: &[(&str, &str)] = &[
    (folders::FOLDERS_HEADING, icons::FOLDER), (folders::TAGS_HEADING, icons::TAG), (folders::ROLES_SECTION, icons::INBOX),
];
const FILTERS_ICONS: &[(&str, &str)] = &[("Server rules", icons::FILTER), ("Script", glyph::CODE)];
const VACATION_ICONS: &[(&str, &str)] = &[
    ("Out of office", icons::REPLY), ("Message", icons::MAIL), ("Forward while away", icons::FWD),
    ("Template preview", icons::DOC),
];
const RECOVERY_ICONS: &[(&str, &str)] = &[(crate::server_settings::RECOVER_HEADING, icons::ARCHIVE)];
const CALENDAR_ICONS: &[(&str, &str)] = &[
    ("Your calendars", icons::CALENDAR), ("Views & hours", icons::CLOCK), ("Working days", icons::CALENDAR),
    ("Invitations, birthdays & tasks", icons::TASK),
];
const CONTACTS_ICONS: &[(&str, &str)] = &[
    ("Address books", icons::CONTACTS), ("Contact list", icons::LIST), ("Import & export", icons::DOWNLOAD),
    ("Contact categories", icons::TAG),
];
const FILES_ICONS: &[(&str, &str)] = &[("Display", icons::FOLDER_OPEN), ("Icons", icons::IMAGE), ("Behaviour", icons::SLIDERS)];
const AI_ICONS: &[(&str, &str)] = &[
    (ai::LIST_HEADING, icons::GEAR), ("Connections", icons::GEAR), ("Assistant", icons::SPARKLE), ("Memory", icons::CLOUD),
    ("Chat history", icons::CLOCK),
];
const BACKUP_ICONS: &[(&str, &str)] = &[
    ("Device sync", icons::CLOUD), ("Devices", icons::MONITOR), (backup::THIS_DEVICE_ONLY, icons::MONITOR),
    ("Backup", icons::DOWNLOAD), ("Mail files", icons::ARCHIVE),
];
const TROUBLESHOOTING_ICONS: &[(&str, &str)] = &[("Fix problems", icons::LIGHTNING)];
const ABOUT_ICONS: &[(&str, &str)] = &[("About", icons::INFO), ("Updates", icons::RELOAD)];

/// Every page's entry, in the list's order.
pub(super) const SPECS: &[PageSpec] = &[
    PageSpec { id: settings::page::ACCOUNT, keeps_focus: true, subtitle: "The accounts on this computer, and the details of each.", icon: icons::USER, advanced: account::advanced, icons: ACCOUNT_ICONS, draw: account_draw, ..PLAIN },
    PageSpec { id: settings::page::SECURITY, subtitle: "How you sign in, and the passwords and keys other apps use.", icon: icons::SHIELD, advanced: security_advanced, icons: SECURITY_ICONS,
        prepare: security_prepare, controls: security_controls, decorate: security_decorate, draw: security_draw, ..PLAIN },
    // the read-receipt answer is a drop-down, as the mockup draws it
    PageSpec { id: settings::page::PRIVACY, subtitle: "Control what messages can load and when mdmail sends receipts.", icon: icons::EYE_OFF, advanced: privacy_advanced, icons: PRIVACY_ICONS,
        dropdowns: &["readReceiptResponse"], ..PLAIN },
    PageSpec { id: settings::page::NOTIFICATIONS, subtitle: "Choose the mail and calendar alerts you receive.", icon: icons::BELL, icons: NOTIFICATIONS_ICONS, ..PLAIN },
    PageSpec { id: settings::page::GENERAL, subtitle: "Choose how dates and times are shown.", icon: icons::GEAR, icons: GENERAL_ICONS, ..PLAIN },
    PageSpec { id: settings::page::DESKTOP, subtitle: "Control how mdmail starts and handles links on this computer.", icon: icons::MONITOR, icons: DESKTOP_ICONS, ..PLAIN },
    // the mockups' Density is four segments wherever they fit; Theme is its pictures
    PageSpec { id: settings::page::APPEARANCE, subtitle: "Choose the theme, accent and layout of mdmail.", icon: icons::PALETTE, advanced: look_pages::advanced, icons: APPEARANCE_ICONS,
        segments: &["density"], own_choices: &["theme"], ..PLAIN },
    PageSpec { id: settings::page::ACCESSIBILITY, subtitle: "Set text, motion, keyboard and reading preferences.", icon: icons::EYE, advanced: look_pages::advanced, icons: ACCESSIBILITY_ICONS, ..PLAIN },
    PageSpec { id: settings::page::MESSAGE_LIST, subtitle: "Choose how messages appear, what actions are available and where searches start.", icon: icons::MAIL, advanced: list_reading::advanced, icons: MESSAGE_LIST_ICONS, ..PLAIN },
    PageSpec { id: settings::page::READING, subtitle: "Choose how messages open, display and save to files.", icon: icons::MAIL, advanced: list_reading::advanced, icons: READING_ICONS, ..PLAIN },
    // Composing's three short choices are drop-downs, as the mockup draws them
    PageSpec { id: settings::page::COMPOSING, subtitle: "Set up writing, replies and checks before sending.", icon: icons::EDIT, advanced: composing::advanced, icons: COMPOSING_ICONS,
        dropdowns: &composing::DROPDOWNS, controls: composing_controls, ..PLAIN },
    PageSpec { id: settings::page::FOLDERS, inline: Some(&FOLDERS_INLINE), subtitle: "Manage your folders, sidebar appearance, and the tags saved with your messages.", icon: icons::FOLDER, advanced: folders_advanced, icons: FOLDERS_ICONS,
        controls: folders_controls, draw: folders_draw, ..PLAIN },
    PageSpec { id: settings::page::FILTERS, keeps_focus: true, subtitle: "Rules the server runs on new mail, top to bottom. A filter that stops later filters ends the run for that message.", icon: icons::FILTER, icons: FILTERS_ICONS, draw: filters_draw, ..PLAIN },
    PageSpec { id: settings::page::VACATION, keeps_focus: true, subtitle: "Set an automatic reply and forward mail while you\u{2019}re away.", icon: icons::REPLY, advanced: vacation_advanced, icons: VACATION_ICONS,
        prepare: vacation_prepare, draw: vacation_draw, ..PLAIN },
    PageSpec { id: settings::page::RECOVERY, subtitle: "Restore items your mail server still has after permanent deletion.", icon: icons::DELETE, icons: RECOVERY_ICONS,
        statement: Some((icons::CLOUD, "Recoverable items live in your mail server\u{2019}s archive.")), ..PLAIN },
    // a calendar's colour is its swatches
    PageSpec { id: settings::page::CALENDAR, keeps_focus: true, inline: Some(&CALENDAR_INLINE), subtitle: "Views, working days, invitations, calendars and tasks.", icon: icons::CALENDAR, advanced: calendar::advanced, icons: CALENDAR_ICONS,
        own_choices: &[calendar::COLOR], prepare: calendar_prepare, controls: calendar_controls,
        decorate: calendar_decorate, draw: calendar_draw, ..PLAIN },
    PageSpec { id: settings::page::CONTACTS, inline: Some(&CONTACTS_INLINE), subtitle: "Address books, contact order, and vCard import and export.", icon: icons::CONTACTS, advanced: contacts_advanced, icons: CONTACTS_ICONS,
        controls: contacts_controls, decorate: contacts_decorate, ..PLAIN },
    PageSpec { id: settings::page::FILES, subtitle: "Set the default view for browsing your Files.", icon: icons::FOLDER_OPEN, icons: FILES_ICONS, ..PLAIN },
    // its tab strip and connection list take the mockup's wide column (`metrics::WIDE_COLUMN`);
    // its forms the one column
    PageSpec { id: settings::page::AI, subtitle: "When you ask, the assistant sends your request and relevant mail data to the selected service.", icon: icons::STAR, icons: AI_ICONS, stack_below: Some(480.0), ..PLAIN },
    // the sync account is a drop-down even with one address
    PageSpec { id: settings::page::BACKUP, subtitle: "Share settings between devices or save a copy yourself.", icon: icons::ARCHIVE, advanced: backup::advanced, icons: BACKUP_ICONS,
        dropdowns: &[crate::device_sync::ACCOUNT], prepare: backup_prepare, ..PLAIN },
    PageSpec { id: settings::page::TROUBLESHOOTING, subtitle: "Fix problems by refreshing or resetting what this computer keeps.", icon: icons::RELOAD, icons: TROUBLESHOOTING_ICONS,
        statement: Some((icons::MONITOR, "These actions work on this computer\u{2019}s cached data and settings.")), ..PLAIN },
    PageSpec { id: settings::page::ABOUT, subtitle: "Version and update settings for mdmail.", icon: icons::INFO, icons: ABOUT_ICONS,
        statement: Some((icons::MONITOR, "Kept on this computer.")), ..PLAIN },
];

/// Page `id`'s entry; an id that is no page (none is shown yet) takes the plain one.
pub(super) fn spec(id: &str) -> &'static PageSpec {
    SPECS.iter().find(|s| s.id == id).unwrap_or(&PLAIN)
}

impl PageSpec {
    /// The icon before section heading `row`'s title: by its key, else its words before a
    /// count, else the page's own.
    pub fn section_icon(&self, row: &SettingRow) -> &'static str {
        let words = row.label.split(" \u{b7} ").next().unwrap_or("").trim();
        self.icons.iter().find(|(name, _)| (!row.key.is_empty() && *name == row.key) || *name == words)
            .map_or(self.icon, |(_, icon)| icon)
    }

    /// Whether `rows[i]` shows the Advanced tag after its label: an Advanced row outside an
    /// Advanced section (that section's heading has the tag).
    pub fn tags_row(&self, rows: &[SettingRow], i: usize) -> bool {
        let Some(row) = rows.get(i) else { return false };
        if row.kind == "section" || !(self.advanced)(row) { return false; }
        !rows[..i].iter().rev().find(|r| r.kind == "section").is_some_and(|section| (self.advanced)(section))
    }

    /// Takes the Advanced rows out (Show advanced settings off): each such row, and a section
    /// whose heading is Advanced with all its rows.
    pub fn hide_advanced(&self, rows: &mut Vec<SettingRow>) {
        let mut in_advanced = false;
        rows.retain(|row| {
            if row.kind == "section" { in_advanced = (self.advanced)(row); }
            !in_advanced && !(self.advanced)(row)
        });
    }
}

/// Paints the Advanced tag at `x`, centred on `cy`, on `base` (the card's fill or the page's);
/// its width.
pub(super) fn paint_advanced_tag(p: &mut Painter, pal: &Palette, x: f32, cy: f32, base: mdshared_ui::gfx::Rgb) -> f32 {
    let w = advanced_tag_width(p);
    let tag = Rect::new(x, cy - metrics::TAG_H / 2.0, w, metrics::TAG_H);
    p.rbox(tag, metrics::TAG_RADIUS, tag_fill(pal, base));
    p.text(Face::Semibold, metrics::TAG_TEXT, tag.x + metrics::TAG_PAD_X, cy, ADVANCED, pal.accent, w - 2.0 * metrics::TAG_PAD_X + 1.0);
    w
}

/// The Advanced tag's fill on `base` (the card's fill in a row, the page's on a heading).
pub(super) fn tag_fill(pal: &Palette, base: mdshared_ui::gfx::Rgb) -> mdshared_ui::gfx::Rgb {
    mdshared_ui::gfx::mix(base, pal.accent, metrics::TAG_TINT)
}

/// The tag's word.
pub(super) const ADVANCED: &str = "Advanced";

/// The Advanced tag's width.
pub(super) fn advanced_tag_width(p: &mut Painter) -> f32 {
    p.measure(Face::Semibold, metrics::TAG_TEXT, ADVANCED).ceil() + 2.0 * metrics::TAG_PAD_X
}

/// How a heading's title lays out in a heading `w` wide: the height of its lines (at least the
/// heading line) and the width they wrap in. The title and its Advanced tag stay on one line
/// while they fit; else the title wraps on more lines beside the tag's room, the tag after its
/// first line: never cut short, the tag never dropped.
pub(super) fn heading_layout(p: &mut Painter, title: &str, w: f32, advanced: bool) -> (f32, f32) {
    let tag = if advanced { advanced_tag_width(p) + metrics::TAG_GAP } else { 0.0 };
    let room = (w - TITLE_INSET).max(1.0);
    let title_w = p.measure(Face::Semibold, metrics::HEADING_TITLE, title).ceil();
    if title_w + tag <= room { return (metrics::HEADING_LINE, room); }
    let wrap_w = (room - tag).max(1.0);
    let line = p.paragraph_height(Face::Semibold, metrics::HEADING_TITLE, f32::INFINITY, title);
    let h = p.paragraph_height_wrapped(Face::Semibold, metrics::HEADING_TITLE, wrap_w, title, mdshared_ui::gfx::Wrap::Anywhere);
    (metrics::HEADING_LINE + (h - line).max(0.0), wrap_w)
}

/// Paints a section heading at `rect` (its top-left and width): the icon, the title (wrapped
/// as [`heading_layout`] measures it) and, for an Advanced section, the tag; the description
/// under it is left as it is. The one heading painter of every page.
pub(super) fn paint_heading(p: &mut Painter, pal: &Palette, rect: Rect, icon: &str, title: &str, ink: mdshared_ui::gfx::Rgb, advanced: bool) {
    let cy = rect.y + metrics::HEADING_LINE / 2.0;
    let (h, wrap_w) = heading_layout(p, title, rect.w, advanced);
    p.fill(Rect::new(rect.x, rect.y, rect.w, h), pal.page);
    p.icon(icon, metrics::HEADING_ICON, rect.x + metrics::HEADING_ICON / 2.0, cy, pal.muted);
    let x = rect.x + TITLE_INSET;
    let title_w = p.measure(Face::Semibold, metrics::HEADING_TITLE, title).ceil();
    if h > metrics::HEADING_LINE {
        let line = p.paragraph_height(Face::Semibold, metrics::HEADING_TITLE, f32::INFINITY, title);
        p.paragraph_wrapped(Face::Semibold, metrics::HEADING_TITLE, x, cy - line / 2.0, wrap_w, title, ink, mdshared_ui::gfx::Wrap::Anywhere);
    } else {
        p.text(Face::Semibold, metrics::HEADING_TITLE, x, cy, title, ink, (rect.right() - x).max(0.0));
    }
    if advanced { paint_advanced_tag(p, pal, x + title_w.min(wrap_w) + metrics::TAG_GAP, cy, pal.page); }
}

/// A section heading's width for its title: the filter editor's heading keeps room for its ×.
pub(super) fn heading_width(row: &SettingRow, w: f32) -> f32 {
    if editor_heading(&row.key) { (w - CLOSE_ROOM).max(1.0) } else { w }
}

/// Whether `key` is the heading of a dedicated editor (a filter's, a template's): the page
/// is then only that editor, in its panel, with a × at the heading.
pub(super) fn editor_heading(key: &str) -> bool {
    editor_page(key).is_some()
}

/// The page whose dedicated editor has heading `key`.
pub(super) fn editor_page(key: &str) -> Option<&'static str> {
    match key {
        "server.rule.heading" => Some(settings::page::FILTERS),
        composing::EDITOR_HEADING => Some(settings::page::COMPOSING),
        _ => None,
    }
}

/// The room the filter editor's × takes at its heading's right (`draw_filters`).
pub(super) const CLOSE_ROOM: f32 = 36.0;

/// Where a heading's title starts after its icon.
pub(super) const TITLE_INSET: f32 = metrics::HEADING_ICON + metrics::HEADING_GAP;

impl Page {
    /// This page's entry.
    pub(super) fn spec(&self) -> &'static PageSpec { spec(self.tab_id()) }

    /// Every section heading on the page, painted again over the form's with its icon (and its
    /// Advanced tag), in `area` (all the body, or a part an open popup leaves uncovered).
    pub(super) fn draw_section_headings(&self, p: &mut Painter, pal: &Palette, area: Rect) {
        let spec = self.spec();
        let clip = p.clip(area);
        for (i, row) in self.rows.iter().enumerate().filter(|(_, r)| r.kind == "section") {
            let Some(rect) = self.row_rect_of(i) else { continue };
            // culled by the heading's whole height (a wrapped title's lines too)
            let (h, _) = heading_layout(p, &row.label, heading_width(row, rect.w), (spec.advanced)(row));
            if rect.y + h <= area.y || rect.y >= area.bottom() { continue; }
            let rect = Rect::new(rect.x, rect.y, heading_width(row, rect.w), rect.h);
            paint_heading(p, pal, rect, spec.section_icon(row), &row.label, pal.text, (spec.advanced)(row));
        }
        p.restore(clip);
    }

    /// The Advanced tags after the labels of the page's Advanced rows, in `area`.
    pub(super) fn draw_row_tags(&self, p: &mut Painter, pal: &Palette, area: Rect) {
        let spec = self.spec();
        let clip = p.clip(area);
        for i in (0..self.rows.len()).filter(|&i| spec.tags_row(&self.rows, i)) {
            let Some(rect) = self.row_rect_of(i) else { continue };
            let above = self.wrapped_for_row(&self.rows[i]).map_or(0, |l| l.label_rows);
            let top = i.checked_sub(above).and_then(|at| self.row_rect_of(at)).unwrap_or(rect);
            if rect.bottom() <= area.y || top.y >= area.bottom() { continue; }
            self.draw_advanced_tag(p, pal, i);
        }
        p.restore(clip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every page in the list has exactly one entry, and every entry is a page: a page added
    /// to `settings::PAGES` without one fails here.
    #[test]
    fn every_settings_page_has_exactly_one_registry_entry() {
        let pages: Vec<&str> = settings::PAGES.iter().map(|p| p.id).collect();
        for id in &pages {
            assert_eq!(SPECS.iter().filter(|s| s.id == *id).count(), 1, "page {id:?} needs one registry entry");
        }
        for s in SPECS {
            assert!(pages.contains(&s.id), "registry entry {:?} is not a Settings page", s.id);
        }
        assert_eq!(SPECS.len(), pages.len());
        // in the list's order, so a reader finds a page where the list has it
        assert_eq!(SPECS.iter().map(|s| s.id).collect::<Vec<_>>(), pages);
        // an old id is an alias of a page, never a page of its own
        for page in settings::PAGES.iter() {
            for alias in page.aliases {
                assert!(SPECS.iter().all(|s| s.id != *alias), "alias {alias:?} has an entry");
            }
        }
    }

    /// One column for every page; the measurements are the round 3 mockup's.
    #[test]
    fn every_page_takes_the_one_column() {
        for s in SPECS {
            assert_eq!(s.column, metrics::COLUMN, "{}", s.id);
        }
        assert_eq!(metrics::COLUMN, 796.0 - 2.0 * 26.0);
    }
}

#[cfg(test)]
mod inline_order_tests {
    use crate::settings::page::{CALENDAR, CONTACTS, FOLDERS};

    /// Round 4 review: the pages that edit in place keep their saving order, whatever their
    /// order in the registry: a save run with a draft on each saves them Calendar, Folders,
    /// Contacts (its list is Contacts, Folders, Calendar, and `save_next_draft` pops).
    #[test]
    fn inline_pages_keep_their_saving_order() {
        let _scope = crate::settings::CacheScope::new();
        assert_eq!(super::super::inline_pages().collect::<Vec<_>>(), [CONTACTS, FOLDERS, CALENDAR]);
        let mut page = super::super::tests::white_boxes_fixture_page(crate::settings::page::GENERAL);
        page.save_run = Some(super::super::SaveRun { back: page.tab_id().to_string(), query: String::new(), ready: true,
            queue: vec![], forms: vec![], inline: super::super::inline_pages().collect(), search_return: None });
        let mut saved = Vec::new();
        for _ in 0..3 {
            assert!(page.save_next_draft().is_some(), "a page saved");
            saved.push(page.tab_id().to_string());
        }
        assert_eq!(saved, [CALENDAR, FOLDERS, CONTACTS]);
    }
}
