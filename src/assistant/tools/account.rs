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

/// The form after the call's fields: each given one replaces the form's.
fn apply_fields(a: &Value, f: &mut Form, plain: bool) -> Result<(), String> {
    for (key, field) in [("name", &mut f.name), ("replyTo", &mut f.reply_to), ("bcc", &mut f.bcc)] {
        if let Some(v) = a.get(key).filter(|v| !v.is_null()) { *field = v.as_str().ok_or(format!("Give {key} as text."))?.to_owned(); }
    }
    let html = match a.get("html").filter(|v| !v.is_null()) {
        Some(v) => v.as_bool().ok_or("Give html as true or false.")? && !plain,
        None => f.html,
    };
    match a.get("signature").filter(|v| !v.is_null()) {
        Some(v) => f.signature = v.as_str().ok_or("Give the signature as text.")?.to_owned(),
        None if html != f.html => f.signature = ids::switch_format(&f.signature, html),
        None => {}
    }
    f.html = html;
    Ok(())
}

fn form_json(f: &Form) -> Value {
    json!({"name": f.name, "email": f.email, "replyTo": f.reply_to, "bcc": f.bcc, "signature": f.signature, "html": f.html})
}

fn form_from(v: &Value) -> Form {
    Form { name: str_arg(v, "name").into(), email: str_arg(v, "email").into(), reply_to: str_arg(v, "replyTo").into(),
        bcc: str_arg(v, "bcc").into(), signature: v["signature"].as_str().unwrap_or("").into(), html: v["html"] == true }
}

fn form_lines(f: &Form) -> String {
    let line = super::super::super::context::one_line;
    let signature = if f.html { ids::text_from_html(&f.signature) } else { f.signature.clone() };
    format!("Name: {}\nEmail: {}\nReply-to: {}\nBcc: {}\nSignature{}:\n{}", line(&f.name), line(&f.email),
        line(&f.reply_to), line(&f.bcc), if f.html { " (formatted)" } else { "" }, signature.trim())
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
    Ok(format!("Add sending address {} to {}", f.email.trim(), mail::account_name(&t.client, &t.account)))
}

fn add_identity(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = super::super::records::approved(ctx, SUBMISSION, &a["_target"])?;
    let f = form_from(&a["_form"]);
    let id = t.send(ctx, true, || ids::create(&t.client, &f))?;
    Ok(Outcome::ok(format!("Added {} (identity {id}).", f.email.trim())))
}

fn find_identity<'a>(list: &'a [Value], spec: &str) -> Result<&'a Value, String> {
    if let Some(i) = list.iter().find(|i| i["id"] == spec) { return Ok(i); }
    let named: Vec<_> = list.iter().filter(|i| i["email"].as_str().is_some_and(|e| e.eq_ignore_ascii_case(spec.trim()))).collect();
    match named.as_slice() {
        [one] => Ok(*one),
        [] => Err(format!("No sending address \"{spec}\". Use list_identities.")),
        _ => Err(format!("Several identities send as \"{spec}\". Give its id from list_identities.")),
    }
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
    a["_details"] = json!(format!("Before\n{}\n\nAfter\n{}", form_lines(&before), form_lines(&f)));
    Ok(format!("Change sending address {} on {}", str_arg(&old, "email"), mail::account_name(&t.client, &t.account)))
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

