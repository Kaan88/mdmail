//! Filter rules compatible with Bulwark (lib/sieve/generator.ts, parser.ts, period.ts,
//! vacation-forward.ts, vacation-audience.ts): rules are kept as JSON in a
//! `/* @metadata:begin ... @metadata:end */` block at the top of the Sieve script, followed by the
//! generated Sieve (vacation include / auto-reply / forwarding, then the rules) and, unchanged,
//! any rules other clients wrote.
use serde_json::{json, Value};

const BEGIN: &str = "/* @metadata:begin";
const END: &str = "@metadata:end */";
const EXTERNAL: &str = "# --- External rules (managed outside Bulwark) ---";
const SERVER_BEGIN: &str = "# --- Server rules (managed outside Bulwark) ---";
const SERVER_END: &str = "# --- End of server rules ---";
const VACATION_FORWARD_MARKER: &str = "# Vacation forwarding";
pub(crate) const EXTERNAL_RULES_CHECKED: &str = "externalRulesChecked";
/// Metadata keys this editor regenerates.
const KNOWN_KEYS: [&str; 7] = ["version", EXTERNAL_RULES_CHECKED, "rules", "vacation", "includeVacation", "vacationForward", "vacationAudience"];

pub struct Parsed {
    /// The whole metadata object; save with `with_rules` so the extras are kept.
    pub metadata: Value,
    /// Everything that is not Bulwark's (other clients' rules), kept verbatim.
    pub external: String,
    /// The metadata is something Bulwark itself would take for a hand-edited script (unknown
    /// version or keys, a period or forward it cannot read): do not rewrite it.
    pub locked: bool,
    /// The script the vacation include names ("vacation", "managed") as written (Bulwark
    /// parseScript vacationScriptName). None without an include.
    pub include_name: Option<String>,
    /// That include stands outside the audience test, as it is written while the auto-reply is
    /// off (Bulwark vacationAudienceIdle).
    pub audience_idle: bool,
}

/// Bulwark extractServerRules (lib/sieve/server-rules.ts, 1.22): the first region the mail host
/// manages, between two marker lines. Returns the script without it and the interior, trimmed;
/// without an end marker the script is returned as it is. Only a comment line at the script's top
/// level is a marker (`comment_lines`).
fn extract_server_rules(content: &str) -> (String, String) {
    let line_end = |at: usize| content[at..].find('\n').map_or(content.len(), |n| at + n + 1);
    let lines = comment_lines(content);
    let find = |marker: &str, from: usize| lines.iter().find(|(at, line)| *at >= from && line.trim() == marker).map(|l| l.0);
    let Some(begin) = find(SERVER_BEGIN, 0) else { return (content.to_string(), String::new()) };
    let interior = line_end(begin);
    let Some(end) = find(SERVER_END, interior) else { return (content.to_string(), String::new()) };
    (format!("{}{}", &content[..begin], &content[line_end(end)..]), content[interior..end].trim().to_string())
}

/// The region as the generator writes it.
fn render_server_rules(region: &str) -> String { format!("{SERVER_BEGIN}\n{}\n{SERVER_END}", region.trim()) }

/// `external` as `Parsed` carries it: the server rules region (kept first, verbatim), then the rest.
fn with_server_region(region: &str, rest: String) -> String {
    if region.is_empty() { rest } else if rest.is_empty() { render_server_rules(region) } else { format!("{}\n\n{rest}", render_server_rules(region)) }
}

pub fn parse(script: &str) -> Parsed {
    let Some(b) = script.find(BEGIN) else {
        // Stalwart writes a bare vacation script (no metadata): Bulwark reads it as the auto-reply
        if let Some(v) = vacation_only(script) {
            return Parsed { metadata: json!({"version": 1, "rules": [], "vacation": v}), external: String::new(), locked: false, include_name: None, audience_idle: false };
        }
        // nothing in it is Bulwark's: every block is kept, whatever its comments say (Bulwark
        // parseScript filters "# Rule:" / "# Vacation auto-reply" only after its metadata)
        let metadata = json!({"version": 1, "rules": []});
        let (cleaned, region) = extract_server_rules(script);
        let external = with_server_region(&region, external_blocks(cleaned.trim(), &metadata, false, !region.is_empty(), None));
        return Parsed { metadata, external, locked: false, include_name: None, audience_idle: false };
    };
    let e = script[b..].find(END).map(|i| b + i).unwrap_or(script.len());
    let json_txt = script[b + BEGIN.len()..e].replace("*\\/", "*/");
    let parsed: Option<Value> = serde_json::from_str(json_txt.trim()).ok();
    let rest = &script[(e + END.len()).min(script.len())..];
    let locked = parsed.as_ref().is_none_or(|m| !metadata_ok(m));
    let metadata = parsed.unwrap_or(json!({"version": 1, "rules": []}));
    let (rest_clean, region) = extract_server_rules(rest);
    // A plugin can put requirements before the metadata. Keep just those
    // statements, without reclassifying unrelated leading comments as rules.
    let mut source = String::new();
    for block in scan_top_level(&script[..b]) {
        if block.kind == "require" { source.push_str(&block.statement); source.push('\n'); }
    }
    source.push_str(&rest_clean);
    let mut owned = (!locked && metadata[EXTERNAL_RULES_CHECKED] == true).then(|| OwnedBlocks::new(&metadata));
    let external = with_server_region(&region, external_blocks(&source, &metadata, true, !region.is_empty(), owned.as_mut()));
    let (include_name, audience_idle) = if let Some(owned) = owned {
        owned.found_include.map_or((None, false), |(name, idle)| (Some(name.into()), idle))
    } else if metadata["includeVacation"] == true {
        vacation_include_of(&rest_clean, metadata.get("vacationAudience").is_some())
    } else { (None, false) };
    Parsed { metadata, external, locked, include_name, audience_idle }
}

/// The script the "# Vacation auto-reply" block includes, and whether that include stands outside
/// the audience test (Bulwark parseScript: the include statement on its own line; the audience
/// test opens its block right before it).
fn vacation_include_of(rest: &str, has_audience: bool) -> (Option<String>, bool) {
    for b in scan_top_level(rest) {
        let raw = b.raw.as_str();
        if !has_vacation_comment(raw) { continue; }
        // Only consider command lines. An include in a quoted string, a block
        // comment or the text of an auto-reply cannot name a script.
        let bytes = raw.as_bytes();
        let mut scan = 0;
        let mut offset = 0;
        for line in raw.split_inclusive('\n') {
            while scan < offset {
                scan = match bytes[scan] {
                    b'"' => skip_string(bytes, scan),
                    b'#' => skip_hash(bytes, scan),
                    b'/' if bytes.get(scan + 1) == Some(&b'*') => skip_block_comment(bytes, scan),
                    b't' | b'T' => skip_text(bytes, scan).unwrap_or(scan + 1),
                    _ => scan + 1,
                };
            }
            if scan > offset { offset += line.len(); continue; }
            let t = line.trim();
            let is_include = t.strip_prefix("include").is_some_and(|r| r.starts_with([' ', '\t', ':', '"'])) && t.ends_with(';');
            if let Some((q, name)) = quoted(t).first().filter(|_| is_include) {
                if !t[..*q].contains(';') {
                    let idle = has_audience && !raw[..offset].trim_end().ends_with('{');
                    return (Some(unescape_sieve(name)), idle);
                }
            }
            offset += line.len();
        }
    }
    (None, false)
}

fn external_headers(rest: &str) -> impl Iterator<Item = (usize, &str)> {
    comment_lines(rest).into_iter().filter(|(_, line)| line.trim() == EXTERNAL)
}

/// Keep external commands even when they are interleaved with the generated ones.
/// Marked scripts use statement ownership before the External header; older scripts still
/// use the conventional comments. Without metadata all commands are external.
fn external_blocks(rest: &str, meta: &Value, after_meta: bool, has_region: bool, mut owned: Option<&mut OwnedBlocks>) -> String {
    let mut rest = rest.to_string();
    let mut own_end = usize::MAX;
    if after_meta {
        let headers: Vec<_> = external_headers(&rest).map(|(at, line)| at..at + line.len()).collect();
        // A checked script can deliberately keep a rule below the header that looks like our own.
        if meta[EXTERNAL_RULES_CHECKED] == true {
            if let Some(first) = headers.first() { own_end = first.start; }
        }
        for line in headers.into_iter().rev() { rest.replace_range(line, ""); }
    }
    let names: Vec<String> = meta["rules"].as_array().map(|a| a.iter().map(|r| collapse_ws(r["name"].as_str().unwrap_or("")).trim().to_string()).collect()).unwrap_or_default();
    let forward_on = meta["vacationForward"]["enabled"] == true;
    let mut requires: Vec<String> = vec![];
    let mut kept: Vec<String> = vec![];
    let blocks = scan_top_level(&rest);
    let mut consumed = 0;
    for b in blocks {
        consumed += b.raw.len();
        if b.kind == "require" {
            for t in require_tokens(&b.statement) { if !requires.contains(&t) { requires.push(t); } }
            continue;
        }
        // A closing marker belongs to the preceding command, even when
        // the following command is regenerated from metadata.
        let raw = keep_plugin_end(&b.raw, &mut kept);
        if after_meta && consumed - b.statement.len() < own_end {
            if let Some(own) = owned.as_deref_mut() {
                if own.take(&b.statement) { continue; }
            } else {
                let comments = comment_lines(raw);
                let rule_name = comments.iter().find_map(|(_, l)| {
                    let t = l.trim_start().strip_prefix('#')?.trim_start();
                    t.strip_prefix("Rule:").map(|n| collapse_ws(n).trim().to_string())
                });
                if rule_name.is_some_and(|n| names.contains(&n)) { continue; }
                if has_vacation_comment(raw) { continue; }
                if forward_on && comments.iter().any(|(_, l)| l.trim() == VACATION_FORWARD_MARKER) { continue; }
            }
        }
        kept.push(raw.trim().to_string());
    }
    keep_plugin_end(&rest[consumed..], &mut kept);
    if after_meta && !kept.iter().any(|k| has_word(k, "include")) { requires.retain(|r| r != "include"); }
    let mut out = String::new();
    // the host's region has no require of its own: its tokens stay even with no block left
    if !requires.is_empty() && (!kept.is_empty() || has_region) {
        out.push_str(&format!("require [{}];\n", requires.iter().map(|r| format!("\"{r}\"")).collect::<Vec<_>>().join(", ")));
    }
    out.push_str(&kept.join("\n\n"));
    out.trim().to_string()
}

/// Compare the executable tokens, not the names in preceding comments. A whitespace
/// change between tokens is harmless, but not a change to the contents of a string.
fn statement_key(s: &str) -> Vec<String> {
    let bytes = s.as_bytes();
    let mut key = Vec::new();
    let mut i = 0;
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    while i < bytes.len() {
        let start = i;
        i = match bytes[i] {
            b' ' | b'\t' | b'\r' | b'\n' => { i += 1; continue; }
            b'"' => skip_string(bytes, i),
            b'#' => skip_hash(bytes, i),
            b'/' if bytes.get(i + 1) == Some(&b'*') => skip_block_comment(bytes, i),
            b't' | b'T' if skip_text(bytes, i).is_some() => skip_text(bytes, i).unwrap_or(bytes.len()),
            c if word(c) || c == b':' => {
                i += 1;
                while bytes.get(i).is_some_and(|&c| word(c)) { i += 1; }
                i
            }
            _ => i + s[i..].chars().next().unwrap().len_utf8(),
        };
        key.push(s[start..i].trim_end_matches('\r').replace("\r\n", "\n"));
    }
    key
}

