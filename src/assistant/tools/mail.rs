//! The mail tools (docs/AI-ASSISTANT-SPEC.md 5.4 reading, 5.5 changing) over JMAP.
//!
//! A message is named by three ids — the assistant's own id for its login, the server's account
//! id and the email id — because an email id is unique only within its account and an account id
//! only within its server (2.0, [`MessageRef`]). The tools take those three from the model and
//! refuse a message whose login is not one of the current logins.
use crate::assistant::context::{self, MessageRef};
use crate::assistant::tools::{bool_, int_, json, obj, str_, str_list, Ctx, Outcome, Risk, Tool, LOGGED_OUT, MAX_IDS, MAX_RESULT};
use crate::jmap::Client;
use crate::tags::TagDef;
use serde_json::{Map, Value};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- the mail the tools work on

/// One login the assistant may use: mdmail's own id for it (2.0) and its JMAP client.
pub struct Login {
    pub id: String,
    pub client: Client,
    generation: u64,
    /// The assistant's requests on this login go out one at a time, and the wait for a turn
    /// ends with Stop and the deadline. A worker stuck in a transport call that cannot be
    /// interrupted then holds this, not more and more of the client's own request slots.
    queue: Queue,
}

impl Login {
    /// The stable ID assigned to the verified login.
    pub fn id_for(client: &Client) -> String {
        client.login_key().to_owned()
    }

    pub fn new(client: Client) -> Login {
        let id = Login::id_for(&client);
        Login::with_id(id, client)
    }

    /// A login under a given id (tests, and a host that already knows it).
    pub fn with_id(id: impl Into<String>, client: Client) -> Login {
        static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Login {
            id: id.into(), client, queue: Queue::default(),
            generation: GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        }
    }
}

/// See [`Login::queue`].
#[derive(Default)]
struct Queue {
    busy: Mutex<bool>,
    free: Condvar,
}

struct Turn<'a>(&'a Queue);

impl Queue {
    fn enter(&self, ctx: &Ctx) -> Result<Turn<'_>, String> {
        let mut busy: MutexGuard<'_, bool> = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        while *busy {
            ctx.checkpoint()?;
            busy = self.free.wait_timeout(busy, Duration::from_millis(20)).unwrap_or_else(|e| e.into_inner()).0;
        }
        *busy = true;
        Ok(Turn(self))
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        *self.0.busy.lock().unwrap_or_else(|e| e.into_inner()) = false;
        self.0.free.notify_one();
    }
}

/// What the tools need from the app: the logins it has now, and the user's tags.
pub trait Mail: Send + Sync + 'static {
    /// Every login the assistant may use now: the live registry, asked again before every
    /// request. A message whose login is not one of these is refused (a login the user signed
    /// out of is not a dead id to be trusted).
    fn logins(&self) -> Vec<Arc<Login>>;
    fn active_login(&self) -> Result<Arc<Login>, String> {
        self.logins().into_iter().next().ok_or_else(|| LOGGED_OUT.into())
    }
    /// Whether this very login (not just one with its id: a new sign-in is a new login) is
    /// still signed in.
    fn is_live(&self, login: &Arc<Login>) -> bool {
        self.logins().iter().any(|l| Arc::ptr_eq(l, login))
    }
    /// The selected account's PC-local notes.
    fn memories(&self) -> Result<Vec<String>, String> { Ok(vec![]) }
    fn remember(&self, _note: &str) -> Result<(), String> { Err("Memory is unavailable here.".into()) }

    /// Settings the assistant may change on this profile.
    fn setting(&self, _key: &str) -> Result<Value, String> { Err("This setting is unavailable here.".into()) }
    fn change_setting(&self, _key: &str, _old: &Value, _new: &Value) -> Result<(), String> {
        Err("This setting is unavailable here.".into())
    }
    /// The user's tags: key, name, colour.
    fn tags(&self) -> Vec<TagDef>;
    fn tags_for(&self, _login: &str) -> Vec<TagDef> { self.tags() }
    /// Create a tag; returns its key (its id).
    fn create_tag(&self, name: &str, color: &str) -> Result<String, String>;
    /// Change the active login's tag list in one read-modify-write; nothing is saved when `edit`
    /// fails. Returns `edit`'s text.
    fn edit_tags(&self, _edit: &mut dyn FnMut(&mut Vec<TagDef>) -> Result<String, String>) -> Result<String, String> {
        Err("Tags cannot be changed here.".into())
    }
    /// The active login's saved searches (the search box's list).
    fn saved_searches(&self) -> Result<Vec<crate::saved_searches::Saved>, String> { Err(LOCAL_UNAVAILABLE.into()) }
    fn add_saved_search(&self, _name: &str, _query: &str) -> Result<(), String> { Err(LOCAL_UNAVAILABLE.into()) }
    /// `Ok(false)`: it was already gone.
    fn remove_saved_search(&self, _id: &str) -> Result<bool, String> { Err(LOCAL_UNAVAILABLE.into()) }
    /// The senders whose remote images load (Settings > Trusted senders), for the active login.
    fn trusted_senders(&self) -> Result<Vec<String>, String> { Err(LOCAL_UNAVAILABLE.into()) }
    /// Trust a sender as the reader's Trust sender does; returns what happened.
    fn trust_sender(&self, _address: &str) -> Result<String, String> { Err(LOCAL_UNAVAILABLE.into()) }
    fn untrust_sender(&self, _address: &str) -> Result<(), String> { Err(LOCAL_UNAVAILABLE.into()) }
    /// Mute or unmute a folder's new-mail notifications (`scope`: `Client::account_scope`).
    fn mute_folder(&self, _scope: &str, _folder: &str, _muted: bool) -> Result<(), String> { Err(LOCAL_UNAVAILABLE.into()) }
    /// Whether Settings > Hide unsubscribed folders is on.
    fn hides_unsubscribed(&self) -> bool { false }
    /// A folder's subscription changed at the server: the sidebar shows it at once.
    fn folder_subscribed(&self, _login: &str, _account: &str, _folder: &str, _on: bool) {}
}

/// What the local-settings tools answer where the app's settings are not reachable.
pub const LOCAL_UNAVAILABLE: &str = "This is unavailable here.";

/// The app's own [`Mail`]: the logins it was built with and the tag list it keeps, saved through
/// the callback the app gives it (the settings writer, in M12).
pub struct MailStore {
    logins: RwLock<Vec<Arc<Login>>>,
    tags: Mutex<Vec<TagDef>>,
    save: Option<Arc<dyn Fn(&[TagDef]) -> Result<(), String> + Send + Sync>>,
}

impl MailStore {
    pub fn new(logins: Vec<Login>, tags: Vec<TagDef>) -> MailStore {
        MailStore { logins: RwLock::new(logins.into_iter().map(Arc::new).collect()), tags: Mutex::new(tags), save: None }
    }

    /// The user signed out of a login: no further request of a running call uses it.
    pub fn sign_out(&self, id: &str) {
        self.logins.write().unwrap_or_else(|e| e.into_inner()).retain(|l| l.id != id);
    }

    /// The logins changed (a sign-in, a new account list): replaces them all. A login listed
    /// again with the same LoginId keeps its identity, so a call running on it goes
    /// on; any other is new, and calls on the one it replaces stop at their next request.
    pub fn set_logins(&self, logins: Vec<Login>) {
        let mut list = self.logins.write().unwrap_or_else(|e| e.into_inner());
        let next = logins
            .into_iter()
            .map(|l| {
                list.iter()
                    .find(|o| o.id == l.id)
                    .cloned()
                    .unwrap_or_else(|| Arc::new(l))
            })
            .collect();
        *list = next;
    }

    /// Save the tags through this (the settings writer) whenever one is made.
    pub fn with_saver(mut self, save: Arc<dyn Fn(&[TagDef]) -> Result<(), String> + Send + Sync>) -> MailStore {
        self.save = Some(save);
        self
    }
}

impl Mail for MailStore {
    fn logins(&self) -> Vec<Arc<Login>> {
        self.logins.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn tags(&self) -> Vec<TagDef> {
        self.tags.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn create_tag(&self, name: &str, color: &str) -> Result<String, String> {
        let mut defs = self.tags.lock().unwrap_or_else(|e| e.into_inner());
        let key = new_tag(&mut defs, name, color)?;
        if let Some(save) = &self.save {
            if let Err(e) = save(&defs) {
                defs.retain(|d| d.id != key); // not saved, not there
                return Err(e);
            }
        }
        Ok(key)
    }

    fn edit_tags(&self, edit: &mut dyn FnMut(&mut Vec<TagDef>) -> Result<String, String>) -> Result<String, String> {
        let mut defs = self.tags.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = defs.clone();
        let done = edit(&mut next)?;
        if let Some(save) = &self.save { save(&next)?; }
        *defs = next;
        Ok(done)
    }
}

/// `create_tag`: the key of a tag name — lowercased, every run of anything but a-z and 0-9 as one
/// `_`, the ends trimmed of `_`; `tag<timestamp>` when nothing is left.
pub fn tag_key(name: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
            gap = false;
        } else if !gap {
            out.push('_');
            gap = true;
        }
    }
    let key = out.trim_matches('_').to_string();
    if key.is_empty() {
        format!("tag{}", chrono::Utc::now().timestamp_millis())
    } else {
        key
    }
}

/// Adds a tag to `defs` and returns its key. A tag of that name (or key) is already there: an error,
/// as creating it twice would only fail on the server too.
pub fn new_tag(defs: &mut Vec<TagDef>, name: &str, color: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the tag a name.".into());
    }
    let key = tag_key(name);
    if !crate::jmap::valid_keyword(&format!("$label:{key}")) {
        return Err("The tag name makes a key that is too long.".into());
    }
    if defs.iter().any(|d| d.id.eq_ignore_ascii_case(&key) || d.label.to_lowercase() == name.to_lowercase()) {
        return Err(format!("A tag called \"{name}\" is already there."));
    }
    defs.push(TagDef { id: key.clone(), label: name.to_string(), color: color.to_string() });
    Ok(key)
}

// ---------------------------------------------------------------- accounts and folders

/// The login’s primary mail account and any explicitly personal mail accounts.
pub fn accounts_of(client: &Client) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(a) = client.session["accounts"].as_object() {
        let mut ids: Vec<String> = a
            .iter()
            .filter(|(id, v)| (id.as_str() == client.account || v["isPersonal"] == true)
                && v["accountCapabilities"]["urn:ietf:params:jmap:mail"].is_object())
            .map(|(k, _)| k.clone())
            .collect();
        ids.sort();
        if ids.iter().any(|i| i == &client.account) {
            ids.retain(|i| i != &client.account);
            out.push(client.account.clone());
        }
        out.extend(ids);
    }
    if out.is_empty() {
        out.push(client.account.clone());
    }
    out
}

/// An account's name from the session, or its id when the session does not name it.
pub fn account_name(client: &Client, account: &str) -> String {
    client.session["accounts"][account]["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or(account).to_string()
}

/// A folder (a JMAP `Mailbox`) with the login and account it belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub login: String,
    pub account: String,
    pub account_name: String,
    pub id: String,
    pub name: String,
    /// `/Parent/Child`, as Thunderbird writes a folder's path
    pub path: String,
    pub role: String,
    parent: Option<String>,
}

/// The folder list, kept for 60 s as the extension's is (5.3), cleared after a folder change.
#[derive(Default)]
pub struct FolderCache(Mutex<(u64, Option<(Instant, Vec<Folder>)>)>);

impl FolderCache {
    pub fn new() -> FolderCache {
        FolderCache::default()
    }

    pub fn clear(&self) {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.0 += 1;
        guard.1 = None;
    }

    /// Every folder of every login and account, loaded again when the copy is older than 60 s.
    pub fn get(&self, ctx: &Ctx) -> Result<Vec<Folder>, String> {
        let generation = {
            let guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, list)) = guard.1.as_ref().filter(|(at, _)| at.elapsed() < Duration::from_secs(60)) {
                return Ok(list.clone());
            }
            guard.0
        };
        let list = load_folders(ctx)?;
        ctx.checkpoint()?;
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if guard.0 == generation {
            guard.1 = Some((Instant::now(), list.clone()));
        }
        Ok(list)
    }
}

fn load_folders(ctx: &Ctx) -> Result<Vec<Folder>, String> {
    let mut out = Vec::new();
    for login in ctx.mail.logins() {
        for account in accounts_of(&login.client) {
            let t = Target { login: login.id.clone(), account: account.clone(), client: login.client.scoped(&account), source: login.clone() };
            let list = t.send(ctx, false, || t.client.mailboxes())?;
            let name = account_name(&login.client, &account);
            for m in &list {
                let Some(id) = m["id"].as_str() else { continue };
                out.push(Folder {
                    login: login.id.clone(),
                    account: account.clone(),
                    account_name: name.clone(),
                    id: id.to_string(),
                    name: m["name"].as_str().unwrap_or("").to_string(),
                    path: context::mailbox_path(&list, id).unwrap_or_default(),
                    role: m["role"].as_str().unwrap_or("").to_string(),
                    parent: m["parentId"].as_str().map(str::to_owned),
                });
            }
        }
    }
    Ok(out)
}

/// `findFolder` (lib/mail.js:206): exact id; path equal to the spec or `/`+spec; name
/// (case-insensitive); the `Account/path` forms; a path ending in `/`+spec. The first match in the
/// list order wins.
pub fn find_folder<'a>(folders: &'a [Folder], spec: &str) -> Option<&'a Folder> {
    let spec = spec.trim();
    if spec.is_empty() {
        return None;
    }
    let want = spec.trim_matches('/').to_lowercase();
    let mut best: Option<(u8, &Folder)> = None;
    for f in folders {
        let score = folder_score(f, spec, &want);
        if let Some(s) = score {
            if best.as_ref().is_none_or(|(b, _)| s < *b) {
                best = Some((s, f));
            }
        }
    }
    best.map(|(_, f)| f)
}

fn folder_score(f: &Folder, spec: &str, want: &str) -> Option<u8> {
    if f.id == spec {
        return Some(0);
    }
    if f.path == spec || f.path == format!("/{spec}") {
        return Some(1);
    }
    if f.name.to_lowercase() == want {
        return Some(2);
    }
    // `Account/path`: the account's name, then the path inside it
    let account = f.account_name.trim().to_lowercase();
    if !account.is_empty() {
        if let Some(rest) = want.strip_prefix(&format!("{account}/")) {
            let rest = rest.trim_matches('/');
            if f.path.trim_matches('/').to_lowercase() == rest || f.path.trim_matches('/').to_lowercase().ends_with(&format!("/{rest}")) {
                return Some(3);
            }
        }
    }
    if f.path.to_lowercase().ends_with(&format!("/{want}")) {
        return Some(4);
    }
    None
}

/// `folderOrThrow`: `No folder called "${spec}". Use list_folders.`
pub fn folder_or_throw<'a>(folders: &'a [Folder], spec: &str) -> Result<&'a Folder, String> {
    find_folder(folders, spec).ok_or_else(|| format!("No folder called \"{spec}\". Use list_folders."))
}

/// The folder a message is in (its first mailbox), for its path and name.
pub fn folder_of<'a>(m: &Value, folders: &'a [Folder], login: &str, account: &str) -> Option<&'a Folder> {
    let ids = m["mailboxIds"].as_object()?;
    let first = ids.iter().find(|(_, v)| v.as_bool() == Some(true)).map(|(k, _)| k.as_str())?;
    folders.iter().find(|f| f.login == login && f.account == account && f.id == first)
}

// ---------------------------------------------------------------- resolving a message

/// One message as a tool works on it: the three ids of its `<email>` tag.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct MessageId {
    pub login: String,
    pub account: String,
    pub id: String,
}

