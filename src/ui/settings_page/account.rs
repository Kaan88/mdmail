//! Account page presentation. The underlying account and identity actions still run in Shell.

use super::*;

pub(super) const ADDRESSES: &str = "account.addresses";
pub(super) const SEARCH_FOLDERS: &str = "all-mail:find";
pub(super) const FOLDER_ACCOUNT: &str = "account.folder-owner";
pub(super) const ALL_MAIL_VIEW: &str = "all-mail:all:";
pub(super) const FOLDERS: &str = "Folders in the unified lists";
pub(super) const DETAILS: &str = "account.details";
pub(super) const IDENTITIES: &str = "account.identities";
pub(super) const COLUMN: f32 = 720.0;

#[derive(Default)]
pub(super) struct View {
    addresses: bool,
    folder_query: String,
    pub reveal_name: bool,
    pub reveal_addresses: bool,
}

impl View {
    pub fn set_addresses(&mut self, open: bool) {
        self.addresses = open;
    }

    pub fn filter(&mut self, query: &str) {
        self.folder_query = query.to_string();
    }

    pub fn folder_query(&self) -> &str { &self.folder_query }

    pub fn show_addresses(&mut self) {
        self.addresses = true;
    }

    pub fn rows(&self, rows: &mut Vec<SettingRow>, query: &str, email: &str, accounts_only: bool) {
        let searching = !query.is_empty();
        let mut identities = false;
        let mut show_identities = self.addresses || rows.iter().any(|r| r.key.starts_with("server.ident.f.")
            || matches!(r.label.as_str(), "Saving…" | "Deleting…"));
        if searching && !catalog::page_hit(settings::page::ACCOUNT, "Account", query) {
            show_identities |= catalog::sections(settings::page::ACCOUNT, query).any(|s| s == "Your addresses")
                || rows.iter().any(|r| r.key.starts_with("server.ident.") && catalog::row_hit(r, query));
        }
        let mut visible = Vec::new();
        let mut summary_at = None;
        let mut emails = Vec::new();
        let mut has_identity_manager = false;
        let mut started_signed_in = false;
        let unified = rows.iter().any(|r| r.key == "enableUnifiedMailbox" && r.on);
        let folder_query = self.folder_query.to_lowercase();
        let storage = rows.iter().find(|r| r.kind == "meter" && r.label == "Storage usage").map(|r| r.desc.clone());
        for mut row in rows.drain(..) {
            if row.kind == "section" {
                match row.label.as_str() {
                    "Signed-in accounts" => {
                        row.desc = if accounts_only { "Saved sign-ins on this device." }
                            else { "Mail, calendars and contacts of each appear together in the sidebar." }.into();
                        started_signed_in = true;
                    }
                    "Account" => {
                        row.key = DETAILS.into();
                        row.desc = "Settings of the selected account.".into();
                        started_signed_in = false;
                    }
                    "Your addresses" => {
                        if summary_at.is_none() {
                            row.key = IDENTITIES.into();
                            row.desc = if row.desc.starts_with("Sign in") { row.desc }
                                else { "The addresses you send from, each with its own name and signature.".into() };
                            if !searching { row.label = "Email addresses".into(); }
                            summary_at = Some(visible.len() + 1);
                        } else { continue; }
                        identities = true;
                    }
                    "Edit address" | "Add address" => {}
                    "Sub-addressing" => { identities = false; if !searching { continue; } }
                    "Multiple accounts" => {
                        row.desc = "How your signed-in accounts appear together.".into();
                        started_signed_in = false;
                        identities = false;
                    }
                    _ => { identities = false; started_signed_in = false; }
                }
            }
            if row.key == "accounts.add" && started_signed_in && !searching {
                visible.push(row);
                continue;
            }
            if !unified && !searching && (row.key.starts_with("all-mail:")
                || matches!(row.key.as_str(), "unifiedCrossAccount" | "tintListRowsByAccount" | FOLDER_ACCOUNT
                    | crate::unified::UNREAD_PREF | crate::unified::STARRED_PREF)
                || (row.kind == "section" && matches!(row.label.as_str(), "Lists in the sidebar" | FOLDERS | "Standard folders" | "Your folders"))) { continue; }
            if row.key == "enableUnifiedMailbox" && !searching {
                row.desc = "Show All inboxes and other combined lists in the sidebar.".into();
            }
            if row.kind == "account-card" && row.on {
                if let Some(usage) = &storage { row.desc.push_str(&format!(" · {usage}")); }
            }
            if row.kind == "identity" {
                has_identity_manager = true;
                if let Some(address) = row.desc.split(" · ").next().filter(|s| !s.is_empty()) {
                    if !emails.iter().any(|saved: &String| saved.eq_ignore_ascii_case(address)) {
                        emails.push(address.to_string());
                    }
                }
            }
            has_identity_manager |= row.key == "server.ident.new";
            if identities && !show_identities && (row.key.starts_with("server.ident.") || row.label == "No addresses yet") {
                continue;
            }
            if row.key.starts_with("all-mail:folder:") && !searching
                && !row.label.to_lowercase().contains(&folder_query) { continue; }
            if row.kind == "value" && row.text.is_empty() && !row.desc.is_empty() {
                // A plain toolkit note draws only its label. Keep server errors, the plain-text
                // signature preview and the other identity feedback visible as read-only values.
                row.text = std::mem::take(&mut row.desc);
            }
            if row.key == "subAddressDelimiter" && !searching { row.label = "Character before an address tag".into(); }
            visible.push(row);
        }
        if let Some(at) = summary_at.filter(|_| has_identity_manager) {
            let mut summary = emails.iter().take(2).cloned().collect::<Vec<_>>().join(", ");
            if emails.len() > 2 { summary.push_str(&format!(" and {} more", emails.len() - 2)); }
            if emails.is_empty() { summary = "No addresses yet".into(); }
            visible.insert(at, row_of("button", ADDRESSES.into(), "Your addresses", &summary,
                if show_identities && !searching { "Hide addresses" } else { "Edit addresses…" }));
        }
        if !searching {
            if let Some(i) = visible.iter().position(|r| r.key == DETAILS).filter(|_| !email.is_empty()) {
                visible[i].label = email.into();
            }
        }
        *rows = visible;
    }
}

