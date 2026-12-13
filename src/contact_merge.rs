//! Duplicate contacts: finding them and merging several cards into one (Bulwark
//! lib/contacts/merge.ts). The most recently changed card stays and gets every entry the
//! others have and it lacks; single fields only when it has none. The others are deleted
//! and their group memberships move to the kept card.
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};

fn fold(t: &str) -> String {
    // strip accents for the common Latin letters (NFKD without a Unicode table)
    let base: String = t.chars().map(|c| match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a', 'À'..='Å' => 'a', 'ç' | 'ć' | 'č' | 'Ç' => 'c', 'è'..='ë' | 'ē' | 'ę' | 'ě' | 'È'..='Ë' => 'e',
        'ì'..='ï' | 'ı' | 'İ' | 'Ì'..='Ï' => 'i', 'ñ' | 'ń' | 'Ñ' => 'n', 'ò'..='ö' | 'ø' | 'ő' | 'Ò'..='Ö' | 'Ø' => 'o', 'ù'..='ü' | 'ű' | 'Ù'..='Ü' => 'u',
        'ý' | 'ÿ' | 'Ý' => 'y', 'ş' | 'ś' | 'š' | 'Ş' | 'Š' => 's', 'ğ' | 'Ğ' => 'g', 'ž' | 'ź' | 'ż' | 'Ž' => 'z', 'ł' | 'Ł' => 'l', 'ß' => 's',
        c => c,
    }).collect();
    base.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The name as a key: case, accents, order and commas do not count.
pub fn name_key(c: &Value) -> String {
    let parts: Vec<String> = c["name"]["components"].as_array().map(|a| a.iter()
        .filter(|x| matches!(x["kind"].as_str(), Some("given" | "surname" | "given2")))
        .filter_map(|x| x["value"].as_str().map(String::from)).collect()).unwrap_or_default();
    let text = if parts.is_empty() { c["name"]["full"].as_str().unwrap_or("").to_string() } else { parts.join(" ") };
    let mut words: Vec<String> = fold(&text).split([' ', ',']).filter(|w| !w.is_empty()).map(String::from).collect();
    words.sort();
    let k = words.join(" ");
    if k.chars().count() >= 3 { k } else { String::new() }
}

/// The phone's last eight digits, so "+49 30 550000" and "030 550000" match.
pub fn phone_key(n: &str) -> String {
    let d: String = n.chars().filter(|c| c.is_ascii_digit()).collect();
    if d.len() >= 7 { d[d.len().saturating_sub(8)..].to_string() } else { String::new() }
}

fn entries(c: &Value, k: &str) -> Vec<Value> { c[k].as_object().map(|o| o.values().cloned().collect()).unwrap_or_default() }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    pub ids: Vec<String>,
    pub name_from: Option<String>,
}

fn match_keys(card: &Value) -> Vec<(&'static str, String, String)> {
    let mut keys = Vec::new();
    let name = name_key(card);
    if !name.is_empty() { keys.push(("Name", name, crate::contacts::display_name(card))); }
    for email in entries(card, "emails") {
        if let Some(address) = email["address"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            keys.push(("Email", address.to_lowercase(), address.into()));
        }
    }
    for phone in entries(card, "phones") {
        if let Some(number) = phone["number"].as_str() {
            let key = phone_key(number);
            if !key.is_empty() { keys.push(("Phone", key, number.into())); }
        }
    }
    keys
}

/// Shared values for each card, using the same keys as duplicate discovery.
pub fn match_evidence(cards: &[Value]) -> Vec<Vec<String>> {
    use std::collections::{BTreeSet, HashMap};
    let keys: Vec<_> = cards.iter().map(match_keys).collect();
    let mut counts = HashMap::new();
    for row in &keys {
        for key in row.iter().map(|(kind, key, _)| (*kind, key.as_str())).collect::<BTreeSet<_>>() {
            *counts.entry(key).or_insert(0) += 1;
        }
    }
    keys.iter().map(|row| row.iter().filter(|(kind, key, _)| counts[&(*kind, key.as_str())] > 1)
        .map(|(kind, _, value)| format!("{kind} · {value}")).collect::<BTreeSet<_>>().into_iter().collect()).collect()
}

pub fn has_name(card: &Value) -> bool { has_value(&card["name"]) }

