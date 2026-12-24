//! vCard (RFC 6350, plus 3.0 and 2.1 files) to and from JSContact cards (RFC 9553), as
//! Bulwark's lib/vcard.ts does it: import keeps types, labels, preference, dates as
//! PartialDate, photos as data: URIs, Apple grouped labels and the common X- properties;
//! export writes vCard 4.0 with folded CRLF lines.
use serde_json::{json, Map, Value};

/// Limits for hostile input (D-M5-03, D-M5-A03). A .vcf from a stranger is untrusted: none of
/// these can make the reader allocate without bound. Bulwark's lib/vcard.ts has none.
/// Longest file the reader takes, in characters.
pub const MAX_FILE_CHARS: usize = 16_000_000;
/// Cards read from one file; the rest are left out.
pub const MAX_CARDS: usize = 10_000;
/// Longest unfolded property line, in characters (a photo line has its own limit).
pub const MAX_LINE_CHARS: usize = 1_000_000;
/// Property lines kept per card.
pub const MAX_PROPS_PER_CARD: usize = 5_000;
/// Entries kept per kind (emails, phones, ...) on one card.
pub const MAX_ENTRIES: usize = 500;
/// A photo or a picked image above this many bytes (decoded) is refused before decoding.
pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
/// A picture above this many pixels is refused from its header, before any pixel is allocated.
pub const MAX_IMAGE_PIXELS: u64 = 40_000_000;
/// A PHOTO / LOGO line may be as long as its base64 text for `MAX_IMAGE_BYTES` plus its header.
const MAX_PHOTO_LINE_CHARS: usize = MAX_IMAGE_BYTES / 3 * 4 + 8192;

/// What the reader left out of a file, for the import summary.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct ParseReport {
    /// The file is above `MAX_FILE_CHARS`: nothing was read.
    pub file_too_large: bool,
    /// More than `MAX_CARDS` cards: the first ones were kept.
    pub cards_truncated: bool,
    /// Property lines above the line limit, dropped.
    pub lines_dropped: usize,
    /// Photos or logos dropped (too big, or not base64); their cards are kept.
    pub photos_dropped: usize,
}

impl ParseReport {
    /// Text for the import summary; empty when nothing was left out.
    pub fn note(&self) -> String {
        let mut v = vec![];
        if self.file_too_large { v.push(format!("The file is larger than {} million characters and was not read.", MAX_FILE_CHARS / 1_000_000)); }
        if self.cards_truncated { v.push(format!("Only the first {MAX_CARDS} contacts were read.")); }
        if self.photos_dropped > 0 { v.push(format!("{} photo{} too large or not valid and left out.", self.photos_dropped, if self.photos_dropped == 1 { " was" } else { "s were" })); }
        if self.lines_dropped > 0 { v.push(format!("{} line{} too long and skipped.", self.lines_dropped, if self.lines_dropped == 1 { " was" } else { "s were" })); }
        v.join(" ")
    }
}

/// Physical lines split at CRLF, LF or a lone CR, without collecting them.
struct RawLines<'a> { text: &'a str, pos: usize }

impl<'a> Iterator for RawLines<'a> {
    type Item = &'a str;
    fn next(&mut self) -> Option<&'a str> {
        let b = self.text.as_bytes();
        if self.pos >= b.len() { return None; }
        let start = self.pos;
        let mut i = start;
        while i < b.len() && b[i] != b'\n' && b[i] != b'\r' { i += 1; }
        let line = &self.text[start..i];
        self.pos = if i < b.len() && b[i] == b'\r' && b.get(i + 1) == Some(&b'\n') { i + 2 } else { (i + 1).min(b.len()) };
        Some(line)
    }
}

/// Unfolded lines (RFC 6350 section 3.2: a line break followed by one space or tab goes), with
/// vCard 2.1 quoted-printable soft breaks joined, one at a time so a big file is never copied.
/// Blank lines are skipped.
struct Logical<'a> { raw: std::iter::Peekable<RawLines<'a>> }

impl<'a> Logical<'a> {
    fn new(text: &'a str) -> Self { Logical { raw: RawLines { text, pos: 0 }.peekable() } }

    fn unfolded(&mut self) -> Option<String> {
        let mut l = self.raw.next()?.to_string();
        while let Some(n) = self.raw.peek() {
            if n.starts_with(' ') || n.starts_with('\t') { l.push_str(&n[1..]); self.raw.next(); } else { break; }
        }
        Some(l)
    }
}

impl Iterator for Logical<'_> {
    type Item = String;
    fn next(&mut self) -> Option<String> {
        loop {
            let mut l = self.unfolded()?;
            if l.ends_with('=') && l.to_ascii_uppercase().contains(";ENCODING=QUOTED-PRINTABLE") {
                while l.ends_with('=') {
                    let Some(n) = self.unfolded() else { break };
                    l.pop();
                    l.push_str(&n);
                }
            }
            if !l.trim().is_empty() { return Some(l); }
        }
    }
}

/// Whether a property line is within the line limit (a PHOTO or LOGO line has its own).
fn line_allowed(line: &str) -> bool {
    if line.len() <= MAX_LINE_CHARS { return true; }
    let chars = line.chars().count();
    if chars <= MAX_LINE_CHARS { return true; }
    let head = line.split([';', ':']).next().unwrap_or("");
    let name = head.rsplit('.').next().unwrap_or(head);
    (name.eq_ignore_ascii_case("PHOTO") || name.eq_ignore_ascii_case("LOGO")) && chars <= MAX_PHOTO_LINE_CHARS
}

/// Whether base64 text is plausible and decodes to at most `MAX_IMAGE_BYTES`, judged from its
/// length alone (nothing is decoded here).
pub fn base64_ok(data: &str) -> bool {
    let body = data.trim_end_matches('=');
    !body.is_empty() && data.len() - body.len() <= 2
        && body.len() * 3 / 4 <= MAX_IMAGE_BYTES
        && body.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
}

/// A media type that is safe to write into a data: URI or a parameter, or None.
fn safe_mime(m: &str) -> Option<&str> {
    let ok = !m.is_empty() && m.len() <= 100 && m.matches('/').count() == 1
        && m.bytes().all(|c| c.is_ascii_alphanumeric() || b"/+.-_".contains(&c));
    ok.then_some(m)
}

/// RFC 6868 caret decoding of a parameter value.
fn decode_param(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '^' {
            match it.peek() {
                Some('n') => { out.push('\n'); it.next(); continue; }
                Some('^') => { out.push('^'); it.next(); continue; }
                Some('\'') => { out.push('"'); it.next(); continue; }
                _ => {}
            }
        }
        out.push(c);
    }
    out
}

fn split_quoted(s: &str, delim: char) -> Vec<String> {
    let mut out = vec![];
    let mut buf = String::new();
    let mut q = false;
    for c in s.chars() {
        if c == '"' { q = !q; buf.push(c); continue; }
        if c == delim && !q { out.push(std::mem::take(&mut buf)); continue; }
        buf.push(c);
    }
    out.push(buf);
    out
}

fn value_colon(line: &str) -> Option<usize> {
    let mut q = false;
    for (i, c) in line.char_indices() {
        if c == '"' { q = !q; continue; }
        if c == ':' && !q { return Some(i); }
    }
    None
}

fn split_group(key: &str) -> (String, String) {
    if let Some(dot) = key.find('.') {
        let before = &key[..dot];
        if !before.contains(';') && !before.is_empty() && before.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return (before.to_lowercase(), key[dot + 1..].to_string());
        }
    }
    (String::new(), key.to_string())
}

fn apple_label(v: &str) -> String {
    v.strip_prefix("_$!<").and_then(|x| x.strip_suffix(">!$_")).unwrap_or(v).to_string()
}

fn encode_param(s: &str) -> String { s.replace('^', "^^").replace('"', "^'").replace('\n', "^n") }

fn strip_scheme(v: &str, scheme: &str) -> String {
    let p = format!("{scheme}:");
    if v.get(..p.len()).is_some_and(|prefix| prefix.eq_ignore_ascii_case(&p)) {
        v[p.len()..].to_string()
    } else {
        v.to_string()
    }
}

/// Text value escapes (one pass; `\:` is not standard but Google writes it).
pub fn decode_value(raw: &str) -> String {
    let mut out = String::new();
    let mut it = raw.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.peek().copied() {
                Some('n') | Some('N') => { out.push('\n'); it.next(); continue; }
                Some(x @ ('\\' | ',' | ';' | ':')) => { out.push(x); it.next(); continue; }
                _ => {}
            }
        }
        out.push(c);
    }
    out
}

/// Split a structured text value before decoding its escaped delimiters.
fn split_escaped(raw: &str, delim: char) -> impl Iterator<Item = &str> {
    let mut escaped = false;
    raw.split(move |ch| {
        let split = !escaped && ch == delim;
        escaped = !escaped && ch == '\\';
        split
    })
}

const ADR_KINDS: [&str; 7] = ["postOfficeBox", "apartment", "name", "locality", "region", "postcode", "country"];

pub fn encode_value(v: &str) -> String {
    v.replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,").replace('\n', "\\n")
}

fn decode_qp(input: &str) -> String {
    let b = input.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'=' {
            if let (Some(h), Some(l)) = (b.get(i + 1).and_then(|c| (*c as char).to_digit(16)), b.get(i + 2).and_then(|c| (*c as char).to_digit(16))) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn parse_params(s: &str) -> Map<String, Value> {
    let mut p = Map::new();
    // Every TYPE value (repeated TYPE=, bare WORK/HOME/...) is collected here and joined once, so a line of
    // 200 000 repeats costs linear time; at most MAX_ENTRIES are kept.
    let mut types: Vec<String> = vec![];
    let add_type = |t: String, types: &mut Vec<String>| { if types.len() < MAX_ENTRIES { types.push(t); } };
    for part in split_quoted(s, ';') {
        if part.is_empty() { continue; }
        if let Some(eq) = part.find('=') {
            let name = part[..eq].to_uppercase();
            let mut raw = part[eq + 1..].to_string();
            if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') { raw = raw[1..raw.len() - 1].to_string(); }
            let val = decode_param(&raw);
            // repeated TYPE params add up (TYPE=WORK;TYPE=VOICE)
            if name == "TYPE" { add_type(val, &mut types); continue; }
            p.insert(name, json!(val));
        } else {
            let up = part.to_uppercase();
            if up == "QUOTED-PRINTABLE" || up == "BASE64" { p.insert("ENCODING".into(), json!(up)); }
            else if ["WORK", "HOME", "CELL", "FAX", "VOICE", "PREF", "PAGER", "VIDEO", "TEXT", "TEXTPHONE", "INTERNET", "PGP", "X509"].contains(&up.as_str()) {
                add_type(up, &mut types);
            }
        }
    }
    if !types.is_empty() { p.insert("TYPE".into(), json!(types.join(","))); }
    p
}

fn pstr<'a>(p: &'a Map<String, Value>, k: &str) -> Option<&'a str> { p.get(k).and_then(|v| v.as_str()).filter(|s| !s.is_empty()) }

fn pref(p: &Map<String, Value>) -> Option<i64> {
    if let Some(n) = pstr(p, "PREF").and_then(|v| v.trim().parse().ok()) { return Some(n); }
    if pstr(p, "TYPE").is_some_and(|t| t.to_uppercase().split(',').any(|x| x.trim() == "PREF")) { return Some(1); }
    None
}

fn contexts(t: Option<&str>) -> Option<Value> {
    let t = t?.to_uppercase();
    let types: Vec<&str> = t.split(',').map(str::trim).collect();
    let mut m = Map::new();
    if types.contains(&"WORK") { m.insert("work".into(), json!(true)); }
    if types.contains(&"HOME") { m.insert("private".into(), json!(true)); }
    if m.is_empty() { None } else { Some(Value::Object(m)) }
}

const TEL_FEATURES: [(&str, &str); 9] = [("CELL", "mobile"), ("MOBILE", "mobile"), ("VOICE", "voice"), ("FAX", "fax"), ("PAGER", "pager"),
    ("VIDEO", "video"), ("TEXT", "text"), ("TEXTPHONE", "textphone"), ("MAIN-NUMBER", "main-number")];

fn phone_features(t: Option<&str>) -> Option<Value> {
    let t = t?.to_uppercase();
    let mut m = Map::new();
    for x in t.split(',') {
        if let Some((_, f)) = TEL_FEATURES.iter().find(|(k, _)| *k == x.trim()) { m.insert(f.to_string(), json!(true)); }
    }
    if m.is_empty() { None } else { Some(Value::Object(m)) }
}

fn feature_types(f: &Value) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    if let Some(o) = f.as_object() {
        for (k, on) in o {
            if *on != true { continue; }
            let kl = k.to_lowercase();
            let t = match kl.as_str() { "mobile" | "cell" => Some("CELL".to_string()), _ => TEL_FEATURES.iter().find(|(_, v)| *v == kl).map(|(t, _)| t.to_string()) };
            let t = t.or_else(|| (kl.starts_with("x-") && kl[2..].chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).then(|| k.to_uppercase()));
            if let Some(t) = t { if !out.contains(&t) { out.push(t); } }
        }
    }
    out
}

fn context_type(c: &Value) -> &'static str {
    match (c["work"] == true, c["private"] == true) {
        (true, true) => "WORK,HOME",
        (true, false) => "WORK",
        (false, true) => "HOME",
        (false, false) => "",
    }
}

/// A vCard DATE / DATE-AND-OR-TIME as a JSContact PartialDate (time dropped).
pub fn parse_date(value: &str, params: &Map<String, Value>) -> Option<Value> {
    if pstr(params, "VALUE").is_some_and(|v| v.eq_ignore_ascii_case("text")) { return None; }
    let d = value.trim().split(['T', ' ']).next().unwrap_or("");
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    let n = |s: &str| s.parse::<i64>().ok();
    let mk = |y: Option<i64>, m: Option<i64>, dd: Option<i64>| -> Option<Value> {
        if m.is_some_and(|m| !(1..=12).contains(&m)) || dd.is_some_and(|d| !(1..=31).contains(&d)) { return None; }
        let mut o = Map::new();
        o.insert("@type".into(), json!("PartialDate"));
        if let Some(y) = y { o.insert("year".into(), json!(y)); }
        if let Some(m) = m { o.insert("month".into(), json!(m)); }
        if let Some(dd) = dd { o.insert("day".into(), json!(dd)); }
        if o.len() > 1 { Some(Value::Object(o)) } else { None }
    };
    if let Some(r) = d.strip_prefix("---") { return if r.len() == 2 && digits(r) { mk(None, None, n(r)) } else { None }; }
    if let Some(r) = d.strip_prefix("--") {
        let r2 = r.replace('-', "");
        return match r2.len() { 4 if digits(&r2) => mk(None, n(&r2[..2]), n(&r2[2..])), 2 if digits(&r2) && !r.contains('-') => mk(None, n(&r2), None), _ => None };
    }
    let compact = d.replace('-', "");
    if compact.len() == 8 && digits(&compact) && (d.len() == 8 || d.len() == 10) { return mk(n(&compact[..4]), n(&compact[4..6]), n(&compact[6..])); }
    if d.len() == 7 && d.as_bytes()[4] == b'-' && digits(&d[..4]) && digits(&d[5..]) { return mk(n(&d[..4]), n(&d[5..]), None); }
    if d.len() == 4 && digits(d) { return mk(n(d), None, None); }
    None
}

/// A JSContact anniversary date (PartialDate, Timestamp or string) as a vCard 4.0 date.
pub fn date_to_vcard(d: &Value) -> String {
    if let Some(s) = d.as_str() { return s.to_string(); }
    if let Some(u) = d["utc"].as_str() { return u.split('T').next().unwrap_or("").replace('-', ""); }
    let (y, m, dd) = (d["year"].as_i64(), d["month"].as_i64(), d["day"].as_i64());
    match (y, m, dd) {
        (Some(y), Some(m), Some(dd)) => format!("{y:04}{m:02}{dd:02}"),
        (None, Some(m), Some(dd)) => format!("--{m:02}{dd:02}"),
        (Some(y), Some(m), None) => format!("{y:04}-{m:02}"),
        (Some(y), None, None) => format!("{y}"),
        _ => String::new(),
    }
}

const X_ONLINE: [(&str, &str); 23] = [
    ("X-AIM", "AIM"), ("X-ICQ", "ICQ"), ("X-JABBER", "Jabber"), ("X-MSN", "MSN"), ("X-MS-IMADDRESS", "Skype"), ("X-YAHOO", "Yahoo"),
    ("X-SKYPE", "Skype"), ("X-SKYPE-USERNAME", "Skype"), ("X-GADUGADU", "Gadu-Gadu"), ("X-GROUPWISE", "GroupWise"), ("X-GOOGLE-TALK", "Google Talk"),
    ("X-GOOGLETALK", "Google Talk"), ("X-TWITTER", "Twitter"), ("X-MASTODON", "Mastodon"), ("X-MATRIX", "Matrix"), ("X-TELEGRAM", "Telegram"),
    ("X-SIGNAL", "Signal"), ("X-DISCORD", "Discord"), ("X-QQ", "QQ"), ("X-WECHAT", "WeChat"), ("X-FACEBOOK", "Facebook"), ("X-INSTAGRAM", "Instagram"),
    ("X-LINKEDIN", "LinkedIn"),
];

