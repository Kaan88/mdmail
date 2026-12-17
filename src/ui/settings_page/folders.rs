//! Folders & tags presentation and inline editors. The shared Form owns fields, choices and focus.
use super::{card_fill, row_of, Act, FormValue, Page, RowControls, ControlPress, Slot, SettingRow};
use crate::{folders, settings, tags};
use crate::ui::{icons, press::Press};
use mdshared_ui::{gfx::{Face, Painter, Rect}, menu::{Item, MarkedItem}, theme::Palette};
use serde_json::Value;

pub(crate) const FOLDERS_HEADING: &str = "folders.your-folders";
pub(crate) const TAGS_HEADING: &str = "folders.email-tags";
pub(crate) const NEW_FOLDER: &str = "folders.new";
pub(crate) const NEW_TAG: &str = "folders.tag.new";
pub(crate) const CANCEL: &str = "folders.cancel";
pub(crate) const SAVE: &str = "folders.save";
pub(crate) const SCAN: &str = "folders.scan";
pub(crate) const ADOPT: &str = "folders.adopt:";
pub(super) const PARENT: &str = "folders.parent";
pub(super) const NEW_NAME: &str = "server.folder.newname";
const HEX: &str = "folders.tag.hex";
const ROLES: &str = "Standard folder roles";
/// The key the page gives the Standard folder roles heading: found by it, never by its words
/// (a folder or a tag can be called "Standard folder roles" too).
pub(super) const ROLES_SECTION: &str = "folders.roles";
pub(super) const FOLDER_CARD: &str = "folder-card";
const TAG_CARD: &str = "tag-card";

#[derive(Clone, PartialEq)]
pub(crate) enum Editor {
    NewFolder { choices: Vec<(String, String)>, anchor: String, parent: String, name: String },
    RenameFolder { id: String, name: String },
    Move { id: String, choices: Vec<(String, String)>, parent: Option<String> },
    NewTag,
    EditTag { id: String, name: String, colour: String },
}

#[derive(Default)]
pub(crate) struct View {
    pub(crate) editor: Option<Editor>,
    pub(crate) saving: Option<std::sync::Arc<()>>,
    /// The write under way is a delete the shared dialog asked about, with the folders it
    /// deletes: it ends only an editor of one of them (`forget_deleted_folders`).
    pub(crate) deleting: Option<Vec<String>>,
    pub(crate) scan: Option<Scan>,
    hex: String,
    original: Option<Editor>,
    original_tag: (String, String),
    field: Option<String>,
    reveal: Option<String>,
    pointer: Option<(f32, f32)>,
    hits: Vec<(Rect, String, &'static str)>,
    press: Press<String>,
}

pub(crate) enum Scan {
    Running(std::sync::Arc<()>),
    Done(Result<tags::Discovery, String>),
}

pub(crate) fn parent_choices(boxes: &[Value], moving: Option<&str>) -> Vec<(String, String)> {
    let allowed = |to: &str| moving.is_none_or(|id| folders::can_move_folder(boxes, id, to));
    let mut out = Vec::new();
    if allowed("") { out.push((String::new(), "Top level".into())); }
    out.extend(crate::mailexport::folder_plan(boxes).into_iter().filter(|p| allowed(&p.id))
        .map(|p| {
            let label = crate::assistant::context::mailbox_path(boxes, &p.id)
                .map(|path| path.trim_start_matches('/').to_string()).unwrap_or_else(|| p.path.join(" / "));
            (p.id, label)
        }));
    out
}

/// A search shows the folders and tags with the page's normal editor one press away, never a
/// second editable copy: a name is an Edit or Rename button (the same editor, with its Save and
/// Cancel), and New folder and New tag are only their buttons, not another creation form.
fn search_results(rows: &mut Vec<SettingRow>) {
    rows.retain(|r| !matches!(r.key.as_str(), settings::TAG_NEW_NAME | settings::TAG_NEW_COLOUR | settings::TAG_NEW_CREATE
        | NEW_NAME | "server.folder.create"));
    for r in rows.iter_mut() {
        let edit = if let Some(id) = r.key.strip_prefix("tag.rename:") { Some((format!("folders.tag.edit:{id}"), "Edit")) }
            else { r.key.strip_prefix("server.folder.rename:").map(|id| (format!("folders.rename:{id}"), "Rename")) };
        if let Some((key, text)) = edit { *r = row("button", &key, &r.label, &r.desc, text); }
    }
}

fn row(kind: &str, key: &str, label: &str, desc: &str, text: &str) -> SettingRow {
    row_of(kind, key.into(), label, desc, text)
}

impl Page {
    pub(super) fn folder_draft_save(&self) -> Option<&'static str> {
        let view = &self.folders_view;
        if view.saving.is_some() { return None; }
        match view.editor.as_ref()? {
            Editor::NewTag if view.original_tag.0 != self.tag_name || view.original_tag.1 != self.tag_colour || !view.hex.is_empty() =>
                Some(settings::TAG_NEW_CREATE),
            Editor::Move { parent: Some(_), .. } => Some(SAVE),
            current if view.original.as_ref() != Some(current) || !view.hex.is_empty() => match current {
                Editor::NewFolder { .. } => Some("server.folder.create"),
                Editor::RenameFolder { .. } | Editor::EditTag { .. } => Some(SAVE),
                _ => None,
            },
            _ => None,
        }
    }