/// What the user is choosing in duplicate review. A display name can omit parts of the
/// structured name, such as the generation, that the merge will actually retain.
pub fn review_name(card: &Value) -> String {
    let name = &card["name"];
    let mut parts: Vec<_> = name["components"].as_array().into_iter().flatten().filter_map(|part| {
        let order = match part["kind"].as_str().unwrap_or("") {
            "separator" => return None,
            "title" | "prefix" => 0,
            "given" => 1,
            "given2" | "middle" | "additional" => 2,
            "surname" | "surname2" => 3,
            "generation" | "suffix" => 4,
            _ => 5,
        };
        let value = part["value"].as_str()?.trim();
        (!value.is_empty()).then_some((order, value))
    }).collect();
    if name["isOrdered"] != true { parts.sort_by_key(|(order, _)| *order); }
    let structured = parts.into_iter().map(|(_, value)| value).collect::<Vec<_>>().join(" ");
    let Some(full) = name["full"].as_str().map(str::trim).filter(|full| !full.is_empty()) else {
        return if structured.is_empty() { crate::contacts::display_name(card) } else { structured };
    };
    if structured.is_empty() || full.split_whitespace().eq(structured.split_whitespace()) { full.to_owned() }
    else { format!("{full} ({structured})") }
}

fn normalized_name(value: &str) -> String {
    value.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Compare the recorded names by component role. Discovery can ignore roles, suffixes
/// and accents, but those differences matter when one card's name will be discarded.
fn name_roles(card: &Value) -> Vec<(&str, &str)> {
    card["name"]["components"].as_array().into_iter().flatten().filter_map(|part| {
        let kind = match part["kind"].as_str().unwrap_or("") {
            "separator" => return None,
            "title" | "prefix" => "title",
            "given2" | "middle" | "additional" => "given2",
            "generation" | "suffix" => "generation",
            other => other,
        };
        let value = part["value"].as_str()?.trim();
        (!value.is_empty()).then_some((kind, value))
    }).collect()
}

fn recorded_name(card: &Value) -> (Vec<(String, String)>, String) {
    let mut components: Vec<_> = name_roles(card).into_iter()
        .map(|(kind, value)| (kind.to_owned(), normalized_name(value))).collect();
    components.sort_by(|a, b| a.0.cmp(&b.0));
    (components, normalized_name(card["name"]["full"].as_str().unwrap_or("")))
}

/// When rendered names coincide, expose how the terms are recorded and suggest the card
/// with the richer role information. The merge still requires an explicit name choice.
pub fn distinguish_name_roles(cards: &[&Value]) -> Option<(Vec<String>, Option<usize>)> {
    if !conflicting_names(cards.iter().copied()) { return None; }
    let roles: Vec<_> = cards.iter().map(|card| name_roles(card)).collect();
    let score = |parts: &[(&str, &str)]| {
        parts.iter().filter(|(kind, _)| matches!(*kind, "title" | "given" | "given2" | "surname" | "surname2" | "generation"))
            .map(|(kind, _)| kind).collect::<std::collections::BTreeSet<_>>().len()
    };
    let scores: Vec<_> = roles.iter().map(|parts| score(parts)).collect();
    let max = scores.iter().copied().max().unwrap_or(0);
    let mut best = scores.iter().enumerate().filter(|&(_, score)| *score == max).map(|(i, _)| i);
    let preferred = best.next().filter(|_| best.next().is_none());
    let labels = roles.iter().map(|parts| {
        if parts.is_empty() { return "No structured name".into(); }
        parts.iter().map(|(kind, value)| {
            let label = match *kind {
                "title" => "Prefix",
                "given" => "Given",
                "given2" => "Middle name",
                "surname" => "Surname",
                "surname2" => "Second surname",
                "generation" => "Suffix",
                "" => "Name part",
                other => other,
            };
            format!("{label}: {value}")
        }).collect::<Vec<_>>().join(" · ")
    }).collect();
    Some((labels, preferred))
}

pub fn conflicting_names(cards: impl IntoIterator<Item = impl std::borrow::Borrow<Value>>) -> bool {
    let mut names = cards.into_iter().map(|card| recorded_name(card.borrow()))
        .filter(|(components, full)| !components.is_empty() || !full.is_empty());
    let Some((first_parts, first_full)) = names.next() else { return false };
    let mut full = (!first_full.is_empty()).then_some(first_full);
    for (parts, candidate) in names {
        if parts != first_parts { return true; }
        if !candidate.is_empty() && full.get_or_insert_with(|| candidate.clone()) != &candidate { return true; }
    }
    false
}

/// Groups (indexes into `cards`) of likely duplicates: the same name, email or phone.
pub fn find_groups(cards: &[Value]) -> Vec<Vec<usize>> {
    let idx: Vec<usize> = (0..cards.len()).filter(|i| cards[*i]["kind"] != "group").collect();
    let mut parent: Vec<usize> = (0..cards.len()).collect();
    fn find(p: &mut Vec<usize>, i: usize) -> usize { if p[i] == i { i } else { let r = find(p, p[i]); p[i] = r; r } }
    let mut seen = std::collections::HashMap::new();
    for &i in &idx {
        for (kind, key, _) in match_keys(&cards[i]) {
            let k = (kind, key);
            match seen.get(&k) {
                None => { seen.insert(k, i); }
                Some(&f) => { let (a, b) = (find(&mut parent, i), find(&mut parent, f)); parent[a] = b; }
            }
        }
    }
    let mut groups: Vec<(usize, Vec<usize>)> = vec![];
    for &i in &idx {
        let r = find(&mut parent, i);
        match groups.iter_mut().find(|g| g.0 == r) { Some(g) => g.1.push(i), None => groups.push((r, vec![i])) }
    }
    groups.into_iter().map(|g| g.1).filter(|g| g.len() > 1).collect()
}

const MULTI: [&str; 17] = ["emails", "phones", "addresses", "onlineServices", "notes", "nicknames", "organizations", "titles", "anniversaries",
    "personalInfo", "relatedTo", "cryptoKeys", "links", "directories", "preferredLanguages", "calendars", "schedulingAddresses"];
const SINGLE: [&str; 3] = ["name", "language", "speakToAs"];

/// Compare complete dial strings. Without a region, a national trunk prefix or
/// international access prefix cannot safely be translated to a country code.
fn normalized_phone(number: &str) -> Option<String> {
    static PHONE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)^(?:tel:)?(\+?[0-9().\s-]+?)(?:(?:;ext=|\s*(?:ext\.?|x)\s*)([0-9]+))?$").unwrap()
    });
    let parts = PHONE.captures(number.trim())?;
    let base = parts[1].trim();
    let digits: String = base.chars().filter(char::is_ascii_digit).collect();
    if digits.is_empty() { return None; }
    let prefix = if base.starts_with('+') { "+" } else { "" };
    let extension = parts.get(2).map_or("", |m| m.as_str());
    Some(format!("{prefix}{digits};{extension}"))
}