const RELATION_LABELS: [(&str, &str); 22] = [
    ("spouse", "spouse"), ("wife", "spouse"), ("husband", "spouse"), ("partner", "sweetheart"), ("domestic partner", "sweetheart"), ("friend", "friend"),
    ("child", "child"), ("son", "child"), ("daughter", "child"), ("parent", "parent"), ("father", "parent"), ("mother", "parent"), ("brother", "sibling"),
    ("sister", "sibling"), ("sibling", "sibling"), ("relative", "kin"), ("assistant", "colleague"), ("manager", "colleague"), ("colleague", "colleague"),
    ("referred by", "contact"), ("kin", "kin"), ("sweetheart", "sweetheart"),
];

fn relation_from_label(l: &str) -> Option<&'static str> {
    let l = l.trim().to_lowercase();
    RELATION_LABELS.iter().find(|(k, _)| *k == l).map(|(_, v)| *v)
}

fn next_key(m: &Map<String, Value>, prefix: &str) -> String {
    let mut i = m.len();
    loop { let k = format!("{prefix}{i}"); if !m.contains_key(&k) { return k; } i += 1; }
}

fn push(card: &mut Map<String, Value>, map: &str, prefix: &str, v: Value) {
    let _ = push_key(card, map, prefix, v);
}

fn push_key(card: &mut Map<String, Value>, map: &str, prefix: &str, v: Value) -> Option<String> {
    let m = card.entry(map.to_string()).or_insert_with(|| json!({}));
    if let Some(o) = m.as_object_mut() {
        if o.len() >= MAX_ENTRIES { return None; }
        let k = next_key(o, prefix);
        o.insert(k.clone(), v);
        return Some(k);
    }
    None
}

fn normalize_geo(g: &str) -> String {
    let g = g.trim();
    if g.get(..4).is_some_and(|prefix| prefix.eq_ignore_ascii_case("geo:")) {
        g.to_string()
    } else {
        format!("geo:{}", g.replace(';', ","))
    }
}

fn expertise_level_from_vcard(level: &str) -> String {
    match level {
        "beginner" => "low".into(),
        "average" => "medium".into(),
        "expert" => "high".into(),
        other => other.into(),
    }
}

fn expertise_level_to_vcard(level: &str) -> &str {
    match level {
        "low" => "beginner",
        "medium" => "average",
        "high" => "expert",
        other => other,
    }
}

enum ParsedTz {
    Iana(String),
    RawOffset(String),
}

/// Parse a UTC offset in vCard 3.0 (`±HH:MM`), vCard 4.0 (`±HHMM`), or short (`±HH`) form.
fn parse_utc_offset(s: &str) -> Option<(char, i32, i32)> {
    let rest = s.strip_prefix(['+', '-'])?;
    let sign_char = if s.starts_with('-') { '-' } else { '+' };
    let (hours, minutes) = if let Some((h, m)) = rest.split_once(':') {
        if h.len() == 2 && m.len() == 2 && h.bytes().all(|b| b.is_ascii_digit()) && m.bytes().all(|b| b.is_ascii_digit()) {
            h.parse::<i32>().ok().zip(m.parse::<i32>().ok())?
        } else {
            return None;
        }
    } else if rest.len() == 4 && rest.bytes().all(|b| b.is_ascii_digit()) {
        rest[..2].parse::<i32>().ok().zip(rest[2..].parse::<i32>().ok())?
    } else if rest.len() == 2 && rest.bytes().all(|b| b.is_ascii_digit()) {
        (rest.parse::<i32>().ok()?, 0)
    } else {
        return None;
    };
    (hours <= 23 && minutes <= 59).then_some((sign_char, hours, minutes))
}

/// Format an unrepresentable UTC offset for vCard 4.0 export (RFC 6350 §4.7: `±HHMM`).
fn utc_offset_to_vcard(raw: &str) -> String {
    let s = raw.trim();
    if let Some((sign_char, hours, minutes)) = parse_utc_offset(s) {
        format!("{sign_char}{hours:02}{minutes:02}")
    } else {
        s.to_string()
    }
}

/// RFC 9555 §2.8.2: convert representable whole-hour UTC offsets (-12..=+14) to IANA
/// `Etc/UTC` / `Etc/GMT±H` names (with inverted sign), and keep unrepresentable offsets
/// separate from `Address.timeZone` (RFC 9553 §2.5.1), normalised to RFC 7095 §3.5.9
/// jCard `±HH:MM` syntax.
fn parse_tz(raw: &str) -> Option<ParsedTz> {
    let s = raw.trim();
    if s.is_empty() { return None; }
    if s.eq_ignore_ascii_case("Z") {
        return Some(ParsedTz::Iana("Etc/UTC".into()));
    }
    if s.starts_with(['+', '-']) {
        if let Some((sign_char, hours, minutes)) = parse_utc_offset(s) {
            let signed = if sign_char == '-' { -hours } else { hours };
            if minutes == 0 && (-12..=14).contains(&signed) {
                let iana = if signed == 0 {
                    "Etc/UTC".to_string()
                } else if signed > 0 {
                    format!("Etc/GMT-{signed}")
                } else {
                    format!("Etc/GMT+{}", -signed)
                };
                return Some(ParsedTz::Iana(iana));
            }
            return Some(ParsedTz::RawOffset(format!("{sign_char}{hours:02}:{minutes:02}")));
        }
        return Some(ParsedTz::RawOffset(s.to_string()));
    }
    Some(ParsedTz::Iana(s.to_string()))
}

fn alloc_group(prefix: &str, next: &mut usize, reserved: &mut std::collections::HashSet<String>) -> String {
    loop {
        let g = format!("{prefix}{}", *next);
        *next += 1;
        if reserved.insert(g.to_ascii_lowercase()) {
            return g;
        }
    }
}

fn push_labeled(
    l: &mut Vec<String>,
    next_item: &mut usize,
    reserved: &mut std::collections::HashSet<String>,
    prop_line: String,
    label: Option<&str>,
    existing_group: Option<&str>,
) {
    let label = label.filter(|s| !s.is_empty());
    match (existing_group, label) {
        (Some(g), Some(lab)) => {
            l.push(format!("{g}.{prop_line}"));
            l.push(format!("{g}.X-ABLabel:{}", encode_value(lab)));
        }
        (Some(g), None) => l.push(format!("{g}.{prop_line}")),
        (None, Some(lab)) => {
            let g = alloc_group("item", next_item, reserved);
            l.push(format!("{g}.{prop_line}"));
            l.push(format!("{g}.X-ABLabel:{}", encode_value(lab)));
        }
        (None, None) => l.push(prop_line),
    }
}

