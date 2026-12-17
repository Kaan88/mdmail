//! Settings consistency phase 1 (flows H01, H04-H09): unsaved work is never dropped without a
//! question, search and links show the page's own editor and settings, nested editors say Done.
// ime: test fixtures; the editor reports its caret through `Shell::page_ime_rect` (lines_area)
use super::*;

/// Draws the page as the real window does at `w`×`h` (its reduced content area, list folded).
fn paint(p: &mut Page, w: u32, h: u32) {
    let mut gfx = crate::ui::settings_page::test_gfx();
    super::window_tests::draw_in_window(p, &mut gfx, w, h, false, &Metrics::DEFAULT);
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
    // code H3: the editor and its text stay until the write succeeds
    let (token, typed) = p.trusted_save().expect("the save in progress");
    assert_eq!(typed, "new@example.test");
    assert!(!p.editor_dirty(&close), "a text being saved is not asked about again");
    // refused (or partly saved): it is still there to correct, and still unsaved
    assert!(p.finish_script_save(&token, None));
    assert_eq!(text(&p), Some("new@example.test"));
    assert!(p.editor_dirty(&close) && p.has_unsaved());
    // saved: it closes
    assert_eq!(p.save_editor(&close), Act::Button(crate::trustbook::SAVE_KEY.into()));
    let (token, typed) = p.trusted_save().unwrap();
    assert!(p.finish_script_save(&token, Some(&typed)));
    assert!(p.lines.is_none() && !p.has_unsaved());
}

#[test]
fn h01_escape_on_a_changed_folder_and_cancel_or_escape_on_a_changed_calendar_ask() {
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

    // Calendar: its own Cancel (the editor's pill) and Escape on a changed name both ask
    p.srv.as_ref().unwrap().lock().unwrap().calendars = vec![json!({"id":"a", "name":"Personal", "color":"#3b82f6"})];
    assert!(p.open_id(settings::page::CALENDAR));
    p.server_ready = true;
    assert_eq!(p.calendar_open(calendar::Editor::Edit, "a"), Act::Redraw);
    let i = p.row_by_key(settings::page::CALENDAR, "server.cal.rename:a").expect("the name field");
    p.apply(p.control_id(i), FormValue::Text("Home".into()));
    assert_eq!(p.calendar_action(calendar::SAVE, Some(Slot::Pill)), Some(Act::ReplaceInline(InlineEditorTarget::CloseCalendar)));
    assert!(p.calendar_draft_dirty(), "asking keeps the name");
    assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::ReplaceInline(InlineEditorTarget::CloseCalendar));
    assert!(p.editor_dirty(&InlineEditorTarget::CloseCalendar));
    p.discard_editor(&InlineEditorTarget::CloseCalendar);
    assert!(!p.calendar_editing() && !p.has_unsaved());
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
    p.back_list = false;
    paint(&mut p, 520, 480);
    assert!(p.single, "the real 520x480 window shows one pane");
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

/// Code H3: a refused contacts write keeps the typed name; a category change that went through
/// for some contacts closes the editor (the list is read again) as a full save does.
#[test]
fn h3_a_refused_address_book_or_category_write_keeps_the_typed_name() {
    let _scope = settings::CacheScope::new();
    let mut p = Page::new(false, settings::Account::default());
    let cache = crate::server_settings::Shared::default();
    cache.lock().unwrap().books = vec![json!({"id": "main", "name": "Personal", "isDefault": true})];
    p.srv = Some(cache);
    assert!(p.open_id(settings::page::CONTACTS));
    p.server_ready = true;
    p.load();
    for (category, partial) in [(false, false), (true, false)] {
        assert!(p.contacts_action("contacts.manage.newBook").is_ok());
        let i = p.row_by_key(settings::page::CONTACTS, "server.book.newname").unwrap();
        p.apply(p.control_id(i), FormValue::Text("Family".into()));
        let save = p.contacts_write_started(&editor_save());
        p.contacts_write_finished(&save, "Refused", false, category, partial);
        assert!(p.contacts_view.editing() && p.contacts_view.draft_save().is_some(), "category={category}: the name stays");
        p.discard_editor(&InlineEditorTarget::CloseContact);
    }
    // partly applied: reconciled (closed and read again), not kept as if nothing happened
    assert!(p.contacts_action("contacts.manage.newBook").is_ok());
    let i = p.row_by_key(settings::page::CONTACTS, "server.book.newname").unwrap();
    p.apply(p.control_id(i), FormValue::Text("Family".into()));
    let save = p.contacts_write_started(&editor_save());
    p.contacts_write_finished(&save, "2 contacts updated, 1 refused", false, true, true);
    assert!(!p.contacts_view.editing());
    // code review round 3: the first response lost, nothing confirmed (the category report the
    // window converts): the name stays, as for a refusal, until the list read again shows it
    assert!(p.contacts_action("contacts.manage.newBook").is_ok());
    let i = p.row_by_key(settings::page::CONTACTS, "server.book.newname").unwrap();
    p.apply(p.control_id(i), FormValue::Text("Family".into()));
    let lost = crate::contacts::categories::Report { uncertain: 60, unattempted: 145, detail: Some("Connection closed".into()), ..Default::default() };
    let (ok, message, partial) = lost.outcome();
    let save = p.contacts_write_started(&editor_save());
    p.contacts_write_finished(&save, &message, ok, true, partial);
    assert!(p.contacts_view.editing() && p.contacts_view.draft_save().is_some(), "an unconfirmed change keeps the name");
}

