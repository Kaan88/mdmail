//! The AI settings page's rows: three tabs (Connections, Assistant, Memory & history). The
//! Connections tab lists every connection (the starred one is the default) and shows the
//! selected connection's details: type, preset, address, key, model, Test, Set as default, its
//! models in the panel's menu, and Remove. A search shows every tab's and connection's rows, so a
//! match anywhere is found; editing a connection's row selects it.
use crate::assistant::{
    config::{self, Actions, Connection, Kind, Settings, PRESETS},
    sse::Cancel,
};
use crate::ui_types::SettingRow;
use mdshared_ui::settings::Value;
use std::time::Duration;

pub const SAVE: &str = "ai.save";
/// The tab chooser's row.
pub const TAB: &str = "ai.tab";
pub(super) const MEMORY_SYNC: &str = "ai.memory.sync";
pub(super) const ACTION_MODE: &str = "ai.actions";
pub const ADD: &str = "ai.add";
pub const SELECT: &str = "ai.select.";
pub const MAKE_DEFAULT: &str = "ai.default.";
pub(super) const LIST_HEADING: &str = "ai.connections";
/// The Connections heading's note.
pub(super) const LIST_NOTE: &str = "The starred connection is the default.";
const ADDRESS_HELP: &str = "Include /v1 for a Chat Completions service. Anthropic uses the Messages API.";
pub(super) const KEY_REENTRY: &str = "Re-enter this key. The saved key has no verified address.";
pub const TEST_TIMEOUT: Duration = Duration::from_secs(30);
const ACTIONS: [Actions; 3] = [Actions::Off, Actions::Ask, Actions::Auto];
const EFFORT: [&str; 5] = ["", "low", "medium", "high", "max"];

/// The page's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab { #[default] Connections, Assistant, Memory }

pub const TABS: [(Tab, &str); 3] = [(Tab::Connections, "Connections"), (Tab::Assistant, "Assistant"), (Tab::Memory, "Memory & history")];

/// What the page shows: a tab and the selected connection, or every row (a search).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct View {
    pub tab: Tab,
    pub selected: Option<String>,
    pub all: bool,
}

impl View {
    /// The selected connection, else the default one.
    pub fn selected<'a>(&self, s: &'a Settings) -> Option<&'a Connection> {
        self.selected.as_deref().and_then(|id| s.conn(id)).or(s.default_conn())
    }
}

/// A connection row's key: `ai.c.<id>.<field>`.
pub fn conn_key(id: &str, field: &str) -> String { format!("ai.c.{id}.{field}") }

/// A connection row's id and field.
pub fn conn_field(key: &str) -> Option<(&str, &str)> {
    key.strip_prefix("ai.c.")?.split_once('.')
}

/// The suffix of Claude on this computer's model row (a combo with its suggestions).
pub const CLAUDE_MODEL: &str = ".claudeModel";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check { Connection(String), Models(String) }

impl Check {
    pub fn of(key: &str) -> Option<Self> {
        if let Some(id) = key.strip_prefix("ai.models.") { return Some(Self::Models(id.into())); }
        key.strip_prefix("ai.test.").map(|id| Self::Connection(id.into()))
    }

    pub fn starting(&self, form: &Settings) -> &'static str {
        match self {
            Self::Connection(id) if form.conn(id).is_some_and(|c| c.kind == Kind::Claude) => "Looking for Claude Code…",
            Self::Connection(_) => "Testing…",
            Self::Models(_) => "Getting models…",
        }
    }

    /// The connection the check is for.
    pub fn id(&self) -> &str {
        match self { Self::Connection(id) | Self::Models(id) => id }
    }

    pub fn run(&self, form: &mut Settings, cancel: &Cancel, progress: &mut dyn FnMut(String),
        approval: Option<&mut dyn FnMut(&std::path::Path) -> bool>) -> (String, bool) {
        let Some(conn) = form.conn(self.id()) else { return ("This connection was removed.".into(), false) };
        if conn.kind != Kind::Claude {
            if let Err(e) = validate_url(conn.label(), &conn.base_url) { return (form.redact(&e), false); }
        }
        let claude = conn.kind == Kind::Claude;
        let (message, ok) = match self {
            Self::Models(id) => config::refresh_models_with_approval(form, id, cancel, approval),
            Self::Connection(id) if claude => config::test_connection_progress(form, id, cancel, progress, approval),
            Self::Connection(id) => config::test_connection(form, id, cancel),
        };
        let message = if !ok && cancel.timed_out() {
            match self {
                Self::Models(_) => "Getting models timed out. Check the service and try again.",
                Self::Connection(_) => "The test timed out. Check the service and try again.",
            }
        } else { &message };
        (form.redact(message), ok)
    }
}

