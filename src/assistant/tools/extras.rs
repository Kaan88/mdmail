//! mdmail-specific tools sharing the existing Settings and server writers.
use super::mail::{self, str_arg, Target};
use super::{bool_, json as show, obj, records, str_, Ctx, Outcome, Risk, Tool};
use crate::{filters_x as rules, server_settings as server, sieve, vacation};
use serde_json::{json, Value};

const MAX_ROWS: usize = 8;
const SIEVE: &str = "urn:ietf:params:jmap:sieve";
const VACATION: &str = "urn:ietf:params:jmap:vacationresponse";
use crate::settings::ASSISTANT_TOGGLES;

pub(super) fn tools() -> Vec<Tool> {
    let p = || str_("");
    let read = |name, description, parameters, run| Tool {
        name, description, parameters, run: Some(run), risk: Risk::Read,
        describe: None, details: None, confirm_label: None, timeout_ms: None,
    };
    let write = |name, description, parameters, risk, describe, run| Tool {
        risk, describe: Some(describe), details: Some(|a| a["_details"].as_str().map(str::to_owned)),
        timeout_ms: Some(60_000), ..read(name, description, parameters, run)
    };
    let confirm = Risk::Confirm;
    let change = Risk::Change;
    vec![
        read("read_thread", "Read the conversation containing a message. Give its id from search_mail or list_messages.",
            obj(json!({"id": mail::ref_schema()}), &["id"]), mail::read_thread),
        read("get_vacation", "Read this account's out-of-office reply, dates, audience and forwarding.", obj(json!({}), &[]), get_vacation),
        write("set_vacation", "Change this account's out-of-office reply. Omitted fields keep their values; use null to clear a date or forwarding.",
            obj(json!({
                "enabled": bool_("Whether to send automatic replies."), "subject": p(), "body": p(),
                "from_date": {"type": ["string", "null"], "description": "ISO 8601 date or time."},
                "to_date": {"type": ["string", "null"], "description": "ISO 8601 date or time."},
                "audience": {"type": "string", "enum": ["everyone", "internal", "external"]},
                "forward": {"type": ["object", "null"], "properties": {"enabled": bool_(""), "to": p(), "keepCopy": bool_("")}, "required": ["enabled", "to", "keepCopy"]}
            }), &[]), confirm, prepare_vacation, set_vacation),
        read("list_filters", "List the current account's mail filter rules and their ids.", obj(json!({}), &[]), list_filters),
        write("add_filter_rule", "Add one filter. For several conditions or actions give `conditions` and `actions` arrays and `match` (all = every condition, any = at least one); e.g. from X or subject contains Y, then move to a folder and mark read. For a single condition and action the flat field/action arguments still work. The user reviews and approves it before it is saved.",
            obj(json!({
                "name": p(), "match": {"type": "string", "enum": ["all", "any"], "description": "How several conditions combine. Default all."},
                "conditions": {"type": "array", "minItems": 1, "maxItems": MAX_ROWS, "items": obj(json!({
                    "field": {"type": "string", "enum": rules::FIELDS.map(|f| f.0)}, "comparator": p(), "value": p(), "header": p()}), &["field"])},
                "actions": {"type": "array", "minItems": 1, "maxItems": MAX_ROWS, "items": obj(json!({
                    "action": {"type": "string", "enum": rules::ACTS.map(|f| f.0)},
                    "action_value": str_("For move/copy give a folder path or id. For forwarding an email address. For add_label a tag. For reject the message."),
                    "keepCopy": bool_("Keep a local copy when forwarding.")}), &["action"])},
                "field": {"type": "string", "enum": rules::FIELDS.map(|f| f.0)},
                "comparator": p(), "value": p(), "header": p(), "action": {"type": "string", "enum": rules::ACTS.map(|f| f.0)},
                "action_value": str_("For move/copy give a folder path or id. For forwarding give an email address."),
                "keepCopy": bool_("Keep a local copy when forwarding."), "stop": bool_(""), "includeSpam": bool_(""),
                "from_date": p(), "to_date": p()
            }), &["name"]), confirm, prepare_add, save_filter),
        write("remove_filter_rule", "Remove a filter rule by id or unambiguous name from list_filters.",
            obj(json!({"id": p(), "name": p()}), &[]), confirm, prepare_remove, save_filter),
        write("change_setting", "Change a display preference that appears in Settings.",
            obj(json!({"key": {"type": "string", "enum": ASSISTANT_TOGGLES}, "value": bool_("")}), &["key", "value"]),
            change, prepare_setting, change_setting),
        write("remember", "Save one short note for this account to be sent with later chats.",
            obj(json!({"note": {"type": "string", "maxLength": super::super::memory::MAX_NOTE}}), &["note"]),
            confirm, prepare_memory, remember),
    ]
}

