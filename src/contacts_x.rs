//! Contacts depth on top of contacts.rs (Bulwark contact-detail / contact-form /
//! contact-duplicates-view / contact-merge-dialog / contact-import-dialog / contact-export):
//! typed and labelled entries with their unknown properties kept on save, photos (data: URIs and
//! Stalwart 1.0 blob media), anniversaries, related people, vCard import and export, duplicates
//! and merge.
use crate::jmap::Client;
use crate::ui_types::Raster;
use serde_json::{json, Map, Value};

const CAP: &str = "urn:ietf:params:jmap:contacts";

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Field {
    pub section: String,
    /// The entry's key in the card's map (None: new).
    pub key: Option<String>,
    pub kind: i32,
    pub kind2: i32,
    pub a: String,
    pub b: String,
    pub c: String,
    pub d: String,
    pub e: String,
    /// The entry's own label (X-ABLabel): shown as the last type option and kept while picked.
    pub label: Option<String>,
}

/// A photo edit in the contact form.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum PhotoEdit { #[default] Unchanged, New(String, Vec<u8>), Removed }

// ---------------- type options ----------------

pub const CONTEXTS: [&str; 3] = ["Personal", "Work", "Other"];
pub const PHONE_FEATURES: [(&str, &str); 7] = [("voice", "Phone"), ("mobile", "Mobile"), ("fax", "Fax"), ("pager", "Pager"), ("text", "Text"), ("video", "Video"), ("main-number", "Main")];
pub const PHONE_CTX: [&str; 3] = ["Any", "Personal", "Work"];
pub const DATE_KINDS: [(&str, &str); 4] = [("birth", "Birthday"), ("wedding", "Anniversary"), ("death", "Date of death"), ("other", "Other date")];
pub const RELATIONS: [(&str, &str); 13] = [("contact", "Contact"), ("spouse", "Spouse"), ("sweetheart", "Partner"), ("child", "Child"), ("parent", "Parent"),
    ("sibling", "Sibling"), ("friend", "Friend"), ("colleague", "Colleague"), ("co-worker", "Co-worker"), ("kin", "Relative"), ("emergency", "Emergency contact"),
    ("neighbor", "Neighbour"), ("acquaintance", "Acquaintance")];

fn ctx_index(c: &Value) -> i32 { if c["private"] == true { 0 } else if c["work"] == true { 1 } else { 2 } }
fn ctx_value(i: i32) -> Value { match i { 0 => json!({"private": true}), 1 => json!({"work": true}), _ => Value::Null } }

pub fn kinds_for(f: &Field) -> (Vec<String>, Vec<String>) {
    let with_label = |mut v: Vec<String>| { if let Some(l) = &f.label { v.push(l.clone()); } v };
    match f.section.as_str() {
        "email" | "address" | "url" | "im" => (with_label(CONTEXTS.iter().map(|s| s.to_string()).collect()), vec![]),
        "phone" => (with_label(PHONE_FEATURES.iter().map(|s| s.1.to_string()).collect()), PHONE_CTX.iter().map(|s| s.to_string()).collect()),
        "date" => (DATE_KINDS.iter().map(|s| s.1.to_string()).collect(), vec![]),
        _ => (vec![], vec![]),
    }
}

/// The label option sits after the fixed ones; picking it keeps the entry's label.
fn label_picked(f: &Field) -> bool {
    let n = match f.section.as_str() { "phone" => PHONE_FEATURES.len(), "email" | "address" | "url" | "im" => CONTEXTS.len(), _ => usize::MAX };
    f.label.is_some() && f.kind as usize == n
}

// ---------------- card -> fields ----------------

fn entries(c: &Value, k: &str) -> Vec<(String, Value)> {
    c[k].as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default()
}

/// A date as the form shows it: YYYY-MM-DD, --MM-DD (no year) or YYYY.
pub fn date_text(d: &Value) -> String {
    if let Some(s) = d.as_str() { return s.to_string(); }
    if let Some(u) = d["utc"].as_str() { return u.split('T').next().unwrap_or("").to_string(); }
    match (d["year"].as_i64(), d["month"].as_i64(), d["day"].as_i64()) {
        (Some(y), Some(m), Some(dd)) => format!("{y:04}-{m:02}-{dd:02}"),
        (None, Some(m), Some(dd)) => format!("--{m:02}-{dd:02}"),
        (Some(y), Some(m), None) => format!("{y:04}-{m:02}"),
        (Some(y), None, None) => format!("{y}"),
        _ => String::new(),
    }
}

/// The form's date text as a JSContact PartialDate; Err for text it cannot read.
pub fn parse_date_text(t: &str) -> Result<Value, String> {
    let t = t.trim();
    let mut p = Map::new();
    p.insert("VALUE".into(), json!("date"));
    let bad = || format!("\"{t}\" is not a date (use YYYY-MM-DD or --MM-DD)");
    let d = crate::vcard::parse_date(t, &p).ok_or_else(bad)?;
    // a day the month has: 31 April and 29 February of a common year are refused; 29 February
    // with no year is fine (it is a birthday every year, D-M5-A07)
    if let (Some(m), Some(day)) = (d["month"].as_u64(), d["day"].as_u64()) {
        let max = days_in_month(d["year"].as_i64().map(|y| y as i32), m as u32);
        if day as u32 > max { return Err(bad()); }
    }
    Ok(d)
}