fn folded(value: &str) -> String {
    icu_casemap::CaseMapper::new().fold_string(value.trim()).into_owned()
}

fn collapsed(value: &str) -> String { value.split_whitespace().collect::<Vec<_>>().join(" ") }

fn text_at<'a>(entry: &'a Value, field: &str) -> Option<&'a str> {
    entry[field].as_str().map(str::trim).filter(|value| !value.is_empty())
}

fn postal_part(part: &Value) -> Option<(&str, String)> {
    let kind = part["kind"].as_str()?;
    let value = text_at(part, "value")?;
    Some((if kind == "extension" { "apartment" } else { kind }, folded(&collapsed(value))))
}

fn postal_value(address: &Value) -> Value {
    let mut values: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (kind, value) in address["components"].as_array().into_iter().flatten().filter_map(postal_part) {
        values.entry(kind).or_default().push(value);
    }
    for (field, kind) in [("street", "name"), ("extendedAddress", "apartment"),
        ("postOfficeBox", "postOfficeBox"), ("locality", "locality"), ("region", "region"),
        ("postcode", "postcode"), ("country", "country")] {
        if let Some(value) = text_at(address, field) {
            let value = folded(&collapsed(value));
            let parts = values.entry(kind).or_default();
            if !parts.contains(&value) { parts.push(value); }
        }
    }
    if values.is_empty() {
        return crate::vcard::formatted_address(address).map_or(Value::Null, |text| json!(folded(&collapsed(text))));
    }
    json!(values)
}

/// Bucket entries by their visible value. Titles and organisations need one more
/// comparison within the bucket because a reference or unit list may be absent.
fn entry_value(field: &str, id: &str, entry: &Value) -> String {
    let text = |property| text_at(entry, property).unwrap_or("");
    let value = match field {
        "emails" => json!(text("address").to_lowercase()),
        "phones" => {
            let number = text("number");
            normalized_phone(number).map_or_else(|| json!(["raw", number]), |dial| json!(["dial", dial]))
        }
        "addresses" => postal_value(entry),
        "notes" => json!(collapsed(text("note"))),
        "nicknames" | "organizations" => json!(folded(text("name"))),
        // The card draws runs of whitespace in a title as a single space.
        "titles" => json!([folded(&collapsed(text("name"))), text_at(entry, "kind").unwrap_or("title")]),
        "onlineServices" => json!(folded(text_at(entry, "uri").or_else(|| text_at(entry, "user")).unwrap_or(""))),
        // A related person's identity is the map key itself.
        "relatedTo" => json!(id),
        _ => {
            let mut exact = entry.clone();
            if let Some(values) = exact.as_object_mut() {
                values.retain(|key, value| !matches!(key.as_str(), "pref" | "contexts" | "label") && !value.is_null());
            }
            exact.sort_all_objects();
            exact
        }
    };
    value.to_string()
}

