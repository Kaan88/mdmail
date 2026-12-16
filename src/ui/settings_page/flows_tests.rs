//! Settings consistency phase 1 (flows H01, H04-H09): unsaved work is never dropped without a
//! question, search and links show the page's own editor and settings, nested editors say Done.
// ime: test fixtures; the editor reports its caret through `Shell::page_ime_rect` (lines_area)
use super::*;

fn paint(p: &mut Page, w: u32, h: u32) {
    let mut bmp = mdshared_text::Bitmap::new(w, h);
    let mut gfx = crate::ui::settings_page::test_gfx();
    let mut anim = Animator::new();
    let mut pt = Painter::new(&mut bmp, &mut gfx, 1.0);
    p.draw(&mut pt, &mdshared_ui::theme::LIGHT, Rect::new(0.0, 0.0, w as f32, h as f32), &Metrics::DEFAULT, true, &mut anim);
}

/// Privacy & security with Trusted senders open and typed into.
fn typed_trusted_senders() -> Page {
    let mut p = Page::new(false, settings::Account::default());
    assert!(p.open_id(settings::page::PRIVACY));
    let i = p.rows.iter().position(|r| r.kind == "textarea" && r.label == "Trusted senders").expect("the editor's row");
    assert_eq!(p.open_lines(i), Act::Redraw);
    p.lines.as_mut().unwrap().area = TextArea::with_text("new@example.test");
    p
}

fn text(p: &Page) -> Option<&str> { p.lines.as_ref().map(|l| l.area.text()) }

#[test]
fn h01_escape_and_cancel_on_a_changed_multiline_editor_ask_and_keep_the_text() {
    let _scope = settings::CacheScope::new();
    let mut p = typed_trusted_senders();
    let close = InlineEditorTarget::CloseLines(settings::page::PRIVACY.into());
    // Escape and the editor's own Cancel ask the shared question; nothing is dropped by asking
    assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::ReplaceInline(close.clone()));
    assert_eq!(text(&p), Some("new@example.test"));
    assert_eq!(p.button_act(SetHit::LinesCancel), Act::ReplaceInline(close.clone()));
    assert_eq!(text(&p), Some("new@example.test"));
    assert!(p.editor_dirty(&close));
    // the question's Discard closes it without the text
    p.discard_editor(&close);
    assert!(p.lines.is_none() && !p.has_unsaved());
    // an unchanged editor closes at once, with no question
    let i = p.rows.iter().position(|r| r.kind == "textarea" && r.label == "Trusted senders").unwrap();
    p.open_lines(i);
    assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::Redraw);
    assert!(p.lines.is_none());
}

#[test]
fn h01_the_questions_save_does_what_the_editors_save_does() {
    let _scope = settings::CacheScope::new();
    let mut p = typed_trusted_senders();
    let close = InlineEditorTarget::CloseLines(settings::page::PRIVACY.into());
    // Trusted senders' Save writes the list (the window's trust-book write)
    assert_eq!(p.save_editor(&close), Act::Button(crate::trustbook::SAVE_KEY.into()));
    assert!(p.lines.is_none());
}

#[test]
fn h01_escape_on_a_changed_folder_or_address_book_asks_and_cancel_on_a_changed_calendar_asks() {
    let _scope = settings::CacheScope::new();
    // Folders: a new folder's typed name
    let mut p = Page::new(false, settings::Account::default());
    let cache = crate::server_settings::demo_identities();
    cache.lock().unwrap().mailboxes = vec![json!({"id":"in", "role":"inbox", "name":"Inbox"}), json!({"id":"p", "name":"Projects"})];
    p.srv = Some(cache);
    assert!(p.open_id(settings::page::FOLDERS));
    p.server_ready = true;
    assert!(p.folders_editor(folders::Editor::NewFolder { choices: vec![], anchor: String::new(), parent: String::new(), name: String::new() }, "server.folder.newname"));
    // unchanged: Escape closes at once
    assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::Redraw);
    assert!(p.folders_view.editor.is_none());
    assert!(p.folders_editor(folders::Editor::NewFolder { choices: vec![], anchor: String::new(), parent: String::new(), name: String::new() }, "server.folder.newname"));
    let i = p.row_by_key(settings::page::FOLDERS, "server.folder.newname").unwrap();
    p.apply(p.control_id(i), FormValue::Text("Receipts".into()));
    assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::ReplaceInline(InlineEditorTarget::CloseFolder));
    assert!(matches!(&p.folders_view.editor, Some(folders::Editor::NewFolder { name, .. }) if name == "Receipts"), "asking keeps the name");
    assert!(p.editor_dirty(&InlineEditorTarget::CloseFolder));
    p.discard_editor(&InlineEditorTarget::CloseFolder);
    assert!(p.folders_view.editor.is_none() && !p.has_unsaved());
}

