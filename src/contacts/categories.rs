//! Bounded, state-checked category management for the personal Contacts account.
use super::{CAP, FAVOURITE, category_catalog, category_key, is_group, keywords, keywords_with};
use crate::jmap::{Client, method_error, set_error};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};

const MAX_CARDS: usize = 50_000;
const MAX_REQUESTS: usize = 500;
const TOO_MANY: &str = "There are too many contacts to manage categories in one operation.";
const CHANGED: &str = "Contacts changed on the server. Review the refreshed list and try again.";

#[derive(Default)]
pub(crate) struct Snapshot {
    state: String,
    cards: Vec<Value>,
    books: BTreeMap<String, usize>,
    categories: BTreeMap<String, usize>,
}

impl Snapshot {
    pub(crate) fn from_cards(cards: Vec<Value>) -> Self {
        let mut books = BTreeMap::new();
        for card in &cards {
            for (id, _) in card["addressBookIds"]
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(_, value)| **value == true)
            {
                *books.entry(id.clone()).or_default() += 1;
            }
        }
        let categories = category_catalog(&cards).into_values().collect();
        Self {
            state: String::new(),
            cards,
            books,
            categories,
        }
    }

    pub(crate) fn book_count(&self, id: &str) -> usize {
        self.books.get(id).copied().unwrap_or(0)
    }
    pub(crate) fn counts(&self) -> &BTreeMap<String, usize> {
        &self.categories
    }

    pub(crate) fn members(&self, name: &str) -> BTreeSet<String> {
        if name == FAVOURITE {
            return BTreeSet::new();
        }
        let key = category_key(name);
        self.cards
            .iter()
            .filter(|card| keywords(card).iter().any(|name| category_key(name) == key))
            .filter_map(|card| card["id"].as_str().map(str::to_owned))
            .collect()
    }
}

fn response<'a>(reply: &'a Value, method: &str, tag: &str, account: &str) -> Result<&'a Value, String> {
    if reply[2] != tag {
        return Err(format!("Unexpected {method} response."));
    }
    if reply[0] == "error" {
        return Err(method_error(&reply[1]));
    }
    if reply[0] != method || reply[1]["accountId"] != account {
        return Err(format!("Unexpected {method} response."));
    }
    Ok(&reply[1])
}

pub(crate) fn read(c: &Client) -> Result<Snapshot, String> {
    let account = c
        .personal_account_for(CAP)
        .ok_or("This login has no personal contacts account.")?;
    read_in(c, &account)
}

fn read_in(c: &Client, account: &str) -> Result<Snapshot, String> {
    const GET: &str = "ContactCard/get";
    const QUERY: &str = "ContactCard/query";
    let replies = c.call(json!([[GET, {"accountId": account, "ids": []}, "state"]]))?;
    let state = response(&replies[0], GET, "state", account)?["state"]
        .as_str()
        .ok_or("The server did not return a contact state.")?
        .to_owned();

    let mut ids = Vec::new();
    let mut unique = HashSet::new();
    let mut query_state = None;
    let mut requests = 1;
    loop {
        if requests == MAX_REQUESTS {
            return Err(TOO_MANY.into());
        }
        requests += 1;
        let replies = c.call(json!([[QUERY, {"accountId": account, "position": ids.len(),
            "limit": 1000, "calculateTotal": true}, "query"]]))?;
        let result = response(&replies[0], QUERY, "query", account)?;
        let total = result["total"].as_u64().ok_or("The server did not return a contact total.")?;
        if total > MAX_CARDS as u64 {
            return Err(TOO_MANY.into());
        }
        let version = result["queryState"]
            .as_str()
            .ok_or("The server did not return a contact query state.")?;
        if query_state.get_or_insert_with(|| version.to_owned()) != version || result["position"] != ids.len() {
            return Err(CHANGED.into());
        }
        let page = result["ids"].as_array().ok_or("The server did not return contact IDs.")?;
        if ids.len() + page.len() > total as usize {
            return Err(CHANGED.into());
        }
        for id in page {
            let id = id.as_str().ok_or("Invalid contact ID.")?;
            if !unique.insert(id.to_owned()) {
                return Err(CHANGED.into());
            }
            ids.push(id.to_owned());
        }
        if ids.len() == total as usize {
            break;
        }
        if page.is_empty() {
            return Err(CHANGED.into());
        }
    }

    let mut cards = Vec::new();
    let get_size = c.max_get().min(500);
    let calls_per_request = c.max_calls().min(16);
    // Read the state again even with no cards, to validate the empty query.
    let chunks: Vec<_> = if ids.is_empty() {
        vec![ids.as_slice()]
    } else {
        ids.chunks(get_size).collect()
    };
    if requests + chunks.len().div_ceil(calls_per_request) > MAX_REQUESTS {
        return Err(TOO_MANY.into());
    }
    for group in chunks.chunks(calls_per_request) {
        let calls: Vec<_> = group
            .iter()
            .enumerate()
            .map(|(i, ids)| {
                json!([GET, {
            "accountId": account, "ids": ids, "properties": ["id", "kind", "members", "keywords", "addressBookIds"]
        }, format!("cards{i}")])
            })
            .collect();
        let replies = c.call(json!(calls))?;
        if replies.len() != group.len() {
            return Err("The server returned an incomplete contact response.".into());
        }
        for (i, ids) in group.iter().enumerate() {
            let reply = response(&replies[i], GET, &format!("cards{i}"), account)?;
            if reply["state"] != state {
                return Err(CHANGED.into());
            }
            let found = reply["list"].as_array().ok_or("The server did not return the cards.")?;
            // Consume each expected ID once before discarding archived groups.
            let mut expected: HashSet<_> = ids.iter().map(String::as_str).collect();
            if found
                .iter()
                .any(|card| !card["id"].as_str().is_some_and(|id| expected.remove(id)))
                || !expected.is_empty()
            {
                return Err(CHANGED.into());
            }
            cards.extend(found.iter().filter(|card| !is_group(card)).cloned());
        }
    }
    Ok(Snapshot {
        state,
        ..Snapshot::from_cards(cards)
    })
}

