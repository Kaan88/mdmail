//! The composer's recipient fields as chips with autocomplete (Bulwark email-composer.tsx
//! RecipientInput, handleAutocomplete, insertAutocomplete; contact-store getAutocomplete and
//! loadRecentRecipients). The field text (To, Cc, Bcc) stays the source of truth: a comma list
//! in which a contact group is written in RFC 5322 group syntax. Chips are built from it; the
//! edits here take a field's text and return the new text.
use crate::jmap::Client;
use crate::recipients::{self as r, Recipient, Sources, Suggestion};
use serde_json::{json, Value};

/// One recipient chip. `kind`: 0 an address, 1 a contact group, 2 not a valid address.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RChip {
    pub label: String,
    pub full: String,
    pub initials: String,
    pub kind: i32,
    pub selected: bool,
}

/// One row of the autocomplete list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RSugg {
    pub name: String,
    pub detail: String,
    pub initials: String,
    pub group: bool,
}

fn chip(x: &Recipient, selected: bool) -> RChip {
    match &x.group {
        Some(m) => RChip {
            label: format!("{} ({})", if x.name.trim().is_empty() { "Group" } else { x.name.trim() }, m.len()),
            full: m.iter().map(|m| r::format_recipient(&m.name, &m.email)).collect::<Vec<_>>().join(", "),
            initials: r::initials(&x.name, ""),
            kind: if m.iter().any(|m| !r::is_valid_email(&m.email)) { 2 } else { 1 },
            selected,
        },
        None => RChip {
            label: if x.name.trim().is_empty() { x.email.clone() } else { x.name.trim().to_string() },
            full: r::format_recipient(&x.name, &x.email),
            initials: r::initials(&x.name, &x.email),
            kind: if r::is_valid_email(&x.email) { 0 } else { 2 },
            selected,
        },
    }
}

/// The chips of a field's text; `armed` is the chip Backspace selected (removed by the next one).
pub fn chips(field: &str, armed: Option<usize>) -> Vec<RChip> {
    r::parse_list(field).iter().enumerate().map(|(i, x)| chip(x, armed == Some(i))).collect()
}

/// Suggestions for what is typed (`input`) in a field holding `field`: people already in the
/// field are left out, groups are always offered.
pub fn suggestions(src: &Sources, field: &str, input: &str) -> Vec<Suggestion> {
    let q = input.trim();
    if q.is_empty() { return vec![]; }
    let on: Vec<String> = r::expand(&r::parse_list(field)).into_iter().map(|x| x.email.to_lowercase()).collect();
    r::suggest(q, src).into_iter().filter(|x| x.group.is_some() || !on.contains(&x.email.to_lowercase())).collect()
}

/// How a suggestion is listed.
pub fn suggestion_row(x: &Suggestion) -> RSugg {
    match &x.group {
        Some((_, n)) => RSugg { name: x.name.clone(), detail: format!("Group · {n} member{}", if *n == 1 { "" } else { "s" }), initials: String::new(), group: true },
        None => RSugg {
            name: if x.name.is_empty() { r::to_unicode_email(&x.email) } else { x.name.clone() },
            detail: if x.name.is_empty() { String::new() } else { r::to_unicode_email(&x.email) },
            initials: r::initials(&x.name, &x.email), group: false,
        },
    }
}

/// The highlighted suggestion: the one the arrows moved to, else Bulwark's default pick (only
/// while the list answers what is typed now: `query` is the text the list was made for).
pub fn highlight(results: &[Suggestion], moved: Option<i32>, query: &str, input: &str) -> i32 {
    if results.is_empty() { return -1; }
    match moved { Some(i) => i, None if query == input.trim() => r::default_suggestion_index(input, results), None => -1 }
}

/// Whether typed or pasted text is a list of addresses rather than one being typed.
pub fn is_pasted_list(text: &str) -> bool {
    let t = text.trim();
    t.contains(['\n', ';']) || (t.contains([',', ' ', '\t']) && t.split(|c: char| c.is_whitespace() || c == ',').filter(|w| r::is_valid_email(w.trim_matches(['<', '>']))).count() >= 2)
}

/// A pasted list becomes chips at once (Bulwark handlePaste): the new field text and what is no
/// address, which stays typed. None when the text holds no address.
pub fn paste(field: &str, text: &str) -> Option<(String, String)> {
    let mut list = r::parse_list(field);
    let have: Vec<String> = list.iter().map(|x| x.email.clone()).collect();
    let (valid, invalid) = r::split_pasted(text.trim(), &have);
    if valid.is_empty() { return None; }
    list.extend(valid);
    Some((r::format_list(&list), invalid.join(" ")))
}

