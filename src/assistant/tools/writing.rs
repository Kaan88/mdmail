//! Assistant compose, draft and send tools (5.7). The approval describes the same prepared
//! envelope and body the tool will use, including automatic reply recipients and identity Bcc.
use super::mail::{self, one_message, str_arg, str_list_arg, Login, Target};
use super::{bool_, obj, str_, str_list, Ctx, Outcome, Risk, Tool};
use crate::{compose, jmap, recipients, rte};
use mail_parser::{Encoding, HeaderForm};
use super::attachment::{decode_text, declared_charset};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) fn tools() -> Vec<Tool> {
    let params = json!({
        "to": str_list("Recipients. Omit to use the default reply recipients."),
        "cc": str_list(""), "bcc": str_list(""),
        "subject": str_("Subject (replies and forwards get one automatically)."),
        "body": str_("The text you write. The original is quoted automatically."),
        "from": str_("Sending address or identity id from list_accounts. Omit for the default identity."),
        "replyTo": mail::ref_schema(), "replyAll": bool_(""), "forward": mail::ref_schema()
    });
    vec![
        Tool {
            name: "open_compose", risk: Risk::Change,
            description: "Open a new message, reply or forward in the composer for the user to review. Prefer this unless the user clearly asked to send.",
            parameters: obj(params.clone(), &[]), describe: Some(describe_open), details: None,
            confirm_label: None, run: Some(open), timeout_ms: None,
        },
        Tool {
            name: "save_draft", risk: Risk::Change,
            description: "Write a message, reply or forward and save it to Drafts without sending.",
            parameters: obj(params.clone(), &[]), describe: Some(describe_draft), details: Some(details),
            confirm_label: None, run: Some(save), timeout_ms: Some(60_000),
        },
        Tool {
            name: "send_message", risk: Risk::Confirm,
            description: "Send an email (new, reply or forward) right away. The user always reviews the full message and must click Send. Only when explicitly asked to send.",
            parameters: obj(params, &["body"]), describe: Some(describe_send), details: Some(details),
            confirm_label: Some(|_| Some("Send email".into())), run: Some(send), timeout_ms: Some(180_000),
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

fn sender(a: &Value, ctx: &Ctx, thread: Option<&mail::MessageId>) -> Result<(Target, Vec<Value>, Value), String> {
    let from = str_arg(a, "from").trim();
    if let Some(msg) = thread {
        let t = mail::resolve(&*ctx.mail, msg.message())?;
        // The current composer cannot save or submit from a shared mail account.
        if t.client.account_for("urn:ietf:params:jmap:submission") != t.account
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

fn check_outgoing(ctx: &Ctx, t: &Target, calls: &[Value], original: &Value, details: Option<&str>, links: Option<&str>) -> Result<(), String> {
    let redactor = ctx.settings.provider_redactor();
    let blocked = |reason: &str| {
        ctx.host.refuse(reason);
        reason.to_owned()
    };
    if calls.iter().any(|call| redactor.contains_in_json(call))
        || details.into_iter().chain(links).any(|text| redactor.outgoing_text(text) != text) {
        return Err(blocked(OUTGOING_KEY));
    }

    let mut parts = vec![&calls[0][1]["create"]["d"]["bodyStructure"]];
    while let Some(part) = parts.pop() {
        if let Some(children) = part["subParts"].as_array() { parts.extend(children); }
        let Some(blob) = part["blobId"].as_str() else { continue; };
        let mime = str_arg(part, "type");
        let name = str_arg(part, "name");
        // Email/get supplies charset separately for forwarded and inline blobs.
        let charsets = original["attachments"].as_array().into_iter().flatten()
            .filter(|source| source["blobId"] == *blob)
            .filter_map(|source| source["charset"].as_str());
        let bytes = t.send(ctx, false, || t.client.download_capped(&t.account, blob, mime, super::jmap::BLOB_INSPECT_LIMIT))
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

fn prepare(a: &mut Value, ctx: &Ctx, intent: Intent) -> Result<String, String> {
    use compose::ComposeKind as Kind;
    if intent == Intent::Send && !a["body"].is_string() {
        return Err("Give the text to send.".into());
    }
    let (kind, thread, label) = if !a["replyTo"].is_null() {
        let all = a["replyAll"].as_bool() == Some(true);
        (if all { Kind::ReplyAll } else { Kind::Reply }, Some(one_message(a, "replyTo")?),
            if all { "reply to all" } else { "reply" })
    } else if !a["forward"].is_null() {
        (Kind::Forward, Some(one_message(a, "forward")?), "forward")
    } else {
        (Kind::New, None, "new message")
    };
    let (t, ids, mut ident) = sender(a, ctx, thread.as_ref())?;
    let original = thread.as_ref().map(|m| t.email_body(ctx, &m.id)).transpose()?;
    let mine: Vec<String> = ids.iter().filter_map(|i| i["email"].as_str().map(str::to_owned)).collect();

    // These editor states are thread-local. The tool's prepare worker starts with a fresh
    // editor, so this reuses normal quoting, reply-all and attachment handling without
    // changing whatever the user has open on the UI thread.
    let defaults = compose::start_for_login(kind, original.as_ref(), &t.client.username, &mine, t.client.login_key());
    let body = str_arg(a, "body");
    if !body.is_empty() {
        let mut doc = rte::doc();
        let mut blocks = rte::html::import_text(body);
        if original.is_some() {
            blocks.append(&mut doc.blocks);
        }
        rte::set_doc(rte::model::Doc { blocks });
    }
    let recipient = |key: &str, default: String| -> Result<String, String> {
        if a.get(key).is_none() || (key == "to" && thread.is_some() && a[key].as_array().is_some_and(Vec::is_empty)) {
            return Ok(default);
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
    let fields = compose::Fields {
        to: recipient("to", defaults.to)?, cc: recipient("cc", defaults.cc)?,
        bcc: recipient("bcc", defaults.bcc)?,
        subject: a["subject"].as_str().unwrap_or(&defaults.subject).to_owned(),
        plain: original.is_none(),
        ..Default::default()
    };
    if a["from"].as_str().is_none_or(|v| v.trim().is_empty()) && thread.is_some() {
        if let Some((i, _)) = compose::resolve_reply_identity(&ids, &defaults.reply, false, "") {
            ident = ids[i].clone();
        }
    }
    let mut message = compose::outgoing(&fields);
    message.from = str_arg(&ident, "email").to_owned();
    message.identity_id = ident["id"].as_str().map(str::to_owned);
    if message.identity_id.is_none() { return Err(no_identity(&message.from)); }

    let rcpts: Vec<String> = [&message.to, &message.cc, &message.bcc].into_iter()
        .flat_map(|v| jmap::parse_addresses(v)).filter_map(|v| v["email"].as_str().map(str::to_owned)).collect();
    if intent == Intent::Send && rcpts.is_empty() { return Err("Add at least one recipient.".into()); }
    let extra = if intent == Intent::Send {
        crate::identities::identity_bcc_extra(&message.to, &message.cc, &message.bcc, &ident)
    } else { Vec::new() };
    let bcc = [&message.bcc[..]].into_iter().filter(|s| !s.is_empty()).chain(extra.iter().map(String::as_str)).collect::<Vec<_>>().join(", ");
    let verb = match intent { Intent::Open => "Open a", Intent::Draft => "Save a draft", Intent::Send => "Send" };
    let subject = if message.subject.is_empty() { String::new() } else { format!(" “{}”", shown_subject(&message.subject)) };
    let recipients = [(&message.to[..], ""), (&message.cc[..], "cc "), (&bcc[..], "bcc ")]
        .into_iter().filter(|(s, _)| !s.is_empty()).map(|(s, prefix)| format!("{prefix}{s}")).collect::<Vec<_>>().join(", ");
    let to = if recipients.is_empty() { String::new() } else { format!(" to {recipients}") };
    let mut approval_account = jmap::header_from(&message, &ident, &t.client.username)["email"]
        .as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    // the address the mail really goes out from, not a wildcard identity such as *@example.com
    let from = approval_account.as_deref().unwrap_or(&message.from);
    let mut description = format!("{verb} {label}{subject}{to} from {from}");
    let mut calls = vec![];
    let mut details = None;
    let mut links = None;
    let mut link_count = None;
    if intent == Intent::Open {
        description.push_str(" in the composer (not sent)");
    } else {
        let roles = t.send(ctx, false, || t.client.role_ids())?;
        let drafts = roles.get("drafts").ok_or("No Drafts folder.")?;
        let email = jmap::build_email_object(&message, &ident, drafts, true, &t.client.username)?;
        if let Some(addr) = email["from"][0]["email"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            approval_account = Some(addr.to_owned());
        }
        details = Some(prepared_details(&email, &message, &extra));
        if intent == Intent::Send {
            if let Some((text, count)) = html_link_details(&email) {
                links = Some(text);
                link_count = Some(count);
            }
        }
        calls.push(json!(["Email/set", {"accountId": t.account, "create": {"d": email}}, "e"]));
        if intent == Intent::Send {
            let sent = roles.get("sent").ok_or("No Sent folder.")?;
            let mut submission = json!({"emailId": "#d", "identityId": message.identity_id});
            if let Some(envelope) = jmap::send_envelope(&message.from, &message.from, None, &rcpts, &extra) {
                submission["envelope"] = envelope;
            }
            let patch_key = |id: &str| id.replace('~', "~0").replace('/', "~1");
            calls.push(json!(["EmailSubmission/set", {
                "accountId": t.account, "create": {"s": submission},
                "onSuccessUpdateEmail": {"#s": {
                    (format!("mailboxIds/{}", patch_key(drafts))): null,
                    (format!("mailboxIds/{}", patch_key(sent))): true,
                    "keywords/$draft": null
                }}
            }, "s"]));
        }
        check_outgoing(ctx, &t, &calls, original.as_ref().unwrap_or(&Value::Null), details.as_deref(), links.as_deref())?;
    }
    a["_prepared"] = json!({
        "login": t.login, "account": t.account, "generation": t.generation(),
        "identity": message.identity_id, "from": message.from, "approvalAccount": approval_account,
        "to": fields.to, "cc": fields.cc, "bcc": fields.bcc, "subject": fields.subject,
        "original": original, "details": details, "htmlLinks": links, "htmlLinkCount": link_count, "calls": calls,
        "assistantOrigins": thread.into_iter().collect::<Vec<_>>(),
        "answering": message.answering, "forwarding": message.forwarding,
    });
    Ok(description)
}

/// The subject as the approval card shows it: one line, at most 120 characters.
fn shown_subject(subject: &str) -> String {
    let line = crate::assistant::context::one_line(subject);
    if line.chars().count() <= 120 { return line; }
    format!("{}…", line.chars().take(119).collect::<String>().trim_end())
}

/// Walk the prepared MIME tree. JMAP creation takes blob ids, so resolve each emitted
/// blob's size from the attachments that supplied those ids to the builder.
fn prepared_details(email: &Value, outgoing: &jmap::Outgoing, extra: &[String]) -> String {
    use std::fmt::Write;
    let addresses = |key: &str| crate::assistant::context::addresses(&email[key]).join(", ");
    let bcc = [addresses("bcc")].into_iter().filter(|s| !s.is_empty())
        .chain(extra.iter().cloned()).collect::<Vec<_>>().join(", ");
    let mut detail = format!("From: {}\nSubject: {}\nTo: {}\nCc: {}\nBcc: {bcc}\nReply-To: {}\n",
        addresses("from"), str_arg(email, "subject"), addresses("to"), addresses("cc"), addresses("replyTo"));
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

fn open(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = target(a, ctx)?;
    t.send(ctx, true, || ctx.host.compose(a))?;
    Ok(with_draft_target(Outcome::ok("Open in the composer. The user will review and send it."), a, &t))
}

fn execute(a: &Value, ctx: &Ctx, send: bool) -> Result<Outcome, String> {
    let t = target(a, ctx)?;
    let p = &a["_prepared"];
    let count = if send { 2 } else { 1 };
    let calls = p["calls"].as_array().filter(|calls| calls.len() == count).ok_or("Missing the reviewed message.")?;
    check_outgoing(ctx, &t, calls, &p["original"], p["details"].as_str(), p["htmlLinks"].as_str())?;
    if t.client.max_calls() < count { return Err("The server cannot accept the complete mail request.".into()); }
    let using: Vec<&str> = t.client.caps.iter().map(String::as_str).collect();
    let mut origins: Vec<mail::MessageId> = serde_json::from_value(p["assistantOrigins"].clone()).unwrap_or_default();
    origins.extend(ctx.host.draft_origins());
    let reservation = crate::recovery::new_id();
    let responses = t.send(ctx, true, || {
        crate::assistant::draft_origins::prepare(&t.login, &t.account, &reservation, "d", &origins);
        t.client.request_using(&using, p["calls"].clone())
    })
        .map_err(|e| {
            if e == super::STOPPED || e == super::LOGGED_OUT { e }
            else { format!("The server did not confirm the mail request. Check the account before retrying. {e}") }
        })?;
    let response = |call: &str, method: &str| -> Result<&Value, String> {
        let r = responses.iter().find(|r| r[2] == call).ok_or("The server did not confirm the mail request. Check before retrying.")?;
        if r[0] == "error" { return Err(jmap::set_error(&r[1])); }
        if r[0] != method { return Err("The server did not confirm the mail request. Check before retrying.".into()); }
        Ok(&r[1])
    };
    let draft_id = jmap::created_id(response("e", "Email/set")?, "d")?;
    crate::assistant::draft_origins::bind(&t.login, &t.account, &reservation, "d", &draft_id);
    if !send { return Ok(with_draft_target(Outcome::ok("Saved to Drafts."), a, &t)); }
    let result = response("s", "EmailSubmission/set").and_then(|r| jmap::created_id(r, "s"));
    if let Err(e) = result {
        return Err(format!("Sending was not confirmed. The message was saved to Drafts before submission. Check Drafts and Sent before retrying. {e}"));
    }
    // Best-effort bookkeeping after confirmed submission. Failure does not make it safe to
    // submit again, and the checkpoint prevents this second request from starting after Stop.
    if let Some(id) = p["answering"].as_str() {
        let patch = jmap::answered_patch(p["forwarding"] == true, jmap::mark_read_on_reply());
        let _ = mail::update(ctx, &t, &[id.to_owned()], &patch);
    }
    Ok(with_draft_target(Outcome::ok("Sent."), a, &t))
}

fn save(a: &Value, ctx: &Ctx) -> Result<Outcome, String> { execute(a, ctx, false) }
fn send(a: &Value, ctx: &Ctx) -> Result<Outcome, String> { execute(a, ctx, true) }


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
