//! Account tools that Settings and the reader offer: sending addresses with their signatures
//! (Settings > Account), and leaving a mailing list through its List-Unsubscribe header.
use super::super::mail::{self, str_arg, Target};
use super::super::{bool_, json as show, obj, str_, Ctx, Outcome, Risk, Tool};
use super::{account_arg, chosen_login};
use crate::identities::{self as ids, Form};
use serde_json::{json, Value};

const SUBMISSION: &str = "urn:ietf:params:jmap:submission";

pub(super) fn tools() -> Vec<Tool> {
    let tool = |name, description, parameters, risk, run| Tool {
        name, description, parameters, risk, describe: None, details: None, confirm_label: None, run: Some(run), timeout_ms: None,
    };
    let confirm = |name, description, parameters, describe, label, run| Tool {
        describe: Some(describe), details: Some(|a: &Value| a["_details"].as_str().map(str::to_owned)), confirm_label: Some(label),
        ..tool(name, description, parameters, Risk::Confirm, run)
    };
    let fields = |extra: Value| {
        let mut o = json!({
            "name": str_("The name recipients see."),
            "replyTo": str_("Reply-to addresses, separated by commas. Empty clears them."),
            "bcc": str_("Addresses that get a blind copy of everything sent from this address, separated by commas. Empty clears them."),
            "signature": str_("The signature: plain text, or HTML when html is true. Empty clears it."),
            "html": bool_("Whether the signature is formatted (HTML)."),
            "account": account_arg(),
        });
        for (k, v) in extra.as_object().into_iter().flatten() { o[k] = v.clone(); }
        o
    };
    vec![
        tool("list_identities", "List an account's sending addresses (identities) with their name, reply-to, bcc and signature, as Settings > Account shows them.",
            obj(json!({"account": account_arg()}), &[]), Risk::Read, list_identities),
        confirm("add_identity", "Add a sending address with its name, reply-to, bcc and signature, as Settings > Account > Add address does. The server decides which addresses may be used. The user is always asked first.",
            obj(fields(json!({"email": str_("The address to send from.")})), &["email"]), describe_add, |_| Some("Add address".into()), add_identity),
        confirm("edit_identity", "Change a sending address's name, reply-to, bcc or signature, as Settings > Account > Edit does. Give only what changes; the address itself cannot change. The user is always asked first.",
            obj(fields(json!({"identity": str_("Identity id or email address from list_identities.")})), &["identity"]), describe_edit, |_| Some("Save changes".into()), edit_identity),
        confirm("unsubscribe", "Leave a mailing list through the message's List-Unsubscribe header, as the reader's Unsubscribe does: a one-click request when the sender's signature vouches for it, else the list's unsubscribe email. Never follows links in the message body, and refuses mail marked as phishing. Only when the user asked. The user is always asked first and sees exactly where it goes.",
            obj(json!({"id": mail::ref_schema()}), &["id"]), describe_unsubscribe, |_| Some("Unsubscribe".into()), unsubscribe),
    ]
}

// ---------------------------------------------------------------- identities

fn identity_target(ctx: &Ctx, a: &Value) -> Result<Target, String> {
    let login = chosen_login(ctx, a)?;
    if !login.client.has(SUBMISSION) { return Err("This account has no sending addresses.".into()); }
    Ok(Target::for_account(login.clone(), &login.client.account_for(SUBMISSION)))
}

fn identities_of(ctx: &Ctx, t: &Target) -> Result<Vec<Value>, String> {
    t.send(ctx, false, || t.client.identities())
}

/// With Composing > Plain text only on, signatures are edited as plain text (as Settings does).
fn plain_only() -> bool { crate::settings::bool_pref("plainTextMode", false) }