/// Put what is typed into chips (on Enter, Tab, blur and before sending): the new field text.
/// Entries that are not addresses still become chips, marked invalid.
pub fn commit(field: &str, input: &str) -> String {
    if input.trim().is_empty() { return field.to_string(); }
    let mut list = r::parse_list(field);
    if input.contains([',', ';']) {
        let have: Vec<String> = list.iter().map(|x| x.email.clone()).collect();
        let (valid, invalid) = r::split_pasted(input, &have);
        list.extend(valid);
        list.extend(invalid.iter().map(|x| r::parse_recipient(x)));
    } else {
        list.push(r::parse_recipient(input));
    }
    r::format_list(&list)
}

/// A suggestion taken: the new field text (a group goes in with its members). None for a group
/// without members.
pub fn insert(field: &str, sug: &Suggestion, src: &Sources) -> Option<String> {
    let mut list = r::parse_list(field);
    match &sug.group {
        Some((id, _)) => {
            let members = src.groups.iter().find(|g| &g.0 == id).map(|g| g.2.clone()).unwrap_or_default();
            if members.is_empty() { return None; }
            list.push(Recipient { name: sug.name.clone(), email: String::new(), group: Some(members) });
        }
        None => list.push(Recipient::addr(&sug.name, &sug.email)),
    }
    Some(r::format_list(&list))
}

/// Chip `i` removed: the new field text.
pub fn remove(field: &str, i: usize) -> String {
    let mut list = r::parse_list(field);
    if i < list.len() { list.remove(i); }
    r::format_list(&list)
}

/// Double-click on chip `i`: a group opens up into its members (the new field text, nothing to
/// type); a person leaves the chips and goes back into the input to be edited (the new field
/// text and the input text). `input` is what was typed meanwhile; it is committed first.
pub fn edit_chip(field: &str, input: &str, i: usize) -> Option<(String, Option<String>)> {
    let mut list = r::parse_list(field);
    if i >= list.len() { return None; }
    let x = list.remove(i);
    match x.group {
        Some(m) => {
            let have: Vec<String> = list.iter().map(|y| y.email.to_lowercase()).collect();
            let add: Vec<Recipient> = m.into_iter().filter(|y| !have.contains(&y.email.to_lowercase())).collect();
            for (k, y) in add.into_iter().enumerate() { list.insert(i + k, y); }
            Some((r::format_list(&list), None))
        }
        None => {
            let mut list = r::parse_list(&commit(field, input));
            if i < list.len() { list.remove(i); }
            Some((r::format_list(&list), Some(r::format_recipient(&x.name, &x.email))))
        }
    }
}

/// Leaving a field with suggestions open: partial text ("sa") stays in the input instead of
/// becoming an invalid chip; anything that is an address (or a list) is committed.
pub fn blur_commits(input: &str, suggestions_open: bool) -> bool {
    if input.trim().is_empty() { return false; }
    if !suggestions_open || input.contains([',', ';']) { return true; }
    r::is_valid_email(&r::parse_recipient(input).email)
}

// ---------------------------------------------------------------- sources

fn card_name(c: &Value) -> String {
    if let Some(f) = c["name"]["full"].as_str().filter(|s| !s.trim().is_empty()) { return f.trim().to_string(); }
    let comps: Vec<&str> = c["name"]["components"].as_array().map(|a| a.iter()
        .filter(|x| x["kind"].as_str() != Some("separator")).filter_map(|x| x["value"].as_str()).collect()).unwrap_or_default();
    comps.join(" ").trim().to_string()
}

/// Addresses of a card, the preferred one (lowest `pref`) first.
fn card_emails(c: &Value) -> Vec<String> {
    let mut v: Vec<(i64, String)> = c["emails"].as_object().map(|o| o.values().filter_map(|e| {
        e["address"].as_str().filter(|a| !a.trim().is_empty()).map(|a| (e["pref"].as_i64().unwrap_or(100), a.trim().to_string()))
    }).collect()).unwrap_or_default();
    v.sort_by_key(|x| x.0);
    v.into_iter().map(|x| x.1).collect()
}

fn bare(k: &str) -> &str { k.strip_prefix("urn:uuid:").unwrap_or(k) }