#[test]
fn h01_cancel_and_escape_on_a_changed_address_book_name_ask() {
    let _scope = settings::CacheScope::new();
    let mut p = Page::new(false, settings::Account::default());
    let cache = crate::server_settings::Shared::default();
    cache.lock().unwrap().books = vec![json!({"id": "main", "name": "Personal", "isDefault": true})];
    p.srv = Some(cache);
    assert!(p.open_id(settings::page::CONTACTS));
    p.server_ready = true;
    p.load();
    assert!(p.contacts_action("contacts.manage.newBook").is_ok());
    let i = p.row_by_key(settings::page::CONTACTS, "server.book.newname").expect("the new book's name");
    p.apply(p.control_id(i), FormValue::Text("Family".into()));
    assert!(matches!(p.contacts_action("contacts.manage.cancel"), Err(contacts::ActionError::CloseEditor)));
    assert!(p.contacts_view.draft_save().is_some(), "Cancel kept the name for the question");
    assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::ReplaceInline(InlineEditorTarget::CloseContact));
    p.discard_editor(&InlineEditorTarget::CloseContact);
    assert!(p.contacts_view.draft_save().is_none() && !p.has_unsaved());
}

#[test]
fn h01_a_changed_filter_closes_only_through_the_question() {
    let _scope = settings::CacheScope::new();
    let mut p = Page::new(false, settings::Account::default());
    let cache = crate::server_settings::Shared::default();
    cache.lock().unwrap().filters_loaded = true;
    crate::rule_settings::press(&mut cache.lock().unwrap(), "new", vec![]);
    crate::rule_settings::edit(cache.lock().unwrap().rule_editor.as_mut().unwrap(), "name", &json!("Draft"));
    p.srv = Some(cache.clone());
    assert!(p.open_id(settings::page::FILTERS));
    let filter = InlineEditorTarget::CloseForm { page: settings::page::FILTERS, save: "server.rule.save" };
    assert!(p.editor_dirty(&filter));
    // Escape is the editor's Cancel, which the window turns into the question (`settings_button`)
    assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::Button("server.rule.close".into()));
    assert_eq!(p.save_editor(&filter), Act::Button("server.rule.save".into()));
    p.discard_editor(&filter);
    assert!(cache.lock().unwrap().rule_editor.is_none());
}

#[test]
fn h06_compact_back_and_ctrl_page_keys_leave_an_open_editor_keeping_its_text() {
    let _scope = settings::CacheScope::new();
    let mut p = typed_trusted_senders();
    p.single = true;
    p.back_list = false;
    paint(&mut p, 520, 480);
    let back = p.back;
    assert!(back.w > 0.0, "the compact page shows its Back arrow");
    p.press(back.cx(), back.cy(), Mods::default(), 1);
    p.release(back.cx(), back.cy());
    assert!(p.back_list, "Back returned to the list of pages");
    assert!(p.lines.is_none() && p.has_unsaved(), "the text was put aside, not dropped");
    // the page again: its draft opens again
    let privacy = p.tabs.iter().position(|t| t.id == settings::page::PRIVACY).unwrap();
    p.open(privacy);
    assert_eq!(text(&p), Some("new@example.test"));
    // Ctrl+Page Down goes on to the next page, the editor put aside
    let ctrl = Mods { ctrl: true, ..Mods::default() };
    assert_eq!(p.key(&KeyName::PageDown, ctrl, None), Act::Redraw);
    assert_ne!(p.tab_id(), settings::page::PRIVACY);
    assert!(p.lines.is_none() && p.has_unsaved());
    assert_eq!(p.key(&KeyName::PageUp, ctrl, None), Act::Redraw);
    assert_eq!(p.tab_id(), settings::page::PRIVACY);
    assert_eq!(text(&p), Some("new@example.test"));
}