/// The Test button's key for an API key row.
pub fn key_test(key: &str) -> Option<String> {
    match conn_field(key)? {
        (id, "key") => Some(format!("ai.test.{id}")),
        _ => None,
    }
}

pub fn for_file() -> Settings {
    Settings::load_from(&config::read_file().unwrap_or_default(), &|_| None)
}

pub fn validate(form: &Settings) -> Result<(), String> {
    for c in form.connections.iter().filter(|c| c.kind != Kind::Claude) {
        validate_url(c.label(), &c.base_url)?;
    }
    Ok(())
}

fn validate_url(service: &str, base: &str) -> Result<(), String> {
    if base.is_empty() { return Ok(()); }
    let valid = reqwest::Url::parse(base).ok().is_some_and(|url| {
        matches!(url.scheme(), "http" | "https") && url.has_host()
            && url.username().is_empty() && url.password().is_none()
            && url.query().is_none() && url.fragment().is_none()
    });
    if !valid {
        return Err(format!("Enter an HTTP or HTTPS API address for {service} without credentials, a query or a fragment."));
    }
    crate::assistant::http::check_url(base).map(|_| ()).map_err(|error| format!("{service} API address. {}", error.message))
}

/// The kinds a connection's Type can change to: Claude on this computer only while there is no
/// other.
fn kinds_for(s: &Settings, id: &str) -> Vec<Kind> {
    let other_claude = s.connections.iter().any(|c| c.kind == Kind::Claude && c.id != id);
    Kind::ALL.into_iter().filter(|k| *k != Kind::Claude || !other_claude).collect()
}

/// Applies a change of row `key`; false when the key is not one of these rows.
pub fn edit(form: &mut Settings, key: &str, value: Value) -> bool {
    if let Some((id, field)) = conn_field(key) {
        let id = id.to_string();
        if form.conn(&id).is_none() { return false; }
        match (field, value) {
            ("name", Value::Text(v)) => form.conn_mut(&id).unwrap().name = v.trim().into(),
            ("base", Value::Text(v)) => form.set_base_url(&id, &v),
            ("key", Value::Text(v)) => form.set_key(&id, &v),
            ("model" | "claudeModel", Value::Text(v)) => form.conn_mut(&id).unwrap().model = v.trim().into(),
            ("addModel", Value::Text(v)) => {
                let m = v.trim();
                let c = form.conn_mut(&id).unwrap();
                if c.kind == Kind::OpenAi && !m.is_empty() && m != c.model.trim() && !c.menu_models.iter().any(|x| x == m) {
                    c.menu_models.push(m.into());
                }
            }
            ("path", Value::Text(v)) => form.conn_mut(&id).unwrap().path = v.trim().into(),
            ("enabled", Value::Bool(v)) => form.conn_mut(&id).unwrap().enabled = v,
            ("type", Value::Choice(i)) => match kinds_for(form, &id).get(i) {
                Some(kind) => { form.set_kind(&id, *kind); }
                None => return false,
            },
            ("preset", Value::Choice(i)) if i < PRESETS.len() => form.set_preset(&id, PRESETS[i].id),
            _ => return false,
        }
        return true;
    }
    match (key, value) {
        ("ai.instructions", Value::Text(v)) => form.instructions = v.trim().into(),
        ("ai.prompts", Value::Text(v)) => form.prompts = v.trim().into(),
        ("ai.translateTo", Value::Text(v)) => form.translate_to = v.trim().into(),
        ("ai.lookups", Value::Bool(v)) => form.lookups = v,
        ("ai.visible", Value::Bool(v)) => form.hidden = !v,
        ("ai.memory", Value::Bool(v)) => form.memory = v,
        (ACTION_MODE, Value::Choice(i)) if i < ACTIONS.len() => form.actions = ACTIONS[i],
        ("ai.effort", Value::Choice(i)) if i < EFFORT.len() => form.effort = EFFORT[i].into(),
        (k, Value::Bool(on)) if k.starts_with("ai.show-model.") => {
            let model = &k["ai.show-model.".len()..];
            if let Some((id, name)) = model.split_once(':') {
                if let Some(c) = form.conn_mut(id).filter(|c| c.kind == Kind::OpenAi) {
                    if !on { c.menu_models.retain(|old| old != name); }
                    return true;
                }
            }
            form.hidden_models.retain(|old| old != model);
            if !on { form.hidden_models.push(model.into()); }
        }
        _ => return false,
    }
    true
}

