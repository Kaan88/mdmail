//! Docked assistant panel and the bridge between its transcript and the assistant core.
mod log;
mod render;
mod settings_popover;
mod transcript;
mod view;
pub use settings_popover::Setting as AssistantSetting;
#[cfg(test)]
mod tests;
use log::{UndoStatus, Log, ReplyTarget, Row};
use super::*;
use crate::assistant::{
    self as ai, config, context, conversation::{AnswerEvent, Approval, Conversation},
    tools::{self, Host, Navigation, NavigationTarget, mail::{Login, Mail, MessageId, message_links_off}}, Cancel,
};
use mdshared_ui::{controls::button, textarea::{Area, TabKey, TextArea}, theme::Palette};
use ai::prompts::{self, MenuItem};
use std::sync::mpsc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum DraftAction { Reply, ReplyAll, Forward, New, Copy }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Hit {
    Prompt, Transcript, Send, Stop, Close, Reset, Settings, OpenAiSettings, Actions, Provider, Effort, ClearSelection, Chip(usize),
    Skip(usize), Approve(usize), Step(usize), Found(usize, usize), Draft(usize, usize, DraftAction),
    Copy(usize), Link(usize, u64, u64), Navigate(usize), HtmlLinks(usize), Undo(usize), DismissUndo(usize), ConfirmClose, ConfirmLink, CancelLink, CompactBack,
}

impl Hit {
    fn feed_row(self) -> Option<usize> {
        match self {
            Self::Skip(i) | Self::Approve(i) | Self::Step(i) | Self::Found(i, _) | Self::Draft(i, ..)
            | Self::Copy(i) | Self::Navigate(i) | Self::HtmlLinks(i) | Self::Undo(i) | Self::DismissUndo(i) => Some(i),
            Self::Link(row, ..) => Some(row),
            _ => None,
        }
    }
}

#[derive(PartialEq, Eq)]
enum NavigationScope { Current, Navigating, Superseded }

struct Run {
    id: Arc<()>,
    cancel: Cancel,
    approval_scope: Cancel,
    navigation: NavigationScope,
    context: Option<(String, Option<MessageId>)>,
    passage_subject: Option<String>,
    mail: Option<Arc<AppMail>>,
}

impl Run {
    fn new(context: Option<(String, Option<MessageId>)>, passage_subject: Option<String>) -> Self {
        Self { id: Arc::new(()), cancel: Cancel::new(), approval_scope: Cancel::new(),
            navigation: NavigationScope::Current, context, passage_subject, mail: None }
    }

    fn matches_passage(&self, passage: &Passage) -> bool {
        self.context.as_ref().is_some_and(|(row, message)| match (message, &passage.identity) {
            (Some(a), Some(b)) => a == b,
            _ => row == &passage.source_row,
        })
    }

    fn begin_navigation(&mut self) -> bool {
        if self.navigation != NavigationScope::Current { return false; }
        self.navigation = NavigationScope::Navigating;
        true
    }

    fn end_navigation(&mut self) {
        if self.navigation == NavigationScope::Navigating { self.navigation = NavigationScope::Current; }
    }
}

pub(super) struct Panel {
    pub open: bool,
    width_hidden: bool,
    compact_approval: bool,
    compact_scroll: f32,
    compact_scroll_max: f32,
    prompt: TextArea,
    settings: config::Settings,
    providers: Vec<config::Provider>,
    preferred: Option<String>,
    log: Log,
    archive_id: Option<String>,
    run: Option<Run>,
    conversation: Option<Conversation>,
    reply: Option<ReplyTarget>,
    selection: Option<Passage>,
    view: view::View,
    announcements: std::collections::VecDeque<(u64, &'static str)>,
    announcement_id: u64,
    pub(super) native_input: Option<crate::ui::code_dialog::InputTime>,
    pub(super) input: Option<crate::ui::code_dialog::InputTime>,
}

struct Passage {
    reader_row: String,
    source_row: String,
    subject: String,
    text: String,
    message: Option<Arc<Value>>,
    identity: Option<MessageId>,
}

#[derive(Default)]
struct LinkSources {
    members: std::collections::HashSet<MessageId>,
    flagged: std::collections::HashSet<MessageId>,
    threads: std::collections::HashSet<MessageId>,
    gone: std::collections::HashSet<MessageId>,
    urls: std::collections::HashSet<String>,
}

fn combine_policy(a: Option<bool>, b: Option<bool>) -> Option<bool> {
    a.into_iter().chain(b).reduce(|a, b| a || b)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LinkDecision { Open, Confirm, Flagged, Unavailable }

impl LinkSources {
    fn disposition(&self, _href: &str, check_failed: bool, confirmed: bool) -> LinkDecision {
        if self.blocked() { return LinkDecision::Flagged; }
        if check_failed { return LinkDecision::Unavailable; }
        // A URL the model wrote can carry looked-up data in its query, so none opens on one click.
        if !confirmed { return LinkDecision::Confirm; }
        LinkDecision::Open
    }
    fn track(&mut self, identity: MessageId) {
        self.gone.remove(&identity);
        self.members.insert(identity);
    }

    fn observe(&mut self, identity: MessageId, verdict: Option<bool>) {
        if verdict != Some(true) { return; }
        self.flagged.insert(identity);
    }
    fn record(&mut self, identity: MessageId, verdict: Option<bool>) {
        self.track(identity.clone());
        self.observe(identity, verdict);
    }

    fn merge(&mut self, sources: tools::MailSources) {
        self.urls.extend(sources.urls);
        self.threads.extend(sources.threads);
        for identity in sources.ids { self.track(identity); }
        for (identity, verdict) in sources.messages {
            if verdict.is_some() { self.record(identity, verdict); }
        }
        for identity in sources.absent {
            self.members.insert(identity.clone());
            self.gone.insert(identity);
        }
    }

    fn check_members(&self) -> impl Iterator<Item = &MessageId> {
        self.members.difference(&self.gone)
    }

    fn blocked(&self) -> bool {
        !self.members.is_disjoint(&self.flagged)
    }

    fn finish_check(&mut self, checked: tools::MailSources) -> bool {
        let clean: std::collections::HashSet<_> = checked.messages.iter()
            .filter_map(|(id, verdict)| (*verdict == Some(false)).then_some(id)).collect();
        let complete = self.threads.is_subset(&checked.threads)
            && self.check_members().chain(&checked.ids).all(|id| clean.contains(id) || checked.absent.contains(id))
            && checked.messages.iter().all(|(_, verdict)| *verdict == Some(false));
        self.merge(checked);
        !complete || self.blocked()
    }
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            open: false,
            width_hidden: false,
            compact_approval: false,
            compact_scroll: 0.0,
            compact_scroll_max: 0.0,
            prompt: crate::ui::caret::style(TextArea::new()).tab_key(TabKey::MoveFocus)
                .menu_look(crate::ui::elevation::menu_look()).timer_name("mdmail.area.assistant"),
            settings: config::Settings::default(), providers: vec![], preferred: None,
            log: Log::default(), archive_id: None, run: None, conversation: None, reply: None, selection: None,
            view: view::View::default(), announcements: Default::default(), announcement_id: 0, native_input: None, input: None,
        }
    }
}

impl Panel {
    fn announce(&mut self, text: &'static str) {
        self.announcement_id += 1;
        self.announcements.push_back((self.announcement_id, text));
        if self.announcements.len() > 4 { self.announcements.pop_front(); }
    }

    fn configure(&mut self, settings: config::Settings) {
        let chosen = |s: &config::Settings| s.default_conn().map(|c| (c.id.clone(), c.chosen_model()));
        // the remembered pick names a connection by id: forget it when that id is gone or now
        // means another service (another type or address)
        let same = |s: &config::Settings, id: &str| s.conn(id).map(|c| (c.kind, c.base_url.trim().trim_end_matches('/').to_string()));
        let moved = self.preferred.as_deref().map(|p| p.split(':').next().unwrap_or(""))
            .is_some_and(|id| same(&settings, id).is_none() || same(&self.settings, id) != same(&settings, id));
        if moved || chosen(&self.settings) != chosen(&settings) {
            self.preferred = None;
        }
        if self.log.set_redactor(settings.provider_redactor()) { self.view.invalidate_geometry(&mut self.log); }
        self.providers = config::available_providers(&settings);
        self.settings = settings;
    }

    pub(super) fn preferred_width(&self, saved: Option<f32>) -> f32 {
        self.view.drag_width().or(saved).unwrap_or(layout::ASSISTANT_DEFAULT)
    }

    pub(super) fn dragging_width(&self) -> bool { self.view.drag_width().is_some() }

    fn provider(&self) -> Option<config::Provider> {
        config::pick_provider(&self.settings, self.preferred.as_deref())
    }

    fn stop(&mut self) {
        if let Some(run) = &self.run { run.cancel.cancel(); }
        self.deny_approvals();
    }

    fn deny_approvals(&mut self) {
        if let Some(run) = &self.run { run.approval_scope.cancel(); }
        while let Some(i) = self.log.pending { self.log.answer(i, false); }
        self.compact_approval = false;
        self.compact_scroll = 0.0;
        self.compact_scroll_max = 0.0;
        self.view.pressed = None;
        self.view.offer_close(None);
    }

    fn accepts_approval(&self) -> bool {
        self.open && self.run.as_ref().is_none_or(|r| !r.cancel.is_cancelled() && !r.approval_scope.is_cancelled())
    }

    fn sync_width(&mut self, room: f32) -> bool {
        let resume_margin = if self.width_hidden { 16.0 } else { 0.0 };
        let hidden = self.open && room < layout::ASSISTANT_MIN + resume_margin;
        if self.width_hidden == hidden { return false; }
        self.width_hidden = hidden;
        if hidden {
            self.view.hide(&mut self.log);
            if self.log.pending.is_some() {
                self.compact_approval = true;
                self.compact_scroll = 0.0;
            }
        } else {
            self.compact_approval = false;
            self.compact_scroll = 0.0;
            self.compact_scroll_max = 0.0;
            self.view.hide(&mut self.log);
            self.view.reveal_pending = self.log.pending.is_some();
        }
        true
    }