#[test]
fn h09_the_drafts_a_leave_would_save_or_discard_are_listed_by_page() {
    let _scope = settings::CacheScope::new();
    let mut p = typed_trusted_senders();
    let cache = crate::server_settings::demo_identities();
    cache.lock().unwrap().mailboxes = vec![json!({"id":"in", "role":"inbox", "name":"Inbox"})];
    p.srv = Some(cache);
    assert!(p.open_id(settings::page::FOLDERS));
    p.server_ready = true;
    assert!(p.folders_editor(folders::Editor::NewFolder { choices: vec![], anchor: String::new(), parent: String::new(), name: String::new() }, "server.folder.newname"));
    let i = p.row_by_key(settings::page::FOLDERS, "server.folder.newname").unwrap();
    p.apply(p.control_id(i), FormValue::Text("Receipts".into()));
    // switching pages keeps both drafts
    assert!(p.open_id(settings::page::GENERAL));
    assert!(p.has_unsaved());
    assert_eq!(p.unsaved_list(), ["Trusted senders (Privacy & security)", "New folder (Folders & tags)"]);
}

#[test]
fn h04_a_transcript_is_closed_by_done_and_its_delete_asks_from_away_from_the_primary_spot() {
    let _scope = settings::CacheScope::new();
    let mut p = Page::new(true, settings::Account::default());
    assert!(p.open_id(settings::page::AI));
    let area = crate::ui::caret::style(TextArea::with_text("You\nHello")).read_only(true);
    p.lines = Some(Lines { key: "chat.view.c1".into(), tab: settings::page::AI.into(), label: "Chat transcript".into(), desc: String::new(),
        area, saving: None, script_before: None, rect: Rect::default(), frame: Rect::default(), save: Rect::default(), cancel: Rect::default(),
        hover: None, header: Default::default(), text_viewport: None, original: String::new(), editable: false, login: Some("x".into()), ready: false });
    let mut bmp = mdshared_text::Bitmap::new(1280, 800);
    let mut gfx = crate::ui::settings_page::test_gfx();
    let mut pt = Painter::new(&mut bmp, &mut gfx, 1.0);
    let page = Rect::new(300.0, 0.0, 980.0, 800.0);
    let layout = p.layout_lines(&mut pt, page, 30.0, 120.0, 13.0).unwrap();
    let l = p.lines.as_ref().unwrap();
    // Done holds the primary spot at the right; Delete transcript… sits at the footer's left
    assert_eq!(layout.save, Some("Done"));
    assert_eq!(layout.cancel, "Delete transcript\u{2026}");
    assert!(l.cancel.right() < l.save.x - 100.0, "delete {:?} is away from Done {:?}", l.cancel, l.save);
    // the delete is only asked for: the window's question deletes after its yes
    assert_eq!(p.button_act(SetHit::LinesCancel), Act::Button(format!("{CHAT_DELETE}c1")));
    assert!(p.lines.is_some());
    // Done and Escape close it, deleting nothing
    assert_eq!(p.button_act(SetHit::LinesSave), Act::Redraw);
    assert!(p.lines.is_none());
}

#[test]
fn h08_nested_text_editors_say_done_and_name_the_save_that_stores_them() {
    let _scope = settings::CacheScope::new();
    let mut p = Page::new(true, settings::Account::default());
    let mut bmp = mdshared_text::Bitmap::new(1280, 800);
    let mut gfx = crate::ui::settings_page::test_gfx();
    let mut pt = Painter::new(&mut bmp, &mut gfx, 1.0);
    let page = Rect::new(300.0, 0.0, 980.0, 800.0);
    for (key, save, parent) in [
        ("server.tpl.body", "Done", Some("template's Save")),
        ("ai.instructions", "Done", Some("page's Save")),
        ("server.ident.f.sig", "Done", Some("section's Save")),
        ("server.sieve.text", "Save and activate", None),
        (crate::trustbook::TEXT_KEY, "Save", None),
    ] {
        p.set_form_rows(vec![SettingRow { key: key.into(), kind: "textarea".into(), text: "Body".into(), ..Default::default() }]);
        assert_eq!(p.open_lines(0), Act::Redraw, "{key}");
        let layout = p.layout_lines(&mut pt, page, 30.0, 120.0, 13.0).unwrap();
        assert_eq!(layout.save, Some(save), "{key}");
        match parent {
            Some(parent) => assert!(layout.hint.contains(parent) && !layout.hint.contains("applies"), "{key}: {}", layout.hint),
            None => assert!(!layout.hint.contains("Saved with"), "{key}: {}", layout.hint),
        }
        p.lines = None;
    }
}

