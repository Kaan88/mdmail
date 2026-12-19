//! Raw JMAP and window navigation tools (5.10–5.11).
use super::mail::{self, str_arg, str_list_arg, Login, Target};
use super::{json as pretty, obj, str_, str_list, Ctx, Navigation, NavigationTarget, Outcome, Risk, Tool, MAX_RESULT};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

pub(super) fn tools() -> Vec<Tool> {
    let p = || str_("");
    let account = || str_("Login key (server field from jmap_accounts). The active login is used if omitted.");
    let read = |name, description, parameters, run| Tool {
        name, description, parameters, risk: Risk::Read, describe: None,
        details: None, confirm_label: None, run: Some(run), timeout_ms: None,
    };
    let ui = |name, description, parameters, run| Tool {
        risk: Risk::Ui,
        ..read(name, description, parameters, run)
    };
    vec![
        ui("open_message", "Show a message in mdmail's reader.",
            obj(json!({"id": mail::ref_schema(), "where": {"type": "string", "enum": ["tab", "window"]}}), &["id"]), open_message),
        ui("show_folder", "Show a folder in the user's mail view.",
            obj(json!({"folder": str_("Folder name, path or id from list_folders.")}), &["folder"]), show_folder),
        ui("open_address_book", "Open mdmail's Contacts view.", obj(json!({}), &[]), open_address_book),
        read("jmap_accounts", "List JMAP login keys, account ids, capabilities and limits. Use before jmap_request.",
            obj(json!({}), &[]), accounts),
        read("jmap_request", "Read data through JMAP in one request, including ResultReferences. Use the named tools for changes.",
            obj(json!({"account": account(), "calls": {"type": "array", "items": obj(json!({
                "name": str_("A read-only JMAP method, for example Mailbox/get."),
                "args": {"type": "object"}, "callId": p()
            }), &["name"])}, "using": str_list("Extra capability URNs.")}), &["calls"]), request),
        Tool {
            risk: Risk::Confirm, describe: Some(describe_masked), details: Some(masked_details),
            confirm_label: Some(|_| Some("Create address".into())),
            ..read("create_masked_address", "Create an enabled masked address. The user always approves.",
                obj(json!({"account": account(), "accountId": p(), "description": p(), "website": p()}), &[]),
                create_masked)
        },
        read("jmap_download", "Preview a whole mail message by blob ID, with attachment placeholders. Use read_attachment to read attachment text.",
            obj(json!({"account": account(), "blobId": p(), "accountId": p(), "type": p()}), &["blobId"]), download),
        read("list_masked_addresses", "List the account's masked addresses (Settings > Password & sign-in): id, address, website, description and whether each is on.",
            obj(json!({"account": account(), "accountId": p()}), &[]), list_masked),
        Tool {
            risk: Risk::Confirm, describe: Some(describe_masked_update), details: Some(|a| a["_details"].as_str().map(str::to_owned)),
            confirm_label: Some(|_| Some("Save".into())),
            ..read("update_masked_address", "Turn a masked address on or off (off rejects new mail sent to it) or change its description. Give only what changes. The user always approves.",
                obj(json!({"account": account(), "accountId": p(), "address": str_("The masked address or its id from list_masked_addresses."),
                    "enabled": super::bool_("true = on, false = off (new mail to it is rejected)."), "description": str_("A new description; empty clears it.")}), &["address"]),
                update_masked)
        },
        Tool {
            risk: Risk::Confirm, describe: Some(describe_masked_delete), details: Some(|a| a["_details"].as_str().map(str::to_owned)),
            confirm_label: Some(|_| Some("Delete address".into())),
            ..read("delete_masked_address", "Delete a masked address for good. The user always approves.",
                obj(json!({"account": account(), "accountId": p(), "address": str_("The masked address or its id from list_masked_addresses.")}), &["address"]),
                delete_masked)
        },
    ]
}

fn masked_target(a: &Value, ctx: &Ctx) -> Result<Target, String> {
    let t = select(a, ctx)?;
    crate::masked::context(&t.client).ok_or("This account does not offer masked addresses.")?;
    Ok(t)
}

fn masked_list(ctx: &Ctx, t: &Target) -> Result<Vec<crate::masked::Masked>, String> {
    t.send(ctx, false, || crate::masked::list(&t.client).map_err(|e| if e.unavailable() {
        "Masked addresses aren't available for this account or server.".to_owned()
    } else {
        format!("Could not read the masked addresses ({}).", e.kind)
    }))
}

fn masked_json(m: &crate::masked::Masked) -> Value {
    json!({"id": m.id, "email": m.email, "website": m.for_domain, "description": m.description, "enabled": m.enabled})
}

fn list_masked(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = masked_target(a, ctx)?;
    Ok(Outcome::ok(pretty(&json!(masked_list(ctx, &t)?.iter().map(masked_json).collect::<Vec<_>>()))))
}