    fn hide(&mut self) {
        self.stop();
        self.open = false;
        self.width_hidden = false;
        self.compact_approval = false;
        self.compact_scroll = 0.0;
        self.compact_scroll_max = 0.0;
        self.view.hide(&mut self.log);
    }

    pub(super) fn supersede_navigation(&mut self) {
        if let Some(run) = self.run.as_mut().filter(|r| r.navigation == NavigationScope::Current) {
            run.navigation = NavigationScope::Superseded;
        }
    }

    fn begin_navigation(&mut self, user_open_pending: bool) -> bool {
        if user_open_pending {
            self.context_changed();
            return false;
        }
        self.run.as_mut().is_some_and(Run::begin_navigation)
    }

    fn context_changed(&mut self) {
        if !self.run.as_ref().is_some_and(|r| r.navigation == NavigationScope::Navigating) {
            self.deny_approvals();
        }
        self.clear_preview();
    }

    fn preview_changed(&mut self, previous_reader: Option<&str>, next_reader: Option<&str>) {
        if previous_reader != next_reader { self.context_changed(); } else { self.clear_preview(); }
    }

    fn clear_preview(&mut self) {
        self.supersede_navigation();
        if let Some(run) = self.run.as_mut() { run.passage_subject = None; }
        self.selection = None;
        self.view.invalidate_geometry(&mut self.log);
    }

    fn suspend(&mut self) {
        self.context_changed();
        self.open = false;
        self.width_hidden = false;
        self.compact_approval = false;
        self.compact_scroll = 0.0;
        self.compact_scroll_max = 0.0;
        self.view.hide(&mut self.log);
    }

    fn set_passage(&mut self, passage: Passage) {
        if self.run.as_ref().is_some_and(|run| !run.matches_passage(&passage)) {
            self.context_changed();
        }
        self.selection = Some(passage);
    }

    fn passage(&self, row: Option<&str>) -> Option<&Passage> {
        self.selection.as_ref().filter(|p| Some(p.reader_row.as_str()) == row)
    }

    fn context_subject<'a>(passage: Option<&'a Passage>, run: Option<&'a Run>, reader_subject: Option<&'a str>) -> Option<&'a str> {
        passage.map(|p| p.subject.as_str()).or_else(|| run?.passage_subject.as_deref()).or(reader_subject)
    }

    pub(super) fn reset(&mut self) {
        self.stop();
        *self = Self::default();
    }

    fn new_chat(&mut self) {
        self.stop();
        self.archive_id = None;
        self.run = None;
        self.conversation = None;
        self.reply = None;
        self.log.keep_undo_history();
        self.announcements.clear();
        self.log.set_redactor(self.settings.provider_redactor());
        self.prompt.set_text("");
        self.view.clear_log(&mut self.log);
        self.view.focus = Some(Hit::Prompt);
    }

    fn accept_chat_observations(&mut self, chat: &Arc<()>, sources: tools::MailSources) -> bool {
        if !Arc::ptr_eq(&self.log.chat_id, chat) { return false; }
        self.log.sources.merge(sources);
        true
    }

    fn record_transfer(&mut self, log_id: &Arc<()>, change: tools::mail::MailChange, mail: Arc<AppMail>) -> bool {
        if !Arc::ptr_eq(&self.log.id, log_id) { return false; }
        let row = self.log.push(Row::MailTransfer { change, undo_status: UndoStatus::Ready });
        self.log.undo_mail.insert(row, mail);
        true
    }

    fn event(&mut self, event: AnswerEvent) {
        let event = match event {
            AnswerEvent::MailContext(sources) => {
                self.log.sources.merge(sources);
                return;
            }
            AnswerEvent::Approval(mut card) if !self.accepts_approval() => {
                if let Some(reply) = card.reply.take() { let _ = reply.send(false); }
                return;
            }
            event => event,
        };
        if let AnswerEvent::Step { result, .. } = &event {
            self.log.sources.merge(result.mail_sources.clone());
            if let Some(target) = &result.draft_target {
                self.reply = Some(target.clone());
            }
        }
        let undo = matches!(&event, AnswerEvent::Step { result, .. }
            if result.mail_change.as_ref().is_some_and(tools::mail::MailChange::can_undo));
        match &event {
            AnswerEvent::Done => self.announce("Assistant answer complete"),
            AnswerEvent::Approval(card) if card.reply.is_some() => {
                self.announce("Assistant approval pending");
                if self.width_hidden && self.log.pending.is_none() && !self.compact_approval {
                    self.compact_approval = true;
                    self.compact_scroll = 0.0;
                }
            }
            _ => {}
        }
        let redactions = self.log.redactions;
        self.log.event(event, self.reply.as_ref());
        if redactions != self.log.redactions { self.view.invalidate_geometry(&mut self.log); }
        if undo {
            if let Some(mail) = self.run.as_ref().and_then(|run| run.mail.clone()) {
                self.log.undo_mail.insert(self.log.rows.len() - 1, mail);
            }
        }
    }
}

impl Drop for Panel {
    fn drop(&mut self) { self.stop(); }
}

fn step_label(name: &str) -> &str {
    match name {
        "search_mail" => "Searched your mail",
        "read_message" => "Read a message",
        "list_folders" => "Looked at your folders",
        "search_contacts" => "Searched your contacts",
        "list_events" => "Checked your calendar",
        "list_tasks" => "Checked your tasks",
        "list_calendars" => "Looked at your calendars",
        "list_messages" => "Listed a folder",
        "read_attachment" => "Read an attachment",
        "list_accounts" => "Looked at your accounts",
        "list_tags" => "Looked at your tags",
        "list_address_books" => "Looked at your address books",
        "get_contact" => "Read a contact",
        "find_duplicate_contacts" => "Looked for duplicate contacts",
        "export_contacts" => "Exported contacts as vCard",
        "list_mailing_lists" => "Looked at your mailing lists",
        "open_message" => "Opened a message",
        "show_folder" => "Showed a folder",
        "open_address_book" => "Opened the address book",
        "jmap_accounts" => "Looked at your JMAP accounts",
        "jmap_request" => "Read from the JMAP server",
        "create_masked_address" => "Created a masked address",
        "jmap_download" => "Downloaded from the JMAP server",
        "list_files" => "Looked at your files",
        "find_files" => "Searched your files",
        "read_file" => "Read a file",
        "list_scheduled" => "Checked your scheduled mail",
        "reschedule_message" => "Rescheduled a message",
        "cancel_scheduled" => "Cancelled a scheduled send",
        name => name,
    }
}

fn visible_text(text: &str) -> String {
    static TOOL_TAGS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let escaped = TOOL_TAGS.get_or_init(|| regex::Regex::new(r"(?i)(<\s*)\\(/\s*(?:attachment|all-headers|file))").unwrap());
    escaped.replace_all(&context::restore_tags(text), "$1$2").into_owned()
}

type Sources = Vec<(String, Arc<jmap::Client>)>;

fn row_identity<'a>(row: &str, sources: &'a Sources) -> Option<(MessageId, &'a jmap::Client)> {
    let (login, shared, email) = crate::unified::parse_row(row).or_else(|| Some((sources.first()?.0.as_str(), None, row)))?;
    let (_, client) = sources.iter().find(|(id, _)| id == login)?;
    let id = MessageId { login: Login::id_for(client), account: shared.unwrap_or(&client.account).into(), id: email.into() };
    Some((id, client))
}

fn ai_message_row(message: &MessageId, sources: &Sources) -> Option<String> {
    let (user, client) = sources.iter().find(|(_, c)| Login::id_for(c) == message.login)?;
    let shared = (client.account != message.account).then_some(message.account.as_str());
    Some(if shared.is_none() && sources.first().is_some_and(|(active, _)| active == user) {
        message.id.clone()
    } else {
        crate::unified::row_id(user, shared, &message.id)
    })
}

fn reader_draft_target(wanted: &MessageId, loaded: &MessageId, original: &Value, client: &jmap::Client) -> Option<ReplyTarget> {
    if loaded != wanted { return None; }
    ReplyTarget::verified(wanted.clone(), original, &client.scoped(&wanted.account), false)
}

struct AppMail {
    generation: u64,
    list: Vec<(String, Arc<jmap::Client>, Arc<Login>)>,
}

impl AppMail {
    fn new(generation: u64, sources: Sources) -> Self {
        let list = sources.into_iter().map(|(key, c)| {
            let login = Arc::new(Login::new(c.scoped(&c.account)));
            (key, c, login)
        }).collect();
        Self { generation, list }
    }

    fn active(&self) -> bool { app::is_current(self.generation) }

    fn memory_client(&self) -> Result<&jmap::Client, String> {
        let (key, client, _) = self.list.first().ok_or(tools::LOGGED_OUT)?;
        if !self.active() || client.is_rejected() || !crate::unified::cached_client(key).is_some_and(|c| Arc::ptr_eq(client, &c)) {
            return Err(tools::LOGGED_OUT.into());
        }
        Ok(client)
    }
}

impl Mail for AppMail {
    fn active_login(&self) -> Result<Arc<Login>, String> {
        self.memory_client()?;
        Ok(self.list[0].2.clone())
    }

    fn logins(&self) -> Vec<Arc<Login>> {
        if self.memory_client().is_err() { return vec![]; }
        self.list.iter().filter_map(|(key, client, login)| {
            (!client.is_rejected() && crate::unified::cached_client(key).is_some_and(|current| Arc::ptr_eq(client, &current)))
                .then(|| login.clone())
        }).collect()
    }

