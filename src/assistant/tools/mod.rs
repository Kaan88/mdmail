//! The tool registry and the runner (docs/AI-ASSISTANT-SPEC.md 5.1, 5.2, 5.3): what the model may
//! call, what each call risks, the card the user sees before a change, the time limits and the
//! result cap. The tools themselves are in [`mail`].
//!
//! A tool is a table row: a name and description for the model, a JSON Schema, a risk, an optional
//! `describe`/`details`/`confirmLabel` for the approval card, and a `run`. Blocking work runs off
//! the assistant's worker, so Stop and the deadline need not wait for an I/O call to return.
use crate::assistant::config::{Actions, Settings};
use crate::assistant::history::{ToolCall, ToolDef};
use crate::assistant::sse::Cancel;
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub(crate) mod mail_observer;
pub mod mail;
mod folders;
mod contacts;
mod calendar;
mod jmap;
mod records;
mod extras;
mod writing;
mod attachment;
mod files;
mod organise;
pub(crate) use writing::{OUTGOING_KEY, UNREADABLE_ATTACHMENT};

#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod m7_tests;
#[cfg(test)]
mod m8_tests;
#[cfg(test)]
mod m9_tests;
#[cfg(test)]
mod m10_tests;

/// `Stopped by the user.`: what a call left after Stop got back (2.0).
pub const STOPPED: &str = "Stopped by the user.";

/// What a call left when it ended (Stop, sign-out, a dead worker) after one of its changes had
/// already been started (a server request, or the settings file for a tag): the change may or may
/// not have been made, so it is neither "stopped" nor done.
pub const OUTCOME_UNKNOWN: &str = "This stopped after a change had already been started, so whether it was made is unknown. Tell the user briefly to check, and don't repeat it.";

/// The answer once the login a call uses is signed out, or the context was invalidated.
pub const LOGGED_OUT: &str = "That account is not logged in any more.";

/// The most tool workers that may be alive at once in the process. A worker whose transport call
/// cannot be interrupted keeps running after Stop or its deadline; this bounds how many of those
/// can pile up. A call that finds no free slot waits (Stop and its deadline still end the wait).
pub const MAX_WORKERS: usize = 8;

/// How often a wait looks at Stop and the deadline.
const POLL: Duration = Duration::from_millis(20);

/// `The tool input was not valid JSON. Try again.`
pub const INVALID_JSON: &str = "The tool input was not valid JSON. Try again.";

/// `MAX_RESULT`: a result is cut to this many characters.
pub const MAX_RESULT: usize = 60000;

/// `MAX_IDS`: the most messages one call may name.
pub const MAX_IDS: usize = 100;

/// The limit when neither the tool nor its risk gives one.
pub const DEFAULT_LIMIT_MS: u64 = 60000;

/// Risk levels for the assistant tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Risk {
    /// looks something up (needs "look things up" on)
    Read,
    /// only changes what the user is shown
    Ui,
    /// changes data
    Change,
    /// sends mail or destroys data: always asked
    Confirm,
}

impl Risk {
    pub fn id(self) -> &'static str {
        match self {
            Risk::Read => "read",
            Risk::Ui => "ui",
            Risk::Change => "change",
            Risk::Confirm => "confirm",
        }
    }

    /// `LIMIT_MS`: how long a call of this risk may take.
    pub fn limit_ms(self) -> u64 {
        match self {
            Risk::Read => 90000,
            Risk::Ui => 20000,
            Risk::Change => 20000,
            Risk::Confirm => 30000,
        }
    }

    /// Whether the call reads data or navigates in the window.
    pub fn is_lookup(self) -> bool {
        matches!(self, Risk::Read | Risk::Ui)
    }

    /// Whether the call changes something (and so needs the action setting).
    pub fn is_action(self) -> bool {
        matches!(self, Risk::Change | Risk::Confirm)
    }
}

/// `ctx.settings`, `ctx.approve`, `ctx.mail`: everything a tool call may use.
#[derive(Clone)]
pub struct Ctx {
    /// the conversation's frozen settings
    pub settings: Arc<Settings>,
    pub host: Arc<dyn Host>,
    pub mail: Arc<dyn mail::Mail>,
    pub signal: Cancel,
    /// the 60 s folder list cache shared by the calls of one conversation
    pub folders: Arc<mail::FolderCache>,
    deadline: Option<Instant>,
    /// false once [`Ctx::invalidate`] was called (sign-out, account change); shared by clones
    valid: Arc<AtomicBool>,
    /// this worker's dispatch record, shared with the runner that waits for it
    run: Arc<RunState>,
    workers: Arc<Workers>,
    mail_reads: Arc<Mutex<MailSources>>,
    mail_blobs: Arc<Mutex<mail_observer::Blobs>>,
    #[cfg(test)]
    pub(super) tasks_override: Option<bool>,
}

/// What the runner and its worker agree on: once the runner has given up (`.0`, closed), the
/// worker starts no request; a change it had already handed to the transport is remembered
/// (`.1`, wrote), so the runner can tell "not done" from "outcome unknown". Both under one lock,
/// so the two never disagree about a request that raced Stop.
#[derive(Default)]
struct RunState(Mutex<(bool, bool)>);

impl RunState {
    /// The runner gives up; returns whether a change had already been sent.
    fn close(&self) -> bool {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        g.0 = true;
        g.1
    }

    fn wrote(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).1
    }
}

/// The process-wide bound on live tool workers ([`MAX_WORKERS`]).
pub(crate) struct Workers {
    live: Mutex<usize>,
    freed: Condvar,
    max: usize,
}

impl Workers {
    pub(crate) fn new(max: usize) -> Arc<Workers> {
        Arc::new(Workers { live: Mutex::new(0), freed: Condvar::new(), max: max.max(1) })
    }

    fn global() -> Arc<Workers> {
        static W: std::sync::OnceLock<Arc<Workers>> = std::sync::OnceLock::new();
        W.get_or_init(|| Workers::new(MAX_WORKERS)).clone()
    }

    /// How many workers are alive now.
    #[cfg(test)]
    pub(crate) fn live(&self) -> usize {
        *self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A slot, or `None` once `give_up` says so (looked at every [`POLL`]).
    fn enter(self: &Arc<Self>, give_up: impl Fn() -> bool) -> Option<Slot> {
        let mut n = self.live.lock().unwrap_or_else(|e| e.into_inner());
        while *n >= self.max {
            if give_up() {
                return None;
            }
            n = self.freed.wait_timeout(n, POLL).unwrap_or_else(|e| e.into_inner()).0;
        }
        *n += 1;
        Some(Slot(self.clone()))
    }
}

/// A live worker's slot, freed when the worker thread ends.
struct Slot(Arc<Workers>);

impl Drop for Slot {
    fn drop(&mut self) {
        *self.0.live.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        self.0.freed.notify_one();
    }
}

impl Ctx {
    pub fn new(settings: &Settings, host: Arc<dyn Host>, mail: Arc<dyn mail::Mail>, signal: Cancel) -> Self {
        Self {
            settings: Arc::new(settings.clone()),
            host,
            mail,
            signal,
            folders: Arc::new(mail::FolderCache::new()),
            deadline: None,
            valid: Arc::new(AtomicBool::new(true)),
            run: Arc::new(RunState::default()),
            workers: Workers::global(),
            mail_reads: Default::default(),
            mail_blobs: Default::default(),
            #[cfg(test)]
            tasks_override: None,
        }
    }

    fn tasks_enabled(&self) -> bool {
        #[cfg(test)]
        if let Some(enabled) = self.tasks_override { return enabled; }
        calendar_tasks_enabled()
    }

    fn record_mail_read(&self, sources: MailSources) {
        if sources.urls.is_empty() && sources.messages.is_empty() && sources.ids.is_empty() && sources.absent.is_empty() && sources.threads.is_empty() { return; }
        self.host.mail_prepared(sources.clone());
        self.mail_reads.lock().unwrap_or_else(|e| e.into_inner()).merge(sources);
    }

