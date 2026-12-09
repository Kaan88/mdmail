//! Stalwart's server-side mail rules (`x:MailRule`, v1.2.0+): the rules Outlook (EWS) and
//! Stalwart's WebUI keep, compiled by the server with the vacation response into its read-only
//! `managed` Sieve script. mdmail shows them read-only next to Filters
//! (`stalwart/crates/registry/src/schema/structs.rs:4213-4300@v1.2.4`,
//! `stalwart/crates/jmap/src/registry/mapping/mail_rule.rs:57-81@v1.2.4`). Bulwark 1.22.2 has no
//! view of them; when the server does not offer them the section says so instead of hiding.
use crate::masked::{capability, result, MErr};
use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub position: u64,
    /// "When …" (what it matches), "Then …" (what it does).
    pub when: String,
    pub then: String,
}

/// The keys of a JMAP set (`Map<T>`, `{"value": true}`) or the values of a registry list
/// (`List<T>`, `{"0": …}`); an array is taken as it is.
fn set_keys(v: &Value) -> Vec<String> {
    match v {
        Value::Object(o) => o.keys().cloned().collect(),
        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        _ => vec![],
    }
}

fn list_items(v: &Value) -> Vec<&Value> {
    match v {
        Value::Object(o) => {
            let mut e: Vec<(&String, &Value)> = o.iter().collect();
            e.sort_by_key(|(k, _)| k.parse::<u64>().unwrap_or(u64::MAX));
            e.into_iter().map(|(_, v)| v).collect()
        }
        Value::Array(a) => a.iter().collect(),
        _ => vec![],
    }
}

fn quoted(vals: &[String]) -> String {
    vals.iter().map(|v| format!("\u{201C}{v}\u{201D}")).collect::<Vec<_>>().join(" or ")
}

fn op_word(op: &str) -> &'static str {
    match op { "is" => "is", "domain" => "is from the domain", "matches" => "matches", _ => "contains" }
}

/// One condition in words ("From contains “news”").
pub fn condition_text(c: &Value) -> String {
    let t = c["@type"].as_str().unwrap_or("");
    let vals = set_keys(&c["values"]);
    let test = |what: &str| format!("{what} {} {}", op_word(c["operator"].as_str().unwrap_or("")), quoted(&vals));
    match t {
        "From" => test("From"),
        "To" => test("To"),
        "Cc" => test("Cc"),
        "ToOrCc" => test("To or Cc"),
        "RecipientAddress" => test("Recipient address"),
        "RecipientDetail" => test("Address tag"),
        "Subject" => test("Subject"),
        "Body" => test("Body"),
        "SubjectOrBody" => test("Subject or body"),
        "AttachmentName" => test("Attachment name"),
        "AttachmentType" => test("Attachment type"),
        "Header" => test(&format!("Header {}", c["header"].as_str().unwrap_or(""))),
        "HeaderExists" => format!("Has the header {}", c["header"].as_str().unwrap_or("")),
        "SentToMe" => match c["placement"].as_str().unwrap_or("") {
            "onlyTo" | "OnlyTo" => "Sent only to me".into(),
            "toOrCc" | "ToOrCc" => "Sent to me (To or Cc)".into(),
            "cc" | "Cc" => "I'm in Cc".into(),
            "notTo" | "NotTo" => "I'm not on the To line".into(),
            _ => "Sent to me".into(),
        },
        "SizeOver" => format!("Larger than {} KB", c["kilobytes"].as_u64().unwrap_or(0)),
        "SizeUnder" => format!("Smaller than {} KB", c["kilobytes"].as_u64().unwrap_or(0)),
        "HasAttachment" => "Has an attachment".into(),
        "Importance" => format!("Importance is {}", c["level"].as_str().unwrap_or("")),
        "Sensitivity" => format!("Sensitivity is {}", c["level"].as_str().unwrap_or("")),
        "MessageType" => format!("Is {}", kind_text(c["kind"].as_str().unwrap_or(""))),
        "MailingList" => "From a mailing list".into(),
        "SpamScore" => format!("Spam score at least {}%", c["percent"].as_u64().unwrap_or(0)),
        "ReceivedAfter" => format!("Received after {}", date_text(&c["date"])),
        "ReceivedBefore" => format!("Received before {}", date_text(&c["date"])),
        "Schedule" => "Within a schedule".into(),
        "PrivateEvent" => "A private event".into(),
        "Keyword" => format!("Has the tag {}", quoted(&set_keys(&c["keywords"]))),
        "AnyKeyword" => "Has any tag".into(),
        "Flagged" => "Is flagged".into(),
        "IsAway" => "While I'm away".into(),
        "" => "Unknown condition".into(),
        other => other.to_string(),
    }
}

