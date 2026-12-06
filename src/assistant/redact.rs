//! Credential handling for provider messages and model lists.
use std::ops::Range;

const MIN_PREFIX: usize = 16;
const MASKS: [&str; 4] = ["[redacted key]", "•••", "***", "███"];

use serde_json::Value;

#[derive(Clone, Copy)]
enum Shape { Protocol, Schema, Properties, Data }

impl Shape {
    fn field(self, name: &str) -> bool {
        match self {
            Self::Data => false,
            Self::Properties => true,
            Self::Schema => matches!(name, "type" | "description" | "properties" | "required" | "items"
                | "enum" | "additionalProperties" | "oneOf" | "anyOf" | "default"),
            Self::Protocol => matches!(name, "model" | "messages" | "role" | "content" | "stream" | "system"
                | "tools" | "max_tokens" | "output_config" | "effort" | "type" | "text" | "thinking" | "signature"
                | "data" | "id" | "tool_calls" | "tool_call_id" | "tool_use_id" | "is_error" | "name" | "input"
                | "function" | "arguments" | "description" | "parameters" | "input_schema" | "inputSchema"
                | "jsonrpc" | "result" | "error" | "code" | "message" | "isError" | "protocolVersion"
                | "capabilities" | "serverInfo" | "version"),
        }
    }

    fn child(self, field: &str) -> Self {
        match self {
            Self::Protocol if matches!(field, "parameters" | "input_schema" | "inputSchema") => Self::Schema,
            Self::Protocol if field != "input" && self.field(field) => Self::Protocol,
            Self::Schema if field == "properties" => Self::Properties,
            Self::Schema if matches!(field, "items" | "oneOf" | "anyOf" | "additionalProperties") => Self::Schema,
            Self::Properties => Self::Schema,
            _ => Self::Data,
        }
    }

    fn fixed_value(self, field: &str, value: &Value) -> bool {
        match self {
            Self::Protocol => Redactor::protocol_value(field, value),
            Self::Schema => matches!(field, "type" | "required" | "enum"),
            _ => false,
        }
    }
}

#[derive(Default, PartialEq, Eq)]
pub(crate) struct Redactor {
    keys: Vec<String>,
}