fn active(ctx: &Ctx, cap: &str) -> Result<Target, String> {
    let login = ctx.mail.active_login()?;
    if !login.client.has(cap) { return Err("This account does not support this setting.".into()); }
    Ok(Target::for_account(login.clone(), &login.client.account_for(cap)))
}

fn describe_account(t: &Target) -> String { mail::account_name(&t.client, &t.account) }

fn list_filters(_: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = active(ctx, SIEVE)?;
    let script = t.guarded(ctx, |check| server::read_filter_script_guarded(&t.client, check))?;
    let parsed = sieve::parse(&script.text);
    let list = parsed.metadata["rules"].as_array().into_iter().flatten().map(|r| json!({
        "id": r["id"], "name": r["name"], "enabled": r["enabled"], "summary": rules::summary(r)
    })).collect::<Vec<_>>();
    Ok(Outcome::ok(show(&json!({"rules": list, "editable": !parsed.locked,
        "script": if parsed.locked { Some(&script.text) } else { None }}))))
}

fn prepare_add(a: &mut Value, ctx: &Ctx) -> Result<String, String> { prepare_filter(a, ctx, true) }
fn prepare_remove(a: &mut Value, ctx: &Ctx) -> Result<String, String> { prepare_filter(a, ctx, false) }

fn prepare_filter(a: &mut Value, ctx: &Ctx, add: bool) -> Result<String, String> {
    let t = active(ctx, SIEVE)?;
    if records::is_read_only(&t) { return Err("This account is read-only.".into()); }
    let script = t.guarded(ctx, |check| server::read_filter_script_guarded(&t.client, check))?;
    let parsed = sieve::parse(&script.text);
    if parsed.locked { return Err("The script was edited by hand. Open the Settings script editor to change it.".into()); }
    let mut list = parsed.metadata["rules"].as_array().cloned().unwrap_or_default();
    let mut placement = String::new();
    let rule = if add {
        let (conds, mut acts, any) = parse_rows(a, &script.extensions)?;
        let mut folders = vec![];
        for act in acts.iter_mut().filter(|x| matches!(x.kind.as_str(), "move" | "copy")) {
            let all = ctx.folders.get(ctx)?;
            let local: Vec<_> = all.iter().filter(|f| f.login == t.login && f.account == t.client.account_for("urn:ietf:params:jmap:mail")).cloned().collect();
            let selected = mail::folder_or_throw(&local, &act.value)?;
            act.mailbox = selected.id.clone();
            let path = selected.path.strip_prefix('/').unwrap_or(&selected.path).to_owned();
            if !folders.iter().any(|f: &(String, String)| f.0 == act.mailbox) { folders.push((act.mailbox.clone(), path)); }
        }
        let rule = rules::build_rule(&Value::Null, None, str_arg(a, "name"), any, &conds, &acts, &folders,
            a["stop"] == true, a["includeSpam"] == true, str_arg(a, "from_date"), str_arg(a, "to_date"))?;
        let (index, label) = rules::placement(&list, &rule, rules::Placement::Suggested);
        placement = filter_placement_details(&list, &rule, index, &label);
        list.insert(index, rule.clone());
        rule
    } else {
        let id = str_arg(a, "id");
        let name = str_arg(a, "name").trim();
        let matches: Vec<_> = list.iter().enumerate().filter_map(|(i, r)| {
            let found = if id.is_empty() { !name.is_empty() && str_arg(r, "name").eq_ignore_ascii_case(name) } else { r["id"] == id };
            found.then_some(i)
        }).collect();
        let [index] = matches.as_slice() else { return Err("Give a unique filter id or name from list_filters.".into()); };
        list.remove(*index)
    };
    let text = script.render_rules(&parsed, &list)?;
    let verb = if add { "Add" } else { "Remove" };
    let kinds: Vec<&str> = if add { rule["actions"].as_array().into_iter().flatten().filter_map(|x| x["type"].as_str()).collect() } else { vec![] };
    let effect: String = [("forward", " This changes where your mail goes."), ("discard", " This silently discards matching mail."),
        ("reject", " This rejects matching mail and can send a rejection response.")]
        .iter().filter(|(k, _)| kinds.contains(k)).map(|x| x.1).collect();
    let message = format!("{verb} filter “{}” on {}.{effect}", str_arg(&rule, "name"), describe_account(&t));
    let details = format!("{}{placement}\n\n{}", rules::summary(&rule), sieve_diff(&script.text, &text));
    a["_target"] = records::pin(&t);
    a["_script"] = json!({"state": script.state, "before": script.text, "after": text, "rule": rule["id"], "add": add});
    a["_details"] = json!(details);
    Ok(message)
}