pub(crate) fn message_links_off(message: &Value) -> Option<bool> {
    if message["keywords"]["$phishing"] == true { return Some(true); }
    if message["__unknownBodyPolicy"] == true { return None; }
    match message["keywords"].as_object()?.get("$phishing") {
        None | Some(Value::Bool(false)) => Some(false),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FoundMessage {
    pub message: MessageId,
    pub header: Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftTarget {
    pub message: MessageId,
    pub subject: String,
    pub sender: String,
    pub account_name: String,
    pub forward: bool,
}

impl DraftTarget {
    pub fn verified(message: MessageId, original: &Value, client: &Client, forward: bool) -> Option<Self> {
        if original["id"] != message.id || client.account != message.account { return None; }
        let name = client.session["accounts"][&message.account]["name"].as_str()
            .filter(|s| !s.trim().is_empty()).unwrap_or(&client.username);
        Some(Self {
            message, forward,
            subject: original["subject"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or("(no subject)").into(),
            sender: context::addresses(&original["from"]).join(", "),
            account_name: name.into(),
        })
    }
}

impl MessageId {
    pub fn message(&self) -> MessageRef<'_> {
        MessageRef { login: &self.login, account: &self.account, id: &self.id }
    }
}

/// A login and account a message is in, with a client scoped to that account.
pub struct Target {
    pub login: String,
    pub account: String,
    pub client: Client,
    /// the login this was resolved from, checked against the live registry before each request
    source: Arc<Login>,
}

impl Target {
    pub(super) fn generation(&self) -> u64 { self.source.generation }

    pub(super) fn for_account(login: Arc<Login>, account: &str) -> Self {
        Self { login: login.id.clone(), account: account.to_owned(), client: login.client.scoped(account), source: login }
    }

    /// Every request to the server goes through here: the login's turn (a wait Stop and the
    /// deadline end), the live registry (a login signed out since is refused), then
    /// [`Ctx::begin`], which records a change as sent. A read's answer is followed by a
    /// checkpoint; a write's is not, so a change that landed is not turned into "Stopped" here.
    pub(super) fn send<T>(&self, ctx: &Ctx, write: bool, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let turn = self.source.queue.enter(ctx)?;
        if !ctx.mail.is_live(&self.source) {
            return Err(LOGGED_OUT.into());
        }
        ctx.begin(write)?;
        let out = super::mail_observer::scoped(ctx, self, || f().inspect_err(|error| {
            super::mail_observer::problem(&self.client, &Value::String(error.clone()));
        }));
        drop(turn);
        let out = out?;
        if !write {
            ctx.checkpoint()?;
        }
        Ok(out)
    }

    /// A shared writer with several requests, each observed by the same stop and login guard.
    pub(super) fn guarded<T>(&self, ctx: &Ctx, work: impl FnOnce(&dyn Fn(bool) -> Result<(), String>) -> Result<T, String>) -> Result<T, String> {
        let _turn = self.source.queue.enter(ctx)?;
        super::mail_observer::scoped(ctx, self, || work(&|write| {
            if !ctx.mail.is_live(&self.source) { return Err(LOGGED_OUT.into()); }
            ctx.begin(write)
        }))
    }

    /// One JMAP method per dispatch, with a checkpoint between requests. Do not put a multi-call
    /// write helper behind this check: it could start a second request after the deadline.
    pub(super) fn request(&self, ctx: &Ctx, method: &str, mut args: Value) -> Result<Value, String> {
        args["accountId"] = json!(self.account);
        let r = self.send(ctx, method.ends_with("/set"), || self.client.call(json!([[method, args, "m"]])))?;
        let result = r.into_iter().next().filter(|v| v[0] == method).map(|v| v[1].clone())
            .ok_or("The server returned no result for the mail request.")?;
        Ok(result)
    }

    pub(super) fn get(&self, ctx: &Ctx, method: &str, args: Value) -> Result<Vec<Value>, String> {
        self.request(ctx, method, args)?["list"].as_array().cloned()
            .ok_or_else(|| "The server returned no list for the mail request.".into())
    }

    pub(super) fn mail_content(&self, ctx: &Ctx, mut args: Value) -> Result<Vec<Value>, String> {
        if let Some(properties) = args["properties"].as_array_mut() {
            if !properties.iter().any(|property| property == "keywords") { properties.push(json!("keywords")); }
        }
        self.get(ctx, "Email/get", args)
    }

    pub(super) fn email_body(&self, ctx: &Ctx, id: &str) -> Result<Value, String> {
        self.send(ctx, false, || self.client.email_body(id))
    }

}

fn truncate_blob(text: String, budget: usize) -> String {
    let count = text.chars().count();
    let mut cut = budget.min(count);
    loop {
        let omitted = count - cut;
        let note = if omitted == 0 { String::new() } else { format!("\n… (cut off, {omitted} more characters)") };
        let limit = budget.saturating_sub(note.chars().count());
        let safe = super::super::redact::safe_prefix(&text, limit).chars().count();
        if cut == safe { return format!("{}{note}", super::super::redact::safe_prefix(&text, cut)); }
        cut = cut.min(safe);
    }
}

/// Resolves a [`MessageRef`] by all three of its ids: the login must be a current login, the
/// account one of that login's, and the message is then looked up by its email id.
pub fn resolve(mail: &dyn Mail, r: MessageRef<'_>) -> Result<Target, String> {
    let login = mail.logins().into_iter().find(|l| l.id == r.login).ok_or_else(|| gone(r))?;
    if !accounts_of(&login.client).iter().any(|a| a == r.account) {
        return Err(gone(r));
    }
    Ok(Target { login: login.id.clone(), account: r.account.to_string(), client: login.client.scoped(r.account), source: login })
}

/// The answer to a message whose login, account or email id is not there (any more).
pub fn gone(r: MessageRef<'_>) -> String {
    format!("No message {} in account {}. Use search_mail or list_messages to find it again.", r.id, r.account)
}

pub(super) fn open_context(ctx: &Ctx, id: &MessageId) -> Result<String, String> {
    let target = resolve(&*ctx.mail, id.message())?;
    let raw = target.email_body(ctx, &id.id)?;
    let boxes = target.send(ctx, false, || target.client.mailboxes())?;
    let path = raw["mailboxIds"].as_object().into_iter().flat_map(|m| m.keys())
        .find_map(|key| context::mailbox_path(&boxes, key));
    Ok(context::message_for_model(&raw, id.message(), path.as_deref(), &ctx.settings.provider_redactor()))
}

pub(super) fn link_verdicts(ctx: &Ctx, messages: Vec<MessageId>, threads: std::collections::HashSet<MessageId>) -> super::MailSources {
    let mut groups = std::collections::BTreeMap::<_, (Vec<_>, Vec<_>)>::new();
    for message in messages {
        groups.entry((message.login, message.account)).or_default().0.push(message.id);
    }
    for thread in threads {
        groups.entry((thread.login, thread.account)).or_default().1.push(thread.id);
    }
    std::thread::scope(|scope| {
        let jobs: Vec<_> = groups.into_iter().map(|((login, account), (mut ids, threads))| {
            scope.spawn(move || {
                let target = target_of(ctx.mail.as_ref(), &login, &account).ok();
                let identity = |id: &str| MessageId { login: login.clone(), account: account.clone(), id: id.into() };
                let read = |method, ids: &[String], properties: &[&str]| {
                    let target = target.as_ref()?;
                    if !ctx.mail.is_live(&target.source) { return None; }
                    let responses = target.client.call(json!([[method, {
                        "accountId": account, "ids": ids, "properties": properties
                    }, "verify"]])).ok()?;
                    if !ctx.mail.is_live(&target.source) { return None; }
                    responses.into_iter().find(|r| r[0] == method && r[2] == "verify" && r[1]["accountId"] == account)
                };
                let batch_size = target.as_ref().map_or(1, |target| target.client.max_get().max(1));
                let missing = |response: &Value, id: &str| response[1]["notFound"].as_array()
                    .is_some_and(|missing| missing.iter().any(|entry| entry == id));
                for batch in threads.chunks(batch_size) {
                    if ctx.checkpoint().is_err() { break; }
                    let Some(response) = read("Thread/get", batch, &["id", "emailIds"]) else { continue; };
                    let mut resolved = super::MailSources::default();
                    for id in batch {
                        if let Some(members) = response[1]["list"].as_array().into_iter().flatten()
                            .find(|thread| thread["id"] == *id).and_then(|thread| thread["emailIds"].as_array()) {
                            for member in members.iter().filter_map(Value::as_str) {
                                ids.push(member.to_owned());
                                resolved.ids.push(identity(member));
                            }
                            resolved.threads.insert(identity(id));
                        } else if missing(&response, id) {
                            resolved.threads.insert(identity(id));
                        }
                    }
                    ctx.record_mail_read(resolved);
                }
                ids.sort_unstable();
                ids.dedup();
                for batch in ids.chunks(batch_size) {
                    if ctx.checkpoint().is_err() { break; }
                    let response = read("Email/get", batch, &["keywords"]);
                    let list = response.as_ref().and_then(|response| response[1]["list"].as_array());
                    let mut absent = std::collections::HashSet::new();
                    let observations = batch.iter().filter_map(|id| {
                        let mut found = list.into_iter().flatten().filter(|message| message["id"] == *id);
                        let first = found.next();
                        if first.is_none() && response.as_ref().is_some_and(|response| missing(response, id)) {
                            absent.insert(identity(id));
                            return None;
                        }
                        let first = first.and_then(message_links_off);
                        let verdict = match found.next() {
                            None => first,
                            Some(next) if first == Some(true) || message_links_off(next) == Some(true)
                                || found.any(|message| message_links_off(message) == Some(true)) => Some(true),
                            Some(_) => None,
                        };
                        Some((identity(id), verdict))
                    }).collect();
                    crate::assistant::draft_origins::prune(&absent);
                    ctx.record_mail_read(super::MailSources { messages: observations, absent, ..Default::default() });
                }
            })
        }).collect();
        for job in jobs { let _ = job.join(); }
    });
    ctx.mail_reads.lock().unwrap_or_else(|error| error.into_inner()).clone()
}

pub(super) fn target_of(mail: &dyn Mail, login: &str, account: &str) -> Result<Target, String> {
    let l = mail.logins().into_iter().find(|l| l.id == login && accounts_of(&l.client).iter().any(|a| a == account))
        .ok_or_else(|| LOGGED_OUT.to_string())?;
    Ok(Target { login: l.id.clone(), account: account.to_string(), client: l.client.scoped(account), source: l })
}

// ---------------------------------------------------------------- the tool table (5.4, 5.5)

/// The `ids` parameter: the three ids of each message.
pub fn ids_schema() -> Value {
    json!({
        "type": "array",
        "items": ref_schema(),
        "description": "Messages from search_mail or list_messages, or the open message's <email> tag: its id, account and login."
    })
}

/// One message's three ids.
pub fn ref_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": str_("The message id."),
            "account": str_("The account id."),
            "login": str_("The login id.")
        },
        "required": ["id", "account", "login"]
    })
}

/// The tools of 5.4 and 5.5, in the spec's order.
pub fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "search_mail",
            description: "Search the user's mail in all accounts. Returns up to `limit` messages, newest first, with ids for read_message and actions. Combine fields to narrow down.",
            parameters: obj(
                json!({
                    "text": str_("Words anywhere: subject, body or sender."),
                    "body": str_("Words in the body only."),
                    "from": str_("Part of the sender's name or address."),
                    "to": str_("Part of a recipient's name or address."),
                    "subject": str_("Part of the subject."),
                    "unread": bool_(""),
                    "flagged": bool_("Starred only."),
                    "pinned": bool_("true = pinned only, false = not pinned."),
                    "hasAttachment": bool_(""),
                    "tag": str_("Tag name or key."),
                    "days": int_("Only the last N days."),
                    "since": str_("ISO date: only on/after."),
                    "before": str_("ISO date: only before."),
                    "folder": str_("Folder name or path, e.g. Inbox or Work/Clients."),
                    "account": str_("Login ID (server from jmap_accounts or login from list_folders)."),
                    "limit": int_("1-100, default 20."),
                }),
                &[],
            ),
            risk: Risk::Read,
            describe: None,
            details: None,
            confirm_label: None,
            run: Some(search_mail),
            timeout_ms: None,
        },
        Tool {
            name: "list_messages",
            description: "List the newest messages in one folder.",
            parameters: obj(json!({"folder": str_("Folder name or path."), "limit": int_("1-100, default 25."), "unreadOnly": bool_("")}), &["folder"]),
            risk: Risk::Read,
            describe: None,
            details: None,
            confirm_label: None,
            run: Some(list_messages),
            timeout_ms: None,
        },
        Tool {
            name: "read_message",
            description: "Read one message: headers, attachment list and text. Set headers=true for all raw headers, raw=true for the full source.",
            parameters: obj(json!({"id": ref_schema(), "headers": bool_(""), "raw": bool_("")}), &["id"]),
            risk: Risk::Read,
            describe: None,
            details: None,
            confirm_label: None,
            run: Some(read_message),
            timeout_ms: None,
        },
        Tool {
            name: "read_attachment",
            description: "Read an attachment of a message. Text-like files (txt, csv, json, xml, ics, vcf, eml, html) are returned as text; others only as name, type and size.",
            parameters: obj(json!({"id": ref_schema(), "name": str_("Attachment file name, or its part name.")}), &["id", "name"]),
            risk: Risk::Read,
            describe: None,
            details: None,
            confirm_label: None,
            run: Some(read_attachment),
            timeout_ms: None,
        },
        Tool {
            name: "list_folders",
            description: "List all mail folders with paths and accounts. counts=true adds total/unread counts (slower).",
            parameters: obj(json!({"counts": bool_(""), "account": str_("")}), &[]),
            risk: Risk::Read,
            describe: None,
            details: None,
            confirm_label: None,
            run: Some(list_folders),
            timeout_ms: None,
        },
        Tool {
            name: "list_accounts",
            description: "List mail accounts (type, e.g. jmap/imap/pop3) and their sending identities.",
            parameters: obj(json!({}), &[]),
            risk: Risk::Read,
            describe: None,
            details: None,
            confirm_label: None,
            run: Some(list_accounts),
            timeout_ms: None,
        },
        Tool {
            name: "list_tags",
            description: "List the message tags (key, name, color).",
            parameters: obj(json!({}), &[]),
            risk: Risk::Read,
            describe: None,
            details: None,
            confirm_label: None,
            run: Some(list_tags),
            timeout_ms: None,
        },
        Tool {
            name: "archive_messages",
            description: "Archive messages.",
            parameters: obj(json!({"ids": ids_schema()}), &["ids"]),
            risk: Risk::Change,
            describe: Some(|a, ctx| Ok(format!("Archive {}", subjects(&message_ids(a)?, ctx)?))),
            details: None,
            confirm_label: None,
            run: Some(archive_messages),
            timeout_ms: None,
        },
        Tool {
            name: "move_messages",
            description: "Move messages to another folder (name or path from list_folders).",
            parameters: obj(json!({"ids": ids_schema(), "folder": str_("")}), &["ids", "folder"]),
            risk: Risk::Change,
            describe: Some(|a, ctx| describe_transfer(a, ctx, "Move")),
            details: None,
            confirm_label: None,
            run: Some(move_messages),
            timeout_ms: None,
        },
        Tool {
            name: "copy_messages",
            description: "Copy messages to another folder. Copying to another account requires approval.",
            parameters: obj(json!({"ids": ids_schema(), "folder": str_("Folder name, path or ID."),
                "destinationLogin": str_("Optional destination Login ID from list_folders."),
                "destinationAccount": str_("Optional JMAP account ID on the destination login (defaults to the source login if omitted).")}), &["ids", "folder"]),
            risk: Risk::Change,
            describe: Some(|a, ctx| describe_transfer(a, ctx, "Copy")),
            details: Some(|a| a["_copyReview"].as_str().map(str::to_owned)),
            confirm_label: None,
            run: Some(copy_messages),
            timeout_ms: None,
        },
        Tool {
            name: "mark_messages",
            description: "Mark messages read/unread, starred, pinned or junk, and add or remove tags. Give only what changes.",
            parameters: obj(
                json!({
                    "ids": ids_schema(),
                    "read": bool_(""),
                    "flagged": bool_("true = starred"),
                    "pinned": bool_("true = pin to the top of the list, false = unpin"),
                    "junk": bool_(""),
                    "addTags": str_list("Tag names or keys to add."),
                    "removeTags": str_list("Tag names or keys to remove."),
                }),
                &["ids"],
            ),
            risk: Risk::Change,
            describe: Some(|a, ctx| describe_mark(a, ctx)),
            details: None,
            confirm_label: None,
            run: Some(mark_messages),
            timeout_ms: None,
        },
        Tool {
            name: "delete_messages",
            description: "Delete messages: to the Trash, or permanently with permanent=true. The user is always asked first. Only when the user asked to delete.",
            parameters: obj(json!({"ids": ids_schema(), "permanent": bool_("Skip the Trash. Cannot be undone.")}), &["ids"]),
            risk: Risk::Confirm,
            describe: Some(describe_delete_messages),
            details: Some(|a| a["_deleteReview"].as_str().map(str::to_owned)),
            confirm_label: Some(|a| Some(if a["permanent"].as_bool() == Some(true) { "Delete permanently".into() } else { "Move to Trash".into() })),
            run: Some(delete_messages),
            timeout_ms: None,
        },
        Tool {
            name: "create_tag",
            description: "Create a new message tag.",
            parameters: obj(json!({"name": str_(""), "color": str_("Hex color like #3366FF.")}), &["name"]),
            risk: Risk::Change,
            describe: Some(|a, _| Ok(format!("Create tag “{}”", str_arg(a, "name")))),
            details: None,
            confirm_label: None,
            run: Some(create_tag),
            timeout_ms: None,
        },
    ]
}

// ---------------------------------------------------------------- arguments

pub(super) fn str_arg<'a>(a: &'a Value, k: &str) -> &'a str {
    a[k].as_str().unwrap_or("").trim()
}

fn int_arg(a: &Value, k: &str) -> Option<i64> {
    a[k].as_i64().or_else(|| a[k].as_str().and_then(|s| s.trim().parse().ok()))
}

fn bool_arg(a: &Value, k: &str) -> Option<bool> {
    a[k].as_bool()
}

pub(super) fn str_list_arg(a: &Value, k: &str) -> Vec<String> {
    a[k].as_array().map(|v| v.iter().filter_map(|x| x.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()).unwrap_or_default()
}

fn limit_arg(a: &Value, default: i64) -> i64 {
    int_arg(a, "limit").unwrap_or(default).clamp(1, 100)
}

/// One message from a single id argument.
pub(crate) fn one_message(a: &Value, k: &str) -> Result<MessageId, String> {
    ref_from(&a[k]).ok_or_else(|| "No message id given.".to_string())
}

fn ref_from(v: &Value) -> Option<MessageId> {
    let id = v["id"].as_str().filter(|s| !s.is_empty())?.to_string();
    let account = v["account"].as_str().filter(|s| !s.is_empty())?.to_string();
    let login = v["login"].as_str().filter(|s| !s.is_empty())?.to_string();
    Some(MessageId { login, account, id })
}

/// `checkIds`: the messages a call names, with the two texts of 5.3.
fn message_ids(a: &Value) -> Result<Vec<MessageId>, String> {
    let list = a["ids"].as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        return Err("No message ids given.".into());
    }
    if list.len() > MAX_IDS {
        return Err("At most 100 messages per call.".into());
    }
    list.iter()
        .map(|v| ref_from(v).ok_or_else(|| "Each message needs id, account and login, as search_mail gives them.".to_string()))
        .collect()
}

/// `subjects(ids)`: up to 4 subjects in curly quotes, then `and N more`.
fn subjects(ids: &[MessageId], ctx: &Ctx) -> Result<String, String> {
    let mut parts = Vec::new();
    for m in ids.iter().take(4) {
        ctx.checkpoint()?;
        let text = match subject_of(m, ctx) {
            Ok(subject) if subject.is_empty() => "“(no subject)”".into(),
            Ok(subject) => format!("“{subject}”"),
            Err(_) => format!("#{}", context::one_line(&m.id)),
        };
        parts.push(text);
    }
    let mut out = parts.join(", ");
    if ids.len() > 4 {
        out = format!("{}, and {} more", out, ids.len() - 4);
    }
    Ok(out)
}

fn subject_of(m: &MessageId, ctx: &Ctx) -> Result<String, String> {
    let t = resolve(ctx.mail.as_ref(), m.message())?;
    let r = t.mail_content(ctx, json!({"ids": [m.id], "properties": ["id", "subject"]}))?;
    r.iter().find(|row| row["id"] == m.id).map(|x| context::one_line(x["subject"].as_str().unwrap_or("")))
        .ok_or_else(|| gone(m.message()))
}

// ---------------------------------------------------------------- reading (5.4)

/// The properties a header summary is made of.
const SUMMARY_PROPERTIES: [&str; 11] =
    ["id", "mailboxIds", "keywords", "sentAt", "receivedAt", "from", "to", "cc", "subject", "size", "hasAttachment"];

