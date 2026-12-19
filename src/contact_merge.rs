//! Duplicate contacts: finding them and merging several cards into one (Bulwark
//! lib/contacts/merge.ts). The survivor receives compatible properties and keeps conflicting
//! entries separately. A conflict that cannot fit on one card requires keeping the cards separate.
use serde_json::{json, Map, Value};
use std::collections::HashMap;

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
    folded(value)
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

const MULTI: [&str; 18] = ["emails", "phones", "addresses", "onlineServices", "notes", "nicknames", "organizations", "titles", "anniversaries",
    "personalInfo", "relatedTo", "cryptoKeys", "links", "directories", "preferredLanguages", "calendars", "schedulingAddresses", "media"];
// These properties identify the server record or the selected address book.
const RECORD_PROPERTIES: &[&str] = &["id", "uid", "created", "updated", "version", "addressBookIds"];

/// Compare complete dial strings. Without a region, a national trunk prefix or
/// international access prefix cannot safely be translated to a country code.
pub(crate) fn normalized_phone(number: &str) -> Option<String> {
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
    let value = icu_casemap::CaseMapper::new().fold_string(value);
    display_text(&value)
}

fn display_text(value: &str) -> String {
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
    icu_normalizer::ComposingNormalizerBorrowed::new_nfc().normalize(&value).into_owned()
}

fn text_at<'a>(entry: &'a Value, field: &str) -> Option<&'a str> {
    entry[field].as_str().map(str::trim).filter(|value| !value.is_empty())
}

fn postal_part(part: &Value) -> Option<(&str, String)> {
    let kind = part["kind"].as_str()?;
    let value = text_at(part, "value")?;
    Some((if kind == "extension" { "apartment" } else { kind }, folded(value)))
}

/// Fold only the scheme and host. Keep credentials, ports, paths, queries and
/// fragments verbatim after text normalization so case-sensitive targets stay distinct.
fn uri_identity(value: &str) -> String {
    let value = display_text(value);
    let Some((scheme, rest)) = value.split_once(':') else { return value; };
    let mut bytes = scheme.bytes();
    if !bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
        || !bytes.all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b)) {
        return value;
    }
    let scheme = scheme.to_ascii_lowercase();
    if let Some(rest) = rest.strip_prefix("//") {
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(end);
        let (user, host) = authority.rsplit_once('@').map_or(("", authority), |(user, host)| {
            (&authority[..user.len() + 1], host)
        });
        return format!("{scheme}://{user}{}{tail}", host.to_lowercase());
    }
    if matches!(scheme.as_str(), "xmpp" | "mailto") {
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (jid, tail) = rest.split_at(end);
        if let Some((local, host)) = jid.rsplit_once('@') {
            return format!("{scheme}:{local}@{}{tail}", host.to_lowercase());
        }
        if scheme == "xmpp" { return format!("{scheme}:{}{tail}", jid.to_lowercase()); }
    }
    format!("{scheme}:{rest}")
}

/// Imports can carry a bare handle in both fields. A URI with an actual destination
/// can enrich that representation when the displayed service and handle match.
fn account_uri(entry: &Value) -> Option<String> {
    let uri = text_at(entry, "uri")?;
    (Some(uri) != text_at(entry, "user") || uri.contains(':')).then(|| uri_identity(uri))
}

/// An index for finding candidates. Every shared property is checked separately.
fn entry_value(field: &str, id: &str, entry: &Value) -> String {
    let text = |property| text_at(entry, property).unwrap_or("");
    let value = match field {
        "emails" => json!(display_text(&text("address").to_lowercase())),
        "phones" => {
            let number = text("number");
            normalized_phone(number).map_or_else(|| json!(["raw", display_text(number)]), |dial| json!(["dial", dial]))
        }
        "notes" => json!(display_text(text("note"))),
        "nicknames" | "organizations" | "titles" => json!(folded(text("name"))),
        "pronouns" => json!(display_text(text("pronouns"))),
        "onlineServices" => {
            let display = crate::contacts_x::account_display_value(entry);
            let account = if text_at(entry, "user").is_some() { display_text(display) } else { uri_identity(display) };
            json!(account)
        }
        "links" | "calendars" | "directories" | "cryptoKeys" | "schedulingAddresses" => json!(uri_identity(text("uri"))),
        "personalInfo" => json!(display_text(text("value"))),
        "preferredLanguages" => json!(text("language").to_ascii_lowercase()),
        // A related person's identity is the map key itself.
        "relatedTo" => json!(if id.contains(':') { id.to_owned() } else { display_text(id) }),
        _ => Value::Null,
    };
    value.to_string()
}

fn matches_text(field: &str, property: &str, a: &str, b: &str) -> bool {
    match property {
        "uri" => uri_identity(a) == uri_identity(b),
        "number" if field == "phones" => match (normalized_phone(a), normalized_phone(b)) {
            (Some(a), Some(b)) => a == b,
            _ => display_text(a) == display_text(b),
        },
        "address" if field == "emails" => display_text(&a.to_lowercase()) == display_text(&b.to_lowercase()),
        "name" if matches!(field, "organizations" | "titles" | "nicknames") => folded(a) == folded(b),
        "full" | "value" if field == "name" => normalized_name(a) == normalized_name(b),
        "label" | "service" | "language" | "languageTag" | "countryCode" => folded(a) == folded(b),
        "kind" if field == "addresses" && matches!((a, b), ("apartment", "extension") | ("extension", "apartment")) => true,
        "value" | "full" | "fullAddress" | "street" | "locality" | "region" | "postcode" | "country" |
        "postOfficeBox" | "extendedAddress" if field == "addresses" => folded(a) == folded(b),
        "created" | "updated" => match (chrono::DateTime::parse_from_rfc3339(a), chrono::DateTime::parse_from_rfc3339(b)) {
            (Ok(a), Ok(b)) => a == b,
            _ => a == b,
        },
        "coordinates" => same_coordinates(a, b),
        "timeZone" | "mediaType" | "level" | "kind" | "@type" |
        "id" | "uid" | "blobId" | "organizationId" => a == b,
        _ => display_text(a) == display_text(b),
    }
}

/// Compare decimal notation without rounding distinct values to the same float.
fn decimal_parts(value: &str) -> Option<(bool, String, i64)> {
    let value = value.trim();
    let negative = value.starts_with('-');
    let digits = value.strip_prefix(['-', '+']).unwrap_or(value);
    let (digits, exponent) = match digits.split_once(['e', 'E']) {
        Some((digits, exponent)) => (digits, exponent.parse::<i64>().ok()?),
        None => (digits, 0),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if !whole.bytes().chain(fraction.bytes()).all(|c| c.is_ascii_digit())
        || whole.is_empty() && fraction.is_empty() { return None; }
    let digits = format!("{whole}{fraction}");
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() { return Some((false, String::new(), 0)); }
    let significant = digits.trim_end_matches('0');
    let exponent = exponent.checked_sub(fraction.len() as i64)?
        .checked_add((digits.len() - significant.len()) as i64)?;
    Some((negative, significant.to_owned(), exponent))
}

fn same_decimal(a: &str, b: &str) -> bool {
    a == b || decimal_parts(a).is_some_and(|parts| decimal_parts(b) == Some(parts))
}

fn coordinate_parts(value: &str) -> (&str, Vec<(&str, &str)>) {
    let value = value.get(..4).filter(|part| part.eq_ignore_ascii_case("geo:"))
        .map_or(value, |_| &value[4..]);
    let mut parts = value.split(';');
    let coordinates = parts.next().unwrap_or_default();
    let parameters: Vec<_> = parts.collect();
    if !coordinates.contains(',') && parameters.iter().all(|part| !part.contains('=')) {
        return (value, Vec::new()); // legacy semicolon-delimited coordinates
    }
    let mut parameters: Vec<_> = parameters.into_iter()
        .map(|part| part.split_once('=').unwrap_or((part, ""))).collect();
    parameters.sort_unstable();
    (coordinates, parameters)
}

fn same_coordinates(a: &str, b: &str) -> bool {
    let (a, a_params) = coordinate_parts(a);
    let (b, b_params) = coordinate_parts(b);
    let a: Vec<_> = a.split([',', ';']).collect();
    let b: Vec<_> = b.split([',', ';']).collect();
    matches!(a.len(), 2 | 3) && a.len() == b.len() && a_params.len() == b_params.len()
        && a.iter().zip(b).all(|(a, b)| decimal_parts(a).is_some() && same_decimal(a, b))
        && a_params.iter().zip(b_params).all(|((key, a), (other, b))| *key == other && match *key {
            "u" => same_decimal(a, b),
            "crs" => a.eq_ignore_ascii_case(b),
            _ => *a == b,
        })
}

fn missing(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(value) => value.trim().is_empty(),
        Value::Array(values) => values.is_empty(),
        Value::Object(values) => values.is_empty(),
        _ => false,
    }
}