    fn memories(&self) -> Result<Vec<String>, String> {
        let c = self.memory_client()?;
        let key = c.login_key().to_owned();
        ai::memory::Store::profile().notes(&key).map_err(|e| e.to_string())
    }

    fn remember(&self, note: &str) -> Result<(), String> {
        let c = self.memory_client()?;
        let key = c.login_key().to_owned();
        ai::memory::Store::profile().add(&key, note).map_err(|e| e.to_string())
    }

    fn setting(&self, key: &str) -> Result<Value, String> {
        if !self.active() { return Err(tools::LOGGED_OUT.into()); }
        Ok(json!(settings::flag_pref(key)))
    }

    fn change_setting(&self, key: &str, old: &Value, new: &Value) -> Result<(), String> {
        let mut result = Err(tools::LOGGED_OUT.into());
        settings::with_live(|s| {
            if !self.active() { return; }
            result = s.set_assistant_flag(key, old, new);
        });
        if result.is_ok() {
            let (key, generation) = (key.to_owned(), self.generation);
            post::hop(move |sh, cx| {
                if app::is_current(generation) {
                    sh.settings_applied(cx, &key);
                    cx.request_redraw_all();
                }
            });
        }
        result
    }

    fn tags(&self) -> Vec<crate::tags::TagDef> {
        self.memory_client().map_or_else(|_| Vec::new(), |client| crate::tags::defs_for(client.login_key()))
    }

    fn tags_for(&self, login: &str) -> Vec<crate::tags::TagDef> {
        if !self.logins().iter().any(|entry| entry.id == login) { return Vec::new(); }
        crate::tags::defs_for(login)
    }

    fn create_tag(&self, name: &str, color: &str) -> Result<String, String> {
        let login = self.memory_client()?.login_key();
        let mut result = Err(tools::LOGGED_OUT.into());
        settings::with_live(|s| {
            if self.memory_client().is_err() { return; }
            let mut defs = crate::tags::parse(crate::tags::value_for(s.prefs.get(crate::tags::KEY), login));
            result = tools::mail::new_tag(&mut defs, name, color);
            if result.is_ok() {
                crate::tags::store(&mut s.prefs, login, crate::tags::to_value(&defs));
                s.save();
            }
        });
        result
    }

    fn edit_tags(&self, edit: &mut dyn FnMut(&mut Vec<crate::tags::TagDef>) -> Result<String, String>) -> Result<String, String> {
        let login = self.memory_client()?.login_key().to_owned();
        let mut result = Err(tools::LOGGED_OUT.into());
        let mut deleted = Vec::new();
        settings::with_live(|s| {
            if self.memory_client().is_err() { return; }
            let mut defs = crate::tags::parse(crate::tags::value_for(s.prefs.get(crate::tags::KEY), &login));
            let before: Vec<String> = defs.iter().map(|d| d.id.clone()).collect();
            result = edit(&mut defs);
            if result.is_ok() {
                crate::tags::store(&mut s.prefs, &login, crate::tags::to_value(&defs));
                s.save();
                deleted = before.into_iter().filter(|id| !defs.iter().any(|d| d.id == *id)).collect();
            }
        });
        if result.is_ok() { self.refresh_window(Refresh::Tags(deleted)); }
        result
    }

    fn saved_searches(&self) -> Result<Vec<crate::saved_searches::Saved>, String> {
        Ok(crate::saved_searches::load(self.memory_client()?.login_key()))
    }

    fn add_saved_search(&self, name: &str, query: &str) -> Result<(), String> {
        let done = crate::saved_searches::add(self.memory_client()?.login_key(), name, query);
        if done.is_ok() { self.refresh_window(Refresh::Searches); }
        done
    }

    fn remove_saved_search(&self, id: &str) -> Result<bool, String> {
        let done = crate::saved_searches::remove(self.memory_client()?.login_key(), id);
        if done.is_ok() { self.refresh_window(Refresh::Searches); }
        done
    }

    fn trusted_senders(&self) -> Result<Vec<String>, String> {
        self.memory_client()?;
        Ok(crate::trustbook::view_list(&settings::snapshot()))
    }

    fn trust_sender(&self, address: &str) -> Result<String, String> {
        let (key, _, _) = self.list.first().ok_or(tools::LOGGED_OUT)?;
        self.memory_client()?;
        let client = crate::unified::cached_client(key).ok_or(tools::LOGGED_OUT)?;
        let (tx, rx) = mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let on = crate::trustbook::setting_on(&settings::snapshot());
        crate::trustbook::trust_sender(Arc::new(move |m: Option<Result<String, String>>| { let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(m); }),
            Some(client), address.to_owned(), on);
        let answer = rx.recv_timeout(Duration::from_secs(15)).map_err(|_| tools::OUTCOME_UNKNOWN.to_string())?;
        if matches!(answer, Some(Ok(_))) { self.refresh_window(Refresh::Trusted); }
        match answer {
            Some(Ok(text)) => Ok(text),
            Some(Err(e)) => Err(e),
            None => Err(tools::LOGGED_OUT.into()),
        }
    }

    fn untrust_sender(&self, address: &str) -> Result<(), String> {
        let (key, _, _) = self.list.first().ok_or(tools::LOGGED_OUT)?;
        self.memory_client()?;
        let client = crate::unified::cached_client(key).ok_or(tools::LOGGED_OUT)?;
        let result = if crate::trustbook::setting_on(&settings::snapshot()) {
            crate::trustbook::remove(&client, address, crate::trustbook::generation())
        } else {
            let addr = crate::trust::sender_key(address);
            settings::trusted_local_update(|l| l.retain(|e| *e != addr));
            Ok(())
        };
        if result.is_ok() { self.refresh_window(Refresh::Trusted); }
        // the session ended or the account changed while this ran
        result.map_err(|e| if e == "stale" { tools::LOGGED_OUT.to_string() } else { e })
    }

    fn mute_folder(&self, scope: &str, folder: &str, muted: bool) -> Result<(), String> {
        if !self.active() { return Err(tools::LOGGED_OUT.into()); }
        settings::update_pref(crate::folders::KEY_MUTES, |v| {
            let mut m = crate::folders::Mutes::decode(v);
            m.set_muted(scope, folder, muted);
            m.encode()
        });
        self.refresh_window(Refresh::Folders);
        Ok(())
    }

    fn hides_unsubscribed(&self) -> bool {
        settings::Settings::load().bool(crate::folders::KEY_HIDE_UNSUBSCRIBED, false)
    }

    fn folder_subscribed(&self, login: &str, _account: &str, folder: &str, on: bool) {
        let (generation, login, folder) = (self.generation, login.to_owned(), folder.to_owned());
        // as the folder settings' switch does: the shown folder list takes the change at once
        post::hop(move |sh, cx| {
            if !app::is_current(generation) || mail::view_login() != login { return; }
            mail::patch_mailboxes(|boxes| for m in boxes.iter_mut().filter(|m| m["id"] == folder.as_str()) { m["isSubscribed"] = json!(on); });
            sh.folders_changed(cx);
            cx.request_redraw_all();
        });
    }
}

/// What a local-settings change made by the assistant has to refresh in the window.
enum Refresh {
    /// Tags renamed, recoloured or deleted (the deleted keys).
    Tags(Vec<String>),
    Searches,
    /// Who is trusted changed: the open message's pictures and banner are decided again.
    Trusted,
    Folders,
}

/// Whether an open Settings page may reload now: never under the user's typing, and never while
/// the Trusted senders editor is open or saving (its Save compares with the list it showed).
fn settings_may_reload(p: &crate::ui::settings_page::Page) -> bool {
    !p.busy_typing() && p.trusted_save().is_none()
}

impl AppMail {
    /// After a local-settings change, as the window's own menus refresh after theirs: the sidebar,
    /// the message list's tag pills and the open message's header, the search box's saved
    /// searches, the open message's pictures, and an open Settings page.
    fn refresh_window(&self, what: Refresh) {
        let generation = self.generation;
        post::hop(move |sh, cx| {
            if !app::is_current(generation) { return; }
            sh.folders_changed(cx);
            match &what {
                Refresh::Tags(deleted) => {
                    sh.mlist.rebuild(mail::list_rows());
                    sh.refresh_retained_header();
                    if let Some(p) = sh.settings_page.as_mut() { for id in deleted { p.forget_deleted_tag(id); } }
                }
                Refresh::Searches => sh.sx.stale(),
                // as trustbook_done does: the reader's own rule (not junk, not forged) decides
                Refresh::Trusted => {
                    if crate::redecide_remote() { sh.show_page(); }
                    sh.refresh_banners();
                }
                Refresh::Folders => {}
            }
            if let Some(p) = sh.settings_page.as_mut().filter(|p| settings_may_reload(p)) { p.load(); }
            cx.request_redraw_all();
        });
    }
}

struct UiHost {
    id: Arc<()>,
    cancel: Cancel,
    generation: u64,
    approval_scope: Cancel,
    login: String,
    events: Arc<std::sync::Mutex<Vec<AnswerEvent>>>,
    log_id: Arc<()>,
    chat_id: Arc<()>,
    undo_source: Option<Arc<AppMail>>,
}