    /// The open editor's Save, changed or not (Ctrl+S): an unchanged or empty one says why, as
    /// its button does. `None` while a write is on its way.
    pub(super) fn folder_editor_save(&self) -> Option<&'static str> {
        if self.folders_view.saving.is_some() { return None; }
        Some(match self.folders_view.editor.as_ref()? {
            Editor::NewFolder { .. } => "server.folder.create",
            Editor::NewTag => settings::TAG_NEW_CREATE,
            Editor::RenameFolder { .. } | Editor::Move { .. } | Editor::EditTag { .. } => SAVE,
        })
    }

    /// What the unsaved folder or tag change is, for the list of drafts a Save or Discard covers.
    pub(super) fn folder_draft_label(&self) -> Option<&'static str> {
        self.folder_draft_save()?;
        Some(match self.folders_view.editor.as_ref()? {
            Editor::NewFolder { .. } => "New folder",
            Editor::RenameFolder { .. } => "Folder name",
            Editor::Move { .. } => "Folder move",
            Editor::NewTag => "New tag",
            _ => "Tag",
        })
    }

    /// Keep editing (the unsaved question's Cancel): the keyboard goes back to the editor's field.
    pub(super) fn refocus_folder_editor(&mut self) {
        if self.folders_view.editor.is_some() { self.folders_view.reveal = self.folders_view.field.clone(); }
    }

    /// The folder or tag editor holds a change its Save would write.
    pub(crate) fn folder_draft_changed(&self) -> bool { self.folder_draft_save().is_some() }

    pub(super) fn retain_folder_draft(&mut self) {
        let view = &mut self.folders_view;
        view.reveal = view.field.clone();
    }

    pub(super) fn discard_folder_draft(&mut self) {
        if self.folders_view.saving.is_some() { return; }
        self.folders_view.editor = None;
        self.folders_view.hex.clear();
        self.folders_view.reveal = None;
        self.tag_name.clear();
        self.tag_colour = "blue".into();
    }

    pub(crate) fn folder_boxes(&self) -> Vec<Value> {
        self.srv.as_ref().map(|cache| cache.lock().unwrap_or_else(|e| e.into_inner()).mailboxes.clone()).unwrap_or_default()
    }

    /// False when replacing this editor needs the user's Save or Discard choice.
    pub(crate) fn folders_editor(&mut self, editor: Editor, focus: &str) -> bool {
        if self.tab_id() != settings::page::FOLDERS || self.folders_view.saving.is_some() { return true; }
        let same = match (&self.folders_view.editor, &editor) {
            (Some(Editor::NewFolder { anchor: old, .. }), Editor::NewFolder { anchor, .. }) => old == anchor,
            (Some(Editor::RenameFolder { id: old, .. }), Editor::RenameFolder { id, .. })
            | (Some(Editor::Move { id: old, .. }), Editor::Move { id, .. })
            | (Some(Editor::EditTag { id: old, .. }), Editor::EditTag { id, .. }) => old == id,
            (Some(old), _) => old == &editor,
            _ => false,
        };
        if !same && self.folder_draft_save().is_some() { return false; }
        self.leave_search_for_editor();
        if !same {
            if matches!(editor, Editor::NewTag) { self.tag_name.clear(); }
            self.folders_view.original = Some(editor.clone());
            self.folders_view.original_tag = (self.tag_name.clone(), self.tag_colour.clone());
            self.folders_view.field = Some(focus.into());
            self.folders_view.editor = Some(editor);
            self.folders_view.hex.clear();
        }
        self.load();
        self.focus_folder_control(focus);
        true
    }

    pub(super) fn folders_search_editor(&self, rows: &mut Vec<SettingRow>) {
        if self.query.is_empty() { return; }
        search_results(rows);
    }

    pub(super) fn folders_search_target(&self) -> Option<usize> {
        let words = super::catalog::search_words(&self.query);
        let key = if words.iter().any(|w| matches!(w.as_str(), "scan" | "unrecognised" | "unrecognized")) {
            SCAN
        } else if words.iter().any(|w| w == "move") {
            "folders.move:"
        } else if words.iter().any(|w| w == "subfolder") {
            "folders.sub:"
        } else if words.iter().any(|w| matches!(w.as_str(), "hex" | "swatches" | "palette")) {
            NEW_TAG
        } else { return None };
        self.rows.iter().position(|r| r.key.starts_with(key))
    }

    fn focus_folder_control(&mut self, key: &str) {
        if let Some(i) = self.rows.iter().position(|r| r.key == key) {
            self.form.focus_row(self.control_id(i));
            self.folders_view.reveal = Some(key.into());
        }
    }

    pub(super) fn reveal_folder_control(&mut self, p: &mut Painter, body: Rect) {
        if let Some(key) = self.folders_view.reveal.clone() {
            if let Some(i) = self.row_by_key(settings::page::FOLDERS, &key) {
                self.folders_view.reveal = None;
                self.form.layout(p, body);
                // the control's own id (`form_id`): the row's field after "keep editing" too
                if let Some(id) = self.form_id(i) { self.form.focus_row(id); }
            }
        }
    }

    pub(crate) fn close_folders_editor(&mut self) -> bool {
        if self.folders_view.saving.is_some() { return false; }
        let Some(editor) = self.folders_view.editor.take() else { return false };
        let return_to = match editor {
            Editor::NewFolder { .. } => NEW_FOLDER.into(),
            Editor::NewTag => NEW_TAG.into(),
            Editor::RenameFolder { id, .. } | Editor::Move { id, .. } => format!("folder.counter:{id}"),
            Editor::EditTag { id, .. } => format!("folders.tag.edit:{id}"),
        };
        if self.tab_id() == settings::page::FOLDERS { self.pending = None; }
        self.folders_view.hex.clear();
        self.return_to_search();
        self.load();
        self.focus_folder_control(&return_to);
        true
    }

    /// Folders `ids` (a folder and its subfolders) were deleted: an editor open on one of them
    /// (renaming or moving it, or a new subfolder under it) goes with it, its typing too; an
    /// editor of any other folder or tag stays as it is.
    pub(crate) fn forget_deleted_folders(&mut self, ids: &[String]) {
        let gone = |id: &String| ids.contains(id);
        let affected = match &self.folders_view.editor {
            Some(Editor::RenameFolder { id, .. } | Editor::Move { id, .. }) => gone(id),
            Some(Editor::NewFolder { anchor, parent, .. }) => gone(anchor) || gone(parent),
            _ => false,
        };
        if affected { self.close_folders_editor(); }
    }

    /// Tag `id` was deleted: its open editor goes with it; any other editor stays.
    pub(crate) fn forget_deleted_tag(&mut self, id: &str) {
        if matches!(&self.folders_view.editor, Some(Editor::EditTag { id: editing, .. }) if editing == id) {
            self.close_folders_editor();
        }
    }

    pub(super) fn add_folder_search_rows(&self, rows: &mut Vec<SettingRow>) {
        let at = rows.iter().position(|r| r.label == "Your folders").map_or(0, |i| i + 1);
        let boxes = self.folder_boxes();
        if self.srv.is_some() {
            rows.insert(at, row("button", NEW_FOLDER, "New folder", "Create a folder or subfolder.", "New folder"));
            let mut actions = vec![];
            for m in &boxes {
                let Some(id) = m["id"].as_str() else { continue };
                let name = m["name"].as_str().unwrap_or("");
                if m["role"].as_str().unwrap_or("").is_empty() {
                    actions.push(row("button", &format!("folders.move:{id}"), "Move folder", name, "Move"));
                }
                if !matches!(m["role"].as_str(), Some("trash" | "junk")) {
                    actions.push(row("button", &format!("folders.sub:{id}"), "New subfolder", name, "New subfolder"));
                }
            }
            rows.splice(at + 1..at + 1, actions);
        }
        let at = rows.iter().position(|r| r.key == "nestedTags").map_or(0, |i| i + 1);
        rows.insert(at, row("button", NEW_TAG, "New tag", "", "New tag"));
        let at = rows.iter().position(|r| r.label == "Email tags").map_or(0, |i| {
            rows.iter().enumerate().skip(i + 1).find(|(_, r)| r.kind == "section").map_or(rows.len(), |(i, _)| i)
        });
        rows.splice(at..at, self.scan_rows());
    }

    fn scan_rows(&self) -> Vec<SettingRow> {
        let mut out = vec![row("button", SCAN, "Find unrecognised tags",
            "Scan up to 1,000 recent server messages for tags from other apps.", "Scan messages")];
        match &self.folders_view.scan {
            Some(Scan::Running(_)) => out.push(row("value", "folders.scan.status", "Scanning messages…", "", "")),
            Some(Scan::Done(Err(error))) => out.push(row("value", "folders.scan.status", "Could not scan messages", "", error)),
            Some(Scan::Done(Ok(result))) => {
                let defs = tags::defs_for(&self.login.clone().unwrap_or_else(crate::mail::view_login));
                let known: std::collections::HashSet<_> = defs.iter().map(|d| d.id.as_str()).collect();
                let found: Vec<_> = result.found.iter().filter(|(id, _)| !known.contains(id.as_str())).collect();
                let label = if found.is_empty() { "No unrecognised tags found".into() }
                    else { format!("{} unrecognised {}", found.len(), if found.len() == 1 { "tag found" } else { "tags found" }) };
                let noun = if result.scanned == 1 { "message" } else { "messages" };
                out.push(row("value", "folders.scan.status", &label, "", &format!("Scanned {} {noun}", result.scanned)));
                for (id, count) in found {
                    let matches = if *count == 1 { "message" } else { "messages" };
                    out.push(row("button", &format!("{ADOPT}{id}"), &tags::discovered_label(id),
                        &format!("$label:{id} · {count} {matches}"), "Add tag"));
                }
            }
            None => {}
        }
        out
    }

    pub(super) fn prepare_folder_rows(&self, source: Vec<SettingRow>, appearance_note: Option<&str>, tag_note: Option<&str>) -> Vec<SettingRow> {
        if !self.query.is_empty() { return source; }
        let boxes = self.folder_boxes();
        let cache = self.srv.as_ref().map(|cache| cache.lock().unwrap_or_else(|e| e.into_inner()));
        let failed = cache.as_ref().is_some_and(|cache| !cache.error.is_empty());
        let show_folders = cache.is_some() && !failed && !self.server_loading;
        let by_key: std::collections::HashMap<_, _> = source.iter().map(|r| (r.key.as_str(), r)).collect();
        let get = |key: &str| by_key.get(key).map(|row| (*row).clone());
        let mut out = vec![];
        if failed {
            if let Some(error) = source.iter().find(|r| r.label == "Could not load from the server") {
                out.push(row("section", "", &error.label, &error.desc, ""));
            }
            out.extend(get("server.rule.reload"));
        }
        let folder_help: String = if self.srv.is_none() {
            "Your folders are on your mail server. Sign in to an account to create, rename and delete them.".into()
        } else if self.server_loading {
            "Reading folders from your mail server…".into()
        } else if let Some(note) = appearance_note {
            format!("Create, rename, move and delete folders. Click a folder icon to change it. {note}")
        } else {
            "Create, rename, move and delete folders. Click a folder icon to change it.".into()
        };
        let folder_heading = if show_folders { format!("Your folders  ·  {}", boxes.len()) } else { "Your folders".into() };
        out.push(row("section", FOLDERS_HEADING, &folder_heading, &folder_help, ""));
        if show_folders {
            out.push(row("button", NEW_FOLDER, "Create a folder", "Add a top-level folder or subfolder.", "New folder"));
        }
        if let Some(mut hide) = get(folders::KEY_HIDE_UNSUBSCRIBED) {
            hide.desc = "Hide folders you unsubscribe from in any mail app. Their mail stays on the server.".into();
            out.push(hide);
        }
        let editor = self.folders_view.editor.as_ref();
        if show_folders {
            if matches!(editor, Some(Editor::NewFolder { anchor, .. }) if anchor.is_empty()) {
                self.folder_editor_rows(&mut out);
            }
            let plan = crate::mailexport::folder_plan(&boxes);
            let depths: std::collections::HashMap<_, _> = plan.iter().map(|p| (p.id.as_str(), p.path.len().saturating_sub(1))).collect();
            let by_id: std::collections::HashMap<_, _> = boxes.iter().filter_map(|m| m["id"].as_str().map(|id| (id, m))).collect();
            let ordered = plan.iter().filter_map(|p| by_id.get(p.id.as_str()).copied())
                .chain(boxes.iter().filter(|m| m["id"].as_str().is_some_and(|id| !depths.contains_key(id))));
            for m in ordered {
                let Some(id) = m["id"].as_str() else { continue };
                let Some(mut item) = get(&format!("folder.counter:{id}")) else { continue };
                item.kind = FOLDER_CARD.into();
                item.label = m["name"].as_str().unwrap_or("").into();
                item.desc = format!("{} messages", m["totalEmails"].as_u64().unwrap_or(0));
                let role = m["role"].as_str().unwrap_or("");
                let role_name = folders::STANDARD_ROLES.iter().find(|(r, _)| *r == role).map_or(role, |(_, name)| name);
                let icon = get(&format!("folder.icon:{id}")).map(|r| r.text).unwrap_or_default();
                item.options = vec![icon, role_name.into(), m["unreadEmails"].as_u64().unwrap_or(0).to_string()];
                item.on = m["isSubscribed"] != false;
                item.index = depths.get(id).copied().unwrap_or(0) as i32;
                out.push(item);
                if matches!(editor,
                    Some(Editor::NewFolder { anchor: id2, .. } | Editor::RenameFolder { id: id2, .. }
                        | Editor::Move { id: id2, .. }) if id2 == id)
                {
                    self.folder_editor_rows(&mut out);
                }
            }
            if !boxes.is_empty() {
                let unsubscribed = boxes.iter().filter(|m| m["isSubscribed"] == false).count();
                if unsubscribed > 0 {
                    out.push(row("value", "", &format!("{unsubscribed} unsubscribed"), "Unsubscribed folders remain in this list.", ""));
                }
            }
        }
        let login = self.login.clone().unwrap_or_else(crate::mail::view_login);
        let defs = tags::defs_for(&login);
        let tags_len = defs.len();
        let tag_help = match tag_note {
            Some(note) => format!("Manage the tags saved with your messages. {note}"),
            None => "Manage the tags saved with your messages.".into(),
        };
        out.push(row("section", TAGS_HEADING, &format!("Email tags  ·  {tags_len}"), &tag_help, ""));
        out.push(row("button", NEW_TAG, "Create a tag", "Add a coloured tag for organising messages.", "New tag"));
        out.extend(get("nestedTags"));
        if matches!(editor, Some(Editor::NewTag)) { self.folder_editor_rows(&mut out); }
        for tag in defs {
            let Some(mut item) = get(&format!("tag.rename:{}", tag.id)) else { continue };
            item.key = format!("folders.tag.edit:{}", tag.id);
            item.kind = TAG_CARD.into();
            item.desc = if item.label == tag.label { String::new() } else { item.label };
            item.label = tag.label;
            item.index = tag.id.split(tags::SEPARATOR).count().saturating_sub(1) as i32;
            item.options = vec![tag.color];
            out.push(item);
            if matches!(editor, Some(Editor::EditTag { id, .. }) if id == &tag.id) {
                self.folder_editor_rows(&mut out);
            }
        }
        out.extend(source.iter().filter(|r| r.label == "No tags yet.").cloned());
        out.extend(self.scan_rows());
        if show_folders {
            for mut role in source.into_iter().filter(|r| (r.kind == "section" && r.label == ROLES) || r.key.starts_with("folder.role:")) {
                if role.kind == "section" {
                    role.key = ROLES_SECTION.into();
                    role.desc = "Choose which folder serves each standard mailbox role.".into();
                }
                if let Some(id) = role.key.strip_prefix("folder.role:") {
                    if let Some(holder) = boxes.iter().find(|b| b["role"] == id).and_then(|b| b["id"].as_str())
                        .and_then(|id| crate::assistant::context::mailbox_path(&boxes, id)) {
                        role.text = holder.trim_start_matches('/').to_owned();
                    }
                    role.text.push_str("  ▾");
                }
                out.push(role);
            }
        }
        out
    }

    fn folder_editor_rows(&self, out: &mut Vec<SettingRow>) {
        let Some(editor) = &self.folders_view.editor else { return };
        if let Some(account) = self.editor_account_caption() {
            out.push(row("value", "", &account, "", ""));
        }
        let parents = |choices: &[(String, String)], parent: Option<&str>, label: &str| {
            let mut r = row("select", PARENT, label, "", "");
            if parent.is_none() { r.options.push("Choose a folder".into()); }
            r.options.extend(choices.iter().map(|(_, name)| name.clone()));
            r.index = parent.and_then(|id| choices.iter().position(|(key, _)| key == id)).unwrap_or(0) as i32;
            r
        };
        let save = |out: &mut Vec<_>, key, action| {
            out.push(row("button", key, "", "", action));
        };
        match editor {
            Editor::NewFolder { choices, parent, name, .. } => {
                out.push(row("text", NEW_NAME, "Folder name", "", name));
                out.push(parents(choices, Some(parent), "Place inside"));
                save(out, "server.folder.create", "Create");
            }
            Editor::RenameFolder { id, name } => {
                out.push(row("text", &format!("server.folder.rename:{id}"), "Folder name", "", name));
                save(out, SAVE, "Save");
            }
            Editor::Move { choices, parent, .. } => {
                out.push(parents(choices, parent.as_deref(), "Move to"));
                save(out, SAVE, "Move");
            }
            Editor::NewTag | Editor::EditTag { .. } => {
                let (key, name, colour, id, help) = match editor {
                    Editor::EditTag { id, name, colour } => (format!("tag.rename:{id}"), name, colour,
                        format!("tag.colour:{id}"), ""),
                    _ => (settings::TAG_NEW_NAME.into(), &self.tag_name, &self.tag_colour, settings::TAG_NEW_COLOUR.into(),
                        "A slash nests it. Work/Clients sits under Work."),
                };
                out.push(row("text", &key, "Tag name", help, name));
                let mut colour_row = row("select", &id, "Colour", "", "");
                colour_row.options = tags::PALETTE.iter().map(|c| tags::colour_label(c)).collect();
                colour_row.index = tags::PALETTE.iter().position(|&c| c == colour).map_or_else(|| {
                    colour_row.options.push(tags::colour_label(colour));
                    tags::PALETTE.len()
                }, |i| i) as i32;
                out.push(colour_row);
                out.push(row("folder-swatches", "", "", "", ""));
                out.push(row("text", HEX, "Custom hex", "For example, #06b6d4.", &self.folders_view.hex));
                let (key, action) = if matches!(editor, Editor::NewTag) { (settings::TAG_NEW_CREATE, "Create") } else { (SAVE, "Save") };
                save(out, key, action);
            }
        }
    }

    pub(crate) fn custom_tag_colour(&self, base: &str) -> Result<String, String> {
        let hex = self.folders_view.hex.trim();
        if hex.is_empty() { return Ok(base.into()); }
        if hex.strip_prefix('#').is_some_and(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit())) {
            Ok(hex.to_ascii_lowercase())
        } else { Err("Enter a colour as #rrggbb.".into()) }
    }

    pub(super) fn folder_value(&mut self, key: &str, value: &FormValue) -> Option<Act> {
        if self.tab_id() != settings::page::FOLDERS { return None; }
        let editor = self.folders_view.editor.as_mut()?;
        match (editor, key, value) {
            (Editor::NewFolder { name, .. }, NEW_NAME, FormValue::Text(t)) => name.clone_from(t),
            (Editor::RenameFolder { id, name }, k, FormValue::Text(t)) if k.strip_prefix("server.folder.rename:") == Some(id) => name.clone_from(t),
            (Editor::EditTag { id, name, .. }, k, FormValue::Text(t)) if k.strip_prefix("tag.rename:") == Some(id) => name.clone_from(t),
            (Editor::EditTag { id, colour, .. }, k, FormValue::Choice(i)) if k.strip_prefix("tag.colour:") == Some(id) => {
                if let Some(c) = tags::PALETTE.get(*i) { *colour = (*c).into(); self.folders_view.hex.clear(); }
                self.load();
            }
            (Editor::NewTag, settings::TAG_NEW_COLOUR, FormValue::Choice(i)) => {
                if let Some(c) = tags::PALETTE.get(*i) { self.tag_colour = (*c).into(); self.folders_view.hex.clear(); }
                self.load();
            }
            (_, HEX, FormValue::Text(t)) => self.folders_view.hex.clone_from(t),
            (Editor::NewFolder { choices, parent, .. }, PARENT, FormValue::Choice(i)) => {
                if let Some((id, _)) = choices.get(*i) { parent.clone_from(id); }
                // the row says where the folder goes, as Move's does: read again from the draft
                self.load();
                return Some(Act::Redraw);
            }
            (Editor::Move { choices, parent, .. }, PARENT, FormValue::Choice(i)) => {
                let index = if parent.is_none() { i.checked_sub(1) } else { Some(*i) };
                if let Some((id, _)) = index.and_then(|i| choices.get(i)) { *parent = Some(id.clone()); }
                self.load();
                return Some(Act::Redraw);
            }
            _ => return None,
        }
        Some(Act::Redraw)
    }

    pub(super) fn folder_controls(&self, row: &SettingRow) -> Option<RowControls> {
        let controls = match row.kind.as_str() {
            FOLDER_CARD => RowControls::new().button(format!("{}  ▾", row.text)).more_items_full(more_items(row)),
            // a visible Edit and the ⋯ menu with the red Delete (Phase 3, M03: as Contacts' rows)
            TAG_CARD => RowControls::new().button("Edit").more_items_full(more_items(row)),
            _ if matches!(row.key.as_str(), SAVE | "server.folder.create" | settings::TAG_NEW_CREATE)
                && self.folders_view.editor.is_some() => RowControls::new().button(&row.text).pill("Cancel").pill_pressable(true),
            _ => return None,
        };
        Some(controls)
    }

    pub(super) fn folder_action(&self, row: &SettingRow, press: Option<ControlPress>) -> Option<Act> {
        if self.tab_id() != settings::page::FOLDERS { return None; }
        if matches!(row.kind.as_str(), FOLDER_CARD | TAG_CARD) {
            if let Some(p) = press.filter(|p| p.slot == Slot::More) {
                return Some(p.item.and_then(|i| menu_actions(row).into_iter().nth(i))
                    .map_or(Act::None, |(key, _, _)| Act::Button(key)));
            }
            return Some(Act::Button(row.key.clone()));
        }
        if press.is_some_and(|p| p.slot == Slot::Pill) { return Some(Act::Button(CANCEL.into())); }
        // The legacy colour suffix is still used on search results.
        if self.folders_view.editor.is_some() && row.key.starts_with("tag.rename:") { return Some(Act::None); }
        None
    }

    pub(crate) fn folder_hit(&self, x: f32, y: f32) -> Option<&str> {
        if self.tab_id() != settings::page::FOLDERS || self.dropdown_open() || self.in_list()
            || !self.form.body_rect().contains(x, y) { return None; }
        self.folders_view.hits.iter().find(|(r, _, _)| r.contains(x, y)).map(|(_, k, _)| k.as_str())
    }

    pub(in crate::ui) fn folder_tip(&self, x: f32, y: f32) -> Option<mdshared_ui::tooltip::Over<String>> {
        let key = self.folder_hit(x, y)?;
        let (anchor, _, text) = self.folders_view.hits.iter().find(|(_, k, _)| k == key)?;
        Some(mdshared_ui::tooltip::Over { key: key.into(), text: (*text).into(), anchor: *anchor })
    }

    pub(super) fn folder_press(&mut self, x: f32, y: f32) -> bool {
        let hit = self.folder_hit(x, y).map(str::to_owned);
        self.folders_view.press.arm(hit).is_some()
    }

    pub(super) fn folder_release(&mut self, x: f32, y: f32) -> Option<Act> {
        self.folders_view.press.armed()?;
        let hit = self.folder_hit(x, y).map(str::to_owned);
        let action = self.folders_view.press.release(hit);
        self.flush_deferred();
        if let Some(choice) = action.as_deref().and_then(|k| k.strip_prefix("folders.swatch:")).and_then(|i| i.parse().ok()) {
            let key = match self.folders_view.editor.as_ref() {
                Some(Editor::NewTag) => settings::TAG_NEW_COLOUR.into(),
                Some(Editor::EditTag { id, .. }) => format!("tag.colour:{id}"),
                _ => return Some(Act::Redraw),
            };
            return self.folder_value(&key, &FormValue::Choice(choice));
        }
        Some(action.map_or(Act::Redraw, Act::Button))
    }

    pub(super) fn folder_pointer(&mut self, x: f32, y: f32) -> bool {
        if self.tab_id() != settings::page::FOLDERS { return false; }
        let at = Some((x, y));
        std::mem::replace(&mut self.folders_view.pointer, at) != at
    }

    pub(super) fn folder_cancel_pointer(&mut self) -> bool { self.folders_view.press.cancel() }

    pub(super) fn draw_folders(&mut self, p: &mut Painter, pal: &Palette, body: Rect) {
        self.folders_view.hits.clear();
        let clip = p.clip(body);
        let fill = card_fill(pal);
        for (index, row) in self.rows.iter().enumerate() {
            // the form's row (a row the form leaves out has none)
            let Some(fi) = self.form_index(index) else { continue };
            let rect = self.form.rect_of_row(fi);
            if rect.bottom() <= body.y || rect.y >= body.bottom() { continue; }
            if matches!(row.kind.as_str(), FOLDER_CARD | TAG_CARD) {
                let hover = self.folders_view.pointer.is_some_and(|(x, y)| rect.contains(x, y));
                // the card is painted up to its first control (a folder's count, a tag's Edit),
                // never over it: the toolkit draws the controls before this
                let control = self.form.slot_rect(fi, Slot::Button);
                let right = if control.w > 0.0 { control.x - 5.0 } else { rect.right() - 10.0 };
                let left = Rect::new(rect.x + 1.0, rect.y + 1.0, (right - rect.x - 1.0).max(0.0), rect.h - 2.0);
                p.fill(left, if hover { pal.hover } else { fill });
                let inset = (row.index.max(0) as f32 * 15.0).min(left.w * 0.12);
                let icon = Rect::new(left.x + 10.0 + inset, left.cy() - 12.0, 24.0, 24.0);
                let mut label_x = icon.right() + 7.0;
                if row.kind == FOLDER_CARD {
                    let glyph = folder_glyph(&row.options[0], &row.options[1]);
                    let id = row.key.strip_prefix("folder.counter:").unwrap_or("");
                    self.folders_view.hits.push((icon, format!("folder.icon:{id}"), "Change folder icon"));
                    p.icon(glyph, 16.0, icon.cx(), icon.cy(), pal.accent);
                } else {
                    p.rbox(Rect::new(icon.cx() - 4.5, icon.cy() - 4.5, 9.0, 9.0), 5.0, tags::dot_rgb(&row.options[0]));
                    label_x -= 4.0;
                }
                let mut end = left.right() - 6.0;
                // a folder's quick actions on hover; a tag's are its visible Edit and its menu
                if hover && left.w >= 320.0 && row.kind == FOLDER_CARD {
                    for (key, label, glyph) in actions(row).into_iter().rev().filter(|(k, _, _)| !k.starts_with("folder.icon:")) {
                        let hit = Rect::new(end - 25.0, left.cy() - 13.0, 24.0, 26.0);
                        end -= 26.0;
                        if self.folders_view.press.is(&key) || self.folders_view.pointer.is_some_and(|(x, y)| hit.contains(x, y)) {
                            p.rbox(hit, 4.0, pal.on);
                        }
                        p.icon(glyph, 15.0, hit.cx(), hit.cy(), pal.muted);
                        self.folders_view.hits.push((hit, key, label));
                    }
                }
                let max = (end - label_x).max(0.0);
                let help = row.desc.as_str();
                let top = if help.is_empty() { left.cy() } else { left.cy() - 8.0 };
                p.text(Face::Semibold, 13.0, label_x, top, &row.label, pal.text, max);
                if !help.is_empty() {
                    p.text(Face::Ui, 12.0, label_x, left.cy() + 9.0, help, pal.muted, max);
                }
                if row.kind == FOLDER_CARD {
                    let mut x = label_x + p.measure(Face::Semibold, 13.0, &row.label) + 6.0;
                    for chip in [&row.options[1], &row.options[2]] {
                        if chip.is_empty() || chip == "0" { continue; }
                        x = pill(p, pal, x, top, end, chip);
                    }
                    if !row.on {
                        if x + 80.0 <= end {
                            pill(p, pal, x, top, end, "Unsubscribed");
                        } else {
                            p.text(Face::Ui, 12.0, label_x, left.cy() + 9.0,
                                &format!("{help}  ·  Unsubscribed"), pal.muted, max);
                        }
                    }
                }
            } else if row.kind == "folder-swatches" {
                let colour = match &self.folders_view.editor {
                    Some(Editor::EditTag { colour, .. }) => colour,
                    _ => &self.tag_colour,
                };
                let step = ((rect.w - 24.0) / tags::PALETTE.len() as f32).clamp(10.0, 24.0);
                for (i, hue) in tags::PALETTE.iter().enumerate() {
                    let size = step - 5.0;
                    let dot = Rect::new(rect.x + 12.0 + i as f32 * step, rect.cy() - size / 2.0, size, size);
                    if hue == colour && self.folders_view.hex.trim().is_empty() {
                        p.frame(Rect::new(dot.x - 2.0, dot.y - 2.0, size + 4.0, size + 4.0), size, fill, pal.accent);
                    }
                    p.rbox(dot, size, tags::dot_rgb(hue));
                    self.folders_view.hits.push((dot, format!("folders.swatch:{i}"), hue));
                }
            }
        }
        p.restore(clip);
    }
}