#[derive(Default)]
struct OwnedBlocks {
    // Each entry is one generated block with alternative server forms.
    blocks: Vec<Vec<Vec<String>>>,
    includes: Vec<(Vec<String>, &'static str, bool)>,
    found_include: Option<(&'static str, bool)>,
}

impl OwnedBlocks {
    fn new(meta: &Value) -> Self {
        let mut own = Self::default();
        if meta["includeVacation"] == true {
            let audience = meta.get("vacationAudience").filter(|a| valid_audience(a));
            for name in [crate::vacation::VACATION_SCRIPT_NAME, crate::vacation::MANAGED_SCRIPT_NAME] {
                // Also read scripts that mdmail saved with :once.
                for once in [false, true] {
                    let mut add = |narrow: Option<&Value>, period: &[String]| {
                        let form = vacation_include_statement(name, once, narrow, period);
                        own.includes.push((statement_key(&form), name, audience.is_some() && narrow.is_none()));
                    };
                    add(None, &[]);
                    if let Some(a) = audience {
                        add(Some(a), &[]);
                        if let Some(period) = period_tests(a).filter(|p| !p.is_empty()) {
                            add(Some(a), &period);
                        }
                    }
                }
            }
        }
        if let Some(v) = meta.get("vacation").filter(|v| v["isEnabled"] == true) {
            own.blocks.push(vec![statement_key(&vacation_reply_statement(v))]);
        }
        if let Some(f) = meta.get("vacationForward").filter(|f| f["enabled"] == true && valid_forward(f)) {
            if let Some(period) = period_tests(f) {
                own.blocks.push([false, true].into_iter().map(|guard|
                    statement_key(&vacation_forward_statement(f, period.clone(), guard))).collect());
            }
        }
        for r in meta["rules"].as_array().into_iter().flatten().filter(|r| r["enabled"] != false) {
            let forms = [(false, false), (false, true), (true, false), (true, true)]
                .into_iter().filter_map(|(mailbox_id, guard)| rule_statement(r, mailbox_id, guard, &mut Vec::new()))
                .map(|s| statement_key(&s)).collect();
            own.blocks.push(forms);
        }
        own
    }

    fn take(&mut self, statement: &str) -> bool {
        let key = statement_key(statement);
        if let Some((_, name, idle)) = self.includes.iter().find(|(form, _, _)| *form == key) {
            self.found_include = Some((*name, *idle));
            self.includes.clear();
            return true;
        }
        if let Some(at) = self.blocks.iter().position(|forms| forms.contains(&key)) {
            self.blocks.remove(at);
            return true;
        }
        false
    }
}

fn keep_plugin_end<'a>(raw: &'a str, kept: &mut [String]) -> &'a str {
    let Some(last) = kept.last_mut() else { return raw };
    let Some((at, line)) = comment_lines(raw).into_iter().next() else { return raw };
    if !raw[..at].trim().is_empty() || !line.trim().starts_with("# END ") { return raw; }
    last.push('\n');
    last.push_str(line.trim());
    &raw[at + line.len()..]
}

/// The lines that hold nothing but a `#` comment at the top level of `content`, with their start:
/// outside strings, `text:` blocks, bracketed comments and every block or list (Bulwark
/// topLevelCommentLines, 1.24). Only these can be markers: the same text inside a string is a
/// rule's value or an auto-reply.
fn comment_lines(content: &str) -> Vec<(usize, &str)> {
    let s = content.as_bytes();
    let mut found = vec![];
    let (mut i, mut depth) = (0usize, 0usize);
    while i < s.len() {
        match s[i] {
            b'"' => { i = skip_string(s, i); continue; }
            b'/' if s.get(i + 1) == Some(&b'*') => { i = skip_block_comment(s, i); continue; }
            b'#' => {
                let start = content[..i].rfind('\n').map_or(0, |n| n + 1);
                let end = skip_hash(s, i);
                if depth == 0 && content[start..i].trim().is_empty() { found.push((start, &content[start..end])); }
                i = end;
                continue;
            }
            b't' | b'T' => if let Some(end) = skip_text(s, i) { i = end; continue; },
            b'{' | b'(' | b'[' => depth += 1,
            b'}' | b')' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    found
}

/// Whether a block carries the comment that marks the auto-reply as the app's own.
fn has_vacation_comment(raw: &str) -> bool {
    comment_lines(raw).iter().any(|(_, l)| l.trim_start().strip_prefix('#').is_some_and(|c| c.trim_start().to_lowercase().starts_with("vacation auto-reply")))
}

/// A top-level statement of a Sieve script, with the comments before it (Bulwark scanTopLevel).
struct Block { kind: &'static str, raw: String, statement: String }

fn skip_string(s: &[u8], mut i: usize) -> usize {
    i += 1;
    while i < s.len() {
        if s[i] == b'\\' { i += 2; continue; }
        if s[i] == b'"' { return i + 1; }
        i += 1;
    }
    s.len()
}
fn skip_hash(s: &[u8], mut i: usize) -> usize { while i < s.len() && s[i] != b'\n' { i += 1; } i }
/// RFC 5228 multi-line string at `i` ("text:" ... a line holding only "."): its end, if one starts here.
fn skip_text(s: &[u8], i: usize) -> Option<usize> {
    if !s.get(i..i + 5).is_some_and(|t| t.eq_ignore_ascii_case(b"text:")) || (i > 0 && (s[i - 1].is_ascii_alphanumeric() || s[i - 1] == b'_')) { return None; }
    let mut j = i + 5;
    // rest of the "text:" line (spaces or a comment), then lines up to a lone "."
    while j < s.len() && s[j] != b'\n' { j += 1; }
    while j < s.len() {
        let line_start = j + 1;
        let mut k = line_start;
        while k < s.len() && s[k] != b'\n' { k += 1; }
        let line = &s[line_start.min(s.len())..k];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line == b"." { return Some(k); }
        j = k;
    }
    Some(s.len())
}
fn skip_block_comment(s: &[u8], i: usize) -> usize {
    (i + 2..s.len().saturating_sub(1)).find(|&j| s[j] == b'*' && s[j + 1] == b'/').map(|j| j + 2).unwrap_or(s.len())
}
fn skip_statement(s: &[u8], mut i: usize) -> usize {
    while i < s.len() {
        match s[i] {
            b'"' => { i = skip_string(s, i); continue; }
            b'#' => { i = skip_hash(s, i); continue; }
            b'/' if s.get(i + 1) == Some(&b'*') => { i = skip_block_comment(s, i); continue; }
            b't' | b'T' if skip_text(s, i).is_some() => { i = skip_text(s, i).unwrap_or(s.len()); continue; }
            b';' => return i + 1,
            _ => i += 1,
        }
    }
    i
}
fn skip_balanced(s: &[u8], mut i: usize, open: u8, close: u8) -> usize {
    let mut depth = 0i32;
    while i < s.len() {
        let c = s[i];
        if c == b'"' { i = skip_string(s, i); continue; }
        if c == b'#' { i = skip_hash(s, i); continue; }
        if c == b'/' && s.get(i + 1) == Some(&b'*') { i = skip_block_comment(s, i); continue; }
        if let Some(j) = matches!(c, b't' | b'T').then(|| skip_text(s, i)).flatten() { i = j; continue; }
        i += 1;
        if c == open { depth += 1; } else if c == close { depth -= 1; if depth == 0 { return i; } }
    }
    i
}
fn skip_if(s: &[u8], mut i: usize) -> usize {
    while i < s.len() && s[i] != b'{' {
        match s[i] {
            b'"' => { i = skip_string(s, i); continue; }
            b'(' => { i = skip_balanced(s, i, b'(', b')'); continue; }
            b'#' => { i = skip_hash(s, i); continue; }
            b'/' if s.get(i + 1) == Some(&b'*') => { i = skip_block_comment(s, i); continue; }
            b't' | b'T' => i = skip_text(s, i).unwrap_or(i + 1),
            _ => i += 1,
        }
    }
    if i >= s.len() { return i; }
    skip_balanced(s, i, b'{', b'}')
}

/// An `if` with its `elsif` / `else` branches: one block.
fn skip_if_chain(s: &[u8], content: &str, i: usize) -> usize {
    let mut end = skip_if(s, i);
    loop {
        let mut j = end;
        // A comment between branches does not end the enclosing statement.
        while j < s.len() {
            match s[j] {
                c if c.is_ascii_whitespace() => j += 1,
                b'#' => j = skip_hash(s, j),
                b'/' if s.get(j + 1) == Some(&b'*') => j = skip_block_comment(s, j),
                _ => break,
            }
        }
        let w = j;
        while j < s.len() && (s[j].is_ascii_alphanumeric() || s[j] == b'_') { j += 1; }
        match &content[w..j] {
            "elsif" => end = skip_if(s, j),
            "else" => {
                let mut k = j;
                while k < s.len() && s[k] != b'{' { k += 1; }
                if k >= s.len() { return end; }
                end = skip_balanced(s, k, b'{', b'}');
            }
            _ => return end,
        }
    }
}

fn scan_top_level(content: &str) -> Vec<Block> {
    let s = content.as_bytes();
    let mut blocks = vec![];
    let (mut i, mut seg) = (0usize, 0usize);
    while i < s.len() {
        while i < s.len() && s[i].is_ascii_whitespace() { i += 1; }
        if i >= s.len() { break; }
        if s[i] == b'#' { i = skip_hash(s, i); continue; }
        if s[i] == b'/' && s.get(i + 1) == Some(&b'*') { i = skip_block_comment(s, i); continue; }
        if !(s[i].is_ascii_alphabetic() || s[i] == b'_') { i += 1; continue; }
        let start = i;
        while i < s.len() && (s[i].is_ascii_alphanumeric() || s[i] == b'_') { i += 1; }
        let kind = match &content[start..i] { "require" => "require", "if" => "if", "vacation" => "vacation", _ => "other" };
        i = if kind == "if" { skip_if_chain(s, content, i) } else { skip_statement(s, i) };
        let end = i.min(s.len());
        blocks.push(Block { kind, raw: content[seg..end].to_string(), statement: content[start..end].to_string() });
        seg = end;
    }
    blocks
}

fn require_tokens(stmt: &str) -> Vec<String> {
    let body = stmt.trim_start().strip_prefix("require").unwrap_or("").trim().trim_end_matches(';').trim();
    let mut out = vec![];
    let mut rest = body;
    while let Some(a) = rest.find('"') {
        let Some(b) = rest[a + 1..].find('"') else { break };
        out.push(rest[a + 1..a + 1 + b].to_string());
        rest = &rest[a + 2 + b..];
    }
    out
}

/// `word` as a whole word (JS \bword\b).
fn has_word(s: &str, word: &str) -> bool {
    let w = |c: char| c.is_ascii_alphanumeric() || c == '_';
    s.match_indices(word).any(|(i, _)| !s[..i].chars().next_back().is_some_and(w) && !s[i + word.len()..].chars().next().is_some_and(w))
}

fn unescape_sieve(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() { if c == '\\' { if let Some(n) = it.next() { out.push(n); } } else { out.push(c); } }
    out
}

/// Quoted strings of a script: (start of the opening quote, raw inner text).
fn quoted(s: &str) -> Vec<(usize, String)> {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'"' {
            let end = skip_string(b, i);
            let close = if end <= b.len() && end > i + 1 && b[end - 1] == b'"' { end - 1 } else { end };
            out.push((i, s[i + 1..close.max(i + 1)].to_string()));
            i = end;
        } else { i += 1; }
    }
    out
}

/// Bulwark detectVacationOnlyScript: a script without metadata that is only a vacation action
/// (as Stalwart's own auto-reply writes it) reads as the auto-reply {isEnabled, subject, textBody}.
pub fn vacation_only(content: &str) -> Option<Value> {
    if !has_word(content, "vacation") { return None; }
    // drop require lines, then # and /* */ comments (as Bulwark's regexes do)
    let no_req: String = content.lines().filter(|l| {
        let t = l.trim();
        !(t.starts_with("require") && t[7..].trim_start().starts_with('[') && t.ends_with(';'))
    }).collect::<Vec<_>>().join("\n");
    let no_hash: String = no_req.lines().map(|l| l.split_once('#').map(|(a, _)| a).unwrap_or(l)).collect::<Vec<_>>().join("\n");
    let mut stripped = String::new();
    let mut rest = no_hash.as_str();
    while let Some(a) = rest.find("/*") {
        stripped.push_str(&rest[..a]);
        rest = match rest[a + 2..].find("*/") { Some(b) => &rest[a + 2 + b + 2..], None => { stripped.push_str(&rest[a..]); "" } };
    }
    stripped.push_str(rest);
    let stripped = stripped.trim().to_string();
    let strings = quoted(&stripped);
    let mut structural = String::new();
    let mut last = 0;
    for (start, inner) in &strings {
        structural.push_str(&stripped[last..*start]);
        structural.push_str("\"\"");
        last = (start + inner.len() + 2).min(stripped.len());
    }
    structural.push_str(&stripped[last.min(stripped.len())..]);
    if ["if", "elsif", "else"].iter().any(|w| has_word(&structural, w)) || !has_word(&structural, "vacation") { return None; }
    let subject = stripped.find(":subject").and_then(|i| {
        let after = stripped[i + 8..].trim_start();
        after.starts_with('"').then(|| quoted(after).first().map(|q| unescape_sieve(&q.1))).flatten()
    }).unwrap_or_default();
    // a MIME body: the text after the Content-Transfer-Encoding header's blank line
    let mime = stripped.find("Content-Transfer-Encoding:").and_then(|i| {
        let after = &stripped[i..];
        let nl = after.find('\n')?;
        let body = after[nl + 1..].strip_prefix("\r\n").or_else(|| after[nl + 1..].strip_prefix('\n'))?;
        let q = body.find('"')?;
        body[q..].contains(';').then(|| body[..q].trim().to_string())
    });
    let text = mime.unwrap_or_else(|| strings.last().map(|q| unescape_sieve(&q.1)).unwrap_or_default());
    Some(json!({"isEnabled": true, "subject": subject, "textBody": text}))
}

/// The comparators the generator writes as what they say for a condition field (Bulwark
/// generator.ts generateCondition).
pub fn field_comparators(field: &str) -> &'static [&'static str] {
    const TEXT: [&str; 8] = ["contains", "not_contains", "is", "not_is", "starts_with", "ends_with", "matches", "regex"];
    const ADDRESS: [&str; 10] = ["contains", "not_contains", "is", "not_is", "starts_with", "ends_with", "matches", "regex", "address_is", "domain_is"];
    match field {
        "from" | "to" | "cc" => &ADDRESS,
        "subject" | "header" | "body" => &TEXT,
        "delivered_to" => &["contains", "address_is", "domain_is"],
        "size" => &["greater_than", "less_than"],
        "attachment" => &["has_any", "has_type"],
        _ => &[],
    }
}

const ACTION_TYPES: [&str; 10] = ["move", "copy", "forward", "mark_read", "star", "add_label", "discard", "reject", "keep", "stop"];

fn keys_within(v: &Value, allowed: &[&str]) -> bool {
    v.as_object().is_some_and(|o| o.keys().all(|k| allowed.contains(&k.as_str())))
}

/// A condition written back as it reads (F32): a known field with one of its comparators, and no
/// key this editor would drop.
fn condition_ok(c: &Value) -> bool {
    if !keys_within(c, &["field", "comparator", "value", "headerName"]) { return false; }
    let Some(field) = c["field"].as_str() else { return false };
    field == "all" || field_comparators(field).contains(&c["comparator"].as_str().unwrap_or("contains"))
}

fn action_ok(a: &Value) -> bool {
    keys_within(a, &["type", "value", "mailboxId", "keepCopy"]) && a["type"].as_str().is_some_and(|t| ACTION_TYPES.contains(&t))
}

pub(crate) fn has_duplicate_rule_ids(rules: &[Value]) -> bool {
    let mut seen = std::collections::HashSet::new();
    rules.iter().filter_map(|r| r["id"].as_str()).any(|id| !seen.insert(id))
}

/// What Bulwark's parser accepts as its own metadata, limited to what this editor writes back as
/// it reads: an unknown rule field, comparator or action, or an unknown key of the auto-reply,
/// its forwarding or its audience, locks the script (F32).
fn metadata_ok(m: &Value) -> bool {
    let Some(o) = m.as_object() else { return false };
    if !(m["version"] == 1 || m["version"] == 2) { return false; }
    if o.keys().any(|k| !KNOWN_KEYS.contains(&k.as_str())) { return false; }
    if m.get(EXTERNAL_RULES_CHECKED).is_some_and(|v| v != true) { return false; }
    let Some(rules) = m["rules"].as_array() else { return false };
    if has_duplicate_rule_ids(rules) { return false; }
    let bound_ok = |x: &Value, k: &str| x.get(k).is_none_or(|v| v.as_str().and_then(period_boundary).is_some());
    if !rules.iter().all(|r| bound_ok(r, "activeFrom") && bound_ok(r, "activeUntil")) { return false; }
    let rule_ok = |r: &Value| r.is_object()
        && r.get("matchType").is_none_or(|t| t == "all" || t == "any")
        && r.get("conditions").is_none_or(|c| c.as_array().is_some_and(|c| c.iter().all(condition_ok)))
        && r.get("actions").is_none_or(|a| a.as_array().is_some_and(|a| a.iter().all(action_ok)));
    if !rules.iter().all(rule_ok) { return false; }
    if m.get("vacationForward").is_some_and(|f| !valid_forward(f) || !keys_within(f, &["enabled", "to", "keepCopy", "activeFrom", "activeUntil"])) { return false; }
    if m.get("vacationAudience").is_some_and(|a| !valid_audience(a) || !keys_within(a, &["only", "domains", "activeFrom", "activeUntil"])) { return false; }
    m.get("vacation").is_none_or(|v| keys_within(v, &["isEnabled", "subject", "textBody"]))
}

fn strip_requires(s: &str) -> String {
    let mut out = String::new();
    let mut offset = 0;
    for block in scan_top_level(s) {
        let end = offset + block.raw.len();
        let keep = if block.kind == "require" { end - block.statement.len() } else { end };
        out.push_str(&s[offset..keep]);
        offset = end;
    }
    out.push_str(&s[offset..]);
    out.trim().to_string()
}

fn esc(v: &str) -> String {
    v.replace('\\', "\\\\").replace('"', "\\\"")
}

/// A value that names one line (a header or address to compare, a folder, a tag) as a quoted
/// string's content: line breaks become one space (Bulwark singleLine, 1.24). A header holds none
/// after unfolding, so such a value never matched as it was.
fn esc_line(v: &str) -> String {
    let mut out = String::new();
    let mut broken = false;
    for c in v.chars() {
        let line_break = matches!(c, '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}');
        if !line_break { out.push(c); } else if !broken { out.push(' '); }
        broken = line_break;
    }
    esc(&out)
}

fn values(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().filter_map(|x| x.as_str()).filter(|x| !x.is_empty()).map(String::from).collect(),
        Value::String(s) if !s.is_empty() => vec![s.clone()],
        _ => vec![],
    }
}

