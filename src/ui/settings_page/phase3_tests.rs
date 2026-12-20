//! Settings consistency Phase 3 (flows M01-M18): one pattern per task on every page. Each test
//! here fails on the old, page-by-page behaviour.
use super::*;

fn ctrl() -> Mods { Mods { ctrl: true, ..Default::default() } }

/// Lays the page out as the window does (focus and Enter need its rows placed).
fn paint(p: &mut Page) {
    let mut gfx = crate::ui::settings_page::test_gfx();
    super::window_tests::draw_in_window(p, &mut gfx, 1280, 800, false, &Metrics::DEFAULT);
}

/// Focuses the text row `key` and types `text` into it, as the keyboard does.
fn type_into(p: &mut Page, key: &str, text: &str) {
    paint(p);
    let i = p.row_by_key(p.tab_id(), key).unwrap_or_else(|| panic!("{}: no field {key}", p.tab_id()));
    let id = p.control_id(i);
    assert!(p.form.focus_row(id), "{key}: focusable");
    p.outcome(Outcome::Changed { id, value: FormValue::Text(text.into()) });
}

/// M05: in every form, Enter in a field takes its text and writes nothing; Ctrl+S saves the
/// form as its own Save does; Escape on typed text asks before it closes. (Contacts' Enter
/// used to write the new address book at once; a folder's or a calendar's had no Ctrl+S.)
#[test]
fn m05_every_form_has_one_key_rule() {
    let _scope = settings::CacheScope::new();
    // the editors in the rows: an address book, a folder, a calendar
    let mut p = super::tests::white_boxes_fixture_page(settings::page::CONTACTS);
    assert!(p.contacts_action("contacts.manage.newBook").is_ok());
    type_into(&mut p, "server.book.newname", "Family");
    assert_eq!(p.key(&KeyName::Enter, Mods::default(), None), Act::Redraw, "Contacts: Enter writes nothing");
    assert!(p.contacts_view.draft_save().is_some());
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.book.create".into()), "Contacts: Ctrl+S is Create");
    assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::ReplaceInline(InlineEditorTarget::CloseContact));

    let mut p = super::tests::white_boxes_fixture_page(settings::page::FOLDERS);
    assert!(p.folders_editor(folders::Editor::NewFolder { choices: vec![], anchor: String::new(), parent: String::new(), name: String::new() }, folders::NEW_NAME));
    type_into(&mut p, folders::NEW_NAME, "Receipts");
    assert_ne!(p.key(&KeyName::Enter, Mods::default(), None), Act::Button("server.folder.create".into()), "Folders: Enter writes nothing");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.folder.create".into()), "Folders: Ctrl+S is Create");
    assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::ReplaceInline(InlineEditorTarget::CloseFolder));

    let mut p = super::tests::white_boxes_fixture_page(settings::page::CALENDAR);
    assert_eq!(p.calendar_open(calendar::Editor::Edit, "b"), Act::Redraw);
    type_into(&mut p, "server.cal.rename:b", "Office");
    let enter = p.key(&KeyName::Enter, Mods::default(), None);
    assert!(!matches!(enter, Act::CalendarSave(..)), "Calendar: Enter writes nothing ({enter:?})");
    assert!(p.calendar_draft_dirty());
    assert!(matches!(p.key(&KeyName::Char('s'), ctrl(), None), Act::CalendarSave(..)), "Calendar: Ctrl+S is Save");

    // the server forms: an address, a new app password
    let mut p = super::tests::white_boxes_fixture_page(settings::page::ACCOUNT);
    crate::server_settings::button("server.ident.new", p.srv.as_ref().unwrap());
    p.toggle_account_addresses();
    p.load();
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.ident.save".into()), "Account: Ctrl+S is the address's Save");
    let mut p = super::tests::white_boxes_fixture_page(settings::page::SECURITY);
    crate::server_settings::button("server.sec.app.new", p.srv.as_ref().unwrap());
    p.load();
    type_into(&mut p, "server.sec.app.desc", "Tablet");
    assert_ne!(p.key(&KeyName::Enter, Mods::default(), None), Act::Button("server.sec.app.create".into()), "Security: Enter writes nothing");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.sec.app.create".into()), "Security: Ctrl+S is Create");
    // a held key saves once
    assert_eq!(p.key_with_repeat(&KeyName::Char('s'), ctrl(), None, true), Act::None);
}

/// The pages that edit in their rows are told by the registry how to save, discard and
/// refocus their editor: a page whose rows hold an editor without that entry would lose its
/// unsaved-changes question (GAPS: dispatch outside the registry).
#[test]
fn every_page_with_an_editor_in_its_rows_has_its_registry_entry() {
    for id in [settings::page::CONTACTS, settings::page::FOLDERS, settings::page::CALENDAR] {
        assert!(registry::spec(id).inline.is_some(), "{id}");
    }
    let orders: Vec<u8> = registry::SPECS.iter().filter_map(|s| s.inline.map(|i| i.order)).collect();
    let mut unique = orders.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), orders.len(), "one saving place per page");
}

/// L03: every page's header has its title and one purpose sentence (General and
/// Troubleshooting had none).
#[test]
fn l03_every_page_says_what_it_is_for() {
    for s in registry::SPECS {
        assert!(s.subtitle.ends_with('.') && s.subtitle.len() > 20, "{}: {:?}", s.id, s.subtitle);
    }
}

/// L02: the same command has the same word on every page: Set as default (not Make default),
/// Retry (not Try again), and an empty list is a full sentence.
#[test]
fn l02_one_word_per_command() {
    let sources = [include_str!("../assistant_settings.rs"), include_str!("vacation.rs"), include_str!("contacts.rs"),
        include_str!("calendar.rs"), include_str!("../../server_settings.rs"), include_str!("../../security.rs")];
    for src in sources {
        for word in ["\"Make default\"", "\"Try again\""] {
            assert!(!src.contains(word), "{word} is still a Settings word");
        }
        // "No address books yet." as "No templates yet.": an empty list is a sentence
        for line in src.lines().filter(|l| l.contains("\"No ") && l.contains(" yet\"")) {
            panic!("an empty list without its full stop: {}", line.trim());
        }
    }
}

/// Item 11 (owner, 2026-12-16): an email template is written in its own editor, as a filter is:
/// the page is only the editor in its panel, with a × and Escape for the way back (both its
/// Cancel, asking first when typed), Ctrl+S its Save; Delete stays in the list row's ⋯ menu.
/// (The template form used to open inside the Composing page, under the list.)
#[test]
fn item11_a_template_has_its_own_editor_like_a_filter() {
    let _scope = settings::CacheScope::new();
    let mut p = super::composing::tests::page();
    assert!(p.rows.iter().any(|r| r.label == "Writing"), "the page, before");
    crate::server_settings::button("server.tpl.edit:t1", p.srv.as_ref().unwrap());
    p.load();
    assert!(p.template_editor_open());
    assert_eq!(p.rows.first().map(|r| r.key.as_str()), Some(composing::EDITOR_HEADING));
    assert!(!p.rows.iter().any(|r| r.kind == "section" && r.key != composing::EDITOR_HEADING), "nothing of the page around the editor");
    assert!(p.rows.iter().any(|r| r.key == "server.tpl.name") && p.rows.iter().any(|r| r.key == "server.tpl.create"));
    paint(&mut p);
    // the × at its heading, pressed where it shows
    let close = p.editor_close;
    assert!(close.w > 0.0, "the × is drawn");
    let heading = p.row_rect_of(0).unwrap();
    assert!(close.right() <= heading.right() + 0.5 && close.x > heading.cx(), "at the heading's right ({close:?} in {heading:?})");
    p.press(close.cx(), close.cy(), Mods::default(), 1);
    assert_eq!(p.release(close.cx(), close.cy()), Act::Button(composing::CANCEL.into()));
    assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::Button(composing::CANCEL.into()));
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.tpl.create".into()));
    // Cancel: back to the list, the template's row focused
    crate::server_settings::button(composing::CANCEL, p.srv.as_ref().unwrap());
    p.load();
    assert!(!p.template_editor_open() && p.rows.iter().any(|r| r.label == "Writing"));
    paint(&mut p);
    let row = p.row_by_key(settings::page::COMPOSING, "server.tpl.edit:t1").expect("the template's row");
    assert_eq!(p.form.focus_id(), p.form_id(row), "the keyboard is back on the template it opened");
    // Delete is still the row's ⋯ menu item, asked about by the one dialog
    assert!(composing::more_items(&p.rows[row]).is_some());
}

/// M06: back from the filter editor, the list keeps the filter in view and the keyboard on it
/// (it used to start again at the top, the first category focused).
#[test]
fn m06_closing_the_filter_editor_returns_to_its_filter() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    let m = super::window_tests::window_metrics("medium");
    let mut p = super::tests::white_boxes_fixture_page(settings::page::FILTERS);
    super::window_tests::draw_in_window(&mut p, &mut gfx, 520, 480, false, &m);
    crate::server_settings::button("server.rule.edit:disk", p.srv.as_ref().unwrap());
    p.load();
    assert!(p.filter_editor_open());
    super::window_tests::draw_in_window(&mut p, &mut gfx, 520, 480, false, &m);
    crate::server_settings::button("server.rule.close", p.srv.as_ref().unwrap());
    p.load();
    assert!(!p.filter_editor_open());
    super::window_tests::draw_in_window(&mut p, &mut gfx, 520, 480, false, &m);
    let row = p.rows.iter().position(|r| r.kind == "rule" && r.key == "disk").expect("the filter");
    assert_eq!(p.form.focus_id(), p.form_id(row), "the keyboard is on the filter it edited");
    let (rect, body) = (p.row_rect_of(row).unwrap(), p.form.body_rect());
    assert!(rect.y >= body.y - 0.5 && rect.bottom() <= body.bottom() + 0.5, "the filter {rect:?} is in view {body:?}");
}

/// The template editor in the real window, smallest and wide, light and dark, 100% and 200%
/// text: no label cut short or under its control, and its × drawn.
#[test]
fn item11_the_template_editor_fits_every_window() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    for (w, h) in [(520u32, 480u32), (1280, 800)] {
        for dark in [false, true] {
            for font in ["medium", "huge"] {
                let m = super::window_tests::window_metrics(font);
                let mut p = super::composing::tests::page();
                crate::server_settings::button("server.tpl.edit:t1", p.srv.as_ref().unwrap());
                p.load();
                super::window_tests::draw_in_window(&mut p, &mut gfx, w, h, dark, &m);
                assert!(p.template_editor_open() && p.editor_close.w > 0.0, "{w}x{h} {font}: the editor and its ×");
                let problems = super::window_tests::label_problems(&p, &mut gfx, (w, h));
                assert!(problems.is_empty(), "{w}x{h} {font} dark {dark}: {problems:?}");
            }
        }
    }
}

/// M02: "New …" (or "Add …" for something that exists already) is the first row of its list's
/// box, its noun kept, on every list page built from rows (templates and addresses were the
/// last row; AI Assistant's narrow list said only "Add").
#[test]
fn m02_new_is_the_first_row_of_its_box() {
    let _scope = settings::CacheScope::new();
    let first_after = |p: &Page, key: &str| {
        let i = p.rows.iter().position(|r| r.key == key).unwrap_or_else(|| panic!("{}: no {key}", p.tab_id()));
        let section = p.rows[..i].iter().rposition(|r| r.kind == "section").expect("its section");
        assert_eq!(i, section + 1, "{}: {key} is not the first row of {:?}", p.tab_id(), p.rows[section].label);
        p.rows[i].text.clone()
    };
    let p = super::tests::white_boxes_fixture_page(settings::page::FOLDERS);
    assert_eq!(first_after(&p, folders::NEW_FOLDER), "New folder");
    assert_eq!(first_after(&p, folders::NEW_TAG), "New tag");
    let p = super::tests::white_boxes_fixture_page(settings::page::CONTACTS);
    assert_eq!(first_after(&p, "contacts.manage.newBook"), "New address book");
    let p = super::tests::white_boxes_fixture_page(settings::page::SECURITY);
    assert_eq!(first_after(&p, "server.sec.app.new"), "New app password");
    let p = super::composing::tests::page();
    assert_eq!(first_after(&p, composing::NEW), "New template");
    let mut p = super::tests::white_boxes_fixture_page(settings::page::ACCOUNT);
    p.toggle_account_addresses();
    p.load();
    // on Account the list opens under its "Your addresses" row: Add is the list's first row
    let add = p.rows.iter().position(|r| r.key == "server.ident.new").expect("Add address");
    assert_eq!(p.rows[add - 1].key, super::account::ADDRESSES);
    assert_eq!(p.rows[add].text, "Add address");
    let s = crate::assistant::config::Settings::default();
    let view = crate::ui::assistant_settings::View { tab: crate::ui::assistant_settings::Tab::Connections, selected: None, all: false };
    let rows = crate::ui::assistant_settings::rows(&s, &view);
    assert!(rows.iter().any(|r| r.key == crate::ui::assistant_settings::ADD && r.text == "Add connection"), "the noun at every width");
}

/// M03: a row's actions are a visible Edit (or Rename) and a ⋯ menu whose red Delete comes
/// last: a tag (only a menu before), a folder (Delete was neither red nor last), an address
/// book, a template, an address.
#[test]
fn m03_rows_show_edit_and_a_menu_with_a_red_delete_last() {
    use mdshared_ui::menu::Item;
    let _scope = settings::CacheScope::new();
    let p = super::tests::white_boxes_fixture_page(settings::page::FOLDERS);
    let tag = p.rows.iter().find(|r| r.kind == "tag-card").expect("a tag");
    let controls = p.folder_controls(tag).expect("its controls");
    assert_eq!(controls, mdshared_ui::settings::RowControls::new().button("Edit")
        .more_items_full(vec![Item::new((), "Delete tag\u{2026}").icon(crate::ui::icons::DELETE).danger()]));
    let folder = p.rows.iter().find(|r| r.kind == "folder-card" && r.key == "folder.counter:c").expect("a folder of its own");
    let items = folders::more_items(folder);
    assert_eq!(items.last(), Some(&Item::new((), "Delete folder\u{2026}").icon(crate::ui::icons::DELETE).danger()));
    let p = super::tests::white_boxes_fixture_page(settings::page::CONTACTS);
    let book = p.rows.iter().find(|r| r.key == "bookset:work").unwrap();
    assert_eq!(contacts::more_items(book).last(), Some(&Item::new((), "Delete address book\u{2026}").icon(crate::ui::icons::DELETE).danger()));
    let p = super::composing::tests::page();
    let template = p.rows.iter().find(|r| r.key == "server.tpl.edit:t1").unwrap();
    assert_eq!(composing::more_items(template).and_then(|i| i.last().cloned()),
        Some(Item::new(0, "Delete\u{2026}").icon(crate::ui::icons::DELETE).danger()));
}