impl Redactor {
    pub fn new<'a>(keys: impl IntoIterator<Item = &'a str>) -> Self {
        let mut keys: Vec<String> = keys.into_iter().map(str::trim).filter(|key| !key.is_empty()).map(String::from).collect();
        keys.sort_unstable();
        keys.dedup();
        Self { keys }
    }

    pub fn contains_key(&self, text: &str) -> bool {
        self.keys.iter().any(|key| text.contains(key))
    }

    pub(crate) fn max_key_bytes(&self) -> usize {
        self.keys.iter().map(String::len).max().unwrap_or(0)
    }

    pub(super) fn contains_key_bytes(&self, bytes: &[u8]) -> bool {
        self.keys.iter().any(|key| bytes.windows(key.len()).any(|window| window == key.as_bytes()))
    }

    fn hits(&self, text: &str, prefixes: bool) -> Vec<Range<usize>> {
        let mut hits = Vec::new();
        for key in &self.keys {
            let prefix = if prefixes { key.char_indices().nth(MIN_PREFIX).map_or(key.len(), |(i, _)| i) } else { key.len() };
            let first = key.chars().next().unwrap().len_utf8();
            let mut at = 0;
            while let Some(found) = text[at..].find(&key[..prefix]) {
                let start = at + found;
                let mut end = start + prefix;
                end += key[prefix..].chars().zip(text[end..].chars())
                    .take_while(|(a, b)| a == b).map(|(c, _)| c.len_utf8()).sum::<usize>();
                hits.push(start..end);
                at = start + first;
            }
        }
        hits
    }

    fn redact(&self, text: &str, prefixes: bool, preferred_mask: &str) -> String {
        self.replace_hits(text, self.hits(text, prefixes), prefixes, preferred_mask)
    }

    fn mask<'a>(&self, preferred: &'a str) -> &'a str {
        [preferred, "•••", "***", "███", ""].into_iter().find(|mask| !self.contains_key(mask)).unwrap()
    }

    fn replace_hits(&self, text: &str, mut hits: Vec<Range<usize>>, prefixes: bool, preferred_mask: &str) -> String {
        if hits.is_empty() { return text.into(); }
        let mask = self.mask(preferred_mask);
        hits.sort_unstable_by_key(|r| r.start);
        let (mut out, mut end) = (String::new(), 0);
        for hit in hits {
            if end == 0 || hit.start > end {
                out.push_str(&text[end..hit.start]);
                out.push_str(mask);
            }
            end = end.max(hit.end);
        }
        out.push_str(&text[end..]);
        // A mask can itself complete an overlapping credential containing a mask character.
        if self.hits(&out, prefixes).is_empty() { out } else { mask.into() }
    }

    /// Display messages hide full keys and any provider echo of a prefix of 16 characters or more.
    pub fn text(&self, text: &str) -> String { self.redact(text, true, "•••") }

    /// Model names only hide exact occurrences of a configured key.
    pub fn model_name(&self, name: &str) -> String { self.redact(name, false, "•••") }

    pub(super) fn outgoing(&self, text: &str) -> String {
        self.redact(text, false, "[redacted key]")
    }

    /// Redact the matching source span even when an HTML entity encodes part of a key.
    pub(super) fn html_source(&self, source: &str) -> String {
        if !self.has_keys() { return source.into(); }
        let (decoded, spans) = html_entities(source);
        let mut hits = self.hits(source, false);
        let source_offset = |offset, end| {
            let n = spans.partition_point(|(decoded, _)| decoded.end <= offset);
            if let Some((decoded, raw)) = spans.get(n).filter(|(decoded, _)| decoded.start <= offset) {
                if end && decoded.start < offset { raw.end } else { raw.start }
            } else if n > 0 {
                let (decoded, raw) = &spans[n - 1];
                raw.end + (offset - decoded.end)
            } else { offset }
        };
        hits.extend(self.hits(&decoded, false).into_iter().map(|hit| source_offset(hit.start, false)..source_offset(hit.end, true)));
        let clean = self.replace_hits(source, hits, false, MASKS[0]);
        // Rendering can also join text across markup. Withhold the part if source
        // replacement cannot represent that match.
        if self.contains_key(&html_entities(&clean).0) || self.contains_key(&mail_parser::decoders::html::html_to_text(&clean)) {
            self.mask(MASKS[0]).into()
        } else { clean }
    }

    pub(super) const PROTOCOL_ERROR: &str =
        "A configured API key matches a provider protocol token. Replace the key in Settings.";

    fn protocol_value(field: &str, value: &serde_json::Value) -> bool {
        let Some(value) = value.as_str() else { return false };
        match field {
            "role" => matches!(value, "system" | "developer" | "user" | "assistant" | "tool" | "function"),
            "type" => matches!(value, "text" | "function" | "thinking" | "redacted_thinking" | "tool_use" | "tool_result"
                | "object" | "array" | "string" | "integer" | "number" | "boolean" | "null"),
            "protocolVersion" | "jsonrpc" => true,
            "effort" => matches!(value, "low" | "medium" | "high" | "xhigh" | "max"),
            "name" => value == super::bridge::NAME || super::tools::find(value).is_some(),
            _ => false,
        }
    }

    pub(super) fn has_keys(&self) -> bool { !self.keys.is_empty() }

    fn is_key(&self, text: &str) -> bool { self.keys.iter().any(|key| key == text) }

    pub(super) fn check_protocol(&self, value: &serde_json::Value) -> Result<(), super::error::ProviderError> {
        if self.keys.is_empty() || !self.protocol_collision(value, Shape::Protocol) { return Ok(()); }
        Err(super::error::ProviderError::new(Self::PROTOCOL_ERROR))
    }

    fn protocol_collision(&self, value: &Value, shape: Shape) -> bool {
        match value {
            Value::Object(fields) => fields.iter().any(|(field, value)| {
                if shape.field(field) && self.is_key(field) { return true; }
                if shape.fixed_value(field, value) {
                    return value.as_str().is_some_and(|v| self.is_key(v))
                        || value.as_array().is_some_and(|items| items.iter().any(|v| v.as_str().is_some_and(|v| self.is_key(v))));
                }
                self.protocol_collision(value, shape.child(field))
            }),
            Value::Array(values) => values.iter().any(|value| self.protocol_collision(value, shape)),
            _ => false,
        }
    }

    pub(crate) fn contains_in_json(&self, value: &serde_json::Value) -> bool {
        use serde_json::Value;
        match value {
            Value::Object(fields) => fields.iter().any(|(key, value)| self.contains_key(key) || self.contains_in_json(value)),
            Value::Array(values) => values.iter().any(|value| self.contains_in_json(value)),
            Value::String(text) => self.contains_key(text) || embedded_data(text).is_some_and(|nested| self.contains_in_json(&nested)),
            Value::Number(number) => self.is_key(&number.to_string()),
            _ => false,
        }
    }

    fn numeric_key(&self, value: &Value, embedded: bool) -> bool {
        match value {
            Value::Number(number) => self.is_key(&number.to_string()),
            Value::Array(items) => items.iter().any(|item| self.numeric_key(item, embedded)),
            Value::Object(fields) => fields.values().any(|item| self.numeric_key(item, embedded)),
            Value::String(text) if embedded => embedded_data(text).is_some_and(|data| self.numeric_key(&data, false)),
            _ => false,
        }
    }

    pub(super) fn check_numeric(&self, value: &Value) -> Result<(), super::error::ProviderError> {
        if self.has_keys() && self.numeric_key(value, true) {
            return Err(super::error::ProviderError::new("A JSON number matches a configured API key. Start a new chat before retrying."));
        }
        Ok(())
    }

    /// Filter text and protocol bodies at the boundary before they are sent or displayed.
    pub(super) fn publish(&self, mut payload: Value) -> Result<String, super::error::ProviderError> {
        self.check_numeric(&payload)?;
        if let Value::String(text) = payload {
            return Ok(self.scrub_text(&text));
        }
        self.check_protocol(&payload)?;
        self.outgoing_body(&mut payload);
        Ok(payload.to_string())
    }

    pub(super) fn outgoing_body(&self, body: &mut serde_json::Value) -> bool {
        !self.keys.is_empty() && self.scrub_value(body, &|_| false, true, Shape::Protocol)
    }

    pub(crate) fn redact_data(&self, value: &mut Value) {
        if self.has_keys() {
            if self.numeric_key(value, true) { *value = Value::String("[redacted key]".into()); }
            else { self.scrub(value, &|_| false, true); }
        }
    }

    pub(super) fn scrub(&self, value: &mut serde_json::Value, secret_field: &impl Fn(&str) -> bool, embedded_json: bool) -> bool {
        self.scrub_value(value, secret_field, embedded_json, Shape::Data)
    }

    /// Text may itself contain a JSON tool result or serialized tool arguments.
    pub(crate) fn outgoing_text(&self, text: &str) -> String {
        self.publish(Value::String(text.into())).unwrap_or_else(|_| "[redacted key]".into())
    }

    /// Mask credentials in already assembled display text and retain the source and
    /// replacement byte ranges so callers can carry unaffected formatting across edits.
    pub(crate) fn display_edits(&self, text: &str) -> Option<(String, Vec<(Range<usize>, Range<usize>)>)> {
        let mut hits = self.hits(text, false);
        if hits.is_empty() { return None; }
        hits.sort_unstable_by_key(|hit| hit.start);
        let mut merged: Vec<Range<usize>> = Vec::new();
        for hit in hits {
            if let Some(last) = merged.last_mut().filter(|last| last.end >= hit.start) {
                last.end = last.end.max(hit.end);
            } else {
                merged.push(hit);
            }
        }
        let mask = self.mask(MASKS[0]);
        let mut out = String::new();
        let mut edits = Vec::new();
        let mut end = 0;
        for hit in merged {
            out.push_str(&text[end..hit.start]);
            let start = out.len();
            out.push_str(mask);
            end = hit.end;
            edits.push((hit, start..out.len()));
        }
        out.push_str(&text[end..]);
        if self.contains_key(&out) { return Some((mask.into(), vec![(0..text.len(), 0..mask.len())])); }
        Some((out, edits))
    }

    /// Retain numeric data for the provider boundary to reject during replay.
    pub(super) fn scrub_text(&self, text: &str) -> String {
        let mut value = Value::String(text.into());
        if self.has_keys() { self.scrub(&mut value, &|_| false, true); }
        match value { Value::String(safe) => safe, _ => unreachable!() }
    }

    fn scrub_value(&self, value: &mut Value, secret_field: &impl Fn(&str) -> bool, embedded_json: bool, shape: Shape) -> bool {
        use serde_json::Value;
        match value {
            Value::String(text) => {
                if embedded_json && text.trim_start().starts_with(['{', '[']) {
                    if let Ok(mut nested) = serde_json::from_str(text) {
                        if self.scrub_value(&mut nested, secret_field, false, Shape::Data) {
                            *text = nested.to_string();
                            return true;
                        }
                    }
                }
                let safe = self.outgoing(text);
                let changed = safe != *text;
                *text = safe;
                changed
            }
            Value::Array(values) => values.iter_mut().fold(false, |changed, value| {
                self.scrub_value(value, secret_field, embedded_json, shape) || changed
            }),
            Value::Object(fields) => {
                let before = fields.len();
                fields.retain(|name, _| !secret_field(name));
                let mut changed = fields.len() != before;
                let mut rename = Vec::new();
                for (field, value) in fields.iter_mut() {
                    if !shape.fixed_value(field, value) {
                        changed |= self.scrub_value(value, secret_field, embedded_json, shape.child(field));
                    }
                    if !shape.field(field) && self.contains_key(field) {
                        rename.push((field.clone(), self.outgoing(field)));
                    }
                }
                for (old, safe) in rename {
                    let value = fields.remove(&old).expect("field to redact");
                    // A redacted field must not overwrite another field.
                    fields.entry(safe).or_insert(value);
                    changed = true;
                }
                changed
            }
            _ => false,
        }
    }

    pub fn json_text(&self, text: &str) -> String {
        use serde_json::Value;
        fn scrub(redactor: &Redactor, value: &mut Value) -> bool {
            match value {
                Value::String(text) => {
                    let safe = redactor.text(text);
                    if safe == *text { return false; }
                    *text = safe;
                    true
                }
                Value::Array(values) => values.iter_mut().fold(false, |changed, value| scrub(redactor, value) || changed),
                Value::Object(map) => {
                    let before = map.len();
                    map.retain(|key, _| !redactor.contains_key(key));
                    let dropped = map.len() != before;
                    map.values_mut().fold(dropped, |changed, value| scrub(redactor, value) || changed)
                }
                _ => false,
            }
        }
        if let Ok(mut value) = serde_json::from_str(text) {
            if scrub(self, &mut value) { return self.text(&value.to_string()); }
        }
        self.text(text)
    }
}

