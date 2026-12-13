//! Email tags (Bulwark settings-store emailKeywords, lib/keyword-nesting.ts): the user's own
//! tags, stored with the settings as Bulwark's `emailKeywords` ({id, label, color}) and on the
//! messages as the JMAP keyword `$label:<id>` (RFC 8621 §4.1.1). With `nestedTags` ("Show tags
//! as a tree", Settings > Folders) a "/" in an id makes a tree (`work/clients` sits under
//! `work`), drawn as one in the sidebar.
use serde_json::{json, Value};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq)]
pub struct TagDef { pub id: String, pub label: String, pub color: String }

/// Separates parent from child inside a tag id.
pub const SEPARATOR: char = '/';
/// The longest keyword Stalwart keeps (bytes), so the id gets what is left after `$label:`.
pub const MAX_KEYWORD: usize = 128;
const PREFIX: &str = "$label:";
const PREFIXES: [&str; 2] = [PREFIX, "$color:"];

pub(crate) fn keywords(id: &str) -> [String; 2] { PREFIXES.map(|prefix| format!("{prefix}{id}")) }

pub(crate) fn id_of_keyword(keyword: &str) -> Option<&str> {
    PREFIXES.iter().find_map(|prefix| keyword.strip_prefix(prefix)).filter(|id| !id.is_empty())
}

pub(crate) fn message_ids(message: &Value) -> impl Iterator<Item = &str> {
    message["keywords"].as_object().into_iter().flatten()
        .filter_map(|(key, on)| (*on == true).then(|| id_of_keyword(key)).flatten())
}

pub(crate) fn has(message: &Value, id: &str) -> bool { message_ids(message).any(|candidate| candidate == id) }

pub(crate) fn has_any(message: &Value) -> bool { message_ids(message).next().is_some() }

/// The seven colour tags a new account starts with (Bulwark DEFAULT_KEYWORDS).
pub fn defaults() -> Vec<TagDef> {
    // the mockup demo (`MDMAIL_DEMO=mockups`): the tags the mockups show
    if crate::ui::demo::mockups() {
        return crate::ui::demo_mock::TAGS.iter().map(|(id, l, c)| TagDef { id: (*id).into(), label: (*l).into(), color: (*c).into() }).collect();
    }
    [("red", "Red"), ("orange", "Orange"), ("yellow", "Yellow"), ("green", "Green"), ("blue", "Blue"), ("purple", "Purple"), ("pink", "Pink")]
        .iter().map(|(id, l)| TagDef { id: (*id).into(), label: (*l).into(), color: (*id).into() }).collect()
}

/// Tag definitions from stored settings (the defaults until the user changes them).
pub fn parse(v: Option<&Value>) -> Vec<TagDef> {
    let Some(a) = v.and_then(|v| v.as_array()) else { return defaults() };
    a.iter().filter_map(|t| {
        let id = t["id"].as_str()?.trim().to_string();
        valid_id(&id).then(|| TagDef {
            label: t["label"].as_str().filter(|l| !l.trim().is_empty()).unwrap_or(&id).to_string(),
            color: t["color"].as_str().unwrap_or("gray").to_string(),
            id,
        })
    }).collect()
}

/// The tag definitions as last saved (read from the cached settings without copying them).
pub const KEY: &str = "emailKeywords";

pub fn value_for<'a>(value: Option<&'a Value>, login: &str) -> Option<&'a Value> {
    crate::settings::login_list(value, login)
}

pub fn defs_for(login: &str) -> Vec<TagDef> {
    parse(value_for(crate::settings::snapshot().get(KEY), login))
}

pub fn defs() -> Vec<TagDef> { defs_for(&crate::mail::view_login()) }

pub fn store(prefs: &mut serde_json::Map<String, Value>, login: &str, tags: Value) -> bool {
    crate::settings::store_login_list(prefs, KEY, login, tags)
}

pub fn to_value(defs: &[TagDef]) -> Value {
    Value::Array(defs.iter().map(|d| json!({"id": d.id, "label": d.label, "color": d.color})).collect())
}

pub fn save(defs: &[TagDef]) {
    save_for(&crate::mail::view_login(), defs);
}