/// M15: a press's progress words name what it does: Restore requests a restore, Load more
/// loads, Copy copies (the page says "Address copied."), and only a write says Saving… and
/// Saved. (Every server job said Saving… and Not saved.)
#[test]
fn m15_progress_words_name_the_real_action() {
    use crate::server_settings::JobWords;
    let restore = JobWords::of("server.restore:12");
    assert_eq!((restore.running, restore.done, restore.failed), ("Requesting the restore\u{2026}", "Restore requested.", "Not restored"));
    let more = JobWords::of("server.recover.more");
    assert_eq!((more.running, more.done), ("Loading more\u{2026}", ""));
    for quiet in ["server.masked.copy:m1", "server.masked.open:m1", "server.masked.next"] {
        let w = JobWords::of(quiet);
        assert!(w.running.is_empty() && w.done.is_empty(), "{quiet} says nothing of saving");
    }
    assert_eq!(JobWords::of("server.cal.default:b"), JobWords::SAVE);
    let view = include_str!("../window/settings_view.rs");
    assert!(view.contains("JobWords::of(k)") && !view.contains("tab == crate::settings::page::RECOVERY => String::new()"));
}

/// M07: invalid input is shown beside its field, the typed text kept, nothing written: the
/// custom accent too (it took "rubbish" and fell back to the theme's accent in silence).
#[test]
fn m07_a_wrong_custom_colour_is_said_beside_its_field() {
    let _scope = settings::CacheScope::new();
    Settings::put(settings::ACCENT_KEY, Some(json!("custom")));
    Settings::put(settings::ACCENT_CUSTOM_KEY, Some(json!("#0f7b5f")));
    let mut p = Page::new(false, settings::Account::default());
    assert!(p.open_id(settings::page::APPEARANCE));
    let i = p.rows.iter().position(|r| r.key == settings::ACCENT_CUSTOM_KEY).expect("the custom colour field");
    assert_eq!(p.apply(i as u32, FormValue::Text("rubbish".into())), Act::Redraw);
    assert!(p.field_error(settings::ACCENT_CUSTOM_KEY).is_some_and(|m| m.contains("#0f7b5f")));
    let i = p.rows.iter().position(|r| r.key == settings::ACCENT_CUSTOM_KEY).unwrap();
    assert_eq!(p.rows[i].text, "rubbish", "the typed text stays");
    assert_eq!(settings::str_pref(settings::ACCENT_CUSTOM_KEY, ""), "#0f7b5f", "nothing written");
    assert!(matches!(p.apply(i as u32, FormValue::Text("#112233".into())), Act::Applied(_)));
    assert_eq!(p.field_error(settings::ACCENT_CUSTOM_KEY), None);
}

/// M02 (Calendar, Filters): New calendar and New filter are the first row after their list's
/// heading, the form's own button rows ("Create a …" / "New …"), as every list page's New
/// (Calendar's was a button the page painted in its own heading, Filters' a toolbar beside a
/// "Your filters" title that was itself a button row).
#[test]
fn m02_new_calendar_and_new_filter_are_the_first_row_of_their_box() {
    let _scope = settings::CacheScope::new();
    for (tab, heading, key, label, text) in [
        (settings::page::CALENDAR, "Your calendars  \u{b7}  3", calendar::NEW, "Create a calendar", "New calendar"),
        (settings::page::FILTERS, "Your filters  \u{b7}  5", filters::NEW, "Create a filter", "New filter"),
    ] {
        let mut p = super::tests::white_boxes_fixture_page(tab);
        for drawn in [false, true] {
            if drawn { paint(&mut p); }
            let i = p.rows.iter().position(|r| r.key == key).unwrap_or_else(|| panic!("{tab}: no {key}"));
            let section = p.rows[..i].iter().rposition(|r| !r.kind.starts_with("wrapped-")).expect("a row before it");
            assert_eq!((p.rows[section].kind.as_str(), p.rows[section].label.as_str()), ("section", heading), "{tab}: {key} right after its heading");
            assert_eq!((p.rows[i].kind.as_str(), p.rows[i].label.as_str(), p.rows[i].text.as_str()), ("button", label, text), "{tab}");
            assert!(p.rows.iter().all(|r| r.kind != "calendar-heading"), "{tab}: no heading of the page's own");
        }
    }
}

