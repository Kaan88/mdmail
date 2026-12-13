//! The Settings rule form. The Sieve schema and the candidate-mail scan live in filters_x.
use crate::filters_x::{self as fx, Act, Cond};
use crate::security::Job;
use crate::server_settings::{self as server, row, sel, Cache, Shared};
use crate::ui_types::SettingRow;
use serde_json::{json, Value};
use std::sync::Arc;

const PREFIX: &str = "server.rule.";

pub struct Editor {
    base: Value,
    name: String,
    enabled: bool,
    any: bool,
    conditions: Vec<Cond>,
    actions: Vec<Act>,
    stop: bool,
    spam: bool,
    from: String,
    until: String,
    folders: Vec<(String, String)>,
    tags: Vec<crate::tags::TagDef>,
    extensions: Vec<String>,
    pub(crate) state: String,
    pending: bool,
    message: String,
    scan: Option<(fx::Steps, String)>,
    placement: fx::Placement,
    preview: Option<Result<Vec<Value>, String>>,
    preview_open: bool,
    preview_token: Arc<()>,
    scan_after_save: bool,
    token: Arc<()>,
    /// What the form held when it opened ([`Editor::fingerprint`]): typing is unsaved when it differs.
    start: String,
    /// The footer is asking for an explicit decision about the unsaved changes.
    close_asked: bool,
}

impl Editor {
    fn new(base: Value, k: &Cache, tags: Vec<crate::tags::TagDef>) -> Self {
        let folders = fx::folder_paths(&k.mailboxes);
        let (conditions, actions) = fx::editor_rows(&base, &folders);
        let placement = if base["id"].is_string() { fx::Placement::Current } else { fx::Placement::Suggested };
        let mut e = Self {
            name: base["name"].as_str().unwrap_or_default().into(),
            enabled: base["enabled"] != false,
            any: base["matchType"] == "any",
            stop: base["stopProcessing"] == true,
            spam: base["includeSpam"] == true,
            from: fx::local_day(&base["activeFrom"]),
            until: fx::local_day(&base["activeUntil"]),
            base, conditions, actions, folders, tags,
            extensions: k.sieve_ext.clone(),
            state: k.filter_state.clone(),
            pending: false, message: String::new(), scan: None, token: Arc::new(()),
            placement, preview: None, preview_open: false, preview_token: Arc::new(()), scan_after_save: false,
            start: String::new(), close_asked: false,
        };
        if k.demo {
            e.preview = Some(Ok(["Disk space low on orbit", "Disk space low on atlas", "Code review", "Receipt"].into_iter()
                .enumerate().map(|(i, subject)| json!({"subject": subject, "headers": {"subject": [subject]},
                    "from": [{"name": "Server monitoring", "email": "monitor@example.com"}],
                    "receivedAt": format!("2026-11-{:02}T08:00:00Z", 25 - i)})).collect()));
        }
        e.start = e.fingerprint();
        e
    }

    /// Every field the form edits, as one text.
    fn fingerprint(&self) -> String {
        format!("{:?}", (&self.name, self.enabled, self.any, self.stop, self.spam, &self.from, &self.until, &self.conditions, &self.actions, self.placement, self.scan_after_save))
    }

    /// Typing the form holds that no Save has sent.
    pub(crate) fn dirty(&self) -> bool { !self.pending && self.fingerprint() != self.start }

    pub(crate) fn id(&self) -> Option<&str> { self.base["id"].as_str() }

    fn draft_conditions(&self) -> Option<Value> {
        let mut rule = fx::build_rule(&Value::Null, Some("preview"), "", self.any, &self.conditions,
            &[Act { kind: "mark_read".into(), ..Act::default() }], &[], false, false, "", "").ok()?;
        let original = fx::conds_of(&self.base);
        let saved = rule["conditions"].as_array_mut()?;
        for (raw, condition) in saved.iter_mut().zip(&self.conditions) {
            if let Some(i) = original.iter().position(|old| old == condition) {
                *raw = self.base["conditions"][i].clone();
            }
        }
        Some(rule)
    }

    fn build(&self) -> Result<Value, String> {
        let (old_conditions, old_actions) = fx::editor_rows(&self.base, &self.folders);
        if self.id().is_some() && self.conditions == old_conditions && self.actions == old_actions
            && self.enabled == (self.base["enabled"] != false) && self.any == (self.base["matchType"] == "any")
            && self.stop == (self.base["stopProcessing"] == true) && self.spam == (self.base["includeSpam"] == true)
            && self.from == fx::local_day(&self.base["activeFrom"]) && self.until == fx::local_day(&self.base["activeUntil"])
        {
            let mut rule = self.base.clone();
            let name = self.name.trim();
            rule["name"] = json!(if name.is_empty() { "Filter" } else { name });
            return Ok(rule);
        }
        let mut rule = fx::build_rule(&self.base, self.id(), &self.name, self.any, &self.conditions,
            &self.actions, &self.folders, self.stop, self.spam, &self.from, &self.until)?;
        rule["enabled"] = json!(self.enabled);
        // The form displays a comma-separated list. Preserve an unedited string with a
        // literal comma, or any other existing representation, as the sender intended it.
        let original = fx::conds_of(&self.base);
        let original = original.iter().zip(self.base["conditions"].as_array().into_iter().flatten());
        let saved = rule["conditions"].as_array_mut().expect("built conditions");
        for (value, condition) in saved.iter_mut().zip(&self.conditions) {
            if let Some((_, raw)) = original.clone().find(|(old, _)| *old == condition) {
                *value = raw.clone();
            }
        }
        let original = old_actions.iter().zip(self.base["actions"].as_array().into_iter().flatten());
        let saved = rule["actions"].as_array_mut().expect("built actions");
        for (value, action) in saved.iter_mut().zip(&self.actions) {
            if let Some((_, raw)) = original.clone().find(|(old, _)| *old == action) {
                *value = raw.clone();
            }
        }
        // Opening a rule created elsewhere must not round its exact active period to local days.
        for (key, day) in [("activeFrom", &self.from), ("activeUntil", &self.until)] {
            if let Some(value) = self.base.get(key).filter(|v| fx::local_day(v) == *day) {
                rule[key] = value.clone();
            }
        }
        Ok(rule)
    }

