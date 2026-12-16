//! Settings > Folders: subscription, appearance and the standard-role selectors.
use super::*;
use super::folder_menu::{Ask, FCmd};
use crate::folders::{self, CountMode};
use crate::ui::settings_page::folders::{self as rd, Editor, Question, Scan};

impl Shell {
    pub(super) fn folders_page_button(&mut self, cx: &mut Cx<'_, Msg>, key: &str) -> bool {
        let Some(page) = self.settings_page.as_ref().filter(|p| p.tab_id() == settings::page::FOLDERS) else { return false };
        let split = key.split_once(':');
        match key {
            rd::CANCEL => {
                // a changed folder or tag asks Save / Discard / Cancel first, as Escape does
                if page.folder_draft_changed() {
                    self.ask_replace_settings_editor(crate::ui::settings_page::InlineEditorTarget::CloseFolder);
                } else {
                    self.settings_page.as_mut().unwrap().close_folders_editor();
                }
                return true;
            }
            rd::NEW_TAG => {
                let page = self.settings_page.as_mut().unwrap();
                if !page.folders_editor(Editor::NewTag, settings::TAG_NEW_NAME) {
                    self.ask_replace_settings_editor(crate::ui::settings_page::InlineEditorTarget::Folder(key.into()));
                }
                return true;
            }
            rd::SCAN => { self.scan_folder_tags(cx); return true; }
            rd::CONFIRM => { self.confirm_folders_row(cx); return true; }
            k if k.starts_with(rd::ADOPT) => {
                let id = &k[rd::ADOPT.len()..];
                if !matches!(&page.folders_view.scan, Some(Scan::Done(Ok(result))) if result.found.iter().any(|(found, _)| found == id)) { return true; }
                let login = page.login.clone().unwrap_or_else(mail::view_login);
                match crate::tags::adopt(&login, id) {
                    Ok(()) => {
                        self.status = Status::success("Tag added");
                        self.settings_page.as_mut().unwrap().load();
                        self.folders_changed(cx);
                    }
                    Err(e) => self.status = e.as_error(),
                }
                return true;
            }
            settings::TAG_NEW_CREATE if matches!(page.folders_view.editor, Some(Editor::NewTag)) => {
                let page = self.settings_page.as_mut().unwrap();
                self.status = match page.create_tag() {
                    Ok(_) => { page.close_folders_editor(); Status::success("Tag created") }
                    Err(e) => Status::error(e),
                };
                self.folders_changed(cx);
                return true;
            }
            rd::SAVE | "server.folder.create" if page.folders_view.editor.is_some() => {
                self.save_folders_editor(cx, key);
                return true;
            }
            _ => {}
        }
        let boxes = page.folder_boxes();
        let folder = |id| boxes.iter().find(|m| m["id"] == id);
        let (editor, focus) = match split {
            Some(("folders.tag.edit", id)) => {
                let login = page.login.clone().unwrap_or_else(mail::view_login);
                let Some(tag) = crate::tags::defs_for(&login).into_iter().find(|t| t.id == id) else { return true };
                (Editor::EditTag { id: id.into(), name: tag.label, colour: tag.color }, format!("tag.rename:{id}"))
            }
            Some(("tag.delete", id)) => {
                let login = page.login.clone().unwrap_or_else(mail::view_login);
                let defs = crate::tags::defs_for(&login);
                if defs.iter().any(|tag| crate::tags::is_descendant(&tag.id, id)) {
                    self.status = "Delete the tags inside it first.".as_error();
                    return true;
                }
                let (title, body, action) = self.ask_words(&Ask::TagDelete(id.into()));
                (Editor::Confirm { question: Question::Tag(id.into()), title, body, action }, rd::CONFIRM.into())
            }
            _ => {
                let (kind, id) = split.unwrap_or((key, ""));
                if !matches!(kind, rd::NEW_FOLDER | "folders.sub" | "folders.rename" | "folders.move" | "server.folder.delete") { return false; }
                if !self.demo && (page.srv.is_none() || page.waits_for_server()) {
                    self.status = page.wait_text().as_info();
                    return true;
                }
                match kind {
                    rd::NEW_FOLDER | "folders.sub" => {
                        if kind == "folders.sub" && folder(id).is_none_or(|m| matches!(m["role"].as_str(), Some("trash" | "junk"))) { return true; }
                        (Editor::NewFolder { choices: rd::parent_choices(&boxes, None), anchor: id.into(), parent: id.into(), name: String::new() },
                            "server.folder.newname".into())
                    }
                    "folders.rename" => {
                        let Some(name) = folder(id).and_then(|m| m["name"].as_str()) else { return true };
                        (Editor::RenameFolder { id: id.into(), name: name.into() }, format!("server.folder.rename:{id}"))
                    }
                    "folders.move" => {
                        let choices = rd::parent_choices(&boxes, Some(id));
                        if choices.is_empty() { self.status = "The folder cannot go there.".as_warning(); return true; }
                        (Editor::Move { id: id.into(), choices, parent: None }, "folders.parent".into())
                    }
                    _ => {
                        let Some(m) = folder(id) else { return true };
                        if folders::subtree_has_role(&boxes, id) {
                            self.status = "That folder holds a system folder and is not deleted.".as_warning();
                            return true;
                        }
                        let name = m["name"].as_str().unwrap_or("this folder");
                        let body = if folders::has_children(&boxes, id) {
                            "Its subfolders go too.\nMessages only in these folders move to Trash."
                        } else { "Messages only in this folder move to Trash." };
                        let question = Question::Folder { id: id.into(), subtree: folders::subtree(&boxes, id) };
                        (Editor::Confirm { question, title: format!("Delete the folder “{name}”?"),
                            body: format!("{body}\nThe server may refuse to delete a folder that is in use."), action: "Delete" }, rd::CONFIRM.into())
                    }
                }
            }
        };
        if !self.settings_page.as_mut().unwrap().folders_editor(editor, &focus) {
            self.ask_replace_settings_editor(crate::ui::settings_page::InlineEditorTarget::Folder(key.into()));
        }
        true
    }

