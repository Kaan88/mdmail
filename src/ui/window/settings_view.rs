//! The window's side of the settings view (U8): opening and leaving it, its events, its drawing
//! and its automation commands. The page itself is `ui::settings_page`.

use crate::ui::textin::UndoPass;
use super::*;
use crate::ui::settings_page::{self as sp, Act, Page};
use crate::ui::assistant_settings as ai_setup;
use super::folder_menu::SettingsLeave;
use mdshared_ui::textarea::Outcome as AreaOutcome;

/// The host timer of a settings text row's drag past its ends.
pub(super) const SETTINGS_TEXT_TIMER: &str = "mdmail.field.settings-row";
const ASSISTANT_CHECK_FEEDBACK_TIMER: &str = "mdmail.field.settings-assistant-result.";
const ASSISTANT_FEEDBACK_LIFE: Duration = Duration::from_secs(6);
const ASSISTANT_SAVED_TIMER: &str = "mdmail.field.settings-assistant-saved";

/// Escape clears the status line when nothing on the page takes it first: an open menu, or a
/// dedicated editor (a filter's, a template's), whose Escape is its Cancel.
fn escape_clears_status(name: &KeyName, status: &str, popup_open: bool, editor_open: bool) -> bool {
    *name == KeyName::Escape && !status.is_empty() && !popup_open && !editor_open
}

/// The automation's `settings press N|KEY`: the row and the control (`None`: the row's one) it
/// presses. An AI connection's test key is its Test button; a copy key its row's copy control;
/// a form's commit key its footer's commit, and its Cancel key (the Cancel row the footer took
/// in) its footer's Cancel, as the pointer presses them (the middle of a footer's two buttons
/// is neither).
fn probe_press_target(page: &Page, arg: &str) -> Option<(usize, Option<mdshared_ui::settings::Slot>)> {
    use mdshared_ui::settings::Slot;
    if let Some(i) = page.rows.iter().position(|r| ai_setup::key_test(&r.key).as_deref() == Some(arg)) { return Some((i, Some(Slot::Button))); }
    let copy = page.security_copy_control(arg).or_else(|| {
        if arg != "server.vacation.forwardSave" { return None; }
        let index = page.row_by_key(page.tab_id(), "server.vacation.forwardSave")?;
        (page.rows[index].kind == "vacation-forward-save")
            .then(|| page.row_by_key(page.tab_id(), "server.vacation.forwardTo").map(|i| (i, Slot::Button))).flatten()
    });
    if let Some((i, slot)) = copy { return Some((i, Some(slot))); }
    let i = arg.parse::<usize>().ok().or_else(|| page.rows.iter().position(|r| r.key == arg));
    let Some(i) = i else { return page.footer_with_cancel(arg).map(|i| (i, Some(Slot::Cancel))) };
    let footer = page.rows.get(i).is_some_and(|r| page.footer_with_commit(&r.key));
    Some((i, footer.then_some(Slot::Button)))
}

/// What a key on the Settings page comes to ([`Shell::settings_key`]).
pub(super) enum SettingsKey {
    /// Not the page's: the window has it.
    Window,
    /// Taken, nothing to draw.
    Taken,
    /// Taken: draw the window again (`true`) or the content.
    Redraw(bool),
    /// A text row's edit menu, at a window point.
    EditMenu(Vec<Item<mdshared_ui::textarea::MenuAction>>, (f32, f32)),
    /// The page's answer.
    Act(Act),
}

/// The settings that change how a message list row reads: a change builds the rows again.
const LIST_KEYS: [&str; 11] = [
    "groupListByDate", "showPreview", "dateFormat", "dateLocale", "timeFormat", "showTagChips", "showAttachmentChips",
    "showVerificationCodes", "tintListRowsByTag", "tintListRowsByAccount", "hideInlineImageAttachments",
];

fn account_rows(accounts: &[Account], active: usize, offline: bool) -> Vec<crate::ui_types::SettingRow> {
    use crate::ui_types::SettingRow;
    let mut rows = vec![SettingRow { kind: "section".into(), label: "Signed-in accounts".into(), ..Default::default() }];
    let button = |key: String, label: String, desc: String, text: &str| SettingRow {
        kind: "button".into(), key, label, desc, text: text.into(), ..Default::default()
    };
    for (i, a) in accounts.iter().enumerate() {
        let duplicate = accounts.iter().enumerate().any(|(j, other)| j != i && a.name == other.name);
        let server = if duplicate { a.login.server.clone() } else { crate::identities::url_hostname(&a.login.server) };
        let status = if i == active { "Current account" }
            else if a.login.sign_again { "Sign in again" }
            else if a.needs_attention { "Needs attention" } else { "Saved sign-in" };
        let mut parts = vec![status];
        if !a.email.is_empty() && a.email != a.name { parts.push(&a.email); }
        if !server.is_empty() { parts.push(&server); }
        if !a.login.kind.is_empty() { parts.push(if a.login.kind == "oauth" { "Single sign-on" } else { "Password" }); }
        let detail = parts.join(" · ");
        let mut row = button(format!("accounts.remove.{i}"), a.name.clone(), detail,
            if i == active && !a.needs_attention { "Sign out" } else { "Remove" });
        row.kind = "account-card".into();
        row.on = i == active;
        if (a.needs_attention || a.login.sign_again) && i != active {
            row.options = vec!["Sign in again".into(), format!("accounts.repair.{i}")];
        } else if offline && i != active {
            row.options = vec!["Use saved sign-in".into(), format!("accounts.resume.{i}")];
        }
        rows.push(row);
    }
    rows.push(button("accounts.add".into(), if offline { "Sign in to mdmail" } else { "Add another account" }.into(),
        String::new(), if offline { "Sign in" } else { "Add account" }));
    rows
}

#[test]
fn account_settings_offer_actions_for_every_switcher_entry() {
    let fixture: Value = serde_json::from_str(include_str!("../../../docs/mockups/fixtures/settings-accounts.json")).unwrap();
    let accounts: Vec<_> = fixture["accounts"].as_array().unwrap().iter().map(|v| {
        Account::from_saved(crate::oauth::SavedLogin {
            id: crate::oauth::LoginId::from_entry(v), needs_attention: !crate::restore::can_restore(v),
        })
    }).collect();
    let rows = account_rows(&accounts, 0, false);
    for (i, a) in accounts.iter().enumerate() {
        let row = rows.iter().find(|row| row.key == format!("accounts.remove.{i}")).unwrap();
        assert_eq!(row.label, a.name);
        assert_eq!(row.text, if i == 0 { "Sign out" } else { "Remove" });
    }
    assert!(rows.iter().any(|r| r.label == "mail" && r.desc.contains("Needs attention")));
    assert!(rows.iter().any(|r| r.key == "accounts.remove.4" && r.options == ["Sign in again", "accounts.repair.4"]));
}

#[test]
fn only_inactive_account_cards_offer_repair_or_resume() {
    let fixture: Value = serde_json::from_str(include_str!("../../../docs/mockups/fixtures/settings-accounts.json")).unwrap();
    let accounts: Vec<_> = [("active", false, false), ("healthy", false, false),
        ("attention", true, false), ("sign-again", false, true)].into_iter().map(|(name, needs_attention, sign_again)| {
        let mut entry = fixture["accounts"][0].clone();
        entry["user"] = json!(format!("{name}@example.com"));
        entry["signAgain"] = json!(sign_again);
        Account::from_saved(crate::oauth::SavedLogin { id: crate::oauth::LoginId::from_entry(&entry), needs_attention })
    }).collect();
    for offline in [false, true] {
        let rows = account_rows(&accounts, 0, offline);
        let actions = |i| rows.iter().find(|r| r.key == format!("accounts.remove.{i}")).unwrap().options.as_slice();
        assert!(actions(0).is_empty(), "active card (offline={offline})");
        if offline {
            assert_eq!(actions(1), ["Use saved sign-in", "accounts.resume.1"]);
        } else {
            assert!(actions(1).is_empty(), "healthy inactive online card");
        }
        assert_eq!(actions(2), ["Sign in again", "accounts.repair.2"]);
        assert_eq!(actions(3), ["Sign in again", "accounts.repair.3"]);
    }
}

/// The confirmed delete of a saved assistant note: this, then the note's text.
const MEMORY_NOTE: &str = "memory.note:";

/// A name short enough for a question's title.
fn short_name(text: &str) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    if line.chars().count() <= 48 && !text.trim().contains('\n') { return line.into(); }
    format!("{}\u{2026}", line.chars().take(47).collect::<String>().trim_end())
}

fn removed_draft_rows() -> Vec<crate::ui_types::SettingRow> {
    use crate::ui_types::SettingRow;
    let Ok((drafts, targets)) = crate::recovery::removed() else { return vec![]; };
    if drafts.is_empty() { return vec![]; }
    let mut rows = vec![SettingRow { kind: "section".into(), label: "Recover drafts".into(), ..Default::default() }];
    for draft in drafts {
        rows.push(SettingRow { kind: "value".into(),
            label: if draft.subject.is_empty() { "(No subject)".into() } else { draft.subject },
            text: "From a removed account".into(),
            ..Default::default() });
        for target in &targets {
            let method = if target.kind == "oauth" { "Single sign-on" } else { "Password" };
            rows.push(SettingRow { kind: "button".into(), key: format!("recovery.restore:{}:{}", draft.id, target.key),
                label: target.user.clone(), desc: format!("{} · {method}", target.server), text: "Restore here".into(),
                ..Default::default() });
        }
    }
    rows
}

fn managed_rows(accounts: &[Account], active: usize, offline: bool, old_signins: bool) -> Vec<crate::ui_types::SettingRow> {
    let mut rows = account_rows(accounts, active, offline);
    if old_signins {
        rows.push(crate::ui_types::SettingRow { kind: "button".into(), key: "accounts.remove-old".into(),
            label: "Remove old saved sign-ins".into(), desc: "Clear the sign-ins saved before the account storage change.".into(),
            text: "Remove…".into(), ..Default::default() });
    }
    rows
}

impl Shell {
    pub(super) fn remove_old_signins(&mut self, cx: &mut Cx<'_, Msg>) {
        if !self.old_signins || self.account_transition_active() { return; }
        self.signing_out = true;
        self.status = "Removing old saved sign-ins…".as_info();
        cx.request_redraw_all();
        std::thread::spawn(|| {
            let removed = crate::oauth::remove_old_signins();
            post::hop(move |sh, cx| {
                sh.signing_out = false;
                if removed {
                    sh.old_signins = false;
                    sh.refresh_account_rows();
                }
                sh.status = if removed { "Old saved sign-ins removed.".into() } else { "Could not remove all old saved sign-ins. Try again.".as_error() };
                cx.request_redraw_all();
            });
        });
    }

    pub(super) fn manage_accounts(&mut self, cx: &mut Cx<'_, Msg>) {
        let repair = self.signin.repair_login.take();
        if self.ov.adding {
            self.add_account_back(cx);
        } else if repair.is_some() {
            self.signin = SignIn::default();
            self.signin.manage_accounts = !self.accounts.is_empty() || self.old_signins;
        }
        let target = repair.and_then(|key| self.accounts.iter().position(|a| a.login.key == key));
        self.open_settings(cx);
        if let Some(page) = self.settings_page.as_mut() {
            page.find.field_mut().set_text("");
            page.search("");
            page.open_id(crate::settings::page::ACCOUNT);
            if let Some(i) = target { page.reveal_form_control(format!("accounts.remove.{i}")); }
        }
        self.settings_server_load();
    }

    pub(super) fn refresh_account_rows(&mut self) {
        if let Some(page) = self.settings_page.as_mut() {
            page.managed_accounts = managed_rows(&self.accounts, self.active, page.accounts_only, self.old_signins);
            page.load();
            let generation = app::attempt_generation();
            std::thread::spawn(move || {
                let drafts = removed_draft_rows();
                if drafts.is_empty() { return; }
                post::hop(move |sh, cx| {
                    if !app::is_attempt(generation) { return; }
                    if let Some(page) = sh.settings_page.as_mut() {
                        page.managed_accounts = managed_rows(&sh.accounts, sh.active, page.accounts_only, sh.old_signins);
                        page.managed_accounts.extend(drafts);
                        page.load();
                        cx.request_redraw_all();
                    }
                });
            });
        }
    }

    /// The rail's Settings: a fresh page (it reads the settings as they are now).
    pub(super) fn open_settings(&mut self, cx: &mut Cx<'_, Msg>) {
        self.open_settings_at(cx, None);
    }

    pub(super) fn open_settings_at(&mut self, cx: &mut Cx<'_, Msg>, tab: Option<&str>) {
        // the panel's chat survives the visit: a send re-reads the settings anyway (`ai_send`)
        if let Session::Live { client, .. } = &self.session {
            if let Some(id) = &client.login {
                let login = id.key.clone();
                let client = client.clone();
                let generation = app::attempt_generation();
                std::thread::spawn(move || {
                    let saved = crate::oauth::saved_logins();
                    post::hop(move |sh, cx| {
                        if !app::is_attempt(generation) || !sh.is_live(&client) || sh.account_transition_active() { return; }
                        let active = sh.accounts.get(sh.active).cloned();
                        sh.accounts = saved.into_iter().map(Account::from_saved).map(|mut a| {
                            a.needs_attention |= crate::unified::login_rejected(&a.login.key);
                            if let Some(previous) = sh.accounts.iter().find(|row| row.login.key == a.login.key) { a.unread = previous.unread; }
                            a
                        }).collect();
                        sh.active = sh.accounts.iter().position(|a| a.login.key == login).unwrap_or_else(|| {
                            if let Some(active) = active { sh.accounts.insert(0, active); 0 } else { usize::MAX }
                        });
                        sh.refresh_account_rows();
                        cx.request_redraw_all();
                    });
                });
            }
        }
        let (store, account) = match &self.session {
            Session::Live { client, .. } => (!crate::automation::enabled(), settings::Account::from_client(Some(client))),
            Session::Demo { account } => (false, settings::Account {
                email: demo::accounts().get(*account).map(|a| a.email.clone()).unwrap_or_default(),
                server: "Demo".into(),
                auth: "None".into(),
                username: demo::accounts().get(*account).map(|a| a.email.clone()).unwrap_or_default(),
                kind: "Demo".into(),
            }),
            _ => (false, settings::Account::from_client(None)),
        };
        // what was typed on the page open before is kept
        let notice = self.leave_settings_notice();
        let login = self.rec_account();
        let login = (!login.is_empty()).then_some(login);
        let page = match self.settings_page.take() {
            // the same page as before, read again, with the drafts typed there for this account
            Some(mut old) => {
                let mut p = Page::new(store, account);
                p.login = login.clone();
                p.open_id(old.tab_id());
                p.adopt_unsaved(old.take_unsaved());
                p
            }
            None => Page::new(store, account),
        };
        let mut page = page;
        page.login = login;
        page.inbox_sync_supported = matches!(&self.session, Session::Live { client, .. } if crate::settings_sync::supported(client));
        if let Some(tab) = tab { page.open_id(tab); }
        page.accounts_only = matches!(self.session, Session::SignIn(_));
        if page.accounts_only {
            page.tabs.retain(|tab| tab.id == crate::settings::page::ACCOUNT);
            page.search("");
            page.open_id(crate::settings::page::ACCOUNT);
        }
        page.managed_accounts = managed_rows(&self.accounts, self.active, page.accounts_only, self.old_signins);
        page.load();
        if let Session::Live { client, .. } = &self.session {
            // the pages are this account's: another one's out-of-office data and identities go
            crate::server_settings::set_account(&self.srv, &client.state_key());
            crate::server_settings::claim_client(&self.srv, client);
            page.srv = Some(self.srv.clone());
            // the pages this account's session offers (L11): the rest leave the list
            if !page.accounts_only {
                page.set_caps(Some(sp::Caps::from_session(&client.session_snapshot(), &client.account, client.tokens().is_some())));
            }
            page.load();
        } else if demo::mockups() {
            // the mockups' addresses (Account > Your addresses) and the demo's folders, calendars and
            // address books, read from no server; the other server parts say they need one
            let srv = crate::server_settings::demo_identities();
            if let Session::Demo { account } = &self.session {
                let mut k = srv.lock().unwrap_or_else(|e| e.into_inner());
                k.account = mail::folder_scope();
                k.mailboxes = mail::mailboxes();
                k.rules = crate::rule_settings::demo_rules();
                k.script_text = crate::sieve::generate(&k.rules, "");
                k.filters_loaded = true;
                k.quota = demo::mail_quota_objects(*account);
                let calendars: Vec<_> = crate::ui::demo_cal::data(*account, crate::ui::demo_cal::mock_today()).map(|d| d.cals.into_iter().map(|mut c| {
                    if let Some(col) = c["_color"].as_str().map(String::from) { c["color"] = json!(col); }
                    c
                }).collect()).unwrap_or_default();
                k.calendars = crate::server_settings::sorted_calendars(&calendars);
                if let Some((books, cards)) = super::contacts_view::demo_contacts(*account) {
                    k.books = books;
                    k.contact_categories = Some(Ok(crate::contacts::categories::Snapshot::from_cards(cards)));
                }
            }
            page.srv = Some(srv);
            page.server_ready = true;
            page.load();
        }
        self.settings_page = Some(page);
        self.refresh_account_rows();
        self.settings_server_tab = String::new();
        self.set_view(cx, RailItem::Settings);
        self.status = notice.unwrap_or_default();
        self.focus.focus(Fid::Settings);
        // the page is read from the server again before any change to it is taken
        self.settings_server_load();
    }

    /// Leaving Settings with unsaved edits (a multi-line draft, the AI form) asks Save / Discard /
    /// Cancel first; `then` goes on after the answer. `anywhere`: asked from any view (the
    /// user's quit). True when nothing is unsaved and the caller may go on.
    pub(super) fn settings_may_leave(&mut self, then: SettingsLeave, anywhere: bool) -> bool {
        self.settings_drop_foreign_drafts();
        if !anywhere && self.view != RailItem::Settings { return true; }
        // a field typed into and not left yet (an AI connection's name) is part of the form
        self.settings_commit_typing();
        // a changed password change, two-step form, encryption choice, New app password or New
        // API key is never saved on the way out: Discard / Keep editing first, one form at a
        // time (its Discard comes back here); the question's Save never creates a secret
        if let Some(form) = self.settings_page.as_ref().and_then(Page::discard_only_unsaved) {
            if self.fm.ask.is_some() {
                self.status = "Answer the open question first; your Settings changes are not saved yet.".as_warning();
            } else {
                self.ask_settings_discard(form, "", Some((then, anywhere)));
            }
            return false;
        }
        // every draft is asked about on leaving Settings, the inline ones too (a new folder,
        // calendar or address book); moving between Settings pages never asks
        if !self.settings_page.as_ref().is_some_and(Page::has_unsaved) { return true; }
        self.ask_to_save_settings(then);
        false
    }

    fn ask_to_save_settings(&mut self, then: SettingsLeave) {
        if self.fm.ask.is_some() {
            // another question is open: say so rather than refuse without a word
            self.status = "Answer the open question first; your Settings changes are not saved yet.".as_warning();
            return;
        }
        self.menu = None;
        self.ask_open(super::folder_menu::Ask::SaveEditor(super::folder_menu::EditorKind::Settings));
        self.fm.settings_leave = Some((then, self.settings_page.as_ref().and_then(|p| p.login.clone())));
    }

    pub(super) fn ask_replace_settings_editor(&mut self, editor: sp::InlineEditorTarget) {
        let Some(page) = self.settings_page.as_ref().filter(|p| p.tab_id() == editor.page()) else { return; };
        self.ask_to_save_settings(SettingsLeave::Inline { editor, login: page.login.clone() });
    }

    fn inline_destination_current(&self, then: &SettingsLeave) -> bool {
        let SettingsLeave::Inline { editor, login } = then else { return true; };
        self.view == RailItem::Settings && self.settings_page.as_ref().is_some_and(|p| p.login == *login && p.tab_id() == editor.page())
    }

    /// The user's quit (the window's close, the tray's Quit): with unsaved Settings edits the
    /// window is shown and asks first. Quits from outside (Hub's installer, an update) never ask.
    pub(super) fn quit_asking(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.settings_ready_to_end(cx, SettingsLeave::Quit) { self.quit(cx); }
    }

    /// Whether mdmail may end now for `then` (the user's quit, a restart to update, or an
    /// installed update about to quit): Settings writes still on their way are waited for first
    /// (`AfterSave::Recheck`, which comes back here when they end), then unsaved edits are asked
    /// about with the window shown. True when nothing is left and the caller may go on.
    pub(super) fn settings_ready_to_end(&mut self, cx: &mut Cx<'_, Msg>, then: SettingsLeave) -> bool {
        if self.fm.settings_writes > 0 {
            // only a failure from now on keeps mdmail open: an older one was already said
            self.fm.settings_write_failed = false;
            self.fm.settings_after = Some(super::folder_menu::AfterSave::Recheck(then));
            self.status = "Waiting for Settings to finish saving\u{2026}".as_info();
            cx.request_redraw_all();
            return false;
        }
        if self.settings_quit_asks() {
            self.show_main(cx);
            self.settings_may_leave(then, true);
            cx.request_redraw_all();
            return false;
        }
        true
    }

    /// Whether the user's quit asks first: Settings holds unsaved edits, the field still being
    /// typed in included.
    pub(super) fn settings_quit_asks(&mut self) -> bool {
        self.settings_drop_foreign_drafts();
        self.settings_commit_typing();
        self.settings_page.as_ref().is_some_and(|p| p.has_unsaved() || p.discard_only_unsaved().is_some())
    }

    /// A press that would drop typing in a form asks first (`true` when it asked): Cancel or
    /// Escape on a changed password change, two-step form or encryption choice (or a new setup,
    /// another key picked) asks Discard / Keep editing, never Save; Use template (its button
    /// or Ctrl+S) over a message with edits not saved asks Replace / Cancel, the picker kept
    /// open until the answer; Cancel on a changed address, template, masked address, app
    /// password or API key, or opening another one, asks Save / Discard / Cancel, as
    /// everywhere. The press goes on after the answer.
    pub(super) fn ask_settings_form(&mut self, key: &str) -> bool {
        if let Some(form) = self.settings_page.as_ref().and_then(|p| p.form_discard_only(key)) {
            self.ask_settings_discard(form, key, None);
            return true;
        }
        if key == "server.vacation.useTemplate" && self.settings_page.as_ref().is_some_and(Page::vacation_message_changed) {
            let (account, epoch) = { let cache = self.settings_cache(); let k = cache.lock().unwrap_or_else(|e| e.into_inner()); (k.vac_account.clone(), k.vac_epoch) };
            if let Some(p) = self.settings_page.as_mut() { p.vacation_keep_picker(); }
            self.menu = None;
            self.ask_open(super::folder_menu::Ask::VacationReplace { account, epoch });
            return true;
        }
        if let Some(target) = self.settings_page.as_ref().and_then(|p| p.form_replacing(key)) {
            self.ask_replace_settings_editor(target);
            return true;
        }
        false
    }

    /// The server pages' cache the Settings page shows (the demo's own, else the session's).
    pub(super) fn settings_cache(&self) -> crate::server_settings::Shared {
        self.settings_page.as_ref().and_then(|p| p.srv.clone()).unwrap_or_else(|| self.srv.clone())
    }

    /// Closing or replacing a changed form no generic Save may commit (the password change,
    /// two-step sign-in, turning on encryption at rest) asks Discard / Keep editing, Keep
    /// editing first and focused; its Discard goes on with the press `key`, or with `leave`.
    pub(super) fn ask_settings_discard(&mut self, form: &'static str, key: &str, leave: Option<(SettingsLeave, bool)>) {
        let epoch = self.settings_cache().lock().unwrap_or_else(|e| e.into_inner()).sec.epoch;
        self.menu = None;
        self.ask_open(super::folder_menu::Ask::SettingsDiscard { key: key.into(), form, leave, epoch });
    }

    /// [`answer_settings_discard`](Self::answer_settings_discard) without the window: Discard
    /// (`discard`) clears and closes the form and answers what goes on (the press asked about,
    /// or the leave); Keep editing puts the keyboard back in the form (a quit stays).
    pub(super) fn settings_discard_answered(&mut self, key: &str, form: &'static str, leave: Option<(SettingsLeave, bool)>, epoch: u64, discard: bool) -> DiscardNext {
        let cache = self.settings_cache();
        let same = cache.lock().unwrap_or_else(|e| e.into_inner()).sec.epoch == epoch;
        // no press and no leave: an account change asked (it waits in the dock's pending change)
        let account = key.is_empty() && leave.is_none();
        if !discard || !same {
            if leave.as_ref().is_some_and(|(then, _)| then.ends_app()) { self.settings_quit_stays(); }
            if account { self.settings_discard_drop_account(); }
            if !same {
                self.status = "The account changed: nothing was discarded.".as_warning();
            } else if self.view == RailItem::Settings {
                self.focus.focus(Fid::Settings);
                let (_, _, field) = crate::server_settings::discard_only_words(&cache, form);
                if let Some(p) = self.settings_page.as_mut() { p.refocus_form(field); }
            }
            return DiscardNext::Nothing;
        }
        crate::server_settings::discard_only_form(&cache, form);
        if let Some(p) = self.settings_page.as_mut() { p.load(); }
        match leave {
            Some((then, anywhere)) => DiscardNext::Leave(then, anywhere),
            None if account => DiscardNext::Account,
            None => DiscardNext::Press(key.to_string()),
        }
    }

    /// The discard question's answer: Discard goes on with the press, the leave or the account
    /// change that asked (a leave or an account change asks again about what else is unsaved,
    /// by its own question).
    pub(super) fn answer_settings_discard(&mut self, cx: &mut Cx<'_, Msg>, key: &str, form: &'static str, leave: Option<(SettingsLeave, bool)>, epoch: u64, discard: bool) {
        match self.settings_discard_answered(key, form, leave, epoch, discard) {
            DiscardNext::Press(key) => self.settings_button(cx, &key),
            DiscardNext::Leave(then, anywhere) => {
                let go = if then.ends_app() { self.settings_ready_to_end(cx, then.clone()) } else { self.settings_may_leave(then.clone(), anywhere) };
                if go { self.settings_continue(cx, then); }
            }
            DiscardNext::Account => self.settings_discard_resume_account(cx),
            DiscardNext::Nothing => {}
        }
        cx.request_redraw_all();
    }

    /// Out of office's Use template answered Replace: the template fills the message, if the
    /// reply is still the one asked about (`account`, `epoch`). True when it did.
    pub(super) fn vacation_replace_confirmed(&mut self, account: &str, epoch: u64) -> bool {
        let cache = self.settings_cache();
        let same = {
            let k = cache.lock().unwrap_or_else(|e| e.into_inner());
            k.vac_account == account && k.vac_epoch == epoch && crate::server_settings::vac_current(&k)
        };
        if !same || self.view != RailItem::Settings {
            self.status = "The out-of-office reply was read again. Choose the template again.".as_warning();
            return false;
        }
        if let Some(p) = self.settings_page.as_mut() { p.vacation_template_replaced(); }
        let _ = crate::server_settings::button("server.vacation.useTemplate", &cache);
        if let Some(p) = self.settings_page.as_mut() { p.local_press_done("server.vacation.useTemplate"); }
        true
    }

    /// The text field being typed in is committed as leaving it would (an AI field goes into
    /// the AI form, a server row into its cache or to the server), so the unsaved check sees it.
    /// Only on the page of the account shown.
    pub(super) fn settings_commit_typing(&mut self) {
        let login = self.rec_account();
        let login = (!login.is_empty()).then_some(login);
        let Some(p) = self.settings_page.as_mut().filter(|p| p.login == login) else { return };
        let mut acts = p.take_deferred();
        acts.push(p.flush());
        acts.extend(p.take_deferred());
        if let Some(notice) = self.settings_plain_acts(acts) { self.status = notice; }
    }

    /// Drafts typed for an account that is no longer the one shown go, never applied to it.
    pub(super) fn settings_drop_foreign_drafts(&mut self) {
        let login = self.rec_account();
        let login = (!login.is_empty()).then_some(login);
        if self.settings_page.as_ref().is_some_and(|p| p.login != login && p.has_unsaved()) {
            self.drop_settings_drafts();
        }
    }

    /// The unsaved question was cancelled (leaving, closing or replacing an editor, an account
    /// change): keep editing, with the keyboard back in the draft (the press that asked, on the
    /// rail, a button or the account switcher, moved it away).
    pub(super) fn settings_keep_editing(&mut self) {
        if self.view != RailItem::Settings { return; }
        self.focus.focus(Fid::Settings);
        if let Some(p) = self.settings_page.as_mut() { p.keep_editing(); }
    }

    /// The answer to leaving Settings with unsaved edits. Save keeps the user in Settings when
    /// something could not be saved; its text stays.
    pub(super) fn answer_settings_leave(&mut self, cx: &mut Cx<'_, Msg>, choice: crate::ui::confirm::SaveChoice) {
        use crate::ui::confirm::SaveChoice;
        let Some((then, login)) = self.fm.settings_leave.take() else { return };
        // asked for another account's page: nothing of it is applied here
        if self.settings_page.as_ref().is_none_or(|p| p.login != login) || !self.inline_destination_current(&then) { return; }
        match choice {
            SaveChoice::Cancel => {
                if then == SettingsLeave::Quit { self.settings_quit_stays(); }
                self.settings_keep_editing();
            }
            SaveChoice::Discard => {
                if let Some(p) = self.settings_page.as_mut() {
                    if let SettingsLeave::Inline { editor, .. } = &then { p.discard_editor(editor); }
                    else { p.discard_unsaved(); }
                }
                self.settings_continue(cx, then);
            }
            SaveChoice::Save => match if let SettingsLeave::Inline { editor, .. } = &then {
                self.settings_commit_typing();
                self.fm.settings_write_failed = false;
                self.fm.settings_tpl_session = template_target(editor)
                    .then(|| self.settings_cache().lock().unwrap_or_else(|e| e.into_inner()).tpl_session);
                let act = self.settings_page.as_mut().map_or(Act::None, |p| p.save_editor(editor));
                self.settings_act(cx, act);
                self.settings_inline_verdict(editor)
            } else { self.settings_save_unsaved(cx) } {
                Some(true) => self.settings_continue(cx, then),
                Some(false) => if then == SettingsLeave::Quit { self.settings_quit_stays(); },
                // writes are on their way: it goes on when they are done
                None => self.fm.settings_after = Some(super::folder_menu::AfterSave::Leave(then)),
            },
        }
        cx.request_redraw_all();
    }

    fn settings_quit_stays(&mut self) {
        #[cfg(unix)]
        crate::updater::cancel_restart();
    }