impl UiHost {
    fn emit(&self, mut event: AnswerEvent) -> bool {
        if let AnswerEvent::Step { result, .. } = &mut event {
            if self.undo_source.is_some() && result.mail_change.as_ref().is_some_and(tools::mail::MailChange::can_undo) {
                // Acknowledged batches already have individual reversible log entries.
                if !result.is_error { return true; }
                result.mail_change = None;
            }
        }
        let events = self.events.clone();
        let mut pending = events.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(AnswerEvent::Text(previous)), AnswerEvent::Text(chunk)) = (pending.last_mut(), &event) {
            previous.push_str(chunk);
            return true;
        }
        pending.push(event);
        if pending.len() > 1 { return true; }
        drop(pending);
        let id = self.id.clone();
        let generation = self.generation;
        post::hop(move |shell, cx| {
            let batch = std::mem::take(&mut *events.lock().unwrap_or_else(|e| e.into_inner()));
            if !app::is_current(generation) || !shell.ai_matches(&id) { return; }
            let f = shell.frame(cx);
            if shell.ai_apply_event_batch(batch, &f) {
                cx.request_redraw_all();
            } else {
                shell.ai_redraw(cx);
            }
        })
    }

    fn on_window<T: Send + 'static>(&self, f: impl FnOnce(&mut Shell, &mut Cx<'_, Msg>) -> Result<T, String> + Send + 'static) -> Result<T, String> {
        let (tx, rx) = mpsc::channel();
        let id = self.id.clone();
        let cancel = self.cancel.clone();
        let generation = self.generation;
        if !post::hop(move |sh, cx| {
            let result = if cancel.is_cancelled() { Err(tools::STOPPED.into()) }
                else if !app::is_current(generation) || !sh.ai_matches(&id) { Err(tools::LOGGED_OUT.into()) }
                else { f(sh, cx) };
            let _ = tx.send(result);
        }) {
            return Err("The mdmail window was closed.".into());
        }
        self.wait(rx, &self.cancel)?
    }

    fn wait<T>(&self, rx: mpsc::Receiver<T>, signal: &Cancel) -> Result<T, String> {
        loop {
            if self.cancel.is_cancelled() || signal.is_cancelled() { return Err(tools::STOPPED.into()); }
            if !app::is_current(self.generation) { return Err(tools::LOGGED_OUT.into()); }
            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok(result) => return Ok(result),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("The mdmail window dismissed the request.".into()),
            }
        }
    }
}

fn approval_event(description: &str, opts: tools::Approve<'_>) -> (AnswerEvent, Option<mpsc::Receiver<bool>>) {
    let (tx, rx) = mpsc::channel();
    let event = AnswerEvent::Approval(Approval {
        description: description.into(), account: opts.account, details: opts.details,
        html_links: opts.html_links, html_link_count: opts.html_link_count, danger: opts.danger,
        confirm_label: opts.confirm_label.unwrap_or_else(|| "Do it".into()),
        reply: opts.always.then_some(tx),
    });
    (event, opts.always.then_some(rx))
}

fn post_chat_observations(chat: Arc<()>, generation: u64, sources: tools::MailSources) {
    post::hop(move |shell, _| {
        if app::is_current(generation) { shell.ai.accept_chat_observations(&chat, sources); }
    });
}

impl tools::Host for UiHost {
    fn refuse(&self, message: &str) { self.emit(AnswerEvent::Error(message.into())); }

    fn mail_prepared(&self, sources: tools::MailSources) {
        post_chat_observations(self.chat_id.clone(), self.generation, sources);
    }

    fn read_phishing(&self) -> bool {
        self.on_window(|shell, _| Ok(shell.ai.log.sources.blocked())).unwrap_or(true)
    }

    fn sender_forged(&self, address: &str) -> bool {
        // as the reader, which hides Trust sender for a sender its server's checks do not back
        let address = crate::trust::sender_key(address);
        self.on_window(move |shell, _| Ok(shell.rx.msg.as_ref().is_some_and(|m| {
            let from = m["from"][0]["email"].as_str().unwrap_or("");
            crate::trust::sender_key(from) == address && crate::trust::forged(&crate::reader::open_trust(m), from)
        }))).unwrap_or(true)
    }

    fn draft_origins(&self) -> Vec<MessageId> {
        self.on_window(|shell, _| Ok(shell.ai.log.sources.members.iter().cloned().collect())).unwrap_or_default()
    }

    fn mail_changed(&self, change: tools::mail::MailChange) {
        let Some(mail) = self.undo_source.clone() else { return; };
        let log_id = self.log_id.clone();
        let generation = self.generation;
        post::hop(move |sh, cx| {
            if app::is_current(generation) && sh.ai.record_transfer(&log_id, change, mail) {
                sh.ai_redraw(cx);
            }
        });
    }

    fn approve(&self, description: &str, opts: tools::Approve<'_>, signal: &Cancel) -> bool {
        if self.cancel.is_cancelled() || self.approval_scope.is_cancelled() || signal.is_cancelled() || !app::is_current(self.generation) {
            return false;
        }
        let report_after = opts.report_after;
        let (event, reply) = approval_event(description, opts);
        if let Some(rx) = reply {
            return self.emit(event) && self.wait(rx, signal).unwrap_or(false);
        }
        // Automatic actions also cross the window queue before authorization. A reader switch
        // already in that queue must be able to invalidate the action before it begins.
        let signal = signal.clone();
        self.on_window(move |sh, cx| {
            if !sh.ai.accepts_approval() || signal.is_cancelled() { return Err(tools::STOPPED.into()); }
            if !report_after { sh.ai.event(event); }
            sh.ai_redraw(cx);
            Ok(())
        }).is_ok()
    }

    fn navigate(&self, target: &NavigationTarget) -> Result<Navigation, String> {
        let target = target.clone();
        self.on_window(move |sh, cx| sh.ai_dispatch_navigation(cx, &target))
    }