const LABEL_SEPARATOR: &str = " · ";

fn merge_decoration(property: &str, kept: &Value, incoming: &Value) -> Option<Value> {
    match property {
        "pref" | "rank" => Some(if incoming.as_f64().is_some_and(|rank| kept.as_f64().is_none_or(|prior| rank < prior)) {
            incoming.clone()
        } else { kept.clone() }),
        "label" if kept.is_string() && incoming.is_string() => {
            // JSContact has one display label. Keep all spellings that describe a
            // distinct label in that field, including on a subsequent merge.
            let mut labels = Vec::new();
            for label in [kept, incoming].into_iter().filter_map(Value::as_str).flat_map(|label| label.split(LABEL_SEPARATOR)) {
                if !labels.iter().any(|prior: &&str| folded(prior) == folded(label)) { labels.push(label); }
            }
            Some(json!(labels.join(LABEL_SEPARATOR)))
        }
        "label" | "labels" | "contexts" => {
            Some(match (kept, incoming) {
                (Value::Object(a), Value::Object(b)) => {
                    let mut merged = a.clone();
                    for (key, value) in b {
                        let prior = merged.entry(key.clone()).or_insert(Value::Null);
                        if missing(prior) || *value == true { *prior = value.clone(); }
                    }
                    Value::Object(merged)
                }
                (Value::Array(a), Value::Array(b)) => {
                    let mut merged = a.clone();
                    for value in b {
                        if !merged.iter().any(|prior| prior == value || prior.as_str().zip(value.as_str())
                            .is_some_and(|(a, b)| folded(a) == folded(b))) { merged.push(value.clone()); }
                    }
                    Value::Array(merged)
                }
                _ => kept.clone(),
            })
        }
        _ => None,
    }
}

/// Fill missing members and combine decoration. A conflicting substantive
/// value rejects the pair, leaving both original entries intact.
fn merge_values(field: &str, property: &str, kept: &Value, incoming: &Value) -> Option<Value> {
    if kept == incoming || missing(incoming) { return Some(kept.clone()); }
    if missing(kept) { return Some(incoming.clone()); }
    if let Some(merged) = merge_decoration(property, kept, incoming) { return Some(merged); }
    match (kept, incoming) {
        (Value::String(a), Value::String(b)) => matches_text(field, property, a, b).then(|| kept.clone()),
        (Value::Number(a), Value::Number(b)) => {
            let a = a.to_string();
            let b = b.to_string();
            same_decimal(&a, &b).then(|| kept.clone())
        }
        (Value::Object(a), Value::Object(b)) => {
            let mut merged = a.clone();
            for (key, value) in b {
                if let Some(prior) = a.get(key) {
                    let part = if field == "anniversaries" && key == "place" {
                        merge_address(prior, value)?
                    } else {
                        merge_values(field, key, prior, value)?
                    };
                    merged.insert(key.clone(), part);
                } else {
                    merged.insert(key.clone(), value.clone());
                }
            }
            Some(Value::Object(merged))
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            a.iter().zip(b).map(|(a, b)| merge_values(field, property, a, b))
                .collect::<Option<Vec<_>>>().map(Value::Array)
        }
        _ => None,
    }
}

/// The user's explicit name choice resolves the displayed spelling and name parts.
/// Any separately recorded name properties still have to agree or be filled in.
pub(crate) fn selected_name(card: &Value, cards: &[Value]) -> Option<Value> {
    let mut name = card["name"].clone();
    for other in cards {
        let mut metadata = other["name"].as_object().cloned().unwrap_or_default();
        metadata.retain(|key, _| !matches!(key.as_str(), "full" | "components" | "isOrdered"));
        name = merge_values("name", "name", &name, &Value::Object(metadata))?;
    }
    Some(name)
}

fn address_parts(entry: &Value) -> HashMap<&str, Vec<String>> {
    let mut parts: HashMap<_, Vec<_>> = HashMap::new();
    for (kind, value) in entry["components"].as_array().into_iter().flatten().filter_map(postal_part) {
        parts.entry(kind).or_default().push(value);
    }
    for (flat, kind) in [("street", "name"), ("extendedAddress", "apartment"), ("postOfficeBox", "postOfficeBox"),
        ("locality", "locality"), ("region", "region"), ("postcode", "postcode"), ("country", "country")] {
        if let Some(value) = text_at(entry, flat) {
            let value = folded(value);
            let values = parts.entry(kind).or_default();
            if !values.contains(&value) { values.push(value); }
        }
    }
    parts
}

fn merge_postal_components(kept: &[Value], incoming: &[Value]) -> Option<Vec<Value>> {
    let mut result = kept.to_vec();
    let mut next = 0;
    let mut added = Vec::new();
    for part in incoming {
        let identity = postal_part(part)?;
        let matches = |prior: &Value| postal_part(prior).as_ref() == Some(&identity);
        if let Some(at) = result.iter().skip(next).position(matches).map(|at| next + at) {
            let merged = merge_values("addresses", "components", &result[at], part)?;
            let added_len = added.len();
            result.splice(at..at, added.drain(..));
            result[at + added_len] = merged;
            next = at + added_len + 1;
        } else {
            if result[..next].iter().any(matches) { return None; }
            added.push(part.clone());
        }
    }
    result.splice(next..next, added);
    Some(result)
}

fn merge_address(kept: &Value, incoming: &Value) -> Option<Value> {
    use crate::contacts_x::address_display;
    use crate::vcard::formatted_address;
    if missing(kept) || missing(incoming) { return merge_values("addresses", "", kept, incoming); }
    let a = address_parts(kept);
    let b = address_parts(incoming);
    // Compare roles independently, including when a legacy flat field is
    // paired with a component. The formatted representation is independent.
    if a.iter().any(|(kind, value)| b.get(kind).is_some_and(|other| other != value)) {
        return None;
    }
    let a_full = formatted_address(kept);
    let b_full = formatted_address(incoming);
    if let (Some(a), Some(b)) = (a_full, b_full) {
        if folded(a) != folded(b) { return None; }
    } else if a_full.is_some() != b_full.is_some() {
        let a = folded(&address_display(kept));
        let b = folded(&address_display(incoming));
        if !a.is_empty() && !b.is_empty() && a != b { return None; }
    }
    if let Some(merged) = merge_values("addresses", "", kept, incoming) { return Some(merged); }
    // Fill missing postal routing information on the same street destination.
    // A house, suite or PO box is part of the destination itself.
    if !a.get("name").is_some_and(|street| b.get("name") == Some(street)) { return None; }
    if a.keys().chain(b.keys()).any(|kind| !matches!(*kind, "locality" | "region" | "postcode" | "country")
        && a.get(kind) != b.get(kind)) { return None; }
    let components = merge_postal_components(kept["components"].as_array()?, incoming["components"].as_array()?)?;
    let mut kept = kept.clone();
    let mut incoming = incoming.clone();
    kept["components"] = Value::Array(components);
    incoming.as_object_mut()?.remove("components");
    merge_values("addresses", "", &kept, &incoming)
}