/// A button of the Connections tab: select, add, make default, remove. Returns the connection
/// to select afterwards (none: the button is not one of these).
pub fn button(form: &mut Settings, key: &str) -> Option<Option<String>> {
    if key == ADD {
        return Some(form.add_connection(Kind::OpenAi, config::CUSTOM));
    }
    if let Some(id) = key.strip_prefix(SELECT) {
        return Some(form.conn(id).map(|c| c.id.clone()));
    }
    if let Some(id) = key.strip_prefix(MAKE_DEFAULT) {
        if form.conn(id).is_some() { form.default_connection = id.into(); }
        return Some(Some(id.into()));
    }
    if let Some(id) = key.strip_prefix("ai.remove.") {
        form.remove_connection(id);
        return Some(form.default_conn().map(|c| c.id.clone()));
    }
    None
}

fn row(kind: &str, key: &str, label: &str, desc: &str, text: &str) -> SettingRow {
    SettingRow { kind: kind.into(), key: key.into(), label: label.into(), desc: desc.into(), text: text.into(), ..Default::default() }
}

fn choice(key: &str, label: &str, desc: &str, options: &[&str], index: usize) -> SettingRow {
    SettingRow { options: options.iter().map(|o| (*o).into()).collect(), index: index as i32, ..row("select", key, label, desc, "") }
}

fn toggle(key: &str, label: &str, desc: &str, on: bool) -> SettingRow {
    SettingRow { on, ..row("toggle", key, label, desc, "") }
}

/// The line under a connection in the list: its kind, address and model.
fn summary(c: &Connection, show_address: bool) -> String {
    let host = |url: &str| { let url = url.trim(); url.split_once("://").map_or(url, |(_, rest)| rest).trim_end_matches('/').to_string() };
    let model = c.chosen_model();
    match c.kind {
        Kind::Claude if !c.enabled => "Off · uses Claude Code’s login, no key".into(),
        Kind::Claude => format!("Uses Claude Code’s login · {}", config::claude_model_name_in(&model, &c.model_list)),
        _ => {
            let address = if show_address { host(&c.base_url) } else { String::new() };
            [c.kind.label().to_string(), address, model].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · ")
        }
    }
}

pub(super) fn connection_caption(c: &Connection) -> String { summary(c, false) }

pub(crate) fn index_rows() -> Vec<SettingRow> {
    let mut settings = Settings::default();
    settings.connections = [Kind::OpenAi, Kind::Anthropic, Kind::Claude].into_iter()
        .map(|kind| Connection::new(kind.id(), kind)).collect();
    rows(&settings, &View { all: true, ..View::default() })
}

