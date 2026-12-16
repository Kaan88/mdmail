//! Settings > Composing, the round 3 page (`docs/mockups/rd-settings-composing.html`): Email
//! templates, Writing, Proofreading, Replying, Signatures and Before sending, each section's
//! rows in one white box. The rows come from the schema and the server's template manager
//! (`server_settings::rows`); this module words and arranges them for the page, gives each
//! template one row with Edit… and a Delete… item, and draws the section icons and the
//! Advanced pills.

use super::*;
use crate::ui::icons;

/// The content column, as the round 3 mockups draw it (796 px less their 26 px sides).
pub(super) const COLUMN: f32 = 744.0;

/// The template manager's section, as `server_settings::rows` names it.
pub(super) const TEMPLATES: &str = "Email templates";
const TEMPLATES_DESC: &str = "Reusable messages you can insert from the composer. Saved in your account\u{2019}s Inbox metadata.";
const EDIT: &str = "server.tpl.edit:";
const DELETE: &str = "server.tpl.delete:";
pub(super) const NEW: &str = "server.tpl.new";
pub(super) const EMPTY: &str = "No templates yet.";
pub(super) const UNAVAILABLE: &str = "This server keeps no metadata. Templates require Stalwart 1.0 or later.";
pub(super) const SIGNED_OUT: &str = "Sign in to manage templates.";
/// The rows shown only with Show advanced settings on (the mockup's `data-adv` rows).
const ADVANCED: [&str; 2] = ["replyIdentityMatch", "signatureSeparatorEnabled"];
/// The choices the mockup draws as drop-downs (the form would draw two short ones as segments).
pub(super) const DROPDOWNS: [&str; 3] = ["defaultReplyMode", "replyIdentityMatch", "signaturePosition"];

/// The page's rows as the round 3 page arranges them. Nothing is dropped: a template's Delete
/// becomes the Delete… item of its row (`controls`, `action`).
pub(super) fn prepare_rows(rows: &mut Vec<SettingRow>, signed_out: bool) {
    rows.retain(|r| !r.key.starts_with(DELETE));
    let Some(head) = rows.iter().position(|r| r.kind == "section" && r.label == TEMPLATES) else {
        // no server to keep them (signed out): the section says how to reach them
        if signed_out {
            rows.splice(0..0, [
                row_of("section", String::new(), TEMPLATES, TEMPLATES_DESC, ""),
                row_of("value", String::new(), SIGNED_OUT, "", ""),
            ]);
        }
        return;
    };
    // the server words an empty list in the heading's line; the page says it in the box
    let empty = rows[head].desc.starts_with("No templates yet.");
    rows[head].desc = TEMPLATES_DESC.into();
    if empty { rows.insert(head + 1, row_of("value", String::new(), EMPTY, "", "")); }
    for r in rows.iter_mut() {
        if r.kind == "value" && r.label == "This server keeps no metadata" {
            r.label = UNAVAILABLE.into();
            r.desc.clear();
        } else if r.key.starts_with(EDIT) && r.text == "Edit" {
            r.text = "Edit\u{2026}".into();
        } else if r.key == NEW {
            r.label = "Create a template".into();
            r.desc = "Add a reusable message with its subject, body and recipients.".into();
        } else if r.key == "server.tpl.category" {
            r.label = "Category (optional)".into();
            r.desc.clear();
        }
    }
}

pub(super) fn advanced(row: &SettingRow) -> bool {
    row.kind != "section" && ADVANCED.contains(&row.key.as_str())
}

pub(super) fn hide_advanced(rows: &mut Vec<SettingRow>) {
    rows.retain(|row| !advanced(row));
}

/// A template's row: Edit… (or what the form is doing with it) and an overflow menu whose
/// Delete… asks before it deletes.
pub(super) fn controls(row: &SettingRow) -> Option<RowControls> {
    row.key.strip_prefix(EDIT)?;
    Some(RowControls::new().button(row.text.clone()).more_items_full(more_items(row)?))
}

/// A template row's overflow menu: Delete… (item 0).
pub(super) fn more_items(row: &SettingRow) -> Option<Vec<MarkedItem<usize>>> {
    row.key.strip_prefix(EDIT)?;
    Some(menu_items())
}