/// Return a UTF-8 byte position that leaves every complete redaction marker intact.
pub(super) fn marker_boundary(text: &str, cut: usize) -> usize {
    let mut cut = text.floor_char_boundary(cut.min(text.len()));
    for marker in MASKS {
        let start = text.floor_char_boundary(cut.saturating_sub(marker.len()));
        let end = text.ceil_char_boundary((cut + marker.len()).min(text.len()));
        if let Some((at, _)) = text[start..end].match_indices(marker)
            .find(|(at, _)| start + at < cut && start + at + marker.len() > cut) {
            cut = start + at;
        }
    }
    cut
}

pub(crate) fn safe_prefix(text: &str, max: usize) -> &str {
    let cut = text.char_indices().nth(max).map_or(text.len(), |(at, _)| at);
    &text[..marker_boundary(text, cut)]
}

fn html_entities(source: &str) -> (String, Vec<(Range<usize>, Range<usize>)>) {
    static ENTITY: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let entity = ENTITY.get_or_init(|| regex::Regex::new(r"&(?:#[xX][0-9a-fA-F]+;?|#[0-9]+;?|[a-zA-Z][a-zA-Z0-9]{0,31};)").unwrap());
    let mut decoded = String::with_capacity(source.len());
    let mut spans = Vec::new();
    let mut at = 0;
    for raw in entity.find_iter(source) {
        decoded.push_str(&source[at..raw.start()]);
        let start = decoded.len();
        let value = raw.as_str();
        if let Some(digits) = value.strip_prefix("&#") {
            let (number, radix) = digits.strip_prefix(['x', 'X']).map_or((digits, 10), |hex| (hex, 16));
            let number = number.trim_end_matches(';').trim_start_matches('0');
            decoded.push(u32::from_str_radix(number, radix).ok().and_then(char::from_u32).filter(|ch| *ch != '\0').unwrap_or('\u{fffd}'));
        } else {
            let text = mail_parser::decoders::html::html_to_text(value);
            decoded.push_str(if text.is_empty() { value } else { &text });
        }
        spans.push((start..decoded.len(), raw.range()));
        at = raw.end();
    }
    decoded.push_str(&source[at..]);
    (decoded, spans)
}