    fn compose(&self, args: &Value) -> Result<(), String> {
        if args["_prepared"]["login"] != self.login {
            return Err("Switch to the sending account to open its composer.".into());
        }
        let args = args.clone();
        self.on_window(move |sh, cx| {
            if let Some(why) = sh.ai_compose_refusal() { return Err(why.into()); }
            sh.assistant_compose(cx, &args)?;
            sh.ai_hide(cx);
            Ok(())
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum PanelAction { Open, Focus, Close }

fn panel_shortcut(open: bool, focused: bool) -> PanelAction {
    match (open, focused) {
        (false, _) => PanelAction::Open,
        (true, false) => PanelAction::Focus,
        (true, true) => PanelAction::Close,
    }
}

impl Shell {
    /// Check on the window queue so reader changes queued ahead of us take effect first.
    fn ai_dispatch_navigation(&mut self, cx: &mut Cx<'_, Msg>, target: &NavigationTarget) -> Result<Navigation, String> {
        if !self.ai.begin_navigation(self.timers.deadline(Timer::Open).is_some()) { return Ok(Navigation::Deferred); }
        let result = self.ai_navigate(cx, target);
        if let (Ok(()), NavigationTarget::Message(message)) = (&result, target) {
            self.ai.log.sources.track(message.clone());
        }
        if let Some(run) = &mut self.ai.run { run.end_navigation(); }
        result.map(|()| Navigation::Opened)
    }

    fn ai_navigate(&mut self, cx: &mut Cx<'_, Msg>, target: &NavigationTarget) -> Result<(), String> {
        match target {
            NavigationTarget::Message(message) => {
                let row = ai_message_row(message, &self.ai_sources()).ok_or(tools::LOGGED_OUT)?;
                self.go_view(cx, RailItem::Mail);
                if self.view != RailItem::Mail || self.composer.is_some() {
                    return Err("Close or park the composer to show that message.".into());
                }
                if self.list_only() { self.show_full_reader(cx); }
                self.open_message_with_policy(cx, &row, false, crate::reader::ASSISTANT_AUTO_RECEIPT);
            }
            NavigationTarget::Folder { login, account, id } => {
                if !self.ai_sources().first().is_some_and(|(_, c)| Login::id_for(c) == *login && c.account == *account) {
                    return Err("Switch to the folder's account to show it.".into());
                }
                if !mail::mailboxes().iter().any(|m| m["id"] == *id) {
                    return Err("Refresh the folder list before showing that folder.".into());
                }
                self.go_view(cx, RailItem::Mail);
                if self.view != RailItem::Mail || self.composer.is_some() {
                    return Err("Close or park the composer to show that folder.".into());
                }
                self.open_folder(cx, id);
            }
            NavigationTarget::Contacts => {
                self.go_view(cx, RailItem::Contacts);
                if self.view != RailItem::Contacts { return Err("Could not switch to Contacts.".into()); }
                self.ai_hide(cx);
            }
        }
        Ok(())
    }

    pub(super) fn ai_matches(&self, id: &Arc<()>) -> bool {
        self.ai.run.as_ref().is_some_and(|r| Arc::ptr_eq(&r.id, id))
    }

    fn ai_drawer_action(&self, room: f32) -> PanelAction {
        if self.ai_fits_layout(room) { PanelAction::Close } else { PanelAction::Open }
    }

    pub(super) fn ai_toggle_drawer(&mut self, cx: &mut Cx<'_, Msg>) {
        let room = self.assistant_room(cx);
        if !self.ai_fits_layout(room) && self.ai.open && self.ai.log.pending.is_some() {
            self.ai_review_pending(cx);
            return;
        }
        let action = self.ai_drawer_action(room);
        self.ai_activate_panel(cx, action);
    }

    pub(super) fn ai_toggle(&mut self, cx: &mut Cx<'_, Msg>) {
        let f = self.frame(cx);
        if self.ai.open && self.ai.width_hidden && self.ai.log.pending.is_some() && f.assistant.w <= 0.0 {
            if !self.ai.compact_approval {
                self.ai_review_pending(cx);
            } else if self.ai_has_keyboard() {
                self.ai_compact_back(cx);
            } else {
                self.ai_focus_pane(cx);
            }
            return;
        }
        let action = panel_shortcut(self.ai_panel_visible(&f), self.ai_has_keyboard());
        self.ai_activate_panel(cx, action);
    }

    pub(super) fn ai_review_pending(&mut self, cx: &mut Cx<'_, Msg>) {
        if !self.ai.open || self.ai.log.pending.is_none() || self.switching || self.signing_out || self.modal_open() || self.cal_modal() {
            return;
        }
        if self.view != RailItem::Mail { self.go_view(cx, RailItem::Mail); }
        if self.view != RailItem::Mail || self.composer.is_some() { return; }
        let room = self.assistant_room(cx);
        if self.ai_fits_layout(room) {
            self.ai.view.reveal_pending = true;
            self.ai_focus_pane(cx);
        } else {
            self.ai.compact_approval = true;
            self.ai.compact_scroll = 0.0;
            self.ai.view.invalidate_geometry(&mut self.ai.log);
            self.ai.view.focus_after_draw = true;
        }
        cx.request_redraw_all();
    }

    pub(super) fn ai_compact_back(&mut self, cx: &mut Cx<'_, Msg>) {
        if !self.ai.compact_approval { return; }
        self.ai.compact_approval = false;
        self.ai.compact_scroll = 0.0;
        self.ai.compact_scroll_max = 0.0;
        self.ai.view.hide(&mut self.ai.log);
        self.ai_clear_focus(cx);
        cx.request_redraw_all();
    }

    pub(super) fn ai_compact_finish(&mut self, cx: &mut Cx<'_, Msg>) {
        if !self.ai.compact_approval { return; }
        if self.ai.log.pending.is_some() {
            self.ai.compact_scroll = 0.0;
            self.ai.compact_scroll_max = 0.0;
            self.ai.view.invalidate_geometry(&mut self.ai.log);
            self.ai.view.focus_after_draw = true;
        } else {
            self.ai.compact_approval = false;
            self.ai.compact_scroll = 0.0;
            self.ai.compact_scroll_max = 0.0;
            self.ai.view.hide(&mut self.ai.log);
            self.ai_clear_focus(cx);
        }
        cx.request_redraw_all();
    }

    fn ai_activate_panel(&mut self, cx: &mut Cx<'_, Msg>, action: PanelAction) {
        match action {
            PanelAction::Open => self.ai_open(cx),
            PanelAction::Focus => {
                self.ai_focus_pane(cx);
                self.ai.view.offer_close(self.ai.log.pending);
            }
            PanelAction::Close => self.ai_request_close(cx),
        }
        cx.request_redraw_all();
    }

    fn ai_request_close(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.ai.view.request_close(self.ai.log.pending) {
            self.ai_hide(cx);
        } else if !self.ai_has_keyboard() {
            self.ai_focus_pane(cx);
        }
        cx.request_redraw_all();
    }

    pub(super) fn ai_suspend(&mut self, cx: &mut Cx<'_, Msg>) {
        self.ai.suspend();
        self.ai_clear_focus(cx);
    }

    pub(super) fn ai_hide(&mut self, cx: &mut Cx<'_, Msg>) {
        self.ai.hide();
        self.ai_clear_focus(cx);
    }

    fn ai_clear_focus(&mut self, cx: &mut Cx<'_, Msg>) {
        self.ai_cancel_link_check();
        self.ai_close_settings_popover();
        let owned_ime = self.ai_release_focus();
        crate::ui::textin::cancel_area(cx, &mut self.ai.prompt);
        if owned_ime {
            self.ime = None;
            cx.set_ime_focus(None);
        }
    }

    pub(super) fn ai_release_focus(&mut self) -> bool {
        if !self.focus.is_focused(Fid::Assistant) { return false; }
        if self.reader_shown() { self.focus.focus(Fid::Reader); }
        else if self.list_shown() { self.focus.focus(Fid::List); }
        else { self.focus.blur(); }
        true
    }

    pub(super) fn ai_focus_pane(&mut self, cx: &mut Cx<'_, Msg>) {
        let f = self.frame(cx);
        if !self.ai_panel_visible(&f) {
            self.ai.view.focus_after_draw = true;
            return cx.request_redraw_all();
        }
        self.declare_focus(&f);
        self.focus.focus(Fid::Assistant);
        self.ai.view.focus = Some(if self.ai_compact_approval_active(&f) { Hit::CompactBack } else { Hit::Prompt });
        self.ai.view.reveal_pending = true;
        if !self.background {
            if let Some(id) = self.body.key_card.clone() {
                if let Some(w) = self.card_page_web(&id) { w.focus(false); }
            }
            if let Some(w) = &self.web { w.focus(false); }
        }
        self.rx.web_focus = false;
        cx.request_redraw_all();
    }

    pub(super) fn ai_leave_keyboard(&mut self, cx: &mut Cx<'_, Msg>) {
        self.ai_close_settings_popover();
        self.ai_cancel_press();
        self.ai.view.blur(&mut self.ai.log);
        crate::ui::textin::cancel_area(cx, &mut self.ai.prompt);
        self.ime = None;
        cx.set_ime_focus(None);
    }

    pub(super) fn ai_context_changed(&mut self, cx: &mut Cx<'_, Msg>) {
        self.ai.context_changed();
        self.ai_redraw(cx);
    }

    fn ai_open(&mut self, cx: &mut Cx<'_, Msg>) {
        if !matches!(self.session, Session::Live { .. } | Session::Demo { .. })
            || self.switching || self.signing_out || self.modal_open() || self.cal_modal() { return; }
        if self.ai_open_intent() {
            self.ai_reveal(cx);
            return;
        }
        let settings = if self.demo {
            config::Settings::from(config::Slots {
                openai_base_url: "http://127.0.0.1:1/v1".into(), openai_model: "Demo".into(),
                claude_local: true, ..Default::default()
            })
        } else { config::Settings::load() };
        if settings.hidden { return; }
        if self.view != RailItem::Mail { self.go_view(cx, RailItem::Mail); }
        if self.view != RailItem::Mail || self.composer.is_some() { return; }
        self.menu = None;
        self.ai.configure(settings);
        self.ai.open = true;
        self.ai.view.invalidate_geometry(&mut self.ai.log);
        self.ai_sync_width(cx);
        self.ai_reveal(cx);
    }

    fn ai_reveal(&mut self, cx: &mut Cx<'_, Msg>) {
        let f = self.frame(cx);
        if self.ai_surface(&f).is_none() {
            if self.ai.log.pending.is_none() {
                self.status = "Widen the window to show the assistant.".as_warning();
            } else {
                self.ai_review_pending(cx);
            }
            return cx.request_redraw_all();
        }
        if self.ai.run.is_some() { self.ai_wake(cx); }
        self.ai_focus_pane(cx);
    }

    pub(super) fn ai_enabled(&self) -> bool {
        self.demo || !crate::ai::Config::load_local().hidden
    }

    pub(super) fn read_assistant_configured(demo: bool) -> bool {
        !demo && !crate::automation::enabled() && config::assistant_configured()
    }

    pub(super) fn refresh_assistant_rail(&mut self, cx: &mut Cx<'_, Msg>) {
        self.assistant_configured = Self::read_assistant_configured(self.demo);
        // the panel kept under Settings follows what Settings just saved: hidden or without a
        // connection it closes, otherwise its provider reads the new settings
        if !self.demo && self.ai.open && self.ai_apply_refreshed_settings(config::Settings::load()) {
            self.ai_clear_focus(cx);
        }
    }

    fn ai_apply_refreshed_settings(&mut self, settings: config::Settings) -> bool {
        if settings.hidden || !self.assistant_configured {
            self.ai.reset();
            true
        } else {
            self.ai.configure(settings);
            false
        }
    }

    pub(super) fn assistant_rail_on(&self) -> bool {
        !self.signed_out() && if self.demo { self.ai_enabled() } else { self.assistant_configured }
    }

    pub(super) fn reader_drawer_on(&self) -> bool {
        self.assistant_rail_on() && self.reader_shown() && !self.conn_pane()
    }

    pub(super) fn reader_drawer_bar(&self, f: &Frame) -> Option<Rect> {
        self.reader_drawer_on().then(|| Rect::new(
            f.reader.x, f.reader.y, f.content.right() - f.reader.x, self.m.toolbar_h,
        ))
    }

    pub(super) fn ai_passage(&mut self, cx: &mut Cx<'_, Msg>, source: String, message: Option<Value>,
        text: &str, action: prompts::PassageAsk) {
        let Some(reader) = self.reader.guard.current().map(str::to_owned) else { return; };
        if !self.ai_input_visible(cx) { self.ai_open(cx); }
        if self.frame(cx).assistant.w <= 0.0 { return; }
        let subject = message.as_ref().and_then(|m| m["subject"].as_str()).unwrap_or("").to_owned();
        let identity = if source == reader { self.shown_assistant_identity() }
            else { row_identity(&source, &self.ai_sources()).map(|(id, _)| id) };
        self.ai.set_passage(Passage {
            reader_row: reader, source_row: source, subject, message: message.map(Arc::new),
            text: ai::redact::safe_prefix(&self.ai.log.safe_text(text), context::MAX_PASSAGE).to_owned(),
            identity,
        });
        self.ai_focus_pane(cx);
        if let Some(prompt) = prompts::passage_prompt(action, &self.ai.settings) {
            let label = if action == prompts::PassageAsk::Explain { "Explain this" } else { "Translate this" };
            self.ai_send_text(cx, label.into(), prompt);
        }
        cx.request_redraw_all();
    }

    pub(super) fn ai_available_view(&self) -> bool {
        self.view == RailItem::Mail && self.composer.is_none() && !self.signed_out()
    }

    /// Another page (Settings, Calendar, Contacts, Files, Admin) only takes the panel out of
    /// sight: its chat, draft and any running request stay, and Mail shows it again. The
    /// composer or signing out really closes it.
    pub(super) fn ai_page_keeps_panel(&self) -> bool {
        self.view != RailItem::Mail && self.composer.is_none() && !self.signed_out()
    }

    /// The draft opens the composer and takes the keyboard: only from Mail, never from behind
    /// another page the panel is kept under.
    pub(super) fn ai_compose_refusal(&self) -> Option<&'static str> {
        if self.signed_out() { Some("Sign in to open the draft.") }
        else if self.view != RailItem::Mail { Some("Return to Mail to open the draft.") }
        else if self.composer.is_some() { Some("Close the current draft before opening another draft.") }
        else { None }
    }

    pub(super) fn ai_open_intent(&self) -> bool {
        self.ai.open && self.ai_available_view()
    }

    pub(super) fn ai_fits_layout(&self, room: f32) -> bool {
        self.ai_open_intent() && !self.ai.width_hidden && room >= layout::ASSISTANT_MIN
    }

    pub(super) fn ai_compact_approval_open(&self) -> bool {
        self.ai_open_intent() && self.ai.width_hidden && self.ai.log.pending.is_some()
            && self.ai.compact_approval && !self.conn_pane()
    }

    pub(super) fn ai_compact_approval_active(&self, f: &Frame) -> bool {
        self.ai_compact_approval_open() && f.assistant.w <= 0.0 && f.reader.w > 0.0 && f.reader.h > 0.0
    }

    pub(super) fn ai_surface(&self, f: &Frame) -> Option<Rect> {
        if f.assistant.w > 0.0 && f.assistant.h > 0.0 {
            Some(f.assistant)
        } else if self.ai_compact_approval_active(f) {
            Some(f.reader)
        } else {
            None
        }
    }

    pub(super) fn ai_approval_on_screen(&self, f: &Frame) -> bool {
        self.ai.log.pending.is_some() && self.ai_surface(f).is_some()
    }

    pub(super) fn ai_approval_notice_open(&self) -> bool {
        self.ai_open_intent() && self.ai.width_hidden && self.ai.log.pending.is_some()
            && !self.ai.compact_approval && !self.conn_pane()
    }

    pub(super) fn approval_notice_h(&self) -> f32 {
        if self.ai_approval_notice_open() { (self.m.text * 2.4).ceil().max(34.0) } else { 0.0 }
    }

    pub(super) fn ai_rail_active(&self, f: &Frame) -> bool {
        self.ai_surface(f).is_some() || (!self.ai.width_hidden && self.ai_open_intent())
    }

    pub(super) fn ai_rail_dot(&self, f: &Frame) -> bool {
        self.ai.open && self.ai.log.pending.is_some() && !self.ai_approval_on_screen(f)
    }

    pub(super) fn ai_apply_event_batch(&mut self, batch: Vec<AnswerEvent>, f: &Frame) -> bool {
        let had_pending = self.ai.log.pending.is_some();
        let before = (
            self.ai_compact_approval_open(),
            self.ai_approval_notice_open(),
            self.ai_rail_dot(f),
            self.ai.log.pending,
        );
        for event in batch { self.ai.event(event); }
        if !had_pending && self.ai.log.pending.is_some() && self.ai.width_hidden && self.list_only() && !self.reading {
            self.ai.compact_approval = false;
        }
        let after = (
            self.ai_compact_approval_open(),
            self.ai_approval_notice_open(),
            self.ai_rail_dot(f),
            self.ai.log.pending,
        );
        before != after
    }

    pub(super) fn ai_panel_visible(&self, frame: &Frame) -> bool {
        self.ai_surface(frame).is_some() && self.ai.view.is_presented()
    }

    pub(super) fn ai_presented_in(&self, frame: &Frame) -> bool {
        self.ai_surface(frame).is_some_and(|surface| self.ai.view.presented_in(surface))
    }

    pub(super) fn ai_input_visible(&self, cx: &Cx<'_, Msg>) -> bool {
        !cx.hidden() && self.ai_presented_in(&self.frame(cx))
    }

    pub(super) fn ai_hide_unplaced(&mut self, cx: &mut Cx<'_, Msg>, frame: &Frame) {
        if self.ai_surface(frame).is_some() { return; }
        if self.ai.view.forget_unplaced_panel(Rect::default(), &mut self.ai.log) || self.focus.is_focused(Fid::Assistant) {
            self.ai_clear_focus(cx);
        }
    }

    pub(super) fn ai_sync_width(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.timers.is_armed(super::Timer::DpiLayout) { return; }
        if !self.ai.sync_width(self.assistant_room(cx)) { return; }
        if self.ai.width_hidden {
            if self.list_only() && !self.reading {
                self.ai.compact_approval = false;
            }
            self.ai_clear_focus(cx);
            if self.ai.compact_approval {
                self.ai.view.focus_after_draw = true;
            }
        } else if self.ai.run.is_some() {
            self.ai_wake(cx);
        }
        cx.request_redraw_all();
    }

    pub(super) fn draw_approval_notice(&mut self, p: &mut Painter, row: Rect) {
        let Some(index) = self.ai.log.pending else { return; };
        let Some(log::Entry { row: Row::Approval { card, .. }, .. }) = self.ai.log.rows.get(index) else { return; };
        let (pal, m) = (self.col.pal, self.m);
        let clip = p.clip(row);
        let fill = mdshared_ui::gfx::mix(pal.page, pal.accent, 0.09);
        let border = mdshared_ui::gfx::mix(pal.line, pal.accent, 0.30);
        p.fill(row, fill);
        p.fill(Rect::new(row.x, row.bottom() - 1.0, row.w, 1.0), border);
        let icon_x = row.x + 14.0 + 7.5;
        p.icon(icons::SPARKLE, 15.0, icon_x, row.cy(), pal.accent);
        let btn_label = "Review";
        let btn_h = (m.text_small * 1.9).ceil().clamp(24.0, (row.h - 6.0).max(20.0));
        let btn_w = (p.measure(Face::Semibold, m.text_small, btn_label) + 18.0).ceil().min((row.w - 32.0).max(40.0));
        let btn_rect = Rect::new(row.right() - 8.0 - btn_w, row.cy() - btn_h / 2.0, btn_w, btn_h);
        let part = list_head::HeadPart::ApprovalReview;
        let hot = self.hover == Some(Target::ListHead(part));
        let pressed = self.pressed == Some(Target::ListHead(part)) && hot;
        let btn_fill = if pressed { pal.on } else if hot { pal.hover } else { pal.popup };
        p.frame(btn_rect, m.radius.min(6.0), btn_fill, pal.line);
        p.text_center(Face::Semibold, m.text_small, btn_rect, btn_label, pal.text);
        self.head_geo.push((part, btn_rect));
        let title_x = row.x + 14.0 + 15.0 + 8.0;
        let max_text_right = btn_rect.x - 8.0;
        if max_text_right > title_x + 20.0 {
            let title = "Approval waiting";
            let title_w = p.measure(Face::Semibold, m.text_small, title);
            let avail = max_text_right - title_x;
            p.text(Face::Semibold, m.text_small, title_x, row.cy(), title, pal.text, avail);
            let what_x = title_x + title_w + 8.0;
            let what_w = max_text_right - what_x;
            if what_w >= 48.0 {
                let what = context::one_line(&card.description);
                p.text(Face::Ui, m.text_small, what_x, row.cy(), &what, pal.muted, what_w);
            }
        }
        p.restore(clip);
    }

    pub(super) fn draw_hidden_approval(&mut self, p: &mut Painter, frame: &Frame) {
        self.ov.approval_notice = None;
        if !self.ai_open_intent() || self.ai.log.pending.is_none() || self.ai_surface(frame).is_some()
            || self.list_shown() { return; }
        let room = frame.content;
        let w = (room.w - 24.0).min(340.0);
        if w <= 24.0 { return; }
        let pal = &self.col.pal;
        let (text, small) = (self.m.text, self.m.text_small);
        let title = "Approval waiting";
        let help = "Press the assistant button to review the request.";
        let title_h = p.paragraph_height(Face::Semibold, text, w - 24.0, title);
        let help_h = p.paragraph_height(Face::Ui, small, w - 24.0, help);
        let height = title_h + help_h + 26.0;
        let notice = Rect::new(room.right() - w - 12.0, (room.bottom() - height - 12.0).max(room.y), w, height);
        self.ov.approval_notice = Some(notice);
        p.frame(notice, self.m.radius, pal.popup, pal.popup_line);
        p.paragraph(Face::Semibold, text, notice.x + 12.0, notice.y + 10.0, w - 24.0, title, pal.text);
        p.paragraph(Face::Ui, small, notice.x + 12.0, notice.y + 14.0 + title_h, w - 24.0, help, pal.muted);
    }

    pub(super) fn hidden_approval_hit(&self, x: f32, y: f32) -> bool {
        self.ov.approval_notice.is_some_and(|r| r.contains(x, y)) && self.ai_open_intent() && self.ai.log.pending.is_some()
    }

    pub(super) fn ai_preview_changed(&mut self, next_row: Option<&str>) {
        self.ai.preview_changed(self.reader.guard.current(), next_row);
    }

    pub(super) fn ai_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        if !self.demo || !crate::automation::enabled() { return "error demo only".into(); }
        let (verb, text) = rest.split_once(' ').unwrap_or((rest, ""));
        match verb {
            "open" => { if !self.ai_input_visible(cx) { self.ai_open(cx); } else { self.ai_focus_pane(cx); } }
            "send" => {
                if !self.ai_input_visible(cx) { self.ai_open(cx); }
                self.ai.prompt.set_text(text);
                self.ai_send(cx);
            }
            "text-fixture" | "text-chunk" | "text-finish" | "text-approval" | "text-probe" | "text-state" | "text-review"
                if self.background => return self.ai_text_fixture(cx, verb, text),
            "state" => return json!({
                "open": self.ai_panel_visible(&self.frame(cx)), "requested": self.ai.open, "focused": self.ai_has_keyboard(), "busy": self.ai.run.is_some(),
                "drawer": self.reader_drawer_on(), "controls_active": self.ai_open_intent(),
                "approval": self.ai.log.pending.is_some(), "rows": self.ai.log.rows.len(),
                "compact_approval": self.ai_compact_approval_open(),
                "approval_notice": self.ai_approval_notice_open(),
                "details_scrolled": self.ai.view.details_scrolled(),
                "html_links_open": self.ai.log.rows.iter().any(|entry| matches!(&entry.row, Row::Approval { links_open: true, .. })),
                "undo_available": self.ai.log.rows.iter().filter_map(|entry| entry.row.transfer())
                    .any(|(change, status)| change.can_undo() && status.available()),
                "undone": self.ai.log.rows.iter().filter_map(|entry| entry.row.transfer())
                    .any(|(_, status)| *status == UndoStatus::Undone),
                "close_confirmation": self.ai.log.pending.is_some() && self.ai.view.close_confirmation == self.ai.log.pending,
                "dock_focused": self.ai_has_keyboard() && self.ai.view.focus == Some(Hit::Transcript),
                "navigation_links": self.ai.log.rows.iter().filter(|entry| matches!(&entry.row,
                    Row::Step { result, .. } if result.navigation.is_some())).count(),
                "width": self.frame(cx).assistant.w,
                "input_lines": self.ai.prompt.text().split('\n').count(),
                "menu": self.ai.view.menu.is_some(),
                "settings_popover": self.ai_settings_popover_open(),
                "provider": self.ai.provider().map(|provider| provider.id),
                "effort": self.ai.settings.effort,
                "settings_focus": format!("{:?}", self.focus.focused()),
            }).to_string(),
            _ => return "usage: assistant open|send TEXT|state".into(),
        }
        "ok".into()
    }

    fn shown_assistant_identity(&self) -> Option<MessageId> {
        let (row, client) = crate::reader::open_client();
        let client = client?;
        if self.rx.shown_row.as_deref() != Some(row.as_str()) { return None; }
        Some(MessageId {
            login: Login::id_for(&client), account: client.account.clone(), id: crate::unified::real_id(&row).into(),
        })
    }

    fn ai_sources(&self) -> Sources {
        let Session::Live { client } = &self.session else { return vec![]; };
        let mut sources = crate::unified::connected_clients();
        sources.retain(|(key, _)| key != client.login_key());
        sources.insert(0, (client.login_key().to_owned(), client.clone()));
        sources
    }

    fn ai_link_identity(&self, row: &str, sources: &Sources) -> Option<MessageId> {
        if let Session::Demo { account } = self.session {
            return Some(match crate::unified::parse_row(row) {
                Some((login, shared, id)) => MessageId { login: login.into(), account: shared.unwrap_or("").into(), id: id.into() },
                None => MessageId { login: "demo".into(), account: account.to_string(), id: row.into() },
            });
        }
        row_identity(row, sources).map(|(identity, _)| identity)
    }

    fn ai_message_policy(&self, row: &str) -> Option<bool> {
        let on_reader = self.rx.shown_row.as_deref() == Some(row) && self.reader.guard.current() == Some(row);
        let reader = on_reader.then(|| self.rx.msg.as_deref()).flatten().and_then(message_links_off);
        let card = self.reader.cards.get(row).and_then(|card| card.msg.as_deref()).and_then(message_links_off);
        let list = mail::email(row).as_ref().and_then(message_links_off);
        [reader, card, list].into_iter().flatten().reduce(|a, b| a || b)
    }

    pub(super) fn ai_note_thread_policy(&mut self, open: &str, messages: &[Value]) {
        let Some(mut identity) = self.ai_link_identity(open, &self.ai_sources()) else { return; };
        for message in messages {
            if let Some(id) = message["id"].as_str() {
                identity.id = crate::unified::real_id(id).into();
                self.ai.log.sources.observe(identity.clone(), message_links_off(message));
            }
        }
    }

    pub(super) fn ai_note_link_policy(&mut self, row: &str, verdict: Option<bool>) {
        let Some(identity) = self.ai_link_identity(row, &self.ai_sources()) else { return; };
        self.ai.log.sources.observe(identity, verdict);
    }

    pub(super) fn ai_link_refetch_origin(&self, row: &str) -> Option<(Arc<()>, MessageId)> {
        Some((self.ai.log.chat_id.clone(), self.ai_link_identity(row, &self.ai_sources())?))
    }

    pub(super) fn ai_note_link_refetch(&mut self, origin: Option<(Arc<()>, MessageId)>, message: &Value) {
        if let Some((_, id)) = origin.filter(|(chat, _)| Arc::ptr_eq(chat, &self.ai.log.chat_id)) {
            self.ai.log.sources.observe(id, message_links_off(message));
        }
    }

    pub(super) fn ai_reader_observer(&self) -> impl Fn(tools::MailSources) + Send + Sync + 'static {
        let chat = self.ai.log.chat_id.clone();
        let generation = app::session_gen();
        move |sources| {
            let flags: Vec<_> = sources.messages.into_iter().filter(|(_, verdict)| *verdict == Some(true)).collect();
            if flags.is_empty() { return; }
            let chat = chat.clone();
            post::hop(move |shell, _| {
                if app::is_current(generation) && Arc::ptr_eq(&shell.ai.log.chat_id, &chat) {
                    for (identity, verdict) in flags { shell.ai.log.sources.observe(identity, verdict); }
                }
            });
        }
    }

    pub(super) fn ai_current_origins(&self) -> Vec<MessageId> {
        self.ai.log.sources.members.iter().cloned().collect()
    }

    pub(super) fn ai_copy_observer(&self) -> impl Fn(&jmap::Client, &crate::copymsg::Place, &str, &Value) + Send + Sync + 'static {
        let chat = self.ai.log.chat_id.clone();
        let generation = app::session_gen();
        move |client, place, id, message| {
            let verdict = message_links_off(message);
            if verdict == Some(false) { return; }
            let chat = chat.clone();
            let id = MessageId { login: Login::id_for(client), account: place.account.clone(), id: id.into() };
            post::hop(move |shell, _| {
                if app::is_current(generation) && Arc::ptr_eq(&shell.ai.log.chat_id, &chat) {
                    shell.ai.log.sources.observe(id, verdict);
                }
            });
        }
    }

