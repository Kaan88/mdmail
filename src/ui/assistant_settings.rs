//! The AI settings page's rows: three tabs (Connections, Assistant, Memory & history). The
//! Connections tab lists every connection (the starred one is the default) and shows the
//! selected connection's details: type, preset, address, key, model, Test, Make default, its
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
            Self::Models(_) => "Asking Anthropic…",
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
            Self::Models(id) => config::refresh_models(form, id, cancel),
            Self::Connection(id) if claude => config::test_connection_progress(form, id, cancel, progress, approval),
            Self::Connection(id) => config::test_connection(form, id, cancel),
        };
        let message = if !ok && cancel.timed_out() { "The test timed out. Check the service and try again." } else { &message };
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
        Kind::Claude => format!("Uses Claude Code’s login · {}", config::claude_model_name(&model)),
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
        rows.push(row("section", LIST_HEADING, "Connections", "Services the assistant can use. The starred one is the default.", ""));
        let selected = view.selected(s).map(|c| c.id.clone());
        let default = s.default_conn().map(|c| c.id.clone());
        for c in &s.connections {
            let star = if default.as_deref() == Some(c.id.as_str()) { " ★" } else { "" };
            let open = !view.all && selected.as_deref() == Some(c.id.as_str());
            rows.push(row("button", &format!("{SELECT}{}", c.id), &format!("{}{star}", c.label()), &summary(c, true), if open { "Editing" } else { "Edit" }));
        }
        rows.push(row("button", ADD, "Add connection", "An OpenAI-compatible service from a preset or your own address; change its type for Anthropic or Claude on this computer.", "Add"));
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
            "Notes the assistant keeps from your chats, for each account separately.", s.memory));
        rows.push(row("button", MEMORY_SYNC, "Notes are stored on this device for the active account.",
            "", "Device sync"));
    }
    rows
}

fn connection_rows(s: &Settings, c: &Connection, is_default: bool) -> Vec<SettingRow> {
    let key = |field: &str| conn_key(&c.id, field);
    let store = format!("Stored in {}. Ctrl+Shift+U shows or hides the key.", crate::platform::keystore_name());
    let kinds = kinds_for(s, &c.id);
    let mut rows = vec![
        row("section", "", c.label(), if is_default { "The default connection." } else { "" }, ""),
        row("text", &key("name"), "Name", "Shown in the list and the assistant’s Service menu.", &c.name),
        choice(&key("type"), "Type", "", &kinds.iter().map(|k| k.label()).collect::<Vec<_>>(), kinds.iter().position(|k| *k == c.kind).unwrap_or(0)),
    ];
    match c.kind {
        Kind::OpenAi | Kind::Anthropic => {
            let reentry = c.key_needs_reentry();
            if c.kind == Kind::OpenAi {
                let presets: Vec<&str> = PRESETS.iter().map(|p| p.label).collect();
                rows.push(choice(&key("preset"), "Preset", "Choosing one fills the API address. Custom is any Chat Completions address.",
                    &presets, PRESETS.iter().position(|p| p.id == c.preset).unwrap_or(PRESETS.len() - 1)));
            }
            let address = if c.kind == Kind::OpenAi { "Include /v1. Leave blank to switch this connection off." } else { "The Messages API or a compatible gateway." };
            rows.push(row("text", &key("base"), "API address", address, &c.base_url));
            let note = if reentry { KEY_REENTRY.to_owned() } else if c.kind == Kind::OpenAi { format!("{store} Ollama and LM Studio need no key.") } else { store };
            rows.push(row("password", &key("key"), "API key", &note, if reentry { "" } else { &c.key }));
            let hint = if c.kind == Kind::OpenAi { format!("For example, {}.", config::preset(&c.preset).model) } else { "For example, claude-haiku-5-5 or claude-sonnet-5-5.".into() };
            rows.push(row("text", &key("model"), "Model", &hint, &c.model));
        }
        Kind::Claude => {
            let exe = if cfg!(windows) { "Path to claude.exe" } else { "Path to claude" };
            rows.push(toggle(&key("enabled"), "Use Claude on this computer", "Uses the installed Claude Code app and its login. No API key is needed.", c.enabled));
            rows.push(row("text", &key(&CLAUDE_MODEL[1..]), "Model", "Any model Claude Code accepts. Down shows suggestions.", &c.model));
            rows.push(row("text", &key("path"), exe, "Optional. Leave blank to find Claude Code automatically.", &c.path));
            rows.push(row("button", &format!("ai.test.{}", c.id), "Claude Code connection", "", "Test"));
        }
    }
    rows.push(row("button", &format!("{MAKE_DEFAULT}{}", c.id), "Default connection",
        if is_default { "The assistant uses this one unless you pick another in its Service menu." } else { "" },
        if is_default { "Default ★" } else { "Make default" }));
    if c.kind != Kind::OpenAi {
        let note = "Uncheck models to hide them. If every model is unchecked, the default is offered.";
        rows.push(row("section", "", &format!("{} models in the panel’s menu", c.label()), note, ""));
        if c.kind == Kind::Anthropic {
            rows.push(row("button", &format!("ai.models.{}", c.id), "Anthropic model list", "", "Get the list from Anthropic"));
        }
        let chosen = c.chosen_model();
        let mut models = c.known_models();
        if !models.iter().any(|m| m.id == chosen) {
            models.insert(0, crate::assistant::anthropic::ModelInfo { id: chosen.clone(), name: chosen.clone() });
        }
        let mut seen = std::collections::HashSet::new();
        rows.extend(models.into_iter().filter(|m| seen.insert(m.id.clone())).map(|m| {
            let id = config::hidden_key(&c.id, &m.id);
            let label = if m.name.is_empty() { &m.id } else { &m.name };
            SettingRow { on: !s.hidden_models.contains(&id), ..row("model", &format!("ai.show-model.{id}"), label, &m.id, "") }
        }));
    }
    rows.push(row("button", &format!("ai.remove.{}", c.id), &format!("Remove {}", c.label()), "Its key is deleted from this computer when you save.", "Remove"));
    rows
}

fn assistant_rows(s: &Settings) -> Vec<SettingRow> {
    let lines = |key, label, desc, value| row("textarea", key, label, desc, value);
    vec![
        row("section", "", "Assistant", "", ""),
        lines("ai.instructions", "Instructions for the assistant", "Added to every request. Include your tone, sign-off, language and anything the assistant should know.", &s.instructions),
        choice("ai.effort", "Thinking effort", "How long supported Claude models may think before answering.", &["Model default", "Low", "Medium", "High", "Max"], EFFORT.iter().position(|e| *e == s.effort).unwrap_or(0)),
        row("text", "ai.translateTo", "Translate to", "Default language for translation.", &s.translate_to),
        toggle("ai.lookups", "Let the assistant look things up", "Includes mail, calendar and contacts.", s.lookups),
        choice(ACTION_MODE, "Actions", "Sending and deleting always ask for approval.", &["Off", "Ask first", "Automatic"], ACTIONS.iter().position(|a| *a == s.actions).unwrap_or(1)),
        lines("ai.prompts", "Saved prompts", "One per line, as Name: what to ask. They appear in the assistant’s Actions menu.", &s.prompts),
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
        s.save().unwrap();
        s.set_base_url(&id, &format!("{}/v1", server.base));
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
}