fn list_identities(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = identity_target(ctx, a)?;
    let list: Vec<Value> = identities_of(ctx, &t)?.iter().map(|i| json!({
        "id": i["id"], "name": i["name"], "email": i["email"],
        "replyTo": ids::list_text(&i["replyTo"]), "bcc": ids::list_text(&i["bcc"]),
        "signature": ids::plain_signature(i),
        "formattedSignature": i["htmlSignature"].as_str().is_some_and(ids::has_html_content),
        "mayDelete": i["mayDelete"] == true,
    })).collect();
    Ok(Outcome::ok(show(&json!({"login": t.login, "identities": list}))))
}

/// The form after the call's fields: each given one replaces the form's. A signature given
/// without `html` is plain text; `html: true` alone turns the current signature into HTML.
fn apply_fields(a: &Value, f: &mut Form, plain: bool) -> Result<(), String> {
    for (key, field) in [("name", &mut f.name), ("replyTo", &mut f.reply_to), ("bcc", &mut f.bcc)] {
        if let Some(v) = a.get(key).filter(|v| !v.is_null()) { *field = v.as_str().ok_or(format!("Give {key} as text."))?.to_owned(); }
    }
    let asked = match a.get("html").filter(|v| !v.is_null()) {
        Some(v) => Some(v.as_bool().ok_or("Give html as true or false.")?),
        None => None,
    };
    if plain && asked == Some(true) {
        return Err("Composing > Plain text only is on, so signatures are plain text. Give the signature without html.".into());
    }
    match a.get("signature").filter(|v| !v.is_null()) {
        Some(v) => {
            f.signature = v.as_str().ok_or("Give the signature as text.")?.to_owned();
            f.html = asked.unwrap_or(false);
        }
        None => if let Some(html) = asked.filter(|html| *html != f.html) {
            f.signature = ids::switch_format(&f.signature, html);
            f.html = html;
        },
    }
    Ok(())
}

fn form_json(f: &Form) -> Value {
    json!({"name": f.name, "email": f.email, "replyTo": f.reply_to, "bcc": f.bcc, "signature": f.signature, "html": f.html})
}

fn form_from(v: &Value) -> Form {
    Form { name: str_arg(v, "name").into(), email: str_arg(v, "email").into(), reply_to: str_arg(v, "replyTo").into(),
        bcc: str_arg(v, "bcc").into(), signature: v["signature"].as_str().unwrap_or("").into(), html: v["html"] == true }
}

fn line(text: &str) -> String { super::super::super::context::one_line(text) }

fn signature_text(f: &Form) -> String {
    (if f.html { ids::text_from_html(&f.signature) } else { f.signature.clone() }).trim().to_owned()
}