pub fn rows(s: &Settings, view: &View) -> Vec<SettingRow> {
    let mut rows = Vec::new();
    if !view.all {
        let index = TABS.iter().position(|(t, _)| *t == view.tab).unwrap_or(0);
        rows.push(choice(TAB, "Show", "", &TABS.map(|(_, l)| l), index));
    }
    if view.all || view.tab == Tab::Connections {
        rows.push(row("section", LIST_HEADING, "Connections", LIST_NOTE, ""));
        let selected = view.selected(s).map(|c| c.id.clone());
        let default = s.default_conn().map(|c| c.id.clone());
        for c in &s.connections {
            let star = if default.as_deref() == Some(c.id.as_str()) { " ★" } else { "" };
            let open = !view.all && selected.as_deref() == Some(c.id.as_str());
            rows.push(row("button", &format!("{SELECT}{}", c.id), &format!("{}{star}", c.label()), &summary(c, true), if open { "Editing" } else { "Edit" }));
        }
        // the noun stays at every width (Phase 3, M02)
        rows.push(row("button", ADD, "Add a connection", "", "Add connection"));
        for c in &s.connections {
            if view.all || selected.as_deref() == Some(c.id.as_str()) { rows.extend(connection_rows(s, c, default.as_deref() == Some(c.id.as_str()))); }
        }
    }
    if view.all || view.tab == Tab::Assistant {
        rows.extend(assistant_rows(s));
    }
    if view.all || view.tab == Tab::Memory {
        rows.push(row("section", "", "Memory", "", ""));
        rows.push(toggle("ai.memory", "Remember notes for later chats",
            "Keep notes from chats separately for each account.", s.memory));
        rows.push(row("button", MEMORY_SYNC, "Sync for this account",
            "", "Device sync"));
    }
    rows
}

fn connection_rows(s: &Settings, c: &Connection, is_default: bool) -> Vec<SettingRow> {
    let key = |field: &str| conn_key(&c.id, field);
    let store = format!("Stored in {}. Ctrl+Shift+U shows or hides the key.", crate::platform::keystore_name());
    let kinds = kinds_for(s, &c.id);
    let mut rows = vec![
        row("section", "", c.label(), "", ""),
        row("text", &key("name"), "Name", "Shown in the list and the assistant’s Service menu.", &c.name),
        choice(&key("type"), "Type", "", &kinds.iter().map(|k| k.label()).collect::<Vec<_>>(), kinds.iter().position(|k| *k == c.kind).unwrap_or(0)),
    ];
    match c.kind {
        Kind::OpenAi | Kind::Anthropic => {
            let reentry = c.key_needs_reentry();
            if c.kind == Kind::OpenAi {
                let presets: Vec<&str> = PRESETS.iter().map(|p| p.label).collect();
                rows.push(choice(&key("preset"), "Preset", "Choose a preset to fill the address. Ollama and LM Studio can run without a key.",
                    &presets, PRESETS.iter().position(|p| p.id == c.preset).unwrap_or(PRESETS.len() - 1)));
            }
            rows.push(row("text", &key("base"), "API address", ADDRESS_HELP, &c.base_url));
            let note = if reentry { KEY_REENTRY.to_owned() } else { store };
            rows.push(row("password", &key("key"), "API key", &note, if reentry { "" } else { &c.key }));
            rows.push(row("text", &key("model"), "Model", "Enter a model name or choose from available models.", &c.model));
        }
        Kind::Claude => {
            let exe = if cfg!(windows) { "Path to claude.exe" } else { "Path to claude" };
            rows.push(toggle(&key("enabled"), "Use Claude on this computer", "Use the locally installed Claude Code app and its login.", c.enabled));
            rows.push(row("text", &key(&CLAUDE_MODEL[1..]), "Model", "Enter a model Claude Code accepts or choose a suggestion.", &c.model));
            rows.push(row("text", &key("path"), exe, "Optional. Leave blank to find Claude Code automatically.", &c.path));
            rows.push(row("button", &format!("ai.test.{}", c.id), "Claude Code connection", "", "Test"));
        }
    }
    rows.push(row("button", &format!("ai.models.{}", c.id), "Available models", &models_note(c), "Get models"));
    rows.push(row("button", &format!("{MAKE_DEFAULT}{}", c.id), "Default connection",
        "Used unless you select another service in the assistant.", if is_default { "Default ★" } else { "Set as default" }));
    if c.kind == Kind::OpenAi {
        let note = "Your default model is always in the menu. Add more models here; untick one to remove it.";
        rows.push(row("section", "", "Models in the panel’s menu", note, ""));
        rows.push(row("text", &key("addModel"), "Add a model to the menu", "Type a model name or choose from available models.", ""));
        let primary = c.model.trim();
        let mut seen = std::collections::HashSet::new();
        for m in &c.menu_models {
            let m = m.trim();
            if m.is_empty() || m == primary || !seen.insert(m.to_string()) { continue; }
            let id = config::hidden_key(&c.id, m);
            let label = c.model_list.iter().find(|info| info.id == m && !info.name.is_empty()).map_or(m, |info| info.name.as_str());
            let code = if label == m { "" } else { m };
            rows.push(SettingRow { on: true, ..row("model", &format!("ai.show-model.{id}"), label, code, "") });
        }
    } else {
        let note = "Use the checkboxes to control which models appear. If none are selected, the default stays available.";
        rows.push(row("section", "", "Models in the panel’s menu", note, ""));
        let chosen = c.chosen_model();
        let mut models = c.known_models();
        if !models.iter().any(|m| m.id == chosen) {
            models.insert(0, crate::assistant::anthropic::ModelInfo { id: chosen.clone(), name: chosen.clone() });
        }
        let mut seen = std::collections::HashSet::new();
        rows.extend(models.into_iter().filter(|m| seen.insert(m.id.clone())).map(|m| {
            let id = config::hidden_key(&c.id, &m.id);
            let label = if m.name.is_empty() { &m.id } else { &m.name };
            let code = if *label == m.id { "" } else { m.id.as_str() };
            SettingRow { on: !s.hidden_models.contains(&id), ..row("model", &format!("ai.show-model.{id}"), label, code, "") }
        }));
    }
    rows.push(row("button", &format!("ai.remove.{}", c.id), "Remove connection", "Its key is deleted from this computer when you save.", "Remove"));
    rows
}

