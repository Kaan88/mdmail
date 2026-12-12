//! Presentation for the Password & sign-in form. The toolkit still owns controls and focus.

use super::{catalog, matching_rows, Form, Page, RowControls, Slot};
use crate::ui::{icons, tokens};
use crate::ui_types::SettingRow;
use mdshared_ui::controls::button;
use mdshared_ui::gfx::{mix, Face, Painter, Rect, Rgb};
use mdshared_ui::theme::Palette;

pub(super) const COLUMN_W: f32 = 720.0;
const NEW_ACTIONS: [&str; 3] = ["server.sec.app.new", "server.sec.key.new", "server.masked.new"];

pub(super) fn hide_advanced(rows: &mut Vec<SettingRow>) {
    let mut own_client = false;
    rows.retain(|row| {
        if row.kind == "section" { own_client = row.label == "Your own sign-in client"; }
        !own_client
    });
}

pub(super) fn search_rows(rows: Vec<SettingRow>, q: &str, sections: &[&str]) -> Vec<SettingRow> {
    if catalog::search_words(q) == ["sign", "in", "again"]
        && rows.iter().any(|row| row.key == "server.sec.client.again")
    {
        return rows.into_iter().filter(|row| row.label == "Sign-in" || row.key == "server.sec.client.again").collect();
    }
    matching_rows(rows, q, sections)
}

pub(super) fn search_target(rows: &[SettingRow], q: &str) -> Option<usize> {
    let key = match catalog::search_words(q).iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["client", "id"] => "server.sec.client.id",
        ["client", "secret"] => "server.sec.client.secret",
        ["your", "own", "sign", "in", "client"] => "server.sec.client.id",
        ["sign", "in"] | ["sign", "in", "again"] | ["how", "you", "sign", "in"] => "server.sec.client.again",
        _ => return None,
    };
    rows.iter().position(|row| row.key == key)
}

pub(super) fn prepare_rows(rows: &mut Vec<SettingRow>) {
    if let Some(account) = rows.iter().position(|row| row.key == "settings.account") {
        if let Some(sign_in) = rows.iter().position(|row| row.kind == "section" && row.label == "Sign-in") {
            let end = rows.iter().enumerate().skip(sign_in + 1).find(|(_, row)| row.kind == "section")
                .map_or(rows.len(), |(i, _)| i);
            if account < sign_in {
                let mut switch = rows.remove(account);
                switch.label = "Settings account".into();
                rows.insert(end - 1, switch);
            }
        }
    }
    // The section action shares its title row. Keep the section in the search model and
    // use its space to separate the preceding list from this heading.
    for i in 1..rows.len() {
        if NEW_ACTIONS.contains(&rows[i].key.as_str()) && rows[i - 1].kind == "section" {
            rows[i].label = rows[i - 1].label.clone();
            rows[i].desc = rows[i - 1].desc.clone();
            rows[i - 1].options.push("heading-action".into());
        }
    }
    rows.push(SettingRow { kind: "section".into(), desc: " ".into(), ..Default::default() });
}

pub(super) fn controls(row: &SettingRow) -> Option<RowControls> {
    if row.key.starts_with("server.masked.open:") {
        return Some(RowControls::new().pill("Copy").pill_pressable(true).button(&row.text));
    }
    None
}

pub(super) fn has_heading_action(row: &SettingRow) -> bool {
    row.kind == "section" && row.options.iter().any(|option| option == "heading-action")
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

fn icon(label: &str) -> Option<&'static str> {
    Some(match label {
        "Use your mail in other apps" => icons::MONITOR,
        "App passwords" | "API keys" => icons::KEY,
        "Masked addresses" => icons::MAIL,
        "Encryption at rest" => icons::LOCK,
        "Stalwart admin" => icons::SHIELD,
        _ => return None,
    })
}

fn left_of_control(form: &Form, index: usize, row: Rect) -> f32 {
    let control = form.control_rect(index);
    if control.w > 0.0 { control.x } else { row.right() - 12.0 }
}

pub(super) fn draw_advanced(p: &mut Painter, pal: &Palette, r: Rect, on: bool, pressed: bool) {
    use mdshared_ui::toggle::{self, Look, Toggle};
    p.fill(Rect::new(r.x + 8.0, r.y, (r.w - 16.0).max(0.0), 1.0), pal.line);
    p.text(Face::Ui, 12.0, r.x + 10.0, r.cy(), "Show advanced settings", pal.muted, (r.w - 55.0).max(0.0));
    let switch = Rect::new(r.right() - 43.0, r.cy() - 9.0, 32.0, 18.0);
    toggle::draw_toggle(p, pal, switch, &Toggle::new(on), Look { pressed, ..Default::default() });
}