/// [`save`] for an account: settings are kept per login (Bulwark's account state), so a page
/// open on one account's tags never writes another's.
pub fn save_for(login: &str, defs: &[TagDef]) {
    crate::settings::with_live(|s| {
        if store(&mut s.prefs, login, to_value(defs)) { s.save(); }
    });
}

pub fn nested() -> bool { crate::settings::snapshot().get("nestedTags").and_then(|v| v.as_bool()).unwrap_or(false) }

/// RFC 8621 keyword syntax for the whole `$label:<id>`, within Stalwart's length.
pub fn valid_id(id: &str) -> bool {
    let kw = format!("{PREFIX}{id}");
    !id.split(SEPARATOR).any(str::is_empty) && kw.len() <= MAX_KEYWORD && kw.bytes().all(|b| (0x21..=0x7e).contains(&b) && !b"(){]%*\"\\".contains(&b))
}

/// One level of an id from a name: lowercase, anything outside [a-z0-9_-] folded to one dash
/// (a "/" typed in a name is part of the name, not a level) (Bulwark normalizeKeywordLevel).
pub fn normalize_level(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().to_lowercase().chars() {
        let c = if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' { c } else { '-' };
        if c == '-' && out.ends_with('-') { continue; }
        out.push(c);
    }
    out.trim_matches('-').to_string()
}

/// `tag-` and a 32-bit FNV-1a hash of the name in base 36 (Bulwark generatedKeywordLevel), for a
/// name with no usable slug (Работа) or one already taken.
pub fn generated_level(name: &str) -> String {
    let mut h: u32 = 0x811c9dc5;
    // JavaScript hashes UTF-16 code units
    for u in name.trim().to_lowercase().encode_utf16() { h = (h ^ u as u32).wrapping_mul(0x01000193); }
    let mut n = h as u64;
    let digits = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut s = vec![];
    loop { s.push(digits[(n % 36) as usize]); n /= 36; if n == 0 { break; } }
    s.reverse();
    format!("tag-{}", String::from_utf8(s).unwrap_or_default())
}

pub fn parent_of(id: &str) -> Option<&str> { id.rfind(SEPARATOR).map(|i| &id[..i]) }

pub fn is_descendant(id: &str, ancestor: &str) -> bool { id.starts_with(&format!("{ancestor}{SEPARATOR}")) }

/// The id a new tag called `name` gets under `parent` (Bulwark chooseKeywordId for a new tag):
/// its slug when free, else a generated level, numbered when even that is taken.
pub fn choose_id(parent: Option<&str>, name: &str, taken: &[String]) -> String {
    if name.trim().is_empty() { return String::new(); }
    let taken: HashSet<String> = taken.iter().map(|t| t.to_lowercase()).collect();
    let join = |part: &str| match parent { Some(p) if !p.is_empty() => format!("{p}{SEPARATOR}{part}"), _ => part.to_string() };
    let slug = normalize_level(name);
    if !slug.is_empty() && !taken.contains(&join(&slug)) { return join(&slug); }
    let level = generated_level(name);
    let mut id = join(&level);
    let mut n = 2;
    while taken.contains(&id) { id = join(&format!("{level}-{n}")); n += 1; }
    id
}

/// Whether a tag directly under `parent` already has this name (Bulwark isKeywordNameTaken).
pub fn name_taken(defs: &[TagDef], parent: Option<&str>, name: &str, except: Option<&str>) -> bool {
    let want = name.trim().to_lowercase();
    !want.is_empty() && defs.iter().any(|d| Some(d.id.as_str()) != except && parent_of(&d.id) == parent && d.label.trim().to_lowercase() == want)
}

/// A row of the sidebar's tag list: a tag, or (with nesting) the level a missing parent stands
/// for. `path` is its id, `def` the tag it is (`None` for a group), `label` what the row says and
/// `kids` whether tags sit under it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row { pub path: String, pub def: Option<TagDef>, pub label: String, pub depth: i32, pub kids: bool }