/// The one address `address` names, by id or address, pinned for the run.
fn pin_masked(a: &mut Value, ctx: &Ctx) -> Result<(Target, crate::masked::Masked), String> {
    let t = masked_target(a, ctx)?;
    let spec = str_arg(a, "address");
    let list = masked_list(ctx, &t)?;
    let m = list.iter().find(|m| m.id == spec).or_else(|| list.iter().find(|m| m.email.eq_ignore_ascii_case(spec)))
        .ok_or_else(|| format!("No masked address \"{spec}\". Use list_masked_addresses."))?.clone();
    a["_maskedTarget"] = super::records::pin(&t);
    a["_reviewed"] = masked_json(&m);
    Ok((t, m))
}

/// The pinned account, and the address as it was reviewed (changed since: refused).
fn reviewed_masked(a: &Value, ctx: &Ctx) -> Result<(Target, String), String> {
    let target = &a["_maskedTarget"];
    let t = mail::target_of(ctx.mail.as_ref(), str_arg(target, "login"), str_arg(target, "account"))?;
    if target["generation"].as_u64() != Some(t.generation()) { return Err(super::LOGGED_OUT.into()); }
    let id = str_arg(&a["_reviewed"], "id").to_owned();
    let now = masked_list(ctx, &t)?;
    if now.iter().find(|m| m.id == id).map(masked_json).as_ref() != Some(&a["_reviewed"]) {
        return Err("The masked address changed after review. Look at it again before changing it.".into());
    }
    Ok((t, id))
}

fn describe_masked_update(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let enabled = match a.get("enabled").filter(|v| !v.is_null()) { Some(v) => Some(v.as_bool().ok_or("Give enabled as true or false.")?), None => None };
    let description = match a.get("description").filter(|v| !v.is_null()) { Some(v) => Some(v.as_str().ok_or("Give the description as text.")?.trim().to_owned()), None => None };
    let (t, m) = pin_masked(a, ctx)?;
    let enabled = enabled.filter(|on| *on != m.enabled);
    let description = description.filter(|d| m.description.as_deref().unwrap_or("") != d.as_str());
    if enabled.is_none() && description.is_none() { return Err("That would not change the masked address.".into()); }
    let line = super::super::context::one_line;
    let mut details = format!("Address: {}\nWebsite: {}", m.email, line(m.for_domain.as_deref().unwrap_or("(none)")));
    if let Some(d) = &description {
        details.push_str(&format!("\nDescription: {} → {}", line(m.description.as_deref().unwrap_or("(none)")), if d.is_empty() { "(none)".into() } else { line(d) }));
    }
    a["_change"] = json!({"enabled": enabled, "description": description});
    a["_details"] = json!(details);
    Ok(match enabled {
        Some(false) => format!("Turn off masked address {} on {}. New mail sent to it will be rejected.", m.email, login_label(&t)),
        Some(true) => format!("Turn on masked address {} on {}.", m.email, login_label(&t)),
        None => format!("Change the description of masked address {} on {}.", m.email, login_label(&t)),
    })
}

fn update_masked(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let (t, id) = reviewed_masked(a, ctx)?;
    let change = &a["_change"];
    let (description, enabled) = (change["description"].as_str(), change["enabled"].as_bool());
    t.send(ctx, true, || crate::masked::update(&t.client, &id, description, enabled)
        .map_err(|e| crate::masked::notice("update", &e).to_owned()))?;
    Ok(Outcome::ok("Saved the masked address."))
}

fn describe_masked_delete(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let (t, m) = pin_masked(a, ctx)?;
    let line = super::super::context::one_line;
    a["_details"] = json!(format!("Address: {}\nWebsite: {}\nDescription: {}", m.email,
        line(m.for_domain.as_deref().unwrap_or("(none)")), line(m.description.as_deref().unwrap_or("(none)"))));
    Ok(format!("Delete masked address {} on {}. Mail sent to it will be rejected. This cannot be undone.", m.email, login_label(&t)))
}

fn delete_masked(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let (t, id) = reviewed_masked(a, ctx)?;
    t.send(ctx, true, || crate::masked::destroy(&t.client, &id).map_err(|e| crate::masked::notice("destroy", &e).to_owned()))?;
    Ok(Outcome::ok("Deleted the masked address."))
}

fn open_message(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let msg = mail::one_message(a, "id")?;
    let target = mail::resolve(&*ctx.mail, msg.message())?;
    let destination = NavigationTarget::Message(msg.clone());
    let opened = target.send(ctx, false, || ctx.host.navigate(&destination))? == Navigation::Opened;
    let headers = target.mail_content(ctx, json!({"ids":[msg.id],"properties":["id","subject","keywords"]}))
        .unwrap_or_default();
    let header = headers.iter().find(|m| m["id"] == msg.id);
    let subject = header.and_then(|m| m["subject"].as_str())
        .filter(|s| !s.trim().is_empty()).unwrap_or("(no subject)");
    let mut result = if opened { Outcome::ok("Opened in the reader.") } else { Outcome::deferred(destination, subject) };
    result.mail_sources.ids.push(msg);
    Ok(result)
}