    /// Saves the drafts and the AI form. Some(true): saved; Some(false): something stays
    /// unsaved, with its text (a warning says so); None: server writes are still running
    /// (`settings_write_done` goes on when they end).
    pub(super) fn settings_save_unsaved(&mut self, cx: &mut Cx<'_, Msg>) -> Option<bool> {
        self.settings_drop_foreign_drafts();
        if self.settings_page.is_none() { return Some(true); }
        self.settings_commit_typing();
        self.fm.settings_write_failed = false;
        if let Some(p) = self.settings_page.as_mut() { p.begin_save(); }
        // each draft's act is handled at once: a script's save reads its own editor
        while let Some(a) = self.settings_page.as_mut().and_then(|p| p.save_next_draft()) {
            self.settings_act(cx, a);
        }
        if let Some(p) = self.settings_page.as_mut() { p.end_save(); }
        // a read started for a draft's page landed (or will) while another page was shown:
        // the page shown now is read again, and a later visit to that page reads it too
        self.settings_server_tab.clear();
        self.settings_server_load();
        if self.settings_page.as_ref().is_some_and(|p| p.ai_dirty()) {
            let back = self.settings_page.as_ref().map(|p| p.tab_id().to_string()).unwrap_or_default();
            if let Some(p) = self.settings_page.as_mut() { p.open_id(crate::settings::page::AI); }
            self.assistant_settings_button(cx, ai_setup::SAVE);
            if !self.settings_page.as_ref().is_some_and(|p| p.ai_dirty()) {
                if let Some(p) = self.settings_page.as_mut() { p.open_id(&back); }
            }
        }
        self.settings_saved_state(cx, true)
    }

    /// Whether the Save went through. `show`: a failure brings Settings back (not after a wait,
    /// when the user may have moved on).
    fn settings_saved_state(&mut self, cx: &mut Cx<'_, Msg>, show: bool) -> Option<bool> {
        let verdict = self.settings_verdict();
        if verdict == Some(false) && show && self.view != RailItem::Settings { self.set_view(cx, RailItem::Settings); }
        verdict
    }

    /// [`settings_saved_state`](Self::settings_saved_state) without the window: Some(true)
    /// saved, Some(false) something stays unsaved or failed (the status says so), None writes
    /// are still running.
    pub(super) fn settings_verdict(&mut self) -> Option<bool> {
        let kept = self.settings_page.as_ref().is_some_and(|p| p.has_unsaved());
        self.settings_write_verdict(kept)
    }

    fn settings_inline_verdict(&mut self, editor: &sp::InlineEditorTarget) -> Option<bool> {
        let kept = self.settings_page.as_ref().is_some_and(|p| p.editor_dirty(editor));
        self.settings_write_verdict(kept)
    }

    fn settings_write_verdict(&mut self, kept: bool) -> Option<bool> {
        if self.fm.settings_write_failed || kept {
            // the server's own refusal ("Not saved: …") says more than a summary: it stays
            let refused = self.fm.settings_write_failed && self.status.kind() == super::status::StatusKind::Error;
            if !refused {
                self.status = if kept { "Some settings could not be saved. Your text is still there." }
                    else { "Some settings could not be saved on the server. Check them in Settings." }.as_warning();
            }
            return Some(false);
        }
        if self.fm.settings_writes > 0 { return None; }
        Some(true)
    }

    /// A Settings write started on a worker (a server row, a script, trusted senders).
    pub(super) fn settings_write_started(&mut self) { self.fm.settings_writes += 1; }

    /// A Settings write ended: when the last one ends, a leave or account change waiting on a
    /// Save goes on (or stays, when something failed).
    pub(super) fn settings_write_done(&mut self, cx: &mut Cx<'_, Msg>, ok: bool) {
        let Some((after, saved)) = self.settings_write_ended(ok) else { return };
        match after {
            super::folder_menu::AfterSave::Leave(then) => {
                if saved { self.settings_continue(cx, then); }
                else if then == SettingsLeave::Quit { self.settings_quit_stays(); }
            }
            super::folder_menu::AfterSave::Account => self.editor_save_done(cx, super::folder_menu::EditorKind::Settings, saved),
            // the writes a quit or restart waited for ended: refused, mdmail stays (the reason is
            // on the status line); otherwise checked again, and on when nothing is left
            super::folder_menu::AfterSave::Recheck(then) => {
                if !saved { if then == SettingsLeave::Quit { self.settings_quit_stays(); } }
                else if self.settings_ready_to_end(cx, then.clone()) {
                    self.status.clear();
                    self.settings_continue(cx, then);
                }
            }
        }
        cx.request_redraw_all();
    }

    /// The bookkeeping of [`settings_write_done`](Self::settings_write_done): when the last write
    /// ended and a leave or account change waits on it, what waited and whether all was saved.
    pub(super) fn settings_write_ended(&mut self, ok: bool) -> Option<(super::folder_menu::AfterSave, bool)> {
        self.fm.settings_writes = self.fm.settings_writes.saturating_sub(1);
        if !ok { self.fm.settings_write_failed = true; }
        if self.fm.settings_writes > 0 { return None; }
        let after = self.fm.settings_after.take()?;
        // a quit or a restart waits wherever the window is: mdmail ends from any view
        if matches!(after, super::folder_menu::AfterSave::Recheck(_)) {
            let saved = !self.fm.settings_write_failed;
            return Some((after, saved));
        }
        // a leave goes on only from Settings: elsewhere, the user has moved on
        if let super::folder_menu::AfterSave::Leave(then) = &after {
            if self.view != RailItem::Settings {
                if *then == SettingsLeave::Quit { self.settings_quit_stays(); }
                return None;
            }
            // typing the template editor took while its Save was on its way is never closed,
            // replaced or quit over: the check that keeps the editor open after its save
            // (`settle_template_save`, which ran just before) keeps it here too
            if self.settings_template_held(then) {
                self.status = "Your template has changes typed while it was saved. They are kept.".as_warning();
                return Some((after, false));
            }
            if let SettingsLeave::Inline { editor, .. } = then {
                if !self.inline_destination_current(then) { return None; }
                let editor = editor.clone();
                return Some((after, self.settings_inline_verdict(&editor) == Some(true)));
            }
        }
        Some((after, self.settings_verdict() == Some(true)))
    }

    /// Whether the leave `then` waiting on a Save must not go on over the template editor: it
    /// holds typing its form has not taken (a field being typed in, the body's own editor), or
    /// the close asked about was another template editor's (`settings_tpl_session`), not the
    /// one open now. A leave about another page's editor is not held.
    pub(super) fn settings_template_held(&mut self, then: &SettingsLeave) -> bool {
        let session = self.fm.settings_tpl_session.take();
        let template = match then {
            SettingsLeave::Inline { editor, .. } => template_target(editor),
            _ => true,
        };
        if !template { return false; }
        if self.settings_page.as_ref().is_some_and(Page::template_editor_busy) { return true; }
        let k = self.settings_cache();
        let k = k.lock().unwrap_or_else(|e| e.into_inner());
        session.is_some_and(|s| s != k.tpl_session && (k.tpl_open || !k.tpl_edit.is_empty()))
    }

    fn settings_continue(&mut self, cx: &mut Cx<'_, Msg>, then: SettingsLeave) {
        match then {
            SettingsLeave::Rail(i) => self.activate(cx, Target::Rail(i)),
            SettingsLeave::Close => { self.leave_settings(); if self.switch_view(RailItem::Mail) { cx.request_redraw_all(); } }
            SettingsLeave::Quit => self.quit(cx),
            SettingsLeave::Update => self.restart_to_update(cx),
            SettingsLeave::Inline { ref editor, .. } if self.inline_destination_current(&then) => {
                use sp::InlineEditorTarget;
                match editor {
                    InlineEditorTarget::Contact(key) | InlineEditorTarget::Folder(key)
                    | InlineEditorTarget::ReplaceForm { then: key, .. } => self.settings_button(cx, key),
                    InlineEditorTarget::Calendar(kind, id) => {
                        if let Some(page) = self.settings_page.as_mut() {
                            let act = page.calendar_open(*kind, id);
                            self.settings_act(cx, act);
                        }
                    }
                    // the question was about closing: its Save or Discard closed the editor
                    InlineEditorTarget::CloseCalendar | InlineEditorTarget::CloseFolder | InlineEditorTarget::CloseContact
                    | InlineEditorTarget::CloseLines(_) | InlineEditorTarget::CloseForm { .. } => {}
                }
            }
            SettingsLeave::Inline { .. } => {}
        }
    }

    /// The account is changing or going: Settings' unsaved edits belong to it and go.
    pub(super) fn drop_settings_drafts(&mut self) {
        if let Some(p) = self.settings_page.as_mut() { p.discard_unsaved(); }
        self.fm.settings_leave = None;
        self.fm.settings_after = None;
    }

    /// Leaving the view: what was typed is applied (a server row's text is written too), and
    /// typed passwords, codes and new secrets are forgotten. Unsaved multi-line drafts and a
    /// changed AI form stay in memory for this account (`settings_may_leave` asks first where
    /// the user leaves on purpose).
    pub(super) fn leave_settings(&mut self) {
        if let Some(notice) = self.leave_settings_notice() { self.status = notice; }
    }

    /// Flush the fields before changing views. The destination shows the notice after clearing
    /// its old status and doing its initial setup.
    pub(super) fn leave_settings_notice(&mut self) -> Option<Status> {
        // a leave waiting on Save's writes is the user's no more: they went elsewhere themselves
        if let Some(super::folder_menu::AfterSave::Leave(then)) = self.fm.settings_after.take_if(|after| matches!(after, super::folder_menu::AfterSave::Leave(_))) {
            if then == SettingsLeave::Quit { self.settings_quit_stays(); }
        }
        let p = self.settings_page.as_mut()?;
        let mut acts = p.take_deferred();
        acts.push(p.flush());
        // text a field refused is not saved: said, not dropped silently
        p.drop_refused();
        acts.extend(p.take_deferred());
        if p.ai_dirty() { p.cancel_ai_check(); p.hide_ai_keys(); } else { p.forget_ai_form(); }
        p.forget_typed_secrets();
        let mut notice = self.settings_plain_acts(acts);
        self.srv.lock().unwrap_or_else(|e| e.into_inner()).sec.forget_secrets();
        // the admin key may have been entered or removed (Settings > Security): the rail's
        // Admin follows it
        let had_admin = self.admin.key;
        self.admin_recheck();
        // the rail's Admin went with the key: say why and where the key goes back
        if had_admin && !self.admin.key && !matches!(self.session, Session::Demo { .. }) {
            notice.get_or_insert_with(|| format!("Admin is hidden: no Stalwart admin key is stored for this server. Add one in {} to bring it back.", crate::settings::admin_key_place()).as_info());
        }
        notice
    }

    /// The acts a flush of typed text gives, handled where no window context is at hand: server
    /// rows are written, a note is returned for the status line.
    fn settings_plain_acts(&mut self, acts: Vec<Act>) -> Option<Status> {
        let mut notice = None;
        for a in acts {
            match a {
                Act::Server(key, value) => self.settings_server_edit(&key, value),
                Act::Say(t) => notice = Some(if t == sp::SERVER_WAIT { t.as_info() } else { t.as_warning() }),
                Act::Applied(key) if key.starts_with("tag.rename:") => {
                    let rows = mail::sidebar_folder_rows();
                    let tags = mail::tag_rows();
                    self.tree.set_favourites(mail::favourite_ids());
                    self.tree.sync(&rows, &tags, |f| f.id.starts_with("__") || !mail::mailbox_role(&f.id).is_empty());
                }
                _ => {}
            }
        }
        notice
    }

    /// A server row's change: written by `server_settings::edit` on the job worker, or kept in
    /// the page's cache until a button sends it.
    fn settings_server_edit(&mut self, key: &str, value: Value) {
        if self.demo && (key.starts_with("server.rule.") || key == "server.vacation.template") {
            if let Some(p) = &mut self.settings_page {
                if let Some(cache) = &p.srv { crate::server_settings::edit(key, &value, cache); }
                p.load();
            }
            return;
        }
        if key == "server.sieve.text" {
            let Some((save, before)) = self.settings_page.as_ref().and_then(|p| p.lines.as_ref()).and_then(|l| Some((l.saving.clone()?, l.script_before.clone()?))) else { return };
            let text = value.as_str().unwrap_or_default().to_string();
            let saved = text.clone();
            self.settings_server_job(Box::new(move |c, _| {
                crate::server_settings::save_raw_script(c, &text, &before)
            }), Some((saved, save)), None);
            return;
        }
        let edit = crate::server_settings::edit(key, &value, &self.srv);
        if key == "server.vacation.isEnabled" && crate::server_settings::unsaved_forms(&self.srv)
            .iter().any(|form| form.save == "server.vacation.saveAndSwitch") {
            if let Some(page) = self.settings_page.as_mut() {
                page.load();
                page.vacation_reveal_unsaved();
                return;
            }
        }
        match edit {
            Some(job) => self.settings_server_job(Box::new(move |c, _| job(c)), None, None),
            // kept in the page until a button sends it (a new rule's fields, a typed password)
            None => if let Some(p) = self.settings_page.as_mut() { p.load(); },
        }
    }