/// Days in a month; a month with no year counts February as 29 (a leap year is possible).
fn days_in_month(year: Option<i32>, month: u32) -> u32 {
    match month {
        2 => if year.is_none_or(|y| (y % 4 == 0 && y % 100 != 0) || y % 400 == 0) { 29 } else { 28 },
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn phone_kind(p: &Value) -> i32 {
    if p["label"].as_str().is_some_and(|l| !l.trim().is_empty()) { return PHONE_FEATURES.len() as i32; }
    let f = &p["features"];
    if f["mobile"] == true || f["cell"] == true { return 1; }
    PHONE_FEATURES.iter().position(|(k, _)| f[*k] == true).unwrap_or(0) as i32
}

pub fn fields_of(c: &Value) -> Vec<Field> {
    let mut v = vec![];
    let label = |e: &Value| e["label"].as_str().filter(|l| !l.trim().is_empty()).map(String::from);
    for (k, e) in entries(c, "emails") {
        let l = label(&e);
        v.push(Field { section: "email".into(), key: Some(k), kind: if l.is_some() { CONTEXTS.len() as i32 } else { ctx_index(&e["contexts"]) }, a: e["address"].as_str().unwrap_or("").into(), label: l, ..Default::default() });
    }
    for (k, p) in entries(c, "phones") {
        let ctx = &p["contexts"];
        v.push(Field { section: "phone".into(), key: Some(k), kind: phone_kind(&p), kind2: if ctx["private"] == true { 1 } else if ctx["work"] == true { 2 } else { 0 },
            a: p["number"].as_str().unwrap_or("").into(), label: label(&p), ..Default::default() });
    }
    for (k, a) in entries(c, "addresses") {
        let (st, loc, reg, pc, co) = crate::vcard::address_parts(&a);
        let st = if [&st, &loc, &reg, &pc, &co].iter().all(|x| x.is_empty()) { a["full"].as_str().or(a["fullAddress"].as_str()).unwrap_or("").to_string() } else { st };
        let l = label(&a);
        v.push(Field { section: "address".into(), key: Some(k), kind: if l.is_some() { CONTEXTS.len() as i32 } else { ctx_index(&a["contexts"]) }, a: st, b: loc, c: reg, d: pc, e: co, label: l, ..Default::default() });
    }
    for (k, u) in entries(c, "links") {
        let l = label(&u);
        v.push(Field { section: "url".into(), key: Some(k), kind: if l.is_some() { CONTEXTS.len() as i32 } else { ctx_index(&u["contexts"]) }, a: u["uri"].as_str().unwrap_or("").into(), label: l, ..Default::default() });
    }
    for (k, s) in entries(c, "onlineServices") {
        let l = label(&s);
        // a plain web link without a service is a website (Bulwark keeps URLs here too)
        let value = s["user"].as_str().or(s["uri"].as_str()).unwrap_or("").to_string();
        v.push(Field { section: "im".into(), key: Some(k), kind: if l.is_some() { CONTEXTS.len() as i32 } else { ctx_index(&s["contexts"]) }, a: value,
            b: s["service"].as_str().unwrap_or("").into(), label: l, ..Default::default() });
    }
    for (k, a) in entries(c, "anniversaries") {
        let kind = DATE_KINDS.iter().position(|(x, _)| a["kind"] == *x).unwrap_or(3) as i32;
        v.push(Field { section: "date".into(), key: Some(k), kind, a: date_text(&a["date"]), ..Default::default() });
    }
    v
}

// ---------------- fields -> card ----------------

fn rand_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn new_uid() -> String {
    let h = rand_hex(16);
    // RFC 4122 v4 layout
    format!("urn:uuid:{}-{}-4{}-{}{}-{}", &h[0..8], &h[8..12], &h[13..16], ["8", "9", "a", "b"][(h.as_bytes()[16] % 4) as usize], &h[17..20], &h[20..32])
}

fn free_key(m: &Map<String, Value>, prefix: &str) -> String {
    (0..).map(|i| format!("{prefix}{i}")).find(|k| !m.contains_key(k)).unwrap()
}

fn put(o: &mut Map<String, Value>, k: &str, v: Value) { if v.is_null() { o.remove(k); } else { o.insert(k.into(), v); } }

/// The name, single fields and every section built from the form, starting from the card's
/// own entries so properties the form does not show survive (Bulwark contact-form).
#[derive(Default, Clone, PartialEq)]
pub struct Form {
    pub prefix: String, pub given: String, pub middle: String, pub surname: String, pub suffix: String, pub nickname: String,
    pub org: String, pub dept: String, pub job_title: String, pub role: String, pub notes: String,
    pub category_changes: Vec<(String, bool)>,
}

const NAME_KINDS: [&[&str]; 5] = [&["title", "prefix"], &["given"], &["given2", "middle", "additional"], &["surname"], &["generation", "suffix"]];

fn component_kind(component: &Value, kinds: &[&str]) -> bool {
    component["kind"].as_str().is_some_and(|kind| kinds.contains(&kind))
}

fn set_component(parts: &mut Vec<Value>, kinds: &[&str], kind: &str, ty: &str, value: &str) {
    if let Some(i) = parts.iter().position(|part| component_kind(part, kinds)) {
        if value.is_empty() { parts.remove(i); }
        else { parts[i]["value"] = json!(value); }
    } else if !value.is_empty() {
        parts.push(json!({"@type": ty, "kind": kind, "value": value}));
    }
}

fn edit_name(raw: &Value, old: Option<&Form>, form: &Form) -> Value {
    fn parts(f: &Form) -> [&str; 5] {
        [&f.prefix, &f.given, &f.middle, &f.surname, &f.suffix].map(|s| s.trim())
    }
    let default = Form::default();
    let before = parts(old.unwrap_or(&default));
    let after = parts(form);
    if old.is_some() && before == after { return raw.clone(); }
    let mut name = raw.as_object().cloned().unwrap_or_default();
    let previous = raw["components"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut components = previous.to_vec();
    // A full-only name is presented as Given, so materialize that value when adding other parts.
    let full_only = components.is_empty() && !before[1].is_empty();
    for (i, kinds) in NAME_KINDS.iter().enumerate() {
        if before[i] != after[i] || (i == 1 && full_only) {
            set_component(&mut components, kinds, kinds[0], "NameComponent", after[i]);
        }
    }
    let mut full = after.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    if raw["isOrdered"] == true && previous.len() == components.len() && raw["full"].is_string() {
        let ordered = |parts: &[Value]| {
            let mut full = String::new();
            let mut last_separator = true;
            for part in parts {
                let separator = part["kind"] == "separator";
                if !last_separator && !separator { full.push(' '); }
                full.push_str(part["value"].as_str().unwrap_or(""));
                last_separator = separator;
            }
            full
        };
        if raw["full"] == ordered(previous) { full = ordered(&components); }
    }
    if components.is_empty() && full.is_empty() { return Value::Null; }
    if !raw.is_object() {
        name.insert("@type".into(), json!("Name"));
        name.insert("isOrdered".into(), json!(true));
    }
    name.remove("sortAs");
    name.insert("components".into(), json!(components));
    put(&mut name, "full", if full.is_empty() { Value::Null } else { json!(full) });
    Value::Object(name)
}

fn edit_address(address: &mut Map<String, Value>, old: Option<&Field>, field: &Field) {
    let default = Field::default();
    let old = old.unwrap_or(&default);
    let values = [&field.a, &field.b, &field.c, &field.d, &field.e];
    let before = [&old.a, &old.b, &old.c, &old.d, &old.e];
    let mut parts = address.get("components").and_then(Value::as_array).cloned().unwrap_or_default();
    let has_street = !crate::vcard::address_parts(&Value::Object(address.clone())).0.trim().is_empty();
    let full_only = !old.a.trim().is_empty() && before[1..].iter().all(|v| v.is_empty())
        && address.get("street").and_then(Value::as_str).is_none_or(str::is_empty)
        && !parts.iter().any(|p| p["kind"] == "name")
        && ["full", "fullAddress"].iter().any(|k| address.get(*k).and_then(Value::as_str).map(str::trim) == Some(old.a.trim()));
    let mut structured = false;
    let mut edited = false;
    for ((key, old), value) in ["street", "locality", "region", "postcode", "country"].into_iter().zip(before).zip(values) {
        let value = value.trim();
        if value == old.trim() || (full_only && key == "street" && value.is_empty()) { continue; }
        edited = true;
        let kind = if key == "street" { "name" } else { key };
        let kinds = std::slice::from_ref(&kind);
        if address.get(key).and_then(Value::as_str).is_some_and(|s| !s.is_empty()) {
            if !value.is_empty() {
                address.insert(key.into(), json!(value));
                continue;
            }
            address.remove(key);
            if key == "street" { continue; }
        }
        structured = true;
        if key != "street" && value.is_empty() { parts.retain(|part| !component_kind(part, kinds)); }
        set_component(&mut parts, kinds, kind, "AddressComponent", value);
    }
    if structured {
        if full_only && (field.a.trim().is_empty() || field.a.trim() == old.a.trim()) {
            parts.insert(0, json!({"@type":"AddressComponent","kind":"name","value":old.a}));
        }
        address.insert("components".into(), json!(parts));
    }
    if edited && (has_street || full_only || !field.a.trim().is_empty()) {
        address.remove("full");
        address.remove("fullAddress");
    }
}

pub fn build_card(orig: Option<&Value>, f: &Form, fields: &[Field]) -> Result<Map<String, Value>, String> {
    let empty = json!({});
    let o = orig.unwrap_or(&empty);
    let before = orig.map(|c| editor_of(Some(c)));
    let old_form = before.as_ref().map(|(form, _)| form);
    let mut out = Map::new();
    out.insert("name".into(), edit_name(&o["name"], old_form, f));
    // first entry of single-value maps edited in place, the rest kept
    let first_edit = |map: &str, prefix: &str, value: Option<Value>| -> Value {
        let mut m = o[map].as_object().cloned().unwrap_or_default();
        let k = m.keys().next().cloned();
        match (k, value) {
            (Some(k), Some(v)) => { let mut e = m[&k].as_object().cloned().unwrap_or_default(); for (pk, pv) in v.as_object().unwrap() { e.insert(pk.clone(), pv.clone()); } m.insert(k, Value::Object(e)); }
            (Some(k), None) => { m.remove(&k); }
            (None, Some(v)) => { let k = free_key(&m, prefix); m.insert(k, v); }
            (None, None) => {}
        }
        if m.is_empty() { Value::Null } else { Value::Object(m) }
    };
    let nn = f.nickname.trim();
    out.insert("nicknames".into(), if old_form.is_some_and(|old| old.nickname.trim() == nn) { o["nicknames"].clone() }
        else { first_edit("nicknames", "k", (!nn.is_empty()).then(|| json!({"@type": "Nickname", "name": nn}))) });
    let (org, dept) = (f.org.trim(), f.dept.trim());
    out.insert("organizations".into(), if old_form.is_some_and(|old| old.org.trim() == org && old.dept.trim() == dept) { o["organizations"].clone() }
        else { edit_organizations(o["organizations"].as_object().cloned().unwrap_or_default(), org, dept) });
    // titles: one title and one role (Bulwark t0 / t1), others kept
    let mut titles = o["titles"].as_object().cloned().unwrap_or_default();
    for (kind, v) in [("title", f.job_title.trim()), ("role", f.role.trim())] {
        if old_form.is_some_and(|old| if kind == "title" { old.job_title.trim() == v } else { old.role.trim() == v }) { continue; }
        let k = titles.iter().find(|(_, t)| t["kind"].as_str().unwrap_or("title") == kind).map(|(k, _)| k.clone());
        match (k, v.is_empty()) {
            (Some(k), true) => { titles.remove(&k); }
            (Some(k), false) => { titles[&k]["name"] = json!(v); }
            (None, false) => { let k = free_key(&titles, "t"); titles.insert(k, json!({"@type": "Title", "name": v, "kind": kind})); }
            (None, true) => {}
        }
    }
    out.insert("titles".into(), if titles.is_empty() { Value::Null } else { Value::Object(titles) });
    let note = f.notes.trim_end();
    out.insert("notes".into(), if old_form.is_some_and(|old| old.notes.trim_end() == note) { o["notes"].clone() }
        else { first_edit("notes", "n", (!note.trim().is_empty()).then(|| json!({"@type": "Note", "note": note}))) });

    let original_fields: std::collections::HashMap<_, _> = before.as_ref().into_iter().flat_map(|(_, fields)| fields)
        .filter_map(|f| Some(((f.section.as_str(), f.key.as_deref()?), f))).collect();
    let section = |name: &str, map: &str, prefix: &str, make: &dyn Fn(&Field, Map<String, Value>) -> Result<Option<Map<String, Value>>, String>| -> Result<Value, String> {
        let old = o[map].as_object().cloned().unwrap_or_default();
        let mut m = Map::new();
        for fl in fields.iter().filter(|x| x.section == name) {
            let original = fl.key.as_deref().and_then(|k| original_fields.get(&(name, k))).copied();
            if let Some(key) = fl.key.as_ref().filter(|k| !m.contains_key(*k)) {
                if original == Some(fl) {
                    if let Some(raw) = old.get(key) { m.insert(key.clone(), raw.clone()); }
                    continue;
                }
            }
            let base = fl.key.as_ref().and_then(|k| old.get(k)).and_then(|e| e.as_object().cloned()).unwrap_or_default();
            if let Some(e) = make(fl, base.clone())? {
                let k = fl.key.clone().filter(|k| !m.contains_key(k)).unwrap_or_else(|| { let mut all = old.clone(); all.extend(m.clone()); free_key(&all, prefix) });
                // Compare the editor's two projections before updating the stored row. This
                // preserves flags and components the editor never represented.
                let mut e = if let Some(previous) = original.and_then(|f| make(f, base.clone()).ok().flatten()) {
                    let mut patched = base;
                    for key in previous.keys().chain(e.keys()) {
                        if previous.get(key) != e.get(key) { put(&mut patched, key, e.get(key).cloned().unwrap_or(Value::Null)); }
                    }
                    patched
                } else { e };
                if name == "address" {
                    edit_address(&mut e, original, fl);
                    let has_components = e.get("components").and_then(Value::as_array).is_some_and(|parts| !parts.is_empty());
                    let has_address = ["street", "locality", "region", "postcode", "country", "postOfficeBox", "extendedAddress", "full", "fullAddress"]
                        .iter().any(|key| e.get(*key).and_then(Value::as_str).is_some_and(|value| !value.trim().is_empty()));
                    if !has_components && !has_address { continue; }
                }
                m.insert(k, Value::Object(e));
            }
        }
        Ok(if m.is_empty() { Value::Null } else { Value::Object(m) })
    };
    let ctx_or_label = |fl: &Field, e: &mut Map<String, Value>| {
        if label_picked(fl) { return; }
        e.remove("label");
        put(e, "contexts", ctx_value(fl.kind));
    };
    out.insert("emails".into(), section("email", "emails", "e", &|fl, mut e| {
        let a = fl.a.trim();
        if a.is_empty() { return Ok(None); }
        if !a.contains('@') || a.contains(char::is_whitespace) { return Err(format!("\"{a}\" is not an email address")); }
        e.insert("@type".into(), json!("EmailAddress"));
        e.insert("address".into(), json!(a));
        ctx_or_label(fl, &mut e);
        Ok(Some(e))
    })?);
    out.insert("phones".into(), section("phone", "phones", "p", &|fl, mut e| {
        let a = fl.a.trim();
        if a.is_empty() { return Ok(None); }
        e.insert("@type".into(), json!("Phone"));
        e.insert("number".into(), json!(a));
        if !label_picked(fl) {
            e.remove("label");
            let feat = PHONE_FEATURES.get(fl.kind as usize).map(|x| x.0).unwrap_or("voice");
            e.insert("features".into(), json!({ feat: true }));
        }
        put(&mut e, "contexts", match fl.kind2 { 1 => json!({"private": true}), 2 => json!({"work": true}), _ => Value::Null });
        Ok(Some(e))
    })?);
    out.insert("addresses".into(), section("address", "addresses", "a", &|fl, mut e| {
        e.entry("isOrdered").or_insert(json!(false));
        e.insert("@type".into(), json!("Address"));
        ctx_or_label(fl, &mut e);
        Ok(Some(e))
    })?);
    out.insert("links".into(), section("url", "links", "l", &|fl, mut e| {
        let a = fl.a.trim();
        if a.is_empty() { return Ok(None); }
        let uri = if a.contains("://") || a.starts_with("mailto:") { a.to_string() } else { format!("https://{a}") };
        e.insert("@type".into(), json!("Link"));
        e.insert("uri".into(), json!(uri));
        ctx_or_label(fl, &mut e);
        Ok(Some(e))
    })?);
    out.insert("onlineServices".into(), section("im", "onlineServices", "s", &|fl, mut e| {
        let a = fl.a.trim();
        if a.is_empty() { return Ok(None); }
        e.insert("@type".into(), json!("OnlineService"));
        let is_uri = a.contains(':') && a.split(':').next().is_some_and(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)));
        if is_uri { e.insert("uri".into(), json!(a)); e.remove("user"); } else { e.insert("user".into(), json!(a)); e.remove("uri"); }
        put(&mut e, "service", if fl.b.trim().is_empty() { Value::Null } else { json!(fl.b.trim()) });
        ctx_or_label(fl, &mut e);
        Ok(Some(e))
    })?);
    out.insert("anniversaries".into(), section("date", "anniversaries", "a", &|fl, mut e| {
        let a = fl.a.trim();
        if a.is_empty() { return Ok(None); }
        e.insert("@type".into(), json!("Anniversary"));
        e.insert("kind".into(), json!(DATE_KINDS.get(fl.kind as usize).map(|x| x.0).unwrap_or("other")));
        // a date the user did not touch is kept as the server has it, even when it is not a calendar day
        let unchanged = e.get("date").is_some_and(|d| date_text(d) == a);
        if !unchanged { e.insert("date".into(), parse_date_text(a)?); }
        Ok(Some(e))
    })?);
    if let Some(keywords) = changed_categories(orig.unwrap_or(&Value::Null), &f.category_changes) {
        out.insert("keywords".into(), keywords);
    }
    Ok(out)
}

fn changed_categories(card: &Value, changes: &[(String, bool)]) -> Option<Value> {
    use crate::contacts::{category_key, keywords, keywords_with, FAVOURITE};
    let mut touched = std::collections::BTreeMap::new();
    for (name, on) in changes.iter().filter(|(name, _)| !name.eq_ignore_ascii_case(FAVOURITE)) {
        let choice = touched.entry(category_key(name)).or_insert(None);
        if *on && choice.is_none() { *choice = Some(name.as_str()); }
    }
    if touched.is_empty() { return None; }
    let set: Vec<_> = touched.values().filter_map(|name| *name).collect();
    let prior = keywords(card);
    let clear: Vec<_> = prior.iter().map(String::as_str).filter(|name| {
        touched.get(&category_key(name)).is_some_and(|selected| *selected != Some(*name))
    }).collect();
    Some(keywords_with(card, &set, &clear))
}

/// Update only changed properties and map entries. Keep the other rows out of the request,
/// including rows the server changed while the contact editor was open.
pub fn patch_contact(orig: &Value, card: &mut Map<String, Value>) {
    fn diff(path: String, old: &Value, new: &Value, patch: &mut Map<String, Value>) {
        if old == new { return; }
        if let (Some(old), Some(new)) = (old.as_object(), new.as_object()) {
            for (key, value) in old {
                let key_path = key.replace('~', "~0").replace('/', "~1");
                diff(format!("{path}/{key_path}"), value, new.get(key).unwrap_or(&Value::Null), patch);
            }
            for (key, value) in new.iter().filter(|(key, _)| !old.contains_key(*key)) {
                let key = key.replace('~', "~0").replace('/', "~1");
                diff(format!("{path}/{key}"), &Value::Null, value, patch);
            }
            return;
        }
        // PatchObject paths can address object keys. An array is one property value.
        patch.insert(path, new.clone());
    }
    for (field, value) in std::mem::take(card) {
        if value.is_null() && field != "name" && orig[&field].is_object() {
            // Removing the editor's last row must not remove rows added since it opened.
            diff(field.clone(), &orig[&field], &json!({}), card);
        } else {
            diff(field.clone(), &orig[&field], &value, card);
        }
    }
}

pub(crate) const CONTACT_CHANGED: &str = "This contact was changed elsewhere. Reload to see the changes, then edit again.";

fn update_contact(c: &Client, account: &str, id: &str, orig: &Value, patch: Map<String, Value>, category_changes: &[(String, bool)]) -> Result<Vec<Value>, String> {
    use crate::contacts::{category_key, keywords};
    use std::collections::BTreeSet;
    let paths: Vec<_> = patch.keys().map(|path| format!("/{path}")).collect();
    let touched: BTreeSet<_> = category_changes.iter().map(|(name, _)| category_key(name)).collect();
    let category_aliases = |card: &Value| {
        keywords(card).into_iter().filter(|name| touched.contains(&category_key(name))).collect::<BTreeSet<_>>()
    };
    let original_aliases = category_aliases(orig);
    for attempt in 0..2 {
        let (live, state) = crate::contacts::read_card(c, account, id)?;
        let live = live.ok_or("That contact is gone.")?;
        // An absent key is part of the opening snapshot too. A concurrent add can
        // pick the same map key, even if both editors started with no entries.
        // An alias added under a different spelling can collide without sharing a JSON path.
        if paths.iter().any(|ptr| orig.pointer(ptr) != live.pointer(ptr))
            || (!touched.is_empty() && category_aliases(&live) != original_aliases) {
            return Err(CONTACT_CHANGED.into());
        }
        #[cfg(test)]
        if std::env::var_os("MDMAIL_TEST_CONTACT_PATCH_TRACE").is_some() && c.base == crate::live_stalwart::url() {
            let shapes: Vec<_> = patch.iter().map(|(path, value)| (path, if value.is_array() { "array" } else { "value" })).collect();
            eprintln!("ContactCard/set with ifInState, properties {shapes:?}");
        }
        let result = c.request(json!([["ContactCard/set", {"accountId": account, "ifInState": state, "update": {id: patch}}, "s"]]))?;
        let mismatch = result.first().is_some_and(|r| (r[0] == "error" && r[1]["type"] == "stateMismatch")
            || r[1]["notUpdated"][id]["type"] == "stateMismatch");
        if !mismatch { return Ok(result); }
        if attempt == 1 { return Err(CONTACT_CHANGED.into()); }
    }
    unreachable!()
}

/// The organisations after the form's organisation and department fields: the first
/// organisation's name and its first unit are edited in place; its other units, the other
/// organisations and properties the form does not show are kept, and emptying the department
/// removes only the first unit (D-M5-A06; Bulwark's contact-form.tsx:729 keeps the units only
/// while the department is untouched and otherwise replaces them all).
pub fn edit_organizations(mut orgs: Map<String, Value>, name: &str, dept: &str) -> Value {
    let first = orgs.keys().next().cloned();
    let Some(k) = first else {
        if name.is_empty() && dept.is_empty() { return Value::Null; }
        let mut e = Map::new();
        e.insert("@type".into(), json!("Organization"));
        if !name.is_empty() { e.insert("name".into(), json!(name)); }
        if !dept.is_empty() { e.insert("units".into(), json!([{"@type": "OrgUnit", "name": dept}])); }
        orgs.insert("o0".into(), Value::Object(e));
        return Value::Object(orgs);
    };
    let mut e = orgs[&k].as_object().cloned().unwrap_or_default();
    let mut units = e.get("units").and_then(|u| u.as_array()).cloned().unwrap_or_default();
    let shown = units.first().and_then(|u| u["name"].as_str()).unwrap_or("");
    if dept.is_empty() {
        // only a unit the form showed (it had a name) is removed by emptying the field
        if !shown.is_empty() { units.remove(0); }
    } else if let Some(u) = units.first_mut().and_then(|u| u.as_object_mut()) {
        u.insert("name".into(), json!(dept));
        u.entry("@type").or_insert_with(|| json!("OrgUnit"));
    } else {
        units.insert(0, json!({"@type": "OrgUnit", "name": dept}));
    }
    if units.is_empty() { e.remove("units"); } else { e.insert("units".into(), Value::Array(units)); }
    if name.is_empty() { e.remove("name"); } else { e.insert("name".into(), json!(name)); }
    e.entry("@type").or_insert_with(|| json!("Organization"));
    // nothing left of it: the entry goes
    if !e.contains_key("name") && !e.contains_key("units") { orgs.remove(&k); } else { orgs.insert(k, Value::Object(e)); }
    if orgs.is_empty() { Value::Null } else { Value::Object(orgs) }
}

// ---------------- detail ----------------

/// "12 April 1985", "12 April", "1985"; with the days until the next one when it is a
/// birthday or anniversary.
pub fn pretty_date(d: &Value, today: chrono::NaiveDate) -> (String, Option<i64>) {
    let t = date_text(d);
    let parts: Vec<&str> = t.trim_start_matches("--").split('-').collect();
    let (y, m, dd) = if t.starts_with("--") { (None, parts.first().and_then(|x| x.parse::<u32>().ok()), parts.get(1).and_then(|x| x.parse::<u32>().ok())) }
        else { (parts.first().and_then(|x| x.parse::<i32>().ok()), parts.get(1).and_then(|x| x.parse::<u32>().ok()), parts.get(2).and_then(|x| x.parse::<u32>().ok())) };
    let text = m.and_then(|m| crate::cal_fmt::DateFmt::current().contact_date(y, m, dd)).unwrap_or(t);
    let next = match (m, dd) { (Some(m), Some(d)) => next_occurrence(m, d, today).map(|x| (x - today).num_days()), _ => None };
    (text, next)
}

/// The next time a month and day comes round, today included. 29 February in a common year is
/// 1 March (D-M5-A07; the days until it are never negative). None for a day no year has.
pub fn next_occurrence(month: u32, day: u32, today: chrono::NaiveDate) -> Option<chrono::NaiveDate> {
    use chrono::Datelike;
    // a leap day is at most 8 years away (1896 to 1904 has none in between)
    (today.year()..=today.year() + 8).find_map(|y| {
        let d = chrono::NaiveDate::from_ymd_opt(y, month, day).or_else(|| (month == 2 && day == 29).then(|| chrono::NaiveDate::from_ymd_opt(y, 3, 1)).flatten())?;
        (d >= today).then_some(d)
    })
}

/// One line of the detail card: its section heading, label, value, the action a click takes
/// ("mail", "tel", "url" or none) and a tint ("rose" for a date coming up).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CtLine {
    pub section: String,
    pub label: String,
    pub value: String,
    pub act: String,
    pub tint: String,
}