/// M03 (Calendar, Filters): every calendar and filter row shows its Edit and ⋯ without a
/// hover, inside its card, Edit before ⋯ before the switch at the right; on the name's line
/// only while the name keeps 90 px, else on a line of their own under it (a filter's with its
/// switch); never over the name or the switch. In the real window, smallest and wide, light and dark, 100% and 200% text.
/// (Calendar showed a strip of icons only on hover; Filters an icon strip on hover.)
#[test]
fn m03_calendar_and_filter_rows_show_edit_and_more_without_a_hover() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    let mut failures = Vec::new();
    for (w, h) in [(520u32, 480u32), (1280, 800)] {
        for dark in [false, true] {
            for font in ["medium", "huge"] {
                for tab in [settings::page::CALENDAR, settings::page::FILTERS] {
                    let m = super::window_tests::window_metrics(font);
                    let mut p = super::tests::white_boxes_fixture_page(tab);
                    let pal = crate::ui::metrics::Colours::new(dark).pal;
                    let mut bmp = super::window_tests::draw_in_window(&mut p, &mut gfx, w, h, dark, &m);
                    let case = format!("{tab} {w}x{h} {font} dark {dark}");
                    let kind = if tab == settings::page::CALENDAR { "calendar-card" } else { "rule" };
                    let mut checked = 0;
                    // every row in the box, each scrolled into view in turn: its name's line, then
                    // its last line (a narrow card's buttons)
                    let keys: Vec<String> = p.rows.iter().filter(|r| r.kind == kind).map(|r| r.key.clone()).collect();
                    for key in keys {
                        let at = |p: &Page| p.rows.iter().position(|r| r.kind == kind && r.key == key).unwrap();
                        let i = at(&p);
                        super::window_tests::scroll_into_view(&mut p, &mut bmp, &mut gfx, w, h, &pal, &m, i);
                        let i = at(&p);
                        let last = i + p.rows[i + 1..].iter().take_while(|r| r.kind.contains("space") || r.kind == "wrapped-help").count();
                        super::window_tests::scroll_into_view(&mut p, &mut bmp, &mut gfx, w, h, &pal, &m, last);
                        let i = at(&p);
                        let body = p.form.body_rect();
                        let (buttons, card, name_x) = if tab == settings::page::CALENDAR {
                            (p.calendar_buttons(i), p.calendar_card_rect(i), p.calendar_name_x(i))
                        } else {
                            (p.filter_buttons(i), p.filter_card_rect(i), p.filter_name_x(i))
                        };
                        let (Some((edit, more, switch)), Some(card), Some(name_x)) = (buttons, card, name_x) else {
                            failures.push(format!("{case}: {key}: Edit, ⋯ or its card not drawn without a hover"));
                            continue;
                        };
                        let head = p.row_rect_of(i).unwrap();
                        let inside = |r: Rect| r.y >= body.y - 0.5 && r.bottom() <= body.bottom() + 0.5;
                        if !(inside(head) && inside(edit) && inside(more)) { continue; }
                        checked += 1;
                        for (name, r) in [("Edit", edit), ("⋯", more)] {
                            if r.x < card.x || r.right() > card.right() || r.y < card.y || r.bottom() > card.bottom() + 0.5 {
                                failures.push(format!("{case}: {key}: {name} {r:?} outside its card {card:?}"));
                            }
                        }
                        if !(edit.right() <= more.x && (edit.cy() - more.cy()).abs() < 0.5) { failures.push(format!("{case}: {key}: Edit {edit:?} then ⋯ {more:?}")); }
                        if (switch.right() - (card.right() - mdshared_ui::settings::INLINE_ROW_PAD_X)).abs() > 0.5 { failures.push(format!("{case}: {key}: the switch {switch:?} not at the right of {card:?}")); }
                        let on_name_line = (edit.cy() - head.cy()).abs() < 0.5;
                        if on_name_line {
                            // the name keeps its room before Edit, and ⋯ ends before the switch
                            if edit.x - 6.0 - 4.0 - name_x < 90.0 - 0.5 { failures.push(format!("{case}: {key}: the name has {} px before Edit {edit:?}", edit.x - 10.0 - name_x)); }
                            if more.right() > switch.x - 8.0 { failures.push(format!("{case}: {key}: ⋯ {more:?} runs into the switch {switch:?}")); }
                        } else if edit.y < head.bottom() - 1.0 {
                            failures.push(format!("{case}: {key}: Edit {edit:?} not under the name's line {head:?}"));
                        } else if tab == settings::page::FILTERS {
                            // a narrow filter card's foot line: Edit, ⋯, then the switch (its name
                            // has its line to itself and wraps whole)
                            if (switch.cy() - edit.cy()).abs() > 1.0 || more.right() > switch.x - 8.0 {
                                failures.push(format!("{case}: {key}: Edit {edit:?}, ⋯ {more:?} and the switch {switch:?} not on one foot line"));
                            }
                        } else if edit.y < switch.bottom() {
                            failures.push(format!("{case}: {key}: Edit {edit:?} not under the switch {switch:?}"));
                        }
                    }
                    if checked == 0 { failures.push(format!("{case}: no row in view to check")); }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// M03: a calendar's ⋯ menu is Default reminders…, Change colour…, Set as default (not for the
/// default), Move up and Move down (enabled where it can go), then the red Delete calendar… last (not for
/// the default); a filter's is Move up and Move down (enabled where it can go), then the red
/// Delete filter… last. The page's own steps act through `row_menu_key`, the rest are the
/// row's buttons (Delete through the shared dialog).
#[test]
fn m03_row_menus_list_their_steps_with_the_red_delete_last() {
    let _scope = settings::CacheScope::new();
    let mut p = super::tests::white_boxes_fixture_page(settings::page::CALENDAR);
    paint(&mut p);
    let cards: Vec<(String, bool)> = p.rows.iter().filter(|r| r.kind == "calendar-card")
        .map(|r| (r.key.strip_prefix("calset:").unwrap().to_string(), r.index == 1)).collect();
    assert_eq!(cards, [("a".to_string(), true), ("b".into(), false), ("c".into(), false)]);
    for (n, (id, default)) in cards.iter().enumerate() {
        let menu = p.calendar_menu(id);
        let mut want = vec![
            (format!("calendar.menu.reminders:{id}"), "Default reminders\u{2026}", true, false),
            (format!("calendar.menu.colour:{id}"), "Change colour\u{2026}", true, false),
        ];
        if !default { want.push((format!("server.cal.default:{id}"), "Set as default", true, false)); }
        // Move up and Move down always, unavailable where they cannot apply (as a filter's)
        want.push((format!("calendar.menu.up:{id}"), "Move up", n > 0, false));
        want.push((format!("calendar.menu.down:{id}"), "Move down", n + 1 < cards.len(), false));
        if !default { want.push((format!("server.cal.delete:{id}"), "Delete calendar\u{2026}", true, true)); }
        assert_eq!(menu.iter().map(|(k, l, _, e, d)| (k.clone(), *l, *e, *d)).collect::<Vec<_>>(), want, "calendar {id}");
        let red: Vec<_> = menu.iter().filter(|(.., danger)| *danger).collect();
        assert!(red.len() == usize::from(!default) && (red.is_empty() || menu.last().unwrap().4), "calendar {id}: the red delete is last, and only one");
    }
    // the page's own steps: the colour editor, the order (Move down of the first)
    assert_eq!(p.row_menu_key("calendar.menu.colour:b"), Some(Act::Redraw));
    assert_eq!(p.calendar_editor(), Some((calendar::Editor::Color, "b")));
    p.calendar_cancel_editor();
    assert!(matches!(p.row_menu_key("calendar.menu.down:a"), Some(Act::CalendarSave(k, _)) if k == "server.cal.order"));
    // the rest are the row's buttons: Delete is asked by the shared dialog
    assert_eq!(p.row_menu_key("server.cal.delete:b"), None);
    assert!(p.delete_question("server.cal.delete:b", false).is_some());

    let p = super::tests::white_boxes_fixture_page(settings::page::FILTERS);
    let rules: Vec<String> = p.rows.iter().filter(|r| r.kind == "rule").map(|r| r.key.clone()).collect();
    assert!(rules.len() >= 3);
    for (n, id) in rules.iter().enumerate() {
        let menu: Vec<_> = p.filter_menu(id).into_iter().map(|(k, l, _, enabled, danger)| (k, l, enabled, danger)).collect();
        assert_eq!(menu, [
            (format!("server.rule.up:{id}"), "Move up", n > 0, false),
            (format!("server.rule.down:{id}"), "Move down", n + 1 < rules.len(), false),
            (format!("server.rule.delete:{id}"), "Delete filter\u{2026}", true, true),
        ], "filter {id}");
    }
}

/// M03: the keyboard reaches every row's Edit and menu: on a focused filter Enter is Edit and
/// Shift+F10 its ⋯ menu; on a focused calendar Left and Right move between Edit and ⋯, Enter
/// presses the ringed one, Shift+F10 is the menu and Delete asks (the default is kept); Alt+Up
/// and Alt+Down still move both.
#[test]
fn m03_the_keyboard_reaches_edit_and_the_row_menu() {
    let _scope = settings::CacheScope::new();
    let shift = Mods { shift: true, ..Default::default() };
    let alt = Mods { alt: true, ..Default::default() };
    let mut p = super::tests::white_boxes_fixture_page(settings::page::FILTERS);
    paint(&mut p);
    let i = p.rows.iter().position(|r| r.kind == "rule").unwrap();
    let id = p.rows[i].key.clone();
    assert!(p.form.focus_row(p.control_id(i)));
    assert_eq!(p.key(&KeyName::Enter, Mods::default(), None), Act::Button(format!("server.rule.edit:{id}")));
    assert_eq!(p.key(&KeyName::F(10), shift, None), Act::Button(format!("{}{id}", filters::MORE)));
    assert_eq!(p.key_with_repeat(&KeyName::F(10), shift, None, true), Act::None, "a held key opens it once");
    assert_eq!(p.key(&KeyName::Down, alt, None), Act::Button(format!("server.rule.down:{id}")));
    assert_eq!(p.key(&KeyName::Delete, alt, None), Act::Button(format!("server.rule.delete:{id}")));

    let mut p = super::tests::white_boxes_fixture_page(settings::page::CALENDAR);
    paint(&mut p);
    let focus = |p: &mut Page, key: &str| {
        let i = p.rows.iter().position(|r| r.key == key).unwrap();
        assert!(p.form.focus_row(p.control_id(i)));
    };
    focus(&mut p, "calset:b");
    assert_eq!(p.key(&KeyName::F(10), shift, None), Act::Button(format!("{}b", calendar::MORE)));
    assert_eq!(p.key(&KeyName::Right, Mods::default(), None), Act::Redraw);
    assert_eq!(p.key(&KeyName::Enter, Mods::default(), None), Act::Button(format!("{}b", calendar::MORE)), "Right rings ⋯");
    assert_eq!(p.key(&KeyName::Left, Mods::default(), None), Act::Redraw);
    assert_eq!(p.key(&KeyName::Delete, Mods::default(), None), Act::Button("server.cal.delete:b".into()));
    focus(&mut p, "calset:a");
    assert_eq!(p.key(&KeyName::Delete, Mods::default(), None), Act::Redraw, "the default calendar is not deleted");
    assert!(matches!(p.key(&KeyName::Down, alt, None), Act::CalendarSave(k, _) if k == "server.cal.order"));
    let token = p.calendar_save_token().unwrap();
    p.calendar_save_finished(&token, &Ok(()));
    focus(&mut p, "calset:b");
    assert_eq!(p.key(&KeyName::Enter, Mods::default(), None), Act::Redraw, "Enter on the ringed Edit");
    assert_eq!(p.calendar_editor(), Some((calendar::Editor::Edit, "b")));
}

/// Review B1: a delete in Contacts ends only the editor of what it deleted. A new address book
/// typed ("Family") stays, typed and unsaved, through another book's delete and a category's
/// Remove (the answer used to close whatever editor was open and drop its name); the editor of
/// the book deleted goes with it.
#[test]
fn b1_a_contacts_delete_keeps_the_draft_of_another_item() {
    let _scope = settings::CacheScope::new();
    let mut p = super::contacts::tests::page();
    assert!(p.contacts_action("contacts.manage.newBook").is_ok());
    type_into(&mut p, "server.book.newname", "Family");
    let field = |p: &Page| p.rows.iter().find(|r| r.key == "server.book.newname").map(|r| r.text.clone());
    // another book deleted, as the dialog's answer runs it
    let write = p.contacts_confirmed_write("server.book.delete:work", None).expect("the delete");
    let save = p.contacts_write_started(&write);
    assert_eq!(p.contacts_view.draft_save(), Some("server.book.create"), "still unsaved while the delete runs (a leave asks)");
    p.contacts_write_finished(&save, "Address books updated.", true, false, false);
    assert!(p.contacts_view.editing(), "the new book's editor stays");
    assert_eq!(p.contacts_view.draft_save(), Some("server.book.create"), "and its name is still unsaved");
    assert_eq!(field(&p).as_deref(), Some("Family"));
    // a category removed: the same
    let (_, _, verb, state) = p.contacts_delete_question("contacts.manage.remove:Family").unwrap().unwrap();
    assert_eq!(verb, "Remove");
    let write = p.contacts_confirmed_write("contacts.manage.remove:Family", state.as_deref()).expect("the Remove");
    let save = p.contacts_write_started(&write);
    p.contacts_write_finished(&save, "Removed from 2 contacts.", true, true, false);
    assert_eq!(field(&p).as_deref(), Some("Family"), "the typed name survives a Remove");
    assert_eq!(p.contacts_view.draft_save(), Some("server.book.create"));
    // the editor of the book deleted goes with it, its typing too
    p.discard_editor(&InlineEditorTarget::CloseContact);
    assert!(p.contacts_action("server.book.rename:work").is_ok());
    type_into(&mut p, "server.book.rename:work", "Office");
    let write = p.contacts_confirmed_write("server.book.delete:work", None).expect("the delete");
    let save = p.contacts_write_started(&write);
    p.contacts_write_finished(&save, "Could not delete", false, false, false);
    assert_eq!(p.contacts_view.draft_save(), Some("contacts.manage.save"), "a refused delete keeps the rename");
    let write = p.contacts_confirmed_write("server.book.delete:work", None).expect("the delete");
    let save = p.contacts_write_started(&write);
    p.contacts_write_finished(&save, "Address books updated.", true, false, false);
    assert!(!p.contacts_view.editing() && p.contacts_view.draft_save().is_none(), "the deleted book's editor is gone");
    // the editor's own Save still closes it when it goes through
    assert!(p.contacts_action("contacts.manage.newBook").is_ok());
    type_into(&mut p, "server.book.newname", "Friends");
    let Ok(Some(write)) = p.contacts_action("server.book.create") else { panic!("the Create") };
    let save = p.contacts_write_started(&write);
    assert_eq!(p.contacts_view.draft_save(), None, "its own save is on its way");
    p.contacts_write_finished(&save, "Address books updated.", true, false, false);
    assert!(!p.contacts_view.editing());
}

/// Review S3: deleting the item being edited ends its editor (it used to stay, open on nothing,
/// still counted unsaved); deleting another keeps it. A folder's subtree counts: renaming
/// Clients, then deleting Projects (its parent).
#[test]
fn s3_a_delete_ends_only_the_editor_of_what_it_deleted() {
    let _scope = settings::CacheScope::new();
    let mut p = super::tests::white_boxes_fixture_page(settings::page::FOLDERS);
    assert!(p.folders_editor(folders::Editor::RenameFolder { id: "c".into(), name: "Clients".into() }, "server.folder.rename:c"));
    type_into(&mut p, "server.folder.rename:c", "Customers");
    p.flush_deferred();
    assert_eq!(p.folder_draft_save(), Some(folders::SAVE));
    p.forget_deleted_folders(&["a".into()]);
    assert_eq!(p.folder_draft_save(), Some(folders::SAVE), "another folder's delete keeps the rename");
    p.forget_deleted_folders(&["p".into(), "c".into()]);
    assert!(p.folders_view.editor.is_none() && p.folder_draft_save().is_none(), "the parent's delete ends the subfolder's rename");
    assert!(!p.has_unsaved(), "nothing invisible is left to save");
    // a new subfolder under the folder deleted goes too
    assert!(p.folders_editor(folders::Editor::NewFolder { choices: vec![], anchor: "p".into(), parent: "p".into(), name: String::new() }, folders::NEW_NAME));
    type_into(&mut p, folders::NEW_NAME, "Drafts 2027");
    p.forget_deleted_folders(&["p".into(), "c".into()]);
    assert!(p.folders_view.editor.is_none());
    // a tag: its own editor ends, another tag's delete keeps it
    let login = p.login.clone().unwrap();
    let mut defs = vec![];
    crate::tags::add_path(&mut defs, "Clients", "blue").unwrap();
    crate::tags::add_path(&mut defs, "Receipts", "green").unwrap();
    crate::tags::save_for(&login, &defs);
    let defs = crate::tags::defs_for(&login);
    let id = |label: &str| defs.iter().find(|t| t.label == label).unwrap().id.clone();
    let (clients, receipts) = (id("Clients"), id("Receipts"));
    p.load();
    assert!(p.folders_editor(folders::Editor::EditTag { id: clients.clone(), name: "Clients".into(), colour: "blue".into() }, &format!("tag.rename:{clients}")));
    type_into(&mut p, &format!("tag.rename:{clients}"), "Customers");
    p.flush_deferred();
    p.forget_deleted_tag(&receipts);
    assert_eq!(p.folder_draft_save(), Some(folders::SAVE), "another tag's delete keeps the edit");
    p.forget_deleted_tag(&clients);
    assert!(p.folders_view.editor.is_none(), "the tag's delete ends its editor");
    // a calendar: the same
    let mut p = super::tests::white_boxes_fixture_page(settings::page::CALENDAR);
    assert_eq!(p.calendar_open(calendar::Editor::Edit, "b"), Act::Redraw);
    type_into(&mut p, "server.cal.rename:b", "Office");
    p.flush_deferred();
    p.forget_deleted("server.cal.delete:c");
    assert!(p.calendar_draft_dirty(), "another calendar's delete keeps the rename");
    p.forget_deleted("server.cal.delete:b");
    assert!(!p.calendar_editing() && !p.calendar_draft_dirty(), "the calendar's delete ends its editor");
}

/// Puts the keyboard on row `key` of the page shown, as Tab or a click does.
fn focus(p: &mut Page, key: &str) {
    paint(p);
    let i = p.row_by_key(p.tab_id(), key).unwrap_or_else(|| panic!("{}: no row {key}", p.tab_id()));
    let id = p.form_id(i).unwrap_or_else(|| panic!("{key}: no control"));
    assert!(p.form.focus_row(id), "{key}: focusable");
}

/// Applies what the page queued for the window (a server field's text, the field's own typing
/// too), as `settings_act` does before the press that came with it; returns the edits' keys.
fn apply_queued(p: &mut Page) -> Vec<String> {
    let cache = p.srv.clone().unwrap();
    let mut keys = vec![];
    p.flush_deferred();
    for act in p.take_deferred() {
        let Act::Server(key, value) = act else { panic!("not an edit: {act:?}") };
        crate::server_settings::edit(&key, &value, &cache);
        keys.push(key);
    }
    p.load();
    keys
}

/// Review B2: with two forms open, Ctrl+S saves the form the keyboard is in. New app password
/// named, then New API key typed into: Ctrl+S used to create the app password (checked
/// first), and an open New masked address won over both. With the keyboard outside every form
/// it saves only when one form is open.
#[test]
fn b2_ctrl_s_saves_the_form_the_keyboard_is_in() {
    let _scope = settings::CacheScope::new();
    let mut p = super::tests::white_boxes_fixture_page(settings::page::SECURITY);
    let cache = p.srv.clone().unwrap();
    { let mut k = cache.lock().unwrap(); (k.masked_state, k.masked_shown) = (1, true); }
    let press = |p: &mut Page, key: &str| { assert!(crate::server_settings::button(key, p.srv.as_ref().unwrap()).is_none(), "{key} only opens"); p.load(); };
    press(&mut p, "server.sec.app.new");
    type_into(&mut p, "server.sec.app.desc", "Tablet");
    press(&mut p, "server.sec.key.new");
    type_into(&mut p, "server.sec.key.desc", "Backup");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.sec.key.create".into()), "the API key the keyboard is in");
    // its typing goes first, then the one Save
    assert_eq!(apply_queued(&mut p), ["server.sec.app.desc", "server.sec.key.desc"], "in the order typed");
    assert_eq!(cache.lock().unwrap().sec.key_desc, "Backup");
    focus(&mut p, "server.sec.app.desc");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.sec.app.create".into()), "back in the app password");
    apply_queued(&mut p);
    // a New masked address open too: it does not win over the form the keyboard is in
    press(&mut p, "server.masked.new");
    assert!(cache.lock().unwrap().masked_create_open);
    focus(&mut p, "server.sec.key.desc");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.sec.key.create".into()));
    focus(&mut p, "server.masked.newsite");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.masked.create".into()));
    // a form's own button counts as in it
    focus(&mut p, "server.sec.app.create");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.sec.app.create".into()));
    // outside every form with three open: nothing is guessed
    focus(&mut p, "server.sec.pw.open");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Redraw);
    // only one open: that one
    press(&mut p, "server.sec.key.cancel");
    press(&mut p, "server.masked.cancel");
    focus(&mut p, "server.sec.pw.open");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.sec.app.create".into()));
}

/// Review S1: Ctrl+S right after typing, the keyboard still in the field: the field's edit is
/// queued first and the form's Save follows once. The out-of-office message's first edit used
/// to be read from the server cache before the window applied it, so nothing was saved.
#[test]
fn s1_ctrl_s_right_after_typing_sends_the_edit_then_the_save() {
    let _scope = settings::CacheScope::new();
    let mut p = super::tests::white_boxes_fixture_page(settings::page::VACATION);
    let cache = p.srv.clone().unwrap();
    assert!(!crate::server_settings::unsaved(&cache), "nothing typed yet");
    type_into(&mut p, "server.vacation.subject", "Back Monday");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.vacation.saveMessage".into()));
    assert_eq!(apply_queued(&mut p), ["server.vacation.subject"], "the edit, once, before the Save");
    assert!(crate::server_settings::button("server.vacation.saveMessage", &cache).is_some(), "the Save sends the typed message");
    assert_eq!(cache.lock().unwrap().vacation.as_ref().map(|v| v["subject"].clone()), Some(json!("Back Monday")));
    // a held key saves nothing more
    assert_eq!(p.key_with_repeat(&KeyName::Char('s'), ctrl(), None, true), Act::None);
    assert!(p.take_deferred().is_empty());
}

/// Review N5: an editor open in the rows, untouched, saves on Ctrl+S as its Save button does
/// (an empty name says why); Ctrl+S did nothing until something was typed.
#[test]
fn n5_ctrl_s_presses_an_untouched_inline_editor_s_save() {
    let _scope = settings::CacheScope::new();
    let mut p = super::tests::white_boxes_fixture_page(settings::page::FOLDERS);
    assert!(p.folders_editor(folders::Editor::RenameFolder { id: "c".into(), name: "Clients".into() }, "server.folder.rename:c"));
    assert!(p.folder_draft_save().is_none(), "untouched");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button(folders::SAVE.into()));
    let mut p = super::tests::white_boxes_fixture_page(settings::page::CONTACTS);
    assert!(p.contacts_action("contacts.manage.newBook").is_ok());
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.book.create".into()));
    assert!(matches!(p.contacts_action("server.book.create"), Err(super::contacts::ActionError::Message(m)) if m.contains("name")), "its Save says why");
    let mut p = super::tests::white_boxes_fixture_page(settings::page::CALENDAR);
    assert_eq!(p.calendar_open(calendar::Editor::Edit, "b"), Act::Redraw);
    assert!(!p.calendar_draft_dirty());
    // its Save with nothing changed closes it, as the button does
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Redraw);
    assert!(!p.calendar_editing(), "the untouched editor's Save ran");
}

/// Review B3: a tag's visible Edit is drawn where the toolkit puts it, and pressing it there
/// opens the tag, in the real window at its smallest and at 1280×800. The page's tag card used
/// to be painted up to the ⋯, over the Edit, with the old hover icons on top of where it was.
#[test]
fn b3_a_tag_s_edit_is_drawn_and_pressed_where_it_shows() {
    use super::window_tests::{draw_in_window, paint_in_window, window_metrics};
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    let m = window_metrics("medium");
    for (w, h) in [(520u32, 480u32), (1280, 800)] {
        for dark in [false, true] {
            let case = format!("{w}x{h} dark={dark}");
            let pal = crate::ui::metrics::Colours::new(dark).pal;
            let mut p = super::tests::white_boxes_fixture_page(settings::page::FOLDERS);
            let login = p.login.clone().unwrap();
            let mut defs = vec![];
            crate::tags::add_path(&mut defs, "Receipts", "green").unwrap();
            crate::tags::save_for(&login, &defs);
            let id = crate::tags::defs_for(&login)[0].id.clone();
            p.load();
            let mut bmp = draw_in_window(&mut p, &mut gfx, w, h, dark, &m);
            let i = p.rows.iter().position(|r| r.kind == "tag-card").expect("the tag's card");
            for _ in 0..60 {
                let (Some(r), body) = (p.row_rect_of(i), p.form.body_rect()) else { break };
                if r.y >= body.y && r.bottom() <= body.bottom() { break; }
                let dy = if r.y < body.y { r.y - body.y - 8.0 } else { r.bottom() - body.bottom() + 8.0 };
                if !p.form.wheel(body.cx(), body.cy(), dy) { break; }
                paint_in_window(&mut p, &mut bmp, &mut gfx, w, h, &pal, &m);
            }
            let fi = p.form_index(i).expect("on the form");
            let (edit, more, body) = (p.form.slot_rect(fi, Slot::Button), p.form.slot_rect(fi, Slot::More), p.form.body_rect());
            assert!(edit.w > 0.0 && edit.y >= body.y && edit.bottom() <= body.bottom(), "{case}: Edit {edit:?} in view {body:?}");
            assert!(edit.right() <= more.x, "{case}: Edit left of the ⋯");
            // its pixels: the button's frame and word, not the card's fill painted over them
            let fill = super::card_fill(&pal);
            let inked = (edit.y.ceil() as u32..edit.bottom().floor() as u32).flat_map(|y| {
                (edit.x.ceil() as u32..edit.right().floor() as u32).map(move |x| ((y * w + x) * 4) as usize)
            }).filter(|&k| (0..3).any(|c| [bmp.pixels[k + 2], bmp.pixels[k + 1], bmp.pixels[k]][c].abs_diff(fill[c]) > 40)).count();
            assert!(inked >= 20, "{case}: the Edit is covered ({inked} pixels of it drawn)");
            // the pointer over the card: no hover icons of the tag's own (its Edit and ⋯ are the actions)
            p.folder_pointer(edit.x - 40.0, edit.cy());
            paint_in_window(&mut p, &mut bmp, &mut gfx, w, h, &pal, &m);
            let card = p.row_rect_of(i).unwrap();
            let icons: Vec<String> = (0..((edit.x - card.x) / 4.0) as i32).filter_map(|n| p.folder_hit(card.x + n as f32 * 4.0, edit.cy()).map(str::to_string)).collect();
            assert!(icons.is_empty(), "{case}: hover icons on the tag: {icons:?}");
            // pressed where it shows, it opens the tag's editor
            assert_eq!(p.press(edit.cx(), edit.cy(), Mods::default(), 1), Act::Redraw, "{case}");
            assert_eq!(p.release(edit.cx(), edit.cy()), Act::Button(format!("folders.tag.edit:{id}")), "{case}");
        }
    }
}

/// A fake server that keeps templates: it answers the Inbox read and takes the write.
fn template_server() -> crate::jmap::Client {
    crate::jmap::Client::fake("https://mail.example.test", "A",
        &["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail", "urn:ietf:params:jmap:metadata"], |calls| {
            Ok(calls.as_array().unwrap().iter().map(|c| {
                let m = c[0].as_str().unwrap_or("");
                let answer = match m {
                    "Mailbox/get" => json!({"list": [{"id": "mb1", "name": "Inbox", "role": "inbox"}]}),
                    "Mailbox/set" => json!({"updated": {"mb1": null}}),
                    _ => json!({}),
                };
                json!([m, answer, c[2]])
            }).collect())
        })
}

/// The window's step once a save's job ended and the page was read again
/// (`Shell::settings_settle_template`): a template saved closes its editor unless the page
/// holds typing for it. True when it closed.
fn settle(p: &Page) -> bool {
    crate::server_settings::settle_template_save(p.srv.as_ref().unwrap(), p.template_editor_busy())
}

/// Presses `key` on the server page as the window does for a press with no server job.
fn press_local(p: &mut Page, key: &str) {
    assert!(crate::server_settings::button(key, p.srv.as_ref().unwrap()).is_none(), "{key} changes only the page");
    p.local_press_done(key);
}

/// Review S2 and S6: a template opened from a search leaves the search for its editor (the
/// query used to keep filtering the editor away) and the search shows again when the editor
/// closes: by Cancel, Escape, Discard and a Save that went through. Opening and closing it
/// are the page's own (no server job saying Saving… and Saved., refused in the demo).
#[test]
fn s2_s6_a_template_opened_from_a_search_comes_back_to_it() {
    let _scope = settings::CacheScope::new();
    let mut p = super::composing::tests::page();
    let cache = p.srv.clone().unwrap();
    let search = |p: &mut Page| { p.find.field_mut().set_text("follow-up"); p.search("follow-up"); };
    search(&mut p);
    assert!(p.rows.iter().any(|r| r.key == "server.tpl.edit:t1"), "the template is a result");
    // Cancel
    press_local(&mut p, "server.tpl.edit:t1");
    assert!(p.template_editor_open() && p.query.is_empty(), "its editor, out of the search");
    press_local(&mut p, composing::CANCEL);
    assert!(!p.template_editor_open());
    assert_eq!(p.query, "follow-up", "back at the result");
    // Escape is its Cancel
    press_local(&mut p, "server.tpl.edit:t1");
    let Act::Button(cancel) = p.key(&KeyName::Escape, Mods::default(), None) else { panic!("Escape cancels") };
    press_local(&mut p, &cancel);
    assert_eq!(p.query, "follow-up");
    // Discard of what was typed (the unsaved question's answer)
    press_local(&mut p, "server.tpl.edit:t1");
    type_into(&mut p, "server.tpl.subject", "Changed");
    apply_queued(&mut p);
    let form = InlineEditorTarget::CloseForm { page: settings::page::COMPOSING, save: "server.tpl.create" };
    assert!(p.editor_dirty(&form));
    p.discard_editor(&form);
    assert!(!p.template_editor_open());
    assert_eq!(p.query, "follow-up");
    // a Save that went through
    press_local(&mut p, "server.tpl.edit:t1");
    press_local(&mut p, composing::CANCEL);
    press_local(&mut p, composing::NEW);
    assert!(p.template_editor_open() && p.query.is_empty(), "New from the result too");
    type_into(&mut p, "server.tpl.name", "Weekly");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.tpl.create".into()));
    apply_queued(&mut p);
    let job = crate::server_settings::button("server.tpl.create", &cache).expect("the template's Save");
    job(&template_server(), &cache).expect("saved");
    assert!(settle(&p), "nothing typed since: it closes once the page was read again");
    p.load();
    assert!(!p.template_editor_open());
    assert_eq!(p.query, "follow-up", "a saved template returns to the result");
    // the demo opens it too: opening is no server job
    cache.lock().unwrap().demo = true;
    press_local(&mut p, "server.tpl.edit:t1");
    assert!(p.template_editor_open());
}

/// Review S4: a template's Save on its way takes no second press, by the button or Ctrl+S: the
/// second used to create the template twice.
#[test]
fn s4_a_template_s_second_save_waits_for_the_first() {
    let _scope = settings::CacheScope::new();
    let mut p = super::composing::tests::page();
    let cache = p.srv.clone().unwrap();
    press_local(&mut p, composing::NEW);
    type_into(&mut p, "server.tpl.name", "Weekly");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.tpl.create".into()));
    apply_queued(&mut p);
    let first = crate::server_settings::button("server.tpl.create", &cache).expect("the first Save");
    p.load();
    assert!(p.rows.iter().any(|r| r.key == "server.tpl.create" && r.text == "Saving\u{2026}"), "the button says so");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Redraw, "Ctrl+S again presses nothing");
    assert!(crate::server_settings::template_saving(&cache));
    assert!(crate::server_settings::button("server.tpl.create", &cache).is_none(), "nor does the button");
    let log = std::sync::Arc::new(std::sync::Mutex::new(0));
    let writes = log.clone();
    let server = crate::jmap::Client::fake("https://mail.example.test", "A",
        &["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail", "urn:ietf:params:jmap:metadata"], move |calls| {
            Ok(calls.as_array().unwrap().iter().map(|c| {
                let m = c[0].as_str().unwrap_or("");
                if m == "Mailbox/set" { *writes.lock().unwrap() += 1; }
                json!([m, if m == "Mailbox/get" { json!({"list": [{"id": "mb1", "name": "Inbox", "role": "inbox"}]}) } else { json!({"updated": {"mb1": null}}) }, c[2]])
            }).collect())
        });
    first(&server, &cache).expect("saved");
    assert_eq!(*log.lock().unwrap(), 1, "one template written");
    assert!(!crate::server_settings::template_saving(&cache));
}