    /// The Filters page is read from the server again (a change made by another client or the
    /// server's own admin shows without reopening Settings). Not while a filter is being edited.
    pub(super) fn settings_filters_refresh(&mut self) {
        if self.view != RailItem::Settings { return; }
        let Session::Live { client, .. } = &self.session else { return };
        let Some(page) = self.settings_page.as_mut().filter(|p| p.tab_id() == crate::settings::page::FILTERS && p.server_ready) else { return };
        // not under typed text, an open editor, or more often than once a minute
        if page.busy_typing() || page.refreshed.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) { return; }
        let Some(srv) = page.srv.clone() else { return };
        if srv.lock().unwrap_or_else(|e| e.into_inner()).rule_editor.is_some() { return; }
        page.refreshed = Some(std::time::Instant::now());
        let (c, parts) = (client.clone(), sp::server_parts(crate::settings::page::FILTERS));
        server_queue(Box::new(move || {
            let was = srv.lock().unwrap_or_else(|e| e.into_inner()).filters_loaded;
            let ok = load_parts(&parts, &c, &srv);
            if !ok {
                // a failed background read leaves a working page as it was
                let mut k = srv.lock().unwrap_or_else(|e| e.into_inner());
                k.filters_loaded = was;
                k.error.clear();
                return;
            }
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                if let Some(p) = sh.settings_page.as_mut().filter(|p| p.tab_id() == crate::settings::page::FILTERS && !p.busy_typing()) { p.load(); }
                cx.request_redraw_all();
            });
        }));
    }

    /// A server-backed page shown for the first time since it opened: its data is read on a
    /// worker, and the page is built again when it lands (for the same page only).
    pub(super) fn settings_server_load(&mut self) {
        let Some(tab) = self.settings_page.as_ref().map(|p| p.tab_id().to_string()) else { return };
        if tab == self.settings_server_tab { return; }
        self.settings_server_tab = tab.clone();
        if tab == crate::settings::page::DESKTOP && self.settings_page.as_ref().is_some_and(|p| p.store) && !self.background {
            std::thread::spawn(|| {
                crate::protocol_links::refresh_calendar_status();
                post::hop(|sh, cx| {
                    if let Some(p) = sh.settings_page.as_mut().filter(|p| p.tab_id() == crate::settings::page::DESKTOP) { p.load(); }
                    cx.request_redraw_all();
                });
            });
        }
        let Session::Live { client, .. } = &self.session else { return };
        // Privacy: the Trusted Senders address book is read again (at most every ten seconds)
        if tab == crate::settings::page::PRIVACY { crate::trustbook::refresh(trustbook_done(), client.clone(), false); }
        // a page this session lacks is not read: it shows why instead
        // (Recover is read anyway: a licence added since must bring it back)
        if tab != crate::settings::page::RECOVERY && self.settings_page.as_ref().is_some_and(|p| p.hidden_reason(&tab).is_some()) { return; }
        let parts = sp::server_parts(&tab);
        if parts.is_empty() { return; }
        let (c, srv) = (client.clone(), self.srv.clone());
        if tab == crate::settings::page::SECURITY { self.settings_own_client(false); }
        if let Some(page) = self.settings_page.as_mut() {
            page.server_loading = true;
            page.load();
        }
        // through the write queue: a read never lands after a later write and puts back old data
        server_queue(Box::new(move || {
            // every server part of the page; the first failure is the page's error
            let ok = load_parts(&parts, &c, &srv);
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                if let Some(p) = sh.settings_page.as_mut().filter(|p| p.tab_id() == tab) { p.server_ready = ok; p.server_loading = false; p.load(); }
                cx.request_redraw_all();
            });
        }));
    }

    /// The sign-in client is stored on this device, so its read or save can finish while
    /// JMAP account security is still loading.
    fn settings_own_client(&mut self, save: bool) {
        let Session::Live { client, .. } = &self.session else { return; };
        let (c, srv) = (client.clone(), self.srv.clone());
        let job = if save {
            crate::security::save_own_client_job(&mut srv.lock().unwrap_or_else(|e| e.into_inner()).sec)
        } else {
            crate::security::read_own_client(&c, &srv)
        };
        if let Some(p) = self.settings_page.as_mut() { p.load(); }
        let Some(job) = job else {
            if save && srv.lock().unwrap_or_else(|e| e.into_inner()).sec.own_client_ready() {
                self.fm.settings_write_failed = true;
            }
            return;
        };
        if save { self.settings_write_started(); }
        std::thread::spawn(move || {
            let result = job(&c, &srv);
            post::hop(move |sh, cx| {
                let live = sh.is_live(&c);
                if save {
                    if let Err(error) = &result {
                        if live { sh.status = Status::error(format!("Not saved: {error}")); }
                    }
                    sh.settings_write_done(cx, live && result.is_ok());
                }
                if !live || sh.view != RailItem::Settings { return; }
                if let Some(p) = sh.settings_page.as_mut().filter(|p| p.tab_id() == crate::settings::page::SECURITY) {
                    p.load();
                    cx.request_redraw_all();
                }
            });
        });
    }

    /// Runs a server write (`server_settings::edit` or `button`) on a worker, then reads the page
    /// again. The demo has no server: it says so.
    fn settings_server_job(&mut self, job: Box<dyn FnOnce(&jmap::Client, &crate::server_settings::Shared) -> Result<(), String> + Send>, script: Option<(String, Arc<()>)>, filter_drop: Option<Arc<()>>) {
        self.settings_server_job_for(job, script, filter_drop, None, None);
    }

    pub(super) fn settings_folder_job(&mut self, job: crate::security::Job, folder: Arc<()>) {
        self.settings_server_job_for(job, None, None, Some(folder), None);
    }

    fn settings_server_job_for(&mut self, job: crate::security::Job, script: Option<(String, Arc<()>)>, filter_drop: Option<Arc<()>>, folder: Option<Arc<()>>, calendar: Option<Arc<()>>) {
        // what the press that started it set: for this job only, even when it does not run
        let words = self.fm.settings_job_words.take().unwrap_or(crate::server_settings::JobWords::SAVE);
        let deletes = self.fm.settings_job_deletes.take();
        let Session::Live { client, .. } = &self.session else {
            self.status = "Not in the demo: this is saved on the server.".as_warning();
            if let (Some(p), Some((_, save))) = (self.settings_page.as_mut(), script) { p.finish_script_save(&save, None); }
            if let (Some(p), Some(drop)) = (self.settings_page.as_mut(), filter_drop) { p.filter_drop_finished(&drop); }
            if let (Some(p), Some(save)) = (self.settings_page.as_mut(), calendar) {
                p.calendar_save_finished(&save, &Err("Sign in to save changes to your calendars.".into()));
                p.load();
            }
            return;
        };
        let (c, srv) = (client.clone(), self.srv.clone());
        let tab = self.settings_page.as_ref().map(|p| p.tab_id().to_string()).unwrap_or_default();
        self.status = words.running.as_info();
        // one write at a time, in the order made: two filter changes each rebuild the whole Sieve
        // script, so a later one must not reach the server first
        let parts = sp::server_parts(&tab);
        self.settings_write_started();
        let ends = WriteEnds::reporting(|ok| { post::hop(move |sh, cx| sh.settings_write_done(cx, ok)); });
        queue_settings_write(job, c.clone(), srv, parts, ends, move |r| {
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { sh.fm.settings_write_failed = true; }
                if !sh.is_live(&c) {
                    if let (Some(p), Some(drop)) = (sh.settings_page.as_mut(), &filter_drop) {
                        p.filter_drop_finished(drop);
                        cx.request_redraw_all();
                    }
                    if let (Some(p), Some(save)) = (sh.settings_page.as_mut(), calendar.as_ref()) {
                        p.calendar_save_finished(save, &Err("The session changed before the save could be confirmed.".into()));
                    }
                    if let (Some(p), Some((_, save))) = (sh.settings_page.as_mut(), script) {
                        if p.finish_script_save(&save, None) {
                            sh.status = "The session changed before the save could be confirmed.".as_warning();
                            cx.request_redraw_all();
                        }
                    }
                    return;
                }
                let ok = r.is_ok();
                if matches!(tab.as_str(), crate::settings::page::ACCOUNT) && ok { sh.load_sender_identities(); }
                if let (Some(p), Some(save)) = (sh.settings_page.as_mut(), calendar) {
                    p.calendar_save_finished(&save, &r);
                }
                sh.status = match r {
                    Ok(()) if script.is_some() => Status::success("Script saved and active."),
                    // what the press did (a restore requested, more loaded, an address copied)
                    Ok(()) if words.done.is_empty() => String::new().as_info(),
                    Ok(()) => Status::success(words.done),
                    Err(e) if e.starts_with("Not saved:") => Status::error(e),
                    Err(e) => Status::error(format!("{}: {e}", words.failed)),
                };
                // a template saved: its editor closes now that the page was read again, unless
                // it holds typing (`settle_template_save`)
                sh.settings_settle_template();
                if let Some(p) = sh.settings_page.as_mut() {
                    // the save's own editor, matched by its token on whatever page is shown
                    if let Some((text, save)) = script {
                        p.finish_script_save(&save, ok.then_some(text.as_str()));
                    }
                    if let Some(drop) = filter_drop { p.filter_drop_finished(&drop); }
                    // a delete the dialog asked about: an editor of the item deleted goes with it
                    if let Some(key) = deletes.as_deref().filter(|_| ok) { p.forget_deleted(key); }
                    if let Some(token) = folder {
                        if p.folders_view.saving.as_ref().is_some_and(|save| Arc::ptr_eq(save, &token)) {
                            p.folders_view.saving = None;
                            // a delete the dialog asked about ends only an editor of what it deleted
                            match std::mem::take(&mut p.folders_view.deleting) {
                                Some(ids) if ok => p.forget_deleted_folders(&ids),
                                None if ok => { p.close_folders_editor(); }
                                _ => {}
                            }
                        }
                    }
                    if p.tab_id() == tab { p.load(); }
                }
                cx.request_redraw_all();
            });
        });
    }

    /// A Settings job's answer landed after the page was read again: a template whose save went
    /// through closes its editor, unless the editor holds typing its form has not taken (a
    /// field being typed in, the body's own editor open). True when it closed.
    pub(super) fn settings_settle_template(&mut self) -> bool {
        let editing = self.settings_page.as_ref().is_some_and(Page::template_editor_busy);
        crate::server_settings::settle_template_save(&self.srv, editing)
    }

    fn settings_act(&mut self, cx: &mut Cx<'_, Msg>, a: Act) {
        // A text field's last change precedes the button or choice that left it.
        let more = self.settings_page.as_mut().map(|p| p.take_deferred()).unwrap_or_default();
        for pending in more { self.settings_act(cx, pending); }
        let mut local = matches!(a, Act::Redraw);
        match a {
            Act::Server(key, value) => self.settings_server_edit(&key, value),
            Act::None | Act::Unused => {}
            Act::Redraw => {}
            Act::Applied(key) => {
                // the rail's Admin follows the admin key at once
                if key == "admin.key" { self.admin_recheck(); }
                // a stored setting that only this view shows: this view alone is drawn again
                local = key != "admin.key" && !self.settings_applied(cx, &key);
            }
            Act::Close => if self.settings_may_leave(SettingsLeave::Close, false) { self.leave_settings(); if self.switch_view(RailItem::Mail) { cx.request_redraw_all(); } },
            Act::Say(s) => self.status = if s == sp::SERVER_WAIT { s.as_info() } else { s.as_warning() },
            Act::Button(key) => self.settings_button(cx, &key),
            Act::CalendarSave(key, data) => {
                if let Some(token) = self.settings_page.as_ref().and_then(Page::calendar_save_token) {
                    let job = sp::calendar::write(&key, data);
                    self.settings_server_job_for(job, None, None, None, Some(token));
                }
            }
            Act::ReplaceInline(editor) => self.ask_replace_settings_editor(editor),
        }
        self.settings_server_load();
        if local && self.status.is_empty() && self.view == RailItem::Settings && self.settings_page.is_some() && !self.signed_out() {
            let f = self.frame(cx);
            // a toggle or a choice that changed the value of its own row alone: that row
            let changed = self.settings_changed_rows();
            cx.request_redraw(match changed {
                Some(row) => row,
                None => if self.settings_side() { crate::ui::fx::union(f.side, f.content) } else { f.content },
            });
        } else {
            cx.request_redraw_all();
        }
    }

    #[cfg(windows)]
    pub(crate) fn finish_update_install(&mut self, cx: &mut Cx<'_, Msg>, result: Result<(), String>) {
        match result {
            Ok(()) => self.quit_after_update(cx),
            Err(e) => { self.status = e.as_error(); self.refresh_update_settings(cx); }
        }
    }

    /// About's Restart to update, once nothing unsaved is left in Settings: the install starts,
    /// and its end quits (`finish_update_install`).
    fn restart_to_update(&mut self, cx: &mut Cx<'_, Msg>) {
        if let Err(e) = crate::updater::install_now() { self.status = e.as_error(); }
        self.refresh_update_settings(cx);
    }

    /// An installed update is ready and mdmail quits for it. Settings may have changed while it
    /// installed (an edit, a write still on its way): checked again first, as the user's quit
    /// is. The installer waits for mdmail to end (and gives up harmlessly when it does not).
    pub(crate) fn quit_after_update(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.settings_ready_to_end(cx, SettingsLeave::Quit) { self.quit(cx); }
    }

    pub(crate) fn refresh_update_settings(&mut self, cx: &mut Cx<'_, Msg>) {
        #[cfg(windows)]
        {
            let state = crate::updater::state();
            let ready = state.status == crate::updater::Status::Ready;
            let approved = ready && crate::updater::Pending::load().is_some_and(|p| p.approved);
            // a line with an action on screen (Retry, Undo) is not replaced: the notice waits for the next refresh
            let busy = self.status.action().is_some();
            if let Some(notice) = update_ready_notice(&mut self.toasts.update_announced, ready && !approved && !busy, &state.target) {
                self.status = notice;
                cx.request_redraw_all();
            }
        }
        if self.reload_update_page() { cx.request_redraw_all(); }
    }

    /// The updater's state changed: the About & updates page, when it is open, reads its rows again.
    /// Whether it did.
    pub(crate) fn reload_update_page(&mut self) -> bool {
        match self.settings_page.as_mut().filter(|p| p.tab_id() == crate::settings::page::ABOUT) {
            Some(page) => { page.load(); true }
            None => false,
        }
    }

    /// What the window read at start follows a saved change at once.
    /// True when the change reaches beyond the Settings view (the window's colours, shape, lists
    /// or folders); false for a plain stored setting, which no other view draws until it is next
    /// shown.
    pub(super) fn settings_applied(&mut self, cx: &mut Cx<'_, Msg>, key: &str) -> bool {
        // Trash / Junk retention set here: deleting starts only with a yes to the question
        if let Some(role) = crate::retention::role_of_key(key) { self.retention_set_here(cx, role); return true; }
        let mut wide = true;
        match key {
            // the colours and the shape follow at once, in every view (they all draw with `col` and `m`)
            "theme" | "accent" | "accentCustom" | "menuShadow" => {
                self.theme = settings::str_pref("theme", "dark");
                self.system_dark = crate::platform::system_dark();
                self.set_theme(cx);
            }
            "density" | "fontSize" | "mailTextScale" => {
                let prefs = settings::Settings::load();
                self.m.apply_readability(&prefs);
                self.mlist.set_row_scale(self.m.text_scale);
                self.mlist.set_row_h(mail::row_height(&prefs));
            }
            "mailLayout" => {
                // as the automation's `pane`: the reader closes, and opens again beside the list
                self.pane_off = settings::mail_layout_pref() == "focus";
                self.reading = false;
                self.close_reader(cx);
                if !self.pane_off { self.selection_changed(cx); }
            }
            "toolbarPosition" => self.toolbar = ToolbarAt::from_setting(&settings::str_pref("toolbarPosition", "top")),
            "spam.showClean" => self.refresh_banners(),
            // Privacy > Sync with address book: on files the device's list into the book, off copies
            // the book's senders to this computer (the new value is stored already)
            // (with no live session, off says that nothing was copied; the demo has no book)
            crate::trustbook::SETTING_KEY => {
                if !matches!(self.session, Session::Demo { .. }) {
                    let c = match &self.session { Session::Live { client, .. } => Some(client.clone()), _ => None };
                    let on = crate::trustbook::setting_on(&settings::snapshot());
                    crate::trustbook::toggled(on, trustbook_done(), c);
                }
            }
            "enableCalendarTasks" => self.cal_sync(),
            "sidebarAccountHead" => {
                self.show_head = settings::Settings::load().bool("sidebarAccountHead", false);
                self.folders_changed(cx);
            }
            "disableThreading" => {
                self.close_reader(cx);
                self.relist(cx);
            }
            // Message list > Also group similar emails: the rows again from the same messages, and
            // an open group (or a message that now joins one) stacked again (`crate::similar`)
            crate::similar::KEY => {
                self.mlist.rebuild(mail::list_rows());
                self.conv_refresh(cx);
            }
            // Reading > Inbox type: the folder shown is listed again in its new shape
            "mvInboxType" | "mvUnreadSectionSize" => {
                if let Some(id) = self.open.clone().filter(|_| self.searching.is_none()) { self.open_folder(cx, &id); }
            }
            // what the sidebar's rows show, and the badge in the window title and on the taskbar
            "showFolderTotalCount" | "colorfulSidebarIcons" | "nestedTags" | "enableUnifiedMailbox"
            | crate::unified::UNREAD_PREF | crate::unified::STARRED_PREF | crate::shared_mail::ALL_VIEW
            | "folderIcons" | "folderCountModes" | "pinnedFolders" | "notificationMutes" | "emailKeywords" | "hideUnsubscribedFolders" => self.folders_changed(cx),
            // the Email tags section: a tag's name or colour changed (the page saved it)
            k if k.starts_with("tag.") => self.folders_changed(cx),
            "unifiedCrossAccount" => {
                self.folders_changed(cx);
                if mail::showing_unified() { self.reload_list(); }
            }
            "faviconUnreadBadge" | "unreadBadgeAllAccounts" => { cx.set_title(&mail::window_title()); self.update_badge(cx); }
            // Settings > Files: an open Files page follows (its layout, order, icons, hidden files)
            k if k.starts_with("files:") => {
                for page in [self.files.page.as_mut(), self.files.picker.as_mut()].into_iter().flatten() { page.settings_changed(k); }
            }
            // what a list row shows: the rows are built again from the same messages
            k if LIST_KEYS.contains(&k) => {
                self.mlist.rebuild(mail::list_rows());
                self.mlist.set_row_h(mail::row_height(&settings::Settings::load()));
            }
            _ => wide = false,
        }
        wide
    }

    /// After an import or a reset: what the window read at start follows, and the page is read
    /// again (its rows and its list).
    fn settings_reapply(&mut self, cx: &mut Cx<'_, Msg>, before: &settings::Snapshot) {
        self.refresh_assistant_rail(cx);
        // Start with Windows follows the new value (a live session only: never from a test run)
        if self.settings_page.as_ref().is_some_and(|p| p.store) {
            let on = settings::Settings::load().bool("desktop.startAtLogin", false);
            if let Err(e) = crate::desktop::setting_changed("desktop.startAtLogin", on, false) { self.status = e.as_error(); }
        }
        // every setting the change moved takes effect as if it had been picked on its row
        self.settings_applied_changes(cx, before);
        if !mail::list_filter().is_null() && mail::list_collapsed() != mail::collapse_threads(&mail::list_filter()) {
            self.settings_applied(cx, "disableThreading");
        }
        // the same page, read again (open_settings keeps it)
        if self.settings_page.is_some() { self.open_settings(cx); }
    }

    /// Passes each key that differs from `before` through [`Shell::settings_applied`].
    pub(super) fn settings_applied_changes(&mut self, cx: &mut Cx<'_, Msg>, before: &settings::Snapshot) {
        let after = settings::snapshot();
        for key in settings::changed_keys(before, &after) {
            // a retention key asks its question only when set on its row, as with a sync
            if crate::retention::role_of_key(&key).is_some() { continue; }
            self.settings_applied(cx, &key);
        }
    }

    pub(super) fn settings_reset(&mut self, cx: &mut Cx<'_, Msg>) {
        let before = settings::snapshot();
        settings::with_live(|s| s.reset());
        self.settings_reapply(cx, &before);
        self.status = "Every setting is back to its default.".into();
    }

    /// Accessibility > Reset: exactly the settings shown on that page ([`crate::a11y::reset_keys`]).
    pub(super) fn a11y_reset(&mut self, cx: &mut Cx<'_, Msg>) {
        let before = settings::snapshot();
        // Settings::set saves the prefs and returns before the assistant's config
        settings::with_live(|s| s.set("a11y.reset", Value::Null, &mut crate::ai::Config::default()));
        self.settings_applied_changes(cx, &before);
        if let Some(p) = self.settings_page.as_mut() { p.load(); }
        self.status = "Accessibility settings are back to their defaults.".into();
        cx.request_redraw_all();
    }

    /// Backup > Import settings, once confirmed: a mdmail export or Bulwark's own, merged into the
    /// settings and applied at once.
    pub(super) fn settings_import(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(path) = crate::automation::pick_files().and_then(|v| v.into_iter().next()) else { return };
        let read = std::fs::read_to_string(&path).map_err(|e| e.to_string())
            .and_then(|t| serde_json::from_str::<Value>(&t).map_err(|_| "This file is not a settings export.".to_string()));
        let before = settings::snapshot();
        let done = read.and_then(|v| settings::with_live(|s| s.import_backup(&v)));
        self.status = match done {
            Ok(summary) => {
                if summary.applied { self.settings_reapply(cx, &before); }
                if summary.left_out() { Status::warning(summary.message()) } else { Status::success(summary.message()) }
            }
            Err(e) => Status::error(format!("Not imported: {e}")),
        };
    }

    /// Password & sign-in > S/MIME key: the import form's file picker, for the certificate (`cert`)
    /// or the private key. The picked path is shown in the form's row; nothing is read yet.
    pub(super) fn settings_smime_pick(&mut self, cx: &mut Cx<'_, Msg>, cert: bool) {
        let Some(path) = crate::automation::pick_files().and_then(|v| v.into_iter().next()) else { return };
        let path = path.to_string_lossy().into_owned();
        {
            let cache = self.settings_cache();
            let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
            if cert { k.sec.smime_cert = path; } else { k.sec.smime_key = path; }
        }
        if let Some(p) = self.settings_page.as_mut() { p.load(); }
        cx.request_redraw_all();
    }

    /// Password & sign-in > S/MIME key > Import: read the two chosen files (and the optional
    /// passphrase for an encrypted PKCS#8 key) from the form and import them into the system
    /// keystore. The file bytes are never logged or kept after; the Result is the status line.
    pub(super) fn settings_smime_import(&mut self, cx: &mut Cx<'_, Msg>) {
        let cache = self.settings_cache();
        let (cert_path, key_path, pass) = {
            let k = cache.lock().unwrap_or_else(|e| e.into_inner());
            (k.sec.smime_cert.trim().to_owned(), k.sec.smime_key.trim().to_owned(), k.sec.smime_pass.clone())
        };
        if cert_path.is_empty() || key_path.is_empty() {
            self.status = Status::error("Choose the certificate file and the private key file.");
            cx.request_redraw_all();
            return;
        }
        let imported = (|| -> Result<crate::smime::CertInfo, String> {
            let cert = std::fs::read(&cert_path).map_err(|e| format!("Could not read the certificate file: {e}"))?;
            let key = std::fs::read(&key_path).map_err(|e| format!("Could not read the private key file: {e}"))?;
            let pass = if pass.is_empty() { None } else { Some(pass.as_str()) };
            crate::smime::import_pem(&cert, &key, pass)
        })();
        match imported {
            Ok(info) => {
                // the form closes and its fields are cleared
                let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
                k.sec.smime_form = false;
                k.sec.smime_cert.clear(); k.sec.smime_key.clear(); k.sec.smime_pass.clear();
                self.status = Status::success(format!("S/MIME key imported: {} (expires {}).", info.subject, info.not_after));
            }
            Err(e) => self.status = Status::error(e),
        }
        if let Some(p) = self.settings_page.as_mut() { p.load(); }
        cx.request_redraw_all();
    }

    /// A notice from the settings store (the status line).
    pub(crate) fn settings_notice(&mut self, cx: &mut Cx<'_, Msg>, text: &str) {
        self.status = text.into();
        cx.request_redraw_all();
    }

    /// A background write of the settings file failed: say so, and the page offers a retry.
    pub(crate) fn settings_write_failed(&mut self, cx: &mut Cx<'_, Msg>, error: &str) {
        if settings::write_failure().is_none() { return; }
        self.status = Status::error(settings::write_failure_notice(error));
        if let Some(p) = self.settings_page.as_mut().filter(|p| p.tab_id() == settings::page::TROUBLESHOOTING) { p.load(); }
        cx.request_redraw_all();
    }

    /// Every Settings delete press comes here first: the one dialog asks (Composing's template
    /// delete: the item named, Cancel first and focused, a red Delete or Remove), or the reason
    /// it cannot be deleted now is said. `true` when `key` was a delete press.
    pub(super) fn ask_settings_delete(&mut self, key: &str) -> bool {
        let demo = matches!(self.session, Session::Demo { .. });
        let Some(question) = self.settings_page.as_ref().and_then(|p| p.delete_question(key, demo)) else { return false };
        match question {
            Ok(q) => self.ask_open(super::folder_menu::Ask::SettingsDelete { key: key.into(), title: q.title, body: q.body, verb: q.verb, epoch: q.epoch, state: q.state }),
            Err(why) => self.status = why.as_warning(),
        }
        true
    }

    /// A press that needs consent but deletes nothing asks the careful question first (Cancel
    /// first and focused), never a second, timed press. `true` when asked.
    pub(super) fn ask_settings_confirm(&mut self, key: &str) -> bool {
        let Some(what) = key.strip_prefix("server.sec.") else { return false };
        let Some(cache) = self.settings_page.as_ref().and_then(|p| p.srv.clone()) else { return false };
        let k = cache.lock().unwrap_or_else(|e| e.into_inner());
        let Some((title, body, action)) = crate::security::confirm_prompt(&k.sec, what) else { return false };
        let epoch = k.sec.epoch;
        drop(k);
        self.ask_open(super::folder_menu::Ask::SettingsConfirm { key: key.into(), title: title.into(), body: body.into(), action, epoch });
        true
    }

    /// The careful question's answer: the press runs once, for the account it was asked on.
    pub(super) fn settings_confirmed(&mut self, cx: &mut Cx<'_, Msg>, key: &str, epoch: u64) {
        let job = self.settings_page.as_ref().filter(|_| self.view == RailItem::Settings).and_then(|p| p.srv.as_ref()).and_then(|cache| {
            let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
            if k.sec.epoch != epoch { return None; }
            crate::security::confirmed_button(&mut k.sec, key.strip_prefix("server.sec.")?)
        });
        match job {
            Some(job) => self.settings_server_job(job, None, None),
            None => self.status = "The settings changed. Check the item and try again.".as_warning(),
        }
        if let Some(p) = self.settings_page.as_mut() { p.load(); }
        cx.request_redraw_all();
    }

    /// The delete dialog's answer (its Delete or Remove): the page's write for `key`, when the
    /// account and the item are still the ones asked about.
    pub(super) fn settings_delete(&mut self, cx: &mut Cx<'_, Msg>, key: &str, epoch: u64, state: Option<String>) {
        if self.answer_settings_delete(key, epoch, state) { self.folders_changed(cx); }
        cx.request_redraw_all();
    }

    /// [`settings_delete`](Self::settings_delete) without the window: `true` when folders or
    /// tags changed here at once (the folder list is then told). A write of the delete ends
    /// only the editor of what it deleted; every other editor keeps its typing.
    pub(super) fn answer_settings_delete(&mut self, key: &str, epoch: u64, state: Option<String>) -> bool {
        // the AI page's own deletes: a saved note (by its text) or a saved chat
        let local = key.strip_prefix(MEMORY_NOTE).map(|note| (true, note)).or_else(|| key.strip_prefix(sp::CHAT_DELETE).map(|id| (false, id)));
        if let Some((note, what)) = local {
            let Some(page) = self.settings_page.as_mut().filter(|_| self.view == RailItem::Settings) else { return false };
            self.status = match (note, if note { page.delete_memory_note(what) } else { page.delete_chat(what) }) {
                (true, Ok(())) => Status::success("Deleted the note."),
                (false, Ok(())) => Status::success("Deleted the chat."),
                (true, Err(e)) => Status::error(format!("Could not delete the note: {e}")),
                (false, Err(e)) => Status::error(format!("Could not delete the chat: {e}")),
            };
            return false;
        }
        let cache = self.settings_page.as_ref().and_then(|p| p.srv.as_ref());
        let current = self.view == RailItem::Settings
            && cache.is_none_or(|c| c.lock().unwrap_or_else(|e| e.into_inner()).sec.epoch == epoch);
        // a tag leaves the list on this computer
        if let Some(id) = key.strip_prefix(sp::delete::TAG).filter(|_| current) {
            return self.remove_tag_definition(id);
        }
        // a folder with the subfolders its question named
        if let Some(id) = key.strip_prefix(sp::delete::FOLDER).filter(|_| current && state.is_some()) {
            match sp::delete::folder_subtree(state.as_deref()) {
                Some(subtree) => return self.delete_settings_folder(id.to_string(), subtree),
                None => self.status = "The settings changed. Check the item and try again.".as_warning(),
            }
            return false;
        }
        // an address book or a category: the page's own write, with its feedback in the list
        if current && (key.starts_with("server.book.delete:") || key.starts_with(sp::contacts::REMOVE_CATEGORY)) {
            match self.settings_page.as_ref().map(|p| p.contacts_confirmed_write(key, state.as_deref())) {
                Some(Ok(write)) => self.contacts_settings_write(write),
                Some(Err(e)) => self.status = e.as_warning(),
                None => {}
            }
            return false;
        }
        if let Some(cache) = cache.filter(|_| current) {
            let job = match state.filter(|_| key.starts_with("server.rule.delete:")) {
                Some(state) => crate::server_settings::confirmed_rule_delete(key, cache, state),
                None => crate::server_settings::confirmed_delete(key, cache),
            };
            if let Some(job) = job {
                self.fm.settings_job_words = Some(crate::server_settings::JobWords::DELETE);
                self.fm.settings_job_deletes = Some(key.to_string());
                self.settings_server_job(job, None, None);
                return false;
            }
        }
        self.status = "The settings changed. Check the item and try again.".as_warning();
        false
    }

    fn contacts_settings_write(&mut self, write: sp::contacts::Write) {
        use crate::contacts::categories::Change;
        use sp::contacts::Write;
        let Session::Live { client, .. } = &self.session else {
            self.status = "Not in the demo: this is saved on the server.".as_warning();
            return;
        };
        let Some(page) = self.settings_page.as_mut() else { return };
        let c = client.clone();
        let srv = self.srv.clone();
        let save = page.contacts_write_started(&write);
        self.status = match &write {
            Write::Book(crate::server_settings::BookChange::Delete { .. }) => "Deleting\u{2026}",
            Write::Category(Change::Remove { .. }) => "Removing\u{2026}",
            _ => "Saving changes\u{2026}",
        }.as_info();
        self.settings_write_started();
        server_queue(Box::new(move || {
            let follow = match &write {
                Write::Category(Change::Rename { old, new }) => Some((old.clone(), Some(new.clone()))),
                Write::Category(Change::Remove { name, .. }) => Some((name.clone(), None)),
                Write::Book(_) => None,
            };
            let category = follow.is_some();
            let current = srv.lock().unwrap_or_else(|e| e.into_inner()).account == c.state_key();
            let result = if !current { Err("The selected account changed before saving.".into()) }
            else {
                match write {
                    Write::Book(change) => crate::server_settings::change_book(&c, change)
                        .map(|()| (true, "Address books updated.".to_string(), true)),
                    Write::Category(change) => crate::contacts::categories::apply(&c, change)
                        .map(|report| report.outcome()),
                }
            };
            let refreshed = current && load_parts(&["addressbooks"], &c, &srv);
            post::hop(move |sh, cx| {
                let live = sh.is_live(&c);
                // `applied`: some contacts changed even though the whole change did not go through
                let (ok, message, applied) = result.unwrap_or_else(|e| (false, e, false));
                if live {
                    if ok {
                        match follow {
                            Some((name, Some(new))) => crate::contacts::keyword_renamed(&name, &new),
                            Some((name, None)) => crate::contacts::keyword_deleted(&name),
                            None => {}
                        }
                    }
                    sh.status = if ok { Status::success(&message) } else { Status::error(&message) };
                    if let Some(page) = sh.settings_page.as_mut() {
                        if page.tab_id() == crate::settings::page::CONTACTS {
                            page.server_ready = refreshed;
                            page.server_loading = false;
                        }
                        page.contacts_write_finished(&save, &message, ok, category, category && applied);
                    }
                    // Requests with a missing response may have landed on the server.
                    sh.contacts_reload_if_open();
                }
                sh.settings_write_done(cx, live && ok);
                cx.request_redraw_all();
            });
        }));
    }

    /// A row's button.
    fn open_rule_folder_picker(&mut self, cx: &mut Cx<'_, Msg>, key: &str) {
        let Some(page) = self.settings_page.as_ref() else { return };
        if page.waits_for_key(key) { let t = page.wait_text(); self.status = if t == sp::SERVER_WAIT { t.as_info() } else { t.as_warning() }; return; }
        let Some((editor, choices)) = page.srv.as_ref().and_then(|cache| cache.lock().ok())
            .and_then(|cache| crate::rule_settings::folder_choices(&cache, key)) else { return };
        let anchor = page.row_rect_for_key(key).map(|r| page.window_rect(r))
            .unwrap_or_else(|| Rect::new(self.pointer.0, self.pointer.1, 0.0, 0.0));
        let pick = |folder| Pick::RuleFolder { key: key.to_owned(), editor: editor.clone(), folder };
        let rows = choices.into_iter().map(|(id, label)| {
            mdshared_ui::submenu::FolderRow::new(pick(Some(id)), label, 0).with_icon(icons::FOLDER)
        });
        self.open_folder_popup(cx, Item::new(pick(None), "Folder"), super::reading::folder_picker(rows, None),
            anchor, super::winmenu::PickerOwner::Other);
    }

    pub(super) fn settings_rule_folder(&mut self, cx: &mut Cx<'_, Msg>, key: &str, editor: &Arc<()>, folder: &str) {
        if self.view != RailItem::Settings { return; }
        let Some(page) = self.settings_page.as_mut().filter(|p| p.tab_id() == crate::settings::page::FILTERS) else { return };
        let changed = page.srv.as_ref().and_then(|cache| cache.lock().ok())
            .is_some_and(|mut cache| crate::rule_settings::choose_folder(&mut cache, key, editor, folder));
        if changed { page.load(); cx.request_redraw_all(); }
    }

    /// A filter's or a calendar's ⋯ menu for its `MORE` press `key`, under its button: a
    /// filter's Move up, Move down, then the red Delete filter… (`Page::filter_menu`); a
    /// calendar's Default reminders…, Change colour…, Set as default, Move up, Move down,
    /// then the red Delete calendar… last (`Page::calendar_menu`). `false` when `key` is no
    /// such press or its row is gone.
    pub(super) fn settings_row_menu(&mut self, key: &str, high_contrast: bool) -> bool {
        let Some(page) = self.settings_page.as_ref() else { return false };
        let (menu, anchor) = if let Some(id) = key.strip_prefix(sp::filters::MORE).filter(|_| page.tab_id() == crate::settings::page::FILTERS) {
            (page.filter_menu(id), page.filter_more_anchor(id))
        } else if let Some(id) = key.strip_prefix(sp::calendar::MORE).filter(|_| page.tab_id() == crate::settings::page::CALENDAR) {
            (page.calendar_menu(id), page.calendar_more_anchor(id))
        } else { return false };
        let Some(anchor) = anchor else { return false };
        let items: Vec<MarkedItem<Pick>> = menu.into_iter().map(|(key, label, icon, enabled, danger)| {
            let item = Item::new(Pick::SettingsKey(key), label).icon(icon).enabled(enabled);
            if danger { item.sep().danger() } else { item.into() }
        }).collect();
        if items.is_empty() { return false; }
        // its right edge on the button's
        let mut menu = Menu::new_marked(items, anchor.right(), anchor.bottom() + 4.0, true).around(anchor);
        menu.set_high_contrast(high_contrast);
        self.menu = Some(menu.into());
        true
    }

    /// An item of a Settings row's ⋯ menu: its key pressed, as a row's button (a delete asks
    /// the shared dialog first), or the page's own step (a calendar's reminders, colour, order).
    pub(super) fn settings_row_menu_pick(&mut self, cx: &mut Cx<'_, Msg>, key: &str) {
        if let Some(act) = self.settings_page.as_mut().and_then(|p| p.row_menu_key(key)) {
            self.settings_act(cx, act);
        } else {
            self.settings_button(cx, key);
        }
        cx.request_redraw_all();
    }

    fn settings_tag_menu(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let Some(page) = self.settings_page.as_ref().filter(|page| page.tab_id() == crate::settings::page::FOLDERS) else { return };
        let key = format!("tag.rename:{id}");
        let Some(index) = page.row_by_key(crate::settings::page::FOLDERS, &key) else { return };
        let row = &page.rows[index];
        let anchor = page.form_rows_ref().iter().position(|r| r.id() == Some(index as u32))
            .map(|i| page.row_rect(i)).unwrap_or_default();
        let login = page.login.clone().unwrap_or_else(crate::mail::view_login);
        let pick = |choice| Pick::SettingsTag { login: login.clone(), tag: id.into(), choice };
        let mut items: Vec<MarkedItem<Pick>> = row.options.iter().enumerate().map(|(i, label)| {
            let mut item = Item::new(pick(i), label.as_str());
            item.checkable = true;
            item.checked = row.index == i as i32;
            item.into()
        }).collect();
        let mut delete = Item::new(pick(usize::MAX), "Delete tag");
        delete.separator_before = true;
        items.push(delete.into());
        let mut menu = Menu::new_marked(items, anchor.right(), anchor.bottom(), true);
        menu.set_high_contrast(cx.high_contrast());
        self.menu = Some(menu.into());
        cx.request_redraw_all();
    }

    pub(super) fn settings_tag_pick(&mut self, cx: &mut Cx<'_, Msg>, login: &str, tag: &str, choice: usize) {
        if let Some(page) = self.settings_page.as_mut() {
            let action = page.tag_menu_pick(login, tag, choice);
            self.settings_act(cx, action);
        }
    }

    pub(super) fn settings_button(&mut self, cx: &mut Cx<'_, Msg>, key: &str) {
        if self.ask_settings_delete(key) || self.ask_settings_confirm(key) || self.ask_settings_form(key) { cx.request_redraw_all(); return; }
        if self.folders_page_button(cx, key) { return; }
        if key == "deviceSync.refresh" {
            if self.settings_page.as_ref().is_some_and(|page| page.store) { crate::device_sync::refresh(); }
            return;
        }
        if key == "deviceSync.reupload" {
            if self.settings_page.as_ref().is_some_and(|page| page.store) { self.ask_open(super::folder_menu::Ask::DeviceSyncReupload); }
            return;
        }
        if matches!(key, "deviceSync.unlock" | "deviceSync.rotate") {
            let Some(page) = self.settings_page.as_mut().filter(|page| page.store) else { return; };
            let passphrase = page.take_sync_passphrase();
            if passphrase.is_empty() { self.status = "Enter a sync passphrase first.".as_warning(); }
            else if key == "deviceSync.rotate" { crate::device_sync::change_passphrase(passphrase); }
            else { crate::device_sync::submit_passphrase(passphrase); }
            return;
        }
        if let Some(result) = self.settings_page.as_mut().and_then(|p| p.edit_other_addresses(key)) {
            self.status = match result { Ok(_) => Status::empty(), Err(e) => Status::error(e) };
            cx.request_redraw_all();
            return;
        }
        match key {
            "contacts.manage.retry" => {
                self.settings_server_tab.clear();
                self.settings_server_load();
            }
            sp::contacts::CARDDAV => {
                if let Some(page) = self.settings_page.as_mut() {
                    let query = "Use your mail in other apps";
                    page.search(query);
                    page.find.field_mut().set_text(query);
                    page.open_id(crate::settings::page::SECURITY);
                }
                self.settings_server_load();
                self.settings_run_deferred(cx);
            }
            k if sp::contacts::handles(k) && self.settings_page.as_ref().is_some_and(|p| p.tab_id() == crate::settings::page::CONTACTS) => {
                let result = self.settings_page.as_mut().unwrap().contacts_action(k);
                match result {
                    Ok(Some(write)) => self.contacts_settings_write(write),
                    Ok(None) => {}
                    Err(sp::contacts::ActionError::Message(e)) => self.status = Status::warning(e),
                    Err(sp::contacts::ActionError::ReplaceEditor) => self.ask_replace_settings_editor(sp::InlineEditorTarget::Contact(k.into())),
                    Err(sp::contacts::ActionError::CloseEditor) => self.ask_replace_settings_editor(sp::InlineEditorTarget::CloseContact),
                }
                cx.request_redraw_all();
            }
            "account.addresses" => {
                if let Some(page) = self.settings_page.as_mut() { page.toggle_account_addresses(); }
                cx.request_redraw_all();
            }
            "account.name" => {
                let Some(edit) = self.settings_page.as_mut().and_then(Page::edit_account_name) else { return; };
                self.settings_button(cx, &edit);
            }
            "account.security" => {
                if let Some(page) = self.settings_page.as_mut() {
                    page.search("");
                    page.find.field_mut().set_text("");
                    page.open_id(crate::settings::page::SECURITY);
                }
                self.settings_server_load();
                self.settings_run_deferred(cx);
            }
            "calendar.link.first" | "calendar.link.notifications" | "calendar.link.caldav" => {
                let target = match key {
                    "calendar.link.first" => "general/firstDayOfWeek",
                    "calendar.link.notifications" => "notifications/calendar.link.notifications",
                    _ => "security/calendar.link.caldav",
                };
                if let Some(page) = self.settings_page.as_mut() { page.open_id(target); }
                self.settings_server_load();
                self.settings_run_deferred(cx);
                cx.request_redraw_all();
            }
            "account.sign-out" => {
                if let Some(login) = self.accounts.get(self.active).map(|a| a.login.clone()) {
                    self.request_remove_login(cx, &login, true);
                }
            }
            "vacation.replyPreview" => {
                if let Some(page) = self.settings_page.as_mut() { page.toggle_vacation_preview(); }
                cx.request_redraw_all();
            }
            "settings.account" | "account.folder-owner" => {
                let Some(anchor) = self.settings_page.as_ref().and_then(|page| {
                    let rect = if page.tab_id() == crate::settings::page::ACCOUNT {
                        page.control_rect_of(page.row_by_key(page.tab_id(), key)?, None)
                    } else { page.header_account_anchor() };
                    rect.map(|r| page.window_rect(r))
                }) else { return };
                let items: Vec<MarkedItem<Pick>> = self.accounts.iter().enumerate().map(|(i, account)| {
                    Item::new(Pick::SettingsAccount(account.login.key.clone()), mdshared_ui::menu::escape_access(&account.name))
                        .radio(i == self.active).detail(account.email.clone())
                }).collect();
                let mut menu = Menu::new_marked(items, anchor.x, anchor.bottom(), false).around(anchor);
                menu.set_high_contrast(cx.high_contrast());
                self.menu = Some(menu.into());
                cx.request_redraw_all();
            }
            crate::settings::TAG_NEW_CREATE => {
                let Some(page) = self.settings_page.as_mut() else { return };
                self.status = match page.create_tag() {
                    Ok(_) => Status::success("Tag created"),
                    Err(e) => Status::error(e),
                };
                self.folders_changed(cx);
                cx.request_redraw_all();
            }
            k if let Some(id) = k.strip_prefix("tag.menu:") => self.settings_tag_menu(cx, id),
            k if k.starts_with(sp::filters::MORE) || k.starts_with(sp::calendar::MORE) => {
                if self.settings_row_menu(k, cx.high_contrast()) { cx.request_redraw_all(); }
            }
            k if let Some((draft, login)) = k.strip_prefix("recovery.restore:").and_then(|key| key.rsplit_once(':')) => {
                if self.draft_open_blocked(cx) { return; }
                let (draft, login) = (draft.to_owned(), login.to_owned());
                let generation = app::attempt_generation();
                std::thread::spawn(move || {
                    let result = crate::recovery::restore_removed(&draft, &login);
                    post::hop(move |sh, cx| {
                        if !app::is_attempt(generation) { return; }
                        sh.status = match result {
                            Ok(true) => {
                                sh.recovery_offer(cx);
                                Status::success("Draft is available in the selected account's Recover drafts.")
                            }
                            Ok(false) => Status::warning("This draft or destination changed. Reopen Manage accounts."),
                            Err(error) => Status::error(format!("Could not restore the draft: {error}")),
                        };
                        sh.refresh_account_rows();
                        cx.request_redraw_all();
                    });
                });
            }
            "accounts.add" if matches!(self.session, Session::SignIn(_)) => self.close_offline_accounts(cx),
            "accounts.add" => self.add_account(cx),
            "accounts.remove-old" if self.old_signins => self.ask_open(super::folder_menu::Ask::RemoveOldSignIns),
            k if k.starts_with("accounts.remove.") => {
                if let Some(i) = k["accounts.remove.".len()..].parse::<usize>().ok().filter(|&i| i < self.accounts.len()) {
                    // the card's own verb: Sign out for the healthy shown account, else Remove
                    let account = self.accounts[i].clone();
                    let sign_out = i == self.active && !account.needs_attention;
                    self.request_remove_login(cx, &account.login, sign_out);
                }
            }
            k if k.starts_with("accounts.repair.") => {
                if let Some(a) = k["accounts.repair.".len()..].parse::<usize>().ok().and_then(|i| self.accounts.get(i)).cloned() {
                    self.repair_account_row(cx, &a);
                }
            }
            k if k.starts_with("accounts.resume.") => {
                let Some(row) = k["accounts.resume.".len()..].parse::<usize>().ok().and_then(|i| self.accounts.get(i)).cloned() else { return; };
                if let Some(gen) = self.begin_account_transition(cx, format!("Switching to {}…", row.name)) {
                    Self::restore_saved_account(row, gen, false);
                }
            }
            "ai.memory.sync" => {
                if let Some(why) = self.settings_page.as_mut().and_then(Page::open_memory_sync) { self.status = why.as_info(); }
                self.settings_run_deferred(cx);
                cx.request_redraw_all();
            }
            k if k.starts_with("ai.") => self.assistant_settings_button(cx, k),
            k if let Some(id) = k.strip_prefix("chat.view.") => {
                if let Some(page) = self.settings_page.as_mut() {
                    if let Err(error) = page.open_chat_history(id) { self.status = error.as_error(); }
                    cx.request_redraw_all();
                }
            }
            // deleting a saved note or chat asks first, naming it (Cancel is focused, Delete red)
            k if k.starts_with("memory.delete") => {
                let Some(note) = self.settings_page.as_ref().and_then(|p| p.memory_note(k)).map(str::to_string) else { return };
                self.ask_open(super::folder_menu::Ask::settings_delete(format!("{MEMORY_NOTE}{note}"),
                    format!("Delete the note \u{201c}{}\u{201d}?", short_name(&note)),
                    "The assistant stops sending it with your chats. This cannot be undone.", 0, None));
                cx.request_redraw_all();
            }
            k if let Some(id) = k.strip_prefix(sp::CHAT_DELETE) => {
                let Some(title) = self.settings_page.as_ref().and_then(|p| p.chat_title(id)).map(str::to_string) else { return };
                self.ask_open(super::folder_menu::Ask::settings_delete(k.into(),
                    format!("Delete the chat \u{201c}{}\u{201d}?", short_name(&title)),
                    "Its transcript is deleted from this account\u{2019}s chat history. This cannot be undone.", 0, None));
                cx.request_redraw_all();
            }
            k if k.starts_with(crate::shared_mail::ACTION) => self.all_mail_setting(cx, k),
            // Recover deleted items with a browser sign-in: Password & sign-in's repair, which
            // keeps the saved sign-in until the new one succeeds (never a sign-out first)
            crate::security::SIGN_IN_AGAIN_KEY => {
                let Some(account) = self.accounts.get(self.active).cloned() else { return; };
                self.repair_account_for(cx, &account, Some(dock::RepairReturn { tab: crate::settings::page::RECOVERY,
                    hint: Some("Sign in with your password or an app password to open the server\u{2019}s archive."), two_step: false, sso: false }));
            }
            "server.sec.client.save" | "server.sec.client.reload" => {
                self.settings_own_client(key == "server.sec.client.save");
                cx.request_redraw_all();
            }
            "server.sec.client.again" => {
                let Some(account) = self.accounts.get(self.active).cloned() else { return; };
                let two_step = self.srv.lock().unwrap_or_else(|e| e.into_inner()).sec.otp_enabled;
                self.repair_account_for(cx, &account, Some(dock::RepairReturn { tab: crate::settings::page::SECURITY, hint: None, two_step, sso: false }));
            }
            // S/MIME key: the import form's two file pickers and its Import (local, no server)
            "server.sec.smime.cert" | "server.sec.smime.key" => {
                self.settings_smime_pick(cx, key == "server.sec.smime.cert");
                cx.request_redraw_all();
            }
            "server.sec.smime.import" => self.settings_smime_import(cx),
            "server.rule.reload" => {
                self.settings_server_tab.clear();
                self.settings_server_load();
            }
            k if k.starts_with("server.rule.action.folder:") => self.open_rule_folder_picker(cx, k),
            k if k.starts_with("server.rule.") && !k.starts_with("server.rule.delete:") => {
                let client = match &self.session { Session::Live { client, .. } => Some(client.clone()), _ => None };
                let Some(page) = self.settings_page.as_mut() else { return };
                // Cancel, × or Escape on a changed filter: Save / Discard / Cancel, as everywhere
                let filter = sp::InlineEditorTarget::CloseForm { page: crate::settings::page::FILTERS, save: "server.rule.save" };
                if k == "server.rule.close" && page.editor_dirty(&filter) {
                    self.ask_replace_settings_editor(filter);
                    cx.request_redraw_all();
                    return;
                }
                if page.filter_drop_pending() && matches!(k.split(':').next(), Some("server.rule.up" | "server.rule.down" | "server.rule.above" | "server.rule.drop")) { return; }
                if page.waits_for_key(k) { let t = page.wait_text(); self.status = if t == sp::SERVER_WAIT { t.as_info() } else { t.as_warning() }; return; }
                let Some(cache) = &page.srv else { return };
                let job = crate::server_settings::button(k, cache);
                if k == "server.rule.new" || k.starts_with("server.rule.edit:") {
                    if let Some(client) = client {
                        let token = crate::rule_settings::preview_token(&cache.lock().unwrap_or_else(|e| e.into_inner()));
                        if let Some(token) = token {
                            let cache = cache.clone();
                            std::thread::spawn(move || {
                                let mail = crate::filters_x::recent_for_preview(&client);
                                post::hop(move |sh, cx| {
                                    if !sh.is_live(&client) { return; }
                                    let updated = crate::rule_settings::set_preview(&mut cache.lock().unwrap_or_else(|e| e.into_inner()), &token, mail);
                                    if let Some(p) = sh.settings_page.as_mut().filter(|p| updated && p.tab_id() == crate::settings::page::FILTERS) {
                                        p.load();
                                        cx.request_redraw_all();
                                    }
                                });
                            });
                        }
                    }
                    // the editor is the page's own: a search it came from shows again after
                    page.leave_search_for_editor();
                }
                let drop = job.as_ref().and_then(|_| page.filter_drop_started(k));
                page.load();
                let reveal = match k {
                    "server.rule.preview" => Some("server.rule.hidePreview"),
                    "server.rule.hidePreview" => Some("server.rule.preview"),
                    _ => None,
                };
                if let Some(key) = reveal { page.reveal_form_control(key.into()); }
                if let Some(job) = job { self.settings_server_job(job, None, drop); }
            }
            k if k.starts_with("folder.") => self.folder_settings_button(cx, k),
            "a11y.reset" => self.ask_open(super::folder_menu::Ask::A11yReset),
            "settings.retry" => {
                self.status = match settings::retry_save() {
                    Ok(()) => Status::success("Settings saved."),
                    Err(e) => Status::error(settings::write_failure_notice(&e)),
                };
                if let Some(p) = self.settings_page.as_mut() { p.load(); }
                cx.request_redraw_all();
            }
            // Backup > Export settings: a JSON file (the AI key is not in it: it is in the keystore)
            "backup.export" => {
                let text = serde_json::to_string_pretty(&settings::Settings::load().export()).unwrap_or_default();
                self.status = match crate::automation::save_file("mdmail-settings.json", "Settings", &["json"]) {
                    Some(path) => match std::fs::write(&path, text) {
                        Ok(()) => Status::success(format!("Settings saved to {}.", path.display())),
                        Err(e) => Status::error(format!("Could not save the settings: {e}")),
                    },
                    None => Status::empty(),
                };
            }
            // Backup > Import settings: a mdmail export or Bulwark's own; applied at once
            "backup.import" => self.ask_open(super::folder_menu::Ask::SettingsImport),
            // Backup > Mail files: the whole account as files (mailexport::export_account)
            "backup.mail.eml" | "backup.mail.mbox" => self.export_account(key == "backup.mail.mbox"),
            "backup.reset" => self.ask_open(super::folder_menu::Ask::SettingsReset),
            // About > Refresh cached data (cachedata.rs): sender pictures, brand answers, bodies
            "cache.refresh" => {
                let r = crate::cachedata::refresh(&crate::account_data_dir());
                self.reload_folders();
                // the contacts and calendars too, as the row says (the ones not opened yet load when they are)
                self.contacts_reload_if_open();
                if self.cal.loaded || self.cal.loading { self.cal_load(true); }
                self.status = if r.left_alone() { Status::warning(r.summary()) } else { Status::success(r.summary()) };
            }
            // Privacy > Refresh sender icons: the pictures only
            "avatars.refresh" => {
                let r = crate::avatars::refresh(&crate::account_data_dir());
                self.status = if r.kept.is_empty() {
                    "Sender icons refreshed.".into()
                } else {
                    "Some cached sender icons could not be removed.".as_warning()
                };
                cx.request_redraw_all();
            }
            // Privacy > Save changes: the trusted-senders lines typed against the address book
            "trusted.save" => {
                let c = match &self.session { Session::Live { client, .. } => Some(client.clone()), _ => None };
                // the editor that saves (kept, with its text, until the write succeeds)
                let editor = self.settings_page.as_ref().and_then(Page::trusted_save);
                // the write ends when the last handle on it goes (some paths never call `done`:
                // nothing to change, or a staged edit for another account, which `done` reports)
                struct Ends(Option<(Arc<()>, String)>);
                impl Drop for Ends {
                    fn drop(&mut self) {
                        let editor = self.0.take();
                        post::hop(move |sh, cx| {
                            if let (Some(p), Some((token, text))) = (sh.settings_page.as_mut(), editor) { p.finish_script_save(&token, Some(&text)); }
                            sh.settings_write_done(cx, true);
                        });
                    }
                }
                self.settings_write_started();
                let ends = Arc::new(Ends(editor.clone()));
                let done: crate::trustbook::Finished = Arc::new(move |msg: Option<Result<String, String>>| {
                    let _ends = ends.clone();
                    let editor = editor.clone();
                    post::hop(move |sh, cx| {
                        let failed = matches!(msg, Some(Err(_)));
                        if failed { sh.fm.settings_write_failed = true; }
                        sh.status = match msg.clone() { Some(Ok(t)) => Status::success(t), Some(Err(t)) => Status::warning(t), None => Status::success("Trusted senders saved.") };
                        if let Some(p) = sh.settings_page.as_mut() {
                            // refused or partly saved: the editor stays open with what was typed
                            if let Some((token, text)) = &editor { p.finish_script_save(token, (!failed).then_some(text.as_str())); }
                            if !p.busy_typing() { p.load(); }
                        }
                        cx.request_redraw_all();
                    });
                });
                crate::trustbook::apply_pending(done, c);
            }
            // Contacts > Import / Export: the vCard file flows of the Contacts view
            "contacts.import" => { self.open_contacts(cx); self.contacts_import_pick(); }
            "contacts.export" => { self.open_contacts(cx); self.contacts_export(cx, None); }
            "mailapp.calendar.defaults" => {
                if self.settings_page.as_ref().is_some_and(|p| p.store) && !self.background {
                    crate::protocol_links::open_calendar_defaults();
                }
            }
            "mailapp.calendar" | "mailapp.calendar.remove" => {
                if self.settings_page.as_ref().is_some_and(|p| p.store) && !self.background {
                    let remove = key.ends_with(".remove");
                    self.status = if remove { "Removing registration…" } else { "Registering calendar links…" }.as_info();
                    std::thread::spawn(move || {
                        static REGISTER: std::sync::Mutex<()> = std::sync::Mutex::new(());
                        let _guard = REGISTER.lock().unwrap_or_else(|e| e.into_inner());
                        let result = if remove { crate::protocol_links::unregister_calendar() }
                            else { crate::protocol_links::register_calendar() };
                        post::hop(move |sh, cx| {
                            sh.status = match result { Ok(said) => Status::success(said), Err(e) => Status::error(e) };
                            if let Some(p) = sh.settings_page.as_mut().filter(|p| p.tab_id() == crate::settings::page::DESKTOP) { p.load(); }
                            cx.request_redraw_all();
                        });
                    });
                } else {
                    self.status = "Calendar link registration is unavailable in this session.".as_warning();
                }
            }
            // Desktop app > Mail links and files
            "mailapp.register" | "mailapp.unregister" => {
                let r = if key == "mailapp.register" { crate::mailto::register_default() } else { crate::mailto::unregister() };
                crate::mailto::refresh_default();
                self.status = match r { Ok(said) => Status::success(said), Err(e) => Status::error(e) };
                if let Some(p) = self.settings_page.as_mut() { p.load(); }
            }
            // About > Updates (the default profile only)
            "desktop.update.check" => {
                if crate::updater::enabled() { crate::updater::check(true); }
                else { self.status = crate::updater::NOT_THIS_PROFILE.as_warning(); }
                self.refresh_update_settings(cx);
            }
            #[cfg(windows)]
            "desktop.update.later" => {
                if let Err(e) = crate::updater::approve_next_start() { self.status = e.as_error(); }
                self.refresh_update_settings(cx);
            }
            "desktop.update.download" => crate::platform::open_url(&crate::updater::download_page()),
            "desktop.update.restart" => {
                // the user's own quit: Settings writes on their way are waited for and unsaved
                // edits asked about first; the update starts only after their Save or Discard
                // (`settings_continue`)
                if self.settings_ready_to_end(cx, SettingsLeave::Update) { self.restart_to_update(cx); }
                cx.request_redraw_all();
            }
            k if k.starts_with("server.signin.again") => self.sign_in_again_for_scopes(cx),
            k if k.starts_with("server.") => {
                // a delete was asked about before this (`ask_settings_delete`)
                let waiting = self.settings_page.as_ref().is_some_and(|p| p.waits_for_key(k));
                if waiting {
                    self.status = sp::SERVER_WAIT.as_info();
                } else if k == "server.tpl.create" && crate::server_settings::template_saving(&self.srv) {
                    // one save at a time: a second would create the template twice
                    self.status = "Saving\u{2026}".as_info();
                } else if let Some(job) = crate::server_settings::button(k, &self.srv) {
                    self.fm.settings_job_words = Some(crate::server_settings::JobWords::of(k));
                    self.settings_server_job(job, None, None);
                } else if let Some(p) = self.settings_page.as_mut() {
                    p.local_press_done(k);
                }
            }
            _ => {
                let label = self.settings_page.as_ref().and_then(|p| p.rows.iter().find(|r| r.key == key).map(|r| r.label.clone())).unwrap_or_else(|| key.to_string());
                self.status = format!("{label} is not available here.").as_warning();
            }
        }
    }

    pub(super) fn close_offline_accounts(&mut self, cx: &mut Cx<'_, Msg>) {
        self.settings_page = None;
        self.set_view(cx, RailItem::Mail);
        self.focus.focus(Fid::Sign(signin::Part::Field(signin::Field::Email)));
        cx.request_redraw_all();
    }

    /// Settings > Password & sign-in: the shown account's browser sign-in lacks the Stalwart
    /// scopes. Starts the browser sign-in again for that account (it asks for the scopes) and
    /// replaces its saved sign-in when it comes back.
    fn sign_in_again_for_scopes(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(account) = self.accounts.get(self.active).cloned() else { return; };
        if !matches!(self.session, Session::Live { .. }) { return; }
        // Settings > Security opens again when the new sign-in is up
        self.repair_account_for(cx, &account, Some(dock::RepairReturn { tab: crate::settings::page::SECURITY, hint: None, two_step: false, sso: true }));
    }

    pub(super) fn repair_account_row(&mut self, cx: &mut Cx<'_, Msg>, account: &Account) { self.repair_account_for(cx, account, None); }

    /// Repairs `account`'s sign-in; `back`: the Settings page to return to and what the sign-in
    /// form says, kept through an unsaved-changes question first (`AccountChange::Repair`).
    pub(super) fn repair_account_for(&mut self, cx: &mut Cx<'_, Msg>, account: &Account, back: Option<dock::RepairReturn>) {
        if !self.guard_editor_change(cx, dock::AccountChange::Repair(account.clone(), back.clone())) { return; }
        if !self.prepare_account_change(cx) { return; }
        if matches!(self.session, Session::SignIn(_)) { self.close_offline_accounts(cx); }
        else { self.add_account(cx); }
        let user = if crate::restore::valid_username(&account.login.user) { account.login.user.as_str() } else { "" };
        let server = if crate::restore::check_server(&account.login.server).is_ok() { account.login.server.as_str() } else { "" };
        self.signin = SignIn::new(server, user);
        self.signin.remember = !account.login.sign_again;
        self.signin.manage_accounts = true;
        self.signin.repair_login = Some(account.login.key.clone());
        self.signin.status = "Check your email address or username and mail server, then sign in again.".into();
        self.timers.arm(Timer::SigninDiscovery, cx.now());
        self.focus.focus(Fid::Sign(signin::Part::Field(if user.is_empty() { signin::Field::Email } else { signin::Field::Password })));
        if let Some(back) = back {
            if let Some(hint) = back.hint { self.signin.status = hint.into(); }
            if back.two_step {
                self.signin.landed(Err(crate::jmap::MFA_REQUIRED.into()));
                self.focus.focus(Fid::Sign(signin::Part::Sso));
            }
            self.switch_settings_tab = Some(back.tab.into());
            if back.sso { self.submit_signin(cx, signin::Method::Sso); }
        }
        cx.request_redraw_all();
    }

    /// The user's Sign out or Remove of an account: a question naming the account comes first
    /// (Cancel is its default), with the drafts kept only on this computer said in it. Nothing is
    /// changed before its answer ([`remove_login_asked`](Self::remove_login_asked)).
    /// `sign_out`: the action pressed was Sign out (its question and the next keep that verb);
    /// otherwise Remove.
    pub(super) fn request_remove_login(&mut self, cx: &mut Cx<'_, Msg>, login: &crate::oauth::LoginId, sign_out: bool) {
        match crate::recovery::unsent_count(&login.key) {
            Ok(count) => self.ask_open(super::folder_menu::Ask::RemoveLogin { login: login.clone(), count, sign_out }),
            Err(error) => self.status = format!("Could not check local drafts: {error}").as_error(),
        }
        cx.request_redraw_all();
    }

    /// The Sign out or Remove question was answered yes: the shown account's unsaved Settings
    /// edits are asked about next (Save, Discard or Cancel), never dropped by a removal that is
    /// then cancelled, and the removal waits for drafts being saved.
    pub(super) fn remove_login_asked(&mut self, cx: &mut Cx<'_, Msg>, login: &crate::oauth::LoginId, sign_out: bool) {
        if !self.removal_keeps_settings(login) && !self.guard_editor_change(cx, dock::AccountChange::Remove(login.clone(), sign_out)) { return; }
        if !self.prepare_account_change(cx) { return; }
        self.remove_login_confirmed(cx, login, sign_out);
    }

    pub(super) fn remove_login_confirmed(&mut self, cx: &mut Cx<'_, Msg>, login: &crate::oauth::LoginId, sign_out: bool) {
        // the account stays until the removal finishes (the question about pending synced
        // settings can still cancel it): Settings and its edits are left alone here. Removing
        // the shown account ends in `sign_out`, which drops them after its own question.
        let Some(gen) = self.begin_account_transition_keeping(cx, "Checking for pending settings changes…".into(), true) else { return; };
        let login = login.clone();
        std::thread::spawn(move || {
            let count = crate::settings_sync::flush_before_removal(&login.key, Duration::from_secs(5));
            post::hop(move |sh, cx| {
                if !app::is_attempt(gen) { return; }
                sh.finish_account_transition();
                match count {
                    Ok(0) => sh.finish_remove_login(cx, &login),
                    Ok(count) => sh.ask_open(super::folder_menu::Ask::LoseSettings { login, count, sign_out }),
                    Err(e) => sh.status = format!("Could not check pending settings changes: {e}").as_error(),
                }
                cx.request_redraw_all();
            });
        });
    }

    /// Removing `login` leaves the shown account (and Settings' drafts for it) as they are.
    pub(super) fn removal_keeps_settings(&self, login: &crate::oauth::LoginId) -> bool {
        let shown = self.rec_account();
        !shown.is_empty() && login.key != shown
    }

    pub(super) fn finish_remove_login(&mut self, cx: &mut Cx<'_, Msg>, login: &crate::oauth::LoginId) {
        let Some(i) = self.accounts.iter().position(|account| &account.login == login) else {
            self.status = "This account changed; reopen Manage accounts.".as_warning();
            cx.request_redraw_all();
            return;
        };
        let account = self.accounts[i].clone();
        if i == self.active {
            self.sign_out(cx);
            return;
        }
        if !self.prepare_account_change(cx) { return; }
        let task_writes = self.cal_task_receipts_for(&account.login.key);
        self.signing_out = true;
        self.status = format!("Removing {}…", account.name).as_info();
        self.other_reminders.remove(&account.login.key);
        std::thread::spawn(move || {
            let result = Self::wait_for_task_batches(task_writes, super::calendar_view::TASK_BATCH_WAIT)
                .and_then(|_| app::remove_saved_login(&account.login));
            post::hop(move |sh, cx| {
                sh.signing_out = false;
                sh.status = match result {
                    Ok(()) => {
                        let active = sh.accounts.get(sh.active).map(|a| a.login.clone());
                        sh.accounts.retain(|a| a.login.key != account.login.key);
                        sh.active = active.and_then(|id| sh.accounts.iter().position(|a| a.login.key == id.key)).unwrap_or(usize::MAX);
                        sh.signin.manage_accounts = sh.old_signins || !sh.accounts.is_empty();
                        sh.refresh_account_rows();
                        sh.recovery_offer(cx);
                        Status::success("Account removed from this device.")
                    }
                    Err(e) => Status::error(e),
                };
                cx.request_redraw_all();
            });
        });
    }

    fn assistant_settings_button(&mut self, cx: &mut Cx<'_, Msg>, key: &str) {
        let Some(page) = self.settings_page.as_mut().filter(|p| p.tab_id() == crate::settings::page::AI) else { return };
        if !page.store {
            self.status = "Assistant setup is unavailable in this session.".as_warning();
            cx.request_redraw_all();
            return;
        }
        page.flush();
        if page.ai_connection_button(key) {
            cx.request_redraw_all();
            return;
        }
        if key == ai_setup::SAVE {
            page.cancel_ai_check();
            let base = page.ai_saved.clone();
            let Some(form) = page.ai_form.as_mut() else { return };
            let base = base.unwrap_or_else(|| form.clone());
            let result = ai_setup::validate(form).and_then(|()| form.save_since(&base));
            let (status, ok) = match result {
                Ok(()) => ("Saved.".into(), true),
                Err(e) => (e, false),
            };
            page.ai_feedback.insert(key.into(), (form.redact(&status), Some(ok)));
            if ok { page.ai_was_saved(); }
            if ok { cx.timer_at(ASSISTANT_SAVED_TIMER, cx.now() + ASSISTANT_FEEDBACK_LIFE); }
            else { cx.cancel_timer(ASSISTANT_SAVED_TIMER); }
            page.hide_ai_keys();
            page.load();
            self.refresh_assistant_rail(cx);
            cx.request_redraw_all();
            return;
        }
        let Some(check) = ai_setup::Check::of(key) else { return };
        let Some(mut form) = page.ai_form.clone() else { return };
        page.cancel_ai_check();
        let key = key.to_string();
        let cancel = crate::assistant::sse::Cancel::new().with_timeout(ai_setup::TEST_TIMEOUT);
        let token = Arc::new(());
        page.ai_check = Some((key.clone(), cancel.clone(), token.clone()));
        page.set_ai_feedback(key.clone(), check.starting(&form), None);
        page.load();
        cx.request_redraw_all();
        std::thread::spawn(move || {
            let redact = form.clone();
            let mut approve = |path: &std::path::Path| {
                let shown = redact.redact(&path.to_string_lossy());
                let (reply, answer) = std::sync::mpsc::channel();
                let token = token.clone();
                post::hop(move |sh, cx| {
                    if sh.fm.ask.is_some() || !sh.settings_page.as_ref().and_then(|p| p.ai_check.as_ref())
                        .is_some_and(|(_, cancel, current)| Arc::ptr_eq(current, &token) && !cancel.is_cancelled()) { return; }
                    sh.ask_open(super::folder_menu::Ask::ClaudeExecutable(shown));
                    sh.fm.claude_reply = Some(reply);
                    cx.request_redraw_all();
                });
                while !cancel.is_cancelled() {
                    match answer.recv_timeout(std::time::Duration::from_millis(50)) {
                        Ok(yes) => return yes,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
                false
            };
            let (message, ok) = check.run(&mut form, &cancel, &mut |status| {
                let (key, token) = (key.clone(), token.clone());
                post::hop(move |sh, cx| sh.finish_assistant_check(cx, key, &token, status, None, None));
            }, Some(&mut approve));
            let models = match &check {
                ai_setup::Check::Models(id) if ok => form.conn(id).map(|c| (id.clone(), c.model_list.clone())),
                _ => None,
            };
            post::hop(move |sh, cx| sh.finish_assistant_check(cx, key, &token, message, Some(ok), models));
        });
    }

    fn finish_assistant_check(
        &mut self, cx: &mut Cx<'_, Msg>, key: String, token: &Arc<()>, message: String,
        ok: Option<bool>, models: Option<(String, Vec<crate::assistant::anthropic::ModelInfo>)>,
    ) {
        let Some(page) = self.settings_page.as_mut() else { return };
        page.flush();
        if !page.ai_check.as_ref().is_some_and(|(_, _, t)| Arc::ptr_eq(t, token)) { return; }
        if ok.is_some() {
            page.ai_check = None;
            if matches!(self.fm.ask, Some(super::folder_menu::Ask::ClaudeExecutable(_))) {
                self.fm.ask = None;
                self.fm.claude_reply = None;
            }
        }
        let mut refreshed_models = false;
        if let (Some(form), Some((id, models))) = (&mut page.ai_form, models) {
            if let Some(c) = form.conn_mut(&id) { c.model_list = models; }
            if let Err(e) = form.save_model_menu() {
                let timer = format!("{ASSISTANT_CHECK_FEEDBACK_TIMER}{key}");
                page.set_ai_feedback(key, &e, Some(false));
                cx.timer_at(&timer, cx.now() + ASSISTANT_FEEDBACK_LIFE);
                if page.tab_id() == crate::settings::page::AI { page.load(); }
                cx.request_redraw_all();
                return;
            }
            refreshed_models = true;
        }
        if ok.is_some() {
            cx.timer_at(&format!("{ASSISTANT_CHECK_FEEDBACK_TIMER}{key}"), cx.now() + ASSISTANT_FEEDBACK_LIFE);
        }
        page.set_ai_feedback(key, &message, ok);
        if page.tab_id() == crate::settings::page::AI { page.load(); }
        if refreshed_models { self.refresh_assistant_rail(cx); }
        cx.request_redraw_all();
    }

    /// The page list is in the side pane (as the mockup), unless the pane is folded: then it is
    /// at the left of the content area.
    pub(super) fn settings_side(&self) -> bool {
        self.view == RailItem::Settings && self.settings_page.is_some() && !self.folded() && !self.signed_out()
    }

    /// Retire the form popup before another view or the window search consumes the event.
    pub(super) fn settings_dismiss_external_popup(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) {
        if self.view != RailItem::Settings { return; }
        let f = self.frame(cx);
        let side = if self.settings_side() { f.side } else { Rect::default() };
        let outside = match event {
            Event::Focus(false) => true,
            Event::Press { x, y, .. } => !f.content.contains(*x, *y) && !side.contains(*x, *y),
            _ => false,
        };
        if outside && self.settings_page.as_mut().is_some_and(|p| p.dismiss_popup()) { cx.request_redraw_all(); }
    }

    /// The side pane in the settings view: the search and the page list.
    pub(super) fn draw_settings_list(&mut self, p: &mut Painter, f: &Frame, anim: &mut mdshared_ui::anim::Animator) {
        let (pal, m) = (self.col.pal, self.m);
        let caret = self.focus.focused() == Some(Fid::Settings);
        anim.group(super::motion_settings::SETTINGS_GROUP);
        if let Some(page) = self.settings_page.as_mut() {
            page.with_text_scale(p, f.side, &m, |page, p, area, m| page.draw_list(p, &pal, area, m.text, m.radius, caret, anim));
        }
        anim.ungroup();
    }

    /// The settings view's events; false for what is not its own (the rail, the title row).
    pub(super) fn settings_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if self.view != RailItem::Settings || self.settings_page.is_none() { return false; }
        let f = self.frame(cx);
        let content = f.content;
        // the side pane is the view's too while the list is in it
        let side = if self.settings_side() { f.side } else { Rect::default() };
        let keyed = self.focus.focused() == Some(Fid::Settings);
        self.settings_note_input(&f, event);
        let page = self.settings_page.as_mut().unwrap();
        let zoom = page.form_text_scale();
        let pointer = page.form_point(self.pointer.0, self.pointer.1);
        let ours = |x: f32, y: f32| content.contains(x * zoom, y * zoom) || side.contains(x * zoom, y * zoom);
        let scaled;
        let event = if zoom == 1.0 { event } else {
            scaled = match *event {
                Event::Press { x, y, button, clicks } => Event::Press { x: x / zoom, y: y / zoom, button, clicks },
                Event::Release { x, y, button } => Event::Release { x: x / zoom, y: y / zoom, button },
                Event::PointerMove { x, y } => Event::PointerMove { x: x / zoom, y: y / zoom },
                Event::Wheel { dx, dy, precise } => Event::Wheel { dx: dx / zoom, dy: dy / zoom, precise },
                _ => event.clone(),
            };
            &scaled
        };
        if page.ai_list_scroll_event(cx, event) { return true; }
        if keyed {
            if let Event::Key(k) = event {
                if k.name.as_ref().is_some_and(|name| page.search_owns_key_repeat(name, k.repeat)) { return true; }
            }
        }
        // the multi-line editor's text area: its presses, typing, menus and input method
        if let Some(area) = page.lines_area(self.m.text / zoom, cx.scale() * zoom).filter(|_| {
            !page.vacation_uses_inline_editor() || match event {
                Event::Press { x, y, .. } => page.form.body_rect().contains(*x, *y),
                Event::Wheel { .. } => page.form.body_rect().contains(pointer.0, pointer.1),
                _ => true,
            }
        }) {
            let l = page.lines.as_mut().unwrap();
            match l.area.on_event(cx, area, keyed && !page.find_focus, event) {
                AreaOutcome::Focus => {
                    page.find_focus = false;
                    self.focus.focus(Fid::Settings);
                    self.focus.pointer_used();
                    cx.request_redraw_all();
                    return true;
                }
                o if o.taken() => { cx.request_redraw_all(); return true; }
                _ => {}
            }
        }
        // the search field: its presses, typing, menu and input method
        let r = page.find_rect;
        match page.find.on_event_pass(cx, &mut page.find_input, r, keyed && page.find_focus, event) {
            FieldOutcome::Focus => {
                page.find_focus = true;
                self.focus.focus(Fid::Settings);
                self.focus.pointer_used();
                cx.request_redraw_all();
                return true;
            }
            FieldOutcome::Edited => {
                let q = page.find.text().to_string();
                page.search(&q);
                self.settings_server_load();
                // a field the search took the page from: its write and any "was not saved" go now
                self.settings_run_deferred(cx);
                cx.request_redraw_all();
                return true;
            }
            o if o.taken() => { cx.request_redraw_all(); return true; }
            _ => {}
        }
        // keys the search field does not use: down to the rows, Escape out of it
        if let Event::Key(ref k) = *event {
            if keyed && page.find_focus && !matches!(k.name, Some(KeyName::F(_))) {
                match k.name {
                    Some(KeyName::Down | KeyName::Tab | KeyName::Enter) if !k.mods.shift => {
                        page.find_focus = false;
                        if !page.enter_search_result() { let _ = page.key(&KeyName::Tab, Mods::default(), None); }
                        self.settings_server_load();
                        self.settings_run_deferred(cx);
                    }
                    Some(KeyName::Escape) => page.find_focus = false,
                    _ => return false,
                }
                cx.request_redraw_all();
                return true;
            }
        }
        if let Event::Press { x, y, .. } = *event {
            if ours(x, y) { page.find_focus = false; }
        }
        // the text rows' presses, drags and releases go the shaped route (caret where the pointer is)
        let (now, mods, scale) = (cx.now(), cx.mods(), cx.scale() * zoom);
        let act = match *event {
            Event::PointerMove { x, y } => {
                let (moved, a) = page.pointer_move_with(x, y, cx.gfx().map(|g| (now, g, scale)));
                Self::settings_text_timer(cx, page);
                if moved {
                    if page.nav_cursor(x, y).is_some() && side.w > 0.0 { cx.request_redraw(side); }
                    // a hover moving between rows draws those rows; anything else the content
                    let split = side.w > 0.0;
                    match super::motion_settings::hot_damage(&self.sfx.hot, page, split, f.side, std::time::Instant::now()) {
                        Some(r) => cx.request_redraw(r),
                        None => cx.request_redraw(content),
                    }
                }
                // the I-beam over the search, the multi-line editor and the text rows
                if ours(x, y) {
                    let in_lines = page.lines_area(self.m.text / zoom, scale).is_some_and(|a| a.rect.contains(x, y));
                    let c = if page.find_rect.contains(x, y) || in_lines { Some(Cursor::Text) }
                        else if page.header_account_anchor().is_some_and(|r| r.contains(x, y)) || page.folder_hit(x, y).is_some() { Some(Cursor::Hand) }
                        else { page.nav_cursor(x, y).or_else(|| page.calendar_cursor(x, y)).or_else(|| page.filter_cursor(x, y))
                            .or_else(|| page.editor_close_cursor(x, y)).or_else(|| page.form.pointer_cursor_at(x, y)) };
                    cx.set_cursor(c.unwrap_or(Cursor::Default));
                }
                if a == Act::None { return ours(x, y); }
                a
            }
            Event::Press { x, y, button: Button::Left, clicks } if ours(x, y) => {
                self.status.clear();
                self.focus.focus(Fid::Settings);
                self.focus.pointer_used();
                let a = page.press_with(x, y, mods, clicks.min(3) as u8, cx.gfx().map(|g| (now, g, scale)));
                Self::settings_text_timer(cx, page);
                a
            }
            // a right press on a text row: its edit menu (Cut, Copy, Paste, Select all)
            Event::Press { x, y, button: Button::Right, .. } if ours(x, y) => {
                if let Some(items) = page.edit_menu(Some((x, y))) {
                    self.status.clear();
                    self.focus.focus(Fid::Settings);
                    self.focus.pointer_used();
                    self.open_edit_menu(cx, items, (x * zoom, y * zoom));
                }
                return true;
            }
            Event::Press { x, y, .. } if ours(x, y) => return true,
            Event::Release { x, y, button: Button::Left } => {
                let a = page.release_with(x, y, cx.gfx().map(|g| (now, g, scale)));
                Self::settings_text_timer(cx, page);
                if a == Act::None && !ours(x, y) { return false; }
                a
            }
            // the window lost the keyboard or the pointer: a text drag ends (the event goes on)
            Event::Focus(false) | Event::PressLost { button: Button::Left } => {
                let action = page.cancel_pointer();
                Self::settings_text_timer(cx, page);
                self.settings_act(cx, action);
                return false;
            }
            Event::PointerLeave => {
                if page.filter_pointer_left() { cx.request_redraw(content); }
                return false;
            }
            Event::Wheel { dy, .. } if ours(pointer.0, pointer.1) => {
                if page.wheel(pointer.0, pointer.1, -dy) { cx.request_redraw(crate::ui::fx::union(content, side)); }
                return true;
            }
            // keys only while the keyboard is on the page (not on the rail, the tree or the search)
            Event::Key(ref k) if keyed => match self.settings_key(k) {
                SettingsKey::Window => return false,
                SettingsKey::Taken => return true,
                SettingsKey::Redraw(all) => {
                    if all { cx.request_redraw_all() } else { cx.request_redraw(content) }
                    return true;
                }
                SettingsKey::EditMenu(items, at) => {
                    self.open_edit_menu(cx, items, at);
                    return true;
                }
                SettingsKey::Act(a) => a,
            },
            Event::Text(ref t) if self.focus.focused() == Some(Fid::Settings) => {
                let Some(c) = t.chars().next() else { return true };
                page.key_with_repeat(&KeyName::Char(c), Mods::default(), Some(t), false)
            }
            _ => return false,
        };
        if act == Act::Unused { return false; }
        self.settings_act(cx, act);
        true
    }

    /// A key while the keyboard is on the page (not on the rail, the tree or the search): what
    /// the window does with it. Shift+F10 (and the Menu key, which the window turns into it) on
    /// a text row opens its edit menu; elsewhere it goes to the page, which opens a focused
    /// filter's or calendar's ⋯ menu (`Act::Button` of its `MORE` key). The other function
    /// keys stay with the window.
    pub(super) fn settings_key(&mut self, k: &KeyPress) -> SettingsKey {
        let Some(page) = self.settings_page.as_mut() else { return SettingsKey::Window };
        let Some(name) = k.name.clone() else { return SettingsKey::Window };
        let menu_key = super::is_shift_f10(k);
        // Shift+F10 on a text row: its edit menu, under the row
        if menu_key {
            let anchor = page.edit_menu_anchor().map(|r| page.window_rect(r));
            if let (Some(items), Some(r)) = (page.edit_menu(None), anchor) {
                return SettingsKey::EditMenu(items, (r.x + 8.0, r.bottom()));
            }
        }
        let combo_key = page.combo_activation_key(&name, k.mods);
        // Leave the other function keys with the window.
        if matches!(name, KeyName::F(_)) && !combo_key && !menu_key { return SettingsKey::Window; }
        if name == KeyName::Escape && page.cancel_filter_drag() { return SettingsKey::Redraw(false); }
        if !k.repeat && escape_clears_status(&name, &self.status, page.dropdown_open(), page.dedicated_editor_open()) {
            self.status.clear();
            return SettingsKey::Redraw(true);
        }
        if k.repeat && (combo_key || page.repeats_activation(&name)) { return SettingsKey::Taken; }
        SettingsKey::Act(page.key_with_repeat(&name, k.mods, k.text.as_deref(), k.repeat))
    }

    /// What the page did without the window hearing it (a search or a page change flushed a
    /// field: its server write, the note that a refused text was not saved) is handled now.
    fn settings_run_deferred(&mut self, cx: &mut Cx<'_, Msg>) {
        let acts = self.settings_page.as_mut().map(|p| p.take_deferred()).unwrap_or_default();
        for a in acts { self.settings_act(cx, a); }
    }

    /// The text rows' drag past a row's ends scrolls its text on this timer.
    fn settings_text_timer(cx: &mut Cx<'_, Msg>, page: &sp::Page) {
        match page.form.text_scroll_deadline() {
            Some(at) => cx.timer_at(SETTINGS_TEXT_TIMER, at),
            None => { cx.cancel_timer(SETTINGS_TEXT_TIMER); }
        }
    }

    /// The settings view's text timers: a text row's edge scroll, the search field's. True: taken.
    pub(super) fn settings_timer(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> bool {
        let Some(page) = self.settings_page.as_mut() else { return false };
        if page.ai_list_scroll_timer(cx, name) { return true; }
        if name == ASSISTANT_SAVED_TIMER {
            page.ai_feedback.remove(ai_setup::SAVE);
            cx.request_redraw_all();
            return true;
        }
        if let Some(key) = name.strip_prefix(ASSISTANT_CHECK_FEEDBACK_TIMER) {
            if page.expire_ai_feedback(key) { cx.request_redraw_all(); }
            return true;
        }
        if name == SETTINGS_TEXT_TIMER {
            let now = cx.now();
            let moved = cx.gfx().is_some_and(|g| page.form.tick_text_scroll(now, g));
            Self::settings_text_timer(cx, page);
            if moved { cx.request_redraw_all(); }
            return true;
        }
        // the multi-line editor's drag past its ends
        let zoom = page.form_text_scale();
        if let Some(area) = page.lines_area(self.m.text / zoom, cx.scale() * zoom) {
            if let Some(l) = page.lines.as_mut() {
                if l.area.on_timer(cx, area, name).taken() { return true; }
            }
        }
        let r = page.find_rect;
        page.find.on_timer(cx, &mut page.find_input, r, name).taken()
    }

    /// A text row's edit menu at `at`, in the window's menu (its look and shadow); a chosen item is
    /// `Pick::Edit`.
    fn open_edit_menu(&mut self, cx: &mut Cx<'_, Msg>, items: Vec<Item<mdshared_ui::textarea::MenuAction>>, at: (f32, f32)) {
        let items: Vec<MarkedItem<Pick>> = items.into_iter().map(|i| Item {
            id: Pick::Edit(i.id), label: i.label, hint: i.hint, icon: i.icon, enabled: i.enabled, checked: i.checked, checkable: i.checkable, separator_before: i.separator_before,
        }.into()).collect();
        let mut m = Menu::new_marked(items, at.0, at.1, false).min_width(160.0);
        m.set_high_contrast(cx.high_contrast());
        self.edit_menu_pressed = false;
        self.menu = Some(m.into());
        cx.request_redraw_all();
    }

    /// The edit menu's choice, for the text row with the keyboard.
    pub(super) fn settings_edit(&mut self, cx: &mut Cx<'_, Msg>, action: mdshared_ui::textarea::MenuAction) {
        let Some(page) = self.settings_page.as_mut() else { return };
        let a = page.edit_action(action);
        if a != Act::None && a != Act::Unused { self.settings_act(cx, a); }
        cx.request_redraw_all();
    }

    /// Draws the view in the content area.
    pub(super) fn draw_settings(&mut self, p: &mut Painter, f: &Frame, anim: &mut mdshared_ui::anim::Animator) {
        let pal = self.col.pal;
        let m = self.m;
        let side = self.settings_side();
        // a caret only while the keyboard is in Settings
        let caret = self.focus.focused() == Some(Fid::Settings);
        anim.group(super::motion_settings::SETTINGS_GROUP);
        if let Some(page) = self.settings_page.as_mut() {
            // one pane wide: the list and a page take turns (the pane's sidebar, opened by hand, is the list)
            page.single = self.responsive.single && !side;
            if side { page.draw_page(p, &pal, f.content, &m, caret, anim); } else { page.draw(p, &pal, f.content, &m, caret, anim); }
        }
        anim.ungroup();
    }

    /// `settings [open|tab ID|tabs|rows|scroll DY|set N VALUE|press N|close]` for the automation channel.
    pub(super) fn settings_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        let (sub, arg) = rest.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
        if self.signed_out() { return "error signed out".into(); }
        if sub == "open" || self.settings_page.is_none() || self.view != RailItem::Settings {
            if sub != "open" && sub != "tab" { return "error the settings view is not open (settings open)".into(); }
            self.open_settings(cx);
        }
        let page = self.settings_page.as_mut().unwrap();
        let out = match sub {
            "open" | "state" => json!({"tab": page.tab_id(), "store": page.store, "tabs": page.tabs.len(), "popup": page.dropdown_open(), "find": page.find_focus, "search_has_text": !page.find.text().is_empty(), "lines": page.lines.is_some(), "status": self.status}).to_string(),
            "tabs" => page.tabs.iter().map(|t| t.id.clone()).collect::<Vec<_>>().join(" "),
            // `scroll DY`: the page's rows by DY px (positive goes down), as the wheel over them
            "scroll" => match arg.parse::<f32>() {
                Ok(dy) => {
                    let r = page.form.body_rect();
                    page.wheel(r.cx(), r.cy(), dy);
                    cx.request_redraw_all();
                    format!("ok {}", page.form.scroll())
                }
                Err(_) => "usage: settings scroll DY".into(),
            },
            "tab" => if page.open_id(arg) { format!("tab {}", page.tab_id()) } else { format!("error no page {arg}") },
            "rows" => diagnostic_rows(page),
            "ai-key-shown" if page.tab_id() == crate::settings::page::AI => page.row_by_key(crate::settings::page::AI, arg).is_some_and(|i| page.form.is_secret_shown(page.control_id(i))).to_string(),
            "popup" => if page.dropdown_open() { "open".into() } else { "closed".into() },
            // set N on|off|<choice index>|<text>: as the form would report it
            "set" => {
                let (n, v) = arg.split_once(' ').unwrap_or((arg, ""));
                // a row by its number on the page, or by its setting's key (steady across schema edits)
                let idx = n.parse::<usize>().ok().or_else(|| page.rows.iter().position(|r| r.key == n));
                let Some(r) = idx.and_then(|i| page.rows.get(i)).cloned() else { return "error no such row".into() };
                let value = match (r.kind.as_str(), v) {
                    ("toggle" | "rule" | "model" | "account-folder", "on") => mdshared_ui::settings::Value::Bool(true),
                    ("toggle" | "rule" | "account-folder", "off") => mdshared_ui::settings::Value::Bool(false),
                    ("select", i) => match i.parse() { Ok(i) => mdshared_ui::settings::Value::Choice(i), Err(_) => return "error a choice index".into() },
                    ("text" | "password", t) => mdshared_ui::settings::Value::Text(t.to_string()),
                    _ => return "error not a settable row".into(),
                };
                let a = page.apply(page.control_id(idx.unwrap_or(0)), value);
                if let Some(error) = page.field_error(&r.key).map(str::to_string) {
                    self.settings_act(cx, a);
                    return format!("error {error}");
                }
                self.settings_act(cx, a);
                format!("ok {}", self.status)
            }
            // presses the row's control where it is drawn (after a frame); folder controls
            // also accept their key so a probe does not depend on the account's folder order
            "press" => {
                let Some((i, slot)) = probe_press_target(page, arg) else {
                    return "usage: settings press N|KEY".into();
                };
                // an address row: its Edit button (a tag's card: its Edit)
                if let Some(r) = page.rows.get(i).filter(|r| matches!(r.kind.as_str(), "identity" | "account-card" | "tag-card") || r.key.starts_with("folder.")) {
                    let a = Act::Button(r.key.clone());
                    self.settings_act(cx, a);
                    return format!("ok {}", self.status);
                }
                // a control out of view is scrolled to first, as nav does: only a drawn one is pressed
                let Some(r) = page.control_rect_of(i, slot) else {
                    if page.reveal_control_of(i, slot) {
                        cx.request_redraw_all();
                        return "error not in view: scrolled to it, try again after a frame".into();
                    }
                    return "error control is not drawn".into();
                };
                let a = page.press(r.cx(), r.cy(), Mods::default(), 1);
                let b = page.release(r.cx(), r.cy());
                self.settings_act(cx, a);
                self.settings_act(cx, b);
                format!("ok {}", self.status)
            }
            // More accepts the address row number or its key, like press.
            "more" => {
                let Some(i) = arg.parse::<usize>().ok().or_else(|| page.rows.iter().position(|r| r.key == arg)) else {
                    return "usage: settings more N|KEY".into();
                };
                let a = page.open_identity_menu(i);
                if a == Act::None { return "error no overflow menu on that row".into(); }
                self.settings_act(cx, a);
                "ok".into()
            }
            "nav" => {
                // a row out of view is scrolled to first: only a whole, drawn row is pressed
                let Some(i) = arg.parse::<usize>().ok() else { return "usage: settings nav N".into() };
                let Some(r) = page.nav_rect(i) else {
                    page.reveal_nav(i);
                    cx.request_redraw_all();
                    return "error not in view: scrolled to it, try again after a frame".into();
                };
                let a = page.press(r.cx(), r.cy(), Mods::default(), 1);
                self.settings_act(cx, a);
                format!("tab {}", self.settings_page.as_ref().map(|p| p.tab_id().to_string()).unwrap_or_default())
            }
            "close" => { self.settings_act(cx, Act::Close); "ok".into() }
            // lines N: opens row N's editor; lines-set TEXT (\n for a new line); lines-save; lines-cancel
            "lines" => {
                let Some(i) = arg.parse::<usize>().ok().or_else(|| page.row_by_key(page.tab_id(), arg)) else {
                    return "usage: settings lines N|KEY".into();
                };
                let a = page.open_lines(i);
                self.settings_act(cx, a);
                let p = self.settings_page.as_ref().unwrap();
                p.lines.as_ref().map(|l| if crate::ui_types::secret_setting(&l.key) { format!("showing {}", l.label) }
                    else { format!("editing {} {:?}", l.label, l.area.text()) }).unwrap_or_else(|| "error not a multi-line row".into())
            }
            "lines-set" => match page.lines.as_mut() {
                Some(l) => { l.area.set_text(&arg.replace("\\n", "\n")); "ok".into() }
                None => "error no editor open".into(),
            },
            // lines-cancel is the editor's Cancel: a changed text asks first, as the button does
            "lines-save" | "lines-cancel" => {
                let a = if sub == "lines-save" { page.close_lines(true) } else { page.cancel_lines() };
                self.settings_act(cx, a);
                format!("ok {}", self.status)
            }
            // draft: the open multi-line editor's text (never a secret's)
            "draft" => page.lines.as_ref().map(|l| if crate::ui_types::secret_setting(&l.key) { "secret".to_string() } else { format!("{:?}", l.area.text()) })
                .unwrap_or_else(|| "none".into()),
            // test fixtures for a Settings write still on its way (as a slow server's): hold-write
            // counts one, end-write ok|fail ends it as the write's own end does
            "hold-write" => { self.settings_write_started(); format!("ok {}", self.fm.settings_writes) }
            "end-write" => {
                if self.fm.settings_writes == 0 { return "error no write held".into(); }
                if arg == "fail" { self.status = "Not saved: the server refused it.".as_error(); }
                self.settings_write_done(cx, arg != "fail");
                format!("ok {}", self.status)
            }
            // field KEY: the row's control as the form holds it (typing not yet committed
            // included), and whether the keyboard is in it; never a secret's text
            "field" => {
                let Some(i) = page.row_by_key(page.tab_id(), arg) else { return "error no such row".into() };
                let Some(id) = page.form_id(i) else { return "error not a control".into() };
                let secret = page.rows[i].kind == "password" || crate::ui_types::secret_setting(&page.rows[i].key);
                let text = match page.form.value(id) {
                    _ if secret => "secret".to_string(),
                    Some(mdshared_ui::settings::Value::Text(t)) => t,
                    _ => String::new(),
                };
                json!({"text": text, "focused": page.form.focus_id() == Some(id) && !page.find_focus && page.lines.is_none()}).to_string()
            }
            // a demo fixture for the masked addresses section (the demo has no server): three
            // addresses; `busy` marks a change on its way (as a toggle's), `idle` its end, `read`
            // reads the page again (the demo's buttons have no server to reload it). The
            // window's server cache becomes the demo pages' one, as a live session's is, so the
            // section's buttons and fields reach what the page shows.
            "masked-fixture" if self.demo => {
                let Some(srv) = page.srv.clone() else { return "error no demo server pages".into() };
                self.srv = srv.clone();
                let page = self.settings_page.as_mut().unwrap();
                {
                    let mut k = srv.lock().unwrap_or_else(|e| e.into_inner());
                    match arg {
                        "busy" => k.masked_busy = true,
                        "idle" => k.masked_busy = false,
                        // the page read again, as a live session's after every button
                        "read" => {}
                        _ => {
                            k.masked = (0..3).map(|i| crate::masked::Masked { id: format!("m{i}"), email: format!("m{i}@mask.example.test"),
                                for_domain: None, description: Some(format!("Shop {i}")), enabled: true }).collect();
                            (k.masked_state, k.masked_shown) = (1, true);
                        }
                    }
                }
                // the fixture is what the server answered
                page.server_ready = true;
                page.load();
                "ok".into()
            }
            // About's Restart to update, as its button (the demo has no update: its error says so)
            "restart-update" => { self.settings_button(cx, "desktop.update.restart"); format!("ok {}", self.status) }
            // search TEXT: as typed in "Search settings"
            "search" => {
                page.find.field_mut().set_text(arg);
                page.search(arg);
                self.settings_server_load();
                self.settings_run_deferred(cx);
                let Some(page) = self.settings_page.as_mut() else { return "error the settings view closed".into() };
                let shown: Vec<String> = page.shown().iter().map(|&i| page.tabs[i].id.clone()).collect();
                format!("tab {} shown {}", page.tab_id(), shown.join(" "))
            }
            _ => "usage: settings open|state|tabs|tab ID|rows|set N VALUE|press N|nav N|search TEXT|lines N|lines-set TEXT|lines-save|lines-cancel|close".into(),
        };
        cx.request_redraw_all();
        out
    }
}

fn diagnostic_rows(page: &sp::Page) -> String {
    page.rows.iter().enumerate().map(|(i, r)| format!("{i} {} {} {} {}", r.kind, if r.key.is_empty() { "-" } else { &r.key },
        match r.kind.as_str() {
            _ if r.kind == "password" || crate::ui_types::secret_setting(&r.key) => String::new(),
            "toggle" | "model" | "account-folder" => r.on.to_string(),
            "select" => r.options.get(r.index as usize).cloned().unwrap_or_default(),
            // Typed and refused, not the saved value.
            _ if page.refused_text(&r.key).is_some() => format!("refused:{}", r.text),
            _ => r.text.clone(),
        }, r.label)).collect::<Vec<_>>().join(" | ")
}

/// Whether the question about `editor` is the template editor's (its Save is the template's).
fn template_target(editor: &sp::InlineEditorTarget) -> bool {
    matches!(editor, sp::InlineEditorTarget::CloseForm { save: "server.tpl.create", .. } | sp::InlineEditorTarget::ReplaceForm { save: "server.tpl.create", .. })
}

/// What goes on after the discard question of a discard-only form (`Ask::SettingsDiscard`).
#[derive(Debug, PartialEq, Eq)]
pub(super) enum DiscardNext {
    /// Kept editing, or the account changed meanwhile.
    Nothing,
    /// The press that asked (the form's Cancel, a new setup, another key picked).
    Press(String),
    /// The leave that asked, and whether it was asked from any view.
    Leave(SettingsLeave, bool),
    /// The account change that asked (switching, adding, signing out, removing).
    Account,
}

/// Reports a Settings write as done when it goes: with the job's own outcome once the job ran
/// ([`answered`](Self::answered)), as failed when it never finished (a panicking job). The job's
/// closure owns it, so the report comes after the job and never before.
pub(super) struct WriteEnds { ok: bool, report: Option<Box<dyn FnOnce(bool) + Send>> }

impl WriteEnds {
    pub(super) fn reporting(report: impl FnOnce(bool) + Send + 'static) -> WriteEnds { WriteEnds { ok: false, report: Some(Box::new(report)) } }
    fn answered(&mut self, ok: bool) { self.ok = ok; }
}

impl Drop for WriteEnds {
    fn drop(&mut self) { if let Some(report) = self.report.take() { report(self.ok); } }
}

/// A Settings server write on the write queue: the job, then the page's server `parts` read
/// again (what the server has now); `then` gets the job's result, and `ends` reports it done.
pub(super) fn queue_settings_write(
    job: Box<dyn FnOnce(&jmap::Client, &crate::server_settings::Shared) -> Result<(), String> + Send>,
    c: Arc<jmap::Client>, srv: crate::server_settings::Shared, parts: Vec<&'static str>, mut ends: WriteEnds,
    then: impl FnOnce(Result<(), String>) + Send + 'static,
) {
    server_queue(Box::new(move || {
        let r = job(&c, &srv);
        load_parts(&parts, &c, &srv);
        ends.answered(r.is_ok());
        then(r);
    }));
}

/// Runs server writes one at a time, in the order they were made, on one worker.
/// Reads the server parts of a page one after the other (`server_settings::load` each); the
/// page's error line is the first part's failure. Answers whether every part was read.
fn load_parts(parts: &[&str], c: &jmap::Client, srv: &crate::server_settings::Shared) -> bool {
    let mut first = String::new();
    for part in parts {
        crate::server_settings::load(part, c, srv);
        let e = srv.lock().unwrap_or_else(|e| e.into_inner()).error.clone();
        if first.is_empty() { first = e; }
    }
    let mut k = srv.lock().unwrap_or_else(|e| e.into_inner());
    if k.error.is_empty() { k.error = first; }
    k.error.is_empty()
}

pub(super) fn server_queue(job: Box<dyn FnOnce() + Send>) {
    static QUEUE: std::sync::OnceLock<std::sync::Mutex<std::sync::mpsc::Sender<Box<dyn FnOnce() + Send>>>> = std::sync::OnceLock::new();
    let q = QUEUE.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
        std::thread::spawn(move || {
            for job in rx {
                // a job that panics is reported; the worker goes on with the next one
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
                    post::hop(|sh, cx| {
                        sh.status = "A server change failed with an internal error: it was not saved.".as_error();
                        cx.request_redraw_all();
                    });
                }
            }
        });
        std::sync::Mutex::new(tx)
    });
    let _ = q.lock().unwrap_or_else(|e| e.into_inner()).send(job);
}