fn line(section: &str, label: &str, value: &str, act: &str, tint: &str) -> CtLine {
    CtLine { section: section.into(), label: label.into(), value: value.into(), act: act.into(), tint: tint.into() }
}

fn ctx_label(c: &Value) -> &'static str { if c["work"] == true { "Work" } else if c["private"] == true { "Personal" } else { "" } }

pub(crate) fn has_street(address: &Value) -> bool {
    address["street"].as_str().is_some_and(|s| !s.trim().is_empty())
        || address["components"].as_array().into_iter().flatten().any(|part| {
            matches!(part["kind"].as_str(), Some("name" | "building" | "block" | "landmark"))
                && part["value"].as_str().is_some_and(|s| !s.trim().is_empty())
        })
}

/// The same effective address used by the detail card and duplicate merge.
pub(crate) fn address_display(address: &Value) -> String {
    if !has_street(address) {
        if let Some(full) = crate::vcard::formatted_address(address) { return full.to_owned(); }
    }
    let (street, locality, region, postcode, country) = crate::vcard::address_detail_parts(address);
    let city = [postcode, locality].into_iter().filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join(" ");
    [street, city, region, country].into_iter().filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join("\n")
}

pub(crate) fn account_display_value(entry: &Value) -> &str {
    entry["user"].as_str().filter(|value| !value.trim().is_empty())
        .or_else(|| entry["uri"].as_str()).unwrap_or("")
}

pub(crate) fn anniversary_place(entry: &Value) -> String {
    let place = &entry["place"];
    crate::vcard::formatted_address(place).map(str::to_owned).unwrap_or_else(|| address_display(place))
}

pub(crate) fn organization_parts(entry: &Value) -> impl Iterator<Item = &str> {
    entry["name"].as_str().into_iter().chain(entry["units"].as_array().into_iter().flatten()
        .filter_map(|unit| unit["name"].as_str())).filter(|name| !name.trim().is_empty())
}

pub fn detail_lines(c: &Value, today: chrono::NaiveDate) -> Vec<CtLine> {
    let mut v = vec![];
    let lab = |e: &Value, dflt: &str| -> String {
        e["label"].as_str().filter(|l| !l.trim().is_empty()).map(String::from).unwrap_or_else(|| { let l = ctx_label(&e["contexts"]); if l.is_empty() { dflt.into() } else { l.into() } })
    };
    for (_, e) in entries(c, "emails") { v.push(line("EMAIL", &lab(&e, "Email"), e["address"].as_str().unwrap_or(""), "mail", "")); }
    for (_, p) in entries(c, "phones") {
        let f = PHONE_FEATURES.get(phone_kind(&p) as usize).map(|x| x.1).unwrap_or("");
        let l = p["label"].as_str().filter(|l| !l.trim().is_empty()).map(String::from)
            .unwrap_or_else(|| [f, ctx_label(&p["contexts"])].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" · "));
        v.push(line("PHONE", &l, p["number"].as_str().unwrap_or(""), "tel", ""));
    }
    for (_, a) in entries(c, "addresses") {
        v.push(line("ADDRESS", &lab(&a, "Address"), &address_display(&a), "", ""));
    }
    for (_, u) in entries(c, "links") { v.push(line("WEB", &lab(&u, "Website"), u["uri"].as_str().unwrap_or(""), "url", "")); }
    for (_, s) in entries(c, "onlineServices") {
        let val = account_display_value(&s);
        let is_web = s["service"].is_null() && (val.starts_with("http://") || val.starts_with("https://"));
        let l = s["service"].as_str().map(String::from).or_else(|| s["label"].as_str().map(String::from)).unwrap_or_else(|| if is_web { "Website".into() } else { "Account".into() });
        v.push(line(if is_web { "WEB" } else { "MESSAGING & SOCIAL" }, &l, val, if is_web { "url" } else { "" }, ""));
    }
    for (_, a) in entries(c, "anniversaries") {
        let kind = DATE_KINDS.iter().find(|(k, _)| a["kind"] == *k).map(|x| x.1).unwrap_or("Date");
        let (mut text, next) = pretty_date(&a["date"], today);
        let place = anniversary_place(&a);
        if !place.is_empty() { text = if text.is_empty() { place } else { format!("{text}, {place}") }; }
        let soon = a["kind"] != "death" && next.is_some_and(|n| n <= 14);
        v.push(line("DATES", kind, &text, "", if soon { "rose" } else { "" }));
    }
    for (name, r) in entries(c, "relatedTo") {
        let rel = r["relation"].as_object().and_then(|o| o.iter().find(|(_, v)| **v == true).map(|(k, _)| k.clone())).unwrap_or_default();
        let l = RELATIONS.iter().find(|(k, _)| *k == rel).map(|x| x.1.to_string()).unwrap_or_else(|| if rel.is_empty() { "Related".into() } else { rel.clone() });
        v.push(line("RELATED PEOPLE", &l, name.strip_prefix("urn:uuid:").map(|_| "(contact)").unwrap_or(&name), "", ""));
    }
    let nicks: Vec<String> = entries(c, "nicknames").iter().filter_map(|(_, n)| n["name"].as_str().map(String::from)).collect();
    if !nicks.is_empty() { v.push(line("ABOUT", "Nickname", &nicks.join(", "), "", "")); }
    for (_, l) in entries(c, "preferredLanguages") { v.push(line("ABOUT", "Language", l["language"].as_str().unwrap_or(""), "", "")); }
    for (_, n) in entries(c, "notes") { if let Some(t) = n["note"].as_str().filter(|t| !t.trim().is_empty()) { v.push(line("NOTES", "Note", t, "", "")); } }
    v
}

pub fn subtitle(c: &Value) -> String {
    let title = entries(c, "titles").iter().find(|(_, t)| t["kind"].as_str().unwrap_or("title") == "title").and_then(|(_, t)| t["name"].as_str().map(String::from)).unwrap_or_default();
    let role = entries(c, "titles").iter().find(|(_, t)| t["kind"] == "role").and_then(|(_, t)| t["name"].as_str().map(String::from)).unwrap_or_default();
    let org = entries(c, "organizations").first().map(|(_, o)| organization_parts(o).collect::<Vec<_>>().join(", "))
        .unwrap_or_default();
    [title, role, org].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")
}


/// Whether bytes are a picture this app will decode: at most `MAX_IMAGE_BYTES`, and at most
/// `MAX_IMAGE_PIXELS` by the size in its header, which is read before any pixel is allocated
/// (D-M5-03, D-M5-A03: a 100 000 x 100 000 PNG is a few hundred bytes).
pub fn check_image(bytes: &[u8]) -> Result<(), String> {
    check_image_size(bytes, crate::vcard::MAX_IMAGE_PIXELS)
}

fn check_image_size(bytes: &[u8], max_pixels: u64) -> Result<(), String> {
    if bytes.len() > crate::vcard::MAX_IMAGE_BYTES { return Err("That picture is larger than 8 MiB.".into()); }
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e| format!("Not an image: {e}"))?;
    let (w, h) = reader.into_dimensions().map_err(|e| format!("Not an image: {e}"))?;
    if u64::from(w) * u64::from(h) > max_pixels {
        return Err(format!("That picture has too many pixels (more than {} million).", max_pixels / 1_000_000));
    }
    Ok(())
}

/// Decode a picture after `check_image`, with the decoder's own allocation limit as well.
fn load_checked(bytes: &[u8]) -> Result<image::DynamicImage, String> {
    check_image(bytes)?;
    decode_checked(bytes, 512 * 1024 * 1024)
}

fn decode_checked(bytes: &[u8], max_alloc: u64) -> Result<image::DynamicImage, String> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e| format!("Not an image: {e}"))?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(max_alloc);
    reader.limits(limits);
    reader.decode().map_err(|e| format!("Not an image: {e}"))
}

fn decode_image(bytes: &[u8]) -> Option<Raster> {
    let img = load_checked(bytes).ok()?;
    let img = if img.width() > 256 || img.height() > 256 { img.thumbnail(256, 256) } else { img };
    let rgba = img.to_rgba8();
    Some(Raster::new(rgba))
}

const SENDER_PHOTO_MAX_PIXELS: u64 = 16_000_000;
const SENDER_PHOTO_MAX_ALLOC: u64 = 128 * 1024 * 1024;

/// Avatars can decode several photos at once, so use tighter limits than the
/// Contacts view. Fit each photo to the tile before caching it.
pub(crate) fn sender_thumbnail(bytes: &[u8], edge: u32) -> Option<Raster> {
    check_image_size(bytes, SENDER_PHOTO_MAX_PIXELS).ok()?;
    let img = decode_checked(bytes, SENDER_PHOTO_MAX_ALLOC).ok()?;
    // Crop before resizing so a wide or tall photo can't create a large intermediate image.
    let side = img.width().min(img.height());
    let square = image::imageops::crop_imm(&img, (img.width() - side) / 2, (img.height() - side) / 2, side, side);
    Some(Raster::new(image::imageops::resize(&*square, edge, edge, image::imageops::FilterType::Triangle)))
}

pub(crate) fn photo_entry(c: &Value) -> Option<&Value> {
    c["media"].as_object()?.values().find(|x| x["kind"] == "photo")
}

/// The photo's bytes: from its data: URI here, from its blob on the server.
pub(crate) fn photo_media_bytes(c: Option<&Client>, p: &Value) -> Option<Vec<u8>> {
    use base64::Engine;
    if let Some((_, data)) = p["uri"].as_str().and_then(crate::vcard::parse_data_uri) {
        // refused on the text's length, before decoding it (a base64 bomb in a card from a server or a file)
        if !crate::vcard::base64_ok(data.trim()) { return None; }
        return base64::engine::general_purpose::STANDARD.decode(data.trim()).ok();
    }
    let blob = p["blobId"].as_str()?;
    let c = c?;
    let account = p["_acc"].as_str().map(str::to_owned).unwrap_or_else(|| c.account_for(CAP));
    c.download_capped(&account, blob, p["mediaType"].as_str().unwrap_or("image/jpeg"), crate::vcard::MAX_IMAGE_BYTES).ok()
}

fn photo_bytes(c: Option<&Client>, card: &Value) -> Option<Vec<u8>> {
    let mut media = photo_entry(card)?.clone();
    if let Some(account) = card["_acc"].as_str() { media["_acc"] = json!(account); }
    photo_media_bytes(c, &media)
}

/// The chips over a card's detail: its kind when it is not a person, then its categories.
pub fn chips(c: &Value) -> Vec<String> {
    let mut chips = crate::contacts::keywords(c);
    if c["kind"].as_str().is_some_and(|k| k != "individual") { chips.insert(0, match c["kind"].as_str() { Some("org") => "Organisation", Some("group") => "Group", Some(k) => k, None => "" }.to_string()); }
    chips
}


/// A card's photo, decoded and at most 256 px (from its data: URI, or its blob on the server).
pub fn load_photo(client: Option<&Client>, card: &Value) -> Option<Raster> {
    photo_bytes(client, card).and_then(|b| decode_image(&b))
}

/// The form and its entries for a card (None: an empty form for a new contact, with an empty
/// email and an empty mobile phone entry).
pub fn editor_of(card: Option<&Value>) -> (Form, Vec<Field>) {
    let empty = json!({});
    let c = card.unwrap_or(&empty);
    let comp = |kinds: &[&str]| c["name"]["components"].as_array().and_then(|a| a.iter().find(|x| component_kind(x, kinds)))
        .and_then(|x| x["value"].as_str()).unwrap_or("").to_string();
    let mut given = comp(NAME_KINDS[1]);
    let surname = comp(NAME_KINDS[3]);
    // a card with only a full name: it goes into the first-name field
    if given.is_empty() && surname.is_empty() && c["name"]["components"].as_array().is_none_or(|a| a.is_empty()) { given = c["name"]["full"].as_str().unwrap_or("").to_string(); }
    let org = entries(c, "organizations").first().map(|(_, o)| o.clone()).unwrap_or(Value::Null);
    let form = Form {
        prefix: comp(NAME_KINDS[0]),
        given,
        middle: comp(NAME_KINDS[2]),
        surname,
        suffix: comp(NAME_KINDS[4]),
        nickname: entries(c, "nicknames").first().and_then(|(_, n)| n["name"].as_str().map(String::from)).unwrap_or_default(),
        org: org["name"].as_str().unwrap_or("").into(),
        dept: org["units"][0]["name"].as_str().unwrap_or("").into(),
        job_title: entries(c, "titles").iter().find(|(_, t)| t["kind"].as_str().unwrap_or("title") == "title").and_then(|(_, t)| t["name"].as_str().map(String::from)).unwrap_or_default(),
        role: entries(c, "titles").iter().find(|(_, t)| t["kind"] == "role").and_then(|(_, t)| t["name"].as_str().map(String::from)).unwrap_or_default(),
        notes: entries(c, "notes").first().and_then(|(_, n)| n["note"].as_str().map(String::from)).unwrap_or_default(),
        category_changes: vec![],
    };
    let mut fields = fields_of(c);
    if card.is_none() { fields.push(Field { section: "email".into(), ..Default::default() }); fields.push(Field { section: "phone".into(), kind: 1, ..Default::default() }); }
    (form, fields)
}

/// Shrink a picked image to at most 512 px and encode it as JPEG (Bulwark image-shrink).
pub fn shrink_photo(bytes: &[u8]) -> Result<(String, Vec<u8>), String> {
    let img = load_checked(bytes)?;
    let img = if img.width() > 512 || img.height() > 512 { img.thumbnail(512, 512) } else { img };
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img.to_rgb8()).write_to(&mut out, image::ImageFormat::Jpeg).map_err(|e| e.to_string())?;
    Ok(("image/jpeg".into(), out.into_inner()))
}