/// Review N3: going straight from the filter editor to the template editor (another page shown
/// with its editor open) is a change of editor: closing the template returns to its row, not
/// to the filter the old editor was opened from.
#[test]
fn n3_the_way_back_is_the_open_editor_s_own() {
    let _scope = settings::CacheScope::new();
    let mut p = super::tests::white_boxes_fixture_page(settings::page::FILTERS);
    let cache = p.srv.clone().unwrap();
    { let mut k = cache.lock().unwrap(); k.tpl_state = 1; k.templates = vec![json!({"id": "t1", "name": "Follow-up", "body": "Hi"})]; }
    paint(&mut p);
    crate::server_settings::button("server.rule.edit:disk", &cache);
    p.load();
    assert!(p.filter_editor_open());
    paint(&mut p);
    crate::server_settings::button("server.tpl.edit:t1", &cache);
    assert!(p.open_id(settings::page::COMPOSING));
    assert!(p.template_editor_open());
    paint(&mut p);
    press_local(&mut p, composing::CANCEL);
    paint(&mut p);
    let row = p.row_by_key(settings::page::COMPOSING, "server.tpl.edit:t1").expect("the template's row");
    assert_eq!(p.form.focus_id(), p.form_id(row), "the keyboard is back on the template it opened");
}

/// Review N2: the template editor's × answers the pointer as the filter editor's does: a hover
/// pill, the hand, and a tooltip naming it.
#[test]
fn n2_the_template_editor_s_close_has_its_hover_hand_and_tooltip() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    let m = super::window_tests::window_metrics("medium");
    let pal = crate::ui::metrics::Colours::new(false).pal;
    let mut p = super::composing::tests::page();
    press_local(&mut p, "server.tpl.edit:t1");
    super::window_tests::draw_in_window(&mut p, &mut gfx, 1280, 800, false, &m);
    let close = p.editor_close;
    assert!(close.w > 0.0, "the × is drawn");
    let hover_px = |bmp: &mdshared_text::Bitmap| (close.y.ceil() as u32 + 2..close.bottom() as u32 - 2).filter(|&y| {
        let k = ((y * 1280 + close.x.ceil() as u32 + 2) * 4) as usize;
        [bmp.pixels[k + 2], bmp.pixels[k + 1], bmp.pixels[k]] == pal.hover
    }).count();
    let before = super::window_tests::draw_in_window(&mut p, &mut gfx, 1280, 800, false, &m);
    assert_eq!(hover_px(&before), 0, "no pill without the pointer");
    assert!(p.pointer_move(close.cx(), close.cy()), "the pointer over the × redraws");
    let after = super::window_tests::draw_in_window(&mut p, &mut gfx, 1280, 800, false, &m);
    assert!(hover_px(&after) > 0, "its hover pill");
    assert_eq!(p.editor_close_cursor(close.cx(), close.cy()), Some(mdshared_ui::cursor::Cursor::Hand));
    assert_eq!(p.window_tip(close.cx(), close.cy()).map(|t| t.text), Some("Close template editor".into()));
    assert!(p.pointer_move(close.x - 40.0, close.cy()), "off it, the pill goes");
    assert_eq!(p.editor_close_cursor(close.x - 40.0, close.cy()), None);
}

