//! How a Settings row's change is committed (audit S7): three models, one per row.
//!
//! - [`Commit::Immediate`]: a toggle, a choice or a button acts the moment it is used. A
//!   destructive or server action asks first with its own confirmation.
//! - [`Commit::Field`]: a one-line text commits when the keyboard leaves it, on Enter, or when the
//!   page or the view changes. A wrong value is refused with an error under the field and the
//!   typed text stays in it ([`field_error`]).
//! - [`Commit::Form`]: rows that belong to a section with its own Save (the AI Assistant page,
//!   the out-of-office reply, the address editor, a new calendar / address book / folder / tag /
//!   masked address, a multi-line editor). Nothing is written until that Save; leaving Settings
//!   with it unsaved asks Save / Discard / Cancel.

use crate::ui_types::SettingRow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Commit { Immediate, Field, Form }

/// Keys of rows that are part of a section saved by its own button (see [`Commit::Form`]).
fn in_form(key: &str) -> bool {
    const PREFIXES: [&str; 8] = ["server.vacation.", "server.ident.f.", "server.masked.new", "server.masked.desc", "server.rule.", "ai.", "tag.new", "other-address.input"];
    const KEYS: [&str; 3] = ["server.cal.newname", "server.book.newname", "server.folder.newname"];
    // written to the server the moment they change, not with the reply's Save
    const AT_ONCE: [&str; 3] = ["server.vacation.isEnabled", "server.vacation.fromDate", "server.vacation.toDate"];
    // the AI page's tab strip only changes the view; a filter's delete and the list's reload act at once
    key != crate::ui::assistant_settings::TAB && !AT_ONCE.contains(&key) && !key.starts_with("server.rule.delete:") && key != "server.rule.reload"
        && (PREFIXES.iter().any(|p| key.starts_with(p)) || KEYS.contains(&key))
}

/// The commit model of row `r`; None for a row with no control (a heading, a note, a value, a meter).
pub fn of(r: &SettingRow) -> Option<Commit> {
    match r.kind.as_str() {
        "section" | "empty" | "value" | "meter" | "vacation-space" | "vacation-template"
        | "vacation-preview" | "vacation-forward-save" | "calendar-day" => None,
        // a multi-line row opens an editor with its own Save and Cancel
        "textarea" => Some(Commit::Form),
        _ if r.key.starts_with("calendar.draft.") || r.key.starts_with("calendar.alert:") => Some(Commit::Form),
        _ if in_form(&r.key) => Some(Commit::Form),
        "text" | "password" => Some(Commit::Field),
        _ => Some(Commit::Immediate),
    }
}

/// Why text typed in the field of `key` cannot be saved; None when it can.
pub fn field_error(key: &str, text: &str) -> Option<String> {
    let t = text.trim();
    if crate::settings::is_retention_key(key) {
        if t.is_empty() { return None; }
        let max = crate::settings::RETENTION_MAX;
        return match t.parse::<i64>() {
            Ok(n) if (0..=max).contains(&n) => None,
            Ok(_) => Some(format!("Enter a number of days from 0 to {max}.")),
            Err(_) if t.bytes().all(|b| b.is_ascii_digit()) => Some(format!("Enter a number of days from 0 to {max}.")),
            Err(_) => Some("Enter a whole number of days, or leave it empty.".into()),
        };
    }
    if key == "subAddressDelimiter" && !t.is_empty() && !crate::identities::valid_delimiter(t) {
        return Some("Enter one delimiter character, such as + or -.".into());
    }
    // Phase 3 (M07): the custom accent is checked like the other fields, beside it, never
    // taken silently (it fell back to the theme's accent)
    if key == crate::settings::ACCENT_CUSTOM_KEY && !t.is_empty()
        && !matches!(crate::ui::metrics::accent_of("custom", t), mdshared_ui::appearance::AccentFrom::Custom(_)) {
        return Some("Enter a colour as # and six hex digits, such as #0f7b5f.".into());
    }
    None
}

/// Text a field refused: shown in it, with its error, until it is committed again or the page changes.
#[derive(Clone, Debug, PartialEq)]
pub struct Refused { pub tab: String, pub key: String, pub text: String, pub message: String }

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kind: &str, key: &str) -> SettingRow { SettingRow { kind: kind.into(), key: key.into(), ..Default::default() } }

    #[test]
    fn toggles_choices_and_buttons_apply_at_once() {
        for (kind, key) in [("toggle", "showPreview"), ("select", "theme"), ("rule", "r1"), ("model", "ai.show-model.x"), ("button", "settings.retry"),
            ("identity", "server.ident.edit:a"), ("details", "x"), ("select", crate::ui::assistant_settings::TAB),
            ("toggle", "server.vacation.isEnabled"), ("button", "server.rule.delete:r1"), ("button", "server.rule.reload")] {
            let want = if key.starts_with("ai.show") { Commit::Form } else { Commit::Immediate };
            assert_eq!(of(&row(kind, key)), Some(want), "{kind} {key}");
        }
    }

    #[test]
    fn one_line_texts_are_fields() {
        for key in ["retentionTrashDays", "subAddressDelimiter", "tag.rename:work", "server.cal.rename:c1", "server.folder.rename:f"] {
            assert_eq!(of(&row("text", key)), Some(Commit::Field), "{key}");
        }
    }

    #[test]
    fn sections_with_their_own_save_are_forms() {
        for (kind, key) in [("text", "ai.c.x.base"), ("password", "ai.c.x.key"), ("text", "server.vacation.subject"), ("text", "server.masked.desc"), ("text", "server.rule.name"), ("text", "server.rule.condition.value:0"), ("text", "server.rule.condition.header:1"),
            ("text", "server.ident.f.name"), ("toggle", "server.ident.f.html"), ("text", "server.cal.newname"), ("text", "server.book.newname"),
            ("text", "server.folder.newname"), ("text", "server.masked.newsite"), ("text", crate::settings::TAG_NEW_NAME), ("select", crate::settings::TAG_NEW_COLOUR),
            ("text", "other-address.input"), ("textarea", "server.sieve.text"), ("textarea", "signature")] {
            assert_eq!(of(&row(kind, key)), Some(Commit::Form), "{kind} {key}");
        }
    }

    #[test]
    fn the_reply_s_dates_are_fields_written_at_once() {
        // they reach the server when typed, not with the reply's Save
        for key in ["server.vacation.fromDate", "server.vacation.toDate"] { assert_eq!(of(&row("text", key)), Some(Commit::Field), "{key}"); }
    }

    #[test]
    fn rows_without_a_control_have_no_model() {
        for kind in ["section", "empty", "value", "meter"] { assert_eq!(of(&row(kind, "k")), None); }
    }

    #[test]
    fn retention_fields_refuse_what_they_used_to_ignore_or_clamp() {
        for ok in ["", " ", "0", " 30 ", "3650"] { assert_eq!(field_error("retentionTrashDays", ok), None, "{ok:?}"); }
        for bad in ["abc", "1.5", "-5", "3651", "99999999999999999999"] {
            assert!(field_error("retentionJunkDays", bad).is_some(), "{bad:?}");
        }
        assert_eq!(field_error("subAddressDelimiter", "+"), None);
        assert_eq!(field_error("subAddressDelimiter", ""), None);
        assert!(field_error("subAddressDelimiter", "ab").is_some());
        assert_eq!(field_error("theme", "anything"), None);
    }
}
