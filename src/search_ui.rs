//! The mail search box: suggestions (recent searches, people), query-syntax chips, recent
//! searches, and highlighted search hits (SearchSnippet/get).
//!
//! Bulwark: components/search/search-box.tsx + search-suggestions.tsx (dropdown, arrows, Enter,
//! Escape), components/search/search-chips.tsx (one removable chip per active filter, "Clear
//! all" from two), lib/search-snippet.ts + search-snippet-text.tsx (the server's `<mark>`ed
//! subject and preview in the list instead of the plain ones).

use crate::gsearch;
use crate::search_history::{self, Suggestion};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    /// Snippets by list id: (subject segments, preview segments), only those with a mark.
    static SNIP: RefCell<HashMap<String, (Vec<(String, bool)>, Vec<(String, bool)>)>> = RefCell::new(HashMap::new());
}

// ---------------- suggestions ----------------

/// One row of the suggestion dropdown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SuggestRow {
    pub header: String,
    pub icon: String,
    pub label: String,
    pub sub: String,
    pub removable: bool,
}

/// The dropdown for the search text: recent searches, then people matching it among
/// `candidates` (name, email).
pub fn suggestions(login: &str, text: &str, candidates: &[(String, String)]) -> Vec<Suggestion> {
    let recent = search_history::load(login);
    let people = if text.trim().is_empty() { vec![] } else { search_history::people_matching(text, candidates) };
    search_history::build(text, &recent, &people)
}

/// The dropdown rows for a suggestion list: a group header on the first row of each kind.
pub fn suggestion_rows(list: &[Suggestion]) -> Vec<SuggestRow> {
    list.iter().enumerate().map(|(i, s)| match s {
        Suggestion::Recent(q) => SuggestRow {
            header: if i == 0 { "Recent searches".into() } else { "".into() },
            icon: "\u{E81C}".into(), label: q.clone(), sub: "".into(), removable: true,
        },
        Suggestion::Person { name, email } => {
            let first = list.iter().position(|x| matches!(x, Suggestion::Person { .. })) == Some(i);
            SuggestRow {
                header: if first { "People".into() } else { "".into() },
                icon: "\u{E77B}".into(),
                label: format!("Search mail from {email}"),
                sub: name.clone(), removable: false,
            }
        }
    }).collect()
}

/// The query a picked suggestion searches for.
pub fn suggestion_query(s: &Suggestion) -> String {
    match s { Suggestion::Recent(q) => q.clone(), Suggestion::Person { email, .. } => search_history::person_query(email) }
}

/// The highlighted row after an arrow key (`d` > 0 down): down from the box (-1) enters the
/// list, up from the first row leaves it.
pub fn moved_active(active: i32, d: i32, n: i32) -> i32 {
    if d > 0 { (active + 1).min(n - 1) } else { (active - 1).max(-1) }
}

/// A search ran: remember it.
pub fn searched(login: &str, text: &str) {
    if !text.trim().is_empty() { search_history::add(login, text); }
}

// ---------------- chips ----------------

/// One removable condition in the query.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchChip {
    pub term: gsearch::ChipTerm,
    pub label: String,
    pub value: String,
}

pub fn chips(search: &str) -> Vec<SearchChip> {
    chips_for(&gsearch::parse(search))
}

pub(crate) fn chips_for(query: &gsearch::Parsed) -> Vec<SearchChip> {
    gsearch::chips(query).into_iter()
        .map(|(term, label, value)| SearchChip { term, label, value }).collect()
}

/// The search text with every query operator removed ("Clear filters").
pub fn without_all_operators(search: &str) -> String {
    let chips = chips(search);
    gsearch::tokenize(search).into_iter().filter(|token| {
        let expand = token.key.as_deref() == Some("is")
            && matches!(token.value.trim().to_ascii_lowercase().as_str(), "any" | "anything");
        !expand && !chips.iter().any(|chip| chip.term.matches(token))
    }).map(|token| token.original).collect::<Vec<_>>().join(" ")
}

// ---------------- SearchSnippet/get ----------------

/// Whether a list filter gets snippets: it has a term to highlight and is one JMAP filter of
/// this account (not a merged list).
pub fn wants_snippets(filter: &Value) -> bool {
    gsearch::has_snippet_terms(filter) && filter["unified"] != true && filter["scheduled"] != true
}

/// The list ids among `ids` whose snippets are not cached yet.
pub fn missing_snippets(ids: Vec<String>) -> Vec<String> {
    ids.into_iter().filter(|i| !SNIP.with(|s| s.borrow().contains_key(i))).collect()
}