fn note(p: &mut Painter, pal: &Palette, row: Rect, title: &str, help: &str, fill: Rgb, ink: Rgb) {
    p.fill(row, fill);
    let (x, w) = (row.x + 12.0, (row.w - 24.0).max(0.0));
    p.text(Face::Semibold, 13.0, x, row.cy() - 7.0, title, ink, w);
    p.text(Face::Ui, 12.0, x, row.cy() + 8.0, help, pal.muted, w);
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
    let (ink, fill, edge) = if data.on {
        let green = green(pal);
        (green, mix(pal.page, green, 0.10), mix(pal.page, green, 0.45))
    } else { (pal.muted, pal.page, pal.line) };
    p.frame(badge, 10.0, fill, edge);
    if let Some(mark) = mark { p.icon(mark, 11.0, badge.x + 12.0, badge.cy(), ink); }
    p.text(Face::Ui, 11.0, badge.x + inset, badge.cy(), text, ink, (width - inset - 8.0).max(0.0));
}

pub(super) fn draw_details(page: &Page, p: &mut Painter, pal: &Palette, body: Rect) {
    let clip = p.clip(body);
    let mut sign_in = false;
    for (i, data) in page.rows.iter().enumerate() {
        let Some(index) = page.form_index(i) else { continue };
        if data.kind == "section" {
            sign_in = data.label == "Sign-in";
        }
        let row = page.form.rect_of_row(index);
        if row.bottom() < body.y || row.y > body.bottom() || has_heading_action(data) { continue; }
        if sign_in && data.kind == "button" {
            // Leave the hairlines between these rows and remove the card's enclosing edges.
            let x = row.x - 1.0;
            p.fill(Rect::new(x, row.y - 1.0, 10.0, row.h + 2.0), pal.page);
            p.fill(Rect::new(row.right() - 8.0, row.y - 1.0, 10.0, row.h + 2.0), pal.page);
            sign_in_badge(p, pal, row, page.form.control_rect(index), data);
        }
        let new = NEW_ACTIONS.contains(&data.key.as_str()) && !data.label.is_empty();
        if new || data.kind == "section" {
            let advanced = data.label == "Your own sign-in client";
            let icon = icon(&data.label);
            if !new && !advanced && icon.is_none() { continue; }
            let right = if new { left_of_control(&page.form, index, row) - 5.0 } else { row.right() };
            let x = row.x + if new { 4.0 } else { 0.0 };
            let w = (right - x).max(0.0);
            let top = if new { row.y - 1.0 } else { row.y };
            if new {
                p.fill(Rect::new(row.x - 1.0, top, row.w + 2.0, 8.0), pal.page);
                p.fill(Rect::new(row.right() - 7.0, top, 9.0, row.h), pal.page);
            }
            p.fill(Rect::new(row.x - if new { 1.0 } else { 0.0 }, top, w + 1.0, row.h), pal.page);
            let y = if new { row.cy() - 8.0 } else { row.y + 9.5 };
            let label_x = if let Some(icon) = icon {
                p.icon(icon, 16.0, x + 8.0, y, pal.muted);
                x + 23.0
            } else { x };
            let title_w = p.measure(Face::Semibold, 15.0, &data.label);
            p.text(Face::Semibold, 15.0, label_x, y, &data.label, pal.text, (right - label_x).max(0.0));
            if advanced && label_x + title_w + 76.0 < right {
                let tag = Rect::new(label_x + title_w + 9.0, y - 8.0, 61.0, 16.0);
                p.rbox(tag, 4.0, mix(pal.page, pal.accent, 0.12));
                p.text(Face::Semibold, 10.0, tag.x + 6.0, y, "Advanced", pal.accent, tag.w - 12.0);
            }
            if !data.desc.is_empty() {
                p.text(Face::Ui, 12.0, x, y + 18.0, &data.desc, pal.muted, w);
            }
        } else if data.key == "server.sec.shown" {
            let green = green(pal);
            let fill = mix(pal.page, green, 0.13);
            let control = page.form.control_rect(index);
            fill_around_control(p, row, control, fill);
            let w = (control.x - row.x - 43.0).max(0.0);
            p.icon(icons::CHECK_CIRCLE, 16.0, row.x + 19.0, row.cy() - 15.0, green);
            p.text(Face::Semibold, 13.5, row.x + 35.0, row.cy() - 15.0, &data.label, green, w);
            p.text(Face::Mono, 13.0, row.x + 35.0, row.cy(), &data.text, pal.text, w);
            p.text(Face::Ui, 11.5, row.x + 35.0, row.cy() + 15.0, &data.desc, pal.muted, w);
        } else if credential_panel(&data.key) || matches!(data.key.as_str(), "server.sec.secret.copy" | "server.sec.secret.done") {
            let success = data.key.starts_with("server.sec.secret.");
            let fill = mix(pal.page, if success { green(pal) } else { pal.accent }, if success { 0.13 } else { 0.07 });
            let control = page.form.control_rect(index);
            fill_around_control(p, row, control, fill);
            let x = row.x + 14.0;
            let w = (control.x - x - 7.0).max(0.0);
            let id = page.control_id(i);
            if matches!(data.kind.as_str(), "text" | "password") {
                p.text(Face::Semibold, 13.0, x, row.cy() - 8.0, &data.label, pal.text, w);
                p.text(Face::Ui, 11.5, x, row.cy() + 8.0, &data.desc, pal.muted, w);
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
            note(p, pal, row, &data.label, &data.desc, tokens::warn_fill(pal.dark), pal.text);
        } else if data.kind == "value" && data.text.is_empty() && !data.desc.is_empty() {
            note(p, pal, row, &data.label, &data.desc, pal.page, pal.text);
        } else if data.key.starts_with("server.sec.mailapp.copy:") && row.w >= 480.0 {
            if let Some((label, value)) = data.label.split_once(": ") {
                let x = row.x + 14.0;
                let right = left_of_control(&page.form, index, row);
                let field = Rect::new(x + 167.0, row.cy() - 14.0, (right - x - 173.0).max(0.0), 28.0);
                p.fill(Rect::new(row.x, row.y + 1.0, (right - row.x - 3.0).max(0.0), row.h - 2.0), pal.page);
                let y = row.cy() - if data.desc.is_empty() { 0.0 } else { 7.0 };
                p.text(Face::Semibold, 12.0, x, y, label, pal.text, 161.0);
                if !data.desc.is_empty() { p.text(Face::Ui, 11.5, x, y + 15.0, &data.desc, pal.muted, 161.0); }
                p.frame(field, 5.0, pal.field, pal.line);
                p.text(Face::Mono, 12.0, field.x + 9.0, field.cy(), value, pal.text, (field.w - 18.0).max(0.0));
            }
        } else if data.key.starts_with("server.sec.revoke.") && data.on {
            let w = (left_of_control(&page.form, index, row) - row.x - 8.0).max(0.0);
            note(p, pal, Rect::new(row.x, row.y, w, row.h), &data.label, &data.desc,
                mix(pal.page, pal.danger, 0.11), tokens::danger_ink(pal));
        } else if data.key.starts_with("server.masked.open:") {
            // Keep the toolkit's Copy and Edit stops. The bottom line is the list's metadata.
            let edit_x = left_of_control(&page.form, index, row);
            let x = row.x + 14.0;
            let y = row.cy() + 2.0;
            let w = (edit_x - x - 8.0).max(0.0);
            let ink = if data.on { if pal.dark { [138, 211, 157] } else { [32, 113, 59] } } else { pal.muted };
            p.fill(Rect::new(x, y, w, 16.0), pal.page);
            let state = if data.on { "Enabled" } else { "Disabled" };
            let state_w = p.measure(Face::Ui, 12.0, state).ceil();
            let website = data.options.first().filter(|s| !s.is_empty()).map_or("Not specified", String::as_str);
            let description = data.options.get(1).filter(|s| !s.is_empty()).map_or("No description", String::as_str);
            p.text(Face::Ui, 12.0, x, y + 7.0, &format!("{website} · {description}"), pal.muted, (w - state_w - 13.0).max(0.0));
            p.text(Face::Ui, 12.0, x + (w - state_w).max(0.0), y + 7.0, state, ink, w.min(state_w));
        }
    }
    p.restore(clip);
}

pub(super) fn copy_row(key: &str) -> Option<(String, Slot)> {
    key.strip_prefix("server.masked.copy:").map(|id| (format!("server.masked.open:{id}"), Slot::Pill))
}