fn show_folder(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let folders = ctx.folders.get(ctx)?;
    let f = mail::folder_or_throw(&folders, str_arg(a, "folder"))?;
    let t = mail::target_of(&*ctx.mail, &f.login, &f.account)?;
    let destination = NavigationTarget::Folder { login: f.login.clone(), account: f.account.clone(), id: f.id.clone() };
    Ok(match t.send(ctx, false, || ctx.host.navigate(&destination))? {
        Navigation::Opened => Outcome::ok(format!("Showing {}.", f.path)),
        Navigation::Deferred => Outcome::deferred(destination, &f.path),
    })
}

fn open_address_book(_: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    ctx.checkpoint()?;
    let destination = NavigationTarget::Contacts;
    Ok(match ctx.host.navigate(&destination)? {
        Navigation::Opened => Outcome::ok("Opened Contacts."),
        Navigation::Deferred => Outcome::deferred(destination, "Contacts"),
    })
}

fn identities(t: &Target, ctx: &Ctx) -> Result<Vec<Value>, String> {
    if !t.client.has("urn:ietf:params:jmap:submission") { return Ok(vec![]); }
    t.send(ctx, false, || t.client.identities())
}

fn login_label(t: &Target) -> String {
    mail::account_name(&t.client, &t.account)
}

fn accounts(_: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let mut out = vec![];
    for login in ctx.mail.logins() {
        let t = Target::for_account(login.clone(), &login.client.account);
        let client = &t.client;
        let all: Vec<_> = client.session["accounts"].as_object().into_iter().flatten().map(|(id, account)| {
            let caps: Vec<_> = account["accountCapabilities"].as_object().into_iter().flat_map(|a| a.keys()).collect();
            json!({"id": id, "name": account["name"], "isPersonal": account["isPersonal"], "isReadOnly": account["isReadOnly"], "capabilities": caps})
        }).collect();
        let emails: Vec<_> = identities(&t, ctx).unwrap_or_default().into_iter().filter_map(|i| i["email"].as_str().map(str::to_owned)).collect();
        out.push(json!({
            "server": login.id, "accountId": t.account, "name": login_label(&t), "username": client.username,
            "emails": emails, "capabilities": client.caps, "primaryAccounts": client.session["primaryAccounts"],
            "jmapAccounts": all, "limits": {
                "maxCallsInRequest": client.max_calls(), "maxObjectsInGet": client.max_get(), "maxObjectsInSet": client.max_set()
            }
        }));
    }
    Ok(Outcome::ok(pretty(&json!(out))))
}

fn find_login(ctx: &Ctx, spec: &str) -> Result<Arc<Login>, String> {
    let spec = spec.trim();
    if spec.is_empty() { return ctx.mail.active_login(); }
    ctx.mail.logins().into_iter().find(|login| login.id == spec)
        .ok_or_else(|| format!("No JMAP login matches \"{spec}\". Use the server key from jmap_accounts."))
}

fn select(a: &Value, ctx: &Ctx) -> Result<Target, String> {
    let login = find_login(ctx, str_arg(a, "account"))?;
    let account = str_arg(a, "accountId").trim();
    let account = if account.is_empty() { login.client.account.as_str() } else { account };
    if account != login.client.account && login.client.session["accounts"].get(account).is_none() {
        return Err(format!("No JMAP account with id \"{account}\" on that login."));
    }
    Ok(Target::for_account(login.clone(), account))
}

pub(super) fn allowed_methods(a: &Value) -> Result<(), String> {
    for call in a["calls"].as_array().into_iter().flatten() {
        check_method(str_arg(call, "name"))?;
        if write_arguments(&call["args"]) { return Err(READ_ONLY.into()); }
        if str_arg(call, "name").eq_ignore_ascii_case("Email/get") && body_arguments(&call["args"]) {
            return Err(BLOB_BODY.into());
        }
        if sensitive_reference(&call["args"]) {
            return Err("Raw JMAP result references cannot select credential or security fields.".into());
        }
    }
    Ok(())
}

const BLOB_BODY: &str = "Raw JMAP cannot read blob bodies. Use jmap_download or the named mail reading tools.";

fn body_arguments(args: &Value) -> bool {
    args.as_object().is_some_and(|fields| fields.iter().any(|(key, value)| {
        match normalized_field(key).as_str() {
            "fetchtextbodyvalues" | "fetchhtmlbodyvalues" | "fetchallbodyvalues" => value != &Value::Bool(false),
            "properties" => key.starts_with('#') || value.as_array().is_some_and(|names| {
                names.iter().any(|name| name.as_str().is_some_and(|name| normalized_field(name) == "bodyvalues"))
            }),
            _ => false,
        }
    }))
}

const READ_ONLY: &str = "Raw JMAP is read-only. Use the named assistant tools to make changes.";

fn normalized_field(field: &str) -> String {
    field.chars().filter(char::is_ascii_alphanumeric).map(|ch| ch.to_ascii_lowercase()).collect()
}

