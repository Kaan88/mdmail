//! The one delete question of every Settings page (owner, 2026-12-16): Composing's template
//! delete. A press of a row's Delete (or Remove, for what is only taken off) never deletes and
//! never turns the row into a question: the window opens one dialog that names the item, says
//! what else goes, has Cancel first and focused and the red action on the right
//! (`Ask::SettingsDelete`). Escape and a first Enter answer Cancel; the action runs only on its
//! own deliberate press. This module words the question for every page; the window asks it and,
//! on the answer, runs the page's write.

use super::*;

/// What the delete dialog asks: its title (the item named), what deleting it does, the red
/// action's word, the account's epoch when asked, and what the page saw (`state`) for the
/// answer to check again.
#[derive(Clone, Debug, PartialEq)]
pub struct DeleteQuestion {
    pub title: String,
    pub body: String,
    pub verb: &'static str,
    pub epoch: u64,
    pub state: Option<String>,
}

/// A folder's delete press on Folders & tags (`server.folder.delete:<id>`).
pub(crate) const FOLDER: &str = "server.folder.delete:";
/// A tag's delete press, on Folders & tags and in search results.
pub(crate) const TAG: &str = "tag.delete:";

impl Page {
    fn delete_epoch(&self) -> u64 {
        self.srv.as_ref().map_or(0, |c| c.lock().unwrap_or_else(|e| e.into_inner()).sec.epoch)
    }

    /// The delete question for press `key`, on any page: `None` when the press deletes nothing,
    /// `Err` with the reason when the item cannot be deleted now (said in the status instead).
    /// `demo`: the demo session, which asks even while its (absent) server is "read".
    pub fn delete_question(&self, key: &str, demo: bool) -> Option<Result<DeleteQuestion, String>> {
        let epoch = self.delete_epoch();
        let ask = |title: String, body: String, verb, state| Ok(DeleteQuestion { title, body, verb, epoch, state });
        if let Some(id) = key.strip_prefix(TAG) {
            let login = self.login.clone().unwrap_or_else(crate::mail::view_login);
            let defs = crate::tags::defs_for(&login);
            let tag = defs.iter().find(|t| t.id == id)?;
            if defs.iter().any(|t| crate::tags::is_descendant(&t.id, id)) {
                return Some(Err("Delete the tags inside it first.".into()));
            }
            return Some(ask(format!("Delete tag \u{201c}{}\u{201d}?", crate::tags::full_path(&defs, tag)),
                "It leaves your list of tags only.\nNo message is changed on the server.\nIf you create a tag with the same name later, messages that still carry it will show it again.".into(),
                "Delete", None));
        }
        if let Some(id) = key.strip_prefix(FOLDER).filter(|_| self.tab_id() == settings::page::FOLDERS) {
            let boxes = self.folder_boxes();
            let m = boxes.iter().find(|m| m["id"] == id)?;
            if crate::folders::subtree_has_role(&boxes, id) {
                return Some(Err("That folder holds a system folder and is not deleted.".into()));
            }
            // its whole path: two folders can share a name (review S5)
            let name = crate::folders::display_path(&boxes, id).filter(|n| !n.trim().is_empty())
                .or_else(|| m["name"].as_str().map(str::to_string)).unwrap_or_else(|| "this folder".into());
            let body = if crate::folders::has_children(&boxes, id) {
                "Its subfolders go too.\nMessages only in these folders move to Trash."
            } else { "Messages only in this folder move to Trash." };
            let subtree = crate::folders::subtree(&boxes, id);
            return Some(ask(format!("Delete folder \u{201c}{name}\u{201d}?"),
                format!("{body}\nThe server may refuse to delete a folder that is in use."), "Delete",
                Some(serde_json::to_string(&subtree).unwrap_or_default())));
        }
        if self.tab_id() == settings::page::CONTACTS {
            if let Some(question) = self.contacts_delete_question(key) {
                return Some(question.and_then(|(title, body, verb, state)| ask(title, body, verb, state)));
            }
        }
        if !key.starts_with("server.") { return None; }
        let cache = self.srv.as_ref()?;
        if self.waits_for_key(key) && !demo { return None; }
        let (title, body) = crate::server_settings::delete_prompt(key, cache)?;
        let state = crate::server_settings::rule_delete_state(key, &cache.lock().unwrap_or_else(|e| e.into_inner()));
        Some(ask(title, body.into(), "Delete", state))
    }
}