fn kind_text(k: &str) -> String {
    match k {
        "meetingRequest" => "a meeting request", "meetingResponse" => "a meeting response", "meetingCancellation" => "a meeting cancellation",
        "nonDeliveryReport" => "a non-delivery report", "readReceipt" => "a read receipt", "automaticReply" => "an automatic reply",
        "signed" => "signed", "encrypted" => "encrypted", "automaticForward" => "an automatic forward", "voicemail" => "a voicemail",
        other => return format!("a {other} message"),
    }.to_string()
}

/// A UTC date-time as a local date ("9 Dec 2026"); anything else as it is.
fn date_text(v: &Value) -> String {
    let t = v.as_str().unwrap_or("");
    chrono::DateTime::parse_from_rfc3339(t).map(|d| d.with_timezone(&chrono::Local).format("%-d %b %Y").to_string()).unwrap_or_else(|_| t.to_string())
}

/// The rule's conditions in words: all of, any of, none of.
pub fn conditions_text(c: &Value) -> String {
    let words = |k: &str| list_items(&c[k]).into_iter().map(condition_text).collect::<Vec<_>>();
    let (all, any, none) = (words("matchAll"), words("matchAny"), words("matchNone"));
    let mut parts = vec![];
    if !all.is_empty() { parts.push(all.join(" and ")); }
    if !any.is_empty() { parts.push(if any.len() == 1 { any[0].clone() } else { format!("any of: {}", any.join("; ")) }); }
    if !none.is_empty() { parts.push(format!("not: {}", none.join("; "))); }
    if parts.is_empty() { "All messages".into() } else { parts.join(", and ") }
}

/// The rule's actions in words; `folder` names a mailbox id.
pub fn actions_text(a: &Value, folder: &dyn Fn(&str) -> String) -> String {
    let mut out = vec![];
    let folders = |k: &str| set_keys(&a[k]).iter().map(|id| folder(id)).collect::<Vec<_>>().join(", ");
    if !set_keys(&a["moveTo"]).is_empty() { out.push(format!("Move to {}", folders("moveTo"))); }
    if !set_keys(&a["copyTo"]).is_empty() { out.push(format!("Copy to {}", folders("copyTo"))); }
    let add = set_keys(&a["addKeywords"]);
    for k in &add {
        out.push(match k.as_str() { "$seen" => "Mark as read".into(), "$flagged" => "Flag".into(), _ => format!("Tag {k}") });
    }
    let rem = set_keys(&a["removeKeywords"]);
    for k in &rem {
        out.push(match k.as_str() { "$seen" => "Mark as unread".into(), "$flagged" => "Unflag".into(), _ => format!("Remove tag {k}") });
    }
    if a["clearKeywords"] == true { out.push("Clear tags".into()); }
    if let Some(l) = a["setImportance"].as_str() { out.push(format!("Set importance to {l}")); }
    if a["redirect"].is_object() {
        let to = set_keys(&a["redirect"]["addresses"]).join(", ");
        out.push(if a["redirect"]["keepCopy"] == true { format!("Forward to {to} and keep a copy") } else { format!("Redirect to {to}") });
    }
    if a["reply"].is_object() { out.push("Send an automatic reply".into()); }
    if a["reject"].is_object() { out.push(format!("Reject: {}", a["reject"]["reason"].as_str().unwrap_or(""))); }
    if a["discard"] == true { out.push("Delete".into()); }
    if a["stopProcessing"] == true { out.push("Stop processing more rules".into()); }
    if out.is_empty() { "Keep in Inbox".into() } else { out.join(", ") }
}

/// A record of the answer, in words.
pub fn parse_rule(raw: &Value, folder: &dyn Fn(&str) -> String) -> Result<Rule, MErr> {
    let Some(id) = raw["id"].as_str() else { return Err(MErr::new("invalidResponse", "")) };
    Ok(Rule {
        id: id.into(),
        name: raw["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or("Unnamed rule").to_string(),
        enabled: raw["isEnabled"].as_bool().unwrap_or(true),
        position: raw["position"].as_u64().unwrap_or(u64::MAX),
        when: conditions_text(&raw["conditions"]),
        then: actions_text(&raw["actions"], folder),
    })
}

/// The request: every rule of the account (`ids: null`; the server lists them all from its
/// managed script).
pub fn get_args(account: &str) -> Value {
    json!([["x:MailRule/get", {"accountId": account, "ids": null}, "rules"]])
}

/// The rules of an answer, in the order the server runs them.
pub fn rules_of(resp: &[Value], account: &str, folder: &dyn Fn(&str) -> String) -> Result<Vec<Rule>, MErr> {
    let r = result(resp, "x:MailRule/get", account)?;
    let list = r["list"].as_array().ok_or_else(|| MErr::new("invalidResponse", ""))?;
    let mut out = list.iter().map(|x| parse_rule(x, folder)).collect::<Result<Vec<_>, _>>()?;
    out.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.name.cmp(&b.name)));
    Ok(out)
}