fn safe_token(s: &str) -> Option<&str> {
    let s = s.trim();
    (!s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')).then_some(s)
}

/// Set `map[key]`, unless the map already has `MAX_ENTRIES` entries and the key is new.
fn put_keyed(card: &mut Map<String, Value>, map: &str, key: &str, v: Value) {
    let m = card.entry(map.to_string()).or_insert_with(|| json!({}));
    if let Some(o) = m.as_object_mut() {
        if o.len() >= MAX_ENTRIES && !o.contains_key(key) { return; }
        o.insert(key.to_string(), v);
    }
}

fn clean(v: Value) -> Value {
    match v {
        Value::Object(o) => Value::Object(o.into_iter().filter(|(_, x)| !x.is_null()).collect()),
        x => x,
    }
}

/// Every card in a .vcf file. Cards with no name, email or organisation are skipped (not
/// groups). Ids are left out; `uid` is kept when the file has one. Hostile input is bounded
/// (see the `MAX_*` limits); use `parse_report` to learn what was left out.
#[allow(dead_code)]
pub fn parse(vcf: &str) -> Vec<Value> { parse_report(vcf).0 }

/// `parse`, with what the limits left out. A BEGIN inside a card starts the card over (no
/// nesting); a card keeps at most `MAX_PROPS_PER_CARD` property lines.
pub fn parse_report(vcf: &str) -> (Vec<Value>, ParseReport) {
    let mut rep = ParseReport::default();
    let mut out = vec![];
    if vcf.len() > MAX_FILE_CHARS && vcf.chars().count() > MAX_FILE_CHARS { rep.file_too_large = true; return (out, rep); }
    let mut cur: Option<Vec<(String, String, String)>> = None;
    for line in Logical::new(vcf) {
        if !line_allowed(&line) { rep.lines_dropped += 1; continue; }
        let t = line.trim();
        if t.eq_ignore_ascii_case("BEGIN:VCARD") { cur = Some(vec![]); continue; }
        if t.eq_ignore_ascii_case("END:VCARD") {
            if let Some(props) = cur.take() {
                if let Some(c) = build(props, &mut rep) {
                    if out.len() >= MAX_CARDS { rep.cards_truncated = true; break; }
                    out.push(c);
                }
            }
            continue;
        }
        if let Some(props) = cur.as_mut() {
            if props.len() >= MAX_PROPS_PER_CARD { continue; }
            let Some(ci) = value_colon(t).filter(|c| *c >= 1) else { continue };
            let (group, key) = split_group(&t[..ci]);
            props.push((group, key, t[ci + 1..].to_string()));
        }
    }
    (out, rep)
}

fn build(props: Vec<(String, String, String)>, rep: &mut ParseReport) -> Option<Value> {
    // Apple grouped labels: item1.TEL + item1.X-ABLABEL
    let mut labels: std::collections::HashMap<String, String> = Default::default();
    for (g, k, v) in &props {
        if !g.is_empty() && split_quoted(k, ';')[0].eq_ignore_ascii_case("X-ABLABEL") { labels.insert(g.clone(), apple_label(&decode_value(v))); }
    }
    let mut card = Map::new();
    card.insert("@type".into(), json!("Card"));
    card.insert("version".into(), json!("1.0"));
    let (mut birth_place, mut death_place, mut maiden): (Option<String>, Option<String>, Option<String>) = (None, None, None);
    let mut name: Option<Map<String, Value>> = None;
    let mut org_groups: std::collections::HashMap<String, Option<String>> = Default::default();
    let mut title_groups: Vec<(String, String)> = vec![];
    let mut addr_groups: Vec<(String, String)> = vec![];
    let mut top_geo: Vec<(String, Option<Value>, String)> = vec![];
    let mut top_tz: Vec<(String, Option<Value>, String)> = vec![];
    for (g, key, raw_val) in props {
        let mut segs = split_quoted(&key, ';');
        let prop = segs.remove(0).to_uppercase();
        let mut params = parse_params(&segs.join(";"));
        if let Some(l) = labels.get(&g) { if !params.contains_key("X-ABLABEL") { params.insert("X-ABLABEL".into(), json!(l)); } }
        let pf = pref(&params);
        let qp = pstr(&params, "ENCODING").is_some_and(|e| e.eq_ignore_ascii_case("QUOTED-PRINTABLE"));
        let decoded = if qp { decode_qp(&raw_val) } else { raw_val.clone() };
        let val = decode_value(&decoded);
        let label = pstr(&params, "X-ABLABEL").map(String::from);
        let ty = pstr(&params, "TYPE").map(String::from);
        let ctx = contexts(ty.as_deref());
        match prop.as_str() {
            "FN" => {
                let n = name.get_or_insert_with(Map::new);
                if !n.contains_key("components") {
                    let parts: Vec<&str> = val.split(' ').collect();
                    let mut comps = vec![];
                    if parts.len() >= 2 { comps.push(json!({"kind": "given", "value": parts[0]})); comps.push(json!({"kind": "surname", "value": parts[1..].join(" ")})); }
                    else if parts.len() == 1 && !parts[0].is_empty() { comps.push(json!({"kind": "given", "value": parts[0]})); }
                    n.insert("components".into(), json!(comps));
                    n.insert("isOrdered".into(), json!(true));
                    n.insert("_fromFn".into(), json!(true));
                }
                if !n.contains_key("full") { n.insert("full".into(), json!(val)); }
            }
            "N" => {
                let p: Vec<&str> = val.split(';').collect();
                let g = |i: usize| p.get(i).copied().unwrap_or("");
                let mut comps = vec![];
                for (i, kind) in [(3, "title"), (1, "given"), (2, "given2"), (0, "surname"), (4, "generation")] {
                    if !g(i).is_empty() { comps.push(json!({"kind": kind, "value": g(i)})); }
                }
                if !comps.is_empty() {
                    let n = name.get_or_insert_with(Map::new);
                    n.insert("components".into(), json!(comps));
                    n.insert("isOrdered".into(), json!(true));
                    n.remove("_fromFn");
                }
            }
            "EMAIL" => push(&mut card, "emails", "e", clean(json!({"@type": "EmailAddress", "address": strip_scheme(&val, "mailto"), "contexts": ctx, "label": label, "pref": pf}))),
            "TEL" => push(&mut card, "phones", "p", clean(json!({"@type": "Phone", "number": strip_scheme(&val, "tel"), "contexts": ctx, "features": phone_features(ty.as_deref()), "label": label, "pref": pf}))),
            "ORG" => {
                // the organisation name and at most MAX_ENTRIES units
                let mut raw_parts = split_escaped(&decoded, ';');
                let org_name = raw_parts.next().map(decode_value).unwrap_or_default();
                let units: Vec<Value> = raw_parts.map(decode_value).filter(|u| !u.is_empty()).take(MAX_ENTRIES)
                    .map(|u| json!({"@type": "OrgUnit", "name": u})).collect();
                if !org_name.is_empty() || !units.is_empty() {
                    let mut o = Map::new();
                    o.insert("@type".into(), json!("Organization"));
                    if !org_name.is_empty() { o.insert("name".into(), json!(org_name)); }
                    if !units.is_empty() { o.insert("units".into(), json!(units)); }
                    if let Some(c) = ctx { o.insert("contexts".into(), c); }
                    if let Some(p) = pf { o.insert("pref".into(), json!(p)); }
                    if let Some(lab) = label { o.insert("label".into(), json!(lab)); }
                    if let Some(sa) = pstr(&params, "SORT-AS") { o.insert("sortAs".into(), json!(sa)); }
                    if let Some(k) = push_key(&mut card, "organizations", "o", Value::Object(o)) {
                        if !g.is_empty() {
                            org_groups.entry(g.clone()).and_modify(|slot| *slot = None).or_insert(Some(k));
                        }
                    }
                }
            }
            "ADR" => {
                let mut comps = vec![];
                for (raw, kind) in split_escaped(&decoded, ';').zip(ADR_KINDS) {
                    for value in split_escaped(raw, ',').filter(|v| !v.is_empty()).map(decode_value) {
                        comps.push(json!({"kind": kind, "value": value}));
                    }
                }
                let (tz_iana, tz_raw) = match pstr(&params, "TZ").and_then(parse_tz) {
                    Some(ParsedTz::Iana(z)) => (Some(z), None),
                    Some(ParsedTz::RawOffset(r)) => (None, Some(r)),
                    None => (None, None),
                };
                let vcard_params = tz_raw.map(|r| json!({"tz": r}));
                let a = clean(json!({"@type": "Address", "components": comps, "countryCode": pstr(&params, "CC"), "full": pstr(&params, "LABEL"),
                    "coordinates": pstr(&params, "GEO").map(normalize_geo), "timeZone": tz_iana, "vCardParams": vcard_params,
                    "contexts": ctx, "label": label, "pref": pf}));
                if let Some(k) = push_key(&mut card, "addresses", "a", a) {
                    if !g.is_empty() { addr_groups.push((k, g.clone())); }
                }
            }
            "GEO" => if !val.trim().is_empty() { top_geo.push((g.clone(), ctx, normalize_geo(&val))); },
            "TZ" => match parse_tz(&val) {
                Some(ParsedTz::Iana(z)) => top_tz.push((g.clone(), ctx, z)),
                Some(ParsedTz::RawOffset(r)) => {
                    let mut vp = Map::new();
                    if let Some(t) = &ty {
                        let low = t.to_lowercase();
                        if !low.is_empty() { vp.insert("type".into(), json!(low)); }
                    }
                    if !g.is_empty() { vp.insert("group".into(), json!(g)); }
                    let arr = card.entry("vCardProps".to_string()).or_insert_with(|| json!([]));
                    if let Some(a) = arr.as_array_mut() {
                        if a.len() < MAX_ENTRIES {
                            a.push(json!(["tz", Value::Object(vp), "utc-offset", r]));
                        }
                    }
                }
                None => {}
            },
            "NOTE" => push(&mut card, "notes", "n", json!({"@type": "Note", "note": val})),
            "NICKNAME" => for nick in split_escaped(&decoded, ',').map(decode_value).map(|s| s.trim().to_string()).filter(|x| !x.is_empty()) {
                push(&mut card, "nicknames", "k", clean(json!({"@type": "Nickname", "name": nick, "contexts": ctx.clone(), "pref": pf, "label": label.clone()})));
            },
            "UID" => { card.insert("uid".into(), json!(val)); }
            "KIND" | "X-ADDRESSBOOKSERVER-KIND" => {
                let k = val.to_lowercase();
                if ["group", "individual", "org", "location", "device", "application"].contains(&k.as_str()) { card.insert("kind".into(), json!(k)); }
            }
            "MEMBER" | "X-ADDRESSBOOKSERVER-MEMBER" => {
                put_keyed(&mut card, "members", val.strip_prefix("urn:uuid:").unwrap_or(&val), json!(true));
            }
            "PHOTO" | "LOGO" => {
                let kind = if prop == "LOGO" { "logo" } else { "photo" };
                let enc = pstr(&params, "ENCODING").map(str::to_uppercase);
                let t = pstr(&params, "TYPE").unwrap_or("");
                let mt = pstr(&params, "MEDIATYPE").map(String::from).unwrap_or_else(|| {
                    if t.contains('/') { t.to_string() } else if ["JPEG", "JPG", "PNG", "GIF", "WEBP", "HEIC", "BMP", "SVG"].contains(&t.to_uppercase().as_str()) { t.to_string() } else { String::new() }
                });
                if enc.as_deref() == Some("B") || enc.as_deref() == Some("BASE64") {
                    // the text must be base64 and within the size limit; a bad photo is dropped, its card kept
                    let data: String = raw_val.chars().filter(|c| !c.is_whitespace()).collect();
                    if !base64_ok(&data) { rep.photos_dropped += 1; continue; }
                    let mime = if mt.contains('/') { safe_mime(&mt).unwrap_or("image/jpeg").to_string() }
                        else if !mt.is_empty() { format!("image/{}", mt.to_lowercase().replace("jpg", "jpeg")) } else { "image/jpeg".into() };
                    let mime = safe_mime(&mime).unwrap_or("image/jpeg").to_string();
                    push(&mut card, "media", "m", json!({"@type": "Media", "kind": kind, "uri": format!("data:{mime};base64,{data}"), "mediaType": mime}));
                } else if val.starts_with("data:") {
                    // only a base64 data: URI within the size limit
                    match parse_data_uri(&val) {
                        Some((_, data)) if base64_ok(&data) => push(&mut card, "media", "m", clean(json!({"@type": "Media", "kind": kind, "uri": val, "mediaType": if mt.contains('/') { safe_mime(&mt).map(String::from) } else { None }}))),
                        _ => rep.photos_dropped += 1,
                    }
                } else if val.starts_with("http://") || val.starts_with("https://") {
                    // a web link is kept as it is and never fetched (D-M5-A08)
                    push(&mut card, "media", "m", clean(json!({"@type": "Media", "kind": kind, "uri": val, "mediaType": if mt.contains('/') { safe_mime(&mt).map(String::from) } else { None }})));
                }
            }
            "TITLE" | "ROLE" => {
                let kind = if prop == "ROLE" { "role" } else { "title" };
                if let Some(k) = push_key(&mut card, "titles", "t", json!({"@type": "Title", "name": val, "kind": kind})) {
                    if !g.is_empty() { title_groups.push((k, g.clone())); }
                }
            }
            "CALURI" | "FBURL" => {
                let kind = if prop == "FBURL" { "freeBusy" } else { "calendar" };
                let mt = pstr(&params, "MEDIATYPE").and_then(safe_mime).map(String::from);
                push(&mut card, "calendars", "c", clean(json!({"@type": "Calendar", "kind": kind, "uri": val, "contexts": ctx, "pref": pf, "label": label, "mediaType": mt})));
            }
            "CALADRURI" => {
                push(&mut card, "schedulingAddresses", "sa", clean(json!({"@type": "SchedulingAddress", "uri": val, "contexts": ctx, "pref": pf, "label": label})));
            }
            "KEY" => {
                let enc = pstr(&params, "ENCODING").map(str::to_uppercase);
                let t = pstr(&params, "TYPE").unwrap_or("");
                let mt_param = pstr(&params, "MEDIATYPE").and_then(safe_mime).map(String::from);
                if enc.as_deref() == Some("B") || enc.as_deref() == Some("BASE64") {
                    let data: String = raw_val.chars().filter(|c| !c.is_whitespace()).collect();
                    if base64_ok(&data) {
                        let mime = mt_param.clone().or_else(|| {
                            let up = t.to_uppercase();
                            if up.split(',').any(|x| x.trim() == "PGP") { Some("application/pgp-keys".into()) }
                            else if up.split(',').any(|x| x.trim() == "X509") { Some("application/x-x509-user-cert".into()) }
                            else if t.contains('/') { safe_mime(t).map(String::from) }
                            else { None }
                        });
                        let uri = format!("data:{};base64,{data}", mime.as_deref().unwrap_or(""));
                        push(&mut card, "cryptoKeys", "ck", clean(json!({"@type": "CryptoKey", "uri": uri, "mediaType": mime, "contexts": ctx, "pref": pf, "label": label})));
                    }
                } else if val.starts_with("data:") {
                    let ok = match parse_data_uri(&val) {
                        Some((_, data)) => base64_ok(&data),
                        None => true,
                    };
                    if ok {
                        push(&mut card, "cryptoKeys", "ck", clean(json!({"@type": "CryptoKey", "uri": val, "mediaType": mt_param, "contexts": ctx, "pref": pf, "label": label})));
                    }
                } else if !val.is_empty() {
                    push(&mut card, "cryptoKeys", "ck", clean(json!({"@type": "CryptoKey", "uri": val, "mediaType": mt_param, "contexts": ctx, "pref": pf, "label": label})));
                }
            }
            "ORG-DIRECTORY" | "SOURCE" => {
                let kind = if prop == "SOURCE" { "entry" } else { "directory" };
                let idx = pstr(&params, "INDEX").and_then(|v| v.trim().parse::<i64>().ok());
                let mt = pstr(&params, "MEDIATYPE").and_then(safe_mime).map(String::from);
                push(&mut card, "directories", "d", clean(json!({"@type": "Directory", "kind": kind, "uri": val, "contexts": ctx, "pref": pf, "label": label, "listAs": idx, "mediaType": mt})));
            }
            "HOBBY" | "INTEREST" | "EXPERTISE" => {
                let kind = prop.to_lowercase();
                let level = pstr(&params, "LEVEL")
                    .map(|l| l.trim().to_lowercase())
                    .filter(|l| !l.is_empty())
                    .map(|l| if prop == "EXPERTISE" { expertise_level_from_vcard(&l) } else { l });
                let idx = pstr(&params, "INDEX").and_then(|v| v.trim().parse::<i64>().ok());
                push(&mut card, "personalInfo", "pi", clean(json!({"@type": "PersonalInfo", "kind": kind, "value": val, "level": level, "listAs": idx, "contexts": ctx, "pref": pf, "label": label})));
            }
            "URL" => {
                let tl = ty.as_deref().map(str::to_lowercase);
                let lab = label.clone().or_else(|| ty.clone().filter(|_| !matches!(tl.as_deref(), Some("home" | "work"))));
                push(&mut card, "links", "l", clean(json!({"@type": "Link", "uri": val, "contexts": ctx, "label": lab, "pref": pf})));
            }
            "IMPP" | "X-SOCIALPROFILE" | "SOCIALPROFILE" => {
                let mut s = json!({"@type": "OnlineService", "uri": val, "contexts": ctx, "pref": pf});
                let service = pstr(&params, "X-SERVICE-TYPE").or(pstr(&params, "SERVICE")).map(String::from).or_else(|| {
                    (prop != "IMPP").then(|| ty.clone()).flatten().filter(|t| !matches!(t.to_lowercase().as_str(), "home" | "work"))
                });
                if let Some(sv) = service { s["service"] = json!(sv); }
                if let Some(u) = pstr(&params, "X-USER") { s["user"] = json!(u); }
                if let Some(l) = &label { s["label"] = json!(l); }
                push(&mut card, "onlineServices", "s", clean(s));
            }
            "BDAY" => add_anniversary(&mut card, "birth", &val, &params),
            "ANNIVERSARY" | "X-ANNIVERSARY" => add_anniversary(&mut card, "wedding", &val, &params),
            "DEATHDATE" | "X-DEATHDATE" => add_anniversary(&mut card, "death", &val, &params),
            "X-ABDATE" => {
                let l = label.clone().unwrap_or_default().to_lowercase();
                let kind = if l.contains("birth") { "birth" } else if l.contains("anniversary") || l.contains("wedding") { "wedding" } else { "other" };
                add_anniversary(&mut card, kind, &val, &params);
            }
            "BIRTHPLACE" => birth_place = Some(val),
            "DEATHPLACE" => death_place = Some(val),
            "CATEGORIES" => for c in val.split(',').map(str::trim).filter(|x| !x.is_empty()) {
                put_keyed(&mut card, "keywords", c, json!(true));
            },
            "RELATED" => {
                let mut rel = Map::new();
                if let Some(t) = &ty { for x in t.split(',') { let n = x.trim().to_lowercase(); if !n.is_empty() && rel.len() < MAX_ENTRIES { rel.insert(n, json!(true)); } } }
                put_keyed(&mut card, "relatedTo", &val, if rel.is_empty() { json!({"@type": "Relation"}) } else { json!({"@type": "Relation", "relation": rel}) });
            }
            "X-ABRELATEDNAMES" | "X-SPOUSE" | "X-MANAGER" | "X-ASSISTANT" => {
                let lab = match prop.as_str() { "X-SPOUSE" => "spouse".to_string(), "X-MANAGER" => "manager".into(), "X-ASSISTANT" => "assistant".into(), _ => label.clone().unwrap_or_default() };
                if !val.is_empty() {
                    put_keyed(&mut card, "relatedTo", &val, match relation_from_label(&lab) { Some(x) => json!({"@type": "Relation", "relation": { x: true }}), None => json!({"@type": "Relation"}) });
                }
            }
            "X-MAIDENNAME" | "X-BIRTHNAME" => maiden = Some(val),
            "LANG" => push(&mut card, "preferredLanguages", "l", clean(json!({"@type": "LanguagePref", "language": val, "contexts": ctx, "pref": pf}))),
            p => {
                if let Some((_, svc)) = X_ONLINE.iter().find(|(k, _)| *k == p) {
                    let mut s = json!({"@type": "OnlineService", "uri": val, "service": svc, "contexts": ctx, "pref": pf});
                    let has_scheme = val.find(':').is_some_and(|i| i > 0 && val[..i].chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) && val.chars().next().is_some_and(|c| c.is_ascii_alphabetic()));
                    if !has_scheme { s["user"] = json!(val); }
                    if let Some(l) = &label { s["label"] = json!(l); }
                    push(&mut card, "onlineServices", "s", clean(s));
                } else if p.starts_with("X-") && p.len() > 2 && p != "X-ABLABEL" && safe_token(p).is_some() {
                    // Keep unmodelled extensions as JSContact vCardProps, including repeated names.
                    let mut fields = Map::new();
                    if let Some(group) = safe_token(&g) { fields.insert("group".into(), json!(group)); }
                    for (key, value) in &params {
                        if safe_token(key).is_some() && !matches!(key.as_str(), "VALUE" | "GROUP" | "X-ABLABEL")
                            && !(qp && key == "ENCODING") {
                            fields.insert(key.to_ascii_lowercase(), value.clone());
                        }
                    }
                    let kind = pstr(&params, "VALUE").and_then(safe_token).unwrap_or("text").to_ascii_lowercase();
                    let value = if kind == "text" { val } else { decoded };
                    let props = card.entry("vCardProps".to_string()).or_insert_with(|| json!([]));
                    if let Some(list) = props.as_array_mut().filter(|a| a.len() < MAX_ENTRIES) {
                        list.push(json!([p.to_ascii_lowercase(), fields, kind, value]));
                    }
                }
            }
        }
    }
    if let Some(mut n) = name {
        n.remove("_fromFn");
        n.insert("@type".into(), json!("Name"));
        card.insert("name".into(), Value::Object(n));
    }
    if let Some(m) = maiden {
        let n = card.entry("name").or_insert_with(|| json!({"@type": "Name", "components": [], "isOrdered": true}));
        if !n["components"].is_array() { n["components"] = json!([]); }
        let comps = n["components"].as_array_mut().unwrap();
        if !comps.iter().any(|c| c["kind"] == "surname2") { comps.push(json!({"kind": "surname2", "value": m})); }
    }
    for (kind, place) in [("birth", birth_place), ("death", death_place)] {
        let Some(place) = place else { continue };
        let a = card.entry("anniversaries").or_insert_with(|| json!({}));
        let o = a.as_object_mut().unwrap();
        let key = o.iter().find(|(_, v)| v["kind"] == kind).map(|(k, _)| k.clone());
        match key {
            Some(k) => { o[&k]["place"] = json!({"@type": "Address", "full": place}); }
            None => { let k = next_key(o, "a"); o.insert(k, json!({"@type": "Anniversary", "kind": kind, "place": {"@type": "Address", "full": place}})); }
        }
    }
    for (title_key, g) in title_groups {
        if let Some(Some(org_key)) = org_groups.get(&g) {
            if let Some(t) = card.get_mut("titles").and_then(|m| m.get_mut(&title_key)).and_then(|v| v.as_object_mut()) {
                t.insert("organizationId".into(), json!(org_key));
            }
        }
    }
    let attach_addr_prop = |card: &mut Map<String, Value>, field: &str, items: Vec<(String, Option<Value>, String)>| {
        let missing_field = |a: &Value| {
            a.get(field).is_none()
                && (field != "timeZone" || a.get("vCardParams").and_then(|vp| vp.get("tz")).is_none())
        };
        for (g, ctx, val) in items {
            let target_key = card.get("addresses").and_then(|m| m.as_object()).and_then(|addrs| {
                if !g.is_empty() {
                    if let Some((ak, _)) = addr_groups.iter().find(|(ak, ag)| ag == &g && addrs.get(ak).is_some_and(missing_field)) {
                        return Some(ak.clone());
                    }
                }
                if let Some(ref c) = ctx {
                    if let Some((ak, _)) = addrs.iter().find(|(_, a)| missing_field(a) && a.get("contexts") == Some(c)) {
                        return Some(ak.clone());
                    }
                }
                addrs.iter().find(|(_, a)| missing_field(a)).map(|(ak, _)| ak.clone())
            });
            if let Some(ak) = target_key {
                if let Some(a) = card.get_mut("addresses").and_then(|m| m.get_mut(&ak)).and_then(|v| v.as_object_mut()) {
                    a.insert(field.into(), json!(val));
                }
            } else {
                let mut a = Map::new();
                a.insert("@type".into(), json!("Address"));
                a.insert(field.into(), json!(val));
                if let Some(c) = ctx { a.insert("contexts".into(), c); }
                push(card, "addresses", "a", Value::Object(a));
            }
        }
    };
    attach_addr_prop(&mut card, "coordinates", top_geo);
    attach_addr_prop(&mut card, "timeZone", top_tz);
    let card = Value::Object(card);
    let has_name = card["name"]["components"].as_array().is_some_and(|c| !c.is_empty()) || card["name"]["full"].as_str().is_some_and(|f| !f.is_empty());
    let has_email = card["emails"].as_object().is_some_and(|e| !e.is_empty());
    let has_org = card["organizations"].as_object().and_then(|o| o.values().next())
        .is_some_and(|o| o["name"].as_str().is_some_and(|n| !n.is_empty()) || o["units"].as_array().is_some_and(|u| !u.is_empty()));
    if !has_name && !has_email && !has_org && card["kind"] != "group" { return None; }
    Some(card)
}

fn add_anniversary(card: &mut Map<String, Value>, kind: &str, raw: &str, params: &Map<String, Value>) {
    let Some(date) = parse_date(raw, params) else { return };
    push(card, "anniversaries", "a", json!({"@type": "Anniversary", "kind": kind, "date": date}));
}

fn has_scheme(v: &str) -> bool {
    let mut it = v.chars();
    it.next().is_some_and(|c| c.is_ascii_alphabetic()) && v.find(':').is_some_and(|i| v[..i].chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)))
}

fn vcard_ts(v: &str) -> String {
    // 2025-07-28T12:17:00Z -> 20250728T121700Z
    match chrono::DateTime::parse_from_rfc3339(v) {
        Ok(t) => { let z = if v.ends_with('Z') || v.ends_with('z') { "Z".to_string() } else { t.format("%z").to_string() }; format!("{}{z}", t.format("%Y%m%dT%H%M%S")) }
        Err(_) => v.to_string(),
    }
}

/// RFC 6350 §3.2: fold at 75 octets without splitting a UTF-8 character.
fn fold(line: &str) -> String {
    let mut out: Vec<String> = vec![];
    let mut cur = String::new();
    let mut oct = 0;
    for c in line.chars() {
        let n = c.len_utf8();
        let limit = if out.is_empty() { 75 } else { 74 };
        if oct + n > limit { out.push(std::mem::take(&mut cur)); oct = 0; }
        cur.push(c);
        oct += n;
    }
    out.push(cur);
    out.join("\r\n ")
}

fn params_str(p: &[String]) -> String { if p.is_empty() { String::new() } else { format!(";{}", p.join(";")) } }

fn vals(c: &Value, k: &str) -> Vec<Value> { c[k].as_object().map(|o| o.values().cloned().collect()).unwrap_or_default() }

/// Text of one address entry: its components or flat RFC 9553 / legacy fields.
pub(crate) const STREET_KINDS: &[&str] = &["number", "name", "block", "building", "floor", "room", "direction", "landmark", "subdistrict", "district"];

pub(crate) fn formatted_address(a: &Value) -> Option<&str> {
    ["full", "fullAddress"].iter().find_map(|key| a[*key].as_str().filter(|s| !s.trim().is_empty()))
}

pub fn address_parts(a: &Value) -> (String, String, String, String, String) { address_parts_for(a, false) }

pub(crate) fn address_detail_parts(a: &Value) -> (String, String, String, String, String) { address_parts_for(a, true) }