pub(crate) enum Change {
    Rename { old: String, new: String },
    Remove { name: String, members: BTreeSet<String> },
}

#[derive(Default)]
pub(crate) struct Report {
    pub changed: usize,
    pub refused: usize,
    pub uncertain: usize,
    pub unattempted: usize,
    pub detail: Option<String>,
}

impl Report {
    pub(crate) fn complete(&self) -> bool {
        self.detail.is_none()
    }
    /// Whether some contacts are confirmed changed: the change went through in part, so the
    /// editor closes and the list is read again. Only unconfirmed ones (a lost response) are not
    /// that: the proposed name stays in the editor until the list read again shows the outcome.
    pub(crate) fn applied(&self) -> bool {
        self.changed > 0
    }
    /// What the Contacts page is told: whether all went through, the line to show, and whether
    /// it went through in part ([`applied`](Self::applied)).
    pub(crate) fn outcome(&self) -> (bool, String, bool) {
        (self.complete(), self.message(), self.applied())
    }
    pub(crate) fn message(&self) -> String {
        match &self.detail {
            None => format!("Updated {}.", contact_count(self.changed)),
            Some(detail) => format!(
                "{} updated, {} refused, {} unconfirmed, {} not attempted. {detail}",
                contact_count(self.changed),
                self.refused,
                self.uncertain,
                self.unattempted
            ),
        }
    }
}

pub(crate) fn contact_count(n: usize) -> String {
    format!("{n} {}", if n == 1 { "contact" } else { "contacts" })
}

