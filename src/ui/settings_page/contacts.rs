//! Contacts settings use the same form for row actions, keyboard navigation and search.
use super::{Act, Form, Page, RowControls, SettingRow, Slot, row_of};
use crate::contacts::{
    FAVOURITE,
    categories::{self, Change},
};
use crate::server_settings::BookChange;
use crate::{settings, ui::icons};
use mdshared_ui::gfx::{Painter, Rect};
use mdshared_ui::menu::{Item, MarkedItem};
use serde_json::json;
use std::collections::BTreeSet;

pub(crate) const CARDDAV: &str = "contacts.carddav";
const NEW_BOOK: &str = "contacts.manage.newBook";
const NEW_NAME: &str = "server.book.newname";
const SAVE: &str = "contacts.manage.save";
const CANCEL: &str = "contacts.manage.cancel";
const CATEGORY: &str = "contacts.manage.category:";
const CATEGORY_NAME: &str = "contacts.manage.categoryName";
const RENAME_CATEGORY: &str = "contacts.manage.rename:";
pub(crate) const REMOVE_CATEGORY: &str = "contacts.manage.remove:";

#[derive(Default)]
pub(super) struct View {
    editor: Option<Editor>,
    draft: String,
    original: String,
    reveal: Option<String>,
    saving: Option<std::sync::Arc<()>>,
    /// What the write under way is to the editor: its own Save, or another change (a delete,
    /// a Remove, Set as default) that ends only an editor of the item it deletes.
    write: Option<Owner>,
    feedback: Option<(String, bool, bool)>,
}

/// The editor a write belongs to ([`View::write`]).
#[derive(Clone, PartialEq, Eq)]
enum Owner {
    /// The open editor's own Save (Create, a rename): it closes when the write goes through.
    EditorSave,
    /// Any other change: an editor open on another item keeps its typing; one open on the
    /// item deleted (`Some`) closes when the delete goes through.
    Other(Option<Editor>),
}

impl View {
    pub(super) fn saving(&self) -> bool {
        self.saving.is_some()
    }

    /// The open editor's own Save is on its way (a delete of another item is not its write).
    fn editor_saving(&self) -> bool {
        self.saving() && !matches!(self.write, Some(Owner::Other(_)))
    }

    /// A name editor is open.
    pub(super) fn editing(&self) -> bool { self.editor.is_some() }

