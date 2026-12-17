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
/// only while the name keeps 90 px, else on a line of their own under it; never over the name
/// or the switch. In the real window, smallest and wide, light and dark, 100% and 200% text.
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
                        } else if edit.y < head.bottom() - 1.0 || edit.y < switch.bottom() {
                            failures.push(format!("{case}: {key}: Edit {edit:?} under neither the name's line {head:?} nor the switch {switch:?}"));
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
/// default), Move up and Move down where it can go, then the red Delete calendar… last (not for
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
            (format!("calendar.menu.reminders:{id}"), "Default reminders\u{2026}", false),
            (format!("calendar.menu.colour:{id}"), "Change colour\u{2026}", false),
        ];
        if !default { want.push((format!("server.cal.default:{id}"), "Set as default", false)); }
        if n > 0 { want.push((format!("calendar.menu.up:{id}"), "Move up", false)); }
        if n + 1 < cards.len() { want.push((format!("calendar.menu.down:{id}"), "Move down", false)); }
        if !default { want.push((format!("server.cal.delete:{id}"), "Delete calendar\u{2026}", true)); }
        assert_eq!(menu.iter().map(|(k, l, _, _, d)| (k.clone(), *l, *d)).collect::<Vec<_>>(), want, "calendar {id}");
        assert!(menu.iter().all(|(_, _, _, enabled, _)| *enabled), "calendar {id}: every item it lists can be done");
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