/// Flows R1: a typed masked-address description is a draft: switching address, collapsing or
/// paging asks (the press goes on after), it is in the leave list, and Discard restores it.
#[test]
fn r1_a_typed_masked_address_description_is_asked_about() {
    let _scope = settings::CacheScope::new();
    let mut p = Page::new(false, settings::Account::default());
    let cache = crate::server_settings::Shared::default();
    {
        let mut k = cache.lock().unwrap();
        k.masked = (0..3).map(|i| crate::masked::Masked { id: format!("m{i}"), email: format!("m{i}@example.test"),
            description: Some(format!("Shop {i}")), enabled: true, for_domain: None }).collect();
        k.masked_state = 1;
    }
    // opened as the Edit button does: its description is what the typed one is unsaved against
    crate::server_settings::button("server.masked.open:m0", &cache);
    assert_eq!(cache.lock().unwrap().masked_desc, "Shop 0");
    p.srv = Some(cache.clone());
    assert!(p.open_id(settings::page::SECURITY));
    assert!(p.form_replacing("server.masked.open:m1").is_none(), "unchanged: nothing to ask");
    cache.lock().unwrap().masked_desc = "Groceries".into();
    // another address opened replaces it; collapsing it or paging away closes it (the question says which)
    for (key, closes) in [("server.masked.open:m1", false), ("server.masked.open:m0", true), ("server.masked.next", true), ("server.masked.prev", true)] {
        let ask = p.form_replacing(key).unwrap_or_else(|| panic!("{key} asks"));
        assert_eq!(ask, InlineEditorTarget::ReplaceForm { page: settings::page::SECURITY, save: crate::server_settings::MASKED_SAVE, then: key.into(), closes });
        assert_eq!(ask.closes(), closes, "{key}");
    }
    assert!(p.has_unsaved());
    assert!(p.unsaved_list().iter().any(|d| d == "Masked address description (Password & sign-in)"), "{:?}", p.unsaved_list());
    let replace = p.form_replacing("server.masked.open:m1").unwrap();
    assert_eq!(p.save_editor(&replace), Act::Button(crate::server_settings::MASKED_SAVE.into()));
    p.discard_editor(&replace);
    assert_eq!(cache.lock().unwrap().masked_desc, "Shop 0");
    assert!(!p.has_unsaved() && p.form_replacing("server.masked.open:m1").is_none());
}