/// Read the account's server rules. `None` when the account has no management capability.
pub fn list(c: &crate::jmap::Client, folder: &dyn Fn(&str) -> String) -> Option<Result<Vec<Rule>, MErr>> {
    let acc = c.account.clone();
    let cap = capability(&c.session, &acc)?;
    let r = c.request_using_status(&["urn:ietf:params:jmap:core", cap], get_args(&acc)).map_err(|(s, e)| MErr::http(s, &e));
    Some(r.and_then(|r| rules_of(&r, &acc, folder)))
}

/// What the section says when it has no rules to show (never a silent hide): the line and its
/// reason. `state` as in `server_settings::Cache::srules_state`.
pub fn why_missing(state: u8, oauth: bool) -> Option<(&'static str, &'static str)> {
    match state {
        2 => Some(("Not allowed", "The server refused to list its mail rules for this sign-in.")),
        3 if oauth => Some(("Not available with this sign-in", "Your browser sign-in does not include the permission server rules need, or the server does not offer them (Stalwart 1.2 or later).")),
        3 => Some(("Not available", "This server does not offer server-side mail rules (Stalwart 1.2 or later).")),
        4 => Some(("Could not load", "Could not read the server rules. Refresh to try again.")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(id: &str) -> String { if id == "b1" { "Newsletters".into() } else { id.into() } }

    #[test]
    fn rules_read_in_words_in_the_servers_order() {
        let resp = vec![json!(["x:MailRule/get", {"accountId": "a", "list": [
            {"id": "r2", "name": "Later", "isEnabled": false, "position": 2, "conditions": {}, "actions": {"discard": true}},
            {"id": "r1", "name": "News", "isEnabled": true, "position": 1,
             "conditions": {"matchAll": {"0": {"@type": "From", "operator": "domain", "values": {"news.example": true}}},
                            "matchAny": {"0": {"@type": "Subject", "operator": "contains", "values": {"weekly": true}}},
                            "matchNone": {"0": {"@type": "HasAttachment"}}},
             "actions": {"moveTo": {"b1": true}, "addKeywords": {"$seen": true}, "stopProcessing": true}},
        ]}, "rules"])];
        let r = rules_of(&resp, "a", &name).unwrap();
        assert_eq!(r.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["r1", "r2"]);
        assert_eq!(r[0].when, "From is from the domain \u{201C}news.example\u{201D}, and Subject contains \u{201C}weekly\u{201D}, and not: Has an attachment");
        assert_eq!(r[0].then, "Move to Newsletters, Mark as read, Stop processing more rules");
        assert!(!r[1].enabled);
        assert_eq!(r[1].when, "All messages");
        assert_eq!(r[1].then, "Delete");
    }

    #[test]
    fn another_accounts_answer_or_an_error_is_refused() {
        let other = vec![json!(["x:MailRule/get", {"accountId": "b", "list": []}, "rules"])];
        assert_eq!(rules_of(&other, "a", &name).unwrap_err().kind, "ownershipMismatch");
        let unk = vec![json!(["error", {"type": "unknownMethod"}, "rules"])];
        assert!(rules_of(&unk, "a", &name).unwrap_err().unavailable());
        let bad = vec![json!(["x:MailRule/get", {"accountId": "a"}, "rules"])];
        assert_eq!(rules_of(&bad, "a", &name).unwrap_err().kind, "invalidResponse");
    }

    #[test]
    fn request_and_missing_reasons() {
        assert_eq!(get_args("a")[0][0], "x:MailRule/get");
        assert!(get_args("a")[0][1]["ids"].is_null());
        assert!(why_missing(1, false).is_none());
        assert_eq!(why_missing(3, false).unwrap().0, "Not available");
        assert_eq!(why_missing(3, true).unwrap().0, "Not available with this sign-in");
        assert_eq!(why_missing(2, false).unwrap().0, "Not allowed");
    }

    #[test]
    fn forward_reply_and_reject() {
        let a = json!({"redirect": {"addresses": {"x@example.test": true}, "keepCopy": true}, "reply": {"textBody": "hi", "days": 1}, "reject": {"reason": "no"}});
        assert_eq!(actions_text(&a, &name), "Forward to x@example.test and keep a copy, Send an automatic reply, Reject: no");
        assert_eq!(actions_text(&json!({}), &name), "Keep in Inbox");
        assert_eq!(condition_text(&json!({"@type": "SentToMe", "placement": "notTo"})), "I'm not on the To line");
        assert_eq!(condition_text(&json!({"@type": "MessageType", "kind": "readReceipt"})), "Is a read receipt");
        assert!(condition_text(&json!({"@type": "ReceivedAfter", "date": "2026-12-09T12:00:00Z"})).ends_with("Dec 2026"));
    }
}