/// Every link target and image source a formatted signature keeps once it is cleaned for saving.
fn signature_targets(f: &Form) -> Vec<String> {
    if !f.html { return Vec::new(); }
    static IMG: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let clean = ids::clean_signature_html(&f.signature);
    let mut out: Vec<String> = crate::rte::html::outgoing_links(&clean).into_iter().map(|(_, url)| format!("Link: {}", line(&url))).collect();
    let img = IMG.get_or_init(|| regex::Regex::new(r#"(?i)<img\b[^>]*?\bsrc\s*=\s*(?:"([^"]*)"|'([^']*)')"#).unwrap());
    out.extend(img.captures_iter(&clean).filter_map(|c| c.get(1).or(c.get(2))).map(|m| format!("Image: {}", line(m.as_str()))));
    out
}

fn targets_text(f: &Form) -> String {
    let targets = signature_targets(f);
    if targets.is_empty() { String::new() } else { format!("\n\nSignature links and images\n{}", targets.join("\n")) }
}

fn form_lines(f: &Form) -> String {
    format!("Bcc: {}\nReply-to: {}\nName: {}\nEmail: {}{}\n\nSignature{}:\n{}", line(&f.bcc), line(&f.reply_to), line(&f.name),
        line(&f.email), targets_text(f), if f.html { " (formatted)" } else { "" }, signature_text(f))
}

/// The headline's word on a formatted signature that reaches outside: its links and pictures.
fn signature_note(f: &Form, before: Option<&Form>) -> String {
    if before.is_some_and(|b| b.signature == f.signature && b.html == f.html) { return String::new(); }
    let outside = signature_targets(f).iter().filter(|t| t.contains("http://") || t.contains("https://")).count();
    match outside {
        0 => String::new(),
        1 => " The formatted signature has 1 web link or picture (listed first below).".into(),
        n => format!(" The formatted signature has {n} web links or pictures (listed first below)."),
    }
}

/// The plain words for an automatic Bcc and a Reply-to, which change where mail goes.
fn routing_notes(f: &Form, before: Option<&Form>) -> String {
    let mut out = String::new();
    let changed = |now: &str, was: Option<&str>| !now.trim().is_empty() && was.is_none_or(|was| was.trim() != now.trim());
    if changed(&f.bcc, before.map(|b| b.bcc.as_str())) {
        out.push_str(&format!(" Every message sent from {} will also be blind-copied to {}.", line(f.email.trim()), line(f.bcc.trim())));
    }
    if changed(&f.reply_to, before.map(|b| b.reply_to.as_str())) {
        out.push_str(&format!(" Replies will go to {}.", line(f.reply_to.trim())));
    }
    out
}

fn describe_add(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let t = identity_target(ctx, a)?;
    let plain = plain_only();
    let mut f = Form { email: str_arg(a, "email").to_owned(), ..Form::default() };
    apply_fields(a, &mut f, plain)?;
    if let Some(e) = ids::validate(&f, None, plain) { return Err(e); }
    a["_target"] = super::super::records::pin(&t);
    a["_form"] = form_json(&f);
    a["_details"] = json!(form_lines(&f));
    Ok(format!("Add sending address {} to {}.{}{}", line(f.email.trim()), mail::account_name(&t.client, &t.account),
        routing_notes(&f, None), signature_note(&f, None)))
}

fn add_identity(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = super::super::records::approved(ctx, SUBMISSION, &a["_target"])?;
    let f = form_from(&a["_form"]);
    let id = t.send(ctx, true, || ids::create(&t.client, &f))?;
    Ok(Outcome::ok(format!("Added {} (identity {id}).", f.email.trim())))
}

fn find_identity<'a>(list: &'a [Value], spec: &str) -> Result<&'a Value, String> {
    let spec = spec.trim();
    if let Some(i) = list.iter().find(|i| i["id"] == spec) { return Ok(i); }
    let named: Vec<_> = list.iter().filter(|i| i["email"].as_str().is_some_and(|e| e.trim().eq_ignore_ascii_case(spec))).collect();
    match named.as_slice() {
        [one] => Ok(*one),
        [] => Err(format!("No sending address \"{spec}\". Use list_identities.")),
        _ => Err(format!("Several identities send as \"{spec}\". Give its id from list_identities.")),
    }
}

/// The edit card: what changes first (routing at the top), then the signature as it will be saved.
fn edit_details(before: &Form, f: &Form) -> String {
    let mut rows = Vec::new();
    for (label, was, now) in [("Bcc", &before.bcc, &f.bcc), ("Reply-to", &before.reply_to, &f.reply_to), ("Name", &before.name, &f.name)] {
        if was.trim() != now.trim() {
            let show = |s: &str| if s.trim().is_empty() { "(none)".to_owned() } else { line(s) };
            rows.push(format!("{label}: {} → {}", show(was), show(now)));
        }
    }
    let signature_changed = before.signature != f.signature || before.html != f.html;
    let mut out = format!("Changes\n{}", rows.join("\n"));
    if signature_changed {
        // the links and pictures first: the signature text can be long and the box scrolls
        out.push_str(&targets_text(f));
        out.push_str(&format!("\n\nSignature{}:\n{}", if f.html { " (formatted)" } else { "" }, signature_text(f)));
    }
    out.push_str(&format!("\n\nUnchanged\nEmail: {}", line(&f.email)));
    out
}