fn search_mail(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let limit = limit_arg(a, 20) as usize;
    let account_spec = str_arg(a, "account");
    let folders = ctx.folders.get(ctx)?;
    let in_account = |f: &Folder| ctx.mail.logins().iter().any(|l| l.id == f.login && account_matches(l, account_spec));
    // a folder narrows the search to the one account it belongs to
    if !account_spec.is_empty() && !ctx.mail.logins().iter().any(|l| account_matches(l, account_spec)) {
        return Err(format!("No account called \"{account_spec}\"."));
    }
    let folder = if str_arg(a, "folder").is_empty() {
        None
    } else {
        let eligible: Vec<_> = folders.iter().filter(|f| in_account(f)).cloned().collect();
        Some(folder_or_throw(&eligible, str_arg(a, "folder"))?.clone())
    };

    let mut targets = Vec::new();
    for login in ctx.mail.logins() {
        for account in accounts_of(&login.client) {
            if !account_matches(&login, account_spec) {
                continue;
            }
            if let Some(f) = &folder {
                if f.login != login.id || f.account != account {
                    continue;
                }
            }
            targets.push(target_of(ctx.mail.as_ref(), &login.id, &account)?);
        }
    }
    let mut found = Vec::new();
    let mut tag_error = None;
    let mut searched = false;
    for t in &targets {
        let tags = ctx.mail.tags_for(&t.login);
        if let Some(tag) = non_empty(a, "tag") {
            if let Err(error) = tag_keys(&[tag.to_owned()], &tags) {
                tag_error = Some(error);
                continue;
            }
        }
        let filter = search_filter(a, folder.as_ref(), &folders, &tags)?;
        searched = true;
        let r = t.request(ctx, "Email/query", json!({
            "filter": filter,
            "sort": [{"property": "receivedAt", "isAscending": false}],
            "position": 0,
            "limit": 250,
            "calculateTotal": false
        }))?;
        let ids = query_ids(&r)?;
        found.extend(summaries_of(ctx, t, ids, &folders, &tags)?);
    }
    if let Some(error) = tag_error.filter(|_| !searched) { return Err(error); }
    // newest first across accounts, then the limit
    found.sort_by(|a, b| b.date.cmp(&a.date));
    found.truncate(limit);
    if found.is_empty() {
        return Ok(Outcome::ok("No messages found."));
    }
    let mut outcome = Outcome::ok(json(&Value::Array(found.iter().map(|r| r.summary.clone()).collect())));
    outcome.found = found.into_iter().map(|r| r.found).collect();
    Ok(outcome)
}

pub(super) fn account_matches(login: &Login, spec: &str) -> bool {
    let spec = spec.trim();
    spec.is_empty() || login.id == spec
}

/// The `Email/query` filter of search_mail. With no condition at all the search is the last 30
/// days, as the extension's is.
fn search_filter(a: &Value, folder: Option<&Folder>, folders: &[Folder], tags: &[TagDef]) -> Result<Value, String> {
    let mut f = Map::new();
    let mut conditions = Vec::new();
    for (key, field) in [("text", "text"), ("body", "body"), ("from", "from"), ("to", "to"), ("subject", "subject")] {
        let v = str_arg(a, key);
        if !v.is_empty() {
            f.insert(field.into(), json!(v));
        }
    }
    if let Some(unread) = bool_arg(a, "unread") {
        conditions.push(keyword_filter("$seen", !unread));
    }
    if let Some(flagged) = bool_arg(a, "flagged") {
        conditions.push(keyword_filter("$flagged", flagged));
    }
    if let Some(pinned) = bool_arg(a, "pinned") {
        conditions.push(keyword_filter("$pinned", pinned));
    }
    if let Some(has) = bool_arg(a, "hasAttachment") {
        f.insert("hasAttachment".into(), json!(has));
    }
    if let Some(tag) = non_empty(a, "tag") {
        let key = tag_keys(&[tag.to_string()], tags)?.pop().unwrap_or_default();
        conditions.push(keyword_filter(&format!("$label:{key}"), true));
    }
    if let Some(since) = non_empty(a, "since") {
        f.insert("after".into(), json!(iso_date(since)?));
    } else if let Some(days) = int_arg(a, "days") {
        f.insert("after".into(), json!(days_ago(days)?));
    }
    if let Some(before) = non_empty(a, "before") {
        f.insert("before".into(), json!(iso_date(before)?));
    }
    if let Some(folder) = folder {
        let mut ids = vec![folder.id.as_str()];
        let mut seen = std::collections::HashSet::from([folder.id.as_str()]);
        let mut parents: std::collections::HashMap<&str, Vec<&str>> = Default::default();
        for f in folders.iter().filter(|f| f.login == folder.login && f.account == folder.account) {
            if let Some(parent) = f.parent.as_deref() {
                parents.entry(parent).or_default().push(&f.id);
            }
        }
        let mut i = 0;
        while i < ids.len() {
            if let Some(children) = parents.get(ids[i]) {
                ids.extend(children.iter().copied().filter(|child| seen.insert(*child)));
            }
            i += 1;
        }
        let mut mailboxes: Vec<_> = ids.into_iter().map(|id| json!({"inMailbox": id})).collect();
        conditions.push(if mailboxes.len() == 1 { mailboxes.pop().unwrap() } else { json!({"operator": "OR", "conditions": mailboxes}) });
    }
    if conditions.is_empty() && f.is_empty() && str_arg(a, "account").is_empty() {
        f.insert("after".into(), json!(days_ago(30)?));
    }
    if !f.is_empty() {
        conditions.insert(0, Value::Object(f));
    }
    Ok(match conditions.len() {
        0 => json!({}),
        1 => conditions.pop().unwrap(),
        _ => json!({"operator": "AND", "conditions": conditions}),
    })
}

fn keyword_filter(keyword: &str, set: bool) -> Value {
    if set { json!({"hasKeyword": keyword}) } else { json!({"notKeyword": keyword}) }
}

fn non_empty<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a[k].as_str().map(str::trim).filter(|s| !s.is_empty())
}

/// An ISO date as JMAP wants it: `YYYY-MM-DD` becomes midnight UTC.
pub fn iso_date(d: &str) -> Result<String, String> {
    if let Ok(date) = chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d") {
        return Ok(format!("{date}T00:00:00Z"));
    }
    chrono::DateTime::parse_from_rfc3339(d)
        .map(|t| t.to_utc().to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true))
        .map_err(|_| "Give the date as YYYY-MM-DD or an ISO timestamp with a time zone.".into())
}

fn days_ago(days: i64) -> Result<String, String> {
    chrono::Duration::try_days(days).and_then(|d| chrono::Utc::now().checked_sub_signed(d))
        .filter(|d| days >= 0 && chrono::Datelike::year(d) >= 1)
        .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .ok_or_else(|| "Give a valid non-negative number of days.".into())
}

fn list_messages(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let limit = limit_arg(a, 25) as usize;
    let unread = bool_arg(a, "unreadOnly") == Some(true);
    let folders = ctx.folders.get(ctx)?;
    let folder = folder_or_throw(&folders, str_arg(a, "folder"))?;
    let t = target_of(ctx.mail.as_ref(), &folder.login, &folder.account)?;
    let mut ids: Vec<Value> = Vec::new();
    // the last two weeks, then wider, then all time, stopping once there are enough
    for days in [Some(14i64), Some(90), Some(730), None] {
        let mut filter = Map::new();
        filter.insert("inMailbox".into(), json!(folder.id));
        if let Some(d) = days {
            filter.insert("after".into(), json!(days_ago(d)?));
        }
        if unread {
            filter.insert("notKeyword".into(), json!("$seen"));
        }
        let r = t.request(ctx, "Email/query", json!({
            "filter": filter,
            "sort": [{"property": "receivedAt", "isAscending": false}],
            "position": 0,
            "limit": limit,
            "calculateTotal": false
        }))?;
        ids = query_ids(&r)?.to_vec();
        if ids.len() >= limit {
            break;
        }
    }
    ids.truncate(limit);
    if ids.is_empty() {
        return Ok(Outcome::ok(format!("No messages in {}.", folder.path)));
    }
    let rows = summaries_of(ctx, &t, &ids, &folders, &ctx.mail.tags_for(&t.login))?;
    Ok(Outcome::ok(json(&Value::Array(rows.into_iter().map(|row| row.summary).collect()))))
}

fn query_ids(r: &Value) -> Result<&[Value], String> {
    r["ids"].as_array().map(Vec::as_slice).ok_or_else(|| "The server returned no message ids for the search.".into())
}

struct SummaryRow {
    date: Option<chrono::DateTime<chrono::FixedOffset>>,
    summary: Value,
    found: FoundMessage,
}

/// The header summaries of `ids`, in the order the ids came, each with the date to sort by.
fn summaries_of(ctx: &Ctx, t: &Target, ids: &[Value], folders: &[Folder], tags: &[TagDef]) -> Result<Vec<SummaryRow>, String> {
    let mut rows = Vec::new();
    for chunk in ids.chunks(t.client.max_get()) {
        let list = t.mail_content(ctx, json!({"ids": chunk, "properties": SUMMARY_PROPERTIES}))?;
        let mut by_id: std::collections::HashMap<_, _> = list.into_iter().filter_map(|m| Some((m["id"].as_str()?.to_owned(), m))).collect();
        for id in chunk.iter().filter_map(Value::as_str) {
            let Some(header) = by_id.remove(id) else { continue };
            let date = ["receivedAt", "sentAt"].into_iter().find_map(|key| header[key].as_str()?.parse().ok());
            rows.push(SummaryRow {
                date,
                summary: summary(&header, &t.login, &t.account, folders, tags),
                found: FoundMessage { message: MessageId { login: t.login.clone(), account: t.account.clone(), id: id.into() }, header },
            });
        }
    }
    Ok(rows)
}

/// The header summary of 2.0, with the three ids a tool call needs.
fn summary(m: &Value, login: &str, account: &str, folders: &[Folder], tags: &[TagDef]) -> Value {
    let mut s = Map::new();
    s.insert("id".into(), m["id"].clone());
    s.insert("account".into(), json!(account));
    s.insert("login".into(), json!(login));
    let date = m["sentAt"].as_str().or_else(|| m["receivedAt"].as_str()).unwrap_or("");
    s.insert("date".into(), json!(context::short_date(date)));
    s.insert("from".into(), json!(context::addresses(&m["from"]).join(", ")));
    s.insert("to".into(), json!(context::addresses(&m["to"]).into_iter().take(5).collect::<Vec<_>>()));
    let cc = context::addresses(&m["cc"]);
    if !cc.is_empty() {
        s.insert("cc".into(), json!(cc.into_iter().take(5).collect::<Vec<_>>()));
    }
    s.insert("subject".into(), json!(context::one_line(m["subject"].as_str().unwrap_or(""))));
    if let Some(f) = folder_of(m, folders, login, account) {
        s.insert("folder".into(), json!(f.name));
        s.insert("folderPath".into(), json!(f.path));
    }
    let kw = &m["keywords"];
    s.insert("read".into(), json!(kw["$seen"].as_bool() == Some(true)));
    s.insert("flagged".into(), json!(kw["$flagged"].as_bool() == Some(true)));
    if kw["$pinned"].as_bool() == Some(true) {
        s.insert("pinned".into(), json!(true));
    }
    let labels: Vec<_> = kw.as_object().into_iter().flatten().filter(|(_, v)| **v == true)
        .filter_map(|(k, _)| k.strip_prefix("$label:")).collect();
    if !labels.is_empty() {
        s.insert("tags".into(), json!(labels.into_iter().map(|k| tag_label(k, tags)).collect::<Vec<_>>()));
    }
    Value::Object(s)
}

fn tag_label(key: &str, tags: &[TagDef]) -> String {
    tags.iter().find(|t| t.id.eq_ignore_ascii_case(key)).map(|t| t.label.clone()).unwrap_or_else(|| key.to_string())
}

fn read_message(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let id = one_message(a, "id")?;
    let t = resolve(ctx.mail.as_ref(), id.message())?;
    let raw = bool_arg(a, "raw") == Some(true);
    let headers = bool_arg(a, "headers") == Some(true);
    if raw {
        let m = message_content(ctx, &t, &id, json!({"properties": ["id", "blobId", "subject", "from", "keywords"]}))?;
        let blob = m["blobId"].as_str().filter(|s| !s.is_empty()).ok_or("This message has no source to download.")?;
        let (_, _, source) = super::jmap::inspect_blob(&t, ctx, blob, "message.eml", "message/rfc822", None, super::jmap::BlobRead::Message)?;
        let mut result = Outcome::ok(truncate_blob(source, MAX_RESULT));
        result.draft_target = DraftTarget::verified(id, &m, &t.client, false);
        return Ok(result);
    }
    let mut props: Vec<&str> = context::EMAIL_PROPERTIES.to_vec();
    props.extend(["mailboxIds", "keywords"]);
    if headers {
        props.push("headers");
    }
    let m = message_content(ctx, &t, &id, json!({
        "properties": props,
        "fetchTextBodyValues": true,
        "fetchHTMLBodyValues": true,
        "maxBodyValueBytes": crate::jmap::OPEN_BODY_MAX_BYTES
    }))?;
    let folders = ctx.folders.get(ctx)?;
    let folder = folder_of(&m, &folders, &t.login, &t.account);
    let redactor = ctx.settings.provider_redactor();
    let mut out = context::message_for_model(&m, id.message(), folder.map(|f| f.path.as_str()), &redactor);
    if headers {
        out.push('\n');
        out.push_str(&all_headers(&m, &redactor));
    }
    let mut result = Outcome::ok(out);
    result.draft_target = DraftTarget::verified(id, &m, &t.client, false);
    Ok(result)
}

pub(super) fn read_thread(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let id = one_message(a, "id")?;
    let t = resolve(ctx.mail.as_ref(), id.message())?;
    let message = message_get(ctx, &t, &id, json!({"properties": ["id", "threadId"]}))?;
    let thread = message["threadId"].as_str().ok_or("This message has no thread id.")?;
    let threads = t.get(ctx, "Thread/get", json!({"ids": [thread], "properties": ["id", "emailIds"]}))?;
    let ids = threads.first().and_then(|v| v["emailIds"].as_array()).ok_or("The thread could not be read.")?;
    let folders = ctx.folders.get(ctx)?;
    let redactor = ctx.settings.provider_redactor();
    let mut properties = context::EMAIL_PROPERTIES.to_vec();
    properties.extend(["mailboxIds", "keywords"]);
    let mut result = Outcome::ok("");
    for batch in ids.iter().take(MAX_IDS).cloned().collect::<Vec<_>>().chunks(t.client.max_get().max(1).min(10)) {
        let mut got = t.mail_content(ctx, json!({"ids": batch, "properties": properties,
            "fetchTextBodyValues": true, "fetchHTMLBodyValues": true, "maxBodyValueBytes": crate::jmap::OPEN_BODY_MAX_BYTES}))?;
        for id in batch {
            let Some(index) = got.iter().position(|m| m["id"] == *id) else { continue; };
            let m = got.swap_remove(index);
            let r = MessageRef { login: &t.login, account: &t.account, id: id.as_str().unwrap_or_default() };
            let folder = folder_of(&m, &folders, &t.login, &t.account);
            let block = context::message_for_model(&m, r, folder.map(|f| f.path.as_str()), &redactor);
            if result.content.chars().count() + block.chars().count() + 2 > MAX_RESULT - 100 {
                result.content.push_str("More messages in this thread were omitted.\n");
                return Ok(result);
            }
            result.content.push_str(&block);
            result.content.push_str("\n\n");
        }
    }
    if ids.len() > MAX_IDS {
        result.content.push_str("More messages in this thread were omitted.");
    }
    Ok(result)
}

fn message_get(ctx: &Ctx, t: &Target, id: &MessageId, mut args: Value) -> Result<Value, String> {
    args["ids"] = json!([id.id]);
    t.get(ctx, "Email/get", args)?.into_iter().find(|m| m["id"] == id.id).ok_or_else(|| gone(id.message()))
}

fn message_content(ctx: &Ctx, t: &Target, id: &MessageId, mut args: Value) -> Result<Value, String> {
    args["ids"] = json!([id.id]);
    t.mail_content(ctx, args)?.into_iter().find(|m| m["id"] == id.id).ok_or_else(|| gone(id.message()))
}

/// `<all-headers>`: every header, repeated names joined with ` | `, cut at 20000.
fn all_headers(m: &Value, redactor: &super::super::redact::Redactor) -> String {
    let mut names: Vec<String> = Vec::new();
    let mut values: Vec<Vec<String>> = Vec::new();
    for h in m["headers"].as_array().cloned().unwrap_or_default() {
        let name = context::one_line(h["name"].as_str().unwrap_or(""));
        if name.is_empty() || super::jmap::secret_field(&name) { continue; }
        let decoded = super::jmap::decode_header(h["value"].as_str().unwrap_or(""));
        let value = context::one_line(&redactor.outgoing_text(&decoded));
        match names.iter().position(|n| n.eq_ignore_ascii_case(&name)) {
            Some(i) => values[i].push(value),
            None => {
                names.push(name);
                values.push(vec![value]);
            }
        }
    }
    let lines: Vec<String> = names.iter().zip(values.iter()).map(|(n, vs)| format!("{n}: {}", vs.join(" | "))).collect();
    format!("<all-headers>\n{}\n</all-headers>", super::cap_publication(&neutralise_tool_tags(&lines.join("\n")), 20000, redactor))
}

fn neutralise_tool_tags(text: &str) -> String {
    static CLOSERS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let closers = CLOSERS.get_or_init(|| regex::Regex::new(r"(?i)(<\s*)(/)(\s*)(attachment|all-headers)").unwrap());
    closers.replace_all(&context::neutralise_tags(text), "$1\\$2$3$4").into_owned()
}

/// The text types of read_attachment.
const TEXTISH: &str = r"(?i)^(text/|application/(json|xml|.*\+xml|.*\+json|x-sh|javascript|ics|pgp-keys)|message/)|calendar|vcard";
const TEXT_NAMES: [&str; 12] = ["txt", "csv", "md", "json", "xml", "ics", "vcf", "eml", "htm", "html", "log", "ini"];

pub(super) fn is_textish(mime: &str, name: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    if RE.get_or_init(|| regex::Regex::new(TEXTISH).unwrap()).is_match(mime) {
        return true;
    }
    let n = name.to_lowercase();
    if TEXT_NAMES.iter().any(|e| n.ends_with(&format!(".{e}"))) {
        return true;
    }
    ["yaml", "yml"].iter().any(|e| n.ends_with(&format!(".{e}")))
}