/// Review S5/N6: a folder role question names the folders involved by their paths (it said
/// "here" and "the previous Sent folder"). Giving a role nobody holds to a folder (Sent,
/// Drafts) still asks nothing.
#[test]
fn s5_a_role_question_names_its_folders() {
    let boxes = [json!({"id": "s", "name": "Sent Items", "role": "sent"}), json!({"id": "p", "name": "Projects"}),
        json!({"id": "ps", "name": "Sent", "parentId": "p"}), json!({"id": "a", "name": "Old", "role": "archive"})];
    let consent = Default::default();
    let label = crate::ctxmenu::role_confirm_label(&boxes, "ps", Some("sent"), "acct", &consent).expect("moving a role asks");
    assert_eq!(label, "Move the Sent role to \u{201c}Projects / Sent\u{201d}.\n\u{201c}Sent Items\u{201d} will lose the Sent role.");
    let label = crate::ctxmenu::role_confirm_label(&boxes, "a", None, "acct", &consent).expect("removing a role asks");
    assert_eq!(label, "Remove the Archive role from \u{201c}Old\u{201d}.");
    let label = crate::ctxmenu::role_confirm_label(&boxes, "ps", Some("trash"), "acct", &consent).expect("Trash always asks");
    assert!(label.contains("\u{201c}Projects / Sent\u{201d}"), "{label}");
    // a role nobody holds, given directly
    assert_eq!(crate::ctxmenu::role_confirm_label(&boxes, "p", Some("drafts"), "acct", &consent), None);
}

/// Review N4: a confirmed delete says Deleting… and Deleted. (not Saving… and Saved.); a copy
/// says on the page what it copied; what only opens, closes or picks on the page (an address
/// form, two-step set-up, the shown secret's Done, an encryption key's pick) is no server job.
#[test]
fn n4_progress_words_of_deletes_copies_and_local_presses() {
    use crate::server_settings::JobWords;
    assert_eq!((JobWords::DELETE.running, JobWords::DELETE.done, JobWords::DELETE.failed), ("Deleting\u{2026}", "Deleted.", "Not deleted"));
    for copy in ["server.sec.secret.copy", "server.sec.totp.copy", "server.sec.mailapp.copy:0"] {
        let w = JobWords::of(copy);
        assert!(w.running.is_empty() && w.done.is_empty() && w.failed == "Not copied", "{copy}");
    }
    let _scope = settings::CacheScope::new();
    let p = super::tests::white_boxes_fixture_page(settings::page::SECURITY);
    let cache = p.srv.clone().unwrap();
    { let mut k = cache.lock().unwrap(); k.sec.account = "mail@kweb.ovh".into(); k.sec.public_keys = vec![crate::security::PublicKey { id: "k1".into(), description: "Laptop".into(), expires_at: None, emails: vec![] }]; }
    for local in ["server.ident.new", "server.ident.edit:id2", "server.ident.cancel", "server.sec.totp.start", "server.sec.totp.cancel",
        "server.sec.secret.done", "server.sec.enc.pick:k1", "server.sec.enc.cancel"] {
        assert!(crate::server_settings::button(local, &cache).is_none(), "{local} is no server job");
    }
    let view = include_str!("../window/settings_view.rs");
    let answer = view.split("fn answer_settings_delete").nth(1).unwrap().split("fn contacts_settings_write").next().unwrap();
    assert!(answer.contains("JobWords::DELETE"), "a confirmed server delete says Deleting…");
}

/// A form that ends with its commit and its Cancel, as M04 opens it: its name, its page, its
/// commit's key and its Cancel's key.
pub(super) struct EndedForm { pub name: &'static str, pub commit: &'static str, pub cancel: &'static str }

/// Every Settings form that ends with Cancel and a commit (owner, 2026-12-17), from every page
/// that has one: the inline editors (a folder, a tag, an address book, a calendar) and the
/// forms of the server's settings.
pub(super) const ENDED_FORMS: [EndedForm; 15] = [
    EndedForm { name: "address", commit: "server.ident.save", cancel: "server.ident.cancel" },
    EndedForm { name: "app password", commit: "server.sec.app.create", cancel: "server.sec.app.cancel" },
    EndedForm { name: "API key", commit: "server.sec.key.create", cancel: "server.sec.key.cancel" },
    EndedForm { name: "masked address", commit: "server.masked.create", cancel: "server.masked.cancel" },
    EndedForm { name: "password", commit: "server.sec.pw.change", cancel: "server.sec.pw.cancel" },
    EndedForm { name: "two-step sign-in", commit: "server.sec.totp.confirm", cancel: "server.sec.totp.cancel" },
    EndedForm { name: "encryption", commit: "server.sec.enc.enable", cancel: "server.sec.enc.cancel" },
    EndedForm { name: "two-step sign-in off", commit: "server.sec.totp.disable", cancel: "server.sec.totp.cancel" },
    EndedForm { name: "out-of-office template", commit: "server.vacation.useTemplate", cancel: "vacation.templateCancel" },
    EndedForm { name: "filter", commit: "server.rule.save", cancel: "server.rule.close" },
    EndedForm { name: "template", commit: "server.tpl.create", cancel: "server.tpl.cancel" },
    EndedForm { name: "folder", commit: "server.folder.create", cancel: folders::CANCEL },
    EndedForm { name: "tag", commit: settings::TAG_NEW_CREATE, cancel: folders::CANCEL },
    EndedForm { name: "address book", commit: "server.book.create", cancel: "contacts.manage.cancel" },
    EndedForm { name: "calendar", commit: calendar::SAVE, cancel: calendar::CANCEL },
];

/// The page with form `name` open.
pub(super) fn open_ended_form(name: &str) -> Page {
    let fixture = super::tests::white_boxes_fixture_page;
    let srv = |p: &Page, key: &str| { crate::server_settings::button(key, p.srv.as_ref().unwrap()); };
    let security = |key: &str| {
        let p = fixture(settings::page::SECURITY);
        {
            let mut k = p.srv.as_ref().unwrap().lock().unwrap();
            k.sec.api_keys_available = true;
            k.sec.crypto_available = true;
            k.sec.public_keys = vec![crate::security::PublicKey { id: "k1".into(), description: "Laptop".into(), expires_at: None, emails: vec![] }];
            k.masked_state = 1;
            k.masked_shown = true;
        }
        srv(&p, key);
        p
    };
    let mut p = match name {
        "address" => { let mut p = fixture(settings::page::ACCOUNT); srv(&p, "server.ident.new"); p.toggle_account_addresses(); p }
        "app password" => security("server.sec.app.new"),
        "API key" => security("server.sec.key.new"),
        "masked address" => security("server.masked.new"),
        "password" => security("server.sec.pw.open"),
        "two-step sign-in" => security("server.sec.totp.start"),
        "encryption" => security("server.sec.enc.pick:k1"),
        "two-step sign-in off" => {
            let p = fixture(settings::page::SECURITY);
            p.srv.as_ref().unwrap().lock().unwrap().sec.otp_enabled = true;
            srv(&p, "server.sec.totp.manage");
            p
        }
        "out-of-office template" => {
            let mut p = fixture(settings::page::VACATION);
            p.load();
            assert_eq!(p.vacation_action("vacation.templateToggle", None), Some(Act::Redraw));
            p
        }
        "filter" => { let p = fixture(settings::page::FILTERS); srv(&p, "server.rule.new"); p }
        "template" => { let p = super::composing::tests::page(); srv(&p, "server.tpl.new"); p }
        "folder" => {
            let mut p = fixture(settings::page::FOLDERS);
            assert!(p.folders_editor(folders::Editor::NewFolder { choices: vec![], anchor: String::new(), parent: String::new(), name: String::new() }, folders::NEW_NAME));
            p
        }
        "tag" => { let mut p = fixture(settings::page::FOLDERS); assert!(p.folders_editor(folders::Editor::NewTag, settings::TAG_NEW_NAME)); p }
        "address book" => { let mut p = fixture(settings::page::CONTACTS); assert!(p.contacts_action("contacts.manage.newBook").is_ok()); p }
        "calendar" => { let mut p = fixture(settings::page::CALENDAR); p.calendar_open(calendar::Editor::New, ""); p }
        _ => unreachable!("{name}"),
    };
    p.load();
    p
}

/// Types a name into a credential's form (its Create waits for one).
fn name_credential(p: &mut Page, form: &EndedForm) {
    if let Some(field) = form.commit.strip_suffix(".create").filter(|k| k.starts_with("server.sec.")) {
        type_into(p, &format!("{field}.desc"), "Laptop");
    }
}

/// Whether `rgb` is the palette's accent (the primary button's fill).
fn is_accent(rgb: [u8; 3], accent: [u8; 3]) -> bool { (0..3).all(|c| rgb[c].abs_diff(accent[c]) <= 24) }

/// The colour at window point `(x, y)` of `bmp`.
fn pixel(bmp: &mdshared_text::Bitmap, x: f32, y: f32) -> [u8; 3] {
    let i = (y as usize * bmp.width as usize + x as usize) * 4;
    [bmp.pixels[i + 2], bmp.pixels[i + 1], bmp.pixels[i]]
}

/// M04 (owner, 2026-12-17): every Settings form ends with one row, Cancel then the primary Save
/// or Create at its bottom right, both whole, in the real window, smallest and wide, light and
/// dark, at 100% and 200% text. The keyboard goes Cancel then the commit (were they ever
/// stacked, commit above Cancel, the Tab would still reach Cancel, the lower, first: allowed,
/// but no form here stacks). Before, the inline editors had a Cancel pill before their Save, and
/// the server forms a row of their own for Cancel under the commit.
#[test]
fn m04_every_form_ends_with_cancel_then_its_commit_at_the_bottom_right() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    let pad = mdshared_ui::settings::INLINE_ROW_PAD_X;
    for form in &ENDED_FORMS {
        for (w, h) in super::window_tests::WINDOWS {
            for dark in [false, true] {
                for font in ["medium", "huge"] {
                    let case = format!("{} {w}x{h} {font}{}", form.name, if dark { " dark" } else { "" });
                    let m = super::window_tests::window_metrics(font);
                    let pal = crate::ui::metrics::Colours::new(dark).pal;
                    let mut p = open_ended_form(form.name);
                    // a credential's Create waits for a name (drawn unavailable): give it one
                    name_credential(&mut p, form);
                    let mut bmp = super::window_tests::draw_in_window(&mut p, &mut gfx, w, h, dark, &m);
                    let i = p.row_by_key(p.tab_id(), form.commit).unwrap_or_else(|| panic!("{case}: no {}", form.commit));
                    super::window_tests::scroll_into_view(&mut p, &mut bmp, &mut gfx, w, h, &pal, &m, i);
                    let i = p.row_by_key(p.tab_id(), form.commit).unwrap();
                    // the Cancel row is gone: the commit's row is the form's end, with its footer
                    assert!(p.rows.get(i + 1).is_none_or(|next| !footer::is_cancel(next)), "{case}: a Cancel row under the commit");
                    assert_eq!(p.footer_of(form.commit).map(|f| f.cancel.as_str()), Some(form.cancel), "{case}");
                    let controls = p.action_controls(&p.rows[i]);
                    assert!(controls.is_footer() && controls.cancel_text() == Some("Cancel"), "{case}: {controls:?}");
                    let fi = p.form_index(i).unwrap();
                    let id = p.form.rows()[fi].id().unwrap();
                    let row = p.form.rect_of_row(fi);
                    let (cancel, commit) = (p.form.slot_rect(fi, Slot::Cancel), p.form.slot_rect(fi, Slot::Button));
                    assert!(cancel.w > 0.0 && commit.w > 0.0, "{case}: {cancel:?} {commit:?}");
                    // whole: side by side (or stacked). The one exception is DejaVu Sans, a wide
                    // font, at 200% text in the smallest window ("Cancel" and "Create" need 149 px
                    // of a 145.5 px row, 3.5 px short; Save 5.5, Change and Turn on 9.5, Turn off
                    // 10.5), and only these captions, with nothing left to shorten, and these
                    // shortfalls: a footer row cannot be made taller to stack them
                    // (`Form::footer_fits` is false), so the two fill the row, Cancel whole and the
                    // commit a few px short of its padding, its caption still drawn whole (a
                    // button cuts its words only past its own width) with 6 px or more each side
                    let fits = p.form.footer_fits(id) || {
                        let mut scratch = mdshared_text::Bitmap::new(1, 1);
                        let mut painter = Painter::new(&mut scratch, &mut gfx, 1.0);
                        painter.scale = p.zoom;
                        let caption = controls.button_text().unwrap_or_default().to_owned();
                        let text_w = painter.measure(Face::Semibold, mdshared_ui::controls::button::TEXT, &caption);
                        let cancel_w = mdshared_ui::controls::button::width(&mut painter, "Cancel", mdshared_ui::controls::button::Kind::Secondary);
                        let commit_w = mdshared_ui::controls::button::width(&mut painter, &caption, mdshared_ui::controls::button::Kind::Primary);
                        let documented = match caption.as_str() { "Create" => 4.0, "Save" => 6.0, "Change" | "Turn on" => 10.0, "Turn off" => 11.0, _ => -1.0 };
                        crate::ui::settings_page::test_fonts_are_dejavu() && font == "huge" && w == 520
                            && footer::short_caption(&caption).is_none() && commit_w - commit.w <= documented
                            && commit.w >= text_w + 12.0 && cancel.w >= cancel_w
                    };
                    assert!(fits, "{case}: a caption is cut ({:?}: {cancel:?} {commit:?} in {row:?})", p.rows[i].text);
                    for (what, r) in [("Cancel", cancel), ("commit", commit)] {
                        assert!(r.x >= row.x + pad - 0.5 && r.right() <= row.right() - pad + 0.5 && r.y >= row.y && r.bottom() <= row.bottom(),
                            "{case}: {what} {r:?} outside its row {row:?}");
                    }
                    let (left, right) = p.form.column_rects();
                    assert!([Some(left), right].into_iter().flatten().any(|c| row.x >= c.x && row.right() <= c.right()), "{case}: the row leaves its column");
                    // the commit at the row's right padding; Cancel before it, or (stacked) under it
                    assert!((commit.right() - (row.right() - pad)).abs() <= 0.5, "{case}: {commit:?} in {row:?}");
                    if cancel.cy() == commit.cy() {
                        assert!(cancel.right() < commit.x, "{case}: Cancel left of the commit");
                    } else {
                        assert!(cancel.y >= commit.bottom() && cancel.right() == commit.right(), "{case}: stacked, Cancel under the commit");
                    }
                    // the commit is the primary button, Cancel the secondary one
                    let (c, k) = (p.window_rect(commit), p.window_rect(cancel));
                    assert!(is_accent(pixel(&bmp, c.x + 4.0 * p.zoom, c.cy()), pal.accent), "{case}: the commit is the accent's fill");
                    assert!(!is_accent(pixel(&bmp, k.x + 4.0 * p.zoom, k.cy()), pal.accent), "{case}: Cancel is not");
                    // the keyboard: Cancel, then the commit
                    assert!(p.form.focus_row(id), "{case}");
                    assert_eq!(p.form.focus_slot(), Some((id, Slot::Cancel)), "{case}");
                    for _ in 0..2 {
                        if p.form.focus_slot() != Some((id, Slot::Cancel)) { break; }
                        p.form.key(&KeyName::Tab, Mods::default(), None);
                    }
                    assert_eq!(p.form.focus_slot(), Some((id, Slot::Button)), "{case}: Tab goes from Cancel to the commit");
                }
            }
        }
    }
}