/// The quiet notice for a downloaded update ("Restart to update" on its toast), said once per
/// version (`announced`), and not while another line with an action is on screen.
/// `ready`: an update is downloaded and nobody chose to install it at the next start already.
pub(super) fn update_ready_notice(announced: &mut String, ready: bool, version: &str) -> Option<Status> {
    if !ready || version.is_empty() || announced == version { return None; }
    *announced = version.to_string();
    Some(Status::info(format!("mdmail {version} is ready to install.")).with_action(super::status::StatusAction::Restart))
}


/// Where the Trusted Senders address book's background steps end (on the UI thread): what to tell
/// the user, the open message's images decided again (the book read or the switch turned off
/// changes who is trusted), and the Privacy page drawn again from the book as read (unless
/// something is being typed).
pub(super) fn trustbook_done() -> crate::trustbook::Finished {
    let session = crate::trustbook::generation();
    Arc::new(move |msg: Option<Result<String, String>>| {
        post::hop(move |sh, cx| {
            if crate::trustbook::generation() != session { return; }
            if let Some(t) = msg { sh.status = match t { Ok(t) => Status::success(t), Err(t) => Status::warning(t) }; }
            if crate::redecide_remote() { sh.show_page(); }
            sh.refresh_banners();
            if let Some(p) = sh.settings_page.as_mut().filter(|p| p.tab_id() == crate::settings::page::PRIVACY && !p.busy_typing()) { p.load(); }
            cx.request_redraw_all();
        });
    })
}
#[cfg(test)]
mod tests {
    #[test]
    fn settings_rows_diagnostic_masks_every_password_row() {
        use super::*;
        use crate::ui_types::SettingRow;
        let mut page = sp::Page::new(false, settings::Account::default());
        for (key, value, kind) in [
            ("ai.key", "assistant-fixture", "password"),
            ("server.sec.client.secret", "client-fixture", "password"),
            ("server.sec.pw.cur", "account-fixture", "password"),
            ("server.sec.shown", "created-fixture", "details"),
            (crate::security::TOTP_SECRET_KEY, "totp-fixture", "details"),
            (crate::security::TOTP_URI_KEY, "uri-fixture", "details"),
            (crate::security::QR_KEY, "qr-fixture", "details"),
            ("server.sec.totp.code", "code-fixture", "text"),
            ("server.sec.pw.otp", "password-code-fixture", "text"),
            ("server.sec.client.id", "visible-client-id", "text"),
        ] {
            page.rows.push(SettingRow { kind: kind.into(), key: key.into(), text: value.into(), ..Default::default() });
        }
        let output = diagnostic_rows(&page);
        assert!(!output.contains("fixture"), "{output}");
        assert!(output.contains("password server.sec.client.secret"));
        assert!(output.contains("visible-client-id"));
    }