    fn take_mail_reads(&self) -> MailSources {
        std::mem::take(&mut *self.mail_reads.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Tests: bound the workers of this context (and its clones) by their own limit.
    #[cfg(test)]
    pub(crate) fn with_workers(mut self, workers: Arc<Workers>) -> Self {
        self.workers = workers;
        self
    }

    /// The host calls this on sign-out or when the accounts change: every call of this context
    /// and of its running workers then starts no further request and answers [`LOGGED_OUT`].
    pub fn invalidate(&self) {
        self.valid.store(false, Ordering::SeqCst);
    }

    pub fn is_valid(&self) -> bool {
        self.valid.load(Ordering::SeqCst)
    }

    /// Check before each dispatch, not just before the tool starts. A blocking request already
    /// dispatched may still finish; no further request should start after Stop or the deadline.
    pub(crate) fn checkpoint(&self) -> Result<(), String> {
        self.begin(false)
    }

    /// The last check before a request is handed to the transport. With `write` the request
    /// changes something: once this returns `Ok`, a Stop or timeout of this call is reported as
    /// [`OUTCOME_UNKNOWN`] (or 5.2's timeout text), never as "nothing happened".
    pub(crate) fn begin(&self, write: bool) -> Result<(), String> {
        let mut g = self.run.0.lock().unwrap_or_else(|e| e.into_inner());
        if g.0 || self.signal.is_cancelled() || self.deadline.is_some_and(|d| Instant::now() >= d) {
            return Err(STOPPED.into());
        }
        if !self.is_valid() {
            return Err(LOGGED_OUT.into());
        }
        if write {
            g.1 = true;
        }
        Ok(())
    }
}

/// What the panel is asked to do for a tool (5.2, 2.7): the approval card, and the four things the
/// UI tools do (M7 and M10 use the rest).
#[allow(unused_variables)]
pub trait Host: Send + Sync + 'static {
    /// `approve(description, opts)`: true = do it. With `always: false` the panel shows a `Did:`
    /// card and answers true at once. On Stop the host must dismiss the card and release its wait.
    fn approve(&self, description: &str, opts: Approve<'_>, signal: &Cancel) -> bool;
    /// A rejected action gets a transcript card with no approval controls.
    fn refuse(&self, message: &str) {}
    /// Publish a mail observation as soon as the read lands, before later work or approval.
    fn mail_prepared(&self, sources: MailSources) {}
    fn draft_origins(&self) -> Vec<mail::MessageId> { Vec::new() }
    /// Whether this chat has read a message marked as phishing (a card warns then).
    fn read_phishing(&self) -> bool { false }
    /// Whether the open message is from `address` and its sender looks forged (the reader then
    /// offers no Trust sender).
    fn sender_forged(&self, _address: &str) -> bool { false }
    /// A server-acknowledged mailbox change. This may arrive after a stopped turn.
    fn mail_changed(&self, change: mail::MailChange) {}
    /// Navigate in the window, or defer navigation until the user clicks a transcript link.
    fn navigate(&self, target: &NavigationTarget) -> Result<Navigation, String> {
        Err("Window navigation is not available here.".into())
    }
    /// Open the composer with these arguments (`composeParams`, 5.7).
    fn compose(&self, args: &Value) -> Result<(), String> {
        Err("The composer is not available here.".into())
    }
}

/// The approval card's inputs (2.9).
pub struct Approve<'a> {
    /// The user is asked even in Automatic mode.
    pub always: bool,
    /// The tool's name, shown on the card.
    pub name: &'a str,
    /// The resolved account/sending address the action targets, when there is a single one.
    pub account: Option<String>,
    /// The details box: pre-wrap, scrolls (5.7).
    pub details: Option<String>,
    pub html_links: Option<String>,
    /// Explicit count of links in `html_links` (0 when HTML has no links).
    pub html_link_count: Option<usize>,
    /// Show the completed change and Undo instead of a provisional automatic card.
    pub report_after: bool,
    /// The primary button's label (`confirmLabel`), else `Do it`.
    pub confirm_label: Option<String>,
    /// The danger style (red): a destructive `confirm` tool.
    pub danger: bool,
}

/// One registry row.
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub parameters: Value,
    pub risk: Risk,
    /// `describe`: the card's text; it can pin a resolved target into the execution arguments.
    /// `None` means `${name} ${json(args).slice(0, 300)}`.
    pub describe: Option<fn(&mut Value, &Ctx) -> Result<String, String>>,
    /// `details`: the box under the card's text.
    pub details: Option<fn(&Value) -> Option<String>>,
    /// `confirmLabel`: the primary button's label.
    pub confirm_label: Option<fn(&Value) -> Option<String>>,
    /// The work. `Ok` is the result text (or an error result), `Err` is a thrown error.
    pub run: Option<fn(&Value, &Ctx) -> Result<Outcome, String>>,
    /// `tool.timeout`: overrides the risk's limit.
    pub timeout_ms: Option<u64>,
}

impl Tool {
    pub fn is_lookup(&self) -> bool {
        self.risk.is_lookup()
    }

    /// The time limit of one call: `tool.timeout ?? LIMIT_MS[risk] ?? 60000`.
    pub fn limit_ms(&self, risk: Risk) -> u64 {
        self.timeout_ms.unwrap_or_else(|| risk.limit_ms())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NavigationTarget {
    Message(mail::MessageId),
    Folder { login: String, account: String, id: String },
    Contacts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Navigation { Opened, Deferred }

pub(crate) type MailVerdict = (mail::MessageId, Option<bool>);

/// Mail exposed to the provider in this result, recorded by the host before later text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MailSources {
    pub(crate) messages: Vec<MailVerdict>,
    pub(crate) ids: Vec<mail::MessageId>,
    pub(crate) urls: std::collections::HashSet<String>,
    pub(crate) absent: std::collections::HashSet<mail::MessageId>,
    pub(crate) threads: std::collections::HashSet<mail::MessageId>,
}

impl MailSources {
    fn merge(&mut self, other: Self) {
        self.urls.extend(other.urls);
        self.absent.extend(other.absent);
        self.threads.extend(other.threads);
        self.messages.extend(other.messages);
        self.ids.extend(other.ids);
        let mut seen: std::collections::HashSet<_> = self.messages.iter().map(|(id, _)| id.clone()).collect();
        self.ids.retain(|id| seen.insert(id.clone()));
    }
}

/// A tool's answer for the model and its accompanying transcript data.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub content: String,
    pub is_error: bool,
    /// Search step metadata for the host, never put into the provider's tool history.
    pub found: Vec<mail::FoundMessage>,
    /// Mail context and its observed keyword policy, kept out of provider history.
    pub mail_sources: MailSources,
    /// Verified compose context for the host, never serialized into provider history.
    pub draft_target: Option<mail::DraftTarget>,
    /// A verified destination to show as a link, never serialized into provider history.
    pub navigation: Option<(NavigationTarget, String)>,
    /// Completed mailbox changes and their user-only reversal.
    pub mail_change: Option<mail::MailChange>,
    /// Done by the caller once it holds this answer (`run_limited`), never by a worker whose
    /// caller gave up: a send's journal is cleared only when its confirmation reached someone.
    pub(crate) settle: Option<Settle>,
}

/// Work that follows a tool's answer into the caller's hands (see [`Outcome::settle`]).
#[derive(Clone)]
pub(crate) struct Settle(Arc<Mutex<Option<SettleFn>>>);

type SettleFn = Box<dyn FnOnce() + Send>;

impl Settle {
    pub(crate) fn new(f: impl FnOnce() + Send + 'static) -> Settle { Settle(Arc::new(Mutex::new(Some(Box::new(f))))) }

    fn run(self) {
        let f = self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(f) = f { f(); }
    }
}

impl std::fmt::Debug for Settle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("Settle") }
}

impl PartialEq for Settle {
    fn eq(&self, other: &Settle) -> bool { Arc::ptr_eq(&self.0, &other.0) }
}

impl Outcome {
    pub fn ok(text: impl Into<String>) -> Outcome {
        Outcome { content: text.into(), is_error: false, found: Vec::new(), mail_sources: MailSources::default(), draft_target: None, navigation: None, mail_change: None, settle: None }
    }

    fn deferred(target: NavigationTarget, label: &str) -> Outcome {
        let mut result = Self::ok("Navigation was deferred because the reader context changed. An Open link was added to the assistant log.");
        result.navigation = Some((target, format!("Open {}", crate::assistant::context::one_line(label))));
        result
    }

    pub fn error(text: impl Into<String>) -> Outcome {
        Outcome { is_error: true, ..Self::ok(text) }
    }
}

/// `json`: `JSON.stringify(v, null, 1)`, one-space indent.
pub fn json(v: &Value) -> String {
    let mut out = String::new();
    write_json(v, 0, &mut out);
    out
}

fn write_json(v: &Value, depth: usize, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => out.push_str(&serde_json::to_string(s).unwrap_or_default()),
        Value::Array(a) => {
            if a.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push('\n');
                for _ in 0..=depth {
                    out.push(' ');
                }
                write_json(x, depth + 1, out);
            }
            out.push('\n');
            for _ in 0..depth {
                out.push(' ');
            }
            out.push(']');
        }
        Value::Object(o) => {
            if o.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (i, (k, x)) in o.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push('\n');
                for _ in 0..=depth {
                    out.push(' ');
                }
                out.push_str(&serde_json::to_string(k).unwrap_or_default());
                out.push_str(": ");
                write_json(x, depth + 1, out);
            }
            out.push('\n');
            for _ in 0..depth {
                out.push(' ');
            }
            out.push('}');
        }
    }
}

