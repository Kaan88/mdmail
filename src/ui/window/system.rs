//! The window's side of the desktop (U5, `ui::desk`): the tray and its menu, close to tray, the
//! unread badge, what a notification's click or button does, the calendar reminders and the
//! server's notices (the window-free runners of `reminders` and `notices`).
use super::*;
use crate::ui::desk::{self, Desk, ToastDo};
use crate::{desktop, notices, notify, reminders};
use std::time::Instant;

/// How often Trash and Junk retention looks (on a folder reload, at most this often).
const RETENTION_EVERY: Duration = Duration::from_secs(30 * 60);

/// The window's handle, for the taskbar overlay.
fn hwnd_of(window: &winit::window::Window) -> Option<isize> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => Some(h.hwnd.get()),
        _ => None,
    }
}

fn now_ms() -> i64 { chrono::Utc::now().timestamp_millis() }

pub(super) enum Launch {
    Link(String),
    Notification(notify::Activation),
    #[cfg(target_os = "macos")]
    NativeNotification(notify::Activation, Option<crate::platform::macos::ReminderTarget>),
    OpenMail(notify::MailRef),
    Tray(u32),
}

impl Shell {
    /// The window can't be activated (`platform::win::no_activate`): a background run only.
    pub(super) fn no_activate(&self, cx: &mut Cx<'_, Msg>) {
        #[cfg(windows)]
        if let Some(h) = hwnd_of(cx.window()) { crate::platform::win::no_activate(h); }
        #[cfg(not(windows))]
        let _ = cx;
    }
}

impl Shell {
    #[cfg(windows)]
    pub(super) fn start_windows_post(&self, cx: &Cx<'_, Msg>) {
        use crate::platform::win;
        win::protect_winit_helper();
        if let Some(wake) = hwnd_of(cx.window()).and_then(win::main_window_waker) {
            post::attach_window(wake);
        } else {
            crate::restore::log("Windows quit: could not subclass the main window");
            post::attach(cx.proxy());
        }
        win::start_quit_listener(|| post::post(Msg::Quit));
    }

    /// From `App::start`: the notification handler and the tray.
    pub(super) fn start_desktop(&mut self) {
        notify::set_handler(|a| { post::hop(move |sh, cx| sh.toast_activated(cx, a)); });
        self.desk.start(|| { post::hop(|sh, cx| sh.tray_events(cx)); });
    }

    /// Started at sign-in with "Start in the tray": no window (never in a test's background run).
    pub(super) fn start_hidden(&mut self, cx: &mut Cx<'_, Msg>) {
        let args: Vec<String> = std::env::args().collect();
        if desktop::start_hidden_for(&args, &desktop::Prefs::load(), self.desk.available()) && !self.background {
            cx.hide_window();
            self.desk.hidden = true;
        }
    }

    // ---------------- the badge ----------------

    fn unread_total(&self) -> i64 {
        if !self.has_folders() || !settings::bool_pref("faviconUnreadBadge", true) { return 0; }
        let own = self.accounts.get(self.active).map(|a| a.unread).unwrap_or(0);
        let others = match &self.session {
            Session::Demo { account } => (0..demo::accounts().len()).filter(|i| i != account).map(demo::inbox_unread).sum(),
            Session::Live { .. } => crate::unified::other_logins_unread(),
            _ => 0,
        };
        desk::badge_count(own, others, settings::bool_pref("unreadBadgeAllAccounts", true))
    }

    pub(super) fn update_badge(&mut self, cx: &mut Cx<'_, Msg>) {
        let n = self.unread_total();
        self.desk.set_count(n, hwnd_of(cx.window()));
    }

    /// The other accounts' counts again (at most once a minute), then the badge.
    pub(super) fn refresh_other_counts(&self) {
        crate::unified::refresh_other_logins(Arc::new(|| { post::hop(|sh, cx| sh.update_badge(cx)); }), false);
    }

    // ---------------- the tray and the window ----------------

    /// The window's close button (and the system's close): to the tray, or quit.
    /// While a draft is open in its own window, closing the main window hides only the main window
    /// so the draft stays open and keeps saving; when the draft window closes too, mdmail hides to
    /// the tray or quits as configured (`fx-compose-window.html`).
    pub(super) fn close_window(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.ai.open { self.ai_hide(cx); }
        self.save_layout(cx);
        if self.composer_popped_out() {
            self.main_closed_while_popout = true;
            self.desk.hidden = true;
            self.desk.note("main window closed while draft window stays open");
            if !self.desk.inert { self.rx.cards.clear_read_visibility(); cx.hide_window(); }
            self.mark_popout_dirty();
            self.paint_popout_now(cx);
            return;
        }
        let setting = self.desk.close_override.unwrap_or_else(|| desktop::Prefs::load().close_to_tray);
        if !desk::hides_on_close(setting, self.desk.available()) { return self.quit_asking(cx); }
        self.desk.hidden = true;
        self.desk.note("window closed to the tray");
        // an inert tray (a test run) has no icon to bring the window back: it stays shown and
        // only records the close
        if !self.desk.inert { self.rx.cards.clear_read_visibility(); cx.hide_window(); }
    }

    /// Shows the window and brings it forward (never a test's background window).
    pub(super) fn show_main(&mut self, cx: &mut Cx<'_, Msg>) {
        self.main_closed_while_popout = false;
        self.desk.hidden = false;
        self.desk.note("show window");
        if cx.hidden() { cx.show_window(); }
        // the host's restore never activates a background window; the keyboard is asked for
        // only outside one
        if cx.window().is_minimized() == Some(true) { cx.restore(); }
        if !self.background { cx.window().focus_window(); }
        // the window's taskbar button may be a new one: the overlay again, once it is there
        self.timers.arm(Timer::Badge, cx.now());
        self.mark_popout_dirty();
        cx.request_redraw_all();
    }