    #[test]
    fn a_refused_field_returns_a_notice_when_leaving_settings() {
        use super::*;
        let _scope = settings::CacheScope::new();
        let mut shell = Shell::new(true);
        let mut page = sp::Page::new(false, settings::Account::default());
        assert!(page.open_id(settings::page::RETENTION));
        let row = page.row_by_key(settings::page::MESSAGE_LIST, "retentionTrashDays").unwrap();
        assert_eq!(page.apply(row as u32, mdshared_ui::settings::Value::Text("abc".into())), Act::Redraw);
        shell.settings_page = Some(page);
        let notice = shell.leave_settings_notice().expect("the refused value is reported");
        assert_eq!(notice.text(), "Trash retention (days) was not saved: Enter a whole number of days, or leave it empty.");
        assert!(shell.leave_settings_notice().is_none(), "the notice is consumed once");
    }

    #[test]
    fn fixloop_set01_every_repair_initializes_remember_me() {
        let repair = include_str!("settings_view.rs").split("fn repair_account_row(").nth(1).unwrap().split("\n    }").next().unwrap();
        assert!(repair.contains("!account.login.sign_again"));
    }

    #[test]
    fn fixloop_set05_manage_accounts_dismisses_repair_before_opening_account() {
        let manage = include_str!("settings_view.rs").split("fn manage_accounts(").nth(1).unwrap().split("\n    }").next().unwrap();
        assert!(manage.find("add_account_back").is_some_and(|end| end < manage.find("open_settings").unwrap()));
        assert!(manage.contains("repair_login"));
    }

    /// A shell in Settings showing `page`, the keyboard on it.
    fn shell_showing(page: super::sp::Page) -> super::Shell {
        use super::*;
        let mut sh = Shell::new(true);
        sh.session = Session::Demo { account: 0 };
        sh.settings_page = Some(page);
        sh.view = RailItem::Settings;
        sh.focus.focus(Fid::Settings);
        sh
    }

    /// The labels of the window's open menu.
    fn menu_labels(sh: &super::Shell) -> Vec<String> {
        sh.menu.as_ref().expect("a menu is open").root().items.iter().map(|i| i.label.replace('&', "")).collect()
    }

    /// Review blocker: on a focused filter or calendar card Shift+F10, and the Menu key the
    /// window turns into it, reach the page through the window's key dispatcher and open the
    /// row's ⋯ menu (the window kept every function key that was not a combo's, so both did
    /// nothing).
    #[test]
    fn shift_f10_and_the_menu_key_open_a_focused_filter_or_calendar_cards_menu() {
        use super::*;
        let _scope = settings::CacheScope::new();
        let shift_f10 = KeyPress { name: Some(KeyName::F(10)), mods: Mods { shift: true, ..Mods::default() }, text: None, repeat: false };
        let Event::Key(menu_key) = super::super::menu_key_as_shift_f10(Event::MenuKey { mods: Mods::default(), repeat: false }) else { panic!("not a key") };
        let mut filters = sp::test_pages::page(settings::page::FILTERS);
        sp::test_pages::lay_out(&mut filters);
        let rule = filters.rows.iter().find(|r| r.kind == "rule").map(|r| r.key.clone()).expect("a filter card");
        let filter_menu = ["Move up", "Move down", "Delete filter\u{2026}"];
        let calendar_menu = ["Default reminders\u{2026}", "Change colour\u{2026}", "Set as default", "Move up", "Move down", "Delete calendar\u{2026}"];
        for (page_id, card, labels) in [(settings::page::FILTERS, rule.as_str(), &filter_menu[..]), (settings::page::CALENDAR, "calset:b", &calendar_menu[..])] {
            for (what, key) in [("Shift+F10", &shift_f10), ("the Menu key", &menu_key)] {
                let mut page = sp::test_pages::page(page_id);
                sp::test_pages::focus(&mut page, card);
                let mut sh = shell_showing(page);
                let SettingsKey::Act(act) = sh.settings_key(key) else { panic!("{page_id} {what}: the window kept the key") };
                let Act::Button(more) = act else { panic!("{page_id} {what}: {act:?}") };
                assert!(sh.menu.is_none());
                assert!(sh.settings_row_menu(&more, false), "{page_id} {what}: {more} opens the row's menu");
                assert_eq!(menu_labels(&sh), labels, "{page_id} {what}");
                // a held key opens it once
                let mut held = key.clone();
                held.repeat = true;
                assert!(!matches!(sh.settings_key(&held), SettingsKey::Act(Act::Button(_)) | SettingsKey::Window), "{page_id} {what}: held");
            }
        }
    }

    fn ctrl_s() -> super::KeyPress {
        use super::*;
        KeyPress { name: Some(KeyName::Char('s')), mods: Mods { ctrl: true, ..Mods::default() }, text: None, repeat: false }
    }

    /// Ctrl+S through the window's key dispatcher, the keyboard on row `focus` of `page`: the act.
    fn ctrl_s_on(page: super::Page, focus: &str) -> (super::Shell, super::Act) {
        use super::*;
        let mut page = page;
        sp::test_pages::focus(&mut page, focus);
        let mut sh = shell_showing(page);
        let SettingsKey::Act(act) = sh.settings_key(&ctrl_s()) else { panic!("{focus}: Ctrl+S did not reach the page") };
        (sh, act)
    }

    /// Review blocker: Ctrl+S in every form a page can show is that form's own commit, the
    /// keyboard in one of its fields or on its footer, as its commit's press is (encryption at
    /// rest was missing: Ctrl+S did nothing there, or created the masked address open beside
    /// it).
    #[test]
    fn ctrl_s_in_every_footer_form_is_its_own_commit() {
        use super::*;
        use mdshared_ui::settings::Slot;
        let _scope = settings::CacheScope::new();
        let forms = sp::test_pages::ended_forms();
        assert!(forms.len() >= 15);
        for (name, commit, _) in forms {
            let open = || {
                let mut p = sp::test_pages::ended_form(name);
                sp::test_pages::name_credential(&mut p, commit);
                // a calendar is made only with a name
                if name == "calendar" {
                    let field = p.rows.iter().find(|r| r.kind == "text").map(|r| r.key.clone()).expect("the name field");
                    sp::test_pages::type_into(&mut p, &field, "Gym");
                }
                sp::test_pages::lay_out(&mut p);
                p
            };
            let pressed = sp::test_pages::press_footer(&mut open(), commit, Slot::Button);
            assert!(!matches!(pressed, Act::None | Act::Redraw | Act::Unused | Act::Say(_)), "{name}: its commit acts: {pressed:?}");
            let field = sp::test_pages::field_of(&open(), commit).unwrap_or_else(|| panic!("{name}: no field"));
            for focus in [field.as_str(), commit] {
                let (_, act) = ctrl_s_on(open(), focus);
                assert_eq!(act, pressed, "{name}: Ctrl+S on {focus}");
            }
        }
    }