/// Asks the server why each hit matched (RFC 8621 §5.1). Returns (list id, subject segments,
/// preview segments) for the hits with a mark; rows without one keep their plain subject and
/// preview. Blocking.
pub fn fetch_snippets(c: &crate::jmap::Client, filter: &Value, ids: &[String])
    -> Result<Vec<(String, Vec<(String, bool)>, Vec<(String, bool)>)>, String> {
    let sf = gsearch::snippet_filter(filter);
    let mut found = vec![];
    for chunk in ids.chunks(c.max_get().max(1)) {
        let real: Vec<&str> = chunk.iter().map(|i| crate::unified::real_id(i)).collect();
        let r = c.call(json!([["SearchSnippet/get", {"accountId": c.account, "filter": sf, "emailIds": real}, "s"]]))?;
        for s in r[0][1]["list"].as_array().cloned().unwrap_or_default() {
            let Some(eid) = s["emailId"].as_str() else { continue };
            let subj = s["subject"].as_str().map(gsearch::snippet_segments).filter(|x| gsearch::has_marked(x)).unwrap_or_default();
            let prev = s["preview"].as_str().map(gsearch::snippet_segments).filter(|x| gsearch::has_marked(x)).unwrap_or_default();
            if subj.is_empty() && prev.is_empty() { continue; }
            if let Some(list_id) = chunk.iter().find(|i| crate::unified::real_id(i) == eid) { found.push((list_id.clone(), subj, prev)); }
        }
    }
    Ok(found)
}

/// Caches fetched snippets for `styled`.
pub fn store_snippets(found: Vec<(String, Vec<(String, bool)>, Vec<(String, bool)>)>) {
    SNIP.with(|s| { let mut s = s.borrow_mut(); for (id, a, b) in found { s.insert(id, (a, b)); } });
}

pub fn segments(id: &str) -> Option<(Vec<(String, bool)>, Vec<(String, bool)>)> {
    SNIP.with(|s| s.borrow().get(id).cloned())
}

#[derive(Default)]
struct HighlightQuery {
    body_terms: Vec<String>,
    body: Option<regex::Regex>,
    subject: Option<regex::Regex>,
}

thread_local! { static HIGHLIGHTS: std::cell::RefCell<HighlightQuery> = Default::default(); }

/// Query operators never become body terms; `subject:` augments only the subject matches.
pub fn highlight_query(query: &str) {
    fn matcher(terms: &[String]) -> Option<regex::Regex> {
        if terms.is_empty() { return None; }
        let mut alternatives: Vec<_> = terms.iter().map(|t| regex::escape(t)).collect();
        alternatives.sort_by_key(|part| std::cmp::Reverse(part.len()));
        regex::RegexBuilder::new(&alternatives.join("|")).case_insensitive(true).build().ok()
    }
    let parsed = gsearch::parse(query);
    let normalize = |terms: Vec<String>| terms.into_iter().take(32)
        .map(|term| term.trim_end_matches('*').to_string())
        .filter(|term| !term.is_empty() && term.len() <= 128)
        .collect::<Vec<_>>();
    let body_terms = normalize(parsed.terms);
    let mut subject_terms = body_terms.clone();
    if let Some(subject) = parsed.mail.subject {
        subject_terms.extend(normalize(gsearch::parse(&subject).terms));
    }
    let body = matcher(&body_terms);
    let subject = matcher(&subject_terms);
    HIGHLIGHTS.with(|h| *h.borrow_mut() = HighlightQuery { body_terms, body, subject });
}

pub fn body_terms() -> Vec<String> { HIGHLIGHTS.with(|h| h.borrow().body_terms.clone()) }

pub fn match_ranges(text: &str, subject: bool) -> Vec<std::ops::Range<usize>> {
    HIGHLIGHTS.with(|h| {
        let h = h.borrow();
        let matcher = if subject { &h.subject } else { &h.body };
        matcher.as_ref().map(|re| re.find_iter(text).take(512).map(|m| m.range()).collect()).unwrap_or_default()
    })
}

thread_local! { static ACCENT: std::cell::RefCell<String> = std::cell::RefCell::new("#c8234a".into()); }

/// Hex form of a colour for markdown highlights.
pub fn hex(c: crate::ui_types::Color) -> String { format!("#{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue()) }

/// Highlights take the theme's accent; called whenever the theme or contrast changes.
pub fn set_accent(c: crate::ui_types::Color) { ACCENT.with(|a| *a.borrow_mut() = hex(c)); }

/// A new list started: drop the old one's snippets.
pub fn clear_snippets() { SNIP.with(|s| s.borrow_mut().clear()); }

/// Tests: the server's snippet for a message, without asking for it.
#[cfg(test)]
pub(crate) fn seed_snippet(id: &str, subject: Vec<(String, bool)>, preview: Vec<(String, bool)>) {
    SNIP.with(|s| { s.borrow_mut().insert(id.to_string(), (subject, preview)); });
}

/// The highlighted subject and preview of a row, as markdown with the marks in the accent
/// colour (None when it has no snippet).
pub fn styled(id: &str, subject: &str, preview: &str) -> Option<(String, String)> {
    SNIP.with(|s| {
        let s = s.borrow();
        let (subj, prev) = s.get(id)?;
        let color = ACCENT.with(|a| a.borrow().clone());
        let color = color.as_str();
        let (ps, pp) = (vec![(subject.to_string(), false)], vec![(preview.to_string(), false)]);
        let a = gsearch::snippet_markdown(if subj.is_empty() { &ps } else { subj }, color);
        let b = gsearch::snippet_markdown(if prev.is_empty() { &pp } else { prev }, color);
        Some((a, b))
    })
}