fn address_parts_for(a: &Value, show_all_street_parts: bool) -> (String, String, String, String, String) {
    let comp = |kinds: &[&str], include_details: bool| -> String {
        a["components"].as_array().into_iter().flatten()
            .filter(|part| part["kind"].as_str().is_some_and(|kind| kinds.contains(&kind)
                || (include_details && matches!(kind, "postOfficeBox" | "apartment" | "extension"))))
            .filter_map(|part| part["value"].as_str()).collect::<Vec<_>>().join(" ")
    };
    let flat = |k: &str| a[k].as_str().unwrap_or("").to_string();
    let or = |a: String, b: String| if a.is_empty() { b } else { a };
    let street = if show_all_street_parts { comp(STREET_KINDS, true) } else {
        a["components"].as_array().into_iter().flatten().find(|part| part["kind"] == "name")
            .and_then(|part| part["value"].as_str()).unwrap_or("").to_string()
    };
    (or(flat("street"), street),
     or(flat("locality"), comp(&["locality"], false)), or(flat("region"), comp(&["region"], false)),
     or(flat("postcode"), comp(&["postcode"], false)), or(flat("country"), comp(&["country"], false)))
}

fn one(c: &Value) -> String {
    let mut l: Vec<String> = vec!["BEGIN:VCARD".into(), "VERSION:4.0".into(), "PRODID:-//mdmail//mdmail Mail//EN".into()];
    let mut reserved_groups: std::collections::HashSet<String> = c["vCardProps"].as_array().into_iter().flatten()
        .filter_map(|vp| vp.as_array()?.get(1)?.as_object()?.get("group")?.as_str().and_then(safe_token))
        .map(str::to_ascii_lowercase)
        .collect();
    let mut next_item_group = 1usize;
    if let Some(u) = c["uid"].as_str() { l.push(if has_scheme(u) { format!("UID:{u}") } else { format!("UID;VALUE=text:{u}") }); }
    if let Some(k) = c["kind"].as_str() { l.push(format!("KIND:{k}")); }
    if let Some(u) = c["updated"].as_str() { l.push(format!("REV:{}", vcard_ts(u))); }
    let comps = c["name"]["components"].as_array().cloned().unwrap_or_default();
    let find = |kinds: &[&str]| comps.iter().find(|x| x["kind"].as_str().is_some_and(|k| kinds.contains(&k))).and_then(|x| x["value"].as_str()).unwrap_or("").to_string();
    let (given, surname, prefix, suffix, add) = (find(&["given"]), find(&["surname"]), find(&["title", "prefix"]), find(&["generation", "suffix"]), find(&["given2", "additional", "middle"]));
    let joined = [prefix.as_str(), given.as_str(), add.as_str(), surname.as_str(), suffix.as_str()].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" ");
    let fname = if !joined.is_empty() { joined } else { c["name"]["full"].as_str().map(String::from)
        .or_else(|| vals(c, "organizations").first().and_then(|o| o["name"].as_str().map(String::from))).unwrap_or_default() };
    if !fname.is_empty() {
        l.push(format!("N:{};{};{};{};{}", encode_value(&surname), encode_value(&given), encode_value(&add), encode_value(&prefix), encode_value(&suffix)));
        l.push(format!("FN:{}", encode_value(&fname)));
    }
    let s2 = find(&["surname2"]);
    if !s2.is_empty() { l.push(format!("X-MAIDENNAME:{}", encode_value(&s2))); }
    for n in vals(c, "nicknames") {
        let Some(x) = n["name"].as_str() else { continue };
        let mut p = vec![];
        let t = context_type(&n["contexts"]); if !t.is_empty() { p.push(format!("TYPE={t}")); }
        if let Some(pf) = n["pref"].as_i64() { p.push(format!("PREF={pf}")); }
        push_labeled(&mut l, &mut next_item_group, &mut reserved_groups, format!("NICKNAME{}:{}", params_str(&p), encode_value(x)), n["label"].as_str(), None);
    }
    for e in vals(c, "emails") {
        let mut p = vec![];
        let t = context_type(&e["contexts"]); if !t.is_empty() { p.push(format!("TYPE={t}")); }
        if let Some(n) = e["pref"].as_i64() { p.push(format!("PREF={n}")); }
        push_labeled(&mut l, &mut next_item_group, &mut reserved_groups, format!("EMAIL{}:{}", params_str(&p), e["address"].as_str().unwrap_or("")), e["label"].as_str(), None);
    }
    for ph in vals(c, "phones") {
        let mut types: Vec<String> = vec![];
        let t = context_type(&ph["contexts"]); if !t.is_empty() { types.push(t.into()); }
        types.extend(feature_types(&ph["features"]));
        let mut p = vec![];
        if !types.is_empty() { p.push(format!("TYPE={}", types.join(","))); }
        if let Some(n) = ph["pref"].as_i64() { p.push(format!("PREF={n}")); }
        push_labeled(&mut l, &mut next_item_group, &mut reserved_groups, format!("TEL{}:{}", params_str(&p), ph["number"].as_str().unwrap_or("")), ph["label"].as_str(), None);
    }
    let referenced_orgs: std::collections::HashSet<&str> = c["titles"].as_object().into_iter().flatten()
        .filter_map(|(_, t)| t["organizationId"].as_str().filter(|s| !s.is_empty())).collect();
    let mut org_group: std::collections::HashMap<&str, String> = Default::default();
    let mut next_org_group = 0usize;
    if let Some(orgs) = c["organizations"].as_object() {
        for (org_key, o) in orgs {
            let mut p = vec![];
            let t = context_type(&o["contexts"]); if !t.is_empty() { p.push(format!("TYPE={t}")); }
            if let Some(pf) = o["pref"].as_i64() { p.push(format!("PREF={pf}")); }
            if let Some(sa) = o["sortAs"].as_str().filter(|s| !s.is_empty()) { p.push(format!("SORT-AS=\"{}\"", encode_param(sa))); }
            let existing = if referenced_orgs.contains(org_key.as_str()) {
                let g = alloc_group("org", &mut next_org_group, &mut reserved_groups);
                org_group.insert(org_key.as_str(), g.clone());
                Some(g)
            } else { None };
            let mut parts = vec![o["name"].as_str().unwrap_or("").to_string()];
            parts.extend(o["units"].as_array().map(|u| u.iter().filter_map(|x| x["name"].as_str().map(String::from)).collect::<Vec<_>>()).unwrap_or_default());
            let prop_line = format!("ORG{}:{}", params_str(&p), parts.iter().map(|x| encode_value(x)).collect::<Vec<_>>().join(";"));
            push_labeled(&mut l, &mut next_item_group, &mut reserved_groups, prop_line, o["label"].as_str(), existing.as_deref());
        }
    }
    for t in vals(c, "titles") {
        let n = encode_value(t["name"].as_str().unwrap_or(""));
        let prop = if t["kind"] == "role" { "ROLE" } else { "TITLE" };
        let prefix = t["organizationId"].as_str().and_then(|id| org_group.get(id)).map(|g| format!("{g}.")).unwrap_or_default();
        l.push(format!("{prefix}{prop}:{n}"));
    }
    for a in vals(c, "addresses") {
        let mut p = vec![];
        let t = context_type(&a["contexts"]); if !t.is_empty() { p.push(format!("TYPE={t}")); }
        if let Some(cc) = a["countryCode"].as_str() { p.push(format!("CC={cc}")); }
        if let Some(g) = a["coordinates"].as_str().filter(|s| !s.is_empty()) { p.push(format!("GEO=\"{}\"", encode_param(&normalize_geo(g)))); }
        if let Some(tz) = a["timeZone"].as_str().filter(|s| !s.is_empty()) {
            p.push(format!("TZ=\"{}\"", encode_param(tz)));
        } else if let Some(raw_tz) = a["vCardParams"]["tz"].as_str().filter(|s| !s.is_empty()) {
            p.push(format!("TZ=\"{}\"", encode_param(&utc_offset_to_vcard(raw_tz))));
        }
        if let Some(n) = a["pref"].as_i64() { p.push(format!("PREF={n}")); }
        let flat = ["postOfficeBox", "extendedAddress", "street", "locality", "region", "postcode", "country"];
        let mut parts: Vec<_> = ADR_KINDS.iter().zip(flat).map(|(&kind, flat)| {
            if let Some(value) = a[flat].as_str().filter(|s| !s.is_empty()) { return encode_value(value); }
            let components = a["components"].as_array().into_iter().flatten();
            if kind == "name" {
                let street: Vec<_> = components.filter(|c| c["kind"].as_str().is_some_and(|k| STREET_KINDS.contains(&k)))
                    .filter_map(|c| c["value"].as_str()).collect();
                // Preserve a vCard street list when there are only street-name components.
                let names_only = a["components"].as_array().into_iter().flatten().all(|c| c["kind"].as_str()
                    .is_none_or(|k| !STREET_KINDS.contains(&k) || k == "name"));
                if !names_only { return encode_value(&street.join(" ")); }
                return street.into_iter().map(encode_value).collect::<Vec<_>>().join(",");
            }
            components.filter(|c| c["kind"] == kind || (kind == "apartment" && c["kind"] == "extension"))
                .filter_map(|c| c["value"].as_str())
                .map(encode_value).collect::<Vec<_>>().join(",")
        }).collect();
        if parts[2].is_empty() {
            parts[2] = encode_value(formatted_address(&a).unwrap_or(""));
        }
        push_labeled(&mut l, &mut next_item_group, &mut reserved_groups, format!("ADR{}:{}", params_str(&p), parts.join(";")), a["label"].as_str(), None);
    }
    for an in vals(c, "anniversaries") {
        let d = date_to_vcard(&an["date"]);
        let place = an["place"]["full"].as_str().or(an["place"]["fullAddress"].as_str());
        match an["kind"].as_str().unwrap_or("") {
            "birth" => { if !d.is_empty() { l.push(format!("BDAY:{d}")); } if let Some(p) = place { l.push(format!("BIRTHPLACE:{}", encode_value(p))); } }
            "wedding" => if !d.is_empty() { l.push(format!("ANNIVERSARY:{d}")) },
            "death" => { if !d.is_empty() { l.push(format!("DEATHDATE:{d}")); } if let Some(p) = place { l.push(format!("DEATHPLACE:{}", encode_value(p))); } }
            _ => if !d.is_empty() { l.push(format!("X-ABDATE:{d}")) },
        }
    }
    for s in vals(c, "onlineServices") {
        let mut p = vec![];
        if let Some(sv) = s["service"].as_str() { p.push(format!("X-SERVICE-TYPE={sv}")); }
        let t = context_type(&s["contexts"]); if !t.is_empty() { p.push(format!("TYPE={t}")); }
        if let Some(n) = s["pref"].as_i64() { p.push(format!("PREF={n}")); }
        if let Some(user) = s["user"].as_str().filter(|user| !user.is_empty()) {
            p.push(format!("X-USER=\"{}\"", encode_param(user)));
        }
        let uri = s["uri"].as_str().or(s["user"].as_str()).unwrap_or("");
        push_labeled(&mut l, &mut next_item_group, &mut reserved_groups, format!("IMPP{}:{uri}", params_str(&p)), s["label"].as_str(), None);
    }
    for k in vals(c, "links") {
        let mut p = vec![];
        let t = context_type(&k["contexts"]); if !t.is_empty() { p.push(format!("TYPE={t}")); }
        if let Some(n) = k["pref"].as_i64() { p.push(format!("PREF={n}")); }
        let prop_line = format!("{}{}:{}", if k["kind"] == "contact" { "CONTACT-URI" } else { "URL" }, params_str(&p), k["uri"].as_str().unwrap_or(""));
        push_labeled(&mut l, &mut next_item_group, &mut reserved_groups, prop_line, k["label"].as_str(), None);
    }
    if let Some(kw) = c["keywords"].as_object() {
        let cats: Vec<String> = kw.iter().filter(|(_, v)| **v == true).map(|(k, _)| encode_value(k)).collect();
        if !cats.is_empty() { l.push(format!("CATEGORIES:{}", cats.join(","))); }
    }
    for lang in vals(c, "preferredLanguages") {
        let mut p = vec![];
        let t = context_type(&lang["contexts"]); if !t.is_empty() { p.push(format!("TYPE={t}")); }
        if let Some(n) = lang["pref"].as_i64() { p.push(format!("PREF={n}")); }
        l.push(format!("LANG{}:{}", params_str(&p), lang["language"].as_str().unwrap_or("")));
    }
    if let Some(r) = c["relatedTo"].as_object() {
        for (uri, rel) in r {
            let mut p = vec![];
            if !has_scheme(uri) { p.push("VALUE=text".to_string()); }
            let types: Vec<_> = rel["relation"].as_object().into_iter().flatten()
                .filter(|(k, v)| **v == true && !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
                .map(|(k, _)| k.as_str()).collect();
            if !types.is_empty() { p.push(format!("TYPE={}", types.join(","))); }
            l.push(format!("RELATED{}:{}", params_str(&p), if has_scheme(uri) { uri.clone() } else { encode_value(uri) }));
        }
    }
    for n in vals(c, "notes") { if let Some(x) = n["note"].as_str() { l.push(format!("NOTE:{}", encode_value(x))); } }
    if let Some(m) = c["members"].as_object() {
        for (k, on) in m { if *on == true { l.push(format!("MEMBER:{}", if has_scheme(k) { k.clone() } else { format!("urn:uuid:{k}") })); } }
    }
    for m in vals(c, "media") {
        let Some(uri) = m["uri"].as_str() else { continue };
        let prop = match m["kind"].as_str() { Some("logo") => "LOGO", Some("sound") => "SOUND", _ => "PHOTO" };
        if let Some((ty, data)) = parse_data_uri(uri) {
            // a picture that would not be read back (too big, not base64) is not written either
            if !base64_ok(&data) { continue; }
            let ty = if ty.is_empty() { m["mediaType"].as_str().unwrap_or("").to_string() } else { ty };
            let ty = safe_mime(&ty).unwrap_or("");
            l.push(format!("{prop}:data:{ty};base64,{data}"));
        } else if !uri.starts_with("data:") {
            let mt = m["mediaType"].as_str().and_then(safe_mime).map(|x| format!(";MEDIATYPE={x}")).unwrap_or_default();
            l.push(format!("{prop};VALUE=URI{mt}:{uri}"));
        }
    }
    for cal in vals(c, "calendars") {
        let Some(uri) = cal["uri"].as_str().filter(|s| !s.is_empty()) else { continue };
        let prop = if cal["kind"] == "freeBusy" { "FBURL" } else { "CALURI" };
        let mut p = vec![];
        let t = context_type(&cal["contexts"]); if !t.is_empty() { p.push(format!("TYPE={t}")); }
        if let Some(n) = cal["pref"].as_i64() { p.push(format!("PREF={n}")); }
        if let Some(mt) = cal["mediaType"].as_str().and_then(safe_mime) { p.push(format!("MEDIATYPE={mt}")); }
        push_labeled(&mut l, &mut next_item_group, &mut reserved_groups, format!("{prop}{}:{uri}", params_str(&p)), cal["label"].as_str(), None);
    }
    for sa in vals(c, "schedulingAddresses") {
        let Some(uri) = sa["uri"].as_str().filter(|s| !s.is_empty()) else { continue };
        let mut p = vec![];
        let t = context_type(&sa["contexts"]); if !t.is_empty() { p.push(format!("TYPE={t}")); }
        if let Some(n) = sa["pref"].as_i64() { p.push(format!("PREF={n}")); }
        push_labeled(&mut l, &mut next_item_group, &mut reserved_groups, format!("CALADRURI{}:{uri}", params_str(&p)), sa["label"].as_str(), None);
    }
    for ck in vals(c, "cryptoKeys") {
        let Some(uri) = ck["uri"].as_str().filter(|s| !s.is_empty()) else { continue };
        if let Some((_, data)) = parse_data_uri(uri) {
            if !base64_ok(&data) { continue; }
        }
        let mut p = vec![];
        let t = context_type(&ck["contexts"]); if !t.is_empty() { p.push(format!("TYPE={t}")); }
        if let Some(n) = ck["pref"].as_i64() { p.push(format!("PREF={n}")); }
        if let Some(mt) = ck["mediaType"].as_str().and_then(safe_mime) { p.push(format!("MEDIATYPE={mt}")); }
        push_labeled(&mut l, &mut next_item_group, &mut reserved_groups, format!("KEY{}:{uri}", params_str(&p)), ck["label"].as_str(), None);
    }
    for dir in vals(c, "directories") {
        let Some(uri) = dir["uri"].as_str().filter(|s| !s.is_empty()) else { continue };
        let prop = if dir["kind"] == "entry" { "SOURCE" } else { "ORG-DIRECTORY" };
        let mut p = vec![];
        let t = context_type(&dir["contexts"]); if !t.is_empty() { p.push(format!("TYPE={t}")); }
        if let Some(n) = dir["pref"].as_i64() { p.push(format!("PREF={n}")); }
        if let Some(idx) = dir["listAs"].as_i64() { p.push(format!("INDEX={idx}")); }
        if let Some(mt) = dir["mediaType"].as_str().and_then(safe_mime) { p.push(format!("MEDIATYPE={mt}")); }
        push_labeled(&mut l, &mut next_item_group, &mut reserved_groups, format!("{prop}{}:{uri}", params_str(&p)), dir["label"].as_str(), None);
    }
    for pi in vals(c, "personalInfo") {
        let Some(val) = pi["value"].as_str().filter(|s| !s.is_empty()) else { continue };
        let prop = match pi["kind"].as_str() {
            Some("hobby") => "HOBBY",
            Some("interest") => "INTEREST",
            Some("expertise") => "EXPERTISE",
            _ => continue,
        };
        let mut p = vec![];
        if let Some(lv) = pi["level"].as_str().and_then(safe_token) {
            let lv = if prop == "EXPERTISE" { expertise_level_to_vcard(lv) } else { lv };
            p.push(format!("LEVEL={lv}"));
        }
        if let Some(idx) = pi["listAs"].as_i64() { p.push(format!("INDEX={idx}")); }
        let t = context_type(&pi["contexts"]); if !t.is_empty() { p.push(format!("TYPE={t}")); }
        if let Some(n) = pi["pref"].as_i64() { p.push(format!("PREF={n}")); }
        push_labeled(&mut l, &mut next_item_group, &mut reserved_groups, format!("{prop}{}:{}", params_str(&p), encode_value(val)), pi["label"].as_str(), None);
    }
    if let Some(vprops) = c["vCardProps"].as_array() {
        for vp in vprops {
            let Some(arr) = vp.as_array() else { continue };
            if arr.len() < 4 { continue; }
            let Some(name) = arr[0].as_str() else { continue };
            if name.get(..2).is_some_and(|s| s.eq_ignore_ascii_case("x-")) && name.len() > 2 {
                let Some(name) = safe_token(name) else { continue };
                let Some(value) = arr[3].as_str() else { continue };
                let Some(kind) = arr[2].as_str().and_then(safe_token) else { continue };
                let mut prefix = String::new();
                let mut p = vec![];
                let text = kind.eq_ignore_ascii_case("text");
                if !text { p.push(format!("VALUE={kind}")); }
                for (key, v) in arr[1].as_object().into_iter().flatten() {
                    let Some(key) = safe_token(key) else { continue };
                    let Some(v) = v.as_str() else { continue };
                    if key.eq_ignore_ascii_case("group") {
                        if let Some(group) = safe_token(v) { prefix = format!("{group}."); }
                    } else if !key.eq_ignore_ascii_case("value") {
                        let escaped = encode_param(&v.replace('\r', ""));
                        p.push(format!("{}=\"{escaped}\"", key.to_ascii_uppercase()));
                    }
                }
                let v = value.replace('\r', "");
                let v = if text { encode_value(&v) } else { v.replace('\n', "") };
                l.push(format!("{prefix}{}{}:{v}", name.to_ascii_uppercase(), params_str(&p)));
                continue;
            }
            if !name.eq_ignore_ascii_case("tz") { continue; }
            let Some(val) = arr[3].as_str().filter(|s| !s.is_empty()) else { continue };
            let params_obj = arr[1].as_object();
            let mut p = vec![];
            if let Some(ty) = params_obj.and_then(|o| o.get("type")).and_then(|v| v.as_str()) {
                let types: Vec<String> = ty.split(',').filter_map(safe_token).map(str::to_uppercase).collect();
                if !types.is_empty() { p.push(format!("TYPE={}", types.join(","))); }
            }
            let is_utc_offset = arr[2].as_str().is_some_and(|vt| vt.eq_ignore_ascii_case("utc-offset"));
            if is_utc_offset {
                p.push("VALUE=utc-offset".to_string());
            }
            let out_val = if is_utc_offset { utc_offset_to_vcard(val) } else { val.to_string() };
            let prefix = params_obj.and_then(|o| o.get("group")).and_then(|v| v.as_str())
                .and_then(safe_token).map(|g| format!("{g}.")).unwrap_or_default();
            l.push(format!("{prefix}TZ{}:{out_val}", params_str(&p)));
        }
    }
    if let Some(cr) = c["created"].as_str() { l.push(format!("CREATED:{}", vcard_ts(cr))); }
    l.push("END:VCARD".into());
    // D-M5-A04: no CR or LF may survive in a property line, so a value with a line break cannot
    // end its property and forge another (addresses, numbers and URIs are written unescaped)
    l.iter().map(|x| format!("{}\r\n", fold(&x.replace(['\r', '\n'], "")))).collect()
}