    fn save_folders_editor(&mut self, cx: &mut Cx<'_, Msg>, key: &str) {
        let Some(page) = self.settings_page.as_mut().filter(|p| p.folders_view.saving.is_none()) else { return };
        match (key, page.folders_view.editor.clone()) {
            ("server.folder.create", Some(Editor::NewFolder { name, parent, .. })) => {
                let name = name.trim().to_owned();
                if name.is_empty() { self.status = "Enter a folder name.".as_warning(); return; }
                let parent = (!parent.is_empty()).then_some(parent);
                if self.demo {
                    mail::patch_mailboxes(|boxes| {
                        let id = (1..).map(|n| format!("demo-folder-{n}"))
                            .find(|id| boxes.iter().all(|m| m["id"] != *id)).unwrap();
                        boxes.push(json!({"id": id, "name": name, "parentId": parent,
                            "totalEmails": 0, "unreadEmails": 0, "isSubscribed": true}));
                    });
                    page.close_folders_editor();
                    self.folders_changed(cx);
                    self.refresh_folder_settings();
                    self.status = Status::success("Folder created");
                } else {
                    self.run_folder_editor(Box::new(move |c, _| c.create_mailbox(&name, parent.as_deref()).map(|_| ())));
                }
            }
            (rd::SAVE, Some(Editor::RenameFolder { id, name })) => {
                let name = name.trim().to_owned();
                if name.is_empty() { self.status = "Enter a folder name.".as_warning(); return; }
                if self.demo {
                    mail::patch_mailboxes(|boxes| if let Some(m) = boxes.iter_mut().find(|m| m["id"] == id) { m["name"] = json!(name); });
                    page.close_folders_editor();
                    self.folders_changed(cx);
                    self.refresh_folder_settings();
                } else {
                    self.run_folder_editor(Box::new(move |c, _| c.rename_mailbox(&id, &name)));
                }
            }
            (rd::SAVE, Some(Editor::Move { id, parent: Some(parent), .. })) => {
                if !folders::can_move_folder(&page.folder_boxes(), &id, &parent) {
                    self.status = "The folder cannot go there.".as_warning();
                    return;
                }
                self.move_folder(cx, &id, &parent, true);
                if self.demo { self.refresh_folder_settings(); }
            }
            (rd::SAVE, Some(Editor::Move { .. })) => self.status = "Choose a folder.".as_warning(),
            (rd::SAVE, Some(Editor::EditTag { id, name, colour })) => {
                let login = page.login.clone().unwrap_or_else(mail::view_login);
                let mut defs = crate::tags::defs_for(&login);
                let result = page.custom_tag_colour(&colour).and_then(|colour| {
                    crate::tags::rename(&mut defs, &id, &name)?;
                    crate::tags::set_color(&mut defs, &id, &colour);
                    crate::tags::save_for(&login, &defs);
                    Ok(())
                });
                if let Err(e) = result { self.status = e.as_error(); return; }
                page.close_folders_editor();
                self.folders_changed(cx);
                self.status = Status::success("Tag saved");
            }
            _ => {}
        }
    }