/// M04: the footer's Cancel presses its form's Cancel (asking first when something was typed,
/// as the Cancel did), its commit the form's Save or Create, by the keyboard as by the pointer.
#[test]
fn m04_a_footers_cancel_and_commit_press_the_forms_own_keys() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    let press = |p: &mut Page, gfx: &mut mdshared_ui::gfx::Gfx, key: &str, slot: Slot| -> Act {
        super::window_tests::draw_in_window(p, gfx, 1280, 800, false, &Metrics::DEFAULT);
        let fi = p.form_index(p.row_by_key(p.tab_id(), key).unwrap_or_else(|| panic!("{key}: no row in {:?}", p.rows.iter().map(|r| &r.key).collect::<Vec<_>>()))).unwrap();
        let id = p.form.rows()[fi].id().unwrap();
        assert!(p.form.focus_row(id));
        // Tab towards the commit, Shift+Tab back to Cancel (the keyboard may still be on the
        // row's commit from an earlier press)
        let back = Mods { shift: slot == Slot::Cancel, ..Default::default() };
        for _ in 0..3 {
            if p.form.focus_slot() == Some((id, slot)) { break; }
            assert_eq!(p.form.focus_slot().map(|(row, _)| row), Some(id), "{key}: {slot:?} is a stop of its row");
            p.form.key(&KeyName::Tab, back, None);
        }
        assert_eq!(p.form.focus_slot(), Some((id, slot)), "{key}");
        let o = p.form.key(&KeyName::Enter, Mods::default(), None);
        assert_eq!(o, Outcome::Action(id), "{key}");
        p.outcome(o)
    };
    for form in &ENDED_FORMS {
        let mut p = open_ended_form(form.name);
        let act = press(&mut p, &mut gfx, form.commit, Slot::Cancel);
        if form.name == "calendar" {
            assert_eq!(act, Act::Redraw, "nothing typed: the editor closes");
            assert!(!p.calendar_editing());
        } else if form.name == "out-of-office template" {
            // the picker is the page's own: its Cancel closes it there
            assert_eq!(act, Act::Redraw);
            p.load();
            assert!(p.row_by_key(p.tab_id(), form.commit).is_none(), "the picker closed");
        } else {
            assert_eq!(act, Act::Button(form.cancel.into()), "{}: Cancel presses the form's Cancel", form.name);
        }
        let mut p = open_ended_form(form.name);
        // a credential's Create waits for a name (it says so): give it one
        name_credential(&mut p, form);
        let act = press(&mut p, &mut gfx, form.commit, Slot::Button);
        if form.name == "calendar" {
            assert!(!matches!(act, Act::None | Act::Button(_)), "Create is the calendar's own save: {act:?}");
        } else {
            assert_eq!(act, Act::Button(form.commit.into()), "{}: the commit presses the form's Save", form.name);
        }
    }
    // a typed calendar name: Cancel asks first, as Escape does
    let mut p = open_ended_form("calendar");
    let name = p.rows.iter().find(|r| r.kind == "text").map(|r| r.key.clone()).expect("the name field");
    type_into(&mut p, &name, "Gym");
    assert_eq!(press(&mut p, &mut gfx, calendar::SAVE, Slot::Cancel), Act::ReplaceInline(InlineEditorTarget::CloseCalendar));
    // a credential without a name: its Create says why, its Cancel still answers
    let mut p = open_ended_form("app password");
    assert_eq!(press(&mut p, &mut gfx, "server.sec.app.create", Slot::Button), Act::Say("Enter a name to create it.".into()));
    assert_eq!(press(&mut p, &mut gfx, "server.sec.app.create", Slot::Cancel), Act::Button("server.sec.app.cancel".into()));
}

/// M04: no Settings page keeps a Cancel pill beside a commit or a Cancel row under one: every
/// page as it opens, and every form open.
#[test]
fn m04_no_page_keeps_a_cancel_pill_or_a_cancel_row_under_its_commit() {
    let _scope = settings::CacheScope::new();
    let check = |name: &str, p: &Page| {
        for pair in p.rows.windows(2) {
            assert!(!(pair[0].kind == "button" && footer::is_cancel(&pair[1])), "{name}: a Cancel row under {:?}", pair[0].key);
        }
        for row in p.rows.iter().filter(|r| form_row(0, r).is_some_and(|r| matches!(r, Row::Action { .. }))) {
            assert_ne!(p.action_controls(row).pill_text(), Some("Cancel"), "{name}: a Cancel pill on {:?}", row.key);
        }
    };
    for id in super::window_tests::all_pages() {
        check(id, &super::tests::white_boxes_fixture_page(id));
    }
    for form in &ENDED_FORMS {
        let p = open_ended_form(form.name);
        check(form.name, &p);
        let row = &p.rows[p.row_by_key(p.tab_id(), form.commit).unwrap_or_else(|| panic!("{}: no {}", form.name, form.commit))];
        assert!(p.action_controls(row).is_footer(), "{}: its commit is the footer", form.name);
    }
}

/// M04: AI Assistant's Save, its form's one commit (it has no Cancel), stands where every form's
/// commit does, at the right of the form's column, the primary button, with how the save went
/// to its left (it used to stand at the left, its words running on to its right).
#[test]
fn m04_ai_assistants_save_is_at_the_right_of_its_forms_column() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    for (w, h) in super::window_tests::WINDOWS {
        for font in ["medium", "huge"] {
            let case = format!("{w}x{h} {font}");
            let m = super::window_tests::window_metrics(font);
            let pal = crate::ui::metrics::Colours::new(false).pal;
            let mut p = super::tests::white_boxes_fixture_page(settings::page::AI);
            p.ai_feedback.insert(ai::SAVE.into(), ("Saved.".into(), Some(true)));
            let bmp = super::window_tests::draw_in_window(&mut p, &mut gfx, w, h, false, &m);
            let save = p.ai_save;
            let column = p.form.column_rect();
            assert!(save.w > 0.0 && column.w > 0.0, "{case}");
            // the rows' right padding inside their box's edge
            let right = column.right() - 1.0 - mdshared_ui::settings::INLINE_ROW_PAD_X;
            assert!((save.right() - right).abs() <= 1.0, "{case}: {save:?} in {column:?}");
            assert!(save.x >= column.x, "{case}");
            let s = p.window_rect(save);
            assert!(is_accent(pixel(&bmp, s.x + 4.0 * p.zoom, s.cy()), pal.accent), "{case}: the primary button");
            // the words are to its left: the strip right of it is the page's
            let after = Rect::new(s.right() + 2.0, s.y, (w as f32 - s.right() - 4.0).max(0.0), s.h);
            let page = pixel(&bmp, after.right() - 1.0, after.cy());
            for x in (after.x as u32..after.right() as u32).step_by(3) {
                assert_eq!(pixel(&bmp, x as f32, s.cy()), page, "{case}: nothing drawn right of Save at {x}");
            }
            let before = (s.x as u32).saturating_sub(40)..(s.x as u32).saturating_sub(4);
            assert!(before.clone().any(|x| pixel(&bmp, x as f32, s.cy()) != page), "{case}: its words left of it");
        }
    }
}

/// AI Assistant's Save stands right under its form's last box while the whole form shows (it stood
/// at the window's bottom, far below a short form), and at the page's bottom once it scrolls.
#[test]
fn ai_assistants_save_is_right_under_a_form_that_fits() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    let m = super::window_tests::window_metrics("medium");
    let (mut under, mut pinned) = (0, 0);
    for h in [480u32, 700, 1000, 1400, 2400] {
        for tab in [ai::Tab::Connections, ai::Tab::Assistant, ai::Tab::Memory] {
            let mut p = super::tests::white_boxes_fixture_page(settings::page::AI);
            let mut config = crate::assistant::config::Settings::default();
            config.add_connection(crate::assistant::config::Kind::OpenAi, crate::assistant::config::CUSTOM).unwrap();
            p.ai_saved = Some(config.clone());
            p.ai_form = Some(config);
            p.ai_view.tab = tab;
            p.load();
            assert!(!p.form.rows().is_empty(), "{tab:?}");
            super::window_tests::draw_in_window(&mut p, &mut gfx, 1280, h, false, &m);
            let (save, body) = (p.ai_save, p.form.body_rect());
            let list = if p.ai_split.wide && tab == ai::Tab::Connections { p.ai_split.card.bottom() - 1.0 } else { 0.0 };
            let end = (0..p.form.rows().len()).map(|i| p.form.rect_of_row(i).bottom()).fold(list, f32::max);
            assert!(save.w > 0.0 && p.window_rect(save).bottom() <= h as f32, "{tab:?} {h}: {save:?}");
            if end < body.bottom() {
                under += 1;
                assert!((save.y - end - 9.0).abs() <= 1.0, "{tab:?} {h}: {save:?} after {end}");
            } else {
                pinned += 1;
                assert!(save.y >= body.bottom(), "{tab:?} {h}: {save:?} under {body:?}");
            }
        }
    }
    assert!(under > 0 && pinned > 0, "{under} {pinned}");
    // no connection yet: the form is empty, Save stands under the list with its Add button
    let mut p = super::tests::white_boxes_fixture_page(settings::page::AI);
    p.ai_saved = Some(crate::assistant::config::Settings::default());
    p.ai_form = p.ai_saved.clone();
    p.load();
    super::window_tests::draw_in_window(&mut p, &mut gfx, 1280, 1000, false, &m);
    assert!(p.ai_split.wide && p.ai_save.y >= p.ai_split.card.bottom(), "{:?} {:?}", p.ai_save, p.ai_split.card);
}

/// A filter under the pointer is only tinted: its box turned almost black on the light page.
#[test]
fn a_hovered_filter_keeps_its_boxes_colour_but_for_a_tint() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    let m = super::window_tests::window_metrics("medium");
    let mut p = super::tests::white_boxes_fixture_page(settings::page::FILTERS);
    super::window_tests::draw_in_window(&mut p, &mut gfx, 1280, 800, false, &m);
    let row = p.rows.iter().position(|r| r.kind == "rule").and_then(|i| p.row_rect_of(i)).expect("a filter");
    let at = (row.right() - 6.0, row.y + 6.0);
    let spot = p.window_rect(Rect::new(at.0, at.1, 1.0, 1.0));
    let rest = pixel(&super::window_tests::draw_in_window(&mut p, &mut gfx, 1280, 800, false, &m), spot.x, spot.y);
    p.pointer_move(spot.x, spot.y);
    let hot = pixel(&super::window_tests::draw_in_window(&mut p, &mut gfx, 1280, 800, false, &m), spot.x, spot.y);
    assert_ne!(rest, hot, "the pointer shows");
    assert!((0..3).all(|i| (i32::from(rest[i]) - i32::from(hot[i])).abs() < 16), "{rest:?} {hot:?}");
}

/// Phase 3 follow-up: a filter's name is read whole on a narrow card. In the smallest window at
/// 200% text "Code review notices to Projects" was cut ("Code re…") where its line ended at the
/// switch: a narrow card now puts its switch on its foot line with Edit and ⋯, and a name longer
/// than its line wraps at its words, its card growing to hold it (wide cards keep one line).
#[test]
fn a_filters_name_is_whole_on_a_narrow_card() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    for (w, h, font) in [(520u32, 480u32, "huge"), (520, 480, "medium"), (1280, 800, "medium")] {
        for dark in [false, true] {
            let m = super::window_tests::window_metrics(font);
            let pal = crate::ui::metrics::Colours::new(dark).pal;
            let mut p = super::tests::white_boxes_fixture_page(settings::page::FILTERS);
            let mut bmp = super::window_tests::draw_in_window(&mut p, &mut gfx, w, h, dark, &m);
            let rules: Vec<usize> = p.rows.iter().enumerate().filter(|(_, r)| r.kind == "rule").map(|(i, _)| i).collect();
            assert!(rules.len() >= 5);
            let mut wrapped = 0;
            for key in rules.iter().map(|&i| p.rows[i].key.clone()).collect::<Vec<_>>() {
                let i = p.rows.iter().position(|r| r.key == key && r.kind == "rule").unwrap();
                super::window_tests::scroll_into_view(&mut p, &mut bmp, &mut gfx, w, h, &pal, &m, i);
                let i = p.rows.iter().position(|r| r.key == key && r.kind == "rule").unwrap();
                let case = format!("{w}x{h} {font}{} {key}", if dark { " dark" } else { "" });
                let card = p.filter_card_rect(i).unwrap_or_else(|| panic!("{case}: drawn"));
                let (edit, more, switch) = p.filter_buttons(i).unwrap_or_else(|| panic!("{case}: its buttons"));
                let name_x = p.filter_name_x(i).unwrap();
                let label = p.rows[i].label.clone();
                let mut scratch = mdshared_text::Bitmap::new(1, 1);
                let mut painter = Painter::new(&mut scratch, &mut gfx, 1.0);
                painter.scale = p.zoom;
                let size = Metrics::DEFAULT.text;
                let room = filters::filter_name_room(&mut painter, card.w);
                let line = painter.paragraph_height(Face::Semibold, size, f32::INFINITY, &label);
                let name_w = painter.measure(Face::Semibold, size, &label);
                let block = if name_w <= room { line } else { painter.paragraph_height(Face::Semibold, size, room, &label) };
                // every word fits the name's line (a wrapped name is cut nowhere)
                for word in label.split(' ') {
                    assert!(painter.measure(Face::Semibold, size, word) <= room, "{case}: {word:?} wider than {room}");
                }
                let top = edit.y.min(switch.y).min(more.y);
                let first_cy = card.y + (p.row_rect_of(i).unwrap().h) / 2.0;
                let name = Rect::new(name_x, first_cy - line / 2.0, name_w.min(room), block);
                assert!(name.right() <= card.right() - 14.0 + 0.5, "{case}: the name {name:?} inside its card {card:?}");
                if filters::filter_actions_below(card.w) {
                    // Edit, ⋯ and the switch on the foot line, under the whole name
                    assert!((switch.cy() - edit.cy()).abs() <= 1.0 && (more.cy() - edit.cy()).abs() <= 1.0, "{case}: the switch is on the foot line");
                    assert!(top >= name.bottom(), "{case}: the name {name:?} above its buttons at {top}");
                    assert!(edit.right() < more.x && more.right() < switch.x, "{case}: Edit, ⋯, switch in order");
                } else {
                    assert!(name.right() <= edit.x, "{case}: the name ends before Edit");
                }
                if name_w > room { wrapped += 1; }
            }
            if font == "huge" { assert!(wrapped > 0, "{w}x{h} {font}: a long name wraps in the smallest window at 200%"); }
        }
    }
}

