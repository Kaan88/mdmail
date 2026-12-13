//! The resolved mail view and the exact bulk-read plan derived from the displayed generation.
use crate::{gsearch, jmap, oauth, unified};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Debug, Clone, Default)]
pub struct Request {
    pub query: gsearch::Parsed,
    pub title: String,
    pub account: Option<String>,
    pub reason: Option<String>,
    pub local: Option<LocalView>,
}

/// An ordinary search's navigation scope, before resolving this account's mailbox roles.
#[derive(Debug, Clone)]
pub enum LocalView { Account, Folder(String), Starred, Tag(String) }

impl Request {
    pub fn search(query: gsearch::Parsed, title: String, logins: &[oauth::LoginId]) -> Self {
        let mut request = Self { query, title, ..Self::default() };
        request.reason = request.query.restricted_term_error.clone();
        if let Some(kind) = request.query.content_scopes.iter().find(|kind| !matches!(kind, gsearch::Scope::All | gsearch::Scope::Mail)) {
            request.reason = Some(format!("The {} scope is unavailable in Mail.", kind.name()));
        }
        for qualifier in &request.query.accounts {
            let mut matches = logins.iter().filter(|login| login.matches_qualifier(qualifier));
            let Some(login) = matches.next().filter(|_| matches.next().is_none()) else {
                request.reason.get_or_insert_with(|| format!("Can't resolve account “{qualifier}”."));
                break;
            };
            if request.account.as_ref().is_some_and(|account| account != &login.key) {
                request.reason.get_or_insert_with(|| "Choose one account for this search.".into());
                break;
            }
            request.account = Some(login.key.clone());
        }
        if !request.query.accounts.is_empty() {
            let account = request.account.as_ref().and_then(|key| logins.iter().find(|login| &login.key == key));
            let label = match account {
                Some(login) if request.reason.is_none() && !login.user.is_empty() => login.user.clone(),
                _ => request.query.accounts.join(", "),
            };
            request.title = format!("{} · {label}", request.title);
        }
        request
    }

    pub fn includes(&self, login: &str) -> bool {
        self.account.as_ref().is_none_or(|only| only == login)
    }

    pub fn tag_conditions(&self, login: &str) -> Result<Vec<Value>, String> {
        if self.query.tag_terms.is_empty() { return Ok(Vec::new()); }
        let definitions = crate::tags::defs_for(login);
        self.query.tag_terms.iter().map(|term| {
            let mut matches = definitions.iter().filter(|tag| tag.id.eq_ignore_ascii_case(term) || tag.label.eq_ignore_ascii_case(term));
            let tag = matches.next().filter(|_| matches.next().is_none()).ok_or_else(|| format!("Can't resolve tag “{term}”."))?;
            Ok(crate::mail::tag_filter(&tag.id))
        }).collect()
    }
}

pub fn read_scope_text(scope: &str, query: &gsearch::Parsed) -> String {
    let mut details = format!("In {scope}");
    let mut filters = gsearch::chips(query).into_iter().filter(|(term, _, _)| {
        !matches!(term, gsearch::ChipTerm::Operator("account") | gsearch::ChipTerm::Mailbox)
    }).map(|(_, label, value)| match value.as_str() {
        "" | "Yes" => label,
        _ => format!("{label}: {value}"),
    }).collect::<Vec<_>>();
    if !query.text.is_empty() { filters.push(format!("Text: {}", query.text)); }
    if query.include_trash_and_junk { filters.push("Include Spam and Trash".into()); }
    if !filters.is_empty() { details.push_str(&format!("\n{}", filters.join(" · "))); }
    details
}

pub fn add_read_accounts(details: String, accounts: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    let mut listed = HashSet::new();
    let labels: Vec<_> = accounts.into_iter().filter_map(|account| {
        let account = account.as_ref();
        (!account.is_empty() && !details.contains(account) && listed.insert(account.to_owned())).then(|| account.to_owned())
    }).collect();
    if labels.is_empty() { details } else { format!("{details}\nAccounts: {}", labels.join(", ")) }
}

