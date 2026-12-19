//! Assistant compose, draft and send tools (5.7). The approval describes the same prepared
//! envelope and body the tool will use, including automatic reply recipients and identity Bcc.
//!
//! Saving and sending go through the composer's own pipeline (`Client::save_draft`,
//! `Client::send_message_with_draft`): the same draft replacement, undo-send hold, scheduled
//! release, delivery notice and send journal as the Send button. The message is built from the
//! reviewed copy kept in `_prepared`; it is built again before the request and must match.
//! The scheduled-send tools below list, move and cancel held and scheduled sends.
use super::mail::{self, one_message, str_arg, str_list_arg, Login, Target};
use super::{bool_, obj, str_, str_list, Ctx, Outcome, Risk, Tool};
use crate::{compose, jmap, recipients, rte};
use mail_parser::{Encoding, HeaderForm};
use super::attachment::{decode_text, declared_charset};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

const SUBMISSION: &str = "urn:ietf:params:jmap:submission";

pub(super) fn tools() -> Vec<Tool> {
    let mut draft = mail::ref_schema();
    draft["description"] = json!("A draft to revise (its three ids, from Drafts). The new version replaces it instead of adding a second draft. Whatever this call leaves out is kept from the draft: body (with its quote), to, cc, bcc, subject, sender, threading and attachments; what it gives replaces that part (a body replaces the whole body). Sending removes the draft.");
    let params = json!({
        "to": str_list("Recipients. Omit to use the default reply recipients."),
        "cc": str_list(""), "bcc": str_list(""),
        "subject": str_("Subject (replies and forwards get one automatically)."),
        "body": str_("The text you write. The original is quoted automatically. With draftId, omit it to keep the draft's body."),
        "bodyFormat": {"type": "string", "enum": ["text", "markdown"],
            "description": "text (default): plain text. markdown: **bold**, *italic*, ~~strike~~, `code`, # headings, lists, > quotes, tables and [links](https://…) become a formatted (HTML) message, as if formatted in the composer."},
        "from": str_("Sending address or identity id from list_accounts. Omit for the default identity."),
        "replyTo": mail::ref_schema(), "replyAll": bool_(""), "forward": mail::ref_schema(),
        "draftId": draft,
        "attachFromMessages": {"type": "array", "description": "Attach attachments of existing messages of the sending login. The assistant cannot check PDF, Office or archive files, so save_draft and send_message refuse those: use open_compose for them.",
            "items": {"type": "object", "properties": {
                "message": mail::ref_schema(),
                "name": str_("The attachment's file name or part id, as read_message lists it.")
            }, "required": ["message", "name"]}},
        "attachFromFiles": str_list("Attach files from the Files area: each file's id (its FileNode id, or account|id for a file of another account of the login). Folders cannot be attached; PDF, Office and archive files only with open_compose."),
        "priority": {"type": "string", "enum": ["high", "normal", "low"], "description": "Importance. Default normal."},
        "readReceipt": bool_("Ask the recipients for a read receipt."),
        "deliveryNotice": bool_("Ask the server for a delivery notification (DSN). Only sent when the server offers it."),
        "tags": str_list("Tag names or keys (list_tags) to put on the message: the draft and the sent copy.")
    });
    let mut send_params = params.clone();
    send_params["sendAt"] = str_("Send later instead of now: an ISO 8601 date and time, e.g. 2026-12-19T09:00 (the user's local time) or with an offset. The server must allow delayed sending.");
    let when = str_("The new send time: an ISO 8601 date and time, e.g. 2026-12-19T09:00 (the user's local time) or with an offset.");
    vec![
        Tool {
            name: "open_compose", risk: Risk::Change,
            description: "Open a new message, reply or forward in the composer for the user to review. Prefer this unless the user clearly asked to send. It can attach files, revise a draft (draftId) and set the composer's options.",
            parameters: obj(params.clone(), &[]), describe: Some(describe_open), details: None,
            confirm_label: None, run: Some(open), timeout_ms: None,
        },
        Tool {
            name: "save_draft", risk: Risk::Change,
            description: "Write a message, reply or forward and save it to Drafts without sending. With draftId it replaces that draft instead of adding a second one.",
            parameters: obj(params, &[]), describe: Some(describe_draft), details: Some(details),
            confirm_label: None, run: Some(save), timeout_ms: Some(60_000),
        },
        Tool {
            name: "send_message", risk: Risk::Confirm,
            description: "Send an email (new, reply or forward) or a draft (draftId). body is required unless draftId is given. The user always reviews the full message and must click Send. Only when explicitly asked to send. It is held for the user's undo-send delay like the Send button; with sendAt it is scheduled instead (list_scheduled, reschedule_message and cancel_scheduled manage it). After an unconfirmed send don't retry on your own: ask the user to check Sent.",
            parameters: obj(send_params, &[]), describe: Some(describe_send), details: Some(details),
            confirm_label: Some(|a| Some(if a["_prepared"]["sendAt"].is_i64() { "Schedule email" } else { "Send email" }.into())),
            run: Some(send), timeout_ms: Some(180_000),
        },
        Tool {
            name: "list_scheduled", risk: Risk::Read,
            description: "List the user's scheduled sends and sends still held for the undo-send delay: each message's ids, subject, recipients and send time.",
            parameters: obj(json!({"account": str_("Login id (list_accounts) to limit the list to. Omit for every login.")}), &[]),
            describe: None, details: None, confirm_label: None, run: Some(list_scheduled), timeout_ms: None,
        },
        Tool {
            name: "reschedule_message", risk: Risk::Confirm,
            description: "Move a scheduled send (from list_scheduled) to another time. The user is always asked first.",
            parameters: obj(json!({"id": mail::ref_schema(), "sendAt": when}), &["id", "sendAt"]),
            describe: Some(describe_reschedule), details: None,
            confirm_label: Some(|_| Some("Reschedule".into())), run: Some(reschedule), timeout_ms: Some(90_000),
        },
        Tool {
            name: "cancel_scheduled", risk: Risk::Confirm,
            description: "Cancel a scheduled or held send (from list_scheduled): the message goes back to Drafts. The user is always asked first.",
            parameters: obj(json!({"id": mail::ref_schema()}), &["id"]),
            describe: Some(describe_cancel), details: None,
            confirm_label: Some(|_| Some("Cancel send".into())), run: Some(cancel), timeout_ms: None,
        },
    ]
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Intent { Open, Draft, Send }

fn describe_open(a: &mut Value, ctx: &Ctx) -> Result<String, String> { prepare(a, ctx, Intent::Open) }
fn describe_draft(a: &mut Value, ctx: &Ctx) -> Result<String, String> { prepare(a, ctx, Intent::Draft) }
fn describe_send(a: &mut Value, ctx: &Ctx) -> Result<String, String> { prepare(a, ctx, Intent::Send) }

fn identities(t: &Target, ctx: &Ctx) -> Result<Vec<Value>, String> {
    t.send(ctx, false, || t.client.identities())
}

fn identity<'a>(list: &'a [Value], from: &str) -> Option<&'a Value> {
    if from.is_empty() {
        return list.first();
    }
    list.iter().find(|i| i["id"] == from || str_arg(i, "email").eq_ignore_ascii_case(from))
}

fn primary(login: &Arc<Login>, ctx: &Ctx) -> Result<Target, String> {
    mail::target_of(&*ctx.mail, &login.id, &login.client.account)
}

/// The sending account and identity. `anchor`: the answered or forwarded message, else the
/// draft being revised; the message is written in its account.
fn sender(from: &str, ctx: &Ctx, anchor: Option<&mail::MessageId>) -> Result<(Target, Vec<Value>, Value), String> {
    if let Some(msg) = anchor {
        let t = mail::resolve(&*ctx.mail, msg.message())?;
        // The current composer cannot save or submit from a shared mail account.
        if t.client.account_for(SUBMISSION) != t.account
            || t.client.session["accounts"][&t.account]["isReadOnly"] == true {
            return Err("This message belongs to an account that cannot compose mail.".into());
        }
        let ids = identities(&t, ctx)?;
        let i = identity(&ids, from).cloned().ok_or_else(|| no_identity(from))?;
        return Ok((t, ids, i));
    }
    for login in ctx.mail.logins() {
        let t = primary(&login, ctx)?;
        let ids = identities(&t, ctx)?;
        if let Some(i) = identity(&ids, from).cloned() {
            return Ok((t, ids, i));
        }
        if from.is_empty() { break; }
    }
    Err(no_identity(from))
}

fn no_identity(from: &str) -> String {
    if from.is_empty() { "No sending identity on this account.".into() }
    else { format!("No identity with the address {from}. Use list_accounts.") }
}

pub(crate) const OUTGOING_KEY: &str =
    "This message contains one of your AI keys. Open it in the composer to send it yourself.";

pub(crate) const UNREADABLE_ATTACHMENT: &str =
    "This attachment is too large or unreadable for the assistant to check. Open it in the composer to send it yourself.";

/// Refuse a message that carries one of the AI keys, in its text, headers or any attachment.
/// `parts`: where each attached blob lives (`account`) and its source charset, by blob id.
fn check_outgoing(ctx: &Ctx, t: &Target, email: &Value, extra: &[String], parts: &[Value], details: Option<&str>, links: Option<&str>) -> Result<(), String> {
    let redactor = ctx.settings.provider_redactor();
    let blocked = |reason: &str| {
        ctx.host.refuse(reason);
        reason.to_owned()
    };
    if redactor.contains_in_json(email) || redactor.contains_in_json(&json!(extra))
        || details.into_iter().chain(links).any(|text| redactor.outgoing_text(text) != text) {
        return Err(blocked(OUTGOING_KEY));
    }

    let mut queue = vec![&email["bodyStructure"]];
    while let Some(part) = queue.pop() {
        if let Some(children) = part["subParts"].as_array() { queue.extend(children); }
        let Some(blob) = part["blobId"].as_str() else { continue; };
        let mime = str_arg(part, "type");
        let name = str_arg(part, "name");
        let sources = || parts.iter().filter(|source| source["blobId"] == *blob);
        // Email/get supplies charset separately for forwarded and inline blobs.
        let charsets = sources().filter_map(|source| source["charset"].as_str());
        let account = sources().find_map(|source| source["account"].as_str()).unwrap_or(&t.account);
        let bytes = t.send(ctx, false, || t.client.download_capped(account, blob, mime, super::jmap::BLOB_INSPECT_LIMIT))
            .map_err(|_| blocked(UNREADABLE_ATTACHMENT))?;
        if attachment_has_key(&redactor, &bytes, mime, name, charsets).map_err(|()| blocked(UNREADABLE_ATTACHMENT))? {
            return Err(blocked(OUTGOING_KEY));
        }
    }
    Ok(())
}