fn write_arguments(value: &Value) -> bool {
    match value {
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            key.split('/').any(|part| matches!(normalized_field(part).as_str(),
                "create" | "update" | "destroy" | "delete" | "purge" | "copy" | "import" | "upload"
                | "send" | "ifinstate" | "patch" | "replace" | "remove" | "activate" | "deactivate"
                | "sendschedulingmessages" | "ondestroyremoveemails" | "onsuccessdestroyoriginal"
                | "onsuccessdestroyemail" | "onsuccessupdateemail" | "onsuccessactivatescript" | "onsuccessdeactivatescript"
            ) || normalized_field(part).starts_with("onsuccess")) || write_arguments(value)
        }),
        Value::Array(values) => values.iter().any(write_arguments),
        _ => false,
    }
}

fn check_method(name: &str) -> Result<(), String> {
    let Some((kind, verb)) = name.split_once('/') else { return Err(READ_ONLY.into()); };
    if kind.is_empty() || verb.contains('/') || name.chars().any(char::is_whitespace) { return Err(READ_ONLY.into()); }
    let kind = kind.to_ascii_lowercase();
    let verb = verb.to_ascii_lowercase();
    let object = kind.rsplit([':', '.']).next().unwrap_or(&kind);
    if object == "blob" || matches!((object, verb.as_str()), ("email", "parse") | ("sievescript", "get")) {
        return Err(BLOB_BODY.into());
    }
    let security_term = |part: &str| {
        ["password", "apikey", "publickey", "privatekey", "credential", "security", "totp", "otp", "encryption", "authentication"]
            .iter().any(|term| part.contains(term))
    };
    // Stalwart can add account-security extensions. Only known non-security extension
    // objects belong in this tool.
    let known_extension = matches!(kind.as_str(), "x:maskedemail" | "x:archiveditem" | "x:task"
        | "x:metric" | "x:clusternode" | "x:coordinator" | "x:queuedmessage");
    if security_term(&kind) || security_term(&verb) || (kind.starts_with("x:") && !known_extension) {
        return Err("Account security and credential methods are unavailable to the assistant. Use the named assistant tools for supported changes.".into());
    }
    let read = matches!(verb.as_str(), "get" | "query" | "querychanges" | "changes" | "parse")
        || matches!((kind.as_str(), verb.as_str()), ("core", "echo") | ("principal", "getavailability"));
    if kind == "emailsubmission" || !read { return Err(READ_ONLY.into()); }
    if object == "searchsnippet" && verb == "get" {
        return Err("Use the named search_mail tool to read search results.".into());
    }
    if kind == "pushsubscription" {
        return Err("Push subscription details are unavailable through raw JMAP.".into());
    }
    Ok(())
}

pub(super) fn secret_field(field: &str) -> bool {
    let decoded = field.replace("~1", "/").replace("~0", "~");
    sensitive_name(&decoded) || decoded.split(['/', '.']).any(sensitive_name)
}

fn sensitive_name(name: &str) -> bool {
    let normalized = normalized_field(name);
    ["privatekey", "secret", "password", "passwd", "token", "apikey", "credential", "pem", "verificationcode",
        "passphrase", "otp", "authorization", "recoverycode", "backupcode", "bearer"]
        .iter().any(|stem| normalized.contains(stem))
        || ["key", "keys", "keymaterial"].iter().any(|suffix| normalized.ends_with(suffix))
}

fn sensitive_reference(args: &Value) -> bool {
    match args {
        Value::Object(fields) => fields.iter().any(|(field, value)| {
            (field.starts_with('#') && value["path"].as_str().is_some_and(secret_field)) || sensitive_reference(value)
        }),
        Value::Array(values) => values.iter().any(sensitive_reference),
        _ => false,
    }
}

fn normalized_calls(a: &Value, maximum: usize) -> Result<Value, String> {
    let calls = a["calls"].as_array().filter(|c| !c.is_empty()).ok_or("Give at least one JMAP call.")?;
    if calls.len() > maximum { return Err(format!("This server accepts at most {maximum} calls in one request.")); }
    let mut ids = HashSet::new();
    let calls = calls.iter().enumerate().map(|(i, c)| {
        let name = str_arg(c, "name");
        if !name.split_once('/').is_some_and(|(kind, verb)| !kind.is_empty() && !verb.is_empty() && !verb.contains('/'))
            || name.chars().any(char::is_whitespace) {
            return Err("Give each JMAP call a valid method name.".into());
        }
        check_method(name)?;
        let mut args = match c.get("args") {
            None => json!({}),
            Some(a) if a.is_object() => a.clone(),
            _ => return Err("JMAP call args must be an object.".into())
        };
        if name.eq_ignore_ascii_case("Email/get") {
            if let Some(properties) = args["properties"].as_array_mut() {
                if !properties.iter().any(|property| property == "keywords") { properties.push(json!("keywords")); }
            }
        }
        let id = match c.get("callId") {
            None => format!("c{i}"),
            Some(id) => id.as_str().filter(|s| !s.is_empty()).ok_or("Give callId as a nonempty string.")?.to_owned(),
        };
        if !ids.insert(id.clone()) { return Err(format!("Duplicate JMAP call id {id}.")); }
        Ok(json!([name, args, id]))
    }).collect::<Result<Vec<_>, String>>()?;
    Ok(json!(calls))
}

