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