/// `cap(text, max)`: the text, or its first `max` characters and how many were left out.
pub fn cap(text: &str, max: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        text.to_string()
    } else {
        let prefix = super::redact::safe_prefix(text, max);
        format!("{prefix}\n… (cut off, {} more characters)", n - prefix.chars().count())
    }
}

pub(super) fn cap_publication(text: &str, max: usize, redactor: &super::redact::Redactor) -> String {
    let clean = redactor.outgoing_text(text);
    redactor.outgoing_text(&cap(&clean, max))
}

// ---------------------------------------------------------------- schema helpers (5.3)

pub fn str_(description: &str) -> Value {
    if description.is_empty() {
        json!({"type": "string"})
    } else {
        json!({"type": "string", "description": description})
    }
}

pub fn bool_(description: &str) -> Value {
    if description.is_empty() {
        json!({"type": "boolean"})
    } else {
        json!({"type": "boolean", "description": description})
    }
}

pub fn int_(description: &str) -> Value {
    if description.is_empty() {
        json!({"type": "integer"})
    } else {
        json!({"type": "integer", "description": description})
    }
}

pub fn str_list(description: &str) -> Value {
    if description.is_empty() {
        json!({"type": "array", "items": {"type": "string"}})
    } else {
        json!({"type": "array", "items": {"type": "string"}, "description": description})
    }
}

/// `obj(properties, required)`: an object schema, with a `required` list only when there is one.
pub fn obj(properties: Value, required: &[&str]) -> Value {
    let mut o = Map::new();
    o.insert("type".into(), json!("object"));
    o.insert("properties".into(), properties);
    if !required.is_empty() {
        o.insert("required".into(), json!(required));
    }
    Value::Object(o)
}

// ---------------------------------------------------------------- the registry

/// The tools in the order the model gets them: 5.4's reading tools, then 5.5's.
pub fn all() -> &'static [Tool] {
    static R: std::sync::OnceLock<Vec<Tool>> = std::sync::OnceLock::new();
    R.get_or_init(|| {
        let mut tools = mail::tools();
        tools.extend(folders::tools());
        tools.extend(writing::tools());
        tools.extend(contacts::tools());
        tools.extend(calendar::tools());
        tools.extend(jmap::tools());
        tools.extend(extras::tools());
        tools.extend(files::tools());
        tools.extend(organise::tools());
        tools
    })
}

pub fn find(name: &str) -> Option<&'static Tool> {
    all().iter().find(|t| t.name == name)
}

/// Read the visible message for an explicit chat turn, using the same stop and login
/// boundaries as the tools. Merely opening a message never calls this.
pub(crate) fn load_open_message(ctx: &Ctx, m: crate::assistant::context::MessageRef<'_>) -> Result<(String, MailSources), String> {
    let id = mail::MessageId { id: m.id.into(), login: m.login.into(), account: m.account.into() };
    let mut read = ctx.clone();
    read.mail_reads = Default::default();
    // The read tools' budget, not the extension's 3 s for a local API call: a long message needs
    // three requests (the body, the refetch at the higher limit when the server cut it, the
    // mailboxes), and their downloads do not fit 3 s. Stop still ends the wait at once.
    let ms = Risk::Read.limit_ms();
    match wait_for_work(&read, Some(ms), move |ctx| {
        let body = mail::open_context(ctx, &id)?;
        Ok((body, ctx.take_mail_reads()))
    })? {
        Wait::Done(result, _) => result,
        Wait::TimedOut { .. } => Err(format!("The open message did not load within {} seconds.", ms / 1000)),
        Wait::Stopped { .. } => Err(STOPPED.into()),
        Wait::Died => Err("The open message could not be loaded.".into()),
    }
}

/// `toolsFor(settings)`: the tool definitions the model is offered. The lookups need "look things
/// up" or actions; the actions need actions.
pub fn tools_for(s: &Settings) -> Vec<ToolDef> {
    tools_for_with_tasks(s, calendar_tasks_enabled())
}

fn calendar_tasks_enabled() -> bool { crate::settings::bool_pref("enableCalendarTasks", true) }

fn tools_for_with_tasks(s: &Settings, tasks: bool) -> Vec<ToolDef> {
    let actions = s.actions != Actions::Off;
    all()
        .iter()
        .filter(|t| if t.is_lookup() { s.lookups || actions } else { actions })
        .filter(|t| s.memory || t.name != "remember")
        .filter(|t| tasks || !calendar::task_only_tool(t.name))
        .map(|t| {
            let mut def = ToolDef { name: t.name.to_string(), description: t.description.to_string(), parameters: t.parameters.clone() };
            if !tasks { calendar::describe_event_only(&mut def); }
            def
        })
        .collect()
}

// ---------------------------------------------------------------- running one call

/// `runTool(call, ctx)`: the risk checks, the card, the time limit and the result cap. `Err` is a
/// thrown error, which the agent loop (2.0) hands to the model as `Failed: ${message}`.
pub fn run_tool(call: &ToolCall, ctx: &Ctx) -> Result<Outcome, String> {
    if ctx.signal.is_cancelled() {
        return Ok(Outcome::error(STOPPED));
    }
    if !ctx.is_valid() {
        return Ok(Outcome::error(LOGGED_OUT));
    }
    if call.invalid {
        return Ok(Outcome::error(INVALID_JSON));
    }
    let Some(tool) = find(&call.name) else {
        return Ok(Outcome::error(cap_publication(&format!("Unknown tool {}.", call.name), MAX_RESULT, &ctx.settings.provider_redactor())));
    };
    let args = if call.args.is_null() { Value::Object(Map::new()) } else { call.args.clone() };
    if !args.is_object() {
        return Ok(Outcome::error(INVALID_JSON));
    }
    let mut call_ctx = ctx.clone();
    call_ctx.mail_reads = Default::default();
    run_registered(tool, args, &call_ctx).map(|mut outcome| {
        outcome.mail_sources.merge(call_ctx.take_mail_reads());
        outcome
    })
}

fn discard_private_args(args: &mut Value) {
    match args {
        Value::Object(fields) => {
            fields.retain(|name, _| !name.starts_with('_'));
            fields.values_mut().for_each(discard_private_args);
        }
        Value::Array(items) => items.iter_mut().for_each(discard_private_args),
        _ => {}
    }
}

fn run_registered(tool: &Tool, mut args: Value, ctx: &Ctx) -> Result<Outcome, String> {
    discard_private_args(&mut args);
    if tool.name == "jmap_request" {
        if let Err(message) = jmap::allowed_methods(&args) {
            return Ok(Outcome::error(message));
        }
    }
    if calendar::task_only_tool(tool.name) && !ctx.tasks_enabled() {
        return Ok(Outcome::error(calendar::TASKS_OFF));
    }
    if tool.name == "remember" && !ctx.settings.memory {
        return Ok(Outcome::error("Remember notes for later chats is switched off in Settings."));
    }
    let risk = tool.risk;
    let cancel = &ctx.signal;

    if risk.is_action() {
        if ctx.settings.actions == Actions::Off {
            return Ok(Outcome::error("Actions are switched off in the settings; tell the user what you would do instead."));
        }
        let description = if let Some(describe) = tool.describe {
            let ms = Risk::Read.limit_ms();
            let mut prepared = args;
            match wait_for_work(ctx, Some(ms), move |c| describe(&mut prepared, c).map(|text| (text, prepared)))? {
                Wait::Done(result, _) => {
                    let (text, prepared) = result?;
                    args = prepared;
                    text
                }
                // `describe` only reads
                Wait::Stopped { .. } => return Ok(Outcome::error(STOPPED)),
                Wait::TimedOut { .. } => return Ok(Outcome::error(timeout_text(tool.name, Risk::Read, ms))),
                Wait::Died => return Err("The tool worker ended without a result.".into()),
            }
        } else {
            default_description(tool.name, &args, &ctx.settings.provider_redactor())
        };
        let opts = Approve {
            always: risk == Risk::Confirm || ctx.settings.actions != Actions::Auto
                || (tool.name == "copy_messages" && args["_crossAccount"] == true)
                // Trash, Junk and a replaced address list ask even in Automatic mode
                || (matches!(tool.name, "move_messages" | "copy_messages") && args["_toTrashJunk"] == true)
                || (tool.name == "mark_messages" && args["junk"] == true)
                || (tool.name == "update_contact" && (args.get("emails").is_some() || args.get("phones").is_some()))
                // the model's own text becomes a file: the user reads it first
                || tool.name == "create_text_file"
                // an outsider's bytes go into the user's Files
                || tool.name == "save_attachment_to_files"
                // a calendar change that emails other people (invitations, answers) or changes guests
                // a tool's `describe` can ask for this (removing contact entries, an import)
                || args["_alwaysAsk"] == true,
            name: tool.name,
            account: matches!(tool.name, "send_message" | "save_draft" | "open_compose" | "trust_sender" | "unsubscribe")
                .then(|| args["_prepared"]["approvalAccount"].as_str())
                .flatten()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned),
            details: tool.details.and_then(|f| f(&args)),
            report_after: matches!(tool.name, "archive_messages" | "move_messages" | "copy_messages")
                || (tool.name == "mark_messages" && args["junk"].is_boolean()),
            html_links: args["_prepared"]["htmlLinks"].as_str().map(str::to_owned),
            html_link_count: args["_prepared"]["htmlLinkCount"].as_u64().map(|n| n as usize),
            confirm_label: tool.confirm_label.and_then(|f| f(&args)),
            danger: (risk == Risk::Confirm && tool.name != "send_message")
                || (tool.name == "copy_messages" && args["_crossAccount"] == true)
                || (tool.name == "save_attachment_to_files" && (args["_crossLogin"] == true || args["_suspect"] == true)),
        };
        // The time the user takes to decide is not part of the tool execution budget.
        match wait_for_work(ctx, None, move |c| c.host.approve(&description, opts, &c.signal))? {
            Wait::Done(true, _) => {}
            Wait::Done(false, _) => return Ok(Outcome::ok("The user skipped this action. Don't do it again unless asked.")),
            Wait::Stopped { .. } => return Ok(Outcome::error(STOPPED)),
            Wait::TimedOut { .. } => unreachable!("an approval has no deadline"),
            Wait::Died => return Err("The tool worker ended without a result.".into()),
        }
    } else if !ctx.settings.lookups && (risk == Risk::Read || (risk == Risk::Ui && ctx.settings.actions == Actions::Off)) {
        return Ok(Outcome::error("Looking things up is switched off in the settings."));
    }

    if cancel.is_cancelled() {
        return Ok(Outcome::error(STOPPED));
    }
    let Some(run) = tool.run else { return Ok(Outcome::error(format!("Unknown tool {}.", tool.name))) };
    run_limited(tool, risk, run, args, ctx)
}