    pub(super) fn ai_note_list_policy(&mut self) {
        if self.ai.run.is_none() && self.ai.conversation.is_none() && self.ai.log.sources.members.is_empty()
            && !self.ai.log.rows.iter().any(|entry| matches!(entry.row, Row::User { .. })) { return; }
        let sources = self.ai_sources();
        let mut observations = Vec::new();
        mail::visit_list_messages(|row, message| {
            let verdict = message_links_off(message);
            if verdict != Some(false) {
                if let Some(identity) = self.ai_link_identity(row, &sources) {
                    observations.push((identity, verdict));
                }
            }
        });
        for (identity, verdict) in observations { self.ai.log.sources.observe(identity, verdict); }
    }

    fn ai_record_turn_source(&mut self, sources: &Sources) {
        let shown = self.reader.guard.current();
        let passage = self.ai.passage(shown);
        let Some(row) = passage.map(|p| p.source_row.as_str()).or(shown) else { return; };
        let current = self.ai_link_identity(row, sources);
        let Some(identity) = passage.and_then(|p| p.identity.clone()).or_else(|| current.clone()) else {
            if let Some(text) = passage.map(|p| p.text.as_str()) {
                self.ai.log.sources.urls.extend(tools::mail_observer::urls(text));
            }
            return;
        };
        let saved = passage.and_then(|p| p.message.as_deref().and_then(message_links_off));
        let latest = (current.as_ref() == Some(&identity)).then(|| self.ai_message_policy(row)).flatten();
        self.ai.log.sources.record(identity, combine_policy(latest, saved));
    }