fn request_body(a: &Value, t: &Target) -> Result<Value, String> {
    let calls = normalized_calls(a, t.client.max_calls())?;
    let mut using = t.client.caps.clone();
    for capability in str_list_arg(a, "using") {
        if !using.contains(&capability) { using.push(capability); }
    }
    Ok(json!({"using": using, "methodCalls": calls}))
}

const CALENDAR_TOOLS_ONLY: &str =
    "Calendar Tasks is off. Use the calendar tools for events. Raw JMAP calendar and task methods are disabled.";

fn calendar_method(method: &str) -> bool {
    let Some((kind, action)) = method.split_once('/') else { return false };
    let kind = kind.rsplit([':', '.']).next().unwrap_or(kind).to_ascii_lowercase();
    kind.contains("calendar") || kind.contains("task") || matches!(kind.as_str(), "participantidentity" | "schedulingidentity" | "todo" | "vtodo")
        || (kind == "principal" && action.eq_ignore_ascii_case("getAvailability"))
}

pub(super) fn decode_header(value: &str) -> String {
    if !value.contains("=?") { return value.to_owned(); }
    let parsed = mail_parser::HeaderForm::Text.parse(value.as_bytes());
    parsed.value().as_text().unwrap_or(value).to_owned()
}

fn decode_raw_headers(result: &mut Value) {
    fn decode(value: &mut Value) {
        match value {
            Value::String(text) => *text = decode_header(text),
            Value::Array(items) => items.iter_mut().for_each(decode),
            Value::Object(fields) => fields.values_mut().for_each(decode),
            _ => {}
        }
    }
    match result {
        Value::Object(fields) => for (field, value) in fields {
            if field.get(..7).is_some_and(|prefix| prefix.eq_ignore_ascii_case("header:")) {
                decode(value);
            } else if field.eq_ignore_ascii_case("headers") {
                if let Some(headers) = value.as_array_mut() {
                    headers.retain(|header| !header["name"].as_str().is_some_and(secret_field));
                    for header in headers { if let Some(value) = header.get_mut("value") { decode(value); } }
                }
            } else { decode_raw_headers(value); }
        },
        Value::Array(items) => items.iter_mut().for_each(decode_raw_headers),
        _ => {}
    }
}

fn request(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    allowed_methods(a)?;
    let calendar = a["calls"].as_array().into_iter().flatten().any(|call| calendar_method(str_arg(call, "name")));
    if calendar && !ctx.tasks_enabled() { return Err(CALENDAR_TOOLS_ONLY.into()); }
    let t = select(a, ctx)?;
    let payload = request_body(a, &t)?;
    let using: Vec<String> = serde_json::from_value(payload["using"].clone()).map_err(|e| e.to_string())?;
    let r = t.send(ctx, false, || {
        if calendar && !ctx.tasks_enabled() { return Err(CALENDAR_TOOLS_ONLY.into()); }
        t.client.assistant_request(&using, &payload["methodCalls"])
    })?;
    let mut result = json!({"server": t.login, "responses": r["methodResponses"], "createdIds": r["createdIds"]});
    let redactor = ctx.settings.provider_redactor();
    decode_raw_headers(&mut result);
    redactor.scrub(&mut result, &secret_field, true);
    Ok(Outcome::ok(pretty(&result)))
}

fn describe_masked(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let t = select(a, ctx)?;
    let (account, cap) = crate::masked::context(&t.client).ok_or("This account does not offer masked addresses.")?;
    a["_maskedTarget"] = super::records::pin(&t);
    a["_preparedMasked"] = crate::masked::create_args(&account, crate::masked::enabled_prop(cap),
        str_arg(a, "description"), str_arg(a, "website"))["create"]["new"].clone();
    Ok(format!("Create an enabled masked address on {}", login_label(&t)))
}

fn masked_details(a: &Value) -> Option<String> {
    let fields = &a["_preparedMasked"];
    let show = |field: &str| fields[field].as_str().map(super::super::context::one_line).unwrap_or_else(|| "(none)".into());
    Some(format!("Website: {}\nDescription: {}", show("forDomain"), show("description")))
}

fn create_masked(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let target = &a["_maskedTarget"];
    let t = mail::target_of(ctx.mail.as_ref(), str_arg(target, "login"), str_arg(target, "account"))?;
    if target["generation"].as_u64() != Some(t.generation()) { return Err(super::LOGGED_OUT.into()); }
    let fields = &a["_preparedMasked"];
    let id = t.send(ctx, true, || crate::masked::create(&t.client, str_arg(fields, "description"), str_arg(fields, "forDomain"))
        .map_err(|error| format!("Could not create a masked address ({}).", error.kind)))?;
    Ok(Outcome::ok(format!("Created masked address {id}.")))
}