/// What the fake template server keeps: the Inbox's metadata, and each Mailbox/set it was sent
/// with the template ids it wrote.
#[derive(Default)]
struct TemplateServer { meta: serde_json::Map<String, Value>, sets: Vec<(String, Vec<String>)> }

impl TemplateServer {
    /// The templates stored.
    fn templates(&self) -> Vec<Value> {
        self.meta.iter().filter(|(k, _)| k.starts_with("org.bulwarkmail.template.")).map(|(_, v)| v.clone()).collect()
    }
}

/// A fake server that keeps the Inbox's metadata (templates) and records its writes.
fn template_store() -> (crate::jmap::Client, std::sync::Arc<std::sync::Mutex<TemplateServer>>) {
    let store = std::sync::Arc::new(std::sync::Mutex::new(TemplateServer::default()));
    let kept = store.clone();
    let client = crate::jmap::Client::fake("https://mail.example.test", "A",
        &["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail", "urn:ietf:params:jmap:metadata"], move |calls| {
            Ok(calls.as_array().unwrap().iter().map(|c| {
                let m = c[0].as_str().unwrap_or("");
                let mut s = kept.lock().unwrap();
                let answer = match m {
                    "Mailbox/get" => json!({"state": "s1", "list": [{"id": "mb1", "name": "Inbox", "role": "inbox", "metadata": Value::Object(s.meta.clone())}]}),
                    "Mailbox/set" => {
                        let mut ids = vec![];
                        for (k, v) in c[1]["update"]["mb1"].as_object().into_iter().flatten() {
                            let key = k.strip_prefix("metadata/").unwrap_or(k).to_string();
                            if let Some(id) = key.strip_prefix("org.bulwarkmail.template.") { ids.push(id.to_string()); }
                            if v.is_null() { s.meta.remove(&key); } else { s.meta.insert(key, v.clone()); }
                        }
                        s.sets.push((m.to_string(), ids));
                        json!({"updated": {"mb1": null}})
                    }
                    _ => json!({}),
                };
                json!([m, answer, c[2]])
            }).collect())
        });
    (client, store)
}

/// Review follow-up: a new template changed while it was being created (the editor kept open)
/// is not created twice by its next Save: the form becomes the new template's, so the second
/// Save (its button or Ctrl+S) updates it. Unchanged, the editor closes after the create, as
/// the filter editor does after its save.
#[test]
fn a_new_template_saved_again_after_its_create_is_updated_not_created_twice() {
    let _scope = settings::CacheScope::new();
    let (server, store) = template_store();
    // created and edited while the create is on its way
    let mut p = super::composing::tests::page();
    let cache = p.srv.clone().unwrap();
    press_local(&mut p, composing::NEW);
    type_into(&mut p, "server.tpl.name", "Weekly");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.tpl.create".into()));
    apply_queued(&mut p);
    let create = crate::server_settings::button("server.tpl.create", &cache).expect("the first Save");
    type_into(&mut p, "server.tpl.subject", "Status for {{date}}");
    apply_queued(&mut p);
    create(&server, &cache).expect("created");
    let made = store.lock().unwrap().templates();
    assert_eq!(made.len(), 1, "one template created");
    let id = made[0]["id"].as_str().unwrap().to_string();
    {
        let k = cache.lock().unwrap();
        assert_eq!(k.tpl_edit, id, "the open form is now the new template's");
        assert_eq!(k.tpl_subject, "Status for {{date}}", "with the change typed meanwhile");
    }
    p.load();
    assert!(p.rows.iter().any(|r| r.key == "server.tpl.create" && r.text == "Save changes"), "its Save saves changes");
    // the second Save updates it
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.tpl.create".into()));
    let update = crate::server_settings::button("server.tpl.create", &cache).expect("the second Save");
    update(&server, &cache).expect("updated");
    let after = store.lock().unwrap().templates();
    assert_eq!(after.len(), 1, "still one template: {after:?}");
    assert_eq!(after[0]["id"], id.as_str(), "the same one");
    assert_eq!(after[0]["subject"], "Status for {{date}}", "the second Save wrote the change");
    let set = ("Mailbox/set".to_string(), vec![id.clone()]);
    assert_eq!(store.lock().unwrap().sets, [set.clone(), set], "two writes of the one id: the create, then the update");
    assert!(settle(&p), "the window closes it once the page was read again");
    assert!(!cache.lock().unwrap().tpl_open && cache.lock().unwrap().tpl_edit.is_empty(), "saved unchanged: the editor closed");

    // unchanged while it was created: the editor closes at once, nothing left to save again
    let (server, store) = template_store();
    let mut p = super::composing::tests::page();
    let cache = p.srv.clone().unwrap();
    press_local(&mut p, composing::NEW);
    type_into(&mut p, "server.tpl.name", "Daily");
    p.key(&KeyName::Char('s'), ctrl(), None);
    apply_queued(&mut p);
    crate::server_settings::button("server.tpl.create", &cache).expect("Save")(&server, &cache).expect("created");
    assert!(settle(&p), "the window closes it once the page was read again");
    assert!(!cache.lock().unwrap().tpl_open && cache.lock().unwrap().tpl_edit.is_empty(), "the editor closed");
    // a Save pressed again (the window's stale press) runs, if it is a job at all: still one template
    if let Some(again) = crate::server_settings::button("server.tpl.create", &cache) { let _ = again(&server, &cache); }
    p.load();
    assert!(p.rows.iter().all(|r| r.key != "server.tpl.create"), "no Save to press again");
    let s = store.lock().unwrap();
    let ids: Vec<String> = s.templates().iter().map(|t| t["id"].as_str().unwrap().to_string()).collect();
    assert_eq!(ids.len(), 1, "one template: {ids:?}");
    assert_eq!(s.sets, [("Mailbox/set".to_string(), ids)], "one write, of that template");
}

/// Review A1: typing still in a field (not applied to the form: the caret is in it) while a
/// new template's create is on its way keeps the editor open with the typing, as the template
/// created; the next Save writes it as an update of that template. Before, the create's
/// answer closed the editor and the reload dropped the typing.
#[test]
fn typing_not_applied_yet_survives_a_finished_create() {
    let _scope = settings::CacheScope::new();
    let (server, store) = template_store();
    let mut p = super::composing::tests::page();
    let cache = p.srv.clone().unwrap();
    press_local(&mut p, composing::NEW);
    type_into(&mut p, "server.tpl.name", "Weekly");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.tpl.create".into()));
    apply_queued(&mut p);
    let create = crate::server_settings::button("server.tpl.create", &cache).expect("the Save");
    // typed, not applied: the page holds it
    type_into(&mut p, "server.tpl.subject", "Status for {{date}}");
    assert!(p.pending.as_ref().is_some_and(|t| t.key == "server.tpl.subject"), "unflushed");
    assert!(cache.lock().unwrap().tpl_subject.is_empty(), "not in the form yet");
    create(&server, &cache).expect("created");
    let id = store.lock().unwrap().templates()[0]["id"].as_str().unwrap().to_string();
    assert!(cache.lock().unwrap().tpl_open && cache.lock().unwrap().tpl_edit == id, "the editor stays, as the template created");
    p.load();
    assert!(p.rows.iter().any(|r| r.key == "server.tpl.subject" && r.text == "Status for {{date}}"), "the typing is still shown");
    // Ctrl+S: the typing goes first, then the update of the same template
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.tpl.create".into()));
    assert_eq!(apply_queued(&mut p), ["server.tpl.subject"]);
    crate::server_settings::button("server.tpl.create", &cache).expect("the second Save")(&server, &cache).expect("updated");
    let s = store.lock().unwrap();
    assert_eq!(s.templates().len(), 1);
    assert_eq!(s.templates()[0]["subject"], "Status for {{date}}");
    let set = ("Mailbox/set".to_string(), vec![id]);
    assert_eq!(s.sets, [set.clone(), set]);
}

/// Review A1: an existing template saved while it is changed further stays open as the template
/// now stored, so its next Save is checked against that save (it was checked against the copy
/// the editor opened with, and failed as "changed elsewhere" against the user's own update).
#[test]
fn an_edited_template_saved_twice_is_checked_against_its_own_last_save() {
    let _scope = settings::CacheScope::new();
    let (server, store) = template_store();
    let stored = json!({"id": "t1", "name": "Project follow-up", "subject": "Follow-up on {{project}}", "category": "Work", "body": "Hi",
        "createdAt": "2026-12-01T09:00:00Z", "updatedAt": "2026-12-01T09:00:00Z"});
    store.lock().unwrap().meta.insert("org.bulwarkmail.template.t1".into(), stored.clone());
    let mut p = super::composing::tests::page();
    let cache = p.srv.clone().unwrap();
    cache.lock().unwrap().templates = vec![stored];
    p.load();
    press_local(&mut p, "server.tpl.edit:t1");
    type_into(&mut p, "server.tpl.subject", "Follow-up: {{project}}");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.tpl.create".into()));
    apply_queued(&mut p);
    let first = crate::server_settings::button("server.tpl.create", &cache).expect("the first Save");
    type_into(&mut p, "server.tpl.body", "Hi there");
    first(&server, &cache).expect("updated");
    {
        let k = cache.lock().unwrap();
        assert_eq!(k.tpl_edit, "t1", "still open");
        let now = &store.lock().unwrap().meta["org.bulwarkmail.template.t1"];
        assert_eq!(k.tpl_old.as_ref().map(|t| &t["updatedAt"]), Some(&now["updatedAt"]), "checked against its own save");
    }
    p.load();
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.tpl.create".into()));
    assert_eq!(apply_queued(&mut p), ["server.tpl.body"]);
    crate::server_settings::button("server.tpl.create", &cache).expect("the second Save")(&server, &cache).expect("not refused as changed elsewhere");
    let s = store.lock().unwrap();
    assert_eq!(s.templates().len(), 1);
    assert_eq!((s.templates()[0]["subject"].as_str(), s.templates()[0]["body"].as_str()), (Some("Follow-up: {{project}}"), Some("Hi there")));
    assert_eq!(s.sets.len(), 2);
}

/// Review A2: a create that ends after its editor closed and another New template was started
/// never makes the second editor the first template's: the second's Save creates its own.
#[test]
fn a_late_create_is_not_adopted_by_the_next_new_template() {
    let _scope = settings::CacheScope::new();
    let (server, store) = template_store();
    let mut p = super::composing::tests::page();
    let cache = p.srv.clone().unwrap();
    press_local(&mut p, composing::NEW);
    type_into(&mut p, "server.tpl.name", "First");
    p.key(&KeyName::Char('s'), ctrl(), None);
    apply_queued(&mut p);
    let create = crate::server_settings::button("server.tpl.create", &cache).expect("the first Save");
    // closed, then a New template started before the first create's answer
    press_local(&mut p, "server.tpl.cancel");
    press_local(&mut p, composing::NEW);
    type_into(&mut p, "server.tpl.name", "Second");
    apply_queued(&mut p);
    create(&server, &cache).expect("created");
    {
        let k = cache.lock().unwrap();
        assert!(k.tpl_open && k.tpl_edit.is_empty(), "the second editor is still a new template: {:?}", k.tpl_edit);
        assert_eq!(k.tpl_name, "Second");
    }
    p.load();
    p.key(&KeyName::Char('s'), ctrl(), None);
    apply_queued(&mut p);
    crate::server_settings::button("server.tpl.create", &cache).expect("the second Save")(&server, &cache).expect("created");
    let s = store.lock().unwrap();
    let mut names: Vec<_> = s.templates().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
    names.sort();
    assert_eq!(names, ["First", "Second"], "two templates, each its own");
    assert_eq!(s.sets.len(), 2);
    assert_ne!(s.sets[0].1, s.sets[1].1, "two ids");
}