    // ---------------- Trash and Junk retention ----------------

    /// Deletes what Trash and Junk retention says is due where the user turned it on here
    /// (`retention`, on a worker), at most every [`RETENTION_EVERY`]. It never asks anything:
    /// turning it on is the user's own act (`retention_set_here`, `retention_offer`).
    pub(super) fn retention_check(&mut self) {
        let Session::Live { client, .. } = &self.session else { return };
        if self.retention_at.is_some_and(|t| t.elapsed() < RETENTION_EVERY) { return; }
        self.retention_at = Some(Instant::now());
        let c = client.clone();
        std::thread::spawn(move || {
            let prefs = settings::Settings::load();
            let now = chrono::Utc::now().timestamp();
            let plans = match crate::retention::scan(&c, &prefs, now) {
                Ok(p) => p,
                Err(e) if e == crate::retention::CLOCK_REFUSED => {
                    post::hop(move |sh, cx| { if sh.is_live(&c) { sh.status = e.as_error(); cx.request_redraw_all(); } });
                    return;
                }
                Err(_) => return,
            };
            for p in plans { Self::retention_delete(c.clone(), p); }
        });
    }

    /// Deletes the plan's messages (blocking: a worker) and says how many went and, when it
    /// stopped early, why; the folders and the list are read again. A deletion that stopped is
    /// tried again after `retention::RETRY_AFTER`, not at the next folder reload.
    fn retention_delete(c: Arc<crate::jmap::Client>, p: crate::retention::Plan) {
        let res = crate::retention::apply(&c, &p, chrono::Utc::now().timestamp());
        post::hop(move |sh, cx| {
            if !sh.is_live(&c) { return; }
            if let Ok(d) = &res {
                let wait = crate::retention::look_again_after(d, RETENTION_EVERY);
                sh.retention_at = Instant::now().checked_sub(RETENTION_EVERY.saturating_sub(wait));
            }
            match res {
                // nothing went (nothing due, or a passing reason): quiet
                Ok(d) if d.deleted == 0 => return,
                Ok(d) => { sh.status = { let said = crate::retention::said(&p, &d); if d.stopped.is_some() { said.as_warning() } else { said.into() } }; sh.reload_folders(); sh.sync_list(); }
                Err(e) => sh.status = format!("Old mail in {} could not be deleted: {e}", p.name).as_error(),
            }
            cx.request_redraw_all();
        });
    }

    /// The account retention answers are for: its key (`Client::state_key`; the demo's own) and
    /// how the question names it. None signed out.
    pub(super) fn retention_account(&self) -> Option<(String, String)> {
        match &self.session {
            Session::Live { client } => Some((client.account_scope(), client.username.clone())),
            Session::Demo { account } => Some((format!("demo\n{account}"), self.accounts.get(*account).map(|a| a.email.clone()).unwrap_or_default())),
            _ => None,
        }
    }

    /// The days of `role` were set in mdmail's Settings: 0 turns deleting off (every account); a
    /// number that is not the one this account said yes to asks (Cancel by default). Other
    /// accounts get the offer in their own Trash / Junk.
    pub(super) fn retention_set_here(&mut self, cx: &mut Cx<'_, Msg>, role: &str) {
        let days = crate::retention::days_for(&settings::Settings::load(), role);
        if days == 0 { return cx.request_redraw_all(); }
        let Some((account, label)) = self.retention_account() else { return };
        if crate::retention::consent().get(&crate::retention::consent_key(&account, role)) == Some(&days) { return; }
        if let Err(e) = crate::retention::set_consent(Some(&account), role, None) {
            self.status = format!("Could not clear retention consent: {e}").as_error();
            return cx.request_redraw_all();
        }
        self.ask_retention(cx, account, label, role, days);
    }

    /// The Trash / Junk note's "Turn on": the same question, for the account shown.
    pub(super) fn retention_offer(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some((role, crate::retention::Note::Offer(days))) = self.retention_note() else { return };
        let Some((account, label)) = self.retention_account() else { return };
        self.ask_retention(cx, account, label, role, days);
    }

    fn ask_retention(&mut self, cx: &mut Cx<'_, Msg>, account: String, label: String, role: &str, days: i64) {
        if let (Some(revision), Some(folder)) = (crate::retention::role_revision(), mail::role_id(role)) {
            self.ask_open(super::folder_menu::Ask::Retention { account, label, role: role.to_string(), folder, days, revision });
        } else {
            self.status = "The folder for this role is not available yet. Try turning retention on again when it loads.".as_warning();
        }
        cx.request_redraw_all();
    }