pub(super) fn hide_advanced(rows: &mut Vec<SettingRow>) {
    rows.retain(|row| !advanced(row) && !row.key.starts_with("other-address."));
}

pub(super) fn advanced(row: &SettingRow) -> bool {
    use crate::settings::account_detail::{KIND, SERVER, USERNAME};
    // by key only: an address or a saved account may be named "Mail server"
    matches!(row.key.as_str(), USERNAME | KIND | SERVER | "subAddressDelimiter" | "hideAccountSwitcher" | "accounts.remove-old" | super::OTHER_ADDRESSES_SECTION)
}

pub(super) fn card_action(row: &SettingRow, press: Option<ControlPress>) -> Act {
    match press {
        Some(ControlPress { slot: Slot::More, item: Some(0), .. }) if !row.text.is_empty() => Act::Button(row.key.clone()),
        Some(ControlPress { slot: Slot::Button, .. }) => row.options.get(1).cloned().map_or(Act::None, Act::Button),
        _ => Act::None,
    }
}

/// An account card's "⋯" menu: Sign out or Remove (none on the shown account's card when its
/// Sign out is the page's own row).
pub(super) fn card_items(row: &SettingRow) -> Vec<MarkedItem<()>> {
    if row.text.is_empty() { return vec![]; }
    vec![Item::new((), row.text.clone()).danger()]
}

/// A card with no menu and no button: nothing to press, so the form shows it read-only.
pub(super) fn card_is_static(row: &SettingRow) -> bool {
    row.kind == "account-card" && card_items(row).is_empty() && row.options.first().is_none_or(|b| b.is_empty())
}

/// Where a card's name and caption start (after the avatar) and how wide they may be (to the
/// card's controls, or to its padding when it has none).
pub(super) fn caption_span(page: &Page, row: &SettingRow, fi: usize, rect: Rect) -> (f32, f32) {
    let control = page.form.control_rect(fi);
    let right = if control.w > 0.0 && !card_is_static(row) { control.x - 8.0 } else { rect.right() - 14.0 };
    let x = rect.x + 14.0 + 28.0 + 10.0;
    (x, (right - x - 4.0).max(0.0))
}

/// A card's name (an address wraps anywhere) and caption (by words, and inside a word too wide
/// for `w`, such as a long address) in `w`: their lines, and how much taller than the card's two
/// lines they are (0 when both fit on one line).
pub(super) fn card_text(p: &mut Painter, row: &SettingRow, w: f32) -> (f32, f32, f32, f32) {
    let wrap = mdshared_ui::gfx::Wrap::Anywhere;
    let name_line = p.paragraph_height(Face::Semibold, 14.0, f32::INFINITY, &row.label);
    let name = if p.measure(Face::Semibold, 14.0, &row.label).ceil() <= w { name_line }
        else { p.paragraph_height_wrapped(Face::Semibold, 14.0, w.max(1.0), &row.label, wrap) };
    let caption_line = p.paragraph_height(Face::Ui, 12.0, f32::INFINITY, &row.desc);
    let caption = if row.desc.is_empty() || p.measure(Face::Ui, 12.0, &row.desc).ceil() <= w { caption_line }
        else { p.paragraph_height_wrapped(Face::Ui, 12.0, w.max(1.0), &row.desc, wrap) };
    (name_line, name, caption_line, caption)
}

pub(super) fn card_text_extra(p: &mut Painter, row: &SettingRow, w: f32) -> f32 {
    let (name_line, name, caption_line, caption) = card_text(p, row, w);
    (name - name_line) + (caption - caption_line)
}