pub(crate) fn apply(c: &Client, change: Change) -> Result<Report, String> {
    let account = c
        .personal_account_for(CAP)
        .ok_or("This login has no personal contacts account.")?;
    if c.account_read_only(&account) == Some(true) {
        return Err("This contacts account is read-only.".into());
    }
    let (old, new, confirmed) = match &change {
        Change::Rename { old, new } if !new.trim().is_empty() && !new.eq_ignore_ascii_case(FAVOURITE) && old != new => {
            (old, Some(new.as_str()), None)
        }
        Change::Rename { .. } => return Err("Enter a different category name.".into()),
        Change::Remove { name, members } => (name, None, Some(members)),
    };
    if old == FAVOURITE {
        return Err("The favourite marker is reserved.".into());
    }
    let snapshot = read_in(c, &account)?;
    let members = snapshot.members(old);
    if members.is_empty() || confirmed.is_some_and(|confirmed| members != *confirmed) {
        return Err(CHANGED.into());
    }
    let destination = new.map(|name| snapshot.members(name)).unwrap_or_default();
    let source_key = category_key(old);
    let destination_key = new.map(category_key);
    let set: Vec<_> = new.into_iter().collect();
    let patches: Vec<_> = snapshot.cards
        .iter()
        .filter_map(|card| {
            let id = super::raw_id(card);
            if !members.contains(id) && !destination.contains(id) { return None; }
            let clear: Vec<_> = card["keywords"].as_object().into_iter().flatten()
                .map(|(name, _)| name.as_str()).filter(|name| {
                    if *name == FAVOURITE || Some(*name) == new { return false; }
                    let key = category_key(name);
                    key == source_key || destination_key.as_ref() == Some(&key)
                }).collect();
            let result = keywords_with(card, &set, &clear);
            (result != card["keywords"]).then(|| (id.to_owned(), json!({"keywords": result})))
        })
        .collect();
    if patches.is_empty() {
        return Err(CHANGED.into());
    }
    write(c, &account, snapshot.state, &patches)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Copy)]
    enum Failure {
        None,
        RefuseOne,
        LoseReply,
        LoseFirstReply,
        StateMismatch,
    }

    fn server(failure: Failure) -> (Client, Arc<Mutex<(Vec<Value>, usize)>>) {
        let mut cards: Vec<_> = (0..205).map(|i| json!({"id": format!("{i:03}"),
            "keywords": if i == 1 { json!({"Old/~": true}) } else { json!({"Old/~": true, "$favorite": true, "New": true, "Other": true}) }})).collect();
        cards.push(json!({"id": "group", "kind": "group", "keywords": {"Old/~": true}}));
        cards.push(json!({"id": "untouched", "keywords": {"Other": true}}));
        let state = Arc::new(Mutex::new((cards, 0)));
        let data = state.clone();
        let mut c = Client::fake("https://contact-settings.example.test", "mail", &[CAP], move |calls| {
            let mut inner = data.lock().unwrap();
            let (cards, writes) = &mut *inner;
            calls.as_array().unwrap().iter().map(|call| {
                let (method, args, tag) = (call[0].as_str().unwrap(), &call[1], &call[2]);
                assert_eq!(args["accountId"], "personal");
                let before = format!("s{writes}");
                let body = match method {
                    "ContactCard/query" => {
                        let pos = args["position"].as_u64().unwrap() as usize;
                        json!({"position": pos, "queryState": "query", "total": cards.len(),
                            "ids": cards.iter().skip(pos).take(57).map(|c| c["id"].clone()).collect::<Vec<_>>()})
                    }
                    "ContactCard/get" => {
                        let ids = args["ids"].as_array().unwrap();
                        assert!(ids.len() <= 40);
                        json!({"state": before, "list": cards.iter().filter(|c| ids.contains(&c["id"])).collect::<Vec<_>>()})
                    }
                    "ContactCard/set" => {
                        assert_eq!(args["ifInState"], before);
                        let updates = args["update"].as_object().unwrap();
                        assert!(updates.len() <= 60);
                        *writes += 1;
                        if *writes == 2 && matches!(failure, Failure::StateMismatch) {
                            return Ok(json!(["error", {"type": "stateMismatch"}, tag]));
                        }
                        let mut applied = Map::new();
                        let mut refused = Map::new();
                        for (id, patch) in updates {
                            assert_eq!(patch.as_object().unwrap().len(), 1);
                            if id == "010" && matches!(failure, Failure::RefuseOne) {
                                refused.insert(id.clone(), json!({"type": "forbidden"}));
                            } else {
                                let card = cards.iter_mut().find(|card| card["id"] == id.as_str()).unwrap();
                                card["keywords"] = patch["keywords"].clone();
                                applied.insert(id.clone(), Value::Null);
                            }
                        }
                        if *writes == 2 && matches!(failure, Failure::LoseReply) { return Err("Connection closed".into()); }
                        if *writes == 1 && matches!(failure, Failure::LoseFirstReply) { return Err("Connection closed".into()); }
                        json!({"oldState": before, "newState": format!("s{writes}"), "updated": applied, "notUpdated": refused})
                    }
                    _ => panic!("Unexpected method {method}"),
                };
                let mut body = body;
                body["accountId"] = json!("personal");
                Ok(json!([method, body, tag]))
            }).collect()
        });
        c.session["primaryAccounts"][CAP] = json!("personal");
        c.session["capabilities"]["urn:ietf:params:jmap:core"] = json!({
            "maxObjectsInGet": 40, "maxObjectsInSet": 60, "maxCallsInRequest": 2
        });
        c.set_live_session(c.session.clone());
        (c, state)
    }

    fn rename(c: &Client) -> Report {
        apply(
            c,
            Change::Rename {
                old: "Old/~".into(),
                new: "New".into(),
            },
        )
        .unwrap()
    }

    #[test]
    fn pr68_r4_3_settings_counts_renames_and_removes_case_aliases_together() {
        let (c, data) = server(Failure::None);
        {
            let mut data = data.lock().unwrap();
            data.0[0]["keywords"] = json!({"Fieldwork":true,"fieldwork":true,"$favorite":true,"Keep":true});
            data.0[1]["keywords"] = json!({"fieldwork":true,"FIELDWORK":false});
            data.0[2]["keywords"] = json!({"fieldwork":true,"Research":true});
            data.0[3]["keywords"] = json!({"RESEARCH":true});
        }
        let snapshot = read(&c).unwrap();
        assert_eq!(snapshot.counts().get("fieldwork"), Some(&3));
        assert!(!snapshot.counts().contains_key("Fieldwork"));
        assert_eq!(snapshot.members("FIELDWORK"), BTreeSet::from(["000".into(), "001".into(), "002".into()]));
        // Case-only rename still applies the requested spelling to all variants.
        assert_eq!(apply(&c, Change::Rename { old: "Fieldwork".into(), new: "FIELDWORK".into() }).unwrap().changed, 3);
        {
            let data = data.lock().unwrap();
            assert_eq!(data.0[0]["keywords"], json!({"FIELDWORK":true,"$favorite":true,"Keep":true}));
            assert_eq!(data.0[1]["keywords"], json!({"FIELDWORK":true}));
            assert_eq!(data.0[2]["keywords"], json!({"FIELDWORK":true,"Research":true}));
        }
        assert_eq!(apply(&c, Change::Rename { old: "fieldwork".into(), new: "Research".into() }).unwrap().changed, 4);
        assert_eq!(data.lock().unwrap().0[3]["keywords"], json!({"Research":true}));
        let members = read(&c).unwrap().members("research");
        assert_eq!(members.len(), 4);
        assert_eq!(apply(&c, Change::Remove { name: "Research".into(), members }).unwrap().changed, 4);
        let data = data.lock().unwrap();
        assert_eq!(data.0[0]["keywords"], json!({"$favorite":true,"Keep":true}));
        assert!(data.0[1..4].iter().all(|card| card["keywords"].is_null()));
    }

    #[test]
    fn category_rename_pages_reads_and_merges_names_in_state_checked_batches() {
        let (c, data) = server(Failure::None);
        let report = rename(&c);
        assert!(report.complete());
        assert_eq!(report.changed, 205);
        let (cards, writes) = &*data.lock().unwrap();
        assert_eq!(*writes, 4);
        assert_eq!(cards[0]["keywords"], json!({"$favorite": true, "New": true, "Other": true}));
        assert_eq!(cards[1]["keywords"], json!({"New": true}));
        assert_eq!(cards[205]["keywords"], json!({"Old/~": true}));
        assert_eq!(cards[206]["keywords"], json!({"Other": true}));
    }

    #[test]
    fn category_removal_requires_the_same_members_and_clears_the_last_keyword() {
        let (c, data) = server(Failure::None);
        let mut members = read(&c).unwrap().members("Old/~");
        assert_eq!(members.len(), 205);
        members.remove("000");
        members.insert("unexpected".into());
        let refused = apply(
            &c,
            Change::Remove {
                name: "Old/~".into(),
                members,
            },
        );
        assert!(refused.is_err());
        assert_eq!(data.lock().unwrap().1, 0);
        let members = read(&c).unwrap().members("Old/~");
        assert_eq!(
            apply(
                &c,
                Change::Remove {
                    name: "Old/~".into(),
                    members
                }
            )
            .unwrap()
            .changed,
            205
        );
        let data = data.lock().unwrap();
        assert_eq!(data.0[0]["keywords"], json!({"$favorite": true, "New": true, "Other": true}));
        assert_eq!(data.0[1]["keywords"], Value::Null);
        assert_eq!(data.0.len(), 207);
    }

    #[test]
    fn a_refused_contact_does_not_hide_success_or_prevent_later_batches() {
        let (c, data) = server(Failure::RefuseOne);
        let report = rename(&c);
        assert!(!report.complete());
        assert_eq!(
            (report.changed, report.refused, report.uncertain, report.unattempted),
            (204, 1, 0, 0)
        );
        assert_eq!(data.lock().unwrap().1, 4);
        assert_eq!(read(&c).unwrap().members("Old/~"), BTreeSet::from(["010".into()]));
    }

    /// Code review round 3: a lost first response confirms nothing. It is not a partly applied
    /// change (which closes the editor): the proposed name stays until the list shows the outcome.
    #[test]
    fn a_lost_first_response_is_not_reported_as_applied() {
        let (c, _) = server(Failure::LoseFirstReply);
        let report = rename(&c);
        assert!(!report.complete());
        assert_eq!((report.changed, report.refused, report.uncertain), (0, 0, 60));
        assert!(!report.applied(), "nothing confirmed");
        let (c, _) = server(Failure::LoseReply);
        assert!(rename(&c).applied(), "the first batch was confirmed");
    }

    #[test]
    fn an_unconfirmed_batch_is_reported_separately_from_a_refused_batch() {
        let (c, data) = server(Failure::LoseReply);
        let report = rename(&c);
        assert_eq!(
            (report.changed, report.refused, report.uncertain, report.unattempted),
            (60, 0, 60, 85)
        );
        assert_eq!(data.lock().unwrap().1, 2);
        assert_eq!(read(&c).unwrap().members("Old/~").len(), 85);
        let (c, _) = server(Failure::StateMismatch);
        let report = rename(&c);
        assert_eq!(
            (report.changed, report.refused, report.uncertain, report.unattempted),
            (60, 60, 0, 85)
        );
    }

    #[test]
    fn a_scan_over_the_limit_refuses_before_reading_cards_or_writing() {
        let c = Client::fake("https://contact-settings.example.test", "a", &[CAP], |calls| {
            let call = &calls[0];
            let body = match call[0].as_str().unwrap() {
                "ContactCard/get" if call[1]["ids"] == json!([]) => json!({"accountId": "a", "state": "s"}),
                "ContactCard/query" => json!({"accountId": "a", "total": MAX_CARDS + 1}),
                method => panic!("Unexpected {method}"),
            };
            Ok(vec![json!([call[0], body, call[2]])])
        });
        assert_eq!(read(&c).err().as_deref(), Some(TOO_MANY));
    }
}