/// Recheck every source for one user activation. Only this activation can use the result.
#[cfg(test)]
pub(crate) fn check_link_sources(mail: Arc<dyn mail::Mail>, messages: Vec<mail::MessageId>, cancel: Cancel) -> MailSources {
    check_link_sources_observed(mail, messages, Default::default(), cancel, |_| {})
}

pub(crate) fn check_link_sources_observed(mail: Arc<dyn mail::Mail>, messages: Vec<mail::MessageId>,
    threads: std::collections::HashSet<mail::MessageId>, cancel: Cancel,
    report: impl Fn(MailSources) + Send + Sync + 'static) -> MailSources {
    struct LinkCheck<F>(F);
    impl<F: Fn(MailSources) + Send + Sync + 'static> Host for LinkCheck<F> {
        fn approve(&self, _: &str, _: Approve<'_>, _: &Cancel) -> bool { false }
        fn mail_prepared(&self, mut sources: MailSources) {
            sources.messages.retain(|(_, flag)| *flag == Some(true));
            if !sources.messages.is_empty() {
                (self.0)(MailSources { messages: sources.messages, ..Default::default() });
            }
        }
    }
    let ctx = Ctx::new(&Settings::default(), Arc::new(LinkCheck(report)), mail, cancel);
    let unavailable = MailSources { messages: messages.iter().cloned().map(|id| (id, None)).collect(), ..Default::default() };
    match wait_for_work(&ctx, Some(4000), move |ctx| {
        let mut messages = messages;
        let count = messages.len();
        crate::assistant::draft_origins::expand(&mut messages)?;
        ctx.record_mail_read(MailSources { ids: messages[count..].to_vec(), ..Default::default() });
        Ok::<_, std::io::Error>(mail::link_verdicts(ctx, messages, threads))
    }) {
        Ok(Wait::Done(Ok(verdicts), _)) => verdicts,
        _ => {
            let mut partial = ctx.take_mail_reads();
            let reported: std::collections::HashSet<_> = partial.messages.iter().map(|(id, _)| id.clone())
                .chain(partial.absent.iter().cloned()).collect();
            partial.messages.extend(unavailable.messages.into_iter().filter(|(id, _)| !reported.contains(id)));
            partial
        }
    }
}

/// Runs a tool's work with the limit of 5.2, and caps the result.
fn run_limited(tool: &Tool, risk: Risk, run: fn(&Value, &Ctx) -> Result<Outcome, String>, args: Value, ctx: &Ctx) -> Result<Outcome, String> {
    let limit = tool.limit_ms(risk);
    let started = Instant::now();
    match wait_for_work(ctx, Some(limit), move |c| run(&args, c))? {
        // A change was sent, then the call was cut short before it could confirm everything
        // (Stop, the deadline or a sign-out between requests): not "stopped", not "failed".
        Wait::Done(Err(e), true) if e == STOPPED || e == LOGGED_OUT => {
            if !ctx.signal.is_cancelled() && started.elapsed() >= Duration::from_millis(limit) {
                Ok(Outcome::error(timeout_text(tool.name, risk, limit)))
            } else {
                Ok(Outcome::error(OUTCOME_UNKNOWN))
            }
        }
        Wait::Done(out, _) => out.map(|mut o| {
            // the answer is in the caller's hands: what waited for that is done now
            if let Some(settle) = o.settle.take() { settle.run(); }
            o.content = cap_publication(&o.content, MAX_RESULT, &ctx.settings.provider_redactor());
            o
        }),
        Wait::Died => Ok(Outcome::error(OUTCOME_UNKNOWN)),
        Wait::Stopped { wrote: true } => Ok(Outcome::error(OUTCOME_UNKNOWN)),
        Wait::Stopped { wrote: false } => Ok(Outcome::error(STOPPED)),
        // 5.2's text for a change says it has usually been done: true only once one was sent
        Wait::TimedOut { wrote: false } if risk.is_action() => Ok(Outcome::error(not_sent_text(tool.name, limit))),
        Wait::TimedOut { .. } => Ok(Outcome::error(timeout_text(tool.name, risk, limit))),
    }
}

/// How a wait for a worker ended. `wrote`: the worker had already handed a change to the
/// transport when the wait gave up, so the change may still be made.
/// `Done`'s flag: the worker had sent a change. `Died`: the worker ended without an answer after
/// sending a change (without one, that is an error).
enum Wait<T> {
    Done(T, bool),
    Stopped { wrote: bool },
    TimedOut { wrote: bool },
    Died,
}