pub(super) fn card_controls(row: &SettingRow) -> RowControls {
    // the shown account's Sign out is its own row on the page (once): its card has no menu
    let items = card_items(row);
    let mut controls = RowControls::new();
    if !items.is_empty() { controls = controls.more_items_full(items); }
    if let Some(button) = row.options.first() { controls = controls.button(button.clone()); }
    controls
}

pub(super) fn draw_rows(page: &Page, p: &mut Painter, pal: &Palette, body: Rect) {
    let clip = p.clip(body);
    let fill = card_fill(pal);
    for (i, row) in page.rows.iter().enumerate() {
        let Some(rect) = page.row_rect_of(i) else { continue };
        // a card's caption wrapped under its name takes the rows after it (`wrap_boxed_help`):
        // the card is drawn while any of them shows, clipped to the body
        let extra = if row.kind == "account-card" { page.wrapped_for_row(row).map_or(0, |l| l.help_rows) } else { 0 };
        let last = if extra > 0 { page.row_rect_of(i + extra).unwrap_or(rect) } else { rect };
        if last.bottom() <= body.y || rect.y >= body.bottom() { continue; }
        if row.kind == "account-card" {
            // The form's control span starts at whichever action is actually present; a card
            // with none gives the whole row to its name and caption.
            let Some(fi) = page.form_index(i) else { continue };
            let (x, w) = caption_span(page, row, fi, rect);
            let right = x + w + 4.0;
            let left = Rect::new(rect.x + 2.0, rect.y + 4.0, (right - rect.x - 2.0).max(0.0), (rect.h - 8.0).max(0.0));
            p.fill(left, fill);
            if extra > 0 { p.fill(Rect::new(rect.x + 1.0, rect.bottom() - 1.0, (rect.w - 2.0).max(0.0), (last.bottom() - rect.bottom() - 3.0).max(0.0)), fill); }
            let avatar = Rect::new(rect.x + 14.0, rect.cy() - 14.0, 28.0, 28.0);
            let tint = if row.on { pal.accent } else { pal.muted };
            p.rbox(avatar, 14.0, mdshared_ui::gfx::mix(fill, tint, 0.18));
            let letters = crate::ui::contacts_page::initials_of(&row.label);
            let letters_w = p.measure(Face::Semibold, 11.0, &letters);
            p.text(Face::Semibold, 11.0, avatar.cx() - letters_w / 2.0, avatar.cy(), &letters, tint, avatar.w);
            if extra > 0 {
                // the name and the caption wrap as `card_text` measured them
                let (name_line, name, caption_line, _) = card_text(p, row, w);
                p.paragraph_wrapped(Face::Semibold, 14.0, x, rect.cy() - 8.0 - name_line / 2.0, w, &row.label, pal.text, mdshared_ui::gfx::Wrap::Anywhere);
                p.paragraph_wrapped(Face::Ui, 12.0, x, rect.cy() + 9.0 - caption_line / 2.0 + (name - name_line), w, &row.desc, pal.muted, mdshared_ui::gfx::Wrap::Anywhere);
            } else {
                p.text(Face::Semibold, 14.0, x, rect.cy() - 8.0, &row.label, pal.text, w);
                p.text(Face::Ui, 12.0, x, rect.cy() + 9.0, &row.desc, pal.muted, w);
            }
        } else if row.key == ADDRESSES && row.text == "Edit addresses…" {
            if let Some(control) = page.control_rect_of(i, None) {
                let look = button::Look { focused: page.kb && page.form.focus_id() == Some(page.control_id(i)), ..Default::default() };
                button::draw(p, pal, control, &row.text, button::Kind::Primary, look);
            }
        } else if page.shows_advanced_tag(row) {
            page.draw_advanced_tag(p, pal, i);
        } else if advanced(row) {
            let section = row.kind == "section";
            let label = if section { p.measure(Face::Semibold, 14.0, &row.label) } else { p.measure(Face::Ui, 13.5, &row.label) };
            let x = rect.x + if section { 0.0 } else { 14.0 } + label + 8.0;
            let has_inline_help = !page.is_wrapped_help(row)
                && (!row.desc.is_empty() || page.scope_notes.contains_key(&row.key));
            let y = if section { rect.y + 1.5 }
                else { rect.cy() - if !has_inline_help { 8.0 } else { 15.5 } };
            let pw = p.measure(Face::Semibold, 10.0, "Advanced").ceil() + 12.0;
            let limit = if section {
                rect.right()
            } else if let Some(control) = page.control_rect_of(i, None) {
                control.x - 8.0
            } else {
                let value_width = p.measure(Face::Ui, 13.0, &row.text).ceil().min((rect.w - 80.0).max(0.0));
                rect.right() - 14.0 - value_width - 8.0
            };
            if x + pw <= limit {
                p.rbox(Rect::new(x, y, pw, 16.0), 4.0, pal.on);
                p.text(Face::Semibold, 10.0, x + 6.0, y + 8.0, "Advanced", pal.accent, pw - 12.0);
            }
        }
    }
    p.restore(clip);
}