fn unit_name(unit: &Value) -> String { folded(text_at(unit, "name").unwrap_or("")) }

fn unit_names(entry: &Value) -> Vec<String> {
    let mut units: Vec<_> = entry["units"].as_array().into_iter().flatten().map(unit_name).collect();
    units.sort();
    units
}

fn is_subset(smaller: &[String], larger: &[String]) -> bool {
    let mut remaining = larger.iter();
    smaller.iter().all(|item| remaining.any(|candidate| candidate == item))
}

fn compatible_entries(field: &str, existing: &Value, incoming: &Value) -> bool {
    let compatible_optional = |key| match (text_at(existing, key), text_at(incoming, key)) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    };
    match field {
        "organizations" => {
            let a = unit_names(existing);
            let b = unit_names(incoming);
            if a.len() <= b.len() { is_subset(&a, &b) } else { is_subset(&b, &a) }
        }
        // Two identical titles can be held at different organisations.
        "titles" => compatible_optional("organizationId"),
        "addresses" => match (text_at(existing, "countryCode"), text_at(incoming, "countryCode")) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => true,
        },
        _ => true,
    }
}

fn union_fields(kept: &mut Value, incoming: &Value, structured: Option<&str>) {
    let (Some(kept), Some(incoming)) = (kept.as_object_mut(), incoming.as_object()) else { return; };
    for (key, value) in incoming {
        if value.is_null() || structured == Some(key) { continue; }
        let current = kept.entry(key.clone()).or_insert(Value::Null);
        if current.is_null() || current.as_str().is_some_and(|value| value.trim().is_empty()) {
            *current = value.clone();
        } else if key == "pref" {
            if let Some(rank) = value.as_i64().filter(|rank| current.as_i64().is_none_or(|old| *rank < old)) {
                *current = json!(rank);
            }
        } else if key == "label" {
            if let (Some(old), Some(new)) = (current.as_str(), value.as_str()) {
                // JSContact has a single label string. Display both labels in it.
                let mut labels: Vec<_> = old.split(" / ").collect();
                for label in new.split(" / ").map(str::trim).filter(|label| !label.is_empty()) {
                    if !labels.contains(&label) { labels.push(label); }
                }
                *current = json!(labels.join(" / "));
            }
        } else if current.is_object() && value.is_object() {
            union_fields(current, value, None);
        } else if let (Some(current), Some(other)) = (current.as_array_mut(), value.as_array()) {
            for item in other {
                if !current.contains(item) { current.push(item.clone()); }
            }
        } else if current == &Value::Bool(false) && value == &Value::Bool(true) {
            *current = Value::Bool(true);
        }
    }
}

fn enrich_parts<K: PartialEq>(kept: &mut Value, incoming: &Value, identity: impl Fn(&Value) -> K) {
    let Some(incoming) = incoming.as_array() else { return; };
    let Some(kept_parts) = kept.as_array_mut().filter(|parts| !parts.is_empty()) else {
        *kept = json!(incoming);
        return;
    };
    let mut remaining: Vec<_> = incoming.iter().map(|part| (identity(part), Some(part))).collect();
    for part in kept_parts {
        let key = identity(part);
        if let Some((_, other)) = remaining.iter_mut().find(|(id, part)| *id == key && part.is_some()) {
            // Each occurrence is paired once, even when the same unit name recurs.
            union_fields(part, other.take().unwrap(), None);
        }
    }
}

fn merge_entry(field: &str, kept: &mut Value, incoming: &Value) {
    let structured = match field {
        "addresses" => {
            if incoming["components"].is_array() {
                enrich_parts(&mut kept["components"], &incoming["components"], |part| {
                    postal_part(part).map(|(kind, value)| (kind.to_owned(), value))
                });
            }
            Some("components")
        }
        "organizations" => {
            if let Some(units) = incoming["units"].as_array() {
                if kept["units"].as_array().is_none_or(|current| units.len() > current.len()) {
                    let mut richer = incoming.clone();
                    enrich_parts(&mut richer["units"], &kept["units"], unit_name);
                    union_fields(&mut richer, kept, Some("units"));
                    *kept = richer;
                    return;
                }
                enrich_parts(&mut kept["units"], &incoming["units"], unit_name);
            }
            Some("units")
        }
        _ => None,
    };
    union_fields(kept, incoming, structured);
}

fn has_value(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => {
            if o.contains_key("components") || o.contains_key("full") {
                o.get("components").and_then(|c| c.as_array()).is_some_and(|c| !c.is_empty()) || o.get("full").and_then(|f| f.as_str()).is_some_and(|f| !f.trim().is_empty())
            } else { !o.is_empty() }
        }
        _ => true,
    }
}