    pub(super) fn draft_save(&self) -> Option<&'static str> {
        if self.editor_saving() || self.draft == self.original { return None; }
        match self.editor.as_ref()? {
            Editor::NewBook => Some("server.book.create"),
            Editor::RenameBook(_) | Editor::RenameCategory(_) => Some(SAVE),
        }
    }

    /// The open editor's Save, changed or not (Ctrl+S): `None` while its own save is on its way.
    pub(super) fn editor_save(&self) -> Option<&'static str> {
        if self.editor_saving() { return None; }
        Some(match self.editor.as_ref()? {
            Editor::NewBook => "server.book.create",
            Editor::RenameBook(_) | Editor::RenameCategory(_) => SAVE,
        })
    }

    /// What the unsaved name is, for the list of drafts a Save or Discard covers.
    pub(super) fn draft_label(&self) -> Option<&'static str> {
        self.draft_save()?;
        Some(match self.editor.as_ref()? {
            Editor::NewBook => "New address book",
            Editor::RenameCategory(_) => "Category name",
            _ => "Address book name",
        })
    }

    pub(super) fn retain_draft(&mut self) {
        if self.draft_save().is_none() && !self.editor_saving() {
            self.editor = None;
            self.draft.clear();
        }
        self.reveal = self.editor.as_ref().and_then(Editor::field);
    }

    pub(super) fn discard_draft(&mut self) {
        if self.editor_saving() { return; }
        // a delete of another item still on its way keeps its token for its answer
        *self = Self { saving: self.saving.take(), write: self.write.take(), ..Self::default() };
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Editor {
    NewBook,
    RenameBook(String),
    RenameCategory(String),
}

impl Editor {
    fn anchor(&self) -> String {
        match self {
            Self::NewBook => NEW_BOOK.into(),
            Self::RenameBook(id) => format!("bookset:{id}"),
            Self::RenameCategory(name) => format!("{CATEGORY}{name}"),
        }
    }

    fn field(&self) -> Option<String> {
        match self {
            Self::NewBook => Some(NEW_NAME.into()),
            Self::RenameBook(id) => Some(format!("server.book.rename:{id}")),
            Self::RenameCategory(_) => Some(CATEGORY_NAME.into()),
        }
    }

    fn can_save(&self, name: &str) -> bool {
        let name = name.trim();
        !name.is_empty() && !matches!(self, Self::RenameCategory(old) if old == name || name == FAVOURITE)
    }
}

pub(crate) enum Write {
    Book(BookChange),
    Category(Change),
}

#[derive(Debug)]
pub(crate) enum ActionError {
    Message(String),
    ReplaceEditor,
    /// Cancel on a changed name: asked about (Save / Discard / Cancel) before it closes.
    CloseEditor,
}

impl From<&str> for ActionError {
    fn from(message: &str) -> Self { Self::Message(message.into()) }
}

fn row(kind: &str, key: &str, title: &str, help: &str, text: &str) -> SettingRow {
    row_of(kind, key.into(), title, help, text)
}

pub(crate) fn handles(key: &str) -> bool {
    key.starts_with("contacts.manage.") || key.starts_with("server.book.") || key.starts_with("bookset:")
}

impl Page {
    pub(super) fn contacts_rows(&self, rows: Vec<SettingRow>, prefs: &settings::Settings) -> Vec<SettingRow> {
        let mut out = Vec::new();
        // hidden_reason locks the server cache itself: ask it before taking the lock below, or a
        // live session (capabilities known) waits on its own lock and the window freezes
        let unavailable = self.hidden_reason(settings::page::CONTACTS).is_some();
        let cache = self.srv.as_ref().map(|cache| cache.lock().unwrap_or_else(|e| e.into_inner()));
        let error = cache
            .as_ref()
            .filter(|_| !self.server_ready && !self.server_loading)
            .map(|k| k.error.as_str())
            .unwrap_or("");
        let books_ready = !unavailable && cache.as_ref().is_some_and(|k| self.server_ready || k.demo);
        let snapshot = cache
            .as_ref()
            .filter(|_| !unavailable && !self.server_loading)
            .and_then(|k| k.contact_categories.as_ref());
        let book_help = "New contacts go in the default address book.";
        let heading = if books_ready {
            format!("Address books · {}", cache.as_ref().unwrap().books.len())
        } else {
            "Address books".into()
        };
        out.push(row("section", "", &heading, book_help, ""));
        if books_ready {
            out.push(row("button", NEW_BOOK, "Create an address book", "", "New address book"));
            self.contacts_editor_rows(&mut out, NEW_BOOK);
            for book in &cache.as_ref().unwrap().books {
                let Some(id) = book["id"].as_str().filter(|id| !id.is_empty()) else {
                    continue;
                };
                let name = book["name"].as_str().unwrap_or("Address book");
                let key = format!("bookset:{id}");
                if !self.contacts_editor_rows(&mut out, &key) {
                    let count = snapshot
                        .and_then(|s| s.as_ref().ok())
                        .map(|s| categories::contact_count(s.book_count(id)))
                        .unwrap_or_default();
                    let mut card = row("contacts-item", &key, name, &count, "Rename");
                    card.on = book["isDefault"] == true;
                    card.options.push("Rename address book".into());
                    if !card.on {
                        card.options
                            .extend(["Set as default address book".into(), "Delete address book".into()]);
                    }
                    out.push(card);
                }
            }
            if cache.as_ref().unwrap().books.is_empty() {
                out.push(row("value", "contacts.emptyBooks", "No address books yet.", "", ""));
            }
        } else {
            if cache.is_none() {
                out.extend(crate::server_settings::offline_note("addressbooks").map(|mut note| {
                    note.kind = "value".into();
                    note.text = std::mem::take(&mut note.desc);
                    note.label = "Sign in for address books".into();
                    note
                }));
            } else if !error.is_empty() {
                out.push(row(
                    "button",
                    "server.rule.reload",
                    "Could not load address books",
                    error,
                    "Retry",
                ));
            } else if !unavailable {
                out.push(row("value", "contacts.loadingBooks", "Loading address books…", "", ""));
            }
        }
        out.push(row(
            "button",
            CARDDAV,
            "Contacts in other apps",
            "CardDAV address and app passwords.",
            "Server settings",
        ));

        out.push(row(
            "section",
            "",
            "Contact list",
            "How contacts are sorted and grouped in the list.",
            "",
        ));
        out.extend(
            rows.iter()
                .filter(|r| matches!(r.key.as_str(), "groupContactsByLetter" | "sortContactsByLastName"))
                .cloned()
                .map(|mut r| {
                    r.desc = if r.key == "groupContactsByLetter" {
                        "Show alphabetical section headers in the contact list."
                    } else {
                        "Order the contact list by surname."
                    }
                    .into();
                    r
                }),
        );
        let preview = preview(
            prefs.bool("groupContactsByLetter", true),
            prefs.bool("sortContactsByLastName", false),
        );
        out.push(row("value", "contacts.orderPreview", "Order preview", &preview, ""));
        out.push(row(
            "section",
            "",
            "Import & export",
            "Move contacts in or out as standard vCard (.vcf) files.",
            "",
        ));
        out.extend(rows.into_iter().filter_map(|mut r| {
            r.desc = match r.key.as_str() {
                "contacts.import" => "Import a .vcf file. You can skip duplicate emails.",
                "contacts.export" => "Save every contact as vCard 4.0 with photos.",
                _ => return None,
            }
            .into();
            Some(r)
        }));

        out.push(row(
            "section",
            "",
            "Contact categories",
            "Rename or remove categories used on your contacts.",
            "",
        ));
        if let Some((text, ok, category)) = &self.contacts_view.feedback {
            let key = if *category {
                "contacts.categoryResult"
            } else {
                "contacts.bookResult"
            };
            let at = if *category { out.len() } else { 1 };
            out.insert(
                at,
                row("value", key, if *ok { "Saved" } else { "Check the result" }, "", text),
            );
        }
        match snapshot {
            Some(Ok(s)) if s.counts().is_empty() => {
                out.push(row("value", "contacts.emptyCategories", "No categories in use.", "", ""))
            }
            Some(Ok(snapshot)) => {
                let mut categories: Vec<_> = snapshot.counts().iter().collect();
                categories.sort_by_cached_key(|(name, _)| name.to_lowercase());
                for (name, count) in categories {
                    let key = format!("{CATEGORY}{name}");
                    if !self.contacts_editor_rows(&mut out, &key) {
                        let mut card = row("contacts-item", &key, name, &categories::contact_count(*count), "Rename");
                        card.options = vec!["Rename category".into(), "Remove category".into()];
                        out.push(card);
                    }
                }
            }
            Some(Err(e)) => out.push(row(
                "button",
                "contacts.manage.retry",
                "Could not load categories",
                e,
                "Retry",
            )),
            None => out.push(row(
                "value",
                "contacts.categoryStatus",
                if unavailable || cache.is_none() || !error.is_empty() {
                    "Categories are unavailable for this account."
                } else {
                    "Loading categories…"
                },
                "",
                "",
            )),
        }
        out
    }

    /// Returns true when an editor takes the place of its row.
    fn contacts_editor_rows(&self, out: &mut Vec<SettingRow>, anchor: &str) -> bool {
        let Some(editor) = self.contacts_view.editor.as_ref().filter(|e| e.anchor() == anchor) else {
            return false;
        };
        let field = editor.field().unwrap_or_default();
        let label = if field == CATEGORY_NAME {
            "Category name"
        } else {
            "Address book name"
        };
        out.push(row("text", &field, label, "", &self.contacts_view.draft));
        let (title, help, button) = match editor {
            Editor::NewBook => ("Create address book", "", "Create"),
            Editor::RenameBook(_) => ("Rename address book", "", "Save"),
            Editor::RenameCategory(_) => (
                "Rename category",
                "Updates the category on every contact that uses it.",
                "Save",
            ),
        };
        let key = if matches!(editor, Editor::NewBook) {
            "server.book.create"
        } else {
            SAVE
        };
        out.push(row("button", key, title, help, button));
        anchor != NEW_BOOK
    }

    pub(super) fn contacts_controls(&self, row: &SettingRow) -> Option<RowControls> {
        let controls = RowControls::new();
        if row.kind == "contacts-item" {
            let mut controls = controls.button("Rename");
            if row.key.starts_with(CATEGORY) || !row.on {
                controls = controls.more_items_full(more_items(row));
            } else {
                controls = controls.pill("Default");
            }
            return Some(controls);
        }
        if matches!(row.key.as_str(), SAVE | "server.book.create") {
            return Some(controls.pill("Cancel").pill_pressable(true).button(row.text.clone()));
        }
        if row.key == CARDDAV {
            // its Advanced tag is the pages' own (`Page::draw_advanced_tag`), measured with the label
            return Some(controls.button(row.text.clone()));
        }
        None
    }

    fn contacts_can_save(&self) -> bool {
        self.contacts_view
            .editor
            .as_ref()
            .is_some_and(|e| e.can_save(&self.contacts_view.draft))
    }

    pub(super) fn edit_contacts_text(&mut self, row: &SettingRow, text: &str) -> bool {
        if !self
            .contacts_view
            .editor
            .as_ref()
            .and_then(Editor::field)
            .is_some_and(|f| f == row.key)
        {
            return false;
        }
        self.contacts_view.draft = text.into();
        if let Some(r) = self.rows.iter_mut().find(|r| r.key == row.key) {
            r.text = text.into();
        }
        true
    }

    /// Enter in the editor's name field: the name stays, nothing is written (every form's
    /// rule: Save or Ctrl+S writes).
    pub(super) fn contact_editor_enter(&self) -> Option<Act> {
        let field = self.contacts_view.editor.as_ref()?.field()?;
        let i = self.row_by_key(settings::page::CONTACTS, &field)?;
        (self.form.focused_text_id() == Some(self.control_id(i))).then_some(Act::Redraw)
    }

    pub(super) fn close_contacts_editor(&mut self) -> bool {
        if self.contacts_view.saving.is_some() {
            return false;
        }
        if let Some(editor) = self.contacts_view.editor.take() {
            self.contacts_view.draft.clear();
            self.return_to_search();
            self.focus_contact_control(editor.anchor());
            true
        } else {
            false
        }
    }

    /// Keep editing (the unsaved question's Cancel): the keyboard goes back to the name field.
    pub(super) fn refocus_contact_editor(&mut self) {
        if let Some(field) = self.contacts_view.editor.as_ref().and_then(Editor::field) { self.contacts_view.reveal = Some(field); }
    }

    fn focus_contact_control(&mut self, key: String) {
        self.load();
        self.contacts_view.reveal = Some(key);
    }

    pub(super) fn reveal_contact_control(&mut self, p: &mut Painter, body: Rect) {
        if let Some(key) = self.contacts_view.reveal.clone() {
            if let Some(i) = self.row_by_key(settings::page::CONTACTS, &key) {
                self.contacts_view.reveal = None;
                self.form.layout(p, body);
                if let Some(id) = self.form_id(i) { self.form.focus_row(id); }
            }
        }
    }

    fn start_contact_editor(&mut self, editor: Editor, name: String) -> Result<(), ActionError> {
        let same = self.contacts_view.editor.as_ref() == Some(&editor);
        if !same && self.contacts_view.draft_save().is_some() { return Err(ActionError::ReplaceEditor); }
        self.leave_search_for_editor();
        let focus = editor.field().unwrap_or_default();
        if !same {
            self.contacts_view.editor = Some(editor);
            self.contacts_view.original.clone_from(&name);
            self.contacts_view.draft = name;
            self.contacts_view.feedback = None;
        }
        self.focus_contact_control(focus);
        Ok(())
    }

    pub(crate) fn contacts_action(&mut self, key: &str) -> Result<Option<Write>, ActionError> {
        if self.tab_id() != settings::page::CONTACTS || self.contacts_view.saving.is_some() {
            return Ok(None);
        }
        if key == CANCEL {
            if self.contacts_view.draft_save().is_some() { return Err(ActionError::CloseEditor); }
            self.close_contacts_editor();
            return Ok(None);
        }
        if matches!(key, SAVE | "server.book.create") {
            return self.contacts_submit(key).map_err(ActionError::Message);
        }
        let cache = self.srv.clone().ok_or("Sign in to manage your contacts.")?;
        let k = cache.lock().unwrap_or_else(|e| e.into_inner());
        let key = key
            .strip_prefix("bookset:")
            .map(|id| format!("server.book.rename:{id}"))
            .unwrap_or_else(|| key.into());
        let (editor, draft) = if key == NEW_BOOK && (self.server_ready || k.demo) {
            (Editor::NewBook, String::new())
        } else if let Some((action, id)) = key.strip_prefix("server.book.").and_then(|k| k.split_once(':')) {
            let book = k
                .books
                .iter()
                .find(|b| b["id"] == id)
                .filter(|_| self.server_ready || k.demo)
                .ok_or("The address book is unavailable. Reload the list and try again.")?;
            let name = book["name"].as_str().unwrap_or("Address book").to_owned();
            match action {
                "rename" => (Editor::RenameBook(id.into()), name),
                "default" if book["isDefault"] != true => return Ok(Some(Write::Book(BookChange::Default(id.into())))),
                // a delete is asked about by the shared dialog first (`contacts_delete_question`)
                "delete" => return Ok(None),
                _ => return Err("Choose a non-default address book.".into()),
            }
        } else if let Some(name) = key
            .strip_prefix(CATEGORY)
            .or_else(|| key.strip_prefix(RENAME_CATEGORY))
        {
            self.category_members(&k, name).ok_or("This category is no longer available.")?;
            (Editor::RenameCategory(name.into()), name.into())
        } else {
            return Ok(None);
        };
        drop(k);
        self.start_contact_editor(editor, draft)?;
        Ok(None)
    }

    fn contacts_submit(&mut self, key: &str) -> Result<Option<Write>, String> {
        let Some(editor) = &self.contacts_view.editor else {
            return Ok(None);
        };
        let name = self.contacts_view.draft.trim().to_owned();
        let write = match (editor, key) {
            (Editor::NewBook, "server.book.create") if editor.can_save(&name) => Write::Book(BookChange::Create(name)),
            (Editor::RenameBook(id), SAVE) if editor.can_save(&name) => Write::Book(BookChange::Rename { id: id.clone(), name }),
            (Editor::RenameCategory(old), SAVE) if editor.can_save(&name) => Write::Category(Change::Rename {
                old: old.clone(),
                new: name,
            }),
            _ => return Err("Enter a different name before saving.".into()),
        };
        Ok(Some(write))
    }

    /// A write goes out: the editor it belongs to is remembered ([`Owner`]), so its answer
    /// closes only that editor.
    pub(crate) fn contacts_write_started(&mut self, write: &Write) -> std::sync::Arc<()> {
        let save = std::sync::Arc::new(());
        self.contacts_view.saving = Some(save.clone());
        self.contacts_view.write = Some(match write {
            Write::Book(BookChange::Create(_) | BookChange::Rename { .. }) | Write::Category(Change::Rename { .. }) => Owner::EditorSave,
            Write::Book(BookChange::Delete { id, .. }) => Owner::Other(Some(Editor::RenameBook(id.clone()))),
            Write::Category(Change::Remove { name, .. }) => Owner::Other(Some(Editor::RenameCategory(name.clone()))),
            Write::Book(BookChange::Default(_)) => Owner::Other(None),
        });
        self.contacts_view.feedback = None;
        self.load();
        save
    }

    /// A write ended. Its editor closes only when the change went through, or when a category
    /// change went through for some contacts (`partial`: the old name no longer names all of
    /// them, so the list is read again and the editor reconciled with it). A refused write keeps
    /// the editor and the typed name, for another try.
    pub(crate) fn contacts_write_finished(&mut self, save: &std::sync::Arc<()>, text: &str, ok: bool, category: bool, partial: bool) {
        if !self
            .contacts_view
            .saving
            .as_ref()
            .is_some_and(|s| std::sync::Arc::ptr_eq(s, save))
        {
            return;
        }
        self.contacts_view.saving = None;
        self.contacts_view.feedback = Some((text.into(), ok, category));
        if let Some(Owner::Other(deleted)) = self.contacts_view.write.take() {
            // a delete, a Remove or Set as default: an editor open on another item keeps its
            // typing; one open on the item deleted goes with it
            let gone = (ok || partial) && deleted.is_some() && self.contacts_view.editor == deleted;
            if gone {
                self.contacts_view.editor = None;
                self.contacts_view.draft.clear();
            }
            self.load();
            if gone { self.return_to_search(); }
            return;
        }
        let closes = ok || partial;
        if closes {
            self.contacts_view.reveal = self.contacts_view.editor.as_ref().map(Editor::anchor);
            self.contacts_view.editor = None;
            self.contacts_view.draft.clear();
        }
        self.load();
        // a saved editor opened from a search returns to its result, as Cancel does
        if closes && ok { self.return_to_search(); }
    }

    fn category_members(&self, k: &crate::server_settings::Cache, name: &str) -> Option<BTreeSet<String>> {
        k.contact_categories.as_ref().and_then(|s| s.as_ref().ok()).filter(|_| !self.server_loading)
            .map(|s| s.members(name)).filter(|ids| !ids.is_empty())
    }

    /// The shared delete dialog's words for an address book's Delete or a category's Remove
    /// (title, what it does, the red action, the contacts a Remove saw); `Err`: why not now.
    pub(super) fn contacts_delete_question(&self, key: &str) -> Option<Result<(String, String, &'static str, Option<String>), String>> {
        let book = key.strip_prefix("server.book.delete:");
        let category = key.strip_prefix(REMOVE_CATEGORY);
        if book.is_none() && category.is_none() { return None; }
        if self.contacts_view.saving.is_some() { return Some(Err("Saving changes\u{2026}".into())); }
        let Some(cache) = self.srv.as_ref() else { return Some(Err("Sign in to manage your contacts.".into())) };
        let k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(id) = book {
            let Some(book) = k.books.iter().find(|b| b["id"] == id).filter(|_| self.server_ready || k.demo) else {
                return Some(Err("The address book is unavailable. Reload the list and try again.".into()));
            };
            if book["isDefault"] == true { return Some(Err("Choose a non-default address book.".into())); }
            let name = book["name"].as_str().unwrap_or("Address book");
            return Some(Ok((format!("Delete address book \u{201c}{name}\u{201d}?"),
                "This also deletes all contacts in the address book.".into(), "Delete", None)));
        }
        let name = category?;
        let Some(members) = self.category_members(&k, name) else { return Some(Err("This category is no longer available.".into())) };
        Some(Ok((format!("Remove category \u{201c}{name}\u{201d}?"),
            format!("Removes it from {}. Keeps all contacts.", categories::contact_count(members.len())), "Remove",
            Some(serde_json::to_string(&members).unwrap_or_default()))))
    }

    /// The write the delete dialog's answer runs: the book deleted, or the category taken off
    /// the contacts the question named (`state`).
    pub(crate) fn contacts_confirmed_write(&self, key: &str, state: Option<&str>) -> Result<Write, String> {
        if self.tab_id() != settings::page::CONTACTS || self.contacts_view.saving.is_some() {
            return Err("The settings changed. Check the item and try again.".into());
        }
        let cache = self.srv.as_ref().ok_or("Sign in to manage your contacts.")?;
        let k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(id) = key.strip_prefix("server.book.delete:") {
            let book = k.books.iter().find(|b| b["id"] == id && b["isDefault"] != true)
                .ok_or("The address book is unavailable. Reload the list and try again.")?;
            return Ok(Write::Book(BookChange::Delete { id: id.into(), name: book["name"].as_str().unwrap_or("Address book").into() }));
        }
        let name = key.strip_prefix(REMOVE_CATEGORY).ok_or("Nothing to remove.")?;
        let members: BTreeSet<String> = state.and_then(|s| serde_json::from_str(s).ok()).ok_or("This category is no longer available.")?;
        Ok(Write::Category(Change::Remove { name: name.into(), members }))
    }
}

/// A category's or an address book's "⋯" menu (none for the default book).
pub(super) fn more_items(row: &SettingRow) -> Vec<MarkedItem<()>> {
    if row.kind != "contacts-item" { return Vec::new(); }
    // the red action last, its dialog asks first (the ellipsis)
    if row.key.starts_with(CATEGORY) { return vec![Item::new((), "Remove category\u{2026}").icon(icons::DELETE).danger()]; }
    if row.on { return Vec::new(); }
    vec![Item::new((), "Set as default").icon(icons::STAR).into(), Item::new((), "Delete address book\u{2026}").icon(icons::DELETE).danger()]
}

pub(super) fn decorate_action(form: &mut Form, id: u32, key: &str, saving: bool) {
    let icon = match key {
        NEW_BOOK => icons::PLUS,
        "contacts.import" => icons::UPLOAD,
        "contacts.export" => icons::DOWNLOAD,
        key if key.starts_with("bookset:") || key.starts_with(CATEGORY) => icons::EDIT,
        _ => "",
    };
    form.button_icon(id, icon);
    if handles(key) {
        form.set_disabled(id, saving.then(|| "Saving changes…".into()));
    }
}

pub(super) fn action(row: &SettingRow, press: Option<(Slot, Option<usize>)>) -> Act {
    let Some(press) = press else { return Act::None };
    match press {
        (Slot::Pill, _) if matches!(row.key.as_str(), SAVE | "server.book.create") => Act::Button(CANCEL.into()),
        (Slot::More, Some(0)) if row.key.starts_with(CATEGORY) => {
            Act::Button(format!("{REMOVE_CATEGORY}{}", &row.key[CATEGORY.len()..]))
        }
        (Slot::More, Some(i @ (0 | 1))) if row.key.starts_with("bookset:") && !row.on => {
            let action = if i == 0 { "default" } else { "delete" };
            Act::Button(format!("server.book.{action}:{}", &row.key["bookset:".len()..]))
        }
        (Slot::Button, _) => Act::Button(row.key.clone()),
        _ => Act::None,
    }
}

pub(super) fn custom_action(row: &SettingRow) -> bool {
    row.kind == "contacts-item" || matches!(row.key.as_str(), SAVE | "server.book.create")
}

fn preview(group: bool, surname: bool) -> String {
    let mut names: Vec<_> = ["Alice Alder", "Nora Birch", "Devon Brook", "Samira Patel"]
        .into_iter()
        .map(|name| crate::contacts::sort_name(&json!({"name": {"full": name}}), surname))
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    let mut previous = String::new();
    for name in &mut names {
        let letter = crate::contacts::sort_letter(name);
        if group && previous != letter {
            *name = format!("[{letter}] {name}");
            previous = letter;
        }
    }
    names.join("  ·  ")
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::contacts::categories::Snapshot;

    pub(in crate::ui::settings_page) fn page() -> Page {
        let mut page = Page::new(false, settings::Account::default());
        let cache = crate::server_settings::Shared::default();
        {
            let mut k = cache.lock().unwrap();
            k.books = vec![
                json!({"id": "main", "name": "Personal", "isDefault": true}),
                json!({"id": "work", "name": "Work"}),
            ];
            k.contact_categories = Some(Ok(Snapshot::from_cards(vec![
                json!({"id": "one", "keywords": {"Family": true, "$favorite": true}, "addressBookIds": {"main": true, "work": true}}),
                json!({"id": "two", "keywords": {"Family": true}, "addressBookIds": {"main": true}}),
            ])));
        }
        page.srv = Some(cache);
        assert!(page.open_id(settings::page::CONTACTS));
        page.server_ready = true;
        page.load();
        page
    }

    #[test]
    fn contacts_page_with_live_capabilities_builds_without_relocking_the_server_cache() {
        // A live session knows its capabilities, so hidden_reason locks the server cache. Building
        // the rows used to hold that lock already: the UI thread waited on itself (2026-12-14).
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut page = page();
            page.set_caps(Some(crate::ui::settings_page::Caps { contacts: true, ..Default::default() }));
            page.load();
            let _ = done.send(page.rows.iter().any(|r| r.key == NEW_BOOK));
        });
        let shown = finished.recv_timeout(std::time::Duration::from_secs(30)).expect("the Contacts page deadlocked");
        assert!(shown, "the address books are listed");
    }

    fn index(page: &Page, key: &str) -> usize {
        page.rows
            .iter()
            .position(|r| r.key == key)
            .unwrap_or_else(|| panic!("Missing {key}"))
    }

    #[test]
    fn contacts_rows_keep_controls_counts_empty_and_offline_states() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let _scope = settings::CacheScope::new();
        let mut page = page();
        let order = [
            NEW_BOOK,
            "bookset:main",
            "bookset:work",
            CARDDAV,
            "groupContactsByLetter",
            "sortContactsByLastName",
            "contacts.orderPreview",
            "contacts.import",
            "contacts.export",
            "contacts.manage.category:Family",
        ];
        assert!(order.windows(2).all(|w| index(&page, w[0]) < index(&page, w[1])));
        assert!(page.rows[index(&page, "bookset:main")].on);
        assert_eq!(page.rows[index(&page, "bookset:main")].desc, "2 contacts");
        assert_eq!(page.rows[index(&page, "bookset:work")].desc, "1 contact");
        assert_eq!(page.rows[index(&page, "contacts.manage.category:Family")].desc, "2 contacts");
        assert!(!page.rows.iter().any(|r| r.label == FAVOURITE));
        assert!(!page.rows.iter().any(|row| row.key == NEW_NAME));
        assert!(
            page.rows[index(&page, "contacts.orderPreview")]
                .desc
                .contains("[D] Devon Brook")
        );
        settings::Settings::put("sortContactsByLastName", Some(json!(true)));
        settings::Settings::put("groupContactsByLetter", Some(json!(false)));
        page.load();
        let preview = &page.rows[index(&page, "contacts.orderPreview")].desc;
        assert!(preview.starts_with("Alder, Alice"));
        assert!(!preview.contains('['));
        page.srv = None;
        page.load();
        assert!(page.rows.iter().any(|r| r.label == "Sign in for address books"));
        assert!(!page.rows.iter().any(|r| r.key == NEW_BOOK));
        assert!(page.rows.iter().any(|r| r.key == "contacts.import"));
    }

    #[test]
    fn pr70_2_contact_editor_refocus_and_replacement_keep_the_draft() {
        let mut page = page();
        page.contacts_action(NEW_BOOK).unwrap();
        let i = index(&page, NEW_NAME);
        page.apply(page.control_id(i), super::super::FormValue::Text("Personal archive 2026".into()));
        page.contacts_action(NEW_BOOK).unwrap();
        assert_eq!(page.contacts_view.draft, "Personal archive 2026");
        assert_eq!(page.contacts_view.reveal.as_deref(), Some(NEW_NAME));
        assert!(matches!(page.contacts_action("server.book.rename:work"), Err(ActionError::ReplaceEditor)));
        assert_eq!(page.contacts_view.draft, "Personal archive 2026");
        assert!(matches!(page.contacts_view.editor, Some(Editor::NewBook)));
    }

    #[test]
    fn address_book_editors_stay_inline_and_delete_asks_the_shared_dialog() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let _scope = settings::CacheScope::new();
        let mut page = page();
        assert!(page.contacts_delete_question("server.book.delete:main").unwrap().is_err());
        assert!(page.contacts_action("server.book.default:main").is_err());
        assert!(page.contacts_delete_question("server.book.delete:missing").unwrap().is_err());
        page.contacts_action(NEW_BOOK).unwrap();
        assert_eq!(index(&page, NEW_NAME), index(&page, NEW_BOOK) + 1);
        assert!(page.contacts_action("server.book.create").is_err());
        let field = page.rows[index(&page, NEW_NAME)].clone();
        assert!(page.edit_contacts_text(&field, "  Friends  "));
        assert!(
            matches!(page.contacts_action("server.book.create"), Ok(Some(Write::Book(BookChange::Create(name)))) if name == "Friends")
        );
        // Cancel on the typed name asks first (Save / Discard / Cancel); its Discard closes it
        assert!(matches!(page.contacts_action(CANCEL), Err(ActionError::CloseEditor)));
        assert!(page.contacts_view.draft_save().is_some(), "asking keeps the name");
        page.discard_editor(&crate::ui::settings_page::InlineEditorTarget::CloseContact);
        assert!(page.contacts_view.draft_save().is_none());
        let work = index(&page, "bookset:work");
        page.contacts_action("server.book.rename:work").unwrap();
        assert_eq!(index(&page, "server.book.rename:work"), work);
        assert_eq!(page.rows[work].text, "Work");
        page.contacts_action(CANCEL).unwrap();
        // Delete never deletes from the row nor turns the row into a question: the shared dialog
        // asks, and its answer writes
        let rows = page.rows.len();
        assert!(page.contacts_action("server.book.delete:work").unwrap().is_none());
        assert_eq!(page.rows.len(), rows, "no inline question");
        assert!(!page.rows.iter().any(|r| r.text == "Keep" || r.label.starts_with("Delete")));
        let (title, body, verb, _) = page.contacts_delete_question("server.book.delete:work").unwrap().unwrap();
        assert_eq!((title.as_str(), verb), ("Delete address book \u{201c}Work\u{201d}?", "Delete"));
        assert!(body.contains("deletes all contacts"));
        assert!(
            matches!(page.contacts_confirmed_write("server.book.delete:work", None), Ok(Write::Book(BookChange::Delete { id, name })) if id == "work" && name == "Work")
        );
        assert!(
            matches!(page.contacts_action("server.book.default:work"), Ok(Some(Write::Book(BookChange::Default(id)))) if id == "work")
        );
    }

    #[test]
    fn contacts_advanced_search_and_category_confirmation_use_the_same_rows() {
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let _scope = settings::CacheScope::new();
        settings::Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(false)));
        let mut page = page();
        assert!(!page.rows.iter().any(|r| r.key == CARDDAV));
        page.search("CardDAV");
        assert_eq!(page.tab_id(), settings::page::CONTACTS);
        assert!(page.rows.iter().any(|r| r.key == CARDDAV));
        page.search("remove category");
        assert!(page.rows.iter().any(|r| r.key == "contacts.manage.category:Family"));
        page.search("Family");
        let card = &page.rows[index(&page, "contacts.manage.category:Family")];
        let Act::Button(remove) = action(card, Some((Slot::More, Some(0)))) else {
            panic!("missing menu action")
        };
        assert!(page.contacts_action(&remove).unwrap().is_none());
        let (title, body, verb, state) = page.contacts_delete_question(&remove).unwrap().unwrap();
        assert_eq!((title.as_str(), verb), ("Remove category \u{201c}Family\u{201d}?", "Remove"));
        assert!(body.contains("2 contacts"));
        assert!(
            matches!(page.contacts_confirmed_write(&remove, state.as_deref()), Ok(Write::Category(Change::Remove { name, members }))
            if name == "Family" && members == BTreeSet::from(["one".into(), "two".into()]))
        );
        assert!(!page.rows.iter().any(|r| r.key == CARDDAV));
        page.contacts_action(CANCEL).unwrap();
        page.contacts_action("contacts.manage.category:Family").unwrap();
        let field = page.rows[index(&page, CATEGORY_NAME)].clone();
        page.edit_contacts_text(&field, FAVOURITE);
        assert!(page.contacts_action(SAVE).is_err());
        let id = page.control_id(index(&page, CATEGORY_NAME));
        assert!(page.form.focus_row(id));
        assert_eq!(
            page.outcome(super::super::Outcome::Changed { id, value: super::super::FormValue::Text("Relatives".into()) }),
            Act::Redraw
        );
        // Enter takes the name and writes nothing (every form's rule); Ctrl+S saves it, as Save does
        assert_eq!(page.key(&super::super::KeyName::Enter, super::super::Mods::default(), None), Act::Redraw);
        assert!(page.contacts_view.draft_save().is_some(), "still typed, not written");
        let ctrl = super::super::Mods { ctrl: true, ..Default::default() };
        assert_eq!(page.key(&super::super::KeyName::Char('s'), ctrl, None), Act::Button(SAVE.into()));
        assert!(
            matches!(page.contacts_action(SAVE), Ok(Some(Write::Category(Change::Rename { old, new })))
            if old == "Family" && new == "Relatives")
        );
    }
}

/// The action rows' icons, and the address-book actions unavailable while a change is saved.
pub(super) fn decorate(page: &mut Page) {
    let saving = page.contacts_view.saving();
    for i in 0..page.rows.len() {
        if !matches!(super::form_row(page.control_id(i), &page.rows[i]), Some(super::Row::Action { .. })) { continue; }
        let id = page.control_id(i);
        decorate_action(&mut page.form, id, &page.rows[i].key, saving);
    }
}