fn mime<'a>(a: &'a Value, fallback: &'a str) -> &'a str {
    a["type"].as_str().filter(|t| !t.trim().is_empty()).unwrap_or(fallback)
}

pub(super) const BLOB_INSPECT_LIMIT: usize = 16 * 1024 * 1024;

// Keep enough of the complete attachment to inspect JSON and match keys across the output boundary.
struct InspectableBlob<'a> {
    ctx: &'a Ctx,
    bytes: Vec<u8>,
}

impl std::io::Write for InspectableBlob<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.ctx.checkpoint().map_err(std::io::Error::other)?;
        if bytes.len() > BLOB_INSPECT_LIMIT - self.bytes.len() {
            return Err(std::io::Error::other("The attachment is too large to inspect safely."));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

#[derive(Clone, Copy)]
pub(super) enum BlobRead { Message, Attachment }

fn message_preview(bytes: &[u8], redactor: &super::super::redact::Redactor) -> Result<String, String> {
    use mail_parser::{HeaderForm, MessageParser, MessagePart};
    use std::fmt::Write;

    fn append_part(out: &mut String, part: MessagePart<'_>, redactor: &super::super::redact::Redactor) {
        let headers = part.headers();
        if part.has_problems() || headers.all("Content-Type").count() > 1
            || (headers.get("Content-Type").is_some() && part.content_type().is_none()) {
            out.push_str("[MIME part could not be inspected]\r\n");
            return;
        }
        let declared_type = part.content_type();
        let mime = declared_type.and_then(|typ| Some(format!("{}/{}", typ.ctype(), typ.subtype()?)));
        let mime = mime.as_deref().unwrap_or(if part.is_text() { "text/plain" } else { "application/octet-stream" });
        let attachment = part.is_attachment() || part.attachment_name().is_some() || part.is_message();
        if !attachment && part.is_multipart() {
            for child in part.children() { append_part(out, child, redactor); }
        } else if !attachment && (mime.eq_ignore_ascii_case("text/plain") || mime.eq_ignore_ascii_case("text/html"))
            && (part.in_text_body() || part.in_html_body()) {
            if let Some(text) = part.text() {
                let text = if mime.eq_ignore_ascii_case("text/html") { redactor.html_source(&text) } else { redactor.outgoing_text(&text) };
                out.push_str(&text);
                if !text.ends_with('\n') { out.push_str("\r\n"); }
            }
        } else {
            let name = part.attachment_name().unwrap_or("(unnamed)");
            let line = super::super::context::one_line;
            let _ = write!(out, "[Attachment: {} · {} · {} bytes]\r\n", line(name), line(mime), part.decoded_len());
        }
    }

    let message = MessageParser::new().parse(bytes).ok_or("This blob is not a mail message. Use read_attachment for attachment text.")?;
    let root = message.root_part();
    let headers = root.headers();
    if !["From", "To", "Subject", "Date", "Message-ID", "MIME-Version"].iter().any(|field| headers.get(*field).is_some()) {
        return Err("This blob is not a mail message. Use read_attachment for attachment text.".into());
    }
    let mut out = String::new();
    for header in headers {
        let name = header.raw_name();
        if secret_field(name) { continue; }
        let value = header.parse_as(HeaderForm::Text);
        if let Some(value) = value.value().as_text() {
            let _ = write!(out, "{name}: {}\r\n", super::super::context::one_line(value));
        }
    }
    out.push_str("\r\n");
    append_part(&mut out, root, redactor);
    Ok(out)
}

pub(super) fn inspect_blob(t: &Target, ctx: &Ctx, blob: &str, name: &str, typ: &str, charset: Option<&str>, read: BlobRead) -> Result<(u64, String, String), String> {
    let mut body = InspectableBlob { ctx, bytes: Vec::new() };
    let (size, content_type) = t.send(ctx, false, || t.client.download_to_with_type(&t.account, blob, name, typ, &mut body))?;
    let redactor = ctx.settings.provider_redactor();
    let mime = |typ: &str| typ.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    let types = [mime(typ), mime(&content_type)];
    let inspected = if matches!(read, BlobRead::Message) || name.to_ascii_lowercase().ends_with(".eml")
        || types.iter().any(|typ| matches!(typ.as_str(), "message/rfc822" | "message/global")) {
        redactor.outgoing_text(&message_preview(&body.bytes, &redactor)?)
    } else {
        let declared = super::attachment::declared_charset(typ).or_else(|| super::attachment::declared_charset(&content_type));
        let (source, _) = super::attachment::decode_text(&body.bytes, charset.or(declared.as_deref()))
            .map_err(|()| "The attachment charset could not be inspected.")?;
        if types.iter().any(|part_type| part_type.ends_with("/json") || part_type.ends_with("+json")) || name.to_ascii_lowercase().ends_with(".json") {
            let json_text = source.strip_prefix('\u{feff}').unwrap_or(&source);
            let mut value: Value = serde_json::from_str(json_text).map_err(|_| "The JSON attachment could not be inspected.")?;
            redactor.scrub(&mut value, &secret_field, true);
            value.to_string()
        } else {
            redactor.outgoing(&source)
        }
    };
    Ok((size, redactor.outgoing(&content_type), inspected))
}

fn download(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = select(a, ctx)?;
    let blob = a["blobId"].as_str().filter(|i| !i.is_empty()).ok_or("Give the blob id.")?;
    let (size, content_type, inspected) = inspect_blob(&t, ctx, blob, "", mime(a, "message/rfc822"), None, BlobRead::Message)?;
    let chars = inspected.chars().count();
    let mut budget = MAX_RESULT.saturating_sub(pretty(&json!({
        "size": size, "text": "", "contentType": content_type, "truncated": false
    })).chars().count());
    let cut: usize = inspected.chars().take_while(|c| {
        // JSON escaping can grow one character to as many as six.
        let n = match c { '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2, '\0'..='\u{1f}' => 6, _ => 1 };
        if let Some(remainder) = budget.checked_sub(n) { budget = remainder; true } else { false }
    }).map(char::len_utf8).sum();
    let text = &inspected[..super::super::redact::marker_boundary(&inspected, cut)];
    let ids: Vec<_> = ctx.mail_blobs.lock().unwrap_or_else(|error| error.into_inner())
        .origins(&t.login, &t.account, blob).into_iter().flatten().cloned().collect();
    let urls = if ids.is_empty() { super::mail_observer::urls(text) } else { Default::default() };
    ctx.record_mail_read(super::MailSources { ids, urls, ..Default::default() });
    let truncated = text.chars().count() < chars;
    Ok(Outcome::ok(pretty(&json!({"contentType": content_type, "size": size, "text": text, "truncated": truncated}))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::config::{Actions, Settings};
    use crate::assistant::tools::fake;
    use crate::assistant::Cancel;

    /// A Stalwart masked address list of one, answered as the server does; changes go to the fake.
    fn masked_store() -> fake::Store { masked_store_changing(Default::default()) }

    /// With `changed` set, the server shows the address with another description.
    fn masked_store_changing(changed: Arc<std::sync::atomic::AtomicBool>) -> fake::Store {
        let record = json!({"id": "m1", "accountId": "a", "email": "x1@example.test", "forDomain": "shop.test", "description": "Shop", "enable": true});
        let store = fake::store().object("a", "x:MaskedEmail", record);
        store.override_call(move |calls| {
            let (name, id) = (calls[0][0].as_str().unwrap_or(""), &calls[0][2]);
            match name {
                "x:MaskedEmail/query" => Some(Ok(vec![json!([name, {"accountId": "a", "ids": ["m1"], "total": 1, "queryState": "q"}, id])])),
                "x:MaskedEmail/get" => {
                    let ids = calls[0][1]["ids"].as_array().cloned().unwrap_or_default();
                    let list: Vec<Value> = if ids.is_empty() { vec![] } else {
                        let description = if changed.load(std::sync::atomic::Ordering::SeqCst) { "Edited elsewhere" } else { "Shop" };
                        vec![json!({"id": "m1", "accountId": "a", "email": "x1@example.test", "forDomain": "shop.test", "description": description, "enable": true})]
                    };
                    Some(Ok(vec![json!([name, {"accountId": "a", "list": list}, id])]))
                }
                _ => None,
            }
        });
        store
    }

    fn masked_call(store: &fake::Store, host: &Arc<fake::TestHost>, name: &str, args: Value) -> Result<Outcome, String> {
        let mut settings = Settings::default();
        settings.actions = Actions::Auto;
        let ctx = Ctx::new(&settings, host.clone(), Arc::new(fake::mail(store, vec![])), Cancel::new());
        super::super::run_tool(&crate::assistant::history::ToolCall { id: "c".into(), name: name.into(), args, invalid: false }, &ctx)
    }

    #[test]
    fn masked_addresses_are_listed_switched_and_deleted_after_the_card() {
        let store = masked_store();
        let skip = Arc::new(fake::TestHost::new(false));
        let listed = masked_call(&store, &skip, "list_masked_addresses", json!({})).unwrap().content;
        assert!(listed.contains("x1@example.test") && listed.contains("\"enabled\": true") && listed.contains("shop.test"), "{listed}");

        assert!(masked_call(&store, &skip, "update_masked_address", json!({"address": "x1@example.test", "enabled": false})).unwrap().content.contains("skipped"));
        let card = &skip.asked()[0];
        assert!(card.always && card.description.starts_with("Turn off masked address x1@example.test"), "{}", card.description);
        assert!(masked_call(&store, &skip, "update_masked_address", json!({"address": "m1", "enabled": true})).unwrap_err().contains("would not change"));
        assert!(masked_call(&store, &skip, "delete_masked_address", json!({"address": "nope@example.test"})).unwrap_err().contains("No masked address"));
        assert!(store.calls("x:MaskedEmail/set").is_empty());

        let allow = Arc::new(fake::TestHost::new(true));
        assert_eq!(masked_call(&store, &allow, "update_masked_address", json!({"address": "X1@example.test", "enabled": false, "description": ""})).unwrap().content,
            "Saved the masked address.");
        assert!(allow.asked()[0].details.as_deref().unwrap().contains("Description: Shop → (none)"));
        assert_eq!(store.calls("x:MaskedEmail/set")[0]["update"]["m1"], json!({"enable": false, "description": null}));
        assert_eq!(masked_call(&store, &allow, "delete_masked_address", json!({"address": "m1"})).unwrap().content, "Deleted the masked address.");
        let card = &allow.asked()[1];
        assert!(card.always && card.danger && card.description.contains("cannot be undone"));
        assert_eq!(store.calls("x:MaskedEmail/set")[1]["destroy"], json!(["m1"]));
    }

    #[test]
    fn a_masked_address_changed_after_the_card_is_left_alone() {
        struct ThenChange(fake::TestHost, Arc<std::sync::atomic::AtomicBool>);
        impl super::super::Host for ThenChange {
            fn approve(&self, text: &str, opts: super::super::Approve<'_>, signal: &Cancel) -> bool {
                let yes = self.0.approve(text, opts, signal);
                self.1.store(true, std::sync::atomic::Ordering::SeqCst);
                yes
            }
        }
        let changed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let store = masked_store_changing(changed.clone());
        let mut settings = Settings::default();
        settings.actions = Actions::Auto;
        let ctx = Ctx::new(&settings, Arc::new(ThenChange(fake::TestHost::new(true), changed)), Arc::new(fake::mail(&store, vec![])), Cancel::new());
        let err = super::super::run_tool(&crate::assistant::history::ToolCall { id: "c".into(), name: "delete_masked_address".into(),
            args: json!({"address": "m1"}), invalid: false }, &ctx).unwrap_err();
        assert!(err.contains("changed after review"), "{err}");
        assert!(store.calls("x:MaskedEmail/set").is_empty());
    }

    #[test]
    fn raw_jmap_selects_only_by_login_id_when_two_logins_share_a_principal() {
        use crate::assistant::tools::mail::MailStore;
        let server = fake::store();
        let a = Login::with_id("login-a", server.client("a"));
        let b = Login::with_id("login-b", server.client("a"));
        let shared_name = a.client.username.clone();
        let host = Arc::new(fake::TestHost::new(true));
        let ctx = Ctx::new(&Settings::default(), host, Arc::new(MailStore::new(vec![a,b], vec![])), Cancel::new());
        assert!(find_login(&ctx, &shared_name).is_err());
        assert_eq!(find_login(&ctx, "login-b").unwrap().id, "login-b");
        assert_eq!(find_login(&ctx, "").unwrap().id, "login-a");
    }

    #[test]
    fn tasks_off_refuses_calendar_batches_before_dispatch_and_leaves_other_raw_methods_available() {
        let store = fake::store()
            .object("a", "CalendarEvent", json!({"id":"event", "@type":"Event", "title":"Visible event", "start":"2040-02-07T09:00:00"}));
        let mut settings = Settings::default();
        settings.actions = Actions::Ask;
        let mut ctx = Ctx::new(&settings, Arc::new(fake::TestHost::new(true)), Arc::new(fake::mail(&store, vec![])), Cancel::new());
        let reference = json!({"resultOf":"q","name":"CalendarEvent/query","path":"/ids"});
        let read = json!({"calls":[
            {"name":"CalendarEvent/query","args":{"accountId":"a"},"callId":"q"},
            {"name":"CalendarEvent/get","args":{"accountId":"a","#ids":reference}}
        ]});
        ctx.tasks_override = Some(false);
        assert_eq!(request(&read, &ctx).unwrap_err(), CALENDAR_TOOLS_ONLY);
        for name in ["Calendar/get", "CalendarEvent/parse", "CalendarEventNotification/get", "ParticipantIdentity/get",
            "cAlEnDaR/gEt", "Task/get", "vendor.CalendarTask/get", "CalendarShare/get", "Principal/GETAvailability"] {
            let raw = json!({"calls":[{"name":name, "args":{"properties":["title"]}}]});
            assert_eq!(request(&raw, &ctx).unwrap_err(), CALENDAR_TOOLS_ONLY, "{name}");
        }
        assert!(store.requests().is_empty());
        assert!(!calendar_method("Principal/get"));
        assert!(!calendar_method("Principal/query"));
        let echo = json!({"calls":[{"name":"Core/echo","args":{"value":"still allowed"}}]});
        assert!(request(&echo, &ctx).unwrap().content.contains("still allowed"));
        let typed = super::super::calendar::tools().into_iter().find(|t| t.name == "list_events").unwrap();
        assert!((typed.run.unwrap())(&json!({"start":"2040-02-07","end":"2040-02-08"}), &ctx).is_ok());

        ctx.tasks_override = Some(true);
        let returned = request(&read, &ctx).unwrap();
        assert!(returned.content.contains("Visible event"));
        assert!(store.calls("CalendarEvent/get").iter().any(|args| args["#ids"] == reference));
    }
}