fn merge_entry(field: &str, kept: &Value, incoming: &Value) -> Option<Value> {
    match field {
        "addresses" => merge_address(kept, incoming),
        "onlineServices" => {
            // For imports without a service field the label may be the only
            // provider identifier. With a service present it can decorate it.
            if let (None, None, Some(a), Some(b)) = (text_at(kept, "service"), text_at(incoming, "service"),
                text_at(kept, "label"), text_at(incoming, "label")) {
                if folded(a) != folded(b) { return None; }
            }
            for (named, other) in [(kept, incoming), (incoming, kept)] {
                if let (Some(service), None, Some(label)) =
                    (text_at(named, "service"), text_at(other, "service"), text_at(other, "label")) {
                    if !label.split(LABEL_SEPARATOR).any(|label| folded(service) == folded(label)) { return None; }
                }
            }
            // A bare handle written in the URI slot stands in for a missing URI.
            let strip_placeholder = |entry: &Value| {
                let mut entry = entry.clone();
                if account_uri(&entry).is_none() {
                    if let Some(entry) = entry.as_object_mut() { entry.remove("uri"); }
                }
                entry
            };
            if let (true, false) | (false, true) = (account_uri(kept).is_some(), account_uri(incoming).is_some()) {
                return merge_values(field, "", &strip_placeholder(kept), &strip_placeholder(incoming));
            }
            merge_values(field, "", kept, incoming)
        }
        "media" => {
            let same_blob = text_at(kept, "blobId").is_some_and(|id| text_at(incoming, "blobId") == Some(id));
            let same_uri = text_at(kept, "uri").zip(text_at(incoming, "uri")).is_some_and(|(a, b)| uri_identity(a) == uri_identity(b));
            if same_blob || same_uri || kept == incoming { merge_values(field, "", kept, incoming) } else { None }
        }
        _ => merge_values(field, "", kept, incoming),
    }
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
    /// A conflict that cannot be represented by separate entries on one card.
    pub conflict: Option<String>,
    /// Only the properties that change, each in full.
    pub patch: Map<String, Value>,
    #[allow(dead_code)]
    pub result: Value,
}

/// How the cards become one; the first stays when none says when it changed.
#[cfg(test)]
pub fn plan(cards: &[Value]) -> Option<MergePlan> { plan_keeping(cards, None) }

type EntryIds = HashMap<(&'static str, String), String>;
type LocalizedProperties = Map<String, Value>;

fn escape_id(id: &str) -> String { id.replace('~', "~0").replace('/', "~1") }

fn entry_path(field: &str, id: &str) -> String { format!("{field}/{}", escape_id(id)) }

fn path_tail<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    path.strip_prefix(prefix).filter(|tail| tail.is_empty() || tail.starts_with('/'))
}

fn remap_org(value: &mut Value, ids: &EntryIds) {
    if let Some(id) = value.as_str() {
        if let Some(mapped) = ids.get(&("organizations", id.to_owned())) {
            *value = json!(mapped);
        }
    }
}

fn remap_title(title: &mut Value, ids: &EntryIds) {
    if let Some(value) = title.get_mut("organizationId") { remap_org(value, ids); }
}

struct Translation {
    language: String,
    path: String,
    value: Value,
}

fn translations(card: &Value) -> Vec<Translation> {
    let mut patches = Vec::new();
    for (language, paths) in card["localizations"].as_object().into_iter().flatten() {
        for (path, value) in paths.as_object().into_iter().flatten() {
            let field = path.as_str();
            let source = if field == "speakToAs/pronouns" { &card["speakToAs"]["pronouns"] } else { &card[field] };
            if (MULTI.contains(&field) || field == "speakToAs/pronouns") && (value.is_object() || value.is_null()) {
                // A localized map replacement applies to its source entries. Express it
                // per entry so it cannot replace a different card's entries after a merge.
                let replacement = value.as_object();
                for id in source.as_object().into_iter().flatten().map(|(id, _)| id) {
                    patches.push(Translation { language: language.clone(), path: entry_path(field, id),
                        value: replacement.and_then(|map| map.get(id)).cloned().unwrap_or(Value::Null) });
                }
                for (id, localized) in replacement.into_iter().flatten() {
                    if source.get(id).is_none() {
                        patches.push(Translation { language: language.clone(), path: entry_path(field, id), value: localized.clone() });
                    }
                }
            } else {
                patches.push(Translation { language: language.clone(), path: path.clone(), value: value.clone() });
            }
        }
    }
    patches
}

fn add_translation(target: &mut LocalizedProperties, patch: &Translation, path: &str, ids: &EntryIds) -> Option<()> {
    let mut value = patch.value.clone();
    if path.starts_with("titles/") {
        if path.ends_with("/organizationId") { remap_org(&mut value, ids); }
        else if path.split('/').count() == 2 { remap_title(&mut value, ids); }
    }
    let language = target.keys().find(|key| key.eq_ignore_ascii_case(&patch.language)).cloned()
        .unwrap_or_else(|| patch.language.clone());
    let values = target.entry(language).or_insert_with(|| json!({})).as_object_mut()?;
    if let Some(prior) = values.get(path) {
        if prior.is_null() != value.is_null() { return None; }
        value = merge_values(path.split('/').next().unwrap_or(""), path.rsplit('/').next().unwrap_or(""), prior, &value)?;
    } else if values.keys().any(|old| path_tail(path, old).is_some() || path_tail(old, path).is_some()) {
        return None;
    }
    values.insert(path.to_owned(), value);
    Some(())
}

struct MergeEntries {
    buckets: HashMap<(&'static str, String), Vec<String>>,
    localized: LocalizedProperties,
    conflict: Option<String>,
}

impl MergeEntries {
    fn localized_entry(&self, patches: &[(&Translation, &str)], prefix: &str, ids: &EntryIds) -> Option<Option<LocalizedProperties>> {
        if patches.is_empty() { return Some(None); }
        let mut localized = self.localized.clone();
        for (patch, tail) in patches {
            add_translation(&mut localized, patch, &format!("{prefix}{tail}"), ids)?;
        }
        Some(Some(localized))
    }