    /// The answer: yes turns deleting on for this account and these days (and looks now, when
    /// that account is still the one shown); no keeps nothing.
    pub(super) fn retention_answer(&mut self, cx: &mut Cx<'_, Msg>, account: String, role: String, folder: String, days: i64, revision: u64, yes: bool) {
        let name = crate::retention::name_of(&role);
        if !yes || self.retention_account().is_none_or(|(a, _)| a != account) {
            self.status = format!("Nothing is deleted from {name}. Its note offers this again.").as_warning();
        } else {
            let confirm = move |role: &str| {
                if crate::retention::days_for(&settings::Settings::load(), role) != days {
                    return Err("Retention days changed. Review the setting and try again.".into());
                }
                crate::retention::confirm_consent(&account, role, days, revision)
            };
            let status = format!("{name} retention is on for this account: messages there longer than {days} {} are deleted when mdmail syncs.",
                if days == 1 { "day" } else { "days" });
            if let Session::Live { client, .. } = &self.session {
                let c = client.clone();
                std::thread::spawn(move || {
                    let result = c.mailboxes().and_then(|boxes| {
                        if crate::folders::role_of(&boxes, &folder) != Some(role.as_str()) {
                            return Err("The folder for this role changed. Review it and turn retention on again.".into());
                        }
                        confirm(&role)
                    });
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) { return; }
                        if result.is_ok() {
                            sh.retention_at = None;
                            sh.retention_check();
                        }
                        sh.status = match result { Ok(_) => Status::success(status), Err(e) => Status::error(e) };
                        cx.request_redraw_all();
                    });
                });
            } else {
                self.status = match confirm(&role) { Ok(_) => Status::success(status), Err(e) => Status::error(e) };
            }
        }
        cx.request_redraw_all();
    }

    // ---------------- mailto: links ----------------

    /// Handle the single-instance handoff for mailto and calendar file or feed launches.
    pub(in crate::ui) fn mailto_arrived(&mut self, cx: &mut Cx<'_, Msg>, url: String) {
        self.launches.push_back(Launch::Link(url));
        self.drain_launches(cx);
    }

    fn launches_wait_for_account(&self) -> bool {
        self.account_transition_active() || self.ov.adding || self.editor_change_pending()
    }

    #[cfg(target_os = "macos")]
    pub(in crate::ui) fn queue_desktop_notification(
        &mut self, cx: &mut Cx<'_, Msg>, activation: notify::Activation, reminder: Option<crate::platform::macos::ReminderTarget>,
    ) {
        self.launches.push_back(Launch::NativeNotification(activation, reminder));
        self.drain_launches(cx);
    }

    pub(super) fn drain_launches(&mut self, cx: &mut Cx<'_, Msg>) {
        while !self.launches_wait_for_account() && self.fm.ask.is_none() {
            if let Some(Launch::Link(_)) = self.launches.front() {
                if self.composer.is_some() { return; }
                if !self.has_folders() {
                    if self.signed_out() { self.status = "Sign in to open the link.".as_warning(); }
                    return;
                }
            }
            #[cfg(target_os = "macos")]
            if matches!(self.launches.front(), Some(Launch::NativeNotification(..))) && !self.has_folders() {
                if self.signed_out() { self.status = "Sign in to open the notification.".as_warning(); }
                return;
            }
            match self.launches.pop_front() {
                Some(Launch::Link(url)) => {
                    self.show_main(cx);
                    #[cfg(windows)]
                    if !self.background {
                        if let Some(h) = hwnd_of(cx.window()) { crate::platform::win::flash_unless_foreground(h); }
                    }
                    self.choose_protocol(cx, url);
                    return;
                }
                Some(Launch::Notification(activation)) => self.toast_activated(cx, activation),
                #[cfg(target_os = "macos")]
                Some(Launch::NativeNotification(activation, reminder)) => self.native_notification_action(cx, activation, reminder),
                Some(Launch::OpenMail(reference)) => self.open_from_toast(cx, reference),
                Some(Launch::Tray(id)) => self.run_tray_command(cx, id),
                None => return,
            }
        }
    }

    pub(super) fn choose_protocol(&mut self, cx: &mut Cx<'_, Msg>, url: String) {
        if crate::protocol_links::ask_before_open() {
            self.ask_open(super::folder_menu::Ask::OpenLink(url));
        } else {
            self.open_protocol(cx, &url);
        }
        cx.request_redraw_all();
    }

    pub(super) fn open_protocol(&mut self, cx: &mut Cx<'_, Msg>, url: &str) {
        if !self.has_folders() { return; }
        if let Some(m) = crate::mailto::parse(url) {
            self.compose_new(cx, &m.to.join(", "), &m.cc.join(", "), &m.bcc.join(", "), &m.subject, &m.body);
        } else if let Some(feed) = crate::protocol_links::feed(url) {
            self.open_calendar_link(Some(&feed), None);
        } else if let Some(path) = crate::protocol_links::calendar_file(url) {
            self.open_calendar_link(None, Some(path));
        }
    }

    pub(super) fn badge_timer(&mut self, cx: &mut Cx<'_, Msg>) {
        self.desk.count = None;
        self.update_badge(cx);
    }

    fn tray_events(&mut self, cx: &mut Cx<'_, Msg>) {
        for e in self.desk.events() {
            match e {
                mdshared_ui::tray::Event::Clicked => self.tray_command(cx, desk::OPEN),
                mdshared_ui::tray::Event::Chosen(id) => self.tray_command(cx, id),
                mdshared_ui::tray::Event::MiddleClicked => {}
            }
        }
        // the icon is gone (Explorer would not take it back): a hidden window must come back
        if self.desk.hidden && !self.desk.available() { self.show_main(cx); }
    }

    pub(super) fn tray_command(&mut self, cx: &mut Cx<'_, Msg>, id: u32) {
        if matches!(id, desk::NEW | desk::CHECK) && self.launches_wait_for_account() {
            self.launches.push_back(Launch::Tray(id));
        } else {
            self.run_tray_command(cx, id);
        }
    }

    fn run_tray_command(&mut self, cx: &mut Cx<'_, Msg>, id: u32) {
        match id {
            desk::OPEN => self.show_main(cx),
            desk::NEW => {
                self.show_main(cx);
                if self.has_folders() { self.compose_new(cx, "", "", "", "", ""); }
            }
            desk::CHECK => self.check_mail(cx),
            desk::QUIT => self.quit_asking(cx),
            _ => {}
        }
        cx.request_redraw_all();
    }

    fn check_mail(&mut self, cx: &mut Cx<'_, Msg>) {
        self.desk.note("check mail");
        match &self.session {
            Session::Live { client, .. } => {
                let c = client.clone();
                self.reload_folders();
                self.sync_list();
                crate::app::check_new_mail(c);
                self.refresh_other_counts();
            }
            Session::Demo { .. } => self.status = "Demo: there is no new mail to check.".into(),
            _ => {}
        }
        cx.request_redraw_all();
    }

    // ---------------- notifications ----------------

    #[cfg(target_os = "macos")]
    fn native_notification_action(
        &mut self, cx: &mut Cx<'_, Msg>, activation: notify::Activation, reminder: Option<crate::platform::macos::ReminderTarget>,
    ) {
        if let (Some(target), ToastDo::Reminder { key, owner, snooze: None }) = (reminder, desk::toast_do(&activation)) {
            if self.reminder_owner().as_deref() == Some(owner.as_str()) {
                self.show_main(cx);
                if let Some(due) = self.reminders.as_mut().and_then(|r| r.dismiss(&key)) {
                    self.open_reminder(cx, &due);
                } else {
                    self.open_reminder_event(cx, &target.event, target.start_ms);
                }
                cx.request_redraw_all();
                return;
            }
        }
        self.toast_activated(cx, activation);
    }

    pub(super) fn toast_activated(&mut self, cx: &mut Cx<'_, Msg>, a: notify::Activation) {
        if self.launches_wait_for_account() {
            self.launches.push_back(Launch::Notification(a));
            return;
        }
        self.desk.note(format!("activated {} {}", a.action, a.context));
        let a11y = crate::a11y::A11y::load();
        match desk::ask_first(desk::toast_do(&a), a11y.confirm_delete, a11y.confirm_archive, &settings::str_pref("deleteAction", "trash")) {
            ToastDo::Reminder { key, owner, snooze } => self.reminder_answer(cx, &key, &owner, snooze),
            ToastDo::Ask { r, action } => self.ask_in_window(cx, r, action),
            ToastDo::Open(r) => self.open_from_toast(cx, r),
            ToastDo::Mail { r, action } => self.toast_mail(cx, r, action),
            ToastDo::Show => self.show_main(cx),
        }
        cx.request_redraw_all();
    }

    /// Delete or Archive on a notification that must be asked about: the window comes up on the
    /// message, and the user does it there (with the window's own question).
    fn ask_in_window(&mut self, cx: &mut Cx<'_, Msg>, r: notify::MailRef, action: &str) {
        self.status.clear();
        self.open_from_toast(cx, r);
        // an account that cannot be shown has said so; signed out there is nothing to delete
        if self.status.is_empty() && self.has_folders() {
            self.status = match action {
                "archive" => "Not archived yet: press Archive to archive this message.",
                _ => "Not deleted yet: press Delete to delete this message.",
            }.as_warning();
        }
        self.desk.note(format!("{action} asked in the window"));
    }

    /// Archive, Mark as read or Delete on a message's notification: only in the account that got
    /// it. The folder is the message's own (never the open one, which may be Trash and would
    /// delete for good).
    fn toast_mail(&mut self, cx: &mut Cx<'_, Msg>, r: notify::MailRef, button: &'static str) {
        let other = "That message belongs to another account. Click the notification to switch to it.";
        match &self.session {
            Session::Live { client, .. } => {
                if let Err(e) = desktop::mail_action(client, &r, button) { self.status = e.as_error(); return; }
            }
            Session::Demo { account } => {
                let own = Some(self.demo_login(*account));
                if r.account.is_some() && r.account != own { self.status = other.as_warning(); return; }
            }
            // signed out: the buttons do nothing
            _ => return,
        }
        let action = desk::list_action(button);
        let folder = r.mailbox.clone().or_else(|| mail::role_id("inbox")).unwrap_or_default();
        let open = self.command_reader_id().unwrap_or("").to_string();
        let ids = vec![r.id.clone()];
        let p = crate::ui::actions::run_confirmed(&ids, action, &folder, &open, &ids);
        self.desk.note(format!("{} {} in {folder}", p.plan.action, r.id));
        self.rx.last = format!("{} {} ok", p.plan.action, r.id);
        self.after_local(cx, &p.plan);
        if let Session::Live { client, .. } = &self.session {
            // the account's write lane (`writeq`), as the reader's and the list's actions: in
            // order with them; archiving by year or month reads the dates the list had not loaded
            let (c, deltas, revert) = (client.clone(), p.deltas, p.revert);
            crate::writeq::mail(crate::writeq::global(), client, p.plan, true, move |plan, res| {
                post::hop(move |sh, cx| {
                    if !sh.is_live(&c) { return; }
                    match res {
                        Ok(()) => { mail::settle(&revert, true); sh.writes_ok(); sh.reload_folders(); sh.sync_list(); }
                        Err(e) => {
                            sh.write_failed(cx, &deltas, &revert, &e);
                            sh.status = format!("Could not {}: {e}", plan.action).as_error();
                            // the window may be closed: the failure is told where the button was
                            let how = crate::app::NewMailPrefs::of(&settings::Settings::load());
                            if how.enabled && !how.dnd {
                                notify::show(notify::Note { id: "action:failed".into(), group: "mail:failed".into(), title: "mdmail".into(), body: sh.status.text().to_string(),
                                    context: String::new(), actions: vec![], sound: false, tone: Default::default() });
                            }
                        }
                    }
                    cx.request_redraw_all();
                });
            });
        } else {
            // nothing goes to a server: the change is final
            mail::settle(&p.revert, true);
        }
    }

    /// A click on a mail notification: the window comes up, the message's account is shown, then
    /// its folder, then the message. Without a message id: that account's Inbox.
    pub(super) fn open_from_toast(&mut self, cx: &mut Cx<'_, Msg>, r: notify::MailRef) {
        if self.launches_wait_for_account() {
            self.launches.push_back(Launch::OpenMail(r));
            return;
        }
        self.show_main(cx);
        let (current, signed_in): (String, Vec<String>) = match &self.session {
            Session::Demo { account } => (self.demo_login(*account),
                self.accounts.iter().filter(|row| row.demo_index.is_some()).map(|row| row.login.key.clone()).collect()),
            Session::Live { client, .. } => (crate::unified::login_of(client),
                crate::oauth::login_keys()),
            _ => return,
        };
        match notify::plan_account(&r, &current, &signed_in) {
            notify::AccountPlan::Here => self.open_here(cx, r, false),
            notify::AccountPlan::Missing => self.status = "That message belongs to an account that is not signed in.".as_warning(),
            notify::AccountPlan::Switch(login) => match self.accounts.iter().position(|row| row.login.key == login) {
                Some(i) => self.switch_account(cx, i, Some(r)),
                None => self.status = "That message belongs to an account that is not signed in.".as_warning(),
            },
        }
    }

    fn view_now(&self, id: &str) -> notify::View {
        let folders: Vec<String> = mail::folder_rows().into_iter().map(|f| f.id).filter(|i| !i.starts_with("__")).collect();
        let account = match &self.session {
            Session::Demo { account } => self.demo_login(*account),
            Session::Live { client, .. } => crate::unified::login_of(client),
            _ => String::new(),
        };
        notify::View {
            account,
            folder: self.open.clone().unwrap_or_default(),
            // a tab narrows the list as a search does
            narrowed: self.searching.is_some() || self.tab != Tab::All,
            listed: !id.is_empty() && self.mlist.index_of(id).is_some(),
            current_mail: self.command_reader_id().unwrap_or("").to_string(),
            inbox: mail::role_id("inbox").filter(|i| folders.contains(i)),
            folders,
        }
    }

    /// Where the message is now comes from the list or from the server (it may have moved since
    /// the notification, or be gone). `fresh`: the account was switched to just now.
    pub(super) fn open_here(&mut self, cx: &mut Cx<'_, Msg>, r: notify::MailRef, fresh: bool) {
        self.leave_settings();
        self.set_view(cx, RailItem::Mail);
        self.menu = None;
        let then = self.view_now(&r.id);
        let v = if fresh { notify::View { folder: String::new(), narrowed: false, listed: false, ..then.clone() } } else { then.clone() };
        if r.id.is_empty() { return self.finish_open(cx, &r, &v, &notify::Location::Unknown); }
        let in_boxes = |m: &Value| m["mailboxIds"].as_object().map(|o| notify::Location::In(o.iter().filter(|(_, v)| **v == true).map(|(k, _)| k.clone()).collect()));
        if !fresh {
            if let Some(at) = mail::email(&r.id).as_ref().and_then(in_boxes) { return self.finish_open(cx, &r, &v, &at); }
        }
        match &self.session {
            Session::Demo { .. } => {
                let at = demo::body(&r.id, self.demo_now).as_ref().and_then(in_boxes).unwrap_or(notify::Location::Gone);
                self.finish_open(cx, &r, &v, &at);
            }
            Session::Live { client, .. } => {
                let c = client.clone();
                std::thread::spawn(move || {
                    let at = desktop::location(&c, &r, true);
                    post::hop(move |sh, cx| {
                        // the user went elsewhere meanwhile: not pulled away
                        if !sh.is_live(&c) || notify::moved_on(&then, &sh.view_now(&r.id)) { return; }
                        sh.finish_open(cx, &r, &v, &at);
                    });
                });
            }
            _ => {}
        }
    }

    fn finish_open(&mut self, cx: &mut Cx<'_, Msg>, r: &notify::MailRef, v: &notify::View, at: &notify::Location) {
        let plan = notify::plan_mail_open(r, v, at);
        // the folder comes back whole: a tab goes back to All
        if let Some(f) = &plan.folder { self.tab = Tab::All; self.open_folder(cx, f); }
        if let Some(n) = plan.notice { self.status = n.as_info(); }
        if plan.open {
            // opened once its row is there, so it is marked read as a click would
            if mail::list_loading() { self.desk.open_when_listed = Some(r.id.clone()); } else { self.show_message(cx, &r.id); }
        }
        cx.request_redraw_all();
    }

    pub(super) fn show_message(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        self.desk.note(format!("open {id}"));
        self.mlist.select_id(id);
        if self.list_only() { self.show_full_reader(cx); }
        self.open_message(cx, id);
        self.focus.focus(Fid::Reader);
    }

    // ---------------- calendar reminders ----------------

    /// A session came up: its reminder runner (and the other signed-in logins', G-100) for this session.
    pub(super) fn start_runners(&mut self, cx: &mut Cx<'_, Msg>) {
        let Session::Live { client, .. } = &self.session else { return };
        self.reminders = reminders::Runner::start(client);
        self.fetch_reminders(cx, false);
        self.refresh_other_counts();
    }

    pub(super) fn stop_runners(&mut self) {
        self.reminders = None;
        self.other_reminders.clear();
        self.rang.clear();
        self.desk.fetched_at = None;
        self.desk.open_when_listed = None;
        self.timers.cancel(Timer::Reminders);
    }

    /// Reads the events that can remind, of the session's login and of the other signed-in
    /// ones (`force`: a calendar changed).
    pub(super) fn fetch_reminders(&mut self, cx: &mut Cx<'_, Msg>, force: bool) {
        let Session::Live { client, .. } = &self.session else { return };
        let c = client.clone();
        self.desk.fetched_at = Some(cx.now());
        // looked again in a minute whatever the read does
        self.timers.arm(Timer::Reminders, cx.now());
        self.fetch_other_reminders(&c, force);
        let Some(r) = self.reminders.as_mut() else { return };
        let job = r.fetch_job(now_ms(), force);
        std::thread::spawn(move || {
            let res = reminders::fetch_events(&c, job.from, job.now, job.far_due);
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                if sh.reminders.as_mut().is_some_and(|r| r.fetched(job, res, now_ms())) { sh.reminder_tick(cx); }
            });
        });
    }

    /// The other signed-in logins' reminders ring too (G-100; Bulwark rings the active account's
    /// only): each login's client (connected on a worker when it is not yet), its own runner
    /// and acknowledged state, read as the session's is. A login signed out since loses its runner.
    fn fetch_other_reminders(&mut self, session: &Arc<jmap::Client>, force: bool) {
        if self.signing_out { return; }
        let active = crate::unified::login_of(session);
        // the account list the window holds (read from the keychain when the session came up, not
        // on every fetch); a login the server turned down has no runner until it signs in again
        let users = reminder_logins(self.accounts.iter().map(|a| &a.login), &active, crate::unified::login_rejected);
        self.other_reminders.retain(|u, _| users.contains(u));
        for user in users {
            let session = session.clone();
            std::thread::spawn(move || {
                let c = crate::unified::client(&user);
                post::hop(move |sh, _| match c {
                    Some(c) if c.has(crate::calendar::CAL) => sh.fetch_other(user, c, session, force),
                    // turned down meanwhile: its runner goes (a login that only failed to connect keeps it)
                    _ => if crate::unified::login_rejected(&user) { sh.other_reminders.remove(&user); },
                });
            });
        }
    }

    /// One other login's read (UI thread, its client connected): its runner made the first time.
    fn fetch_other(&mut self, user: String, c: Arc<jmap::Client>, session: Arc<jmap::Client>, force: bool) {
        // signed out, switched, or this login is the session's now
        // and still one of the signed-in logins, not turned down (the list may have changed since)
        if self.signing_out || !self.is_live(&session) || crate::unified::login_of(&session) == user { return; }
        if !self.accounts.iter().any(|a| a.login.key == user) || crate::unified::login_rejected(&user) { self.other_reminders.remove(&user); return; }
        let r = match self.other_reminders.entry(user.clone()) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(v) => match reminders::Runner::start(&c) { Some(r) => v.insert(r), None => return },
        };
        let job = r.fetch_job(now_ms(), force);
        std::thread::spawn(move || {
            let res = reminders::fetch_events(&c, job.from, job.now, job.far_due);
            post::hop(move |sh, cx| {
                if !sh.is_live(&session) { return; }
                if sh.other_reminders.get_mut(&user).is_some_and(|r| r.fetched(job, res, now_ms())) { sh.reminder_tick(cx); }
            });
        });
    }

    pub(super) fn reminder_tick(&mut self, cx: &mut Cx<'_, Msg>) {
        if !matches!(self.session, Session::Live { .. }) && self.reminders.is_none() && self.other_reminders.is_empty() { return; }
        if self.desk.fetched_at.is_none_or(|t| cx.now().saturating_duration_since(t) >= Duration::from_secs(reminders::REFETCH_SECS)) {
            self.fetch_reminders(cx, false);
        }
        let prefs = settings::Settings::load();
        let (enabled, tasks) = (prefs.bool("calendarNotificationsEnabled", true), prefs.bool("enableCalendarTasks", true));
        let now = now_ms();
        let mut wake = 60_000;
        // the open calendar's webcal feeds are read again as their intervals pass (G-006)
        if self.view == RailItem::Calendar { self.cal_feeds(None); }
        // a reminder of a calendar two signed-in logins share rings once (`reminders::ring_once`)
        let once = |rang: &mut HashMap<String, (String, i64)>, r: &reminders::Runner, v: Vec<reminders::Due>| {
            let items = v.into_iter().map(|d| (r.ring_key(&d), d)).collect();
            reminders::ring_once(rang, &r.owner, items, now)
        };
        if let Some(r) = self.reminders.as_mut() {
            let tick = r.tick(now, enabled, tasks);
            wake = tick.wake_ms;
            let (show, missed) = (once(&mut self.rang, r, tick.show), once(&mut self.rang, r, tick.missed));
            let (owner, login) = (self.reminder_owner().unwrap_or_default(), self.reminder_login());
            self.deliver_reminders(cx, &show, &missed, now, &owner, &login);
        }
        let mut users: Vec<String> = self.other_reminders.keys().cloned().collect();
        users.sort();
        for user in users {
            let Some(r) = self.other_reminders.get_mut(&user) else { continue };
            let tick = r.tick(now, enabled, tasks);
            let owner = r.owner.clone();
            wake = wake.min(tick.wake_ms);
            let tick = reminders::Tick { show: once(&mut self.rang, r, tick.show), missed: once(&mut self.rang, r, tick.missed), ..tick };
            // another login's reminder says whose it is
            let label = crate::oauth::login_label(&user);
            let named = |v: &[reminders::Due]| v.iter().map(|d| reminders::Due { calendar: other_login_label(&d.calendar, &label), ..d.clone() }).collect::<Vec<_>>();
            self.deliver_reminders(cx, &named(&tick.show), &named(&tick.missed), now, &owner, &user);
        }
        self.timers.arm_in(Timer::Reminders, cx.now(), Duration::from_millis(wake.max(500) as u64));
    }

    /// Reminders of login `login` (its runner's `owner` key) are shown: on screen, in the
    /// notification centre and as notifications.
    pub(super) fn deliver_reminders(&mut self, cx: &mut Cx<'_, Msg>, show: &[reminders::Due], missed: &[reminders::Due], now: i64, owner: &str, login: &str) {
        if show.is_empty() && missed.is_empty() { return; }
        let prefs = settings::Settings::load();
        let (dnd, sound, tone) = (prefs.bool("doNotDisturb", false), prefs.bool("calendarNotificationSound", true), notify::chosen_tone(&prefs));
        // "Show the message in notifications" off: no event title or calendar on the lock screen
        let hide = |n: notify::Note| if prefs.bool(notify::PREVIEW_KEY, true) { n } else { notify::reminder_without_content(n) };
        let target = reminder_target(login);
        if !missed.is_empty() {
            let rows = missed.iter().map(|d| reminders::missed_row(d).0).collect::<Vec<_>>().join(", ");
            self.status = format!("{}: {rows}", desk::missed_title(missed.len())).into();
            self.note_centre(login, notices::Kind::Calendar, notices::Level::Info, &desk::missed_title(missed.len()), &rows, &target);
            if let Some(n) = desk::missed_note(missed, dnd) { notify::show(hide(n)); }
        }
        for d in show {
            let title = if d.title.is_empty() { "(no title)" } else { d.title.as_str() };
            self.status = format!("Reminder: {title} ({})", reminders::when_label(d, now)).into();
            self.note_centre(login, notices::Kind::Calendar, notices::Level::Info, title, &reminders::when_label(d, now), &target);
            if let Some(n) = desk::reminder_note(d, owner, dnd, sound, tone, now) { notify::show_reminder(hide(n), d); }
        }
        if prefs.bool(notify::DEVICE_KEY, true) && !dnd && !self.background {
            cx.window().request_user_attention(Some(winit::window::UserAttentionType::Informational));
        }
        cx.request_redraw_all();
    }

    /// Whose reminders show now: the runner's login (the demo, which has no runner: its
    /// account).
    fn reminder_owner(&self) -> Option<String> {
        match &self.session {
            Session::Demo { account } => Some(self.demo_login(*account)),
            _ => self.reminders.as_ref().map(|r| r.owner.clone()),
        }
    }

    /// The login the account's mail entries carry (what sign-out forgets by), not the owner key.
    fn reminder_login(&self) -> String {
        match &self.session {
            Session::Demo { account } => self.demo_login(*account),
            Session::Live { client, .. } => crate::unified::login_of(client),
            _ => String::new(),
        }
    }

    /// The runner whose owner key is `owner`, and its login when it is another login's.
    fn runner_of(&mut self, owner: &str) -> Option<(Option<String>, &mut reminders::Runner)> {
        if self.reminders.as_ref().is_some_and(|r| r.owner == owner) { return self.reminders.as_mut().map(|r| (None, r)); }
        self.other_reminders.iter_mut().find(|(_, r)| r.owner == owner).map(|(u, r)| (Some(u.clone()), r))
    }

    /// "Open" or "N min" on a reminder's notification: in the runner that showed it, whichever
    /// signed-in login it is. Open shows the event's day in the calendar (another login's: the
    /// login to switch to is named).
    fn reminder_answer(&mut self, cx: &mut Cx<'_, Msg>, key: &str, owner: &str, snooze: Option<i64>) {
        let other = "That reminder belongs to an account that is not signed in here.";
        let demo = matches!(self.session, Session::Demo { .. }) && self.reminder_owner().as_deref() == Some(owner);
        match snooze {
            Some(mins) => {
                let found = self.runner_of(owner).is_some_and(|(_, r)| desk::snooze_reminder(Some(r), owner, key, mins, now_ms()));
                if !demo && !found {
                    self.desk.note("reminder of another account: ignored");
                    self.status = other.as_warning();
                    return;
                }
                self.status = format!("Reminder put off by {mins} minutes.").into();
                self.reminder_tick(cx);
            }
            None => {
                self.show_main(cx);
                let Some((login, due)) = self.runner_of(owner).map(|(u, r)| (u, r.dismiss(key))) else {
                    if demo { self.open_calendar(); } else { self.status = other.as_warning(); }
                    return;
                };
                match (login, due) {
                    (None, Some(d)) => self.open_reminder(cx, &d),
                    (None, None) => self.open_calendar(),
                    (Some(user), d) => {
                        let title = d.map(|d| if d.title.is_empty() { "(no title)".to_string() } else { d.title }).unwrap_or_default();
                        self.status = format!("{title}: a reminder of {user}. Switch to that account to see it in its calendar.").into();
                    }
                }
            }
        }
    }

    /// The calendar on the day of a reminder's event, the event picked.
    fn open_reminder(&mut self, cx: &mut Cx<'_, Msg>, d: &reminders::Due) {
        self.open_reminder_event(cx, &d.event, d.start_ms);
    }

    fn open_reminder_event(&mut self, cx: &mut Cx<'_, Msg>, event: &str, start_ms: Option<i64>) {
        use crate::ui::calendar_page::Act;
        self.open_calendar();
        let day = start_ms.and_then(chrono::DateTime::from_timestamp_millis).map(|t| t.with_timezone(&chrono::Local).date_naive());
        if let (Some(day), Some(p)) = (day, self.cal.page.as_mut()) { p.goto(day); }
        self.cal_act(cx, Act::Range);
        if let Some(p) = self.cal.page.as_mut() { p.sel = Some(event.to_owned()); }
        self.cal_act(cx, Act::Select(event.to_owned()));
    }


    // ---------------- automation ----------------

    /// `desk`, `tray click|open|new|check`, `window close`, `close-to-tray on|off`,
    /// `new-mail [N] [dnd]` and `reminder` (the demo's).
    pub(super) fn desk_command(&mut self, cx: &mut Cx<'_, Msg>, cmd: &str, rest: &str) -> Option<String> {
        if cmd == "fixture-toast-account" && self.demo && crate::automation::enabled() {
            let index = rest.parse::<usize>().ok().filter(|i| *i < demo::accounts().len())?;
            self.toast_activated(cx, notify::Activation {
                action: "open".into(), context: notify::inbox_context(&self.demo_login(index)),
            });
            return Some(self.status.text().to_string());
        }
        Some(match (cmd, rest) {
            ("desk", _) => json!({
                "inert": self.desk.inert,
                "hidden": self.desk.hidden,
                "close_to_tray": self.desk.close_override.unwrap_or_else(|| desktop::Prefs::load().close_to_tray),
                "count": self.desk.count,
                "tooltip": self.desk.tooltip,
                "menu": desk::menu().into_iter().map(|i| i.label).collect::<Vec<_>>(),
                "status": self.status,
                "log": self.desk.log,
            }).to_string(),
            ("tray", "click" | "open") => { self.tray_command(cx, desk::OPEN); "ok".into() }
            ("tray", "new") => { self.tray_command(cx, desk::NEW); "ok".into() }
            ("tray", "check") => { self.tray_command(cx, desk::CHECK); "ok".into() }
            ("tray", "quit") if self.demo => { self.tray_command(cx, desk::QUIT); "ok".into() }
            ("window", "close") => { self.close_window(cx); "ok".into() }
            #[cfg(target_os = "macos")]
            ("window", "chrome") if self.demo => json!({
                "title_inset": crate::platform::macos::title_inset(cx.window(), &self.windowed_title_inset),
                "fullscreen": cx.window().fullscreen().is_some(),
            }).to_string(),
            #[cfg(target_os = "macos")]
            ("window", "fullscreen" | "exit-fullscreen") if self.demo => {
                cx.window().set_fullscreen((rest == "fullscreen").then_some(winit::window::Fullscreen::Borderless(None)));
                "ok".into()
            }
            // minimized and back (never activated: a background window stays one)
            ("window", "minimize") => { self.rx.cards.clear_read_visibility(); cx.minimize(); format!("ok minimized={:?}", cx.window().is_minimized()) }
            ("window", "restore") => { if cx.window().is_minimized() == Some(true) { cx.restore(); } cx.request_redraw_all(); format!("ok minimized={:?}", cx.window().is_minimized()) }
            // what a click into a page does (the host's ChildFocus), without taking the keyboard
            ("web-focus", "on" | "off") => { self.child_focus(cx, rest == "on"); "ok".into() }
            ("close-to-tray", "on" | "off") => { self.desk.close_override = Some(rest == "on"); "ok".into() }
            ("new-mail", _) => self.demo_new_mail(rest),
            ("reminder", _) => {
                if !matches!(self.session, Session::Demo { .. }) { return Some("error the demo only".into()); }
                let now = now_ms();
                let due = reminders::Due { key: format!("demo-event:alert:{now}"), event: "demo-event".into(), alert: "alert".into(), fire_ms: now,
                    start_ms: Some(now + 600_000), title: "Design review".into(), calendar: "Work".into(), task: false };
                let (owner, login) = (self.reminder_owner().unwrap_or_default(), self.reminder_login());
                self.deliver_reminders(cx, &[due], &[], now, &owner, &login);
                format!("ok {}", self.status)
            }
            _ => return None,
        })
    }

    /// As if N unread messages of the demo's Inbox had just arrived (`dnd`: under Do not
    /// disturb), through the new-mail notification's own gate.
    fn demo_new_mail(&mut self, rest: &str) -> String {
        let Session::Demo { account } = self.session else { return "error the demo only".into() };
        let mut words = rest.split_whitespace().peekable();
        let n: usize = words.peek().and_then(|w| w.parse().ok()).unwrap_or(1);
        let dnd = rest.split_whitespace().any(|w| w == "dnd");
        let inbox = demo::inbox(account);
        let batch: Vec<notify::NewMail> = demo::page(account, &inbox, 0, 60, self.demo_now, false).emails.iter()
            .filter(|m| m["keywords"]["$seen"] != true).take(n.clamp(1, 10))
            .map(|m| notify::NewMail { id: m["id"].as_str().unwrap_or("").into(), mailbox: inbox.clone(), sender: mail::sender(m),
                subject: m["subject"].as_str().unwrap_or("").into(), preview: m["preview"].as_str().unwrap_or("").into() })
            .collect();
        let login = self.demo_login(account);
        for m in &batch { self.note_centre(&login, notices::Kind::Mail, notices::Level::Info, &m.sender, &m.subject, &notify::mail_context(&m.id, &m.mailbox, &login)); }
        let mut prefs = crate::app::NewMailPrefs::of(&settings::Settings::load());
        prefs.dnd |= dnd;
        match crate::app::new_mail_note(&prefs, &batch, &login, true) {
            Some(note) => {
                let answer = format!("ok shown context={}", note.context);
                notify::show(note);
                answer
            }
            None => "ok quiet".into(),
        }
    }

    pub(super) fn desk_new() -> Desk { Desk::new(crate::automation::enabled()) }
}