fn filter_placement_details(existing: &[Value], rule: &Value, at: usize, placement: &str) -> String {
    let mut details = format!("\n\nSuggested placement: {placement} (position {}).", at + 1);
    let blocked = rules::blocked_by_insertion(existing, rule, at);
    if !blocked.is_empty() {
        details.push_str("\n\nFilters this will block");
        for filter in blocked {
            details.push_str(&format!("\n- {}", rules::rule_name(filter)));
        }
    }
    details
}

#[cfg(test)]
#[test]
fn filter_approval_lists_only_filters_the_suggested_insertion_will_block() {
    let rule = |name, comparison, value, stop| json!({"name": name,
        "conditions": [{"field":"subject", "comparator": comparison, "value": value}],
        "actions": [{"type":"keep"}], "stopProcessing": stop});
    let existing = [rule("Disk is full", "is", "Disk full", false), rule("Other", "is", "Build failed", false),
        rule("Disk is low", "is", "Disk space low", false)];
    let new = rule("New", "contains", "disk", true);
    let (at, caption) = rules::placement(&existing, &new, rules::Placement::Suggested);
    let details = filter_placement_details(&existing, &new, at, &caption);
    assert_eq!(details, "\n\nSuggested placement: At the top (position 1).\n\nFilters this will block\n- Disk is full\n- Disk is low");
    assert!(!filter_placement_details(&existing, &new, existing.len(), "At the bottom").contains("Filters this will block"));
}