/// Flows R5: opening another address or template, or Cancel, while the form is changed asks
/// the shared question (no "Click again to discard"), and the picked item opens after.
#[test]
fn r5_another_address_or_template_while_changed_asks_and_opens_after() {
    let _scope = settings::CacheScope::new();
    let mut p = Page::new(false, settings::Account::default());
    let cache = crate::server_settings::demo_identities();
    p.srv = Some(cache.clone());
    assert!(p.open_id(settings::page::COMPOSING));
    crate::server_settings::button("server.tpl.new", &cache);
    crate::server_settings::edit("server.tpl.name", &json!("Weekly"), &cache);
    for (key, closes) in [("server.tpl.new", false), ("server.tpl.cancel", true), ("server.tpl.edit:t9", false)] {
        assert_eq!(p.form_replacing(key), Some(InlineEditorTarget::ReplaceForm { page: settings::page::COMPOSING, save: "server.tpl.create", then: key.into(), closes }), "{key}");
    }
    let replace = p.form_replacing("server.tpl.edit:t9").unwrap();
    p.discard_editor(&replace);
    assert!(p.form_replacing("server.tpl.edit:t9").is_none(), "discarded: the press goes straight on");
    // an address
    assert!(p.open_id(settings::page::ACCOUNT));
    let id = cache.lock().unwrap().identities.first().and_then(|i| i["id"].as_str().map(String::from)).expect("a demo address");
    crate::server_settings::button(&format!("server.ident.edit:{id}"), &cache);
    crate::server_settings::edit("server.ident.f.name", &json!("Robin (desk)"), &cache);
    for key in ["server.ident.new".to_string(), "server.ident.cancel".to_string(), "server.ident.edit:other".to_string()] {
        let ask = p.form_replacing(&key);
        assert!(matches!(ask, Some(InlineEditorTarget::ReplaceForm { save: "server.ident.save", .. })), "{key}");
        // flows F4 (round 3): Cancel is asked about as closing the form, the others as replacing it
        assert_eq!(ask.unwrap().closes(), key == "server.ident.cancel", "{key}");
    }
    assert!(p.form_replacing(&format!("server.ident.edit:{id}")).is_none(), "the same address: nothing replaced");
}

/// Flows R2 and R3: a calendar result opens its editor even when that editor is already open
/// behind the search, and every colour result goes through the colour editor (never a write).
#[test]
fn r2_r3_calendar_results_open_the_editor_again_and_colours_go_through_it() {
    let _scope = settings::CacheScope::new();
    let mut p = Page::new(false, settings::Account::default());
    let cache = crate::server_settings::Shared::default();
    cache.lock().unwrap().calendars = vec![json!({"id":"b", "name":"Birthdays", "color":"#8764b8"})];
    p.srv = Some(cache);
    p.server_ready = true;
    p.search("calendar");
    assert!(p.open_id(settings::page::CALENDAR));
    p.search("calendar");
    p.server_ready = true;
    assert!(!p.rows.iter().any(|r| r.kind == "select" && r.key.starts_with("server.cal.color:")), "no bare colour chooser in results");
    assert!(p.rows.iter().any(|r| r.key == "calendar.colour:b" && r.kind == "button"));
    assert!(!p.rows.iter().any(|r| r.key == "calset:b" && r.kind == "button"), "the Edit result has its own key");
    // edit, type, search again: the same Edit brings the editor (and its draft) back
    assert_eq!(p.calendar_action("calendar.edit:b", None), Some(Act::Redraw));
    let i = p.row_by_key(settings::page::CALENDAR, "server.cal.rename:b").unwrap();
    p.apply(p.control_id(i), FormValue::Text("Family birthdays".into()));
    p.find.field_mut().set_text("calendar");
    p.search("calendar");
    assert!(p.row_by_key(settings::page::CALENDAR, "server.cal.rename:b").is_none(), "the results hide it");
    assert_eq!(p.calendar_action("calendar.edit:b", None), Some(Act::Redraw));
    assert!(p.query.is_empty(), "the search went");
    assert!(p.row_by_key(settings::page::CALENDAR, "server.cal.rename:b").is_some() && p.calendar_draft_dirty(), "the draft shows");
    // a colour picked from a stray chooser opens the colour editor, it writes nothing
    p.discard_editor(&InlineEditorTarget::CloseCalendar);
    let act = p.calendar_apply("server.cal.color:b", &FormValue::Choice(1));
    assert_eq!(act, Some(Act::Redraw));
    assert!(p.calendar_editing(), "the colour editor opened, with its Save and Cancel");
}