    fn run_folder_editor(&mut self, job: crate::security::Job) {
        let Some(page) = self.settings_page.as_mut() else { return };
        if page.waits_for_server() { self.status = page.wait_text().as_info(); return; }
        let token = std::sync::Arc::new(());
        page.folders_view.saving = Some(token.clone());
        self.settings_folder_job(job, token);
    }

    fn confirm_folders_row(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(page) = self.settings_page.as_mut().filter(|p| p.folders_view.saving.is_none()) else { return };
        let Some(Editor::Confirm { question, .. }) = page.folders_view.editor.clone() else { return };
        match question {
            Question::Folder { id, subtree: expected } => {
                let boxes = page.folder_boxes();
                if folders::subtree_has_role(&boxes, &id) { self.status = "That folder holds a system folder and is not deleted.".as_warning(); return; }
                if self.demo {
                    mail::patch_mailboxes(|boxes| boxes.retain(|m| !m["id"].as_str().is_some_and(|id| expected.iter().any(|x| x == id))));
                    page.close_folders_editor();
                    self.folders_changed(cx);
                    self.refresh_folder_settings();
                    self.status = Status::success("Folder deleted");
                } else {
                    self.run_folder_editor(Box::new(move |c, _| {
                        let fresh = c.mailboxes()?;
                        let actual = folders::subtree(&fresh, &id);
                        if !fresh.iter().any(|m| m["id"] == id) || actual.len() != expected.len()
                            || !actual.iter().all(|m| expected.contains(m)) {
                            return Err("The folder tree changed. Review it and try again.".into());
                        }
                        c.delete_folder_tree(&fresh, &id).map(|_| ())
                    }));
                }
            }
            Question::Tag(id) => {
                if self.delete_tag_definition(cx, &id) {
                    self.settings_page.as_mut().unwrap().close_folders_editor();
                }
            }
            Question::Role { role, target, assignments } => {
                if role_assignments(&page.folder_boxes(), &role, target.as_deref()) != assignments {
                    self.status = "The folder roles changed. Review the assignment and try again.".as_warning();
                    page.close_folders_editor();
                    return;
                }
                page.close_folders_editor();
                self.set_folder_role(cx, role, target, assignments);
            }
        }
    }

    fn scan_folder_tags(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(page) = self.settings_page.as_mut() else { return };
        if matches!(page.folders_view.scan, Some(Scan::Running(_))) { return; }
        if self.demo && demo::mockups() {
            let fixture = [json!({"id": "mock-audit", "keywords": {"$label:q3-audit": true, "$label:work": true}})];
            page.folders_view.scan = Some(Scan::Done(Ok(crate::tags::discover(&fixture))));
            page.load();
            cx.request_redraw_all();
            return;
        }
        let Session::Live { client, .. } = &self.session else {
            self.status = "Sign in to scan messages on the server.".as_info();
            return;
        };
        let client = client.clone();
        let token = std::sync::Arc::new(());
        page.folders_view.scan = Some(Scan::Running(token.clone()));
        page.load();
        std::thread::spawn(move || {
            let result = crate::tags::scan(&client);
            post::hop(move |sh, cx| {
                if !sh.is_live(&client) { return; }
                let Some(page) = sh.settings_page.as_mut().filter(|p|
                    matches!(&p.folders_view.scan, Some(Scan::Running(pending)) if std::sync::Arc::ptr_eq(pending, &token))) else { return };
                page.folders_view.scan = Some(Scan::Done(result));
                if page.tab_id() == settings::page::FOLDERS { page.load(); cx.request_redraw_all(); }
            });
        });
    }