/// (media type, base64 data) of a base64 data: URI. Stalwart writes `data:;base64,` and
/// `data:base64,` for photos without a type.
pub fn parse_data_uri(uri: &str) -> Option<(String, String)> {
    let rest = uri.strip_prefix("data:")?;
    let (head, data) = rest.split_once(',')?;
    if head != "base64" && !head.ends_with(";base64") { return None; }
    let ty = head.trim_end_matches("base64").trim_end_matches(';').split(';').next().unwrap_or("").to_string();
    Some((ty, data.to_string()))
}

/// Cards as one vCard 4.0 file.
pub fn generate(cards: &[Value]) -> String { cards.iter().map(one).collect() }

/// Incoming cards (by index) whose email address an existing card, or an earlier card in
/// the same file, already has (Bulwark detectDuplicates).
pub fn detect_duplicates(existing: &[Value], incoming: &[Value]) -> Vec<usize> {
    let addrs = |c: &Value| -> Vec<String> { vals(c, "emails").iter().filter_map(|e| e["address"].as_str()).map(|a| a.trim().to_lowercase()).filter(|a| !a.is_empty()).collect() };
    let mut known: std::collections::HashSet<String> = existing.iter().flat_map(addrs).collect();
    let mut out = vec![];
    for (i, c) in incoming.iter().enumerate() {
        let a = addrs(c);
        if a.iter().any(|x| known.contains(x)) { out.push(i); continue; }
        known.extend(a);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn custom_text_survives_import_export_and_reimport() {
        let v = "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Example\r\nitem7.X-LEVEL;X-CODE=\"a:b\":a\\,b\r\nX-LEVEL:two\r\nBDAY:--0229\r\nEND:VCARD\r\n";
        let card = parse(v);
        let props = &card[0]["vCardProps"];
        assert_eq!(props.as_array().map(Vec::len), Some(2));
        assert_eq!(props[0][1]["group"], "item7");
        assert_eq!(props[0][1]["x-code"], "a:b");
        assert_eq!(props[0][3], "a,b");
        let out = generate(&card);
        assert!(out.contains("BDAY:--0229"));
        assert!(parse(&out)[0]["vCardProps"] == *props);
    }

    #[test]
    fn custom_property_cannot_inject_another_field() {
        let out = generate(&[json!({"name":{"full":"A"},"vCardProps":[
            ["x-test",{"x-note":"a\r\nNOTE:p"},"text","a\r\nNOTE:q"],
            ["x-bad\r\nNOTE:r",{},"text","b"] ]})]);
        assert!(!out.contains("\nNOTE:") && !out.contains("\rNOTE:"));
        assert!(out.contains("X-TEST"));
    }

    #[test]
    fn pr68_r5_4_bare_impp_and_regular_url_round_trip_in_their_fields() {
        let parsed = super::parse(concat!(
            "BEGIN:VCARD\nVERSION:4.0\nFN:Mira Hazel\n",
            "IMPP:xmpp:mira@chat.example\nURL:https://mira.example/\nEND:VCARD\n",
        ));
        let exported = super::generate(&parsed);
        assert!(exported.contains("IMPP:xmpp:mira@chat.example"), "{exported}");
        assert!(exported.contains("URL:https://mira.example/"));
        let reimported = super::parse(&exported);
        assert_eq!(reimported[0]["onlineServices"], parsed[0]["onlineServices"]);
        assert_eq!(reimported[0]["links"], parsed[0]["links"]);
    }

    #[test]
    fn export_related_keeps_every_enabled_type() {
        let out = super::generate(&[serde_json::json!({
            "name":{"full":"Person"},
            "relatedTo":{"Example":{"relation":{"parent":true,"friend":true,"colleague":false}}}
        })]);
        assert!(out.contains("RELATED;VALUE=text;TYPE=parent,friend:Example\r\n"), "{out}");
    }

    use super::*;

    #[test]
    fn parses_vcard3_with_types_and_apple_labels() {
        let v = "BEGIN:VCARD\r\nVERSION:3.0\r\nN:Doe;Jane;Q;Dr.;Jr.\r\nFN:Dr. Jane Q Doe Jr.\r\nEMAIL;TYPE=INTERNET,WORK,PREF:jane@work.example\r\n\
EMAIL;TYPE=HOME:jane@home.example\r\nTEL;TYPE=CELL:+1 555 0100\r\nitem1.TEL:+1 555 0199\r\nitem1.X-ABLabel:_$!<Ski cabin>!$_\r\n\
ADR;TYPE=WORK:;;1 Main St;Springfield;IL;62701;USA\r\nBDAY:1985-04-12\r\nX-ABRELATEDNAMES;TYPE=pref:John Doe\r\nitem2.X-ABRELATEDNAMES:Ann\r\nitem2.X-ABLabel:_$!<Mother>!$_\r\n\
URL;TYPE=WORK:https://example.com\r\nNOTE:Line one\\nline two\\, with comma\r\nCATEGORIES:Friends,VIP\r\nORG:ACME;R&D\r\nTITLE:Engineer\r\n\
PHOTO;ENCODING=b;TYPE=JPEG:/9j/4AAQ\r\n SkZJRg==\r\nEND:VCARD\r\n";
        let cards = parse(v);
        assert_eq!(cards.len(), 1);
        let c = &cards[0];
        assert_eq!(c["name"]["full"], "Dr. Jane Q Doe Jr.");
        let comps = c["name"]["components"].as_array().unwrap();
        assert_eq!(comps[0]["kind"], "title");
        assert_eq!(comps[1]["value"], "Jane");
        assert_eq!(comps[3]["value"], "Doe");
        let emails: Vec<&Value> = c["emails"].as_object().unwrap().values().collect();
        assert_eq!(emails[0]["contexts"]["work"], true);
        assert_eq!(emails[0]["pref"], 1);
        assert_eq!(emails[1]["contexts"]["private"], true);
        let phones: Vec<&Value> = c["phones"].as_object().unwrap().values().collect();
        assert_eq!(phones[0]["features"]["mobile"], true);
        assert_eq!(phones[1]["label"], "Ski cabin");
        let a = c["addresses"].as_object().unwrap().values().next().unwrap();
        assert_eq!(address_parts(a).1, "Springfield");
        let bday = c["anniversaries"].as_object().unwrap().values().next().unwrap();
        assert_eq!(bday["date"]["year"], 1985);
        assert_eq!(bday["date"]["day"], 12);
        assert_eq!(c["relatedTo"]["Ann"]["relation"]["parent"], true);
        assert!(c["relatedTo"]["John Doe"].is_object());
        assert_eq!(c["notes"].as_object().unwrap().values().next().unwrap()["note"], "Line one\nline two, with comma");
        assert_eq!(c["keywords"]["VIP"], true);
        assert_eq!(c["organizations"].as_object().unwrap().values().next().unwrap()["units"][0]["name"], "R&D");
        assert_eq!(c["media"].as_object().unwrap().values().next().unwrap()["uri"], "data:image/jpeg;base64,/9j/4AAQSkZJRg==");
        assert_eq!(c["links"].as_object().unwrap().values().next().unwrap()["uri"], "https://example.com");
    }

    #[test]
    fn dates_reduced_forms() {
        let p = Map::new();
        assert_eq!(parse_date("--0412", &p).unwrap()["month"], 4);
        assert!(parse_date("--0412", &p).unwrap().get("year").is_none());
        assert_eq!(parse_date("19850412T232050Z", &p).unwrap()["day"], 12);
        assert_eq!(parse_date("1985-04", &p).unwrap()["month"], 4);
        assert_eq!(parse_date("---12", &p).unwrap()["day"], 12);
        assert!(parse_date("1985-13-01", &p).is_none());
        assert!(parse_date("circa", &p).is_none());
        assert_eq!(date_to_vcard(&json!({"month": 4, "day": 12})), "--0412");
        assert_eq!(date_to_vcard(&json!({"@type": "Timestamp", "utc": "1990-01-02T00:00:00Z"})), "19900102");
    }

    #[test]
    fn round_trip_and_folding() {
        let card = json!({"uid": "urn:uuid:1234", "name": {"components": [{"kind": "given", "value": "Ünal"}, {"kind": "surname", "value": "Öztürk"}]},
            "emails": {"e0": {"address": "u@example.com", "contexts": {"work": true}, "pref": 1}},
            "phones": {"p0": {"number": "+90 555", "features": {"mobile": true}, "contexts": {"private": true}}},
            "addresses": {"a0": {"components": [{"kind": "name", "value": "Long Street"}, {"kind": "locality", "value": "Ankara"}], "contexts": {"private": true}}},
            "anniversaries": {"a": {"kind": "wedding", "date": {"year": 2001, "month": 6, "day": 9}}},
            "notes": {"n": {"note": "x".repeat(200)}}, "keywords": {"Family": true},
            "relatedTo": {"Ayşe": {"relation": {"spouse": true}}}, "links": {"l": {"uri": "https://ex.org"}}});
        let out = generate(&[card]);
        assert!(out.contains("UID:urn:uuid:1234\r\n"));
        assert!(out.contains("EMAIL;TYPE=WORK;PREF=1:u@example.com"));
        assert!(out.contains("TEL;TYPE=HOME,CELL:+90 555"));
        assert!(out.contains("ANNIVERSARY:20010609"));
        assert!(out.contains("RELATED;VALUE=text;TYPE=spouse:Ayşe"));
        assert!(out.lines().all(|l| l.trim_end_matches('\r').len() <= 75));
        let back = parse(&out);
        assert_eq!(back.len(), 1);
        let b = &back[0];
        assert_eq!(b["uid"], "urn:uuid:1234");
        assert_eq!(b["notes"].as_object().unwrap().values().next().unwrap()["note"].as_str().unwrap().len(), 200);
        assert_eq!(b["phones"].as_object().unwrap().values().next().unwrap()["features"]["mobile"], true);
        assert_eq!(b["anniversaries"].as_object().unwrap().values().next().unwrap()["date"]["month"], 6);
        assert_eq!(b["relatedTo"]["Ayşe"]["relation"]["spouse"], true);
        assert_eq!(b["keywords"]["Family"], true);
        assert_eq!(address_parts(b["addresses"].as_object().unwrap().values().next().unwrap()).1, "Ankara");
    }

    #[test]
    fn quoted_printable_and_skips_empty() {
        let v = "BEGIN:VCARD\nVERSION:2.1\nN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:M=C3=BCller;J=\n=C3=BCrgen\nEND:VCARD\nBEGIN:VCARD\nVERSION:3.0\nNOTE:nothing\nEND:VCARD\n";
        let c = parse(v);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["name"]["components"][0]["value"], "Jürgen");
        assert_eq!(c[0]["name"]["components"][1]["value"], "Müller");
    }

    #[test]
    fn adr_round_trips_all_slots_and_escaped_delimiters() {
        let adr = r"ADR:Box\; 2;Suite\, 4,Building B;12 Main\\;São\; Paulo;SP;01000;Brazil";
        let card = parse(&one_card(&format!("FN:Test\r\n{adr}"))).remove(0);
        let address = card["addresses"].as_object().unwrap().values().next().unwrap();
        assert_eq!(address["components"], json!([
            {"kind":"postOfficeBox","value":"Box; 2"},
            {"kind":"apartment","value":"Suite, 4"},
            {"kind":"apartment","value":"Building B"},
            {"kind":"name","value":"12 Main\\"},
            {"kind":"locality","value":"São; Paulo"},
            {"kind":"region","value":"SP"},
            {"kind":"postcode","value":"01000"},
            {"kind":"country","value":"Brazil"}
        ]));
        let encoded = generate(&[card.clone()]);
        let result = parse(&encoded).remove(0);
        assert_eq!(result["addresses"], card["addresses"]);
    }

    fn one_card(body: &str) -> String { format!("BEGIN:VCARD\r\nVERSION:4.0\r\n{body}\r\nEND:VCARD\r\n") }

    #[test]
    fn a_file_above_16_million_characters_is_not_read() {
        let big = format!("{}{}", one_card("FN:Ann Example"), " ".repeat(MAX_FILE_CHARS));
        let (cards, rep) = parse_report(&big);
        assert!(cards.is_empty() && rep.file_too_large);
        assert!(rep.note().contains("16 million"));
        // exactly at the limit is read
        let at = format!("{}{}", one_card("FN:Ann Example"), "\n".repeat(MAX_FILE_CHARS - one_card("FN:Ann Example").chars().count()));
        assert_eq!(at.chars().count(), MAX_FILE_CHARS);
        let (cards, rep) = parse_report(&at);
        assert_eq!((cards.len(), rep.file_too_large), (1, false));
        // the limit counts characters, not bytes
        let wide = format!("{}{}", one_card("FN:Ann"), "\u{e9}".repeat(MAX_FILE_CHARS - 100));
        assert!(wide.len() > MAX_FILE_CHARS && !parse_report(&wide).1.file_too_large);
    }

    #[test]
    fn at_most_10000_cards_are_read() {
        let one = "BEGIN:VCARD\nFN:A B\nEND:VCARD\n";
        let (cards, rep) = parse_report(&one.repeat(MAX_CARDS));
        assert_eq!((cards.len(), rep.cards_truncated), (MAX_CARDS, false));
        let (cards, rep) = parse_report(&one.repeat(MAX_CARDS + 5));
        assert_eq!((cards.len(), rep.cards_truncated), (MAX_CARDS, true));
        assert!(rep.note().contains("10000"));
    }

    #[test]
    fn a_line_above_1_million_characters_is_skipped_and_its_card_kept() {
        let at = format!("NOTE:{}", "x".repeat(MAX_LINE_CHARS - 5));
        let over = format!("NOTE:{}", "x".repeat(MAX_LINE_CHARS - 4));
        assert_eq!(at.chars().count(), MAX_LINE_CHARS);
        let (cards, rep) = parse_report(&one_card(&format!("FN:Ann Example\r\n{at}\r\nEMAIL:ann@example.test")));
        assert_eq!((cards.len(), rep.lines_dropped), (1, 0));
        assert_eq!(cards[0]["notes"].as_object().unwrap().len(), 1);
        let (cards, rep) = parse_report(&one_card(&format!("FN:Ann Example\r\n{over}\r\nEMAIL:ann@example.test")));
        assert_eq!((cards.len(), rep.lines_dropped), (1, 1));
        assert!(cards[0]["notes"].is_null());
        assert_eq!(cards[0]["emails"]["e0"]["address"], "ann@example.test");
        // folding does not get around it: 20 000 folds of 75 characters make one long line
        let folded = format!("NOTE:{}", "y".repeat(75 * 20_000)).as_bytes().chunks(74).map(|c| String::from_utf8_lossy(c).to_string()).collect::<Vec<_>>().join("\r\n ");
        let (cards, rep) = parse_report(&one_card(&format!("FN:Ann Example\r\n{folded}")));
        assert_eq!((cards.len(), rep.lines_dropped), (1, 1));
        assert!(cards[0]["notes"].is_null());
    }

    #[test]
    fn a_card_keeps_5000_property_lines_and_500_entries_a_kind() {
        let junk = |n: usize| "X-JUNK:1\r\n".repeat(n);
        // VERSION is line 1, FN line 2, the email line 5000: kept; one line later: dropped
        let (cards, _) = parse_report(&one_card(&format!("FN:Ann Example\r\n{}EMAIL:a@example.test", junk(MAX_PROPS_PER_CARD - 3))));
        assert_eq!(cards[0]["emails"]["e0"]["address"], "a@example.test");
        let (cards, _) = parse_report(&one_card(&format!("FN:Ann Example\r\n{}EMAIL:a@example.test", junk(MAX_PROPS_PER_CARD - 2))));
        assert!(cards[0]["emails"].is_null());
        // 600 of each kind: 500 kept
        let many = |f: &dyn Fn(usize) -> String| (0..600).map(f).collect::<Vec<_>>().join("\r\n");
        let body = format!("FN:Ann Example\r\n{}\r\n{}\r\n{}\r\n{}\r\n{}", many(&|i| format!("EMAIL:e{i}@example.test")), many(&|i| format!("TEL:{i}")),
            many(&|i| format!("CATEGORIES:k{i}")), many(&|i| format!("RELATED;VALUE=text:p{i}")), many(&|i| format!("NICKNAME:n{i}")));
        let (cards, _) = parse_report(&one_card(&body));
        for k in ["emails", "phones", "keywords", "relatedTo", "nicknames"] {
            assert_eq!(cards[0][k].as_object().unwrap().len(), MAX_ENTRIES, "{k}");
        }
        assert_eq!(cards[0]["emails"]["e0"]["address"], "e0@example.test");
        // 500 exactly are all kept
        let (cards, _) = parse_report(&one_card(&format!("FN:A B\r\n{}", (0..MAX_ENTRIES).map(|i| format!("EMAIL:e{i}@example.test")).collect::<Vec<_>>().join("\r\n"))));
        assert_eq!(cards[0]["emails"].as_object().unwrap().len(), MAX_ENTRIES);
    }

    #[test]
    fn organisation_units_and_relation_types_are_capped_at_500() {
        // 600 units: the name and 500 units are kept
        let org = (0..601).map(|i| format!("u{i}")).collect::<Vec<_>>().join(";");
        let (cards, _) = parse_report(&one_card(&format!("FN:Ann Example\r\nORG:{org}")));
        let o = &cards[0]["organizations"]["o0"];
        assert_eq!(o["name"], "u0");
        assert_eq!(o["units"].as_array().unwrap().len(), MAX_ENTRIES);
        assert_eq!(o["units"][0]["name"], "u1");
        assert_eq!(o["units"][MAX_ENTRIES - 1]["name"], format!("u{MAX_ENTRIES}"));
        // exactly 500 units are all kept
        let org = (0..=MAX_ENTRIES).map(|i| format!("u{i}")).collect::<Vec<_>>().join(";");
        let (cards, _) = parse_report(&one_card(&format!("FN:Ann Example\r\nORG:{org}")));
        assert_eq!(cards[0]["organizations"]["o0"]["units"].as_array().unwrap().len(), MAX_ENTRIES);
        // a long line of units is still bounded (200 000 units in one line)
        let (cards, _) = parse_report(&one_card(&format!("FN:Ann Example\r\nORG:{}", "a;".repeat(200_000))));
        assert_eq!(cards[0]["organizations"]["o0"]["units"].as_array().unwrap().len(), MAX_ENTRIES);
        // 600 distinct relation types: 500 keys
        let types = (0..600).map(|i| format!("t{i}")).collect::<Vec<_>>().join(",");
        let (cards, _) = parse_report(&one_card(&format!("FN:Ann Example\r\nRELATED;TYPE={types}:bob")));
        assert_eq!(cards[0]["relatedTo"]["bob"]["relation"].as_object().unwrap().len(), MAX_ENTRIES);
    }

    #[test]
    fn repeated_type_parameters_cost_linear_time_and_keep_500_types() {
        // 190 000 repeats on one line: with a quadratic join this took minutes
        let line = format!("TEL{}:1", ";WORK".repeat(190_000));
        assert!(line.len() < MAX_LINE_CHARS);
        let started = std::time::Instant::now();
        let (cards, rep) = parse_report(&one_card(&format!("FN:Ann Example\r\n{line}\r\nTEL{}:2", ";TYPE=HOME".repeat(90_000))));
        assert!(started.elapsed().as_secs() < 20, "parse took {:?}", started.elapsed());
        assert_eq!(rep.lines_dropped, 0);
        assert_eq!(cards[0]["phones"]["p0"]["number"], "1");
        assert_eq!(cards[0]["phones"]["p0"]["contexts"]["work"], true);
        assert_eq!(cards[0]["phones"]["p1"]["contexts"]["private"], true);
        // order and joining are as before for the ordinary case
        let p = parse_params("TYPE=WORK;VOICE;TYPE=pref");
        assert_eq!(p["TYPE"], "WORK,VOICE,pref");
        let p = parse_params("WORK;TYPE=VOICE");
        assert_eq!(p["TYPE"], "WORK,VOICE");
        assert_eq!(parse_params(&"WORK;".repeat(900))["TYPE"].as_str().unwrap().split(',').count(), MAX_ENTRIES);
    }

    #[test]
    fn a_begin_inside_a_card_starts_the_card_over_and_nesting_is_bounded() {
        let (cards, _) = parse_report("BEGIN:VCARD\nFN:Outer One\nBEGIN:VCARD\nFN:Inner One\nEND:VCARD\nEND:VCARD\n");
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0]["name"]["full"], "Inner One");
        // a hundred thousand BEGINs and one END: one card at most, no recursion, no panic
        let deep = format!("{}FN:Deep Card\nEND:VCARD\n", "BEGIN:VCARD\n".repeat(100_000));
        let (cards, _) = parse_report(&deep);
        assert_eq!(cards.len(), 1);
        // END without BEGIN, BEGIN without END
        assert!(parse("END:VCARD\nFN:A B\n").is_empty());
        assert!(parse("BEGIN:VCARD\nFN:A B\n").is_empty());
    }

    #[test]
    fn photos_above_8_mib_or_not_base64_are_dropped_with_the_card_kept() {
        let photo = |head: &str, body: &str| format!("FN:Ann Example\r\nEMAIL:ann@example.test\r\n{head}:{body}");
        // just under 8 MiB decoded: kept (the line is far above the 1 M line limit; photo lines have their own)
        let ok_len = MAX_IMAGE_BYTES / 3 * 4 - 8;
        let (cards, rep) = parse_report(&one_card(&photo("PHOTO;ENCODING=b;TYPE=JPEG", &"A".repeat(ok_len))));
        assert_eq!((cards.len(), rep.photos_dropped, rep.lines_dropped), (1, 0, 0));
        assert_eq!(cards[0]["media"].as_object().unwrap().len(), 1);
        // a little over 8 MiB: the photo goes, the card stays
        let (cards, rep) = parse_report(&one_card(&photo("PHOTO;ENCODING=b;TYPE=JPEG", &"A".repeat(MAX_IMAGE_BYTES / 3 * 4 + 16))));
        assert_eq!((cards.len(), rep.photos_dropped), (1, 1));
        assert!(cards[0]["media"].is_null());
        assert_eq!(cards[0]["emails"]["e0"]["address"], "ann@example.test");
        assert!(rep.note().contains("1 photo was"));
        // the same through a data: URI
        let (cards, rep) = parse_report(&one_card(&photo("PHOTO", &format!("data:image/jpeg;base64,{}", "A".repeat(MAX_IMAGE_BYTES / 3 * 4 + 16)))));
        assert_eq!((cards.len(), rep.photos_dropped), (1, 1));
        assert!(cards[0]["media"].is_null());
        // a photo line past even the photo limit is a dropped line
        let (cards, rep) = parse_report(&one_card(&photo("PHOTO;ENCODING=b", &"A".repeat(MAX_IMAGE_BYTES / 3 * 4 + 20_000))));
        assert_eq!((cards.len(), rep.lines_dropped, rep.photos_dropped), (1, 1, 0));
        // not base64: embedded text, a data: URI that is not base64, junk in the base64
        for (head, body) in [("PHOTO;ENCODING=b", "not base64 at all!"), ("PHOTO", "data:image/png,rawtext"), ("PHOTO", "data:image/png;base64,@@@@"),
            ("PHOTO;ENCODING=b", "AAAA=AAA"), ("PHOTO;ENCODING=b", "")] {
            let (cards, rep) = parse_report(&one_card(&photo(head, body)));
            assert_eq!((cards.len(), rep.photos_dropped), (1, 1), "{head}:{body}");
            assert!(cards[0]["media"].is_null());
        }
        // good ones: embedded with folded text, a data: URI, a web link (kept, never fetched)
        let (cards, rep) = parse_report(&one_card("FN:Ann Example\r\nPHOTO;ENCODING=b;TYPE=PNG:iVBORw0K\r\n Ggo=\r\nLOGO:data:image/png;base64,iVBORw0KGgo=\r\nPHOTO;VALUE=URI:https://example.test/a.jpg"));
        assert_eq!(rep.photos_dropped, 0);
        let m: Vec<&Value> = cards[0]["media"].as_object().unwrap().values().collect();
        assert_eq!(m.len(), 3);
        assert_eq!(m[0]["uri"], "data:image/png;base64,iVBORw0KGgo=");
        assert_eq!(m[1]["kind"], "logo");
        assert_eq!(m[2]["uri"], "https://example.test/a.jpg");
        // a hostile media type is not carried into the data: URI
        let (cards, _) = parse_report(&one_card("FN:A B\r\nPHOTO;ENCODING=b;MEDIATYPE=\"x/y,z;w\":AAAA"));
        assert_eq!(cards[0]["media"]["m0"]["uri"], "data:image/jpeg;base64,AAAA");
    }

    #[test]
    fn base64_limit_is_judged_from_the_length() {
        assert!(base64_ok("iVBORw0KGgo="));
        assert!(base64_ok(&"A".repeat(MAX_IMAGE_BYTES / 3 * 4 - 16)));
        assert!(!base64_ok(&"A".repeat(MAX_IMAGE_BYTES / 3 * 4 + 16)));
        assert!(!base64_ok("") && !base64_ok("====") && !base64_ok("AA==="));
        assert!(!base64_ok("AA AA") && !base64_ok("AA-_") && !base64_ok("AA\nAA"));
    }

    #[test]
    fn line_endings_folding_and_soft_breaks_still_unfold() {
        // CRLF, LF and a lone CR; a tab continues a line too; blank lines are skipped
        let v = "BEGIN:VCARD\rFN:Ann\r\n\t Example\n\nNOTE:one\r\n  two\nEND:VCARD";
        let c = parse(v);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["name"]["full"], "Ann Example");
        assert_eq!(c[0]["notes"]["n0"]["note"], "one two");
    }

    #[test]
    fn written_values_cannot_carry_a_line_break() {
        let evil = "1 Main St\r\nEND:VCARD\r\nBEGIN:VCARD\r\nFN:Forged\nEMAIL:forged@example.test";
        let card = json!({"name": {"full": "Ann Example"},
            "emails": {"e0": {"address": "ann@example.test\r\nTEL:555"}},
            "phones": {"p0": {"number": "555\nURL:https://evil.example.test"}},
            "addresses": {"a0": {"components": [{"kind": "name", "value": evil}, {"kind": "locality", "value": "Town\rEND:VCARD"}]}},
            "links": {"l0": {"uri": "https://example.test/\r\nNOTE:forged"}},
            "onlineServices": {"s0": {"service": "X\nY", "uri": "xmpp:ann@example.test\nNOTE:forged"}},
            "notes": {"n0": {"note": "a\r\nb\rc"}}, "relatedTo": {"Bob\r\nNOTE:forged": {"relation": {"friend": true}}},
            "media": {"m0": {"uri": "https://example.test/p.jpg\r\nNOTE:forged", "mediaType": "image/jpeg\r\nNOTE:forged"}}});
        let out = generate(&[card]);
        // exactly one card, and every physical line is a property of it or a fold of one
        assert_eq!(out.matches("BEGIN:VCARD\r\n").count(), 1);
        assert_eq!(out.matches("END:VCARD\r\n").count(), 1);
        assert!(out.ends_with("END:VCARD\r\n"));
        for l in out.split("\r\n").filter(|l| !l.is_empty() && !l.starts_with(' ')) {
            let name = l.split([';', ':']).next().unwrap();
            assert!(["BEGIN", "VERSION", "PRODID", "N", "FN", "EMAIL", "TEL", "ADR", "URL", "IMPP", "NOTE", "RELATED", "PHOTO", "END"].contains(&name), "{l}");
        }
        assert_eq!(out.matches('\r').count(), out.matches("\r\n").count());
        assert_eq!(out.matches('\n').count(), out.matches("\r\n").count());
        assert!(!out.contains("\nNOTE:forged") && !out.contains("\nFN:Forged") && !out.contains("\nTEL:555\r"));
        // read back, it is still one contact without a forged email or a second card
        let back = parse(&out);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0]["name"]["full"], "Ann Example");
        assert!(!back[0]["emails"].as_object().unwrap().values().any(|e| e["address"] == "forged@example.test"));
    }

    #[test]
    fn export_skips_pictures_the_reader_would_refuse_and_checks_media_types() {
        let big = "A".repeat(MAX_IMAGE_BYTES / 3 * 4 + 16);
        let card = json!({"name": {"full": "Ann Example"}, "media": {"m0": {"kind": "photo", "uri": format!("data:image/jpeg;base64,{big}")},
            "m1": {"kind": "logo", "uri": "data:image/x y;z,base64,AAAA".replace(",base64", ";base64"), "mediaType": "image/png"},
            "m2": {"kind": "photo", "uri": "data:image/png;base64,iVBORw0KGgo="}}});
        let out = generate(&[card]);
        assert!(!out.contains(&big[..100]));
        assert!(out.contains("PHOTO:data:image/png;base64,iVBORw0KGgo="));
        assert!(out.contains("LOGO:data:;base64,AAAA"));
    }

    #[test]
    fn duplicates_in_file_and_existing() {
        let existing = vec![json!({"emails": {"a": {"address": "A@x.org"}}})];
        let incoming = vec![json!({"emails": {"a": {"address": "a@x.org"}}}), json!({"emails": {"a": {"address": "b@x.org"}}}), json!({"emails": {"a": {"address": "B@X.org "}}})];
        assert_eq!(detect_duplicates(&existing, &incoming), vec![0, 2]);
        assert_eq!(parse_data_uri("data:;base64,AAA"), Some(("".into(), "AAA".into())));
        assert_eq!(parse_data_uri("data:image/png;base64,AAA"), Some(("image/png".into(), "AAA".into())));
    }

    #[test]
    fn title_org_link_round_trip() {
        let card = json!({
            "@type": "Card",
            "version": "1.0",
            "name": {"@type": "Name", "full": "Ada Lovelace", "components": [{"kind": "given", "value": "Ada"}, {"kind": "surname", "value": "Lovelace"}], "isOrdered": true},
            "organizations": {
                "o0": {"@type": "Organization", "name": "Analytical Engine Co", "units": [{"@type": "OrgUnit", "name": "R&D"}], "contexts": {"work": true}},
                "o1": {"@type": "Organization", "name": "Royal Society", "contexts": {"private": true}}
            },
            "titles": {
                "t0": {"@type": "Title", "name": "Chief Programmer", "kind": "title", "organizationId": "o0"},
                "t1": {"@type": "Title", "name": "Fellow", "kind": "role", "organizationId": "o1"},
                "t2": {"@type": "Title", "name": "Mathematician", "kind": "title"}
            }
        });
        let vcf = generate(&[card.clone()]);
        assert!(vcf.contains("org0.ORG;TYPE=WORK:Analytical Engine Co;R&D\r\n"), "{vcf}");
        assert!(vcf.contains("org1.ORG;TYPE=HOME:Royal Society\r\n"), "{vcf}");
        assert!(vcf.contains("org0.TITLE:Chief Programmer\r\n"), "{vcf}");
        assert!(vcf.contains("org1.ROLE:Fellow\r\n"), "{vcf}");
        assert!(vcf.contains("\r\nTITLE:Mathematician\r\n"), "{vcf}");
        let back = parse(&vcf);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0]["organizations"], card["organizations"]);
        assert_eq!(back[0]["titles"], card["titles"]);

        // Grouped TITLE appearing before ORG also links cleanly.
        let reversed = one_card("FN:Ada Lovelace\r\ng1.TITLE:Director\r\ng1.ORG:Babbage Labs");
        let parsed = parse(&reversed);
        assert_eq!(parsed[0]["titles"]["t0"]["organizationId"], "o0");
        assert_eq!(parsed[0]["organizations"]["o0"]["name"], "Babbage Labs");
    }

    #[test]
    fn calendars_and_scheduling_addresses_round_trip() {
        let card = json!({
            "@type": "Card",
            "version": "1.0",
            "name": {"@type": "Name", "full": "Cal User", "components": [{"kind": "given", "value": "Cal"}, {"kind": "surname", "value": "User"}], "isOrdered": true},
            "calendars": {
                "c0": {"@type": "Calendar", "kind": "calendar", "uri": "https://cal.example.com/work.ics", "contexts": {"work": true}, "pref": 1, "mediaType": "text/calendar", "label": "Work Cal"},
                "c1": {"@type": "Calendar", "kind": "freeBusy", "uri": "https://cal.example.com/freebusy.ifb", "contexts": {"private": true}}
            },
            "schedulingAddresses": {
                "sa0": {"@type": "SchedulingAddress", "uri": "mailto:cal@work.example", "contexts": {"work": true}, "pref": 1, "label": "Invites"}
            }
        });
        let vcf = generate(&[card.clone()]);
        let unfolded = vcf.replace("\r\n ", "");
        assert!(!unfolded.contains("X-ABLABEL="), "{unfolded}");
        assert!(unfolded.contains("item1.CALURI;TYPE=WORK;PREF=1;MEDIATYPE=text/calendar:https://cal.example.com/work.ics\r\nitem1.X-ABLabel:Work Cal\r\n"), "{unfolded}");
        assert!(unfolded.contains("FBURL;TYPE=HOME:https://cal.example.com/freebusy.ifb\r\n"), "{unfolded}");
        assert!(unfolded.contains("item2.CALADRURI;TYPE=WORK;PREF=1:mailto:cal@work.example\r\nitem2.X-ABLabel:Invites\r\n"), "{unfolded}");
        let back = parse(&vcf);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0]["calendars"], card["calendars"]);
        assert_eq!(back[0]["schedulingAddresses"], card["schedulingAddresses"]);
    }

    #[test]
    fn crypto_keys_round_trip() {
        let card = json!({
            "@type": "Card",
            "version": "1.0",
            "name": {"@type": "Name", "full": "Key User", "components": [{"kind": "given", "value": "Key"}, {"kind": "surname", "value": "User"}], "isOrdered": true},
            "cryptoKeys": {
                "ck0": {"@type": "CryptoKey", "uri": "https://keys.example.com/alice.asc", "mediaType": "application/pgp-keys", "contexts": {"work": true}, "pref": 1, "label": "PGP"},
                "ck1": {"@type": "CryptoKey", "uri": "openpgp4fpr:0123456789ABCDEF0123456789ABCDEF01234567", "contexts": {"private": true}},
                "ck2": {"@type": "CryptoKey", "uri": "data:application/pgp-keys;base64,mQENBF==", "mediaType": "application/pgp-keys"}
            }
        });
        let vcf = generate(&[card.clone()]);
        let unfolded = vcf.replace("\r\n ", "");
        assert!(!unfolded.contains("X-ABLABEL="), "{unfolded}");
        assert!(unfolded.contains("item1.KEY;TYPE=WORK;PREF=1;MEDIATYPE=application/pgp-keys:https://keys.example.com/alice.asc\r\nitem1.X-ABLabel:PGP\r\n"), "{unfolded}");
        assert!(unfolded.contains("KEY;TYPE=HOME:openpgp4fpr:0123456789ABCDEF0123456789ABCDEF01234567"), "{unfolded}");
        assert!(unfolded.contains("KEY;MEDIATYPE=application/pgp-keys:data:application/pgp-keys;base64,mQENBF=="), "{unfolded}");
        let back = parse(&vcf);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0]["cryptoKeys"], card["cryptoKeys"]);
    }

    #[test]
    fn directories_round_trip() {
        let card = json!({
            "@type": "Card",
            "version": "1.0",
            "name": {"@type": "Name", "full": "Dir User", "components": [{"kind": "given", "value": "Dir"}, {"kind": "surname", "value": "User"}], "isOrdered": true},
            "directories": {
                "d0": {"@type": "Directory", "kind": "directory", "uri": "ldap://ldap.example.com/o=Acme,c=US", "contexts": {"work": true}, "pref": 1, "listAs": 1, "label": "Corporate LDAP"},
                "d1": {"@type": "Directory", "kind": "entry", "uri": "https://dir.example.com/users/dir.vcf", "mediaType": "text/vcard", "pref": 2}
            }
        });
        let vcf = generate(&[card.clone()]);
        let unfolded = vcf.replace("\r\n ", "");
        assert!(!unfolded.contains("X-ABLABEL="), "{unfolded}");
        assert!(unfolded.contains("item1.ORG-DIRECTORY;TYPE=WORK;PREF=1;INDEX=1:ldap://ldap.example.com/o=Acme,c=US\r\nitem1.X-ABLabel:Corporate LDAP\r\n"), "{unfolded}");
        assert!(unfolded.contains("SOURCE;PREF=2;MEDIATYPE=text/vcard:https://dir.example.com/users/dir.vcf"), "{unfolded}");
        let back = parse(&vcf);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0]["directories"], card["directories"]);
    }

    #[test]
    fn personal_info_hobbies_interests_expertise_round_trip() {
        let card = json!({
            "@type": "Card",
            "version": "1.0",
            "name": {"@type": "Name", "full": "Hobby User", "components": [{"kind": "given", "value": "Hobby"}, {"kind": "surname", "value": "User"}], "isOrdered": true},
            "personalInfo": {
                "pi0": {"@type": "PersonalInfo", "kind": "hobby", "value": "Woodworking", "level": "high", "listAs": 1, "contexts": {"private": true}, "pref": 1},
                "pi1": {"@type": "PersonalInfo", "kind": "interest", "value": "R&B music", "level": "medium", "listAs": 2},
                "pi2": {"@type": "PersonalInfo", "kind": "expertise", "value": "Rust, compilers", "level": "high", "contexts": {"work": true}, "label": "Primary"},
                "pi3": {"@type": "PersonalInfo", "kind": "expertise", "value": "SQL", "level": "medium"},
                "pi4": {"@type": "PersonalInfo", "kind": "expertise", "value": "Haskell", "level": "low"}
            }
        });
        let vcf = generate(&[card.clone()]);
        let unfolded = vcf.replace("\r\n ", "");
        assert!(!unfolded.contains("X-ABLABEL="), "{unfolded}");
        assert!(unfolded.contains("HOBBY;LEVEL=high;INDEX=1;TYPE=HOME;PREF=1:Woodworking\r\n"), "{unfolded}");
        assert!(unfolded.contains("INTEREST;LEVEL=medium;INDEX=2:R&B music\r\n"), "{unfolded}");
        assert!(unfolded.contains("item1.EXPERTISE;LEVEL=expert;TYPE=WORK:Rust\\, compilers\r\nitem1.X-ABLabel:Primary\r\n"), "{unfolded}");
        assert!(unfolded.contains("EXPERTISE;LEVEL=average:SQL\r\n"), "{unfolded}");
        assert!(unfolded.contains("EXPERTISE;LEVEL=beginner:Haskell\r\n"), "{unfolded}");
        let back = parse(&vcf);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0]["personalInfo"], card["personalInfo"]);
    }

    #[test]
    fn per_address_geo_and_tz_round_trip() {
        let card = json!({
            "@type": "Card",
            "version": "1.0",
            "name": {"@type": "Name", "full": "Geo User", "components": [{"kind": "given", "value": "Geo"}, {"kind": "surname", "value": "User"}], "isOrdered": true},
            "addresses": {
                "a0": {
                    "@type": "Address",
                    "components": [{"kind": "name", "value": "1 Infinite Loop"}, {"kind": "locality", "value": "Cupertino"}, {"kind": "region", "value": "CA"}],
                    "contexts": {"work": true},
                    "coordinates": "geo:37.33182,-122.03118;u=10",
                    "timeZone": "America/Los_Angeles"
                },
                "a1": {
                    "@type": "Address",
                    "components": [{"kind": "name", "value": "10 Downing St"}, {"kind": "locality", "value": "London"}],
                    "contexts": {"private": true},
                    "coordinates": "geo:51.503363,-0.127625",
                    "timeZone": "Europe/London"
                }
            }
        });
        let vcf = generate(&[card.clone()]);
        assert!(vcf.contains("GEO=\"geo:37.33182,-122.03118;u=10\""), "{vcf}");
        assert!(vcf.contains("TZ=\"America/Los_Angeles\""), "{vcf}");
        assert!(vcf.contains("GEO=\"geo:51.503363,-0.127625\""), "{vcf}");
        assert!(vcf.contains("TZ=\"Europe/London\""), "{vcf}");
        // Coordinates and time zones live on ADR parameters, not orphaned top-level GEO/TZ lines.
        assert!(!vcf.contains("\r\nGEO:"), "{vcf}");
        assert!(!vcf.contains("\r\nTZ:"), "{vcf}");
        let back = parse(&vcf);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0]["addresses"], card["addresses"]);
    }

    #[test]
    fn nickname_pref_contexts_and_org_contexts_units_round_trip() {
        let card = json!({
            "@type": "Card",
            "version": "1.0",
            "name": {"@type": "Name", "full": "Nick Org", "components": [{"kind": "given", "value": "Nick"}, {"kind": "surname", "value": "Org"}], "isOrdered": true},
            "nicknames": {
                "k0": {"@type": "Nickname", "name": "Ace", "contexts": {"work": true}, "pref": 1, "label": "Office"},
                "k1": {"@type": "Nickname", "name": "Nicky, Jr.", "contexts": {"private": true}, "pref": 2}
            },
            "organizations": {
                "o0": {"@type": "Organization", "name": "Acme; Ltd", "units": [{"@type": "OrgUnit", "name": "Engineering"}, {"@type": "OrgUnit", "name": "Core; Platform"}], "contexts": {"work": true}, "pref": 1, "label": "Day Job", "sortAs": "Acme"},
                "o1": {"@type": "Organization", "units": [{"@type": "OrgUnit", "name": "Advisory Board"}], "contexts": {"private": true}}
            }
        });
        let vcf = generate(&[card.clone()]);
        let unfolded = vcf.replace("\r\n ", "");
        assert!(!unfolded.contains("X-ABLABEL="), "{unfolded}");
        assert!(unfolded.contains("item1.NICKNAME;TYPE=WORK;PREF=1:Ace\r\nitem1.X-ABLabel:Office\r\n"), "{unfolded}");
        assert!(unfolded.contains("NICKNAME;TYPE=HOME;PREF=2:Nicky\\, Jr.\r\n"), "{unfolded}");
        assert!(unfolded.contains("item2.ORG;TYPE=WORK;PREF=1;SORT-AS=\"Acme\":Acme\\; Ltd;Engineering;Core\\; Platform\r\nitem2.X-ABLabel:Day Job\r\n"), "{unfolded}");
        assert!(unfolded.contains("ORG;TYPE=HOME:;Advisory Board\r\n"), "{unfolded}");
        let back = parse(&vcf);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0]["nicknames"], card["nicknames"]);
        assert_eq!(back[0]["organizations"], card["organizations"]);
    }

    #[test]
    fn imports_realistic_apple_and_thunderbird_vcard4() {
        let vcf = concat!(
            "BEGIN:VCARD\r\n",
            "VERSION:4.0\r\n",
            "PRODID:-//Apple Inc.//macOS 15.2//EN\r\n",
            "UID:urn:uuid:9b1deb4d-3b7d-4bad-9bdd-2b0d7b3dcb6d\r\n",
            "N:Kaya;Deniz;;Dr.;\r\n",
            "FN:Dr. Deniz Kaya\r\n",
            "NICKNAME;TYPE=WORK;PREF=1:DK\r\n",
            "NICKNAME;TYPE=HOME;PREF=2:Den\r\n",
            "item1.ORG;TYPE=WORK:Northwind Systems;Cloud;Storage\r\n",
            "item1.TITLE:Principal Architect\r\n",
            "item1.ROLE:Tech Lead\r\n",
            "item1.X-ABLabel:_$!<Employer>!$_\r\n",
            "item2.ORG;TYPE=HOME:Open Source Collective\r\n",
            "item2.ROLE:Maintainer\r\n",
            "EMAIL;TYPE=WORK;PREF=1:deniz@northwind.example\r\n",
            "ADR;TYPE=WORK;GEO=\"geo:47.6062,-122.3321\";TZ=\"America/Los_Angeles\":;;400 Pine St;Seattle;WA;98101;USA\r\n",
            "ADR;TYPE=HOME;GEO=\"geo:41.0082,28.9784\";TZ=\"Europe/Istanbul\":;;Bagdat Cd 10;Istanbul;;34728;TR\r\n",
            "CALURI;TYPE=WORK;PREF=1:https://cal.northwind.example/deniz.ics\r\n",
            "CALADRURI;TYPE=WORK;PREF=1:mailto:deniz@northwind.example\r\n",
            "FBURL;TYPE=WORK:https://cal.northwind.example/deniz.ifb\r\n",
            "KEY;TYPE=WORK;MEDIATYPE=application/pgp-keys:https://keys.northwind.example/deniz.asc\r\n",
            "ORG-DIRECTORY;TYPE=WORK;INDEX=1:ldap://ldap.northwind.example/o=Northwind\r\n",
            "SOURCE:https://dir.northwind.example/people/deniz.vcf\r\n",
            "HOBBY;LEVEL=high:Sailing\r\n",
            "INTEREST;LEVEL=medium:Typography\r\n",
            "EXPERTISE;LEVEL=expert;TYPE=WORK:Distributed Systems\r\n",
            "END:VCARD\r\n"
        );
        let cards = parse(vcf);
        assert_eq!(cards.len(), 1);
        let c = &cards[0];
        assert_eq!(c["nicknames"]["k0"]["name"], "DK");
        assert_eq!(c["nicknames"]["k0"]["pref"], 1);
        assert_eq!(c["nicknames"]["k0"]["contexts"]["work"], true);
        assert_eq!(c["nicknames"]["k1"]["name"], "Den");
        assert_eq!(c["nicknames"]["k1"]["pref"], 2);
        assert_eq!(c["nicknames"]["k1"]["contexts"]["private"], true);

        assert_eq!(c["organizations"]["o0"]["name"], "Northwind Systems");
        assert_eq!(c["organizations"]["o0"]["label"], "Employer");
        assert_eq!(c["organizations"]["o0"]["contexts"]["work"], true);
        assert_eq!(c["organizations"]["o0"]["units"][0]["name"], "Cloud");
        assert_eq!(c["organizations"]["o0"]["units"][1]["name"], "Storage");
        assert_eq!(c["organizations"]["o1"]["name"], "Open Source Collective");
        assert_eq!(c["organizations"]["o1"]["contexts"]["private"], true);

        assert_eq!(c["titles"]["t0"]["name"], "Principal Architect");
        assert_eq!(c["titles"]["t0"]["kind"], "title");
        assert_eq!(c["titles"]["t0"]["organizationId"], "o0");
        assert_eq!(c["titles"]["t1"]["name"], "Tech Lead");
        assert_eq!(c["titles"]["t1"]["kind"], "role");
        assert_eq!(c["titles"]["t1"]["organizationId"], "o0");
        assert_eq!(c["titles"]["t2"]["name"], "Maintainer");
        assert_eq!(c["titles"]["t2"]["kind"], "role");
        assert_eq!(c["titles"]["t2"]["organizationId"], "o1");

        assert_eq!(c["addresses"]["a0"]["coordinates"], "geo:47.6062,-122.3321");
        assert_eq!(c["addresses"]["a0"]["timeZone"], "America/Los_Angeles");
        assert_eq!(c["addresses"]["a1"]["coordinates"], "geo:41.0082,28.9784");
        assert_eq!(c["addresses"]["a1"]["timeZone"], "Europe/Istanbul");

        assert_eq!(c["calendars"]["c0"]["kind"], "calendar");
        assert_eq!(c["calendars"]["c0"]["uri"], "https://cal.northwind.example/deniz.ics");
        assert_eq!(c["calendars"]["c1"]["kind"], "freeBusy");
        assert_eq!(c["schedulingAddresses"]["sa0"]["uri"], "mailto:deniz@northwind.example");
        assert_eq!(c["cryptoKeys"]["ck0"]["uri"], "https://keys.northwind.example/deniz.asc");
        assert_eq!(c["cryptoKeys"]["ck0"]["mediaType"], "application/pgp-keys");
        assert_eq!(c["directories"]["d0"]["kind"], "directory");
        assert_eq!(c["directories"]["d0"]["listAs"], 1);
        assert_eq!(c["directories"]["d1"]["kind"], "entry");
        assert_eq!(c["personalInfo"]["pi0"]["kind"], "hobby");
        assert_eq!(c["personalInfo"]["pi0"]["level"], "high");
        assert_eq!(c["personalInfo"]["pi1"]["kind"], "interest");
        assert_eq!(c["personalInfo"]["pi2"]["kind"], "expertise");
        assert_eq!(c["personalInfo"]["pi2"]["level"], "high");

        // Full round-trip of the imported Apple/Thunderbird card preserves every single field.
        let exported = generate(&cards);
        let unfolded = exported.replace("\r\n ", "");
        assert!(unfolded.contains("EXPERTISE;LEVEL=expert;TYPE=WORK:Distributed Systems\r\n"), "{unfolded}");
        assert!(unfolded.contains("org0.X-ABLabel:Employer\r\n"), "{unfolded}");
        let reimported = parse(&exported);
        assert_eq!(reimported[0], cards[0]);
    }

    #[test]
    fn vcard3_extended_properties_import_without_regression() {
        let v3 = concat!(
            "BEGIN:VCARD\r\n",
            "VERSION:3.0\r\n",
            "N:Smith;Sam;;;\r\n",
            "FN:Sam Smith\r\n",
            "NICKNAME;TYPE=WORK,PREF:Sammy\r\n",
            "ORG;TYPE=WORK:Legacy Corp;Ops\r\n",
            "TITLE:Operator\r\n",
            "ADR;TYPE=WORK:;;99 Oak Ave;Austin;TX;73301;USA\r\n",
            "GEO:30.2672;-97.7431\r\n",
            "TZ:-06:00\r\n",
            "KEY;ENCODING=b;TYPE=PGP:mQENBF==\r\n",
            "CALURI:https://cal.legacy.example/sam.ics\r\n",
            "CALADRURI:mailto:sam@legacy.example\r\n",
            "END:VCARD\r\n"
        );
        let cards = parse(v3);
        assert_eq!(cards.len(), 1);
        let c = &cards[0];
        assert_eq!(c["nicknames"]["k0"]["name"], "Sammy");
        assert_eq!(c["nicknames"]["k0"]["pref"], 1);
        assert_eq!(c["nicknames"]["k0"]["contexts"]["work"], true);
        assert_eq!(c["organizations"]["o0"]["name"], "Legacy Corp");
        assert_eq!(c["organizations"]["o0"]["units"][0]["name"], "Ops");
        assert_eq!(c["organizations"]["o0"]["contexts"]["work"], true);
        assert_eq!(c["titles"]["t0"]["name"], "Operator");
        assert!(c["titles"]["t0"].get("organizationId").is_none());
        assert_eq!(c["addresses"]["a0"]["coordinates"], "geo:30.2672,-97.7431");
        assert_eq!(c["addresses"]["a0"]["timeZone"], "Etc/GMT+6");
        assert_eq!(c["cryptoKeys"]["ck0"]["uri"], "data:application/pgp-keys;base64,mQENBF==");
        assert_eq!(c["cryptoKeys"]["ck0"]["mediaType"], "application/pgp-keys");
        assert_eq!(c["calendars"]["c0"]["uri"], "https://cal.legacy.example/sam.ics");
        assert_eq!(c["schedulingAddresses"]["sa0"]["uri"], "mailto:sam@legacy.example");
    }

    #[test]
    fn a1_expertise_levels_map_rfc9555_round_trip() {
        let vcf = one_card(concat!(
            "FN:Level Check\r\n",
            "EXPERTISE;LEVEL=beginner:Go\r\n",
            "EXPERTISE;LEVEL=average:Python\r\n",
            "EXPERTISE;LEVEL=expert:Rust\r\n",
            "HOBBY;LEVEL=low:Chess\r\n",
            "INTEREST;LEVEL=high:Music"
        ));
        let cards = parse(&vcf);
        assert_eq!(cards[0]["personalInfo"]["pi0"]["level"], "low");
        assert_eq!(cards[0]["personalInfo"]["pi1"]["level"], "medium");
        assert_eq!(cards[0]["personalInfo"]["pi2"]["level"], "high");
        assert_eq!(cards[0]["personalInfo"]["pi3"]["level"], "low");
        assert_eq!(cards[0]["personalInfo"]["pi4"]["level"], "high");

        let exported = generate(&cards);
        assert!(exported.contains("EXPERTISE;LEVEL=beginner:Go\r\n"), "{exported}");
        assert!(exported.contains("EXPERTISE;LEVEL=average:Python\r\n"), "{exported}");
        assert!(exported.contains("EXPERTISE;LEVEL=expert:Rust\r\n"), "{exported}");
        assert!(exported.contains("HOBBY;LEVEL=low:Chess\r\n"), "{exported}");
        assert!(exported.contains("INTEREST;LEVEL=high:Music\r\n"), "{exported}");
        assert_eq!(parse(&exported), cards);
    }

    #[test]
    fn a2_utc_offset_timezones_convert_and_preserve_unrepresentable() {
        let vcf = one_card(concat!(
            "FN:Zone User\r\n",
            "ADR;TZ=\"-06:00\":;;1 West St;Austin;TX;;USA\r\n",
            "ADR;TZ=\"+03:00\":;;2 East St;Istanbul;;;TR\r\n",
            "ADR;TZ=\"+1400\":;;3 Line Islands;;;;KI\r\n",
            "ADR;TZ=\"-1200\":;;4 Baker Island;;;;US\r\n",
            "ADR;TZ=\"+00:00\":;;5 Prime Meridian;London;;;UK\r\n",
            "ADR;TZ=\"Z\":;;6 Greenwich;London;;;UK\r\n",
            "ADR;TZ=\"+05:30\":;;7 MG Road;Bengaluru;;;IN\r\n",
            "ADR;TZ=\"+0545\":;;8 Durbar Marg;Kathmandu;;;NP\r\n",
            "ADR;TZ=\"+15:00\":;;9 Out of Range;;;;XX\r\n",
            "TZ;TYPE=WORK:+05:30\r\n",
            "TZ;VALUE=utc-offset:-0930\r\n",
            "TZ:-13:00"
        ));
        let cards = parse(&vcf);
        let addrs = &cards[0]["addresses"];
        assert_eq!(addrs["a0"]["timeZone"], "Etc/GMT+6");
        assert_eq!(addrs["a1"]["timeZone"], "Etc/GMT-3");
        assert_eq!(addrs["a2"]["timeZone"], "Etc/GMT-14");
        assert_eq!(addrs["a3"]["timeZone"], "Etc/GMT+12");
        assert_eq!(addrs["a4"]["timeZone"], "Etc/UTC");
        assert_eq!(addrs["a5"]["timeZone"], "Etc/UTC");
        // Unrepresentable offsets on ADR stay out of Address.timeZone and normalise to RFC 7095 ±HH:MM in vCardParams.
        assert!(addrs["a6"].get("timeZone").is_none());
        assert_eq!(addrs["a6"]["vCardParams"]["tz"], "+05:30");
        assert!(addrs["a7"].get("timeZone").is_none());
        assert_eq!(addrs["a7"]["vCardParams"]["tz"], "+05:45");
        assert!(addrs["a8"].get("timeZone").is_none());
        assert_eq!(addrs["a8"]["vCardParams"]["tz"], "+15:00");
        // Unrepresentable top-level TZ offsets stay out of Address.timeZone and normalise to RFC 7095 §3.5.9 ±HH:MM in vCardProps.
        assert_eq!(cards[0]["vCardProps"], json!([
            ["tz", {"type": "work"}, "utc-offset", "+05:30"],
            ["tz", {}, "utc-offset", "-09:30"],
            ["tz", {}, "utc-offset", "-13:00"]
        ]));

        // Export uses RFC 6350 §4.7 vCard 4.0 utc-offset syntax (±HHMM, no colon) for both ADR;TZ= and top-level TZ.
        let exported = generate(&cards);
        let unfolded = exported.replace("\r\n ", "");
        assert!(unfolded.contains("TZ=\"Etc/GMT+6\""), "{unfolded}");
        assert!(unfolded.contains("TZ=\"Etc/GMT-3\""), "{unfolded}");
        assert!(unfolded.contains("TZ=\"Etc/GMT-14\""), "{unfolded}");
        assert!(unfolded.contains("TZ=\"Etc/GMT+12\""), "{unfolded}");
        assert!(unfolded.contains("TZ=\"Etc/UTC\""), "{unfolded}");
        assert!(unfolded.contains("TZ=\"+0530\""), "{unfolded}");
        assert!(unfolded.contains("TZ=\"+0545\""), "{unfolded}");
        assert!(unfolded.contains("TZ=\"+1500\""), "{unfolded}");
        assert!(!unfolded.contains("TZ=\"+05:30\""), "{unfolded}");
        assert!(!unfolded.contains("TZ=\"+15:00\""), "{unfolded}");
        assert!(unfolded.contains("TZ;TYPE=WORK;VALUE=utc-offset:+0530\r\n"), "{unfolded}");
        assert!(unfolded.contains("TZ;VALUE=utc-offset:-0930\r\n"), "{unfolded}");
        assert!(unfolded.contains("TZ;VALUE=utc-offset:-1300\r\n"), "{unfolded}");
        assert!(!unfolded.contains("VALUE=utc-offset:+05:30"), "{unfolded}");
        assert!(!unfolded.contains("VALUE=utc-offset:-13:00"), "{unfolded}");
        assert_eq!(parse(&exported), cards);
    }

    #[test]
    fn a3_r1_preserved_groups_do_not_collide_with_allocated_item_or_org_groups() {
        let vcf = one_card(concat!(
            "FN:Mixed Groups\r\n",
            "item1.TZ;VALUE=utc-offset:+0530\r\n",
            "org0.TZ;VALUE=utc-offset:-0930\r\n",
            "EMAIL;X-ABLABEL=\"Billing\":billing@example.test\r\n",
            "TEL;X-ABLABEL=\"Desk\":+1 555 0101\r\n",
            "g.ORG:Acme\r\n",
            "g.X-ABLabel:Employer\r\n",
            "g.TITLE:CTO"
        ));
        let cards = parse(&vcf);
        assert_eq!(cards.len(), 1);
        let exported = generate(&cards);
        let unfolded = exported.replace("\r\n ", "");
        // Preserved groups keep their names and values (normalised to RFC 6350 ±HHMM).
        assert!(unfolded.contains("item1.TZ;VALUE=utc-offset:+0530\r\n"), "{unfolded}");
        assert!(unfolded.contains("org0.TZ;VALUE=utc-offset:-0930\r\n"), "{unfolded}");
        // Newly allocated itemN and orgN groups skip reserved item1 and org0.
        assert!(!unfolded.contains("item1.EMAIL"), "{unfolded}");
        assert!(!unfolded.contains("item1.X-ABLabel"), "{unfolded}");
        assert!(!unfolded.contains("org0.ORG"), "{unfolded}");
        assert!(!unfolded.contains("org0.TITLE"), "{unfolded}");
        assert!(unfolded.contains("item2.EMAIL:billing@example.test\r\nitem2.X-ABLabel:Billing\r\n"), "{unfolded}");
        assert!(unfolded.contains("item3.TEL:+1 555 0101\r\nitem3.X-ABLabel:Desk\r\n"), "{unfolded}");
        assert!(unfolded.contains("org1.ORG:Acme\r\norg1.X-ABLabel:Employer\r\n"), "{unfolded}");
        assert!(unfolded.contains("org1.TITLE:CTO\r\n"), "{unfolded}");
        assert_eq!(parse(&exported), cards);
    }

    #[test]
    fn a3_custom_labels_export_as_grouped_x_ablabel_and_import_both_forms() {
        let card = json!({
            "@type": "Card",
            "version": "1.0",
            "name": {"@type": "Name", "full": "Label User", "components": [{"kind": "given", "value": "Label"}, {"kind": "surname", "value": "User"}], "isOrdered": true},
            "nicknames": {"k0": {"@type": "Nickname", "name": "Lab", "label": "Team Nick"}},
            "emails": {"e0": {"@type": "EmailAddress", "address": "lab@example.test", "label": "Billing"}},
            "phones": {"p0": {"@type": "Phone", "number": "+1 555 0100", "label": "Cabin"}},
            "organizations": {
                "o0": {"@type": "Organization", "name": "Linked Org", "label": "Employer"},
                "o1": {"@type": "Organization", "name": "Side Org", "label": "Board"}
            },
            "titles": {"t0": {"@type": "Title", "name": "CTO", "kind": "title", "organizationId": "o0"}},
            "addresses": {"a0": {"@type": "Address", "components": [{"kind": "name", "value": "1 Pine St"}], "label": "HQ"}},
            "onlineServices": {"s0": {"@type": "OnlineService", "uri": "xmpp:lab@chat.example", "label": "Ops Chat"}},
            "links": {"l0": {"@type": "Link", "uri": "https://lab.example/", "label": "Portfolio"}},
            "calendars": {"c0": {"@type": "Calendar", "kind": "calendar", "uri": "https://cal.example/lab.ics", "label": "Team Cal"}},
            "schedulingAddresses": {"sa0": {"@type": "SchedulingAddress", "uri": "mailto:sched@example.test", "label": "Booking"}},
            "cryptoKeys": {"ck0": {"@type": "CryptoKey", "uri": "https://keys.example/lab.asc", "label": "Signing"}},
            "directories": {"d0": {"@type": "Directory", "kind": "directory", "uri": "ldap://dir.example/o=Lab", "label": "LDAP"}},
            "personalInfo": {"pi0": {"@type": "PersonalInfo", "kind": "hobby", "value": "Rowing", "label": "Weekend"}}
        });
        let exported = generate(std::slice::from_ref(&card));
        let unfolded = exported.replace("\r\n ", "");
        assert!(!unfolded.contains("X-ABLABEL="), "{unfolded}");
        assert!(unfolded.contains("org0.ORG:Linked Org\r\norg0.X-ABLabel:Employer\r\n"), "{unfolded}");
        assert!(unfolded.contains("org0.TITLE:CTO\r\n"), "{unfolded}");
        assert!(unfolded.contains(".X-ABLabel:Team Nick\r\n"), "{unfolded}");
        assert!(unfolded.contains(".X-ABLabel:Billing\r\n"), "{unfolded}");
        assert!(unfolded.contains(".X-ABLabel:Cabin\r\n"), "{unfolded}");
        assert!(unfolded.contains(".X-ABLabel:Board\r\n"), "{unfolded}");
        assert!(unfolded.contains(".X-ABLabel:HQ\r\n"), "{unfolded}");
        assert!(unfolded.contains(".X-ABLabel:Ops Chat\r\n"), "{unfolded}");
        assert!(unfolded.contains(".X-ABLabel:Portfolio\r\n"), "{unfolded}");
        assert!(unfolded.contains(".X-ABLabel:Team Cal\r\n"), "{unfolded}");
        assert!(unfolded.contains(".X-ABLabel:Booking\r\n"), "{unfolded}");
        assert!(unfolded.contains(".X-ABLabel:Signing\r\n"), "{unfolded}");
        assert!(unfolded.contains(".X-ABLabel:LDAP\r\n"), "{unfolded}");
        assert!(unfolded.contains(".X-ABLabel:Weekend\r\n"), "{unfolded}");
        assert_eq!(parse(&exported)[0], card);

        // Parameter form X-ABLABEL="..." still imports cleanly.
        let legacy = one_card(concat!(
            "FN:Legacy Label\r\n",
            "EMAIL;X-ABLABEL=\"Legacy Mail\":old@example.test\r\n",
            "NICKNAME;X-ABLABEL=\"Old Nick\":Oldie\r\n",
            "CALURI;X-ABLABEL=\"Old Cal\":https://cal.example/old.ics"
        ));
        let parsed = parse(&legacy);
        assert_eq!(parsed[0]["emails"]["e0"]["label"], "Legacy Mail");
        assert_eq!(parsed[0]["nicknames"]["k0"]["label"], "Old Nick");
        assert_eq!(parsed[0]["calendars"]["c0"]["label"], "Old Cal");
    }

    #[test]
    fn a4_normalize_geo_does_not_panic_on_non_ascii_utf8_boundary() {
        let malformed = one_card(concat!(
            "FN:Malformed Geo\r\n",
            "ADR;GEO=\"12,é\":;;1 Main St;;;;\r\n",
            "ADR:;;2 Oak St;;;;\r\n",
            "GEO:12,é\r\n",
            "EMAIL:a@é.test"
        ));
        let cards = parse(&malformed);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0]["addresses"]["a0"]["coordinates"], "geo:12,é");
        assert_eq!(cards[0]["addresses"]["a1"]["coordinates"], "geo:12,é");
        let exported = generate(&cards);
        assert_eq!(parse(&exported), cards);
    }

    #[test]
    fn a7_ambiguous_multi_org_group_does_not_link_title() {
        let vcf = one_card(concat!(
            "FN:Multi Org\r\n",
            "g1.ORG:Acme\r\n",
            "g1.ORG:Globex\r\n",
            "g1.TITLE:VP\r\n",
            "g1.ROLE:Executive\r\n",
            "g2.ORG:Solo Inc\r\n",
            "g2.TITLE:CEO\r\n",
            "g2.ROLE:Founder"
        ));
        let cards = parse(&vcf);
        assert_eq!(cards.len(), 1);
        let c = &cards[0];
        assert!(c["titles"]["t0"].get("organizationId").is_none());
        assert_eq!(c["titles"]["t0"]["name"], "VP");
        assert!(c["titles"]["t1"].get("organizationId").is_none());
        assert_eq!(c["titles"]["t1"]["name"], "Executive");
        assert_eq!(c["titles"]["t1"]["kind"], "role");
        assert_eq!(c["titles"]["t2"]["name"], "CEO");
        assert_eq!(c["titles"]["t2"]["organizationId"], "o2");
        assert_eq!(c["titles"]["t3"]["name"], "Founder");
        assert_eq!(c["titles"]["t3"]["kind"], "role");
        assert_eq!(c["titles"]["t3"]["organizationId"], "o2");
        assert_eq!(c["organizations"]["o2"]["name"], "Solo Inc");
        let exported = generate(&cards);
        assert_eq!(parse(&exported), cards);
    }
}