fn wait_for_work<T: Send + 'static>(
    ctx: &Ctx, ms: Option<u64>, f: impl FnOnce(&Ctx) -> T + Send + 'static,
) -> Result<Wait<T>, String> {
    let mut worker = ctx.clone();
    worker.signal = ctx.signal.child();
    worker.deadline = ms.and_then(|n| Instant::now().checked_add(Duration::from_millis(n)));
    worker.run = Arc::new(RunState::default());
    let signal = worker.signal.clone();
    let deadline = worker.deadline;
    let run = worker.run.clone();
    let (tx, rx) = mpsc::channel();
    let stopped = || ctx.signal.is_cancelled();
    let timed_out = || deadline.is_some_and(|d| Instant::now() >= d);
    // Give up: from here the worker starts no request, and a change it had sent is reported.
    let give_up = || -> Option<Wait<T>> {
        if !stopped() && !timed_out() {
            return None;
        }
        let wrote = run.close();
        signal.cancel();
        Some(if stopped() { Wait::Stopped { wrote } } else { Wait::TimedOut { wrote } })
    };
    if let Some(result) = give_up() {
        return Ok(result);
    }
    // A worker whose transport call does not return keeps its slot, so repeated timeouts cannot
    // pile threads up. The wait for a slot ends with Stop or the deadline.
    let Some(slot) = ctx.workers.enter(|| stopped() || timed_out()) else {
        return Ok(give_up().unwrap_or(Wait::Stopped { wrote: false }));
    };
    // Dropping the join handle is intentional: a blocking transport call cannot be interrupted.
    // Its owned context is safe to keep alive; `begin` prevents follow-on requests.
    std::thread::Builder::new().name("assistant-tool".into()).spawn(move || {
        let _slot = slot;
        if worker.checkpoint().is_ok() {
            let _ = tx.send(f(&worker));
        }
    }).map_err(|_| "Could not start the tool worker.".to_string())?;
    loop {
        if let Some(result) = give_up() {
            return Ok(result);
        }
        let poll = deadline.map_or(POLL, |d| d.saturating_duration_since(Instant::now()).min(POLL));
        match rx.recv_timeout(poll) {
            Ok(out) => {
                // A finished call that sent a change has its own answer; the caller sorts out
                // one cut short after the change (see `run_limited`).
                let wrote = run.wrote();
                if !wrote {
                    if let Some(result) = give_up() {
                        return Ok(result);
                    }
                }
                return Ok(Wait::Done(out, wrote));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(result) = give_up() {
                    return Ok(result);
                }
                // the worker panicked: after a change, its outcome is unknown
                return if run.close() { Ok(Wait::Died) } else { Err("The tool worker ended without a result.".into()) };
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

/// The error a call that took longer than its limit gets (5.2).
pub fn timeout_text(name: &str, risk: Risk, ms: u64) -> String {
    let seconds = ms as f64 / 1000.0;
    match risk {
        Risk::Read | Risk::Ui => format!("{name} got no answer from Thunderbird within {seconds} seconds."),
        Risk::Change | Risk::Confirm => format!(
            "Thunderbird started this but didn't confirm it within {seconds} seconds. It has usually been done anyway: tell the user briefly to check, and don't repeat it."
        ),
    }
}

/// A change that timed out before any of it was sent: nothing was changed (5.2's text would say
/// it has usually been done, which is then not true).
pub fn not_sent_text(name: &str, ms: u64) -> String {
    let seconds = ms as f64 / 1000.0;
    format!("{name} could not reach the server within {seconds} seconds, so nothing was changed. Tell the user it timed out.")
}

/// The description of a tool without a `describe`: `${name} ${json(args).slice(0, 300)}`.
fn default_description(name: &str, args: &Value, redactor: &super::redact::Redactor) -> String {
    let args = redactor.outgoing_text(&json(args));
    let clipped = super::redact::safe_prefix(&args, 300);
    redactor.outgoing_text(&format!("{name} {clipped}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::tools::fake::{self, TestHost};
    use serde_json::Value;

    fn ctx(s: &Settings, h: Arc<TestHost>) -> Ctx {
        Ctx::new(s, h, Arc::new(fake::mail(&fake::store(), Vec::new())), Cancel::new())
    }

    fn settings(lookups: bool, actions: Actions) -> Settings {
        let mut s = Settings::default();
        s.lookups = lookups;
        s.actions = actions;
        s
    }

    fn call(name: &str, args: Value) -> ToolCall {
        ToolCall { id: "c1".into(), name: name.into(), args, invalid: false }
    }

    fn refs() -> Value {
        json!({"ids": [fake::message("M1")]})
    }

    #[test]
    fn the_offering_matrix() {
        // lookups on, actions off: the lookups only
        let t = tools_for(&settings(true, Actions::Off));
        assert!(t.iter().any(|x| x.name == "search_mail"));
        assert!(!t.iter().any(|x| x.name == "move_messages"));
        // lookups off, actions on: everything (the read tools refuse at run time)
        assert_eq!(tools_for(&settings(false, Actions::Ask)).len(), all().len());
        assert_eq!(tools_for(&settings(true, Actions::Auto)).len(), all().len());
        // both off: none
        assert!(tools_for(&settings(false, Actions::Off)).is_empty());
        // and the definitions are the registry's
        let def = &tools_for(&settings(true, Actions::Off))[0];
        assert_eq!(def.name, "search_mail");
        assert_eq!(def.parameters["properties"]["text"]["type"], "string");
    }

    #[test]
    fn the_registry_has_the_m6_tools_and_their_risks() {
        let names: Vec<&str> = mail::tools().iter().map(|t| t.name).collect();
        assert_eq!(
            names,
            [
                "search_mail", "list_messages", "read_message", "read_attachment", "list_folders", "list_accounts", "list_tags",
                "archive_messages", "move_messages", "copy_messages", "mark_messages", "delete_messages", "create_tag"
            ]
        );
        let risk = |n: &str| find(n).unwrap().risk;
        for n in ["search_mail", "list_messages", "read_message", "read_attachment", "list_folders", "list_accounts", "list_tags"] {
            assert_eq!(risk(n), Risk::Read, "{n}");
        }
        for n in ["archive_messages", "move_messages", "copy_messages", "mark_messages", "create_tag"] {
            assert_eq!(risk(n), Risk::Change, "{n}");
        }
        assert_eq!(risk("delete_messages"), Risk::Confirm);
        for t in all() {
            assert!(t.run.is_some(), "{}", t.name);
            assert_eq!(t.parameters["type"], "object", "{}", t.name);
            assert!(!t.description.is_empty(), "{}", t.name);
        }
        assert!(find("delete_messages").unwrap().confirm_label.is_some());
        assert_eq!(find("search_mail").unwrap().limit_ms(Risk::Read), 90000);
        assert_eq!(find("create_tag").unwrap().limit_ms(Risk::Change), 20000);
        assert_eq!(find("delete_messages").unwrap().limit_ms(Risk::Confirm), 30000);
    }

    #[test]
    fn the_approval_matrix() {
        let store = fake::store();
        let mail = Arc::new(fake::mail(&store, Vec::new()));
        let run = |s: &Settings, h: &Arc<TestHost>, name: &str, args: Value| {
            let ctx = Ctx::new(s, h.clone(), mail.clone(), Cancel::new());
            run_tool(&call(name, args), &ctx).unwrap()
        };

        // read: never asked, runs when lookups are on, refused when they are off
        for actions in [Actions::Off, Actions::Ask, Actions::Auto] {
            let h = Arc::new(TestHost::new(true));
            assert_eq!(run(&settings(true, actions), &h, "list_tags", json!({})), Outcome::ok("[]"));
            assert_eq!(
                run(&settings(false, actions), &h, "list_tags", json!({})),
                Outcome::error("Looking things up is switched off in the settings.")
            );
            assert!(h.asked().is_empty(), "{actions:?}: a lookup is never asked");
        }

        // change: off refuses, ask asks, auto runs with a `Did:` card
        let s = settings(true, Actions::Off);
        let h = Arc::new(TestHost::new(true));
        for name in ["archive_messages", "delete_messages"] {
            assert_eq!(
                run(&s, &h, name, refs()),
                Outcome::error("Actions are switched off in the settings; tell the user what you would do instead.")
            );
        }
        assert!(h.asked().is_empty());
        assert!(store.requests().is_empty(), "disabled actions cannot fetch approval details");
        assert_eq!(store.email_of("a", "M1")["mailboxIds"]["inbox"], true);

        for (actions, always) in [(Actions::Ask, true), (Actions::Auto, false)] {
            let s = settings(true, actions);
            let h = Arc::new(TestHost::new(true));
            let result = run(&s, &h, "archive_messages", refs());
            assert_eq!(result.content, format!("Archived {} to Ann Example/Archive.", if always { "1 message" } else { "0 messages" }), "{actions:?}");
            let asked = h.asked();
            assert_eq!(asked.len(), 1);
            assert_eq!(asked[0].description, "Archive “Lunch on Thursday”");
            assert_eq!(asked[0].always, always, "{actions:?}");
            assert!(!asked[0].danger, "{actions:?}");
            assert_eq!(asked[0].confirm_label, None);
            // it moved, as a user action
            assert_eq!(store.email_of("a", "M1")["mailboxIds"]["archive"], true);
        }

        // confirm: always asked, with the danger style, in auto too
        for actions in [Actions::Ask, Actions::Auto] {
            let s = settings(true, actions);
            let h = Arc::new(TestHost::new(false));
            let o = run(&s, &h, "delete_messages", refs());
            assert_eq!(o, fake::with_clean_sources(Outcome::ok("The user skipped this action. Don't do it again unless asked."), &["M1"]));
            let asked = h.asked();
            assert_eq!(asked[0].description, "Move 1 message to the Trash.");
            assert!(asked[0].always && asked[0].danger, "{actions:?}");
            assert_eq!(asked[0].confirm_label.as_deref(), Some("Move to Trash"));
        }
        // and a permanent delete says so
        let s = settings(true, Actions::Auto);
        let h = Arc::new(TestHost::new(false));
        run(&s, &h, "delete_messages", json!({"ids": [fake::message("M1")], "permanent": true}));
        assert_eq!(h.asked()[0].description, "Permanently delete 1 message. This cannot be undone.");
        assert_eq!(h.asked()[0].confirm_label.as_deref(), Some("Delete permanently"));
        // skipped: nothing was deleted
        assert_eq!(store.emails("a").len(), 3);

        // a skipped change did not run
        let s = settings(true, Actions::Ask);
        let h = Arc::new(TestHost::new(false));
        assert_eq!(
            run(&s, &h, "mark_messages", json!({"ids": [fake::message("M2")], "read": true})),
            fake::with_clean_sources(Outcome::ok("The user skipped this action. Don't do it again unless asked."), &["M2"])
        );
        assert!(store.email_of("a", "M2")["keywords"]["$seen"].is_null());
    }

    #[test]
    fn a_confirm_tool_keeps_its_approval_metadata_after_preparation() {
        let host = Arc::new(TestHost::new(true));
        let ctx = ctx(&settings(false, Actions::Auto), host.clone());
        let tool = Tool {
            name: "mixed",
            description: "",
            parameters: obj(json!({}), &[]),
            risk: Risk::Confirm,
            describe: Some(|a, _| {
                // A prepared argument doesn't reclassify the original call.
                a["write"] = json!(false);
                Ok("Delete this".into())
            }),
            details: Some(|_| Some("Message M1".into())),
            confirm_label: Some(|_| Some("Delete".into())),
            run: Some(|_, _| Ok(Outcome::ok("ran"))),
            timeout_ms: None,
        };
        assert_eq!(run_registered(&tool, json!({"write": true}), &ctx).unwrap(), Outcome::ok("ran"));
        let asked = host.asked();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].always && asked[0].danger);
        assert_eq!(asked[0].details.as_deref(), Some("Message M1"));
        assert_eq!(asked[0].confirm_label.as_deref(), Some("Delete"));
    }

    #[test]
    fn unknown_tools_are_an_error_result() {
        let s = settings(true, Actions::Ask);
        let ctx = ctx(&s, Arc::new(TestHost::new(true)));
        assert_eq!(run_tool(&call("nope", json!({})), &ctx).unwrap(), Outcome::error("Unknown tool nope."));
        // args that came as no object at all are still a call
        assert!(!run_tool(&call("list_tags", Value::Null), &ctx).unwrap().is_error);
    }

    #[test]
    fn the_timeout_texts() {
        assert_eq!(timeout_text("search_mail", Risk::Read, 90000), "search_mail got no answer from Thunderbird within 90 seconds.");
        assert_eq!(timeout_text("show_folder", Risk::Ui, 20000), "show_folder got no answer from Thunderbird within 20 seconds.");
        assert_eq!(
            timeout_text("move_messages", Risk::Change, 20000),
            "Thunderbird started this but didn't confirm it within 20 seconds. It has usually been done anyway: tell the user briefly to check, and don't repeat it."
        );
        assert_eq!(
            timeout_text("delete_messages", Risk::Confirm, 30000),
            "Thunderbird started this but didn't confirm it within 30 seconds. It has usually been done anyway: tell the user briefly to check, and don't repeat it."
        );
        assert_eq!(timeout_text("x", Risk::Read, 750), "x got no answer from Thunderbird within 0.75 seconds.");
    }

    #[test]
    fn a_blocking_call_times_out_before_io_returns() {
        fn slow(_: &Value, ctx: &Ctx) -> Result<Outcome, String> {
            ctx.begin(true)?; // as create_tag does: from here the change counts as sent
            ctx.mail.create_tag("test", "#3366FF")?;
            Ok(Outcome::ok("too late"))
        }
        let (done_tx, done_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = std::sync::Mutex::new(release_rx);
        let mail = mail::MailStore::new(vec![], vec![]).with_saver(Arc::new(move |_| {
            // If the caller incorrectly blocks, release this test stub instead of hanging the suite.
            let _ = release_rx.lock().unwrap().recv_timeout(Duration::from_secs(3));
            done_tx.send(()).unwrap();
            Ok(())
        }));
        let ctx = Ctx::new(&settings(true, Actions::Ask), Arc::new(TestHost::new(true)), Arc::new(mail), Cancel::new())
            .with_workers(Workers::new(4));
        let tool = Tool {
            name: "slow",
            description: "slow",
            parameters: obj(json!({}), &[]),
            risk: Risk::Change,
            describe: None,
            details: None,
            confirm_label: None,
            run: Some(slow),
            timeout_ms: Some(100),
        };
        assert_eq!(
            run_limited(&tool, Risk::Change, slow, json!({}), &ctx).unwrap(),
            Outcome::error(timeout_text("slow", Risk::Change, 100))
        );
        assert!(matches!(done_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        assert!(!ctx.signal.is_cancelled());
        release_tx.send(()).unwrap();
        done_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    }

    #[test]
    fn deadline_cancels_late_follow_up_operations() {
        let ctx = ctx(&settings(true, Actions::Ask), Arc::new(TestHost::new(true))).with_workers(Workers::new(4));
        let (release_tx, release_rx) = mpsc::channel();
        let (status_tx, status_rx) = mpsc::channel();
        let result = wait_for_work(&ctx, Some(100), move |c| {
            let _ = release_rx.recv_timeout(Duration::from_secs(3));
            let _ = status_tx.send(c.checkpoint());
        }).unwrap();
        assert!(matches!(result, Wait::TimedOut { wrote: false }));
        release_tx.send(()).unwrap();
        assert_eq!(status_rx.recv_timeout(Duration::from_secs(3)).unwrap(), Err(STOPPED.into()));
        assert!(ctx.checkpoint().is_ok());
    }

    #[test]
    fn a_stopped_call_is_never_run() {
        let s = settings(true, Actions::Ask);
        let h = Arc::new(TestHost::new(true));
        let store = fake::store();
        let cancel = Cancel::new();
        cancel.cancel();
        let ctx = Ctx::new(&s, h.clone(), Arc::new(fake::mail(&store, Vec::new())), cancel);
        assert_eq!(run_tool(&call("delete_messages", refs()), &ctx).unwrap(), Outcome::error(STOPPED));
        assert!(store.requests().is_empty(), "nothing went to the server");
        assert!(h.asked().is_empty());
    }

    #[test]
    fn stop_on_an_approval_is_not_a_skip_and_never_executes_the_write() {
        for answer in [false, true] {
            let cancel = Cancel::new();
            let mut host = TestHost::new(answer);
            host.cancel_on_approve = Some(cancel.clone());
            let store = fake::store();
            let ctx = Ctx::new(&settings(true, Actions::Auto), Arc::new(host), Arc::new(fake::mail(&store, vec![])), cancel);
            assert_eq!(run_tool(&call("delete_messages", refs()), &ctx).unwrap(),
                fake::with_clean_sources(Outcome::error(STOPPED), &["M1"]));
            assert!(store.calls("Email/set").is_empty());
        }
    }

    #[test]
    fn private_arguments_never_reach_description_approval_or_execution() {
        fn describe(args: &mut Value, _: &Ctx) -> Result<String, String> {
            assert_eq!(*args, json!({"nested":[{"public":true}]}));
            args["_prepared"] = json!({"htmlLinks":"Reviewed link"});
            Ok("Review".into())
        }
        fn execute(args: &Value, _: &Ctx) -> Result<Outcome, String> {
            assert_eq!(args["_prepared"]["htmlLinks"], "Reviewed link");
            assert!(args.get("_crossAccount").is_none());
            Ok(Outcome::ok("Executed"))
        }
        let host = Arc::new(TestHost::new(true));
        let ctx = Ctx::new(&settings(true, Actions::Ask), host.clone(), Arc::new(fake::mail(&fake::store(), vec![])), Cancel::new());
        let tool = Tool { name: "fixture", risk: Risk::Change, description: "", parameters: json!({}),
            describe: Some(describe), details: None, confirm_label: None, run: Some(execute), timeout_ms: None };
        let outcome = run_registered(&tool, json!({"_prepared":{"htmlLinks":"Forged"},"_crossAccount":true,
            "nested":[{"_internal":true,"public":true}]}), &ctx).unwrap();
        assert_eq!(outcome.content, "Executed");
        assert_eq!(host.asked()[0].html_links.as_deref(), Some("Reviewed link"));
    }

    #[test]
    fn publication_redacts_before_and_after_the_cut_and_keeps_markers_whole() {
        let key = "synthetic-cap-key-Q77";
        let redactor = super::super::redact::Redactor::new([key, "join\n…"]);
        let input = format!("prefix {key} trailing");
        let clipped = cap_publication(&input, 12, &redactor);
        assert!(clipped.starts_with("prefix \n…") && !clipped.contains("[reda") && !clipped.contains("synthetic"));
        assert!(cap_publication("join rest", 4, &redactor).starts_with("[redacted key]"));
    }

    #[test]
    fn results_are_cut_at_the_cap() {
        assert_eq!(cap("abc", 10), "abc");
        assert_eq!(cap("abcdef", 3), "abc\n… (cut off, 3 more characters)");
        // one-space-indented JSON, as `JSON.stringify(v, null, 1)`
        assert_eq!(json(&json!({"a": 1, "b": [true, null]})), "{\n \"a\": 1,\n \"b\": [\n  true,\n  null\n ]\n}");
        assert_eq!(json(&json!({})), "{}");
        assert_eq!(json(&json!([1, "x"])), "[\n 1,\n \"x\"\n]");
        assert_eq!(json(&json!("a\"b")), "\"a\\\"b\"");
        // a tool without describe gets its name and one-space JSON, cut at 300
        assert_eq!(default_description("x", &json!({"a": 1}), &Default::default()), "x {\n \"a\": 1\n}");
        let long = default_description("x", &json!({"a": "y".repeat(400)}), &Default::default());
        assert_eq!(long.chars().count(), 302);
    }

    #[test]
    fn the_schema_helpers_of_5_3() {
        assert_eq!(str_("Words"), json!({"type": "string", "description": "Words"}));
        assert_eq!(str_(""), json!({"type": "string"}));
        assert_eq!(bool_(""), json!({"type": "boolean"}));
        assert_eq!(int_("1-100"), json!({"type": "integer", "description": "1-100"}));
        assert_eq!(str_list(""), json!({"type": "array", "items": {"type": "string"}}));
        // no `required` key without a list
        assert!(obj(json!({}), &[]).get("required").is_none());
        assert_eq!(obj(json!({}), &["a"])["required"], json!(["a"]));
    }

    #[test]
    fn results_are_handed_to_the_model_capped() {
        // a run that returns something huge is cut at MAX_RESULT
        fn huge(_: &Value, _: &Ctx) -> Result<Outcome, String> {
            Ok(Outcome::ok("é".repeat(MAX_RESULT + 10)))
        }
        let s = settings(true, Actions::Ask);
        let ctx = ctx(&s, Arc::new(TestHost::new(true)));
        let tool = Tool {
            name: "huge",
            description: "",
            parameters: obj(json!({}), &[]),
            risk: Risk::Read,
            describe: None,
            details: None,
            confirm_label: None,
            run: Some(huge),
            timeout_ms: None,
        };
        let o = run_limited(&tool, Risk::Read, huge, json!({}), &ctx).unwrap();
        assert!(o.content.ends_with("\n… (cut off, 10 more characters)"), "{}", o.content.len());
        assert_eq!(o.content.chars().count(), MAX_RESULT + "\n… (cut off, 10 more characters)".chars().count());
    }

    #[test]
    fn a_thrown_error_is_the_loops_business() {
        fn boom(_: &Value, _: &Ctx) -> Result<Outcome, String> {
            Err("the server said no".into())
        }
        let s = settings(true, Actions::Ask);
        let ctx = ctx(&s, Arc::new(TestHost::new(true)));
        let tool = Tool {
            name: "boom",
            description: "",
            parameters: obj(json!({}), &[]),
            risk: Risk::Read,
            describe: None,
            details: None,
            confirm_label: None,
            run: Some(boom),
            timeout_ms: None,
        };
        assert_eq!(run_limited(&tool, Risk::Read, boom, json!({}), &ctx), Err("the server said no".into()));
    }
    // ---------------------------------------------------------------- Stop, timeouts, sign-out

    /// A fake whose transport holds every `method` request until the test releases it (a request
    /// waiting in the transport), counting how many are in there at once.
    struct Blocking {
        store: fake::Store,
        entered: mpsc::Receiver<()>,
        release: mpsc::Sender<()>,
        most: Arc<std::sync::atomic::AtomicUsize>,
    }

    fn blocking(store: fake::Store, method: &'static str) -> Blocking {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (entered_tx, entered) = mpsc::channel();
        let (release, release_rx) = mpsc::channel::<()>();
        let release_rx = std::sync::Mutex::new(release_rx);
        let entered_tx = std::sync::Mutex::new(entered_tx);
        let inside = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let seen = most.clone();
        store.on_request(move |calls| {
            if calls[0][0] == method {
                let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
                seen.fetch_max(now, Ordering::SeqCst);
                let _ = entered_tx.lock().unwrap().send(());
                let _ = release_rx.lock().unwrap().recv_timeout(Duration::from_secs(5));
                inside.fetch_sub(1, Ordering::SeqCst);
            }
        });
        Blocking { store, entered, release, most }
    }

    fn eventually(what: &str, f: impl Fn() -> bool) {
        let start = Instant::now();
        while !f() {
            assert!(start.elapsed() < Duration::from_secs(5), "{what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn delete_permanently() -> ToolCall {
        call("delete_messages", json!({"ids": [fake::message("M1")], "permanent": true}))
    }

    fn prepared_delete(ctx: &Ctx) -> Value {
        let mut args = delete_permanently().args;
        find("delete_messages").unwrap().describe.unwrap()(&mut args, ctx).unwrap();
        args
    }

    /// The tool with a short limit, for the timeout tests.
    fn quick(name: &str, ms: u64) -> Tool {
        let t = find(name).unwrap();
        Tool { name: t.name, description: "", parameters: obj(json!({}), &[]), risk: t.risk, describe: None, details: None, confirm_label: None, run: t.run, timeout_ms: Some(ms) }
    }

    #[test]
    fn stop_after_a_write_was_sent_is_outcome_unknown_not_cancelled() {
        // finding: Stop while the approved delete waits in the transport said "Stopped by the
        // user." although the delete then reached the server
        let b = blocking(fake::store(), "Email/set");
        let cancel = Cancel::new();
        let workers = Workers::new(4);
        let ctx = Ctx::new(&settings(true, Actions::Auto), Arc::new(TestHost::new(true)), Arc::new(fake::mail(&b.store, vec![])), cancel.clone())
            .with_workers(workers.clone());
        let entered = b.entered;
        let stopper = std::thread::spawn(move || {
            entered.recv_timeout(Duration::from_secs(5)).unwrap();
            cancel.cancel();
        });
        let out = run_tool(&delete_permanently(), &ctx).unwrap();
        stopper.join().unwrap();
        assert_eq!(out, fake::with_clean_sources(Outcome::error(OUTCOME_UNKNOWN), &["M1"]));
        b.release.send(()).unwrap();
        // the transport call could not be taken back: it lands, and the answer said so
        eventually("the sent delete lands", || b.store.email_of("a", "M1").is_null());
        eventually("the worker ends", || workers.live() == 0);
        assert_eq!(b.store.calls("Email/set").len(), 1);
    }

    #[test]
    fn stop_before_the_write_never_sends_it() {
        let store = fake::store();
        let cancel = Cancel::new();
        let workers = Workers::new(4);
        let ctx = Ctx::new(&settings(true, Actions::Auto), Arc::new(TestHost::new(true)), Arc::new(fake::mail(&store, vec![])), cancel.clone())
            .with_workers(workers.clone());
        let prepared = prepared_delete(&ctx);
        let b = blocking(store, "Email/get");
        let run = find("delete_messages").unwrap();
        let entered = b.entered;
        let stopper = std::thread::spawn(move || {
            entered.recv_timeout(Duration::from_secs(5)).unwrap();
            cancel.cancel();
        });
        // past the approval: Stop comes while the tool checks the message
        let out = run_limited(run, Risk::Confirm, run.run.unwrap(), prepared, &ctx).unwrap();
        stopper.join().unwrap();
        assert_eq!(out, Outcome::error(STOPPED));
        b.release.send(()).unwrap();
        eventually("the worker ends", || workers.live() == 0);
        assert!(b.store.calls("Email/set").is_empty(), "nothing was sent after Stop");
        assert!(!b.store.email_of("a", "M1").is_null());
    }

    #[test]
    fn repeated_timeouts_do_not_pile_up_workers_or_requests() {
        // finding: each timed-out call left its worker in the transport, and the next call sent
        // its own request beside it
        let store = fake::store();
        let workers = Workers::new(2);
        let ctx = Ctx::new(&settings(true, Actions::Auto), Arc::new(TestHost::new(true)), Arc::new(fake::mail(&store, vec![])), Cancel::new())
            .with_workers(workers.clone());
        let prepared = prepared_delete(&ctx);
        let b = blocking(store, "Email/get");
        let read = quick("read_message", 100);
        for _ in 0..4 {
            let o = run_limited(&read, Risk::Read, read.run.unwrap(), json!({"id": fake::message("M1")}), &ctx).unwrap();
            assert_eq!(o, Outcome::error(timeout_text("read_message", Risk::Read, 100)));
            assert!(workers.live() <= 2, "{}", workers.live());
        }
        // only the first got into the transport; the others gave up waiting for their turn
        assert_eq!(b.most.load(std::sync::atomic::Ordering::SeqCst), 1);
        // a change that timed out before sending anything says nothing was changed
        let delete = quick("delete_messages", 100);
        let o = run_limited(&delete, Risk::Confirm, delete.run.unwrap(), prepared, &ctx).unwrap();
        assert_eq!(o, Outcome::error(not_sent_text("delete_messages", 100)));
        b.release.send(()).unwrap();
        eventually("every worker ends", || workers.live() == 0);
        assert!(b.store.calls("Email/set").is_empty());
    }

    #[test]
    fn a_full_worker_bound_waits_and_honours_the_deadline_and_stop() {
        let workers = Workers::new(1);
        let ctx = ctx(&settings(true, Actions::Ask), Arc::new(TestHost::new(true))).with_workers(workers.clone());
        // Reserve the slot before testing the saturated path. Other tests cover a worker
        // retaining its slot after timeout. A 50 ms race to start one made this test flaky.
        let held = workers.enter(|| false).unwrap();
        let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let r2 = ran.clone();
        let next = wait_for_work(&ctx, Some(100), move |_| r2.store(true, std::sync::atomic::Ordering::SeqCst)).unwrap();
        assert!(matches!(next, Wait::TimedOut { wrote: false }));
        let stopped = Cancel::new();
        stopped.cancel();
        let mut c = ctx.clone();
        c.signal = stopped;
        assert!(matches!(wait_for_work(&c, None, |_| ()).unwrap(), Wait::Stopped { wrote: false }));
        assert!(!ran.load(std::sync::atomic::Ordering::SeqCst), "no second worker started");
        drop(held);
        eventually("the slot frees", || workers.live() == 0);
        assert!(matches!(wait_for_work(&ctx, Some(1000), |_| 7).unwrap(), Wait::Done(7, false)));
    }

    #[test]
    fn a_write_cut_short_after_it_landed_is_outcome_unknown() {
        // Stop comes while the first of two writes is answered: the write returns at once, the
        // next one is refused, and the worker's own "Stopped" must not be the answer.
        let store = fake::store();
        let cancel = Cancel::new();
        let stop = cancel.clone();
        store.on_request(move |calls| {
            if calls[0][0] == "Email/set" {
                stop.cancel();
            }
        });
        let client = store.client("a");
        let mut session = client.session.clone();
        session["capabilities"]["urn:ietf:params:jmap:core"] = json!({"maxObjectsInSet": 1});
        client.set_live_session(session);
        let mail = fake::TestMail::new(vec![mail::Login::with_id(fake::LOGIN, client)], vec![]);
        let workers = Workers::new(4);
        let ctx = Ctx::new(&settings(true, Actions::Auto), Arc::new(TestHost::new(true)), Arc::new(mail), cancel).with_workers(workers.clone());
        let run = find("mark_messages").unwrap();
        let args = json!({"ids": [fake::message("M1"), fake::message("M2")], "read": true});
        let out = run_limited(run, Risk::Change, run.run.unwrap(), args.clone(), &ctx).unwrap();
        assert_eq!(out, Outcome::error(OUTCOME_UNKNOWN));
        eventually("the worker ends", || workers.live() == 0);
        assert_eq!(store.calls("Email/set").len(), 1, "the second write was not sent");
        assert_eq!(store.email_of("a", "M1")["keywords"]["$seen"], true);
        // the worker's own answer, with the flag the runner maps
        let c2 = Ctx::new(&settings(true, Actions::Auto), Arc::new(TestHost::new(true)), Arc::new(fake::mail(&fake::store(), vec![])), Cancel::new())
            .with_workers(workers.clone());
        let w = wait_for_work(&c2, Some(1000), |c| {
            c.begin(true).unwrap();
            Err::<(), String>(STOPPED.into())
        }).unwrap();
        assert!(matches!(w, Wait::Done(Err(_), true)));
    }

    #[test]
    fn a_worker_that_dies_after_a_write_is_outcome_unknown() {
        fn dies(_: &Value, ctx: &Ctx) -> Result<Outcome, String> {
            ctx.begin(true)?;
            panic!("the worker dies after starting a change (expected in this test)");
        }
        fn dies_early(_: &Value, _: &Ctx) -> Result<Outcome, String> {
            panic!("the worker dies before any change (expected in this test)");
        }
        let workers = Workers::new(4);
        let ctx = ctx(&settings(true, Actions::Auto), Arc::new(TestHost::new(true))).with_workers(workers.clone());
        let tool = quick("create_tag", 2000);
        assert_eq!(run_limited(&tool, Risk::Change, dies, json!({}), &ctx).unwrap(), Outcome::error(OUTCOME_UNKNOWN));
        assert_eq!(run_limited(&tool, Risk::Change, dies_early, json!({}), &ctx), Err("The tool worker ended without a result.".into()));
        eventually("the slots free", || workers.live() == 0);
    }

    #[test]
    fn adding_a_login_keeps_a_call_on_another_login_alive() {
        let store = fake::store();
        let other = fake::Store::new().account("a", "Other");
        let mail = Arc::new(mail::MailStore::new(vec![mail::Login::with_id(fake::LOGIN, store.client("a"))], vec![]));
        let before = mail::Mail::logins(mail.as_ref())[0].clone();
        let ctx = Ctx::new(&settings(true, Actions::Auto), Arc::new(TestHost::new(true)), mail.clone(), Cancel::new())
            .with_workers(Workers::new(4));
        let prepared = prepared_delete(&ctx);
        let (m, s, o) = (mail.clone(), store.clone(), other.clone());
        store.on_request(move |calls| {
            if calls[0][0] == "Email/get" {
                // the user adds an account while the delete runs: l1 is listed again, unchanged
                m.set_logins(vec![mail::Login::with_id(fake::LOGIN, s.client("a")), mail::Login::with_id("l2", o.client("a"))]);
            }
        });
        let run = find("delete_messages").unwrap();
        let r = run_limited(run, Risk::Confirm, run.run.unwrap(), prepared, &ctx);
        assert_eq!(r, Ok(Outcome::ok("Deleted permanently.")));
        let after = mail::Mail::logins(mail.as_ref());
        assert_eq!(after.len(), 2);
        assert!(Arc::ptr_eq(&before, &after[0]), "an unchanged login keeps its identity");
        assert!(mail::Mail::is_live(mail.as_ref(), &before));
        // a login whose server or user changed is a new login
        let moved = fake::Store::new().account("a", "Moved");
        let mut client = moved.client("a");
        client.base = "https://other.example.test".into();
        mail.set_logins(vec![mail::Login::with_id("new-login-uuid", client)]);
        assert!(!mail::Mail::is_live(mail.as_ref(), &before));
    }

    #[test]
    fn a_login_signed_out_mid_call_sends_nothing_more() {
        // finding: the login resolved at the start of a call stayed usable after sign-out
        let store = fake::store();
        let mail = Arc::new(fake::mail(&store, vec![]));
        let ctx = Ctx::new(&settings(true, Actions::Auto), Arc::new(TestHost::new(true)), mail.clone(), Cancel::new());
        let prepared = prepared_delete(&ctx);
        let m = mail.clone();
        store.on_request(move |calls| {
            if calls[0][0] == "Email/get" {
                m.sign_out(fake::LOGIN);
            }
        });
        let run = find("delete_messages").unwrap();
        let r = run_limited(run, Risk::Confirm, run.run.unwrap(), prepared, &ctx);
        assert_eq!(r, Err(LOGGED_OUT.into()));
        assert!(store.calls("Email/set").is_empty(), "the signed-out login wrote");
        // the next call does not find the message's login at all
        assert!(run_tool(&delete_permanently(), &ctx).unwrap_err().starts_with("No message M1"));
        assert!(store.calls("Email/set").is_empty());
    }

    #[test]
    fn a_new_sign_in_under_the_same_id_is_not_the_old_login() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let store = fake::store();
        let mail = Arc::new(fake::mail(&store, vec![]));
        let ctx = Ctx::new(&settings(true, Actions::Auto), Arc::new(TestHost::new(true)), mail.clone(), Cancel::new());
        let prepared = prepared_delete(&ctx);
        let (m, s) = (mail.clone(), store.clone());
        let signed_in_again = AtomicBool::new(false);
        store.on_request(move |calls| {
            if calls[0][0] == "Email/get" && !signed_in_again.swap(true, Ordering::SeqCst) {
                m.sign_out(fake::LOGIN);
                m.sign_in(mail::Login::with_id(fake::LOGIN, s.client("a")));
            }
        });
        let run = find("delete_messages").unwrap();
        let r = run_limited(run, Risk::Confirm, run.run.unwrap(), prepared, &ctx);
        assert_eq!(r, Err(LOGGED_OUT.into()));
        assert!(store.calls("Email/set").is_empty());
        // a call that starts after the new sign-in uses it
        assert_eq!(run_tool(&delete_permanently(), &ctx).unwrap(),
            fake::with_deleted_source("M1"));
    }

    #[test]
    fn an_invalidated_context_sends_nothing_more() {
        let store = fake::store();
        let ctx = Ctx::new(&settings(true, Actions::Auto), Arc::new(TestHost::new(true)), Arc::new(fake::mail(&store, vec![])), Cancel::new());
        let prepared = prepared_delete(&ctx);
        let held = std::sync::Mutex::new(ctx.clone());
        store.on_request(move |calls| {
            if calls[0][0] == "Email/get" {
                held.lock().unwrap().invalidate();
            }
        });
        let run = find("delete_messages").unwrap();
        let r = run_limited(run, Risk::Confirm, run.run.unwrap(), prepared, &ctx);
        assert_eq!(r, Err(LOGGED_OUT.into()));
        assert!(store.calls("Email/set").is_empty());
        let before = store.requests().len();
        assert_eq!(run_tool(&call("list_tags", json!({})), &ctx).unwrap(), Outcome::error(LOGGED_OUT));
        assert_eq!(run_tool(&delete_permanently(), &ctx).unwrap(), Outcome::error(LOGGED_OUT));
        assert_eq!(store.requests().len(), before, "no request after invalidation");
    }
}
