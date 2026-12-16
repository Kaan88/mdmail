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
                // Keep the heading's action first in its group and in the Tab order.
                if let Some(at) = visible.iter().rposition(|r: &SettingRow| r.label == "Signed-in accounts") {
                    row.label = "Signed-in accounts".into();
                    row.desc.clone_from(&visible[at].desc);
                    visible[at] = row;
                } else { visible.push(row); }
                continue;
            }
            if !unified && !searching && (row.key.starts_with("all-mail:")
                || matches!(row.key.as_str(), "unifiedCrossAccount" | "tintListRowsByAccount" | FOLDER_ACCOUNT
                    | crate::unified::UNREAD_PREF | crate::unified::STARRED_PREF)
                || matches!(row.label.as_str(), "Lists in the sidebar" | FOLDERS | "Standard folders" | "Your folders")) { continue; }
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
                if visible.get(i + 1).is_some_and(|r| r.key == "settings.account") {
                    // The chooser row draws the heading too, so it only needs one row.
                    visible.remove(i);
                    visible[i].label = email.into();
                    visible[i].desc = "Settings of the selected account.".into();
                    visible[i].text = email.into();
                } else {
                    visible[i].label = email.into();
                }
            }
        }
        *rows = visible;
    }
}

pub(super) fn hide_advanced(rows: &mut Vec<SettingRow>) {
    rows.retain(|row| !advanced(row) && !row.key.starts_with("other-address."));
}

pub(super) fn advanced(row: &SettingRow) -> bool {
    matches!(row.label.as_str(), "Mail server" | "Username" | "Account type")
        || matches!(row.key.as_str(), "subAddressDelimiter" | "hideAccountSwitcher" | "accounts.remove-old" | super::OTHER_ADDRESSES_SECTION)
}

pub(super) fn card_action(row: &SettingRow, press: Option<ControlPress>) -> Act {
    match press {
        Some(ControlPress { slot: Slot::More, item: Some(0), .. }) => Act::Button(row.key.clone()),
        Some(ControlPress { slot: Slot::Button, .. }) => row.options.get(1).cloned().map_or(Act::None, Act::Button),
        _ => Act::None,
    }
}

pub(super) fn card_controls(row: &SettingRow) -> RowControls {
    let mut controls = RowControls::new().more_items_full([Item::new((), row.text.clone()).danger()]);
    if let Some(button) = row.options.first() { controls = controls.button(button.clone()); }
    controls
}

pub(super) fn draw_rows(page: &Page, p: &mut Painter, pal: &Palette, body: Rect) {
    let clip = p.clip(body);
    let column = page.form.column_rect();
    for (i, row) in page.rows.iter().enumerate() {
        let Some(rect) = page.row_rect_of(i).filter(|r| r.bottom() > body.y && r.y < body.bottom()) else { continue; };
        if row.kind != "section" {
            for x in [column.x, column.right() - 9.0] {
                p.fill(Rect::new(x, rect.y - 1.0, 9.0, rect.h + 2.0), pal.page);
            }
        }
        if row.kind == "account-card" {
            let frame = Rect::new(column.x, rect.y + 1.0, column.w, (rect.h - 3.0).max(0.0));
            for y in [frame.y, frame.bottom() - 8.0] {
                let edge = p.clip(Rect::new(frame.x, y, frame.w, 8.0));
                p.frame(frame, 7.0, pal.page, pal.line);
                p.restore(edge);
            }
            for x in [frame.x, frame.right() - 1.0] {
                p.fill(Rect::new(x, frame.y + 8.0, 1.0, (frame.h - 16.0).max(0.0)), pal.line);
            }
            p.fill(Rect::new(column.x, rect.y - 1.0, column.w, 2.0), pal.page);
            // The form also frames the whole group. Clear its trailing rule below this card.
            p.fill(Rect::new(column.x, rect.bottom() - 1.0, column.w, 2.0), pal.page);
            // The form's control span starts at whichever action is actually present.
            let right = page.form_index(i).map(|f| page.form.control_rect(f).x).unwrap_or(rect.right());
            let left = Rect::new(rect.x + 6.0, rect.y + 5.0, (right - rect.x - 14.0).max(0.0), (rect.h - 11.0).max(0.0));
            p.fill(left, pal.page);
            let avatar = Rect::new(left.x + 11.0, rect.cy() - 14.0, 28.0, 28.0);
            let tint = if row.on { pal.accent } else { pal.muted };
            p.rbox(avatar, 14.0, mdshared_ui::gfx::mix(pal.page, tint, 0.18));
            let letters = crate::ui::contacts_page::initials_of(&row.label);
            let w = p.measure(Face::Semibold, 11.0, &letters);
            p.text(Face::Semibold, 11.0, avatar.cx() - w / 2.0, avatar.cy(), &letters, tint, avatar.w);
            let x = avatar.right() + 10.0;
            let w = (left.right() - x).max(0.0);
            p.text(Face::Semibold, 14.0, x, rect.cy() - 8.0, &row.label, pal.text, w);
            p.text(Face::Ui, 12.0, x, rect.cy() + 9.0, &row.desc, pal.muted, w);
        } else if row.key == "accounts.add" && page.query.is_empty()
            || row.key == "settings.account" && row.desc == "Settings of the selected account." && page.query.is_empty() {
            let right = page.form_index(i).map(|f| page.form.control_rect(f).x).unwrap_or(rect.right());
            let left = Rect::new(column.x, rect.y - 1.0, (right - column.x - 8.0).max(0.0), rect.h + 1.0);
            p.fill(left, pal.page);
            p.fill(Rect::new(column.x, rect.y - 1.0, column.w, 5.0), pal.page);
            p.text(Face::Semibold, 16.0, left.x, rect.cy() - 8.0, &row.label, pal.text, left.w);
            let desc = page.section_desc(row);
            p.text(Face::Ui, 12.0, left.x, rect.cy() + 9.0, &desc, pal.muted, left.w);
        } else if row.key == ADDRESSES && row.text == "Edit addresses…" {
            if let Some(control) = page.control_rect_of(i, None) {
                let look = button::Look { focused: page.kb && page.form.focus_id() == Some(page.control_id(i)), ..Default::default() };
                button::draw(p, pal, control, &row.text, button::Kind::Primary, look);
            }
        } else if advanced(row) {
            let section = row.kind == "section";
            let label = if section { p.measure(Face::Semibold, 14.0, &row.label) } else { p.measure(Face::Ui, 13.0, &row.label) };
            let x = rect.x + if section { 0.0 } else { 14.0 } + label + 8.0;
            let y = if section { rect.y + 1.5 }
                else { rect.cy() - if row.desc.is_empty() && !page.scope_notes.contains_key(&row.key) { 8.0 } else { 16.0 } };
            if x + 59.0 < if section { rect.right() } else { rect.cx() } {
                p.rbox(Rect::new(x, y, 59.0, 16.0), 4.0, pal.on);
                p.text(Face::Semibold, 10.0, x + 6.0, y + 8.0, "Advanced", pal.accent, 49.0);
            }
        }
    }
    p.restore(clip);
}