    fn merge_map(&mut self, field: &'static str, into: &mut Value, from: &Value, ids: &mut EntryIds, patches: &[Translation]) {
        let Some(from) = from.as_object().filter(|entries| !entries.is_empty()) else { return; };
        if missing(into) { *into = json!({}); }
        let Some(into) = into.as_object_mut() else {
            self.conflict.get_or_insert_with(|| field.into());
            return;
        };
        for (old, value) in from {
            if value.is_null() { continue; }
            let mut value = value.clone();
            if field == "titles" { remap_title(&mut value, ids); }
            let key = (field, entry_value(field.rsplit('/').next().unwrap(), old, &value));
            let original_path = entry_path(field, old);
            let scoped: Vec<_> = patches.iter().filter_map(|patch| path_tail(&patch.path, &original_path).map(|tail| (patch, tail))).collect();
            let candidate = self.buckets.get(&key).into_iter().flatten().find_map(|id| {
                let merged = merge_entry(field, &into[id], &value)?;
                let localized = self.localized_entry(&scoped, &entry_path(field, id), ids)?;
                Some((id.clone(), merged, localized))
            });
            let (id, value, localized) = if let Some(candidate) = candidate {
                candidate
            } else {
                // A RELATED key is the person itself, not a local entry ID.
                if field == "relatedTo" && into.contains_key(old) {
                    self.conflict.get_or_insert_with(|| field.into());
                    continue;
                }
                let id = free_key(into, old);
                let Some(localized) = self.localized_entry(&scoped, &entry_path(field, &id), ids) else {
                    self.conflict.get_or_insert_with(|| "localizations".into());
                    continue;
                };
                self.buckets.entry(key).or_default().push(id.clone());
                (id, value, localized)
            };
            if let Some(localized) = localized { self.localized = localized; }
            ids.insert((field, old.clone()), id.clone());
            into.insert(id, value);
        }
    }
}

pub fn plan_keeping(cards: &[Value], survivor: Option<&str>) -> Option<MergePlan> {
    let survivor = survivor.or_else(|| survivor_index(cards).and_then(|i| cards[i]["id"].as_str()));
    let mut order: Vec<(usize, &Value)> = cards.iter().enumerate().collect();
    order.sort_by_key(|(index, card)| (card["id"].as_str() != survivor, std::cmp::Reverse(updated_at(card)), *index));
    let keep = order.first()?.1.clone();
    let others: Vec<Value> = order[1..].iter().map(|x| x.1.clone()).collect();
    let mut result = keep.clone();
    let ask_for_name = conflicting_names(cards);
    for field in MULTI {
        if let Some(entries) = result.get_mut(field).and_then(Value::as_object_mut) {
            entries.clear();
        }
    }
    if let Some(entries) = result.pointer_mut("/speakToAs/pronouns").and_then(Value::as_object_mut) {
        entries.clear();
    }
    let mut merger = MergeEntries { buckets: HashMap::new(), localized: Map::new(), conflict: None };
    for other in std::iter::once(&keep).chain(&others) {
        let mut ids = EntryIds::new();
        let patches = translations(other);
        for key in MULTI {
            if other[key].as_object().is_some_and(|map| !map.is_empty()) {
                merger.merge_map(key, &mut result[key], &other[key], &mut ids, &patches);
            }
        }
        if other["speakToAs"]["pronouns"].as_object().is_some_and(|map| !map.is_empty()) {
            if missing(&result["speakToAs"]) { result["speakToAs"] = json!({}); }
            if result["speakToAs"].is_object() {
                merger.merge_map("speakToAs/pronouns", &mut result["speakToAs"]["pronouns"], &other["speakToAs"]["pronouns"], &mut ids, &patches);
            } else {
                merger.conflict.get_or_insert_with(|| "speakToAs".into());
            }
        }
        let mapped_paths: Vec<_> = ids.keys().map(|(field, id)| entry_path(field, id)).collect();
        for patch in &patches {
            if mapped_paths.iter().any(|prefix| path_tail(&patch.path, prefix).is_some()) { continue; }
            if add_translation(&mut merger.localized, patch, &patch.path, &ids).is_none() {
                merger.conflict.get_or_insert_with(|| "localizations".into());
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
        for (key, value) in other.as_object().into_iter().flatten() {
            let field = key.as_str();
            if key.starts_with('_') || RECORD_PROPERTIES.contains(&field) || MULTI.contains(&field)
                || matches!(field, "keywords" | "localizations") { continue; }
            let mut value = value.clone();
            if field == "speakToAs" {
                if let Some(salutation) = value.as_object_mut() { salutation.remove("pronouns"); }
            }
            if value.is_null() { continue; }
            if let Some(merged) = merge_values(field, field, &result[key], &value) {
                result[key] = merged;
            } else if field != "name" || !ask_for_name {
                // A name conflict is handled by the existing explicit name choice.
                merger.conflict.get_or_insert_with(|| field.to_owned());
            }
        }
    }
    if !merger.localized.is_empty() { result["localizations"] = Value::Object(merger.localized); }
    if let Some(keywords) = result.get_mut("keywords").and_then(Value::as_object_mut) {
        crate::contacts::deduplicate_category_keys(keywords);
    }
    let mut patch = Map::new();
    for (key, value) in result.as_object().into_iter().flatten() {
        if keep.get(key) != Some(value) { patch.insert(key.clone(), value.clone()); }
    }
    Some(MergePlan { keep, others, patch, result, conflict: merger.conflict })
}

fn reference_key(value: &str) -> &str {
    value.strip_prefix("urn:uuid:").unwrap_or(value)
}

struct ReferenceKeys<'a> {
    obsolete: std::collections::HashSet<&'a str>,
    kept: std::collections::HashSet<&'a str>,
    target: Option<&'a str>,
}

impl<'a> ReferenceKeys<'a> {
    fn new(field: &str, keep: &'a Value, others: &'a [Value]) -> Self {
        let keys = |card: &'a Value| {
            [text_at(card, "uid"), (field == "members").then(|| text_at(card, "id")).flatten()]
                .into_iter().flatten()
        };
        let kept: std::collections::HashSet<_> = keys(keep).map(reference_key).collect();
        let obsolete = others.iter().flat_map(keys).map(reference_key).filter(|key| !kept.contains(key)).collect();
        let target = keys(keep).next();
        Self { obsolete, kept, target }
    }

    fn replace_map(&self, field: &str, map: &mut Map<String, Value>) -> Option<()> {
        let old_keys: Vec<_> = map.keys().filter(|key| self.obsolete.contains(reference_key(key))).cloned().collect();
        if old_keys.is_empty() { return Some(()); }
        let target = self.target?;
        let target = map.keys().find(|key| self.kept.contains(reference_key(key))).map_or(target, String::as_str).to_owned();
        for old in old_keys {
            let value = map.remove(&old)?;
            let prior = map.entry(target.clone()).or_insert(Value::Null);
            *prior = if field == "members" && (*prior == true || value == true) { json!(true) }
                else { merge_values(field, "", prior, &value)? };
        }
        Some(())
    }
}

/// Build the reference changes before any card can be deleted. A collision in
/// a relation or its localization must be resolved without dropping either value.
pub fn reference_patch(card: &Value, keep: &Value, others: &[Value]) -> Result<Map<String, Value>, String> {
    let mut patch = Map::new();
    let mut localized = card["localizations"].clone();
    for field in ["relatedTo", "members"] {
        let keys = ReferenceKeys::new(field, keep, others);
        let blocked = || format!("Could not preserve {field} references on {}.", crate::contacts::display_name(card));
        let mut base = card[field].clone();
        if let Some(map) = base.as_object_mut() { keys.replace_map(field, map).ok_or_else(blocked)?; }
        if base != card[field] { patch.insert(field.to_owned(), base.clone()); }

        for paths in localized.as_object_mut().into_iter().flat_map(|langs| langs.values_mut()).filter_map(Value::as_object_mut) {
            if let Some(map) = paths.get_mut(field).and_then(Value::as_object_mut) {
                keys.replace_map(field, map).ok_or_else(blocked)?;
            }
            let prefix = format!("{field}/");
            let moves: Vec<_> = paths.keys().filter_map(|path| {
                let tail = path.strip_prefix(&prefix)?;
                let (key, child) = tail.split_once('/').unwrap_or((tail, ""));
                let decoded = key.replace("~1", "/").replace("~0", "~");
                keys.obsolete.contains(reference_key(&decoded)).then_some((path.clone(), child.to_owned()))
            }).collect();
            if moves.is_empty() { continue; }
            let target = base.as_object().and_then(|map| map.keys().find(|key| keys.kept.contains(reference_key(key))))
                .map(String::as_str).or(keys.target).ok_or_else(blocked)?;
            for (old, child) in moves {
                let mut new = entry_path(field, target);
                if !child.is_empty() { new.push('/'); new.push_str(&child); }
                let value = paths.remove(&old).expect("existing localization path");
                let prior = paths.entry(new).or_insert(Value::Null);
                *prior = merge_values(field, child.rsplit('/').next().unwrap_or(""), prior, &value).ok_or_else(blocked)?;
            }
        }
    }
    if localized != card["localizations"] { patch.insert("localizations".into(), localized); }
    Ok(patch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr68_r8_1_reference_rewrite_updates_member_aliases_and_localized_paths() {
        let kept = json!({"id":"keep","uid":"https://example.org/keep"});
        let removed = json!({"id":"old","uid":"https://example.org/old"});
        let third = json!({"id":"third","members":{"old":true,"https://example.org/keep":true},
            "relatedTo":{"https://example.org/old":{"relation":{"colleague":true}}},
            "localizations":{"fr":{"relatedTo/https:~1~1example.org~1old/relation":{"friend":true},
                "name/full":"Camille"}}});
        let patch = reference_patch(&third, &kept, &[removed]).unwrap();
        assert_eq!(patch["members"], json!({"https://example.org/keep":true}));
        assert_eq!(patch["relatedTo"], json!({"https://example.org/keep":{"relation":{"colleague":true}}}));
        assert_eq!(patch["localizations"], json!({"fr":{
            "relatedTo/https:~1~1example.org~1keep/relation":{"friend":true},"name/full":"Camille"}}));
    }

    #[test]
    fn pr68_r8_3_case_folded_names_match_in_review_and_merge() {
        let card = |id, full, given, surname, phone| json!({"id":id,"name":{"full":full,
            "components":[{"kind":"given","value":given},{"kind":"surname","value":surname}]},
            "phones":{"p":{"number":phone}}});
        let cards = [card("a","Robin Shaw","Robin","Shaw","+1 604 555 0186"),
            card("b","ROBIN SHAW","ROBIN","SHAW","+1 604 555 0199")];
        assert!(!conflicting_names(&cards));
        for keep in ["a", "b"] {
            let result = plan_keeping(&cards, Some(keep)).unwrap();
            assert_eq!(result.conflict, None);
            assert_eq!(result.result["name"], result.keep["name"]);
            assert_eq!(entries(&result.result, "phones").len(), 2);
        }
    }

    #[test]
    fn pr68_r8_4_empty_postal_members_and_missing_postcode_are_filled() {
        let component = |kind, value| json!({"kind":kind,"value":value});
        in_both_orders(
            json!({"id":"a","addresses":{
                "formatted":{"full":"42 Maple Road","components":[],"timeZone":""},
                "home":{"components":[component("name","21 Oak Street"),component("locality","Victoria"),component("country","Canada")],"extra":{}}}}),
            json!({"id":"b","addresses":{
                "structured":{"components":[component("name","42 Maple Road")],"timeZone":"America/Vancouver"},
                "home":{"components":[component("name","21 Oak Street"),component("locality","Victoria"),component("postcode","V8V 1A1"),component("country","Canada")],"extra":{"source":"address book"}}}}),
            |result| {
                let addresses = entries(result, "addresses");
                assert_eq!(addresses.len(), 2, "{addresses:?}");
                let maple = addresses.iter().find(|entry| entry["full"] == "42 Maple Road").unwrap();
                assert_eq!(maple["components"], json!([component("name","42 Maple Road")]));
                assert_eq!(maple["timeZone"], "America/Vancouver");
                let oak = addresses.iter().find(|entry| entry["extra"]["source"] == "address book").unwrap();
                assert!(oak["components"].as_array().unwrap().contains(&component("postcode","V8V 1A1")));
            });
        in_both_orders(
            json!({"id":"a","addresses":[],"speakToAs":"","name":{"components":[],"phoneticSystem":"ipa"}}),
            json!({"id":"b","addresses":{"a":{"street":"42 Maple Road"}},
                "speakToAs":{"pronouns":{"p":{"pronouns":"she/her"}}},"name":{"full":"Casey Monroe"}}),
            |result| {
                assert_eq!(result["addresses"]["a"]["street"], "42 Maple Road");
                assert_eq!(result["speakToAs"]["pronouns"]["p"]["pronouns"], "she/her");
                assert_eq!(result["name"]["full"], "Casey Monroe");
                assert_eq!(result["name"]["phoneticSystem"], "ipa");
            });
    }

    #[test]
    fn pr68_r8_5_best_rank_and_decorations_merge_for_the_same_destination() {
        in_both_orders(
            json!({"id":"a","emails":{"e":{"address":"robin@example.org","pref":1,"contexts":{"work":true,"private":false},"label":"Desk"}},
                "phones":{"p":{"number":"+1 (604) 555-0186","pref":1,"rank":2,"labels":["Desk"]}}}),
            json!({"id":"b","emails":{"e":{"address":"ROBIN@example.org","pref":2,"contexts":{"private":true},"label":"Direct"}},
                "phones":{"p":{"number":"tel:+1-604-555-0186","pref":2,"rank":1,"labels":["desk","Direct"]}}}),
            |result| {
                let emails = entries(result, "emails");
                let phones = entries(result, "phones");
                assert_eq!(emails.len(), 1, "{emails:?}");
                assert_eq!(phones.len(), 1, "{phones:?}");
                assert_eq!(emails[0]["pref"], 1);
                assert_eq!(emails[0]["contexts"], json!({"work":true,"private":true}));
                assert_eq!(emails[0]["label"].as_str().unwrap().split(" · ").collect::<std::collections::BTreeSet<_>>(),
                    ["Desk", "Direct"].into_iter().collect());
                assert_eq!(phones[0]["pref"], 1);
                assert_eq!(phones[0]["rank"], 1);
                assert_eq!(phones[0]["labels"].as_array().unwrap().len(), 2);
            });
    }

    #[test]
    fn pr68_r8_6_numeric_coordinates_merge_without_losing_altitude_or_parameters() {
        let address = |coordinates, accuracy| json!({"street":"500 Office Road","coordinates":coordinates,"accuracy":accuracy});
        in_both_orders(
            json!({"id":"a","addresses":{"work":address("geo:48.4284,-123.3656,8;u=5",json!(4))}}),
            json!({"id":"b","addresses":{
                "equivalent":address("geo:48.428400,-123.365600,8.00;u=5.0",json!(4.0)),
                "other-altitude":address("geo:48.4284,-123.3656,9;u=5",json!(4)),
                "other-uncertainty":address("geo:48.4284,-123.3656,8;u=6",json!(4))}}),
            |result| {
                let addresses = entries(result, "addresses");
                assert_eq!(addresses.len(), 3, "{addresses:?}");
                assert!(addresses.iter().any(|entry| entry["coordinates"] == "geo:48.4284,-123.3656,9;u=5"));
                assert!(addresses.iter().any(|entry| entry["coordinates"] == "geo:48.4284,-123.3656,8;u=6"));
            });
    }

    fn in_both_orders(a: Value, b: Value, check: impl Fn(&Value)) {
        let cards = [a, b];
        for survivor in ["a", "b"] {
            check(&plan_keeping(&cards, Some(survivor)).unwrap().result);
        }
    }

    #[test]
    fn pr68_r7_1_postal_components_keep_street_and_locality_boundaries() {
        let address = |street, city| json!({"components":[{"kind":"name","value":street},{"kind":"locality","value":city}]});
        in_both_orders(
            json!({"id":"a","addresses":{"a":address("100 Main Street","West Vancouver")}}),
            json!({"id":"b","addresses":{"a":address("100 Main Street West","Vancouver"),
                "b":address("100  MAIN STREET","WEST Vancouver")}}),
            |result| {
                let rows = entries(result, "addresses");
                assert_eq!(rows.len(), 2, "{rows:?}");
                for (street, city) in [("100 main street","west vancouver"),("100 main street west","vancouver")] {
                    assert!(rows.iter().any(|row| folded(row["components"][0]["value"].as_str().unwrap()) == street
                        && folded(row["components"][1]["value"].as_str().unwrap()) == city));
                }
            });
    }

    #[test]
    fn pr68_r7_2_address_conflicts_keep_both_pins_suites_and_time_zones() {
        let address = |pin, full, zone| json!({"street":"800 Industrial Road","locality":"Delta",
            "coordinates":pin,"full":full,"timeZone":zone});
        in_both_orders(
            json!({"id":"a","addresses":{"dock":address("49.2840,-123.1130","Suite 405, 800 Industrial Road",Some("America/Vancouver"))}}),
            json!({"id":"b","addresses":{
                "pin":address("49.2860,-123.1100","Suite 405, 800 Industrial Road",Some("America/Vancouver")),
                "suite":address("49.2840,-123.1130","Suite 210, 800 Industrial Road",Some("America/Vancouver")),
                "zone":address("49.2840,-123.1130","Suite 405, 800 Industrial Road",Some("America/Toronto")),
                "copy":address("49.2840,-123.1130","Suite 405, 800 Industrial Road",None)}}),
            |result| {
                let rows = entries(result, "addresses");
                assert_eq!(rows.len(),4,"{rows:?}");
                assert!(rows.iter().any(|a| a["coordinates"] == "49.2860,-123.1100"));
                assert!(rows.iter().any(|a| a["full"] == "Suite 210, 800 Industrial Road"));
                assert!(rows.iter().any(|a| a["timeZone"] == "America/Toronto"));
            });
    }

    #[test]
    fn pr68_r7_3_online_service_enriches_only_when_its_existing_label_agrees() {
        in_both_orders(
            json!({"id":"a","onlineServices":{"s":{"service":"XMPP","uri":"xmpp:ren@chat.example"}}}),
            json!({"id":"b","onlineServices":{
                "match":{"label":"xmpp","uri":"xmpp:ren@CHAT.example"},
                "other":{"service":"Other","uri":"xmpp:ren@chat.example"},
                "label":{"label":"Other","uri":"xmpp:ren@chat.example","pref":2},
                "distinct":{"label":"XMPP","uri":"xmpp:Ren@chat.example"}}}),
            |result| {
                let rows = entries(result, "onlineServices");
                assert_eq!(rows.len(), 3, "{rows:?}");
                assert!(rows.iter().any(|s| s["service"] == "XMPP" && s["label"] == "xmpp"));
                assert!(rows.iter().any(|s| s["service"] == "Other" && s["pref"] == 2));
            });
    }

    #[test]
    fn pr68_r7_4_canonical_labels_and_related_names_merge_while_ids_stay_distinct() {
        in_both_orders(
            json!({"id":"a","relatedTo":{"Renée Forest":{"relation":{"friend":true}},
                "urn:uuid:00000000-0000-0000-0000-000000000001":{"relation":{"friend":true}}},
                "emails":{"e":{"address":"ren@example.org","label":"Réception"}}}),
            json!({"id":"b","relatedTo":{"Rene\u{301}e Forest":{"relation":{"colleague":true}},
                "urn:uuid:00000000-0000-0000-0000-000000000002":{"relation":{"friend":true}}},
                "emails":{"e":{"address":"ren@example.org","label":"Re\u{301}ception"},
                    "other":{"address":"ren@example.org","label":"Loading dock"}}}),
            |result| {
                let related = result["relatedTo"].as_object().unwrap();
                assert_eq!(related.len(), 3, "{related:?}");
                assert!(related.values().any(|r| r["relation"] == json!({"friend":true,"colleague":true})));
                let emails = entries(result,"emails");
                assert_eq!(emails.len(), 1);
                let labels: Vec<_> = emails[0]["label"].as_str().unwrap().split(LABEL_SEPARATOR).map(display_text).collect();
                assert_eq!(labels.len(), 2);
                assert!(labels.contains(&"Réception".into()) && labels.contains(&"Loading dock".into()));
            });
    }

    #[test]
    fn pr68_r7_5_structured_birthplaces_merge_once_in_every_survivor_order() {
        let card = |id, city| json!({"id":id,"anniversaries":{"a":{"kind":"birth",
            "date":{"year":1990,"month":6,"day":2},"place":{"components":[{"kind":"locality","value":city}]}}}});
        let input = [card("a","Paris"), card("b","PARIS"), card("c","Paris"), card("d","Lyon")];
        for id in ["a","b","c","d"] {
            let result = plan_keeping(&input, Some(id)).unwrap().result;
            let mut places: Vec<_> = entries(&result,"anniversaries").iter()
                .map(|a| folded(&crate::contacts_x::anniversary_place(a))).collect();
            places.sort();
            assert_eq!(places, ["lyon","paris"]);
        }
    }

    #[test]
    fn pr68_r7_6_conflicting_note_provenance_keeps_whole_authors_and_creation_dates() {
        in_both_orders(
            json!({"id":"a","notes":{"riley":{"note":"Call after 5","author":{"name":"Riley Chen"},"created":"2026-04-01T12:00:00Z"}}}),
            json!({"id":"b","notes":{
                "morgan":{"note":"Call after 5","author":{"name":"Morgan Bell","uri":"mailto:morgan@example.org"}},
                "riley":{"note":"Call  after 5","author":{"name":"Riley Chen","uri":"mailto:riley@example.org"}},
                "another":{"note":"Call after 5","author":{"name":"Riley Chen"},"created":"2026-04-02T12:00:00Z"}}}),
            |result| {
                let notes = entries(result,"notes");
                assert_eq!(notes.len(),3,"{notes:?}");
                assert!(notes.iter().any(|n| n["author"] == json!({"name":"Morgan Bell","uri":"mailto:morgan@example.org"})));
                assert!(notes.iter().any(|n| n["created"] == "2026-04-01T12:00:00Z"));
                assert!(notes.iter().any(|n| n["created"] == "2026-04-02T12:00:00Z"));
                assert!(notes.iter().any(|n| n["author"]["uri"] == "mailto:riley@example.org"));
            });
    }

    #[test]
    fn pr68_r7_7_card_objects_fill_members_and_keep_conflicting_pronoun_entries() {
        in_both_orders(
            json!({"id":"a","speakToAs":{"grammaticalGender":"neuter","pronouns":{"p":{"pronouns":"she/her"}}}}),
            json!({"id":"b","speakToAs":{"pronouns":{"p":{"pronouns":"they/them","pref":1},
                "copy":{"pronouns":"she/her","pref":2}}}}),
            |result| {
                assert_eq!(result["speakToAs"]["grammaticalGender"], "neuter");
                let pronouns = result["speakToAs"]["pronouns"].as_object().unwrap();
                assert_eq!(pronouns.len(), 2);
                assert!(pronouns.values().any(|v| v["pronouns"] == "they/them" && v["pref"] == 1));
                assert!(pronouns.values().any(|v| v["pronouns"] == "she/her" && v["pref"] == 2));
            });
        let a = json!({"id":"a","speakToAs":{"grammaticalGender":"neuter"}});
        let b = json!({"id":"b","speakToAs":{"grammaticalGender":"feminine"}});
        for cards in [[a.clone(), b.clone()], [b, a]] {
            assert!(crate::contacts_x::merge_plan(&cards, &[], None).unwrap_err().contains("speakToAs"));
        }
        let a = json!({"id":"a","name":{"full":"Robin Shaw","phoneticSystem":"ipa"}});
        let b = json!({"id":"b","name":{"full":"Robin Shaw","phoneticSystem":"pinyin"}});
        for cards in [[a.clone(), b.clone()], [b, a]] {
            assert!(crate::contacts_x::merge_plan(&cards, &[], None).unwrap_err().contains("name"));
        }
    }

    #[test]
    fn pr68_r7_8_localization_paths_and_references_follow_new_entry_ids() {
        in_both_orders(
            json!({"id":"a","notes":{"n/0~":{"note":"Available mornings"}},
                "organizations":{"o":{"name":"West"}},"titles":{"t":{"organizationId":"o","name":"Lead"}},
                "localizations":{"fr":{"notes/n~10~0/note":"Disponible le matin","titles/t/name":"Chef Ouest"}}}),
            json!({"id":"b","notes":{"n/0~":{"note":"Works weekends"}},
                "organizations":{"o":{"name":"East"}},"titles":{"t":{"organizationId":"o","name":"Lead"}},
                "localizations":{"FR":{"notes/n~10~0/note":"Travaille le week-end",
                    "titles/t":{"name":"Chef Est","organizationId":"o"}}}}),
            |result| {
                let translations = result["localizations"].as_object().unwrap();
                assert_eq!(translations.len(),1);
                let patches = translations.values().next().unwrap();
                for (id, note) in result["notes"].as_object().unwrap() {
                    let path = format!("notes/{}/note", id.replace('~',"~0").replace('/',"~1"));
                    let expected = if note["note"] == "Works weekends" { "Travaille le week-end" } else { "Disponible le matin" };
                    assert_eq!(patches[&path], expected);
                }
                for (id, title) in result["titles"].as_object().unwrap() {
                    let org = title["organizationId"].as_str().unwrap();
                    if result["organizations"][org]["name"] == "East" {
                        assert_eq!(patches[format!("titles/{id}")]["organizationId"], org);
                    } else {
                        assert_eq!(patches[format!("titles/{id}/name")], "Chef Ouest");
                    }
                }
            });
        in_both_orders(
            json!({"id":"a","notes":{"n":{"note":"Call after lunch"}},
                "localizations":{"fr":{"notes":{"n":{"note":"Appeler après le déjeuner"}}}}}),
            json!({"id":"b","notes":{"n":{"note":"Call after lunch"}},
                "localizations":{"FR":{"notes":{"n":{"note":"Téléphoner après le déjeuner"}}}}}),
            |result| {
                let notes = result["notes"].as_object().unwrap();
                let fr = result["localizations"].as_object().unwrap().values().next().unwrap();
                assert_eq!(notes.len(), 2);
                assert!(notes.keys().all(|id| fr[entry_path("notes", id)]["note"].is_string()));
            },
        );
    }

    #[test]
    fn pr68_r7_9_resources_and_hobbies_keep_missing_metadata_and_conflicting_values() {
        in_both_orders(
            json!({"id":"a","calendars":{"c":{"kind":"calendar","uri":"https://example.org/A"}},
                "directories":{"d":{"kind":"entry","uri":"https://example.org/D"}},
                "cryptoKeys":{"k":{"uri":"https://example.org/key"}},
                "schedulingAddresses":{"s":{"uri":"mailto:Robin@example.org"}},
                "personalInfo":{"h":{"kind":"hobby","value":"Cycling"}}}),
            json!({"id":"b","calendars":{"c":{"kind":"calendar","uri":"https://EXAMPLE.ORG/A"},
                "other":{"kind":"calendar","uri":"https://example.org/a"}},
                "directories":{"d":{"kind":"entry","uri":"https://EXAMPLE.ORG/D"}},
                "cryptoKeys":{"k":{"uri":"https://EXAMPLE.ORG/key","mediaType":"application/pgp-keys"},
                    "other":{"uri":"https://example.org/key","mediaType":"text/plain"}},
                "schedulingAddresses":{"s":{"uri":"mailto:Robin@EXAMPLE.ORG"},
                    "other":{"uri":"mailto:robin@example.org"}},
                "personalInfo":{"h":{"kind":"hobby","value":"Cycling","level":"high"},
                    "other":{"kind":"hobby","value":"Cycling","level":"low"}}}),
            |result| {
                for (field, count) in [("calendars",2),("directories",1),("cryptoKeys",2),
                    ("schedulingAddresses",2),("personalInfo",2)] {
                    assert_eq!(entries(result,field).len(),count,"{field}: {}",result[field]);
                }
                assert!(entries(result,"personalInfo").iter().any(|h| h["level"] == "high"));
                assert!(entries(result,"cryptoKeys").iter().any(|k| k["mediaType"] == "application/pgp-keys"));
            });
    }

    #[test]
    fn pr68_r6_1_shared_locality_does_not_merge_different_displayed_streets() {
        let address = |text: &str, context: &str| json!({"full":text,"contexts":{context:true},
            "components":[{"kind":"locality","value":"London"}]});
        let a = json!({"id":"a","addresses":{"r":address("27 Bishop Road, London","private")}});
        let b = json!({"id":"b","addresses":{"r":address("91 Pond Lane, London","work"),
            "copy": address("27  Bishop Road, London","work")}});
        in_both_orders(a, b, |result| {
            let addresses = entries(result, "addresses");
            assert_eq!(addresses.len(), 2);
            let bishop = addresses.iter().find(|a| a["full"].as_str().unwrap().contains("Bishop")).unwrap();
            assert_eq!(bishop["contexts"], json!({"private":true,"work":true}));
            assert!(addresses.iter().any(|a| a["full"] == "91 Pond Lane, London"));
        });
    }

    #[test]
    fn pr68_r6_2_accounts_keep_service_scope_and_case_sensitive_uri_parts() {
        let a = json!({"id":"a","onlineServices":{
            "account":{"service":"Telegram","user":"caseymonroe"},
            "room":{"service":"Matrix","uri":"https://matrix.to/#/!RoomAbC:chat.example"},
            "xmpp":{"uri":"xmpp:Casey@CHAT.example"}}});
        let b = json!({"id":"b","onlineServices":{
            "account":{"service":"Twitter","user":"caseymonroe"},
            "room":{"service":"Matrix","uri":"https://matrix.to/#/!Roomabc:chat.example"},
            "copy":{"service":"matrix","uri":"HTTPS://MATRIX.TO/#/!RoomAbC:chat.example","pref":1},
            "xmpp":{"uri":"XMPP:Casey@chat.example"},
            "xmppDistinct":{"uri":"xmpp:casey@chat.example"}}});
        in_both_orders(a,b, |result| {
            let services = entries(result,"onlineServices");
            assert_eq!(services.len(), 6, "{services:?}");
            assert!(services.iter().any(|s| s["service"] == "Twitter"));
            assert!(services.iter().any(|s| s["service"] == "Telegram"));
            assert!(services.iter().any(|s| s["pref"] == 1));
            assert!(services.iter().any(|s| s["uri"].as_str().unwrap_or("").contains("!Roomabc")));
        });
    }

    #[test]
    fn pr68_r6_5_merge_unions_media_by_kind_and_resource() {
        let a = json!({"id":"a","media":{
            "photo":{"kind":"photo","uri":"https://example.org/alex.png"},
            "alt":{"kind":"photo","blobId":"b-photo"}}});
        let b = json!({"id":"b","media":{
            "logo":{"kind":"logo","uri":"https://example.org/alex.png"},
            "photo":{"kind":"photo","uri":"https://example.org/alex.png","mediaType":"image/png","blobId":"b-alex"},
            "alt":{"kind":"photo","blobId":"b-photo","pref":2}}});
        in_both_orders(a,b, |result| {
            let media = entries(result, "media");
            assert_eq!(media.len(), 3, "{media:?}");
            assert!(media.iter().any(|m| m["kind"] == "logo"));
            assert!(media.iter().any(|m| m["blobId"] == "b-photo" && m["pref"] == 2));
            assert!(media.iter().any(|m| m["blobId"] == "b-alex" && m["mediaType"] == "image/png"));
            let vcard = crate::vcard::generate(std::slice::from_ref(result));
            assert!(vcard.contains("LOGO;VALUE=URI:https://example.org/alex.png"), "{vcard}");
        });
    }

    #[test]
    fn pr68_r6_8_identical_rendered_address_keeps_structure_and_metadata() {
        let a = json!({"id":"a","addresses":{"a":{"full":"42 Maple Road","label":"Home",
            "coordinates":"40.73,-73.99"}}});
        let b = json!({"id":"b","addresses":{"a":{
            "components":[{"kind":"name","value":"42 Maple Road"}],"timeZone":"America/New_York"},
            "other":{"components":[{"kind":"name","value":"42 Maple Road"},{"kind":"apartment","value":"6"}]}}});
        in_both_orders(a,b, |result| {
            let list = entries(result,"addresses");
            assert_eq!(list.len(),2,"{list:?}");
            let address = list.iter().find(|a| a["coordinates"].is_string()).unwrap();
            assert_eq!(address["components"][0]["value"], "42 Maple Road");
            assert_eq!(address["label"], "Home");
            assert_eq!(address["timeZone"], "America/New_York");
        });
    }

    #[test]
    fn pr68_r6_9_canonical_unicode_equivalence_does_not_remove_accents() {
        let a = json!({"id":"a","notes":{"x":{"note":"Réunion à midi"}},"nicknames":{"x":{"name":"Renée"}},
            "addresses":{"x":{"full":"12 rue de l’École"}},"titles":{"x":{"name":"Chargé de clientèle"}},
            "organizations":{"x":{"name":"Café Méridien","units":[{"name":"Études"}]}}});
        let b = json!({"id":"b","notes":{"x":{"note":"Re\u{301}union a\u{300} midi"}},
            "nicknames":{"x":{"name":"Rene\u{301}e"},"accentless":{"name":"Renee"}},
            "addresses":{"x":{"full":"12 rue de l’E\u{301}cole"}},"titles":{"x":{"name":"Charge\u{301} de cliente\u{300}le"}},
            "organizations":{"x":{"name":"Cafe\u{301} Me\u{301}ridien","units":[{"name":"E\u{301}tudes"}]}}});
        in_both_orders(a,b, |result| {
            for field in ["notes","addresses","titles","organizations"] {
                assert_eq!(entries(result,field).len(),1,"{field}: {}",result[field]);
            }
            assert_eq!(entries(result,"nicknames").len(),2);
        });
    }

    #[test]
    fn pr68_r6_10_same_visible_account_enriches_with_compatible_profile_uri() {
        let a = json!({"id":"a","onlineServices":{"s":{"service":"Telegram","user":"louhart","pref":1}}});
        let b = json!({"id":"b","onlineServices":{
            "s":{"service":"Telegram","user":"louhart","uri":"https://t.me/louhart"},
            "other":{"service":"Telegram","user":"someoneelse","uri":"https://t.me/someoneelse"}}});
        in_both_orders(a, b, |result| {
            let services = entries(result, "onlineServices");
            assert_eq!(services.len(), 2, "{services:?}");
            let louis = services.iter().find(|s| s["user"] == "louhart").unwrap();
            assert_eq!(louis["uri"], "https://t.me/louhart");
            assert_eq!(louis["pref"], 1);
        });
        in_both_orders(
            json!({"id":"a","onlineServices":{"s":{"service":"Matrix","user":"Lou","uri":"https://matrix.to/#/!Room"}}}),
            json!({"id":"b","onlineServices":{"s":{"service":"Matrix","user":"Lou","uri":"https://matrix.to/#/!room"}}}),
            |result| assert_eq!(entries(result, "onlineServices").len(), 2),
        );
    }

    #[test]
    fn pr68_r6_11_anniversary_place_and_case_insensitive_web_and_language_parts() {
        let birthday = json!({"kind":"birth","date":{"year":1980,"month":5,"day":8}});
        let mut boston = birthday.clone();
        boston["place"] = json!({"full":"Boston"});
        let mut london = birthday.clone();
        london["place"] = json!({"full":"London"});
        let a = json!({"id":"a","anniversaries":{"b":birthday},"preferredLanguages":{"l":{"language":"en-US"}},
            "links":{"l":{"uri":"HTTPS://EXAMPLE.org/A"},"user":{"uri":"https://Alice@example.org/A"}}});
        let b = json!({"id":"b","anniversaries":{"b":boston,"other":london,
            "wedding":{"kind":"wedding","date":{"year":1980,"month":5,"day":8}}},
            "preferredLanguages":{"l":{"language":"EN-us","pref":1},"fr":{"language":"fr"}},
            "links":{"l":{"uri":"https://example.org/A","pref":1},"other":{"uri":"https://example.org/a"},
            "user":{"uri":"https://alice@EXAMPLE.org/A"}}});
        in_both_orders(a,b, |result| {
            let dates = entries(result,"anniversaries");
            assert_eq!(dates.len(),3,"{dates:?}");
            assert!(dates.iter().any(|a| a["place"]["full"] == "Boston"));
            assert!(dates.iter().any(|a| a["place"]["full"] == "London"));
            assert_eq!(entries(result,"preferredLanguages").len(),2);
            assert_eq!(entries(result,"links").len(),4);
        });
    }

    #[test]
    fn pr68_r6_12_ordered_organisation_paths_remain_distinct_with_title_links() {
        let a = json!({"id":"a","organizations":{"org":{"name":"Cedar","units":[{"name":"Design"},{"name":"Research"}]}},
            "titles":{"t":{"name":"Lead","organizationId":"org"}}});
        let b = json!({"id":"b","organizations":{
            "org":{"name":"Cedar","units":[{"name":"Research"},{"name":"Design"}]},
            "copy":{"name":"cedar","units":[{"name":"Design"},{"name":"Research"}],"label":"Copy"},
            "parent":{"name":"Cedar","units":[{"name":"Design"}]}},
            "titles":{"t":{"name":"Lead","organizationId":"org"},"copy":{"name":"Lead","organizationId":"copy"}}});
        in_both_orders(a,b, |result| {
            let orgs = entries(result,"organizations");
            assert_eq!(orgs.len(),3,"{orgs:?}");
            assert!(orgs.iter().any(|o| o["units"][0]["name"] == "Research"));
            assert!(orgs.iter().any(|o| o["label"] == "Copy" && o["units"][1]["name"] == "Research"));
            let titles = entries(result,"titles");
            assert_eq!(titles.len(),2);
            assert_ne!(titles[0]["organizationId"],titles[1]["organizationId"]);
        });
    }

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
            assert_eq!(merged.result["emails"]["weekly"]["pref"], 5);
            let mut daily_ranks: Vec<_> = entries(&merged.result, "emails").into_iter()
                .filter(|email| email["address"] == "daily@demo.example")
                .map(|email| email["pref"].as_u64().unwrap()).collect();
            daily_ranks.sort_unstable();
            assert_eq!(daily_ranks, [1]);
            assert!(crate::vcard::generate(&[merged.result]).contains("EMAIL;PREF=1:daily@demo.example"));
        }
    }