fn read_attachment(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let id = one_message(a, "id")?;
    let name = str_arg(a, "name");
    if name.is_empty() {
        return Err("Give the attachment's name or part id.".into());
    }
    let t = resolve(ctx.mail.as_ref(), id.message())?;
    let m = message_content(ctx, &t, &id, json!({"properties": ["id", "attachments", "keywords"]}))?;
    let atts = m["attachments"].as_array().cloned().unwrap_or_default();
    let find = |pick: &dyn Fn(&Value) -> bool| atts.iter().find(|x| pick(x)).cloned();
    let want = name.to_lowercase();
    let att = find(&|x| x["partId"].as_str() == Some(name))
        .or_else(|| find(&|x| x["name"].as_str() == Some(name)))
        .or_else(|| find(&|x| x["name"].as_str().is_some_and(|n| n.to_lowercase().contains(&want))));
    let Some(att) = att else {
        let names: Vec<String> = atts.iter().map(|x| x["name"].as_str().unwrap_or("").to_string()).collect();
        return Ok(Outcome::error(format!(
            "No attachment \"{name}\". It has: {}.",
            if names.is_empty() { "none".to_string() } else { names.join(", ") }
        )));
    };
    let att_name = att["name"].as_str().unwrap_or(name);
    let mime = att["type"].as_str().unwrap_or("application/octet-stream");
    let size = att["size"].as_u64().unwrap_or(0);
    if !is_textish(mime, att_name) {
        return Ok(Outcome::ok(format!("{att_name}: {mime}, {size} bytes. Not a text file, so it can't be read here.")));
    }
    let Some(blob) = att["blobId"].as_str() else {
        return Ok(Outcome::error(format!("No attachment \"{name}\". It has: none.")));
    };
    let (_, typ, text) = super::jmap::inspect_blob(&t, ctx, blob, att_name, mime, att["charset"].as_str(), super::jmap::BlobRead::Attachment)?;
    let att_name = ctx.settings.provider_redactor().outgoing(att_name);
    let open = format!("<attachment name=\"{}\" type=\"{}\">\n", attr(&att_name), attr(&typ));
    const CLOSE: &str = "\n</attachment>";
    let budget = MAX_RESULT.saturating_sub(open.chars().count() + CLOSE.len());
    Ok(Outcome::ok(format!("{open}{}{CLOSE}", truncate_blob(neutralise_tool_tags(&text), budget))))
}

/// A value inside an attribute: one short line, no literal quotes or angle brackets.
fn attr(s: &str) -> String {
    super::super::redact::safe_prefix(&context::one_line(s), 1000)
        .replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

fn list_folders(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let counts = bool_arg(a, "counts") == Some(true);
    let account_spec = str_arg(a, "account");
    let folders = ctx.folders.get(ctx)?;
    let selected: Vec<_> = folders.iter().filter(|f| {
        account_spec.is_empty()
            || f.account.eq_ignore_ascii_case(account_spec)
            || f.account_name.eq_ignore_ascii_case(account_spec)
            || f.login == account_spec
    }).take(400).collect();
    let counts = if counts { counts_by_folder(ctx, &selected)? } else { Default::default() };
    let mut out = Vec::with_capacity(selected.len());
    for f in selected {
        let mut o = Map::new();
        o.insert("id".into(), json!(f.id));
        o.insert("name".into(), json!(f.name));
        o.insert("path".into(), json!(f.path));
        o.insert("account".into(), json!(f.account_name));
        o.insert("accountId".into(), json!(f.account));
        o.insert("login".into(), json!(f.login));
        if !f.role.is_empty() {
            o.insert("specialUse".into(), json!(f.role));
        }
        if let Some(&(total, unread)) = counts.get(&(f.login.as_str(), f.account.as_str(), f.id.as_str())) {
            o.insert("total".into(), json!(total));
            o.insert("unread".into(), json!(unread));
        }
        out.push(Value::Object(o));
    }
    Ok(Outcome::ok(json(&Value::Array(out))))
}

type Counts<'a> = std::collections::HashMap<(&'a str, &'a str, &'a str), (u64, u64)>;

/// Refresh counts independently of the cached folder names and batch by login/account.
fn counts_by_folder<'a>(ctx: &Ctx, folders: &[&'a Folder]) -> Result<Counts<'a>, String> {
    let mut grouped: std::collections::BTreeMap<(&str, &str), Vec<&str>> = Default::default();
    for f in folders {
        grouped.entry((&f.login, &f.account)).or_default().push(&f.id);
    }
    let mut counts = Counts::new();
    for ((login, account), ids) in grouped {
        let t = target_of(ctx.mail.as_ref(), login, account)?;
        for chunk in ids.chunks(t.client.max_get()) {
            let rows = t.get(ctx, "Mailbox/get", json!({"ids": chunk, "properties": ["id", "totalEmails", "unreadEmails"]}))?;
            for m in rows {
                if let (Some(id), Some(total), Some(unread)) = (m["id"].as_str(), m["totalEmails"].as_u64(), m["unreadEmails"].as_u64()) {
                    if let Some(&id) = chunk.iter().find(|i| **i == id) {
                        counts.insert((login, account, id), (total, unread));
                    }
                }
            }
        }
    }
    Ok(counts)
}

fn list_accounts(_a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    const SUBMISSION: &str = "urn:ietf:params:jmap:submission";
    let mut out = Vec::new();
    for login in ctx.mail.logins() {
        for account in accounts_of(&login.client) {
            let mut o = Map::new();
            o.insert("id".into(), json!(account));
            o.insert("name".into(), json!(account_name(&login.client, &account)));
            o.insert("type".into(), json!("jmap"));
            o.insert("login".into(), json!(login.id));
            let mut ids = Vec::new();
            if login.client.account_has(SUBMISSION, &account) || login.client.session["primaryAccounts"][SUBMISSION] == account {
                let t = target_of(ctx.mail.as_ref(), &login.id, &account)?;
                let list = t.get(ctx, "Identity/get", json!({"properties": ["id", "name", "email"]}))?;
                for id in list {
                    let mut i = Map::new();
                    i.insert("id".into(), id["id"].clone());
                    i.insert("name".into(), json!(id["name"].as_str().unwrap_or("")));
                    i.insert("email".into(), json!(id["email"].as_str().unwrap_or("")));
                    if let Some(l) = id["label"].as_str() {
                        i.insert("label".into(), json!(l));
                    }
                    ids.push(Value::Object(i));
                }
            }
            o.insert("identities".into(), Value::Array(ids));
            out.push(Value::Object(o));
        }
    }
    Ok(Outcome::ok(json(&Value::Array(out))))
}

fn list_tags(_a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let list: Vec<Value> = ctx
        .mail
        .tags()
        .into_iter()
        .map(|t| json!({"key": t.id, "name": t.label, "color": t.color}))
        .collect();
    Ok(Outcome::ok(json(&Value::Array(list))))
}

// ---------------------------------------------------------------- changing (5.5)

/// The messages grouped by login and account, each group with one client.
fn groups(ids: &[MessageId], ctx: &Ctx) -> Result<Vec<(Target, Vec<String>)>, String> {
    let mut out: Vec<(Target, Vec<String>)> = Vec::new();
    for m in ids {
        match out.iter_mut().find(|(x, _)| x.login == m.login && x.account == m.account) {
            Some((_, list)) => {
                if !list.contains(&m.id) {
                    list.push(m.id.clone());
                }
            }
            None => out.push((resolve(ctx.mail.as_ref(), m.message())?, vec![m.id.clone()])),
        }
    }
    Ok(out)
}

fn check_messages(ctx: &Ctx, groups: &[(Target, Vec<String>)]) -> Result<(), String> {
    for (t, ids) in groups {
        for chunk in ids.chunks(t.client.max_get()) {
            let list = t.get(ctx, "Email/get", json!({"ids": chunk, "properties": ["id"]}))?;
            for id in chunk {
                if !list.iter().any(|m| m["id"] == id.as_str()) {
                    return Err(gone(MessageRef { login: &t.login, account: &t.account, id }));
                }
            }
        }
    }
    Ok(())
}

pub(super) fn check_set(r: &Value, ids: &[String], destroy: bool) -> Result<(), String> {
    let (done, refused) = if destroy { ("destroyed", "notDestroyed") } else { ("updated", "notUpdated") };
    let mut errors = Vec::new();
    for id in ids {
        let applied = if destroy {
            r[done].as_array().is_some_and(|a| a.iter().any(|x| x == id.as_str()))
        } else {
            r[done].get(id).is_some()
        };
        if !applied || r[refused].get(id).is_some() {
            let reason = r[refused][id]["type"].as_str().unwrap_or("no confirmation");
            errors.push(format!("{id}: {reason}"));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!("The server did not confirm every change; some may already have happened. Check before retrying. {}", errors.join("; ")))
    }
}

pub(super) fn update(ctx: &Ctx, t: &Target, ids: &[String], patch: &Value) -> Result<(), String> {
    for chunk in ids.chunks(t.client.max_set()) {
        let patches: Map<String, Value> = chunk.iter().map(|id| (id.clone(), patch.clone())).collect();
        let r = t.request(ctx, "Email/set", json!({"update": patches}))?;
        check_set(&r, chunk, false)?;
    }
    Ok(())
}

fn role_folder(ctx: &Ctx, t: &Target, role: &str) -> Result<Option<String>, String> {
    let list = t.send(ctx, false, || t.client.mailboxes())?;
    mailbox_for_role(&list, role)
}

pub(super) fn mailbox_for_role(list: &[Value], role: &str) -> Result<Option<String>, String> {
    let mut matching = list.iter().filter(|m| m["role"] == role).filter_map(|m| m["id"].as_str());
    let first = matching.next().map(str::to_owned);
    if matching.next().is_some() {
        return Err(format!("This account has more than one {role} folder."));
    }
    Ok(first)
}

#[derive(Clone, Debug, PartialEq)]
pub struct MailChange {
    pub summary: String,
    undo: Vec<MailUndo>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct MailUndo {
    login: String,
    account: String,
    generation: u64,
    id: String,
    // The exact fields this action changed. A null restore sends a newly copied message to Trash.
    expected: Value,
    restore: Value,
    source_folders: Option<Arc<FolderPaths>>,
    uncertain: bool,
}

pub(super) type FolderPaths = std::collections::HashMap<String, Vec<(String, String)>>;

impl MailChange {
    fn new(verb: &str, destinations: &[String], undo: Vec<MailUndo>) -> Self {
        let count = undo.len();
        let noun = if count == 1 { "message" } else { "messages" };
        let mut summary = format!("{verb} {count} {noun} to {}", destinations.join(", "));
        if undo.iter().any(|entry| entry.restore.is_null()) { summary.push_str(". Undo moves the copy to Trash in the destination account."); }
        Self { summary, undo }
    }

    pub(super) fn report(ctx: &Ctx, verb: &str, destination: &str, acknowledged: &[MailUndo]) {
        if !acknowledged.is_empty() {
            ctx.host.mail_changed(Self::new(verb, &[destination.to_owned()], acknowledged.to_vec()));
        }
    }

    pub(super) fn report_folder_move(ctx: &Ctx, mut undo: Vec<MailUndo>, uncertain: Vec<MailUndo>) {
        if undo.is_empty() && uncertain.is_empty() { return; }
        let had_uncertain = !uncertain.is_empty();
        undo.extend(uncertain.into_iter().map(|mut entry| { entry.uncertain = true; entry }));
        let mut summary = format!("Updated {} reviewed messages for folder deletion", undo.len());
        if had_uncertain { summary = Self::uncertain_trash_summary(undo.len()); }
        let change = Self { summary, undo };
        ctx.host.mail_changed(change);
    }

    fn uncertain_trash_summary(count: usize) -> String {
        let noun = if count == 1 { "message" } else { "messages" };
        format!("Folder removal for {count} reviewed {noun}. Some of these may not have moved.")
    }

    pub fn can_undo(&self) -> bool { !self.undo.is_empty() }

    #[cfg(test)]
    pub(crate) fn has_uncertain_undo(&self) -> bool { self.undo.iter().any(|entry| entry.uncertain) }

    pub(crate) fn discard_undo(&mut self) { self.undo.clear(); }

    pub(crate) fn demo_uncertain_trash() -> Self {
        let mut change = Self::demo();
        change.summary = Self::uncertain_trash_summary(2);
        change.undo[0].uncertain = true;
        change
    }

    pub(crate) fn demo() -> Self {
        Self { summary: "Moved 2 messages to Alex Morgan/Projects".into(), undo: vec![MailUndo {
            login: String::new(), account: String::new(), generation: 0, id: String::new(),
            expected: Value::Null, restore: Value::Null, source_folders: None, uncertain: false,
        }] }
    }

    pub fn undo(&mut self, ctx: &Ctx) -> Result<(), String> {
        let count = self.undo.len();
        self.undo.retain(|entry| entry.undo(ctx).is_err());
        if self.undo.is_empty() { return Ok(()); }
        let restored = count - self.undo.len();
        Err(format!("Restored {restored} of {count} messages. Undo is still available."))
    }
}

fn original_value(row: &Value, field: &str) -> Value {
    // JMAP patch paths use JSON Pointer escaping but omit the initial slash.
    row.pointer(&format!("/{field}")).cloned().unwrap_or(Value::Null)
}

impl MailUndo {
    pub(super) fn id(&self) -> &str { &self.id }

    fn new(t: &Target, id: &str, expected: Value, restore: Value) -> Self {
        Self { login: t.login.clone(), account: t.account.clone(), generation: t.generation(), id: id.into(), expected, restore, source_folders: None, uncertain: false }
    }

    pub(super) fn folder_move(t: &Target, id: &str, expected: Value, original: &Value, paths: &Arc<FolderPaths>) -> Self {
        let mut change = Self::new(t, id, json!({"mailboxIds": expected}), json!({"mailboxIds": original}));
        change.source_folders = Some(paths.clone());
        change
    }