/// The centre entry target of a calendar notice: the account's login, as sign-out matches it.
fn reminder_target(login: &str) -> String { notices::calendar_target(login) }

/// The calendar line of another signed-in login's reminder: its calendar and the login.
fn reminder_logins<'a>(rows: impl Iterator<Item = &'a crate::oauth::LoginId>, active: &str,
                       rejected: impl Fn(&str) -> bool) -> Vec<String> {
    rows.filter(|row| !row.key.is_empty() && row.key != active && !rejected(&row.key))
        .map(|row| row.key.clone()).collect()
}

#[test]
fn every_other_reminder_runner_uses_its_login_id_even_when_labels_match() {
    let row = |server| crate::oauth::LoginId::from_entry(&json!({"user":"mail","server":server})).new();
    let active = row("https://active.test");
    let a = row("https://one.test");
    let b = row("https://two.test");
    let rejected = row("https://three.test");
    let rows = [&active, &a, &b, &rejected];
    assert_eq!(reminder_logins(rows.into_iter(), &active.key, |key| key == rejected.key),
        [a.key, b.key]);
}

fn other_login_label(calendar: &str, login: &str) -> String {
    if calendar.is_empty() { login.to_string() } else { format!("{calendar} \u{b7} {login}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reminder_target_uses_the_login_so_sign_out_drops_it() {
        let login = "00000000-0000-4000-8000-000000000001";
        let other = "00000000-0000-4000-8000-000000000002";
        let mut c = notices::Center::default();
        c.add_kind(notices::Kind::Calendar, notices::Level::Info, "Standup", "in 5 min", &reminder_target(login), 1);
        c.add_kind(notices::Kind::Calendar, notices::Level::Info, "Other", "in 5 min", &reminder_target(other), 2);
        c.drop_accounts(&[login]);
        assert_eq!(c.entries.len(), 1);
        assert_eq!(c.entries[0].title, "Other");
    }
}