fn updated_at(c: &Value) -> i64 {
    c["updated"].as_str().and_then(|u| chrono::DateTime::parse_from_rfc3339(u).ok()).map(|t| t.timestamp_millis()).unwrap_or(i64::MIN)
}

fn free_key(m: &Map<String, Value>, k: &str) -> String {
    if !m.contains_key(k) { return k.to_string(); }
    (1..).map(|n| format!("{k}m{n}")).find(|x| !m.contains_key(x)).unwrap()
}

pub fn survivor_index(cards: &[Value]) -> Option<usize> {
    cards.iter().enumerate().max_by_key(|(i, card)| (updated_at(card), std::cmp::Reverse(*i)))
        .map(|(i, _)| i)
}

pub struct MergePlan {
    pub keep: Value,
    pub others: Vec<Value>,
    /// Only the properties that change, each in full.
    pub patch: Map<String, Value>,
    #[allow(dead_code)]
    pub result: Value,
}

/// How the cards become one; the first stays when none says when it changed.
#[cfg(test)]
pub fn plan(cards: &[Value]) -> Option<MergePlan> { plan_keeping(cards, None) }

pub fn plan_keeping(cards: &[Value], survivor: Option<&str>) -> Option<MergePlan> {
    let survivor = survivor.or_else(|| survivor_index(cards).and_then(|i| cards[i]["id"].as_str()));
    let mut order: Vec<(usize, &Value)> = cards.iter().enumerate().collect();
    order.sort_by_key(|(index, card)| (card["id"].as_str() != survivor, std::cmp::Reverse(updated_at(card)), *index));
    let keep = order.first()?.1.clone();
    let others: Vec<Value> = order[1..].iter().map(|x| x.1.clone()).collect();
    let mut result = keep.clone();
    for field in MULTI {
        if let Some(entries) = result.get_mut(field).and_then(Value::as_object_mut) {
            entries.clear();
        }
    }
    let mut by_value: HashMap<(&str, String), Vec<String>> = HashMap::new();
    for other in std::iter::once(&keep).chain(&others) {
        let mut org_ids: HashMap<String, String> = HashMap::new();
        for key in MULTI {
            let Some(from) = other[key].as_object().filter(|o| !o.is_empty()) else { continue };
            if !result[key].is_object() { result[key] = json!({}); }
            let into = result[key].as_object_mut().unwrap();
            for (ek, e) in from {
                if e.is_null() { continue; }
                let mut copy = e.clone();
                if key == "titles" {
                    if let Some(m) = copy["organizationId"].as_str().and_then(|o| org_ids.get(o)).cloned() { copy["organizationId"] = json!(m); }
                }
                let same_value = by_value.entry((key, entry_value(key, ek, &copy))).or_default();
                if let Some(id) = same_value.iter().find(|id| compatible_entries(key, &into[*id], &copy)) {
                    merge_entry(key, into.get_mut(id).unwrap(), &copy);
                    if key == "organizations" { org_ids.insert(ek.clone(), id.clone()); }
                    continue;
                }
                let nk = free_key(into, ek);
                if key == "organizations" { org_ids.insert(ek.clone(), nk.clone()); }
                into.insert(nk.clone(), copy);
                same_value.push(nk);
            }
        }
        if let Some(kw) = other["keywords"].as_object() {
            for (k, on) in kw {
                if *on == true && result["keywords"][k] != true {
                    if !result["keywords"].is_object() { result["keywords"] = json!({}); }
                    result["keywords"][k] = json!(true);
                }
            }
        }
        for key in SINGLE {
            if !has_value(&result[key]) && has_value(&other[key]) { result[key] = other[key].clone(); }
        }
        let has_photo = entries(&result, "media").iter().any(|m| m["kind"] == "photo");
        if !has_photo {
            if let Some((k, m)) = other["media"].as_object().and_then(|o| o.iter().find(|(_, m)| m["kind"] == "photo")) {
                if !result["media"].is_object() { result["media"] = json!({}); }
                let nk = free_key(result["media"].as_object().unwrap(), k);
                result["media"][nk] = m.clone();
            }
        }
    }
    if let Some(keywords) = result.get_mut("keywords").and_then(Value::as_object_mut) {
        crate::contacts::deduplicate_category_keys(keywords);
    }
    let mut patch = Map::new();
    for key in MULTI.iter().chain(SINGLE.iter()).chain(["keywords", "media"].iter()) {
        if result.get(*key) != keep.get(*key) { patch.insert(key.to_string(), result[*key].clone()); }
    }
    Some(MergePlan { keep, others, patch, result })
}