/// Individual contacts for autocomplete and name-aware spelling.
fn sources_from_cards(cards: &[Value]) -> Sources {
    let mut sources = Sources::default();
    for card in cards.iter().filter(|card| !crate::contacts::is_group(card)) {
        let name = card_name(card);
        let emails = card_emails(card);
        if emails.is_empty() && !name.is_empty() {
            sources.contacts_without_email.push(name);
        } else {
            sources.contacts.extend(emails.into_iter().map(|email| (name.clone(), email)));
        }
    }
    sources
}

/// People written to, newest first, one entry per address (Bulwark loadRecentRecipients).
pub fn recent_from_sent(emails: &[Value]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    for m in emails {
        for x in ["to", "cc"].iter().flat_map(|k| m[*k].as_array().cloned().unwrap_or_default()) {
            let Some(e) = x["email"].as_str().map(str::trim).filter(|e| !e.is_empty()) else { continue };
            if out.iter().any(|o| o.1.eq_ignore_ascii_case(e)) { continue; }
            out.push((x["name"].as_str().unwrap_or("").trim().to_string(), e.to_string()));
        }
    }
    out
}

/// Read the address book and the Sent folder for suggestions (Bulwark reads them again after
/// 10 minutes, or for another account).
pub fn fetch_sources(c: &Client) -> Sources {
    let cards: Vec<Value> = (|| -> Result<Vec<Value>, String> {
        if !c.has("urn:ietf:params:jmap:contacts") { return Ok(vec![]); }
        let Some(acc) = c.personal_account_for(crate::contacts::CAP) else { return Ok(vec![]) };
        let ids = c.query_all("ContactCard/query", &acc, json!({}))?;
        c.get_all("ContactCard/get", &acc, &ids, Some(&json!(["id", "kind", "name", "emails", "members"])))
    })().unwrap_or_default();
    let sent: Vec<Value> = (|| -> Result<Vec<Value>, String> {
        let roles = c.role_ids()?;
        let Some(sent) = roles.get("sent") else { return Ok(vec![]) };
        let r = c.call(json!([
            ["Email/query", {"accountId": c.account, "filter": {"inMailbox": sent}, "sort": [{"property": "receivedAt", "isAscending": false}], "limit": 300}, "q"],
            ["Email/get", {"accountId": c.account, "#ids": {"resultOf": "q", "name": "Email/query", "path": "/ids"}, "properties": ["to", "cc"]}, "g"]
        ]))?;
        Ok(r[1][1]["list"].as_array().cloned().unwrap_or_default())
    })().unwrap_or_default();
    let mut sources = sources_from_cards(&cards);
    sources.recent = recent_from_sent(&sent);
    sources.cache_contact_spellings();
    sources
}

#[cfg(test)]
mod tests {
    #[test]
    fn blur_keeps_partial_text_while_suggestions_are_open() {
        assert!(!super::blur_commits("sa", true));
        assert!(super::blur_commits("sa", false));
        assert!(super::blur_commits("a@b.com", true));
        assert!(super::blur_commits("Ann <a@b.com>", true));
        assert!(!super::blur_commits("  ", false));
    }

    use super::*;

    #[test]
    fn cards_to_sources() {
        let cards = vec![
            json!({"id": "c1", "uid": "urn:uuid:u1", "name": {"full": "Ann Lee"}, "emails": {"a": {"address": "ann@x.io", "pref": 2}, "b": {"address": "lee@y.io", "pref": 1}}}),
            json!({"id": "c2", "name": {"components": [{"kind": "given", "value": "Bo"}, {"kind": "surname", "value": "Ek"}]}, "emails": {"a": {"address": "bo@x.io"}}}),
            json!({"id": "c3", "name": {"full": "No Mail"}}),
            json!({"id": "g1", "kind": "group", "name": {"full": "Team"}, "members": {"urn:uuid:u1": true, "c2": true, "c3": true, "zz": false}}),
        ];
        let people = sources_from_cards(&cards);
        assert_eq!(people.contacts, vec![("Ann Lee".into(), "lee@y.io".into()), ("Ann Lee".into(), "ann@x.io".into()), ("Bo Ek".into(), "bo@x.io".into())]);
        assert_eq!(people.contacts_without_email, ["No Mail"]);
    }

    #[test]
    fn recent_dedup() {
        let sent = vec![
            json!({"to": [{"name": "A", "email": "a@x.io"}], "cc": [{"email": "b@x.io"}]}),
            json!({"to": [{"name": "Old A", "email": "A@X.IO"}, {"email": " "}]}),
        ];
        assert_eq!(recent_from_sent(&sent), vec![("A".into(), "a@x.io".into()), ("".into(), "b@x.io".into())]);
    }
}