fn write(c: &Client, account: &str, mut state: String, patches: &[(String, Value)]) -> Result<Report, String> {
    let size = c.max_set().min(100);
    if patches.len().div_ceil(size) > MAX_REQUESTS {
        return Err(TOO_MANY.into());
    }
    let mut report = Report {
        unattempted: patches.len(),
        ..Report::default()
    };
    for batch in patches.chunks(size) {
        let update: Map<_, _> = batch.iter().cloned().collect();
        let replies =
            match c.request(json!([["ContactCard/set", {"accountId": account, "ifInState": state, "update": update}, "set"]])) {
                Ok(replies) => replies,
                Err(error) => {
                    report.uncertain += batch.len();
                    report.unattempted -= batch.len();
                    report.detail = Some(error);
                    break;
                }
            };
        report.unattempted -= batch.len();
        let reply = replies.first().unwrap_or(&Value::Null);
        if reply[0] == "error" && reply[2] == "set" {
            report.refused += batch.len();
            report.detail = Some(method_error(&reply[1]));
            break;
        }
        let Ok(result) = response(reply, "ContactCard/set", "set", account) else {
            report.uncertain += batch.len();
            report.detail = Some("Unexpected response to the contact update.".into());
            break;
        };
        if result["oldState"] != state {
            report.uncertain += batch.len();
            report.detail = Some("The server returned an unexpected starting state.".into());
            break;
        }
        let before = report.uncertain;
        for (id, _) in batch {
            let updated = result["updated"].as_object().is_some_and(|map| map.contains_key(id));
            let refused = result["notUpdated"].get(id);
            match (updated, refused) {
                (true, None) => report.changed += 1,
                (false, Some(error)) => {
                    report.refused += 1;
                    report.detail.get_or_insert_with(|| set_error(error));
                }
                _ => report.uncertain += 1,
            }
        }
        if report.uncertain > before {
            report.detail = Some("The server returned an incomplete contact update result.".into());
            break;
        }
        let Some(next) = result["newState"].as_str() else {
            report.detail = Some("The server did not confirm a new contact state.".into());
            break;
        };
        state = next.into();
    }
    Ok(report)
}