/// How a reviewed unsubscribe goes: the reader's two automatic ways, never a link from the body.
fn unsubscribe_plan(ctx: &Ctx, t: &Target, id: &mail::MessageId) -> Result<(Value, Value), String> {
    let rows = t.mail_content(ctx, json!({"ids": [id.id], "properties": ["id", "subject", "from", "to", "cc", "keywords", "mailboxIds", "headers"]}))?;
    let m = rows.into_iter().find(|r| r["id"] == id.id.as_str()).ok_or_else(|| mail::gone(id.message()))?;
    if m["keywords"]["$phishing"] == true {
        return Err("This message is marked as phishing, so it is not unsubscribed from. Suggest deleting it or marking it as junk instead.".into());
    }
    let headers = m["headers"].as_array().cloned().unwrap_or_default();
    let list = crate::reader::header(&headers, "List-Unsubscribe")
        .and_then(|h| crate::reader::parse_unsubscribe(&h, crate::reader::header(&headers, "List-Unsubscribe-Post").as_deref()))
        .ok_or("This message has no usable List-Unsubscribe header, so it cannot be unsubscribed here. Don't follow unsubscribe links from the message text.")?;
    let boxes = t.send(ctx, false, || t.client.mailboxes())?;
    let roles: Vec<String> = m["mailboxIds"].as_object().into_iter().flatten().filter(|(_, on)| **on == true)
        .map(|(folder, _)| boxes.iter().find(|b| b["id"] == folder.as_str()).and_then(|b| b["role"].as_str()).unwrap_or("").to_owned()).collect();
    let host = crate::avatars::host_of(&t.client.base);
    let trust = crate::auth::assess(&headers, &crate::auth::Origin::of(&m, &host, &roles));
    let from = m["from"][0]["email"].as_str().unwrap_or("");
    let plan = match (&list.http, list.mailto.as_deref().and_then(crate::reader::unsubscribe_mailto)) {
        (Some(url), _) if list.one_click && crate::reader::dkim_pass(&trust, from) => json!({"how": "post", "url": url}),
        (_, Some((to, subject, body))) => json!({"how": "mail", "to": to, "subject": subject, "body": body}),
        (Some(url), None) => return Err(format!("This list only offers an unsubscribe web page on {}, which the assistant does not open. Tell the user to open the message and use Unsubscribe in the reader.", url_host(url))),
        (None, None) => return Err("The unsubscribe address is not valid.".into()),
    };
    Ok((plan, m))
}

fn url_host(url: &str) -> String {
    reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_else(|| "an unknown site".into())
}

fn describe_unsubscribe(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let id = mail::one_message(a, "id")?;
    let t = mail::resolve(ctx.mail.as_ref(), id.message())?;
    let (plan, m) = unsubscribe_plan(ctx, &t, &id)?;
    let line = super::super::super::context::one_line;
    let subject = line(str_arg(&m, "subject"));
    let (text, details) = if plan["how"] == "post" {
        let url = str_arg(&plan, "url");
        (format!("Unsubscribe from “{subject}” with one click: a request to {}.", url_host(url)),
            format!("One-click unsubscribe (RFC 8058), vouched for by the sender's signature\nURL: {}", line(url)))
    } else {
        let to = str_arg(&plan, "to");
        (format!("Unsubscribe from “{subject}”: send an unsubscribe email to {to} from your account."),
            format!("To: {to}\nSubject: {}\nBody: {}", line(plan["subject"].as_str().unwrap_or("Unsubscribe")), line(plan["body"].as_str().unwrap_or(""))))
    };
    a["_plan"] = plan;
    a["_details"] = json!(details);
    Ok(text)
}

fn unsubscribe(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let id = mail::one_message(a, "id")?;
    let t = mail::resolve(ctx.mail.as_ref(), id.message())?;
    let (plan, m) = unsubscribe_plan(ctx, &t, &id)?;
    if plan != a["_plan"] { return Err("The message's unsubscribe details changed after review. Ask again.".into()); }
    if plan["how"] == "post" {
        let url = str_arg(&plan, "url").to_owned();
        t.send(ctx, true, || crate::reader::one_click_post(&url))?;
        return Ok(Outcome::ok(format!("Unsubscribed with one click at {}.", url_host(&url))));
    }
    let to = str_arg(&plan, "to").to_owned();
    let (subject, body) = (plan["subject"].as_str().map(str::to_owned), plan["body"].as_str().map(str::to_owned));
    t.send(ctx, true, || crate::reader::send_unsubscribe(&t.client, &m, to.clone(), subject, body))?;
    Ok(Outcome::ok(format!("Sent the unsubscribe email to {to}.")))
}

#[cfg(test)]
#[path = "account_tests.rs"]
mod tests;