    fn ai_send(&mut self, cx: &mut Cx<'_, Msg>) {
        let text = self.ai.prompt.text().trim().to_owned();
        if text.is_empty() { return; }
        if !self.demo { self.ai.configure(config::Settings::load()); }
        let expanded = text.strip_prefix('/').and_then(|name| {
            config::saved_prompts(&self.ai.settings).into_iter().find(|(label, _)| label.eq_ignore_ascii_case(name.trim())).map(|(_, prompt)| prompt)
        }).unwrap_or_else(|| text.clone());
        self.ai_send_text(cx, text, expanded);
    }

    fn ai_send_text(&mut self, cx: &mut Cx<'_, Msg>, label: String, text: String) {
        if self.ai.run.is_some() || self.switching || self.signing_out { return; }
        if !self.demo { self.ai.configure(config::Settings::load()); }
        let Some(provider) = self.ai.provider() else {
            self.ai.event(AnswerEvent::Error("No assistant connection is set up. Add one in Settings.".into()));
            return self.ai_redraw(cx);
        };
        let settings = self.ai.settings.clone();
        let sources = self.ai_sources();
        if !self.demo && sources.is_empty() { return; }
        self.ai_record_turn_source(&sources);
        let shown = self.reader.guard.current().map(str::to_owned);
        let passage = self.ai.passage(shown.as_deref());
        let visible = passage.map(|p| p.source_row.clone()).or(shown);
        let subject = passage.map(|p| p.subject.clone())
            .or_else(|| self.reader.head.as_ref().map(|h| h.subject.clone())).unwrap_or_default();
        let selection = passage.map(|p| p.text.clone()).unwrap_or_default();
        let passage_subject = passage.map(|p| p.subject.clone());
        let (loaded_id, original) = if let Some(passage) = passage {
            (passage.identity.clone(), passage.message.as_deref())
        } else {
            (self.shown_assistant_identity(), self.rx.msg.as_deref())
        };
        let opened = visible.as_deref().and_then(|row| row_identity(row, &sources));
        if visible.is_some() {
            self.ai.reply = opened.as_ref().and_then(|(id, client)| {
                reader_draft_target(id, loaded_id.as_ref()?, original?, client)
            });
        }
        let opened = opened.map(|(id, _)| id);
        let conversation = self.ai.conversation.take();
        let mut run = Run::new(visible.map(|row| (row, opened.clone())), passage_subject);
        let (id, cancel, approval_scope) = (run.id.clone(), run.cancel.clone(), run.approval_scope.clone());
        let generation = app::session_gen();
        let mail = (!self.demo).then(|| Arc::new(AppMail::new(generation, sources)));
        run.mail = mail.clone();
        self.ai.run = Some(run);
        self.ai.prompt.set_text("");
        self.ai.prompt.close_menu();
        self.ai.selection = None;
        self.ai.log.push(Row::User { text: label, passage: selection.clone() });
        self.ai.view.focus = Some(Hit::Prompt);
        self.ai_wake(cx);
        let demo = self.demo;
        let log_id = self.ai.log.id.clone();
        let chat_id = self.ai.log.chat_id.clone();
        std::thread::spawn(move || {
            if demo {
                let host = Arc::new(UiHost { id: id.clone(), cancel: cancel.clone(), generation, approval_scope, login: String::new(), events: Default::default(), log_id, chat_id, undo_source: None });
                demo_answer(host, &text, &cancel);
                ai_finished(id, generation, None);
                return;
            }
            if cancel.is_cancelled() || !app::is_current(generation) {
                ai_finished(id, generation, conversation);
                return;
            }
            let mail = mail.expect("Live assistant mail");
            let identity = &mail.list[0].1.username;
            let mut convo = conversation.unwrap_or_else(|| Conversation::new(identity));
            let host = Arc::new(UiHost { id: id.clone(), cancel: cancel.clone(), generation, approval_scope,
                login: mail.list[0].2.id.clone(), events: Default::default(), log_id, chat_id, undo_source: Some(mail.clone()) });
            let ctx = tools::Ctx::new(&settings, host.clone(), mail, cancel);
            let open = opened.as_ref().map(|message| context::OpenMessage { message: message.message(), subject: &subject });
            let _ = convo.send(&provider, &ctx, &text, open, &selection, |event| { host.emit(event); });
            ctx.invalidate();
            ai_finished(id, generation, Some(convo));
        });
        cx.request_redraw_all();
    }
}