/// Full path with current ancestor labels and missing levels as ids.
pub fn full_path(defs: &[TagDef], tag: &TagDef) -> String {
    let mut prefix = String::new();
    tag.id.split(SEPARATOR).map(|part| {
        if !prefix.is_empty() { prefix.push(SEPARATOR); }
        prefix.push_str(part);
        defs.iter().find(|d| d.id == prefix).map(|d| d.label.as_str()).unwrap_or(part).to_string()
    }).collect::<Vec<_>>().join(" / ")
}

/// The tags in sidebar order. Without nesting each is its own root. With it, the tree the ids
/// describe, keeping the user's order within a level: a tag sits under its parent tag when that
/// is defined, and under a group row otherwise, so a missing level shows as the heading it is
/// rather than by repeating the path in the name (Bulwark buildKeywordTree names such a root in
/// full; here it is a row of its own, and not a tag). Whether a level is open is the tree's own
/// state (`ui::folder_tree`), so every row is here.
pub fn rows(defs: &[TagDef], nested: bool) -> Vec<Row> {
    if !nested {
        return defs.iter().map(|d| Row { path: d.id.clone(), def: Some(d.clone()), label: full_path(defs, d), depth: 0, kids: false }).collect();
    }
    struct Node { path: String, def: Option<TagDef>, kids: Vec<Node> }
    fn place(level: &mut Vec<Node>, levels: &[&str], prefix: &str, def: &TagDef) {
        let head = levels[0];
        let path = if prefix.is_empty() { head.to_string() } else { format!("{prefix}{SEPARATOR}{head}") };
        let at = match level.iter().position(|n| n.path == path) {
            Some(i) => i,
            None => { level.push(Node { path: path.clone(), def: None, kids: vec![] }); level.len() - 1 }
        };
        if levels.len() == 1 { level[at].def = Some(def.clone()); }
        else { place(&mut level[at].kids, &levels[1..], &path, def); }
    }
    let mut roots: Vec<Node> = vec![];
    for d in defs {
        let levels: Vec<&str> = d.id.split(SEPARATOR).collect();
        if !levels.is_empty() { place(&mut roots, &levels, "", d); }
    }
    fn flat(n: &Node, depth: i32, out: &mut Vec<Row>) {
        let label = match &n.def {
            Some(d) => d.label.clone(),
            // a level with no tag of its own: its name is the id's, as Bulwark spells it
            None => n.path.rsplit(SEPARATOR).next().unwrap_or(&n.path).to_string(),
        };
        out.push(Row { path: n.path.clone(), def: n.def.clone(), label, depth, kids: !n.kids.is_empty() });
        for k in &n.kids { flat(k, depth + 1, out); }
    }
    let mut out = vec![];
    for r in &roots { flat(r, 0, &mut out); }
    out
}

/// The side of a tag's colour dot in a menu's icon column (`menu::Lead::Dot`).
pub const DOT_PX: f32 = 9.0;