    #[test]
    fn pr68_r5_2_equal_addresses_and_dial_strings_union_contact_metadata() {
        let a = json!({"id":"a","emails":{
            "e":{"address":"River@demo.example","contexts":{"work":true}}},
            "phones":{"p":{"number":"+1 (415) 555-0119","contexts":{"work":true},"features":{"voice":true}}}});
        let b = json!({"id":"b","emails":{
            "e":{"address":" river@DEMO.example ","label":"Direct","contexts":{"private":true},"pref":2}},
            "phones":{"p":{"number":"tel:+1-415-555-0119","contexts":{},"features":{"text":true},"label":"Desk","pref":1}}});
        let c = json!({"id":"c","emails":{
            "e":{"address":"river@demo.example","label":"Direct","contexts":null,
                 "extra":{"tag":"kept"}},"distinct":{"address":"other@demo.example"},
            "conflicting":{"address":"river@demo.example","label":"Office desk","contexts":{"work":false},"pref":4}},
            "phones":{"distinct":{"number":"+1-415-555-0119 ext. 2"}}});
        let merged = plan(&[a, b, c]).unwrap().result;
        assert_eq!(merged["emails"].as_object().unwrap().len(), 2);
        assert_eq!(merged["emails"]["e"]["contexts"], json!({"work":true,"private":true}));
        assert_eq!(merged["emails"]["e"]["label"], "Direct · Office desk");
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
            "organizations":{"o":{"name":"Birch Design","units":[{"name":"North"},{"name":"Research","sortAs":"1"}],"label":"Client"}},
            "titles":{"t":{"name":"Studio Lead","organizationId":"o"}},
            "onlineServices":{"s":{"uri":"xmpp:rivi@chat.example","service":"XMPP"},"user":{"user":"River","service":"Matrix"}}});
        let b = json!({"id":"b",
            "addresses":{"a":{"components":[{"kind":"name","value":"42  MAPLE ROAD","example":"retained"},
                {"kind":"apartment","value":" 5 "}],"timeZone":"America/New_York"}},
            "notes":{"n":{"note":" Call\n after lunch ","author":"River"}},
            "nicknames":{"n":{"name":"rivi ","pref":1},"i":{"name":"STRASSE"}},
            "organizations":{"other":{"name":"birch design","units":[{"name":"North"},{"name":"Research"}]}},
            "titles":{"t":{"name":"studio  Lead ","organizationId":"other"}},
            "onlineServices":{"s":{"uri":"xmpp:rivi@CHAT.EXAMPLE","service":"XMPP"},"user":{"user":"River ","service":"Matrix"}}});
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

        let group = json!({"id": "g1", "kind": "group", "members": {"ub": true, "other": true}});
        let patch = reference_patch(&group, &c, &[b]).unwrap();
        assert_eq!(patch["members"], json!({"c":true,"other":true}));
    }
}