/// The conditions, actions and match mode a proposal asks for: the `conditions` / `actions`
/// arrays, or the older flat fields as a single row each. Folders are resolved by the caller.
fn parse_rows(a: &Value, ext: &[String]) -> Result<(Vec<rules::Cond>, Vec<rules::Act>, bool), String> {
    let unavailable = "Use a condition and action available in the Settings filter editor.";
    let rows = |key: &str, flat_keys: &[&str], flat: Value| -> Result<Vec<Value>, String> {
        match a.get(key).filter(|v| !v.is_null()) {
            Some(Value::Array(v)) if !v.is_empty() && v.len() <= MAX_ROWS => {
                let flat_used = flat_keys.iter().any(|k| match &a[*k] { Value::Null => false, Value::String(s) => !s.is_empty(), Value::Bool(b) => *b, _ => true });
                if flat_used { return Err(format!("Give either {key} or the single-row fields ({}), not both.", flat_keys.join("/"))); }
                Ok(v.clone())
            }
            Some(Value::Array(_)) => Err(format!("Give between 1 and {MAX_ROWS} {key}.")),
            Some(_) => Err(format!("{key} must be an array.")),
            None => Ok(vec![flat]),
        }
    };
    let flat_cond = json!({"field": a["field"], "comparator": a["comparator"], "value": a["value"], "header": a["header"]});
    let flat_act = json!({"action": a["action"], "action_value": a["action_value"], "keepCopy": a["keepCopy"]});
    let mut conds = vec![];
    for c in rows("conditions", &["field", "comparator", "value", "header"], flat_cond)? {
        let field = str_arg(&c, "field");
        if !rules::FIELDS.iter().any(|f| f.0 == field) { return Err(unavailable.into()); }
        let cmp = c["comparator"].as_str().filter(|s| !s.is_empty())
            .unwrap_or_else(|| rules::comparators(field).first().copied().unwrap_or("any"));
        if field != "all" && !rules::comparators(field).contains(&cmp) {
            return Err("This comparison is unavailable for the selected field.".into());
        }
        conds.push(rules::Cond { field: field.into(), cmp: cmp.into(), value: str_arg(&c, "value").into(), header: str_arg(&c, "header").into() });
    }
    let mut acts = vec![];
    for x in rows("actions", &["action", "action_value", "keepCopy"], flat_act)? {
        let kind = str_arg(&x, "action");
        if !rules::ACTS.iter().any(|action| action.0 == kind) || !sieve::action_offered(kind, ext) { return Err(unavailable.into()); }
        acts.push(rules::Act { kind: kind.into(), value: str_arg(&x, "action_value").trim().into(), mailbox: String::new(), keep_copy: x["keepCopy"] == true });
    }
    let kinds: Vec<&str> = acts.iter().map(|x| x.kind.as_str()).collect();
    if kinds.iter().position(|k| *k == "stop").is_some_and(|i| i + 1 != kinds.len()) {
        return Err("\"Don't apply later filters\" must be the last action.".into());
    }
    let rejects = kinds.iter().filter(|k| **k == "reject").count();
    if rejects > 1 || (rejects == 1 && kinds.iter().any(|k| matches!(*k, "move" | "copy" | "keep" | "forward"))) {
        return Err("Reject cannot be combined with another delivery action or a second reject.".into());
    }
    let any = match &a["match"] { Value::Null => false, Value::String(m) if m.is_empty() || m == "all" => false, Value::String(m) if m == "any" => true,
        _ => return Err("match must be all or any.".into()) };
    Ok((conds, acts, any))
}

fn sieve_diff(old: &str, new: &str) -> String {
    let old: Vec<_> = old.lines().collect();
    let new: Vec<_> = new.lines().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..].iter().rev().zip(new[prefix..].iter().rev()).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[prefix..old.len()-suffix], &new[prefix..new.len()-suffix]);
    let mut diff = format!("--- Current Sieve\n+++ Proposed Sieve\n@@ line {} @@\n", prefix + 1);
    for (lines, sign) in [(old, '-'), (new, '+')] {
        for line in lines { diff.push(sign); diff.push_str(line); diff.push('\n'); }
    }
    diff
}

fn save_filter(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = records::approved(ctx, SIEVE, &a["_target"])?;
    let edit = &a["_script"];
    let before = edit["before"].as_str().ok_or("The reviewed script is unavailable.")?;
    let after = edit["after"].as_str().ok_or("The proposed script is unavailable.")?;
    vacation::serialized(&t.client, || t.guarded(ctx, |check| {
        let script = server::read_filter_script_guarded(&t.client, check)?;
        if script.state != str_arg(edit, "state") || script.text != before {
            return Err("The Sieve script changed after approval. Review the filter again.".into());
        }
        script.commit_rules(&t.client, after, check)?;
        Ok(())
    }))?;
    Ok(Outcome::ok(show(&json!({"id": edit["rule"], "saved": true, "added": edit["add"]}))))
}

fn vacation_response(t: &Target, ctx: &Ctx) -> Result<(Value, Value), String> {
    let got = t.request(ctx, "VacationResponse/get", json!({"ids": ["singleton"]}))?;
    let reply = got["list"].as_array().and_then(|l| l.first()).filter(|v| v.is_object())
        .ok_or("The server did not return this account's out-of-office reply.")?;
    Ok((reply.clone(), got["state"].clone()))
}

fn vacation_filters(t: &Target, ctx: &Ctx) -> Result<Option<server::FilterScript>, String> {
    if !t.client.has(SIEVE) { return Ok(None); }
    let script = t.guarded(ctx, |check| server::read_filter_script_guarded(&t.client, check))?;
    Ok(Some(script))
}