impl Page {
    /// A delete the dialog asked about went through on the server: an editor open on the item
    /// deleted goes with it (a folder's, a tag's and a contacts editor are told by their own
    /// writes; a template's, a filter's and an address's form by the server job).
    pub(crate) fn forget_deleted(&mut self, key: &str) {
        if let Some(id) = key.strip_prefix("server.cal.delete:") { self.calendar_forget_deleted(id); }
    }
}

/// The folder ids a folder's delete question saw (its `state`).
pub(crate) fn folder_subtree(state: Option<&str>) -> Option<Vec<String>> {
    serde_json::from_str(state?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server_settings as server;

    fn cached(page_id: &str, fill: impl FnOnce(&mut server::Cache)) -> Page {
        let mut page = Page::new(false, settings::Account::default());
        let cache = server::demo_identities();
        {
            let mut k = cache.lock().unwrap();
            fill(&mut k);
        }
        page.srv = Some(cache);
        assert!(page.open_id(page_id));
        page.server_ready = true;
        page.load();
        page
    }

    /// Every server item a page deletes is asked about by the one dialog: named, with what
    /// goes, and Delete as its red action. A default or locked item is not offered.
    #[test]
    fn every_server_delete_names_its_item_in_the_one_question() {
        let _scope = settings::CacheScope::new();
        let page = cached(settings::page::CALENDAR, |k| {
            k.calendars = vec![json!({"id":"a","name":"Home","isDefault":true}), json!({"id":"b","name":"Review"})];
        });
        let q = page.delete_question("server.cal.delete:b", false).unwrap().unwrap();
        assert_eq!((q.title.as_str(), q.verb), ("Delete calendar \u{201c}Review\u{201d}?", "Delete"));
        assert!(q.body.contains("all events"));
        assert!(page.delete_question("server.cal.delete:a", false).is_none(), "the default calendar is not deleted");
        // a press that deletes nothing asks nothing
        assert!(page.delete_question("server.cal.rename:b", false).is_none());
        let page = cached(settings::page::ACCOUNT, |_| {});
        let q = page.delete_question("server.ident.delete:i2", false).unwrap().unwrap();
        assert!(q.title.starts_with("Delete address \u{201c}"), "{}", q.title);
        // the login's own address (first in the list) and one the server keeps are not offered
        assert!(page.delete_question("server.ident.delete:i1", false).is_none(), "the primary address is not deleted");
        assert!(page.delete_question("server.ident.delete:i5", false).is_none(), "the server keeps it");
    }

    /// A contacts category is only taken off its contacts: Remove, never Delete; an address
    /// book is deleted with its contacts.
    #[test]
    fn a_category_is_removed_and_an_address_book_deleted() {
        let _scope = settings::CacheScope::new();
        let page = super::super::contacts::tests::page();
        let q = page.delete_question("server.book.delete:work", false).unwrap().unwrap();
        assert_eq!((q.title.as_str(), q.verb), ("Delete address book \u{201c}Work\u{201d}?", "Delete"));
        assert!(q.body.contains("deletes all contacts"));
        assert!(page.delete_question("server.book.delete:main", false).unwrap().is_err(), "the default book says why");
        let q = page.delete_question("contacts.manage.remove:Family", false).unwrap().unwrap();
        assert_eq!((q.title.as_str(), q.verb), ("Remove category \u{201c}Family\u{201d}?", "Remove"));
        assert!(q.body.contains("2 contacts") && q.body.contains("Keeps all contacts"), "{}", q.body);
        assert!(q.state.is_some(), "the contacts it saw are checked on the answer");
    }
}
