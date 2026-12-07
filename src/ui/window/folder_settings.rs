//! Settings > Folders: subscription, appearance and the standard-role selectors.
use super::*;
use super::folder_menu::{Ask, FCmd};
use crate::folders::{self, CountMode};

impl Shell {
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
            self.status = crate::ui::settings_page::SERVER_WAIT.as_warning();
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
            self.ask_open(Ask::FolderRole { role, target, assignments, label });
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