fn filters(t: &Target, script: Option<&server::FilterScript>) -> vacation::Filters {
    let acc = t.client.account_for(SIEVE);
    let max = t.client.session["accounts"][&acc]["accountCapabilities"][SIEVE]["maxNumberRedirects"].as_i64();
    script.map(|s| vacation::read_filters(&s.scripts, Some(&s.text), &s.extensions, max)).unwrap_or_default()
}

fn vacation_view(reply: &Value, audience: Option<&Value>, forward: Option<&Value>, enabled: bool) -> Value {
    let domains = audience.and_then(|a| a.get("domains"));
    let audience = match vacation::audience_choice(audience) { 1 => "internal", 2 => "external", _ => "everyone" };
    json!({"enabled": enabled, "subject": reply["subject"], "body": reply["textBody"], "htmlBody": reply["htmlBody"],
        "from_date": reply["fromDate"], "to_date": reply["toDate"], "audience": audience, "audienceDomains": domains, "forward": forward})
}

fn get_vacation(_: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = active(ctx, VACATION)?;
    let (reply, _) = vacation_response(&t, ctx)?;
    let script = vacation_filters(&t, ctx)?;
    let f = filters(&t, script.as_ref());
    Ok(Outcome::ok(show(&vacation_view(&reply, f.audience.as_ref(), f.forward.as_ref(), reply["isEnabled"] == true || f.includes_vacation))))
}

fn choice(a: &Value, t: &Target, ctx: &Ctx, current: &vacation::Filters) -> Result<Option<Value>, String> {
    let Some(choice) = a.get("audience") else { return Ok(current.audience.clone()); };
    let code = match choice.as_str() {
        Some("everyone") => return Ok(None),
        Some("internal") => 1,
        Some("external") => 2,
        _ => return Err("Choose everyone, internal, or external.".into()),
    };
    if !current.audience_available { return Err("This account cannot limit the reply audience.".into()); }
    let account = t.client.account_for("urn:ietf:params:jmap:submission");
    let identities = t.send(ctx, false, || t.client.scoped(&account).identities())?;
    let mut addresses = vec![t.client.username.clone()];
    addresses.extend(identities.iter().filter_map(|v| v["email"].as_str().map(str::to_owned)));
    vacation::audience_for(code, &vacation::own_domains(&addresses)).map(Some).ok_or("The account has no domains for this audience.".into())
}