/// Save the form: the card built from `orig` (None: a new contact, created in `book`, else the
/// default address book) with the photo edit applied (a blob where the server takes one, else
/// inline as a data: URI). The saved card's id.
pub fn save_contact(c: &Client, orig: Option<&Value>, f: &Form, fields: &[Field], photo: &PhotoEdit, book: Option<String>) -> Result<String, String> {
    let mut card = build_card(orig, f, fields)?;
    let has_name = !card["name"].is_null() || !card["organizations"].is_null();
    let has_email = !card["emails"].is_null();
    if !has_name && !has_email { return Err("Add a name, an organisation or an email address.".into()); }
    // media: photo edits; other media kept
    let mut media: Map<String, Value> = orig.and_then(|o| o["media"].as_object().cloned()).unwrap_or_default();
    let photo_key = media.iter().find(|(_, m)| m["kind"] == "photo").map(|(k, _)| k.clone());
    let new_photo = match photo {
        PhotoEdit::Unchanged => None,
        PhotoEdit::Removed => { if let Some(k) = &photo_key { media.remove(k); } None }
        PhotoEdit::New(mime, bytes) => Some((photo_key.clone().unwrap_or_else(|| free_key(&media, "m")), mime.clone(), bytes.clone())),
    };
    let id = orig.and_then(|o| o["id"].as_str()).map(|id| crate::contacts::server_ref(c, id));
    let dest = book.as_deref().map(|id| crate::contacts::server_ref(c, id));
    let acc = id.as_ref().or(dest.as_ref()).map(|(a, _)| a.clone()).unwrap_or_else(|| c.account_for(CAP));
    let book = if id.is_none() {
        Some(crate::contacts::create_book(c, &acc, dest.as_ref().map(|(_, id)| id.as_str()))?)
    } else { None };
    let write = |card: &Map<String, Value>| -> Result<String, String> {
        let r = match &id {
            Some((_, id)) => {
                let mut patch = card.clone();
                patch_contact(orig.expect("an update has an original card"), &mut patch);
                if patch.is_empty() { return Ok(crate::calendar::ns(&c.account_for(CAP), &acc, id)); }
                update_contact(c, &acc, id, orig.expect("an update has an original card"), patch, &f.category_changes)?
            }
            None => {
                let mut cc = card.clone();
                cc.retain(|_, v| !v.is_null());
                cc.insert("@type".into(), json!("Card"));
                cc.insert("version".into(), json!("1.0"));
                cc.insert("uid".into(), json!(new_uid()));
                let Some(b) = &book else { return Err("No address book".into()) };
                cc.insert("addressBookIds".into(), json!({ b: true }));
                c.call(json!([["ContactCard/set", {"accountId": acc, "create": {"c": cc}}, "s"]]))?
            }
        };
        let reply = r.first().ok_or("No response to the contact save.")?;
        if reply[0] == "error" { return Err(crate::jmap::method_error(&reply[1])); }
        for k in ["notCreated", "notUpdated"] {
            if let Some(e) = reply[1][k].as_object().and_then(|m| m.values().next()) {
                let props = e["properties"].as_array().map(|p| p.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(",")).unwrap_or_default();
                return Err(format!("{}{}", crate::jmap::set_error(e), if props.starts_with("media") { "\u{1}media" } else { "" }));
            }
        }
        let raw = reply[1]["created"]["c"]["id"].as_str().or(id.as_ref().map(|(_, id)| id.as_str())).ok_or("No saved contact ID")?;
        Ok(crate::calendar::ns(&c.account_for(CAP), &acc, raw))
    };
    let res = match new_photo {
        None => {
            if matches!(photo, PhotoEdit::Removed) {
                card.insert("media".into(), if media.is_empty() { Value::Null } else { Value::Object(media) });
            }
            write(&card)
        }
        Some((key, mime, bytes)) => {
            use base64::Engine;
            let uri = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&bytes));
            // Stalwart 1.0 keeps photos as blobs; 0.16 refuses blobIds in media: retry inline
            let blob = c.upload_to(&acc, bytes.clone(), &mime).ok().map(|b| b.0);
            let mut with = media.clone();
            let res = match blob {
                Some(b) => {
                    with.insert(key.clone(), json!({"@type": "Media", "kind": "photo", "blobId": b, "mediaType": mime}));
                    card.insert("media".into(), Value::Object(with));
                    write(&card)
                }
                None => Err("\u{1}media".into()),
            };
            match res {
                Err(e) if e.ends_with("\u{1}media") => {
                    media.insert(key, json!({"@type": "Media", "kind": "photo", "uri": uri, "mediaType": mime}));
                    card.insert("media".into(), Value::Object(media));
                    write(&card)
                }
                r => r,
            }
        }
    };
    res.map_err(|e| e.trim_end_matches("\u{1}media").to_string())
}

// ---------------- duplicates ----------------

pub(crate) const TRUSTED_MERGE_BLOCKED: &str = "Cards in Trusted Senders cannot be merged.";

pub fn dupe_groups() -> Vec<Vec<Value>> {
    let mut accounts = std::collections::BTreeMap::<String, Vec<Value>>::new();
    for card in crate::contacts::mergeable_cards() { accounts.entry(crate::contacts::source(&card).into()).or_default().push(card); }
    accounts.into_values().flat_map(|cards| {
        crate::contact_merge::find_groups(&cards).into_iter().map(move |g| g.into_iter().map(|i| cards[i].clone()).collect())
    }).collect()
}

pub fn card_summary(c: &Value) -> Vec<String> {
    let mut bits: Vec<String> = entries(c, "emails").iter().filter_map(|(_, e)| e["address"].as_str().map(String::from)).collect();
    bits.extend(entries(c, "phones").iter().filter_map(|(_, p)| p["number"].as_str().map(String::from)));
    if let Some(u) = c["updated"].as_str().and_then(|s| s.get(..10)) { bits.push(format!("changed {u}")); }
    bits
}

pub struct DuplicateLabel {
    pub name: String,
    pub book: String,
    pub details: Vec<String>,
    pub preferred_name: bool,
}

impl DuplicateLabel {
    pub fn confirmation_line(&self) -> String {
        std::iter::once(&self.name).chain(&self.details).chain([&self.book])
            .map(String::as_str).collect::<Vec<_>>().join(" · ")
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn label_values(card: &Value, map: &str, property: &str) -> Vec<String> {
    card[map].as_object().into_iter().flat_map(|values| values.values())
        .filter_map(|entry| entry[property].as_str()).map(one_line).filter(|s| !s.is_empty()).collect()
}

fn distinguishing_fields(card: &Value) -> Vec<(String, String)> {
    let mut fields = Vec::new();
    for (label, map, property) in [
        ("Phone", "phones", "number"), ("Nickname", "nicknames", "name"),
        ("Email address", "emails", "address"), ("Organisation", "organizations", "name"),
        ("Title", "titles", "name"),
    ] {
        let mut values = label_values(card, map, property);
        values.sort();
        values.dedup();
        if !values.is_empty() { fields.push((label.into(), values.join(", "))); }
    }
    let subtitle = subtitle(card);
    if !subtitle.is_empty() { fields.push(("Work details".into(), one_line(&subtitle))); }
    let chips = chips(card);
    if !chips.is_empty() { fields.push(("Contact tags".into(), chips.join(", "))); }
    if crate::contacts::is_favourite(card) { fields.push(("Favourite".into(), "Yes".into())); }
    let today = chrono::Local::now().date_naive();
    let mut details = std::collections::BTreeMap::<String, Vec<String>>::new();
    for line in detail_lines(card, today) {
        let value = one_line(&line.value);
        if !value.is_empty() {
            let label = if line.label.is_empty() { line.section.to_lowercase() } else { line.label };
            details.entry(label).or_default().push(value);
        }
    }
    for (label, mut values) in details {
        if fields.iter().any(|(existing, _)| *existing == label) { continue; }
        values.sort();
        values.dedup();
        fields.push((label, values.join(", ")));
    }
    fields
}

/// Give each candidate an identifiable label, even for records that share a name, email
/// and address book. Prefer contact data that the user can recognize.
pub fn duplicate_labels(cards: &[Value]) -> Vec<DuplicateLabel> {
    use std::collections::{BTreeSet, HashMap};
    let mut labels: Vec<_> = cards.iter().map(|card| {
        let name = one_line(&crate::contact_merge::review_name(card));
        let books: Vec<_> = card["addressBookIds"].as_object().into_iter().flatten()
            .filter(|(_, on)| **on == true).map(|(id, _)| crate::contacts::book_info(id)
                .map(|(name, _)| one_line(&name)).unwrap_or_else(|| "Unknown address book".into())).collect();
        let book = if books.is_empty() { "No address book".into() } else { books.join(", ") };
        DuplicateLabel { name, book, details: vec![], preferred_name: false }
    }).collect();
    let mut names: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, label) in labels.iter().enumerate() {
        names.entry(label.name.to_lowercase()).or_default().push(i);
    }
    for coincident in names.values().filter(|group| group.len() > 1) {
        let named: Vec<_> = coincident.iter().map(|&i| &cards[i]).collect();
        if let Some((roles, preferred)) = crate::contact_merge::distinguish_name_roles(&named) {
            for (pos, (&i, roles)) in coincident.iter().zip(roles).enumerate() {
                labels[i].details.push(one_line(&roles));
                labels[i].preferred_name = preferred == Some(pos);
            }
        }
    }
    let emails: Vec<_> = cards.iter().map(|card| label_values(card, "emails", "address")).collect();
    let mut frequency = HashMap::new();
    for (label, emails) in labels.iter().zip(&emails) {
        for email in emails.iter().map(|email| email.to_lowercase()).collect::<BTreeSet<_>>() {
            *frequency.entry((label.name.to_lowercase(), email)).or_insert(0) += 1;
        }
    }
    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, (label, emails)) in labels.iter_mut().zip(&emails).enumerate() {
        let name = label.name.to_lowercase();
        let email = emails.iter().find(|email| frequency[&(name.clone(), email.to_lowercase())] == 1)
            .or_else(|| emails.first());
        label.details.extend(email.filter(|email| **email != label.name).cloned());
        groups.entry(label.confirmation_line()).or_default().push(i);
    }
    for collided in groups.into_values().filter(|group| group.len() > 1) {
        let fields: HashMap<_, _> = collided.iter().map(|&i| (i, distinguishing_fields(&cards[i]))).collect();
        let mut keys = Vec::new();
        for i in &collided {
            for (key, _) in &fields[i] {
                if !keys.contains(&key.as_str()) { keys.push(key.as_str()); }
            }
        }
        let mut pending = vec![collided];
        while let Some(group) = pending.pop() {
            let different = keys.iter().find_map(|&key| {
                let mut values: HashMap<Option<&str>, Vec<usize>> = HashMap::new();
                for &i in &group {
                    let value = fields[&i].iter().find(|(label, _)| label == key).map(|(_, value)| value.as_str());
                    values.entry(value).or_default().push(i);
                }
                (values.len() > 1).then_some((key, values))
            });
            if let Some((key, values)) = different {
                for (value, subgroup) in values {
                    let shown = match value {
                        Some(value) if key == "Phone" || key == "Organisation" => value.to_owned(),
                        Some(value) => format!("{key}: {value}"),
                        None => format!("No {}", key.to_lowercase()),
                    };
                    for &i in &subgroup { labels[i].details.push(shown.clone()); }
                    if subgroup.len() > 1 { pending.push(subgroup); }
                }
            } else {
                for i in group { labels[i].details.push(format!("Card {}", cards[i]["id"].as_str().unwrap_or_default())); }
            }
        }
    }
    labels
}

pub fn dupe_ids() -> std::collections::HashSet<String> {
    dupe_groups().into_iter().flatten().filter_map(|c| c["id"].as_str().map(String::from)).collect()
}

/// Keep a group-referenced card when there is exactly one, minimizing membership edits.
fn merge_survivor(cards: &[Value], inventory: &[Value]) -> Result<usize, String> {
    let mut referenced = cards.iter().enumerate().filter(|(_, card)| {
        inventory.iter().any(|group| crate::contacts::is_member(group, card))
    });
    referenced.next().filter(|_| referenced.next().is_none()).map(|(i, _)| i)
        .or_else(|| crate::contact_merge::survivor_index(cards))
        .ok_or_else(|| CONTACT_CHANGED.into())
}

pub fn merge_plan(cards: &[Value], groups: &[Value], name_from: Option<&str>) -> Result<Option<(Map<String, Value>, Vec<Value>)>, String> {
    if cards.len() < 2 { return Ok(None); }
    let keep = merge_survivor(cards, groups)?;
    let plan = merge_fields(cards, keep, name_from)?;
    let mut update = Map::new();
    if !plan.patch.is_empty() { update.insert(cards[keep]["id"].as_str().ok_or(CONTACT_CHANGED)?.into(), Value::Object(plan.patch)); }
    Ok(Some((update, plan.others.iter().map(|o| o["id"].clone()).collect())))
}

fn merge_fields(cards: &[Value], keep: usize, name_from: Option<&str>) -> Result<crate::contact_merge::MergePlan, String> {
    let keep_id = cards[keep]["id"].as_str().ok_or(CONTACT_CHANGED)?;
    let mut plan = crate::contact_merge::plan_keeping(cards, Some(keep_id)).ok_or(CONTACT_CHANGED)?;
    if let Some(field) = &plan.conflict {
        return Err(format!("Conflicting {field} values cannot share one card."));
    }
    if let Some(id) = name_from {
        let card = cards.iter().find(|card| card["id"] == id && crate::contact_merge::has_name(card))
            .ok_or(CONTACT_CHANGED)?;
        let selected = crate::contact_merge::selected_name(card, cards)
            .ok_or("Conflicting name details cannot share one card.")?;
        if selected == plan.keep["name"] { plan.patch.remove("name"); }
        else { plan.patch.insert("name".into(), selected); }
    } else if crate::contact_merge::conflicting_names(cards) {
        return Err("Choose which name to keep before merging.".into());
    }
    Ok(plan)
}

pub(crate) struct ContactMerge {
    pub keep: usize,
    pub update: Map<String, Value>,
    pub destroy: Vec<Value>,
}

pub(crate) fn merge_with_references(cards: &[Value], inventory: &[Value], name_from: Option<&str>) -> Result<ContactMerge, String> {
    let keep = merge_survivor(cards, inventory)?;
    let plan = merge_fields(cards, keep, name_from)?;
    let destroy: Vec<_> = plan.others.iter().map(|card| card["id"].clone()).collect();
    let mut update = Map::new();
    let mut kept_patch = plan.patch;
    kept_patch.extend(crate::contact_merge::reference_patch(&plan.result, &plan.keep, &plan.others)?);
    if !kept_patch.is_empty() {
        update.insert(plan.keep["id"].as_str().ok_or(CONTACT_CHANGED)?.to_owned(), Value::Object(kept_patch));
    }
    for card in inventory {
        if card["id"] == plan.keep["id"] || destroy.contains(&card["id"]) { continue; }
        let patch = crate::contact_merge::reference_patch(card, &plan.keep, &plan.others)?;
        if !patch.is_empty() { update.insert(card["id"].as_str().ok_or(CONTACT_CHANGED)?.to_owned(), Value::Object(patch)); }
    }
    Ok(ContactMerge { keep, update, destroy })
}

fn merge_inventory(c: &Client, account: &str) -> Result<Vec<Value>, String> {
    let inventory = c.query_all("ContactCard/query", account, json!({}))?;
    let entries = c.get_all("ContactCard/get", account, &inventory, Some(&json!(["id","uid","kind","members","relatedTo","localizations"])))?;
    let received: std::collections::HashSet<_> = entries.iter().map(|card| &card["id"]).collect();
    if received.len() != inventory.len() || inventory.iter().any(|id| !received.contains(id)) {
        return Err("Could not verify contact references.".into());
    }
    Ok(entries)
}

/// Preflight each set independently using the same planner as the apply step.
pub fn review_merges(client: Option<&Client>, sets: &[(&[Value], Option<&str>)], demo: &[Value]) -> Vec<Result<usize, String>> {
    let mut by_account = std::collections::HashMap::new();
    sets.iter().map(|&(cards, name)| {
        if cards.iter().any(crate::contacts::in_trusted_senders_book) { return Err(TRUSTED_MERGE_BLOCKED.into()); }
        let Some(client) = client else { return merge_with_references(cards, demo, name).map(|plan| plan.keep); };
        let (account, ids) = merge_ids(client, cards)?;
        let inventory = by_account.entry(account.clone()).or_insert_with(|| merge_inventory(client, &account));
        let inventory = inventory.as_ref().map_err(Clone::clone)?;
        let fresh = merge_cards(client, &account, &ids, cards)?;
        let name = name.map(|id| crate::contacts::server_ref(client, id).1);
        let plan = merge_with_references(&fresh, inventory, name.as_deref())?;
        verify_merge_books(client, cards, &fresh, plan.keep)?;
        check_merge_size(client, &plan)?;
        Ok(plan.keep)
    }).collect()
}