/// The keys a group's `members` may list a card under.
pub fn member_keys(c: &Value) -> Vec<String> {
    let mut k = vec![];
    if let Some(u) = c["uid"].as_str().filter(|u| !u.is_empty()) {
        k.push(u.to_string());
        k.push(match u.strip_prefix("urn:uuid:") { Some(b) => b.to_string(), None => format!("urn:uuid:{u}") });
    }
    if let Some(id) = c["id"].as_str() { k.push(id.to_string()); }
    k
}

/// The groups listing a merged-away card, with their new `members`: those out, the kept card in.
pub fn group_moves(groups: &[Value], keep: &Value, others: &[Value]) -> Vec<(String, Value)> {
    let other_keys: std::collections::HashSet<String> = others.iter().flat_map(member_keys).collect();
    let keep_keys = member_keys(keep);
    let mut out = vec![];
    for g in groups {
        let Some(m) = g["members"].as_object() else { continue };
        let listed: Vec<&String> = m.iter().filter(|(k, v)| **v == true && other_keys.contains(*k)).map(|(k, _)| k).collect();
        if listed.is_empty() { continue; }
        let mut members = m.clone();
        for k in listed { members.remove(k); }
        if !keep_keys.iter().any(|k| members.get(k) == Some(&json!(true))) {
            let k = keep["uid"].as_str().filter(|u| !u.is_empty()).or(keep["id"].as_str()).unwrap_or("").to_string();
            members.insert(k, json!(true));
        }
        out.push((g["id"].as_str().unwrap_or("").to_string(), Value::Object(members)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr68_r5_1_merge_writes_best_preference_and_keeps_other_ranks() {
        let a = json!({"id":"a","emails":{
            "daily":{"address":"daily@demo.example"},"archive":{"address":"archive@demo.example"}}});
        let b = json!({"id":"b","emails":{"daily":{"address":"daily@demo.example","pref":1}}});
        let c = json!({"id":"c","emails":{
            "daily":{"address":"daily@demo.example","pref":3},"weekly":{"address":"weekly@demo.example","pref":5}}});
        let copies = [a, b, c];
        let only_pref = plan(&copies[..2]).unwrap();
        assert_eq!(only_pref.patch["emails"]["daily"]["pref"], 1);
        for survivor in ["a", "b", "c"] {
            let merged = plan_keeping(&copies, Some(survivor)).unwrap();
            assert_eq!(merged.result["emails"]["daily"]["pref"], 1);
            assert_eq!(merged.result["emails"]["weekly"]["pref"], 5);
            assert_eq!(merged.result["emails"].as_object().unwrap().len(), 3);
            assert!(crate::vcard::generate(&[merged.result]).contains("EMAIL;PREF=1:daily@demo.example"));
            if survivor != "b" { assert_eq!(merged.patch["emails"]["daily"]["pref"], 1); }
        }
    }

    #[test]
    fn pr68_r5_2_equal_addresses_and_dial_strings_union_contact_metadata() {
        let a = json!({"id":"a","emails":{
            "e":{"address":"River@demo.example","label":"Office desk","contexts":{"work":true},"pref":4}},
            "phones":{"p":{"number":"+1 (415) 555-0119","contexts":{"work":true},"features":{"voice":true}}}});
        let b = json!({"id":"b","emails":{
            "e":{"address":" river@DEMO.example ","label":"Direct","contexts":{"work":false,"private":true},"pref":2}},
            "phones":{"p":{"number":"tel:+1-415-555-0119","contexts":{},"features":{"text":true},"label":"Desk","pref":1}}});
        let c = json!({"id":"c","emails":{
            "e":{"address":"river@demo.example","label":"Direct","contexts":null,
                 "extra":{"tag":"kept"}},"distinct":{"address":"other@demo.example"}},
            "phones":{"distinct":{"number":"+1-415-555-0119 ext. 2"}}});
        let merged = plan(&[a, b, c]).unwrap().result;
        assert_eq!(merged["emails"].as_object().unwrap().len(), 2);
        assert_eq!(merged["emails"]["e"]["contexts"], json!({"work":true,"private":true}));
        assert_eq!(merged["emails"]["e"]["label"], "Office desk / Direct");
        assert_eq!(merged["emails"]["e"]["extra"]["tag"], "kept");
        assert_eq!(merged["emails"]["e"]["pref"], 2);
        assert_eq!(merged["phones"].as_object().unwrap().len(), 2);
        assert_eq!(merged["phones"]["p"]["contexts"], json!({"work":true}));
        assert_eq!(merged["phones"]["p"]["features"], json!({"voice":true,"text":true}));
        assert_eq!(merged["phones"]["p"]["label"], "Desk");
        assert_eq!(merged["phones"]["p"]["pref"], 1);
        let vcf = crate::vcard::generate(&[merged]);
        assert!(vcf.contains("EMAIL;TYPE=WORK,HOME;PREF=2"));
    }

    #[test]
    fn pr68_r5_3_merge_normalizes_each_value_preserving_distinct_entries() {
        let a = json!({"id":"a",
            "addresses":{"a":{"components":[{"kind":"name","value":"42 Maple Road"},
                                            {"kind":"apartment","value":"5"}]}},
            "notes":{"n":{"note":"Call after lunch"}},
            "nicknames":{"n":{"name":"Rivi"},"i":{"name":"Straße"}},
            "organizations":{"o":{"name":"Birch Design","units":[{"name":"Research","sortAs":"1"}],"label":"Client"}},
            "titles":{"t":{"name":"Studio Lead","organizationId":"o"}},
            "onlineServices":{"s":{"uri":"xmpp:rivi@chat.example"},"user":{"user":"River"}}});
        let b = json!({"id":"b",
            "addresses":{"a":{"components":[{"kind":"apartment","value":" 5 "},
                {"kind":"name","value":"42  MAPLE ROAD","example":"retained"}],"timeZone":"America/New_York"}},
            "notes":{"n":{"note":" Call\n after lunch ","author":"River"}},
            "nicknames":{"n":{"name":"rivi ","pref":1},"i":{"name":"STRASSE"}},
            "organizations":{"other":{"name":"birch design","units":[{"name":"North"},{"name":"Research"}]}},
            "titles":{"t":{"name":"studio  Lead ","organizationId":"other"}},
            "onlineServices":{"s":{"uri":"xmpp:rivi@CHAT.EXAMPLE","service":"XMPP"},"user":{"user":"river ","service":"Matrix"}}});
        let c = json!({"id":"c",
            "addresses":{"a":{"components":[{"kind":"name","value":"42 Maple Road"},
                                            {"kind":"apartment","value":"6"}]}},
            "notes":{"n":{"note":"Call after Lunch"}},
            "nicknames":{"n":{"name":"Pines"}},
            "organizations":{"o":{"name":"Birch Design","units":[{"name":"South"}]}},
            "titles":{"t":{"name":"Studio Lead","organizationId":"o"}},
            "onlineServices":{"s":{"uri":"xmpp:other@chat.example"}}});
        let merged = plan(&[a, b, c]).unwrap().result;
        for field in ["addresses","notes","organizations","titles"] {
            assert_eq!(merged[field].as_object().unwrap().len(), 2, "{field}: {}", merged[field]);
        }
        assert_eq!(merged["addresses"]["a"]["timeZone"], "America/New_York");
        assert_eq!(merged["addresses"]["a"]["components"][0]["example"], "retained");
        assert_eq!(merged["notes"]["n"]["author"], "River");
        assert_eq!(merged["nicknames"].as_object().unwrap().len(), 3);
        assert_eq!(merged["nicknames"]["n"]["pref"], 1);
        assert_eq!(merged["organizations"]["o"]["units"], json!([{"name":"North"},{"name":"Research","sortAs":"1"}]));
        assert_eq!(merged["organizations"]["o"]["label"], "Client");
        assert_eq!(merged["titles"]["t"]["organizationId"], "o");
        assert_eq!(merged["titles"]["tm1"]["organizationId"], "om1");
        assert_eq!(merged["onlineServices"].as_object().unwrap().len(), 3);
        assert_eq!(merged["onlineServices"]["s"]["service"], "XMPP");
        assert_eq!(merged["onlineServices"]["user"]["service"], "Matrix");
    }

    #[test]
    fn pr68_r4_1_merge_preserves_distinct_full_numbers_and_extensions() {
        let card = |id, numbers: &[&str]| {
            let phones: Map<_, _> = numbers.iter().enumerate()
                .map(|(i, number)| (format!("p{i}"), json!({"number":number}))).collect();
            json!({"id":id,"name":{"full":"Ray Moore"},"phones":phones})
        };
        let a = card("a", &["+1 212 555 0101", "+1 646 555 0199 ext. 7", "030 550000"]);
        let b = card("b", &["+1 812 555 0101", "tel:+1-212-555-0101", "tel:+1-646-555-0199;ext=7",
            "+1 646 555 0199 x8", "+1 646 555 0199", "+49 30 550000"]);
        assert_eq!(phone_key("+1 212 555 0101"), phone_key("+1 812 555 0101"));
        let (updates, removed) = crate::contacts_x::merge_plan(&[a, b], &[], None).unwrap().unwrap();
        let numbers: Vec<_> = updates["a"]["phones"].as_object().unwrap().values()
            .map(|phone| phone["number"].as_str().unwrap()).collect();
        assert_eq!(numbers, ["+1 212 555 0101", "+1 646 555 0199 ext. 7", "030 550000",
            "+1 812 555 0101", "+1 646 555 0199 x8", "+1 646 555 0199", "+49 30 550000"]);
        assert_eq!(removed, [json!("b")]);
    }

    #[test]
    fn pr68_1_fuzzy_discovery_never_approves_a_generation_conflict() {
        let card = |id: &str, suffix: &str| json!({
            "id":id, "name":{"full":"Jordan Reed","components":[
                {"kind":"given","value":"Jordan"},{"kind":"surname","value":"Reed"},{"kind":"generation","value":suffix}]},
            "emails":{"e":{"address":format!("{id}@demo.example")}}
        });
        let cards = [card("senior", "Sr."), card("junior", "Jr.")];
        assert_eq!(find_groups(&cards), vec![vec![0, 1]]);
        assert!(conflicting_names(&cards));
        assert!(crate::contacts_x::merge_plan(&cards, &[], None).is_err());
        let (update, deleted) = crate::contacts_x::merge_plan(&cards, &[], Some("junior")).unwrap().unwrap();
        assert_eq!(update["senior"]["name"]["components"][2]["value"], "Jr.");
        assert_eq!(deleted, vec![json!("junior")]);
    }

    #[test]
    fn finds_groups_by_name_email_phone() {
        let cards = vec![
            json!({"id": "1", "name": {"full": "Anna Müller"}}),
            json!({"id": "2", "name": {"components": [{"kind": "surname", "value": "Muller"}, {"kind": "given", "value": "anna"}]}}),
            json!({"id": "3", "name": {"full": "Bob"}, "emails": {"e": {"address": "bob@x.org"}}}),
            json!({"id": "4", "name": {"full": "Robert"}, "emails": {"e": {"address": "BOB@x.org"}}, "phones": {"p": {"number": "+49 30 5550000"}}}),
            json!({"id": "5", "name": {"full": "R."}, "phones": {"p": {"number": "030 5550000"}}}),
            json!({"id": "6", "name": {"full": "Alone"}}),
            json!({"id": "7", "kind": "group", "name": {"full": "Alone"}}),
        ];
        let g = find_groups(&cards);
        assert_eq!(g, vec![vec![0, 1], vec![2, 3, 4]]);
        assert_eq!(phone_key("12"), "");
    }

    #[test]
    fn merge_keeps_newest_and_adds_missing() {
        let a = json!({"id": "a", "uid": "ua", "updated": "2024-01-01T00:00:00Z", "name": {"full": "Ann"},
            "emails": {"e1": {"address": "ann@x.org", "pref": 1}}, "keywords": {"VIP": true}});
        let b = json!({"id": "b", "uid": "urn:uuid:ub", "updated": "2025-01-01T00:00:00Z", "name": {"full": "Ann B"},
            "emails": {"e1": {"address": "ANN@x.org"}}, "phones": {"p1": {"number": "555 1234"}},
            "media": {"m": {"kind": "photo", "uri": "data:image/png;base64,AA"}}});
        let p = plan(&[a.clone(), b.clone()]).unwrap();
        assert_eq!(p.keep["id"], "b");
        assert_eq!(p.others[0]["id"], "a");
        // Email is already there (case-insensitive). Its preference is inherited.
        assert_eq!(p.patch["emails"], json!({"e1":{"address":"ANN@x.org","pref":1}}));
        assert_eq!(p.patch["keywords"]["VIP"], true);
        assert!(!p.patch.contains_key("name"));
        assert!(!p.patch.contains_key("phones"));
        // the other way round the phone and photo move over, key clash renamed
        let c = json!({"id": "c", "updated": "2026-01-01T00:00:00Z", "name": {"full": "Ann C"}, "phones": {"p1": {"number": "999 0000"}}});
        let p2 = plan(&[b.clone(), c.clone()]).unwrap();
        assert_eq!(p2.keep["id"], "c");
        assert_eq!(p2.patch["phones"]["p1m1"]["number"], "555 1234");
        assert!(p2.patch["media"].is_object());
        assert_eq!(p2.patch["emails"]["e1"]["address"], "ANN@x.org");

        let groups = vec![json!({"id": "g1", "kind": "group", "members": {"ub": true, "other": true}}), json!({"id": "g2", "kind": "group", "members": {"x": true}})];
        let moves = group_moves(&groups, &c, &[b]);
        assert_eq!(moves.len(), 1);
        assert_eq!(moves[0].0, "g1");
        assert!(moves[0].1.get("ub").is_none());
        assert_eq!(moves[0].1["c"], true);
        assert_eq!(moves[0].1["other"], true);
    }
}