fn embedded_data(text: &str) -> Option<Value> {
    let text = text.trim();
    if text.starts_with(['{', '[']) { serde_json::from_str(text).ok() } else { None }
}

#[cfg(test)]
#[test]
fn messages_hide_short_keys_and_long_prefixes_while_models_only_hide_full_keys() {
    let r = Redactor::new(["αβγδεζηθικλμνξοπρστυ", " ollama ", "aba", "", "q"]);
    assert_eq!(r.text("ollama, q, ababa, αβγδεζηθικλμνξοπρσ, αβγδεζηθικλμνξο, βγδεζηθικλμνξοπρσ"),
        "•••, •••, •••, •••, αβγδεζηθικλμνξο, βγδεζηθικλμνξοπρσ");
    assert_eq!(r.model_name("Claude (ollama, αβγδεζηθικλμνξοπρσ)"), "Claude (•••, αβγδεζηθικλμνξοπρσ)");
    assert!(!r.contains_key("αβγδεζηθικλμνξοπρσ"));
    assert!(r.contains_key("claude-ollama"));
}

#[cfg(test)]
#[test]
fn request_redaction_preserves_protocol_tokens_and_field_names() {
    use serde_json::json;
    let redactor = Redactor::new(["i", "sensitive-material"]);
    let mut body = json!({"max_tokens":25, "messages":[
        {"role":"assistant", "content":[{"type":"thinking", "thinking":"Keep i"},
            {"type":"text", "text":"sensitive-material"}]}
    ]});
    redactor.check_protocol(&body).unwrap();
    assert!(redactor.outgoing_body(&mut body));
    assert_eq!(body["max_tokens"], 25);
    assert_eq!(body["messages"][0]["content"][0]["type"], "thinking");
    assert_eq!(body["messages"][0]["content"][0]["thinking"], "Keep [redacted key]");
    assert_eq!(body["messages"][0]["content"][1]["text"], "[redacted key]");
    let mut nested = json!({"arguments": "{\"sensitive-material\": true}"});
    redactor.check_protocol(&nested).unwrap();
    redactor.outgoing_body(&mut nested);
    assert_eq!(nested["arguments"], "{\"[redacted key]\":true}");
    assert!(Redactor::new(["content"]).check_protocol(&body).is_err());
    assert!(Redactor::new(["thinking"]).check_protocol(&body).is_err());
}

#[cfg(test)]
#[test]
fn short_keys_in_data_member_names_are_redacted_without_changing_protocol_fields() {
    use serde_json::json;
    let redactor = Redactor::new(["xy", "id"]);
    let mut body = json!({"messages":[{"role":"assistant","content":[
        {"type":"tool_use","id":"call-1","name":"jmap_request","input":{"account-xy":1, "id":2}},
        {"type":"text","text":"{\"account-xy\":true}"}
    ]}]});
    assert!(redactor.check_protocol(&body).is_err());
    let redactor = Redactor::new(["xy"]);
    redactor.check_protocol(&body).unwrap();
    assert!(redactor.outgoing_body(&mut body));
    assert_eq!(body["messages"][0]["content"][0]["id"], "call-1");
    assert_eq!(body["messages"][0]["content"][0]["input"], json!({"account-[redacted key]":1,"id":2}));
    assert_eq!(body["messages"][0]["content"][1]["text"], "{\"account-[redacted key]\":true}");
}