/// Flows R8: the search returns the same way after Cancel, Discard and a Save that went
/// through, and a save of every draft restores it only at its end.
#[test]
fn r8_search_return_after_cancel_discard_save_and_after_a_save_of_every_draft() {
    let _scope = settings::CacheScope::new();
    let mut p = Page::new(false, settings::Account::default());
    let cache = crate::server_settings::Shared::default();
    cache.lock().unwrap().books = vec![json!({"id": "main", "name": "Personal", "isDefault": true}), json!({"id": "work", "name": "Work"})];
    p.srv = Some(cache.clone());
    p.server_ready = true;
    // Contacts: a successful save returns to the result
    p.find.field_mut().set_text("work");
    p.search("work");
    assert!(p.open_id(settings::page::CONTACTS));
    p.search("work");
    p.server_ready = true;
    assert!(p.contacts_action("server.book.rename:work").is_ok());
    assert!(p.query.is_empty());
    let i = p.row_by_key(settings::page::CONTACTS, "server.book.rename:work").unwrap();
    p.apply(p.control_id(i), FormValue::Text("Office".into()));
    let save = p.contacts_write_started(&editor_save());
    p.contacts_write_finished(&save, "Address books updated.", true, false, false);
    assert_eq!(p.query, "work", "back at the result");
    // Filters: a filter opened from the results and closed unchanged returns to them
    cache.lock().unwrap().filters_loaded = true;
    p.find.field_mut().set_text("filter");
    p.search("filter");
    assert!(p.open_id(settings::page::FILTERS));
    p.search("filter");
    p.leave_search_for_editor();
    crate::rule_settings::press(&mut cache.lock().unwrap(), "new", vec![]);
    p.load();
    assert!(p.query.is_empty());
    crate::rule_settings::press(&mut cache.lock().unwrap(), "close", vec![]);
    p.load();
    assert_eq!(p.query, "filter", "Escape on an unchanged filter goes back to the results");
    // a save of every draft: the search comes back once, after the save, not in the middle
    let mut p = Page::new(false, settings::Account::default());
    p.srv = Some(crate::server_settings::Shared::default());
    p.find.field_mut().set_text("email tags");
    p.search("email tags");
    assert!(p.open_id(settings::page::FOLDERS));
    p.search("email tags");
    assert!(p.folders_editor(folders::Editor::NewTag, settings::TAG_NEW_NAME));
    assert!(p.query.is_empty());
    p.begin_save();
    assert!(p.close_folders_editor());
    assert!(p.query.is_empty(), "not restored in the middle of the save");
    p.end_save();
    assert_eq!(p.query, "email tags", "restored when the save is over");
}

/// Flows R9: the question about a nested text names Done and the Save that stores it.
#[test]
fn r9_a_nested_texts_question_is_about_done() {
    let _scope = settings::CacheScope::new();
    let mut p = Page::new(true, settings::Account::default());
    p.set_form_rows(vec![SettingRow { key: "ai.instructions".into(), kind: "textarea".into(), label: "Instructions".into(), text: "Be brief".into(), ..Default::default() }]);
    assert_eq!(p.open_lines(0), Act::Redraw);
    assert_eq!(p.nested_lines(), Some(("Instructions".into(), "Saved with the page's Save")));
    p.lines = None;
    p.set_form_rows(vec![SettingRow { key: crate::trustbook::TEXT_KEY.into(), kind: "textarea".into(), label: "Trusted senders".into(), ..Default::default() }]);
    p.open_lines(0);
    assert_eq!(p.nested_lines(), None, "Trusted senders' Save writes: its question says Save");
}

/// Flows R4: keep editing sends the keyboard back to the inline editor's field.
#[test]
fn r4_keep_editing_refocuses_the_drafts_field() {
    let _scope = settings::CacheScope::new();
    let mut p = Page::new(false, settings::Account::default());
    let cache = crate::server_settings::demo_identities();
    p.srv = Some(cache);
    assert!(p.open_id(settings::page::FOLDERS));
    p.server_ready = true;
    assert!(p.folders_editor(folders::Editor::NewTag, settings::TAG_NEW_NAME));
    paint(&mut p, 1280, 800);
    // the editor's Cancel took the focus; the question's Cancel gives it back to the name
    let cancel = p.form.rows().iter().filter_map(|r| r.id()).last().unwrap();
    p.form.focus_row(cancel);
    p.find_focus = true;
    p.keep_editing();
    paint(&mut p, 1280, 800);
    let name = p.form_id(p.row_by_key(settings::page::FOLDERS, settings::TAG_NEW_NAME).unwrap()).unwrap();
    assert_eq!(p.form.focus_id(), Some(name));
    assert!(!p.find_focus);
}

/// The open contacts editor's own Save, as `contacts_action` gives it (what it names does not
/// matter to the editor's answer).
fn editor_save() -> super::contacts::Write {
    super::contacts::Write::Book(crate::server_settings::BookChange::Create("Family".into()))
}