    fn settings_mailboxes(&self) -> Vec<Value> {
        self.settings_page.as_ref().and_then(|p| p.srv.as_ref())
            .map(|srv| srv.lock().unwrap_or_else(|e| e.into_inner()).mailboxes.clone())
            .unwrap_or_default()
    }

    pub(super) fn refresh_folder_settings(&mut self) {
        if let Some(p) = self.settings_page.as_mut() {
            if let Some(srv) = p.srv.as_ref().filter(|_| self.demo) {
                srv.lock().unwrap_or_else(|e| e.into_inner()).mailboxes = mail::mailboxes();
            }
            p.load();
        }
    }

    pub(super) fn folder_settings_button(&mut self, cx: &mut Cx<'_, Msg>, key: &str) {
        let Some((kind, id)) = key.split_once(':') else { return };
        let boxes = self.settings_mailboxes();
        // Recover deleted items is a separate JMAP capability on this page. Its absence
        // must not disable controls for folders that have already loaded.
        if boxes.is_empty() {
            self.status = crate::ui::settings_page::SERVER_WAIT.as_info();
            return;
        }
        if kind != "folder.role" && !boxes.iter().any(|m| m["id"] == id) { return; }
        let prefs = settings::Settings::load();
        let scope = mail::folder_scope();
        let appearance = |key| folders::appearance_map(prefs.prefs.get(key), &scope).and_then(|v| v[id].as_str());
        let login = mail::view_login();
        let f = |command| Pick::Folder(login.clone(), command);
        let items = match kind {
            "folder.subscribe" => {
                let on = boxes.iter().any(|m| m["id"] == id && m["isSubscribed"] == false);
                if self.demo {
                    mail::patch_mailboxes(|boxes| for m in boxes {
                        if m["id"] == id { m["isSubscribed"] = json!(on); }
                    });
                    self.folders_changed(cx);
                    self.refresh_folder_settings();
                }
                let id = id.to_string();
                self.folder_write(move |c| c.set_mailbox_subscribed(&id, on),
                    if on { "Subscribed to the folder" } else { "Unsubscribed from the folder" }.into());
                return;
            }
            "folder.icon" => {
                let current = appearance(folders::KEY_ICONS).unwrap_or("default");
                std::iter::once(("Default icon", "default", icons::FOLDER))
                    .chain(folders::ICON_CHOICES.into_iter().map(|(name, glyph)| (name, name, folder_icon(glyph))))
                    .map(|(label, name, glyph)| Item::new(f(FCmd::Icon(id.into(), name.into())), label)
                        .icon(glyph).radio(current == name)).collect()
            }
            "folder.counter" => {
                let current = appearance(folders::KEY_COUNT_MODES).and_then(CountMode::parse);
                std::iter::once(("Default", None))
                    .chain(CountMode::ALL.into_iter().map(|mode| (mode.label(), Some(mode))))
                    .map(|(label, mode)| Item::new(f(FCmd::Counter(id.into(), mode.map_or("", CountMode::name).into())), label)
                        .radio(current == mode)).collect()
            }
            "folder.role" if folders::STANDARD_ROLES.iter().any(|(r, _)| *r == id) => {
                let current = role_holder(&boxes, id);
                let mut items = vec![Item::new(f(FCmd::Role(id.into(), None)), "None").radio(current.is_none())];
                // Include the whole path so two folders with the same name are distinguishable.
                let paths = crate::mailexport::folder_plan(&boxes);
                items.extend(paths.into_iter().map(|p| {
                    let name = crate::assistant::context::mailbox_path(&boxes, &p.id)
                        .and_then(|path| path.strip_prefix('/').map(str::to_owned))
                        .unwrap_or_else(|| p.path.join(" / "));
                    let checked = current == Some(p.id.as_str());
                    Item::new(f(FCmd::Role(id.into(), Some(p.id))), menu::escape_access(&name)).radio(checked)
                }));
                items
            }
            _ => return,
        };
        // Also place the menu inside the settings column when the row was invoked by keyboard.
        let area = self.frame(cx).content;
        let (x, y) = self.pointer;
        let (x, y) = if area.contains(x, y) { (x, y) } else { (area.x + 32.0, area.y + 100.0) };
        let mut m = Menu::new_marked(items, x, y, false).access_keys(true).min_width(200.0);
        m.set_high_contrast(cx.high_contrast());
        self.menu = Some(m.into());
    }