/// A tag colour's dot in a menu: [`color_rgb`] through the colour-blind setting, as bytes.
pub fn dot_rgb(name: &str) -> [u8; 3] {
    let c = color_rgb(name);
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// Tag palette (Bulwark KEYWORD_PALETTE, Tailwind shades: -light 300, base 500, -dark 700) or a
/// custom "#rrggbb".
pub fn color_rgb(name: &str) -> u32 {
    if let Some(hex) = name.strip_prefix('#') { if hex.len() == 6 { if let Ok(v) = u32::from_str_radix(hex, 16) { return v; } } }
    let (hue, shade) = match name.rsplit_once('-') { Some((h, "light")) => (h, 0), Some((h, "dark")) => (h, 2), _ => (name, 1) };
    let s: [u32; 3] = match hue {
        "red" => [0xfca5a5, 0xef4444, 0xb91c1c], "orange" => [0xfdba74, 0xf97316, 0xc2410c], "amber" => [0xfcd34d, 0xf59e0b, 0xb45309],
        "yellow" => [0xfde047, 0xeab308, 0xa16207], "lime" => [0xbef264, 0x84cc16, 0x4d7c0f], "green" => [0x86efac, 0x22c55e, 0x15803d],
        "teal" => [0x5eead4, 0x14b8a6, 0x0f766e], "cyan" => [0x67e8f9, 0x06b6d4, 0x0e7490], "blue" => [0x93c5fd, 0x3b82f6, 0x1d4ed8],
        "indigo" => [0xa5b4fc, 0x6366f1, 0x4338ca], "purple" => [0xd8b4fe, 0xa855f7, 0x7e22ce], "pink" => [0xf9a8d4, 0xec4899, 0xbe185d],
        _ => [0xd1d5db, 0x6b7280, 0x374151],
    };
    s[shade]
}

/// The base palette offered in the colour menu.
pub const PALETTE: [&str; 13] = ["red", "orange", "amber", "yellow", "lime", "green", "teal", "cyan", "blue", "indigo", "purple", "pink", "gray"];

/// What a colour is called in the settings and the menus: "Blue", "Blue dark", a custom
/// "#rrggbb" as it is.
pub fn colour_label(name: &str) -> String {
    let own = |s: &str| { let mut c = s.chars(); c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default() };
    match name.rsplit_once('-') {
        Some((hue, shade @ ("light" | "dark"))) => format!("{} {shade}", own(hue)),
        _ => own(name),
    }
}

/// The colour a new tag takes when none is chosen: the next of the base palette, as Bulwark's
/// picker gives it (its tag count picks the shade).
pub fn next_colour(defs: &[TagDef]) -> &'static str { PALETTE[defs.len() % PALETTE.len()] }

/// Add a tag (under `parent` when nesting); returns the new id or why not.
pub fn add(defs: &mut Vec<TagDef>, parent: Option<&str>, name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() { return Err("Give the tag a name.".into()); }
    if name_taken(defs, parent, name, None) { return Err("A tag with that name is already there.".into()); }
    let taken: Vec<String> = defs.iter().map(|d| d.id.clone()).collect();
    let id = choose_id(parent, name, &taken);
    if !valid_id(&id) { return Err("That name nests too deep for a tag.".into()); }
    // a child goes after its parent's last descendant, a root at the end
    let color = parent.and_then(|p| defs.iter().find(|d| d.id == p)).map(|d| d.color.clone()).unwrap_or_else(|| "blue".into());
    let at = parent.and_then(|p| defs.iter().rposition(|d| d.id == p || is_descendant(&d.id, p))).map(|i| i + 1).unwrap_or(defs.len());
    defs.insert(at, TagDef { id: id.clone(), label: name.to_string(), color });
    Ok(id)
}

/// Add a tag named as one line, in `colour`: a "/" nests it, so "Work/Clients" is the tag
/// `clients` under `work` (each level through [`normalize_level`], a generated level when that is
/// empty, as Bulwark's ids are built). A level with no tag of its own shows as a heading in the
/// tree. Returns the new id or why not (empty, taken at that level, too long).
pub fn add_path(defs: &mut Vec<TagDef>, name: &str, colour: &str) -> Result<String, String> {
    let levels: Vec<&str> = name.split(SEPARATOR).map(str::trim).collect();
    if levels.iter().any(|l| l.is_empty()) { return Err("Give the tag a name.".into()); }
    // the tag is the last level; the ones before it are the parent's path
    let mut parent = String::new();
    for level in &levels[..levels.len() - 1] {
        let current = (!parent.is_empty()).then_some(parent.as_str());
        if let Some(found) = defs.iter().find(|d| parent_of(&d.id) == current && d.label.trim().to_lowercase() == level.to_lowercase()) {
            parent = found.id.clone();
        } else {
            let taken: Vec<String> = defs.iter().map(|d| d.id.clone()).collect();
            parent = choose_id(current, level, &taken);
        }
    }
    let parent = (!parent.is_empty()).then_some(parent);
    let id = add(defs, parent.as_deref(), levels[levels.len() - 1])?;
    set_color(defs, &id, colour);
    Ok(id)
}

/// Rename a tag's label (its id, and so the messages' keyword, stays).
pub fn rename(defs: &mut [TagDef], id: &str, name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() { return Err("Give the tag a name.".into()); }
    if name_taken(defs, parent_of(id), name, Some(id)) { return Err("A tag with that name is already there.".into()); }
    let d = defs.iter_mut().find(|d| d.id == id).ok_or("That tag is gone.")?;
    d.label = name.to_string();
    Ok(())
}

/// Remove a tag definition (Bulwark removeKeyword: messages keep their keyword). A tag with
/// tags under it stays until those are gone.
pub fn remove(defs: &mut Vec<TagDef>, id: &str) -> Result<(), String> {
    if defs.iter().any(|d| is_descendant(&d.id, id)) { return Err("Delete the tags inside it first.".into()); }
    let before = defs.len();
    defs.retain(|d| d.id != id);
    if defs.len() == before { Err("That tag is gone.".into()) } else { Ok(()) }
}

pub fn set_color(defs: &mut [TagDef], id: &str, color: &str) {
    if let Some(d) = defs.iter_mut().find(|d| d.id == id) { d.color = color.to_string(); }
}

/// The scan makes one query and at most 20 Email/get calls. A server-imposed query limit
/// can make the sample smaller. Each get asks for id and keywords only.
pub const SCAN_LIMIT: usize = 1_000;

#[derive(Debug)]
pub struct Discovery {
    pub scanned: usize,
    pub found: Vec<(String, usize)>,
}

pub fn scan(client: &crate::jmap::Client) -> Result<Discovery, String> {
    let limit = SCAN_LIMIT.min(client.max_get().saturating_mul(20));
    let reply = client.call(json!([["Email/query", {
        "accountId": client.account, "limit": limit,
        "sort": [{"property": "receivedAt", "isAscending": false}]
    }, "tags"]]))?;
    let ids = reply.first().filter(|r| r[0] == "Email/query" && r[2] == "tags")
        .and_then(|r| r[1]["ids"].as_array()).ok_or("The server did not return message IDs.")?;
    let mut seen = HashSet::new();
    let ids: Vec<_> = ids.iter().take(limit).filter(|v| v.as_str().is_some_and(|id| seen.insert(id))).cloned().collect();
    let messages = client.get_all("Email/get", &client.account, &ids, Some(&json!(["id", "keywords"])))?;
    Ok(discover(messages.iter().filter(|m| m["id"].as_str().is_some_and(|id| seen.contains(id)))))
}

pub fn discover<'a>(messages: impl IntoIterator<Item = &'a Value>) -> Discovery {
    let mut counts = std::collections::BTreeMap::new();
    let mut seen = HashSet::new();
    for m in messages {
        if !m["id"].as_str().is_some_and(|id| seen.insert(id)) { continue; }
        let tags: HashSet<_> = message_ids(m).filter(|tag| valid_id(tag)).collect();
        for tag in tags {
            *counts.entry(tag.to_string()).or_insert(0) += 1;
        }
    }
    Discovery { scanned: seen.len(), found: counts.into_iter().collect() }
}

