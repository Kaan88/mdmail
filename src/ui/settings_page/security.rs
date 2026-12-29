//! Presentation for the Password & sign-in form. The toolkit still owns controls and focus.

use super::{card_fill, catalog, matching_rows, Form, Page, RowControls, Slot};
use crate::ui::{icons, tokens};
use crate::ui_types::SettingRow;
use mdshared_ui::controls::button;
use mdshared_ui::gfx::{mix, Face, Painter, Rect, Rgb};
use mdshared_ui::theme::Palette;

/// The Advanced section: your own sign-in client (hidden with its rows while Show advanced
/// settings is off: `registry`).
pub(super) const OWN_CLIENT: &str = "Your own sign-in client";

pub(super) fn search_rows(rows: Vec<SettingRow>, q: &str, sections: &[&str]) -> Vec<SettingRow> {
    if catalog::search_words(q) == ["sign", "in", "again"]
        && rows.iter().any(|row| row.key == "server.sec.client.again")
    {
        return rows.into_iter().filter(|row| row.label == "Sign-in" || row.key == "server.sec.client.again").collect();
    }
    matching_rows(rows, q, sections, false)
}

pub(super) fn search_target(rows: &[SettingRow], q: &str) -> Option<usize> {
    let key = match catalog::search_words(q).iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["client", "id"] => "server.sec.client.id",
        ["client", "secret"] => "server.sec.client.secret",
        ["your", "own", "sign", "in", "client"] => "server.sec.client.id",
        ["sign", "in"] | ["sign", "in", "again"] | ["how", "you", "sign", "in"] => "server.sec.client.again",
        ["smime"] | ["s", "mime"] => "server.sec.smime.status",
        _ => return None,
    };
    rows.iter().position(|row| row.key == key)
}

pub(super) fn prepare_rows(rows: &mut [SettingRow]) {
    // Give each section's creation row a clear label inside its white section box,
    // while keeping the section heading and description above the box.
    for row in rows.iter_mut() {
        if !row.label.is_empty() { continue; }
        row.label = match row.key.as_str() {
            "server.sec.app.new" => "Create an app password".into(),
            "server.sec.key.new" => "Create an API key".into(),
            "server.masked.new" => "Create a masked address".into(),
            _ => continue,
        };
    }
}

pub(super) fn controls(row: &SettingRow) -> Option<RowControls> {
    if row.key.starts_with("server.masked.open:") {
        return Some(RowControls::new().pill("Copy").pill_pressable(true).button(&row.text));
    }
    None
}

pub(super) fn secondary_action(key: &str) -> Option<String> {
    key.strip_prefix("server.masked.open:").map(|id| format!("server.masked.copy:{id}"))
}

pub(super) fn is_create(key: &str) -> bool {
    matches!(key, "server.sec.app.create" | "server.sec.key.create")
}

pub(super) fn empty_credential(pending: Option<(&str, &str)>, rows: &[SettingRow], key: &str) -> bool {
    let name = match key {
        "server.sec.app.create" => "server.sec.app.desc",
        "server.sec.key.create" => "server.sec.key.desc",
        _ => return false,
    };
    pending.filter(|(k, _)| *k == name).map(|(_, text)| text)
        .or_else(|| rows.iter().find(|r| r.key == name).map(|r| r.text.as_str()))
        .is_some_and(|text| text.trim().is_empty())
}

pub(super) fn field_after(action: &str) -> Option<&'static str> {
    Some(match action {
        "server.sec.pw.open" => "server.sec.pw.cur",
        "server.sec.totp.manage" => "server.sec.totp.pw",
        "server.sec.app.new" => "server.sec.app.desc",
        "server.sec.key.new" => "server.sec.key.desc",
        "server.masked.new" => "server.masked.newsite",
        _ => return None,
    })
}

fn left_of_control(form: &Form, index: usize, row: Rect) -> f32 {
    let control = form.control_rect(index);
    if control.w > 0.0 { control.x } else { row.right() - 12.0 }
}