fn ai_finished(id: Arc<()>, generation: u64, conversation: Option<Conversation>) {
    post::hop(move |sh, cx| {
        if !app::is_current(generation) || !sh.ai_matches(&id) { return; }
        sh.ai.stop();
        sh.ai.run = None;
        sh.ai.conversation = conversation;
        if !sh.demo && crate::settings::bool_pref(crate::device_sync::ENABLED, false) {
            if let Some(client) = crate::livesync::current() {
                let id = sh.ai.archive_id.get_or_insert_with(crate::login_store::new_id).clone();
                let messages = sh.ai.log.rows.iter().filter_map(|entry| match &entry.row {
                    Row::User { text, .. } => Some(json!({"role": "user", "text": sh.ai.log.safe_text(text)})),
                    Row::Answer { text, .. } if !text.is_empty() => Some(json!({"role": "assistant", "text": sh.ai.log.safe_text(text)})),
                    _ => None,
                }).collect();
                if let Err(error) = crate::assistant::chat_archive::save(client.login_key(), &id, messages, || app::is_current(generation)) {
                    sh.status = format!("Could not save this chat to history: {error}").as_error();
                }
            }
        }
        if matches!(sh.ai.view.focus, Some(Hit::Stop | Hit::Approve(_) | Hit::Skip(_))) {
            sh.ai.view.focus = Some(Hit::Prompt);
        }
        sh.folders_changed(cx); // a tool may have added a local tag
        cx.request_redraw_all();
    });
}

/// Mockshot samples use the same card callback and approval gate as a provider's tool call.
/// All state lives in the demo profile and no provider is contacted.
fn demo_answer(host: Arc<UiHost>, text: &str, cancel: &Cancel) {
    let prompt = text.to_ascii_lowercase();
    if prompt == "review link." {
        host.emit(AnswerEvent::Text("[Review fixture](https://example.test/policy)".into()));
    } else if prompt == "review key." {
        host.emit(AnswerEvent::Text("[**preview-key**-alpha-2026](https://example.test/hidden)\n\n[Other link](https://example.test/safe)".into()));
    } else if prompt == "review lists." {
        host.emit(AnswerEvent::Text("- [Read](https://a.test)\n+ [Pay](https://b.test)".into()));
    } else if prompt == "send the message with a key." {
        host.refuse(tools::OUTGOING_KEY);
    } else if prompt == "send the message with an unreadable attachment." {
        host.refuse(tools::UNREADABLE_ATTACHMENT);
    } else if prompt.contains("send an email") {
        host.emit(AnswerEvent::Text("I prepared the review update. Please check the recipients and text below.".into()));
        if host.approve("Send the review update", tools::Approve {
            name: "send_message",
            account: Some("robin@example.com".into()),
            report_after: false,
            html_links: Some("Project agenda\nhttps://example.test/review-agenda\n\nJoin the review\nhttps://meet.example.test/project".into()),
            html_link_count: Some(2),
            details: Some("To: review@example.test
Subject: Project review
Reply-To: replies@example.test

The project review is on Thursday.".into()),
            confirm_label: Some("Send email".into()), always: true, danger: false,
        }, cancel) {
            host.emit(AnswerEvent::Text("The demo recorded your approval.".into()));
        }
    } else if matches!(prompt.as_str(), "copy the reviewed messages." | "delete the reviewed messages." | "delete the reviewed folder." | "create a masked address.") {
        let (description, name, details, confirm_label) = match prompt.as_str() {
            "copy the reviewed messages." => (
                "Copy 14 messages to Shared Projects/Archive", "copy_messages",
                Some("Destination login: robin@example.test (fixture)\nDestination account: Shared Projects (team)\nDestination folder: /Archive (archive)\n\n"
                    .to_owned() + &(1..=14).map(|n| format!("review{n}  Full subject {n}")).collect::<Vec<_>>().join("\n")
                    + "\n\nUndo moves the copy to Trash in the destination account."),
                "Copy messages",
            ),
            "delete the reviewed messages." => (
                "Permanently delete 14 messages. This cannot be undone.", "delete_messages",
                Some("Robin · Account Personal · Login fixture\n".to_owned()
                    + &(1..=14).map(|n| format!("review{n}  Full subject {n}")).collect::<Vec<_>>().join("\n")),
                "Delete permanently",
            ),
            "delete the reviewed folder." => (
                "Remove 2 reviewed messages from Projects. Move only messages with no other folders to Trash, then delete the folder if empty. New mail will keep the folder from being deleted.",
                "delete_folder", Some("Reviewed folders\n/Projects\n/Projects/Q3 report\n\nUndo restores the original folder memberships and recreates deleted folders as needed.\n\nReviewed messages\nreview1  Q3 report\nreview2  Project update".into()), "Delete folder",
            ),
            _ => ("Create an enabled masked address on Robin", "create_masked_address",
                Some("Website: shop.example\nDescription: Shopping updates".into()), "Create address"),
        };
        if host.approve(description, tools::Approve {
            name, account: None, details, html_links: None, html_link_count: None, report_after: false, confirm_label: Some(confirm_label.into()), always: true, danger: true,
        }, cancel) {
            host.emit(AnswerEvent::Text("The demo recorded your approval.".into()));
        }
    } else if matches!(prompt.as_str(), "move messages to projects." | "show the unconfirmed trash move.") {
        let (name, change) = if prompt == "move messages to projects." {
            ("move_messages", tools::mail::MailChange::demo())
        } else { ("delete_folder", tools::mail::MailChange::demo_uncertain_trash()) };
        let call = ai::ToolCall { id: "demo".into(), name: name.into(), args: json!({}), invalid: false };
        let mut result = tools::Outcome::ok(change.summary.clone());
        result.mail_change = Some(change);
        host.emit(AnswerEvent::Step { call, result });
    } else if prompt == "open the address book." {
        // Give the background probe a chance to navigate before the fake tool returns.
        std::thread::sleep(Duration::from_millis(750));
        let ctx = tools::Ctx::new(&config::Settings::default(), host.clone(), Arc::new(tools::mail::MailStore::new(vec![], vec![])), cancel.clone());
        let call = ai::ToolCall { id: "demo".into(), name: "open_address_book".into(), args: json!({}), invalid: false };
        let result = tools::run_tool(&call, &ctx).unwrap_or_else(tools::Outcome::error);
        host.emit(AnswerEvent::Step { call, result });
    } else if prompt.contains("tag") {
        let settings = config::Settings { actions: config::Actions::Ask, ..Default::default() };
        let ctx = tools::Ctx::new(&settings, host.clone(), Arc::new(tools::mail::MailStore::new(vec![], vec![])), cancel.clone());
        let call = ai::ToolCall { id: "demo".into(), name: "create_tag".into(),
            args: json!({"name": "Project review", "color": "blue"}), invalid: false };
        let result = tools::run_tool(&call, &ctx).unwrap_or_else(tools::Outcome::error);
        host.emit(AnswerEvent::Step { call, result });
    } else if prompt.contains("draft") {
        host.emit(AnswerEvent::Text("Here is a draft you can review.\n\n```email\nThanks for the update. I’ll review the notes before Thursday.\n```".into()));
    } else {
        host.emit(AnswerEvent::TurnStart);
        host.emit(AnswerEvent::Text("The project review is on **Thursday**. ".into()));
        host.emit(AnswerEvent::Text("Please send any notes before the meeting.

| Next step | When |
| --- | --- |
| Share notes | Before Thursday |".into()));
    }
    if cancel.is_cancelled() { host.emit(AnswerEvent::Error("Stopped.".into())); }
    host.emit(AnswerEvent::Done);
}