fn pill(p: &mut Painter, pal: &Palette, x: f32, y: f32, right: f32, label: &str) -> f32 {
    let w = p.measure(Face::Ui, 10.0, label) + 12.0;
    if x + w > right { return x; }
    p.rbox(Rect::new(x, y - 8.0, w, 16.0), 8.0, pal.on);
    p.text(Face::Ui, 10.0, x + 6.0, y, label, pal.muted, w - 10.0);
    x + w + 4.0
}

fn folder_glyph(icon: &str, role: &str) -> &'static str {
    if let Some((_, glyph)) = folders::ICON_CHOICES.iter().find(|(name, _)| *name == icon) {
        return crate::ui::window::folder_icon(glyph);
    }
    match role {
        "Inbox" => icons::INBOX, "Drafts" => icons::DRAFT, "Sent" => icons::SEND,
        "Trash" => icons::DELETE, "Spam" => icons::SPAM, "Archive" => icons::ARCHIVE,
        _ => icons::FOLDER,
    }
}

/// A folder's or a tag's "⋯" menu.
pub(super) fn more_items(row: &SettingRow) -> Vec<MarkedItem<()>> {
    if !matches!(row.kind.as_str(), FOLDER_CARD | TAG_CARD) { return Vec::new(); }
    // a delete is red and last (`actions` puts it there); its dialog asks first
    menu_actions(row).into_iter().map(|(key, label, icon)| {
        let item = Item::new((), label).icon(icon);
        if is_delete(&key) { item.danger() } else { item.into() }
    }).collect()
}