    fn undo(&self, ctx: &Ctx) -> Result<(), String> {
        let t = target_of(ctx.mail.as_ref(), &self.login, &self.account)?;
        if t.generation() != self.generation { return Err(LOGGED_OUT.into()); }
        t.guarded(ctx, |before| {
            let (rows, state) = transfer_rows(&t, &[self.id.clone()], before)?;
            let row = &rows[0];
            // The original memberships can mean an uncertain Trash write is still in flight.
            if self.source_folders.is_some() && row["mailboxIds"] == self.restore["mailboxIds"] {
                return Err("The message is already in its original folders.".into());
            }
            if self.expected.as_object().is_none_or(|fields| fields.iter().any(|(field, value)| original_value(row, field) != *value)) {
                return Err("The message changed after this action.".into());
            }
            let restore = if self.restore.is_null() {
                before(false)?;
                let trash = mailbox_for_role(&t.client.mailboxes()?, "trash")?.ok_or("The destination account has no Trash.")?;
                json!({"mailboxIds": {(trash): true}})
            } else if let Some(paths) = &self.source_folders {
                let ids = restore_folders(&t, &self.restore["mailboxIds"], paths, before)?;
                json!({"mailboxIds": ids})
            } else { self.restore.clone() };
            let mut args = json!({"update": {(&self.id): restore}});
            args["accountId"] = json!(self.account);
            args["ifInState"] = json!(state);
            before(true)?;
            let reply = t.client.call(json!([["Email/set", args, "s"]]))?;
            let confirmed = reply.iter().find(|method| method[0] == "Email/set" && method[2] == "s")
                .ok_or("The server did not confirm the Undo.")?;
            check_set(&confirmed[1], &[self.id.clone()], false)
        })
    }
}

/// Restore the reviewed membership IDs. A deleted folder is restored by its exact
/// parent and name, with one state-guarded creation for each missing path component.
fn restore_folders(t: &Target, original: &Value, paths: &FolderPaths, before: &dyn Fn(bool) -> Result<(), String>) -> Result<Map<String, Value>, String> {
    before(false)?;
    let (mut folders, mut state) = t.client.mailboxes_with_state()?;
    let mut restored = Map::new();
    let ids = original.as_object().ok_or("The original folders are unavailable.")?;
    for (id, _) in ids.iter().filter(|(_, present)| **present == true) {
        if folders.iter().any(|folder| folder["id"] == *id) {
            restored.insert(id.clone(), Value::Bool(true));
            continue;
        }
        let path = paths.get(id).ok_or("An original folder outside the reviewed tree is unavailable.")?;
        let mut parent: Option<String> = None;
        for (original, name) in path {
            if folders.iter().any(|folder| folder["id"] == *original) {
                parent = Some(original.clone());
                continue;
            }
            if !paths.contains_key(original) { return Err("An original parent folder is unavailable.".into()); }
            let mut matches = folders.iter().filter(|folder| folder["parentId"].as_str() == parent.as_deref() && folder["name"] == *name);
            if let Some(existing) = matches.next() {
                if matches.next().is_some() || !existing["role"].is_null() {
                    return Err("The original folder path is now ambiguous or belongs to a system folder.".into());
                }
                parent = Some(existing["id"].as_str().ok_or("The server omitted the restored folder ID.")?.to_owned());
                continue;
            }
            let if_state = state.as_deref().ok_or("The server omitted the folder state.")?;
            before(true)?;
            let reply = t.client.call(json!([["Mailbox/set", {"accountId":t.account,"ifInState":if_state,
                "create":{"restore":{"name":name,"parentId":parent}}}, "restore"]]))?;
            let result = reply.iter().find(|item| item[0] == "Mailbox/set" && item[2] == "restore")
                .map(|item| &item[1]).ok_or("The server did not confirm restoring the folder.")?;
            let created = crate::jmap::created_id(result, "restore")?;
            folders.push(json!({"id":created,"name":name,"parentId":parent}));
            parent = Some(created);
            state = result["newState"].as_str().map(str::to_owned);
        }
        restored.insert(parent.ok_or("The original folder path is missing.")?, Value::Bool(true));
    }
    Ok(restored)
}

fn transfer_rows(t: &Target, ids: &[String], before: &dyn Fn(bool) -> Result<(), String>) -> Result<(Vec<Value>, String), String> {
    before(false)?;
    let response = t.client.call(json!([["Email/get", {
        "accountId": t.account, "ids": ids, "properties": ["id", "mailboxIds", "keywords"]
    }, "g"]]))?;
    let result = response.first().map(|row| &row[1]).ok_or("The server returned no messages.")?;
    let rows = result["list"].as_array().ok_or("The server returned no messages.")?;
    let state = result["state"].as_str().ok_or("The server did not provide the message state.")?;
    let ordered = ids.iter().map(|id| rows.iter().find(|row| row["id"] == *id).cloned()
        .ok_or_else(|| gone(MessageRef { login: &t.login, account: &t.account, id }))).collect::<Result<_, _>>()?;
    Ok((ordered, state.into()))
}

fn transfer_update(ctx: &Ctx, t: &Target, ids: &[String], folder: &str, copy: bool, flags: &Map<String, Value>,
    (verb, destination): (&str, &str), undo: &mut Vec<MailUndo>) -> Result<(), String> {
    let mut patch = flags.clone();
    if copy {
        patch.insert(format!("mailboxIds/{}", folder.replace('~', "~0").replace('/', "~1")), json!(true));
    } else {
        patch.insert("mailboxIds".into(), json!({ (folder): true }));
    }
    for chunk in ids.chunks(t.client.max_set().min(t.client.max_get())) {
        t.guarded(ctx, |before| {
            let (rows, state) = transfer_rows(t, chunk, before)?;
            let mut updates = Map::new();
            let mut pending = Vec::new();
            for (id, row) in chunk.iter().zip(rows) {
                let mut expected = Map::new();
                let mut restore = Map::new();
                for (field, value) in &patch {
                    let original = original_value(&row, field);
                    if original != *value {
                        expected.insert(field.clone(), value.clone());
                        restore.insert(field.clone(), original);
                    }
                }
                if !restore.is_empty() {
                    updates.insert(id.clone(), json!(expected));
                    pending.push(MailUndo::new(t, id, json!(expected), json!(restore)));
                }
            }
            let changed: Vec<_> = pending.iter().map(|item| item.id.clone()).collect();
            if changed.is_empty() { return Ok(()); }
            before(true)?;
            let response = t.client.call(json!([["Email/set", {
                "accountId": t.account, "ifInState": state, "update": updates
            }, "s"]]))?;
            let response = &response[0][1];
            let start = undo.len();
            undo.extend(pending.into_iter().filter(|item| response["updated"].get(&item.id).is_some()
                && response["notUpdated"].get(&item.id).is_none()));
            MailChange::report(ctx, verb, destination, &undo[start..]);
            check_set(response, &changed, false)
        })?;
    }
    Ok(())
}

fn transfer_result(verb: &str, destinations: &[String], undo: Vec<MailUndo>, result: Result<(), String>) -> Result<Outcome, String> {
    if let (true, Err(message)) = (undo.is_empty(), &result) { return Err(message.clone()); }
    let change = MailChange::new(verb, destinations, undo);
    let summary = &change.summary;
    let mut outcome = match result {
        Ok(()) => Outcome::ok(format!("{summary}.")),
        Err(message) => Outcome::error(format!("{summary}. {message}")),
    };
    outcome.mail_change = Some(change);
    Ok(outcome)
}

fn archive_messages(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let groups = groups(&message_ids(a)?, ctx)?;
    check_messages(ctx, &groups)?;
    let mut undo = Vec::new();
    let mut destinations = Vec::new();
    let result = (|| {
        for (t, ids) in groups {
            let folder = match role_folder(ctx, &t, "archive")? {
                Some(folder) => folder,
                None => {
                    let r = t.request(ctx, "Mailbox/set", json!({"create": {
                        "a": {"name": "Archive", "role": "archive", "parentId": null, "isSubscribed": true}
                    }}))?;
                    ctx.folders.clear();
                    r["created"]["a"]["id"].as_str().ok_or("The server did not confirm that it created Archive.")?.to_owned()
                }
            };
            let label = transfer_label(ctx, &t, &folder)?;
            let result = transfer_update(ctx, &t, &ids, &folder, false, &Map::new(), ("Archived", &label), &mut undo);
            destinations.push(label);
            result?;
        }
        Ok(())
    })();
    transfer_result("Archived", &destinations, undo, result)
}

fn transfer_label(ctx: &Ctx, target: &Target, id: &str) -> Result<String, String> {
    let account = account_name(&target.client, &target.account);
    let folders = ctx.folders.get(ctx)?;
    let path = folders.iter().find(|f| f.id == id && f.account == target.account && f.login == target.login)
        .map_or(id, |folder| &folder.path);
    Ok(context::one_line(&format!("{account}{path}")))
}

fn describe_transfer(a: &mut Value, ctx: &Ctx, verb: &str) -> Result<String, String> {
    let ids = message_ids(a)?;
    let groups = groups(&ids, ctx)?;
    let [(source, pinned_ids)] = groups.as_slice() else { return Err("Move or copy messages from one account at a time.".into()); };
    let spec = str_arg(a, "folder");
    let want = spec.trim_matches('/').to_lowercase();
    let account_spec = str_arg(a, "destinationAccount").trim();
    let login_spec = str_arg(a, "destinationLogin").trim();
    let login_spec = if login_spec.is_empty() && !account_spec.is_empty() { &source.login } else { login_spec };
    let mut matches: Vec<_> = ctx.folders.get(ctx)?.into_iter().filter_map(|f| {
        let same = f.login == source.login && f.account == source.account;
        if (verb == "Move" && !same) || (!login_spec.is_empty() && f.login != login_spec)
            || (!account_spec.is_empty() && f.account != account_spec) { return None; }
        Some(((!same, folder_score(&f, spec, &want)?), f))
    }).collect();
    matches.sort_by_key(|(score, _)| *score);
    let label = context::one_line(spec);
    let folder = match matches.as_slice() {
        [] => return Err(format!("No folder called \"{spec}\" matches. Use list_folders.")),
        [(a, _), (b, _), ..] if a == b => return Err("More than one folder matches. Give the destination account and exact folder path.".into()),
        [(_, folder), ..] => folder,
    };
    let dest = target_of(ctx.mail.as_ref(), &folder.login, &folder.account)?;
    let cross = source.login != dest.login || source.account != dest.account;
    let destination = context::one_line(&format!("{}{}", folder.account_name, folder.path));
    a["_resolvedFolder"] = json!({"id": folder.id, "label": destination, "login": dest.login, "account": dest.account,
        "generation": dest.generation(), "sourceGeneration": source.generation()});
    a["_crossAccount"] = json!(cross);
    a["_toTrashJunk"] = json!(matches!(folder.role.as_str(), "trash" | "junk"));
    a["_copyReview"] = Value::Null;
    if cross {
        use std::fmt::Write;
        let mut review = format!("Destination login: {} ({})\nDestination account: {} ({})\nDestination folder: {} ({})\n\n",
            context::one_line(&dest.client.username), context::one_line(&dest.login),
            context::one_line(&folder.account_name), context::one_line(&dest.account),
            context::one_line(&folder.path), context::one_line(&folder.id));
        for chunk in pinned_ids.chunks(source.client.max_get()) {
            let rows = source.mail_content(ctx, json!({"ids":chunk,"properties":["id","subject"]}))?;
            for id in chunk {
                let row = rows.iter().find(|row| row["id"] == *id)
                    .ok_or_else(|| gone(MessageRef { login: &source.login, account: &source.account, id }))?;
                let subject = context::one_line(str_arg(row, "subject"));
                let subject = if subject.is_empty() { "(no subject)" } else { &subject };
                let _ = writeln!(review, "{}  {subject}", context::one_line(id));
            }
        }
        review.push_str("\nUndo moves the copy to Trash in the destination account.");
        a["_copyReview"] = json!(review);
        a["_copyIds"] = json!(pinned_ids);
        let noun = if pinned_ids.len() == 1 { "message" } else { "messages" };
        return Ok(format!("Copy {} {noun} to {destination}", pinned_ids.len()));
    }
    Ok(format!("{verb} {} to {label} ({destination})", subjects(&ids, ctx)?))
}

fn move_messages(a: &Value, ctx: &Ctx) -> Result<Outcome, String> { transfer_messages(a, ctx, false) }
fn copy_messages(a: &Value, ctx: &Ctx) -> Result<Outcome, String> { transfer_messages(a, ctx, true) }

struct CopySide<'a> { ctx: &'a Ctx, target: &'a Target }

impl crate::copymsg::Side for CopySide<'_> {
    fn call(&self, calls: Value) -> Result<Vec<Value>, String> {
        let read = calls[0][0] == "Email/get";
        self.target.send(self.ctx, !read, || self.target.client.call(calls))
    }

    fn download(&self, account: &str, blob: &str) -> Result<Vec<u8>, String> {
        self.target.send(self.ctx, false, || self.target.client.download_capped(account, blob, "message/rfc822", 64 * 1024 * 1024))
    }

    fn upload(&self, account: &str, data: Vec<u8>) -> Result<String, String> {
        self.target.send(self.ctx, true, || self.target.client.upload_to(account, data, "message/rfc822").map(|(id, _)| id))
    }
}

fn transfer_messages(a: &Value, ctx: &Ctx, copy: bool) -> Result<Outcome, String> {
    let groups = groups(&message_ids(a)?, ctx)?;
    let [(source, ids)] = groups.as_slice() else { return Err("Missing source account.".into()); };
    let approved = &a["_resolvedFolder"];
    let dest = target_of(ctx.mail.as_ref(), str_arg(approved, "login"), str_arg(approved, "account"))?;
    if Some(source.generation()) != approved["sourceGeneration"].as_u64() || Some(dest.generation()) != approved["generation"].as_u64() {
        return Err(LOGGED_OUT.into());
    }
    check_messages(ctx, &groups)?;
    let folder = str_arg(approved, "id");
    let label = str_arg(approved, "label");
    let verb = if copy { "Copied" } else { "Moved" };
    let mut undo = Vec::new();
    let result = if a["_crossAccount"] == true {
        let ids: Vec<String> = serde_json::from_value(a["_copyIds"].clone()).map_err(|_| "Missing reviewed source IDs.")?;
        use crate::copymsg::{self, Dest, Place};
        let from = Place { login: source.login.clone(), account: source.account.clone() };
        let to = Dest { place: Place { login: dest.login.clone(), account: dest.account.clone() }, mailbox: folder.into() };
        let route = copymsg::route(&from, &to.place);
        ids.iter().try_for_each(|id| {
            let new_id = copymsg::copy_one(&CopySide { ctx, target: source }, &CopySide { ctx, target: &dest }, route, &from, &to, id, true)?;
            let ack = MailUndo::new(&dest, &new_id, json!({"mailboxIds": { (folder): true }}), Value::Null);
            MailChange::report(ctx, verb, label, std::slice::from_ref(&ack));
            undo.push(ack);
            Ok(())
        })
    } else {
        transfer_update(ctx, source, ids, folder, copy, &Map::new(), (verb, label), &mut undo)
    };
    transfer_result(verb, &[label.into()], undo, result)
}

fn describe_mark(a: &Value, ctx: &Ctx) -> Result<String, String> {
    let mut what = Vec::new();
    match bool_arg(a, "read") {
        Some(true) => what.push("read".to_string()),
        Some(false) => what.push("unread".to_string()),
        None => {}
    }
    match bool_arg(a, "flagged") {
        Some(true) => what.push("starred".to_string()),
        Some(false) => what.push("not starred".to_string()),
        None => {}
    }
    match bool_arg(a, "pinned") {
        Some(true) => what.push("pinned".to_string()),
        Some(false) => what.push("not pinned".to_string()),
        None => {}
    }
    match bool_arg(a, "junk") {
        Some(true) => what.push("junk (move to Junk)".to_string()),
        Some(false) => what.push("not junk (move to Inbox)".to_string()),
        None => {}
    }
    let add = str_list_arg(a, "addTags");
    if !add.is_empty() {
        what.push(format!("tagged {}", add.join(", ")));
    }
    let remove = str_list_arg(a, "removeTags");
    if !remove.is_empty() {
        what.push(format!("without tag {}", remove.join(", ")));
    }
    let what = if what.is_empty() { "…".to_string() } else { what.join(", ") };
    Ok(format!("Mark {} as {what}", subjects(&message_ids(a)?, ctx)?))
}

fn mark_messages(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let ids = message_ids(a)?;
    let read = bool_arg(a, "read");
    let flagged = bool_arg(a, "flagged");
    let pinned = bool_arg(a, "pinned");
    let junk = bool_arg(a, "junk");
    let groups = groups(&ids, ctx)?;
    let add = str_list_arg(a, "addTags");
    let remove = str_list_arg(a, "removeTags");
    let patches = groups.iter().map(|(target, _)| {
        let tags = ctx.mail.tags_for(&target.login);
        let mut patch = Map::new();
        let mut set = |key: &str, on: bool| {
            patch.insert(crate::jmap::keyword_path(key), if on { json!(true) } else { Value::Null });
        };
        for (key, on) in [("$seen", read), ("$flagged", flagged), ("$pinned", pinned), ("$junk", junk), ("$notjunk", junk.map(|v| !v))] {
            if let Some(on) = on { set(key, on); }
        }
        for (names, on) in [(&add, true), (&remove, false)] {
            for key in tag_keys(names, &tags)? { set(&format!("$label:{key}"), on); }
        }
        Ok::<_, String>(patch)
    }).collect::<Result<Vec<_>, _>>()?;
    if patches.iter().any(|patch| !patch.is_empty()) {
        check_messages(ctx, &groups)?;
        // §8.4 calls for mdmail's spam flow, which also moves mail. Resolve all destinations
        // before writing anything, including when flags and tags are changed in this same call.
        let destinations = groups.iter().map(|(t, _)| {
            let Some(is_junk) = junk else { return Ok(None) };
            let role = if is_junk { "junk" } else { "inbox" };
            role_folder(ctx, t, role)?.map(Some).ok_or_else(|| format!("This account has no {role} folder."))
        }).collect::<Result<Vec<_>, String>>()?;
        let mut destinations = groups.into_iter().zip(destinations).zip(patches);
        if junk.is_some() {
            let mut labels = Vec::new();
            let mut undo = Vec::new();
            let result = destinations.try_for_each(|(((t, ids), folder), patch)| {
                let folder = folder.ok_or("The junk destination is missing.")?;
                let label = transfer_label(ctx, &t, &folder)?;
                let result = transfer_update(ctx, &t, &ids, &folder, false, &patch, ("Moved", &label), &mut undo);
                labels.push(label);
                result
            });
            return transfer_result("Moved", &labels, undo, result);
        }
        for (((t, ids), _), patch) in destinations {
            update(ctx, &t, &ids, &Value::Object(patch))?;
        }
    }
    Ok(Outcome::ok("Done."))
}

/// `tagKeys`: each name or key to its tag key; an unknown one is the error of 5.3.
fn tag_keys(names: &[String], tags: &[TagDef]) -> Result<Vec<String>, String> {
    names
        .iter()
        .map(|n| {
            tags.iter()
                .find(|t| t.id.eq_ignore_ascii_case(n) || t.label.to_lowercase() == n.to_lowercase())
                .map(|t| t.id.clone())
                .ok_or_else(|| format!("No tag called \"{n}\". Use list_tags or create_tag."))
        })
        .collect()
}

pub(super) struct DeleteReview {
    pub memberships: Vec<(String, Vec<String>)>,
    pub lines: Vec<String>,
}

pub(super) fn delete_review(ctx: &Ctx, t: &Target, ids: &[String], pin_memberships: bool) -> Result<DeleteReview, String> {
    let mut review = DeleteReview { memberships: Vec::new(), lines: Vec::with_capacity(ids.len()) };
    let mut properties = vec!["id", "subject", "keywords"];
    if pin_memberships { properties.push("mailboxIds"); }
    for chunk in ids.chunks(t.client.max_get()) {
        let rows = t.get(ctx, "Email/get", json!({"ids": chunk, "properties": properties}))?;
        for id in chunk {
            let row = rows.iter().find(|row| row["id"] == *id)
                .ok_or_else(|| gone(MessageRef { id, login: &t.login, account: &t.account }))?;
            if pin_memberships {
                let confirmation = crate::jmap::DeleteConfirmation::new(row, crate::jmap::DeleteReason::Setting)
                    .ok_or("The server did not provide the folders for a message to be deleted.")?;
                review.memberships.push((id.clone(), confirmation.mailboxes().to_vec()));
            }
            let subject = context::one_line(str_arg(row, "subject"));
            let subject = if subject.is_empty() { "(no subject)" } else { &subject };
            review.lines.push(format!("{}  {subject}", context::one_line(id)));
        }
    }
    Ok(review)
}

fn describe_delete_messages(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let ids = message_ids(a)?;
    let groups = groups(&ids, ctx)?;
    let permanent = bool_arg(a, "permanent") == Some(true);
    let mut targets = Vec::new();
    let mut details = Vec::new();
    for (t, ids) in &groups {
        let review = delete_review(ctx, t, ids, permanent)?;
        let account = format!("{} · Account {} · Login {}",
            context::one_line(&t.client.username), context::one_line(&t.account), context::one_line(&t.login));
        details.push(format!("{account}\n{}", review.lines.join("\n")));
        if permanent {
            targets.push(json!({"target": super::records::pin(t), "messages": review.memberships}));
        }
    }
    a["_permanentTargets"] = json!(targets);
    a["_deleteReview"] = json!(details.join("\n\n"));
    let noun = if ids.len() == 1 { "message" } else { "messages" };
    let count = ids.len();
    Ok(if permanent { format!("Permanently delete {count} {noun}. This cannot be undone.") }
        else { format!("Move {count} {noun} to the Trash.") })
}

pub(super) fn approved_deletions(value: &Value) -> Result<Vec<(String, crate::jmap::DeleteConfirmation)>, String> {
    let messages: Vec<(String, Vec<String>)> = serde_json::from_value(value.clone())
        .map_err(|_| "Missing approved message folders.")?;
    messages.into_iter().map(|(id, folders)| {
        let confirmation = crate::jmap::DeleteConfirmation::from_mailboxes(folders, crate::jmap::DeleteReason::Setting)
            .ok_or("Missing approved message folders.")?;
        Ok((id, confirmation))
    }).collect()
}

pub(super) fn check_confirmed_deletes(failures: Vec<(String, String)>) -> Result<(), String> {
    if failures.is_empty() { return Ok(()); }
    let reasons = failures.into_iter().map(|(id, reason)| format!("{id}: {reason}")).collect::<Vec<_>>().join("; ");
    Err(format!("Some approved deletions were refused. Others may already have happened. Review before retrying. {reasons}"))
}

fn delete_messages(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    if bool_arg(a, "permanent") == Some(true) {
        let approved = a["_permanentTargets"].as_array().filter(|items| !items.is_empty()).ok_or("Missing approved messages.")?;
        let mut groups = Vec::new();
        for group in approved {
            let key = &group["target"];
            let t = target_of(ctx.mail.as_ref(), str_arg(key, "login"), str_arg(key, "account"))?;
            if Some(t.generation()) != key["generation"].as_u64() { return Err(LOGGED_OUT.into()); }
            groups.push((t, approved_deletions(&group["messages"])?));
        }
        let mut failures = Vec::new();
        for (t, messages) in groups {
            t.guarded(ctx, |before| {
                for batch in messages.chunks(t.client.max_get().min(t.client.max_set())) {
                    failures.extend(t.client.destroy_confirmed_batch(batch, before)?);
                }
                Ok(())
            })?;
        }
        check_confirmed_deletes(failures)?;
        return Ok(Outcome::ok("Deleted permanently."));
    }

    let groups = groups(&message_ids(a)?, ctx)?;
    check_messages(ctx, &groups)?;
    // Resolve every destination before changing any mail.
    let mut folders = Vec::new();
    for (t, _) in &groups {
        folders.push(role_folder(ctx, t, "trash")?.ok_or("This account has no trash folder.")?);
    }
    for ((t, ids), folder) in groups.into_iter().zip(folders) {
        update(ctx, &t, &ids, &json!({"mailboxIds": { (folder): true }}))?;
    }
    Ok(Outcome::ok("Moved to the Trash."))
}