fn prepare_vacation(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let t = active(ctx, VACATION)?;
    if records::is_read_only(&t) { return Err("This account is read-only.".into()); }
    let (before, state) = vacation_response(&t, ctx)?;
    let script = vacation_filters(&t, ctx)?;
    let f = filters(&t, script.as_ref());
    let mut after = before.clone();
    let mut patch = serde_json::Map::new();
    let enabled = a.get("enabled").map(|v| v.as_bool().ok_or("Give enabled as true or false.")).transpose()?
        .unwrap_or(before["isEnabled"] == true || f.includes_vacation);
    if a.get("enabled").is_some() { patch.insert("isEnabled".into(), json!(enabled)); }
    for (arg, key) in [("subject", "subject"), ("body", "textBody")] {
        if let Some(v) = a.get(arg) {
            let text = v.as_str().ok_or("Give the reply subject and body as text.")?;
            patch.insert(key.into(), json!(text));
            if arg == "body" { patch.insert("htmlBody".into(), Value::Null); }
        }
    }
    for (arg, key) in [("from_date", "fromDate"), ("to_date", "toDate")] {
        if let Some(v) = a.get(arg) {
            let date = match v {
                Value::Null => None,
                Value::String(s) => {
                    let parsed = match vacation::moment_instant(s) {
                        Some(date) => Some(date),
                        None => vacation::parse_moment_dt(s, vacation::user_tz()).map_err(|()| "Give an ISO 8601 date or time.")?,
                    };
                    parsed.map(|date| date.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
                }
                _ => return Err("Give a date, time, or null.".into()),
            };
            patch.insert(key.into(), json!(date));
        }
    }
    for (k, v) in &patch { after[k] = v.clone(); }
    let from = after["fromDate"].as_str();
    let until = after["toDate"].as_str();
    if from.and_then(vacation::moment_instant).zip(until.and_then(vacation::moment_instant)).is_some_and(|(f, u)| f >= u) {
        return Err("The reply must end after it starts.".into());
    }
    vacation::check_message(enabled, after["subject"].as_str().unwrap_or_default(),
        after["textBody"].as_str().unwrap_or_default(), after["htmlBody"].as_str())?;
    let audience = choice(a, &t, ctx, &f)?;
    let forward = match a.get("forward") {
        None => f.forward.clone(),
        Some(Value::Null) => None,
        Some(v) => {
            let to = str_arg(v, "to").trim();
            let (Some(enabled), Some(keep)) = (v["enabled"].as_bool(), v["keepCopy"].as_bool()) else {
                return Err("Give enabled and keepCopy as true or false.".into());
            };
            if !f.forward_available || !server::forward_usable(to) { return Err("Forwarding needs a usable email address and server support.".into()); }
            Some(json!({"enabled": enabled, "to": to, "keepCopy": keep}))
        }
    };
    let forward = forward.as_ref().map(|v| vacation::with_period(v, from, until));
    let req = vacation::SyncRequest { enabled, forward: Some(forward.clone()), audience: Some(audience.clone()), from, until };
    if let Some(s) = &script {
        vacation::plan_sync(&req, &s.scripts, Some(&s.text), &s.extensions)?;
    }
    if patch.is_empty() && forward == f.forward && audience == f.audience { return Err("Give at least one out-of-office change.".into()); }
    let snapshot = script.as_ref().map(|s| json!({"state": s.state, "text": s.text}));
    let description = format!("Change the out-of-office settings on {}. Automatic replies are {}.{}",
        describe_account(&t), if enabled { "on" } else { "off" },
        if forward.as_ref().is_some_and(|v| v["enabled"] == true) { " Forwarding changes where your mail goes." } else { "" });
    a["_details"] = json!(show(&vacation_view(&after, audience.as_ref(), forward.as_ref(), enabled)));
    a["_target"] = records::pin(&t);
    a["_prepared"] = json!({"patch": patch, "before": before, "state": state, "sieve": snapshot,
        "enabled": enabled, "forward": forward, "audience": audience, "from": from, "until": until});
    Ok(description)
}

fn set_vacation(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = records::approved(ctx, VACATION, &a["_target"])?;
    let p = &a["_prepared"];
    vacation::serialized(&t.client, || {
        let (before, state) = vacation_response(&t, ctx)?;
        let script = vacation_filters(&t, ctx)?;
        if before != p["before"] || state != p["state"] || script.as_ref().map(|s| json!({"state": s.state,"text":s.text})).unwrap_or(Value::Null) != p["sieve"] {
            return Err("The out-of-office settings changed after approval. Review them again.".into());
        }
        let reply_wrote = p["patch"].as_object().is_some_and(|m| !m.is_empty());
        if reply_wrote {
            let mut args = json!({"accountId": t.account, "update": {"singleton": p["patch"]}});
            if let Some(state) = state.as_str().filter(|s| !s.is_empty()) { args["ifInState"] = json!(state); }
            let r = t.send(ctx, true, || t.client.call(json!([["VacationResponse/set", args, "v"]])))?;
            if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
            if r[0][1]["updated"].get("singleton").is_none() { return Err(crate::jmap::set_error(&r[0][1]["notUpdated"]["singleton"])); }
        }
        if let Some(script) = script {
            let req = vacation::SyncRequest { enabled: p["enabled"] == true,
                forward: Some(p.get("forward").filter(|v| !v.is_null()).cloned()),
                audience: Some(p.get("audience").filter(|v| !v.is_null()).cloned()), from: p["from"].as_str(), until: p["until"].as_str() };
            let result = t.guarded(ctx, |check| {
                let fresh = server::read_filter_script_guarded(&t.client, check)?;
                let target_id = |s: &server::FilterScript| vacation::target_script(&s.scripts).map(|v| v["id"].clone());
                if fresh.text != script.text || target_id(&fresh) != target_id(&script) { return Err("The filter script changed at the server.".into()); }
                if !reply_wrote && fresh.state != script.state { return Err("The filter script changed at the server.".into()); }
                let plan = vacation::plan_sync(&req, &fresh.scripts, Some(&fresh.text), &fresh.extensions)?;
                fresh.commit_vacation(&t.client, plan, check)
            });
            if let Err(e) = result { return Err(if reply_wrote { format!("The reply was saved, but its filters part was not: {e}") } else { e }); }
        }
        Ok(Outcome::ok("Out-of-office settings saved."))
    })
}

fn prepare_setting(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let key = str_arg(a, "key").to_owned();
    if !ASSISTANT_TOGGLES.contains(&key.as_str()) || !a["value"].is_boolean() {
        return Err("Choose a listed display setting and give a boolean value.".into());
    }
    let old = ctx.mail.setting(&key)?;
    if old == a["value"] { return Err("That setting already has this value.".into()); }
    a["_details"] = json!(format!("{key}\nCurrent value: {old}\nNew value: {}", a["value"]));
    a["_old"] = old;
    Ok(format!("Change Settings preference {key}"))
}

fn change_setting(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    ctx.begin(true)?;
    ctx.mail.change_setting(str_arg(a, "key"), &a["_old"], &a["value"])?;
    Ok(Outcome::ok("Setting changed."))
}

fn prepare_memory(a: &mut Value, _: &Ctx) -> Result<String, String> {
    let note = a["note"].as_str().ok_or("Give the note as text.")?;
    if note.trim().is_empty() || note.chars().count() > super::super::memory::MAX_NOTE {
        return Err("Use between 1 and 300 characters for a note.".into());
    }
    a["_details"] = json!(note);
    Ok("Store this note on this PC for this account and send it to the AI provider with later chats?".into())
}

fn remember(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let note = a["_details"].as_str().ok_or("The reviewed note is unavailable.")?;
    ctx.begin(true)?;
    ctx.mail.remember(note)?;
    Ok(Outcome::ok("Saved in Settings under Assistant memory."))
}

#[cfg(test)]
#[path = "extras_tests.rs"]
mod tests;

#[cfg(test)]
mod combined_filter_tests {
    use super::*;

    fn ext() -> Vec<String> { ["fileinto", "mailbox", "mailboxid", "imap4flags", "copy"].iter().map(|s| s.to_string()).collect() }

    fn proposal() -> Value {
        json!({"name": "Invoices", "match": "any",
            "conditions": [{"field": "from", "comparator": "contains", "value": "billing@x.test"},
                           {"field": "subject", "comparator": "contains", "value": "invoice"}],
            "actions": [{"action": "move", "action_value": "Bills"}, {"action": "mark_read"}]})
    }

    #[test]
    fn the_tool_schema_offers_combined_rows_and_requires_only_a_name() {
        let tool = tools().into_iter().find(|t| t.name == "add_filter_rule").unwrap();
        let props = &tool.parameters["properties"];
        assert_eq!(props["match"]["enum"], json!(["all", "any"]));
        assert_eq!(props["conditions"]["type"], "array");
        assert_eq!(props["actions"]["items"]["properties"]["action"]["enum"][0], "move");
        assert!(props["field"].is_object() && props["action"].is_object(), "the flat form keeps working");
        assert_eq!(tool.parameters["required"], json!(["name"]));
        assert!(matches!(tool.risk, Risk::Confirm));
    }

    #[test]
    fn several_conditions_and_actions_parse_in_order_with_the_match_mode() {
        let (conds, acts, any) = parse_rows(&proposal(), &ext()).unwrap();
        assert!(any);
        assert_eq!(conds.iter().map(|c| c.field.as_str()).collect::<Vec<_>>(), ["from", "subject"]);
        assert_eq!(acts.iter().map(|a| (a.kind.as_str(), a.value.as_str())).collect::<Vec<_>>(), [("move", "Bills"), ("mark_read", "")]);
    }

    #[test]
    fn the_flat_form_is_one_condition_and_one_action_matching_all() {
        let (conds, acts, any) = parse_rows(&json!({"name": "n", "field": "subject", "value": "x", "action": "star"}), &ext()).unwrap();
        assert!(!any && conds.len() == 1 && acts.len() == 1 && conds[0].cmp == "contains");
    }

    #[test]
    fn mixing_arrays_with_flat_fields_and_odd_action_orders_are_refused() {
        let mut a = proposal();
        a["field"] = json!("from");
        assert!(parse_rows(&a, &ext()).unwrap_err().contains("not both"));
        let mut a = proposal();
        a["action"] = json!("star");
        assert!(parse_rows(&a, &ext()).unwrap_err().contains("not both"));
        let mut a = proposal();
        a["conditions"] = json!("from x");
        assert!(parse_rows(&a, &ext()).unwrap_err().contains("array"));
        let mut a = proposal();
        a["match"] = json!(true);
        assert!(parse_rows(&a, &ext()).is_err());
        let mut a = proposal();
        a["actions"] = json!([{"action": "stop"}, {"action": "mark_read"}]);
        assert!(parse_rows(&a, &ext()).unwrap_err().contains("last"));
        a["actions"] = json!([{"action": "mark_read"}, {"action": "stop"}]);
        assert!(parse_rows(&a, &ext()).is_ok());
        let rx: Vec<String> = vec!["reject".into()];
        let mut a = proposal();
        a["actions"] = json!([{"action": "reject", "action_value": "no"}, {"action": "move", "action_value": "Bills"}]);
        assert!(parse_rows(&a, &rx).unwrap_err().contains("Reject"));
        a["actions"] = json!([{"action": "reject", "action_value": "no"}, {"action": "reject", "action_value": "no"}]);
        assert!(parse_rows(&a, &rx).is_err());
        a["actions"] = json!([{"action": "mark_read"}, {"action": "reject", "action_value": "no"}]);
        assert!(parse_rows(&a, &rx).is_ok());
    }

    #[test]
    fn bad_rows_are_refused() {
        let mut a = proposal();
        a["match"] = json!("some");
        assert!(parse_rows(&a, &ext()).is_err());
        let mut a = proposal();
        a["actions"] = json!([]);
        assert!(parse_rows(&a, &ext()).is_err());
        let mut a = proposal();
        a["actions"][1] = json!({"action": "reject", "action_value": "no"});
        assert!(parse_rows(&a, &ext()).is_err(), "reject needs the server extension");
        let mut a = proposal();
        a["conditions"][0]["comparator"] = json!("greater_than");
        assert!(parse_rows(&a, &ext()).is_err());
    }

    fn built() -> Value {
        let (conds, mut acts, any) = parse_rows(&proposal(), &ext()).unwrap();
        acts[0].mailbox = "mb1".into();
        rules::build_rule(&Value::Null, None, "Invoices", any, &conds, &acts, &[("mb1".into(), "Bills".into())], false, false, "", "").unwrap()
    }

    #[test]
    fn the_approval_summary_names_every_condition_and_action() {
        let rule = built();
        let s = rules::summary(&rule);
        assert!(s.contains("From contains billing@x.test or Subject contains invoice"), "{s}");
        assert!(s.contains("Move to folder Bills, Mark as read"), "{s}");
    }

    #[test]
    fn the_combined_filter_round_trips_through_sieve_and_reopens_in_the_editor() {
        let rule = built();
        let text = sieve::generate_meta(&json!({"version": 1, "rules": [rule.clone()]}), "", &ext());
        assert!(text.contains("anyof(header :contains \"From\" \"billing@x.test\", header :contains \"Subject\" \"invoice\")"), "{text}");
        assert!(text.contains("fileinto") && text.contains("Seen"), "{text}");
        let parsed = sieve::parse(&text);
        assert!(!parsed.locked);
        let back = &parsed.metadata["rules"][0];
        assert_eq!(back["matchType"], "any");
        assert_eq!(back["conditions"], rule["conditions"]);
        assert_eq!(back["actions"], rule["actions"]);
        let folders = vec![("mb1".to_string(), "Bills".to_string())];
        let (c, a) = rules::editor_rows(back, &folders);
        assert_eq!((c.len(), a.len()), (2, 2));
    }
}