pub fn discovered_label(id: &str) -> String {
    let level = id.rsplit(SEPARATOR).next().unwrap_or(id);
    let label = level.replace(['-', '_'], " ");
    let label = label.trim();
    if label.is_empty() { level.to_string() } else { colour_label(label) }
}

/// Register the exact suffix already on the messages. Slugging it would give the tag a
/// different keyword. Read and save under the same settings lock as concurrent sync.
pub fn adopt(login: &str, id: &str) -> Result<(), String> {
    if !valid_id(id) { return Err("That keyword cannot be used as a tag.".into()); }
    crate::settings::with_live(|s| {
        let mut defs = parse(value_for(s.prefs.get(KEY), login));
        if defs.iter().any(|tag| tag.id == id) { return Ok(()); }
        let base = discovered_label(id);
        let mut label = base.clone();
        let mut suffix = 2;
        while name_taken(&defs, parent_of(id), &label, None) {
            label = format!("{base} ({suffix})");
            suffix += 1;
        }
        let color = next_colour(&defs).to_string();
        defs.push(TagDef { id: id.into(), label, color });
        if store(&mut s.prefs, login, to_value(&defs)) { s.save(); }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(id: &str) -> TagDef { TagDef { id: id.into(), label: id.rsplit('/').next().unwrap().into(), color: "blue".into() } }

    #[test]
    fn scan_requests_only_one_bounded_sample_and_preserves_exact_keywords() {
        let _scope = crate::settings::CacheScope::new();
        let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let requests = count.clone();
        let c = crate::jmap::Client::fake("https://tags.example.test", "acct", &[], move |calls| {
            Ok(calls.as_array().unwrap().iter().map(|call| {
                requests.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let args = &call[1];
                assert_eq!(args["accountId"], "acct");
                match call[0].as_str().unwrap() {
                    "Email/query" => {
                        assert_eq!(args["limit"], SCAN_LIMIT);
                        assert_eq!(args["sort"], json!([{"property":"receivedAt","isAscending":false}]));
                        json!(["Email/query", {"ids": (0..1_010).map(|n| format!("m{n}")).collect::<Vec<_>>()}, call[2]])
                    }
                    "Email/get" => {
                        assert_eq!(args["properties"], json!(["id","keywords"]));
                        let ids = args["ids"].as_array().unwrap();
                        assert!(ids.len() <= 500);
                        assert!(!ids.iter().any(|id| id == "m1000"));
                        let list = ids.iter().map(|id| json!({"id":id, "keywords":{
                            "$label:Work/Q3_Audit":true, "$label:bad//tag":true, "$flagged":true, "$label:off":false
                        }})).collect::<Vec<_>>();
                        json!(["Email/get", {"list": list}, call[2]])
                    }
                    _ => panic!("unexpected request {call}"),
                }
            }).collect())
        });
        let result = scan(&c).unwrap();
        assert_eq!(count.load(std::sync::atomic::Ordering::Relaxed), 3);
        assert_eq!(result.scanned, SCAN_LIMIT);
        assert_eq!(result.found, vec![("Work/Q3_Audit".into(), SCAN_LIMIT)]);
        adopt("scan-fixture", "Work/Q3_Audit").unwrap();
        adopt("scan-fixture", "Work/Q3_Audit").unwrap();
        assert_eq!(defs_for("scan-fixture").iter().filter(|d| d.id == "Work/Q3_Audit").count(), 1);
        assert!(!defs_for("another-login").iter().any(|d| d.id == "Work/Q3_Audit"));
    }

    #[test]
    fn renamed_parent_and_flat_paths() {
        let mut defs = vec![d("red")];
        rename(&mut defs, "red", "Urgent").unwrap();
        assert_eq!(add_path(&mut defs, "urgent/Now", "blue").unwrap(), "red/now");
        assert_eq!(rows(&defs, false)[1].label, "Urgent / Now");
        let other = add_path(&mut defs, "Red/Now", "blue").unwrap();
        assert!(!other.starts_with("red/"));
    }
    #[test]
    fn empty_id_levels_are_dropped() {
        let value = json!([{ "id": "/a" }, { "id": "a/" }, { "id": "a//b" }, { "id": "a/b" }]);
        assert_eq!(parse(Some(&value)).iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), vec!["a/b"]);
    }
    #[test]
    fn ids_follow_bulwark() {
        assert_eq!(normalize_level("  Work Stuff!! "), "work-stuff");
        assert_eq!(normalize_level("a/b"), "a-b");
        assert_eq!(normalize_level("Работа"), "");
        assert_eq!(choose_id(None, "Work", &[]), "work");
        assert_eq!(choose_id(Some("work"), "Clients", &[]), "work/clients");
        // taken slug or none: the generated level, then numbered
        let g = choose_id(None, "Работа", &[]);
        assert!(g.starts_with("tag-") && g.len() > 4, "{g}");
        assert_eq!(choose_id(None, "Work", &["WORK".into()]), generated_level("Work"));
        assert_eq!(choose_id(None, "Work", &["work".into(), generated_level("Work")]), format!("{}-2", generated_level("Work")));
        assert!(valid_id("work/clients") && !valid_id("a b") && !valid_id("a*b") && !valid_id(&"x".repeat(130)));
    }

    #[test]
    fn fnv_matches_javascript() {
        // FNV-1a 32 of "a" is 0xe40c292c = 3826002220, base 36 "1r9wi7g"
        assert_eq!(generated_level("A"), "tag-1r9wi7g");
    }

    #[test]
    fn tree_rows() {
        let defs = vec![d("work"), d("home"), d("work/clients"), d("work/clients/acme"), d("lost/child")];
        // off: every tag is its own root, in the user's order
        let flat = rows(&defs, false);
        assert_eq!(flat.iter().map(|r| (r.path.as_str(), r.depth)).collect::<Vec<_>>(),
            vec![("work", 0), ("home", 0), ("work/clients", 0), ("work/clients/acme", 0), ("lost/child", 0)]);
        assert!(flat.iter().all(|r| !r.kids && r.def.is_some()));
        // on: the tree the ids describe, each tag under its parent, a missing parent a group
        let t = rows(&defs, true);
        let order: Vec<(&str, i32, bool)> = t.iter().map(|r| (r.path.as_str(), r.depth, r.def.is_some())).collect();
        assert_eq!(order, vec![
            ("work", 0, true), ("work/clients", 1, true), ("work/clients/acme", 2, true),
            ("home", 0, true),
            ("lost", 0, false), ("lost/child", 1, true),
        ]);
        assert_eq!(t.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["work", "clients", "acme", "home", "lost", "child"]);
        // a level with tags under it says so; a leaf does not
        assert_eq!(t.iter().map(|r| r.kids).collect::<Vec<_>>(), [true, true, false, false, true, false]);
        // a group that is itself nested: every missing level shows
        let deep = vec![d("a/b/c")];
        let deep = rows(&deep, true);
        assert_eq!(deep.iter().map(|r| (r.path.as_str(), r.depth, r.def.is_some())).collect::<Vec<_>>(),
            vec![("a", 0, false), ("a/b", 1, false), ("a/b/c", 2, true)]);
        // a parent defined after its child stays where the child needed it, named by its own label
        let late = vec![d("work/clients"), d("work")];
        let late = rows(&late, true);
        assert_eq!(late.iter().map(|r| (r.path.as_str(), r.depth, r.def.is_some())).collect::<Vec<_>>(),
            vec![("work", 0, true), ("work/clients", 1, true)]);
        assert_eq!(late[0].label, "work");
        // no tags: no rows
        assert!(rows(&[], true).is_empty());
    }

    #[test]
    fn manage_tags() {
        let mut defs = vec![d("work"), d("home")];
        assert_eq!(add(&mut defs, Some("work"), "Clients").unwrap(), "work/clients");
        assert_eq!(defs.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["work", "work/clients", "home"]);
        assert!(add(&mut defs, Some("work"), "clients").is_err());
        assert!(add(&mut defs, None, " ").is_err());
        assert!(remove(&mut defs, "work").is_err());
        rename(&mut defs, "work/clients", "Customers").unwrap();
        assert_eq!(defs[1].label, "Customers");
        assert_eq!(defs[1].id, "work/clients");
        remove(&mut defs, "work/clients").unwrap();
        remove(&mut defs, "work").unwrap();
        assert_eq!(defs.len(), 1);
        set_color(&mut defs, "home", "teal");
        assert_eq!(defs[0].color, "teal");
    }

    #[test]
    fn make_rename_and_delete_tags() {
        let mut defs = vec![d("work"), d("home")];
        // a slash nests: the levels before the last are the parent's path
        assert_eq!(add_path(&mut defs, "Work/Clients", "indigo").unwrap(), "work/clients");
        assert_eq!(defs.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["work", "work/clients", "home"]);
        assert_eq!((defs[1].label.as_str(), defs[1].color.as_str()), ("Clients", "indigo"));
        // a parent that is not a tag yet still gives the path (the tree shows that level as a heading)
        assert_eq!(add_path(&mut defs, "lost/child", "red").unwrap(), "lost/child");
        // deeper, and the levels trimmed
        assert_eq!(add_path(&mut defs, " Work/Clients / Acme ", "lime").unwrap(), "work/clients/acme");
        // a name is unique at its own level, without case, but not across levels
        assert!(add_path(&mut defs, "work/CLIENTS", "blue").is_err());
        assert!(add_path(&mut defs, "Work/Clients/Acme", "blue").is_err());
        assert_eq!(add_path(&mut defs, "home/clients", "teal").unwrap(), "home/clients");
        // empty, blank and a blank level are refused
        for bad in ["", "  ", "/", "work/", "/work", "work//clients"] { assert!(add_path(&mut defs, bad, "blue").is_err(), "{bad}"); }
        // a name with no slug of its own gets a generated level
        let g = add_path(&mut defs, "Работа", "pink").unwrap();
        assert!(g.starts_with("tag-"), "{g}");
        // rename keeps the id and the tag's place, and refuses a name taken at its level
        add_path(&mut defs, "work/clients/other", "gray").unwrap();
        assert!(rename(&mut defs, "work/clients/acme", "OTHER").is_err(), "a sibling has that name");
        rename(&mut defs, "work/clients/acme", "Acme Ltd").unwrap();
        assert_eq!(defs.iter().find(|x| x.id == "work/clients/acme").map(|x| x.label.as_str()), Some("Acme Ltd"));
        assert!(rename(&mut defs, "work/clients/acme", "  ").is_err());
        assert!(rename(&mut defs, "gone", "x").is_err());
        // colours and their names, and the next colour the picker gives an unnamed one
        set_color(&mut defs, "work", "blue-dark");
        assert_eq!(colour_label("blue-dark"), "Blue dark");
        assert_eq!(colour_label("blue"), "Blue");
        assert_eq!(colour_label("#123abc"), "#123abc");
        assert_eq!(next_colour(&[]), "red");
        assert_eq!(next_colour(&defs), PALETTE[defs.len() % PALETTE.len()]);
        // delete takes the definition only, never messages; a parent stays while tags are under it
        assert!(remove(&mut defs, "work").is_err());
        remove(&mut defs, "work/clients/acme").unwrap();
        assert!(remove(&mut defs, "work/clients").is_err(), "a tag under it is left");
        remove(&mut defs, "work/clients/other").unwrap();
        remove(&mut defs, "work/clients").unwrap();
        assert!(!defs.iter().any(|x| x.id == "work/clients"));
        assert!(defs.iter().any(|x| x.id == "work"));
    }

    #[test]
    fn tags_are_saved_per_login() {
        // the page edits one account's tags: another login's list is not touched
        let mut prefs = serde_json::Map::new();
        let mut mine = vec![d("work")];
        add_path(&mut mine, "work/clients", "indigo").unwrap();
        assert!(store(&mut prefs, "login-a", to_value(&mine)));
        let mut theirs = vec![d("home")];
        assert!(store(&mut prefs, "login-b", to_value(&theirs)));
        let all = Value::Object(prefs.clone());
        let tags_of = |login: &str| parse(value_for(all.get(KEY), login));
        assert_eq!(tags_of("login-a"), mine);
        assert_eq!(tags_of("login-b"), theirs);
        // a tag made on one login is not in the other's list
        add_path(&mut theirs, "home/garden", "green").unwrap();
        assert!(store(&mut prefs, "login-b", to_value(&theirs)));
        let all = Value::Object(prefs);
        let tags_of = |login: &str| parse(value_for(all.get(KEY), login));
        assert_eq!(tags_of("login-a"), mine);
        assert_eq!(tags_of("login-b").len(), 2);
    }

    #[test]
    fn stored_tags_and_colours() {
        assert_eq!(parse(None), defaults());
        let v = json!([{"id": "work", "label": "Work", "color": "green-dark"}, {"id": "bad id"}, {"id": "x"}]);
        let p = parse(Some(&v));
        assert_eq!(p.len(), 2);
        assert_eq!(p[1].label, "x");
        assert_eq!(parse(Some(&to_value(&p))), p);
        assert_eq!(color_rgb("red"), 0xef4444);
        assert_eq!(color_rgb("green-dark"), 0x15803d);
        assert_eq!(color_rgb("#123abc"), 0x123abc);
        assert_eq!(color_rgb("nope"), 0x6b7280);
    }
}
