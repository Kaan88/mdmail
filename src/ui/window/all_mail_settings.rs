use super::*;
use crate::{shared_mail as shared, unified};

pub(super) fn is_mail_view_setting(key: &str) -> bool {
    matches!(key, shared::ALL_VIEW | shared::ALL_FOLDERS | "enableUnifiedMailbox" | "unifiedCrossAccount")
}

fn folder_selection_affects(id: &str) -> bool {
    unified::is_folder(id) && id != unified::FOLDER_ID
}

impl Shell {
    pub(super) fn all_mail_setting(&mut self, cx: &mut Cx<'_, Msg>, key: &str) {
        shared::change(key);
        if let Some(page) = self.settings_page.as_mut() { page.load(); }
        self.refresh_mail_views(cx, |id| key != "all-mail:all:" && folder_selection_affects(id));
    }

    pub(super) fn synced_mail_view_settings(&mut self, cx: &mut Cx<'_, Msg>, keys: &[String]) {
        if keys.iter().any(|key| is_mail_view_setting(key)) {
            self.refresh_mail_views(cx, unified::is_folder);
        }
    }

    fn refresh_mail_views(&mut self, cx: &mut Cx<'_, Msg>, reloads: impl FnOnce(&str) -> bool) {
        let open = self.open.clone();
        self.folders_changed(cx);
        // The sidebar may already have opened a replacement for a view that disappeared.
        if self.open == open && open.as_deref().is_some_and(reloads) { self.reload_list(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synced_all_mail_and_unified_keys_refresh_aggregate_views() {
        for key in [shared::ALL_VIEW, shared::ALL_FOLDERS, "enableUnifiedMailbox", "unifiedCrossAccount"] {
            assert!(is_mail_view_setting(key));
        }
        for key in ["theme", unified::UNREAD_PREF, unified::STARRED_PREF] {
            assert!(!is_mail_view_setting(key));
        }
        for id in [shared::ALL_MAIL, unified::UNREAD_FOLDER, unified::STARRED_FOLDER] {
            assert!(unified::is_folder(id));
            assert!(folder_selection_affects(id));
        }
        assert!(unified::is_folder(unified::FOLDER_ID));
        assert!(!folder_selection_affects(unified::FOLDER_ID));
        assert!(!unified::is_folder("inbox"));
        assert!(!folder_selection_affects("inbox"));
    }
}