fn menu_items() -> Vec<MarkedItem<usize>> {
    vec![Item::new(0, "Delete\u{2026}").icon(icons::DELETE).danger()]
}

/// The Delete… item of a template's row: the shared delete dialog asks first.
pub(super) fn action(row: &SettingRow, press: Option<ControlPress>) -> Option<Act> {
    let id = row.key.strip_prefix(EDIT)?;
    match press {
        Some(ControlPress { slot: Slot::More, item: Some(0), .. }) => Some(Act::Button(format!("{DELETE}{id}"))),
        Some(ControlPress { slot: Slot::More, .. }) => Some(Act::None),
        _ => None,
    }
}

pub(super) fn decorate(page: &mut Page) {
    for key in DROPDOWNS {
        let id = page.rows.iter().position(|r| r.kind == "select" && r.key == key)
            .and_then(|i| form_row(page.control_id(i), &page.rows[i])).and_then(|row| row.id());
        if let Some(id) = id { page.form.show_as_dropdown(id); }
    }
}

fn icon(label: &str) -> Option<&'static str> {
    Some(match label {
        TEMPLATES => icons::MAIL,
        "Writing" => icons::EDIT,
        "Proofreading" => mdshared_ui::glyph::CASE,
        "Replying" => mdshared_ui::glyph::UNDO,
        "Before sending" => icons::CLOCK,
        _ => return None,
    })
}

/// The template form's sections: the templates' own note above says where they are saved, so
/// the page's storage notes are not repeated under them or on their fields.
pub(super) fn trim_notes(sections: &mut std::collections::HashMap<String, catalog::Scope>,
    rows: &mut std::collections::HashMap<String, catalog::Scope>) {
    for label in ["Edit template", "New template"] {
        sections.remove(&catalog::section_id(settings::page::COMPOSING, &row_of("section", String::new(), label, "", "")));
    }
    rows.retain(|key, _| !key.starts_with("server.tpl."));
}

/// The section icons and the Advanced pills, over what the form drew, clear of an open popup
/// (`Page::draw_clear_of_popup`), so the headings keep their place while one is open.
pub(super) fn draw(page: &Page, p: &mut Painter, pal: &Palette, body: Rect) {
    page.draw_clear_of_popup(p, body, |p, area| {
        draw_headings(page, p, pal, area);
        for (i, _) in page.rows.iter().enumerate().filter(|(_, row)| advanced(row)) {
            let Some(rect) = page.row_rect_of(i) else { continue };
            if rect.bottom() <= area.y || rect.y >= area.bottom() { continue; }
            page.draw_advanced_tag(p, pal, i);
        }
    });
}

/// Distance from a heading's left edge to its title once the icon is drawn.
pub(super) const TITLE_INSET: f32 = 23.0;