/// Review: Out of office's template picker ends with one Cancel, its footer's (Cancel | Use
/// template), in every window: the toggle above it, which became a second "Cancel" while the
/// picker was open, is gone until the picker closes, then is "Use template…" again.
#[test]
fn the_template_picker_shows_one_cancel() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    for (w, h) in super::window_tests::WINDOWS {
        let mut p = open_ended_form("out-of-office template");
        super::window_tests::draw_in_window(&mut p, &mut gfx, w, h, false, &Metrics::DEFAULT);
        assert!(p.rows.iter().all(|r| r.key != "vacation.templateToggle" && r.text != "Cancel"), "{w}x{h}: a Cancel above the picker");
        let footer = p.footer_of("server.vacation.useTemplate").unwrap_or_else(|| panic!("{w}x{h}: the picker's footer"));
        assert_eq!((footer.cancel.as_str(), footer.cancel_text.as_str()), ("vacation.templateCancel", "Cancel"));
        assert_eq!(p.footer_press("server.vacation.useTemplate", Some(Slot::Cancel)), Some(Act::Redraw));
        super::window_tests::draw_in_window(&mut p, &mut gfx, w, h, false, &Metrics::DEFAULT);
        let toggle = p.rows.iter().find(|r| r.key == "vacation.templateToggle").expect("the toggle is back");
        assert_eq!(toggle.text, "Use template\u{2026}");
        assert!(p.footer_of("server.vacation.useTemplate").is_none() && p.rows.iter().all(|r| r.key != "server.vacation.useTemplate"));
    }
}

/// Review: with New app password and New API key both open and empty, typing the app's name
/// lets the app password's Create act and keeps the API key's held: its Create still says why
/// (typing in one used to drop the other's reason, and its Create then skipped the guard).
#[test]
fn typing_one_credentials_name_keeps_the_others_held_reason() {
    let _scope = settings::CacheScope::new();
    let mut p = open_ended_form("app password");
    assert!(crate::server_settings::button("server.sec.key.new", p.srv.as_ref().unwrap()).is_none());
    p.load();
    paint(&mut p);
    let why = "Enter a name to create it.";
    for create in ["server.sec.app.create", "server.sec.key.create"] {
        assert_eq!(p.footer_held(create), Some(why), "{create}: empty");
    }
    type_into(&mut p, "server.sec.app.desc", "Phone");
    assert_eq!(p.footer_held("server.sec.app.create"), None, "named: it can act");
    assert_eq!(p.footer_press("server.sec.app.create", Some(Slot::Button)), None, "its press goes on");
    assert_eq!(p.footer_held("server.sec.key.create"), Some(why), "the API key's reason stays");
    assert_eq!(p.footer_press("server.sec.key.create", Some(Slot::Button)), Some(Act::Say(why.into())));
    // emptied again: held again, the other untouched
    type_into(&mut p, "server.sec.app.desc", " ");
    assert_eq!(p.footer_held("server.sec.app.create"), Some(why));
    assert_eq!(p.footer_held("server.sec.key.create"), Some(why));
}

/// The key of the row the keyboard is on.
fn focused_key(p: &Page) -> Option<String> {
    p.form.focus_id().and_then(|id| p.form_row_index(id)).and_then(|i| p.rows.get(i)).map(|r| r.key.clone())
}

/// Review A5: a template or a filter opened from the third of several search results and
/// closed comes back to the results with the keyboard on that third result (it landed on the
/// first match); when that result is gone meanwhile, on the first match.
#[test]
fn closing_an_editor_opened_from_a_search_focuses_its_own_result() {
    let _scope = settings::CacheScope::new();
    let mut p = super::composing::tests::page();
    let cache = p.srv.clone().unwrap();
    cache.lock().unwrap().templates = ["t1", "t2", "t3"].iter().enumerate()
        .map(|(n, id)| json!({"id": id, "name": format!("Email template {}", n + 1), "subject": "", "body": "Hi"})).collect();
    let search = |p: &mut Page| { p.find.field_mut().set_text("email template"); p.search("email template"); paint(p); };
    search(&mut p);
    let results: Vec<String> = p.rows.iter().filter(|r| r.key.starts_with("server.tpl.edit:")).map(|r| r.key.clone()).collect();
    assert_eq!(results, ["server.tpl.edit:t1", "server.tpl.edit:t2", "server.tpl.edit:t3"]);
    let first = focused_key(&p);
    assert_ne!(first.as_deref(), Some("server.tpl.edit:t3"), "a search focuses its first match: {first:?}");
    press_local(&mut p, "server.tpl.edit:t3");
    assert!(p.template_editor_open());
    press_local(&mut p, composing::CANCEL);
    paint(&mut p);
    assert_eq!(p.query, "email template");
    assert_eq!(focused_key(&p).as_deref(), Some("server.tpl.edit:t3"), "back on the result it was opened from");
    // Escape on the editor, as its Cancel
    press_local(&mut p, "server.tpl.edit:t2");
    let Act::Button(cancel) = p.key(&KeyName::Escape, Mods::default(), None) else { panic!("Escape cancels") };
    press_local(&mut p, &cancel);
    paint(&mut p);
    assert_eq!(focused_key(&p).as_deref(), Some("server.tpl.edit:t2"));
    // the result gone meanwhile (deleted elsewhere): the first match
    press_local(&mut p, "server.tpl.edit:t3");
    cache.lock().unwrap().templates.retain(|t| t["id"] != "t3");
    press_local(&mut p, composing::CANCEL);
    paint(&mut p);
    assert_eq!(focused_key(&p), first, "the first match");
}

/// The template store holding template t1, and the Composing page editing it with its subject
/// changed and its Save pressed: the save's job (not run yet).
fn t1_saving() -> (Page, crate::server_settings::Shared, crate::jmap::Client, std::sync::Arc<std::sync::Mutex<TemplateServer>>, crate::security::Job) {
    let (server, store) = template_store();
    let stored = json!({"id": "t1", "name": "Project follow-up", "subject": "Follow-up on {{project}}", "category": "Work", "body": "Hi",
        "createdAt": "2026-12-01T09:00:00Z", "updatedAt": "2026-12-01T09:00:00Z"});
    store.lock().unwrap().meta.insert("org.bulwarkmail.template.t1".into(), stored.clone());
    let mut p = super::composing::tests::page();
    let cache = p.srv.clone().unwrap();
    cache.lock().unwrap().templates = vec![stored];
    p.load();
    press_local(&mut p, "server.tpl.edit:t1");
    type_into(&mut p, "server.tpl.subject", "Follow-up: {{project}}");
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.tpl.create".into()));
    apply_queued(&mut p);
    let save = crate::server_settings::button("server.tpl.create", &cache).expect("the Save");
    (p, cache, server, store, save)
}

/// The stored t1, as the server has it now.
fn stored_t1(store: &std::sync::Mutex<TemplateServer>) -> Value { store.lock().unwrap().meta["org.bulwarkmail.template.t1"].clone() }

/// Review round 6, B1: typing in the template editor after its save went through and before
/// the page was read again (the window's refresh after the write) is kept: the editor stays
/// open as the template stored, with the typing that reached its form and the typing still in
/// a field, and its next Save writes both. The job used to close the editor at once: the
/// typing then went into a closed form and the refresh dropped the editor and its text.
#[test]
fn b1_typing_between_a_template_save_and_the_pages_refresh_is_kept() {
    let _scope = settings::CacheScope::new();
    let (mut p, cache, server, store, save) = t1_saving();
    // the write went through (the job), and before the read that follows it on the queue:
    save(&server, &cache).expect("saved");
    assert_eq!(stored_t1(&store)["subject"], "Follow-up: {{project}}");
    // a field typed and left (its text reaches the form), another still being typed in
    type_into(&mut p, "server.tpl.category", "Clients");
    apply_queued(&mut p);
    type_into(&mut p, "server.tpl.to", "team@example.com");
    assert!(p.pending.as_ref().is_some_and(|t| t.key == "server.tpl.to"), "still in its field");
    // the read of the page after the write (`queue_settings_write`'s `load_parts`)
    crate::server_settings::load("composing", &server, &cache);
    // then the job's answer on the window's thread
    assert!(!settle(&p), "typed since its save: the editor stays");
    p.load();
    assert!(p.template_editor_open());
    {
        let k = cache.lock().unwrap();
        assert_eq!(k.tpl_edit, "t1", "still t1's editor");
        assert_eq!(k.tpl_category, "Clients", "the typing that reached the form");
    }
    let text = |p: &Page, key: &str| p.rows.iter().find(|r| r.key == key).map(|r| r.text.clone());
    assert_eq!(text(&p, "server.tpl.name").as_deref(), Some("Project follow-up"));
    assert_eq!(text(&p, "server.tpl.to").as_deref(), Some("team@example.com"), "the typing still in its field");
    assert!(crate::server_settings::unsaved_forms(&cache).iter().any(|f| f.save == "server.tpl.create"), "asked about before leaving");
    // its next Save writes both, as an update of t1 (checked against the save before)
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.tpl.create".into()));
    apply_queued(&mut p);
    crate::server_settings::button("server.tpl.create", &cache).expect("the second Save")(&server, &cache).expect("updated");
    let t1 = stored_t1(&store);
    assert_eq!((t1["category"].as_str(), t1["defaultRecipients"]["to"].clone()), (Some("Clients"), json!(["team@example.com"])), "{t1}");

    // nothing typed between the save and the read: the editor closes then
    let (p, cache, server, _store, save) = t1_saving();
    save(&server, &cache).expect("saved");
    assert!(cache.lock().unwrap().tpl_edit == "t1", "open until the page was read again");
    crate::server_settings::load("composing", &server, &cache);
    assert!(settle(&p), "closed after the read");
    assert!(cache.lock().unwrap().tpl_edit.is_empty());
}

/// Review round 6, B1: the body's own editor (its typing stays in that editor, not the form)
/// open while the template's save goes through keeps the editor open: its Done then puts the
/// text in the form (it said "the row is no longer on this page" once the save had closed the
/// form under it), and the next Save writes it.
#[test]
fn b1_the_body_editor_open_while_its_template_saves_keeps_its_text() {
    let _scope = settings::CacheScope::new();
    let (mut p, cache, server, store, save) = t1_saving();
    // the body opens in its own editor and is typed in, by its text area
    let body = p.row_by_key(settings::page::COMPOSING, composing::BODY).expect("the body row");
    p.open_lines(body);
    let typed = "Hi {{recipient_name}},\nhere is the update.";
    {
        let l = p.lines.as_mut().expect("the body's editor");
        assert_eq!(l.key, composing::BODY);
        l.area.select_all();
        assert!(l.area.insert(typed));
        assert!(l.dirty());
    }
    assert_eq!(cache.lock().unwrap().tpl_body, "Hi", "in the editor alone");
    // the save goes through, the page is read again, the answer lands
    save(&server, &cache).expect("saved");
    crate::server_settings::load("composing", &server, &cache);
    assert!(!settle(&p), "the body's editor is open: the template's stays");
    p.load();
    assert!(p.template_editor_open() && p.lines.as_ref().is_some_and(|l| l.area.text() == typed));
    // Done puts the text in the form
    match p.close_lines(true) {
        Act::Server(key, value) => { crate::server_settings::edit(&key, &value, &cache); }
        other => panic!("Done did not reach the form: {other:?}"),
    }
    assert!(p.lines.is_none());
    assert_eq!(cache.lock().unwrap().tpl_body, typed);
    assert!(crate::server_settings::unsaved_forms(&cache).iter().any(|f| f.save == "server.tpl.create"));
    // and its Save writes it
    p.load();
    assert_eq!(p.key(&KeyName::Char('s'), ctrl(), None), Act::Button("server.tpl.create".into()));
    apply_queued(&mut p);
    crate::server_settings::button("server.tpl.create", &cache).expect("the second Save")(&server, &cache).expect("updated");
    assert_eq!(stored_t1(&store)["body"], typed);

    // put aside on another page, the body's editor keeps its template open too
    let (mut p, cache, server, _store, save) = t1_saving();
    let body = p.row_by_key(settings::page::COMPOSING, composing::BODY).unwrap();
    p.open_lines(body);
    p.lines.as_mut().unwrap().area.insert(" there");
    assert!(p.open_id(settings::page::GENERAL));
    assert!(p.lines.is_none() && p.drafts.iter().any(|d| d.key == composing::BODY), "put aside");
    save(&server, &cache).expect("saved");
    assert!(!settle(&p), "its draft keeps the template open");
    assert_eq!(cache.lock().unwrap().tpl_edit, "t1");
}

/// Review round 6, S1: a template save that fails says so on the editor it was pressed in only:
/// another editor open meanwhile keeps its own line clear (the failure goes to the window's
/// status line as "Not saved: …", `JobWords::SAVE`).
#[test]
fn s1_a_failed_template_save_is_said_only_on_its_own_editor() {
    let _scope = settings::CacheScope::new();
    let refusing = || crate::jmap::Client::fake("https://mail.example.test", "A",
        &["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail", "urn:ietf:params:jmap:metadata"], |_| Err("Connection closed".into()));
    // its own editor: the reason on it
    let mut p = super::composing::tests::page();
    let cache = p.srv.clone().unwrap();
    press_local(&mut p, "server.tpl.edit:t1");
    type_into(&mut p, "server.tpl.subject", "Changed");
    p.key(&KeyName::Char('s'), ctrl(), None);
    apply_queued(&mut p);
    let failed = crate::server_settings::button("server.tpl.create", &cache).expect("the Save")(&refusing(), &cache);
    assert!(failed.is_err());
    assert!(!cache.lock().unwrap().tpl_error.is_empty(), "said on its editor");
    // another editor opened meanwhile (closed, a New template): its line stays clear
    let mut p = super::composing::tests::page();
    let cache = p.srv.clone().unwrap();
    press_local(&mut p, "server.tpl.edit:t1");
    type_into(&mut p, "server.tpl.subject", "Changed");
    p.key(&KeyName::Char('s'), ctrl(), None);
    apply_queued(&mut p);
    let save = crate::server_settings::button("server.tpl.create", &cache).expect("the Save");
    press_local(&mut p, composing::CANCEL);
    press_local(&mut p, composing::NEW);
    type_into(&mut p, "server.tpl.name", "Second");
    apply_queued(&mut p);
    let failed = save(&refusing(), &cache);
    assert!(failed.as_ref().is_err_and(|e| !e.is_empty()), "the window says it: {failed:?}");
    assert_eq!(crate::server_settings::JobWords::of("server.tpl.create").failed, "Not saved");
    let k = cache.lock().unwrap();
    assert!(k.tpl_error.is_empty(), "not on the other editor: {:?}", k.tpl_error);
    assert_eq!(k.tpl_name, "Second");
}