#[test]
fn h05_a_search_shows_tags_and_calendars_with_the_normal_editor_and_returns_after_it() {
    let _scope = settings::CacheScope::new();
    let mut p = Page::new(false, settings::Account::default());
    let cache = crate::server_settings::demo_identities();
    cache.lock().unwrap().mailboxes = vec![json!({"id":"in", "role":"inbox", "name":"Inbox"}), json!({"id":"p", "name":"Projects"})];
    cache.lock().unwrap().calendars = vec![json!({"id":"a", "name":"Personal", "color":"#3b82f6", "isDefault":true})];
    p.srv = Some(cache);
    p.server_ready = true;
    p.search("email tags");
    assert!(p.open_id(settings::page::FOLDERS));
    p.search("email tags");
    let editable = |p: &Page| p.rows.iter().filter(|r| matches!(r.kind.as_str(), "text" | "select")).map(|r| r.key.clone()).collect::<Vec<_>>();
    assert!(editable(&p).is_empty(), "no second editable copy: {:?}", editable(&p));
    assert!(p.rows.iter().any(|r| r.key == "folders.tag.edit:red" && r.text == "Edit"));
    assert_eq!(p.rows.iter().filter(|r| r.label == "New tag").count(), 1, "one New tag");
    // a result opens the page's own editor (the search goes), and closing it brings the result back
    let (edit_tag, focus) = (folders::Editor::EditTag { id: "red".into(), name: "Red".into(), colour: "red".into() }, "tag.rename:red");
    assert!(p.folders_editor(edit_tag, focus));
    assert!(p.query.is_empty() && p.folders_view.editor.is_some());
    assert!(p.close_folders_editor());
    assert_eq!(p.query, "email tags");
    assert_eq!(p.find.text(), "email tags");
    // calendars: New calendar is one button for the page's editor, never a bare second form
    p.search("your calendars");
    assert!(p.open_id(settings::page::CALENDAR));
    p.search("your calendars");
    assert!(editable(&p).is_empty(), "{:?}", editable(&p));
    let new = p.rows.iter().filter(|r| r.key == "server.cal.create").collect::<Vec<_>>();
    assert!(new.len() == 1 && new[0].kind == "button" && new[0].text == "New calendar", "{new:?}");
    let i = p.row_by_key(settings::page::CALENDAR, "server.cal.create").unwrap();
    assert_eq!(p.open_lines(i), Act::None);
    assert_eq!(p.calendar_action("server.cal.create", None), Some(Act::Redraw));
    assert!(p.query.is_empty(), "the editor shows on the page itself");
    assert_eq!(p.calendar_cancel_editor(), Act::Redraw);
    assert_eq!(p.query, "your calendars");
}

#[test]
fn h07_the_memory_sync_link_lands_on_its_switch_with_advanced_hidden_and_keeps_the_preference() {
    let _scope = settings::CacheScope::new();
    Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(false)));
    Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
    let mut p = Page::new(true, settings::Account { email: "memory-sync@example.test".into(), ..Default::default() });
    p.login = Some(crate::login_store::new_id());
    assert!(p.open_id(settings::page::AI), "{:?}", p.tabs.iter().map(|t| &t.id).collect::<Vec<_>>());
    assert_eq!(p.open_memory_sync(), None);
    assert_eq!(p.tab_id(), settings::page::BACKUP);
    assert!(p.row_by_key(settings::page::BACKUP, "deviceSync.only.history").is_some(), "the hidden switch is shown");
    assert_eq!(p.security_focus.as_deref(), Some("deviceSync.only.history"));
    assert_eq!(Settings::load().prefs.get(settings::SHOW_ADVANCED_KEY), Some(&json!(false)), "the preference is unchanged");
    // sync off: the switch that turns it on, with the reason
    Settings::put(crate::device_sync::ENABLED, Some(json!(false)));
    p.find.field_mut().set_text("");
    p.search("");
    assert!(p.open_id(settings::page::AI));
    let why = p.open_memory_sync().expect("the reason");
    assert!(why.contains("Sync between devices"), "{why}");
    assert_eq!(p.security_focus.as_deref(), Some(crate::device_sync::ENABLED));
}