/// The outcome named in the dialog. It pins the surviving ID and the book memberships
/// the operation will retain or remove.
#[derive(Clone, Debug, PartialEq)]
pub struct MergeBooks {
    pub keep_id: String,
    pub memberships: Vec<Value>,
}

impl MergeBooks {
    pub fn new(cards: &[Value], keep: usize) -> Result<Self, String> {
        let keep_id = cards[keep]["id"].as_str().ok_or(CONTACT_CHANGED)?.to_owned();
        let memberships = cards.iter().map(|card| card["addressBookIds"].clone()).collect();
        Ok(Self { keep_id, memberships })
    }

    pub fn agrees(&self, cards: &[Value], keep: usize) -> bool {
        self.keep_id == cards[keep]["id"].as_str().unwrap_or_default()
            && cards.len() == self.memberships.len()
            && cards.iter().zip(&self.memberships).all(|(card, books)| card["addressBookIds"] == *books)
    }
}

fn merge_ids(c: &Client, cards: &[Value]) -> Result<(String, Vec<Value>), String> {
    let first = cards.first().and_then(|card| card["id"].as_str()).ok_or(CONTACT_CHANGED)?;
    let (acc, _) = crate::contacts::server_ref(c, first);
    let ids: Vec<_> = cards.iter().map(|card| {
        let id = card["id"].as_str().ok_or("Missing contact ID.")?;
        let (account, id) = crate::contacts::server_ref(c, id);
        if account != acc { return Err("Contacts from different accounts cannot be merged."); }
        Ok(json!(id))
    }).collect::<Result<_, _>>()?;
    Ok((acc, ids))
}

fn merge_cards(c: &Client, acc: &str, ids: &[Value], cards: &[Value]) -> Result<Vec<Value>, String> {
    let fresh = c.get_all("ContactCard/get", acc, ids, None)?;
    let fresh: Vec<_> = ids.iter().map(|id| {
        fresh.iter().find(|card| card["id"] == *id && !crate::contacts::is_group(card)).cloned().ok_or(CONTACT_CHANGED)
    }).collect::<Result<_, _>>()?;
    if fresh.iter().zip(cards).any(|(live, reviewed)| {
        ["name", "emails", "phones"].iter().any(|field| live[*field] != reviewed[*field])
    }) { return Err(CONTACT_CHANGED.into()); }
    Ok(fresh)
}

fn verify_merge_books(c: &Client, cards: &[Value], fresh: &[Value], keep: usize) -> Result<(), String> {
    if !cards.iter().zip(fresh).all(|(known, live)| {
        let ids = known["addressBookIds"].as_object().map(|known| {
            known.iter().map(|(id, value)| (crate::contacts::server_ref(c, id).1, value.clone())).collect::<Map<_, _>>()
        });
        Value::from(ids) == live["addressBookIds"]
    }) || fresh[keep]["id"] != crate::contacts::server_ref(c, cards[keep]["id"].as_str().ok_or(CONTACT_CHANGED)?).1 {
        return Err(CONTACT_CHANGED.into());
    }
    Ok(())
}

fn check_merge_size(c: &Client, plan: &ContactMerge) -> Result<(), String> {
    if plan.destroy.len() > c.max_set() { return Err("Too many cards to delete in one request. Select fewer cards.".into()); }
    Ok(())
}

/// Reread the selected cards and references under the state guard. Save all
/// reference changes before attempting to delete any of their old targets.
pub fn merge_reviewed(c: &Client, cards: &[Value], name_from: Option<&str>, books: Option<&MergeBooks>) -> Result<(), String> {
    if cards.len() < 2 { return Ok(()); }
    if cards.iter().any(crate::contacts::in_trusted_senders_book) { return Err(TRUSTED_MERGE_BLOCKED.into()); }
    let (acc, ids) = merge_ids(c, cards)?;
    let mut state = crate::livesync::state_of(c, "ContactCard", &acc).ok_or("Could not verify contact references.")?;
    let inventory = merge_inventory(c, &acc)?;
    let fresh = merge_cards(c, &acc, &ids, cards)?;
    let name_from = name_from.map(|id| crate::contacts::server_ref(c, id).1);
    let plan = merge_with_references(&fresh, &inventory, name_from.as_deref())?;
    if let Some(books) = books {
        if !books.agrees(cards, plan.keep) { return Err(CONTACT_CHANGED.into()); }
        verify_merge_books(c, cards, &fresh, plan.keep)?;
    }
    check_merge_size(c, &plan)?;

    let set = |mut args: Value, failure: &str| -> Result<Value, String> {
        args["accountId"] = json!(acc);
        let reply = c.call(json!([["ContactCard/set", args, "m"]]))?;
        let result = reply.first().filter(|r| r[0] == "ContactCard/set").ok_or_else(|| {
            reply.first().filter(|r| r[0] == "error").map_or_else(|| "Could not verify the contact merge.".into(), |r| crate::jmap::method_error(&r[1]))
        })?;
        if let Some(e) = result[1][failure].as_object().and_then(|m| m.values().next()) { return Err(crate::jmap::set_error(e)); }
        Ok(result[1].clone())
    };
    let updates: Vec<_> = plan.update.into_iter().collect();
    for chunk in updates.chunks(c.max_set()) {
        let update: Map<_, _> = chunk.iter().cloned().collect();
        let saved = set(json!({"ifInState":state,"update":update}), "notUpdated")?;
        if !update.keys().all(|id| saved["updated"].get(id).is_some()) {
            return Err("Could not verify the saved contacts and references.".into());
        }
        state = saved["newState"].as_str().ok_or("Could not verify the saved contact state.")?.to_owned();
    }
    let result = set(json!({"ifInState":state,"destroy":plan.destroy}), "notDestroyed")?;
    if !plan.destroy.iter().all(|id| result["destroyed"].as_array().is_some_and(|ids| ids.contains(id))) {
        return Err("Could not verify removal of the duplicate contacts.".into());
    }
    Ok(())
}

#[cfg(test)]
pub fn merge(c: &Client, cards: &[Value]) -> Result<(), String> {
    merge_reviewed(c, cards, None, None)
}

// ---------------- import / export ----------------

/// A file's bytes, read only when it is at most `cap` bytes (by its size on disk, and again on
/// what was read): Ok(None) for a file that cannot be opened, Err for one above the cap.
fn read_capped(path: &std::path::Path, cap: usize) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read;
    let too_big = || format!("\"{}\" is larger than the limit ({} MiB).", path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), cap / (1024 * 1024));
    let Ok((f, meta)) = crate::local_file::open(path) else { return Ok(None) };
    if meta.len() > cap as u64 { return Err(too_big()); }
    let mut buf = vec![];
    // never read past the cap + 1, whatever the file grows to
    if f.take(cap as u64 + 1).read_to_end(&mut buf).is_err() { return Ok(None); }
    if buf.len() > cap { return Err(too_big()); }
    Ok(Some(buf))
}

/// The file name offered by the save picker for one exported contact (D-M5-18): letters, digits,
/// spaces and hyphens only, no leading or trailing dot, space or underscore, no Windows device
/// name, at most 80 characters; the picker still decides the folder.
pub fn export_file_name(display_name: &str) -> String {
    let cleaned: String = display_name.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { '_' }).take(80).collect();
    let mut stem = cleaned.trim_matches(|c: char| c == ' ' || c == '.' || c == '_').to_string();
    if stem.is_empty() { stem = "contact".into(); }
    // "CON.vcf", "nul.vcf", "COM1.vcf" name devices on Windows
    let up = stem.to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&up.as_str())
        || ((up.starts_with("COM") || up.starts_with("LPT")) && up.len() == 4 && up.as_bytes()[3].is_ascii_digit());
    if reserved { stem.insert(0, '_'); }
    format!("{stem}.vcf")
}

/// vCard files read for import: the cards (at most `MAX_CARDS`), the indexes of those already
/// in the address books, and the summary line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportPlan {
    pub cards: Vec<Value>,
    pub dupes: Vec<usize>,
    pub summary: String,
}