fn attachment_has_key<'a>(redactor: &crate::assistant::redact::Redactor, bytes: &[u8], mime: &str, name: &str,
    source_charsets: impl Iterator<Item = &'a str>) -> Result<bool, ()> {
    if uninspectable(bytes, mime, name) { return Err(()); }
    let mime_header = HeaderForm::ContentType.parse(mime.as_bytes());
    let content_type = mime_header.value().as_content_type();
    let html = content_type.is_some_and(|ct| ct.ctype() == "text" && ct.subtype() == Some("html"))
        || name.to_ascii_lowercase().ends_with(".html");
    let has_key = |text: &str| redactor.contains_in_json(&Value::String(text.into()));
    let has_text = |text: &str, html: bool| {
        has_key(text) || (html && has_key(&mail_parser::decoders::html::html_to_text(text)))
    };
    let has_bytes = |bytes: &[u8], html| {
        if redactor.contains_key_bytes(bytes) { return true; }
        decode_text(bytes, None).is_ok_and(|(text, _)| has_text(&text, html))
    };
    let mime_charset = declared_charset(mime);
    let charsets: Vec<_> = source_charsets.map(str::trim).filter(|label| !label.is_empty()).map(str::to_owned)
        .chain(mime_charset).collect();
    let mut readable = vec![false; charsets.len()];
    let mut inspect = |variant: &[u8]| {
        if has_bytes(variant, html) { return true; }
        for (charset, readable) in charsets.iter().zip(&mut readable) {
            if let Ok((text, malformed)) = decode_text(variant, Some(charset)) {
                if has_text(&text, html) { return true; }
                *readable |= !malformed;
            }
        }
        false
    };
    if inspect(bytes) { return Ok(true); }
    // The JMAP blob normally contains decoded bytes. Also inspect standalone MIME
    // transfer encodings, including folding and quoted-printable soft breaks.
    if bytes.iter().all(|byte| byte.is_ascii_alphanumeric() || b"+/= \t\r\n".contains(byte)) {
        let (decoded, malformed) = Encoding::Base64.decode_checked(bytes);
        if !malformed {
            if uninspectable(&decoded, "", "") { return Err(()); }
            if inspect(&decoded) { return Ok(true); }
        }
    }
    if bytes.contains(&b'=') {
        let decoded = Encoding::QuotedPrintable.decode(bytes);
        if uninspectable(&decoded, "", "") { return Err(()); }
        if inspect(&decoded) { return Ok(true); }
    }

    // A mislabeled attachment can contain a complete MIME entity with its own encoding.
    let is_message = mime.trim().to_ascii_lowercase().starts_with("message/") || name.to_ascii_lowercase().ends_with(".eml");
    let has_mime_headers = bytes.split(|byte| *byte == b'\n').take_while(|line| !line.is_empty() && *line != b"\r")
        .any(|line| [b"content-type:".as_slice(), b"content-transfer-encoding:", b"mime-version:"].iter()
            .any(|header| line.get(..header.len()).is_some_and(|name| name.eq_ignore_ascii_case(header))));
    if is_message || has_mime_headers {
        let message = mail_parser::MessageParser::new().parse(bytes).ok_or(())?;
        for part in message.parts() {
            if part.headers().into_iter().any(|header| {
                let decoded = header.parse_as(HeaderForm::Text);
                decoded.value().as_text().is_some_and(has_key)
            }) { return Ok(true); }
            if part.has_problems() { return Err(()); }
            if part.is_multipart() || part.is_message() { continue; }
            let (decoded, problems) = part.decoded_checked();
            let mime = part.content_type().map(|ct| format!("{}/{}", ct.ctype(), ct.subtype().unwrap_or("")));
            if uninspectable(&decoded, mime.as_deref().unwrap_or(""), part.attachment_name().unwrap_or("")) { return Err(()); }
            let html = part.is_content_type("text", "html");
            if has_bytes(&decoded, html) { return Ok(true); }
            if !problems.is_empty() { return Err(()); }
            if let Some(label) = part.content_type().filter(|ct| ct.ctype() == "text").and_then(|ct| ct.attribute("charset")) {
                let (text, malformed) = decode_text(&decoded, Some(label))?;
                if has_text(&text, html) { return Ok(true); }
                if malformed { return Err(()); }
            }
        }
    }
    if readable.into_iter().all(|valid| valid) { Ok(false) } else { Err(()) }
}

fn uninspectable(bytes: &[u8], mime: &str, name: &str) -> bool {
    let mime = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let ext = name.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase());
    matches!(mime.as_str(), "application/pdf" | "application/zip" | "application/x-zip-compressed" | "application/msword"
        | "application/rtf" | "text/rtf")
        || mime.starts_with("application/vnd.openxmlformats-officedocument.") || mime.starts_with("application/vnd.ms-")
        || mime.starts_with("application/vnd.oasis.opendocument.")
        || ext.as_deref().is_some_and(|ext| matches!(ext, "zip" | "pdf" | "doc" | "docx" | "docm" | "dot" | "dotx" | "dotm"
            | "xls" | "xlsx" | "xlsm" | "xlsb" | "xlt" | "xltx" | "xltm" | "ppt" | "pptx" | "pptm" | "pps" | "ppsx" | "ppsm"
            | "pot" | "potx" | "potm" | "rtf" | "odt" | "ods" | "odp"))
        || [b"PK\x03\x04".as_slice(), b"PK\x05\x06", b"PK\x07\x08", b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1"]
            .iter().any(|magic| bytes.starts_with(magic))
        || bytes.get(..bytes.len().min(1024)).is_some_and(|prefix| prefix.windows(5).any(|w| w == b"%PDF-"))
}

/// One optional message reference argument.
fn message_arg(a: &Value, key: &str) -> Result<Option<mail::MessageId>, String> {
    if a[key].is_null() { return Ok(None); }
    one_message(a, key).map(Some).map_err(|_| format!("Give {key} as a message's id, account and login."))
}

/// The draft `id` being revised: its folders, keywords, sender, recipients, body, threading and
/// attachments.
fn read_draft(t: &Target, ctx: &Ctx, id: &str) -> Result<Value, String> {
    let list = t.mail_content(ctx, json!({"ids": [id], "fetchTextBodyValues": true, "fetchHTMLBodyValues": true,
        "properties": ["id", "keywords", "subject", "from", "to", "cc", "bcc", "inReplyTo", "references",
            "attachments", "textBody", "htmlBody", "bodyValues", "headers"]}))?;
    let draft = list.into_iter().find(|m| m["id"] == id)
        .ok_or_else(|| format!("No draft {id} in account {}. Use search_mail to find it again.", t.account))?;
    if draft["keywords"]["$draft"] != true { return Err("That message is not a draft. Give a message from Drafts.".into()); }
    Ok(draft)
}

/// A message part's body text: the values of its `textBody` or `htmlBody` parts, joined.
fn body_of(m: &Value, key: &str) -> Option<String> {
    let parts: Vec<&str> = m[key].as_array()?.iter().filter_map(|part| part["partId"].as_str())
        .filter_map(|id| m["bodyValues"][id]["value"].as_str()).collect();
    (!parts.is_empty()).then(|| parts.concat())
}

/// The draft's own recipients of one field, as the composer writes them.
fn draft_recipients(m: &Value, key: &str) -> String {
    m[key].as_array().into_iter().flatten().filter_map(|a| {
        let email = a["email"].as_str()?.trim();
        Some(compose::format_recipient(a["name"].as_str().unwrap_or("").trim(), email))
    }).collect::<Vec<_>>().join(", ")
}

/// A part to attach: its blob, the account it is in now, its source charset and where it comes
/// from, as the card says.
fn part_json(a: &jmap::Attachment, account: &str, charset: Option<&str>, origin: &str) -> Value {
    json!({"blobId": a.blob_id, "name": a.name, "type": a.mime, "size": a.size, "account": account, "charset": charset, "origin": origin})
}

fn attachment_of(v: &Value) -> jmap::Attachment {
    jmap::Attachment {
        blob_id: str_arg(v, "blobId").to_owned(),
        name: v["name"].as_str().unwrap_or("attachment").to_owned(),
        mime: v["type"].as_str().filter(|s| !s.is_empty()).unwrap_or("application/octet-stream").to_owned(),
        size: v["size"].as_u64().unwrap_or(0) as usize,
    }
}

/// One Files node of `account` by id.
fn file_node(t: &Target, ctx: &Ctx, account: &str, id: &str) -> Result<Option<Value>, String> {
    let replies = t.send(ctx, false, || t.client.call(json!([["FileNode/get",
        {"accountId": account, "ids": [id], "properties": crate::files::PROPS}, "f"]])))?;
    Ok(replies.iter().find(|r| r[0] == "FileNode/get").and_then(|r| r[1]["list"].as_array())
        .and_then(|list| list.iter().find(|n| n["id"] == id)).cloned())
}