    fn buttons(&mut self, key: &str) -> bool {
        self.close_asked = false;
        match key {
            "condition.add" => self.conditions.push(Cond { field: "from".into(), cmp: "contains".into(), ..Cond::default() }),
            "action.add" => self.actions.push(Act { kind: "move".into(), ..Act::default() }),
            _ => {
                let Some((list, "remove", n)) = indexed(key) else { return false };
                match list {
                    "condition" if self.conditions.len() > 1 && n < self.conditions.len() => { self.conditions.remove(n); }
                    "action" if self.actions.len() > 1 && n < self.actions.len() => { self.actions.remove(n); }
                    _ => return false,
                }
            }
        }
        self.message.clear();
        self.scan = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_stopping_filter_lists_the_filters_blocked_by_its_selected_position() {
        let mut k = Cache::default();
        k.filters_loaded = true;
        k.rules = vec![
            json!({"id":"disk", "name":"Disk alerts", "conditions":[{"field":"subject","comparator":"is","value":"Disk space low"}], "actions":[{"type":"star"}]}),
            json!({"id":"build", "name":"Build alerts", "conditions":[{"field":"subject","comparator":"is","value":"Build failed"}], "actions":[{"type":"keep"}]}),
        ];
        press(&mut k, "new", vec![]);
        let draft = k.rule_editor.as_mut().unwrap();
        edit(draft, "condition.field:0", &json!(3));
        edit(draft, "condition.value:0", &json!("disk"));
        edit(draft, "action.kind:0", &json!(3));
        edit(draft, "stop", &json!(true));
        let displayed = |k: &Cache| {
            let mut shown = vec![];
            rows(k, &mut shown);
            shown
        };
        let shown = displayed(&k);
        let at = shown.iter().position(|r| r.label == "Filters this will block").unwrap();
        assert_eq!(shown[at + 1].label, "Disk alerts");
        assert!(!shown.iter().any(|r| r.label == "Build alerts"));
        assert!(shown.iter().position(|r| r.key == "server.rule.save").unwrap() > at);
        edit(k.rule_editor.as_mut().unwrap(), "placement", &json!(2));
        assert!(!displayed(&k).iter().any(|r| r.label == "Filters this will block"));
    }

    #[test]
    fn fixloop_set04_cancel_requires_an_explicit_discard_at_the_footer() {
        let mut k = Cache::default();
        k.filters_loaded = true;
        press(&mut k, "new", vec![]);
        edit(k.rule_editor.as_mut().unwrap(), "name", &json!("Draft"));
        press(&mut k, "close", vec![]);
        let mut shown = vec![];
        rows(&k, &mut shown);
        assert!(shown[shown.len()-3..].iter().any(|r| r.text == "Keep editing"));
        assert_eq!(shown.last().unwrap().text, "Discard changes");
        press(&mut k, "close", vec![]);
        assert!(k.rule_editor.as_ref().unwrap().dirty());
        press(&mut k, "keepEditing", vec![]);
        assert_eq!(k.rule_editor.as_ref().unwrap().name, "Draft");
        press(&mut k, "close", vec![]);
        press(&mut k, "discard", vec![]);
        assert!(k.rule_editor.is_none());
    }

    #[test]
    fn fixloop_set10_show_uses_the_counted_sample_and_leaves_the_draft_open() {
        let mut k = Cache::default();
        k.filters_loaded = true;
        press(&mut k, "new", vec![]);
        let draft = k.rule_editor.as_mut().unwrap();
        edit(draft, "condition.field:0", &json!(3));
        edit(draft, "condition.value:0", &json!("disk"));
        edit(draft, "name", &json!("Draft"));
        let token = preview_token(&k).unwrap();
        set_preview(&mut k, &token, Ok(vec![
            json!({"subject":"Disk alert", "headers":{"subject":["Disk alert"]},
                   "from":[{"name":"Ops","email":"ops@example.net"}], "receivedAt":"2026-12-01T08:00:00Z"}),
            json!({"subject":"Receipt", "headers":{"subject":["Receipt"]}}),
        ]));
        let display = |k: &Cache| { let mut shown = vec![]; rows(k, &mut shown); shown };
        assert!(display(&k).iter().any(|r| r.key == "server.rule.preview" && r.text == "Show"));
        press(&mut k, "preview", vec![]);
        let shown = display(&k);
        assert!(shown.iter().any(|r| r.label == "Disk alert" && r.desc.contains("ops@example.net") && r.text.contains("2026")));
        assert!(!shown.iter().any(|r| r.label == "Receipt"));
        press(&mut k, "hidePreview", vec![]);
        assert_eq!(k.rule_editor.as_ref().unwrap().name, "Draft");
    }

    #[test]
    fn save_and_scan_keeps_the_recent_mail_sample_and_accepts_an_in_flight_sample() {
        for sample_arrives_before_save in [true, false] {
            let mut k = Cache::default();
            k.filters_loaded = true;
            press(&mut k, "new", vec![]);
            let draft = k.rule_editor.as_mut().unwrap();
            edit(draft, "condition.field:0", &json!(3));
            edit(draft, "condition.value:0", &json!("disk"));
            edit(draft, "action.kind:0", &json!(3));
            edit(draft, "scanAfterSave", &json!(true));
            let rule = draft.build().unwrap();
            let save_token = draft.token.clone();
            let recent_token = preview_token(&k).unwrap();
            let recent = vec![json!({"headers":{"subject":["Disk alert"]}})];
            if sample_arrives_before_save { assert!(set_preview(&mut k, &recent_token, Ok(recent.clone()))); }
            finish_save_with_scan(&mut k, &save_token, rule, "saved".into(), Ok((vec![], "mail".into())));
            if !sample_arrives_before_save { assert!(set_preview(&mut k, &recent_token, Ok(recent))); }
            let saved = k.rule_editor.as_ref().unwrap();
            assert!(saved.id().is_some() && saved.scan.is_some());
            assert!(!Arc::ptr_eq(&saved.token, &save_token), "picker and save callbacks from the old editor stay stale");
            let mut shown = vec![];
            rows(&k, &mut shown);
            assert!(shown.iter().any(|r| r.key == "server.rule.preview" && r.label.starts_with("1 message matches")));
        }
    }

    #[test]
    fn the_editor_uses_the_advertised_actions_and_builds_every_entered_row() {
        let mut k = Cache::default();
        k.filters_loaded = true;
        assert!(press(&mut k, "new", vec![]).is_none());
        let mut shown = Vec::new();
        rows(&k, &mut shown);
        let offered = &shown.iter().find(|r| r.key == "server.rule.action.kind:0").unwrap().options;
        assert!(!offered.iter().any(|s| s.contains("Reject")));
        let editor = k.rule_editor.as_mut().unwrap();
        edit(editor, "condition.field:0", &json!(4));
        edit(editor, "condition.header:0", &json!("List-Id"));
        edit(editor, "condition.value:0", &json!("invoices"));
        editor.buttons("condition.add");
        edit(editor, "condition.value:1", &json!("billing@example.test"));
        edit(editor, "action.kind:0", &json!(3));
        editor.buttons("action.add");
        edit(editor, "action.kind:1", &json!(4));
        let rule = editor.build().unwrap();
        assert_eq!(rule["conditions"][0]["headerName"], "List-Id");
        assert_eq!(rule["conditions"].as_array().unwrap().len(), 2);
        assert_eq!(rule["actions"], json!([{"type":"mark_read"},{"type":"star"}]));
    }

    #[test]
    fn a_name_change_keeps_the_existing_condition_value_and_period() {
        let k = Cache::default();
        let base = json!({"id":"r", "name":"Old", "activeFrom":"2026-12-05T12:00Z",
            "conditions":[{"field":"subject", "comparator":"contains", "value":"literal, comma"}],
            "actions":[{"type":"mark_read"}]});
        let mut e = Editor::new(base.clone(), &k, vec![]);
        assert!(!e.from.is_empty());
        edit(&mut e, "name", &json!("New"));
        let saved = e.build().unwrap();
        assert_eq!(saved["name"], "New");
        assert_eq!(saved["conditions"], base["conditions"]);
        assert_eq!(saved["activeFrom"], base["activeFrom"]);
    }

    #[test]
    fn typing_in_the_filter_editor_is_asked_about_before_it_is_dropped() {
        let mut k = Cache::default();
        k.filters_loaded = true;
        press(&mut k, "new", vec![]);
        // opened and untouched: closes at once, nothing to lose
        assert!(!k.rule_editor.as_ref().unwrap().dirty());
        assert!(press(&mut k, "close", vec![]).is_none() && k.rule_editor.is_none());
        press(&mut k, "new", vec![]);
        edit(k.rule_editor.as_mut().unwrap(), "condition.value:0", &json!("invoices"));
        let shared = Shared::default();
        *shared.lock().unwrap() = k;
        let forms = server::unsaved_forms(&shared);
        assert_eq!(forms.iter().map(|f| f.save).collect::<Vec<_>>(), ["server.rule.save"]);
        let mut k = std::mem::take(&mut *shared.lock().unwrap());
        // Cancel asks, editing resumes the draft, and only an explicit discard closes it.
        press(&mut k, "close", vec![]);
        assert!(k.rule_editor.as_ref().unwrap().close_asked);
        edit(k.rule_editor.as_mut().unwrap(), "condition.value:0", &json!("bills"));
        assert!(!k.rule_editor.as_ref().unwrap().close_asked);
        press(&mut k, "close", vec![]);
        assert!(k.rule_editor.is_some());
        press(&mut k, "discard", vec![]);
        assert!(k.rule_editor.is_none());
        // the asked Discard drops it too
        press(&mut k, "new", vec![]);
        edit(k.rule_editor.as_mut().unwrap(), "condition.value:0", &json!("x"));
        *shared.lock().unwrap() = k;
        server::discard_unsaved(&shared);
        assert!(shared.lock().unwrap().rule_editor.is_none());
    }

    #[test]
    fn editing_another_row_keeps_an_unknown_action_verbatim() {
        let k = Cache::default();
        let base = json!({"id":"r", "name":"Existing",
            "conditions":[{"field":"subject", "comparator":"contains", "value":"before"}],
            "actions":[{"type":"future_action", "value":"untouched", "options":{"future":true}}]});
        let mut editor = Editor::new(base.clone(), &k, vec![]);
        edit(&mut editor, "condition.value:0", &json!("after"));
        let saved = editor.build().unwrap();
        assert_eq!(saved["conditions"][0]["value"], "after");
        assert_eq!(saved["actions"], base["actions"]);
    }
}

fn indexed(key: &str) -> Option<(&str, &str, usize)> {
    let (group, rest) = key.split_once('.')?;
    let (field, i) = rest.split_once(':')?;
    Some((group, field, i.parse().ok()?))
}

fn folder_action(e: &Editor, key: &str) -> Option<usize> {
    let ("action", "folder", i) = indexed(key.strip_prefix(PREFIX)?)? else { return None };
    let action = e.actions.get(i)?;
    (!e.pending && matches!(action.kind.as_str(), "move" | "copy")).then_some(i)
}

pub(crate) fn folder_choices(k: &Cache, key: &str) -> Option<(Arc<()>, Vec<(String, String)>)> {
    let e = k.rule_editor.as_ref().filter(|_| k.rule_lock_reason().is_none())?;
    let i = folder_action(e, key)?;
    let mut choices = e.folders.clone();
    if !e.actions[i].mailbox.is_empty() { choices.push((String::new(), "Clear folder".into())); }
    Some((e.token.clone(), choices))
}

pub(crate) fn choose_folder(k: &mut Cache, key: &str, token: &Arc<()>, folder: &str) -> bool {
    if k.rule_lock_reason().is_some() { return false; }
    let Some(e) = k.rule_editor.as_mut().filter(|e| Arc::ptr_eq(&e.token, token)) else { return false };
    let Some(i) = folder_action(e, key) else { return false };
    if !folder.is_empty() && !e.folders.iter().any(|(id, _)| id == folder) { return false; }
    e.actions[i].mailbox = folder.to_owned();
    e.message.clear();
    e.scan = None;
    true
}

pub(crate) fn preview_token(k: &Cache) -> Option<Arc<()>> { Some(k.rule_editor.as_ref()?.preview_token.clone()) }

pub(crate) fn set_preview(k: &mut Cache, token: &Arc<()>, mail: Result<Vec<Value>, String>) -> bool {
    let Some(e) = k.rule_editor.as_mut().filter(|e| Arc::ptr_eq(&e.preview_token, token)) else { return false };
    e.preview = Some(mail);
    true
}

fn finish_save_with_scan(k: &mut Cache, token: &Arc<()>, rule: Value, saved_state: String, scan: Result<(fx::Steps, String), String>) {
    let Some(old) = k.rule_editor.take_if(|e| Arc::ptr_eq(&e.token, token)) else { return };
    let mut editor = Editor::new(rule, k, old.tags);
    editor.state = saved_state;
    editor.preview = old.preview;
    editor.preview_token = old.preview_token;
    match scan {
        Ok((steps, state)) => {
            editor.message = fx::scan_text(&steps);
            editor.scan = Some((steps, state));
        }
        Err(error) => editor.message = format!("Filter saved. Could not check Inbox: {error}"),
    }
    k.rule_editor = Some(editor);
}

fn button(key: &str, label: &str, help: &str, text: &str) -> SettingRow {
    row("button", &format!("{PREFIX}{key}"), label, help, text, false)
}

fn text(key: &str, label: &str, help: &str, value: &str) -> SettingRow {
    row("text", &format!("{PREFIX}{key}"), label, help, value, false)
}

fn toggle(key: &str, label: &str, help: &str, value: bool) -> SettingRow {
    row("toggle", &format!("{PREFIX}{key}"), label, help, "", value)
}

fn choice(key: &str, label: &str, options: &[&str], index: usize) -> SettingRow {
    sel(&format!("{PREFIX}{key}"), label, options, index as i32)
}

pub(crate) fn demo_rules() -> Vec<Value> {
    let rule = |id, name, conditions: Value, actions: Value, stop, enabled| {
        json!({"id": id, "name": name, "matchType": "all", "conditions": conditions, "actions": actions,
            "stopProcessing": stop, "enabled": enabled, "includeSpam": true})
    };
    let when = |field, comparator, value| json!({"field": field, "comparator": comparator, "value": value});
    let action = |kind, value| json!({"type": kind, "value": value});
    vec![
        rule("reviews", "Code review notices to Projects", json!([when("from", "address_is", "notify@code.example.org"),
            when("subject", "contains", "review")]), json!([action("move", "Projects")]), false, true),
        rule("family", "Tag mail from the family list", json!([when("to", "contains", "family@example.net")]),
            json!([action("add_label", "Family")]), false, true),
        rule("server", "Server alerts", json!([when("subject", "contains", "Disk")]),
            json!([action("mark_read", ""), action("move", "Server")]), true, true),
        rule("disk", "Disk alerts stay in Inbox", json!([when("subject", "contains", "Disk space low")]),
            json!([action("keep", "")]), true, true),
        rule("news", "Newsletters to Reading", json!([{"field": "header", "headerName": "List-Id",
            "comparator": "contains", "value": "news.example.org"}]), json!([action("move", "Reading")]), false, false),
    ]
}

pub fn rows(k: &Cache, out: &mut Vec<SettingRow>) {
    let Some(e) = &k.rule_editor else {
        out.push(button("new", "Your filters", "", "New filter"));
        if !k.rules.is_empty() {
            out.push(toggle("details", "Show each filter's conditions and actions", "", !k.rules_compact));
        }
        for (i, r) in k.rules.iter().enumerate() {
            let Some(id) = r["id"].as_str() else { continue };
            let warning = fx::blocker(&k.rules[..i], r).map(|b| {
                format!("“{}” (no. {}) catches this mail first and stops.", fx::rule_name(&k.rules[b]), b + 1)
            }).unwrap_or_default();
            let summary = fx::card_summary(r);
            let mut card = row("rule", id, fx::rule_name(r), &summary.description(), &warning, r["enabled"] != false);
            card.index = i as i32;
            card.filter_summary = (!k.rules_compact).then(|| Box::new(summary));
            out.push(card);
        }
        return;
    };
    out.push(row("section", "server.rule.heading", if e.id().is_some() { "Edit filter" } else { "New filter" },
        "Changes take effect when you save.", "", false));
    if !e.message.is_empty() {
        out.push(row("value", "server.rule.message", &e.message, "", "", false));
    }
    if e.pending { return; }
    if let Some((steps, _)) = &e.scan {
        if fx::plan_count(steps) != 0 {
            out.push(button("apply", "Apply filter to matching messages", "", "Apply changes"));
            out.push(button("dismissScan", "", "", "Cancel preview"));
        }
    }
    if let Some(warning) = fx::unsupported_warning(&e.base, &e.extensions) {
        out.push(row("section", "", "A saved action is unavailable", &warning, "", false));
    }
    out.push(row("section", "", "When a message arrives", "", "", false));
    out.push(choice("match", "If these conditions match", &["All", "Any"], usize::from(e.any)));
    for (i, c) in e.conditions.iter().enumerate() {
        out.push(row("section", "", &format!("Condition {}", i + 1), "", "", false));
        let fields: Vec<_> = fx::FIELDS.iter().map(|f| f.1).collect();
        out.push(choice(&format!("condition.field:{i}"), "Field", &fields, fx::FIELDS.iter().position(|f| f.0 == c.field).unwrap_or(0)));
        let comparators = fx::comparators(&c.field);
        if !comparators.is_empty() {
            let labels: Vec<_> = comparators.iter().map(|cmp| fx::cmp_label(cmp)).collect();
            out.push(choice(&format!("condition.comparator:{i}"), "Comparison", &labels, comparators.iter().position(|cmp| *cmp == c.cmp).unwrap_or(0)));
        }
        if c.field == "header" {
            out.push(text(&format!("condition.header:{i}"), "Header name", "For example, List-Id.", &c.header));
        }
        let kind = fx::value_kind(c);
        let hint = match kind {
            "size" => "Enter bytes, or use a suffix such as 500K or 10M.",
            "types" => "Enter one or more file types, separated by commas.",
            "text" if c.cmp == "regex" => "Enter one regular expression.",
            "text" => "Separate multiple values with commas.",
            _ => "",
        };
        let label = if kind == "size" { "Size (bytes)" } else { "Value" };
        if !hint.is_empty() { out.push(text(&format!("condition.value:{i}"), label, hint, &c.value)); }
        if e.conditions.len() > 1 { out.push(button(&format!("condition.remove:{i}"), "", "", "Remove condition")); }
    }
    out.push(button("condition.add", "", "", "Add condition"));
    let conditions = e.draft_conditions();
    let mut matches = None;
    let preview = match (&conditions, &e.preview) {
        (None, _) => "Complete the conditions to see how many messages match.".into(),
        (_, None) => "Checking recent mail…".into(),
        (_, Some(Err(_))) => "Could not check recent mail. Reopen the editor to retry.".into(),
        (Some(rule), Some(Ok(mail))) => {
            matches = fx::preview_matches(rule, mail);
            match &matches {
                Some(found) => format!("{} {} among {} recent messages (last 30 days).",
                    found.len(), if found.len() == 1 { "message matches" } else { "messages match" }, mail.len()),
                None => "These conditions are checked by the server when mail arrives.".into(),
            }
        }
    };
    if let Some(found) = matches.filter(|found| !found.is_empty()) {
        if e.preview_open {
            out.push(button("hidePreview", &preview, "", "Hide"));
            for message in found {
                let senders = message["from"].as_array().into_iter().flatten().filter_map(|from| {
                    let address = from["email"].as_str()?;
                    Some(match from["name"].as_str().filter(|name| !name.is_empty()) {
                        Some(name) => format!("{name} <{address}>"),
                        None => address.to_owned(),
                    })
                }).collect::<Vec<_>>().join(", ");
                let subject = message["subject"].as_str().filter(|s| !s.is_empty()).unwrap_or("(No subject)");
                let date = fx::local_day(&message["receivedAt"]);
                out.push(row("value", "", subject, if senders.is_empty() { "Unknown sender" } else { &senders },
                    if date.is_empty() { "Unknown date" } else { &date }, false));
            }
        } else {
            out.push(button("preview", &preview, "", "Show"));
        }
    } else {
        out.push(row("value", "server.rule.preview", &preview, "", "", false));
    }
    for (i, a) in e.actions.iter().enumerate() {
        let heading = if i == 0 { "Then".to_owned() } else { format!("Action {}", i + 1) };
        out.push(row("section", "", &heading, "", "", false));
        let offered = fx::offered_acts(&e.extensions, &a.kind);
        let mut options: Vec<_> = offered.iter().map(|&n| fx::ACTS[n].1).collect();
        let unknown = format!("Saved action ({})", a.kind);
        let selected = offered.iter().position(|&n| fx::ACTS[n].0 == a.kind).unwrap_or_else(|| {
            options.push(&unknown);
            offered.len()
        });
        out.push(choice(&format!("action.kind:{i}"), "Action", &options, selected));
        match offered.get(selected).map(|&n| fx::ACTS[n].2).unwrap_or_default() {
            "folder" => {
                let caption = e.folders.iter().find(|f| f.0 == a.mailbox).map_or("Choose a folder", |f| f.1.as_str());
                out.push(button(&format!("action.folder:{i}"), "Folder", "", caption));
            }
            "tag" => {
                let mut options = vec!["Choose a tag"];
                options.extend(e.tags.iter().map(|tag| tag.label.as_str()));
                let index = e.tags.iter().position(|tag| tag.id == a.value).map_or(0, |n| n + 1);
                if index == 0 && !a.value.is_empty() {
                    out.push(text(&format!("action.value:{i}"), "Saved tag keyword", "This tag is absent from your tag list.", &a.value));
                }
                out.push(choice(&format!("action.tag:{i}"), "Tag", &options, index));
            }
            "address" => {
                out.push(text(&format!("action.value:{i}"), "Forward to", "", &a.value));
                out.push(toggle(&format!("action.keep:{i}"), "Keep a copy", "", a.keep_copy));
            }
            "text" => out.push(text(&format!("action.value:{i}"), "Rejection message", "Sent to the person who wrote to you.", &a.value)),
            _ => {}
        }
        if e.actions.len() > 1 { out.push(button(&format!("action.remove:{i}"), "", "", "Remove action")); }
    }
    out.push(button("action.add", "", "", "Add action"));
    out.push(toggle("stop", "Stop later filters", "Filters below this one don't run on these messages.", e.stop));
    out.push(row("section", "", "Filter options", "", "", false));
    out.push(text("name", "Name", "", &e.name));
    out.push(toggle("enabled", "Enable filter", "Applies to incoming mail.", e.enabled));
    out.push(toggle("spam", "Include spam", "Also move or copy messages marked as junk.", e.spam));
    out.push(text("from", "Active from", "Optional date, YYYY-MM-DD.", &e.from));
    out.push(text("until", "Active through", "Optional date, YYYY-MM-DD.", &e.until));
    if let Some((id, at)) = e.id().and_then(|id| k.rules.iter().position(|r| r["id"] == id).map(|at| (id, at))) {
        out.push(row("section", "", "Saved filter", "", "", false));
        if at > 0 { out.push(button("up", "", "", "Move up")); }
        if at + 1 < k.rules.len() { out.push(button("down", "", "", "Move down")); }
        let help = fx::retro_unsupported(&e.base).unwrap_or("Check which Inbox messages the saved filter would change.");
        if fx::retro_unsupported(&e.base).is_none() {
            out.push(button("scan", "Run on existing mail", help, "Check Inbox…"));
        } else {
            out.push(row("section", "", "Run on existing mail", help, "", false));
        }
        out.push(button(&format!("delete:{id}"), "", "", "Delete filter…"));
    }
    let saved_draft = e.build().ok();
    let saveable = saved_draft.is_some();
    let proposed = saved_draft.or_else(|| {
        let mut draft = e.draft_conditions()?;
        draft["id"] = e.base["id"].clone();
        draft["enabled"] = json!(e.enabled);
        // Until the action is complete, don't assume that spam will be skipped.
        Some(draft)
    });
    let (suggested, help) = if let Some(rule) = &proposed {
        let (at, label) = fx::placement(&k.rules, rule, fx::Placement::Suggested);
        let existing = e.id().and_then(|id| k.rules.iter().position(|r| r["id"] == id));
        let help = if at < existing.unwrap_or(k.rules.len()) && fx::blocker(&k.rules[..existing.unwrap_or(k.rules.len())], rule) == Some(at) {
            format!("“{}” also matches these messages and stops later filters.", fx::rule_name(&k.rules[at]))
        } else if existing.is_some() { "This keeps the filter in its current position.".into() }
        else { "Runs before the other filters.".into() };
        (format!("Suggested: {label}"), help)
    } else { ("Suggested".into(), "Complete the conditions to see the suggested position.".into()) };
    out.push(row("section", "", "Where in the list", &format!("{suggested}. {help}"), "", false));
    let mut choices = vec!["Suggested", "At the top", "At the bottom"];
    if e.id().is_some() { choices.push("Keep current position"); }
    let mut position = choice("placement", "Position", &choices, match e.placement {
        fx::Placement::Suggested => 0, fx::Placement::Top => 1, fx::Placement::Bottom => 2, fx::Placement::Current => 3,
    });
    position.desc = "At the bottom, an earlier filter can stop matching messages first.".into();
    out.push(position);
    if let Some(rule) = proposed.as_ref().filter(|_| saveable && e.id().is_none()) {
        let (at, _) = fx::placement(&k.rules, rule, e.placement);
        let blocked = fx::blocked_by_insertion(&k.rules, rule, at);
        if !blocked.is_empty() {
            out.push(row("section", "", "Filters this will block", "This filter will match their messages first and stop processing.", "", false));
            for filter in blocked {
                out.push(row("value", "", fx::rule_name(filter), "", "", false));
            }
        }
    }
    if proposed.as_ref().is_some_and(|rule| fx::retro_unsupported(rule).is_none()) || e.scan_after_save {
        out.push(toggle("scanAfterSave", "Also apply to existing messages", "Review matching Inbox messages after saving.", e.scan_after_save));
    }
    out.push(button("save", "", "", "Save filter"));
    if e.close_asked {
        out.push(row("value", "server.rule.discardPrompt", "Discard unsaved changes to this filter?", "", "", false));
        out.push(button("keepEditing", "", "", "Keep editing"));
        out.push(button("discard", "", "", "Discard changes"));
    } else {
        out.push(button("close", "", "", "Cancel"));
    }
}

pub fn edit(e: &mut Editor, key: &str, value: &Value) {
    if e.pending { return; }
    e.close_asked = false;
    let value_text = || value.as_str().unwrap_or_default().to_string();
    let on = value == true;
    let idx = value.as_u64().unwrap_or_default() as usize;
    if let Some((group, field, n)) = indexed(key) {
        match group {
            "condition" => if let Some(c) = e.conditions.get_mut(n) {
                match field {
                    "field" => if let Some((field, _)) = fx::FIELDS.get(idx).filter(|f| f.0 != c.field) {
                        *c = Cond { field: (*field).into(), cmp: fx::comparators(field).first().copied().unwrap_or("any").into(), ..Cond::default() };
                    },
                    "comparator" => if let Some(cmp) = fx::comparators(&c.field).get(idx) { c.cmp = (*cmp).into(); },
                    "header" => c.header = value_text(),
                    "value" => c.value = value_text(),
                    _ => {}
                }
            },
            "action" => if let Some(a) = e.actions.get_mut(n) {
                match field {
                    "kind" => if let Some(&i) = fx::offered_acts(&e.extensions, &a.kind).get(idx) {
                        if a.kind != fx::ACTS[i].0 { *a = Act { kind: fx::ACTS[i].0.into(), ..Act::default() }; }
                    },
                    "folder" => a.mailbox = idx.checked_sub(1).and_then(|i| e.folders.get(i)).map(|f| f.0.clone()).unwrap_or_default(),
                    "tag" => a.value = idx.checked_sub(1).and_then(|i| e.tags.get(i)).map(|tag| tag.id.clone()).unwrap_or_default(),
                    "keep" => a.keep_copy = on,
                    "value" => a.value = value_text(),
                    _ => {}
                }
            },
            _ => {}
        }
    } else {
        match key {
            "name" => e.name = value_text(),
            "enabled" => e.enabled = on,
            "match" => e.any = idx == 1,
            "from" => e.from = value_text(),
            "until" => e.until = value_text(),
            "stop" => e.stop = on,
            "spam" => e.spam = on,
            "placement" => if let Some(choice) = [fx::Placement::Suggested, fx::Placement::Top, fx::Placement::Bottom, fx::Placement::Current].get(idx) {
                e.placement = *choice;
            },
            "scanAfterSave" => e.scan_after_save = on,
            _ => {}
        }
    }
    e.message.clear();
    e.scan = None;
}

pub fn press(k: &mut Cache, key: &str, tags: Vec<crate::tags::TagDef>) -> Option<Job> {
    if k.rule_lock_reason().is_some() || !(k.filters_loaded || k.demo) { return None; }
    if let Some((verb, argument)) = key.split_once(':') {
        if matches!(verb, "up" | "down" | "drop" | "above") {
            if k.rule_editor.is_some() { return None; }
            let (id, gap) = if verb == "drop" {
                let (gap, id) = argument.split_once(':')?;
                (id, Some(gap.parse().ok()?))
            } else { (argument, None) };
            let index = k.rules.iter().position(|r| r["id"] == id)?;
            let base = k.rules[index].clone();
            let id = id.to_owned();
            let state = k.filter_state.clone();
            let gap = if verb == "above" { fx::blocker(&k.rules[..index], &base) } else { gap };
            let dir = match verb { "up" => -1, "down" => 1, _ => 0 };
            if dir == 0 && gap.is_none() { return None; }
            let change = move |rules: &[Value]| match gap {
                Some(gap) => fx::move_to_gap(rules, &id, gap),
                None => fx::moved(rules, &id, dir),
            };
            if k.demo {
                k.rules = change(&k.rules);
                k.script_text = crate::sieve::generate(&k.rules, "");
                return None;
            }
            return Some(Box::new(move |c, cache| server::update_rules(c, cache, &state, &base, change).map(|_| ())));
        }
    }
    if key == "new" || key.starts_with("edit:") {
        let base = if let Some(id) = key.strip_prefix("edit:") {
            k.rules.iter().find(|r| r["id"] == id)?.clone()
        } else { Value::Null };
        k.rule_editor = Some(Editor::new(base, k, tags));
        return None;
    }
    let e = k.rule_editor.as_mut()?;
    if e.pending { return None; }
    if key == "close" {
        if e.dirty() {
            e.close_asked = true;
        } else {
            k.rule_editor = None;
        }
        return None;
    }
    if key == "keepEditing" { e.close_asked = false; return None; }
    if key == "discard" {
        if e.close_asked { k.rule_editor = None; }
        return None;
    }
    if matches!(key, "preview" | "hidePreview") {
        e.preview_open = key == "preview";
        return None;
    }
    if e.buttons(key) { return None; }
    if key == "dismissScan" { e.scan = None; e.message.clear(); return None; }
    if k.demo { e.message = "Sign in to save or run filters.".into(); return None; }

    let token = e.token.clone();
    let finish = move |cache: &Shared, result: Result<Option<String>, String>, close: bool| {
        let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = k.rule_editor.as_mut().filter(|e| Arc::ptr_eq(&e.token, &token)) {
            if result.is_ok() && close { k.rule_editor = None; }
            else {
                e.pending = false;
                match &result {
                    Ok(Some(state)) => { e.state = state.clone(); e.message.clear(); }
                    Err(err) => e.message = err.clone(),
                    _ => {}
                }
            }
        }
        result.map(|_| ())
    };
    let base = e.base.clone();
    let state = e.state.clone();
    let job: Job = match key {
        "save" => {
            let rule = match e.build() { Ok(r) => r, Err(err) => { e.message = err; return None; } };
            let placement = e.placement;
            let scan = e.scan_after_save;
            if scan {
                if let Some(why) = fx::retro_unsupported(&rule) { e.message = why.into(); return None; }
            }
            let token = e.token.clone();
            Box::new(move |c, cache| {
                let result = server::update_rules(c, cache, &state, &base, |rules| fx::save_at(rules, rule.clone(), placement));
                let Ok(saved_state) = result else { return finish(cache, result.map(Some), false) };
                if !scan { return finish(cache, Ok(Some(saved_state)), true); }
                let preview = fx::scan_inbox(c, &rule);
                let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
                finish_save_with_scan(&mut k, &token, rule, saved_state, preview);
                Ok(())
            })
        }
        "up" | "down" => {
            let dir = if key == "up" { -1 } else { 1 };
            Box::new(move |c, cache| {
                let result = server::update_rules(c, cache, &state, &base, |rules| fx::moved(rules, base["id"].as_str().unwrap_or_default(), dir));
                finish(cache, result.map(Some), false)
            })
        }
        "scan" => {
            let token = e.token.clone();
            Box::new(move |c, cache| {
                let scan = fx::scan_inbox(c, &base);
                let result = scan.as_ref().map(|_| None).map_err(Clone::clone);
                if let Ok((steps, state)) = scan {
                    let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(e) = k.rule_editor.as_mut().filter(|e| Arc::ptr_eq(&e.token, &token)) {
                        e.message = fx::scan_text(&steps);
                        e.scan = Some((steps, state));
                    }
                }
                finish(cache, result, false)
            })
        }
        "apply" => {
            let (steps, state) = e.scan.take()?;
            let token = e.token.clone();
            Box::new(move |c, cache| {
                let n = fx::plan_count(&steps);
                let applied = fx::apply_plan(c, state, &steps);
                let message = fx::applied_text(&applied, n);
                {
                    let mut k = cache.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(e) = k.rule_editor.as_mut().filter(|e| Arc::ptr_eq(&e.token, &token)) { e.message = message.clone(); }
                }
                let result = if matches!(applied, fx::Applied::Done(_)) { Ok(None) } else { Err(message) };
                finish(cache, result, false)
            })
        }
        _ => return None,
    };
    e.pending = true;
    e.message = match key { "scan" => "Checking Inbox…", "apply" => "Applying filter…", _ => "Saving filter…" }.into();
    Some(job)
}