fn describe_edit(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let t = identity_target(ctx, a)?;
    let list = identities_of(ctx, &t)?;
    let old = find_identity(&list, str_arg(a, "identity"))?.clone();
    let plain = plain_only();
    let before = ids::form_of(Some(&old), plain);
    let mut f = before.clone();
    apply_fields(a, &mut f, plain)?;
    if let Some(e) = ids::validate(&f, Some(&old), plain) { return Err(e); }
    let patch = ids::update_patch(&old, &f, plain);
    if patch.as_object().is_none_or(|p| p.is_empty()) { return Err("That would not change the address.".into()); }
    a["_target"] = super::super::records::pin(&t);
    a["_identity"] = old.clone();
    a["_patch"] = patch;
    a["_details"] = json!(edit_details(&before, &f));
    Ok(format!("Change sending address {} on {}.{}{}", line(str_arg(&old, "email")), mail::account_name(&t.client, &t.account),
        routing_notes(&f, Some(&before)), signature_note(&f, Some(&before))))
}

fn edit_identity(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = super::super::records::approved(ctx, SUBMISSION, &a["_target"])?;
    let reviewed = &a["_identity"];
    let id = str_arg(reviewed, "id");
    let now = identities_of(ctx, &t)?;
    if now.iter().find(|i| i["id"] == id) != Some(reviewed) {
        return Err("The address changed after review. Look at it again before changing it.".into());
    }
    t.send(ctx, true, || ids::update(&t.client, id, a["_patch"].clone()))?;
    Ok(Outcome::ok(format!("Saved {}.", str_arg(reviewed, "email"))))
}

// ---------------------------------------------------------------- unsubscribe