fn draw_headings(page: &Page, p: &mut Painter, pal: &Palette, area: Rect) {
    for (i, row) in page.rows.iter().enumerate().filter(|(_, row)| row.kind == "section") {
        let Some(glyph) = icon(&row.label) else { continue };
        let Some(rect) = page.row_rect_of(i) else { continue };
        if rect.y + 19.0 <= area.y || rect.y >= area.bottom() { continue; }
        // the heading's own line (the toolkit's 19 px heading line; the description stays)
        p.fill(Rect::new(rect.x, rect.y, rect.w, 19.0), pal.page);
        let y = rect.y + 9.5;
        p.icon(glyph, 16.0, rect.x + 8.0, y, pal.muted);
        p.text(Face::Semibold, 14.0, rect.x + TITLE_INSET, y, &row.label, pal.text, (rect.w - TITLE_INSET).max(0.0));
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::server_settings as server;
    use mdshared_ui::gfx::Gfx;

    pub(in crate::ui::settings_page) fn page() -> Page {
        let mut page = Page::new(false, settings::Account {
            email: "mail@kweb.ovh".into(), username: "mail@kweb.ovh".into(), kind: "Personal".into(),
            server: "https://mail.kweb.ovh".into(), auth: "Password".into(),
        });
        page.login = Some("mail@kweb.ovh".into());
        let cache = server::demo_identities();
        {
            let mut k = cache.lock().unwrap();
            k.demo = false;
            k.account = "mail@kweb.ovh".into();
            k.tpl_state = 1;
            k.templates = vec![json!({"id":"t1", "name":"Project follow-up", "subject":"Follow-up on {{project}}", "category":"Work", "body":"Hi"})];
        }
        page.srv = Some(cache);
        assert!(page.open_id(settings::page::COMPOSING));
        page.server_ready = true;
        page.load();
        page
    }

    fn paint(page: &mut Page, gfx: &mut Gfx, w: u32, h: u32, dark: bool) -> mdshared_text::Bitmap {
        paint_with(page, gfx, w, h, &crate::ui::metrics::Colours::new(dark).pal)
    }

    fn paint_with(page: &mut Page, gfx: &mut Gfx, w: u32, h: u32, pal: &Palette) -> mdshared_text::Bitmap {
        let mut bmp = mdshared_text::Bitmap::new(w, h);
        bmp.clear(pal.page);
        page.draw_page(&mut Painter::new(&mut bmp, gfx, 1.0), pal,
            Rect::new(0.0, 0.0, w as f32, h as f32), &Metrics::DEFAULT, false, &mut Animator::new());
        bmp
    }

    /// `MDMAIL_SETTINGS_RENDER_OUT=<dir>` writes the page, light and dark, at a normal width,
    /// the smallest window and the narrow width's whole length, and its other states.
    #[test]
    fn render_composing() {
        let _scope = settings::CacheScope::new();
        let Some(out) = std::env::var_os("MDMAIL_SETTINGS_RENDER_OUT").map(std::path::PathBuf::from) else { return };
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut write = |name: &str, page: &mut Page, w: u32, h: u32, dark: bool, crop: bool| {
            let bmp = paint(page, &mut gfx, w, h, dark);
            let height = if crop {
                let bottom = page.form.rect_of_row(page.form.rows().len() - 1).bottom();
                (bottom + 8.0).ceil().min(h as f32) as u32
            } else { h };
            crate::ui::shot::write_png(&out.join(format!("composing-{name}.png")), w, height, &bmp.pixels).unwrap();
        };
        for (theme, dark) in [("light", false), ("dark", true)] {
            write(&format!("normal-{theme}"), &mut page(), 900, 2600, dark, true);
            write(&format!("narrow-{theme}"), &mut page(), 520, 480, dark, false);
            write(&format!("narrow-full-{theme}"), &mut page(), 520, 3200, dark, true);
        }
        let mut editor = page();
        server::button("server.tpl.edit:t1", editor.srv.as_ref().unwrap());
        editor.load();
        write("editor-light", &mut editor, 900, 2600, false, true);
        let mut empty = page();
        empty.srv.as_ref().unwrap().lock().unwrap().templates.clear();
        empty.load();
        write("empty-light", &mut empty, 900, 700, false, false);
        let mut unavailable = page();
        { let mut k = unavailable.srv.as_ref().unwrap().lock().unwrap(); k.templates.clear(); k.tpl_state = 2; }
        unavailable.load();
        write("unavailable-narrow-dark", &mut unavailable, 520, 480, true, false);
        let mut signed_out = Page::new(false, settings::Account::default());
        assert!(signed_out.open_id(settings::page::COMPOSING));
        signed_out.load();
        write("signed-out-light", &mut signed_out, 900, 700, false, false);
        Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(false)));
        write("basic-light", &mut page(), 900, 2600, false, true);
        Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(true)));
        Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
        write("synced-light", &mut page(), 900, 2600, false, true);
    }

    fn row_keys(page: &Page) -> Vec<&str> {
        page.rows.iter().filter(|r| !r.key.is_empty()).map(|r| r.key.as_str()).collect()
    }

    fn sections(page: &Page) -> Vec<&str> {
        page.rows.iter().filter(|r| r.kind == "section").map(|r| r.label.as_str()).collect()
    }

    /// The mockup's feature inventory: every setting and action is still on the page.
    #[test]
    fn every_setting_and_action_of_the_inventory_stays() {
        let _scope = settings::CacheScope::new();
        let page = page();
        assert_eq!(sections(&page), [TEMPLATES, "Writing", "Proofreading", "Replying", "Signatures", "Before sending"]);
        let keys = row_keys(&page);
        for key in ["server.tpl.edit:t1", NEW, "plainTextMode", "smartGreetingsEnabled", "spellCheck", "writingLanguage",
            "defaultReplyMode", "replyUnderMessage", "quickReplyEnabled", "autoSelectReplyIdentity", "replyIdentityMatch",
            "signatureNewMailEnabled", "signatureReplyForwardEnabled", "signaturePosition", "signatureSeparatorEnabled",
            "sendDelaySeconds", "attachmentReminderEnabled", "emptySubjectWarningEnabled", "placeholderWarningEnabled", "archiveAfterReply"] {
            assert!(keys.contains(&key), "{key} is missing");
        }
        // the template form keeps every field, its Save and its Cancel
        let mut editor = page;
        server::button("server.tpl.edit:t1", editor.srv.as_ref().unwrap());
        editor.load();
        let keys = row_keys(&editor);
        for key in ["server.tpl.name", "server.tpl.category", "server.tpl.subject", "server.tpl.html", "server.tpl.body",
            "server.tpl.to", "server.tpl.cc", "server.tpl.bcc", "server.tpl.fav", "server.tpl.create", "server.tpl.cancel"] {
            assert!(keys.contains(&key), "{key} is missing from the template form");
        }
        let category = editor.rows.iter().find(|r| r.key == "server.tpl.category").unwrap();
        assert_eq!(category.label, "Category (optional)");
        assert_eq!(editor.rows.iter().find(|r| r.key == "server.tpl.create").unwrap().text, "Save changes");
        let mut new = self::page();
        server::button(NEW, new.srv.as_ref().unwrap());
        new.load();
        assert_eq!(new.rows.iter().find(|r| r.key == "server.tpl.create").unwrap().text, "Save template");
    }

    #[test]
    fn a_template_is_one_row_and_the_list_says_when_it_is_empty_unavailable_or_signed_out() {
        let _scope = settings::CacheScope::new();
        let mut page = page();
        let head = page.rows.iter().find(|r| r.kind == "section" && r.label == TEMPLATES).unwrap();
        assert_eq!(head.desc, TEMPLATES_DESC);
        let row = page.rows.iter().find(|r| r.key == "server.tpl.edit:t1").unwrap();
        assert_eq!((row.label.as_str(), row.desc.as_str(), row.text.as_str()), ("Project follow-up", "Work · Follow-up on {{project}}", "Edit\u{2026}"));
        assert!(page.rows.iter().all(|r| !r.key.starts_with(DELETE)), "Delete is the row's menu item, not a row");
        let new = page.rows.iter().find(|r| r.key == NEW).unwrap();
        assert_eq!((new.label.as_str(), new.text.as_str()), ("Create a template", "New template"));
        assert!(page.rows.iter().all(|r| r.label != EMPTY));

        page.srv.as_ref().unwrap().lock().unwrap().templates.clear();
        page.load();
        let at = page.rows.iter().position(|r| r.label == EMPTY).expect("the empty list says so in its box");
        assert_eq!(page.rows[at - 1].label, TEMPLATES);
        assert_eq!(page.rows[at - 1].desc, TEMPLATES_DESC, "the heading's line is not prefixed");
        assert!(is_plain_note(&page.rows[at]));

        page.srv.as_ref().unwrap().lock().unwrap().tpl_state = 2;
        page.load();
        assert!(page.rows.iter().any(|r| r.label == UNAVAILABLE && is_plain_note(r)));
        assert!(page.rows.iter().all(|r| r.key != NEW && r.label != EMPTY));

        let mut signed_out = Page::new(false, settings::Account::default());
        assert!(signed_out.open_id(settings::page::COMPOSING));
        signed_out.load();
        assert_eq!(sections(&signed_out)[0], TEMPLATES);
        assert_eq!(signed_out.rows[1].label, SIGNED_OUT);
    }

    #[test]
    fn edit_opens_the_form_and_delete_asks_through_the_shared_dialog() {
        let _scope = settings::CacheScope::new();
        let mut page = page();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let (w, h) = (900u32, 1200u32);
        paint(&mut page, &mut gfx, w, h, false);
        let i = page.row_by_key(settings::page::COMPOSING, "server.tpl.edit:t1").unwrap();
        let fi = page.form_index(i).unwrap();
        let edit = page.form.slot_rect(fi, Slot::Button);
        page.press(edit.cx(), edit.cy(), Mods::default(), 1);
        assert_eq!(page.release(edit.cx(), edit.cy()), Act::Button("server.tpl.edit:t1".into()));

        let more = page.form.slot_rect(fi, Slot::More);
        assert!(more.w > 0.0, "the row has an overflow button");
        page.press(more.cx(), more.cy(), Mods::default(), 1);
        page.release(more.cx(), more.cy());
        assert!(page.dropdown_open());
        paint(&mut page, &mut gfx, w, h, false);
        let bmp_bounds = page.form.body_rect();
        let mut bmp = mdshared_text::Bitmap::new(w, h);
        let mut menu = Menu::new_marked(menu_items(), more.right(), more.bottom() + 4.0, true);
        menu.place_in(&mut Painter::new(&mut bmp, &mut gfx, 1.0), bmp_bounds);
        let delete = menu.row_rect(0);
        page.press(delete.cx(), delete.cy(), Mods::default(), 1);
        assert_eq!(page.release(delete.cx(), delete.cy()), Act::Button("server.tpl.delete:t1".into()));
        // the window asks with the shared dialog before anything is deleted
        let prompt = server::delete_prompt("server.tpl.delete:t1", page.srv.as_ref().unwrap());
        assert_eq!(prompt.map(|p| p.0), Some("Delete template \u{201c}Project follow-up\u{201d}?".into()));
    }

    #[test]
    fn advanced_rows_follow_the_sidebar_switch_and_search_still_finds_them() {
        let _scope = settings::CacheScope::new();
        let mut page = page();
        assert!(page.rows.iter().filter(|r| advanced(r)).count() == 2, "shown on a fresh profile");
        Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(false)));
        page.load();
        for key in ADVANCED { assert!(page.row_by_key(settings::page::COMPOSING, key).is_none(), "{key} shows with advanced off"); }
        assert!(page.row_by_key(settings::page::COMPOSING, "signaturePosition").is_some());
        page.search("delimiter");
        assert!(page.row_by_key(settings::page::COMPOSING, "signatureSeparatorEnabled").is_some(), "a search shows advanced rows");
        page.search("");
        Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(true)));
        page.load();
        for key in ADVANCED { assert!(page.row_by_key(settings::page::COMPOSING, key).is_some(), "{key}"); }
    }

    #[test]
    fn reply_and_signature_choices_are_dropdowns_and_still_save() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        for (w, h) in [(900u32, 1800u32), (520, 480)] {
            let mut page = page();
            paint(&mut page, &mut gfx, w, h, false);
            for key in DROPDOWNS {
                let fi = page.form_index(page.row_by_key(settings::page::COMPOSING, key).unwrap()).unwrap();
                assert!(!page.form.is_segmented(fi), "{key} at {w}px is a drop-down");
            }
        }
        let mut page = page();
        for (key, value) in [("defaultReplyMode", json!("replyAll")), ("signaturePosition", json!("above_quote"))] {
            let i = page.row_by_key(settings::page::COMPOSING, key).unwrap();
            let id = form_row(page.control_id(i), &page.rows[i]).and_then(|r| r.id()).unwrap();
            let option = page.rows[i].options.iter().position(|o| o == "Reply all" || o == "Before quoted text").unwrap();
            page.apply(id, FormValue::Choice(option));
            assert_eq!(Settings::load().prefs.get(key), Some(&value), "{key}");
        }
    }

    #[test]
    fn long_help_wraps_at_the_smallest_window() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut page = page();
        // the page the smallest window (520×480) leaves (`window_tests`): narrow enough that the
        // templates line wraps in any face, where a narrow one fits it in a 520 px page
        paint(&mut page, &mut gfx, 415, 391, false);
        for key in ["smartGreetingsEnabled", "spellCheck", "placeholderWarningEnabled", "signaturePosition", "signatureSeparatorEnabled"] {
            let i = page.row_by_key(settings::page::COMPOSING, key).unwrap();
            assert_eq!(page.rows[i + 1].kind, "wrapped-help", "{key} wraps its help");
            assert_eq!(page.rows[i + 1].label, page.wrapped_help(&page.rows[i]));
        }
        // the Email templates line wraps under its heading
        let head = page.rows.iter().position(|r| r.kind == "section" && r.label == TEMPLATES).unwrap();
        assert!(page.is_wrapped_help(&page.rows[head]));
    }

    fn pixel(bmp: &mdshared_text::Bitmap, w: u32, x: i32, y: i32) -> [u8; 3] {
        let i = (y as usize * w as usize + x as usize) * 4;
        [bmp.pixels[i + 2], bmp.pixels[i + 1], bmp.pixels[i]]
    }

    fn close(a: [u8; 3], b: [u8; 3], tol: u8) -> bool { a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= tol) }

    /// The left edge of a heading's title: the first column of its 19 px line holding title ink.
    fn title_x(bmp: &mdshared_text::Bitmap, w: u32, pal: &Palette, r: Rect) -> Option<i32> {
        (r.x as i32..(r.x + 120.0) as i32).find(|&x| (r.y as i32 + 3..r.y as i32 + 17).any(|y| close(pixel(bmp, w, x, y), pal.text, 6)))
    }

    /// Icon ink: muted strokes in the 17 px square at the heading's start.
    fn icon_ink(bmp: &mdshared_text::Bitmap, w: u32, pal: &Palette, r: Rect) -> usize {
        (r.y as i32 + 1..r.y as i32 + 18).flat_map(|y| (r.x as i32..r.x as i32 + 17).map(move |x| (x, y)))
            .filter(|&(x, y)| close(pixel(bmp, w, x, y), pal.muted, 12)).count()
    }

    /// Every heading's title start and icon ink, by label.
    fn headings(page: &Page, bmp: &mdshared_text::Bitmap, w: u32, pal: &Palette) -> Vec<(String, Rect, Option<i32>, usize)> {
        page.rows.iter().enumerate().filter(|(_, r)| r.kind == "section").filter_map(|(i, r)| {
            let rect = page.row_rect_of(i)?;
            Some((r.label.clone(), rect, title_x(bmp, w, pal, rect), icon_ink(bmp, w, pal, rect)))
        }).collect()
    }

    #[test]
    fn section_icons_and_advanced_pills_are_painted() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let (w, h) = (900u32, 2400u32);
        let pal = crate::ui::metrics::Colours::new(false).pal;
        let mut page = page();
        let bmp = paint(&mut page, &mut gfx, w, h, false);
        // the same page with its muted ink the page's colour: what differs is what was drawn in
        // that ink (a title's anti-aliased edges can be the muted grey too, as in the unhinted
        // face macOS draws, and stay)
        let bare = paint_with(&mut page, &mut gfx, w, h, &Palette { muted: pal.page, ..pal });
        let muted_ink = |r: Rect| (r.y as i32 + 1..r.y as i32 + 18).flat_map(|y| (r.x as i32..r.x as i32 + 17).map(move |x| (x, y)))
            .filter(|&(x, y)| pixel(&bmp, w, x, y) != pixel(&bare, w, x, y)).count();
        for (label, rect, title, ink) in headings(&page, &bmp, w, &pal) {
            let title = title.unwrap_or_else(|| panic!("{label} has no title"));
            if label == "Signatures" {
                // no icon, as in the mockup: the toolkit's title at the column's edge
                assert!(title <= rect.x as i32 + 6, "Signatures starts at the edge ({title})");
                assert_eq!(muted_ink(rect), 0, "Signatures has no icon");
            } else {
                // only the overlay moves the title right of an icon; the icon's strokes are muted
                assert!(title >= (rect.x + TITLE_INSET) as i32 - 1, "{label}'s title starts after its icon ({title} vs {})", rect.x);
                assert!(ink >= 6, "{label} has its icon ({ink} muted pixels)");
            }
        }
        let near = |x: i32, y: i32, rgb: [u8; 3], tol: u8| close(pixel(&bmp, w, x, y), rgb, tol);
        let any = |r: Rect, rgb: [u8; 3], tol: u8| (r.y as i32..r.bottom() as i32)
            .any(|y| (r.x as i32..r.right() as i32).any(|x| near(x, y, rgb, tol)));
        for key in ADVANCED {
            let i = page.row_by_key(settings::page::COMPOSING, key).unwrap();
            let r = page.row_rect_of(i).unwrap();
            // after the label, or on its own line under the label when the label stands above
            // its control (a choice too long for the drop-down with a wider interface font)
            if let Some(above) = page.wrapped_for(key).map(|l| l.label_rows).filter(|&n| n > 0) {
                let top = page.row_rect_of(i - above).unwrap();
                let block = Rect::new(top.x, top.y, top.w, r.y - top.y);
                assert!(any(block, pal.on, 16), "{key} has its Advanced pill under its label");
                continue;
            }
            let label_end = r.x + mdshared_ui::settings::INLINE_CHILD_INDENT
                + Painter::new(&mut mdshared_text::Bitmap::new(1, 1), &mut gfx, 1.0).measure(Face::Ui, 13.5, &page.rows[i].label);
            assert!(any(Rect::new(label_end + 9.0, r.cy() - 8.0, 12.0, 16.0), pal.on, 16), "{key} has its Advanced pill");
            assert!(!any(Rect::new(label_end + 2.0, r.cy() - 5.0, 4.0, 10.0), pal.on, 8), "{key}: the pill keeps clear of its label");
        }
    }

    fn security_page() -> Page {
        let mut page = Page::new(false, settings::Account { email: "mail@kweb.ovh".into(), ..Default::default() });
        page.login = Some("mail@kweb.ovh".into());
        let cache = server::demo_identities();
        {
            let mut k = cache.lock().unwrap();
            k.demo = false;
            k.account = "mail@kweb.ovh".into();
            k.sec.checked = true;
            k.sec.cap = Some(crate::security::CAPABILITIES[0]);
            k.sec.password_session = true;
            k.sec.api_keys_available = true;
            k.sec.crypto_available = true;
        }
        page.srv = Some(cache);
        assert!(page.open_id(settings::page::SECURITY));
        page.server_ready = true;
        page.load();
        // a drop-down to open (the page has none of its own today)
        let mut rows = page.rows.clone();
        let at = rows.iter().position(|r| r.kind == "section" && r.label == "App passwords").unwrap() + 1;
        rows.insert(at, SettingRow { kind: "select".into(), key: "test.choice".into(), label: "Choice".into(),
            options: vec!["One".into(), "Two".into(), "Three".into(), "Four".into(), "Five".into()], ..Default::default() });
        page.set_form_rows(rows);
        page
    }

    /// `Page::draw_clear_of_popup`: with a drop-down or a template's menu open, every heading
    /// clear of the popup keeps its title where it was and its icon, on Composing, on
    /// Password & sign-in (whose overlay used to vanish with any popup), and on Message list and
    /// Reading. Message list opens "Delete action": its three long choices are a drop-down in any
    /// face, where the two of the search scope are segments in a narrow one (macOS's).
    #[test]
    fn page_overlays_keep_their_place_while_a_popup_is_open() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let (w, h) = (900u32, 2400u32);
        let pal = crate::ui::metrics::Colours::new(false).pal;
        for (name, opener) in [("composing", "writingLanguage"), ("composing", "server.tpl.edit:t1"), ("security", "test.choice"),
            (settings::page::MESSAGE_LIST, "deleteAction"), (settings::page::READING, "markAsReadDelay")] {
            let mut page = match name {
                "security" => security_page(),
                "composing" => page(),
                tab => {
                    let mut page = Page::new(false, settings::Account { email: "mail@kweb.ovh".into(), ..Default::default() });
                    assert!(page.open_id(tab));
                    page.load();
                    page
                }
            };
            let closed = paint(&mut page, &mut gfx, w, h, false);
            let before = headings(&page, &closed, w, &pal);
            let i = page.row_by_key(page.tab_id(), opener).unwrap();
            let fi = page.form_index(i).unwrap();
            let target = if opener.starts_with("server.tpl.") { page.form.slot_rect(fi, Slot::More) } else { page.form.control_rect(fi) };
            page.press(target.cx(), target.cy(), Mods::default(), 1);
            page.release(target.cx(), target.cy());
            assert!(page.dropdown_open(), "{opener} opens its popup");
            let open = paint(&mut page, &mut gfx, w, h, false);
            let cover = page.popup_cover(&mut Painter::new(&mut mdshared_text::Bitmap::new(w, h), &mut gfx, 1.0), page.form.body_rect())
                .expect("a popup is open");
            assert!(cover.w < page.form.body_rect().w, "{opener}: the popup's place is known");
            let after = headings(&page, &open, w, &pal);
            assert_eq!(before.len(), after.len());
            let mut icons = 0;
            for (b, a) in before.iter().zip(&after) {
                let title = Rect::new(b.1.x, b.1.y, 240.0, 19.0);
                let overlaps = title.x < cover.right() && cover.x < title.right() && title.y < cover.bottom() && cover.y < title.bottom();
                if overlaps { continue; }
                assert_eq!((&a.0, a.2), (&b.0, b.2), "{name}/{opener}: the {} heading's title moved", b.0);
                assert!(a.3 >= b.3.saturating_sub(2), "{name}/{opener}: the {} heading lost its icon", b.0);
                icons += usize::from(b.3 >= 6);
            }
            assert!(icons >= 2, "{name}/{opener}: headings with icons clear of the popup ({icons})");
        }
    }

    /// Privacy's Advanced tag stays while a drop-down elsewhere on the page is open.
    #[test]
    fn privacy_advanced_tag_stays_while_a_popup_is_open() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let (w, h) = (900u32, 2400u32);
        let pal = crate::ui::metrics::Colours::new(false).pal;
        let mut page = Page::new(false, settings::Account::default());
        assert!(page.open_id(settings::page::PRIVACY));
        page.load();
        let tag_ink = |page: &Page, bmp: &mdshared_text::Bitmap| {
            let i = page.row_by_key(settings::page::PRIVACY, "showAvatarsInJunk").expect("the Advanced row");
            let r = page.row_rect_of(i).unwrap();
            (r.y as i32..r.bottom() as i32).flat_map(|y| (r.x as i32 + 14..(r.right() - 120.0) as i32).map(move |x| (x, y)))
                .filter(|&(x, y)| close(pixel(bmp, w, x, y), pal.on, 10)).count()
        };
        let closed = paint(&mut page, &mut gfx, w, h, false);
        let before = tag_ink(&page, &closed);
        assert!(before > 20, "the tag is drawn ({before})");
        let i = page.row_by_key(settings::page::PRIVACY, crate::trust::POLICY_KEY).unwrap();
        let control = page.form.control_rect(page.form_index(i).unwrap());
        page.press(control.cx(), control.cy(), Mods::default(), 1);
        page.release(control.cx(), control.cy());
        assert!(page.dropdown_open());
        let open = paint(&mut page, &mut gfx, w, h, false);
        assert_eq!(tag_ink(&page, &open), before, "the Advanced tag stays while the drop-down is open");
    }

    #[test]
    fn replying_still_finds_the_signature_rows() {
        let _scope = settings::CacheScope::new();
        let mut page = page();
        page.search("replying");
        for key in ["signatureNewMailEnabled", "signatureReplyForwardEnabled", "signaturePosition", "signatureSeparatorEnabled"] {
            assert!(page.rows.iter().any(|r| r.key == key), "\"replying\" finds {key}");
        }
    }

    #[test]
    fn the_template_form_does_not_repeat_where_it_is_saved() {
        let _scope = settings::CacheScope::new();
        for synced in [false, true] {
            Settings::put(crate::device_sync::ENABLED, Some(json!(synced)));
            let mut page = page();
            server::button("server.tpl.edit:t1", page.srv.as_ref().unwrap());
            page.load();
            let head = page.rows.iter().find(|r| r.kind == "section" && r.label == "Edit template").unwrap();
            assert_eq!(page.section_desc(head), "", "synced={synced}");
            assert!(page.scope_notes.keys().all(|k| !k.starts_with("server.tpl.")), "synced={synced}");
            let templates = page.rows.iter().find(|r| r.kind == "section" && r.label == TEMPLATES).unwrap();
            assert!(page.section_desc(templates).ends_with("Saved in your account\u{2019}s Inbox metadata."));
        }
    }
}