    /// Review blocker: with several forms open on one page, the keyboard decides which one
    /// Ctrl+S saves: Security with all its forms open, Out of office with its template picker,
    /// its typed message (the reply switched meanwhile) and a typed forwarding address.
    #[test]
    fn ctrl_s_saves_the_form_the_keyboard_is_in_among_several_open() {
        use super::*;
        let _scope = settings::CacheScope::new();
        let security = || {
            let mut p = sp::test_pages::ended_form("encryption");
            let cache = p.srv.clone().unwrap();
            for open in ["server.sec.app.new", "server.sec.key.new", "server.masked.new", "server.sec.pw.open", "server.sec.totp.start"] {
                assert!(crate::server_settings::button(open, &cache).is_none(), "{open} opens on the page");
            }
            p.load();
            sp::test_pages::name_credential(&mut p, "server.sec.app.create");
            sp::test_pages::name_credential(&mut p, "server.sec.key.create");
            p
        };
        for (field, commit) in [("server.sec.app.desc", "server.sec.app.create"), ("server.sec.key.desc", "server.sec.key.create"),
            ("server.masked.newsite", "server.masked.create"), ("server.sec.pw.cur", "server.sec.pw.change"),
            ("server.sec.totp.code", "server.sec.totp.confirm"), ("server.sec.enc.append", "server.sec.enc.enable"),
            ("server.sec.enc.spam", "server.sec.enc.enable"), ("server.sec.enc.enable", "server.sec.enc.enable")] {
            let (_, act) = ctrl_s_on(security(), field);
            assert_eq!(act, Act::Button(commit.into()), "Security: Ctrl+S on {field}");
        }
        // encryption's Turn on… asks first, as its press does: the window's careful question
        let (mut sh, act) = ctrl_s_on(security(), "server.sec.enc.append");
        let Act::Button(key) = act else { unreachable!() };
        let masked = sh.settings_page.as_ref().unwrap().srv.as_ref().unwrap().lock().unwrap().masked.len();
        assert!(sh.ask_settings_confirm(&key), "asked");
        let Some(super::super::folder_menu::Ask::SettingsConfirm { title, action, .. }) = sh.fm.ask.clone() else { panic!("the careful question: {:?}", sh.fm.ask) };
        assert_eq!((title.as_str(), action), ("Turn on encryption at rest?", "Turn on"));
        assert_eq!(sh.settings_page.as_ref().unwrap().srv.as_ref().unwrap().lock().unwrap().masked.len(), masked, "no masked address made");
        // the window's press of a button asks before anything runs
        let view = include_str!("settings_view.rs");
        let button = view.split("pub(super) fn settings_button(").nth(1).unwrap().split('\n').nth(1).unwrap();
        assert!(button.contains("self.ask_settings_delete(key) || self.ask_settings_confirm(key)"), "{button}");

        // Out of office: the picker, the message typed while the reply switched, a forwarding address
        let vacation = || {
            let mut p = sp::test_pages::ended_form("out-of-office template");
            let cache = p.srv.clone().unwrap();
            assert!(crate::server_settings::edit("server.vacation.subject", &json!("Back Monday"), &cache).is_none());
            let on = cache.lock().unwrap().vacation.as_ref().unwrap()["isEnabled"] == true;
            let _ = crate::server_settings::edit("server.vacation.isEnabled", &json!(!on), &cache);
            let _ = crate::server_settings::edit("server.vacation.forwardTo", &json!("desk@example.com"), &cache);
            p.load();
            p
        };
        for (field, commit) in [("server.vacation.template", "server.vacation.useTemplate"), ("server.vacation.subject", "server.vacation.saveMessage"),
            ("server.vacation.saveMessage", "server.vacation.saveMessage"), ("server.vacation.discardMessage", "server.vacation.saveMessage"),
            ("server.vacation.saveAndSwitch", "server.vacation.saveAndSwitch"), ("server.vacation.forwardTo", "server.vacation.forwardSave")] {
            let (sh, act) = ctrl_s_on(vacation(), field);
            assert_eq!(act, Act::Button(commit.into()), "Out of office: Ctrl+S on {field}");
            if commit == "server.vacation.useTemplate" {
                let mut sh = sh;
                let p = sh.settings_page.as_mut().unwrap();
                p.load();
                assert!(p.rows.iter().all(|r| r.key != commit), "the picker closes, as its Use template does");
            }
        }
    }

    /// A fake server that records every call it is sent and answers `answer(method)`.
    fn recording_server(answer: fn(&str) -> serde_json::Value) -> (crate::jmap::Client, std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>) {
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = log.clone();
        let mut client = crate::jmap::Client::fake("https://mail.example.test", "A",
            &["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail", "urn:ietf:params:jmap:submission"], move |calls| {
                Ok(calls.as_array().unwrap().iter().map(|c| {
                    kept.lock().unwrap().push(c.clone());
                    let m = c[0].as_str().unwrap_or("");
                    serde_json::json!([m, answer(m), c[2]])
                }).collect())
            });
        client.session["accounts"]["A"]["accountCapabilities"][crate::security::CAPABILITIES[0]] = serde_json::json!({});
        (client, log)
    }

    /// The page's typing queued by a key (`take_deferred`), applied as the window applies it.
    fn apply_typing(sh: &mut super::Shell) {
        let page = sh.settings_page.as_mut().unwrap();
        let cache = page.srv.clone().unwrap();
        for act in page.take_deferred() {
            let super::Act::Server(key, value) = act else { panic!("not an edit: {act:?}") };
            let _ = crate::server_settings::edit(&key, &value, &cache);
        }
    }