/// The attachments the call names: parts of messages of the sending login, and Files nodes.
/// Each is read, never copied, here: a blob of another account is copied after approval.
fn named_attachments(a: &Value, t: &Target, ctx: &Ctx) -> Result<Vec<Value>, String> {
    let mut parts = Vec::new();
    let entries = match &a["attachFromMessages"] {
        Value::Null => Vec::new(),
        Value::Array(list) => list.clone(),
        _ => return Err("Give attachFromMessages as a list of {message, name}.".into()),
    };
    for entry in &entries {
        let message = one_message(entry, "message").map_err(|_| "Each attachment needs its message's id, account and login.".to_string())?;
        let name = str_arg(entry, "name");
        if name.is_empty() { return Err("Give each attachment's file name or part id.".into()); }
        if message.login != t.login {
            return Err("Attachments can only come from messages of the sending login.".into());
        }
        let source = mail::resolve(&*ctx.mail, message.message())?;
        // read as the mail tools read mail, so the message's phishing verdict is recorded
        let list = source.mail_content(ctx, json!({"ids": [message.id], "properties": ["id", "attachments", "subject", "from"]}))?;
        let found = list.into_iter().find(|m| m["id"] == message.id)
            .ok_or_else(|| mail::gone(message.message()))?;
        let atts = found["attachments"].as_array().cloned().unwrap_or_default();
        let want = name.to_lowercase();
        let att = atts.iter().find(|x| x["partId"].as_str() == Some(name))
            .or_else(|| atts.iter().find(|x| x["name"].as_str() == Some(name)))
            .or_else(|| atts.iter().find(|x| x["name"].as_str().is_some_and(|n| n.to_lowercase().contains(&want))))
            .filter(|x| x["blobId"].is_string());
        let Some(att) = att else {
            let names: Vec<&str> = atts.iter().filter_map(|x| x["name"].as_str()).collect();
            return Err(format!("No attachment \"{name}\". It has: {}.", if names.is_empty() { "none".into() } else { names.join(", ") }));
        };
        let subject = shown_subject(found["subject"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or("(no subject)"));
        let sender = crate::assistant::context::addresses(&found["from"]).join(", ");
        let origin = if sender.is_empty() { format!("from the message “{subject}”") } else { format!("from the message “{subject}” by {sender}") };
        parts.push(part_json(&attachment_of(att), &source.account, att["charset"].as_str(), &origin));
    }
    let files = match &a["attachFromFiles"] {
        Value::Null => Vec::new(),
        Value::Array(list) if list.iter().all(Value::is_string) => str_list_arg(a, "attachFromFiles"),
        _ => return Err("Give attachFromFiles as a list of file ids.".into()),
    };
    if !files.is_empty() && !t.client.has(crate::files::CAP) { return Err("This server has no file storage.".into()); }
    for key in files {
        let (account, id) = match key.split_once('|') {
            Some((account, id)) => (account.to_owned(), id.to_owned()),
            None => (t.client.personal_account_for(crate::files::CAP).ok_or("This login has no personal file storage.")?, key.clone()),
        };
        if !t.client.cached_account_supports(crate::files::CAP, &account) {
            return Err(format!("No file {key} in this login's file storage."));
        }
        let node = file_node(t, ctx, &account, &id)?.ok_or_else(|| format!("No file {key} in Files."))?;
        let name = node["name"].as_str().unwrap_or("file").to_owned();
        if crate::files::is_dir(&node) || !node["blobId"].is_string() {
            return Err(format!("{name} is a folder; attach the files in it."));
        }
        // The folder path, for the card; mdmail's own sync file and the trash are not attachable.
        let mut path = vec![name.clone()];
        let mut parent = node["parentId"].as_str().filter(|p| !p.is_empty()).map(str::to_owned);
        if parent.is_none() && name == crate::device_sync::FILE_NAME {
            return Err(format!("{name} is mdmail's own settings file and cannot be attached."));
        }
        let mut depth = 0;
        while let Some(id) = parent {
            depth += 1;
            let folder = (depth <= 32).then(|| file_node(t, ctx, &account, &id)).transpose()?.flatten()
                .ok_or_else(|| format!("Could not read the folder of {name} in Files."))?;
            let folder_name = folder["name"].as_str().unwrap_or("").to_owned();
            parent = folder["parentId"].as_str().filter(|p| !p.is_empty()).map(str::to_owned);
            if parent.is_none() && folder_name == crate::files::TRASH_NAME {
                return Err(format!("{name} is in the Files trash and cannot be attached."));
            }
            path.push(folder_name);
        }
        path.reverse();
        let att = jmap::Attachment {
            blob_id: str_arg(&node, "blobId").to_owned(),
            name,
            mime: crate::files::mime(&node),
            size: node["size"].as_u64().unwrap_or(0) as usize,
        };
        parts.push(part_json(&att, &account, None, &format!("from Files: /{}", path.join("/"))));
    }
    Ok(parts)
}

/// The message's tags as keywords: each name or key resolved to a tag of the login.
fn tag_keywords(a: &Value, t: &Target, ctx: &Ctx) -> Result<Vec<(String, String)>, String> {
    if !a["tags"].is_null() && !a["tags"].as_array().is_some_and(|list| list.iter().all(Value::is_string)) {
        return Err("Give tags as a list of tag names or keys.".into());
    }
    let names = str_list_arg(a, "tags");
    if names.is_empty() { return Ok(Vec::new()); }
    let tags = ctx.mail.tags_for(&t.login);
    names.iter().map(|name| tags.iter()
        .find(|tag| tag.id.eq_ignore_ascii_case(name) || tag.label.to_lowercase() == name.to_lowercase())
        .map(|tag| (format!("$label:{}", tag.id), tag.label.clone()))
        .ok_or_else(|| format!("No tag called \"{name}\". Use list_tags or create_tag."))).collect()
}

/// `sendAt`: an RFC 3339 time, or a date and time without an offset in the user's zone (Unix ms).
pub(super) fn parse_when(text: &str) -> Result<i64, String> { parse_when_in(text, &chrono::Local) }

/// [`parse_when`] with the user's zone as a parameter. Seconds are optional, `T` or a space
/// separates date and time, and `Z`, `+03:00` or `+0300` give an offset. A local time that
/// does not exist (a daylight-saving gap) is refused rather than moved.
fn parse_when_in<Z: chrono::TimeZone>(text: &str, zone: &Z) -> Result<i64, String> {
    let mut text = text.trim().replacen(' ', "T", 1);
    if text.ends_with(['Z', 'z']) { text.pop(); text.push_str("+00:00"); }
    if let Ok(at) = chrono::DateTime::parse_from_rfc3339(&text) { return Ok(at.timestamp_millis()); }
    for format in ["%Y-%m-%dT%H:%M:%S%:z", "%Y-%m-%dT%H:%M%:z", "%Y-%m-%dT%H:%M:%S%z", "%Y-%m-%dT%H:%M%z"] {
        if let Ok(at) = chrono::DateTime::parse_from_str(&text, format) { return Ok(at.timestamp_millis()); }
    }
    for format in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M"] {
        if let Ok(at) = chrono::NaiveDateTime::parse_from_str(&text, format) {
            return zone.from_local_datetime(&at).earliest().map(|at| at.timestamp_millis())
                .ok_or_else(|| "That time does not exist in the user's time zone (a daylight-saving change). Pick another time.".into());
        }
    }
    Err("Give the send time as an ISO date and time, e.g. 2026-12-19T09:00.".into())
}

/// A time as the cards show it: in the user's zone, with the zone's offset.
fn when_label(ms: i64) -> String {
    let Some(at) = chrono::DateTime::from_timestamp_millis(ms).map(|d| d.with_timezone(&chrono::Local)) else { return String::new(); };
    let shown = crate::cal_fmt::DateFmt { h12: crate::settings::h12(), ..crate::cal_fmt::DateFmt::current() }
        .stamp(at.naive_local(), false, true);
    format!("{shown} (your time, UTC{})", at.format("%:z"))
}

/// The undo-send delay the Send button holds a message for (Settings > Composing).
fn undo_delay() -> u64 {
    crate::settings::int_pref("sendDelaySeconds", 5).max(0) as u64
}