fn is_delete(key: &str) -> bool {
    key.starts_with(super::delete::FOLDER) || key.starts_with(super::delete::TAG)
}

/// The ⋯ menu's actions: a tag's Edit is its visible button, not repeated in the menu.
fn menu_actions(row: &SettingRow) -> Vec<(String, &'static str, &'static str)> {
    let mut out = actions(row);
    if row.kind == TAG_CARD { out.retain(|(key, _, _)| key != &row.key); }
    out
}

fn actions(row: &SettingRow) -> Vec<(String, &'static str, &'static str)> {
    if let Some(id) = row.key.strip_prefix("folder.counter:") {
        let action = |key, label, icon| (format!("{key}:{id}"), label, icon);
        let role = row.options[1].as_str();
        let mut out = vec![];
        if !matches!(role, "Trash" | "Spam") { out.push(action("folders.sub", "New subfolder", icons::PLUS)); }
        out.push(action("folders.rename", "Rename folder", icons::EDIT));
        if role.is_empty() { out.push(action("folders.move", "Move folder", icons::MOVE_TO)); }
        out.push(action("folder.subscribe", if row.on { "Unsubscribe" } else { "Subscribe" }, icons::BELL));
        out.push(action("folder.icon", "Folder icon", icons::FOLDER));
        if role.is_empty() { out.push(action("server.folder.delete", "Delete folder\u{2026}", icons::DELETE)); }
        out
    } else if let Some(id) = row.key.strip_prefix("folders.tag.edit:") {
        vec![(row.key.clone(), "Edit tag", icons::EDIT), (format!("tag.delete:{id}"), "Delete tag\u{2026}", icons::DELETE)]
    } else { vec![] }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mailbox_page() -> Page {
        let mut page = Page::new(false, settings::Account::default());
        let cache = crate::server_settings::demo_identities();
        cache.lock().unwrap().mailboxes = vec![
            json!({"id":"in", "role":"inbox", "name":"Inbox", "totalEmails":20, "unreadEmails":3}),
            json!({"id":"p", "name":"Projects", "isSubscribed":false}),
            json!({"id":"c", "parentId":"p", "name":"Clients"}),
            json!({"id":"a", "name":"Archive", "role":"archive"}),
        ];
        page.srv = Some(cache);
        assert!(page.open_id(settings::page::FOLDERS));
        page.server_ready = true;
        page
    }

    #[test]
    fn fixloop_set03_folder_and_tag_drafts_stay_with_the_account() {
        let _scope = settings::CacheScope::new();
        for (editor, field, save) in [
            (Editor::NewFolder { choices: vec![], anchor: "".into(), parent: "".into(), name: "".into() }, NEW_NAME, "server.folder.create"),
            (Editor::RenameFolder { id: "p".into(), name: "Projects".into() }, "server.folder.rename:p", SAVE),
            (Editor::NewTag, settings::TAG_NEW_NAME, settings::TAG_NEW_CREATE),
            (Editor::EditTag { id: "red".into(), name: "Red".into(), colour: "red".into() }, "tag.rename:red", SAVE),
        ] {
            let mut page = mailbox_page();
            page.login = Some("account".into());
            page.folders_editor(editor, field);
            assert_eq!(page.folder_draft_save(), None);
            let i = page.row_by_key(settings::page::FOLDERS, field).unwrap_or_else(|| panic!("missing {field}"));
            assert_eq!(page.apply(page.control_id(i), FormValue::Text("Renamed".into())), Act::Redraw, "{field}");
            page.search("storage usage");
            page.search("");
            page.open_id(settings::page::FOLDERS);
            assert_eq!(page.folder_draft_save(), Some(save));
            let mut reopened = mailbox_page();
            reopened.login = page.login.clone();
            reopened.adopt_unsaved(page.take_unsaved());
            let i = reopened.row_by_key(settings::page::FOLDERS, field).unwrap();
            assert_eq!(reopened.rows[i].text, "Renamed");
            let mut other = mailbox_page();
            other.login = Some("another-account".into());
            other.adopt_unsaved(reopened.take_unsaved());
            assert_eq!(other.folder_draft_save(), None);
        }
    }

    #[test]
    fn r3_4_move_destination_survives_refocus_and_uses_the_shared_save() {
        let mut page = mailbox_page();
        let moved = || Editor::Move { id: "p".into(), choices: vec![("a".into(), "Sent".into())], parent: None };
        assert!(page.folders_editor(moved(), PARENT));
        let i = page.row_by_key(settings::page::FOLDERS, PARENT).unwrap();
        page.apply(page.control_id(i), FormValue::Choice(1));
        assert!(page.folders_editor(moved(), PARENT));
        assert!(matches!(&page.folders_view.editor, Some(Editor::Move { parent: Some(id), .. }) if id == "a"));
        assert_eq!(page.folders_view.reveal.as_deref(), Some(PARENT));
        assert!(!page.folders_editor(Editor::NewTag, settings::TAG_NEW_NAME));
        assert_eq!(page.save_inline_editor(), Act::Button(SAVE.into()));
        assert!(matches!(&page.folders_view.editor, Some(Editor::Move { parent: Some(id), .. }) if id == "a"));
    }

    /// Round 3 #1: the first pick drops "Choose a folder", so the old position names the next
    /// destination. The row must show the parent Move uses, before and after a resize.
    #[test]
    fn a_disappearing_placeholder_never_shifts_the_shown_move_destination() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pal = crate::ui::metrics::Colours::new(false).pal;
        let draw = |page: &mut Page, gfx: &mut mdshared_ui::gfx::Gfx, w: u32, h: u32| {
            let mut bmp = mdshared_text::Bitmap::new(w, h);
            bmp.clear(pal.page);
            page.draw_page(&mut Painter::new(&mut bmp, gfx, 1.0), &pal, Rect::new(0.0, 0.0, w as f32, h as f32),
                &crate::ui::metrics::Metrics::DEFAULT, false, &mut mdshared_ui::anim::Animator::new());
        };
        // paths too long for the row: the chosen one shows whole above Change
        let first = "Projects / Clients / A rather long client name that needs its own lines / Archive 2025";
        let second = "Projects / Suppliers / Another long supplier name that needs its own lines / Receipts";
        let moved = || Editor::Move { id: "in".into(), choices: vec![("a".into(), first.into()), ("c".into(), second.into())], parent: None };
        let parent = |page: &Page| match &page.folders_view.editor { Some(Editor::Move { parent, .. }) => parent.clone(), _ => None };
        let shown = |page: &Page| {
            let i = page.row_by_key(settings::page::FOLDERS, PARENT).unwrap();
            let caption = page.wrapped_for(PARENT).filter(|l| l.wrap_choice).map(|l| page.rows[i - l.label_rows].desc.clone());
            (page.rows[i].options[super::super::choice_index(&page.rows[i])].clone(), caption)
        };
        let mut page = mailbox_page();
        assert!(page.folders_editor(moved(), PARENT));
        draw(&mut page, &mut gfx, 520, 480);
        let i = page.row_by_key(settings::page::FOLDERS, PARENT).unwrap();
        assert_eq!(page.rows[i].options.len(), 3, "a placeholder and two destinations");
        // the first real destination
        assert_eq!(page.apply(page.control_id(i), FormValue::Choice(1)), Act::Redraw);
        assert_eq!(parent(&page).as_deref(), Some("a"));
        draw(&mut page, &mut gfx, 520, 480);
        assert_eq!(shown(&page), (first.to_string(), Some(first.to_string())), "shows the parent Move uses");
        draw(&mut page, &mut gfx, 700, 560);
        draw(&mut page, &mut gfx, 520, 480);
        assert_eq!(shown(&page).0, first, "a resize keeps it");
        // then the next one: never ignored as already chosen
        let i = page.row_by_key(settings::page::FOLDERS, PARENT).unwrap();
        assert_eq!(page.apply(page.control_id(i), FormValue::Choice(1)), Act::Redraw);
        assert_eq!(parent(&page).as_deref(), Some("c"));
        draw(&mut page, &mut gfx, 520, 480);
        assert_eq!(shown(&page), (second.to_string(), Some(second.to_string())));
        assert_eq!(page.save_inline_editor(), Act::Button(SAVE.into()));
        assert_eq!(parent(&page).as_deref(), Some("c"), "Move uses the shown parent");
    }

    #[test]
    fn pr70_2_folder_editor_refocus_and_replacement_keep_the_draft() {
        let mut page = mailbox_page();
        let new = || Editor::NewFolder { choices: vec![], anchor: "".into(), parent: "".into(), name: "".into() };
        page.folders_editor(new(), NEW_NAME);
        let i = page.row_by_key(settings::page::FOLDERS, NEW_NAME).unwrap();
        page.apply(page.control_id(i), FormValue::Text("Receipts overseas".into()));
        page.folders_editor(new(), NEW_NAME);
        assert!(matches!(&page.folders_view.editor, Some(Editor::NewFolder { name, .. }) if name == "Receipts overseas"));
        assert_eq!(page.folders_view.reveal.as_deref(), Some(NEW_NAME));
        assert!(!page.folders_editor(Editor::NewTag, settings::TAG_NEW_NAME));
        assert!(matches!(&page.folders_view.editor, Some(Editor::NewFolder { name, .. }) if name == "Receipts overseas"));
    }

    #[test]
    fn folder_rows_group_actions_counts_and_inline_editors() {
        let _scope = settings::CacheScope::new();
        let mut page = mailbox_page();
        let get = |page: &Page, key| page.row_by_key(settings::page::FOLDERS, key);
        let inbox = &page.rows[get(&page, "folder.counter:in").unwrap()];
        assert_eq!(inbox.options[2], "3");
        assert_eq!(inbox.desc, "20 messages");
        assert!(!actions(inbox).iter().any(|(k, _, _)| k == "folders.move:in"));
        let parent = &page.rows[get(&page, "folder.counter:p").unwrap()];
        assert!(!parent.on);
        assert!(actions(parent).iter().any(|(k, _, _)| k == "server.folder.delete:p"));
        assert_eq!(page.rows[get(&page, "folder.counter:c").unwrap()].index, 1);
        assert!(get(&page, NEW_NAME).is_none());
        let choices = parent_choices(&page.folder_boxes(), None);
        page.folders_editor(Editor::NewFolder { choices, anchor: "p".into(), parent: "p".into(), name: "".into() }, NEW_NAME);
        assert_eq!(get(&page, NEW_NAME), get(&page, "folder.counter:p").map(|i| i + 1));
        assert_eq!(page.rows[get(&page, PARENT).unwrap()].label, "Place inside");
        assert!(page.close_folders_editor());
        assert!(get(&page, NEW_NAME).is_none());

        page.account.email = "robin@example.test".into();
        page.managed_accounts = (0..2).map(|i| {
            row("account-card", &format!("accounts.remove.{i}"), "", "", "")
        }).collect();
        let choices = parent_choices(&page.folder_boxes(), None);
        page.folders_editor(Editor::NewFolder { choices, anchor: "p".into(), parent: "p".into(), name: "".into() }, NEW_NAME);
        assert_eq!(page.rows[get(&page, NEW_NAME).unwrap() - 1].label, "For robin@example.test");
        assert!(get(&page, "settings.account").is_none());
    }

    #[test]
    fn moves_exclude_the_current_parent_the_subtree_and_system_sources() {
        let _scope = settings::CacheScope::new();
        let boxes = mailbox_page().folder_boxes();
        let ids = |moving| parent_choices(&boxes, Some(moving)).into_iter().map(|(id, _)| id).collect::<Vec<_>>();
        assert_eq!(ids("p"), ["in", "a"]);
        assert_eq!(ids("c"), ["", "in", "a"]);
        assert!(ids("in").is_empty());
        assert!(!folders::can_move_folder(&boxes, "gone", "a"));
        assert!(!folders::can_move_folder(&boxes, "p", "gone"));
    }

    #[test]
    fn advanced_and_search_keep_existing_rows_and_reveal_new_actions() {
        let _scope = settings::CacheScope::new();
        settings::Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(false)));
        let mut page = mailbox_page();
        let has = |p: &Page, key| p.row_by_key(settings::page::FOLDERS, key).is_some();
        assert!(!has(&page, SCAN));
        assert!(!has(&page, "folder.role:archive"));
        assert!(has(&page, "nestedTags"));
        for (query, key) in [
            ("scan messages", SCAN), ("standard folder roles", "folder.role:archive"),
            ("move folder", "folders.move:p"), ("new subfolder", "folders.sub:p"),
            ("folder icon", "folder.icon:p"), ("folder subscription", "folder.subscribe:p"),
            // a name opens the page's own editor from the result: no second editable copy (H05)
            ("folder message count", "folder.counter:p"), ("rename folder", "folders.rename:p"),
            ("delete tag", "folders.tag.edit:red"), ("custom hex", NEW_TAG), ("new folder", NEW_FOLDER),
        ] {
            page.search(query);
            assert!(page.open_id(settings::page::FOLDERS), "{query}");
            assert!(has(&page, key), "{query}: missing {key}");
        }
        // a role change is asked about by the window's dialog (`Ask::FolderRole`), so an advanced
        // search result keeps its row and asks the same way
        page.search("standard folder roles");
        assert!(has(&page, "folder.role:archive"));
        page.search("");
        assert!(!has(&page, SCAN));
        settings::Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(true)));
        page.load();
        assert!(has(&page, SCAN));
        assert!(has(&page, "folder.role:archive"));
        page.srv.as_ref().unwrap().lock().unwrap().error = "Connection failed".into();
        page.load();
        assert!(has(&page, "server.rule.reload"));
        assert!(has(&page, NEW_TAG));
        assert!(!has(&page, "folder.counter:p"));
        page.srv = None;
        page.load();
        assert!(page.rows.iter().any(|r| r.desc.contains("Sign in to an account")));
        assert!(has(&page, NEW_TAG));
    }
}