/// Control, format, bidi and zero-width characters, which can make an address read as another.
pub(super) fn has_hidden_chars(s: &str) -> bool {
    s.chars().any(|c| c.is_control() || matches!(c, '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}'
        | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}'))
}

/// The reviewed plan of an unsubscribe and what the card says about it.
struct Unsubscribe { plan: Value, message: Value, warning: String }

/// How a reviewed unsubscribe goes: the reader's two automatic ways, never a link from the body.
/// The plan pins the login, the account and, for an email, the identity it goes out from.
fn unsubscribe_plan(ctx: &Ctx, t: &Target, id: &mail::MessageId) -> Result<Unsubscribe, String> {
    let rows = t.mail_content(ctx, json!({"ids": [id.id], "properties": ["id", "subject", "from", "to", "cc", "keywords", "mailboxIds", "headers"]}))?;
    let m = rows.into_iter().find(|r| r["id"] == id.id.as_str()).ok_or_else(|| mail::gone(id.message()))?;
    if m["keywords"]["$phishing"] == true {
        return Err("This message is marked as phishing, so it is not unsubscribed from. Suggest deleting it or marking it as junk instead.".into());
    }
    let boxes = t.send(ctx, false, || t.client.mailboxes())?;
    let roles: Vec<String> = m["mailboxIds"].as_object().into_iter().flatten().filter(|(_, on)| **on == true)
        .map(|(folder, _)| boxes.iter().find(|b| b["id"] == folder.as_str()).and_then(|b| b["role"].as_str()).unwrap_or("").to_owned()).collect();
    if m["keywords"]["$junk"] == true || roles.iter().any(|r| r == "junk") {
        return Err("This message is in Junk. Unsubscribing would tell a spammer the address works, so it is not done; suggest deleting it instead.".into());
    }
    if let Some(role) = roles.iter().find(|r| matches!(r.as_str(), "sent" | "drafts" | "trash")) {
        return Err(format!("This message is in {}, so it is not unsubscribed from. Use a newsletter in your Inbox or another folder.",
            match role.as_str() { "sent" => "Sent", "drafts" => "Drafts", _ => "Trash" }));
    }
    let headers = m["headers"].as_array().cloned().unwrap_or_default();
    let list = crate::reader::header(&headers, "List-Unsubscribe")
        .and_then(|h| crate::reader::parse_unsubscribe(&h, crate::reader::header(&headers, "List-Unsubscribe-Post").as_deref()))
        .ok_or("This message has no usable List-Unsubscribe header, so it cannot be unsubscribed here. Don't follow unsubscribe links from the message text.")?;
    let host = crate::avatars::host_of(&t.client.base);
    let trust = crate::auth::assess(&headers, &crate::auth::Origin::of(&m, &host, &roles));
    let sender = m["from"][0]["email"].as_str().unwrap_or("");
    let target = super::super::records::pin(t);
    if let (Some(url), true) = (&list.http, list.one_click && crate::reader::dkim_pass(&trust, sender)) {
        let plan = json!({"how": "post", "url": url, "sender": sender, "target": target});
        return Ok(Unsubscribe { plan, message: m, warning: String::new() });
    }
    let Some((to, subject, body)) = list.mailto.as_deref().and_then(crate::reader::unsubscribe_mailto) else {
        return Err(match &list.http {
            Some(url) => format!("This list only offers an unsubscribe web page on {}, which the assistant does not open. Tell the user to open the message and use Unsubscribe in the reader.", url_host(url)),
            None => "The unsubscribe address is not valid.".into(),
        });
    };
    if has_hidden_chars(&to) || line(&to) != to {
        return Err("The unsubscribe address contains hidden or invisible characters, so no email is sent to it.".into());
    }
    let warning = match crate::auth::sender_check(&trust, sender).map(|check| check.status) {
        Some(crate::auth::CheckStatus::Failed) => return Err(format!(
            "The sender check failed for {}: the message may not be from who it claims, so no unsubscribe email is sent from your account.", line(sender))),
        Some(_) => format!(" Warning: the sender {} could not be verified.", line(sender)),
        // no results this server wrote and vouches for: nothing says who sent it
        None if !trust.trusted => format!(" Warning: the sender {} could not be verified.", line(sender)),
        None => String::new(),
    };
    // send from the address the newsletter reached, as the reader does, and only from there
    if !t.client.has(SUBMISSION) || t.client.account_for(SUBMISSION) != t.account || super::super::records::is_read_only(t) {
        return Err("This message's account cannot send mail, so the list's unsubscribe email cannot go out from it.".into());
    }
    let identities = ids::ordered_for_client(&identities_of(ctx, t)?, &t.client);
    let reached: Vec<String> = ["to", "cc"].iter().flat_map(|k| m[*k].as_array().cloned().unwrap_or_default())
        .filter_map(|a| a["email"].as_str().map(str::to_lowercase)).collect();
    // never a wildcard (*@domain) identity: it sends as the login address, not the one reached
    let identity = crate::mdn::pick_identity(&identities, &m)
        .filter(|i| i["email"].as_str().is_some_and(|e| !e.contains('*') && reached.contains(&e.to_lowercase())))
        .ok_or("This newsletter did not reach one of your own sending addresses (it may have come to a masked or catch-all address, or as a Bcc), so an unsubscribe email would reveal another of your addresses. Use Unsubscribe in the reader instead.")?;
    let plan = json!({"how": "mail", "to": to, "subject": subject, "body": body, "sender": sender, "target": target,
        "identity": identity["id"], "from": identity["email"], "name": identity["name"].as_str().unwrap_or("").trim(),
        "replyTo": ids::list_text(&identity["replyTo"]), "bcc": ids::list_text(&identity["bcc"])});
    Ok(Unsubscribe { plan, message: m, warning })
}

fn url_host(url: &str) -> String {
    reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_else(|| "an unknown site".into())
}

fn describe_unsubscribe(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let id = mail::one_message(a, "id")?;
    let t = mail::resolve(ctx.mail.as_ref(), id.message())?;
    let Unsubscribe { plan, message: m, warning } = unsubscribe_plan(ctx, &t, &id)?;
    let subject = line(str_arg(&m, "subject"));
    let sender = line(str_arg(&plan, "sender"));
    let account = mail::account_name(&t.client, &t.account);
    let (text, details, approval) = if plan["how"] == "post" {
        let url = str_arg(&plan, "url");
        (format!("Unsubscribe from “{subject}” (from {sender}) with one click: a request to {}.", url_host(url)),
            format!("Message from: {sender}\nAccount: {account}\nOne-click unsubscribe (RFC 8058), vouched for by the sender's signature\nURL: {}", line(url)),
            account.clone())
    } else {
        let (to, from, bcc) = (str_arg(&plan, "to"), line(str_arg(&plan, "from")), line(str_arg(&plan, "bcc")));
        let (name, reply_to) = (line(str_arg(&plan, "name")), line(str_arg(&plan, "replyTo")));
        let copy = if bcc.is_empty() { String::new() } else { format!(" It is also blind-copied to {bcc} (this address's automatic Bcc).") };
        let replies = if reply_to.is_empty() { String::new() } else { format!(" Replies go to {reply_to}.") };
        let shown_from = if name.is_empty() { from.clone() } else { format!("{name} <{from}>") };
        (format!("Unsubscribe from “{subject}” (from {sender}): send an unsubscribe email to {to} from {from}.{copy}{replies}{warning}"),
            format!("Message from: {sender}\nAccount: {account}\nFrom: {shown_from}{}\nTo: {to}{}\nSubject: {}\nBody: {}",
                if reply_to.is_empty() { String::new() } else { format!("\nReply-to: {reply_to}") },
                if bcc.is_empty() { String::new() } else { format!("\nBcc: {bcc}") },
                line(plan["subject"].as_str().unwrap_or("Unsubscribe")), line(plan["body"].as_str().unwrap_or(""))),
            from)
    };
    a["_plan"] = plan;
    a["_details"] = json!(details);
    a["_prepared"] = json!({"approvalAccount": approval});
    Ok(text)
}

fn unsubscribe(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let id = mail::one_message(a, "id")?;
    let t = mail::resolve(ctx.mail.as_ref(), id.message())?;
    let Unsubscribe { plan, .. } = unsubscribe_plan(ctx, &t, &id)?;
    if plan != a["_plan"] { return Err("The message's unsubscribe details changed after review. Ask again.".into()); }
    if plan["how"] == "post" {
        let url = str_arg(&plan, "url").to_owned();
        t.send(ctx, true, || crate::reader::one_click_post(&url))?;
        return Ok(Outcome::ok(format!("Unsubscribed with one click at {}.", url_host(&url))));
    }
    // the reviewed identity itself, never another on the same address (its Bcc, name or Reply-to
    // would not be the card's); the plan above was rebuilt from the server's identities just now
    let o = crate::jmap::Outgoing {
        identity_id: plan["identity"].as_str().map(str::to_owned),
        from: str_arg(&plan, "from").to_owned(), to: str_arg(&plan, "to").to_owned(),
        subject: plan["subject"].as_str().unwrap_or("Unsubscribe").to_owned(), text: plan["body"].as_str().unwrap_or("").to_owned(),
        ..Default::default()
    };
    t.send(ctx, true, || send_mail(&t.client, &o))?;
    Ok(Outcome::ok(format!("Sent the unsubscribe email to {} from {}.", o.to, o.from)))
}

#[cfg(not(test))]
fn send_mail(c: &crate::jmap::Client, o: &crate::jmap::Outgoing) -> Result<(), String> { c.send_message(o).map(|_| ()) }

/// Tests: the unsubscribe emails the tool handed over (From, To, Subject). The journaled send
/// itself is the composer's, tested with it.
#[cfg(test)]
static SENT: std::sync::Mutex<Vec<(String, String, String, Option<String>)>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
fn send_mail(_: &crate::jmap::Client, o: &crate::jmap::Outgoing) -> Result<(), String> {
    SENT.lock().unwrap().push((o.from.clone(), o.to.clone(), o.subject.clone(), o.identity_id.clone()));
    Ok(())
}

#[cfg(test)]
#[path = "account_tests.rs"]
mod tests;
