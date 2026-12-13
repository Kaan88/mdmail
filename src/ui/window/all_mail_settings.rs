use super::*;
use crate::shared_mail as shared;

pub(super) fn is_mail_view_setting(key: &str) -> bool {
    matches!(key, shared::ALL_VIEW | shared::ALL_FOLDERS | "enableUnifiedMailbox" | "unifiedCrossAccount")
}

pub(super) fn is_mail_view_folder(id: &str) -> bool {
    matches!(id, shared::ALL_MAIL | crate::unified::FOLDER_ID)
}

impl Shell {
    pub(super) fn all_mail_setting(&mut self, cx: &mut Cx<'_, Msg>, key: &str) {
        shared::change(key);
        if let Some(page) = self.settings_page.as_mut() { page.load(); }
        self.refresh_mail_views(cx);
    }

    pub(super) fn synced_mail_view_settings(&mut self, cx: &mut Cx<'_, Msg>, keys: &[String]) {
        if keys.iter().any(|key| is_mail_view_setting(key)) {
            self.refresh_mail_views(cx);
        }
    }

    fn refresh_mail_views(&mut self, cx: &mut Cx<'_, Msg>) {
        self.folders_changed(cx);
        if self.open.as_deref().is_some_and(is_mail_view_folder) { self.reload_list(); }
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
        assert!(!is_mail_view_setting("theme"));
        assert!(is_mail_view_folder(shared::ALL_MAIL));
        assert!(is_mail_view_folder(crate::unified::FOLDER_ID));
        assert!(!is_mail_view_folder("inbox"));
    }
}