/// Whether a draft has an HTML body (MIME types are case-insensitive).
fn html_draft(m: &Value) -> bool {
    m["htmlBody"].as_array().into_iter().flatten()
        .any(|p| p["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("text/html")))
}

fn prepare(a: &mut Value, ctx: &Ctx, intent: Intent) -> Result<String, String> {
    use compose::ComposeKind as Kind;
    let markdown = match str_arg(a, "bodyFormat") {
        "" | "text" => false,
        "markdown" => true,
        _ => return Err("Give bodyFormat as text or markdown.".into()),
    };
    let priority: Option<i8> = match str_arg(a, "priority") {
        "" => None,
        "normal" => Some(0),
        "high" => Some(1),
        "low" => Some(-1),
        _ => return Err("Give priority as high, normal or low.".into()),
    };
    let (kind, thread, label) = if !a["replyTo"].is_null() {
        let all = a["replyAll"].as_bool() == Some(true);
        (if all { Kind::ReplyAll } else { Kind::Reply }, Some(one_message(a, "replyTo")?),
            if all { "reply to all" } else { "reply" })
    } else if !a["forward"].is_null() {
        (Kind::Forward, Some(one_message(a, "forward")?), "forward")
    } else {
        (Kind::New, None, "new message")
    };
    let draft_id = message_arg(a, "draftId")?;
    if intent == Intent::Send && !a["body"].is_string() && draft_id.is_none() {
        return Err("Give the text to send.".into());
    }
    // A revised draft keeps what the call does not give: its sender, recipients, subject,
    // body, threading and attachments.
    let old_draft = match &draft_id {
        Some(id) => {
            let t = mail::resolve(&*ctx.mail, id.message())?;
            Some(read_draft(&t, ctx, &id.id)?)
        }
        None => None,
    };
    let from = match str_arg(a, "from") {
        "" => old_draft.as_ref().map(|d| str_arg(&d["from"][0], "email").to_owned()).unwrap_or_default(),
        from => from.to_owned(),
    };
    let anchor = thread.as_ref().or(draft_id.as_ref());
    let (t, ids, mut ident) = match sender(&from, ctx, anchor) {
        // the draft's sender may be gone: fall back to the default identity
        Err(_) if str_arg(a, "from").is_empty() && old_draft.is_some() => sender("", ctx, anchor)?,
        other => other?,
    };
    if let Some(id) = &draft_id {
        if id.login != t.login || id.account != t.account {
            return Err("The draft is in another account than the message being answered. Give a draft of that account.".into());
        }
    }
    let original = thread.as_ref().map(|m| t.email_body(ctx, &m.id)).transpose()?;
    let mine: Vec<String> = ids.iter().filter_map(|i| i["email"].as_str().map(str::to_owned)).collect();
    let body = str_arg(a, "body");
    let given_body = a["body"].is_string() && !body.is_empty();
    // A revision without a new body reopens the draft the way the composer does (`start_draft`):
    // its formatting, quote, inline images, signature and attachments come back as they were.
    let draft_full = match &draft_id {
        Some(id) if !given_body => {
            let mut m = t.send(ctx, false, || t.client.email_full(&id.id, false))?;
            m["__draftAccount"] = json!(t.account);
            compose::require_complete_body(&m)?;
            if !compose::composer_draft(&m) {
                return Err("This draft has content the composer cannot edit as it is. Give the whole new body, or ask the user to open the draft.".into());
            }
            Some(m)
        }
        _ => None,
    };

    // These editor states are thread-local. The tool's prepare worker starts with a fresh
    // editor, so this reuses normal quoting, reply-all and attachment handling without
    // changing whatever the user has open on the UI thread.
    let defaults = match &draft_full {
        Some(m) => compose::start_draft(m).0,
        None => compose::start_for_login(kind, original.as_ref(), &t.client.username, &mine, t.client.login_key()),
    };
    let mut body_html = None;
    let mut draft_rich = false;
    let mut kept = Vec::new();
    let mut changed = Vec::new();
    if given_body {
        let mut doc = rte::doc();
        let mut blocks = if markdown {
            let html = markdown_html(body);
            let blocks = rte::html::import(&html);
            body_html = Some(html);
            blocks
        } else {
            rte::html::import_text(body)
        };
        if original.is_some() {
            blocks.append(&mut doc.blocks);
        }
        rte::set_doc(rte::model::Doc { blocks });
        if old_draft.is_some() { changed.push("body"); }
    } else if let Some(m) = &draft_full {
        // `start_draft` put the draft's own body in the editor, its quote included
        draft_rich = html_draft(m);
        kept.push("body");
    }
    let recipient = |key: &str, default: String| -> Result<String, String> {
        if a.get(key).is_none() || (key == "to" && thread.is_some() && a[key].as_array().is_some_and(Vec::is_empty)) {
            return Ok(match (&old_draft, &draft_full) { (Some(_), Some(_)) | (None, _) => default, (Some(old), None) => draft_recipients(old, key) });
        }
        let entries = a[key].as_array().ok_or_else(|| format!("Give {key} as an array of email addresses."))?;
        if entries.iter().any(|v| !v.is_string()) {
            return Err(format!("Give {key} as an array of email addresses."));
        }
        let text = str_list_arg(a, key).join(", ");
        if !recipients::invalid_addresses(&recipients::parse_list(&text)).is_empty() {
            return Err(format!("Check the email addresses in {key}."));
        }
        Ok(text)
    };
    if old_draft.is_some() {
        for (key, label) in [("to", "To"), ("cc", "Cc"), ("bcc", "Bcc"), ("subject", "subject")] {
            if a.get(key).is_none() { kept.push(label) } else { changed.push(label) }
        }
    }
    let fields = compose::Fields {
        to: recipient("to", defaults.to)?, cc: recipient("cc", defaults.cc)?,
        bcc: recipient("bcc", defaults.bcc)?,
        subject: a["subject"].as_str()
            .or_else(|| old_draft.as_ref().and_then(|d| d["subject"].as_str()))
            .unwrap_or(&defaults.subject).to_owned(),
        // a reopened draft goes out as the composer would send it: "Plain text only" (pinned by
        // `start_draft`) makes it plain text, its inline pictures ordinary attachments
        plain: if draft_full.is_some() { !draft_rich || compose::plain_text_only() } else { original.is_none() && !markdown },
        // a revised draft keeps its classification and its note about missing attachments
        classification: old_draft.as_ref().and_then(crate::classification::Label::from_draft),
        missing_attachments: old_draft.as_ref().and_then(compose::missing_mark),
        missing_files: old_draft.as_ref().map(compose::missing_files).unwrap_or_default(),
        ..Default::default()
    };
    if a["from"].as_str().is_none_or(|v| v.trim().is_empty()) && thread.is_some() && old_draft.is_none() {
        if let Some((i, _)) = compose::resolve_reply_identity(&ids, &defaults.reply, false, "") {
            ident = ids[i].clone();
        }
    }
    let mut message = compose::outgoing(&fields);
    message.from = str_arg(&ident, "email").to_owned();
    message.identity_id = ident["id"].as_str().map(str::to_owned);
    if message.identity_id.is_none() { return Err(no_identity(&message.from)); }
    // the assistant's message goes out with the blobs it showed, never swapped afterwards
    message.reviewed_blobs = true;

    // What the composer's menus set: importance, receipts and tags. A revised draft keeps its own
    // unless the call sets them.
    let mut tags = tag_keywords(a, &t, ctx)?;
    let draft_headers = old_draft.as_ref().map(|old| old["headers"].as_array().cloned().unwrap_or_default());
    message.priority = priority.unwrap_or_else(|| old_draft.as_ref().map_or(0, compose::draft_priority));
    message.read_receipt = match a["readReceipt"].as_bool() {
        Some(on) => on,
        None => draft_headers.as_ref().is_some_and(|h| crate::reader::header(h, "Disposition-Notification-To").is_some()),
    };
    message.request_dsn = a["deliveryNotice"] == true;
    if a["tags"].is_null() {
        if let Some(old) = &old_draft {
            let defs = ctx.mail.tags_for(&t.login);
            for key in old["keywords"].as_object().into_iter().flat_map(|k| k.keys()).filter_map(|k| k.strip_prefix("$label:")) {
                let label = defs.iter().find(|d| d.id == key).map_or_else(|| key.to_owned(), |d| d.label.clone());
                tags.push((format!("$label:{key}"), label));
            }
        }
    }
    for (keyword, _) in &tags {
        if !message.keywords.contains(keyword) { message.keywords.push(keyword.clone()); }
    }
    if old_draft.is_some() {
        if priority.is_none() && message.priority != 0 { kept.push("priority"); }
        if a["tags"].is_null() && !tags.is_empty() { kept.push("tags"); }
    }
    // The revised draft: replaced on save, removed by the send; its attachments stay.
    let mut parts: Vec<Value> = Vec::new();
    let mut kept_parts: Vec<Value> = Vec::new();
    if let (Some(id), Some(old)) = (&draft_id, &old_draft) {
        message.replaces_draft = Some(id.id.clone());
        if message.in_reply_to.is_empty() {
            message.in_reply_to = serde_json::from_value(old["inReplyTo"].clone()).unwrap_or_default();
            message.references = serde_json::from_value(old["references"].clone()).unwrap_or_default();
        }
        if draft_full.is_some() {
            // reopened as the composer does: its attachments and inline images are in `message`
            if let Some(thread) = &thread {
                message.answering = Some(thread.id.clone());
                message.forwarding = matches!(kind, Kind::Forward);
            }
            for attachment in &message.attachments {
                kept_parts.push(part_json(attachment, &t.account, None, "kept from the draft"));
            }
        } else {
            for part in old["attachments"].as_array().into_iter().flatten() {
                if part["blobId"].is_string() && (part["cid"].is_null() || part["disposition"] == "attachment") {
                    parts.push(part_json(&attachment_of(part), &t.account, part["charset"].as_str(), "kept from the draft"));
                }
            }
        }
    }
    for part in parts.iter_mut().chain(kept_parts.iter_mut()) {
        if let Some(source) = old_draft.as_ref().and_then(|old| old["attachments"].as_array())
            .and_then(|list| list.iter().find(|p| p["blobId"] == part["blobId"])) {
            part["charset"] = source["charset"].clone();
        }
    }
    parts.extend(named_attachments(a, &t, ctx)?);
    // a forward already carries the original's attachments: one row each
    parts.retain(|part| {
        let attachment = attachment_of(part);
        !message.attachments.iter().any(|a| a.blob_id == attachment.blob_id && a.name == attachment.name)
    });
    let mut seen = std::collections::HashSet::new();
    parts.retain(|part| seen.insert((part["blobId"].clone(), part["name"].clone())));
    message.attachments.extend(parts.iter().map(attachment_of));

    let send_at = match &a["sendAt"] {
        Value::Null => None,
        Value::String(text) if intent == Intent::Send => Some(parse_when(text)?),
        Value::String(_) => return Err("sendAt is only for send_message.".into()),
        _ => return Err("Give sendAt as an ISO date and time, e.g. 2026-12-19T09:00.".into()),
    };
    let max_hold = t.client.max_delayed_send();
    if let Some(at) = send_at { jmap::scheduled_hold(at, chrono::Utc::now().timestamp_millis(), max_hold)?; }
    let hold = if intent == Intent::Send && send_at.is_none() && max_hold > 0 { undo_delay().min(max_hold) } else { 0 };

    let rcpts: Vec<String> = [&message.to, &message.cc, &message.bcc].into_iter()
        .flat_map(|v| jmap::parse_addresses(v)).filter_map(|v| v["email"].as_str().map(str::to_owned)).collect();
    if intent == Intent::Send && rcpts.is_empty() { return Err("Add at least one recipient.".into()); }
    let extra = if intent == Intent::Send {
        crate::identities::identity_bcc_extra(&message.to, &message.cc, &message.bcc, &ident)
    } else { Vec::new() };
    let bcc = [&message.bcc[..]].into_iter().filter(|s| !s.is_empty()).chain(extra.iter().map(String::as_str)).collect::<Vec<_>>().join(", ");
    let verb = match intent {
        Intent::Open => "Open a",
        Intent::Draft if draft_id.is_some() => "Save a revised draft of the",
        Intent::Draft => "Save a draft",
        Intent::Send if send_at.is_some() => "Schedule",
        Intent::Send => "Send",
    };
    let subject = if message.subject.is_empty() { String::new() } else { format!(" “{}”", shown_subject(&message.subject)) };
    let recipients = [(&message.to[..], ""), (&message.cc[..], "cc "), (&bcc[..], "bcc ")]
        .into_iter().filter(|(s, _)| !s.is_empty()).map(|(s, prefix)| format!("{prefix}{s}")).collect::<Vec<_>>().join(", ");
    let to = if recipients.is_empty() { String::new() } else { format!(" to {recipients}") };
    let mut approval_account = jmap::header_from(&message, &ident, &t.client.username)["email"]
        .as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    // the address the mail really goes out from, not a wildcard identity such as *@example.com
    let from = approval_account.as_deref().unwrap_or(&message.from);
    let mut description = format!("{verb} {label}{subject}{to} from {from}");
    if let Some(at) = send_at { description.push_str(&format!(" at {}", when_label(at))); }
    if !message.attachments.is_empty() {
        let n = message.attachments.len();
        description.push_str(&format!(" with {n} attachment{}", if n == 1 { "" } else { "s" }));
    }
    let draft_subject = old_draft.as_ref().map(|old| shown_subject(old["subject"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or("(no subject)")));
    let mut details = None;
    let mut links = None;
    let mut link_count = None;
    let mut email = Value::Null;
    let mut scope = None;
    let mut resend = None;
    let mut send_again = false;
    if intent == Intent::Open {
        if let Some(old) = &draft_subject { description.push_str(&format!(", replacing the draft “{old}” once you save or send it")); }
        description.push_str(" in the composer (not sent)");
    } else {
        let roles = t.send(ctx, false, || t.client.role_ids())?;
        let drafts = roles.get("drafts").ok_or("No Drafts folder.")?;
        if intent == Intent::Send { roles.get("sent").ok_or("No Sent folder.")?; }
        email = jmap::build_email_object(&message, &ident, drafts, true, &t.client.username)?;
        if let Some(addr) = email["from"][0]["email"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            approval_account = Some(addr.to_owned());
        }
        let mut options = Vec::new();
        if let Some(old) = &draft_subject {
            let what = if intent == Intent::Send { "Sends and removes the draft" } else { "Replaces the draft" };
            options.push(format!("{what} “{old}”"));
            if !kept.is_empty() { options.push(format!("Kept from the draft: {}", kept.join(", "))); }
            if !changed.is_empty() { options.push(format!("Changed: {}", changed.join(", "))); }
        }
        match message.priority { 1 => options.push("Priority: high".to_owned()), -1 => options.push("Priority: low".to_owned()), _ => {} }
        if message.read_receipt { options.push("Read receipt: requested".into()); }
        if message.request_dsn {
            options.push(if t.client.offers_dsn() { "Delivery notice: requested".into() }
                else { "Delivery notice: requested, but this server does not offer it".into() });
        }
        if !tags.is_empty() {
            options.push(format!("Tags: {}", tags.iter().map(|(_, label)| label.as_str()).collect::<Vec<_>>().join(", ")));
        }
        for part in kept_parts.iter().chain(&parts) {
            options.push(format!("{}: {}", str_arg(part, "name"), str_arg(part, "origin")));
        }
        if let Some(at) = send_at { options.push(format!("Send at: {}", when_label(at))); }
        if hold > 0 { options.push(format!("Undo delay: held {hold} seconds before it goes out")); }
        else if intent == Intent::Send && send_at.is_none() && undo_delay() > 0 {
            options.push("Undo delay: none, it sends immediately (this server cannot hold mail)".into());
        }
        if intent == Intent::Send {
            let key = send_scope(&t, &outgoing_json(&message), hold, send_at, &extra);
            match earlier_send(&t, &key)? {
                Earlier::None => {}
                Earlier::Checking => options.push("An earlier send of this message is still being checked: it is looked up first, and nothing is sent twice.".into()),
                Earlier::Sent => {
                    options.push("This exact message was already sent. Approving sends it a second time.".into());
                    send_again = true;
                }
                Earlier::Unconfirmed(id) => {
                    options.push("An earlier send of this message was not confirmed. mdmail looks for it first and sends again only if it did not go out.".into());
                    resend = Some(id);
                }
            }
            scope = Some(key);
        }
        details = Some(prepared_details_with(&email, &message, &extra, &options));
        if intent == Intent::Send {
            if let Some((text, count)) = html_link_details(&email) {
                links = Some(text);
                link_count = Some(count);
            }
        }
        let mut sources = parts.clone();
        sources.extend(kept_parts.iter().cloned());
        sources.extend(original.as_ref().and_then(|m| m["attachments"].as_array()).into_iter().flatten().cloned());
        check_outgoing(ctx, &t, &email, &extra, &sources, details.as_deref(), links.as_deref())?;
    }
    a["_prepared"] = json!({
        "login": t.login, "account": t.account, "generation": t.generation(),
        "identity": message.identity_id, "from": message.from, "approvalAccount": approval_account,
        "to": fields.to, "cc": fields.cc, "bcc": fields.bcc, "subject": fields.subject,
        "original": original, "details": details, "htmlLinks": links, "htmlLinkCount": link_count,
        "assistantOrigins": thread.into_iter().collect::<Vec<_>>(),
        "answering": message.answering, "forwarding": message.forwarding,
        "outgoing": outgoing_json(&message), "email": email, "parts": parts, "extra": extra,
        "sendAt": send_at, "hold": hold, "bodyHtml": body_html, "replacesDraft": message.replaces_draft,
        "inReplyTo": message.in_reply_to, "references": message.references,
        "priority": message.priority, "readReceipt": message.read_receipt, "deliveryNotice": message.request_dsn,
        "keywords": message.keywords, "scope": scope, "resend": resend, "sendAgain": send_again,
        "bodyText": if given_body { body.to_owned() } else { old_draft.as_ref().and_then(|d| body_of(d, "textBody")).unwrap_or_default() },
        "bodyFromDraft": !given_body && old_draft.is_some(),
        "draftMessage": draft_full, "keptParts": kept_parts,
    });
    Ok(description)
}

/// The send journal's scope for a reviewed message: everything that makes it this send (the
/// built content before any Blob/copy, the delivery notice, what it answers, the hold, the
/// time and the identity's own Bcc), so an identical retry finds the first send.
fn send_scope(t: &Target, outgoing: &Value, hold: u64, send_at: Option<i64>, extra: &[String]) -> String {
    use sha2::Digest;
    let key = json!([t.login, t.account, outgoing, hold, send_at, extra]).to_string();
    format!("assistant-{}", crate::hex_lower(sha2::Sha256::digest(key)))
}

enum Earlier { None, Checking, Unconfirmed(String), Sent }

/// What the send journal knows about an earlier send of this exact message.
fn earlier_send(t: &Target, scope: &str) -> Result<Earlier, String> {
    use crate::mail_operations::{Operation, Phase};
    let probe = jmap::Outgoing { operation_scope: Some(scope.to_owned()), ..Default::default() };
    // a send of it in progress right now (or an unreadable entry): the send looks it up first
    let Ok(op) = Operation::open(&t.client, "send", &probe, None) else { return Ok(Earlier::Checking) };
    Ok(match op.phase {
        Some(Phase::Submit(_)) if op.unconfirmed => Earlier::Unconfirmed(op.message_id.clone()),
        Some(Phase::Submit(_) | Phase::Create) => Earlier::Checking,
        // a send whose answer reached no one (Stop, a timeout) keeps its record
        Some(Phase::Sent(_)) => Earlier::Sent,
        _ => Earlier::None,
    })
}

/// The reviewed message, kept with the call: everything the build reads.
fn outgoing_json(o: &jmap::Outgoing) -> Value {
    let att = |a: &jmap::Attachment| json!({"blobId": a.blob_id, "name": a.name, "type": a.mime, "size": a.size});
    json!({
        "richCompose": o.rich_compose, "forwardCid": o.forward_cid_attachments, "bodyOrigins": o.body_origins,
        "mailAccount": o.mail_account, "from": o.from, "to": o.to, "cc": o.cc, "bcc": o.bcc, "subject": o.subject,
        "text": o.text, "html": o.html, "attachments": o.attachments.iter().map(att).collect::<Vec<_>>(),
        "inline": o.inline.iter().map(|(cid, a)| json!([cid, att(a)])).collect::<Vec<_>>(),
        "inReplyTo": o.in_reply_to, "references": o.references, "answering": o.answering, "forwarding": o.forwarding,
        "replacesDraft": o.replaces_draft, "readReceipt": o.read_receipt, "dsn": o.request_dsn, "priority": o.priority,
        "keywords": o.keywords, "identity": o.identity_id, "subAddress": o.sub_address,
        "missingAttachments": o.missing_attachments, "missingFiles": o.missing_files, "signature": o.draft_signature,
        "classification": o.classification.map(crate::classification::Label::name),
    })
}

fn outgoing_from(v: &Value) -> Result<jmap::Outgoing, String> {
    fn field<T: serde::de::DeserializeOwned + Default>(v: &Value, key: &str) -> Result<T, String> {
        if v[key].is_null() { return Ok(T::default()); }
        serde_json::from_value(v[key].clone()).map_err(|_| "Missing the reviewed message.".to_string())
    }
    if !v.is_object() { return Err("Missing the reviewed message.".into()); }
    let inline = v["inline"].as_array().into_iter().flatten()
        .map(|pair| (pair[0].as_str().unwrap_or("").to_owned(), attachment_of(&pair[1]))).collect();
    Ok(jmap::Outgoing {
        rich_compose: field(v, "richCompose")?, forward_cid_attachments: field(v, "forwardCid")?,
        body_origins: field(v, "bodyOrigins")?, mail_account: field(v, "mailAccount")?,
        from: field(v, "from")?, to: field(v, "to")?, cc: field(v, "cc")?, bcc: field(v, "bcc")?,
        subject: field(v, "subject")?, text: field(v, "text")?, html: field(v, "html")?,
        attachments: v["attachments"].as_array().into_iter().flatten().map(attachment_of).collect(),
        inline,
        in_reply_to: field(v, "inReplyTo")?, references: field(v, "references")?, answering: field(v, "answering")?,
        forwarding: field(v, "forwarding")?, replaces_draft: field(v, "replacesDraft")?,
        read_receipt: field(v, "readReceipt")?, request_dsn: field(v, "dsn")?, priority: field(v, "priority")?,
        keywords: field(v, "keywords")?, identity_id: field(v, "identity")?, sub_address: field(v, "subAddress")?,
        missing_attachments: field(v, "missingAttachments")?, missing_files: field(v, "missingFiles")?,
        draft_signature: field(v, "signature")?,
        classification: v["classification"].as_str().and_then(crate::classification::Label::from_name),
        ..Default::default()
    })
}

/// The subject as the approval card shows it: one line, at most 120 characters.
fn shown_subject(subject: &str) -> String {
    let line = crate::assistant::context::one_line(subject);
    if line.chars().count() <= 120 { return line; }
    format!("{}…", line.chars().take(119).collect::<String>().trim_end())
}

/// Walk the prepared MIME tree. JMAP creation takes blob ids, so resolve each emitted
/// blob's size from the attachments that supplied those ids to the builder.
#[cfg(test)]
fn prepared_details(email: &Value, outgoing: &jmap::Outgoing, extra: &[String]) -> String {
    prepared_details_with(email, outgoing, extra, &[])
}

/// [`prepared_details`], with the message's options (importance, receipts, tags, the draft it
/// replaces, the send time) as lines under the headers.
fn prepared_details_with(email: &Value, outgoing: &jmap::Outgoing, extra: &[String], options: &[String]) -> String {
    use std::fmt::Write;
    let addresses = |key: &str| crate::assistant::context::addresses(&email[key]).join(", ");
    let bcc = [addresses("bcc")].into_iter().filter(|s| !s.is_empty())
        .chain(extra.iter().cloned()).collect::<Vec<_>>().join(", ");
    let mut detail = format!("From: {}\nSubject: {}\nTo: {}\nCc: {}\nBcc: {bcc}\nReply-To: {}\n",
        addresses("from"), str_arg(email, "subject"), addresses("to"), addresses("cc"), addresses("replyTo"));
    for line in options { let _ = writeln!(detail, "{line}"); }
    fn parts(part: &Value, email: &Value, outgoing: &jmap::Outgoing, detail: &mut String) {
        use std::fmt::Write;
        if let Some(children) = part["subParts"].as_array() {
            for child in children { parts(child, email, outgoing, detail); }
        } else if let Some(blob) = part["blobId"].as_str() {
            let disposition = if part["disposition"] == "inline" { "Inline image" } else { "Attachment" };
            let size = outgoing.attachments.iter().chain(outgoing.inline.iter().map(|(_, a)| a))
                .find(|a| a.blob_id == blob).map(|a| a.size);
            let count = size.map_or_else(|| "size unknown".into(), |bytes| format!("{bytes} bytes"));
            let _ = writeln!(detail, "{disposition}: {} ({}, {count})", str_arg(part, "name"), str_arg(part, "type"));
        } else if let Some(id) = part["partId"].as_str() {
            let bytes = str_arg(&email["bodyValues"][id], "value").len();
            let label = if part["type"] == "text/html" { "HTML body" } else { "Plain-text body" };
            let _ = writeln!(detail, "{label} ({bytes} bytes)");
        }
    }
    parts(&email["bodyStructure"], email, outgoing, &mut detail);
    // The builder gives the plain-text alternative the part id "t".
    let _ = write!(detail, "\n{}", str_arg(&email["bodyValues"]["t"], "value"));
    detail
}

fn html_link_details(email: &Value) -> Option<(String, usize)> {
    let html = email["bodyValues"]["h"]["value"].as_str()?;
    let links = rte::html::outgoing_links(html);
    if links.is_empty() { return Some(("No links in the HTML body.".into(), 0)); }
    let count = links.len();
    let text = links.into_iter().map(|(label, url)| {
        let label = crate::assistant::context::one_line(&label);
        let label = if label.is_empty() { "(no visible text)" } else { &label };
        format!("{label}\n{}", crate::assistant::context::one_line(&url))
    }).collect::<Vec<_>>().join("\n\n");
    Some((text, count))
}

fn details(a: &Value) -> Option<String> { a["_prepared"]["details"].as_str().map(str::to_owned) }

fn target(a: &Value, ctx: &Ctx) -> Result<Target, String> {
    let p = &a["_prepared"];
    let t = mail::target_of(&*ctx.mail, str_arg(p, "login"), str_arg(p, "account"))?;
    if p["generation"].as_u64() != Some(t.generation()) { return Err(super::LOGGED_OUT.into()); }
    Ok(t)
}

fn with_draft_target(mut result: Outcome, a: &Value, t: &Target) -> Outcome {
    let forward = a["replyTo"].is_null() && !a["forward"].is_null();
    if let Ok(id) = one_message(a, if forward { "forward" } else { "replyTo" }) {
        result.draft_target = mail::DraftTarget::verified(id, &a["_prepared"]["original"], &t.client, forward);
    }
    result
}

/// The reviewed parts, each in the sending account: a blob of another account of the login is
/// copied in (Blob/copy, RFC 8620 §6.3), as the composer does. `copied`: copies already made for
/// this message (old blob to new), used again so a retry builds the same message. Returns the
/// parts as they are now.
fn carry_parts(t: &Target, ctx: &Ctx, parts: &[Value], copied: &mut HashMap<String, String>) -> Result<Vec<Value>, String> {
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        let mut part = part.clone();
        let account = str_arg(&part, "account").to_owned();
        let blob = str_arg(&part, "blobId").to_owned();
        if let Some(request) = crate::reader::blob_copy_request(&account, &t.account, &blob) {
            let key = format!("{account}|{blob}");
            let new = match copied.get(&key) {
                Some(new) => new.clone(),
                None => {
                    let new = t.send(ctx, true, || t.client.call(request)
                        .and_then(|replies| crate::reader::copied_blob(&Value::from(replies), &blob)))
                        .map_err(|e| if e == super::STOPPED || e == super::LOGGED_OUT { e } else { format!("Could not attach {}: {e}", part["name"].as_str().unwrap_or("a file")) })?;
                    copied.insert(key, new.clone());
                    new
                }
            };
            part["blobId"] = json!(new);
            part["account"] = json!(t.account);
        }
        out.push(part);
    }
    Ok(out)
}

/// The reviewed parts' blob ids replaced by the copies `carry_parts` made.
fn with_carried(o: &mut jmap::Outgoing, before: &[Value], after: &[Value]) {
    for (old, new) in before.iter().zip(after) {
        if old["blobId"] == new["blobId"] { continue; }
        for attachment in o.attachments.iter_mut().filter(|a| a.blob_id == str_arg(old, "blobId") && a.name == old["name"].as_str().unwrap_or("")) {
            attachment.blob_id = str_arg(new, "blobId").to_owned();
        }
    }
}

/// Where the copies of a journaled send's blobs are kept until the send is confirmed.
fn copies_path(t: &Target, scope: &str) -> std::path::PathBuf {
    crate::mail_operations::journal_path(&t.client, "assistant-copies", scope)
}

fn open(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = target(a, ctx)?;
    let reviewed: Vec<Value> = a["_prepared"]["parts"].as_array().cloned().unwrap_or_default();
    let mut args = a.clone();
    if !reviewed.is_empty() {
        args["_prepared"]["parts"] = json!(carry_parts(&t, ctx, &reviewed, &mut HashMap::new())?);
    }
    t.send(ctx, true, || ctx.host.compose(&args))?;
    Ok(with_draft_target(Outcome::ok("Open in the composer. The user will review and send it."), a, &t))
}

/// The answer to a send the server did not confirm. A second call with the same message finds
/// the send journal: it looks the first one up, and sends again only after the user approves
/// a card that says so.
fn unconfirmed(error: &str) -> String {
    format!("{error} Don't retry on your own: tell the user to check Sent (and Scheduled). If it is not there and they want it sent, call send_message again with exactly the same message: mdmail looks for the first send before sending again, and the card says so.")
}

fn execute(a: &Value, ctx: &Ctx, send: bool) -> Result<Outcome, String> {
    use crate::mail_operations::{SEND_UNCONFIRMED, SEND_UNKNOWN};
    let t = target(a, ctx)?;
    let p = &a["_prepared"];
    let mut o = outgoing_from(&p["outgoing"])?;
    o.reviewed_blobs = true;
    // Build the reviewed message again from the same sender and folder: it must be the one approved.
    let ids = identities(&t, ctx)?;
    let ident = ids.iter().find(|i| i["id"].as_str() == o.identity_id.as_deref()).cloned()
        .ok_or("The sending identity changed after review. Ask again.")?;
    let roles = t.send(ctx, false, || t.client.role_ids())?;
    let drafts = roles.get("drafts").ok_or("No Drafts folder.")?;
    if !p["email"].is_object() || jmap::build_email_object(&o, &ident, drafts, true, &t.client.username)? != p["email"] {
        return Err("The message changed after it was reviewed. Ask again.".into());
    }
    // the identity's own Bcc goes to the envelope only: it must still be the reviewed one
    let extra: Vec<String> = serde_json::from_value(p["extra"].clone()).unwrap_or_default();
    if send && crate::identities::identity_bcc_extra(&o.to, &o.cc, &o.bcc, &ident) != extra {
        return Err("The sending identity's automatic Bcc changed after review. Ask again.".into());
    }
    let reviewed: Vec<Value> = p["parts"].as_array().cloned().unwrap_or_default();
    let mut original_parts = p["original"]["attachments"].as_array().cloned().unwrap_or_default();
    original_parts.extend(p["keptParts"].as_array().into_iter().flatten().cloned());
    let mut sources = reviewed.clone();
    sources.extend(original_parts.iter().cloned());
    // Check what was reviewed before anything is written, then the copies that go out.
    check_outgoing(ctx, &t, &p["email"], &extra, &sources, p["details"].as_str(), p["htmlLinks"].as_str())?;
    let scope = p["scope"].as_str().filter(|_| send).map(str::to_owned);
    let mut copied: HashMap<String, String> = scope.as_deref()
        .and_then(|scope| std::fs::read_to_string(copies_path(&t, scope)).ok())
        .and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    let parts = carry_parts(&t, ctx, &reviewed, &mut copied)?;
    if parts != reviewed {
        if let Some(scope) = &scope {
            crate::settings::write_text(&copies_path(&t, scope), &json!(copied).to_string())
                .map_err(|_| "Could not save the mail operation on this device.".to_string())?;
        }
        with_carried(&mut o, &reviewed, &parts);
        let email = jmap::build_email_object(&o, &ident, drafts, true, &t.client.username)?;
        let mut sources = parts.clone();
        sources.extend(original_parts);
        check_outgoing(ctx, &t, &email, &extra, &sources, None, None)?;
    }
    let mut origins: Vec<mail::MessageId> = serde_json::from_value(p["assistantOrigins"].clone()).unwrap_or_default();
    origins.extend(ctx.host.draft_origins());
    o.assistant_origins = origins.clone();
    // The origins are kept under the client's login key; the chat names the login by its id.
    let remember = |id: &str| if t.login != t.client.login_key() && !origins.is_empty() {
        let reservation = crate::recovery::new_id();
        crate::assistant::draft_origins::prepare(&t.login, &t.account, &reservation, "d", &origins);
        crate::assistant::draft_origins::bind(&t.login, &t.account, &reservation, "d", id);
    };
    // drafts open in a composer are never retired by this save
    let protected = jmap::protected_now();
    let replaced = o.replaces_draft.is_some();
    if !send {
        // One journal per call: a lost answer is reconciled within the save, and two equal
        // drafts saved at once do not wait on each other's entry.
        let scope = format!("assistant-draft-{}", crate::recovery::new_id());
        o.operation_scope = Some(scope.clone());
        let saved = t.send(ctx, true, || t.client.save_draft(&o, o.replaces_draft.as_deref(), &protected));
        if saved.is_ok() { t.client.acknowledge_mail_operation("draft", &scope); }
        let id = saved
            .map_err(|e| {
                if e == super::STOPPED || e == super::LOGGED_OUT { e }
                else { format!("The server did not confirm the draft. Check Drafts before retrying. {e}") }
            })?;
        remember(&id);
        let text = if replaced { "Saved to Drafts, replacing the earlier version." } else { "Saved to Drafts." };
        return Ok(with_draft_target(Outcome::ok(text), a, &t));
    }
    o.send_at = p["sendAt"].as_i64();
    o.hold_seconds = p["hold"].as_u64().unwrap_or(0);
    // The send journal: a repeat of this exact reviewed message after a lost answer looks for
    // the first submission instead of sending a second copy (the Send button's guard).
    let scope = scope.ok_or("Missing the reviewed message.")?;
    o.operation_scope = Some(scope.clone());
    let approved = p["resend"].as_str();
    if p["sendAgain"] == true {
        // the user approved a second copy of a message the journal shows as sent
        let probe = jmap::Outgoing { operation_scope: Some(scope.clone()), ..Default::default() };
        if let Ok(mut op) = crate::mail_operations::Operation::open(&t.client, "send", &probe, None) {
            if matches!(op.phase, Some(crate::mail_operations::Phase::Sent(_))) { op.clear(); }
        }
    }
    let mut adopted = None;
    let result = t.send(ctx, true, || {
        let sent = t.client.send_message_reviewed(&o, &mut adopted, approved, &mut None);
        let copy = jmap::take_sent_email();
        let warning = jmap::take_send_warning();
        sent.map(|held| (held, copy, warning))
    });
    let (held, copy, warning) = match result {
        Ok(done) => done,
        Err(e) if e == super::STOPPED || e == super::LOGGED_OUT => return Err(e),
        Err(e) if e == SEND_UNKNOWN || e == SEND_UNCONFIRMED || e == jmap::SEND_RECHECK_FAILED => return Err(unconfirmed(&e)),
        Err(e) => {
            let kept = if adopted.is_some() { " The message is in Drafts." } else {
                // nothing of it is left: a later send of it makes fresh copies
                let _ = std::fs::remove_file(copies_path(&t, &scope));
                ""
            };
            return Err(format!("Sending failed: {e}{kept}"));
        }
    };
    // Once the caller holds this confirmation, the journal is done with and a later identical
    // message is a new send. A worker whose caller gave up (Stop, a timeout), even one that
    // finishes just as it gives up, never clears it: the "sent" record stays, so the next send of
    // this message finds it instead of sending it again.
    let journal = t.client.scoped(&t.client.account);
    let copies = copies_path(&t, &scope);
    let settle = super::Settle::new(move || {
        journal.acknowledge_mail_operation("send", &scope);
        let _ = std::fs::remove_file(copies);
    });
    if let Some(id) = &copy { remember(id); }
    let mut text = match (o.send_at, &held) {
        (Some(at), _) => format!("Scheduled to send at {}. list_scheduled shows it; cancel_scheduled stops it.", when_label(at)),
        (None, Some(_)) if o.hold_seconds > 0 => format!("Sent. It is held for {} seconds (the user's undo-send delay) before it goes out; until then cancel_scheduled can stop it.", o.hold_seconds),
        _ => "Sent.".into(),
    };
    if let Some(warning) = warning { text.push(' '); text.push_str(&warning); }
    let mut outcome = with_draft_target(Outcome::ok(text), a, &t);
    outcome.settle = Some(settle);
    Ok(outcome)
}

fn save(a: &Value, ctx: &Ctx) -> Result<Outcome, String> { execute(a, ctx, false) }
fn send(a: &Value, ctx: &Ctx) -> Result<Outcome, String> { execute(a, ctx, true) }

// ---------------------------------------------------------------- scheduled sends

fn list_scheduled(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let only = str_arg(a, "account");
    let mut out = Vec::new();
    let mut seen = false;
    for login in ctx.mail.logins() {
        if !only.is_empty() && login.id != only { continue; }
        seen = true;
        if !login.client.has(SUBMISSION) { continue; }
        let t = primary(&login, ctx)?;
        for m in t.send(ctx, false, || t.client.scheduled())? {
            let at = m["receivedAt"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok());
            out.push(json!({
                "id": {"id": m["id"], "account": t.account, "login": t.login},
                "subject": m["subject"], "to": crate::assistant::context::addresses(&m["to"]),
                "sendAt": at.map(|d| when_label(d.timestamp_millis())), "sendAtIso": m["receivedAt"],
            }));
        }
    }
    if !seen { return Err(format!("No login {only}. Use list_accounts.")); }
    if out.is_empty() { return Ok(Outcome::ok("No scheduled or held messages.")); }
    Ok(Outcome::ok(super::json(&Value::Array(out))))
}

/// The scheduled send of the message `id` names: its account, subject, time and submission.
fn scheduled_of(a: &mut Value, ctx: &Ctx) -> Result<(Value, Option<i64>), String> {
    let id = one_message(a, "id")?;
    let t = mail::resolve(&*ctx.mail, id.message())?;
    // as for sending: only the account that submits mail has scheduled sends
    if t.client.account_for(SUBMISSION) != t.account || !t.client.has(SUBMISSION) {
        return Err("This message belongs to an account that does not send mail.".into());
    }
    let list = t.send(ctx, false, || t.client.scheduled())?;
    let m = list.into_iter().find(|m| m["id"] == id.id.as_str())
        .ok_or("That message is not scheduled or held for sending (any more). Use list_scheduled.")?;
    let submission = m["submissionId"].as_str().ok_or("The server did not name the message's send.")?;
    let at = m["receivedAt"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d| d.timestamp_millis());
    a["_scheduled"] = json!({"login": t.login, "account": t.account, "generation": t.generation(), "submission": submission});
    Ok((m, at))
}

fn scheduled_target(a: &Value, ctx: &Ctx) -> Result<(Target, String), String> {
    let s = &a["_scheduled"];
    let t = mail::target_of(&*ctx.mail, str_arg(s, "login"), str_arg(s, "account"))?;
    if s["generation"].as_u64() != Some(t.generation()) { return Err(super::LOGGED_OUT.into()); }
    let submission = str_arg(s, "submission");
    if submission.is_empty() { return Err("Missing the reviewed send.".into()); }
    Ok((t, submission.to_owned()))
}

fn scheduled_line(m: &Value) -> String {
    let subject = shown_subject(m["subject"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or("(no subject)"));
    let to = crate::assistant::context::addresses(&m["to"]).join(", ");
    let cc = crate::assistant::context::addresses(&m["cc"]).join(", ");
    let from = crate::assistant::context::addresses(&m["from"]).join(", ");
    let mut line = format!("“{subject}”");
    if !to.is_empty() { line.push_str(&format!(" to {to}")); }
    if !cc.is_empty() { line.push_str(&format!(", cc {cc}")); }
    if !from.is_empty() { line.push_str(&format!(" from {from}")); }
    line
}

fn describe_cancel(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let (m, at) = scheduled_of(a, ctx)?;
    let when = at.map(|at| format!(" (due {})", when_label(at))).unwrap_or_default();
    Ok(format!("Cancel the send of {}{when}. It goes back to Drafts.", scheduled_line(&m)))
}

fn describe_reschedule(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let new = parse_when(str_arg(a, "sendAt"))?;
    let (m, at) = scheduled_of(a, ctx)?;
    let t = mail::resolve(&*ctx.mail, one_message(a, "id")?.message())?;
    jmap::scheduled_hold(new, chrono::Utc::now().timestamp_millis(), t.client.max_delayed_send())?;
    a["_scheduled"]["at"] = json!(new);
    let from = at.map(|at| format!(" from {}", when_label(at))).unwrap_or_default();
    Ok(format!("Reschedule {}{from} to {}", scheduled_line(&m), when_label(new)))
}

fn cancel(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let (t, submission) = scheduled_target(a, ctx)?;
    match t.send(ctx, true, || t.client.cancel_submission(&submission)) {
        Ok(_) => Ok(Outcome::ok("Send cancelled. The message is back in Drafts.")),
        Err(e) if e == jmap::DRAFTS_RESTORE_FAILED => Ok(Outcome::error(
            "The send is cancelled, but the message could not be moved back to Drafts: it is in Sent. Tell the user to move it to Drafts.")),
        Err(e) => Err(e),
    }
}

fn reschedule(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let (t, submission) = scheduled_target(a, ctx)?;
    let at = a["_scheduled"]["at"].as_i64().ok_or("Missing the reviewed time.")?;
    t.send(ctx, true, || t.client.reschedule_submission(&submission, at))?;
    Ok(Outcome::ok(format!("Rescheduled for {}.", when_label(at))))
}

// ---------------------------------------------------------------- Markdown bodies

/// The model's Markdown as HTML for the composer's importer (`rte::html::import`), which then
/// makes the message's HTML and plain text the way the composer does. Headings start at `#`
/// (the panel's parser counts `#` as level 3); only http(s) and mailto links are kept.
fn markdown_html(md: &str) -> String {
    use crate::assistant::markdown::{self, Block, Inline};
    fn esc(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    }
    fn inline(items: &[Inline], out: &mut String) {
        for item in items {
            match item {
                Inline::Text(text) => out.push_str(&esc(text)),
                Inline::Code(text) => { out.push_str("<code>"); out.push_str(&esc(text)); out.push_str("</code>"); }
                Inline::Strong(inner) => { out.push_str("<strong>"); inline(inner, out); out.push_str("</strong>"); }
                Inline::Emph(inner) => { out.push_str("<em>"); inline(inner, out); out.push_str("</em>"); }
                Inline::Strike(inner) => { out.push_str("<s>"); inline(inner, out); out.push_str("</s>"); }
                Inline::Link { href, content } => {
                    out.push_str(&format!("<a href=\"{}\">", esc(href)));
                    inline(content, out);
                    out.push_str("</a>");
                }
                Inline::Image { alt, href } => {
                    let label = if alt.is_empty() { href } else { alt };
                    out.push_str(&format!("<a href=\"{}\">{}</a>", esc(href), esc(label)));
                }
                Inline::Break => out.push_str("<br>"),
            }
        }
    }
    fn blocks(items: &[Block], out: &mut String) {
        for block in items {
            match block {
                Block::Paragraph(content) => { out.push_str("<p>"); inline(content, out); out.push_str("</p>"); }
                Block::Text(content) => inline(content, out),
                Block::Heading { level, content } => {
                    let level = level.saturating_sub(2).clamp(1, 6);
                    out.push_str(&format!("<h{level}>"));
                    inline(content, out);
                    out.push_str(&format!("</h{level}>"));
                }
                Block::Code { text, .. } | Block::Email(text) => { out.push_str("<pre>"); out.push_str(&esc(text)); out.push_str("</pre>"); }
                Block::Quote(inner) => { out.push_str("<blockquote>"); blocks(inner, out); out.push_str("</blockquote>"); }
                Block::Rule => out.push_str("<hr>"),
                Block::Table { head, rows, .. } => {
                    out.push_str("<table><tr>");
                    for cell in head { out.push_str("<th>"); inline(cell, out); out.push_str("</th>"); }
                    out.push_str("</tr>");
                    for row in rows {
                        out.push_str("<tr>");
                        for cell in row { out.push_str("<td>"); inline(cell, out); out.push_str("</td>"); }
                        out.push_str("</tr>");
                    }
                    out.push_str("</table>");
                }
                Block::List { ordered, start, items, .. } => {
                    out.push_str(match (*ordered, *start) { (true, 1) => "<ol>".into(), (true, n) => format!("<ol start=\"{n}\">"), _ => "<ul>".into() }.as_str());
                    for item in items {
                        out.push_str("<li>");
                        match item.task { Some(true) => out.push_str("☑ "), Some(false) => out.push_str("☐ "), None => {} }
                        blocks(&item.content, out);
                        out.push_str("</li>");
                    }
                    out.push_str(if *ordered { "</ol>" } else { "</ul>" });
                }
                Block::Plain(text) => {
                    out.push_str("<p>");
                    out.push_str(&text.lines().map(esc).collect::<Vec<_>>().join("<br>"));
                    out.push_str("</p>");
                }
            }
        }
    }
    let mut out = String::new();
    blocks(&markdown::parse(md), &mut out);
    out
}

#[cfg(test)]
#[test]
fn send_card_enumerates_only_the_parts_in_the_prepared_message() {
    let attachment = |blob_id: &str, name: &str, mime: &str, size| jmap::Attachment {
        blob_id: blob_id.into(), name: name.into(), mime: mime.into(), size,
    };
    let outgoing = jmap::Outgoing {
        text: "Body".into(), html: Some(r#"<p>Body</p><img src="cid:used@example.test"><a href="https://actual.example.test/?a=1&amp;b=2"><b>Visible</b> label</a><a href="mailto:reply@example.test">Reply</a>"#.into()),
        inline: vec![
            ("used@example.test".into(), attachment("img", "inline.png", "image/png", 1537)),
            ("unused@example.test".into(), attachment("orphan", "unused.png", "image/png", 27)),
        ],
        attachments: vec![attachment("doc", "agenda.pdf", "application/pdf", 4096)],
        ..Default::default()
    };
    let email = jmap::build_email_object(&outgoing, &json!({"email": "sender@example.test", "replyTo": [{"email": "reply@example.test"}]}), "drafts", true, "sender@example.test").unwrap();
    let details = prepared_details(&email, &outgoing, &[]);
    assert!(details.contains("Plain-text body (4 bytes)\nHTML body ("));
    assert!(details.contains("Inline image: inline.png (image/png, 1537 bytes)"));
    assert!(details.contains("Attachment: agenda.pdf (application/pdf, 4096 bytes)"));
    assert!(!details.contains("unused.png"));
    assert!(details.contains("Reply-To: reply@example.test"));
    assert!(details.ends_with("\n\nBody"));
    assert_eq!(html_link_details(&email), Some((
        "Visible label\nhttps://actual.example.test/?a=1&b=2\n\nReply\nmailto:reply@example.test".into(),
        2,
    )));
}

#[cfg(test)]
mod subject_tests {
    use super::shown_subject;

    #[test]
    fn the_card_subject_is_one_capped_line() {
        assert_eq!(shown_subject("a
b
  c"), "a b c");
        let long = shown_subject(&"x".repeat(500));
        assert_eq!(long.chars().count(), 120);
        assert!(long.ends_with('…'));
    }
}

#[cfg(test)]
mod format_tests {
    use super::*;

    #[test]
    fn markdown_becomes_the_composers_formatting() {
        let html = markdown_html("# Plan\n\nSee **this** and *that*, [docs](https://example.test/a?b=1&c=2).\n\n- one\n- two\n\n1. first\n\n> quoted\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n<script>x</script>");
        assert!(html.starts_with("<h1>Plan</h1>"), "{html}");
        assert!(html.contains("<strong>this</strong>") && html.contains("<em>that</em>"));
        assert!(html.contains("<a href=\"https://example.test/a?b=1&amp;c=2\">docs</a>"));
        assert!(html.contains("<ul><li>one</li><li>two</li></ul>") && html.contains("<ol><li>first</li></ol>"));
        assert!(html.contains("<blockquote><p>quoted</p></blockquote>"));
        assert!(html.contains("<table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table>"));
        assert!(!html.contains("<script>"));
        let blocks = rte::html::import(&html);
        assert!(blocks.iter().any(|b| b.kind == rte::model::Kind::Heading(1)));
        assert!(blocks.iter().any(|b| b.kind == rte::model::Kind::Bullet));
    }

    #[test]
    fn send_times_are_read_in_the_users_zone_unless_they_carry_an_offset() {
        use chrono::TimeZone;
        assert_eq!(parse_when("2030-01-02T03:04:05Z").unwrap(), 1_893_553_445_000);
        assert_eq!(parse_when("2030-01-02T06:04:05+03:00").unwrap(), 1_893_553_445_000);
        let local = chrono::Local.with_ymd_and_hms(2030, 1, 2, 9, 30, 0).unwrap().timestamp_millis();
        assert_eq!(parse_when("2030-01-02T09:30").unwrap(), local);
        assert_eq!(parse_when(" 2030-01-02 09:30 ").unwrap(), local);
        assert!(parse_when("tomorrow").is_err());
        assert!(when_label(local).contains("(your time, UTC"));
    }

    #[test]
    fn the_reviewed_message_survives_its_round_trip() {
        let att = |blob: &str| jmap::Attachment { blob_id: blob.into(), name: format!("{blob}.txt"), mime: "text/plain".into(), size: 7 };
        let o = jmap::Outgoing {
            from: "a@example.test".into(), to: "b@example.test".into(), subject: "S".into(), text: "T".into(),
            html: Some("<p>T</p>".into()), attachments: vec![att("x")], inline: vec![("c@id".into(), att("y"))],
            in_reply_to: vec!["m@id".into()], references: vec!["m@id".into()], answering: Some("M".into()),
            replaces_draft: Some("D".into()), read_receipt: true, request_dsn: true, priority: -1,
            keywords: vec!["$label:work".into()], identity_id: Some("i1".into()), rich_compose: Some(true),
            draft_signature: Some((1, 2)), missing_files: vec![("gone.pdf".into(), 3)],
            ..Default::default()
        };
        let back = outgoing_from(&outgoing_json(&o)).unwrap();
        let ident = json!({"id": "i1", "email": "a@example.test"});
        assert_eq!(jmap::build_email_object(&back, &ident, "drafts", true, "a").unwrap(),
            jmap::build_email_object(&o, &ident, "drafts", true, "a").unwrap());
        assert_eq!(back.inline[0].0, "c@id");
        assert_eq!(back.replaces_draft.as_deref(), Some("D"));
        assert_eq!((back.read_receipt, back.request_dsn, back.priority), (true, true, -1));
    }
}

#[cfg(test)]
#[path = "writing_tests.rs"]
mod tool_tests;