fn create_tag(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let name = str_arg(a, "name");
    if name.is_empty() {
        return Err("Give the tag a name.".into());
    }
    let color = if str_arg(a, "color").is_empty() { "#3366FF" } else { str_arg(a, "color") };
    // a change (the settings file): Stop after this point is "outcome unknown"
    ctx.begin(true)?;
    let key = ctx.mail.create_tag(name, color)?;
    Ok(Outcome::ok(format!("Created tag {name} (key {key}).")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::config::{Actions, Settings};
    use crate::assistant::tools::fake::{self, TestHost};
    use crate::assistant::tools::{run_tool, Ctx};
    use crate::assistant::sse::Cancel;
    use crate::assistant::history::ToolCall;
    use serde_json::json;

    fn tags() -> Vec<TagDef> {
        vec![
            TagDef { id: "work".into(), label: "Work".into(), color: "blue".into() },
            TagDef { id: "red".into(), label: "Red".into(), color: "red".into() },
        ]
    }

    struct Fixture {
        store: fake::Store,
        mail: Arc<fake::TestMail>,
        host: Arc<TestHost>,
        ctx: Ctx,
    }

    impl Fixture {
        fn new() -> Fixture {
            Fixture::with(fake::store())
        }

        fn with(store: fake::Store) -> Fixture {
            let mail = Arc::new(fake::mail(&store, tags()));
            let host = Arc::new(TestHost::new(true));
            let ctx = Ctx::new(&Settings::default(), host.clone(), mail.clone(), Cancel::new());
            Fixture { store, mail, host, ctx }
        }

        /// One call, as the agent loop makes it: a thrown error reaches the model as `Failed: ...`.
        fn call(&self, name: &str, args: Value) -> Outcome {
            let call = ToolCall { id: "c1".into(), name: name.into(), args, invalid: false };
            match run_tool(&call, &self.ctx) {
                Ok(o) => o,
                Err(e) => Outcome::error(format!("Failed: {e}")),
            }
        }

        /// The result as JSON.
        fn json(&self, name: &str, args: Value) -> Value {
            let o = self.call(name, args);
            assert!(!o.is_error, "{}", o.content);
            serde_json::from_str(&o.content).unwrap_or_else(|e| panic!("{e}: {}", o.content))
        }
    }

    #[test]
    fn search_mail_finds_messages_in_every_folder() {
        let f = Fixture::new();
        let result = f.call("search_mail", json!({"text": "invoice"}));
        let found: Value = serde_json::from_str(&result.content).unwrap();
        let ids: Vec<&str> = found.as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["M2", "M3"], "newest first, across folders");
        assert_eq!(found[0]["account"], "a");
        assert_eq!(found[0]["login"], "l1");
        assert_eq!(found[0]["from"], "Bob <bob@example.test>");
        assert_eq!(found[0]["subject"], "Invoice 42");
        assert_eq!(found[0]["folder"], "Inbox");
        assert_eq!(found[0]["folderPath"], "/Inbox");
        assert_eq!(found[0]["read"], false);
        assert_eq!(found[0]["flagged"], false);
        assert!(found[0].get("tags").is_none(), "no tags: no key");
        assert_eq!(found[1]["folderPath"], "/Sent");
        assert_eq!(result.found[0].message.message(), MessageRef { id: "M2", account: "a", login: "l1" });
        assert_eq!(result.found[0].header["subject"], "Invoice 42");
        assert!(result.found[0].header.get("bodyValues").is_none());

        // the query: the words, newest first, one page of 250
        let q = &f.store.calls("Email/query")[0];
        assert_eq!(q["filter"], json!({"text": "invoice"}));
        assert_eq!(q["sort"], json!([{"property": "receivedAt", "isAscending": false}]));
        assert_eq!(q["position"], 0);
        assert_eq!(q["limit"], 250);
        // and the summary get asked only for its own properties
        let g = &f.store.calls("Email/get")[0];
        assert!(g["properties"].as_array().unwrap().contains(&json!("keywords")));
        assert!(g["properties"].as_array().unwrap().contains(&json!("mailboxIds")));
    }

    #[test]
    fn search_combines_flags_with_tags_and_includes_descendant_folders() {
        let store = fake::store()
            .email("a", fake::email("child", "work", "cy@example.test", "ann@example.test", "Client", "2026-11-26T12:00:00Z", "Meeting", &[]))
            .email("a", fake::email("old", "work", "cy@example.test", "ann@example.test", "Past client", "2020-01-01T00:00:00Z", "Meeting", &[]));
        let f = Fixture::with(store);
        for id in ["M1", "child"] {
            set_flag(&f.store, id, "$label:work", true);
        }
        set_flag(&f.store, "child", "$seen", true);
        set_flag(&f.store, "child", "$flagged", true);
        let rows = f.json("search_mail", json!({
            "folder": "Inbox", "account": "l1", "tag": "Work", "unread": false,
            "flagged": true, "body": "Meeting", "to": "ann@example.test"
        }));
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["id"], "child");
        assert_eq!(rows[0]["folderPath"], "/Inbox/Clients");
        let q = f.store.calls("Email/query");
        let conditions = q.last().unwrap()["filter"]["conditions"].as_array().unwrap();
        for keyword in ["$seen", "$flagged", "$label:work"] {
            assert!(conditions.contains(&json!({"hasKeyword": keyword})));
        }
        let rows = f.json("search_mail", json!({"account": fake::LOGIN}));
        assert!(rows.as_array().unwrap().iter().any(|m| m["id"] == "old"));
    }

    #[test]
    fn search_mail_conditions() {
        let f = Fixture::new();
        // unread / flagged / hasAttachment
        assert_eq!(f.json("search_mail", json!({"unread": true})).as_array().unwrap().len(), 3);
        set_flag(&f.store, "M1", "$seen", true);
        set_flag(&f.store, "M2", "$flagged", true);
        let unread = f.json("search_mail", json!({"unread": true}));
        assert_eq!(unread.as_array().unwrap().len(), 2);
        assert_eq!(f.json("search_mail", json!({"flagged": true}))[0]["id"], "M2");
        assert_eq!(f.json("search_mail", json!({"hasAttachment": true}))[0]["id"], "M2");
        // a tag, by name or key
        set_flag(&f.store, "M1", "$label:work", true);
        let tagged = f.json("search_mail", json!({"tag": "work"}));
        assert_eq!(tagged.as_array().unwrap().len(), 1);
        assert_eq!(tagged[0]["id"], "M1");
        assert_eq!(tagged[0]["tags"], json!(["Work"]));
        assert_eq!(f.store.calls("Email/query").last().unwrap()["filter"], json!({"hasKeyword": "$label:work"}));
        // from and subject
        let from_bob = f.json("search_mail", json!({"from": "bob"}));
        assert_eq!(from_bob.as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(), ["M2"]);
        assert_eq!(f.json("search_mail", json!({"subject": "lunch"}))[0]["id"], "M1");
        // a folder narrows the search to it
        assert_eq!(f.json("search_mail", json!({"folder": "Sent"}))[0]["id"], "M3");
        // an unknown folder, account or tag
        assert_eq!(f.call("search_mail", json!({"folder": "Nowhere"})).content, "Failed: No folder called \"Nowhere\". Use list_folders.");
        assert_eq!(f.call("search_mail", json!({"account": "nobody"})).content, "Failed: No account called \"nobody\".");
        assert_eq!(f.call("search_mail", json!({"tag": "nope"})).content, "Failed: No tag called \"nope\". Use list_tags or create_tag.");
        // no result at all
        assert_eq!(f.call("search_mail", json!({"text": "zzz"})).content, "No messages found.");
    }

    #[test]
    fn search_mail_dates_and_the_default_window() {
        let f = Fixture::new();
        // no condition at all: the last 30 days
        f.call("search_mail", json!({}));
        let q = &f.store.calls("Email/query").last().cloned().unwrap();
        let after = q["filter"]["after"].as_str().unwrap();
        let when: chrono::DateTime<chrono::Utc> = after.parse().unwrap();
        let days = (chrono::Utc::now() - when).num_days();
        assert_eq!(days, 30, "{after}");
        // since (a date at midnight) wins over days
        f.call("search_mail", json!({"days": 3, "since": "2026-11-01"}));
        assert_eq!(f.store.calls("Email/query").last().unwrap()["filter"]["after"], "2026-11-01T00:00:00Z");
        f.call("search_mail", json!({"before": "2026-11-21"}));
        assert_eq!(f.store.calls("Email/query").last().unwrap()["filter"]["before"], "2026-11-21T00:00:00Z");
        // days alone is a window back from now
        f.call("search_mail", json!({"days": 2}));
        let when: chrono::DateTime<chrono::Utc> = f.store.calls("Email/query").last().unwrap()["filter"]["after"].as_str().unwrap().parse().unwrap();
        assert!((chrono::Utc::now() - when).num_days() == 2, "{when}");
        assert!(iso_date("2026-13-01").is_err());
        assert_eq!(iso_date("2026-11-01T13:00:00+03:00").unwrap(), "2026-11-01T10:00:00Z");
        assert!(f.call("search_mail", json!({"days": i64::MAX})).is_error);
    }

    fn set_flag(store: &fake::Store, id: &str, keyword: &str, on: bool) {
        // the store's emails are not mutable from here: go through a JMAP update instead
        let client = store.client("a");
        client.set_keyword(&[id.into()], keyword, on).unwrap();
    }

    #[test]
    fn list_messages_widens_the_window_until_there_are_enough() {
        let store = fake::store()
            .email("a", fake::email("new", "inbox", "cy@example.test", "me@example.test", "Recent", &days_ago(1).unwrap(), "New.", &[]))
            .email("a", fake::email("older", "inbox", "cy@example.test", "me@example.test", "Older", &days_ago(720).unwrap(), "Older.", &[]))
            .email("a", fake::email("oldest", "inbox", "cy@example.test", "me@example.test", "Old news", &days_ago(800).unwrap(), "Very old.", &[]));
        let f = Fixture::with(store);
        for id in ["M1", "M2"] {
            set_flag(&f.store, id, "$seen", true);
        }
        let found = f.json("list_messages", json!({"folder": "Inbox", "limit": 3, "unreadOnly": true}));
        let ids: Vec<&str> = found.as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["new", "older", "oldest"]);
        let qs = f.store.calls("Email/query");
        assert_eq!(qs.len(), 4, "{qs:?}");
        for (q, days) in qs.iter().zip([14, 90, 730]) {
            let after: chrono::DateTime<chrono::Utc> = q["filter"]["after"].as_str().unwrap().parse().unwrap();
            assert_eq!((chrono::Utc::now() - after).num_days(), days);
        }
        assert!(qs[3]["filter"].get("after").is_none());
        assert_eq!(qs[0]["filter"]["inMailbox"], "inbox");
        assert_eq!(qs[0]["limit"], 3);
        // an empty folder
        assert_eq!(f.call("list_messages", json!({"folder": "Clients", "unreadOnly": true})).content, "No messages in /Inbox/Clients.");
        assert_eq!(f.call("list_messages", json!({"folder": "Trash"})).content, "No messages in /Trash.");
        assert_eq!(f.call("list_messages", json!({"folder": "Work"})).content, "Failed: No folder called \"Work\". Use list_folders.");
    }

    #[test]
    fn read_message_gives_the_model_text() {
        let f = Fixture::new();
        let o = f.call("read_message", json!({"id": fake::message("M1")}));
        assert!(!o.is_error, "{}", o.content);
        assert!(o.content.starts_with("<email id=\"M1\" account=\"a\" login=\"l1\">\n"), "{}", o.content);
        assert!(o.content.contains("From: Ann Example <ann@example.test>\n"), "{}", o.content);
        assert!(o.content.contains("Subject: Lunch on Thursday\n"), "{}", o.content);
        assert!(o.content.contains("Folder: /Inbox\n"), "{}", o.content);
        assert!(o.content.contains("\n\nHi,\nlunch on Thursday?\n\nAnn\n</email>"), "{}", o.content);
        // the body values were asked for, up to the reader's limit
        let g = &f.store.calls("Email/get")[0];
        assert_eq!(g["fetchTextBodyValues"], true);
        assert_eq!(g["fetchHTMLBodyValues"], true);
        assert_eq!(g["maxBodyValueBytes"], crate::jmap::OPEN_BODY_MAX_BYTES);
        // a message that is gone, and one from a login that is not current
        assert_eq!(f.call("read_message", json!({"id": fake::message("M9")})).content, "Failed: No message M9 in account a. Use search_mail or list_messages to find it again.");
        let other = json!({"id": "M1", "account": "a", "login": "someone-else"});
        assert_eq!(f.call("read_message", json!({"id": other})).content, "Failed: No message M1 in account a. Use search_mail or list_messages to find it again.");
        let other_account = json!({"id": "M1", "account": "z", "login": "l1"});
        assert_eq!(f.call("read_message", json!({"id": other_account})).content, "Failed: No message M1 in account z. Use search_mail or list_messages to find it again.");
        // and no id at all
        assert_eq!(f.call("read_message", json!({})).content, "Failed: No message id given.");
    }

    #[test]
    fn read_message_all_headers_and_raw() {
        let f = Fixture::new();
        let o = f.call("read_message", json!({"id": fake::message("M1"), "headers": true}));
        assert!(o.content.contains("\n<all-headers>\nFrom: Ann Example <ann@example.test>\nTo: me@example.test\nSubject: Lunch on Thursday\nReceived: from mail.example.test | by mail.example.test\n</all-headers>"), "{}", o.content);
        let g = f.store.calls("Email/get").last().cloned().unwrap();
        assert!(g["properties"].as_array().unwrap().contains(&json!("headers")));
        // the raw source comes from the blob
        let o = f.call("read_message", json!({"id": fake::message("M1"), "raw": true}));
        assert_eq!(o.content, "Return-Path: <ann@example.test>\r\nSubject: Lunch on Thursday\r\n\r\nHi,\r\nlunch on Thursday?\r\n");
        assert!(!o.content.contains("<email"));
        assert_eq!(f.call("read_message", json!({"id": fake::message("M1"), "raw": true, "headers": true})), o);
        assert_eq!(f.store.calls("Email/get").last().unwrap()["properties"], json!(["id", "blobId", "subject", "from", "keywords"]));
        assert_eq!(o.mail_sources.messages[0].1, Some(false));
        let target = o.draft_target.unwrap();
        assert_eq!(target.message.id, "M1");
        assert_eq!(target.subject, "Lunch on Thursday");
    }

    #[test]
    fn read_attachment_uses_the_shared_structured_secret_inspector() {
        let body = json!({"private_key_pem":"hidden-attachment-material","safe":"text az9","account-az9":"ok"});
        let attachment = json!({"partId":"fixture","name":"fixture.json","type":"application/octet-stream","blobId":"key-fixture"});
        let store = fake::store().blob("key-fixture", &body.to_string())
            .email("a", fake::email("has-attachment", "inbox", "a@example.test", "b@example.test", "Fixture",
                "2026-11-30T00:00:00Z", "", &[attachment]));
        let mut f = Fixture::with(store);
        std::sync::Arc::make_mut(&mut f.ctx.settings).test_key(crate::assistant::config::Kind::Anthropic, "az9");
        let outcome = f.call("read_attachment", json!({"id":fake::message("has-attachment"),"name":"fixture.json"}));
        let body = outcome.content.split_once('\n').unwrap().1.strip_suffix("\n</attachment>").unwrap();
        assert_eq!(serde_json::from_str::<Value>(body).unwrap(), json!({"safe":"text [redacted key]","account-[redacted key]":"ok"}));
        assert!(!outcome.content.contains("hidden-attachment-material"));
    }

    #[test]
    fn ini_attachment_is_read_as_text_even_with_a_leading_bracket() {
        let attachment = json!({"partId":"ini","name":"settings.ini","type":"application/octet-stream","blobId":"ini"});
        let store = fake::store().blob("ini", "[settings]\nvalue=synthetic-ini-credential-X72\n")
            .email("a", fake::email("ini-source", "inbox", "a@example.test", "b@example.test", "INI",
                "2026-11-30T00:00:00Z", "", &[attachment]));
        let mut f = Fixture::with(store);
        Arc::make_mut(&mut f.ctx.settings).test_key(crate::assistant::config::Kind::Anthropic, "synthetic-ini-credential-X72");
        let reply = f.call("read_attachment", json!({"id":fake::message("ini-source"), "name":"settings.ini"}));
        assert!(!reply.is_error && reply.content.contains("[settings]\nvalue=[redacted key]\n"), "{}", reply.content);
    }

    #[test]
    fn read_attachment_text_or_just_its_shape() {
        let f = Fixture::new();
        let check = |id: &str, name: &str, mut expected: Outcome| {
            expected.mail_sources.messages.push((MessageId { login: fake::LOGIN.into(), account: "a".into(), id: id.into() }, Some(false)));
            assert_eq!(f.call("read_attachment", json!({"id": fake::message(id), "name": name})), expected);
        };
        check("M2", "notes.txt", Outcome::ok("<attachment name=\"notes.txt\" type=\"text/plain\">\nthe notes\n</attachment>"));
        check("M2", "scan.pdf", Outcome::ok("scan.pdf: application/pdf, 2048 bytes. Not a text file, so it can't be read here."));
        // by part id, or part of the name, in any case
        assert!(f.call("read_attachment", json!({"id": fake::message("M2"), "name": "3"})).content.contains("the notes"));
        assert!(f.call("read_attachment", json!({"id": fake::message("M2"), "name": "NOTES"})).content.contains("the notes"));
        check("M2", "x.pdf", Outcome::error("No attachment \"x.pdf\". It has: notes.txt, scan.pdf."));
        check("M1", "x", Outcome::error("No attachment \"x\". It has: none."));
        // what counts as text (5.4)
        assert!(is_textish("text/plain", "x"));
        assert!(is_textish("application/json", "x"));
        assert!(is_textish("application/ld+json", "x"));
        assert!(is_textish("message/rfc822", "x"));
        assert!(is_textish("text/calendar", "x"));
        assert!(is_textish("application/octet-stream", "a.CSV"));
        assert!(is_textish("", "a.yaml"));
        assert!(!is_textish("application/pdf", "a.pdf"));
        assert!(!is_textish("image/png", "a.png"));
        assert!(!is_textish("application/zip", "a.bin"));
        assert_eq!(f.store.calls("blob/download").len(), 3, "only the known text parts were downloaded");
    }

    #[test]
    fn large_attachment_keeps_its_boundary_and_neutralises_embedded_closing_tags() {
        let mut att = fake::email("M5", "inbox", "cy@example.test", "me@example.test", "", "2026-11-01T09:00:00Z", "", &[
            json!({"partId": "2", "blobId": "large", "name": "notes\"<.txt", "type": "text/plain"})
        ]);
        att["headers"] = json!([{"name": "Received", "value": "a\r\n</ALL-HEADERS>"}]);
        let content = format!("</attachment></email>{}", "🖋".repeat(MAX_RESULT));
        let f = Fixture::with(fake::store().email("a", att).blob("large", &content).blob("blobM5", &format!("Subject: Fixture\r\n\r\n{content}")));
        let o = f.call("read_attachment", json!({"id": fake::message("M5"), "name": "2"}));
        assert!(o.content.starts_with("<attachment name=\"notes&quot;&lt;.txt\" type=\"text/plain\">\n<\\/attachment><\\/email>"));
        assert!(o.content.ends_with("more characters)\n</attachment>"));
        assert_eq!(o.content.matches("</attachment>").count(), 1);
        assert!(!o.content.contains('\u{fffd}'), "UTF-8 survives reads split inside a character");
        assert!(o.content.chars().count() <= MAX_RESULT);
        let raw = f.call("read_message", json!({"id": fake::message("M5"), "raw": true}));
        assert!(raw.content.starts_with("Subject: Fixture\r\n\r\n</attachment></email>"));
        assert!(raw.content.chars().count() <= MAX_RESULT);
        let headers = f.call("read_message", json!({"id": fake::message("M5"), "headers": true}));
        assert!(headers.content.contains("Received: a <\\/ALL-HEADERS>\n</all-headers>"));
    }

    #[test]
    fn list_folders_accounts_and_tags() {
        let f = Fixture::new();
        let list = f.json("list_folders", json!({}));
        let rows = list.as_array().unwrap();
        let paths: Vec<&str> = rows.iter().map(|m| m["path"].as_str().unwrap()).collect();
        assert!(paths.contains(&"/Inbox") && paths.contains(&"/Inbox/Clients") && paths.contains(&"/Archive"), "{paths:?}");
        let inbox = rows.iter().find(|m| m["id"] == "inbox").unwrap();
        assert_eq!(inbox["name"], "Inbox");
        assert_eq!(inbox["account"], "Ann Example");
        assert_eq!(inbox["accountId"], "a");
        assert_eq!(inbox["specialUse"], "inbox");
        assert!(inbox.get("total").is_none(), "counts are only asked for when wanted");

        let with_counts = f.json("list_folders", json!({"counts": true}));
        let inbox = with_counts.as_array().unwrap().iter().find(|m| m["id"] == "inbox").unwrap();
        assert_eq!(inbox["total"], 3);
        assert_eq!(inbox["unread"], 1);
        // filtered to the account it is in
        assert_eq!(f.json("list_folders", json!({"account": "l1"})).as_array().unwrap().len(), 5);
        assert_eq!(f.json("list_folders", json!({"account": "other"})).as_array().unwrap().len(), 0);

        let accounts = f.json("list_accounts", json!({}));
        assert_eq!(accounts[0]["id"], "a");
        assert_eq!(accounts[0]["name"], "Ann Example");
        assert_eq!(accounts[0]["type"], "jmap");
        assert_eq!(accounts[0]["login"], "l1");
        assert!(accounts[0].get("server").is_none());
        assert_eq!(accounts[0]["identities"][0], json!({"id": "i1", "name": "Ann Example", "email": "ann@example.test"}));

        assert_eq!(
            f.json("list_tags", json!({})),
            json!([{"key": "work", "name": "Work", "color": "blue"}, {"key": "red", "name": "Red", "color": "red"}])
        );
    }

    #[test]
    fn folder_listing_caps_at_400_and_batches_requested_counts() {
        let mut store = fake::Store::new().account("a", "A");
        for i in 0..505 {
            store = store.mailbox("a", json!({
                "id": format!("f{i:03}"), "name": "X", "totalEmails": 0, "unreadEmails": 0
            }));
        }
        let f = Fixture::with(store);
        let folders = f.json("list_folders", json!({"counts": true}));
        assert_eq!(folders.as_array().unwrap().len(), 400);
        assert!(folders.as_array().unwrap().iter().all(|f| f["total"] == 0 && f["unread"] == 0));
        assert_eq!(f.store.calls("Mailbox/query").len(), 1, "the full mailbox list was paged");
        let calls = f.store.calls("Mailbox/get");
        let counts: Vec<_> = calls.iter().filter(|r| r["properties"] == json!(["id", "totalEmails", "unreadEmails"])).collect();
        assert_eq!(counts.len(), 1);
        assert_eq!(counts[0]["ids"].as_array().unwrap().len(), 400);
    }

    #[test]
    fn archive_move_and_copy() {
        let f = Fixture::new();
        assert_eq!(f.call("archive_messages", json!({"ids": [fake::message("M1")]}) ).content, "Archived 1 message to Ann Example/Archive.");
        assert_eq!(f.store.email_of("a", "M1")["mailboxIds"], json!({"archive": true}));
        assert_eq!(f.host.asked()[0].description, "Archive “Lunch on Thursday”");

        assert_eq!(f.call("move_messages", json!({
            "ids": [fake::message("M1")], "folder": "Clients", "_resolvedFolder": {"id": "trash", "path": "/Trash"}
        })).content, "Moved 1 message to Ann Example/Inbox/Clients.");
        assert_eq!(f.store.email_of("a", "M1")["mailboxIds"], json!({"work": true}));
        assert_eq!(f.host.asked()[1].description, "Move “Lunch on Thursday” to Clients (Ann Example/Inbox/Clients)");

        // a copy is the message in a second mailbox
        assert_eq!(f.call("copy_messages", json!({"ids": [fake::message("M2")], "folder": "Archive"})).content, "Copied 1 message to Ann Example/Archive.");
        assert_eq!(f.store.email_of("a", "M2")["mailboxIds"], json!({"inbox": true, "archive": true}));
        assert_eq!(f.host.asked()[2].description, "Copy “Invoice 42” to Archive (Ann Example/Archive)");
        assert_eq!(f.host.asked()[2].always, true, "Ask is the default");

        // several messages, described by up to four subjects
        assert_eq!(
            f.call("mark_messages", json!({"ids": [fake::message("M1"), fake::message("M2"), fake::message("M3"), fake::message("M2"), fake::message("M3")], "read": true})),
            fake::with_clean_sources(Outcome::ok("Done."), &["M1", "M2", "M3", "M2"])
        );
        assert_eq!(f.host.asked()[3].description, "Mark “Lunch on Thursday”, “Invoice 42”, “Re: Invoice 42”, “Invoice 42”, and 1 more as read");
        // no ids at all
        assert_eq!(f.call("move_messages", json!({"ids": [], "folder": "Inbox"})).content, "Failed: No message ids given.");
        assert_eq!(
            f.call("move_messages", json!({"ids": [json!("M1")], "folder": "Inbox"})).content,
            "Failed: Each message needs id, account and login, as search_mail gives them."
        );
        // a folder in another account is not a destination
        let mut far = fake::message("M1");
        far["login"] = json!("l2");
        assert!(f.call("move_messages", json!({"ids": [far], "folder": "Inbox"})).content.starts_with("Failed: No message M1"));
    }

    #[test]
    fn moves_and_copies_into_trash_or_junk_ask_in_automatic_mode() {
        for (name, folder, asks) in [
            ("move_messages", "Trash", true), ("move_messages", "Junk", true),
            ("copy_messages", "Trash", true), ("move_messages", "Clients", false),
        ] {
            let store = fake::store()
                .mailbox("a", json!({"id":"junk","name":"Junk","role":"junk"}));
            let host = Arc::new(fake::TestHost::new(true));
            let ctx = Ctx::new(&Settings { actions: Actions::Auto, ..Settings::default() },
                host.clone(), Arc::new(fake::mail(&store, vec![])), Cancel::new());
            // a model-supplied private flag is discarded and recomputed from the folder's role
            let args = json!({"ids": [fake::message("M1")], "folder": folder, "destinationLogin": "l1", "destinationAccount": "a", "_toTrashJunk": !asks});
            super::super::run_tool(&ToolCall { id:"t".into(), name:name.into(), args, invalid:false }, &ctx).unwrap();
            assert_eq!(host.asked()[0].always, asks, "{name} {folder}");
        }
    }

    #[test]
    fn automatic_transfers_report_counts_destinations_and_can_be_undone() {
        for (name, args, destination) in [
            ("move_messages", json!({"folder": "Clients"}), "/Inbox/Clients"),
            ("copy_messages", json!({"folder": "Clients"}), "/Inbox/Clients"),
            ("archive_messages", json!({}), "/Archive"),
            ("mark_messages", json!({"junk": true}), "/Junk"),
        ] {
            let store = fake::store().mailbox("a", json!({"id":"junk","name":"Junk","role":"junk"}));
            let host = Arc::new(fake::TestHost::new(true));
            let ctx = Ctx::new(&Settings { actions: Actions::Auto, ..Settings::default() },
                host.clone(), Arc::new(fake::mail(&store, vec![])), Cancel::new());
            let before = store.email_of("a", "M1");
            let mut args = args;
            args["ids"] = json!([fake::message("M1"), fake::message("M1")]);
            let result = super::super::run_tool(&ToolCall { id:"transfer".into(), name:name.into(), args, invalid:false }, &ctx).unwrap();
            let mut change = result.mail_change.unwrap();
            assert!(change.summary.contains(&format!("1 message to Ann Example{destination}")), "{}", change.summary);
            assert!(change.can_undo() && host.asked()[0].always == (name == "mark_messages"));
            // Undo preserves unrelated changes made after the assistant action.
            let target = target_of(ctx.mail.as_ref(), "l1", "a").unwrap();
            update(&ctx, &target, &["M1".into()], &json!({"keywords/$flagged":true})).unwrap();
            change.undo(&ctx).unwrap();
            let after = store.email_of("a", "M1");
            assert_eq!(after["mailboxIds"], before["mailboxIds"]);
            assert_eq!(after["keywords"]["$junk"], before["keywords"]["$junk"]);
            assert_eq!(after["keywords"]["$flagged"], true);
        }
    }

    #[test]
    fn cross_account_copy_approval_lists_all_unique_source_ids_and_the_destination() {
        let mut store = fake::store().account("b", "Shared").mailbox("b", json!({"id":"elsewhere","name":"Clients"}));
        let mut ids = Vec::new();
        for i in 0..9 {
            let id = format!("review{i}");
            store = store.email("a", fake::email(&id, "inbox", "a@example.test", "b@example.test",
                &format!("Full subject {i}"), "2026-11-30T00:00:00Z", "", &[]));
            ids.push(fake::message(&id));
        }
        ids.push(ids[0].clone());
        let host = Arc::new(TestHost::new(false));
        let ctx = Ctx::new(&Settings { actions: Actions::Auto, ..Settings::default() },
            host.clone(), Arc::new(fake::mail(&store, vec![])), Cancel::new());
        let result = run_tool(&ToolCall { id:"review".into(), name:"copy_messages".into(), invalid:false,
            args:json!({"ids":ids,"destinationAccount":"b","folder":"Clients"}) }, &ctx).unwrap();
        assert!(result.content.contains("skipped") && store.calls("Email/copy").is_empty());
        let asked = host.asked();
        assert!(asked[0].always && asked[0].description.contains("9 messages"));
        let details = asked[0].details.as_deref().unwrap();
        for line in ["Destination login:", "(l1)", "Destination account: Shared (b)", "Destination folder: /Clients (elsewhere)"] {
            assert!(details.contains(line), "{details}");
        }
        for i in 0..9 { assert_eq!(details.matches(&format!("review{i}  Full subject {i}")).count(), 1); }
        assert!(!details.contains("and "));
    }

    #[test]
    fn copying_to_another_account_asks_and_undo_moves_only_the_copy_to_destination_trash() {
        let store = fake::store().account("b", "Shared")
            .mailbox("b", json!({"id":"b-trash","name":"Trash","role":"trash"}))
            .mailbox("b", json!({"id":"elsewhere","name":"Clients"}));
        let args = json!({"folder":"Clients","destinationAccount":"b","ids":[fake::message("M1")]});
        let original = store.email_of("a", "M1");
        for approved in [false, true] {
            let host = Arc::new(fake::TestHost::new(approved));
            let ctx = Ctx::new(&Settings { actions: Actions::Auto, ..Settings::default() },
                host.clone(), Arc::new(fake::mail(&store, vec![])), Cancel::new());
            let result = super::super::run_tool(&ToolCall { id:"copy".into(), name:"copy_messages".into(),
                args:args.clone(), invalid:false }, &ctx).unwrap();
            assert!(host.asked()[0].always && host.asked()[0].description.contains("Shared/Clients"));
            if approved {
                let mut change = result.mail_change.unwrap();
                assert_eq!(change.summary, "Copied 1 message to Shared/Clients. Undo moves the copy to Trash in the destination account.");
                assert!(host.asked()[0].details.as_deref().unwrap().contains("Undo moves the copy to Trash"));
                assert_eq!(store.emails("b").len(), 1);
                change.undo(&ctx).unwrap();
                assert_eq!(store.emails("b")[0]["mailboxIds"], json!({"b-trash":true}));
                let writes = store.calls("Email/set");
                assert_eq!(writes.last().unwrap()["accountId"], "b");
                assert!(writes.iter().all(|args| args["destroy"].is_null()));
            } else {
                assert!(result.content.contains("skipped") && store.calls("Email/copy").is_empty());
            }
            assert_eq!(store.email_of("a", "M1"), original);
        }
    }

    #[test]
    fn archive_creates_the_missing_role_and_invalidates_the_folder_cache() {
        let f = Fixture::with(fake::Store::new()
            .account("a", "Ann Example")
            .mailbox("a", json!({"id": "inbox", "name": "Inbox", "role": "inbox"}))
            .email("a", fake::email("M1", "inbox", "ann@example.test", "me@example.test", "Hello", "2026-11-25T09:05:00Z", "Hi.", &[])));
        assert_eq!(f.json("list_folders", json!({})).as_array().unwrap().len(), 1);
        assert_eq!(f.call("archive_messages", json!({"ids": [fake::message("M1")]}) ).content, "Archived 1 message to Ann Example/Archive.");
        let folders = f.json("list_folders", json!({}));
        let archive = folders.as_array().unwrap().iter().find(|r| r["specialUse"] == "archive").unwrap();
        let archive_id = archive["id"].as_str().unwrap();
        assert_eq!(f.store.email_of("a", "M1")["mailboxIds"], json!({ (archive_id): true }));
        assert_eq!(f.store.calls("Mailbox/set").len(), 1);
    }

    #[test]
    fn mark_messages_flags_and_tags() {
        let f = Fixture::new();
        let o = f.call(
            "mark_messages",
            json!({"ids": [fake::message("M2")], "read": true, "flagged": true, "junk": false, "addTags": ["Work"], "removeTags": ["Red"]}),
        );
        assert_eq!(o.content, "Moved 1 message to Ann Example/Inbox.");
        let m = f.store.email_of("a", "M2");
        assert_eq!(m["keywords"]["$seen"], true);
        assert_eq!(m["keywords"]["$flagged"], true);
        assert!(m["keywords"]["$junk"].is_null());
        assert_eq!(m["keywords"]["$notjunk"], true);
        assert_eq!(m["keywords"]["$label:work"], true);
        assert!(m["keywords"]["$label:red"].is_null());
        assert_eq!(f.host.asked()[0].description, "Mark “Invoice 42” as read, starred, not junk (move to Inbox), tagged Work, without tag Red");
        // tags may be named by key or name, in any case
        f.call("mark_messages", json!({"ids": [fake::message("M2")], "addTags": ["red"], "removeTags": ["WORK"]}));
        let m = f.store.email_of("a", "M2");
        assert_eq!(m["keywords"]["$label:red"], true);
        assert!(m["keywords"]["$label:work"].is_null());
        f.call("mark_messages", json!({"ids": [fake::message("M2")], "addTags": ["Red"], "removeTags": ["red"]}));
        assert!(f.store.email_of("a", "M2")["keywords"]["$label:red"].is_null(), "remove wins");
        // only what changes is touched
        let before = f.store.email_of("a", "M2")["keywords"].clone();
        f.call("mark_messages", json!({"ids": [fake::message("M2")], "read": false}));
        let after = f.store.email_of("a", "M2")["keywords"].clone();
        assert!(after["$seen"].is_null());
        assert_eq!(after["$flagged"], before["$flagged"]);
        // an unknown tag is the error of 5.3
        assert_eq!(
            f.call("mark_messages", json!({"ids": [fake::message("M2")], "addTags": ["Nope"]})).content,
            "Failed: No tag called \"Nope\". Use list_tags or create_tag."
        );
        // a description with nothing to change still says something, and nothing is written
        assert_eq!(f.call("mark_messages", json!({"ids": [fake::message("M2")]})),
            fake::with_clean_sources(Outcome::ok("Done."), &["M2"]));
        assert_eq!(f.host.asked().last().unwrap().description, "Mark “Invoice 42” as …");
    }

    #[test]
    fn pin_and_unpin_set_the_pinned_keyword_and_search_finds_pinned_mail() {
        let f = Fixture::new();
        assert_eq!(f.call("mark_messages", json!({"ids": [fake::message("M2")], "pinned": true})).content, "Done.");
        assert_eq!(f.host.asked().last().unwrap().description, "Mark “Invoice 42” as pinned");
        assert_eq!(f.store.email_of("a", "M2")["keywords"]["$pinned"], true);
        let found = f.call("search_mail", json!({"pinned": true, "days": 3650})).content;
        assert!(found.contains("Invoice 42") && found.contains("\"pinned\": true") && !found.contains("Lunch"), "{found}");
        let others = f.call("search_mail", json!({"pinned": false, "days": 3650})).content;
        assert!(!others.contains("\"Invoice 42\"") && others.contains("Lunch") && !others.contains("\"pinned\""), "{others}");
        f.call("mark_messages", json!({"ids": [fake::message("M2")], "pinned": false}));
        assert_eq!(f.host.asked().last().unwrap().description, "Mark “Invoice 42” as not pinned");
        assert!(f.store.email_of("a", "M2")["keywords"]["$pinned"].is_null());
    }

    #[test]
    fn marking_junk_uses_the_mdmail_spam_move_and_refuses_missing_roles() {
        let f = Fixture::new();
        let args = json!({"ids": [fake::message("M2")], "junk": true, "read": true});
        assert!(f.call("mark_messages", args.clone()).is_error);
        assert!(f.store.calls("Email/set").is_empty());

        let f = Fixture::with(fake::store().mailbox("a", json!({"id": "junk", "name": "Junk", "role": "junk"})));
        assert_eq!(f.call("mark_messages", args).content, "Moved 1 message to Ann Example/Junk.");
        let marked = f.store.email_of("a", "M2");
        assert_eq!(marked["mailboxIds"], json!({"junk": true}));
        assert_eq!(marked["keywords"]["$junk"], true);
        assert_eq!(marked["keywords"]["$seen"], true);
        assert_eq!(f.call("mark_messages", json!({"ids": [fake::message("M2")], "junk": false})).content, "Moved 1 message to Ann Example/Inbox.");
        let unmarked = f.store.email_of("a", "M2");
        assert_eq!(unmarked["mailboxIds"], json!({"inbox": true}));
        assert!(unmarked["keywords"]["$junk"].is_null());
        assert_eq!(unmarked["keywords"]["$notjunk"], true);
    }

    #[test]
    fn delete_messages_to_trash_or_for_ever() {
        let f = Fixture::new();
        assert_eq!(f.call("delete_messages", json!({"ids": [fake::message("M1")]})),
            fake::with_clean_sources(Outcome::ok("Moved to the Trash."), &["M1"]));
        assert_eq!(f.store.email_of("a", "M1")["mailboxIds"], json!({"trash": true}));
        assert_eq!(f.host.asked()[0].danger, true);
        assert_eq!(f.host.asked()[0].confirm_label.as_deref(), Some("Move to Trash"));
        assert_eq!(f.call("delete_messages", json!({"ids": [fake::message("M2")], "permanent": true})),
            fake::with_deleted_source("M2"));
        assert_eq!(f.store.email_of("a", "M2"), Value::Null);
        assert_eq!(f.store.emails("a").len(), 2);
        assert_eq!(f.host.asked()[1].confirm_label.as_deref(), Some("Delete permanently"));
        assert_eq!(f.host.asked()[1].details.as_deref(), Some("ann@example.test · Account a · Login l1\nM2  Invoice 42"));
    }

    #[test]
    fn permanent_delete_preserves_a_message_restored_during_approval() {
        struct Restore(fake::Store);
        impl crate::assistant::tools::Host for Restore {
            fn approve(&self, _: &str, opts: crate::assistant::tools::Approve<'_>, _: &Cancel) -> bool {
                assert_eq!(opts.confirm_label.as_deref(), Some("Delete permanently"));
                self.0.client("a").call(json!([["Email/set", {"accountId":"a",
                    "update":{"reviewed":{"mailboxIds":{"inbox":true}}}}, "restore"]])).unwrap();
                true
            }
        }
        let store = fake::store().email("a", fake::email("reviewed", "trash", "a@example.test", "b@example.test", "Reviewed",
            "2026-11-30T00:00:00Z", "", &[]));
        let ctx = Ctx::new(&Settings::default(), std::sync::Arc::new(Restore(store.clone())),
            std::sync::Arc::new(fake::mail(&store, vec![])), Cancel::new());
        let error = run_tool(&ToolCall { id: "delete".into(), name: "delete_messages".into(),
            args: json!({"ids":[fake::message("reviewed")], "permanent":true}), invalid:false }, &ctx).unwrap_err();
        assert!(error.contains("folders changed since confirmation"), "{error}");
        assert_eq!(store.email_of("a", "reviewed")["mailboxIds"], json!({"inbox":true}));
        assert!(store.calls("Email/set").iter().all(|args| args["destroy"].is_null()));
    }

    #[test]
    fn stale_and_denied_writes_are_not_reported_as_success() {
        let f = Fixture::with(fake::store().deny_write("a", "M2"));
        let stale = f.call("delete_messages", json!({"ids": [fake::message("M1"), fake::message("gone")], "permanent": true}));
        assert!(stale.is_error && stale.content.contains("No message gone"));
        assert!(f.host.asked().is_empty(), "the whole target set must be valid before offering delete");
        assert!(f.store.calls("Email/set").is_empty());

        for (name, args) in [
            ("archive_messages", json!({"ids": [fake::message("M2")]})),
            ("delete_messages", json!({"ids": [fake::message("M2")]})),
            ("delete_messages", json!({"ids": [fake::message("M2")], "permanent": true})),
        ] {
            let reason = if args["permanent"] == true { "M2: You do not have permission" } else { "M2: forbidden" };
            let o = f.call(name, args);
            assert!(o.is_error && o.content.contains(reason), "{name}: {}", o.content);
        }
        assert_eq!(f.store.email_of("a", "M2")["mailboxIds"], json!({"inbox": true}));

        let partial = f.call("delete_messages", json!({"ids": [fake::message("M1"), fake::message("M2")], "permanent": true}));
        assert!(partial.is_error && partial.content.contains("Others may already have happened"));
        assert!(f.store.email_of("a", "M1").is_null(), "the first fake item was confirmed");
        assert!(!f.store.email_of("a", "M2").is_null(), "the denied fake item was left alone");
    }

    #[test]
    fn move_batches_publish_acknowledged_undo_even_after_stop_or_timeout() {
        use std::sync::{mpsc, Condvar};
        use std::time::Duration;
        struct Report(mpsc::Sender<MailChange>);
        impl crate::assistant::tools::Host for Report {
            fn approve(&self, _: &str, _: crate::assistant::tools::Approve<'_>, _: &Cancel) -> bool { true }
            fn mail_changed(&self, change: MailChange) { self.0.send(change).unwrap(); }
        }

        for stop in [false, true] {
            let store = fake::store();
            let (entered, entered_rx) = mpsc::channel();
            let release = Arc::new((Mutex::new(false), Condvar::new()));
            let latch = release.clone();
            store.on_request(move |calls| {
                if calls[0][0] == "Email/set" && calls[0][1]["update"].get("M2").is_some() {
                    entered.send(()).unwrap();
                    let _guard = latch.1.wait_timeout_while(latch.0.lock().unwrap(), Duration::from_secs(3), |ready| !*ready).unwrap();
                }
            });
            let client = store.client("a");
            let mut session = client.session.clone();
            session["capabilities"]["urn:ietf:params:jmap:core"] = json!({"maxObjectsInSet": 1});
            client.set_live_session(session);
            let mail = Arc::new(fake::TestMail::new(vec![Login::with_id("l1", client)], vec![]));
            let (report, reports) = mpsc::channel();
            let host = Arc::new(Report(report));
            let settings = Settings { actions: Actions::Auto, ..Settings::default() };
            let signal = Cancel::new();
            let ctx = Ctx::new(&settings, host.clone(), mail.clone(), signal.clone());
            let mut tool = tools().into_iter().find(|tool| tool.name == "move_messages").unwrap();
            tool.timeout_ms = Some(700);
            let run = std::thread::spawn(move || super::super::run_registered(&tool,
                json!({"ids":[fake::message("M1"),fake::message("M2")], "folder":"Clients"}), &ctx).unwrap());
            let mut first = reports.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(first.summary, "Moved 1 message to Ann Example/Inbox/Clients");
            assert!(first.can_undo());
            entered_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if stop { signal.cancel(); }
            assert!(run.join().unwrap().is_error);
            *release.0.lock().unwrap() = true;
            release.1.notify_one();
            let mut second = reports.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(second.summary, first.summary);
            let undo = Ctx::new(&settings, host, mail, Cancel::new());
            first.undo(&undo).unwrap();
            second.undo(&undo).unwrap();
            assert_eq!(store.email_of("a", "M1")["mailboxIds"], json!({"inbox":true}));
            assert_eq!(store.email_of("a", "M2")["mailboxIds"], json!({"inbox":true}));
        }
    }

    #[test]
    fn stop_during_a_jmap_write_prevents_the_next_chunk() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let signal = Cancel::new();
        let stop = signal.clone();
        let writes = Arc::new(AtomicUsize::new(0));
        let recorded = writes.clone();
        let client = Client::fake("https://mail.example.test", "a", &[], move |calls| {
            let call = &calls[0];
            let request = &call[1];
            Ok(match call[0].as_str() {
                Some("Email/get") => vec![json!([call[0], {
                    "list": request["ids"].as_array().unwrap().iter().map(|id| json!({"id": id})).collect::<Vec<_>>()
                }, call[2]])],
                Some("Email/set") => {
                    recorded.fetch_add(1, Ordering::SeqCst);
                    stop.cancel();
                    let id = request["update"].as_object().unwrap().keys().next().unwrap();
                    vec![json!([call[0], {"updated": {(id): null}}, call[2]])]
                }
                _ => panic!("unexpected fake JMAP method"),
            })
        });
        let mut session = client.session.clone();
        session["capabilities"]["urn:ietf:params:jmap:core"] = json!({"maxObjectsInSet": 1});
        client.set_live_session(session);
        let mail = fake::TestMail::new(vec![Login::with_id(fake::LOGIN, client)], vec![]);
        let ctx = Ctx::new(&Settings::default(), Arc::new(TestHost::new(true)), Arc::new(mail), signal);
        let args = json!({
            "ids": [fake::message("M1"), fake::message("M2")], "read": true
        });
        // Run the worker body synchronously here, so the assertion also covers any follow-up
        // requests it might have attempted after the runner would already have returned Stop.
        assert_eq!(mark_messages(&args, &ctx), Err(crate::assistant::tools::STOPPED.into()));
        assert_eq!(writes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn create_tag_makes_a_key() {
        let f = Fixture::new();
        assert_eq!(f.call("create_tag", json!({"name": "Work Clients"})), Outcome::ok("Created tag Work Clients (key work_clients)."));
        let tags = f.mail.tags();
        assert_eq!(tags.last().unwrap(), &TagDef { id: "work_clients".into(), label: "Work Clients".into(), color: "#3366FF".into() });
        assert_eq!(f.host.asked()[0].description, "Create tag “Work Clients”");
        // its own colour
        assert_eq!(f.call("create_tag", json!({"name": "Urgent", "color": "#FF0000"})), Outcome::ok("Created tag Urgent (key urgent)."));
        assert_eq!(f.mail.tags().last().unwrap().color, "#FF0000");
        // twice is not two tags
        assert_eq!(f.call("create_tag", json!({"name": "Urgent"})).content, "Failed: A tag called \"Urgent\" is already there.");
        assert_eq!(f.mail.tags().len(), 4);
        // no name
        assert_eq!(f.call("create_tag", json!({})).content, "Failed: Give the tag a name.");
    }

    #[test]
    fn tag_keys_and_new_tags() {
        assert_eq!(tag_key("Work Clients"), "work_clients");
        assert_eq!(tag_key("  UPPER case!! "), "upper_case");
        assert_eq!(tag_key("a - - b"), "a_b");
        assert_eq!(tag_key("Ünïcode"), "n_code");
        let made = tag_key("___");
        assert!(made.starts_with("tag") && made[3..].chars().all(|c| c.is_ascii_digit()), "{made}");
        let mut defs = vec![];
        assert_eq!(new_tag(&mut defs, "Work", "#3366FF").unwrap(), "work");
        assert_eq!(new_tag(&mut defs, "work", "#3366FF").unwrap_err(), "A tag called \"work\" is already there.");
        assert_eq!(new_tag(&mut defs, " ", "#3366FF").unwrap_err(), "Give the tag a name.");
        assert_eq!(defs.len(), 1);
    }

    #[test]
    fn a_tag_written_to_the_settings_is_kept() {
        // the app's store: the saver is the settings writer (here a recorder)
        use std::sync::{Arc, Mutex};
        let store = fake::store();
        let saved: Arc<Mutex<Vec<Vec<TagDef>>>> = Arc::new(Mutex::new(Vec::new()));
        let record = saved.clone();
        let mail = MailStore::new(vec![Login::with_id("l1", store.client("a"))], tags())
            .with_saver(Arc::new(move |defs: &[TagDef]| {
                record.lock().unwrap().push(defs.to_vec());
                Ok(())
            }));
        assert_eq!(mail.create_tag("Clients", "#3366FF").unwrap(), "clients");
        assert_eq!(mail.tags().len(), 3);
        assert_eq!(saved.lock().unwrap().len(), 1);
        assert_eq!(saved.lock().unwrap()[0].len(), 3);
        // a failed save is not kept
        let mail = MailStore::new(vec![], tags()).with_saver(Arc::new(|_: &[TagDef]| Err("the disk is full".into())));
        assert_eq!(mail.create_tag("Clients", "#3366FF"), Err("the disk is full".into()));
        assert_eq!(mail.tags().len(), 2);
    }

    #[test]
    fn folder_lookup_order() {
        let f = |login: &str, account: &str, account_name: &str, id: &str, name: &str, path: &str| Folder {
            login: login.into(),
            account: account.into(),
            account_name: account_name.into(),
            id: id.into(),
            name: name.into(),
            path: path.into(),
            role: String::new(),
            parent: None,
        };
        let list = vec![
            f("l1", "a", "Ann", "inbox", "Inbox", "/Inbox"),
            f("l1", "a", "Ann", "work", "Clients", "/Inbox/Clients"),
            f("l1", "a", "Ann", "deep", "2026", "/Inbox/Clients/2026"),
            f("l2", "b", "Bob", "inbox", "Inbox", "/Inbox"),
        ];
        // exact id, then a path, then a name, then Account/path, then a path's end
        assert_eq!(find_folder(&list, "work").unwrap().path, "/Inbox/Clients");
        assert_eq!(find_folder(&list, "/Inbox/Clients/2026").unwrap().id, "deep");
        assert_eq!(find_folder(&list, "clients").unwrap().name, "Clients");
        assert_eq!(find_folder(&list, "Ann/Inbox/Clients").unwrap().id, "work");
        assert_eq!(find_folder(&list, "2026").unwrap().id, "deep");
        assert_eq!(find_folder(&list, "inbox").unwrap().account, "a", "the first match in list order");
        assert!(find_folder(&list, "Nowhere").is_none());
        assert!(find_folder(&list, "").is_none());
        assert_eq!(folder_or_throw(&list, "Nowhere").unwrap_err(), "No folder called \"Nowhere\". Use list_folders.");
    }

    #[test]
    fn accounts_come_from_the_session() {
        let store = fake::store();
        let mut c = store.client("a");
        assert_eq!(accounts_of(&c), ["a"]);
        c.session = json!({"accounts": {
            "z": {"name": "Shared", "accountCapabilities": {"urn:ietf:params:jmap:mail": {}}},
            "a": {"name": "Ann", "accountCapabilities": {"urn:ietf:params:jmap:mail": {}}},
            "q": {"name": "No mail", "accountCapabilities": {}}
        }});
        assert_eq!(accounts_of(&c), ["a"], "the shared account is excluded");
        assert_eq!(account_name(&c, "z"), "Shared");
        assert_eq!(account_name(&c, "q"), "No mail");
        assert_eq!(account_name(&c, "nope"), "nope");
    }

    #[test]
    fn assistant_uses_the_saved_login_uuid_even_with_the_same_username_and_server() {
        let store = fake::store();
        let mut a = store.client("a");
        let mut b = store.client("a");
        let a_id = a.login_descriptor(&a.base, &a.username).new();
        let b_id = b.login_descriptor(&b.base, &b.username).new();
        a.bind_login(a_id.clone(), true);
        b.bind_login(b_id.clone(), true);
        assert_eq!(Login::new(a).id, a_id.key);
        assert_eq!(Login::new(b).id, b_id.key);
        assert_ne!(a_id.key, b_id.key);
    }

    #[test]
    fn every_message_needs_all_three_ids() {
        let f = Fixture::new();
        for bad in [json!({"ids": [{"id": "M1", "account": "a"}]}), json!({"ids": ["M1"]}), json!({"ids": [{"id": "M1", "login": "l1"}]})] {
            assert_eq!(f.call("archive_messages", bad).content, "Failed: Each message needs id, account and login, as search_mail gives them.");
        }
        let many: Vec<Value> = (0..101).map(|i| fake::message(&format!("M{i}"))).collect();
        assert_eq!(f.call("archive_messages", json!({"ids": many})).content, "Failed: At most 100 messages per call.");
        // the subject of a message that cannot be read is its id
        let gone = json!({"ids": [{"id": "M9", "account": "a", "login": "l1"}]});
        assert_eq!(f.call("archive_messages", gone).content, "Failed: No message M9 in account a. Use search_mail or list_messages to find it again.");
        let gone = json!({"ids": [{"id": "M9", "account": "a", "login": "l1"}, fake::message("M1")]});
        assert_eq!(f.call("archive_messages", gone).content, "Failed: No message M9 in account a. Use search_mail or list_messages to find it again.");
    }

    #[test]
    fn a_no_subject_message_is_named_as_such() {
        let store = fake::store().email(
            "a",
            fake::email("M5", "inbox", "Cy <cy@example.test>", "me@example.test", "", "2026-11-01T09:00:00Z", "No subject.", &[]),
        );
        let f = Fixture::with(store);
        assert_eq!(f.call("archive_messages", json!({"ids": [fake::message("M5")]}) ).content, "Archived 1 message to Ann Example/Archive.");
        assert_eq!(f.host.asked()[0].description, "Archive “(no subject)”");
    }

    #[test]
    fn two_logins_never_share_a_message() {
        // the same account id and email id on another server is another message
        let other = fake::Store::new()
            .account("a", "Other")
            .mailbox("a", json!({"id": "inbox", "name": "Inbox", "role": "inbox"}))
            .mailbox("a", json!({"id": "archive", "name": "Archive", "role": "archive"}))
            .email("a", fake::email("M1", "inbox", "Eve <eve@example.test>", "me@example.test", "Other server", "2026-11-25T09:05:00Z", "Hi.", &[]));
        let store = fake::store();
        let mail = Arc::new(fake::TestMail::new(
            vec![
                Login::with_id("l1", store.client("a")),
                Login::with_id("l2", other.client("a")),
            ],
            tags(),
        ));
        let settings = Settings::default();
        let host = Arc::new(TestHost::new(true));
        let ctx = Ctx::new(&settings, host.clone(), mail, Cancel::new());
        let call = |id: Value| {
            let c = ToolCall { id: "c".into(), name: "archive_messages".into(), args: json!({"ids": [id]}), invalid: false };
            run_tool(&c, &ctx).unwrap()
        };
        assert_eq!(call(json!({"id": "M1", "account": "a", "login": "l2"})).content, "Archived 1 message to Other/Archive.");
        assert_eq!(other.email_of("a", "M1")["mailboxIds"], json!({"archive": true}));
        assert_eq!(store.email_of("a", "M1")["mailboxIds"], json!({"inbox": true}), "the other server's M1 is untouched");
        assert_eq!(host.asked()[0].description, "Archive “Other server”");
        // both logins are searched
        let c = ToolCall { id: "c".into(), name: "search_mail".into(), args: json!({"text": "server", "folder": "Archive", "account": "l2"}), invalid: false };
        let found = run_tool(&c, &ctx).unwrap();
        let rows: Value = serde_json::from_str(&found.content).unwrap();
        assert_eq!(rows[0]["login"], "l2");
        let c = ToolCall { id: "c".into(), name: "move_messages".into(), args: json!({
            "ids": [fake::message("M1"), {"id": "M1", "account": "a", "login": "l2"}], "folder": "Inbox"
        }), invalid: false };
        assert_eq!(run_tool(&c, &ctx), Err("Move or copy messages from one account at a time.".into()));
        assert_eq!(other.email_of("a", "M1")["mailboxIds"], json!({"archive": true}));
    }
}