#[derive(Clone)]
pub struct Source {
    pub route: unified::Source,
    pub boxes: Vec<Value>,
    pub filter: Value,
    pub no_tags: bool,
    pub routed_ids: bool,
    pub binding: Binding,
    pub(crate) display_candidates: Option<Arc<DisplayCandidates>>,
    pub(crate) cursor: Option<crate::unified::SourceCursor>,
}

pub(crate) struct DisplayCandidates {
    email_state: String,
    eligible: Vec<Value>,
}

#[derive(Clone, Default)]
pub enum Binding {
    #[default]
    Filter,
    Folder { root: String, tree: bool },
    Local { view: LocalView, query: gsearch::Parsed, conditions: Vec<Value> },
    Unified { selection: UnifiedSelection, conditions: Vec<Value> },
}

#[derive(Clone)]
pub enum UnifiedSelection { Inbox, Role(&'static str), AllMail(Option<Vec<String>>) }

impl Binding {
    /// Build every mailbox-dependent part of the filter from this snapshot.
    pub fn resolve(&self, boxes: &[Value], previous: &Value) -> Result<Value, String> {
        match self {
            Self::Local { view, query, conditions } => {
                for role in ["trash", "junk"] {
                    let uses_role = query.mailbox_role == Some(role) || (query.mailbox_role.is_none()
                        && match view {
                            LocalView::Account | LocalView::Tag(_) => !query.include_trash_and_junk,
                            LocalView::Starred => true,
                            LocalView::Folder(_) => query.include_trash_and_junk,
                        });
                    if uses_role {
                        let mut matching = boxes.iter().filter(|m| m["role"] == role);
                        if matching.next().is_some_and(|m| m["id"].as_str().is_none_or(str::is_empty) || matching.next().is_some()) {
                            return Err(format!("Can't resolve mailbox role “{role}”."));
                        }
                    }
                }
                let role_id = |role: &str| unique_role(boxes, role);
                if query.mailbox_role.is_some_and(|role| role_id(role).is_none()) {
                    return Err("The requested mailbox is unavailable in this account.".into());
                }
                if let LocalView::Folder(id) = view {
                    if query.mailbox_role.is_none() && !boxes.iter().any(|m| m["id"] == id.as_str()) {
                        return Err("The selected folder is unavailable.".into());
                    }
                }
                let conditions = conditions.clone();
                Ok(match view {
                    LocalView::Account => gsearch::global_filter(query, conditions, role_id),
                    LocalView::Tag(id) => gsearch::and_all(vec![crate::mail::tag_filter(id), gsearch::global_filter(query, conditions, role_id)]),
                    LocalView::Starred => {
                        let mut starred = conditions;
                        starred.push(json!({"hasKeyword": "$flagged"}));
                        // The local Starred view excludes Spam and Trash unless explicitly overridden with in:.
                        let mut query = query.clone();
                        query.include_trash_and_junk = false;
                        gsearch::global_filter(&query, starred, role_id)
                    }
                    LocalView::Folder(id) => gsearch::mailbox_filter(query, conditions, Some(id), role_id),
                })
            }
            Self::Unified { selection, conditions } => {
                let scope = match selection {
                    UnifiedSelection::Inbox => {
                        let inbox = unique_role(boxes, "inbox").or_else(|| {
                            if boxes.iter().any(|m| m["role"] == "inbox") { return None; }
                            let mut named = boxes.iter().filter(|m| m["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case("inbox")));
                            named.next().filter(|_| named.next().is_none())?["id"].as_str().map(str::to_owned)
                        }).ok_or("The Inbox mailbox is unavailable or ambiguous.")?;
                        json!({"inMailbox": inbox})
                    }
                    UnifiedSelection::Role(role) => {
                        let id = unique_role(boxes, role).ok_or_else(|| format!("The {} mailbox is unavailable or ambiguous.", if *role == "trash" { "Trash" } else { "Spam" }))?;
                        json!({"inMailbox": id})
                    }
                    UnifiedSelection::AllMail(explicit) => crate::unified::all_mail_scope(boxes, explicit.clone())
                        .unwrap_or_else(gsearch::no_mail_filter),
                };
                Ok(gsearch::and_all(std::iter::once(scope).chain(conditions.iter().cloned()).collect()))
            }
            Self::Filter => Ok(previous.clone()),
            Self::Folder { root, tree } => Ok(folder_filter(&folder_ids(boxes, root, *tree)?)),
        }
    }
}

fn unique_role(boxes: &[Value], role: &str) -> Option<String> {
    let mut matches = boxes.iter().filter(|m| m["role"] == role);
    matches.next().filter(|_| matches.next().is_none())?.get("id")?.as_str().filter(|id| !id.is_empty()).map(str::to_owned)
}

fn folder_ids(boxes: &[Value], root: &str, tree: bool) -> Result<Vec<String>, String> {
    if !boxes.iter().any(|m| m["id"] == root) { return Err("The selected folder is unavailable.".into()); }
    let mut ids = if tree { crate::folders::subtree(boxes, root) } else { vec![root.to_owned()] };
    ids.sort_unstable();
    if boxes.iter().any(|m| m["id"].as_str().is_some_and(|id| ids.iter().any(|chosen| chosen == id)) && m["myRights"]["maySetSeen"] == false) {
        return Err("You do not have permission to mark every selected folder as read.".into());
    }
    Ok(ids)
}

fn folder_filter(ids: &[String]) -> Value {
    let conditions: Vec<_> = ids.iter().map(|id| json!({"inMailbox": id})).collect();
    if conditions.len() == 1 { conditions[0].clone() } else { json!({"operator":"OR", "conditions":conditions}) }
}

impl Source {
    pub fn row_id(&self, id: &str) -> String {
        if self.routed_ids {
            unified::row_id(&self.route.user, self.route.shared.then_some(&self.route.account), id)
        } else { id.to_owned() }
    }

    pub fn candidates(&self, unread: bool) -> Result<Vec<Value>, String> {
        if gsearch::empty_mail_scope(&self.filter) { return Ok(Vec::new()); }
        let client = &self.route.client;
        let filter = if unread { gsearch::and_all(vec![self.filter.clone(), json!({"notKeyword": "$seen"})]) }
            else { self.filter.clone() };
        let ids = candidate_ids(client, &self.route.account, &filter)?;
        if !unread && !self.no_tags { return Ok(ids); }
        Ok(self.eligible(&ids, unread)?.into_iter().map(|m| m["id"].clone()).collect())
    }

    fn eligible(&self, ids: &[Value], unread: bool) -> Result<Vec<Value>, String> {
        let messages = self.route.client.get_email_exact(&self.route.account, ids, &json!(["id", "keywords", "threadId"]))?;
        let mut by_id: HashMap<_, _> = messages.into_iter().filter(|m| m["keywords"].is_object())
            .filter_map(|m| Some((m["id"].as_str()?.to_owned(), m))).collect();
        let mut eligible = Vec::new();
        for id in ids {
            let message = id.as_str().and_then(|id| by_id.remove(id))
                .ok_or("Couldn't verify the tags of every matching message. Refresh the list and try again.")?;
            if (!self.no_tags || !crate::tags::has_any(&message)) && (!unread || message["keywords"]["$seen"] != true) { eligible.push(message); }
        }
        Ok(eligible)
    }

    /// JMAP has no keyword-prefix filter. Apply the actual-keyword predicate before counting,
    /// grouping or taking a page. The unread planner uses the same predicate.
    pub fn filtered_page(&mut self, mut pos: usize, mut limit: usize, collapse: bool, unread_first: Option<usize>)
        -> Result<(unified::Page, usize, bool), String>
    {
        let client = &self.route.client;
        let email_state = client.email_snapshot(&[], &["id"])?.0;
        let mut restarted = false;
        if self.display_candidates.as_ref().is_none_or(|snapshot| snapshot.email_state != email_state) {
            let ids = candidate_ids(client, &self.route.account, &self.filter)?;
            let eligible = self.eligible(&ids, false)?;
            if client.email_snapshot(&[], &["id"])?.0 != email_state {
                return Err("Mail changed while verifying the matching messages.".into());
            }
            self.display_candidates = Some(Arc::new(DisplayCandidates { email_state, eligible }));
            if pos > 0 {
                limit = limit.saturating_add(pos);
                pos = 0;
                restarted = true;
            }
        }
        let eligible = &self.display_candidates.as_ref().unwrap().eligible;
        // Preserve query order within each section and count threads before limiting the page.
        let mut by_thread = HashMap::new();
        let mut groups: Vec<Vec<&Value>> = Vec::new();
        for message in eligible {
            let thread = collapse.then(|| crate::thread_rows::key(message)).flatten();
            let index = thread.map_or(groups.len(), |id| *by_thread.entry(id).or_insert(groups.len()));
            if index == groups.len() { groups.push(Vec::new()); }
            groups[index].push(message);
        }
        let total = groups.len();
        let mut top = Vec::new();
        let mut rest = Vec::new();
        for group in groups {
            if top.len() < unread_first.unwrap_or(0) && group.iter().any(|m| m["keywords"]["$seen"] != true) {
                top.push(group);
            } else { rest.push(group); }
        }
        let section = top.len();
        top.extend(rest);
        let shown = top.into_iter().skip(pos).take(limit.saturating_add(section));
        let mut selected = Vec::new();
        let mut threads = HashMap::new();
        for group in shown {
            let take = group.len().min(crate::thread_rows::HYDRATION_LIMIT);
            let first = group[0];
            if let Some(thread) = crate::thread_rows::key(first) { threads.insert(thread.to_owned(), group.len()); }
            selected.extend(group[..take].iter().map(|m| m["id"].clone()));
            if group[..take].iter().all(|m| m["keywords"]["$seen"] == true) {
                if let Some(witness) = group[take..].iter().find(|m| m["keywords"]["$seen"] != true) {
                    *selected.last_mut().unwrap() = witness["id"].clone();
                }
            }
        }
        let messages = client.get_email_exact(&self.route.account, &selected, &jmap::email_list_properties())?;
        let mut by_id: HashMap<_, _> = messages.into_iter().filter_map(|m| Some((m["id"].as_str()?.to_owned(), m))).collect();
        let mut rows: Vec<_> = selected.iter().filter_map(|id| by_id.remove(id.as_str()?))
            .filter(|m| m["keywords"].is_object() && !crate::tags::has_any(m)).collect();
        if rows.len() != selected.len() { return Err("The matching messages changed. Refresh the list and try again.".into()); }
        if collapse {
            let order: HashMap<_, _> = selected.iter().enumerate().map(|(i, id)| (id.as_str().unwrap(), i)).collect();
            rows = crate::thread_rows::collapse(rows, &client.username);
            rows.sort_by_key(|row| crate::thread_rows::members(row).filter_map(|m| order.get(m["id"].as_str().unwrap_or(""))).min());
            for row in &mut rows {
                if crate::thread_rows::key(row).and_then(|key| threads.get(key)).is_some_and(|&n| n > crate::thread_rows::HYDRATION_LIMIT) {
                    row["__threadPartial"] = json!(true);
                }
            }
        }
        let section = section.saturating_sub(pos).min(rows.len());
        for row in rows.iter_mut().take(section) { row["__unreadSection"] = json!(true); }
        Ok(((rows, total, threads), section, restarted))
    }
}

fn candidate_ids(client: &jmap::Client, account: &str, filter: &Value) -> Result<Vec<Value>, String> {
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    let mut snapshot = None;
    loop {
        let reply = client.call(json!([["Email/query", {"accountId": account, "filter": filter, "sort": jmap::list_sort(),
            "calculateTotal": true, "position": ids.len(), "limit": 5000}, "q"]]))?;
        let Some(response) = reply.first().filter(|r| r[0] == "Email/query").map(|r| &r[1]) else {
            return Err("The server did not confirm the matching messages.".into());
        };
        let total = response["total"].as_u64().ok_or("The server did not report the matching message count.")? as usize;
        let state = response["queryState"].as_str().map(str::to_owned);
        if snapshot.get_or_insert_with(|| (total, state.clone())) != &(total, state) {
            return Err("The matching messages changed. Refresh the list and try again.".into());
        }
        let page = response["ids"].as_array().ok_or("The server did not report the matching message IDs.")?;
        for id in page {
            let key = id.as_str().ok_or("The server returned an invalid message ID.")?;
            if !seen.insert(key.to_owned()) { return Err("The matching messages changed. Refresh the list and try again.".into()); }
            ids.push(id.clone());
        }
        if ids.len() == total { return Ok(ids); }
        if page.is_empty() || ids.len() > total {
            return Err("The server did not return every matching message ID.".into());
        }
    }
}

#[derive(Clone, Default)]
pub struct ResolvedScope {
    pub request: Request,
    pub sources: Vec<Source>,
    pub failures: unified::SourceFailures,
    /// Sources replaced by the most recent page. An ordinary list uses its only source key.
    pub(crate) restarted: HashSet<String>,
}

impl std::fmt::Debug for ResolvedScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedScope").field("request", &self.request)
            .field("sources", &self.sources.len()).field("failures", &self.failures).finish()
    }
}

impl ResolvedScope {
    pub fn local(c: &jmap::Client, route_filter: &Value, request: Request) -> Result<Self, String> {
        let mut scope = Self { request, ..Default::default() };
        if scope.request.reason.is_some() { return Ok(scope); }
        if !scope.request.includes(c.login_key()) {
            scope.request.reason = Some("The requested account is outside this view.".into());
            return Ok(scope);
        }
        let shared = route_filter["__sharedAccount"].as_str();
        let account = shared.unwrap_or(&c.account);
        let core = route_filter.get("filter").unwrap_or(route_filter);
        let client = Arc::new(c.scoped(account));
        let mut boxes = Vec::new();
        let binding = if let Some(view) = scope.request.local.clone() {
            boxes = client.mailboxes()?;
            let tags = match scope.request.tag_conditions(c.login_key()) {
                Ok(tags) => tags,
                Err(reason) => { scope.request.reason = Some(reason); return Ok(scope); }
            };
            let query = scope.request.query.clone();
            let mut conditions = gsearch::mail_conditions_with(&query, &[]);
            conditions.extend(tags);
            Binding::Local { view, query, conditions }
        } else {
            if gsearch::empty_mail_scope(core) || scope.request.query.mailbox_role.is_some()
                || scope.request.query.include_trash_and_junk || has_mailbox_exclusions(core)
            {
                scope.request.reason = Some("The requested mailbox scope could not be resolved.".into());
                return Ok(scope);
            }
            Binding::Filter
        };
        match binding.resolve(&boxes, core) {
            Ok(filter) => scope.sources.push(Source {
                route: unified::Source { user: c.login_key().to_owned(), account: account.to_owned(), client, shared: shared.is_some() },
                boxes, filter, binding, no_tags: scope.request.query.mail.untagged, routed_ids: shared.is_some(),
                display_candidates: None, cursor: None,
            }),
            Err(reason) => scope.request.reason = Some(reason),
        }
        Ok(scope)
    }

    pub fn folder(client: Arc<jmap::Client>, login: String, root: &str, tree: bool, shared: bool, title: String) -> Result<Self, String> {
        let boxes = client.mailboxes()?;
        let ids = folder_ids(&boxes, root, tree)?;
        let filter = folder_filter(&ids);
        let source = Source {
            route: unified::Source { account: client.account.clone(), client, user: login, shared },
            boxes, filter, no_tags: false, routed_ids: shared,
            binding: Binding::Folder { root: root.into(), tree },
            display_candidates: None, cursor: None,
        };
        Ok(Self { request: Request { title, ..Default::default() }, sources: vec![source], ..Default::default() })
    }

    pub fn can_write(&self) -> bool {
        self.request.reason.is_none() && self.failures.is_empty() && !self.sources.is_empty()
    }

    pub fn prepare(&self, loaded: &HashSet<String>) -> Result<ReadPlan, String> {
        if !self.can_write() {
            return Err(self.request.reason.clone().unwrap_or_else(|| "Refresh the list before marking it as read.".into()));
        }
        let mut targets = Vec::new();
        let mut seen = HashSet::new();
        let mut beyond_loaded = false;
        for source in &self.sources {
            let key = (crate::login_store::canonical_server(&source.route.client.base), &source.route.account);
            if !seen.insert(key) { continue; }
            let mut unique = HashSet::new();
            let ids: Vec<_> = source.candidates(true)?.into_iter().filter_map(|id| id.as_str().map(str::to_owned))
                .filter(|id| unique.insert(id.clone())).collect();
            beyond_loaded |= ids.iter().any(|id| !loaded.contains(&source.row_id(id)));
            targets.push((source.clone(), ids));
        }
        Ok(ReadPlan { targets, beyond_loaded })
    }
}

fn has_mailbox_exclusions(filter: &Value) -> bool {
    filter.get("inMailboxOtherThan").is_some()
        || filter["conditions"].as_array().is_some_and(|parts| parts.iter().any(has_mailbox_exclusions))
}

#[derive(Clone)]
pub struct ReadPlan {
    targets: Vec<(Source, Vec<String>)>,
    pub beyond_loaded: bool,
}

pub enum ReadOutcome {
    Reconfirm(ReadPlan),
    Blocked(String),
    Applied { confirmed: usize, marked: usize, failures: unified::SourceFailures },
}

impl ReadPlan {
    pub fn count(&self) -> usize { self.targets.iter().map(|(_, ids)| ids.len()).sum() }

    pub fn account_labels(&self) -> impl Iterator<Item = &str> {
        self.targets.iter().filter(|(_, ids)| !ids.is_empty()).map(|(source, _)| {
            let client = &source.route.client;
            client.login.as_ref().map(|login| login.user.as_str()).unwrap_or(&client.username)
        })
    }

    pub fn execute(self) -> ReadOutcome {
        let confirmed = self.count();
        let mut checked = Vec::new();
        let mut revised = Vec::new();
        let mut binding_changed = false;
        for (mut source, ids) in self.targets {
            let client = source.route.client.clone();
            let mut check = || -> Result<(String, Vec<String>), String> {
                if source.route.shared || !matches!(source.binding, Binding::Filter) {
                    let boxes = client.mailboxes()?;
                    let filter = source.binding.resolve(&boxes, &source.filter)?;
                    binding_changed |= filter != source.filter;
                    source.filter = filter;
                    source.boxes = boxes;
                }
                let (state, _) = client.email_snapshot(&[], &["id"])?;
                let current: HashSet<_> = source.candidates(true)?.into_iter()
                    .filter_map(|id| id.as_str().map(str::to_owned)).collect();
                let kept: Vec<_> = ids.iter().filter(|id| current.contains(*id)).cloned().collect();
                let kept = if source.route.shared { crate::shared_mail::validate_read_ids_in(&client, &kept, &source.boxes)? } else { kept };
                if client.email_snapshot(&[], &["id"])?.0 != state {
                    return Err("Mail changed during verification. Run Mark all as read again.".into());
                }
                Ok((state, kept))
            };
            match check() {
                Ok((state, ids)) => { checked.push(state); revised.push((source, ids)); }
                Err(error) => return ReadOutcome::Blocked(format!("{}: {error}", source.route.client.username)),
            }
        }
        let plan = Self { targets: revised, beyond_loaded: true };
        if binding_changed && plan.count() == 0 { return ReadOutcome::Blocked("A mailbox role changed and no confirmed messages still match. Refresh the list and try again.".into()); }
        if binding_changed || plan.count() != confirmed { return ReadOutcome::Reconfirm(plan); }
        // Check the earlier snapshots again after the other accounts have been read. The
        // conditional updates also guard changes that occur after this barrier.
        for ((source, ids), state) in plan.targets.iter().zip(&checked) {
            let client = &source.route.client;
            let verified = if source.route.shared || !matches!(source.binding, Binding::Filter) {
                client.read_scope_snapshot().and_then(|(boxes, current)| {
                    if source.binding.resolve(&boxes, &source.filter)? != source.filter {
                        return Err("A mailbox role or folder selection changed during verification. Run Mark all as read again.".into());
                    }
                    if source.route.shared {
                        crate::shared_mail::validate_read_ids_in(client, ids, &boxes)?;
                    }
                    Ok(current)
                })
            } else { client.email_snapshot(&[], &["id"]).map(|(current, _)| current) };
            match verified {
                Ok(current) if &current == state => {}
                Ok(_) => return ReadOutcome::Blocked("Mail changed during verification. Run Mark all as read again.".into()),
                Err(error) => return ReadOutcome::Blocked(format!("{}: {error}", client.username)),
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        for ((source, ids), state) in plan.targets.into_iter().zip(checked) {
            if ids.is_empty() { continue; }
            let tx = tx.clone();
            let key = source.route.key();
            let client = source.route.client.clone();
            crate::writeq::other(crate::writeq::global(), &client, move |c| {
                Ok(write_in_state(c, state, &ids))
            }, move |result| { let _ = tx.send((key, result)); });
        }
        drop(tx);
        let mut marked = 0;
        let mut failures = HashMap::new();
        for (key, result) in rx {
            match result {
                Ok((n, error)) => { marked += n; if let Some(error) = error { failures.insert(key, error); } }
                Err(error) => { failures.insert(key, error); }
            }
        }
        ReadOutcome::Applied { confirmed, marked, failures }
    }

    #[cfg(test)]
    pub fn write(self) -> (usize, unified::SourceFailures) {
        match self.execute() {
            ReadOutcome::Applied { marked, failures, .. } => (marked, failures),
            ReadOutcome::Reconfirm(_) => (0, HashMap::new()),
            ReadOutcome::Blocked(error) => (0, HashMap::from([("preflight".into(), error)])),
        }
    }
}

fn write_in_state(client: &jmap::Client, mut state: String, ids: &[String]) -> (usize, Option<String>) {
    let mut marked = 0;
    let mut failure = None;
    for batch in ids.chunks(client.max_set()) {
        let update: serde_json::Map<_, _> = batch.iter().map(|id| (id.clone(), json!({"keywords/$seen": true}))).collect();
        match client.email_set_in_state(&state, json!({"update": update})) {
            Ok(Some(reply)) => {
                let count = batch.iter().filter(|id| reply["updated"].get(id.as_str()).is_some()).count();
                marked += count;
                if count != batch.len() { failure = Some("The server refused some messages.".into()); }
                let Some(new_state) = reply["newState"].as_str() else {
                    if batch.last() != ids.last() { failure = Some("The server did not confirm the new mail state.".into()); }
                    break;
                };
                state = new_state.to_owned();
            }
            Ok(None) => { failure = Some("Mail changed before the write. Refresh the list and try again.".into()); break; }
            Err(error) => { failure = Some(error); break; }
        }
    }
    (marked, failure)
}