fn note(p: &mut Painter, pal: &Palette, row: Rect, title: &str, help: &str, fill: Rgb, ink: Rgb) {
    p.fill(row, fill);
    let (x, w) = (row.x + 14.0, (row.w - 28.0).max(0.0));
    p.text(Face::Semibold, 13.0, x, row.cy() - if help.is_empty() { 0.0 } else { 7.0 }, title, ink, w);
    if !help.is_empty() { p.text(Face::Ui, 11.5, x, row.cy() + 8.0, help, pal.muted, w); }
}

fn fill_around_control(p: &mut Painter, row: Rect, control: Rect, fill: Rgb) {
    for rect in [
        Rect::new(row.x, row.y, control.x - row.x - 2.0, row.h),
        Rect::new(control.right() + 2.0, row.y, row.right() - control.right() - 2.0, row.h),
        Rect::new(control.x - 2.0, row.y, control.w + 4.0, control.y - row.y - 2.0),
        Rect::new(control.x - 2.0, control.bottom() + 2.0, control.w + 4.0, row.bottom() - control.bottom() - 2.0),
    ] {
        if rect.w > 0.0 && rect.h > 0.0 { p.fill(rect, fill); }
    }
}

fn credential_panel(key: &str) -> bool {
    key.strip_prefix("server.sec.app.").or_else(|| key.strip_prefix("server.sec.key."))
        .is_some_and(|field| matches!(field, "desc" | "more" | "expires" | "ips" | "create" | "cancel"))
}

fn green(pal: &Palette) -> Rgb {
    if pal.dark { [138, 211, 157] } else { [32, 113, 59] }
}

fn sign_in_badge(p: &mut Painter, pal: &Palette, row: Rect, control: Rect, data: &SettingRow) {
    let Some(text) = data.options.first() else { return };
    let available = control.x - row.x - 160.0;
    let mark = if data.on { Some(icons::CHECK) } else if text == "Single sign-on" { Some(icons::GLOBE) } else { None };
    let inset = if mark.is_some() { 23.0 } else { 8.0 };
    let width = (p.measure(Face::Ui, 11.0, text).ceil() + inset + 8.0).min(available);
    if width < 36.0 { return; }
    let badge = Rect::new(control.x - width - 8.0, row.cy() - 10.0, width, 20.0);
    let card = card_fill(pal);
    let (ink, fill, edge) = if data.on {
        let green = green(pal);
        (green, mix(card, green, 0.10), mix(card, green, 0.45))
    } else { (pal.muted, card, pal.line) };
    p.frame(badge, 10.0, fill, edge);
    if let Some(mark) = mark { p.icon(mark, 11.0, badge.x + 12.0, badge.cy(), ink); }
    p.text(Face::Ui, 11.0, badge.x + inset, badge.cy(), text, ink, (width - inset - 8.0).max(0.0));
}