fn models_note(c: &Connection) -> String {
    if !c.model_list.is_empty() {
        let n = c.model_list.len();
        return if n == 1 { "1 model known.".into() } else { format!("{n} models known.") };
    }
    let known = c.known_models().len();
    if known == 0 { "No models known yet.".into() } else { format!("{known} built-in models.") }
}

fn assistant_rows(s: &Settings) -> Vec<SettingRow> {
    let lines = |key, label, desc, value| row("textarea", key, label, desc, value);
    vec![
        row("section", "", "Assistant", "", ""),
        lines("ai.instructions", "Instructions for the assistant", "Add your tone, sign-off, language and other guidance to every request.", &s.instructions),
        choice("ai.effort", "Thinking effort", "Choose how long supported Claude models can think before answering.", &["Model default", "Low", "Medium", "High", "Max"], EFFORT.iter().position(|e| *e == s.effort).unwrap_or(0)),
        row("text", "ai.translateTo", "Translate to", "The default language for translation.", &s.translate_to),
        toggle("ai.lookups", "Let the assistant look things up", "Includes mail, calendar and contacts.", s.lookups),
        choice(ACTION_MODE, "Actions", "Sending and deleting always ask for approval.", &["Off", "Ask first", "Automatic"], ACTIONS.iter().position(|a| *a == s.actions).unwrap_or(1)),
        lines("ai.prompts", "Saved prompts", "Enter one per line as Name: what to ask. Prompts appear in the assistant’s Actions menu.", &s.prompts),
        toggle("ai.visible", "Show the AI assistant", "Open it from the message menu or with Ctrl+Shift+Y.", !s.hidden),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::config::Slots;
    use crate::assistant::fake::{FakeServer, Reply};

    #[test]
    fn settings_explain_that_an_originless_key_needs_reentry() {
        let settings = Settings::load_from(&serde_json::json!({"assistant": {"openaiBaseUrl": "https://example.test/v1"}}),
            &|name| (name == "ai-openai-key").then(|| "synthetic-old-key".into()));
        let row = rows(&settings, &View::default()).into_iter().find(|row| row.key == "ai.c.openai.key").unwrap();
        assert!(row.desc.contains("Re-enter") && row.desc.contains("no verified address"));
        assert!(row.text.is_empty());
    }

    #[test]
    fn fixloop_set06_memory_identifies_the_sync_scope_and_links_the_control() {
        let shown = rows(&Settings::default(), &View { tab: Tab::Memory, ..Default::default() });
        assert!(shown.iter().any(|r| r.key == "ai.memory.sync"));
    }

    #[test]
    fn tabs_show_their_rows_and_a_search_shows_every_connection() {
        let mut s = Settings::default();
        s.add_named("openai", Kind::OpenAi, "openrouter");
        let second = s.add_named("c2", Kind::OpenAi, "ollama").unwrap();
        s.add_named("claude", Kind::Claude, "");
        let keys = |view: &View| rows(&s, view).into_iter().filter(|r| r.kind != "section").map(|r| r.key).filter(|k| !k.is_empty()).collect::<Vec<_>>();
        let connections = keys(&View::default());
        assert_eq!(connections[..5], [TAB, "ai.select.openai", "ai.select.c2", "ai.select.claude", ADD].map(String::from));
        assert!(connections.contains(&"ai.c.openai.base".into()), "the default connection is open");
        assert!(!connections.contains(&"ai.c.c2.base".into()) && !connections.contains(&"ai.instructions".into()));
        let open = keys(&View { selected: Some(second.clone()), ..View::default() });
        assert!(open.contains(&"ai.c.c2.preset".into()) && !open.contains(&"ai.c.openai.base".into()));
        let assistant = keys(&View { tab: Tab::Assistant, ..View::default() });
        assert!(assistant.contains(&"ai.instructions".into()) && !assistant.iter().any(|k| k.starts_with("ai.c.")));
        let all = keys(&View { all: true, ..View::default() });
        for k in ["ai.c.openai.base", "ai.c.c2.base", "ai.c.claude.claudeModel", "ai.instructions", "ai.show-model.claude:default"] {
            assert!(all.contains(&k.into()), "{k}");
        }
        assert!(!all.contains(&TAB.into()));
        // the star and the list's summary
        let list = rows(&s, &View::default());
        let by = |key: &str| list.iter().find(|r| r.key == key).unwrap();
        assert_eq!(by("ai.select.openai").label, "OpenRouter ★");
        assert_eq!(by("ai.select.c2").desc, "OpenAI-compatible · localhost:11434/v1");
        // Claude on this computer is offered as a type only while there is none
        let types = |id: &str| rows(&s, &View { selected: Some(id.into()), ..View::default() }).into_iter().find(|r| r.key == conn_key(id, "type")).unwrap().options;
        assert_eq!(types("c2").len(), 2);
        assert_eq!(types("claude").len(), 3);
    }

    #[test]
    fn buttons_add_select_star_and_remove() {
        let mut s = Settings::default();
        let Some(Some(first)) = button(&mut s, ADD) else { panic!() };
        let Some(Some(added)) = button(&mut s, ADD) else { panic!() };
        assert!(first != added && config::valid_id(&added) && added.len() == 9, "{added}");
        s.conn_mut(&first).unwrap().id = "openai".into();
        s.default_connection = "openai".into();
        s.conn_mut(&added).unwrap().id = "c2".into();
        assert!(edit(&mut s, "ai.c.c2.preset", Value::Choice(2)));
        assert_eq!(s.conn("c2").unwrap().base_url, "http://localhost:11434/v1");
        assert!(edit(&mut s, "ai.c.c2.type", Value::Choice(1)));
        assert_eq!(s.conn("c2").unwrap().kind, Kind::Anthropic);
        assert_eq!(button(&mut s, "ai.default.c2"), Some(Some("c2".into())));
        assert_eq!(s.default_connection, "c2");
        assert_eq!(button(&mut s, "ai.remove.c2"), Some(Some("openai".into())));
        assert_eq!(s.default_connection, "openai");
        assert_eq!(button(&mut s, "ai.save"), None);
        assert!(!edit(&mut s, "ai.c.gone.name", Value::Text("x".into())));
    }

    #[test]
    fn settings_test_button_checks_unsaved_values_and_times_out() {
        let server = FakeServer::start(vec![
            Reply::stream(200, vec![b"data: {\"choices\":[{\"delta\":{\"content\":\"OK\"}}]}\n\ndata: [DONE]\n\n".to_vec()]),
            Reply::json(401, r#"{"error":{"message":"bad key"}}"#),
            Reply::json(200, "{}").after(500),
        ]);
        let mut form = Settings::from(Slots { openai_base_url: server.base.clone(), openai_model: "unsaved".into(), ..Slots::default() });
        let button = Check::Connection("openai".into());
        assert_eq!(button.run(&mut form, &Cancel::new(), &mut |_| {}, None), ("Works (unsaved said: OK).".into(), true));
        assert_eq!(button.run(&mut form, &Cancel::new(), &mut |_| {}, None), ("401: bad key".into(), false));
        let cancel = Cancel::new().with_timeout(Duration::from_millis(250));
        assert!(button.run(&mut form, &cancel, &mut |_| {}, None).0.contains("timed out"));
        assert_eq!(server.requests().len(), 3);
        form.conn_mut("openai").unwrap().base_url = "https://provider.invalid/v1".into();
        assert_eq!(button.run(&mut form, &Cancel::new(), &mut |_| {}, None).0, "Provider tests require a loopback address.");
    }

    #[test]
    fn settings_validate_and_persist_with_only_keystore_keys() {
        let _guard = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let path = crate::config_dir().join("settings.json");
        let _ = std::fs::remove_file(&path);
        let mut s = Settings::default();
        s.add_named("openai", Kind::OpenAi, config::CUSTOM);
        for url in ["file:///test", "http://127.0.0.1/v1?secret=x", "https://user:pass@127.0.0.1/v1"] {
            edit(&mut s, "ai.c.openai.base", Value::Text(url.into()));
            assert!(validate(&s).is_err());
        }
        s.add_named("claude", Kind::Claude, "");
        for (key, val) in [
            ("ai.c.openai.base", Value::Text(" http://127.0.0.1:9999/v1/// ".into())),
            ("ai.c.openai.key", Value::Text("  test-key ".into())),
            ("ai.c.claude.claudeModel", Value::Text("other-claude".into())),
            ("ai.c.claude.path", Value::Text("C:/test/bin/claude.exe".into())),
            ("ai.instructions", Value::Text("Use a brief sign-off.".into())),
            ("ai.actions", Value::Choice(0)),
            ("ai.show-model.claude:default", Value::Bool(false)),
        ] { assert!(edit(&mut s, key, val), "{key}"); }
        button(&mut s, "ai.default.claude");
        validate(&s).unwrap();
        s.save().unwrap();
        assert_eq!(s, Settings::load());
        assert!(s.conn("openai").unwrap().base_url.ends_with("/v1"));
        assert!(!config::read_file().unwrap().to_string().contains("test-key"));
        let server = FakeServer::start(vec![Reply::json(200, r#"{"data":[{"id":"claude-preview","display_name":"Preview"},{"id":"other","display_name":"Other"}],"has_more":false}"#)]);
        let id = s.add_named("anthropic", Kind::Anthropic, "").unwrap();
        s.set_base_url(&id, &format!("{}/v1", server.base));
        s.save().unwrap();
        s.set_key(&id, "temporary-model-list-key");
        s.instructions = "This edit has not been saved.".into();
        assert_eq!(Check::Models(id.clone()).run(&mut s, &Cancel::new(), &mut |_| {}, None), ("1 models.".into(), true));
        s.save_model_menu().unwrap();
        let saved = Settings::load();
        assert_eq!(saved.conn(&id).unwrap().model_list[0].id, "claude-preview");
        assert_eq!(saved.instructions, "Use a brief sign-off.");
        assert!(saved.conn(&id).unwrap().key.is_empty());
        assert_eq!(server.requests()[0].path, "/v1/models?limit=100");
        std::fs::remove_file(path).unwrap();
        crate::secrets::delete(config::OPENAI_SECRET);
    }

    #[test]
    fn all_kinds_have_available_models_row_and_openai_menu_add_and_untick() {
        let mut s = Settings::default();
        s.add_named("openai", Kind::OpenAi, "openrouter");
        s.add_named("anthropic", Kind::Anthropic, "");
        s.add_named("claude", Kind::Claude, "");
        s.conn_mut("openai").unwrap().model = "openai/gpt-4o-mini".into();
        for (id, note) in [("openai", "No models known yet."), ("anthropic", "4 built-in models."), ("claude", "6 built-in models.")] {
            let list = rows(&s, &View { selected: Some(id.into()), ..View::default() });
            let avail = list.iter().find(|r| r.key == format!("ai.models.{id}")).unwrap_or_else(|| panic!("no Available models for {id}"));
            assert_eq!((avail.label.as_str(), avail.text.as_str(), avail.desc.as_str()), ("Available models", "Get models", note));
            assert_eq!(Check::Models(id.into()).starting(&s), "Getting models…");
        }
        // Typing a key or address does not fetch anything by itself
        assert!(edit(&mut s, "ai.c.openai.base", Value::Text("https://api.openai.com/v1".into())));
        assert!(edit(&mut s, "ai.c.openai.key", Value::Text("sk-typed".into())));
        assert!(s.conn("openai").unwrap().model_list.is_empty());
        // After models are loaded, the note reflects the count and Claude/Anthropic checkboxes use the fetched list
        s.conn_mut("openai").unwrap().model_list = vec![
            crate::assistant::anthropic::ModelInfo { id: "gpt-4o".into(), name: "GPT-4o".into() },
            crate::assistant::anthropic::ModelInfo { id: "o3-mini".into(), name: String::new() },
        ];
        s.conn_mut("claude").unwrap().model_list = vec![
            crate::assistant::anthropic::ModelInfo { id: "claude-fable-5-2".into(), name: "Fable 5.2".into() },
            crate::assistant::anthropic::ModelInfo { id: "default".into(), name: "Claude Code default".into() },
        ];
        let o_rows = rows(&s, &View { selected: Some("openai".into()), ..View::default() });
        assert_eq!(o_rows.iter().find(|r| r.key == "ai.models.openai").unwrap().desc, "2 models known.");
        assert!(o_rows.iter().any(|r| r.key == "ai.c.openai.addModel" && r.label == "Add a model to the menu"));
        assert!(!o_rows.iter().any(|r| r.kind == "model"), "only the default model is in the menu at first");
        // Adding models via addModel creates checked rows; unticking removes them
        assert!(edit(&mut s, "ai.c.openai.addModel", Value::Text("gpt-4o".into())));
        assert!(edit(&mut s, "ai.c.openai.addModel", Value::Text("o3-mini".into())));
        assert!(edit(&mut s, "ai.c.openai.addModel", Value::Text("gpt-4o".into()))); // duplicate ignored
        assert!(edit(&mut s, "ai.c.openai.addModel", Value::Text("openai/gpt-4o-mini".into()))); // primary ignored
        assert_eq!(s.conn("openai").unwrap().menu_models, ["gpt-4o", "o3-mini"]);
        let o_rows = rows(&s, &View { selected: Some("openai".into()), ..View::default() });
        let checked: Vec<(&str, &str, bool)> = o_rows.iter().filter(|r| r.kind == "model")
            .map(|r| (r.key.as_str(), r.label.as_str(), r.on)).collect();
        assert_eq!(checked, [("ai.show-model.openai:gpt-4o", "GPT-4o", true), ("ai.show-model.openai:o3-mini", "o3-mini", true)]);
        assert!(edit(&mut s, "ai.show-model.openai:gpt-4o", Value::Bool(false)));
        assert_eq!(s.conn("openai").unwrap().menu_models, ["o3-mini"]);
        // Claude uses its fetched list for checkboxes
        let c_rows = rows(&s, &View { selected: Some("claude".into()), ..View::default() });
        assert_eq!(c_rows.iter().find(|r| r.key == "ai.models.claude").unwrap().desc, "2 models known.");
        assert!(c_rows.iter().any(|r| r.key == "ai.show-model.claude:claude-fable-5-2" && r.label == "Fable 5.2"));
    }
}