fn arg(vals: &[String], f: impl Fn(&str) -> String) -> String {
    if vals.len() == 1 { format!("\"{}\"", esc_line(&f(&vals[0]))) }
    else { format!("[{}]", vals.iter().map(|v| format!("\"{}\"", esc_line(&f(v)))).collect::<Vec<_>>().join(", ")) }
}

fn header_name(c: &Value) -> String {
    match c["field"].as_str().unwrap_or("from") {
        "from" => "From".into(), "to" => "To".into(), "cc" => "Cc".into(), "subject" => "Subject".into(),
        _ => c["headerName"].as_str().map(str::trim).filter(|x| !x.is_empty()).unwrap_or("X-Unknown").into(),
    }
}

fn condition(c: &Value, req: &mut Vec<&'static str>) -> String {
    // A prefix or suffix is literal text, not a user-supplied :matches pattern.
    let literal = |s: &str| s.replace('\\', "\\\\").replace('*', "\\*").replace('?', "\\?");
    let field = c["field"].as_str().unwrap_or("from");
    let cmp = c["comparator"].as_str().unwrap_or("contains");
    if field == "all" { return "true".into(); }
    if field == "size" {
        let raw = match &c["value"] { Value::Array(a) => a.first().cloned().unwrap_or(Value::Null), v => v.clone() };
        let raw = match raw { Value::String(s) => s, Value::Number(n) => n.to_string(), _ => String::new() };
        let raw = raw.trim();
        let digits = raw.trim_end_matches(['K', 'M', 'G', 'k', 'm', 'g']);
        let ok = !digits.is_empty() && digits.chars().all(|ch| ch.is_ascii_digit()) && raw.len() - digits.len() <= 1;
        return format!("size {} {}", if cmp == "greater_than" { ":over" } else { ":under" }, if ok { raw } else { "0" });
    }
    if cmp == "regex" { req.push("regex"); }
    let vals = values(&c["value"]);
    if field == "body" {
        req.push("body");
        return match cmp {
            "not_contains" => format!("not body :contains {}", arg(&vals, |s| s.into())),
            "is" => format!("body :is {}", arg(&vals, |s| s.into())),
            "not_is" => format!("not body :is {}", arg(&vals, |s| s.into())),
            "starts_with" => format!("body :matches {}", arg(&vals, |s| format!("{}*", literal(s)))),
            "ends_with" => format!("body :matches {}", arg(&vals, |s| format!("*{}", literal(s)))),
            "matches" => format!("body :matches {}", arg(&vals, |s| s.into())),
            "regex" => format!("body :regex {}", arg(&vals, |s| s.into())),
            _ => format!("body :contains {}", arg(&vals, |s| s.into())),
        };
    }
    if field == "delivered_to" {
        // RFC 5228 5.4: the envelope recipient, which To or Cc need not name (Bcc, lists, aliases)
        req.push("envelope");
        return match cmp {
            "address_is" => format!(r#"envelope :is "to" {}"#, arg(&vals, |s| s.into())),
            "domain_is" => format!(r#"envelope :domain :is "to" {}"#, arg(&vals, |s| s.into())),
            _ => format!(r#"envelope :contains "to" {}"#, arg(&vals, |s| s.into())),
        };
    }
    if field == "attachment" {
        req.push("mime");
        if cmp == "has_any" { return r#"header :mime :anychild :contains "Content-Disposition" "attachment""#.into(); }
        let exts: Vec<String> = vals.iter().map(|v| v.trim_start_matches(['.', '*']).trim().to_string()).filter(|v| !v.is_empty()).collect();
        return format!(r#"header :mime :anychild :matches ["Content-Disposition", "Content-Type"] {}"#, arg(&exts, |e| format!("*.{e}*")));
    }
    let h = esc(&header_name(c));
    if matches!(cmp, "address_is" | "domain_is") && matches!(field, "from" | "to" | "cc") {
        return format!("address {}:is \"{h}\" {}", if cmp == "domain_is" { ":domain " } else { "" }, arg(&vals, |s| s.into()));
    }
    match cmp {
        "not_contains" => format!("not header :contains \"{h}\" {}", arg(&vals, |s| s.into())),
        "is" => format!("header :is \"{h}\" {}", arg(&vals, |s| s.into())),
        "not_is" => format!("not header :is \"{h}\" {}", arg(&vals, |s| s.into())),
        "starts_with" => format!("header :matches \"{h}\" {}", arg(&vals, |s| format!("{}*", literal(s)))),
        "ends_with" => format!("header :matches \"{h}\" {}", arg(&vals, |s| format!("*{}", literal(s)))),
        "matches" => format!("header :matches \"{h}\" {}", arg(&vals, |s| s.into())),
        "regex" => format!("header :regex \"{h}\" {}", arg(&vals, |s| s.into())),
        _ => format!("header :contains \"{h}\" {}", arg(&vals, |s| s.into())),
    }
}

/// Set flags before filing or forwarding so those actions take the updated flags with them.
/// The remaining actions retain their script order, including explicit stops.
pub(crate) fn ordered_actions(acts: &[Value]) -> impl Iterator<Item = &Value> {
    let is_flag = |a: &Value| matches!(a["type"].as_str(), Some("mark_read" | "star" | "add_label"));
    acts.iter().filter(move |a| is_flag(a)).chain(acts.iter().filter(move |a| !is_flag(a)))
}

fn actions(acts: &[Value], use_mbid: bool, req: &mut Vec<&'static str>) -> Vec<String> {
    let target = |a: &Value, req: &mut Vec<&'static str>| {
        let path = format!("\"{}\"", esc_line(a["value"].as_str().unwrap_or("")));
        match a["mailboxId"].as_str().filter(|m| use_mbid && !m.is_empty()) {
            Some(id) => { req.push("mailbox"); req.push("mailboxid"); format!(":mailboxid \"{}\" {path}", esc_line(id)) }
            None => path,
        }
    };
    ordered_actions(acts).filter_map(|a| {
        let text = a["value"].as_str().unwrap_or("");
        let v = esc_line(text);
        Some(match a["type"].as_str()? {
            "move" => { req.push("fileinto"); format!("fileinto {};", target(a, req)) }
            "copy" => { req.push("fileinto"); req.push("copy"); format!("fileinto :copy {};", target(a, req)) }
            "forward" => { if a["keepCopy"] == true { req.push("copy"); } format!("redirect {}\"{v}\";", if a["keepCopy"] == true { ":copy " } else { "" }) }
            "mark_read" => { req.push("imap4flags"); r#"addflag "\\Seen";"#.to_string() }
            "star" => { req.push("imap4flags"); r#"addflag "\\Flagged";"#.to_string() }
            "add_label" => { req.push("imap4flags"); format!("addflag \"$label:{v}\";") }
            "discard" => "discard;".to_string(),
            "reject" => { req.push("reject"); format!("reject \"{}\";", esc(text)) }
            "keep" => { req.push("fileinto"); "fileinto \"INBOX\";".to_string() }
            "stop" => "stop;".to_string(),
            _ => return None,
        })
    }).collect()
}

const SPAM_GUARD: &str = r#"not spamtest :percent :value "ge" :comparator "i;ascii-numeric" "50""#;
const SPAM_GUARD_REQUIRES: [&str; 3] = ["spamtestplus", "relational", "comparator-i;ascii-numeric"];
/// Whether the server lists the Sieve extension `name` (JMAP `sieveExtensions`, lowercase).
pub fn server_has(ext: &[String], name: &str) -> bool { ext.iter().any(|x| x == name) }

/// Whether the rule editor offers action type `kind` on this server. `reject` is offered only
/// when the server lists the reject extension (G-020; Bulwark's filter-rule-modal.tsx offers it
/// unconditionally). Existing rules keep their actions either way: see `unsupported_actions`.
pub fn action_offered(kind: &str, ext: &[String]) -> bool { kind != "reject" || server_has(ext, "reject") }

/// Action types a rule uses that this server does not list (the rule still shows and saves as is).
pub fn unsupported_actions(rule: &Value, ext: &[String]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for a in rule["actions"].as_array().into_iter().flatten() {
        let kind = a["type"].as_str().unwrap_or("");
        if !action_offered(kind, ext) && !out.iter().any(|k| k == kind) { out.push(kind.to_string()); }
    }
    out
}

/// Sieve extensions a period needs (Bulwark period.ts PERIOD_REQUIRES).
pub const PERIOD_REQUIRES: [&str; 2] = ["date", "relational"];

/// A period boundary as Bulwark accepts it (period.ts isPeriodBoundary: ISO 8601 with its zone).
pub fn period_instant(v: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let b = v.as_bytes();
    let dig = |r: std::ops::Range<usize>| r.into_iter().all(|i| b.get(i).is_some_and(u8::is_ascii_digit));
    if !(dig(0..4) && b.get(4) == Some(&b'-') && dig(5..7) && b.get(7) == Some(&b'-') && dig(8..10) && b.get(10) == Some(&b'T')
        && dig(11..13) && b.get(13) == Some(&b':') && dig(14..16)) { return None; }
    let mut i = 16;
    let has_secs = b.get(16) == Some(&b':');
    if has_secs {
        if !dig(17..19) { return None; }
        i = 19;
        if b.get(i) == Some(&b'.') {
            let n = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
            if !(1..=3).contains(&n) { return None; }
            i += 1 + n;
        }
    }
    let zone = &v[i..];
    let z = zone.as_bytes();
    let zone_ok = zone == "Z" || (z.len() == 6 && (z[0] == b'+' || z[0] == b'-') && z[1..3].iter().all(u8::is_ascii_digit)
        && z[3] == b':' && z[4..6].iter().all(u8::is_ascii_digit));
    if !zone_ok { return None; }
    let full = if has_secs { v.to_string() } else { format!("{}:00{zone}", &v[..16]) };
    Some(chrono::DateTime::parse_from_rfc3339(&full).ok()?.with_timezone(&chrono::Utc))
}

/// The RFC 5260 "date" and "time" parts in UTC.
pub fn period_boundary(v: &str) -> Option<(String, String)> {
    let t = period_instant(v)?;
    let iso = t.format("%Y-%m-%dT%H:%M:%S").to_string();
    // The four-digit year of Sieve's "date" part.
    if iso.len() != 19 || !iso.as_bytes()[..4].iter().all(u8::is_ascii_digit) { return None; }
    Some((iso[..10].to_string(), iso[11..19].to_string()))
}

const NOW: &str = r#"currentdate :zone "+0000""#;

/// The tests confining a rule (or the vacation forward) to its period: none without one, None
/// when a boundary is unusable (Bulwark periodTests).
pub fn period_tests(x: &Value) -> Option<Vec<String>> {
    let mut t = vec![];
    if let Some(f) = x.get("activeFrom") {
        let (d, tm) = period_boundary(f.as_str()?)?;
        t.push(format!(r#"anyof({NOW} :value "gt" "date" "{d}", allof({NOW} :is "date" "{d}", {NOW} :value "ge" "time" "{tm}"))"#));
    }
    if let Some(u) = x.get("activeUntil") {
        let (d, tm) = period_boundary(u.as_str()?)?;
        t.push(format!(r#"anyof({NOW} :value "lt" "date" "{d}", allof({NOW} :is "date" "{d}", {NOW} :value "le" "time" "{tm}"))"#));
    }
    Some(t)
}

fn has_period(x: &Value) -> bool { x.get("activeFrom").is_some() || x.get("activeUntil").is_some() }

/// Bulwark lib/validation.ts isValidEmail.
fn valid_email(e: &str) -> bool {
    if e.is_empty() || e.len() > 254 || e.contains(['\r', '\n', '\0', '<', '>']) { return false; }
    let Some((l, d)) = e.split_once('@') else { return false };
    let label = |s: &str| !s.is_empty() && s.len() <= 63 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !s.starts_with('-') && !s.ends_with('-');
    !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || ".!#$%&'*+/=?^_`{|}~-".contains(c)) && d.split('.').all(label)
}

pub fn valid_domain(d: &str) -> bool {
    let labels: Vec<&str> = d.split('.').collect();
    labels.len() >= 2 && labels.iter().all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !l.starts_with('-') && !l.ends_with('-'))
}

/// Bulwark isValidVacationForward.
pub fn valid_forward(f: &Value) -> bool {
    let b = |k: &str| f.get(k).is_none_or(|v| v.as_str().and_then(period_boundary).is_some());
    f.is_object() && f["enabled"].is_boolean() && f["keepCopy"].is_boolean() && f["to"].as_str().is_some_and(valid_email) && b("activeFrom") && b("activeUntil")
}

/// Bulwark isValidVacationAudience.
pub fn valid_audience(a: &Value) -> bool {
    let b = |k: &str| a.get(k).is_none_or(|v| v.as_str().and_then(period_boundary).is_some());
    matches!(a["only"].as_str(), Some("internal" | "external")) && b("activeFrom") && b("activeUntil")
        && a["domains"].as_array().is_some_and(|d| !d.is_empty() && d.iter().all(|x| x.as_str().is_some_and(valid_domain)))
}

fn pick(v: &Value, keys: &[&str]) -> Value {
    Value::Object(keys.iter().filter_map(|k| v.get(*k).map(|x| (k.to_string(), x.clone()))).collect())
}

/// Build the whole script from rules only.
pub fn generate(rules: &[Value], external: &str) -> String {
    generate_meta(&json!({"version": 1, "rules": rules}), external, &[])
}

/// `meta` with its rules replaced and everything else (vacation, forward, audience) kept.
pub fn with_rules(meta: &Value, rules: &[Value]) -> Value {
    let mut m = if meta.is_object() { meta.clone() } else { json!({"version": 1}) };
    m["rules"] = json!(rules);
    m
}

/// A rule's executable statement, separate from the comment the generator displays above it.
fn rule_statement(r: &Value, use_mbid: bool, guard_ok: bool, req: &mut Vec<&'static str>) -> Option<String> {
    let conds_v = r["conditions"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let acts_v = r["actions"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let all = r["matchType"] != "any";
    let guarded = guard_ok && r["includeSpam"] != true && acts_v.iter().any(|x| matches!(x["type"].as_str(), Some("move" | "copy")));
    if guarded { req.extend(SPAM_GUARD_REQUIRES); }
    let period = period_tests(r);
    if period.as_ref().is_some_and(|p| !p.is_empty()) { req.extend(PERIOD_REQUIRES); }
    let conds: Vec<String> = conds_v.iter().map(|c| condition(c, req)).collect();
    let mut acts = actions(acts_v, use_mbid, req);
    if conds.is_empty() || acts_v.is_empty() { return None; }
    let bad_header = conds_v.iter().filter(|c| c["field"] == "header").map(header_name)
        .any(|h| h.is_empty() || !h.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'));
    if bad_header { return None; }
    let period = period?;
    let mut test = if conds.len() == 1 { conds[0].clone() } else { format!("{}({})", if all { "allof" } else { "anyof" }, conds.join(", ")) };
    if guarded {
        test = if conds.len() > 1 && all { format!("allof({}, {SPAM_GUARD})", conds.join(", ")) } else { format!("allof({test}, {SPAM_GUARD})") };
    }
    if !period.is_empty() { test = format!("allof({}, {test})", period.join(", ")); }
    if r["stopProcessing"] == true && !acts.iter().any(|a| a == "stop;") { acts.push("stop;".into()); }
    let mut lines = vec![format!("if {test} {{")];
    lines.extend(acts.iter().map(|a| format!("    {a}")));
    lines.push("}".into());
    Some(lines.join("\n"))
}

fn vacation_include_statement(name: &str, once: bool, audience: Option<&Value>, period: &[String]) -> String {
    let once = if once { " :once" } else { "" };
    let inc = format!(r#"include :personal :optional{once} "{}";"#, esc_line(name));
    let Some(a) = audience else { return inc };
    let doms = a["domains"].as_array().map(|d| d.iter().map(|x| format!("\"{}\"", esc(x.as_str().unwrap_or("")))).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let senders = format!("{}envelope :domain :is \"from\" [{doms}]", if a["only"] == "external" { "not " } else { "" });
    let test = match period {
        [] => senders,
        // Outside the period, the audience narrows nothing.
        [during] => format!("anyof({senders}, not {during})"),
        _ => format!("anyof({senders}, not allof({}))", period.join(", ")),
    };
    format!("if {test} {{\n    {inc}\n}}")
}

fn vacation_reply_statement(v: &Value) -> String {
    let subject = v["subject"].as_str().filter(|s| !s.is_empty()).map(|s| format!(":subject \"{}\" ", esc_line(s))).unwrap_or_default();
    format!("vacation {subject}\"{}\";", esc(v["textBody"].as_str().unwrap_or("")))
}

fn vacation_forward_statement(f: &Value, mut tests: Vec<String>, guard: bool) -> String {
    if guard { tests.push(SPAM_GUARD.into()); }
    let condition = match tests.as_slice() {
        [] => "true".to_string(), [one] => one.clone(), _ => format!("allof({})", tests.join(", ")),
    };
    let (copy, stop) = if f["keepCopy"] == true { (":copy ", "") } else { ("", "\n    stop;") };
    format!("if {condition} {{\n    redirect {copy}\"{}\";{stop}\n}}", esc(f["to"].as_str().unwrap_or("")))
}

/// Bulwark generateScript: metadata, require line, vacation include, auto-reply, vacation
/// forwarding, rules (spam guard, active periods), then the external rules verbatim.
/// `server_ext` is the server's sieveExtensions (spam guard, `:mailboxid`).
pub fn generate_meta(meta: &Value, external: &str, server_ext: &[String]) -> String {
    generate_meta_with_vacation(meta, external, server_ext, crate::vacation::VACATION_SCRIPT_NAME, false, false)
}

/// `audience_idle`: the auto-reply is off, so an include that stays (the one of "managed", which
/// also runs the server's own rules and sender lists) is written for every sender while the
/// audience waits in the metadata (Bulwark vacationAudienceIdle).
pub fn generate_meta_with_vacation(meta: &Value, external: &str, server_ext: &[String], vacation_script: &str, once: bool, audience_idle: bool) -> String {
    // the host's region goes first after `require`, ahead of the vacation include and the rules
    let (external, server_region) = extract_server_rules(external);
    let external = external.as_str();
    let has_ext = |e: &str| server_ext.iter().any(|x| x == e);
    let guard_ok = has_ext("spamtestplus") && has_ext("relational");
    let use_mbid = has_ext("mailboxid");
    let rules: Vec<Value> = meta["rules"].as_array().cloned().unwrap_or_default();
    let vacation = meta.get("vacation").filter(|v| v["isEnabled"] == true);
    let include_vac = meta["includeVacation"] == true;
    let forward = meta.get("vacationForward").filter(|f| valid_forward(f)).map(|f| pick(f, &["enabled", "to", "keepCopy", "activeFrom", "activeUntil"]));
    let audience = meta.get("vacationAudience").filter(|a| valid_audience(a)).map(|a| pick(a, &["only", "domains", "activeFrom", "activeUntil"]));

    let uses_regex = |r: &Value| r["conditions"].as_array().is_some_and(|c| c.iter().any(|c| c["comparator"] == "regex" && matches!(c["field"].as_str(), Some("from" | "to" | "cc" | "subject" | "header" | "body"))));
    let delivered_to = |r: &Value| r["conditions"].as_array().is_some_and(|c| c.iter().any(|c| c["field"] == "delivered_to"));
    // a version that was read is never lowered (F32)
    let v2 = meta["version"] == 2 || rules.iter().any(has_period) || rules.iter().any(uses_regex) || rules.iter().any(delivered_to)
        || forward.as_ref().is_some_and(|f| f["enabled"] == true) || audience.is_some();
    let mut m = serde_json::Map::new();
    m.insert("version".into(), json!(if v2 { 2 } else { 1 }));
    // Editing doesn't undo Bulwark's one-time cleanup of 1.26.1 duplicates.
    // Keep its marker so Bulwark won't mistake a genuine external rule for a leftover.
    let external_rules_checked = meta[EXTERNAL_RULES_CHECKED] == true;
    if external_rules_checked { m.insert(EXTERNAL_RULES_CHECKED.into(), json!(true)); }
    m.insert("rules".into(), json!(rules));
    if let Some(v) = vacation { m.insert("vacation".into(), v.clone()); }
    if include_vac { m.insert("includeVacation".into(), json!(true)); }
    if let Some(f) = &forward { m.insert("vacationForward".into(), f.clone()); }
    if let Some(a) = &audience { m.insert("vacationAudience".into(), a.clone()); }
    let meta_txt = Value::Object(m).to_string().replace("*/", "*\\/");

    let mut req: Vec<&'static str> = vec![];
    if vacation.is_some() { req.push("vacation"); }
    let mut rule_lines: Vec<String> = vec![];
    for r in rules.iter().filter(|r| r["enabled"] != false) {
        if let Some(statement) = rule_statement(r, use_mbid, guard_ok, &mut req) {
            rule_lines.push(String::new());
            rule_lines.push(format!("# Rule: {}", collapse_ws(r["name"].as_str().unwrap_or(""))));
            rule_lines.push(statement);
        }
    }
    // the audience narrows the include only while the auto-reply is on, and only within its period
    let narrow = audience.as_ref().filter(|_| include_vac && !audience_idle);
    let narrow_period = narrow.filter(|_| has_ext("date") && has_ext("relational")).and_then(period_tests).unwrap_or_default();
    if include_vac || has_word(&server_region, "include") { req.push("include"); }
    if narrow.is_some() { req.push("envelope"); }
    if !narrow_period.is_empty() { req.extend(PERIOD_REQUIRES); }
    let forward = forward.filter(|f| f["enabled"] == true);
    let forward_period = forward.as_ref().and_then(period_tests);
    if let (Some(f), Some(p)) = (&forward, &forward_period) {
        if f["keepCopy"] == true { req.push("copy"); }
        if !p.is_empty() { req.extend(PERIOD_REQUIRES); }
        if guard_ok { req.extend(SPAM_GUARD_REQUIRES); }
    }
    let ext_req = scan_top_level(external).into_iter().filter(|b| b.kind == "require")
        .flat_map(|b| require_tokens(&b.statement));
    let mut all_req: Vec<String> = req.iter().map(|s| s.to_string()).chain(ext_req).filter(|s| !s.is_empty()).collect();
    all_req.sort();
    all_req.dedup();

    let mut lines: Vec<String> = vec![BEGIN.into(), meta_txt, END.into(), String::new()];
    if !all_req.is_empty() { lines.push(format!("require [{}];", all_req.iter().map(|s| format!("\"{s}\"")).collect::<Vec<_>>().join(", "))); }
    if !server_region.is_empty() {
        lines.push(String::new());
        lines.push(render_server_rules(&server_region));
    }
    if include_vac {
        lines.push(String::new());
        lines.push("# Vacation auto-reply".into());
        // Bulwark recognizes its plain include, but would keep a :once include as external
        // and write a second one on save. Use its form for these scripts.
        lines.push(vacation_include_statement(vacation_script, once && !external_rules_checked, narrow, &narrow_period));
    }
    if let Some(v) = vacation {
        lines.push(String::new());
        lines.push("# Vacation auto-reply".into());
        lines.push(vacation_reply_statement(v));
    }
    if let (Some(f), Some(tests)) = (&forward, forward_period) {
        lines.push(String::new());
        lines.push(VACATION_FORWARD_MARKER.into());
        lines.push(vacation_forward_statement(f, tests, guard_ok));
    }
    lines.extend(rule_lines);
    let ext = strip_requires(external);
    if !ext.is_empty() {
        lines.push(String::new());
        lines.push(EXTERNAL.into());
        lines.push(ext);
    }
    lines.push(String::new());
    lines.join("\n")
}

/// JS `name.replace(/\s+/g, ' ')`.
fn collapse_ws(s: &str) -> String {
    let mut out = String::new();
    let mut ws = false;
    for c in s.chars() {
        if c.is_whitespace() { if !ws { out.push(' '); } ws = true; } else { out.push(c); ws = false; }
    }
    out
}

/// A Bulwark-shaped rule from the simple form.
pub fn rule(name: &str, field: &str, cmp: &str, value: &str, action: &str, action_value: &str, stop: bool) -> Value {
    let mut b = [0u8; 6];
    let _ = getrandom::fill(&mut b);
    let id: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let (cmp, value) = if field == "attachment" { ("has_any", String::new()) } else if field == "all" { ("any", String::new()) } else { (cmp, value.to_string()) };
    let act = if action_value.trim().is_empty() { json!({"type": action}) } else { json!({"type": action, "value": action_value.trim()}) };
    json!({"id": format!("bw-{id}"), "name": if name.trim().is_empty() { "Filter" } else { name.trim() }, "enabled": true, "matchType": "all",
        "conditions": [{"field": field, "comparator": cmp, "value": value}], "actions": [act], "stopProcessing": stop})
}

/// A form date (YYYY-MM-DD, optionally with " HH:MM" or "THH:MM") as Bulwark's period fields
/// store it: the wall-clock moment in the local zone as ISO UTC (`toISOString`). A bare date
/// means 00:00 for the start and 23:59 for the end. Empty gives None; bad input Err.
pub fn day_boundary(day: &str, end: bool) -> Result<Option<String>, String> {
    use chrono::TimeZone;
    let day = day.trim();
    if day.is_empty() { return Ok(None); }
    let bad = || format!("\"{day}\" is not a date (YYYY-MM-DD).");
    let t = match chrono::NaiveDateTime::parse_from_str(&day.replacen(' ', "T", 1), "%Y-%m-%dT%H:%M") {
        Ok(t) => t,
        Err(_) => {
            let d = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").map_err(|_| bad())?;
            if end { d.and_hms_opt(23, 59, 0) } else { d.and_hms_opt(0, 0, 0) }.ok_or_else(bad)?
        }
    };
    let local = chrono::Local.from_local_datetime(&t).earliest().ok_or("bad date")?;
    Ok(Some(local.with_timezone(&chrono::Utc).format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()))
}

#[cfg(test)]
mod tests {
    use super::{action_offered, server_has, unsupported_actions};
    use serde_json::json;

    #[test]
    fn plugin_and_leading_require_survive_filter_edits() {
        let plugin = "# BEGIN filing (managed by plugin)\nif true { fileinto \"Filed\"; }\n# END filing";
        let mut script = format!("require \"fileinto\";\n{}\n{plugin}", super::generate(&[], ""));
        for _ in 0..2 {
            let p = super::parse(&script);
            script = super::generate_meta(&p.metadata, &p.external, &[]);
            assert!(script.contains("require [\"fileinto\"];"));
            assert!(script.contains(plugin));
        }
    }

    #[test]
    fn braces_in_multiline_tests_leave_the_rule_intact() {
        let rule = "if header :contains \"subject\" text:\n{ }\n.\n{ keep; } else { discard; }";
        let p = super::parse(rule);
        let saved = super::generate_meta(&p.metadata, &p.external, &[]);
        assert!(saved.contains(rule));
        assert!(super::parse(&saved).external == rule);
    }

    #[test]
    fn vacation_text_is_never_an_include() {
        let script = "/* @metadata:begin\n{\"version\":1,\"rules\":[],\"includeVacation\":true}\n@metadata:end */\n# Vacation auto-reply\nvacation text:\ninclude \"bogus\";\n.\n;";
        let p = super::parse(script);
        assert!(p.include_name.is_none());
        let saved = super::generate_meta(&p.metadata, &p.external, &[]);
        assert!(!saved.contains("bogus"));
    }

    const FROM_T: &str = r#"anyof(currentdate :zone "+0000" :value "gt" "date" "2026-10-05", allof(currentdate :zone "+0000" :is "date" "2026-10-05", currentdate :zone "+0000" :value "ge" "time" "06:00:00"))"#;
    const UNTIL_T: &str = r#"anyof(currentdate :zone "+0000" :value "lt" "date" "2026-10-16", allof(currentdate :zone "+0000" :is "date" "2026-10-16", currentdate :zone "+0000" :value "le" "time" "16:00:00"))"#;

    #[test]
    fn reject_needs_the_reject_extension_and_existing_rules_keep_it() {
        let listed = vec!["fileinto".to_string(), "reject".to_string()];
        let none = vec!["fileinto".to_string(), "ereject".to_string()];
        assert!(server_has(&listed, "reject") && !server_has(&none, "reject"));
        assert!(action_offered("move", &none) && action_offered("reject", &listed));
        // ereject alone does not make reject offered: the generator only writes reject
        assert!(!action_offered("reject", &none));
        let rule = json!({"name": "R", "conditions": [], "actions": [{"type": "move", "value": "A"}, {"type": "reject", "value": "No"}, {"type": "reject", "value": "No again"}]});
        assert_eq!(unsupported_actions(&rule, &none), vec!["reject".to_string()]);
        assert!(unsupported_actions(&rule, &listed).is_empty());
        assert!(unsupported_actions(&json!({"name": "M"}), &none).is_empty());
    }

    /// What Sieve runs: the script without bracketed comments, strings and `#` comments.
    fn commands(script: &str) -> String {
        let s = script.as_bytes();
        let (mut out, mut i) = (String::new(), 0);
        while i < s.len() {
            match s[i] {
                b'"' => i = super::skip_string(s, i),
                b'#' => i = super::skip_hash(s, i),
                b'/' if s.get(i + 1) == Some(&b'*') => i = super::skip_block_comment(s, i),
                c => { out.push(c as char); i += 1; }
            }
        }
        out
    }

    const MARKED: &str = "receipt\n# --- Server rules (managed outside Bulwark) ---\ndiscard;\n# --- End of server rules ---\nend";

    #[test]
    fn marker_lines_in_a_rules_value_stay_data() {
        for (cond, act) in [
            (json!({"field": "subject", "comparator": "contains", "value": MARKED}), json!({"type": "mark_read"})),
            (json!({"field": "body", "comparator": "is", "value": ["a", MARKED]}), json!({"type": "mark_read"})),
            (json!({"field": "subject", "comparator": "contains", "value": "x"}), json!({"type": "move", "value": MARKED, "mailboxId": MARKED})),
            (json!({"field": "subject", "comparator": "contains", "value": "x"}), json!({"type": "add_label", "value": MARKED})),
            (json!({"field": "subject", "comparator": "contains", "value": "x"}), json!({"type": "reject", "value": MARKED})),
        ] {
            let rule = json!({"id": "r1", "name": "Receipts", "enabled": true, "matchType": "all", "stopProcessing": false, "conditions": [cond], "actions": [act]});
            let mut script = super::generate_meta(&json!({"version": 1, "rules": [rule.clone()]}), "", &["mailboxid".into()]);
            for _ in 0..3 {
                assert!(!commands(&script).contains("discard"), "{script}");
                let p = super::parse(&script);
                assert!(!p.locked && !p.external.contains("discard"), "{}", p.external);
                assert_eq!(p.metadata["rules"][0], rule, "the rule itself is kept");
                script = super::generate_meta(&p.metadata, &p.external, &["mailboxid".into()]);
            }
        }
        let script = super::generate(&[json!({"id": "r1", "name": "R", "conditions": [{"field": "subject", "comparator": "contains", "value": "a\r\n\r\nb\u{2028}c"}], "actions": [{"type": "star"}]})], "");
        assert!(script.contains(r#"header :contains "Subject" "a b c" {"#), "{script}");
        // a folder, its id and a tag are one line as well
        let script = super::generate_meta(&json!({"version": 1, "rules": [{"id": "r1", "name": "R", "conditions": [{"field": "all"}], "actions": [
            {"type": "move", "value": "In\nbox", "mailboxId": "m\r\n1"}, {"type": "add_label", "value": "to\ndo"}]}]}), "", &["mailboxid".into()]);
        let rules = &script[script.find("*/").unwrap()..];
        for one in ["In box", "m 1", "to do"] { assert!(rules.contains(one), "{one}: {script}"); }
    }

    /// A script an earlier version (or Bulwark 1.22 and 1.23) saved has the value's line breaks in
    /// the string itself.
    #[test]
    fn marker_lines_in_a_script_saved_earlier_stay_data() {
        let rule = json!({"id": "r1", "name": "Receipts", "enabled": true, "matchType": "all", "stopProcessing": false,
            "conditions": [{"field": "subject", "comparator": "contains", "value": MARKED}], "actions": [{"type": "mark_read"}]});
        let saved = super::generate(&[rule], "").replace(&super::esc_line(MARKED), MARKED);
        assert!(saved.contains("\"receipt\n# --- Server rules"), "{saved}");
        let p = super::parse(&saved);
        assert!(!p.external.contains("discard"), "{}", p.external);
        assert!(!commands(&super::generate_meta(&p.metadata, &p.external, &[])).contains("discard"));

        // in text a hand-written block holds, a marker neither sets a region apart nor drops the block
        for text in [format!("vacation \"{MARKED}\";"), format!("vacation text:\n{MARKED}\n.\n;"),
            "vacation \"# Rule: Receipts\n# Vacation auto-reply\n# --- External rules (managed outside Bulwark) ---\";".to_owned()] {
            let script = format!("{}\n{}\n{text}\n", super::generate(&[json!({"id": "r1", "name": "Receipts", "conditions": [{"field": "all"}], "actions": [{"type": "star"}]})], ""), super::EXTERNAL);
            let external = super::parse(&script).external;
            assert!(external.ends_with(&text) && !external[..external.len() - text.len()].contains('#'), "{external}");
        }
        // a real region is still read
        let (rest, region) = super::extract_server_rules("require \"include\";\r\n  # --- Server rules (managed outside Bulwark) ---\r\ninclude \"x\";\r\n# --- End of server rules ---\r\nkeep;");
        assert_eq!((rest.as_str(), region.as_str()), ("require \"include\";\r\nkeep;", "include \"x\";"));
    }

    #[test]
    fn external_keeps_elsif_else_and_text_strings() {
        let ext = "if header :contains \"subject\" \"a\" { fileinto \"A\"; } elsif header :contains \"subject\" \"b\" { fileinto \"B\"; } else { keep; }\nreject text:\nNo; thanks.\n# not a comment\n.\n;\nkeep;";
        let script = format!("/* @metadata:begin\n{{\"version\":1,\"rules\":[]}}\n@metadata:end */\n{}\n{}", super::EXTERNAL, ext);
        let p = super::parse(&script);
        assert!(p.external.contains("else { keep; }"), "{}", p.external);
        assert!(p.external.contains("reject text:\nNo; thanks.\n# not a comment\n.\n;"), "{}", p.external);
        let blocks = super::scan_top_level(ext);
        assert_eq!(blocks.len(), 3);
        assert!(blocks[0].raw.trim_end().ends_with("else { keep; }"));
    }

    #[test]
    fn vacation_only_scripts() {
        let s = "require [\"vacation\"];\n# auto\nvacation :days 1 :subject \"Away \\\"now\\\"\" \"I am out.\";\n";
        let p = super::parse(s);
        assert_eq!(p.metadata["vacation"], json!({"isEnabled": true, "subject": "Away \"now\"", "textBody": "I am out."}));
        assert!(p.external.is_empty() && !p.locked);
        // with a test it is a rule, not the auto-reply
        assert!(super::vacation_only("if true { vacation \"x\"; }").is_none());
        // a word "if" inside a string does not count
        assert_eq!(super::vacation_only("vacation \"if you need me\";").unwrap()["textBody"], "if you need me");
        assert!(super::vacation_only("keep;").is_none());
    }

    #[test]
    fn hand_written_blocks_between_generated_ones_survive() {
        let meta = json!({"version": 1, "rules": [super::rule("News", "from", "contains", "n@", "move", "N", false)], "vacation": {"isEnabled": true, "subject": "", "textBody": "away"}});
        let g = super::generate_meta(&meta, "", &[]);
        // someone adds a block between the vacation and the rules, and one at the end
        let edited = g.replacen("\n# Rule: News", "\n# mine\nif header :contains \"subject\" \"x\" { discard; }\n\n# Rule: News", 1)
            + "\nif true { keep; }\n";
        let p = super::parse(&edited);
        assert!(p.external.contains("# mine\nif header :contains \"subject\" \"x\" { discard; }"), "{}", p.external);
        assert!(p.external.contains("if true { keep; }"));
        assert!(!p.external.contains("# Rule: News") && !p.external.contains("Vacation auto-reply"));
        // saving again keeps them exactly once
        let again = super::generate_meta(&p.metadata, &p.external, &[]);
        assert_eq!(again.matches("# mine").count(), 1);
        assert_eq!(super::parse(&again).external, p.external);
    }

    #[test]
    fn body_not_contains_is_negated() {
        let g = super::generate_meta(&json!({"version": 1, "rules": [super::rule("B", "body", "not_contains", "invoice", "discard", "", false)]}), "", &[]);
        assert!(g.contains("if not body :contains \"invoice\" {"), "{g}");
        let g = super::generate_meta(&json!({"version": 1, "rules": [super::rule("B", "body", "contains", "invoice", "discard", "", false)]}), "", &[]);
        assert!(g.contains("if body :contains \"invoice\" {") && !g.contains("not body"), "{g}");
        let g = super::generate_meta(&json!({"version": 1, "rules": [super::rule("B", "body", "not_is", "x", "discard", "", false)]}), "", &[]);
        assert!(g.contains("not body :is \"x\""), "{g}");
        // editing keeps the comparator
        assert!(crate::filters_x::comparators("body").contains(&"not_contains"));
        let c = crate::filters_x::Cond { field: "body".into(), cmp: "not_contains".into(), value: "invoice".into(), header: String::new() };
        let r = crate::filters_x::build_rule(&json!({}), None, "B", false, &[c], &[crate::filters_x::Act { kind: "keep".into(), ..Default::default() }], &[], false, false, "", "").unwrap();
        assert_eq!(r["conditions"][0]["comparator"], "not_contains");
    }

    #[test]
    fn roundtrip_matches_bulwark_shape() {
        let r = super::rule("News", "from", "contains", "newsletter@", "move", "Newsletters", false);
        let s = super::generate(&[r], "# rule:[ext]\nif true { keep; }");
        assert!(s.starts_with("/* @metadata:begin\n{") && s.contains("\"version\":1") && s.contains("@metadata:end */"));
        assert!(s.contains("require [\"fileinto\"];"));
        assert!(s.contains("if header :contains \"From\" \"newsletter@\" {\n    fileinto \"Newsletters\";\n}"));
        assert!(s.contains("# --- External rules (managed outside Bulwark) ---"));
        let p = super::parse(&s);
        assert_eq!(p.metadata["rules"][0]["name"], "News");
        assert!(p.external.contains("# rule:[ext]"));
        assert!(!p.locked);
        let ext = vec!["spamtestplus".to_string(), "relational".to_string()];
        let g = super::generate_meta(&json!({"version": 1, "rules": [super::rule("N", "from", "contains", "x", "move", "F", false)]}), "", &ext);
        assert!(g.contains(r#"if allof(header :contains "From" "x", not spamtest :percent :value "ge" :comparator "i;ascii-numeric" "50")"#), "{g}");
        assert!(g.contains("\"comparator-i;ascii-numeric\""));
    }

    // period.test.ts 'writes the start and end as UTC date and time tests'
    #[test]
    fn period_tests_match_bulwark() {
        let t = super::period_tests(&json!({"activeFrom": "2026-10-05T08:00:00+02:00", "activeUntil": "2026-10-16T16:00:00.000Z"})).unwrap();
        assert_eq!(t, vec![FROM_T.to_string(), UNTIL_T.to_string()]);
        assert_eq!(super::period_tests(&json!({})).unwrap().len(), 0);
        assert!(super::period_tests(&json!({"activeFrom": "2026-10-05T08:00"})).is_none());
        assert!(super::period_tests(&json!({"activeFrom": "2026-10-05T06:00:00Z", "activeUntil": "soon"})).is_none());
        assert!(super::period_boundary("2026-10-05T06:00Z").is_some());
    }

    // Expected text written from generator.ts / period.test.ts ('confines the rule to its period').
    #[test]
    fn rule_with_period_matches_bulwark() {
        let rule = json!({"id": "r1", "name": "Fwd", "enabled": true, "matchType": "all",
            "conditions": [{"field": "from", "comparator": "contains", "value": "@"}],
            "actions": [{"type": "forward", "value": "kollege@example.com"}, {"type": "discard"}],
            "stopProcessing": false, "activeFrom": "2026-10-05T06:00:00.000Z", "activeUntil": "2026-10-16T16:00:00.000Z"});
        let got = super::generate_meta(&json!({"version": 1, "rules": [rule]}), "", &[]);
        let want = format!("/* @metadata:begin\n{}\n@metadata:end */\n\nrequire [\"date\", \"relational\"];\n\n# Rule: Fwd\nif allof({FROM_T}, {UNTIL_T}, header :contains \"From\" \"@\") {{\n    redirect \"kollege@example.com\";\n    discard;\n}}\n",
            r#"{"version":2,"rules":[{"id":"r1","name":"Fwd","enabled":true,"matchType":"all","conditions":[{"field":"from","comparator":"contains","value":"@"}],"actions":[{"type":"forward","value":"kollege@example.com"},{"type":"discard"}],"stopProcessing":false,"activeFrom":"2026-10-05T06:00:00.000Z","activeUntil":"2026-10-16T16:00:00.000Z"}]}"#);
        assert_eq!(got, want);
        let p = super::parse(&got);
        assert!(!p.locked);
        assert_eq!(super::generate_meta(&p.metadata, &p.external, &[]), got);
        // spam guard inside the period (period.test.ts 'keeps the conditions and the spam guard intact')
        let ext: Vec<String> = ["fileinto", "mailbox", "mailboxid", "spamtestplus", "relational", "comparator-i;ascii-numeric", "date", "copy"].iter().map(|s| s.to_string()).collect();
        let any = json!({"id": "r1", "name": "Fwd", "enabled": true, "matchType": "any",
            "conditions": [{"field": "from", "comparator": "contains", "value": "a"}, {"field": "subject", "comparator": "contains", "value": ["b", "c"]}],
            "actions": [{"type": "move", "value": "F", "mailboxId": "mb"}], "stopProcessing": false,
            "activeFrom": "2026-10-05T06:00:00.000Z", "activeUntil": "2026-10-16T16:00:00.000Z"});
        let g = super::generate_meta(&json!({"version": 1, "rules": [any]}), "", &ext);
        assert!(g.contains(&format!(r#"if allof({FROM_T}, {UNTIL_T}, allof(anyof(header :contains "From" "a", header :contains "Subject" ["b", "c"]), not spamtest :percent :value "ge" :comparator "i;ascii-numeric" "50")) {{"#)), "{g}");
        assert!(g.contains(r#"require ["comparator-i;ascii-numeric", "date", "fileinto", "mailbox", "mailboxid", "relational", "spamtestplus"];"#), "{g}");
        assert!(g.contains(r#"    fileinto :mailboxid "mb" "F";"#));
    }

    // generator-compat.test.ts 'reads version 2 back as its own' plus an enabled auto-reply.
    #[test]
    fn vacation_audience_forward_match_bulwark() {
        let meta = json!({"version": 1, "rules": [],
            "vacation": {"isEnabled": true, "subject": "Away", "textBody": "Back \"soon\""},
            "includeVacation": true,
            "vacationForward": {"enabled": true, "to": "kollege@example.com", "keepCopy": true,
                "activeFrom": "2026-10-05T06:00:00.000Z", "activeUntil": "2026-10-16T16:00:00.000Z"},
            "vacationAudience": {"only": "external", "domains": ["example.com"]}});
        let got = super::generate_meta(&meta, "", &[]);
        let want = format!(concat!(
            "/* @metadata:begin\n",
            r#"{{"version":2,"rules":[],"vacation":{{"isEnabled":true,"subject":"Away","textBody":"Back \"soon\""}},"includeVacation":true,"vacationForward":{{"enabled":true,"to":"kollege@example.com","keepCopy":true,"activeFrom":"2026-10-05T06:00:00.000Z","activeUntil":"2026-10-16T16:00:00.000Z"}},"vacationAudience":{{"only":"external","domains":["example.com"]}}}}"#,
            "\n@metadata:end */\n\n",
            "require [\"copy\", \"date\", \"envelope\", \"include\", \"relational\", \"vacation\"];\n\n",
            "# Vacation auto-reply\n",
            "if not envelope :domain :is \"from\" [\"example.com\"] {{\n    include :personal :optional \"vacation\";\n}}\n\n",
            "# Vacation auto-reply\n",
            "vacation :subject \"Away\" \"Back \\\"soon\\\"\";\n\n",
            "# Vacation forwarding\n",
            "if allof({}, {}) {{\n    redirect :copy \"kollege@example.com\";\n}}\n"), FROM_T, UNTIL_T);
        assert_eq!(got, want);
        let p = super::parse(&got);
        assert!(!p.locked);
        let mut rules = p.metadata["rules"].as_array().cloned().unwrap();
        assert_eq!(super::generate_meta(&super::with_rules(&p.metadata, &rules), &p.external, &[]), got);
        // adding a rule keeps the vacation extras
        rules.push(super::rule("N", "from", "contains", "x", "move", "F", false));
        let g = super::generate_meta(&super::with_rules(&p.metadata, &rules), &p.external, &[]);
        assert!(g.contains("\"vacationAudience\"") && g.contains("# Vacation forwarding") && g.contains("# Rule: N"));
        // forward without copy, no period, spam guard: stop after redirect
        let ext = vec!["spamtestplus".to_string(), "relational".to_string()];
        let g = super::generate_meta(&json!({"version": 1, "rules": [], "vacationForward": {"enabled": true, "to": "a@b.cd", "keepCopy": false}}), "", &ext);
        assert!(g.contains(r#"require ["comparator-i;ascii-numeric", "relational", "spamtestplus"];"#), "{g}");
        assert!(g.contains("# Vacation forwarding\nif not spamtest :percent :value \"ge\" :comparator \"i;ascii-numeric\" \"50\" {\n    redirect \"a@b.cd\";\n    stop;\n}\n"), "{g}");
        // a forward that is off keeps version 1 and writes no block
        let g = super::generate_meta(&json!({"version": 1, "rules": [], "vacationForward": {"enabled": false, "to": "a@b.cd", "keepCopy": false}}), "", &[]);
        assert!(g.contains("{\"version\":1,") && !g.contains("# Vacation forwarding"));
    }

    #[test]
    fn bulwark_external_rules_marker_round_trips() {
        // Bulwark 1.26.3 output for the upstream quoting fixture.
        let script = r##"/* @metadata:begin
{"version":1,"externalRulesChecked":true,"rules":[{"id":"q1","name":"Quote \" backslash \\ and *\/ end","enabled":true,"matchType":"all","conditions":[{"field":"header","headerName":"X-Review","comparator":"contains","value":"quoted \"value\" \\ *\/"}],"actions":[{"type":"add_label","value":"odd \"label\""}],"stopProcessing":false}]}
@metadata:end */

require ["imap4flags"];

# Rule: Quote " backslash \ and */ end
if header :contains "X-Review" "quoted \"value\" \\ */" {
    addflag "$label:odd \"label\"";
}
"##;
        let p = super::parse(script);
        assert!(!p.locked);
        assert_eq!(super::generate_meta(&p.metadata, &p.external, &[]), script);
    }

    #[test]
    fn marked_external_rules_survive_edits() {
        let script = r##"/* @metadata:begin
{"version":1,"externalRulesChecked":true,"rules":[{"id":"x","name":"News","enabled":true,"matchType":"all","conditions":[{"field":"subject","comparator":"starts_with","value":"News?"}],"actions":[{"type":"star"}],"stopProcessing":false}]}
@metadata:end */

require ["imap4flags"];

# Rule: News
if header :matches "Subject" "News\\?*" {
    addflag "\\Flagged";
}

# --- External rules (managed outside Bulwark) ---
# Rule: News
if header :matches "Subject" "News?*" {
    addflag "\\Flagged";
}
"##;
        let p = super::parse(script);
        assert!(!p.locked);
        assert_eq!(super::generate_meta(&p.metadata, &p.external, &[]), script);

        // The external rule looks like the older form of News, but is not a duplicate.
        let mut rules = p.metadata["rules"].as_array().unwrap().clone();
        rules[0]["actions"][0]["type"] = json!("mark_read");
        let mut m = super::with_rules(&p.metadata, &rules);
        m["includeVacation"] = json!(true);
        let saved = super::generate_meta_with_vacation(&m, &p.external, &[], "managed", true, false);
        let again = super::parse(&saved);
        assert!(!again.locked);
        assert_eq!(again.metadata["externalRulesChecked"], true);
        assert_eq!(again.metadata["rules"], json!(rules));
        assert_eq!(again.include_name.as_deref(), Some("managed"));
        assert!(!saved.contains(":once"));
        assert!(saved.contains(r#"addflag "\\Seen";"#));
        assert_eq!(again.external, p.external);
    }

    #[test]
    fn unknown_or_bad_extras_stay_locked() {
        let s = |m: serde_json::Value| format!("/* @metadata:begin\n{m}\n@metadata:end */\n");
        assert!(super::parse(&s(json!({"version": 3, "rules": []}))).locked);
        assert!(super::parse(&s(json!({"version": 1, "externalRulesChecked": true, "rules": [], "other": 1}))).locked);
        for value in [json!(false), json!("true"), json!(1), json!(null)] {
            assert!(super::parse(&s(json!({"version": 1, "rules": [], "externalRulesChecked": value}))).locked, "{value}");
        }
        assert!(!super::generate(&[], "").contains("externalRulesChecked"));
        assert!(super::parse(&s(json!({"version": 2, "rules": [{"activeFrom": "soon"}]}))).locked);
        assert!(super::parse(&s(json!({"version": 2, "rules": [], "vacationAudience": {"only": "x", "domains": []}}))).locked);
        assert!(!super::parse(&s(json!({"version": 2, "rules": [], "vacationAudience": {"only": "internal", "domains": ["a.de"]}}))).locked);
    }

    #[test]
    fn form_days_become_utc_boundaries() {
        let f = super::day_boundary("2026-10-05", false).unwrap().unwrap();
        assert!(super::period_boundary(&f).is_some() && f.ends_with(".000Z"));
        assert!(super::day_boundary("2026-10-05", true).unwrap().unwrap().ends_with(":00.000Z"));
        assert_eq!(super::day_boundary("", false).unwrap(), None);
        assert!(super::day_boundary("5.10.2026", false).is_err());
    }

    // parser.ts parseScript: without metadata nothing is filtered (only after it are "# Rule:",
    // "# Vacation auto-reply" and the forwarding block taken for Bulwark's own)
    #[test]
    fn a_script_without_metadata_keeps_every_block() {
        let script = "require [\"fileinto\", \"include\"];\n\n# Vacation auto-reply (mine)\nif header :contains \"subject\" \"ooo\" { fileinto \"Away\"; }\n\n# Rule: News\nif true { keep; }\n\ninclude :personal \"shared\";\n";
        let p = super::parse(script);
        assert!(!p.locked);
        assert!(p.external.contains("# Vacation auto-reply (mine)\nif header :contains \"subject\" \"ooo\" { fileinto \"Away\"; }"), "{}", p.external);
        assert!(p.external.contains("# Rule: News\nif true { keep; }") && p.external.contains("include :personal \"shared\";"));
        assert!(p.external.starts_with("require [\"fileinto\", \"include\"];"), "{}", p.external);
        // the first save keeps them all, and so does the next one
        let g = super::generate_meta(&p.metadata, &p.external, &[]);
        assert!(g.contains("# Vacation auto-reply (mine)") && g.contains("\"fileinto\"") && g.contains("include :personal \"shared\";"), "{g}");
        // after Bulwark's metadata a "# Vacation auto-reply" block is the generator's (written again from the metadata)
        let again = super::parse(&g);
        assert!(!again.external.contains("Vacation auto-reply"));
    }

    fn meta_script(meta: serde_json::Value) -> String {
        format!("/* @metadata:begin\n{meta}\n@metadata:end */\n")
    }

    fn one_rule(cond: serde_json::Value, act: serde_json::Value) -> serde_json::Value {
        json!({"id": "x", "name": "X", "enabled": true, "matchType": "all", "stopProcessing": false, "conditions": [cond], "actions": [act]})
    }

    fn marked_rules(rules: &[serde_json::Value]) -> serde_json::Value {
        json!({"version":1,"externalRulesChecked":true,"rules":rules})
    }

    #[test]
    fn review_hand_edited_block_kept_when_another_rule_changes() {
        let mut r = one_rule(json!({"field":"all"}), json!({"type":"star"}));
        r["name"] = json!("Receipts");
        let base = super::generate_meta(&marked_rules(&[r]), "", &[]);
        let script = base.replace("if true", "if false");
        let parsed = super::parse(&script);
        let mut rules = parsed.metadata["rules"].as_array().unwrap().clone();
        let mut other = rules[0].clone();
        other["id"] = json!("other");
        other["name"] = json!("Other");
        rules.push(other);
        let saved = super::generate_meta(&super::with_rules(&parsed.metadata, &rules), &parsed.external, &[]);
        assert!(saved.contains("# Rule: Receipts\nif false {"), "{saved}");

        let branching = format!("{base}\n# custom branch\nelse {{ discard; }}\n");
        let parsed = super::parse(&branching);
        assert!(parsed.external.contains("# Rule: Receipts\nif true {"), "{}", parsed.external);
        assert!(parsed.external.contains("# custom branch\nelse { discard; }"));
    }

    #[test]
    fn review_disabled_same_named_block_is_external() {
        let mut r = one_rule(json!({"field":"all"}), json!({"type":"star"}));
        r["name"] = json!("News");
        r["enabled"] = json!(false);
        let block = r##"# Rule: News
if true { addflag "\\Flagged"; }"##;
        let script = format!("{}\n{block}\n", meta_script(marked_rules(&[r])));
        assert_eq!(super::parse(&script).external, block);
    }

    #[test]
    fn review_nonmatching_vacation_block_is_external() {
        let block = "# Vacation auto-reply for support@\nvacation :subject \"Another subject\" \"Custom\";";
        for enabled in [false, true] {
            let mut m = marked_rules(&[]);
            m["vacation"] = json!({"isEnabled":enabled,"subject":"Away","textBody":"Back soon"});
            let script = format!("{}\n{block}\n", meta_script(m));
            assert_eq!(super::parse(&script).external, block);
        }
    }

    #[test]
    fn review_orphan_comment_does_not_duplicate_rule_with_crlf() {
        let mut r = one_rule(json!({"field":"all"}), json!({"type":"star"}));
        r["name"] = json!("ActiveName");
        let script = super::generate_meta(&marked_rules(&[r]), "", &[])
            .replace("# Rule: ActiveName", "# Rule: OldName\n# Rule: ActiveName")
            .replace("if true {", "if\ttrue{").replace('\n', "\r\n");
        let parsed = super::parse(&script);
        assert!(!parsed.locked);
        assert!(parsed.external.is_empty(), "{}", parsed.external);
    }

    #[test]
    fn review_external_header_keeps_all_later_blocks() {
        let mut m = marked_rules(&[]);
        m["includeVacation"] = json!(true);
        let include = "# Vacation auto-reply\ninclude :personal :optional \"managed\";";
        let input = format!("{}require [\"include\"];\n{}\nkeep;\n{}\n{include}\n", meta_script(m), super::EXTERNAL, super::EXTERNAL);
        let parsed = super::parse(&input);
        assert_eq!(parsed.include_name, None);
        assert_eq!(crate::vacation::vacation_include(&[], Some(&input)), "vacation");
        assert!(parsed.external.contains("keep;") && parsed.external.contains(include), "{}", parsed.external);
        assert!(!parsed.external.contains(super::EXTERNAL));
    }

    #[test]
    fn review_include_owned_by_statement_and_once_form_is_recognized() {
        let mut m = marked_rules(&[]);
        m["includeVacation"] = json!(true);
        m["vacationAudience"] = json!({"only":"internal","domains":["example.test"],"activeFrom":"2026-10-05T06:00:00.000Z"});
        let ext = ["date".into(), "relational".into()];
        for (extensions, idle) in [(&ext[..], false), (&[][..], false), (&[][..], true)] {
            let script = super::generate_meta_with_vacation(&m, "", extensions, "managed", false, idle)
                .replace("# Vacation auto-reply", "# custom name")
                .replace(":optional ", ":optional :once ");
            let p = super::parse(&script);
            assert_eq!((p.include_name.as_deref(), p.audience_idle), (Some("managed"), idle), "{script}");
            assert!(p.external.is_empty(), "{}", p.external);
        }
    }

    #[test]
    fn review_owned_blocks_are_used_once_across_server_variants() {
        let r = one_rule(json!({"field":"all"}), json!({"type":"move","value":"Archive","mailboxId":"folder"}));
        let mut m = marked_rules(&[r]);
        m["includeVacation"] = json!(true);
        m["vacation"] = json!({"isEnabled":true,"subject":"Away","textBody":"Back soon"});
        m["vacationForward"] = json!({"enabled":true,"to":"test@example.test","keepCopy":true});
        for use_mbid in [false, true] {
            for guard in [false, true] {
                let mut ext = Vec::new();
                if use_mbid { ext.push("mailboxid".into()); }
                if guard { ext.extend(["spamtestplus".into(), "relational".into()]); }
                let script = super::generate_meta(&m, "", &ext);
                let statements: Vec<_> = super::scan_top_level(script.split_once(super::END).unwrap().1)
                    .into_iter().filter(|b| b.kind != "require").map(|b| b.statement).collect();
                assert_eq!(statements.len(), 4);
                assert!(super::parse(&script).external.is_empty());
                let duplicate = format!("{script}\n{}\n", statements.join("\n\n"));
                let p = super::parse(&duplicate);
                let saved = super::generate_meta(&p.metadata, &p.external, &ext);
                for body in &statements {
                    assert_eq!(saved.matches(body).count(), 2, "{saved}");
                }
            }
        }
    }

    #[test]
    fn review_literal_affixes_have_exact_sieve_output() {
        let input = r#"a*?\""#;
        let inner = r#"a\\*\\?\\\\\""#;
        for (field, test) in [("subject", r#"header :matches "Subject""#), ("body", "body :matches")] {
            for (cmp, one, other) in [
                ("starts_with", format!("\"{inner}*\""), "\"b*\""),
                ("ends_with", format!("\"*{inner}\""), "\"*b\""),
            ] {
                for (value, arg) in [(json!(input), one.clone()), (json!([input, "b"]), format!("[{one}, {other}]"))] {
                    let r = one_rule(json!({"field":field,"comparator":cmp,"value":value}), json!({"type":"star"}));
                    let out = super::generate(&[r], "");
                    assert_eq!(out.split_once("# Rule: X\n").unwrap().1,
                        format!("if {test} {arg} {{\n    addflag \"\\\\Flagged\";\n}}\n"));
                }
            }
        }
    }

    #[test]
    fn body_comparators_are_written_as_bulwark_does() {
        let g = |cmp: &str| {
            let r = one_rule(json!({"field": "body", "comparator": cmp, "value": "v"}), json!({"type": "star"}));
            super::generate(&[r], "")
        };
        assert!(g("starts_with").contains(r#"if body :matches "v*" {"#));
        assert!(g("ends_with").contains(r#"if body :matches "*v" {"#));
        assert!(g("matches").contains(r#"if body :matches "v" {"#));
        assert!(g("not_is").contains(r#"if not body :is "v" {"#));
        assert!(g("not_contains").contains(r#"if not body :contains "v" {"#));
        // the editor keeps every one of them
        for c in ["not_is", "starts_with", "ends_with", "matches"] {
            assert!(crate::filters_x::comparators("body").contains(&c), "{c}");
            assert!(!super::parse(&g(c)).locked);
        }
    }

    #[test]
    fn delivered_to_tests_the_envelope_and_is_version_2() {
        let r = one_rule(json!({"field": "delivered_to", "comparator": "address_is", "value": "alias@example.com"}), json!({"type": "star"}));
        let s = super::generate(&[r], "");
        assert!(s.contains(r#"if envelope :is "to" "alias@example.com" {"#), "{s}");
        assert!(s.contains(r#""envelope""#) && s.contains(r#"{"version":2,"#), "{s}");
        assert!(!super::parse(&s).locked);
        let d = one_rule(json!({"field": "delivered_to", "comparator": "domain_is", "value": "example.com"}), json!({"type": "star"}));
        assert!(super::generate(&[d], "").contains(r#"envelope :domain :is "to" "example.com""#));
    }

    #[test]
    fn anything_unknown_locks_the_script() {
        let base = |r: serde_json::Value| meta_script(json!({"version": 1, "rules": [r]}));
        let star = json!({"type": "star"});
        assert!(!super::parse(&base(one_rule(json!({"field": "subject", "comparator": "contains", "value": "a"}), star.clone()))).locked);
        for (cond, act) in [
            (json!({"field": "subject", "comparator": "fuzzy", "value": "a"}), star.clone()),
            (json!({"field": "body", "comparator": "address_is", "value": "a"}), star.clone()),
            (json!({"field": "x-new", "comparator": "contains", "value": "a"}), star.clone()),
            (json!({"field": "subject", "comparator": "contains", "value": "a", "caseSensitive": true}), star.clone()),
            (json!({"field": "subject", "comparator": "contains", "value": "a"}), json!({"type": "notify"})),
            (json!({"field": "subject", "comparator": "contains", "value": "a"}), json!({"type": "move", "value": "A", "createFolder": true})),
        ] {
            assert!(super::parse(&base(one_rule(cond.clone(), act.clone()))).locked, "{cond} {act}");
        }
        let aud = |a: serde_json::Value| meta_script(json!({"version": 2, "rules": [], "vacationAudience": a}));
        assert!(super::parse(&aud(json!({"only": "external", "domains": ["example.com"], "activeFrom": "2026-12-20T08:00:00.000Z"}))).locked == false);
        assert!(super::parse(&aud(json!({"only": "external", "domains": ["example.com"], "except": ["a.example.com"]}))).locked);
        assert!(super::parse(&aud(json!({"only": "external", "domains": ["example.com"], "activeFrom": "soon"}))).locked);
        assert!(super::parse(&meta_script(json!({"version": 1, "rules": [], "vacation": {"isEnabled": true, "subject": "", "textBody": "", "html": "x"}}))).locked);
    }

    #[test]
    fn a_version_2_that_was_read_stays_version_2() {
        let r = one_rule(json!({"field": "subject", "comparator": "contains", "value": "a"}), json!({"type": "star"}));
        let p = super::parse(&meta_script(json!({"version": 2, "rules": [r]})));
        assert!(!p.locked);
        assert!(super::generate_meta(&p.metadata, &p.external, &[]).contains(r#"{"version":2,"#));
    }

    #[test]
    fn the_audience_keeps_its_period_and_is_idle_while_the_reply_is_off() {
        let ext: Vec<String> = ["include", "envelope", "date", "relational"].iter().map(|s| s.to_string()).collect();
        let a = json!({"only": "external", "domains": ["example.com"], "activeFrom": "2026-10-05T06:00:00.000Z", "activeUntil": "2026-10-16T16:00:00.000Z"});
        let meta = json!({"version": 2, "rules": [], "includeVacation": true, "vacationAudience": a});
        let on = super::generate_meta_with_vacation(&meta, "", &ext, "managed", false, false);
        assert!(on.contains(r#""activeFrom":"2026-10-05T06:00:00.000Z","activeUntil":"2026-10-16T16:00:00.000Z""#), "{on}");
        assert!(on.contains(&format!(r#"if anyof(not envelope :domain :is "from" ["example.com"], not allof({FROM_T}, {UNTIL_T})) {{"#)), "{on}");
        assert!(on.contains(r#""date""#) && on.contains(r#""relational""#));
        let p = super::parse(&on);
        assert_eq!((p.include_name.as_deref(), p.audience_idle), (Some("managed"), false));
        let idle = super::generate_meta_with_vacation(&meta, "", &ext, "managed", false, true);
        assert!(idle.contains("# Vacation auto-reply\ninclude :personal :optional \"managed\";") && !idle.contains("envelope :domain"), "{idle}");
        assert!(idle.contains(r#""vacationAudience""#));
        let p = super::parse(&idle);
        assert_eq!((p.include_name.as_deref(), p.audience_idle), (Some("managed"), true));
    }

    /// Scripts written by Bulwark's own generator (tools/bulwark-sieve/generate.mjs, run by the
    /// Upstream workflow) are read and saved back unchanged. MDMAIL_TEST_BULWARK_DIR is the
    /// generator's output folder; cases.json marks the differences mdmail is known to have.
    #[test]
    #[ignore = "needs scripts from Bulwark's generator in MDMAIL_TEST_BULWARK_DIR"]
    fn bulwark_generated_scripts_round_trip() {
        let dir = std::path::PathBuf::from(std::env::var_os("MDMAIL_TEST_BULWARK_DIR").expect("generator output folder"));
        let cases: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("cases.json")).unwrap()).unwrap();
        let ext: Vec<String> = serde_json::from_value(cases["extensions"].clone()).unwrap();
        let (mut failed, mut fixed) = (vec![], vec![]);
        for case in cases["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            // cases.json comes out of the run of Bulwark's code: a name must stay inside `dir`
            assert!(!name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'), "case name {name:?}");
            let original = std::fs::read_to_string(dir.join(format!("{name}.sieve"))).unwrap();
            let parsed = super::parse(&original);
            let include = parsed.include_name.as_deref().unwrap_or(crate::vacation::VACATION_SCRIPT_NAME);
            let saved = super::generate_meta_with_vacation(&parsed.metadata, &parsed.external, &ext, include, false, parsed.audience_idle);
            let same = !parsed.locked && saved == original;
            let known = case["knownFailure"].as_str().or_else(|| {
                // The older generator uses the unescaped pattern where mdmail now writes a literal.
                if parsed.metadata[super::EXTERNAL_RULES_CHECKED] != true {
                    case["knownFailure"]["unmarked"].as_str()
                } else { None }
            });
            match (same, known) {
                (true, None) => eprintln!("PASS {name}"),
                (true, Some(_)) => { eprintln!("FIXED {name}: passes now, remove its knownFailure mark"); fixed.push(name.to_string()); }
                (false, Some(why)) if !parsed.locked => eprintln!("KNOWN FAILURE {name}: {why}"),
                (false, _) => { eprintln!("FAIL {name} (locked: {})", parsed.locked); failed.push(name.to_string()); }
            }
            if !same { eprintln!("--- Bulwark\n{original}\n--- mdmail\n{saved}\n---"); }
        }
        assert!(failed.is_empty() && fixed.is_empty(), "changed by a round trip: {failed:?}; known failures that now pass: {fixed:?}");
    }

    #[test]
    fn require_tokens_of_the_region_stay_when_no_block_is_left() {
        let script = "/* @metadata:begin\n{\"version\":1,\"rules\":[]}\n@metadata:end */\nrequire [\"fileinto\", \"include\"];\n# --- Server rules (managed outside Bulwark) ---\ninclude :personal :optional \"host-rules\";\n# --- End of server rules ---\n";
        let p = super::parse(script);
        assert!(p.external.contains("require [\"fileinto\"];"), "{}", p.external);
        let g = super::generate_meta(&p.metadata, &p.external, &[]);
        assert!(g.contains("require [\"fileinto\", \"include\"];"), "{g}");
    }

    #[test]
    fn server_rules_region_stays_first_and_keeps_its_end_marker() {
        let script = "/* @metadata:begin
{\"version\":1,\"rules\":[]}
@metadata:end */
require [\"fileinto\", \"include\"];

# --- Server rules (managed outside Bulwark) ---
include :personal :optional \"host-rules\";
# --- End of server rules ---

# mine
if true { fileinto \"A\"; }
";
        let p = super::parse(script);
        assert!(p.external.starts_with("# --- Server rules (managed outside Bulwark) ---
include :personal :optional \"host-rules\";
# --- End of server rules ---"), "{}", p.external);
        let rules = vec![super::rule("R", "subject", "contains", "x", "mark_read", "", false)];
        let g = super::generate_meta(&super::with_rules(&p.metadata, &rules), &p.external, &["fileinto".into()]);
        let (region, rule, mine) = (g.find("# --- Server rules").unwrap(), g.find("# Rule: R").unwrap(), g.find("# mine").unwrap());
        assert!(g.find("require").unwrap() < region && region < rule && rule < mine, "{g}");
        assert!(g.contains("# --- End of server rules ---") && g.contains("\"include\""), "{g}");
        assert!(super::parse(&g).external.starts_with("# --- Server rules (managed outside Bulwark) ---
include :personal :optional \"host-rules\";
# --- End of server rules ---"));
        // no end marker: nothing is taken for a region
        assert!(!super::parse("/* @metadata:begin
{\"version\":1,\"rules\":[]}
@metadata:end */
# --- Server rules (managed outside Bulwark) ---
include \"x\";
").external.contains("End of server rules"));
    }
}