    /// Review A6: a footer's commit, by its press or Ctrl+S, goes all the way: the page's check,
    /// the window's question where it asks one, and the request the server is sent, for an app
    /// password, an address and turning on encryption at rest (a template's: the template tests).
    #[test]
    fn a_footers_commit_reaches_its_check_question_and_server_request() {
        use super::*;
        use mdshared_ui::settings::Slot;
        let _scope = settings::CacheScope::new();
        // an app password: a name first (said on the page), then one create with that name
        let mut page = sp::test_pages::ended_form("app password");
        assert_eq!(sp::test_pages::press_footer(&mut page, "server.sec.app.create", Slot::Button), Act::Say("Enter a name to create it.".into()));
        let cache = page.srv.clone().unwrap();
        sp::test_pages::type_into(&mut page, "server.sec.app.desc", "Laptop");
        let (client, log) = recording_server(|m| if m == "x:AppPassword/set" { json!({"created": {"new": {"id": "ap1", "secret": "s3cret-value"}}}) } else { json!({}) });
        cache.lock().unwrap().sec.owner = client.state_key();
        let (mut sh, act) = ctrl_s_on(page, "server.sec.app.desc");
        assert_eq!(act, Act::Button("server.sec.app.create".into()));
        apply_typing(&mut sh);
        assert!(!sh.ask_settings_delete("server.sec.app.create") && !sh.ask_settings_confirm("server.sec.app.create"), "nothing to ask");
        crate::server_settings::button("server.sec.app.create", &cache).expect("a server job")(&client, &cache).expect("created");
        let calls = log.lock().unwrap().clone();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!((calls[0][0].as_str(), &calls[0][1]["create"]["new"]["description"]), (Some("x:AppPassword/set"), &json!("Laptop")));
        assert_eq!(cache.lock().unwrap().sec.shown.as_ref().map(|s| s.secret.as_str()), Some("s3cret-value"), "shown once");

        // an address: a bad email is refused with its reason and nothing sent; a good one is created
        let mut page = sp::test_pages::ended_form("address");
        let cache = page.srv.clone().unwrap();
        sp::test_pages::type_into(&mut page, "server.ident.f.email", "not-an-address");
        let (client, log) = recording_server(|m| if m == "Identity/set" { json!({"created": {"new-identity": {"id": "i9"}}}) } else { json!({}) });
        cache.lock().unwrap().owner = client.state_key();
        let (mut sh, act) = ctrl_s_on(page, "server.ident.f.email");
        assert_eq!(act, Act::Button("server.ident.save".into()));
        apply_typing(&mut sh);
        assert!(!sh.ask_settings_delete("server.ident.save") && !sh.ask_settings_confirm("server.ident.save"));
        let refused = crate::server_settings::button("server.ident.save", &cache).expect("the refusal")(&client, &cache);
        assert!(refused.as_ref().is_err_and(|e| !e.is_empty()), "{refused:?}");
        assert!(log.lock().unwrap().is_empty(), "nothing sent");
        let _ = crate::server_settings::edit("server.ident.f.email", &json!("robin@example.com"), &cache);
        crate::server_settings::button("server.ident.save", &cache).expect("the save")(&client, &cache).expect("created");
        let calls = log.lock().unwrap().clone();
        let set: Vec<_> = calls.iter().filter(|c| c[0] == "Identity/set").collect();
        assert_eq!(set.len(), 1, "{calls:?}");
        assert_eq!(set[0][1]["create"]["new-identity"]["email"], "robin@example.com");

        // encryption at rest: Ctrl+S asks the careful question; its answer sends the setting
        let page = sp::test_pages::ended_form("encryption");
        let cache = page.srv.clone().unwrap();
        let (client, log) = recording_server(|m| if m == "x:AccountSettings/set" { json!({"updated": {"singleton": null}}) } else { json!({}) });
        cache.lock().unwrap().sec.owner = client.state_key();
        let (mut sh, act) = ctrl_s_on(page, "server.sec.enc.append");
        let Act::Button(key) = act else { panic!("{act:?}") };
        assert!(sh.ask_settings_confirm(&key), "asked first");
        assert!(log.lock().unwrap().is_empty(), "nothing sent before the answer");
        let job = crate::security::confirmed_button(&mut cache.lock().unwrap().sec, "enc.enable").expect("the answer's job");
        job(&client, &cache).expect("turned on");
        let calls = log.lock().unwrap().clone();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0][0], "x:AccountSettings/set");
        assert_eq!(calls[0][1]["update"]["singleton"]["encryptionAtRest"]["publicKey"], "k1");
    }

    /// Escape through the window's key dispatcher: the act.
    fn escape_in(sh: &mut super::Shell) -> super::Act {
        use super::*;
        let escape = KeyPress { name: Some(KeyName::Escape), mods: Mods::default(), text: None, repeat: false };
        match sh.settings_key(&escape) { SettingsKey::Act(act) => act, _ => panic!("Escape did not reach the page") }
    }

    /// Review: Escape on the server forms (Account's address, Change password, Two-step, New app
    /// password, New API key, Turn on encryption, New masked address, Out of office's template
    /// picker) is their footer's Cancel: after it puts back text being typed, a second Escape
    /// cancels (it did nothing). A clean form closes; a changed one asks Save / Discard /
    /// Cancel where its Cancel does (the address, the masked address).
    #[test]
    fn escape_is_the_footers_cancel_on_every_server_form() {
        use super::*;
        use super::super::folder_menu::Ask;
        let _scope = settings::CacheScope::new();
        let forms = [("address", "server.ident.f.name", "server.ident.save", "server.ident.cancel"),
            ("password", "server.sec.pw.cur", "server.sec.pw.change", "server.sec.pw.cancel"),
            ("two-step sign-in", "server.sec.totp.code", "server.sec.totp.confirm", "server.sec.totp.cancel"),
            ("two-step sign-in off", "server.sec.totp.code", "server.sec.totp.disable", "server.sec.totp.cancel"),
            ("app password", "server.sec.app.desc", "server.sec.app.create", "server.sec.app.cancel"),
            ("API key", "server.sec.key.desc", "server.sec.key.create", "server.sec.key.cancel"),
            ("encryption", "server.sec.enc.append", "server.sec.enc.enable", "server.sec.enc.cancel"),
            ("masked address", "server.masked.newsite", "server.masked.create", "server.masked.cancel")];
        for (name, field, commit, cancel) in forms {
            for focus in [field, commit] {
                // clean: its Cancel, which closes it
                let mut page = sp::test_pages::ended_form(name);
                sp::test_pages::focus(&mut page, focus);
                let mut sh = shell_showing(page);
                assert_eq!(escape_in(&mut sh), Act::Button(cancel.into()), "{name}: Escape on {focus}");
                let page = sh.settings_page.as_mut().unwrap();
                assert!(page.form_replacing(cancel).is_none(), "{name}: nothing typed, nothing asked");
                assert!(crate::server_settings::button(cancel, page.srv.as_ref().unwrap()).is_none());
                page.load();
                assert!(page.row_by_key(page.tab_id(), commit).is_none(), "{name}: closed");
            }
            // typing: the first Escape puts the text back, the second is Cancel
            if field.ends_with("append") { continue; }
            let mut page = sp::test_pages::ended_form(name);
            sp::test_pages::type_into(&mut page, field, "Robin");
            let mut sh = shell_showing(page);
            assert_eq!(escape_in(&mut sh), Act::Redraw, "{name}: the typing goes");
            assert!(sh.settings_page.as_ref().unwrap().rows.iter().any(|r| r.key == field && r.text != "Robin"));
            assert_eq!(escape_in(&mut sh), Act::Button(cancel.into()), "{name}: then Cancel");
        }
        // a changed address or masked address: Escape asks Save / Discard / Cancel, as Cancel does
        for (name, field, cancel) in [("address", "server.ident.f.name", "server.ident.cancel"), ("masked address", "server.masked.newsite", "server.masked.cancel")] {
            let mut page = sp::test_pages::ended_form(name);
            let cache = page.srv.clone().unwrap();
            let _ = crate::server_settings::edit(field, &json!("Robin"), &cache);
            page.load();
            sp::test_pages::focus(&mut page, field);
            let mut sh = shell_showing(page);
            assert_eq!(escape_in(&mut sh), Act::Button(cancel.into()), "{name}");
            let target = sh.settings_page.as_ref().unwrap().form_replacing(cancel).unwrap_or_else(|| panic!("{name}: changed, so its Cancel asks"));
            sh.ask_replace_settings_editor(target);
            assert!(matches!(sh.fm.ask, Some(Ask::SaveEditor(_))), "{name}: {:?}", sh.fm.ask);
        }
        // the keyboard outside every form, one open: its Cancel; two open: nothing to choose
        let mut page = sp::test_pages::ended_form("address");
        let outside = page.rows.iter().find(|r| r.key.starts_with("server.ident.edit:")).map(|r| r.key.clone()).expect("an address row");
        sp::test_pages::focus(&mut page, &outside);
        assert_eq!(escape_in(&mut shell_showing(page)), Act::Button("server.ident.cancel".into()), "the one open form");
        let mut page = sp::test_pages::ended_form("app password");
        assert!(crate::server_settings::button("server.sec.key.new", page.srv.as_ref().unwrap()).is_none());
        page.load();
        sp::test_pages::focus(&mut page, "server.sec.pk.desc");
        assert!(!matches!(escape_in(&mut shell_showing(page)), Act::Button(_)), "in a form without a footer: no Cancel");
        // Out of office's template picker: its Cancel closes it on the page
        let mut page = sp::test_pages::ended_form("out-of-office template");
        sp::test_pages::focus(&mut page, "server.vacation.template");
        let mut sh = shell_showing(page);
        assert_eq!(escape_in(&mut sh), Act::Redraw);
        let page = sh.settings_page.as_mut().unwrap();
        page.load();
        assert!(page.rows.iter().all(|r| r.key != "server.vacation.useTemplate"), "the picker closed");
    }

    /// The automation's `settings press KEY` on a form: its commit key presses the footer's
    /// commit and its Cancel key the footer's Cancel, as the pointer does (windows_shell: the
    /// Cancel keys were no rows any more, and a commit's press landed between its footer's two
    /// buttons, pressing nothing).
    #[test]
    fn the_automations_press_reaches_a_footers_commit_and_its_cancel_by_their_keys() {
        use super::*;
        use crate::ui::settings_page::folders::Editor;
        let _scope = settings::CacheScope::new();
        let press = |page: &mut Page, key: &str| -> Act {
            // laid out as the window shows it (a long help adds rows)
            sp::test_pages::lay_out(page);
            let (i, slot) = probe_press_target(page, key).unwrap_or_else(|| panic!("{key}: no target"));
            if page.control_rect_of(i, slot).is_none() {
                assert!(page.reveal_control_of(i, slot), "{key}: scrolled to");
                sp::test_pages::lay_out(page);
            }
            let r = page.control_rect_of(i, slot).unwrap_or_else(|| panic!("{key}: drawn"));
            let a = page.press(r.cx(), r.cy(), Mods::default(), 1);
            let b = page.release(r.cx(), r.cy());
            if matches!(b, Act::None | Act::Redraw) { a } else { b }
        };
        for (form, key) in [("filter", "server.rule.close"), ("filter", "server.rule.save"), ("masked address", "server.masked.cancel"),
            ("app password", "server.sec.app.cancel"), ("address", "server.ident.cancel")] {
            let mut page = sp::test_pages::ended_form(form);
            assert_eq!(press(&mut page, key), Act::Button(key.into()), "{form}: {key}");
        }
        // a folder's or a tag's Save: its footer's commit
        let mut page = sp::test_pages::page(settings::page::FOLDERS);
        assert!(page.folders_editor(Editor::RenameFolder { id: "p".into(), name: "Projects".into() }, "server.folder.rename:p"));
        page.load();
        assert_eq!(press(&mut page, sp::folders::SAVE), Act::Button(sp::folders::SAVE.into()));
        assert!(probe_press_target(&page, "no.such.key").is_none(), "an unknown key is the usage");
    }

    /// A shell in Settings on Out of office, the reply read into the server cache.
    /// Review round 6, B1: the window closes a saved template's editor only after the page was
    /// read again, and not while it holds typing (`settings_settle_template`, after the job).
    #[test]
    fn b1_the_window_closes_a_saved_template_only_without_typing() {
        use super::*;
        let _scope = settings::CacheScope::new();
        let server = || crate::jmap::Client::fake("https://mail.example.test", "A",
            &["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail", "urn:ietf:params:jmap:metadata"], |calls| {
                Ok(calls.as_array().unwrap().iter().map(|c| {
                    let m = c[0].as_str().unwrap_or("");
                    json!([m, if m == "Mailbox/get" { json!({"list": [{"id": "mb1", "name": "Inbox", "role": "inbox"}]}) } else { json!({"updated": {"mb1": null}}) }, c[2]])
                }).collect())
            });
        for typing in [true, false] {
            let mut page = sp::test_pages::ended_form("template");
            let cache = page.srv.clone().unwrap();
            assert!(crate::server_settings::edit("server.tpl.name", &json!("Weekly"), &cache).is_none());
            page.load();
            let mut sh = shell_showing(page);
            sh.srv = cache.clone();
            crate::server_settings::button("server.tpl.create", &cache).expect("the Save")(&server(), &cache).expect("created");
            if typing { sp::test_pages::type_into(sh.settings_page.as_mut().unwrap(), "server.tpl.subject", "Status"); }
            assert_eq!(sh.settings_settle_template(), !typing, "typing={typing}");
            let k = cache.lock().unwrap();
            assert_eq!(k.tpl_open, typing, "typing={typing}");
        }
    }

    /// The template server of the template tests: every write goes through.
    fn template_server() -> crate::jmap::Client {
        use serde_json::json;
        crate::jmap::Client::fake("https://mail.example.test", "A",
            &["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail", "urn:ietf:params:jmap:metadata"], |calls| {
                Ok(calls.as_array().unwrap().iter().map(|c| {
                    let m = c[0].as_str().unwrap_or("");
                    json!([m, if m == "Mailbox/get" { json!({"list": [{"id": "mb1", "name": "Inbox", "role": "inbox"}]}) } else { json!({"updated": {"mb1": null}}) }, c[2]])
                }).collect())
            })
    }

    /// Review round 7: a template the server stores differently from the form (a name and a
    /// category with spaces around them trimmed, an HTML body the sanitiser cleans) closes once
    /// saved, with no unsaved question afterwards and no earlier failure left on it: the form
    /// takes the stored template as its saved state. It stayed open and unsaved for good. Typing
    /// that reached the form while the save was on its way is kept, as typed.
    #[test]
    fn r7_a_template_stored_differently_from_its_form_closes_cleanly_once_saved() {
        use super::*;
        let _scope = settings::CacheScope::new();
        let cases: [(&str, &[(&str, serde_json::Value)]); 2] = [
            ("spaces", &[("server.tpl.name", json!("Weekly ")), ("server.tpl.category", json!(" Ops "))]),
            ("HTML", &[("server.tpl.name", json!("Weekly")), ("server.tpl.html", json!(true)),
                ("server.tpl.body", json!("<p>Hi <b>there</b></p><script>alert(1)</script>"))]),
        ];
        for (case, fields) in cases {
            for typed_meanwhile in [false, true] {
                let what = format!("{case}: typed meanwhile={typed_meanwhile}");
                let mut page = sp::test_pages::ended_form("template");
                let cache = page.srv.clone().unwrap();
                cache.lock().unwrap().tpl_error = "This template is too big for the server.".into();
                for (field, value) in fields { assert!(crate::server_settings::edit(field, value, &cache).is_none(), "{what}"); }
                page.load();
                let mut sh = shell_showing(page);
                sh.srv = cache.clone();
                let login = sh.rec_account();
                sh.settings_page.as_mut().unwrap().login = Some(login);
                let job = crate::server_settings::button("server.tpl.create", &cache).expect("the Save");
                if typed_meanwhile { assert!(crate::server_settings::edit("server.tpl.subject", &json!("Status"), &cache).is_none()); }
                job(&template_server(), &cache).expect("created");
                {
                    let k = cache.lock().unwrap();
                    let stored = k.templates.iter().find(|t| t["name"] == "Weekly").unwrap_or_else(|| panic!("{what}: stored trimmed"));
                    if case == "HTML" { assert!(!stored["body"].as_str().unwrap().contains("script"), "{what}: the body was cleaned"); }
                    else { assert_eq!(stored["category"], "Ops", "{what}"); }
                    assert!(k.tpl_error.is_empty(), "{what}: no earlier failure left: {}", k.tpl_error);
                }
                let closed = sh.settings_settle_template();
                let k = cache.lock().unwrap();
                if typed_meanwhile {
                    // its typing kept as typed: still open and unsaved
                    assert!(!closed && k.tpl_open, "{what}");
                    assert_eq!((k.tpl_subject.as_str(), k.tpl_name.as_str()), ("Status", fields[0].1.as_str().unwrap()), "{what}: as typed");
                    drop(k);
                    assert!(crate::server_settings::unsaved_forms(&cache).iter().any(|f| f.save == "server.tpl.create"), "{what}");
                    continue;
                }
                assert!(closed && !k.tpl_open && k.tpl_edit.is_empty(), "{what}: closed");
                assert!(k.tpl_error.is_empty(), "{what}");
                drop(k);
                assert!(crate::server_settings::unsaved_forms(&cache).is_empty(), "{what}: nothing unsaved");
                assert!(!sh.settings_quit_asks(), "{what}: a quit asks nothing");
                assert!(sh.settings_may_leave(SettingsLeave::Rail(RailItem::Mail), false) && sh.fm.ask.is_none(), "{what}: leaving asks nothing");
            }
        }
    }

    /// Review round 7: Save from the template's close question (its Cancel), or from the quit
    /// question, then typing in the template before the save ends: the close or the quit
    /// waiting on the save does not go on (it pressed Cancel over the typing, or quit), and
    /// the editor stays with the typing. Without typing, it goes on as before.
    #[test]
    fn r7_typing_while_the_question_s_template_save_runs_keeps_the_editor() {
        use super::*;
        use super::super::folder_menu::AfterSave;
        let _scope = settings::CacheScope::new();
        for quit in [false, true] {
            for typing in [true, false] {
                let what = format!("quit={quit} typing={typing}");
                let mut page = sp::test_pages::ended_form("template");
                let cache = page.srv.clone().unwrap();
                assert!(crate::server_settings::edit("server.tpl.name", &json!("Weekly"), &cache).is_none());
                page.load();
                let mut sh = shell_showing(page);
                sh.srv = cache.clone();
                let login = sh.rec_account();
                sh.settings_page.as_mut().unwrap().login = Some(login.clone());
                let then = if quit { SettingsLeave::Quit } else {
                    let editor = sp::InlineEditorTarget::ReplaceForm { page: settings::page::COMPOSING, save: "server.tpl.create", then: "server.tpl.cancel".into(), closes: true };
                    SettingsLeave::Inline { editor, login: Some(login) }
                };
                // what the question's Save leaves behind: its write on its way, the leave waiting
                if !quit { sh.fm.settings_tpl_session = Some(cache.lock().unwrap().tpl_session); }
                let job = crate::server_settings::button("server.tpl.create", &cache).expect("the Save");
                sh.settings_write_started();
                sh.fm.settings_after = Some(AfterSave::Leave(then.clone()));
                job(&template_server(), &cache).expect("created");
                if typing { sp::test_pages::type_into(sh.settings_page.as_mut().unwrap(), "server.tpl.subject", "Status"); }
                // the job's answer (the editor settled), then its write's end
                assert_eq!(sh.settings_settle_template(), !typing, "{what}");
                let (after, went) = sh.settings_write_ended(true).expect("the leave was waiting");
                assert_eq!(after, AfterSave::Leave(then), "{what}");
                assert_eq!(went, !typing, "{what}: goes on only without typing");
                if typing {
                    let page = sh.settings_page.as_ref().unwrap();
                    assert!(page.template_editor_busy(), "{what}: its typing");
                    assert!(cache.lock().unwrap().tpl_open, "{what}");
                }
            }
        }
    }

    fn shell_on_the_reply() -> super::Shell {
        use super::*;
        let mut shell = Shell::new(true);
        shell.session = Session::Demo { account: 0 };
        let srv = crate::server_settings::demo_identities();
        {
            let mut k = srv.lock().unwrap();
            // a live account's cache (the demo's shows no reply)
            (k.demo, k.account, k.vac_account) = (false, "demo".into(), "demo".into());
            k.vacation = Some(json!({"isEnabled": false, "subject": "Away", "textBody": "Back soon", "htmlBody": null, "fromDate": null, "toDate": null}));
        }
        shell.srv = srv.clone();
        let mut page = sp::Page::new(false, settings::Account::default());
        page.login = Some(shell.rec_account());
        page.srv = Some(srv);
        assert!(page.open_id(settings::page::VACATION));
        page.server_ready = true;
        page.load();
        shell.settings_page = Some(page);
        shell.view = RailItem::Settings;
        shell
    }

    #[test]
    fn a_message_put_in_the_reply_by_done_asks_before_leaving() {
        use super::*;
        let _scope = settings::CacheScope::new();
        let mut shell = shell_on_the_reply();
        let page = shell.settings_page.as_mut().unwrap();
        let i = page.rows.iter().position(|r| r.key == "server.vacation.textBody").expect("the message editor");
        page.open_lines(i);
        // ime: a test fixture; the editor reports its caret through `page_ime_rect` (lines_area)
        page.lines.as_mut().unwrap().area = mdshared_ui::textarea::TextArea::with_text("Back on Monday");
        // Done: the text goes into the reply's section, whose own Save sends it
        let Act::Server(key, value) = page.close_lines(true) else { panic!("Done hands the text on") };
        shell.settings_server_edit(&key, value);
        assert!(shell.settings_page.as_ref().unwrap().lines.is_none());
        assert!(!shell.settings_may_leave(SettingsLeave::Rail(RailItem::Mail), false), "the unsent message asks");
        assert!(matches!(shell.fm.ask, Some(super::super::folder_menu::Ask::SaveEditor(super::super::folder_menu::EditorKind::Settings))));
        // Discard drops it: leaving then goes on
        shell.fm.ask = None;
        shell.fm.settings_leave = None;
        shell.drop_settings_drafts();
        assert!(shell.settings_may_leave(SettingsLeave::Rail(RailItem::Mail), false));
        assert_eq!(shell.srv.lock().unwrap().vacation.as_ref().unwrap()["textBody"], "Back soon");
    }

    #[test]
    fn one_ai_field_still_being_typed_in_asks_before_leaving_or_quitting() {
        use super::*;
        let _scope = settings::CacheScope::new();
        let typed = || {
            let mut shell = Shell::new(true);
            shell.session = Session::Demo { account: 0 };
            let mut page = sp::Page::new(true, settings::Account::default());
            page.login = Some(shell.rec_account());
            page.ai_form = Some(crate::assistant::config::Settings::from(crate::assistant::config::Slots {
                openai_model: "draft-model".into(), ..Default::default()
            }));
            page.ai_saved = page.ai_form.clone();
            assert!(page.open_id(settings::page::AI));
            let id = page.control_id(page.row_by_key("ai", "ai.c.openai.name").expect("the connection's name"));
            let mut bmp = mdshared_text::Bitmap::new(1280, 800);
            let mut gfx = mdshared_ui::gfx::Gfx::new();
            page.form.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &crate::ui::metrics::Colours::new(false).pal,
                Rect::new(0.0, 0.0, 1280.0, 800.0), true);
            assert!(page.form.focus_row(id));
            page.key(&KeyName::Char('W'), Mods::default(), Some("Work"));
            // the keyboard is still in the field: nothing is in the AI form yet
            assert!(!page.ai_dirty());
            shell.settings_page = Some(page);
            shell.view = RailItem::Settings;
            shell
        };
        let mut shell = typed();
        assert!(!shell.settings_may_leave(SettingsLeave::Rail(RailItem::Mail), false), "the typed name asks");
        assert!(matches!(shell.fm.ask, Some(super::super::folder_menu::Ask::SaveEditor(_))));
        assert!(shell.settings_page.as_ref().unwrap().ai_dirty(), "the name is in the form, still unsaved");
        let mut quitting = typed();
        assert!(quitting.settings_quit_asks(), "the user's quit asks too");
        assert!(quitting.settings_page.as_ref().unwrap().ai_dirty());
    }

    #[test]
    fn a_search_that_leaves_a_typed_field_runs_its_write_and_note_at_once() {
        use super::*;
        let _scope = settings::CacheScope::new();
        // the reply's subject typed, the keyboard still in it, then a search for another page
        let mut shell = shell_on_the_reply();
        let page = shell.settings_page.as_mut().unwrap();
        let subject = page.row_by_key(settings::page::VACATION, "server.vacation.subject").expect("the subject");
        let id = page.control_id(subject);
        let mut bmp = mdshared_text::Bitmap::new(1280, 1600);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        page.form.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &crate::ui::metrics::Colours::new(false).pal,
            Rect::new(0.0, 0.0, 1280.0, 1600.0), true);
        assert!(page.form.focus_row(id));
        page.key(&KeyName::Char('B'), Mods::default(), Some("Back Monday"));
        page.search("appearance");
        assert_ne!(page.tab_id(), settings::page::VACATION, "the search took the page away");
        // the page keeps what it did for the window: the search's handler must run it now
        let acts = page.take_deferred();
        assert!(matches!(acts.as_slice(), [Act::Server(key, _)] if key == "server.vacation.subject"), "{acts:?}");
        assert!(shell.settings_plain_acts(acts).is_none());
        assert!(crate::server_settings::unsaved(&shell.srv), "the subject reached the reply's section");
        // both search routes of the view (typing, and Enter / Tab / Down into the results) and
        // the automation's search run it, rather than leaving it for the next click
        let view = include_str!("settings_view.rs");
        let event = view.split("fn settings_event").nth(1).unwrap().split("fn settings_text_timer").next().unwrap();
        let typed = event.split("FieldOutcome::Edited").nth(1).unwrap().split("return true;").next().unwrap();
        assert!(typed.contains("page.search(&q)") && typed.contains("self.settings_run_deferred(cx)"), "{typed}");
        let entered = event.split("KeyName::Enter) if !k.mods.shift").nth(1).unwrap().split("Some(KeyName::Escape)").next().unwrap();
        assert!(entered.contains("enter_search_result") && entered.contains("self.settings_run_deferred(cx)"), "{entered}");
        let command = view.split("\"search\" => {").nth(1).unwrap().split('}').next().unwrap();
        assert!(command.contains("self.settings_run_deferred(cx)"), "{command}");
    }

    #[test]
    fn a_ready_update_is_announced_once() {
        use super::*;
        use crate::ui::window::status::{StatusAction, StatusKind};
        let mut seen = String::new();
        assert!(update_ready_notice(&mut seen, false, "2.0.0").is_none(), "nothing ready: no notice");
        let notice = update_ready_notice(&mut seen, true, "2.0.0").expect("a ready download is announced");
        assert_eq!(notice.kind(), StatusKind::Info);
        assert_eq!(notice.action(), Some(&StatusAction::Restart));
        assert_eq!(notice.action().map(StatusAction::label), Some("Restart to update"));
        assert!(update_ready_notice(&mut seen, true, "2.0.0").is_none(), "once per version");
        assert!(update_ready_notice(&mut seen, true, "2.0.1").is_some(), "a newer one is new");
    }

    #[cfg(windows)] // the updater state is injectable only in the Windows updater (unix has its own)
    #[test]
    fn the_updater_callback_reloads_the_open_about_page_in_every_state() {
        use super::*;
        use crate::updater::Status;
        let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let _scope = settings::CacheScope::new();
        let mut sh = Shell::new(true);
        let mut page = Page::new(false, settings::Account::default());
        assert!(page.open_id(settings::page::ABOUT));
        assert_eq!(page.tab_id(), settings::page::ABOUT);
        sh.settings_page = Some(page);
        // (a test run is never the default profile, so the row itself is a note here; the callback's
        // reaching the open page is what is pinned)
        for status in [Status::Checking, Status::UpToDate, Status::Available, Status::Ready, Status::Error("offline".into()), Status::Idle] {
            crate::updater::set_state_for_test(status.clone(), "9.9.9");
            assert!(sh.reload_update_page(), "{status:?}: the open page is read again");
        }
        crate::updater::set_state_for_test(Status::Idle, "");
        // another page open: nothing to read again
        sh.settings_page.as_mut().unwrap().open_id("composing");
        assert!(!sh.reload_update_page());
    }

    #[test]
    fn escape_dismisses_an_open_menu_before_clearing_status() {
        use super::*;
        let mut page = Page::new(false, settings::Account::default());
        page.srv = Some(crate::server_settings::demo_identities());
        assert!(page.open_id("addresses"));
        let i = page.rows.iter().position(|r| r.key == "server.ident.edit:i2").unwrap();
        page.form.show_with_controls(page.control_id(i), mdshared_ui::settings::RowControls::new().more_items_full([
            Item::new((), "Set as primary").into(), Item::new((), "Delete\u{2026}").danger()
        ]));
        let mut bmp = mdshared_text::Bitmap::new(1280, 1200);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        page.form.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &crate::ui::metrics::Colours::new(false).pal,
            Rect::new(0.0, 0.0, 1280.0, 1200.0), true);
        assert_eq!(page.open_identity_menu(i), Act::Redraw);
        for status in ["Saved.", "Not saved: the server refused."] {
            assert!(!escape_clears_status(&KeyName::Escape, status, page.dropdown_open(), false));
        }
        assert_eq!(page.key(&KeyName::Escape, Mods::default(), None), Act::Redraw);
        assert!(!page.dropdown_open());
        assert!(escape_clears_status(&KeyName::Escape, "Saved.", page.dropdown_open(), false));
    }
    /// Review S6: with a dedicated editor open (a template's, a filter's), Escape is its Cancel
    /// before it clears the status line; the template's opening used to leave "Saved." there,
    /// which took the first Escape.
    #[test]
    fn escape_closes_an_open_editor_before_it_clears_the_status() {
        use super::*;
        let _scope = settings::CacheScope::new();
        let mut page = Page::new(false, settings::Account::default());
        let cache = crate::server_settings::demo_identities();
        { let mut k = cache.lock().unwrap(); k.tpl_state = 1; k.templates = vec![json!({"id": "t1", "name": "Follow-up"})]; }
        page.srv = Some(cache.clone());
        assert!(page.open_id(settings::page::COMPOSING));
        page.server_ready = true;
        page.load();
        assert!(crate::server_settings::button("server.tpl.edit:t1", &cache).is_none(), "opening it is no server job");
        page.local_press_done("server.tpl.edit:t1");
        assert!(page.dedicated_editor_open());
        assert!(!escape_clears_status(&KeyName::Escape, "Saved.", page.dropdown_open(), page.dedicated_editor_open()));
        assert_eq!(page.key(&KeyName::Escape, Mods::default(), None), Act::Button("server.tpl.cancel".into()));
        assert!(crate::server_settings::button("server.tpl.cancel", &cache).is_none());
        page.local_press_done("server.tpl.cancel");
        assert!(!page.dedicated_editor_open());
        assert!(escape_clears_status(&KeyName::Escape, "Saved.", page.dropdown_open(), page.dedicated_editor_open()));
    }

    /// A client of a fake server: Identity/set answers `set`, everything else `{}`.
    fn identity_server(set: serde_json::Value) -> std::sync::Arc<crate::jmap::Client> {
        std::sync::Arc::new(crate::jmap::Client::fake("https://mail.example.test", "A",
            &["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail", "urn:ietf:params:jmap:submission"], move |calls| {
                Ok(calls.as_array().unwrap().iter().map(|c| {
                    let m = c[0].as_str().unwrap_or("");
                    serde_json::json!([m, if m == "Identity/set" { set.clone() } else { serde_json::json!({}) }, c[2]])
                }).collect())
            }))
    }

    #[test]
    fn a_settings_write_is_reported_done_only_after_its_job_with_its_own_result() {
        use std::time::Duration;
        for result in [Ok(()), Err("refused".to_string())] {
            let (gate_tx, gate) = std::sync::mpsc::channel::<()>();
            let (tx, done) = std::sync::mpsc::channel();
            let want = result.is_ok();
            let job: Box<dyn FnOnce(&crate::jmap::Client, &crate::server_settings::Shared) -> Result<(), String> + Send> =
                Box::new(move |_, _| { let _ = gate.recv_timeout(Duration::from_secs(5)); result });
            super::queue_settings_write(job, identity_server(serde_json::json!({})), Default::default(), vec![],
                super::WriteEnds::reporting(move |ok| { let _ = tx.send(ok); }), |_| {});
            // the job is still running: nothing is reported yet (the guard once went with the queueing)
            assert!(done.recv_timeout(Duration::from_millis(200)).is_err(), "reported before the job ran");
            gate_tx.send(()).unwrap();
            assert_eq!(done.recv_timeout(Duration::from_secs(5)), Ok(want), "the job's own outcome");
        }
    }

    #[test]
    fn the_dialog_s_save_of_an_address_waits_for_the_server_then_goes_on_or_stays() {
        use super::*;
        use super::super::folder_menu::AfterSave;
        let _scope = settings::CacheScope::new();
        for (answer, saved) in [(json!({"updated": {"i2": null}}), true),
            (json!({"notUpdated": {"i2": {"type": "invalidProperties", "description": "Name too long"}}}), false)] {
            let client = identity_server(answer);
            let mut shell = shell_on_the_reply();
            let srv = shell.srv.clone();
            srv.lock().unwrap().owner = client.state_key();
            crate::server_settings::button("server.ident.edit:i2", &srv);
            crate::server_settings::edit("server.ident.f.name", &json!("Robin (desk)"), &srv);
            assert!(!shell.settings_may_leave(SettingsLeave::Rail(RailItem::Mail), false), "the typed address asks");
            // Save: the run reaches the address section and presses its own Save
            let page = shell.settings_page.as_mut().unwrap();
            page.begin_save();
            let Some(Act::Button(key)) = page.save_next_draft() else { panic!("the section's Save") };
            assert_eq!(key, "server.ident.save");
            let job = crate::server_settings::button(&key, &srv).expect("the address write");
            shell.settings_write_started();
            let page = shell.settings_page.as_mut().unwrap();
            assert_eq!(page.save_next_draft(), None);
            page.end_save();
            assert_eq!(shell.settings_verdict(), None, "it waits for the write");
            shell.fm.settings_after = Some(AfterSave::Leave(SettingsLeave::Rail(RailItem::Mail)));
            // the write, on the queue, against the fake server
            let (tx, done) = std::sync::mpsc::channel();
            queue_settings_write(job, client, srv.clone(), vec![], WriteEnds::reporting(move |ok| { let _ = tx.send(ok); }), |_| {});
            let ok = done.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            assert_eq!(ok, saved);
            let (after, went) = shell.settings_write_ended(ok).expect("the leave was waiting");
            assert_eq!(after, AfterSave::Leave(SettingsLeave::Rail(RailItem::Mail)));
            assert_eq!(went, saved, "goes on only when the server took it");
            let k = srv.lock().unwrap();
            if saved { assert!(k.id_form.is_none(), "a saved form closes"); }
            else { assert!(k.id_form.as_ref().is_some_and(|f| f.error.contains("Name too long")), "the form stays with the server's reason"); }
        }
    }

    /// Code review round 3 (H): the question's Save of a masked-address description the server
    /// does not take (the connection fails and the list then cannot be read again; or editing
    /// is refused) holds the quit: the write is reported failed, never "Saved.", and the
    /// description is still unsaved, with its text, until a confirmed save or a discard.
    #[test]
    fn a_failed_masked_description_save_holds_the_quit_and_keeps_the_draft() {
        use super::*;
        use super::super::folder_menu::AfterSave;
        let _scope = settings::CacheScope::new();
        for refused in [false, true] {
            let mut client = crate::jmap::Client::fake("https://mail.example.test", "A", &["urn:ietf:params:jmap:core"], move |calls| {
                let m = calls[0][0].as_str().unwrap_or("");
                if refused && m == "x:MaskedEmail/set" {
                    return Ok(vec![json!([m, {"accountId": "A", "notUpdated": {"m0": {"type": "forbidden"}}}, calls[0][2]])]);
                }
                Err("Connection closed".into())
            });
            client.session["accounts"] = json!({"A": {"accountCapabilities": {"urn:stalwart:jmap": {}}}});
            let client = std::sync::Arc::new(client);
            let mut shell = shell_on_the_reply();
            let srv = shell.srv.clone();
            {
                let mut k = srv.lock().unwrap();
                k.owner = client.state_key();
                k.masked = (0..2).map(|i| crate::masked::Masked { id: format!("m{i}"), email: format!("m{i}@mask.example.test"),
                    for_domain: None, description: Some(format!("Shop {i}")), enabled: true }).collect();
                (k.masked_state, k.masked_shown) = (1, true);
            }
            crate::server_settings::button("server.masked.open:m0", &srv);
            crate::server_settings::edit("server.masked.desc", &json!("Groceries"), &srv);
            assert!(!shell.settings_may_leave(SettingsLeave::Quit, false), "the description asks");
            // the question's Save: the run reaches the description and presses its Save
            let page = shell.settings_page.as_mut().unwrap();
            page.begin_save();
            let Some(Act::Button(key)) = page.save_next_draft() else { panic!("the description's Save") };
            assert_eq!(key, crate::server_settings::MASKED_SAVE);
            let job = crate::server_settings::button(&key, &srv).expect("the description write");
            shell.settings_write_started();
            let page = shell.settings_page.as_mut().unwrap();
            assert_eq!(page.save_next_draft(), None);
            page.end_save();
            assert_eq!(shell.settings_verdict(), None, "it waits for the write");
            shell.fm.settings_after = Some(AfterSave::Leave(SettingsLeave::Quit));
            // the write, then the page read again, against the server that does not take it
            let (tx, done) = std::sync::mpsc::channel();
            let (rtx, result) = std::sync::mpsc::channel();
            queue_settings_write(job, client.clone(), srv.clone(), vec!["security"],
                WriteEnds::reporting(move |ok| { let _ = tx.send(ok); }), move |r| { let _ = rtx.send(r); });
            assert!(result.recv_timeout(std::time::Duration::from_secs(5)).unwrap().is_err(), "refused={refused}: not Saved.");
            let ok = done.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            assert!(!ok, "counted as a failed write");
            let (after, went) = shell.settings_write_ended(ok).expect("the quit was waiting");
            assert_eq!(after, AfterSave::Leave(SettingsLeave::Quit));
            assert!(!went, "refused={refused}: the quit does not go on");
            {
                let k = srv.lock().unwrap();
                if refused { assert!(k.masked_no_update, "editing refused"); }
                else { assert!(k.masked.is_empty() && k.masked_state == 4, "the list could not be read again"); }
                assert_eq!(k.masked_desc, "Groceries");
            }
            let page = shell.settings_page.as_ref().unwrap();
            assert!(page.has_unsaved(), "refused={refused}: still unsaved");
            assert!(page.unsaved_list().iter().any(|d| d.starts_with("Masked address description")), "{:?}", page.unsaved_list());
            assert!(!shell.settings_may_leave(SettingsLeave::Quit, false), "a later quit asks again");
        }
    }

    #[test]
    fn the_dialog_s_save_of_a_refused_address_fails_with_its_reason_on_its_page() {
        use super::*;
        use super::super::folder_menu::AfterSave;
        let _scope = settings::CacheScope::new();
        let mut shell = shell_on_the_reply();
        let srv = shell.srv.clone();
        crate::server_settings::button("server.ident.edit:i2", &srv);
        crate::server_settings::edit("server.ident.f.bcc", &json!("nope"), &srv);
        assert!(!shell.settings_may_leave(SettingsLeave::Rail(RailItem::Mail), false));
        let page = shell.settings_page.as_mut().unwrap();
        page.begin_save();
        let Some(Act::Button(key)) = page.save_next_draft() else { panic!("the section's Save") };
        let job = crate::server_settings::button(&key, &srv).expect("the refusal");
        shell.settings_write_started();
        let page = shell.settings_page.as_mut().unwrap();
        assert_eq!(page.save_next_draft(), None);
        page.end_save();
        assert_eq!(page.tab_id(), settings::page::ACCOUNT, "the Save stops on the form's page");
        shell.fm.settings_after = Some(AfterSave::Leave(SettingsLeave::Rail(RailItem::Mail)));
        let (tx, done) = std::sync::mpsc::channel();
        let (rtx, result) = std::sync::mpsc::channel();
        queue_settings_write(job, identity_server(json!({})), srv.clone(), vec![],
            WriteEnds::reporting(move |ok| { let _ = tx.send(ok); }), move |r| { let _ = rtx.send(r); });
        let reason = srv.lock().unwrap().id_form.as_ref().unwrap().error.clone();
        assert!(!reason.is_empty());
        assert_eq!(result.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), Err(reason), "the form's own reason, not Saved.");
        let ok = done.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(!ok, "counted as a failed write");
        let (_, went) = shell.settings_write_ended(ok).expect("the leave was waiting");
        assert!(!went, "the leave does not go on");
    }

    #[test]
    fn a_leave_waiting_on_save_is_dropped_once_the_user_leaves_settings() {
        use super::*;
        use super::super::folder_menu::AfterSave;
        let _scope = settings::CacheScope::new();
        // left before the write ended: the leave is cleared
        let mut shell = shell_on_the_reply();
        shell.settings_write_started();
        shell.fm.settings_after = Some(AfterSave::Leave(SettingsLeave::Quit));
        shell.leave_settings();
        shell.view = RailItem::Mail;
        assert_eq!(shell.fm.settings_after, None, "leaving clears it");
        assert_eq!(shell.settings_write_ended(true), None, "nothing goes on");
        // elsewhere by another way (no leave hook): the write's end does not act on it
        let mut shell = shell_on_the_reply();
        shell.settings_write_started();
        shell.fm.settings_after = Some(AfterSave::Leave(SettingsLeave::Quit));
        shell.view = RailItem::Mail;
        assert_eq!(shell.settings_write_ended(true), None, "not from another view");
        // still in Settings: it goes on; an account change waiting is not the leave's to drop
        let mut shell = shell_on_the_reply();
        shell.settings_write_started();
        shell.fm.settings_after = Some(AfterSave::Leave(SettingsLeave::Quit));
        assert_eq!(shell.settings_write_ended(true), Some((AfterSave::Leave(SettingsLeave::Quit), true)));
        shell.fm.settings_after = Some(AfterSave::Account);
        shell.leave_settings();
        assert_eq!(shell.fm.settings_after, Some(AfterSave::Account));
    }

    /// Flows H02 and H09: Restart to update is the user's quit (an inline draft is asked about
    /// too), and the question lists every draft its Save or Discard covers, page by page.
    #[test]
    fn restart_to_update_asks_first_and_the_question_lists_each_draft() {
        use super::*;
        use super::super::folder_menu::{Ask, EditorKind};
        let _scope = settings::CacheScope::new();
        let mut shell = shell_on_the_reply();
        let page = shell.settings_page.as_mut().unwrap();
        // a calendar draft: kept on leaving to Mail, but a restart would lose it
        page.srv.as_ref().unwrap().lock().unwrap().calendars = vec![json!({"id":"a", "name":"Personal", "color":"#3b82f6"})];
        assert!(page.open_id(settings::page::CALENDAR));
        page.server_ready = true;
        assert_eq!(page.calendar_open(sp::calendar::Editor::Edit, "a"), Act::Redraw);
        let name = page.row_by_key(settings::page::CALENDAR, "server.cal.rename:a").expect("the name field");
        page.apply(page.control_id(name), mdshared_ui::settings::Value::Text("Home".into()));
        assert!(page.has_unsaved());
        assert!(!shell.settings_may_leave(SettingsLeave::Rail(RailItem::Mail), false), "an inline draft alone asks when leaving to Mail too");
        assert!(matches!(shell.fm.settings_leave, Some((SettingsLeave::Rail(RailItem::Mail), _))));
        shell.fm.ask = None;
        shell.fm.settings_leave = None;
        assert!(!shell.settings_may_leave(SettingsLeave::Update, true), "Restart to update asks");
        assert!(matches!(shell.fm.ask, Some(Ask::SaveEditor(EditorKind::Settings))));
        assert!(matches!(shell.fm.settings_leave, Some((SettingsLeave::Update, _))));
        // a second draft on another page: both are listed
        let page = shell.settings_page.as_mut().unwrap();
        assert!(page.open_id(settings::page::PRIVACY));
        let i = page.rows.iter().position(|r| r.kind == "textarea" && r.label == "Trusted senders").unwrap();
        page.open_lines(i);
        page.lines.as_mut().unwrap().area = mdshared_ui::textarea::TextArea::with_text("new@example.test");
        let (_, body, action) = shell.ask_words(&Ask::SaveEditor(EditorKind::Settings));
        assert_eq!(action, "Save");
        assert!(body.contains("restarts to update"), "{body}");
        assert!(body.contains("\u{2022} Trusted senders (Privacy & security)") && body.contains("\u{2022} Calendar (Calendar)"), "{body}");
        // the button runs the same check before the install starts; its Save or Discard goes on
        let view = include_str!("settings_view.rs");
        let restart = view.split("\"desktop.update.restart\" => {").nth(1).unwrap().split("\n            }").next().unwrap();
        assert!(restart.contains("if self.settings_ready_to_end(cx, SettingsLeave::Update) { self.restart_to_update(cx); }"), "{restart}");
        assert!(!restart.contains("install_now"), "{restart}");
        let go_on = view.split("fn settings_continue").nth(1).unwrap().split("fn drop_settings_drafts").next().unwrap();
        assert!(go_on.contains("SettingsLeave::Update => self.restart_to_update(cx)"), "{go_on}");
    }

    /// Flows R9: closing a changed nested text asks about Done (it only goes back into its form).
    #[test]
    fn a_nested_texts_closing_question_says_done_and_names_the_parents_save() {
        use super::*;
        use super::super::folder_menu::{Ask, EditorKind};
        let _scope = settings::CacheScope::new();
        let mut shell = shell_on_the_reply();
        let page = shell.settings_page.as_mut().unwrap();
        let i = page.rows.iter().position(|r| r.key == "server.vacation.textBody").expect("the message editor");
        page.open_lines(i);
        page.lines.as_mut().unwrap().area = mdshared_ui::textarea::TextArea::with_text("Back on Monday");
        let Act::ReplaceInline(close) = page.key(&KeyName::Escape, Mods::default(), None) else { panic!("Escape asks") };
        shell.ask_replace_settings_editor(close);
        let (title, body, action) = shell.ask_words(&Ask::SaveEditor(EditorKind::Settings));
        assert_eq!(action, "Done");
        assert_eq!(title, "Keep your changes?");
        assert!(body.contains("Saved with the section's Save") && body.contains("back in the form"), "{body}");
    }

    /// Flows H01: the window asks the shared question for a closing editor, with words for it.
    #[test]
    fn closing_a_changed_editor_asks_the_shared_question() {
        use super::*;
        use super::super::folder_menu::{Ask, EditorKind};
        let _scope = settings::CacheScope::new();
        let mut shell = shell_on_the_reply();
        let page = shell.settings_page.as_mut().unwrap();
        assert!(page.open_id(settings::page::PRIVACY));
        let i = page.rows.iter().position(|r| r.kind == "textarea" && r.label == "Trusted senders").unwrap();
        page.open_lines(i);
        page.lines.as_mut().unwrap().area = mdshared_ui::textarea::TextArea::with_text("new@example.test");
        let Act::ReplaceInline(close) = page.key(&KeyName::Escape, Mods::default(), None) else { panic!("Escape asks") };
        shell.ask_replace_settings_editor(close);
        assert!(matches!(shell.fm.ask, Some(Ask::SaveEditor(EditorKind::Settings))));
        let (_, body, _) = shell.ask_words(&Ask::SaveEditor(EditorKind::Settings));
        assert_eq!(body, "Save or discard your changes before closing this editor.");
        assert_eq!(Ask::SaveEditor(EditorKind::Settings).tone().default_choice(), crate::ui::confirm::Choice::Cancel, "Cancel is the default");
        assert!(shell.settings_page.as_ref().unwrap().lines.is_some(), "asking keeps the text");
        // the server forms' Cancel asks the same question before anything is cleared
        let view = include_str!("settings_view.rs");
        let rule = view.split("k if k.starts_with(\"server.rule.\") && !k.starts_with(\"server.rule.delete:\") => {").nth(1).unwrap();
        let ask = rule.find("ask_replace_settings_editor(filter)").expect("a changed filter asks");
        assert!(ask < rule.find("crate::server_settings::button(k, cache)").unwrap());
        assert!(view.contains("k if let Some(target) = self.settings_page.as_ref().and_then(|p| p.form_replacing(k)) => {"));
    }

    /// Flows H03: Recover deleted items signs in again by repairing (the saved sign-in stays
    /// until the new one works), and Sign out and Remove name the account, Cancel first.
    #[test]
    fn recover_sign_in_repairs_and_sign_out_or_remove_asks_naming_the_account() {
        use super::*;
        use super::super::folder_menu::Ask;
        use crate::ui::confirm::{Choice, Tone};
        let view = include_str!("settings_view.rs");
        let recover = view.split("crate::security::SIGN_IN_AGAIN_KEY => {").nth(1).unwrap().split("\n            }").next().unwrap();
        assert!(recover.contains("self.repair_account_for(cx, &account, Some(dock::RepairReturn { tab: crate::settings::page::RECOVERY") && !recover.contains("sign_out"), "{recover}");
        assert!(!include_str!("../window.rs").contains("fn sign_in_again("), "no sign-in-again that signs out first");
        let shell = Shell::new(true);
        let login = crate::login_store::LoginId::from_entry(&json!({"user": "ann@example.com", "loginId": "k"}));
        let out = Ask::RemoveLogin { login: login.clone(), count: 0, sign_out: true };
        let (title, body, action) = shell.ask_words(&out);
        assert_eq!((title.as_str(), action), ("Sign out of ann@example.com?", "Sign out"));
        assert!(body.contains("Your mail stays on the server"), "{body}");
        assert_eq!(out.tone(), Tone::Careful);
        let remove = Ask::RemoveLogin { login, count: 2, sign_out: false };
        let (title, body, action) = shell.ask_words(&remove);
        assert_eq!((title.as_str(), action), ("Remove ann@example.com?", "Remove"));
        assert!(body.contains(&crate::recovery::removal_warning(2)), "the pending drafts are still said: {body}");
        for ask in [out, remove] { assert_eq!(ask.tone().default_choice(), Choice::Cancel); }
        // code L2: a removal's pending-sync question says Remove, not sign out
        let login = crate::login_store::LoginId::from_entry(&json!({"user": "ann@example.com", "loginId": "k"}));
        let (title, body, action) = shell.ask_words(&Ask::LoseSettings { login: login.clone(), count: 2, sign_out: false });
        assert_eq!((title.as_str(), action), ("Remove before settings sync?", "Remove anyway"));
        assert!(body.contains("remove the account") && !body.contains("sign out"), "{body}");
        let (_, body, action) = shell.ask_words(&Ask::LoseSettings { login, count: 2, sign_out: true });
        assert!(action == "Sign out anyway" && body.contains("sign out"));
        // the card's verb decides: an active account needing attention is removed, not signed out of
        let remove = view.split("k if k.starts_with(\"accounts.remove.\") => {").nth(1).unwrap().split("\n            }").next().unwrap();
        assert!(remove.contains("let sign_out = i == self.active && !account.needs_attention;"), "{remove}");
        // asked even with no draft kept on this computer, before anything changes
        let request = view.split("fn request_remove_login").nth(1).unwrap().split("fn remove_login_asked").next().unwrap();
        assert!(!request.contains("Ok(0)") && request.contains("Ask::RemoveLogin"), "{request}");
    }

    /// Flows H04: deleting an AI note or a saved chat asks first, naming it.
    #[test]
    fn ai_note_and_chat_deletes_ask_first_naming_the_item() {
        use super::*;
        let view = include_str!("settings_view.rs");
        let arms = view.split("k if k.starts_with(\"memory.delete\") => {").nth(1).unwrap().split("k if k.starts_with(crate::shared_mail::ACTION)").next().unwrap();
        assert!(arms.matches("Ask::settings_delete").count() == 2 && !arms.contains("delete_memory") && !arms.contains("chat_archive::remove"), "{arms}");
        assert_eq!(super::short_name("Use a short greeting."), "Use a short greeting.");
        assert!(super::short_name(&"x".repeat(80)).ends_with('\u{2026}'));
        let shell = Shell::new(true);
        let ask = super::super::folder_menu::Ask::settings_delete("memory.note:Hi".into(), "Delete the note \u{201c}Hi\u{201d}?".into(),
            "The assistant stops sending it with your chats. This cannot be undone.", 0, None);
        let (_, _, action) = shell.ask_words(&ask);
        assert_eq!(action, "Delete");
        assert_eq!(ask.tone(), crate::ui::confirm::Tone::Destructive);
    }

    /// Phase 3 (M01): every page's delete goes through the one dialog, Composing's template
    /// delete: the item named in its title, Cancel first and focused (Escape and a first Enter
    /// answer Cancel), the red Delete (Remove for a category) on the right. No press deletes,
    /// and no page turns a row into its own question.
    #[test]
    fn every_settings_delete_asks_the_one_dialog_with_cancel_focused() {
        use super::*;
        use super::super::folder_menu::Ask;
        use crate::ui::confirm::{Choice, Key, Tone};
        let _scope = crate::settings::CacheScope::new();
        let login = "phase3-delete-test";
        let mut defs = vec![];
        crate::tags::add_path(&mut defs, "Clients", "blue").unwrap();
        crate::tags::save_for(login, &defs);
        let tag = crate::tags::defs_for(login)[0].id.clone();
        let cache = crate::server_settings::demo_identities();
        {
            let mut k = cache.lock().unwrap();
            k.calendars = vec![json!({"id":"home","name":"Home","isDefault":true}), json!({"id":"rev","name":"Review"})];
            k.books = vec![json!({"id":"main","name":"Personal","isDefault":true}), json!({"id":"work","name":"Work"})];
            k.templates = vec![json!({"id":"t1","name":"Follow-up"})];
            k.rules = vec![json!({"id":"news","name":"Newsletters"})];
            k.mailboxes = vec![json!({"id":"in","role":"inbox","name":"Inbox"}), json!({"id":"p","name":"Projects"}),
                json!({"id":"c","name":"Clients","parentId":"p"})];
            k.masked = vec![crate::masked::Masked { id: "m1".into(), email: "x7@mask.example".into(), for_domain: None, description: None, enabled: true }];
            k.sec.app_passwords = vec![crate::security::Credential { id: "a1".into(), description: "Phone".into(), created_at: None, expires_at: None, allowed_ips: vec![] }];
            k.contact_categories = Some(Ok(crate::contacts::categories::Snapshot::from_cards(vec![
                json!({"id":"c1","keywords":{"Family":true},"addressBookIds":{"main":true}})])));
        }
        let cases: [(&str, String, &str, &str); 12] = [
            (crate::settings::page::CALENDAR, "server.cal.delete:rev".into(), "Delete calendar \u{201c}Review\u{201d}?", "Delete"),
            (crate::settings::page::CONTACTS, "server.book.delete:work".into(), "Delete address book \u{201c}Work\u{201d}?", "Delete"),
            (crate::settings::page::CONTACTS, "contacts.manage.remove:Family".into(), "Remove category \u{201c}Family\u{201d}?", "Remove"),
            (crate::settings::page::COMPOSING, "server.tpl.delete:t1".into(), "Delete template \u{201c}Follow-up\u{201d}?", "Delete"),
            (crate::settings::page::FILTERS, "server.rule.delete:news".into(), "Delete filter \u{201c}Newsletters\u{201d}?", "Delete"),
            (crate::settings::page::FOLDERS, "server.folder.delete:p".into(), "Delete folder \u{201c}Projects\u{201d}?", "Delete"),
            // a subfolder by its whole path (review S5)
            (crate::settings::page::FOLDERS, "server.folder.delete:c".into(), "Delete folder \u{201c}Projects / Clients\u{201d}?", "Delete"),
            (crate::settings::page::FOLDERS, format!("tag.delete:{tag}"), "Delete tag \u{201c}Clients\u{201d}?", "Delete"),
            // addresses sharing an email told apart by their names (review S5)
            (crate::settings::page::ACCOUNT, "server.ident.delete:i2".into(), "Delete address \u{201c}Robin (work) <robin@example.com>\u{201d}?", "Delete"),
            (crate::settings::page::SECURITY, "server.masked.delete:m1".into(), "Delete masked address \u{201c}x7@mask.example\u{201d}?", "Delete"),
            (crate::settings::page::SECURITY, "server.sec.revoke.app:a1".into(), "Delete app password \u{201c}Phone\u{201d}?", "Delete"),
            (crate::settings::page::FOLDERS, "server.folder.delete:in".into(), "", ""),
        ];
        for (page_id, key, title, verb) in cases {
            let mut sh = Shell::new(true);
            let mut page = Page::new(false, crate::settings::Account::default());
            page.login = Some(login.into());
            page.srv = Some(cache.clone());
            assert!(page.open_id(page_id), "{page_id}");
            page.server_ready = true;
            page.load();
            let rows = page.rows.clone();
            sh.settings_page = Some(page);
            let asked = sh.ask_settings_delete(&key);
            if title.is_empty() {
                // a standard folder is never deleted: said, not asked
                assert!(asked && sh.fm.ask.is_none() && !sh.status.is_empty(), "{key}: refused with a reason");
                continue;
            }
            assert!(asked, "{key} is a delete press");
            let ask = sh.fm.ask.clone().unwrap_or_else(|| panic!("{key}: no dialog"));
            let Ask::SettingsDelete { title: asked_title, .. } = &ask else { panic!("{key}: not the one delete dialog: {ask:?}") };
            assert_eq!(asked_title, title, "{key}");
            let (_, body, action) = sh.ask_words(&ask);
            assert_eq!(action, verb, "{key}");
            assert!(!body.is_empty(), "{key}: says what goes");
            assert_eq!(ask.tone(), Tone::Destructive, "{key}: a red action");
            assert_eq!(sh.fm.ask_focus, Choice::Cancel, "{key}: Cancel is focused");
            assert_eq!(Choice::Cancel.on_key(&KeyName::Enter, false), Some(Key::Answer(Choice::Cancel)));
            assert_eq!(Choice::Cancel.on_key(&KeyName::Escape, false), Some(Key::Answer(Choice::Cancel)));
            // asking changed nothing on the page: no inline question, no Keep
            let page = sh.settings_page.as_ref().unwrap();
            assert_eq!(page.rows.len(), rows.len(), "{key}: the page grew a question");
            assert!(!page.rows.iter().any(|r| r.text == "Keep" || r.text.contains("Click again") || r.text == "Delete permanently"), "{key}");
        }
    }

    /// Review S3/S7: the delete dialog answered in the window. Deleting another tag keeps the
    /// open tag editor and its typing; deleting the tag being edited ends its editor, so no
    /// invisible draft is left; a press asked about again on a changed account runs nothing.
    #[test]
    fn answering_the_delete_dialog_ends_only_the_editor_of_what_it_deleted() {
        use super::*;
        use super::super::folder_menu::Ask;
        use crate::ui::settings_page::folders::Editor;
        let _scope = crate::settings::CacheScope::new();
        let login = "s3-delete-test";
        let mut defs = vec![];
        crate::tags::add_path(&mut defs, "Clients", "blue").unwrap();
        crate::tags::add_path(&mut defs, "Receipts", "green").unwrap();
        crate::tags::save_for(login, &defs);
        let defs = crate::tags::defs_for(login);
        let id = |label: &str| defs.iter().find(|t| t.label == label).unwrap().id.clone();
        let (clients, receipts) = (id("Clients"), id("Receipts"));
        let mut sh = Shell::new(true);
        sh.session = Session::Demo { account: 0 };
        let mut page = Page::new(false, crate::settings::Account::default());
        page.login = Some(login.into());
        page.srv = Some(crate::server_settings::demo_identities());
        assert!(page.open_id(crate::settings::page::FOLDERS));
        page.server_ready = true;
        page.load();
        let field = format!("tag.rename:{clients}");
        assert!(page.folders_editor(Editor::EditTag { id: clients.clone(), name: "Clients".into(), colour: "blue".into() }, &field));
        let i = page.row_by_key(crate::settings::page::FOLDERS, &field).expect("the tag's name field");
        page.apply(page.control_id(i), mdshared_ui::settings::Value::Text("Customers".into()));
        assert!(page.folder_draft_changed());
        sh.settings_page = Some(page);
        sh.view = RailItem::Settings;
        let answer = |sh: &mut Shell, key: &str| {
            assert!(sh.ask_settings_delete(key), "{key} asks");
            let Some(Ask::SettingsDelete { key, epoch, state, .. }) = sh.fm.ask.take() else { panic!("{key}: the one delete dialog") };
            sh.answer_settings_delete(&key, epoch, state)
        };
        assert!(answer(&mut sh, &format!("tag.delete:{receipts}")), "the folder list is told");
        let page = sh.settings_page.as_ref().unwrap();
        assert!(!crate::tags::defs_for(login).iter().any(|t| t.id == receipts), "Receipts is deleted");
        assert!(matches!(&page.folders_view.editor, Some(Editor::EditTag { id, .. }) if *id == clients), "the Clients editor stays");
        assert!(page.folder_draft_changed(), "with its typing");
        assert!(page.rows.iter().any(|r| r.key == field && r.text == "Customers"), "shown as typed");
        assert!(answer(&mut sh, &format!("tag.delete:{clients}")));
        let page = sh.settings_page.as_ref().unwrap();
        assert!(page.folders_view.editor.is_none() && !page.has_unsaved(), "the deleted tag's editor is gone, nothing left unsaved");
        assert!(!page.rows.iter().any(|r| r.key == field));
        // a calendar delete in the demo: nothing is written (no server), the editor stays
        let mut page = Page::new(false, crate::settings::Account::default());
        let cache = crate::server_settings::demo_identities();
        cache.lock().unwrap().calendars = vec![json!({"id":"home","name":"Home","isDefault":true}), json!({"id":"rev","name":"Review"})];
        page.srv = Some(cache);
        assert!(page.open_id(crate::settings::page::CALENDAR));
        page.server_ready = true;
        page.load();
        assert_eq!(page.calendar_open(sp::calendar::Editor::Edit, "rev"), Act::Redraw);
        sh.settings_page = Some(page);
        assert!(!answer(&mut sh, "server.cal.delete:rev"));
        assert!(sh.status.contains("Not in the demo"), "{}", sh.status);
        assert!(sh.fm.settings_job_words.is_none() && sh.fm.settings_job_deletes.is_none(), "the delete's words go with it");

        // asked, then the account changed before the answer (its epoch moved): nothing runs
        let mut defs = crate::tags::defs_for(login);
        crate::tags::add_path(&mut defs, "Invoices", "red").unwrap();
        crate::tags::save_for(login, &defs);
        let invoices = crate::tags::defs_for(login).into_iter().find(|t| t.label == "Invoices").unwrap().id;
        let mut page = Page::new(false, crate::settings::Account::default());
        page.login = Some(login.into());
        let cache = crate::server_settings::demo_identities();
        page.srv = Some(cache.clone());
        assert!(page.open_id(crate::settings::page::FOLDERS));
        page.server_ready = true;
        page.load();
        sh.settings_page = Some(page);
        let key = format!("tag.delete:{invoices}");
        assert!(sh.ask_settings_delete(&key));
        let Some(Ask::SettingsDelete { key, epoch, state, .. }) = sh.fm.ask.take() else { panic!("the one delete dialog") };
        cache.lock().unwrap().sec.epoch += 1;
        assert!(!sh.answer_settings_delete(&key, epoch, state), "nothing to tell the folder list");
        assert!(crate::tags::defs_for(login).iter().any(|t| t.id == invoices), "the tag is kept: the answer was for another account");
    }

    /// Review N4: a delete the dialog asked about says Deleting… while it runs (it said Saving…).
    #[test]
    fn a_confirmed_delete_says_deleting() {
        use super::*;
        use super::super::folder_menu::Ask;
        let _scope = crate::settings::CacheScope::new();
        let mut sh = Shell::new(true);
        let client = std::sync::Arc::new(crate::jmap::Client::fake("https://mail.example.test", "A", &["urn:ietf:params:jmap:core"],
            |calls| Ok(calls.as_array().unwrap().iter().map(|c| json!([c[0], {}, c[2]])).collect())));
        sh.session = Session::Live { client };
        let cache = crate::server_settings::demo_identities();
        cache.lock().unwrap().calendars = vec![json!({"id":"home","name":"Home","isDefault":true}), json!({"id":"rev","name":"Review"})];
        sh.srv = cache.clone();
        let mut page = Page::new(false, crate::settings::Account::default());
        page.srv = Some(cache);
        assert!(page.open_id(crate::settings::page::CALENDAR));
        page.server_ready = true;
        page.load();
        sh.settings_page = Some(page);
        sh.view = RailItem::Settings;
        assert!(sh.ask_settings_delete("server.cal.delete:rev"));
        let Some(Ask::SettingsDelete { key, epoch, state, .. }) = sh.fm.ask.take() else { panic!("the one delete dialog") };
        assert!(!sh.answer_settings_delete(&key, epoch, state));
        assert_eq!(sh.status.to_string(), "Deleting\u{2026}");
        assert!(sh.fm.settings_job_words.is_none() && sh.fm.settings_job_deletes.is_none(), "taken by its job");
    }

    /// The key a press act presses.
    fn pressed_key(act: super::Act) -> String {
        match act { super::Act::Button(key) => key, other => panic!("not a press: {other:?}") }
    }

    /// Review round 6, B2: Escape or Cancel on a New app password or New API key whose name,
    /// expiry and allowed addresses reached the form asks Save / Discard / Cancel, as the New
    /// masked address does (it closed at once and dropped them); Discard closes it cleared, its
    /// Save is its Create. Unchanged, it closes at once.
    #[test]
    fn b2_a_changed_app_password_or_api_key_asks_before_it_closes() {
        use super::*;
        use mdshared_ui::settings::Slot;
        use super::super::folder_menu::Ask;
        let _scope = settings::CacheScope::new();
        for (name, p, label) in [("app password", "app", "New app password"), ("API key", "key", "New API key")] {
            let (create, cancel, ips) = (format!("server.sec.{p}.create"), format!("server.sec.{p}.cancel"), format!("server.sec.{p}.ips"));
            for by_escape in [true, false] {
                let how = if by_escape { "Escape" } else { "Cancel" };
                let mut page = sp::test_pages::ended_form(name);
                let cache = page.srv.clone().unwrap();
                assert!(crate::server_settings::button(&format!("server.sec.{p}.more"), &cache).is_none());
                for (field, text) in [("desc", "Laptop"), ("expires", "2027-01-31"), ("ips", "10.0.0.5")] {
                    assert!(crate::server_settings::edit(&format!("server.sec.{p}.{field}"), &json!(text), &cache).is_none());
                }
                page.load();
                let mut sh = if by_escape {
                    sp::test_pages::focus(&mut page, &ips);
                    let mut sh = shell_showing(page);
                    assert_eq!(pressed_key(escape_in(&mut sh)), cancel, "{name}: {how}");
                    sh
                } else {
                    assert_eq!(pressed_key(sp::test_pages::press_footer(&mut page, &create, Slot::Cancel)), cancel, "{name}: {how}");
                    shell_showing(page)
                };
                assert!(sh.ask_settings_form(&cancel), "{name}: {how} asks");
                assert!(matches!(sh.fm.ask, Some(Ask::SaveEditor(_))), "{name}: {how}: {:?}", sh.fm.ask);
                let Some((SettingsLeave::Inline { editor, .. }, _)) = sh.fm.settings_leave.clone() else { panic!("{name}: the form's question") };
                assert!(editor.closes(), "{name}: about closing it");
                let (_, body, _) = sh.ask_words(&Ask::SaveEditor(super::super::folder_menu::EditorKind::Settings));
                assert_eq!(body, "Save or discard your changes before closing this editor.");
                let page = sh.settings_page.as_mut().unwrap();
                assert!(page.editor_dirty(&editor), "{name}: {how}: the question is about its typing");
                assert!(!page.unsaved_list().iter().any(|l| l.starts_with(label)), "{name}: never in what leaving's Save covers: {:?}", page.unsaved_list());
                assert_eq!(page.save_editor(&editor), Act::Button(create.clone()), "{name}: the question's Save is its Create");
                page.discard_editor(&editor);
                let k = cache.lock().unwrap();
                assert!(!crate::security::open_forms(&k.sec).iter().any(|f| *f == create), "{name}: {how}: Discard closed it");
                let fields = if p == "app" { [&k.sec.app_desc, &k.sec.app_expires, &k.sec.app_ips] } else { [&k.sec.key_desc, &k.sec.key_expires, &k.sec.key_ips] };
                assert!(fields.iter().all(|f| f.is_empty()), "{name}: cleared");
            }
            // unchanged: its Cancel closes it at once
            let mut page = sp::test_pages::ended_form(name);
            sp::test_pages::focus(&mut page, &format!("server.sec.{p}.desc"));
            let mut sh = shell_showing(page);
            assert_eq!(pressed_key(escape_in(&mut sh)), cancel);
            assert!(!sh.ask_settings_form(&cancel) && sh.fm.ask.is_none(), "{name}: nothing typed, nothing asked");
        }
    }

    /// Review round 6, B2: Escape or Cancel on a changed password change, two-step form (set up
    /// or turned off) or encryption choice asks Discard / Keep editing, Keep editing first and
    /// focused, and never Save (a generic Save must not change a password or turn on
    /// encryption). Keep editing leaves it as typed, the keyboard back in it; Discard closes it
    /// cleared. They closed at once, dropping what was typed. Unchanged, they close at once.
    #[test]
    fn b2_a_changed_password_two_step_or_encryption_form_asks_discard_or_keep_editing() {
        use super::*;
        use mdshared_ui::settings::Slot;
        use super::super::folder_menu::Ask;
        use crate::ui::confirm::{Choice, Tone};
        let _scope = settings::CacheScope::new();
        let forms: [(&str, &str, &str, &str, &[(&str, serde_json::Value)]); 4] = [
            ("password", "server.sec.pw.change", "server.sec.pw.change", "server.sec.pw.cancel",
                &[("server.sec.pw.cur", json!("old-secret")), ("server.sec.pw.new", json!("new-secret-1")), ("server.sec.pw.confirm", json!("new-secret-1"))]),
            ("two-step sign-in", "server.sec.totp.confirm", "server.sec.totp.confirm", "server.sec.totp.cancel",
                &[("server.sec.totp.pw", json!("old-secret")), ("server.sec.totp.code", json!("123456"))]),
            ("two-step sign-in off", "server.sec.totp.disable", "server.sec.totp.confirm", "server.sec.totp.cancel",
                &[("server.sec.totp.pw", json!("old-secret")), ("server.sec.totp.code", json!("123456"))]),
            ("encryption", "server.sec.enc.enable", "server.sec.enc.enable", "server.sec.enc.cancel",
                &[("server.sec.enc.append", json!(true)), ("server.sec.enc.spam", json!(true))]),
        ];
        for (name, commit, form, cancel, fields) in forms {
            let last = fields.last().unwrap().0;
            for by_escape in [true, false] {
                let how = if by_escape { "Escape" } else { "Cancel" };
                let mut page = sp::test_pages::ended_form(name);
                let cache = page.srv.clone().unwrap();
                for (field, value) in fields { assert!(crate::server_settings::edit(field, value, &cache).is_none()); }
                page.load();
                let mut sh = if by_escape {
                    sp::test_pages::focus(&mut page, last);
                    let mut sh = shell_showing(page);
                    assert_eq!(pressed_key(escape_in(&mut sh)), cancel, "{name}: {how}");
                    sh
                } else {
                    assert_eq!(pressed_key(sp::test_pages::press_footer(&mut page, commit, Slot::Cancel)), cancel, "{name}: {how}");
                    shell_showing(page)
                };
                assert!(sh.ask_settings_form(cancel), "{name}: {how} asks");
                let ask = sh.fm.ask.clone().unwrap();
                let Ask::SettingsDiscard { key, form: asked, leave, epoch } = ask.clone() else { panic!("{name}: {how}: {ask:?}") };
                assert_eq!((key.as_str(), asked, leave), (cancel, form, None), "{name}: {how}");
                assert!(sh.fm.settings_leave.is_none(), "{name}: not the Save / Discard / Cancel question");
                // Keep editing, then Discard; no Save
                let (title, body, action) = sh.ask_words(&ask);
                assert_eq!((ask.cancel_label(), action), ("Keep editing", "Discard"), "{name}");
                assert_eq!((ask.tone(), ask.tone().default_choice()), (Tone::Destructive, Choice::Cancel), "{name}: Keep editing first and focused");
                let d = crate::ui::confirm::dialog_with(&title, &body, ask.cancel_label(), action, ask.tone());
                assert_eq!(d.buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(), ["Keep editing", "Discard"], "{name}");
                assert!(!format!("{title} {body}").contains("Save"), "{name}: {title} {body}");
                // Keep editing: as typed, the keyboard back in the form
                sh.fm.ask = None;
                assert_eq!(sh.settings_discard_answered(&key, asked, None, epoch, false), DiscardNext::Nothing);
                assert_eq!(crate::server_settings::discard_only_unsaved(&cache), Some(form), "{name}: {how}: kept");
                let back = if form == "server.sec.enc.enable" { "server.sec.enc.append" } else if by_escape { last } else { fields[0].0 };
                assert_eq!(sp::test_pages::focused_key(sh.settings_page.as_mut().unwrap()).as_deref(), Some(back), "{name}: {how}: back in the form");
                // Discard: closed, cleared, and the press goes on
                assert!(sh.ask_settings_form(cancel));
                let Some(Ask::SettingsDiscard { key, form: asked, epoch, .. }) = sh.fm.ask.take() else { panic!("{name}: asked again") };
                assert_eq!(sh.settings_discard_answered(&key, asked, None, epoch, true), DiscardNext::Press(cancel.into()));
                assert!(crate::server_settings::discard_only_unsaved(&cache).is_none(), "{name}: {how}: discarded");
                let page = sh.settings_page.as_mut().unwrap();
                page.load();
                assert!(page.row_by_key(settings::page::SECURITY, commit).is_none(), "{name}: {how}: closed");
                let k = cache.lock().unwrap();
                let left = [&k.sec.pw_cur, &k.sec.pw_new, &k.sec.pw_confirm, &k.sec.totp_pw, &k.sec.totp_code];
                assert!(left.iter().all(|t| t.is_empty()) && !k.sec.enc_append && !k.sec.enc_spam, "{name}: {how}: cleared");
                assert!(!k.sec.busy, "{name}: nothing sent");
            }
            // unchanged: its Cancel closes it at once
            let mut page = sp::test_pages::ended_form(name);
            sp::test_pages::focus(&mut page, last);
            let mut sh = shell_showing(page);
            assert_eq!(pressed_key(escape_in(&mut sh)), cancel);
            assert!(!sh.ask_settings_form(cancel) && sh.fm.ask.is_none(), "{name}: nothing typed, nothing asked");
        }
    }

    /// Review round 6, B2: leaving Settings (or quitting) with a changed password change,
    /// two-step form and encryption choice asks Discard / Keep editing about each, one at a
    /// time, before the Save / Discard / Cancel question about the rest: none of them is in
    /// what that question's Save presses, so leaving never changes a password, turns two-step
    /// sign-in on or turns on encryption. Keep editing stays.
    #[test]
    fn b2_leaving_settings_never_commits_a_password_two_step_or_encryption_change() {
        use super::*;
        use super::super::folder_menu::{Ask, EditorKind};
        let _scope = settings::CacheScope::new();
        let mut page = sp::test_pages::ended_form("encryption");
        let cache = page.srv.clone().unwrap();
        for open in ["server.sec.app.new", "server.sec.pw.open", "server.sec.totp.start"] {
            assert!(crate::server_settings::button(open, &cache).is_none(), "{open} opens on the page");
        }
        for (field, value) in [("server.sec.pw.cur", json!("old-secret")), ("server.sec.pw.new", json!("new-secret-1")), ("server.sec.pw.confirm", json!("new-secret-1")),
            ("server.sec.totp.pw", json!("old-secret")), ("server.sec.totp.code", json!("123456")), ("server.sec.enc.append", json!(true)),
            ("server.sec.app.desc", json!("Laptop"))] {
            assert!(crate::server_settings::edit(field, &value, &cache).is_none());
        }
        page.load();
        let mut sh = shell_showing(page);
        let login = sh.rec_account();
        sh.settings_page.as_mut().unwrap().login = Some(login);
        assert!(crate::server_settings::unsaved_forms(&cache).is_empty(), "the leave question's Save presses none of them");
        assert!(sh.settings_quit_asks(), "a quit asks too");
        // a quit: the question says it is never saved; Keep editing stays
        assert!(!sh.settings_may_leave(SettingsLeave::Quit, true));
        let ask = sh.fm.ask.take().unwrap();
        let (_, body, _) = sh.ask_words(&ask);
        assert!(body.ends_with("It is never saved when mdmail quits."), "{body}");
        let Ask::SettingsDiscard { key, form, leave, epoch } = ask else { panic!("{ask:?}") };
        assert_eq!((form, leave.clone()), ("server.sec.pw.change", Some((SettingsLeave::Quit, true))));
        assert_eq!(sh.settings_discard_answered(&key, form, leave, epoch, false), DiscardNext::Nothing);
        assert_eq!(crate::server_settings::discard_only_unsaved(&cache), Some("server.sec.pw.change"), "kept");
        // leaving: each asked in turn (the app password last), then nothing is left to ask about
        let leave = SettingsLeave::Rail(RailItem::Mail);
        let page = sh.settings_page.as_mut().unwrap();
        // the Save / Discard / Cancel question's Save, had it been asked, presses none of them
        page.begin_save();
        let mut pressed = vec![];
        while let Some(act) = page.save_next_draft() { if let Act::Button(key) = act { pressed.push(key); } }
        page.end_save();
        assert!(pressed.is_empty(), "{pressed:?}");
        let mut asked = vec![];
        while !sh.settings_may_leave(leave.clone(), false) {
            let Some(Ask::SettingsDiscard { key, form, leave: then, epoch }) = sh.fm.ask.take() else { panic!("{:?}", sh.fm.ask) };
            asked.push(form);
            assert_eq!(sh.settings_discard_answered(&key, form, then, epoch, true), DiscardNext::Leave(leave.clone(), false));
        }
        assert!(sh.fm.ask.is_none() && !matches!(sh.fm.ask, Some(Ask::SaveEditor(EditorKind::Settings))));
        assert_eq!(asked, crate::security::LEAVE_DISCARD_ONLY[..4], "each, one at a time");
        let k = cache.lock().unwrap();
        assert!(!k.sec.busy && !k.sec.otp_enabled && k.sec.enc_pick.is_none() && k.sec.pw_new.is_empty() && k.sec.shown.is_none());
        assert!(k.sec.app_desc.is_empty() && !crate::security::open_forms(&k.sec).contains(&"server.sec.app.create"), "the app password discarded, never created");
    }

    /// Review round 7: leaving Settings or quitting with a typed New app password or New API key
    /// asks Discard / Keep editing (Keep editing first and focused, no Save), as for a password
    /// change, and creates nothing: no Save / Discard / Cancel question whose Save pressed its
    /// Create (the secret, shown once, then waited on a page being left), no server request.
    /// Keep editing stays (a quit stays too); Discard clears it and the leave goes on.
    #[test]
    fn r7_leaving_or_quitting_with_a_new_app_password_or_api_key_creates_nothing() {
        use super::*;
        use super::super::folder_menu::{Ask, EditorKind};
        use crate::ui::confirm::{Choice, Tone};
        let _scope = settings::CacheScope::new();
        let requests = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let seen = requests.clone();
        let server = crate::jmap::Client::fake("https://mail.example.test", "A", &["urn:ietf:params:jmap:core"], move |calls| {
            seen.lock().unwrap().push(calls.to_string());
            Ok(vec![])
        });
        for (name, p, noun) in [("app password", "app", "app password"), ("API key", "key", "API key")] {
            let create = format!("server.sec.{p}.create");
            for (then, anywhere) in [(SettingsLeave::Rail(RailItem::Mail), false), (SettingsLeave::Close, false), (SettingsLeave::Quit, true)] {
                let case = format!("{name}: {then:?}");
                let mut page = sp::test_pages::ended_form(name);
                let cache = page.srv.clone().unwrap();
                for (field, text) in [("desc", "Laptop"), ("expires", "2027-01-31")] {
                    assert!(crate::server_settings::edit(&format!("server.sec.{p}.{field}"), &json!(text), &cache).is_none());
                }
                page.load();
                let mut sh = shell_showing(page);
                let login = sh.rec_account();
                sh.settings_page.as_mut().unwrap().login = Some(login);
                assert!(sh.settings_quit_asks(), "{case}: a quit asks");
                assert!(!sh.settings_page.as_ref().unwrap().has_unsaved(), "{case}: not in what a generic Save covers");
                // Keep editing: stays, as typed
                assert!(!sh.settings_may_leave(then.clone(), anywhere), "{case}: asks");
                let ask = sh.fm.ask.take().expect("a question");
                let Ask::SettingsDiscard { key, form, leave, epoch } = ask.clone() else { panic!("{case}: {ask:?}") };
                assert_eq!((key.as_str(), form, leave.clone()), ("", create.as_str(), Some((then.clone(), anywhere))), "{case}");
                let (title, body, action) = sh.ask_words(&ask);
                assert_eq!(title, format!("Discard the new {noun}?"), "{case}");
                assert!(body.contains(&format!("No {noun} is created.")) && !body.contains("Save"), "{case}: {body}");
                assert_eq!((ask.cancel_label(), action), ("Keep editing", "Discard"), "{case}");
                assert_eq!((ask.tone(), ask.tone().default_choice()), (Tone::Destructive, Choice::Cancel), "{case}: Keep editing first and focused");
                assert_eq!(sh.settings_discard_answered(&key, form, leave, epoch, false), DiscardNext::Nothing, "{case}");
                assert_eq!(crate::server_settings::discard_only_unsaved(&cache), Some(form), "{case}: kept");
                assert_eq!(sp::test_pages::focused_key(sh.settings_page.as_mut().unwrap()), Some(format!("server.sec.{p}.desc")), "{case}: back in the form");
                // what the Save / Discard / Cancel question's Save would press: nothing of it
                let page = sh.settings_page.as_mut().unwrap();
                page.begin_save();
                let mut pressed = vec![];
                while let Some(act) = page.save_next_draft() { if let Act::Button(key) = act { pressed.push(key); } }
                page.end_save();
                for key in &pressed {
                    if let Some(job) = crate::server_settings::button(key, &cache) { let _ = job(&server, &cache); }
                }
                assert!(pressed.is_empty(), "{case}: {pressed:?}");
                // Discard: cleared and closed, and the leave goes on with nothing more to ask
                assert!(!sh.settings_may_leave(then.clone(), anywhere), "{case}: asks again");
                let Some(Ask::SettingsDiscard { key, form, leave, epoch }) = sh.fm.ask.take() else { panic!("{case}: asked again") };
                assert_eq!(sh.settings_discard_answered(&key, form, leave, epoch, true), DiscardNext::Leave(then.clone(), anywhere), "{case}");
                assert!(sh.settings_may_leave(then.clone(), anywhere), "{case}: nothing left");
                assert!(!matches!(sh.fm.ask, Some(Ask::SaveEditor(EditorKind::Settings))) && sh.fm.settings_leave.is_none(), "{case}");
                assert!(!sh.settings_quit_asks(), "{case}");
                assert_eq!(sh.fm.settings_writes, 0, "{case}: no write started");
                let k = cache.lock().unwrap();
                assert!(!k.sec.busy && k.sec.shown.is_none(), "{case}: nothing created");
                assert!(!crate::security::open_forms(&k.sec).iter().any(|f| *f == create), "{case}: closed");
            }
        }
        assert!(requests.lock().unwrap().is_empty(), "no server request: {:?}", requests.lock().unwrap());
    }

    /// Review round 6, S2: Out of office's Use template over a message with edits not saved asks
    /// Replace / Cancel first (Cancel first and focused), by its button and by Ctrl+S; the picker
    /// stays open until the answer. Replace fills the message from the template. An unchanged
    /// message is replaced at once, as before.
    #[test]
    fn s2_use_template_over_a_changed_message_asks_first() {
        use super::*;
        use mdshared_ui::settings::Slot;
        use super::super::folder_menu::Ask;
        use crate::ui::confirm::{Choice, Tone};
        let _scope = settings::CacheScope::new();
        let open = |changed: bool| {
            let mut page = sp::test_pages::ended_form("out-of-office template");
            let cache = page.srv.clone().unwrap();
            if changed {
                let _ = crate::server_settings::edit("server.vacation.subject", &json!("Back Monday"), &cache);
                let _ = crate::server_settings::edit("server.vacation.textBody", &json!("I am away until Monday."), &cache);
            }
            page.load();
            (page, cache)
        };
        let subject = |cache: &crate::server_settings::Shared| cache.lock().unwrap().vac_message.as_ref().map(|m| m["subject"].as_str().unwrap_or("").to_string());
        const USE: &str = "server.vacation.useTemplate";
        for by_key in [false, true] {
            let how = if by_key { "Ctrl+S" } else { "Use template" };
            let (mut page, cache) = open(true);
            let mut sh = if by_key {
                let (sh, act) = ctrl_s_on(page, "server.vacation.template");
                assert_eq!(pressed_key(act), USE, "{how}");
                sh
            } else {
                assert_eq!(pressed_key(sp::test_pages::press_footer(&mut page, USE, Slot::Button)), USE, "{how}");
                shell_showing(page)
            };
            assert!(sh.ask_settings_form(USE), "{how}: asked");
            let ask = sh.fm.ask.take().unwrap();
            let (_, _, action) = sh.ask_words(&ask);
            assert_eq!((ask.cancel_label(), action, ask.tone(), ask.tone().default_choice()), ("Cancel", "Replace", Tone::Careful, Choice::Cancel), "{how}");
            assert_eq!(subject(&cache).as_deref(), Some("Back Monday"), "{how}: nothing replaced before the answer");
            let page = sh.settings_page.as_mut().unwrap();
            page.load();
            assert!(page.rows.iter().any(|r| r.key == USE), "{how}: the picker stays open");
            // Replace
            let Ask::VacationReplace { account, epoch } = ask else { panic!("{how}: {ask:?}") };
            assert!(sh.vacation_replace_confirmed(&account, epoch));
            let now = subject(&cache).unwrap_or_default();
            assert!(!now.is_empty() && now != "Back Monday", "{how}: the template's: {now:?}");
            let page = sh.settings_page.as_mut().unwrap();
            page.load();
            assert!(page.rows.iter().all(|r| r.key != USE), "{how}: the picker closed");
        }
        // unchanged: no question, as before
        let (mut page, cache) = open(false);
        assert_eq!(pressed_key(sp::test_pages::press_footer(&mut page, USE, Slot::Button)), USE);
        let mut sh = shell_showing(page);
        assert!(!sh.ask_settings_form(USE) && sh.fm.ask.is_none());
        assert!(subject(&cache).is_none(), "nothing typed");
    }

    /// Review round 6, S3: the leave question's list names a turn on or off waiting for the
    /// out-of-office message's Save (its Save sends both); a message alone is listed as before.
    #[test]
    fn s3_the_leave_question_names_the_reply_turning_on_or_off_with_the_message() {
        use super::*;
        use super::super::folder_menu::{Ask, EditorKind};
        let _scope = settings::CacheScope::new();
        for (was_on, words) in [(false, "Out-of-office message and turning the reply on (Out of office)"),
            (true, "Out-of-office message and turning the reply off (Out of office)")] {
            let mut shell = shell_on_the_reply();
            let srv = shell.srv.clone();
            srv.lock().unwrap().vacation.as_mut().unwrap()["isEnabled"] = json!(was_on);
            let _ = crate::server_settings::edit("server.vacation.subject", &json!("Back Monday"), &srv);
            assert_eq!(crate::server_settings::unsaved_forms(&srv)[0].label, "Out-of-office message", "the message alone");
            let _ = crate::server_settings::edit("server.vacation.isEnabled", &json!(!was_on), &srv);
            assert!(!shell.settings_may_leave(SettingsLeave::Rail(RailItem::Mail), false));
            let (_, body, _) = shell.ask_words(&Ask::SaveEditor(EditorKind::Settings));
            assert!(body.contains(&format!("\u{2022} {words}")), "{body}");
            let page = shell.settings_page.as_mut().unwrap();
            page.begin_save();
            let Some(Act::Button(key)) = page.save_next_draft() else { panic!("the message's Save") };
            assert_eq!(key, "server.vacation.saveAndSwitch", "its Save sends both, as listed");
        }
    }

    #[test]
    fn the_write_queue_survives_a_panicking_job_and_keeps_its_order() {
        let (tx, rx) = std::sync::mpsc::channel();
        super::server_queue(Box::new(|| panic!("a job fails")));
        for i in 0..3 {
            let tx = tx.clone();
            super::server_queue(Box::new(move || { let _ = tx.send(i); }));
        }
        let got: Vec<i32> = (0..3).map(|_| rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap()).collect();
        assert_eq!(got, [0, 1, 2]);
    }
}