    pub(super) fn folder_role_choice(&mut self, cx: &mut Cx<'_, Msg>, role: String, target: Option<String>) {
        let boxes = self.settings_mailboxes();
        let current = role_holder(&boxes, &role);
        if current == target.as_deref() { return; }
        let Some(id) = target.as_deref().or(current) else { return };
        let account = self.retention_account().map(|(a, _)| a).unwrap_or_default();
        let label = crate::ctxmenu::role_confirm_label(&boxes, id, target.as_ref().map(|_| role.as_str()), &account, &crate::retention::consent());
        let assignments = role_assignments(&boxes, &role, target.as_deref());
        if let Some(label) = label {
            self.settings_commit_typing();
            if let Some(page) = self.settings_page.as_mut().filter(|p| p.tab_id() == settings::page::FOLDERS) {
                if !page.folders_editor(Editor::Confirm {
                    question: Question::Role { role: role.clone(), target: target.clone(), assignments },
                    title: "Change folder role?".into(), body: label, action: "Change role",
                }, rd::CONFIRM) {
                    self.ask_replace_settings_editor(crate::ui::settings_page::InlineEditorTarget::FolderRole { role, target });
                    cx.request_redraw_all();
                }
            }
        } else {
            self.set_folder_role(cx, role, target, assignments);
        }
    }

    pub(super) fn set_folder_role(&mut self, cx: &mut Cx<'_, Msg>, role: String, target: Option<String>, assignments: Vec<(String, Value)>) {
        if self.demo {
            let boxes = mail::mailboxes();
            if let Some(id) = target.as_deref().or_else(|| role_holder(&boxes, &role)) {
                let new_role = target.as_ref().map(|_| role.as_str());
                let account = self.retention_account().map(|(a, _)| a).unwrap_or_default();
                let result = crate::retention::change_roles(&account, &folders::changed_retention_roles(&boxes, id, new_role), || {
                    let patches = folders::role_patches(&boxes, id, new_role);
                    mail::patch_mailboxes(|boxes| for (id, patch) in patches {
                        if let Some(m) = boxes.iter_mut().find(|m| m["id"] == id) { m["role"] = patch["role"].clone(); }
                    });
                    Ok(())
                });
                if let Err(e) = result { self.status = e.as_error(); return; }
                self.folders_changed(cx);
                self.refresh_folder_settings();
            }
        }
        self.folder_write(move |c| {
            let boxes = c.mailboxes()?;
            if role_assignments(&boxes, &role, target.as_deref()) != assignments {
                return Err("The folder roles changed. Review the assignment and try again.".into());
            }
            let Some(id) = target.as_deref().or_else(|| role_holder(&boxes, &role)) else { return Ok(()) };
            if !boxes.iter().any(|m| m["id"] == id) { return Err("That folder no longer exists.".into()); }
            c.set_mailbox_role(&boxes, id, target.as_ref().map(|_| role.as_str()))
        }, "Folder role updated".into());
    }
}

fn role_holder<'a>(boxes: &'a [Value], role: &str) -> Option<&'a str> {
    boxes.iter().find(|m| m["role"] == role).and_then(|m| m["id"].as_str())
}

fn role_assignments(boxes: &[Value], role: &str, target: Option<&str>) -> Vec<(String, Value)> {
    let mut selected: Vec<_> = boxes.iter().filter_map(|m| {
        let id = m["id"].as_str()?;
        (m["role"] == role || Some(id) == target).then(|| (id.to_string(), m["role"].clone()))
    }).collect();
    selected.sort_by(|a, b| a.0.cmp(&b.0));
    selected
}