/// Read vCard files for import; Err with the message to show when none holds a contact.
pub fn read_import(files: &[std::path::PathBuf]) -> Result<ImportPlan, String> {
    let mut cards = vec![];
    let mut names = vec![];
    let mut notes: Vec<String> = vec![];
    for f in files {
        // at most 4 bytes a character: a bigger file is above the limit whatever it holds
        let bytes = match read_capped(f, crate::vcard::MAX_FILE_CHARS * 4) {
            Ok(Some(b)) => b,
            Ok(None) => continue,
            Err(_) => { notes.push(crate::vcard::ParseReport { file_too_large: true, ..Default::default() }.note()); continue }
        };
        let text = String::from_utf8_lossy(&bytes);
        let (got, rep) = crate::vcard::parse_report(&text);
        cards.extend(got.into_iter().filter(|card| !crate::contacts::is_group(card)));
        let note = rep.note();
        if !note.is_empty() { notes.push(note); }
        names.push(f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
    }
    notes.dedup();
    if cards.is_empty() {
        return Err(if notes.is_empty() { "No contacts found in that file. Pick a .vcf (vCard) file.".to_string() } else { notes.join(" ") });
    }
    // all the files together stay within the card limit too
    if cards.len() > crate::vcard::MAX_CARDS { cards.truncate(crate::vcard::MAX_CARDS); notes.push(format!("Only the first {} contacts were read.", crate::vcard::MAX_CARDS)); }
    let account = crate::contacts::account().unwrap_or_default();
    let existing: Vec<_> = crate::contacts::regular_cards().into_iter().filter(|c| crate::contacts::source(c) == account).collect();
    let dupes = crate::vcard::detect_duplicates(&existing, &cards);
    let n = cards.len();
    let note = if notes.is_empty() { String::new() } else { format!(" {}", notes.join(" ")) };
    let summary = format!("{n} contact{} in {}.{note}", if n == 1 { "" } else { "s" }, names.join(", "));
    Ok(ImportPlan { cards, dupes, summary })
}

/// The cards to create: duplicates left out when asked, every card in `book`, a uid for
/// each, and ids gone.
pub fn import_batch(cards: &[Value], dupes: &[usize], skip: bool, book: &str) -> Vec<Value> {
    cards.iter().enumerate().filter(|(i, card)| !crate::contacts::is_group(card) && !(skip && dupes.contains(i))).map(|(_, c)| {
        let mut c = c.clone();
        let o = c.as_object_mut().unwrap();
        if let Some(keywords) = o.get_mut("keywords").and_then(Value::as_object_mut) {
            crate::contacts::deduplicate_category_keys(keywords);
        }
        o.remove("id");
        o.insert("addressBookIds".into(), json!({ book: true }));
        if !o.contains_key("uid") { o.insert("uid".into(), json!(new_uid())); }
        c
    }).collect()
}

/// Create the imported cards in `book`, in chunks: (created, the
/// errors of those refused).
pub fn import_cards(c: &Client, cards: &[Value], dupes: &[usize], skip: bool, book: &str) -> Result<(usize, Vec<String>), String> {
    let (acc, book) = crate::contacts::server_ref(c, book);
    let book = crate::contacts::create_book(c, &acc, Some(&book))?;
    let batch = import_batch(cards, dupes, skip, &book);
    let (mut ok, mut bad) = (0, vec![]);
    for chunk in batch.chunks(c.max_set().min(100)) {
        let create: Map<String, Value> = chunk.iter().enumerate().map(|(i, x)| (format!("i{i}"), x.clone())).collect();
        let r = c.call(json!([["ContactCard/set", {"accountId": acc, "create": create}, "s"]]))?;
        if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
        ok += r[0][1]["created"].as_object().map(|m| m.len()).unwrap_or(0);
        if let Some(m) = r[0][1]["notCreated"].as_object() { bad.extend(m.values().map(crate::jmap::set_error)); }
    }
    Ok((ok, bad))
}

/// The message after an import.
pub fn import_message(res: &Result<(usize, Vec<String>), String>, book: &str) -> String {
    match res {
        Ok((n, bad)) if bad.is_empty() => format!("Imported {n} contact{} into {book}", if *n == 1 { "" } else { "s" }),
        Ok((n, bad)) => format!("Imported {n} into {book}; {} not imported: {}", bad.len(), bad.first().cloned().unwrap_or_default()),
        Err(e) => format!("Import into {book} failed: {e}"),
    }
}

/// Blob photos turned into data: URIs so the vCard carries the bytes (Bulwark
/// inlineContactMediaForExport); a photo that cannot be downloaded is left out.
fn inline_media(c: &Client, cards: &mut [Value]) {
    use base64::Engine;
    for card in cards.iter_mut() {
        let acc = card["_acc"].as_str().map(str::to_owned).unwrap_or_else(|| c.account_for(CAP));
        let Some(m) = card["media"].as_object_mut() else { continue };
        let keys: Vec<String> = m.keys().cloned().collect();
        for k in keys {
            let e = m[&k].clone();
            if e["uri"].is_string() { continue; }
            let Some(b) = e["blobId"].as_str() else { continue };
            let mt = e["mediaType"].as_str().unwrap_or("image/jpeg").to_string();
            match c.download_from(&acc, b, "photo", &mt) {
                Ok(bytes) if bytes.len() > crate::vcard::MAX_IMAGE_BYTES => { m.remove(&k); }
                Ok(bytes) => { m[&k] = json!({"kind": e["kind"], "mediaType": mt, "uri": format!("data:{mt};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))}); }
                Err(_) => { m.remove(&k); }
            }
        }
    }
}

/// Write cards to a vCard file, blob photos inlined; the number written.
pub fn write_vcards(c: Option<&Client>, mut cards: Vec<Value>, path: &std::path::Path) -> Result<usize, String> {
    if cards.is_empty() { return Err("No contacts to export".into()); }
    if let Some(c) = c { inline_media(c, &mut cards); }
    std::fs::write(path, crate::vcard::generate(&cards)).map_err(|e| format!("Export failed: {e}"))?;
    Ok(cards.len())
}

/// The individual contacts in the current view.
pub fn export_cards() -> Vec<Value> { crate::contacts::shown_cards() }

// The server directory browser (RFC 9670 principals) was removed: it was cut (parity N-002).
// Restore it from b726ca48 (see docs/ARCHIVE.md, "R. Contacts directory").

#[cfg(test)]
mod tests {
    use super::*;

    fn card() -> Value {
        json!({"id": "c1", "name": {"components": [{"kind": "given", "value": "Ada"}, {"kind": "surname", "value": "Lovelace"}, {"kind": "surname2", "value": "Byron"}], "full": "Ada Lovelace"},
            "emails": {"e0": {"address": "ada@x.org", "contexts": {"work": true}, "pref": 1}, "e1": {"address": "ada@home.org", "label": "Old", "x-custom": 7}},
            "phones": {"p0": {"number": "+44 1", "features": {"mobile": true}, "contexts": {"private": true}}},
            "addresses": {"a0": {"components": [{"kind": "name", "value": "1 St James"}, {"kind": "locality", "value": "London"}], "countryCode": "GB"}},
            "anniversaries": {"a0": {"kind": "birth", "date": {"year": 1815, "month": 12, "day": 10}}},
            "relatedTo": {"Charles Babbage": {"relation": {"colleague": true}}},
            "titles": {"t0": {"name": "Countess", "kind": "title"}}, "organizations": {"o0": {"name": "Analytical Engines", "units": [{"name": "R&D"}]}},
            "notes": {"n0": {"note": "First programmer"}}, "nicknames": {"k0": {"name": "Enchantress"}}})
    }

    #[test]
    fn fields_round_trip_keeps_unknown_properties() {
        let c = card();
        let fields = fields_of(&c);
        assert_eq!(fields.iter().filter(|f| f.section == "email").count(), 2);
        let e1 = fields.iter().find(|f| f.key.as_deref() == Some("e1")).unwrap();
        assert_eq!(e1.label.as_deref(), Some("Old"));
        assert_eq!(e1.kind, 3);
        assert_eq!(fields.iter().find(|f| f.section == "phone").unwrap().kind, 1);
        assert_eq!(fields.iter().find(|f| f.section == "phone").unwrap().kind2, 1);
        assert_eq!(fields.iter().find(|f| f.section == "date").unwrap().a, "1815-12-10");
        let form = Form { given: "Ada".into(), surname: "Lovelace".into(), org: "Analytical Engines".into(), dept: "R&D".into(), job_title: "Countess".into(), notes: "First programmer".into(), nickname: "Enchantress".into(), ..Default::default() };
        let out = build_card(Some(&c), &form, &fields).unwrap();
        assert_eq!(out["emails"]["e0"]["pref"], 1);
        assert_eq!(out["emails"]["e1"]["x-custom"], 7);
        assert_eq!(out["emails"]["e1"]["label"], "Old");
        assert_eq!(out["emails"]["e0"]["contexts"]["work"], true);
        assert_eq!(out["phones"]["p0"]["features"]["mobile"], true);
        assert_eq!(out["addresses"]["a0"]["countryCode"], "GB");
        assert_eq!(out["anniversaries"]["a0"]["date"]["year"], 1815);
        // surname2 survives the name rebuild
        assert!(out["name"]["components"].as_array().unwrap().iter().any(|x| x["kind"] == "surname2"));
        assert_eq!(out["name"]["full"], "Ada Lovelace");
        assert_eq!(out["organizations"]["o0"]["units"][0]["name"], "R&D");
    }

    #[test]
    fn editing_a_note_leaves_related_people_and_name_untouched() {
        let original = json!({
            "name":{"@type":"Name","full":"Ada Example","sortAs":{"surname":"Example"}},
            "relatedTo":{
                "Keep Me":{"@type":"Relation","relation":{"colleague":true,"friend":true},"extra":17},
                "https://example.test/edit":{"@type":"Relation","relation":{"parent":true,"kin":true}}
            }
        });
        let (mut form, fields) = editor_of(Some(&original));
        form.notes = "Updated note".into();
        let mut patch = build_card(Some(&original), &form, &fields).unwrap();
        patch_contact(&original, &mut patch);
        assert!(patch.get("name").is_none());
        assert!(patch.keys().all(|key| !key.starts_with("relatedTo")));
        assert!(patch.get("notes").is_some());
    }

    #[test]
    fn changing_a_structured_address_discards_both_old_formatted_values() {
        let original = json!({"addresses":{"postal":{
            "street":"Old Road","locality":"Paris","full":"Old Road, Paris",
            "fullAddress":"Old Road, Paris","label":"Home"
        }}});
        let (form, mut fields) = editor_of(Some(&original));
        fields.iter_mut().find(|f| f.section == "address").unwrap().a = "New Road".into();
        let mut patch = build_card(Some(&original), &form, &fields).unwrap();
        patch_contact(&original, &mut patch);
        assert_eq!(Value::Object(patch), json!({
            "addresses/postal/street":"New Road","addresses/postal/full":null,"addresses/postal/fullAddress":null
        }));
    }

    #[test]
    fn details_and_vcard_keep_formatted_street_with_structured_city() {
        let contact = json!({"addresses":{"a":{"full":"18 Old Road, Paris", "locality":"Paris"}}});
        let rows = detail_lines(&contact, chrono::NaiveDate::from_ymd_opt(2026, 12, 5).unwrap());
        assert_eq!(rows.iter().find(|r| r.section == "ADDRESS").unwrap().value, "18 Old Road, Paris");
        let card = crate::vcard::generate(&[contact]);
        assert!(card.contains("18 Old Road\\, Paris;Paris"), "{card}");
    }

    #[test]
    fn editing_locality_keeps_the_only_copy_of_the_street_in_full() {
        let original = json!({"addresses":{"postal":{
            "locality":"Paris","full":"14 Old Road, Paris","fullAddress":"14 Old Road, Paris"
        }}});
        let (form, mut fields) = editor_of(Some(&original));
        fields.iter_mut().find(|f| f.section == "address").unwrap().b = "Lyon".into();
        let mut patch = build_card(Some(&original), &form, &fields).unwrap();
        patch_contact(&original, &mut patch);
        assert_eq!(Value::Object(patch), json!({"addresses/postal/locality":"Lyon"}));
    }

    #[test]
    fn renaming_a_contact_clears_the_old_sort_as() {
        let original = json!({"name":{"full":"Ada Example","components":[
            {"kind":"given","value":"Ada"},{"kind":"surname","value":"Example"}
        ],"sortAs":{"surname":"Example"}}});
        let (mut form, fields) = editor_of(Some(&original));
        form.surname = "Updated".into();
        let mut patch = build_card(Some(&original), &form, &fields).unwrap();
        patch_contact(&original, &mut patch);
        assert_eq!(patch["name/full"], "Ada Updated");
        assert_eq!(patch.get("name/sortAs"), Some(&Value::Null));
    }

    #[test]
    fn structured_edits_keep_original_components_and_patch_only_edited_properties() {
        let original = json!({
            "name":{"full":"Lovelace, Ada","isOrdered":true,"sortAs":{"surname":"Lovelace"},"components":[
                {"kind":"surname","value":"Lovelace","phonetic":"lʌvleɪs"},
                {"kind":"separator","value":", "},
                {"kind":"given","value":"Ada"}]},
            "addresses":{"a":{"isOrdered":true,"label":"Home","components":[
                {"kind":"number","value":"12"},{"kind":"name","value":"Main St"},
                {"kind":"apartment","value":"4B"},{"kind":"locality","value":"London"}]}},
            "phones":{"p/1":{"number":"5550100","label":"Desk","features":{"voice":true,"mobile":true}}}
        });
        let (mut form, mut fields) = editor_of(Some(&original));
        form.given = "Augusta".into();
        fields.iter_mut().find(|f| f.section == "address").unwrap().b = "Paris".into();
        fields.iter_mut().find(|f| f.section == "phone").unwrap().a = "5550101".into();
        let mut edited = build_card(Some(&original), &form, &fields).unwrap();
        let name = &edited["name"]["components"].as_array().unwrap();
        assert_eq!(name[..2], original["name"]["components"].as_array().unwrap()[..2]);
        assert_eq!(name[2]["value"], "Augusta");
        assert_eq!(edited["name"]["full"], "Lovelace, Augusta");
        let address = &edited["addresses"]["a"]["components"].as_array().unwrap();
        assert_eq!(address[..3], original["addresses"]["a"]["components"].as_array().unwrap()[..3]);
        assert_eq!(address[3]["value"], "Paris");
        let addresses = edited["addresses"]["a"]["components"].clone();
        let name = edited["name"]["components"].clone();
        patch_contact(&original, &mut edited);
        assert_eq!(Value::Object(edited), json!({
            "addresses/a/components": addresses,
            "name/components": name,
            "name/full": "Lovelace, Augusta",
            "name/sortAs": null,
            "phones/p~11/number": "5550101"
        }));
    }

    #[test]
    fn a_city_added_to_a_full_only_address_keeps_the_displayed_street() {
        let original = json!({"name":{"full":"Ada"}, "addresses":{"home":{"full":"12 Example St, Apt 4"}}});
        let (form, mut fields) = editor_of(Some(&original));
        let address = fields.iter_mut().find(|f| f.section == "address").unwrap();
        assert_eq!(address.a, "12 Example St, Apt 4");
        address.b = "Paris".into();
        let edited = build_card(Some(&original), &form, &fields).unwrap();
        let (street, city, ..) = crate::vcard::address_parts(&edited["addresses"]["home"]);
        assert_eq!((street.as_str(), city.as_str()), ("12 Example St, Apt 4", "Paris"));
    }

    #[test]
    fn a_full_only_address_survives_whitespace_or_an_empty_street() {
        let original = json!({"addresses":{"home":{"full":"  12 Example St  "}}});
        let (form, mut fields) = editor_of(Some(&original));
        for (street, expected) in [
            ("12 Example St", original["addresses"]["home"].clone()),
            (" ", original["addresses"]["home"].clone()),
            ("  14 Example St  ", json!({"components":[{"@type":"AddressComponent","kind":"name","value":"14 Example St"}]})),
        ] {
            fields.iter_mut().find(|f| f.section == "address").unwrap().a = street.into();
            let edited = build_card(Some(&original), &form, &fields).unwrap();
            assert_eq!(edited["addresses"]["home"], expected, "{street:?}");
        }
    }

    #[test]
    fn street_edits_preserve_other_components_and_keep_a_partially_empty_address() {
        let original = json!({"id":"card","addresses":{"home":{"components":[
            {"kind":"postOfficeBox","value":"Box 2"},
            {"kind":"name","value":"Old Street","phonetic":"old"},
            {"kind":"number","value":"12"},
            {"kind":"extension","value":"Unit A"}
        ]}}});
        let (form, mut fields) = editor_of(Some(&original));
        let address = fields.iter_mut().find(|field| field.section == "address").unwrap();
        assert_eq!(address.a, "Old Street");
        address.a = "New Street".into();
        let edited = build_card(Some(&original), &form, &fields).unwrap();
        let mut expected = original["addresses"]["home"]["components"].clone();
        expected[1]["value"] = json!("New Street");
        assert_eq!(edited["addresses"]["home"]["components"], expected);

        fields.iter_mut().find(|field| field.section == "address").unwrap().a.clear();
        let edited = build_card(Some(&original), &form, &fields).unwrap();
        expected.as_array_mut().unwrap().remove(1);
        assert_eq!(edited["addresses"]["home"]["components"], expected);

        let just_street = json!({"addresses":{"home":{"components":[{"kind":"name","value":"One street"}]}}});
        let (form, mut fields) = editor_of(Some(&just_street));
        fields.iter_mut().find(|field| field.section == "address").unwrap().a.clear();
        assert_eq!(build_card(Some(&just_street), &form, &fields).unwrap()["addresses"], Value::Null);
    }

    #[test]
    fn editing_a_vcard_street_keeps_the_po_box_and_extended_components() {
        let original = crate::vcard::parse("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Ada\r\nADR:Box 3;Apt 7;Old Street;Paris;;;France\r\nEND:VCARD\r\n").remove(0);
        let (form, mut fields) = editor_of(Some(&original));
        let address = fields.iter_mut().find(|field| field.section == "address").unwrap();
        assert_eq!(address.a, "Old Street");
        address.a = "New Street".into();
        let edited = Value::Object(build_card(Some(&original), &form, &fields).unwrap());
        let exported = crate::vcard::generate(&[edited]);
        assert!(exported.contains("ADR:Box 3;Apt 7;New Street;Paris;;;France"), "{exported}");
    }

    #[test]
    fn a_concurrent_first_phone_add_conflicts_even_when_the_path_was_absent() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let original = json!({"id":"card","name":{"full":"Ada"}});
        let (form, mut fields) = editor_of(Some(&original));
        fields.push(Field { section: "phone".into(), a: "5550100".into(), ..Default::default() });
        let steps = Arc::new(AtomicUsize::new(0));
        let count = steps.clone();
        let opening = original.clone();
        let client = Client::fake("https://mail.example.test", "A", &[CAP], move |calls| {
            let call = &calls[0];
            match count.fetch_add(1, Ordering::SeqCst) {
                0 => Ok(vec![json!(["ContactCard/get", {"accountId":"A","state":"s0","list":[opening]}, "g"])]),
                1 => {
                    assert_eq!(call[0], "ContactCard/set");
                    assert_eq!(call[1]["ifInState"], "s0");
                    let added = call[1]["update"]["card"]["phones"].as_object().unwrap();
                    let key = added.keys().next().unwrap();
                    assert_eq!(added[key]["number"], "5550100");
                    Ok(vec![json!(["error", {"type":"stateMismatch"}, "s"])])
                }
                2 => {
                    assert_eq!(call[0], "ContactCard/get");
                    let mut concurrent = opening.clone();
                    concurrent["phones"] = json!({"p0":{"number":"5550199"}});
                    Ok(vec![json!(["ContactCard/get", {"accountId":"A","state":"s1","list":[concurrent]}, "g"])])
                }
                _ => panic!("the concurrent phone must survive"),
            }
        });
        assert_eq!(save_contact(&client, Some(&original), &form, &fields, &PhotoEdit::Unchanged, None).unwrap_err(), CONTACT_CHANGED);
        assert_eq!(steps.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn structured_save_retries_once_when_the_array_is_unchanged() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let orig = json!({"id":"card","name":{"full":"Ada Lovelace","components":[
            {"kind":"given","value":"Ada"},{"kind":"surname","value":"Lovelace"}]},
            "phones":{"p":{"number":"5550100","label":"Desk"}}});
        for persistent_conflict in [false, true] {
            let steps = Arc::new(AtomicUsize::new(0));
            let count = steps.clone();
            let baseline = orig.clone();
            let client = Client::fake("https://mail.example.test", "A", &[CAP], move |calls| {
                let step = count.fetch_add(1, Ordering::SeqCst);
                let state = format!("s{}", step / 2);
                let head = &calls[0];
                assert_eq!(head[1]["accountId"], "A");
                if step % 2 == 0 {
                    assert_eq!(head[0], "ContactCard/get");
                    assert_eq!(head[1]["ids"], json!(["card"]));
                    let mut latest = baseline.clone();
                    latest["phones"]["p"]["label"] = json!("Office");
                    return Ok(vec![json!(["ContactCard/get", {"accountId":"A","state":state,"list":[latest]}, "g"])]);
                }
                assert_eq!(head[0], "ContactCard/set");
                assert_eq!(head[1]["ifInState"], state);
                assert_eq!(head[1]["update"]["card"], json!({
                    "name/components":[{"kind":"given","value":"Augusta"},{"kind":"surname","value":"Lovelace"}],
                    "name/full":"Augusta Lovelace", "phones/p/number":"5550101"
                }));
                if step == 1 || persistent_conflict { Ok(vec![json!(["error", {"type":"stateMismatch"}, "s"])]) }
                else { Ok(vec![json!(["ContactCard/set", {"accountId":"A","updated":{"card":null}}, "s"])]) }
            });
            let (mut form, mut fields) = editor_of(Some(&orig));
            form.given = "Augusta".into();
            fields[0].a = "5550101".into();
            let result = save_contact(&client, Some(&orig), &form, &fields, &PhotoEdit::Unchanged, None);
            if persistent_conflict { assert_eq!(result.unwrap_err(), CONTACT_CHANGED); }
            else { assert_eq!(result.unwrap(), "card"); }
            assert_eq!(steps.load(Ordering::SeqCst), 4);
        }
    }

    #[test]
    fn deleting_a_duplicate_org_unit_during_save_prevents_renaming_the_survivor() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let orig = json!({"id":"card","name":{"full":"Ada"},"organizations":{"o":{"name":"Example","units":[
            {"@type":"OrgUnit","name":"Sales","sortAs":"First"},
            {"@type":"OrgUnit","name":"Sales","sortAs":"Other"}
        ]}}});
        let baseline = orig.clone();
        let steps = Arc::new(AtomicUsize::new(0));
        let count = steps.clone();
        let client = Client::fake("https://mail.example.test", "A", &[CAP], move |calls| {
            match count.fetch_add(1, Ordering::SeqCst) {
                0 => Ok(vec![json!(["ContactCard/get",{"accountId":"A","state":"before","list":[baseline]},"g"])]),
                1 => {
                    assert_eq!(calls[0][0], "ContactCard/set");
                    assert_eq!(calls[0][1]["ifInState"], "before");
                    let units = &calls[0][1]["update"]["card"]["organizations/o/units"];
                    assert_eq!(units[0]["name"], "Support");
                    assert_eq!(units[1], baseline["organizations"]["o"]["units"][1]);
                    Ok(vec![json!(["error",{"type":"stateMismatch"},"s"])])
                }
                2 => {
                    assert_eq!(calls[0][0], "ContactCard/get");
                    let mut latest = baseline.clone();
                    latest["organizations"]["o"]["units"].as_array_mut().unwrap().remove(0);
                    Ok(vec![json!(["ContactCard/get",{"accountId":"A","state":"after","list":[latest]},"g"])])
                }
                _ => panic!("the survivor must not be patched"),
            }
        });
        let (mut form, fields) = editor_of(Some(&orig));
        form.dept = "Support".into();
        assert_eq!(save_contact(&client, Some(&orig), &form, &fields, &PhotoEdit::Unchanged, None).unwrap_err(), CONTACT_CHANGED);
        assert_eq!(steps.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn pr68_r8_1_merge_rewrites_incoming_references_under_the_delete_guard() {
        let cards = vec![
            json!({"id":"first","uid":"urn:uuid:robin-1","name":{"full":"Robin"}}),
            json!({"id":"second","uid":"urn:uuid:robin-2","name":{"full":"Robin"}}),
        ];
        let jamie = json!({"id":"jamie","name":{"full":"Jamie"},"relatedTo":{
            "urn:uuid:robin-2":{"relation":{"spouse":true}},
            "urn:uuid:robin-1":{"relation":{"friend":true}},
            "Another contact":{"relation":{"colleague":true}}}});
        for reject in [false, true] {
            let rows = cards.clone();
            let third = jamie.clone();
            let c = Client::fake("https://mail.example.test", "A", &[CAP], move |calls| {
                let args = &calls[0][1];
                let tag = &calls[0][2];
                let response = match calls[0][0].as_str().unwrap() {
                    "ContactCard/query" => json!(["ContactCard/query",{"accountId":"A","ids":["first","second","jamie"],"total":3},tag]),
                    "ContactCard/get" => {
                        let list: Vec<_> = rows.iter().chain([&third]).filter(|row| args["ids"].as_array().unwrap().contains(&row["id"])).collect();
                        json!(["ContactCard/get",{"accountId":"A","state":"before","list":list},tag])
                    }
                    "ContactCard/set" if args.get("update").is_some() => {
                        assert_eq!(args["ifInState"], "before");
                        assert!(args.get("destroy").is_none());
                        assert_eq!(args["update"]["jamie"]["relatedTo"], json!({
                            "urn:uuid:robin-1":{"relation":{"friend":true,"spouse":true}},
                            "Another contact":{"relation":{"colleague":true}}}));
                        if reject {
                            json!(["ContactCard/set",{"notUpdated":{"jamie":{"type":"forbidden"}}},tag])
                        } else {
                            json!(["ContactCard/set",{"newState":"relinked","updated":{"jamie":null}},tag])
                        }
                    }
                    "ContactCard/set" => {
                        assert!(!reject, "a reference update failure must prevent deletion");
                        assert_eq!(args["ifInState"], "relinked");
                        assert_eq!(args["destroy"], json!(["second"]));
                        json!(["ContactCard/set",{"destroyed":["second"]},tag])
                    }
                    _ => panic!("unexpected merge call"),
                };
                Ok(vec![response])
            });
            assert_eq!(merge(&c, &cards).is_err(), reject);
        }
    }

    #[test]
    fn merge_preserves_group_memberships_and_refuses_an_incomplete_inventory() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let cards = vec![
            json!({"id":"new","updated":"2026-12-04T09:00:00Z","name":{"full":"Ada"},"notes":{"n":{"note":"Keep this note"}}}),
            json!({"id":"linked","uid":"urn:uuid:linked-uid","updated":"2026-12-01T09:00:00Z","name":{"full":"Ada"}}),
        ];
        for mode in ["complete", "conflicting", "missing"] {
            let seen = Arc::new(AtomicUsize::new(0));
            let writes = seen.clone();
            let rows = cards.clone();
            let c = Client::fake("https://mail.example.test", "A", &[CAP], move |calls| {
                let args = &calls[0][1];
                let tag = &calls[0][2];
                let result = match calls[0][0].as_str().unwrap() {
                    "ContactCard/query" => {
                        let ids = ["new", "g1", "linked", "g2"];
                        let id = ids[args["position"].as_u64().unwrap() as usize];
                        json!(["ContactCard/query", {"accountId":"A","ids":[id],"total":ids.len()},tag])
                    }
                    "ContactCard/get" if args["ids"] == json!([]) =>
                        json!(["ContactCard/get", {"accountId":"A","state":"read-groups","list":[]},tag]),
                    "ContactCard/get" => {
                        let ids = args["ids"].as_array().expect("inventory gets must name IDs");
                        assert_eq!(ids.len(), 1, "honor the server's one-object get limit");
                        let card = match ids[0].as_str().unwrap() {
                            "g1" => Some(json!({"id":"g1","kind":"group","members":{"linked-uid":true}})),
                            "g2" if mode == "missing" => None,
                            "g2" if mode == "conflicting" => Some(json!({"id":"g2","members":{"new":true}})),
                            "g2" => Some(json!({"id":"g2","kind":"group"})),
                            id => rows.iter().find(|card| card["id"] == id).cloned(),
                        };
                        json!(["ContactCard/get", {"accountId":"A","list":card.into_iter().collect::<Vec<_>>()},tag])
                    }
                    "ContactCard/set" => {
                        assert_ne!(mode, "missing", "an incomplete inventory must stop before any write");
                        match writes.fetch_add(1, Ordering::SeqCst) {
                            0 => {
                                assert_eq!(args["ifInState"], "read-groups");
                                assert!(args.get("destroy").is_none());
                                if mode == "complete" {
                                    assert_eq!(args["update"].as_object().unwrap().keys().collect::<Vec<_>>(), ["linked"]);
                                    assert_eq!(args["update"]["linked"]["notes"]["n"]["note"], "Keep this note");
                                    json!(["ContactCard/set", {"newState":"saved","updated":{"linked":null}},tag])
                                } else {
                                    assert_eq!(args["update"], json!({"g1":{"members":{"new":true}}}));
                                    json!(["ContactCard/set", {"newState":"saved","updated":{"g1":null}},tag])
                                }
                            }
                            1 => {
                                assert_eq!(args["ifInState"], "saved");
                                let deleted = if mode == "complete" { "new" } else { "linked" };
                                assert_eq!(args["destroy"], json!([deleted]));
                                assert!(args.get("update").is_none());
                                json!(["ContactCard/set", {"destroyed":[deleted]},tag])
                            }
                            _ => panic!("extra write"),
                        }
                    }
                    _ => panic!("unexpected call"),
                };
                Ok(vec![result])
            });
            let mut session = c.session_snapshot();
            session["capabilities"]["urn:ietf:params:jmap:core"] = json!({"maxObjectsInGet":1,"maxCallsInRequest":1});
            c.set_live_session(session);
            if mode == "complete" {
                let keeps = review_merges(Some(&c), &[(&cards, None)], &[]);
                assert_eq!(keeps, [Ok(1)], "confirmation must name the group-referenced survivor");
            }
            let result = merge(&c, &cards);
            match mode {
                "missing" => assert!(result.unwrap_err().contains("verify contact references")),
                _ => result.unwrap(),
            }
            assert_eq!(seen.load(Ordering::SeqCst), if mode == "missing" { 0 } else { 2 });
        }
        let same = json!({"id":"group","members":{"new":true,"urn:uuid:linked-uid":true}});
        let plan = merge_with_references(&cards, &[same], None).unwrap();
        assert_eq!(plan.update, Map::from_iter([("group".into(), json!({"members":{"new":true}}))]));
    }

    #[test]
    fn saving_a_note_leaves_relations_phone_and_organization_out_of_the_request() {
        let original = json!({
            "id":"existing","name":{"full":"Person"},
            "phones":{"p":{"number":"+1 555 0100","features":{"voice":true,"mobile":true},"contexts":{"work":true,"private":true}}},
            "organizations":{"o":{"name":"Example","units":[{"name":"One"},{"name":"Two"}]}},
            "relatedTo":{"Colleague":{"relation":{"friend":true}}}
        });
        let (mut form, mut fields) = editor_of(Some(&original));
        form.notes = "Updated note".into();
        let before = original.clone();
        let c = Client::fake("https://mail.example.test", "A", &[CAP], move |calls| {
            if calls[0][0] == "ContactCard/get" {
                return Ok(vec![json!(["ContactCard/get", {"accountId":"A","state":"opening","list":[before]}, "g"])]);
            }
            assert_eq!(calls[0][1]["ifInState"], "opening");
            let patch = &calls[0][1]["update"]["existing"];
            assert!(patch.get("notes").is_some());
            assert!(patch.as_object().unwrap().keys().all(|key| !["relatedTo", "phones", "organizations"].iter().any(|field| key.starts_with(field))));
            Ok(vec![json!(["ContactCard/set", {"accountId":"A","updated":{"existing":null}}, "s"])])
        });
        assert_eq!(save_contact(&c, Some(&original), &form, &fields, &PhotoEdit::Unchanged, None).unwrap(), "existing");
        fields.iter_mut().find(|f| f.section == "phone").unwrap().a = "+1 555 0101".into();
        let out = build_card(Some(&original), &form, &fields).unwrap();
        assert_eq!(out["phones"]["p"]["features"], original["phones"]["p"]["features"]);
        assert_eq!(out["phones"]["p"]["contexts"], original["phones"]["p"]["contexts"]);
    }

    #[test]
    fn edits_add_remove_and_validate() {
        let c = card();
        let mut fields = fields_of(&c);
        fields.retain(|f| f.key.as_deref() != Some("e1"));
        // work email becomes personal, phone becomes fax at work
        for f in fields.iter_mut() {
            if f.key.as_deref() == Some("e0") { f.kind = 0; }
            if f.section == "phone" { f.kind = 2; f.kind2 = 2; }
        }
        fields.push(Field { section: "email".into(), a: "new@x.org".into(), kind: 1, ..Default::default() });
        fields.push(Field { section: "date".into(), a: "--06-01".into(), kind: 1, ..Default::default() });
        fields.push(Field { section: "url".into(), a: "example.org".into(), ..Default::default() });
        let form = Form { given: "Ada".into(), ..Default::default() };
        let out = build_card(Some(&c), &form, &fields).unwrap();
        let emails = out["emails"].as_object().unwrap();
        assert_eq!(emails.len(), 2);
        assert_eq!(out["emails"]["e0"]["contexts"]["private"], true);
        assert_eq!(out["emails"]["e2"]["address"], "new@x.org");
        assert_eq!(out["phones"]["p0"]["features"]["fax"], true);
        assert_eq!(out["phones"]["p0"]["contexts"]["work"], true);
        let wed = out["anniversaries"].as_object().unwrap().values().find(|a| a["kind"] == "wedding").unwrap();
        assert_eq!(wed["date"]["month"], 6);
        assert!(wed["date"].get("year").is_none());
        assert_eq!(out["links"]["l0"]["uri"], "https://example.org");
        // emptied single fields go away; titles removed
        assert!(out["titles"].is_null());
        assert!(out["notes"].is_null());
        // bad input is refused
        fields.push(Field { section: "email".into(), a: "not an address".into(), ..Default::default() });
        assert!(build_card(Some(&c), &form, &fields).is_err());
        assert!(parse_date_text("31/12").is_err());
    }

    #[test]
    fn pretty_dates_and_upcoming() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let (t, n) = pretty_date(&json!({"year": 1815, "month": 12, "day": 10}), today);
        assert_eq!(t, "10 December 1815");
        assert_eq!(n, Some(24));
        let (t, n) = pretty_date(&json!({"month": 11, "day": 20}), today);
        assert_eq!(t, "20 November");
        assert_eq!(n, Some(4));
        let (_, n) = pretty_date(&json!({"month": 1, "day": 2}), today);
        assert_eq!(n, Some(47));
        let lines = detail_lines(&card(), today);
        assert!(lines.iter().any(|l| l.section == "EMAIL" && l.label == "Work"));
        assert!(lines.iter().any(|l| l.section == "PHONE" && l.label == "Mobile · Personal"));
        assert!(lines.iter().any(|l| l.section == "ADDRESS" && l.value.contains("London")));
        assert!(lines.iter().any(|l| l.section == "RELATED PEOPLE" && l.label == "Colleague"));
    }

    #[test]
    fn import_batch_and_principals() {
        let cards = vec![json!({"id": "import-1", "name": {"full": "A"}}), json!({"name": {"full": "B"}, "uid": "u-b"})];
        let b = import_batch(&cards, &[0], true, "book1");
        assert_eq!(b.len(), 1);
        assert_eq!(b[0]["uid"], "u-b");
        assert_eq!(b[0]["addressBookIds"]["book1"], true);
        let b = import_batch(&cards, &[0], false, "book1");
        assert_eq!(b.len(), 2);
        assert!(b[0].get("id").is_none());
        assert!(b[0]["uid"].as_str().unwrap().starts_with("urn:uuid:"));
        assert_eq!(new_uid().len(), 45);
    }

    fn units(v: &Value) -> Vec<String> { v.as_array().map(|a| a.iter().filter_map(|u| u["name"].as_str().map(String::from)).collect()).unwrap_or_default() }

    fn two_unit_card() -> Value {
        json!({"id": "c2", "name": {"full": "Bea Lee"}, "organizations": {
            "o0": {"@type": "Organization", "name": "Acme", "sortAs": "acme", "units": [{"@type": "OrgUnit", "name": "R&D", "sortAs": "rd"}, {"@type": "OrgUnit", "name": "Legal"}, {"@type": "OrgUnit", "name": "Tax"}]},
            "o1": {"@type": "Organization", "name": "Other Ltd", "units": [{"@type": "OrgUnit", "name": "Sales"}]}}})
    }

    fn form_of(c: &Value) -> Form {
        let first = c["organizations"].as_object().and_then(|o| o.values().next()).cloned().unwrap_or(Value::Null);
        Form { given: "Bea".into(), surname: "Lee".into(), org: first["name"].as_str().unwrap_or("").into(), dept: first["units"][0]["name"].as_str().unwrap_or("").into(), ..Default::default() }
    }

    #[test]
    fn saving_keeps_the_other_organisation_units() {
        let c = two_unit_card();
        let fields = fields_of(&c);
        // untouched form: everything as it was
        let out = build_card(Some(&c), &form_of(&c), &fields).unwrap();
        assert_eq!(out["organizations"], c["organizations"]);
        // department edited: only the first unit changes (its own unknown properties stay)
        let mut f = form_of(&c);
        f.dept = "Research".into();
        let out = build_card(Some(&c), &f, &fields).unwrap();
        assert_eq!(units(&out["organizations"]["o0"]["units"]), ["Research", "Legal", "Tax"]);
        assert_eq!(out["organizations"]["o0"]["units"][0]["sortAs"], "rd");
        assert_eq!(out["organizations"]["o0"]["sortAs"], "acme");
        assert_eq!(out["organizations"]["o1"], c["organizations"]["o1"]);
        // department emptied: only the first unit goes
        f.dept = "".into();
        let out = build_card(Some(&c), &f, &fields).unwrap();
        assert_eq!(units(&out["organizations"]["o0"]["units"]), ["Legal", "Tax"]);
        assert_eq!(out["organizations"]["o0"]["name"], "Acme");
        assert_eq!(units(&out["organizations"]["o1"]["units"]), ["Sales"]);
        // organisation renamed, department untouched
        let mut f = form_of(&c);
        f.org = "Acme Corp".into();
        let out = build_card(Some(&c), &f, &fields).unwrap();
        assert_eq!(out["organizations"]["o0"]["name"], "Acme Corp");
        assert_eq!(units(&out["organizations"]["o0"]["units"]), ["R&D", "Legal", "Tax"]);
    }

    #[test]
    fn organisation_edits_on_small_cards() {
        let one = |v: Value| v.as_object().cloned().unwrap();
        // one unit, emptied: no units left, name kept
        let o = edit_organizations(one(json!({"o0": {"@type": "Organization", "name": "Acme", "units": [{"name": "R&D"}]}})), "Acme", "");
        assert_eq!(o["o0"]["name"], "Acme");
        assert!(o["o0"].get("units").is_none());
        // a new department on an organisation with none
        let o = edit_organizations(one(json!({"o0": {"name": "Acme"}})), "Acme", "Ops");
        assert_eq!(units(&o["o0"]["units"]), ["Ops"]);
        // no organisation yet
        let o = edit_organizations(Map::new(), "New Co", "HR");
        assert_eq!((o["o0"]["name"].as_str(), units(&o["o0"]["units"])), (Some("New Co"), vec!["HR".to_string()]));
        assert!(edit_organizations(Map::new(), "", "").is_null());
        // everything emptied: the first organisation goes, the second stays
        let o = edit_organizations(one(json!({"o0": {"name": "A", "units": [{"name": "B"}]}, "o1": {"name": "C"}})), "", "");
        assert!(o.get("o0").is_none() && o["o1"]["name"] == "C");
        // a first unit with no name is not the one the form shows: an empty field leaves it alone
        let o = edit_organizations(one(json!({"o0": {"name": "A", "units": [{"@type": "OrgUnit", "sortAs": "x"}, {"name": "Z"}]}})), "A", "");
        assert_eq!(o["o0"]["units"].as_array().unwrap().len(), 2);
        // a department on a card whose only organisation has a nameless first unit fills that unit
        let o = edit_organizations(one(json!({"o0": {"name": "A", "units": [{"sortAs": "x"}]}})), "A", "Ops");
        assert_eq!(o["o0"]["units"][0]["name"], "Ops");
        assert_eq!(o["o0"]["units"][0]["sortAs"], "x");
        // only the department filled in, no organisation name
        let o = edit_organizations(Map::new(), "", "HR");
        assert!(o["o0"].get("name").is_none() || o["o0"]["name"] == "");
    }

    #[test]
    fn a_29_february_birthday_counts_down_to_1_march_in_a_common_year() {
        use chrono::NaiveDate;
        let d = |y, m, dd| NaiveDate::from_ymd_opt(y, m, dd).unwrap();
        assert_eq!(next_occurrence(2, 29, d(2027, 2, 10)), Some(d(2027, 3, 1)));
        assert_eq!(next_occurrence(2, 29, d(2027, 3, 1)), Some(d(2027, 3, 1)));
        assert_eq!(next_occurrence(2, 29, d(2027, 3, 2)), Some(d(2028, 2, 29)));
        assert_eq!(next_occurrence(2, 29, d(2028, 2, 29)), Some(d(2028, 2, 29)));
        assert_eq!(next_occurrence(2, 29, d(2028, 3, 1)), Some(d(2029, 3, 1)));
        assert_eq!(next_occurrence(2, 29, d(2096, 3, 1)), Some(d(2097, 3, 1)));
        assert_eq!(next_occurrence(12, 31, d(2026, 12, 31)), Some(d(2026, 12, 31)));
        assert_eq!(next_occurrence(2, 30, d(2026, 1, 1)), None);
        assert_eq!(next_occurrence(4, 31, d(2026, 1, 1)), None);
        // through the detail text: never negative, whatever the day
        let (_, n) = pretty_date(&json!({"month": 2, "day": 29}), d(2026, 11, 16));
        assert_eq!(n, Some(105));
        let (t, n) = pretty_date(&json!({"year": 2000, "month": 2, "day": 29}), d(2027, 2, 27));
        assert_eq!((t.as_str(), n), ("29 February 2000", Some(2)));
        let mut day = d(2026, 1, 1);
        while day < d(2034, 1, 1) {
            let (_, n) = pretty_date(&json!({"month": 2, "day": 29}), day);
            assert!(n.is_some_and(|n| (0..=4 * 366).contains(&n)), "{day}: {n:?}");
            day = day.succ_opt().unwrap();
        }
    }

    #[test]
    fn typed_dates_must_be_real_days() {
        assert_eq!(parse_date_text("--02-29").unwrap()["day"], 29);
        assert_eq!(parse_date_text("2024-02-29").unwrap()["year"], 2024);
        assert_eq!(parse_date_text("2000-02-29").unwrap()["day"], 29);
        for bad in ["2023-02-29", "1900-02-29", "--02-30", "--04-31", "2024-06-31", "2023-11-31"] { assert!(parse_date_text(bad).is_err(), "{bad}"); }
        assert!(parse_date_text("2023-02").is_ok() && parse_date_text("1985").is_ok());
        // a stored date the user did not touch is not revalidated (the card can still be saved)
        let c = json!({"id": "c3", "name": {"full": "Cy Doe"}, "anniversaries": {"a0": {"kind": "birth", "date": "2023-02-29"}}});
        let out = build_card(Some(&c), &Form { given: "Cy".into(), surname: "Doe".into(), ..Default::default() }, &fields_of(&c)).unwrap();
        assert_eq!(out["anniversaries"]["a0"]["date"], "2023-02-29");
        // changed to a bad one: refused
        let mut fields = fields_of(&c);
        fields[0].a = "2023-02-30".into();
        assert!(build_card(Some(&c), &Form { given: "Cy".into(), ..Default::default() }, &fields).is_err());
    }

    fn png_claiming(w: u32, h: u32) -> Vec<u8> {
        // a real 1x1 PNG with the size in its IHDR changed (and the chunk's CRC redone): what a bomb is
        let mut png = std::io::Cursor::new(vec![]);
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(1, 1)).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let mut b = png.into_inner();
        b[16..20].copy_from_slice(&w.to_be_bytes());
        b[20..24].copy_from_slice(&h.to_be_bytes());
        let mut crc = 0xffff_ffffu32;
        for &x in &b[12..29] { crc ^= u32::from(x); for _ in 0..8 { crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 }; } }
        b[29..33].copy_from_slice(&(!crc).to_be_bytes());
        b
    }

    #[test]
    fn pictures_above_the_limits_are_refused_before_decoding() {
        // 100 000 x 100 000: a few dozen bytes that would be 40 GB of pixels
        let bomb = png_claiming(100_000, 100_000);
        assert!(bomb.len() < 200);
        assert!(check_image(&bomb).unwrap_err().contains("too many pixels"));
        assert!(shrink_photo(&bomb).is_err());
        assert!(decode_image(&bomb).is_none());
        // 40 million pixels exactly passes the header check, one more does not
        assert!(check_image(&png_claiming(8000, 5000)).is_ok());
        assert!(check_image(&png_claiming(8000, 5001)).is_err());
        assert!(check_image(&png_claiming(u32::MAX, u32::MAX)).is_err());
        // bytes above 8 MiB are refused whatever they are
        assert!(check_image(&vec![0u8; crate::vcard::MAX_IMAGE_BYTES + 1]).unwrap_err().contains("8 MiB"));
        assert!(check_image(b"nope").is_err());
        // a normal picture passes and shrinks
        let img = image::RgbaImage::from_pixel(64, 48, image::Rgba([1, 2, 3, 255]));
        let mut png = std::io::Cursor::new(vec![]);
        image::DynamicImage::ImageRgba8(img).write_to(&mut png, image::ImageFormat::Png).unwrap();
        assert!(check_image(png.get_ref()).is_ok());
        assert!(decode_image(png.get_ref()).is_some());
    }

    #[test]
    fn sender_thumbnails_have_a_lower_pixel_limit_than_contact_photos() {
        let at_limit = png_claiming(4000, 4000);
        let above_limit = png_claiming(4000, 4001);
        assert!(check_image_size(&at_limit, SENDER_PHOTO_MAX_PIXELS).is_ok());
        assert!(check_image(&above_limit).is_ok());
        assert!(check_image_size(&above_limit, SENDER_PHOTO_MAX_PIXELS).unwrap_err().contains("more than 16 million"));
        assert!(sender_thumbnail(&above_limit, 64).is_none());
        let mut wide = image::RgbaImage::from_pixel(4097, 1, image::Rgba([0, 0, 0, 255]));
        let center = image::Rgba([20, 40, 60, 255]);
        wide.put_pixel(2048, 0, center);
        let mut png = std::io::Cursor::new(vec![]);
        wide.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let thumbnail = sender_thumbnail(png.get_ref(), 64).unwrap();
        assert_eq!(thumbnail.dimensions(), (64, 64));
        assert!(thumbnail.pixels().all(|pixel| *pixel == center));
    }

    #[test]
    fn a_data_uri_photo_above_8_mib_is_not_decoded() {
        let big = format!("data:image/jpeg;base64,{}", "A".repeat(crate::vcard::MAX_IMAGE_BYTES / 3 * 4 + 16));
        let c = json!({"media": {"m0": {"kind": "photo", "uri": big}}});
        assert!(photo_bytes(None, &c).is_none());
        let ok = json!({"media": {"m0": {"kind": "photo", "uri": "data:image/png;base64,iVBORw0KGgo="}}});
        assert_eq!(photo_bytes(None, &ok).unwrap().len(), 8);
        // not base64: refused
        assert!(photo_bytes(None, &json!({"media": {"m0": {"kind": "photo", "uri": "data:image/png;base64,@@@@"}}})).is_none());
    }

    #[test]
    fn files_above_a_cap_are_not_read() {
        let dir = std::env::temp_dir().join(format!("mdmail-contacts-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.vcf");
        std::fs::write(&f, vec![b'x'; 100]).unwrap();
        assert_eq!(read_capped(&f, 100).unwrap().unwrap().len(), 100);
        assert!(read_capped(&f, 99).unwrap_err().contains("a.vcf"));
        assert_eq!(read_capped(&dir.join("missing.vcf"), 100), Ok(None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_file_names_are_safe() {
        assert_eq!(export_file_name("Ada Lovelace"), "Ada Lovelace.vcf");
        assert_eq!(export_file_name("Jean-Luc Picard"), "Jean-Luc Picard.vcf");
        assert_eq!(export_file_name("Ünal Öztürk"), "Ünal Öztürk.vcf");
        // path parts, wildcards, streams and control characters become underscores
        assert_eq!(export_file_name("..\\..\\evil/name?*:\"<>|"), "evil_name.vcf");
        assert_eq!(export_file_name("a\r\nb\u{0}c"), "a__b_c.vcf");
        assert_eq!(export_file_name("name.vcf.exe"), "name_vcf_exe.vcf");
        // nothing left, dots and spaces at the ends, device names
        for n in ["", "   ", "...", "///", "_"] { assert_eq!(export_file_name(n), "contact.vcf", "{n:?}"); }
        assert_eq!(export_file_name("Ann. "), "Ann.vcf");
        for n in ["CON", "nul", "Aux", "PRN", "com1", "LPT9"] { assert_eq!(export_file_name(n), format!("_{n}.vcf")); }
        assert_eq!(export_file_name("Con Smith"), "Con Smith.vcf");
        assert_eq!(export_file_name("COM10"), "COM10.vcf");
        // length
        assert_eq!(export_file_name(&"x".repeat(500)).len(), 80 + 4);
        for n in ["a/b", "x:y", "q\\r", "tab\tname"] { let r = export_file_name(n); assert!(!r.contains(['/', '\\', ':', '\t', '*', '?']), "{r}"); }
    }

    #[test]
    fn shrinks_photo_to_jpeg() {
        let img = image::RgbaImage::from_pixel(900, 600, image::Rgba([200, 30, 60, 255]));
        let mut png = std::io::Cursor::new(vec![]);
        image::DynamicImage::ImageRgba8(img).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let (mime, jpeg) = shrink_photo(&png.into_inner()).unwrap();
        assert_eq!(mime, "image/jpeg");
        let back = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((back.width(), back.height()), (512, 341));
        assert!(shrink_photo(b"nope").is_err());
    }

    #[test]
    fn duplicates_and_merge_never_touch_trusted_senders_cards() {
        let books = vec![
            json!({"id": "b-main", "name": "Personal", "isDefault": true}),
            json!({"id": "b-work", "name": "Work"}),
            json!({"id": "b-trusted", "name": "Trusted Senders"}),
        ];
        let alice1 = json!({"id": "c-a1", "addressBookIds": {"b-main": true}, "name": {"full": "Alice"}, "emails": {"e0": {"address": "alice@example.com"}}});
        let alice2 = json!({"id": "c-a2", "addressBookIds": {"b-work": true}, "name": {"full": "Alice"}, "emails": {"e0": {"address": "alice@example.com"}}});
        let alice_trusted = json!({"id": "c-at", "addressBookIds": {"b-trusted": true}, "name": {"full": "Alice"}, "emails": {"e0": {"address": "alice@example.com"}}});
        let news1 = json!({"id": "c-n1", "addressBookIds": {"b-trusted": true}, "emails": {"e0": {"address": "news@example.org"}}});
        let news2 = json!({"id": "c-n2", "addressBookIds": {"b-trusted": true}, "emails": {"e0": {"address": "news@example.org"}}});
        let bob_both = json!({"id": "c-bb", "addressBookIds": {"b-main": true, "b-trusted": true}, "name": {"full": "Bob"}, "emails": {"e0": {"address": "bob@example.com"}}});
        let bob_work = json!({"id": "c-bw", "addressBookIds": {"b-work": true}, "name": {"full": "Bob"}, "emails": {"e0": {"address": "bob@example.com"}}});
        let cards = vec![alice1.clone(), alice2.clone(), alice_trusted.clone(), news1, news2, bob_both.clone(), bob_work.clone()];
        crate::contacts::install(books, cards.clone());

        let groups = dupe_groups();
        assert_eq!(groups.len(), 1);
        let mut group_ids: Vec<&str> = groups[0].iter().map(|c| c["id"].as_str().unwrap()).collect();
        group_ids.sort();
        assert_eq!(group_ids, ["c-a1", "c-a2"]);
        let mut ids: Vec<String> = dupe_ids().into_iter().collect();
        ids.sort();
        assert_eq!(ids, ["c-a1", "c-a2"]);

        // Review and merge refuse any set that includes a card from Trusted Senders without touching the server.
        let pair_trusted = [alice1, alice_trusted];
        let pair_both = [bob_both, bob_work];
        let reviewed = review_merges(None, &[(&pair_trusted, None), (&pair_both, None)], &cards);
        assert_eq!(reviewed, [Err(TRUSTED_MERGE_BLOCKED.into()), Err(TRUSTED_MERGE_BLOCKED.into())]);

        let c = Client::fake("https://mail.example.test", "A", &[CAP], |_| panic!("merge must not call the server for Trusted Senders cards"));
        assert_eq!(merge_reviewed(&c, &pair_trusted, None, None).unwrap_err(), TRUSTED_MERGE_BLOCKED);
        assert_eq!(merge_reviewed(&c, &pair_both, None, None).unwrap_err(), TRUSTED_MERGE_BLOCKED);
    }
}