pub(super) fn draw_details(page: &Page, p: &mut Painter, pal: &Palette, body: Rect) {
    let clip = p.clip(body);
    let card = card_fill(pal);
    let mut sign_in = false;
    for (i, data) in page.rows.iter().enumerate() {
        let Some(index) = page.form_index(i) else { continue };
        if data.kind == "section" {
            sign_in = data.label == "Sign-in";
        }
        let row = page.form.rect_of_row(index);
        if row.bottom() < body.y || row.y > body.bottom() { continue; }
        // a label too long for its row stands above it (`Page::label_rows`): never again here
        let stacked = page.wrapped_for_row(data).is_some_and(|l| l.label_rows > 0);
        if sign_in && data.kind == "button" {
            sign_in_badge(p, pal, row, page.form.control_rect(index), data);
        }
        if data.kind == "section" {
            // its heading is the pages' one (`Page::draw_section_headings`)
        } else if data.key == "server.sec.shown" {
            let green = green(pal);
            let fill = mix(card, green, 0.13);
            let control = page.form.control_rect(index);
            fill_around_control(p, row, control, fill);
            let w = (control.x - row.x - 43.0).max(0.0);
            let (value_y, desc_y) = if stacked { (row.cy() - 8.0, row.cy() + 8.0) } else { (row.cy(), row.cy() + 15.0) };
            p.icon(icons::CHECK_CIRCLE, 16.0, row.x + 19.0, if stacked { value_y } else { row.cy() - 15.0 }, green);
            if !stacked { p.text(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, row.x + 35.0, row.cy() - 15.0, &data.label, green, w); }
            p.text(Face::Mono, 13.0, row.x + 35.0, value_y, &data.text, pal.text, w);
            // the warning once: the rows under it hold it when it wraps (`wrap_form_help`)
            if !page.is_wrapped_help(data) { p.text(Face::Ui, 11.5, row.x + 35.0, desc_y, &data.desc, pal.muted, w); }
        } else if credential_panel(&data.key) || matches!(data.key.as_str(), "server.sec.secret.copy" | "server.sec.secret.done") {
            let success = data.key.starts_with("server.sec.secret.");
            let fill = mix(card, if success { green(pal) } else { pal.accent }, if success { 0.13 } else { 0.07 });
            let control = page.form.control_rect(index);
            fill_around_control(p, row, control, fill);
            let x = row.x + 14.0;
            let w = (control.x - x - 7.0).max(0.0);
            let id = page.control_id(i);
            if matches!(data.kind.as_str(), "text" | "password") {
                let help = if page.is_wrapped_help(data) { String::new() } else { page.wrapped_help(data) };
                // a label too long for the row stands above it (`Page::label_rows`)
                if !page.wrapped_for_row(data).is_some_and(|l| l.label_rows > 0) {
                    p.text(Face::Semibold, 13.0, x, row.cy() - if help.is_empty() { 0.0 } else { 8.0 }, &data.label, pal.text, w);
                }
                if !help.is_empty() { p.text(Face::Ui, 11.5, x, row.cy() + 8.0, &help, pal.muted, w); }
            } else if page.footer_of(&data.key).is_some() {
                // the form's footer (`footer`): Cancel then Create, drawn by the form; the tint
                // between them, and a Create that waits for a name drawn as unavailable
                let (cancel, commit) = (page.form.slot_rect(index, Slot::Cancel), page.form.slot_rect(index, Slot::Button));
                if cancel.w > 0.0 && cancel.cy() == commit.cy() && commit.x > cancel.right() {
                    p.fill(Rect::new(cancel.right(), commit.y, commit.x - cancel.right(), commit.h), fill);
                }
                if let Some(reason) = page.footer_held(&data.key) {
                    // the reason where it fits whole (pressing Create says it too)
                    let w = (cancel.x.min(commit.x) - x - 7.0).max(0.0);
                    if p.measure(Face::Ui, 11.5, reason) <= w { p.text(Face::Ui, 11.5, x, row.cy(), reason, pal.muted, w); }
                    let caption = super::footer::short_caption(&data.text).filter(|_| page.footer_short(&data.key)).unwrap_or(&data.text);
                    button::draw(p, pal, commit, caption, button::Kind::Primary, button::Look {
                        disabled: true, focused: page.kb && page.form.focus_slot() == Some((id, Slot::Button)), ..Default::default()
                    });
                }
            } else if is_create(&data.key) || data.key == "server.sec.secret.done" {
                let disabled = page.form.disabled_reason(id).is_some();
                if let Some(reason) = page.form.disabled_reason(id) {
                    p.text(Face::Ui, 11.5, x, row.cy(), reason, pal.muted, w);
                }
                button::draw(p, pal, control, &data.text, button::Kind::Primary, button::Look {
                    disabled, focused: page.kb && page.form.focus_id() == Some(id), ..Default::default()
                });
            }
        } else if data.key == "server.sec.permission-warning" {
            let help = if page.is_wrapped_help(data) { "" } else { &data.desc };
            note(p, pal, row, if stacked { "" } else { &data.label }, help, tokens::warn_fill(pal.dark), pal.text);
        } else if data.kind == "value" && data.text.is_empty() && !data.desc.is_empty() && !page.is_wrapped_help(data) {
            note(p, pal, row, &data.label, &data.desc, card, pal.text);
        } else if data.key.starts_with("server.sec.mailapp.copy:") && row.w >= 480.0 && !stacked {
            if let Some((label, value)) = data.label.split_once(": ") {
                let x = row.x + 14.0;
                let right = left_of_control(&page.form, index, row);
                // the pages' field height and label face (`registry::metrics`)
                let fh = super::rd::CONTROL_H;
                let field = Rect::new(x + 167.0, (row.cy() - fh / 2.0).round(), (right - x - 173.0).max(0.0), fh);
                p.fill(Rect::new(row.x + 1.0, row.y + 1.0, (right - row.x - 4.0).max(0.0), row.h - 2.0), card);
                let y = row.cy() - if data.desc.is_empty() { 0.0 } else { 7.0 };
                p.text(super::rd::LABEL_FACE, super::rd::LABEL_SIZE, x, y, label, pal.text, 161.0);
                if !data.desc.is_empty() { p.text(Face::Ui, 11.5, x, y + 15.0, &data.desc, pal.muted, 161.0); }
                p.frame(field, 5.0, pal.field, pal.line);
                p.text(Face::Mono, 12.0, field.x + 9.0, field.cy(), value, pal.text, (field.w - 18.0).max(0.0));
            }
        } else if data.key.starts_with("server.masked.open:") && !page.is_wrapped_help(data) {
            // Keep the toolkit's Copy and Edit stops. The bottom line is the list's metadata,
            // in the order of the row's help; once that help wraps under the row, the wrapped
            // paragraph is its one copy.
            let edit_x = left_of_control(&page.form, index, row);
            let x = row.x + 14.0;
            let y = row.cy() + 2.0;
            let w = (edit_x - x - 8.0).max(0.0);
            let ink = if data.on { if pal.dark { [138, 211, 157] } else { [32, 113, 59] } } else { pal.muted };
            p.fill(Rect::new(x, y, w, 16.0), card);
            let state = if data.on { "Enabled" } else { "Disabled" };
            let state_w = p.measure(Face::Ui, 12.0, state).ceil();
            let website = data.options.first().filter(|s| !s.is_empty()).map_or("Not specified", String::as_str);
            let description = data.options.get(1).filter(|s| !s.is_empty()).map_or("No description", String::as_str);
            p.text(Face::Ui, 12.0, x, y + 7.0, &format!("{description} · {website}"), pal.muted, (w - state_w - 13.0).max(0.0));
            p.text(Face::Ui, 12.0, x + (w - state_w).max(0.0), y + 7.0, state, ink, w.min(state_w));
        }
    }
    p.restore(clip);
}

pub(super) fn copy_row(key: &str) -> Option<(String, Slot)> {
    key.strip_prefix("server.masked.copy:").map(|id| (format!("server.masked.open:{id}"), Slot::Pill))
}

/// The create buttons of the credential forms: unavailable until a name is typed (their footer
/// row stays enabled for its Cancel and holds the reason: `Page::hold_footers`).
pub(super) fn decorate(page: &mut Page) {
    let pending = page.pending.as_ref().map(|t| (t.key.clone(), t.text.clone()));
    for i in 0..page.rows.len() {
        let row = &page.rows[i];
        let empty = empty_credential(pending.as_ref().map(|(k, t)| (k.as_str(), t.as_str())), &page.rows, &row.key);
        if !empty && !is_create(&row.key) { continue; }
        let Some(id) = super::form_row(page.control_id(i), row).and_then(|r| r.id()) else { continue };
        page.form.set_disabled(id, empty.then(|| "Enter a name to create it.".into()));
    }
}
