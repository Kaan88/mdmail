//! The resolved mail view and the exact bulk-read plan derived from the displayed generation.
use crate::{gsearch, jmap, oauth, unified};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Default)]
pub struct Request {
    pub query: gsearch::Parsed,
    pub title: String,
    pub account: Option<String>,
    pub reason: Option<String>,
}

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
            Ok(json!({"operator": "OR", "conditions": TAG_PREFIXES.map(|prefix| json!({"hasKeyword": format!("{prefix}{}", tag.id)}))}))
        }).collect()
    }
}

pub const TAG_PREFIXES: [&str; 2] = ["$label:", "$color:"];

pub fn has_tag(message: &Value) -> bool {
    message["keywords"].as_object().is_some_and(|keywords| keywords.iter().any(|(key, on)| {
        *on == true && TAG_PREFIXES.iter().any(|prefix| key.strip_prefix(prefix).is_some_and(|id| !id.is_empty()))
    }))
}

#[derive(Clone)]
pub struct Source {
    pub route: unified::Source,
    pub boxes: Vec<Value>,
    pub filter: Value,
    pub no_tags: bool,
    pub routed_ids: bool,
}

impl Source {
    pub fn row_id(&self, id: &str) -> String {
        if self.routed_ids {
            unified::row_id(&self.route.user, self.route.shared.then_some(&self.route.account), id)
        } else { id.to_owned() }
    }

    pub fn candidates(&self, unread: bool) -> Result<Vec<Value>, String> {
        let client = &self.route.client;
        let filter = if unread { gsearch::and_all(vec![self.filter.clone(), json!({"notKeyword": "$seen"})]) }
            else { self.filter.clone() };
        let ids = candidate_ids(client, &self.route.account, &filter)?;
        if !self.no_tags { return Ok(ids); }
        Ok(self.untagged(&ids, unread)?.into_iter().map(|m| m["id"].clone()).collect())
    }

    fn untagged(&self, ids: &[Value], unread: bool) -> Result<Vec<Value>, String> {
        let messages = self.route.client.get_all("Email/get", &self.route.account, ids, Some(&json!(["id", "keywords", "threadId"])))?;
        let mut by_id: HashMap<_, _> = messages.into_iter().filter(|m| m["keywords"].is_object())
            .filter_map(|m| Some((m["id"].as_str()?.to_owned(), m))).collect();
        let mut eligible = Vec::new();
        for id in ids {
            let message = id.as_str().and_then(|id| by_id.remove(id))
                .ok_or("Couldn't verify the tags of every matching message. Refresh the list and try again.")?;
            if !has_tag(&message) && (!unread || message["keywords"]["$seen"] != true) { eligible.push(message); }
        }
        Ok(eligible)
    }

    /// JMAP has no keyword-prefix filter. Apply the actual-keyword predicate before counting,
    /// grouping or taking a page. The unread planner uses the same predicate.
    pub fn filtered_page(&self, pos: usize, limit: usize, collapse: bool) -> Result<unified::Page, String> {
        let client = &self.route.client;
        let ids = candidate_ids(client, &self.route.account, &self.filter)?;
        let eligible = self.untagged(&ids, false)?;
        let mut threads = HashMap::new();
        let (selected, total): (Vec<_>, _) = if collapse {
            let mut row_order = HashMap::new();
            let mut row_count = 0;
            let mut selected = Vec::new();
            for message in &eligible {
                let id = &message["id"];
                let thread = crate::thread_rows::key(message);
                let row = match thread {
                    Some(thread) => *row_order.entry(thread).or_insert_with(|| { let row = row_count; row_count += 1; row }),
                    None => { let row = row_count; row_count += 1; row },
                };
                if !(pos..pos.saturating_add(limit)).contains(&row) { continue; }
                let count = thread.map(|thread| {
                    let size = threads.entry(thread.to_owned()).or_insert(0);
                    *size += 1;
                    *size
                }).unwrap_or(1);
                if count <= crate::thread_rows::HYDRATION_LIMIT { selected.push(id.clone()); }
            }
            (selected, row_count)
        } else {
            (eligible.iter().skip(pos).take(limit).map(|m| m["id"].clone()).collect(), eligible.len())
        };
        let properties = jmap::email_list_properties();
        let messages = client.get_all("Email/get", &self.route.account, &selected, Some(&properties))?;
        let mut by_id: HashMap<_, _> = messages.into_iter().filter_map(|m| Some((m["id"].as_str()?.to_owned(), m))).collect();
        let mut rows: Vec<_> = selected.iter().filter_map(|id| by_id.remove(id.as_str()?)).filter(|m| !has_tag(m)).collect();
        if rows.len() != selected.len() { return Err("The matching messages changed. Refresh the list and try again.".into()); }
        if collapse {
            rows = crate::thread_rows::collapse(rows, &client.username);
            for row in &mut rows {
                if crate::thread_rows::key(row).and_then(|key| threads.get(key)).is_some_and(|&n| n > crate::thread_rows::HYDRATION_LIMIT) {
                    row["__threadPartial"] = json!(true);
                }
            }
        }
        Ok((rows, total, threads))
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
}

impl std::fmt::Debug for ResolvedScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedScope").field("request", &self.request)
            .field("sources", &self.sources.len()).field("failures", &self.failures).finish()
    }
}

impl ResolvedScope {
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

#[derive(Clone)]
pub struct ReadPlan {
    targets: Vec<(Source, Vec<String>)>,
    pub beyond_loaded: bool,
}

impl ReadPlan {
    pub fn count(&self) -> usize { self.targets.iter().map(|(_, ids)| ids.len()).sum() }

    pub fn write(self) -> (usize, unified::SourceFailures) {
        let (tx, rx) = std::sync::mpsc::channel();
        for (source, ids) in self.targets {
            if ids.is_empty() { continue; }
            let tx = tx.clone();
            let key = source.route.key();
            let client = source.route.client.clone();
            crate::writeq::other(crate::writeq::global(), &client, move |c| {
                // Only the confirmed IDs are eligible. Recheck the same conditions before
                // touching mail that may have moved or gained a tag while the dialog was open.
                let (state, _) = c.email_snapshot(&[], &["id"])?;
                let current: HashSet<_> = source.candidates(true)?.into_iter()
                    .filter_map(|id| id.as_str().map(str::to_owned)).collect();
                let ids: Vec<_> = ids.into_iter().filter(|id| current.contains(id)).collect();
                let ids = if source.route.shared {
                    let permitted: HashSet<_> = crate::shared_mail::validate_read_ids(c, &ids)?.into_iter().collect();
                    ids.into_iter().filter(|id| permitted.contains(id)).collect()
                } else { ids };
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
        (marked, failures)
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
