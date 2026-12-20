//! The assistant's settings (spec 4): a list of connections (OpenAI-compatible services, each
//! started from a preset or a custom address; Anthropic; Claude on this computer, at most one),
//! one of them the default; the provider list and the pick the panel's menu uses (4.3, 4.5); the
//! connection test and the Anthropic model list (4.4); the migrations from mdmail's earlier
//! assistant settings (the single-slot object of version 2 and the top-level entries before it).
//!
//! Where things live:
//! * The object is the `"assistant"` entry of `settings.json` (the desktop and assistant settings
//!   file next to `prefs.json`, which settings export, import and reset already cover). It holds
//!   no key. Entries of the file and of the object that this build does not know are kept.
//! * Each connection's key is in the OS keystore (`crate::secrets`), as `{"key", "origin"}` under
//!   `ai-<id>-key` ([`secret_name`]). The two connections migrated from version 2 keep its entries
//!   ([`OPENAI_SECRET`], [`ANTHROPIC_SECRET`]) because their ids are `openai` and `anthropic`.
//!   Removing a connection deletes its entry at the next save. Claude on this computer has no key.
//! * The settings page's rows use `ai.` keys, which settings sync refuses (`settings_sync::denied`:
//!   any dotted key). The addresses, the actions and the lookups switch decide where mail goes
//!   and what the assistant may do; the instructions and prompts steer it.
//!
//! * Each key is bound to the origin of the address it was saved with. A request goes out with a
//!   stored key only to that origin, so a settings file imported with another address cannot
//!   send a stored key there ([`key_check`]).
use super::anthropic::{self, ModelInfo};
use super::error::ProviderError;
use super::history::{ChatOutcome, Entry, ToolDef};
use super::openai::{trim_url, OpenAi};
use super::sse::Cancel;
use serde_json::{json, Map, Value};

/// `DEFAULT_ANTHROPIC_URL`, `DEFAULT_ANTHROPIC_MODEL`, `DEFAULT_CLAUDE_MODEL`.
pub const DEFAULT_ANTHROPIC_URL: &str = anthropic::DEFAULT_BASE_URL;
pub const DEFAULT_ANTHROPIC_MODEL: &str = anthropic::DEFAULT_MODEL;
pub const DEFAULT_CLAUDE_MODEL: &str = "claude-sonnet-5-5";

/// The keystore entries of the two connections migrated from version 2 (`ai-openai-key` and
/// `ai-anthropic-key` are [`secret_name`] of their ids).
pub const OPENAI_SECRET: &str = "ai-openai-key";
pub const ANTHROPIC_SECRET: &str = "ai-anthropic-key";
/// The single key of the earlier settings (read by the migration; `ai.rs` still uses it).
pub const OLD_SECRET: &str = "ai-api-key";

/// `CLAUDE_MODELS`: what Claude on this computer offers (`default` is Claude Code's own pick).
pub const CLAUDE_MODELS: [(&str, &str); 6] = [
    ("claude-fable-5-2", "Fable 5.2"),
    ("claude-fable-5-1", "Fable 5.1"),
    ("claude-opus-5-5", "Opus 5.5"),
    ("claude-sonnet-5-5", "Sonnet 5.5"),
    ("claude-haiku-5-5", "Haiku 5.5"),
    ("default", "Claude Code default"),
];

/// `claudeModelName(id)`
pub fn claude_model_name(id: &str) -> String {
    CLAUDE_MODELS.iter().find(|(i, _)| *i == id).map(|(_, n)| n.to_string()).unwrap_or_else(|| id.to_string())
}

/// Display name for a Claude Code model, preferring the connection's fetched list.
pub fn claude_model_name_in(id: &str, known: &[ModelInfo]) -> String {
    if let Some(m) = known.iter().find(|m| m.id == id && !m.name.is_empty()) {
        return m.name.clone();
    }
    claude_model_name(id)
}

/// A provider kind, and the id the settings use for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    OpenAi,
    Anthropic,
    Claude,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::OpenAi, Kind::Anthropic, Kind::Claude];

    pub fn id(self) -> &'static str {
        match self {
            Kind::OpenAi => "openai",
            Kind::Anthropic => "anthropic",
            Kind::Claude => "claude",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "openai" => Some(Kind::OpenAi),
            "anthropic" => Some(Kind::Anthropic),
            "claude" => Some(Kind::Claude),
            _ => None,
        }
    }

    /// The label in the panel and on the settings page.
    pub fn label(self) -> &'static str {
        match self {
            Kind::OpenAi => "OpenAI-compatible",
            Kind::Anthropic => "Anthropic",
            Kind::Claude => "Claude on this computer",
        }
    }
}

/// An OpenAI-compatible service's preset: choosing it fills the address (each is the service's
/// documented OpenAI-compatible base URL, up to and including the version).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub base_url: &'static str,
    /// A model to suggest in the empty model field.
    pub model: &'static str,
}

pub const PRESETS: [Preset; 7] = [
    Preset { id: "openai", label: "OpenAI", base_url: "https://api.openai.com/v1", model: "gpt-4o-mini" },
    Preset { id: "openrouter", label: "OpenRouter", base_url: "https://openrouter.ai/api/v1", model: "openai/gpt-4o-mini" },
    Preset { id: "ollama", label: "Ollama", base_url: "http://localhost:11434/v1", model: "qwen2.5:7b" },
    Preset { id: "lmstudio", label: "LM Studio", base_url: "http://localhost:1234/v1", model: "the model loaded in LM Studio" },
    Preset { id: "groq", label: "Groq", base_url: "https://api.groq.com/openai/v1", model: "llama-3.3-70b-versatile" },
    Preset { id: "mistral", label: "Mistral", base_url: "https://api.mistral.ai/v1", model: "mistral-small-latest" },
    Preset { id: CUSTOM, label: "Custom", base_url: "", model: "gpt-4o-mini" },
];
pub const CUSTOM: &str = "custom";

/// The preset by id; Custom for an unknown one.
pub fn preset(id: &str) -> &'static Preset {
    PRESETS.iter().find(|p| p.id == id).unwrap_or(&PRESETS[PRESETS.len() - 1])
}

/// The preset whose address this is, else Custom.
pub fn preset_for_url(url: &str) -> &'static Preset {
    let url = trim_url(url);
    PRESETS.iter().find(|p| !p.base_url.is_empty() && p.base_url == url).unwrap_or(preset(CUSTOM))
}

/// The keystore entry of connection `id`'s key.
pub fn secret_name(id: &str) -> String {
    format!("ai-{id}-key")
}

/// A connection id: 1 to 24 lower-case letters and digits, and never `api` (whose entry name is
/// the earlier settings' [`OLD_SECRET`]).
pub fn valid_id(id: &str) -> bool {
    (1..=24).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) && id != "api"
}

/// Whether a keystore entry name is a connection's key entry.
pub(crate) fn is_key_slot(name: &str) -> bool {
    name.strip_prefix("ai-").and_then(|r| r.strip_suffix("-key")).is_some_and(valid_id)
}

/// `actions`: what the assistant may do on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Actions {
    /// the assistant only answers
    Off,
    /// each action waits for the user's OK
    Ask,
    /// actions run without asking (sending and deleting still ask)
    Auto,
}

impl Actions {
    pub fn id(self) -> &'static str {
        match self {
            Actions::Off => "off",
            Actions::Ask => "ask",
            Actions::Auto => "auto",
        }
    }

    /// An unknown value counts as the default, Ask first.
    pub fn parse(s: &str) -> Actions {
        match s {
            "off" => Actions::Off,
            "auto" => Actions::Auto,
            _ => Actions::Ask,
        }
    }
}

/// One service the assistant can use.
#[derive(Clone, PartialEq)]
pub struct Connection {
    /// Its id ([`valid_id`]): the keystore entry's name and the panel's menu ids start with it.
    pub id: String,
    pub kind: Kind,
    /// The name in the list and the panel's menu; empty means the kind's label.
    pub name: String,
    /// OpenAI-compatible: the preset it was started from ([`PRESETS`]); empty for the others.
    pub preset: String,
    /// The API address, up to and including `/v1`; empty for Claude on this computer.
    pub base_url: String,
    /// In the keystore, never in the file; optional for OpenAI-compatible (Ollama needs none).
    pub key: String,
    /// The model; for Anthropic and Claude, the default one of its menu entries.
    pub model: String,
    /// The list fetched from the service or CLI (Anthropic keeps only `claude-` ids).
    pub model_list: Vec<ModelInfo>,
    /// OpenAI-compatible: extra models added to the panel's menu besides `model`.
    pub menu_models: Vec<String>,
    /// Claude on this computer: the CLI's path; empty means found automatically.
    pub path: String,
    /// Off leaves it set up but out of the panel's menu (Claude on this computer's switch).
    pub enabled: bool,
    /// Session-only provenance for the key, kept with the value across clones.
    pub(crate) binding: Option<KeyBinding>,
}

impl Connection {
    /// A new connection of `kind` with its defaults.
    pub fn new(id: &str, kind: Kind) -> Connection {
        let (base_url, model) = match kind {
            Kind::OpenAi => ("", ""),
            Kind::Anthropic => (DEFAULT_ANTHROPIC_URL, DEFAULT_ANTHROPIC_MODEL),
            Kind::Claude => ("", DEFAULT_CLAUDE_MODEL),
        };
        Connection {
            id: id.into(), kind, name: kind.label().into(),
            preset: if kind == Kind::OpenAi { CUSTOM.into() } else { String::new() },
            base_url: base_url.into(), key: String::new(), model: model.into(), model_list: Vec::new(),
            menu_models: Vec::new(), path: String::new(), enabled: true, binding: None,
        }
    }

    /// The keystore entry of its key; none for Claude on this computer.
    pub fn slot(&self) -> Option<String> {
        (self.kind != Kind::Claude).then(|| secret_name(&self.id))
    }

    /// Its name, or its kind's label when it has none.
    pub fn label(&self) -> &str {
        if self.name.trim().is_empty() { self.kind.label() } else { self.name.trim() }
    }

    /// The model its menu entry or default entry uses (the kind's default when blank).
    pub fn chosen_model(&self) -> String {
        let fallback = match self.kind {
            Kind::OpenAi => "",
            Kind::Anthropic => DEFAULT_ANTHROPIC_MODEL,
            Kind::Claude => DEFAULT_CLAUDE_MODEL,
        };
        Some(self.model.trim()).filter(|m| !m.is_empty()).unwrap_or(fallback).to_string()
    }

    /// The models it offers: the fetched list when present, else the built-in list.
    pub fn known_models(&self) -> Vec<ModelInfo> {
        let info = |(id, name): &(&str, &str)| ModelInfo { id: id.to_string(), name: name.to_string() };
        if !self.model_list.is_empty() { return self.model_list.clone(); }
        match self.kind {
            Kind::Anthropic => anthropic::CLAUDE_API_MODELS.iter().map(info).collect(),
            Kind::Claude => CLAUDE_MODELS.iter().map(info).collect(),
            Kind::OpenAi => Vec::new(),
        }
    }

    /// Whether it is filled in enough to use (`hasKey` is asked only for Anthropic).
    fn usable(&self, has_key: impl FnOnce() -> bool) -> bool {
        self.enabled && match self.kind {
            Kind::OpenAi => !trim_url(&self.base_url).is_empty() && !self.model.trim().is_empty(),
            Kind::Anthropic => !trim_url(&self.base_url).is_empty() && has_key(),
            Kind::Claude => true,
        }
    }

    pub(crate) fn key_needs_reentry(&self) -> bool {
        matches!(&self.binding, Some(KeyBinding::Saved { origin, .. }) if origin.is_empty())
    }

    /// The origin the key may go to: the one it was typed for, or the one its keystore entry is
    /// bound to; empty with no key.
    fn bound_origin(&self, base: &str) -> Result<String, String> {
        let Some(slot) = self.slot() else { return Ok(String::new()) };
        let key = self.key.trim();
        if key.is_empty() { return Ok(String::new()); }
        let label = self.label();
        match &self.binding {
            Some(KeyBinding::Entered(origin)) if !origin.is_empty() && *origin == origin_of(base) => Ok(origin.clone()),
            Some(KeyBinding::Entered(_)) => Err(format!("Enter the {label} API key for this address.")),
            Some(KeyBinding::Saved { slot, origin }) => {
                if read_entry(slot).is_some_and(|(raw, saved)| raw == key && saved.unwrap_or_default() == *origin) {
                    Ok(origin.clone())
                } else {
                    Err(format!("The {label} API key changed in the keystore. Open Settings again or re-enter it."))
                }
            }
            None => match stored_origin(&slot, key) {
                Some(origin) => Ok(origin.unwrap_or_default()),
                #[cfg(test)]
                // Provider fixtures can construct a form without going through its key field.
                None => Ok(origin_of(base)),
                #[cfg(not(test))]
                None => Err(format!("Enter the {label} API key for this address.")),
            },
        }
    }

    fn to_value(&self) -> Value {
        let mut v = json!({"id": self.id, "type": self.kind.id(), "name": self.name, "model": self.model, "enabled": self.enabled});
        let models = || json!(self.model_list.iter().map(|m| json!({"id": m.id, "name": m.name})).collect::<Vec<_>>());
        match self.kind {
            Kind::OpenAi => {
                v["preset"] = json!(self.preset);
                v["baseUrl"] = json!(self.base_url);
                if !self.model_list.is_empty() { v["modelList"] = models(); }
                if !self.menu_models.is_empty() { v["menuModels"] = json!(self.menu_models); }
            }
            Kind::Anthropic => {
                v["baseUrl"] = json!(self.base_url);
                v["modelList"] = models();
            }
            Kind::Claude => {
                v["path"] = json!(self.path);
                if !self.model_list.is_empty() { v["modelList"] = models(); }
            }
        }
        v
    }

    /// A stored connection; none without a valid id and type.
    fn from_value(v: &Value) -> Option<Connection> {
        let o = v.as_object()?;
        let id = o.get("id")?.as_str().filter(|id| valid_id(id))?;
        let kind = Kind::parse(o.get("type")?.as_str()?)?;
        let mut c = Connection::new(id, kind);
        c.name = text(o, "name", &c.name);
        c.base_url = text(o, "baseUrl", &c.base_url);
        c.model = text(o, "model", &c.model);
        c.path = text(o, "path", "");
        c.enabled = flag(o, "enabled", true);
        c.model_list = read_models(o.get("modelList").and_then(Value::as_array).map_or(&[][..], Vec::as_slice));
        if kind == Kind::OpenAi {
            c.preset = preset(&text(o, "preset", CUSTOM)).id.into();
            let mut seen = std::collections::HashSet::new();
            c.menu_models = o.get("menuModels").and_then(Value::as_array).into_iter().flatten()
                .filter_map(Value::as_str).map(str::trim).filter(|m| !m.is_empty())
                .filter(|m| seen.insert((*m).to_string())).map(String::from).collect();
        }
        if kind != Kind::Claude { c.path.clear(); }
        Some(c)
    }
}

/// The settings object.
#[derive(Clone, PartialEq)]
pub struct Settings {
    /// `connections`, in the list's (and the panel menu's) order
    pub connections: Vec<Connection>,
    /// `defaultConnection`: the starred connection's id (an unknown one means the first)
    pub default_connection: String,
    /// `hiddenModels`: `<connection id>:<model>` left out of the panel's menu
    pub hidden_models: Vec<String>,
    /// `effort`: `""` (model default), `low`, `medium`, `high` or `max`
    pub effort: String,
    pub instructions: String,
    pub actions: Actions,
    /// `lookups`: let the assistant look things up in mail, calendar and contacts
    pub lookups: bool,
    /// `prompts`: saved prompts, one per line, `Name: what to ask`
    pub prompts: String,
    /// `translateTo`
    pub translate_to: String,
    /// mdmail: keep remembered notes (`memory.txt`), as the earlier settings had
    pub memory: bool,
    /// mdmail: the assistant panel and quick actions are hidden (`ai.visible` off)
    pub hidden: bool,
}

#[derive(Clone, PartialEq)]
pub(crate) enum KeyBinding {
    Entered(String),
    Saved { slot: String, origin: String },
}

/// The origin of an address (`scheme://host[:port]`), empty when it does not parse.
pub fn origin_of(base_url: &str) -> String {
    reqwest::Url::parse(&trim_url(base_url)).ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
        .map(|u| u.origin().ascii_serialization()).unwrap_or_default()
}

// ---------------------------------------------------------------- keys bound to their origin
//
// Every key entry is `{"key", "origin"}`: the key and the origin (`scheme://host[:port]`) of the
// address it was saved with. The keystore entry is the only record of that binding: a settings
// file (imported, edited, or migrated from) can change an address but never the origin a key is
// bound to, so it can never send a stored key somewhere else.

/// A keystore entry by name: the key (trimmed, never empty) and its origin, none for an entry an
/// earlier build wrote.
fn read_entry(name: &str) -> Option<(String, Option<String>)> {
    let (key, origin) = entry_of(&crate::secrets::get(name)?);
    let key = key.trim().to_string();
    (!key.is_empty()).then_some((key, origin))
}

fn write_entry(name: &str, key: &str, origin: &str) -> bool {
    crate::secrets::set(name, &json!({"key": key, "origin": origin}).to_string())
}

/// The origin `key` is stored with, when it is the key of the slot's entry or of the earlier
/// entry (a migrated key): `Some(None)` for a stored key without one; none for a key not stored
/// (typed since).
fn stored_origin(slot: &str, key: &str) -> Option<Option<String>> {
    [slot, OLD_SECRET].into_iter().filter_map(read_entry).find(|(k, _)| k == key).map(|(_, o)| o)
}

/// Whether `key` may go to `base_url`: refused when it is a stored key saved for another origin
/// (or for none); a key not stored is the one just typed.
#[cfg(test)]
fn check_stored(slot: &str, key: &str, base_url: &str, label: &str) -> Result<(), String> {
    let key = key.trim();
    let to = origin_of(base_url);
    match stored_origin(slot, key) {
        Some(Some(o)) if o == to => Ok(()),
        Some(o) if !key.is_empty() => Err(refusal(label, o.as_deref().filter(|o| !o.is_empty()), &to)),
        _ => Ok(()),
    }
}

/// The refusal: it never suggests moving the key to the new address by editing it (an import may
/// have put it there), only setting the old one back or entering the key again.
fn refusal(label: &str, from: Option<&str>, to: &str) -> String {
    match from {
        Some(from) => format!(
            "The {label} API key was saved for {from}, but the address is now {to}. If you did not change it (an import can), set it back to {from}. To use {to}, clear the key and enter it again."
        ),
        None => format!("Re-enter the {label} API key in Settings. The saved key has no verified address."),
    }
}

/// [`key_check`] for the earlier settings' key (`ai.rs`, entry [`OLD_SECRET`]).
#[cfg(test)]
pub(crate) fn check_old_key(key: &str, base_url: &str, kind: Kind) -> Result<(), String> {
    check_stored(OLD_SECRET, key, base_url, kind.label())
}

/// Saves `key` into `slot` (a blank key removes the entry). A key already stored keeps the origin
/// it is bound to; only a key that differs from the stored one is bound to `base_url` now.
#[cfg(test)]
fn save_key(slot: &str, key: &str, base_url: &str) -> bool {
    let key = key.trim();
    if key.is_empty() {
        crate::secrets::delete(slot);
        return crate::secrets::get(slot).is_none();
    }
    let origin = match stored_origin(slot, key) {
        Some(o) => o.unwrap_or_default(),
        None => origin_of(base_url),
    };
    write_entry(slot, key, &origin)
}

/// [`save_key`] for the earlier settings' key (`ai.rs`, entry [`OLD_SECRET`]).
#[cfg(test)]
pub(crate) fn save_old_key(key: &str, base_url: &str) -> bool {
    save_key(OLD_SECRET, key, base_url)
}

pub(crate) fn legacy_key() -> (String, Option<String>) {
    read_entry(OLD_SECRET).unwrap_or_default()
}

pub(crate) fn save_entered_legacy_key(key: &str, origin: &str) -> bool {
    !origin.is_empty() && write_entry(OLD_SECRET, key, origin)
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            connections: Vec::new(),
            default_connection: String::new(),
            hidden_models: Vec::new(),
            effort: String::new(),
            instructions: String::new(),
            actions: Actions::Ask,
            lookups: true,
            prompts: String::new(),
            translate_to: "English".into(),
            memory: true,
            hidden: false,
        }
    }
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut v = self.to_value();
        for (stored, c) in v["connections"].as_array_mut().into_iter().flatten().zip(&self.connections) {
            stored["key"] = if c.key.trim().is_empty() { json!("") } else { json!("<redacted>") };
        }
        write!(f, "Settings {}", self.redactor().text(&v.to_string()))
    }
}

/// The keys of the settings page's rows for these fields: `ai.<field>`.
pub fn row_key(field: &str) -> String {
    format!("ai.{field}")
}

/// Every field of the object by its name in the file.
pub const FIELDS: [&str; 11] = [
    "connections", "defaultConnection", "hiddenModels", "effort", "instructions", "actions",
    "lookups", "prompts", "translateTo", "memory", "hidden",
];

/// The version 2 object's provider fields: replaced by `connections` when this build saves.
const V2_FIELDS: [&str; 12] = [
    "defaultProvider", "openaiBaseUrl", "openaiKey", "openaiModel", "anthropicBaseUrl", "anthropicKey",
    "anthropicModel", "claudeLocal", "claudeModel", "claudePath", "anthropicModelList", "version",
];

fn text(o: &Map<String, Value>, k: &str, d: &str) -> String {
    o.get(k).and_then(Value::as_str).unwrap_or(d).to_string()
}

fn flag(o: &Map<String, Value>, k: &str, d: bool) -> bool {
    o.get(k).and_then(Value::as_bool).unwrap_or(d)
}

/// The version 2 object (one slot per kind), as the migration reads it. Tests build settings
/// from it too: `Settings::from(Slots { … })` is what loading that object gives.
#[derive(Clone)]
pub struct Slots {
    pub default_provider: Kind,
    pub openai_base_url: String,
    pub openai_key: String,
    pub openai_model: String,
    pub anthropic_base_url: String,
    pub anthropic_key: String,
    pub anthropic_model: String,
    pub claude_local: bool,
    pub claude_model: String,
    pub claude_path: String,
    pub anthropic_model_list: Vec<ModelInfo>,
    pub hidden_models: Vec<String>,
    pub effort: String,
    pub instructions: String,
    pub actions: Actions,
    pub lookups: bool,
    pub prompts: String,
    pub translate_to: String,
    pub memory: bool,
    pub hidden: bool,
}

impl Default for Slots {
    fn default() -> Slots {
        let d = Settings::default();
        Slots {
            default_provider: Kind::OpenAi,
            openai_base_url: String::new(), openai_key: String::new(), openai_model: String::new(),
            anthropic_base_url: DEFAULT_ANTHROPIC_URL.into(), anthropic_key: String::new(), anthropic_model: DEFAULT_ANTHROPIC_MODEL.into(),
            claude_local: false, claude_model: DEFAULT_CLAUDE_MODEL.into(), claude_path: String::new(),
            anthropic_model_list: Vec::new(), hidden_models: d.hidden_models, effort: d.effort, instructions: d.instructions,
            actions: d.actions, lookups: d.lookups, prompts: d.prompts, translate_to: d.translate_to, memory: d.memory, hidden: d.hidden,
        }
    }
}

impl Slots {
    /// The version 2 object merged over its defaults; a value of the wrong type counts as missing.
    fn from_value(o: &Map<String, Value>, openai_key: &str, anthropic_key: &str) -> Slots {
        let d = Slots::default();
        let list = |k: &str| o.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
        Slots {
            default_provider: o.get("defaultProvider").and_then(Value::as_str).and_then(Kind::parse).unwrap_or(d.default_provider),
            openai_base_url: text(o, "openaiBaseUrl", &d.openai_base_url),
            openai_key: openai_key.to_string(),
            openai_model: text(o, "openaiModel", &d.openai_model),
            anthropic_base_url: text(o, "anthropicBaseUrl", &d.anthropic_base_url),
            anthropic_key: anthropic_key.to_string(),
            anthropic_model: text(o, "anthropicModel", &d.anthropic_model),
            claude_local: flag(o, "claudeLocal", d.claude_local),
            claude_model: text(o, "claudeModel", &d.claude_model),
            claude_path: text(o, "claudePath", &d.claude_path),
            anthropic_model_list: read_models(&list("anthropicModelList")),
            hidden_models: list("hiddenModels").iter().filter_map(|m| m.as_str().map(String::from)).collect(),
            effort: text(o, "effort", &d.effort),
            instructions: text(o, "instructions", &d.instructions),
            actions: o.get("actions").and_then(Value::as_str).map(Actions::parse).unwrap_or(d.actions),
            lookups: flag(o, "lookups", d.lookups),
            prompts: text(o, "prompts", &d.prompts),
            translate_to: text(o, "translateTo", &d.translate_to),
            memory: flag(o, "memory", d.memory),
            hidden: flag(o, "hidden", d.hidden),
        }
    }
}

/// The migration from version 2: each slot that was set up becomes a connection with the slot's
/// kind as its id (so its keystore entry and its hidden models' and menu ids stay the same):
/// * OpenAI-compatible: an address, a model or a key; named after the preset of its address.
/// * Anthropic: a key, a changed address, model or fetched list, or the default service.
/// * Claude on this computer: switched on, a path, a changed model, or the default service (off
///   when it was not switched on).
///
/// `defaultProvider` becomes the default connection.
impl From<Slots> for Settings {
    fn from(v: Slots) -> Settings {
        let mut connections = Vec::new();
        if !trim_url(&v.openai_base_url).is_empty() || !v.openai_model.trim().is_empty() || !v.openai_key.trim().is_empty() {
            let mut c = Connection::new(Kind::OpenAi.id(), Kind::OpenAi);
            let preset = preset_for_url(&v.openai_base_url);
            c.preset = preset.id.into();
            if preset.id != CUSTOM { c.name = preset.label.into(); }
            c.base_url = v.openai_base_url;
            c.model = v.openai_model;
            c.key = v.openai_key;
            connections.push(c);
        }
        if !v.anthropic_key.trim().is_empty() || trim_url(&v.anthropic_base_url) != DEFAULT_ANTHROPIC_URL
            || v.anthropic_model != DEFAULT_ANTHROPIC_MODEL || !v.anthropic_model_list.is_empty() || v.default_provider == Kind::Anthropic {
            let mut c = Connection::new(Kind::Anthropic.id(), Kind::Anthropic);
            c.name = "Anthropic".into();
            c.base_url = v.anthropic_base_url;
            c.model = v.anthropic_model;
            c.key = v.anthropic_key;
            c.model_list = v.anthropic_model_list;
            connections.push(c);
        }
        if v.claude_local || !v.claude_path.is_empty() || v.claude_model != DEFAULT_CLAUDE_MODEL || v.default_provider == Kind::Claude {
            let mut c = Connection::new(Kind::Claude.id(), Kind::Claude);
            c.model = v.claude_model;
            c.path = v.claude_path;
            c.enabled = v.claude_local;
            connections.push(c);
        }
        let default_connection = if connections.iter().any(|c| c.id == v.default_provider.id()) { v.default_provider.id().to_string() }
            else { connections.first().map(|c| c.id.clone()).unwrap_or_default() };
        Settings {
            connections, default_connection, hidden_models: v.hidden_models, effort: v.effort, instructions: v.instructions,
            actions: v.actions, lookups: v.lookups, prompts: v.prompts, translate_to: v.translate_to, memory: v.memory, hidden: v.hidden,
        }
    }
}

impl Settings {
    fn keys(&self) -> impl Iterator<Item = &str> {
        self.connections.iter().map(|c| c.key.as_str())
    }

    fn redactor(&self) -> super::redact::Redactor {
        super::redact::Redactor::new(self.keys())
    }

    pub(crate) fn provider_redactor(&self) -> super::redact::Redactor {
        let saved = configured_keys();
        super::redact::Redactor::new(saved.iter().map(String::as_str).chain(self.keys()))
    }

    pub(crate) fn redact(&self, text: &str) -> String { self.provider_redactor().text(text) }

    /// Connection `id`.
    pub fn conn(&self, id: &str) -> Option<&Connection> {
        self.connections.iter().find(|c| c.id == id)
    }

    pub fn conn_mut(&mut self, id: &str) -> Option<&mut Connection> {
        self.connections.iter_mut().find(|c| c.id == id)
    }

    /// The default connection: the starred one, else the first.
    pub fn default_conn(&self) -> Option<&Connection> {
        self.conn(&self.default_connection).or(self.connections.first())
    }

    /// The connection a menu entry belongs to (a fixture's entry: the first of its kind).
    pub fn connection_of(&self, p: &Provider) -> Option<&Connection> {
        let named = self.conn(p.conn_id()).filter(|c| c.kind == p.kind);
        // fixtures build entries by hand; a real entry whose connection is gone has none
        #[cfg(test)]
        let named = named.or_else(|| self.connections.iter().find(|c| c.kind == p.kind));
        named
    }

    /// Claude on this computer's CLI path (empty: found automatically).
    pub fn claude_path(&self) -> String {
        self.connections.iter().find(|c| c.kind == Kind::Claude).map(|c| c.path.clone()).unwrap_or_default()
    }

    /// A new id: `c` and 8 random hex digits, so connections two devices add never share one.
    fn new_id(&self, _kind: Kind) -> String {
        loop {
            let mut bytes = [0u8; 4];
            getrandom::fill(&mut bytes).expect("random bytes");
            let id = format!("c{}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>());
            if self.conn(&id).is_none() { return id; }
        }
    }

    /// Adds a connection of `kind` (OpenAI-compatible from `preset`) and returns its id; none
    /// for a second Claude on this computer.
    pub fn add_connection(&mut self, kind: Kind, preset_id: &str) -> Option<String> {
        if kind == Kind::Claude && self.connections.iter().any(|c| c.kind == Kind::Claude) { return None; }
        let id = self.new_id(kind);
        let mut c = Connection::new(&id, kind);
        if kind == Kind::OpenAi { apply_preset(&mut c, preset(preset_id)); }
        if self.connections.is_empty() { self.default_connection = id.clone(); }
        self.connections.push(c);
        Some(id)
    }

    /// Removes connection `id`, its hidden models, and the star (which goes to the first left).
    /// Its key entry is deleted at the next save.
    pub fn remove_connection(&mut self, id: &str) {
        self.connections.retain(|c| c.id != id);
        let prefix = format!("{id}:");
        self.hidden_models.retain(|m| !m.starts_with(&prefix));
        if self.default_connection == id {
            self.default_connection = self.connections.first().map(|c| c.id.clone()).unwrap_or_default();
        }
    }

    /// Changes a connection's kind: the address, model, key and hidden models start over.
    /// Refused for a second Claude on this computer.
    pub fn set_kind(&mut self, id: &str, kind: Kind) -> bool {
        let other_claude = self.connections.iter().any(|c| c.kind == Kind::Claude && c.id != id);
        let Some(c) = self.conn_mut(id) else { return false };
        if c.kind == kind { return true; }
        if kind == Kind::Claude && other_claude { return false; }
        let named = c.name.trim().is_empty() || c.name == c.kind.label() || PRESETS.iter().any(|p| p.label == c.name);
        let mut next = Connection::new(id, kind);
        if !named { next.name = c.name.clone(); }
        *c = next;
        let prefix = format!("{id}:");
        self.hidden_models.retain(|m| !m.starts_with(&prefix));
        true
    }

    /// Chooses an OpenAI-compatible connection's preset: it fills the address (Custom keeps the
    /// one typed) and a name that was the old preset's.
    pub fn set_preset(&mut self, id: &str, preset_id: &str) {
        let Some(c) = self.conn_mut(id).filter(|c| c.kind == Kind::OpenAi) else { return };
        let typed = c.base_url.clone();
        apply_preset(c, preset(preset_id));
        let url = std::mem::replace(&mut c.base_url, typed);
        self.set_base_url(id, &url);
    }

    /// Changing the address forgets the form's cached credential and fetched model list.
    pub fn set_base_url(&mut self, id: &str, url: &str) {
        let url = trim_url(url);
        let Some(c) = self.conn(id) else { return };
        let changed = trim_url(&c.base_url) != url;
        if changed { self.set_key(id, ""); }
        if let Some(c) = self.conn_mut(id) {
            if changed { c.model_list.clear(); }
            c.base_url = url;
            if c.kind == Kind::OpenAi && c.preset != CUSTOM && preset(&c.preset).base_url != c.base_url { c.preset = CUSTOM.into(); }
        }
    }

    pub(crate) fn set_key(&mut self, id: &str, key: &str) {
        let Some(c) = self.conn_mut(id) else { return };
        if c.kind == Kind::Claude { return; }
        let needs_reentry = c.key_needs_reentry();
        let key = key.trim();
        if c.key == key && !needs_reentry { return; }
        c.key = key.into();
        c.binding = (!key.is_empty()).then(|| KeyBinding::Entered(origin_of(&c.base_url)));
    }

    pub(crate) fn key_needs_reentry(&self, id: &str) -> bool {
        self.conn(id).is_some_and(Connection::key_needs_reentry)
    }

    fn validate_provider_fields(&self, redactor: &super::redact::Redactor) -> Result<(), String> {
        for c in &self.connections {
            // the kind's label: the name itself may be what holds the key
            let label = c.kind.label();
            for (what, value) in [("name", &c.name), ("API address", &c.base_url), ("model", &c.model), ("executable path", &c.path)] {
                if redactor.contains_key(value) || (what == "API address" && redactor.contains_key(&crate::mailto::decode_lenient(value))) {
                    return Err(format!("The {label} {what} contains a configured API key. Remove it before continuing."));
                }
            }
            if c.menu_models.iter().any(|model| redactor.contains_key(model)) {
                return Err(format!("The {label} menu model contains a configured API key. Remove it before continuing."));
            }
        }
        for (label, value) in [
            ("Instructions", &self.instructions),
            ("Saved prompts", &self.prompts),
            ("Translation language", &self.translate_to),
            ("Effort", &self.effort),
        ] {
            if redactor.contains_key(value) {
                return Err(format!("{label} contains a configured API key. Remove it before continuing."));
            }
        }
        if self.hidden_models.iter().any(|model| redactor.contains_key(model)) {
            return Err("A hidden model contains a configured API key. Remove it before continuing.".into());
        }
        Ok(())
    }

    pub(super) fn validate_provider(&self, provider: &Provider, redactor: &super::redact::Redactor) -> Result<(), ProviderError> {
        self.validate_provider_fields(redactor).map_err(ProviderError::new)?;
        // This also covers Claude before the CLI starts and its MCP bridge is offered.
        redactor.check_protocol(&json!({
            "model": null, "messages": [{"role":"system"}, {"role":"user"}, {"role":"assistant"}, {"role":"tool"}],
            "content": [{"type":"text"}, {"type":"thinking"}, {"type":"tool_result"}],
            "tools": null, "system": null, "stream": null, "max_tokens": null,
        }))?;
        if redactor.contains_key(&provider.base_url) || redactor.contains_key(&crate::mailto::decode_lenient(&provider.base_url))
            || redactor.contains_key(&provider.model) {
            return Err(ProviderError::new("The selected provider address or model contains a configured API key."));
        }
        Ok(())
    }

    /// The stored object merged over the defaults; a value of the wrong type counts as missing,
    /// and a connection without a valid id or type, or with an id already used, is left out (as is
    /// a second Claude on this computer). Keys stored in the object are ignored: each comes from
    /// `secret`, the keystore entry's text. A version 2 object (no `connections`) is migrated.
    pub fn from_value(v: &Value, secret: &dyn Fn(&str) -> Option<String>) -> Settings {
        let empty = Map::new();
        let o = v.as_object().unwrap_or(&empty);
        let key = |slot: &str| secret(slot).map(|s| entry_of(&s).0).unwrap_or_default();
        let Some(list) = o.get("connections").and_then(Value::as_array) else {
            return Settings::from(Slots::from_value(o, &key(OPENAI_SECRET), &key(ANTHROPIC_SECRET)));
        };
        let mut connections: Vec<Connection> = Vec::new();
        for c in list.iter().filter_map(Connection::from_value) {
            if connections.iter().any(|o| o.id == c.id || (c.kind == Kind::Claude && o.kind == Kind::Claude)) { continue; }
            connections.push(c);
        }
        for c in &mut connections {
            if let Some(slot) = c.slot() { c.key = key(&slot); }
        }
        let d = Settings::default();
        let list = |k: &str| o.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
        Settings {
            connections,
            default_connection: text(o, "defaultConnection", ""),
            hidden_models: list("hiddenModels").iter().filter_map(|m| m.as_str().map(String::from)).collect(),
            effort: text(o, "effort", &d.effort),
            instructions: text(o, "instructions", &d.instructions),
            actions: o.get("actions").and_then(Value::as_str).map(Actions::parse).unwrap_or(d.actions),
            lookups: flag(o, "lookups", d.lookups),
            prompts: text(o, "prompts", &d.prompts),
            translate_to: text(o, "translateTo", &d.translate_to),
            memory: flag(o, "memory", d.memory),
            hidden: flag(o, "hidden", d.hidden),
        }
    }

    /// The object as stored: every field but the keys.
    pub fn to_value(&self) -> Value {
        json!({
            "version": 3,
            "connections": self.connections.iter().map(Connection::to_value).collect::<Vec<_>>(),
            "defaultConnection": self.default_connection,
            "hiddenModels": self.hidden_models,
            "effort": self.effort,
            "instructions": self.instructions,
            "actions": self.actions.id(),
            "lookups": self.lookups,
            "prompts": self.prompts,
            "translateTo": self.translate_to,
            "memory": self.memory,
            "hidden": self.hidden,
        })
    }

    /// Reads the settings: the `"assistant"` object of `settings.json` and the keys, or (no
    /// object yet) the migration from the earlier settings.
    pub fn load() -> Settings {
        let file = read_file().unwrap_or(json!({}));
        Settings::load_from(&file, &|name| crate::secrets::get(name))
    }

    /// [`load`](Settings::load) over a given file and keystore (the keys only: the origins they
    /// are bound to stay in the keystore, see [`key_check`]).
    pub fn load_from(file: &Value, secret: &dyn Fn(&str) -> Option<String>) -> Settings {
        let binding = |slot: &str| {
            let (key, origin) = secret(slot).map(|s| entry_of(&s)).unwrap_or_default();
            (!key.trim().is_empty()).then(|| KeyBinding::Saved { slot: slot.into(), origin: origin.unwrap_or_default() })
        };
        let mut settings = if let Some(a) = file.get("assistant").filter(|a| a.is_object()) {
            let mut settings = Settings::from_value(a, secret);
            for c in &mut settings.connections {
                c.binding = c.slot().and_then(|slot| binding(&slot));
            }
            settings
        } else {
            let (key, _) = secret(OLD_SECRET).map(|s| entry_of(&s)).unwrap_or_default();
            let mut settings = migrate(file, &key);
            let id = settings.default_connection.clone();
            if let Some(c) = settings.conn_mut(&id) { c.binding = binding(OLD_SECRET); }
            settings
        };
        let redactor = settings.redactor();
        settings.scrub_model_menu(&redactor);
        settings
    }

    /// Saves the panel's effort choice, migrating a legacy key before creating the object.
    pub(crate) fn save_effort(&mut self, effort: &str) -> Result<(), String> {
        self.effort = update_v2_settings(|settings| settings.effort = effort.into())?.effort;
        Ok(())
    }

    /// Saves the object into `settings.json` (keeping the file's other entries, and the object's
    /// entries this build does not know) and the keys into the keystore (a blank key, and the key
    /// of a removed connection, removes its entry). Refuses to write over a `settings.json` that
    /// does not parse, so a damaged file is never replaced by one holding only this object.
    ///
    /// A key keeps the origin its keystore entry is bound to while it stays the same (a migrated
    /// key, the one of the earlier entry); only a key that differs from the stored one is bound to
    /// its connection's address now. So changing only the address does not move a stored key to
    /// it: the key has to be cleared and entered again.
    pub fn save(&mut self) -> Result<(), String> {
        *self = update_v2_settings(|settings| settings.clone_from(self))?;
        Ok(())
    }

    /// [`save`](Settings::save) for a form read as `base`: connections the file gained since
    /// (another device's, through sync) are kept with their keys and hidden models, and only the
    /// connections removed from `base` lose their key entries.
    pub fn save_since(&mut self, base: &Settings) -> Result<(), String> {
        *self = update_v2_settings(|settings| {
            let unseen: Vec<Connection> = settings.connections.iter()
                .filter(|c| base.conn(&c.id).is_none() && self.conn(&c.id).is_none()).cloned().collect();
            let hidden: Vec<String> = settings.hidden_models.iter()
                .filter(|m| unseen.iter().any(|c| m.starts_with(&format!("{}:", c.id)))).cloned().collect();
            // a key the form did not change is the file's current one: a stale form (read before
            // a sync brought or changed the key) must not save its old or blank key over it
            let fresh: Vec<Connection> = settings.connections.clone();
            settings.clone_from(self);
            for c in &mut settings.connections {
                let untouched = base.conn(&c.id).is_some_and(|b| b.key == c.key);
                if let Some(f) = fresh.iter().find(|f| f.id == c.id).filter(|_| untouched) {
                    c.key = f.key.clone();
                    c.binding = f.binding.clone();
                }
            }
            settings.connections.extend(unseen);
            settings.hidden_models.extend(hidden);
            if settings.conn(&settings.default_connection).is_none() {
                settings.default_connection = settings.connections.first().map(|c| c.id.clone()).unwrap_or_default();
            }
        })?;
        Ok(())
    }

    fn save_v2(&mut self, mut file: Value) -> Result<(), String> {
        if !file.is_object() {
            file = json!({});
        }
        let redactor = self.provider_redactor();
        self.validate_provider_fields(&redactor)?;
        self.scrub_model_menu(&redactor);
        // the key entries the file named before: the ones of connections gone are deleted
        let before_ids: Vec<String> = file.get("assistant").filter(|a| a.is_object())
            .map(|a| Settings::from_value(a, &|_| None).connections.into_iter().filter_map(|c| c.slot()).collect())
            .unwrap_or_default();
        // the one-time migration: a version 2 object (no `connections` array yet). No object at
        // all is not one: a device that only receives synced keys has legacy slots to keep.
        let migrating = file.get("assistant")
            .is_some_and(|a| a.is_object() && a.get("connections").and_then(Value::as_array).is_none());
        let mut object = file.get("assistant").and_then(Value::as_object).cloned().unwrap_or_default();
        for k in V2_FIELDS { object.remove(k); }
        if let Value::Object(fields) = self.to_value() { object.extend(fields); }
        file["assistant"] = Value::Object(object);
        scrub_file_models(&mut file, &redactor);
        reject_file_keys(&file, &redactor)?;
        let mut slots: Vec<(String, String, String)> = Vec::new();
        for c in &self.connections {
            let Some(slot) = c.slot() else { continue };
            slots.push((slot, c.key.trim().to_string(), c.bound_origin(&c.base_url)?));
        }
        // the legacy slots go only in the migration: afterwards one may hold a key synced from
        // another device (key sync on, Assistant sync paused) that no local connection names yet
        let legacy = [OPENAI_SECRET.to_string(), ANTHROPIC_SECRET.to_string()];
        for gone in before_ids.into_iter().chain(legacy.into_iter().filter(|_| migrating)) {
            if !slots.iter().any(|(s, _, _)| *s == gone) { slots.push((gone, String::new(), String::new())); }
        }
        let before: Vec<Option<String>> = slots.iter().map(|(name, _, _)| crate::secrets::get(name)).collect();
        let result = if slots.iter().all(|(name, key, origin)| {
            if key.is_empty() {
                crate::secrets::delete(name);
                crate::secrets::get(name).is_none()
            } else {
                write_entry(name, key, origin)
            }
        }) {
            write_file(&file)
        } else {
            Err(format!("The key could not be saved in {}.", crate::platform::keystore_name()))
        };
        if let Err(e) = result {
            let mut restored = true;
            for ((name, _, _), old) in slots.iter().zip(before) {
                if crate::secrets::get(name) == old { continue; }
                if let Some(raw) = old {
                    restored &= crate::secrets::set(name, &raw);
                } else {
                    crate::secrets::delete(name);
                    restored &= crate::secrets::get(name).is_none();
                }
            }
            return if restored { Err(e) } else { Err(format!("{e} Check the API keys before trying again.")) };
        }
        for c in &mut self.connections {
            c.key = c.key.trim().into();
            c.binding = match (c.slot(), slots.iter().find(|(s, _, _)| Some(s) == c.slot().as_ref())) {
                (Some(slot), Some((_, key, origin))) if !key.is_empty() => Some(KeyBinding::Saved { slot, origin: origin.clone() }),
                _ => None,
            };
        }
        Ok(())
    }

    /// Merge a refreshed menu into the profile without saving other unsaved fields.
    pub(crate) fn save_model_menu(&mut self) -> Result<(), String> {
        let redactor = self.provider_redactor();
        self.scrub_model_menu(&redactor);
        update_v2_settings(|saved| {
            for c in &mut saved.connections {
                if let Some(form) = self.conn(&c.id).filter(|f| f.kind == c.kind && trim_url(&c.base_url) == trim_url(&f.base_url)) {
                    c.model_list.clone_from(&form.model_list);
                }
            }
            saved.hidden_models.clone_from(&self.hidden_models);
        }).map(|_| ())
    }

    fn scrub_model_menu(&mut self, redactor: &super::redact::Redactor) {
        for c in &mut self.connections {
            scrub_models(&mut c.model_list, redactor);
            c.menu_models.retain(|m| !redactor.contains_key(m));
        }
    }
}

/// Fills a connection from a preset: the address (Custom keeps the one typed), and the name
/// when it is still a preset's or the kind's.
fn apply_preset(c: &mut Connection, p: &Preset) {
    let named = c.name.trim().is_empty() || c.name == c.kind.label() || PRESETS.iter().any(|q| q.label == c.name);
    c.preset = p.id.into();
    if !p.base_url.is_empty() { c.base_url = p.base_url.into(); }
    if named { c.name = if p.id == CUSTOM { c.kind.label().into() } else { p.label.into() }; }
}

fn read_models(list: &[Value]) -> Vec<ModelInfo> {
    list.iter().filter_map(|m| {
        let id = m["id"].as_str()?;
        if id.chars().any(super::openai::is_disallowed_char) { return None; }
        let name: String = m["name"].as_str().or_else(|| m["display_name"].as_str()).unwrap_or("")
            .chars().filter(|c| !super::openai::is_disallowed_char(*c)).collect();
        Some(ModelInfo { id: id.into(), name })
    }).collect()
}

fn scrub_models(models: &mut Vec<ModelInfo>, redactor: &super::redact::Redactor) {
    models.retain_mut(|m| {
        if redactor.contains_key(&m.id) { return false; }
        m.name = redactor.model_name(&m.name);
        true
    });
}

fn scrub_file_models(file: &mut Value, redactor: &super::redact::Redactor) {
    let Some(a) = file.get_mut("assistant").and_then(Value::as_object_mut) else { return };
    a.remove("openaiKey");
    a.remove("anthropicKey");
    let scrub = |list: &mut Value| {
        if let Some(list) = list.as_array_mut() {
            let mut models = read_models(list);
            scrub_models(&mut models, redactor);
            *list = models.into_iter().map(|m| json!({"id": m.id, "name": m.name})).collect();
        }
    };
    if let Some(list) = a.get_mut("anthropicModelList") { scrub(list); }
    for c in a.get_mut("connections").and_then(Value::as_array_mut).into_iter().flatten() {
        if let Some(c) = c.as_object_mut() {
            c.remove("key");
            if let Some(list) = c.get_mut("modelList") { scrub(list); }
            if let Some(list) = c.get_mut("menuModels").and_then(Value::as_array_mut) {
                list.retain(|m| m.as_str().is_some_and(|s| !redactor.contains_key(s)));
            }
        }
    }
}

/// The keystore entries of the connections' keys the file names, and the two of version 2.
pub(crate) fn key_slots() -> Vec<String> {
    let mut slots = vec![OPENAI_SECRET.to_string(), ANTHROPIC_SECRET.to_string()];
    for slot in named_key_slots() {
        if !slots.contains(&slot) { slots.push(slot); }
    }
    slots
}

/// The keystore entries of the connections' keys the file names, only.
pub(crate) fn named_key_slots() -> Vec<String> {
    let file = read_file().unwrap_or_default();
    file.get("assistant").filter(|a| a.is_object())
        .map(|a| Settings::from_value(a, &|_| None).connections.iter().filter_map(Connection::slot).collect())
        .unwrap_or_default()
}

pub(crate) fn configured_keys() -> Vec<String> {
    // Automated demo runs have no access to the secret store.
    if crate::automation::enabled() { return Vec::new(); }
    key_slots().iter().map(String::as_str).chain([OLD_SECRET])
        .filter_map(|slot| read_entry(slot).map(|(key, _)| key)).collect()
}

pub(crate) fn backup_value(mut backup: Value) -> Value {
    let keys = configured_keys();
    let redactor = super::redact::Redactor::new(keys.iter().map(String::as_str));
    scrub_file_models(&mut backup["desktop"], &redactor);
    redactor.scrub(&mut backup, &|field| redactor.contains_key(field), true);
    backup
}

/// Apply and save an edit, migrating the earlier settings and their bound keystore entry first.
/// The panel should use this for Effort and other single-setting edits.
pub(crate) fn update_v2_settings(edit: impl FnOnce(&mut Settings)) -> Result<Settings, String> {
    let _guard = SYNC_SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
    let file = read_file()?;
    let mut settings = Settings::load_from(&file, &crate::secrets::get);
    edit(&mut settings);
    settings.save_v2(file)?;
    crate::device_sync::changed();
    Ok(settings)
}

pub(crate) static SYNC_SETTINGS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Before a sync: the object is written in this build's form (from the earlier settings and
/// their key, or from a version 2 object), so the synced fields and key entries are its own.
pub(crate) fn ensure_sync_v2() -> Result<(), String> {
    let _guard = SYNC_SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
    let file = read_file()?;
    let assistant = file.get("assistant").filter(|a| a.is_object());
    let earlier = assistant.is_none() && crate::secrets::exists(OLD_SECRET);
    let version_2 = assistant.is_some_and(|a| a.get("connections").and_then(Value::as_array).is_none());
    if earlier || version_2 {
        let mut settings = Settings::load_from(&file, &crate::secrets::get);
        settings.save_v2(file)?;
    }
    Ok(())
}

/// The object as synced: this build's form, without the CLI's path (it is this computer's).
fn local_object(file: &Value) -> Value {
    match file.get("assistant").filter(|a| a.is_object()) {
        Some(a) if a.get("connections").is_some() => {
            let mut a = a.clone();
            for k in V2_FIELDS { a.as_object_mut().map(|o| o.remove(k)); }
            a
        }
        Some(a) => Settings::from_value(a, &|slot| crate::secrets::exists(slot).then(|| "present".into())).to_value(),
        None => migrate(file, "").to_value(),
    }
}

fn without_paths(mut v: Value) -> Value {
    for c in v["connections"].as_array_mut().into_iter().flatten() {
        if let Some(c) = c.as_object_mut() { c.remove("path"); }
    }
    v
}

pub(crate) fn sync_settings() -> Result<Value, String> {
    let _guard = SYNC_SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
    let file = read_file()?;
    Ok(without_paths(local_object(&file)))
}

// The reader settings kept in this file (`showCleanSpam`, and the old `renderMode` and
// `remoteImages`) no longer sync: nothing reads them, so they stay in an old file untouched and a
// copy from another device that still carries them is ignored.

pub(crate) fn apply_sync_settings(updates: &[(String, Value, Value)]) -> Result<Vec<(String, Value)>, String> {
    if updates.is_empty() { return Ok(Vec::new()); }
    let _guard = SYNC_SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
    let mut file = read_file()?;
    if !file.is_object() { return Err("Could not read the assistant settings object.".into()); }
    let local = local_object(&file);
    let before = without_paths(local.clone());
    let defaults = Settings::default().to_value();
    let mut next = before.clone();
    let mut applied = Vec::new();
    for (name, expected, value) in updates {
        if name == "connections" {
            let value = if value.is_array() { value.clone() } else { json!([]) };
            let (list, baseline) = connections_by_id(&before[name], expected, &value);
            next[name] = without_paths(json!({"connections": list}))["connections"].take();
            applied.push((name.clone(), baseline));
            continue;
        }
        if before[name] != *expected { continue; }
        // Keep the recorded type and the machine-specific CLI path. Restore a default on deletion.
        let value = if value.is_null() { &defaults[name] } else { value };
        if std::mem::discriminant(value) != std::mem::discriminant(&defaults[name]) { continue; }
        next[name] = if name == "connections" { without_paths(json!({"connections": value}))["connections"].take() } else { value.clone() };
        applied.push((name.clone(), next[name].clone()));
    }
    let assistant_changed = next != before;
    if assistant_changed {
        // this computer's CLI path stays with its connection
        for c in next["connections"].as_array_mut().into_iter().flatten() {
            let path = local["connections"].as_array().into_iter().flatten()
                .find(|l| l["id"] == c["id"] && l["type"] == c["type"]).and_then(|l| l.get("path")).cloned();
            if let (Some(path), Some(c)) = (path, c.as_object_mut()) { c.insert("path".into(), path); }
        }
        let mut object = file.get("assistant").and_then(Value::as_object).cloned().unwrap_or_default();
        for k in V2_FIELDS { object.remove(k); }
        if let Value::Object(fields) = next { object.extend(fields); }
        file["assistant"] = Value::Object(object);
    }
    if assistant_changed { write_file(&file)?; }
    Ok(applied)
}

/// `connections` applied by id: a connection this device changed, added or removed since the sync
/// read `expected` keeps this device's version; every other one takes `incoming`'s (changed,
/// added or removed). Returns the list to save, in this device's order with additions after it,
/// and the list to record as applied: a connection kept here counts as `expected`'s, so its edit
/// goes out with the next sync.
pub(crate) fn connections_by_id(local: &Value, expected: &Value, incoming: &Value) -> (Value, Value) {
    fn by_id(list: &Value) -> Vec<(&str, &Value)> {
        list.as_array().into_iter().flatten().filter_map(|c| Some((c["id"].as_str()?, c))).collect()
    }
    let (here, read, there) = (by_id(local), by_id(expected), by_id(incoming));
    let find = |list: &[(&str, &Value)], id: &str| list.iter().find(|(i, _)| *i == id).map(|(_, c)| (*c).clone());
    let taken = |id: &str| find(&here, id) == find(&read, id);
    let mut list = Vec::new();
    for c in local.as_array().into_iter().flatten() {
        match c["id"].as_str() {
            Some(id) if taken(id) => list.extend(find(&there, id)),
            _ => list.push(c.clone()),
        }
    }
    list.extend(there.iter().filter(|(id, _)| find(&here, id).is_none() && taken(id)).map(|(_, c)| (*c).clone()));
    let mut ids: Vec<&str> = here.iter().chain(&read).chain(&there).map(|(id, _)| *id).collect();
    ids.sort_unstable();
    ids.dedup();
    let baseline = ids.into_iter()
        .filter_map(|id| if taken(id) { find(&there, id) } else { find(&read, id) })
        .collect();
    (Value::Array(list), Value::Array(baseline))
}

/// Whether the connection's key may go to `base_url`, read from the keystore: refused when it is
/// a stored key (its entry's, or the earlier entry's) saved for another origin (an imported or
/// edited settings file points the connection elsewhere). A key not stored is the one just
/// typed, and may go where it is tested.
pub fn key_check(c: &Connection, base_url: &str) -> Result<(), ProviderError> {
    if c.slot().is_none() || c.key.trim().is_empty() { return Ok(()); }
    let from = c.bound_origin(base_url).map_err(ProviderError::new)?;
    let to = origin_of(base_url);
    if !from.is_empty() && from == to { Ok(()) }
    else { Err(ProviderError::new(refusal(c.label(), (!from.is_empty()).then_some(from.as_str()), &to))) }
}

/// A keystore entry: `{"key", "origin"}`, `{"key"}`, or an older bare key.
fn entry_of(text: &str) -> (String, Option<String>) {
    match serde_json::from_str::<Value>(text) {
        Ok(v) if v["key"].is_string() => (v["key"].as_str().unwrap_or("").to_string(), v["origin"].as_str().map(String::from)),
        _ => (text.to_string(), None),
    }
}

fn path() -> std::path::PathBuf {
    crate::config_dir().join("settings.json")
}

/// `settings.json` as JSON: `{}` when there is none; an error when it is there but unreadable.
pub(crate) fn read_file() -> Result<Value, String> {
    match std::fs::read_to_string(path()) {
        Ok(t) => serde_json::from_str(&t).map_err(|_| "The settings file could not be read, so nothing was saved.".to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(format!("The settings file could not be read ({e}), so nothing was saved.")),
    }
}

fn reject_file_keys(file: &Value, redactor: &super::redact::Redactor) -> Result<(), String> {
    if redactor.contains_in_json(file) {
        return Err("Settings contain a configured API key outside a key field. Remove it before saving.".into());
    }
    Ok(())
}

/// Writes `settings.json` through a temporary file, so a crash never leaves half a file.
pub(crate) fn write_file(v: &Value) -> Result<(), String> {
    let p = path();
    let _ = std::fs::create_dir_all(crate::config_dir());
    let tmp = p.with_extension("json.tmp");
    let keys = configured_keys();
    let mut safe = v.clone();
    let redactor = super::redact::Redactor::new(keys.iter().map(String::as_str));
    scrub_file_models(&mut safe, &redactor);
    reject_file_keys(&safe, &redactor)?;
    std::fs::write(&tmp, safe.to_string()).and_then(|_| std::fs::rename(&tmp, &p)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("The settings could not be saved: {e}")
    })
}

/// The earlier OpenAI-compatible default address, which the earlier settings filled in for
/// everyone (and needed a key with).
const OLD_OPENAI_URL: &str = "https://api.openai.com/v1";
const OLD_OPENAI_MODEL: &str = "gpt-4o-mini";

/// The new settings from the earlier ones (`settings.json`'s top-level entries, read as
/// `ai::Config::load` reads them, and the key of `ai-api-key`), through the version 2 slots:
///
/// | earlier | new |
/// |---|---|
/// | `provider` 0, `base`, `model`, key | the OpenAI-compatible connection, when a key was set or the address is not the earlier default (else none, as the extension starts) |
/// | `provider` 1, `base`, `model`, key | the Anthropic connection |
/// | `provider` | the default connection |
/// | `actions` 0 / 1 / 2 | `off` / `ask` / `auto` |
/// | `lang` | `translateTo` |
/// | `instructions`, `prompts` | as they are |
/// | `memory`, `hidden` | as they are (mdmail's extras) |
/// | `showCleanSpam` | none: a reader setting, left where it is (as are the old `renderMode` and `remoteImages`) |
///
/// The key keeps the origin its entry is bound to (never one from the file): see [`key_check`].
pub fn migrate(old: &Value, old_key: &str) -> Settings {
    let key = old_key.trim();
    let mut s = migrate_fields(old, !key.is_empty());
    match s.default_provider {
        Kind::OpenAi => s.openai_key = key.into(),
        Kind::Anthropic => s.anthropic_key = key.into(),
        Kind::Claude => {}
    }
    Settings::from(s)
}

fn migrate_fields(old: &Value, legacy_key_present: bool) -> Slots {
    let mut s = Slots::default();
    let o = old.as_object().cloned().unwrap_or_default();
    let provider = o.get("provider").and_then(Value::as_i64).unwrap_or(0).clamp(0, 1);
    let base = |d: &str| text(&o, "base", d);
    let model = |d: &str| Some(text(&o, "model", d)).filter(|m| !m.trim().is_empty()).unwrap_or_else(|| d.to_string());
    if provider == 1 {
        s.default_provider = Kind::Anthropic;
        s.anthropic_base_url = trim_url(&base(DEFAULT_ANTHROPIC_URL));
        s.anthropic_model = model(DEFAULT_ANTHROPIC_MODEL);
    } else {
        s.default_provider = Kind::OpenAi;
        let url = trim_url(&base(OLD_OPENAI_URL));
        if legacy_key_present || url != OLD_OPENAI_URL {
            s.openai_base_url = url;
            s.openai_model = model(OLD_OPENAI_MODEL);
        }
    }
    s.actions = match o.get("actions").and_then(Value::as_i64).unwrap_or(1) {
        i64::MIN..=0 => Actions::Off,
        1 => Actions::Ask,
        _ => Actions::Auto,
    };
    s.translate_to = Some(text(&o, "lang", "English")).filter(|l| !l.trim().is_empty()).unwrap_or_else(|| "English".into());
    s.instructions = text(&o, "instructions", "");
    s.prompts = text(&o, "prompts", "");
    s.memory = flag(&o, "memory", true);
    s.hidden = flag(&o, "hidden", false);
    s
}

// ---------------------------------------------------------------- the provider list and the pick

/// One entry of the panel's menu (`availableProviders`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provider {
    /// the connection's id (OpenAI-compatible), else `<connection id>:<model>`
    pub id: String,
    pub kind: Kind,
    pub label: &'static str,
    /// `OpenRouter · gpt-4o-mini`, `Anthropic · Opus 5.5`, `Claude · Sonnet 5.5`
    pub title: Option<String>,
    pub model: String,
    /// empty for Claude on this computer
    pub base_url: String,
}

impl Provider {
    /// The id of the connection the entry belongs to.
    pub fn conn_id(&self) -> &str {
        self.id.split(':').next().unwrap_or("")
    }
}

/// `hiddenKey(connection, model)`
pub fn hidden_key(service: &str, model: &str) -> String {
    format!("{service}:{model}")
}

/// `visibleModels`: all known models plus the chosen default (put first when it is not known),
/// minus the hidden ones; just the default when everything is hidden.
pub fn visible_models(s: &Settings, service: &str, known: &[String], chosen: &str) -> Vec<String> {
    let mut all: Vec<String> = known.to_vec();
    if !all.iter().any(|m| m == chosen) {
        all.insert(0, chosen.to_string());
    }
    let shown: Vec<String> = all.into_iter().filter(|m| !s.hidden_models.contains(&hidden_key(service, m))).collect();
    if shown.is_empty() { vec![chosen.to_string()] } else { shown }
}

/// `availableProviders(s)`: the connections filled in enough to use, in the list's order.
/// * OpenAI-compatible: an address and a model (the key is optional). Its default model plus any
///   extra models added to its menu.
/// * Anthropic: an address and a key. One entry per visible model.
/// * Claude on this computer: when switched on. One entry per visible model.
pub fn available_providers(s: &Settings) -> Vec<Provider> {
    let mut list = Vec::new();
    for c in &s.connections {
        if !c.usable(|| !c.key.trim().is_empty()) { continue; }
        let base_url = if c.kind == Kind::Claude { String::new() } else { trim_url(&c.base_url) };
        if c.kind == Kind::OpenAi {
            let display = |id: &str| c.model_list.iter().find(|m| m.id == id && !m.name.is_empty())
                .map(|m| m.name.clone()).unwrap_or_else(|| id.to_string());
            let primary = c.model.trim().to_string();
            list.push(Provider {
                id: c.id.clone(), kind: c.kind, label: c.kind.label(),
                title: Some(format!("{} · {}", c.label(), display(&primary))),
                model: primary.clone(), base_url: base_url.clone(),
            });
            let mut seen = std::collections::HashSet::new();
            seen.insert(primary);
            for model in &c.menu_models {
                let model = model.trim();
                if model.is_empty() || !seen.insert(model.to_string()) { continue; }
                list.push(Provider {
                    id: hidden_key(&c.id, model), kind: c.kind, label: c.kind.label(),
                    title: Some(format!("{} · {}", c.label(), display(model))),
                    model: model.to_string(), base_url: base_url.clone(),
                });
            }
            continue;
        }
        let known: Vec<String> = c.known_models().into_iter().map(|m| m.id).collect();
        let prefix = if c.kind == Kind::Claude && c.label() == Kind::Claude.label() { "Claude" } else { c.label() };
        for model in visible_models(s, &c.id, &known, &c.chosen_model()) {
            let name = if c.kind == Kind::Claude { claude_model_name_in(&model, &c.model_list) } else { anthropic::model_name(&model, &c.model_list) };
            list.push(Provider {
                id: hidden_key(&c.id, &model), kind: c.kind, label: c.kind.label(),
                title: Some(format!("{prefix} · {name}")), model, base_url: base_url.clone(),
            });
        }
    }
    list
}

/// Visibility uses the same usable connections as Settings Test and the provider picker.
/// Only credential presence is needed here. The request path still checks the key's origin.
pub(crate) fn assistant_configured() -> bool {
    configured_from(&read_file().unwrap_or_default(), crate::secrets::exists)
}

fn configured_from(file: &Value, key_exists: impl Fn(&str) -> bool) -> bool {
    if let Some(value) = file.get("assistant").filter(|a| a.is_object()) {
        if value["hidden"].as_bool() == Some(true) { return false; }
        let s = if value.get("connections").is_some() { Settings::from_value(value, &|_| None) }
            else { Settings::from_value(value, &|slot| key_exists(slot).then(|| "present".into())) };
        return s.connections.iter().any(|c| c.usable(|| c.slot().is_some_and(|slot| key_exists(&slot)))
            && (c.kind != Kind::Claude || super::claude::find(&c.path).is_ok()));
    }
    if file["hidden"].as_bool() == Some(true) { return false; }
    let key_present = key_exists(OLD_SECRET);
    let mut slots = migrate_fields(file, key_present);
    if key_present {
        match slots.default_provider {
            Kind::OpenAi => slots.openai_key = "present".into(),
            _ => slots.anthropic_key = "present".into(),
        }
    }
    Settings::from(slots).default_conn().is_some_and(|c| c.usable(|| key_present))
}

/// `pickProvider(s, preferred)`: the entry for `preferred` (a menu id, or a bare connection id
/// such as an old saved `anthropic`), else one of the default connection, else the first usable.
pub fn pick_provider(s: &Settings, preferred: Option<&str>) -> Option<Provider> {
    let list = available_providers(s);
    let preferred = preferred.filter(|p| !p.is_empty());
    let pref_conn = preferred.map(|p| p.split(':').next().unwrap_or(""));
    let chosen = |id: &str| s.conn(id).map(Connection::chosen_model);
    let default = s.default_conn().map(|c| c.id.clone()).unwrap_or_default();
    let find = |f: &dyn Fn(&Provider) -> bool| list.iter().find(|p| f(p)).cloned();
    let is_chosen = |p: &Provider| chosen(p.conn_id()).is_none_or(|m| m == p.model);
    find(&|p| Some(p.id.as_str()) == preferred)
        // an old pick like "anthropic" (before per-model entries) or a hidden model: the
        // connection's chosen model when it is the default connection, else its first
        .or_else(|| find(&|p| pref_conn == Some(p.conn_id()) && p.conn_id() == default && is_chosen(p)))
        .or_else(|| find(&|p| pref_conn == Some(p.conn_id())))
        .or_else(|| find(&|p| p.conn_id() == default && is_chosen(p)))
        .or_else(|| find(&|p| p.conn_id() == default))
        .or_else(|| list.first().cloned())
}

/// `savedPrompts(s)`: the `Name: what to ask` lines, as (name, prompt).
pub fn saved_prompts(s: &Settings) -> Vec<(String, String)> {
    s.prompts
        .split('\n')
        .filter_map(|line| {
            let line = line.strip_suffix('\r').unwrap_or(line);
            let i = line.find(':').filter(|&i| i > 0)?;
            let (name, prompt) = (line[..i].trim(), line[i + 1..].trim());
            (!name.is_empty() && !prompt.is_empty()).then(|| (name.to_string(), prompt.to_string()))
        })
        .collect()
}

// ---------------------------------------------------------------- one turn through a provider

/// `chat`: one model turn through the picked provider, with its connection's key and the effort.
pub fn chat(
    s: &Settings,
    p: &Provider,
    system: &str,
    history: &[Entry],
    tools: &[ToolDef],
    cancel: &Cancel,
    on_text: &mut dyn FnMut(&str),
) -> Result<ChatOutcome, ProviderError> {
    let redactor = s.provider_redactor();
    s.validate_provider(p, &redactor)?;
    for entry in history { entry.check_numeric(&redactor)?; }
    let conn = s.connection_of(p);
    if let Some(c) = conn {
        key_check(c, &p.base_url).map_err(|e| super::http::display_error(e, &redactor))?;
    }
    let key = conn.map_or("", |c| c.key.trim());
    match p.kind {
        Kind::Anthropic => {
            let mut a = anthropic::Anthropic::new(&p.base_url, &p.model, key);
            a.effort = s.effort.clone();
            a.chat(system, history, tools, cancel, on_text, &redactor)
        }
        Kind::OpenAi => OpenAi::new(&p.base_url, &p.model, key).chat(system, history, tools, cancel, on_text, &redactor),
        Kind::Claude => {
            let result = if tools.is_empty() { super::claude::complete(s, p, system, history, cancel, on_text) }
                else { Err(ProviderError::new("Claude Code tools need the assistant's tool context.")) };
            result.map_err(|e| super::http::display_error(e, &redactor))
        }
    }
}

/// `complete`: a single prompt with no tools and no history; returns the text.
pub fn complete(s: &Settings, p: &Provider, system: &str, prompt: &str, cancel: &Cancel, on_text: &mut dyn FnMut(&str)) -> Result<String, ProviderError> {
    let history = [Entry::User { text: prompt.to_string() }];
    chat(s, p, system, &history, &[], cancel, on_text).map(|o| o.turn.text)
}

// ---------------------------------------------------------------- the settings page's buttons

pub const TEST_SYSTEM: &str = "You are a connection test.";
pub const TEST_PROMPT: &str = "Reply with the single word OK.";

/// `Test connection` for connection `id`, over the form's unsaved values, with the model typed
/// into it: the text to show and whether it worked.
pub fn test_connection(s: &Settings, id: &str, cancel: &Cancel) -> (String, bool) {
    test_connection_progress(s, id, cancel, &mut |_| {}, None)
}

pub(crate) fn test_connection_progress(
    s: &Settings, id: &str, cancel: &Cancel, progress: &mut dyn FnMut(String),
    approval: Option<&mut dyn FnMut(&std::path::Path) -> bool>,
) -> (String, bool) {
    if let Err(message) = s.validate_provider_fields(&s.provider_redactor()) {
        return (message, false);
    }
    let Some(conn) = s.conn(id) else { return ("This connection was removed.".into(), false) };
    // the model typed into the connection, even when it is hidden from the menu
    let mut only = s.clone();
    only.hidden_models.clear();
    only.default_connection = id.into();
    let provider = pick_provider(&only, Some(id)).filter(|p| p.conn_id() == id);
    let Some(provider) = provider else {
        let text = match conn.kind {
            Kind::Anthropic => "Fill in the address and the key first.",
            Kind::OpenAi => "Fill in the address and the model first.",
            Kind::Claude => "Turn on Claude on this computer first.",
        };
        return (s.redact(text), false);
    };
    let version = if conn.kind == Kind::Claude {
        match super::claude::ping(s, cancel, approval) {
            Ok((version, _)) => {
                let version = s.redact(&version);
                progress(s.redact(&format!("Found {version}. Asking {}…", provider.model)));
                Some(version)
            }
            Err(e) => return (s.redact(&e.message), false),
        }
    } else { None };
    match complete(s, &provider, TEST_SYSTEM, TEST_PROMPT, cancel, &mut |_| {}) {
        Ok(text) => {
            let said: String = s.redact(text.trim()).chars().take(40).collect();
            let said = if said.is_empty() { "nothing".to_string() } else { said };
            let result = match version {
                Some(v) => format!("Works: {v}, {} said “{said}”.", provider.model),
                None => format!("Works ({} said: {said}).", provider.model),
            };
            (s.redact(&result), true)
        }
        Err(e) => (e.message, false),
    }
}

/// The Models API list as the settings page keeps it: only `claude-` ids.
pub fn claude_only(list: Vec<ModelInfo>) -> Vec<ModelInfo> {
    list.into_iter().filter(|m| m.id.starts_with("claude-")).collect()
}

/// `Get models`: fetches the list over connection `id`'s form values (OpenAI-compatible,
/// Anthropic or Claude on this computer) and puts it into its `model_list` (the caller saves `s`):
/// the text to show and whether it worked.
pub fn refresh_models(s: &mut Settings, id: &str, cancel: &Cancel) -> (String, bool) {
    refresh_models_with_approval(s, id, cancel, None)
}

pub(crate) fn refresh_models_with_approval(
    s: &mut Settings, id: &str, cancel: &Cancel,
    approval: Option<&mut dyn FnMut(&std::path::Path) -> bool>,
) -> (String, bool) {
    let redactor = s.provider_redactor();
    if let Err(message) = s.validate_provider_fields(&redactor) {
        return (message, false);
    }
    let Some(conn) = s.conn(id).cloned() else {
        return (redactor.text("Fill in the address and the key first."), false);
    };
    let result = match conn.kind {
        Kind::OpenAi => {
            let base = trim_url(&conn.base_url);
            if base.is_empty() {
                return (redactor.text("Fill in the address first."), false);
            }
            if let Err(e) = key_check(&conn, &base) {
                return (redactor.text(&e.message), false);
            }
            super::openai::fetch_models_with_redaction(&base, &conn.key, &redactor, cancel).map_err(|e| {
                if e.kind == super::error::ErrorKind::Network {
                    format!("Can't reach {base}. Check the address and your connection.")
                } else if matches!(e.status, Some(401 | 403)) {
                    format!("The service refused the key ({}). Check the API key.", e.message)
                } else {
                    e.message
                }
            })
        }
        Kind::Anthropic => {
            let base = trim_url(&conn.base_url);
            if conn.key.trim().is_empty() || base.is_empty() {
                return (redactor.text("Fill in the address and the key first."), false);
            }
            if let Err(e) = key_check(&conn, &base) {
                return (redactor.text(&e.message), false);
            }
            anthropic::fetch_models_with_redaction(&base, &conn.key, &redactor, cancel)
                .map(claude_only)
                .map_err(|e| {
                    if e.kind == super::error::ErrorKind::Network {
                        format!("Can't reach {base}. Check the address and your connection.")
                    } else {
                        e.message
                    }
                })
        }
        Kind::Claude => super::claude::fetch_models(s, &redactor, cancel, approval).map_err(|e| e.message),
    };
    match result {
        Ok(list) => {
            if list.is_empty() {
                return (redactor.text("The list came back empty."), false);
            }
            let n = list.len();
            if let Some(c) = s.conn_mut(id) { c.model_list = list; }
            (redactor.text(&format!("{n} models.")), true)
        }
        Err(message) => (redactor.text(&message), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::fake::{FakeServer, Reply};
    use std::collections::HashMap;

    fn with_anthropic(key: &str) -> Slots {
        Slots { anthropic_key: key.into(), ..Slots::default() }
    }

    fn s(slots: Slots) -> Settings { Settings::from(slots) }

    /// The first connection of `kind` (the migrated slot).
    fn of(s: &Settings, kind: Kind) -> &Connection {
        s.connections.iter().find(|c| c.kind == kind).unwrap_or_else(|| panic!("no {} connection", kind.id()))
    }

    fn of_mut(s: &mut Settings, kind: Kind) -> &mut Connection {
        s.connections.iter_mut().find(|c| c.kind == kind).unwrap()
    }

    fn ids(list: &[Provider]) -> Vec<&str> {
        list.iter().map(|p| p.id.as_str()).collect()
    }

    #[test]
    fn defaults_are_the_extensions() {
        let s = Settings::default();
        assert!(s.connections.is_empty());
        assert!(s.lookups && s.memory && !s.hidden);
        assert_eq!((s.actions, s.effort.as_str(), s.translate_to.as_str()), (Actions::Ask, "", "English"));
        assert!(available_providers(&s).is_empty(), "nothing is usable out of the box");
        assert_eq!(pick_provider(&s, None), None);
        let a = Connection::new("anthropic", Kind::Anthropic);
        assert_eq!((a.base_url.as_str(), a.model.as_str()), ("https://api.anthropic.com/v1", "claude-haiku-5-5"));
        assert_eq!(Connection::new("claude", Kind::Claude).model, "claude-sonnet-5-5");
    }

    #[test]
    fn version_2_values_migrate_over_the_defaults() {
        let v = json!({
            "defaultProvider": "claude", "openaiBaseUrl": "http://localhost:11434/v1", "openaiModel": "qwen3:8b",
            "claudeLocal": true, "hiddenModels": ["claude:default", 5], "effort": "max", "actions": "auto",
            "lookups": false, "translateTo": "Deutsch", "anthropicModelList": [{"id": "claude-x-1", "name": "X 1"}, {"name": "no id"}],
            "openaiKey": "sk-in-the-file", "anthropicKey": "sk-ant-in-the-file",
            "instructions": 7, "unknown": "kept out"
        });
        let s = Settings::from_value(&v, &secrets(&[(OPENAI_SECRET, "sk-from-keystore")]));
        assert_eq!(s.default_connection, "claude");
        assert_eq!(s.connections.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["openai", "anthropic", "claude"]);
        let o = of(&s, Kind::OpenAi);
        assert_eq!((o.base_url.as_str(), o.preset.as_str(), o.name.as_str()), ("http://localhost:11434/v1", "ollama", "Ollama"));
        assert_eq!(o.key, "sk-from-keystore", "a key in the file is never used");
        assert_eq!(of(&s, Kind::Anthropic).key, "");
        assert!(of(&s, Kind::Claude).enabled);
        assert_eq!(s.hidden_models, ["claude:default"]);
        assert_eq!(of(&s, Kind::Anthropic).model_list, [ModelInfo { id: "claude-x-1".into(), name: "X 1".into() }]);
        assert_eq!((s.effort.as_str(), s.actions, s.lookups), ("max", Actions::Auto, false));
        assert_eq!(s.instructions, "", "a wrong type counts as missing");
        assert_eq!(of(&s, Kind::Anthropic).model, "claude-haiku-5-5");
        assert_eq!(Settings::from_value(&json!({"defaultProvider": "gemini", "actions": "sometimes"}), &|_| None).actions, Actions::Ask);
        // a round trip keeps everything, and the stored form has no key
        let back = Settings::from_value(&s.to_value(), &secrets(&[(OPENAI_SECRET, "sk-from-keystore")]));
        assert_eq!(back, s);
        let stored = s.to_value();
        assert!(!stored.to_string().contains("sk-"));
        assert!(!format!("{s:?}").contains("sk-from-keystore"));
    }

    #[test]
    fn version_2_migration_is_lossless_per_slot() {
        // nothing set up: no connection
        assert!(Settings::from_value(&json!({}), &|_| None).connections.is_empty());
        // an Anthropic key alone, Claude switched off but with a path
        let v = json!({"defaultProvider": "anthropic", "anthropicModel": "claude-opus-5-5", "claudePath": "C:/claude.exe",
            "claudeModel": "default", "hiddenModels": ["anthropic:claude-fable-5-1"]});
        let s = Settings::from_value(&v, &secrets(&[(ANTHROPIC_SECRET, r#"{"key":"k","origin":"https://api.anthropic.com"}"#)]));
        assert_eq!(s.default_connection, "anthropic");
        let a = of(&s, Kind::Anthropic);
        assert_eq!((a.key.as_str(), a.model.as_str(), a.slot().as_deref()), ("k", "claude-opus-5-5", Some(ANTHROPIC_SECRET)));
        let c = of(&s, Kind::Claude);
        assert!(!c.enabled);
        assert_eq!((c.path.as_str(), c.model.as_str()), ("C:/claude.exe", "default"));
        assert_eq!(pick_provider(&s, Some("anthropic")).unwrap().id, "anthropic:claude-opus-5-5");
        assert!(!ids(&available_providers(&s)).contains(&"anthropic:claude-fable-5-1"), "hidden models keep their ids");
        // a custom address keeps the kind's name
        let s = Settings::from_value(&json!({"openaiBaseUrl": "https://gateway.test/v1", "openaiModel": "m"}), &|_| None);
        assert_eq!((of(&s, Kind::OpenAi).preset.as_str(), of(&s, Kind::OpenAi).label()), (CUSTOM, "OpenAI-compatible"));
    }

    fn secrets(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |name: &str| m.get(name).cloned()
    }

    #[test]
    fn migration_from_the_earlier_openai_compatible_settings() {
        let old = json!({"provider": 0, "base": "http://localhost:11434/v1/", "model": "llama3", "lang": "Français",
            "showCleanSpam": false, "actions": 2, "instructions": "Be brief.", "prompts": "Dates: List the dates.\n# a note",
            "memory": false, "hidden": true, "renderMode": 2, "remoteImages": true});
        let s = Settings::load_from(&old, &secrets(&[(OLD_SECRET, r#"{"key":"sk-old"}"#)]));
        assert_eq!(s.default_connection, "openai");
        let o = of(&s, Kind::OpenAi);
        assert_eq!((o.base_url.as_str(), o.model.as_str(), o.key.as_str()), ("http://localhost:11434/v1", "llama3", "sk-old"));
        assert_eq!(s.connections.len(), 1, "no Anthropic connection");
        assert_eq!(s.actions, Actions::Auto);
        assert_eq!(s.translate_to, "Français");
        assert_eq!(s.instructions, "Be brief.");
        assert_eq!(s.prompts, "Dates: List the dates.\n# a note");
        assert!(!s.memory && s.hidden);
        assert_eq!(ids(&available_providers(&s)), ["openai"]);
        // an older bare key
        assert_eq!(of(&Settings::load_from(&old, &secrets(&[(OLD_SECRET, "sk-bare")])), Kind::OpenAi).key, "sk-bare");
    }

    #[test]
    fn migration_from_the_earlier_anthropic_settings() {
        let old = json!({"provider": 1, "base": "https://api.anthropic.com/v1", "model": "claude-opus-5-5", "actions": 0});
        let s = Settings::load_from(&old, &secrets(&[(OLD_SECRET, r#"{"key":" sk-ant-old "}"#)]));
        assert_eq!(s.default_connection, "anthropic");
        let a = of(&s, Kind::Anthropic);
        assert_eq!((a.model.as_str(), a.key.as_str()), ("claude-opus-5-5", "sk-ant-old"));
        assert!(s.connections.iter().all(|c| c.kind != Kind::OpenAi), "the other slot starts empty");
        assert_eq!(s.actions, Actions::Off);
        assert_eq!(pick_provider(&s, None).unwrap().id, "anthropic:claude-opus-5-5");
    }

    #[test]
    fn migration_leaves_an_untouched_openai_slot_empty() {
        // the earlier settings filled in api.openai.com for everyone; without a key it never worked
        for old in [json!({}), json!({"provider": 0, "base": "https://api.openai.com/v1", "model": "gpt-4o-mini", "renderMode": 1})] {
            let s = Settings::load_from(&old, &secrets(&[]));
            assert!(s.connections.is_empty());
            assert!(available_providers(&s).is_empty());
            assert_eq!((s.actions, s.translate_to.as_str(), s.memory), (Actions::Ask, "English", true));
        }
        // with a key it did
        let s = Settings::load_from(&json!({}), &secrets(&[(OLD_SECRET, "sk-x")]));
        let o = of(&s, Kind::OpenAi);
        assert_eq!((o.base_url.as_str(), o.model.as_str(), o.name.as_str()), ("https://api.openai.com/v1", "gpt-4o-mini", "OpenAI"));
        // an empty model meant the default one
        let s = Settings::load_from(&json!({"base": "http://h:1/v1", "model": ""}), &secrets(&[]));
        assert_eq!(of(&s, Kind::OpenAi).model, "gpt-4o-mini");
    }

    #[test]
    fn the_new_object_wins_over_the_earlier_settings() {
        let file = json!({"provider": 1, "model": "claude-opus-5-5", "assistant": {"version": 2, "defaultProvider": "openai", "openaiBaseUrl": "http://h/v1", "openaiModel": "m"}});
        let s = Settings::load_from(&file, &secrets(&[(OLD_SECRET, "sk-old"), (OPENAI_SECRET, r#"{"key":"sk-new"}"#), (ANTHROPIC_SECRET, r#"{"key":"sk-ant"}"#)]));
        assert_eq!(s.default_connection, "openai");
        assert_eq!((of(&s, Kind::OpenAi).key.as_str(), of(&s, Kind::Anthropic).key.as_str()), ("sk-new", "sk-ant"));
        assert_eq!(of(&s, Kind::Anthropic).model, DEFAULT_ANTHROPIC_MODEL);
    }

    #[test]
    fn connections_list_ids_presets_and_the_default() {
        let mut s = Settings::default();
        let first = s.add_named("openai", Kind::OpenAi, "openrouter").unwrap();
        assert_eq!(first, "openai");
        assert_eq!(s.default_connection, "openai", "the first connection is the default");
        let c = s.conn(&first).unwrap();
        assert_eq!((c.name.as_str(), c.base_url.as_str(), c.preset.as_str()), ("OpenRouter", "https://openrouter.ai/api/v1", "openrouter"));
        let second = s.add_named("c2", Kind::OpenAi, "ollama").unwrap();
        assert_eq!(second, "c2");
        assert_eq!(s.conn(&second).unwrap().base_url, "http://localhost:11434/v1");
        assert_eq!(s.add_named("claude", Kind::Claude, "").as_deref(), Some("claude"));
        assert_eq!(s.add_named("claude", Kind::Claude, ""), None, "at most one Claude on this computer");
        assert!(!s.set_kind(&second, Kind::Claude));
        // every preset fills its address; Custom keeps the one typed and a renamed connection keeps its name
        for p in PRESETS {
            s.set_preset(&second, p.id);
            let c = s.conn(&second).unwrap();
            assert_eq!(c.preset, p.id);
            if p.id != CUSTOM { assert_eq!((c.base_url.as_str(), c.name.as_str()), (p.base_url, p.label)); }
        }
        assert_eq!(s.conn(&second).unwrap().base_url, "https://api.mistral.ai/v1");
        s.conn_mut(&second).unwrap().name = "Work gateway".into();
        s.set_preset(&second, "groq");
        assert_eq!(s.conn(&second).unwrap().name, "Work gateway");
        // typing another address makes it Custom
        s.set_base_url(&second, "https://gateway.test/v1");
        assert_eq!(s.conn(&second).unwrap().preset, CUSTOM);
        assert_eq!(preset_for_url("https://api.groq.com/openai/v1/").id, "groq");
        // both OpenAI-compatible connections are in the menu, by name
        s.conn_mut(&first).unwrap().model = "a".into();
        s.conn_mut(&second).unwrap().model = "b".into();
        let list = available_providers(&s);
        assert_eq!(ids(&list)[..2], ["openai", "c2"]);
        assert_eq!(list[1].title.as_deref(), Some("Work gateway · b"));
        assert_eq!(pick_provider(&s, None).unwrap().id, "openai");
        s.default_connection = second.clone();
        assert_eq!(pick_provider(&s, None).unwrap().id, "c2");
        assert_eq!(pick_provider(&s, Some("openai")).unwrap().id, "openai", "the panel's choice wins");
        // removing the default moves the star to the first left, with its hidden models gone
        s.hidden_models = vec!["claude:default".into(), "c2:x".into()];
        s.remove_connection(&second);
        assert_eq!(s.default_connection, "openai");
        assert_eq!(s.hidden_models, ["claude:default"]);
        // ids from a file: invalid, duplicate and a second Claude are left out
        let v = json!({"connections": [{"id": "api", "type": "openai"}, {"id": "a", "type": "openai"}, {"id": "a", "type": "anthropic"},
            {"id": "Bad", "type": "openai"}, {"id": "x", "type": "gemini"}, {"id": "claude", "type": "claude"}, {"id": "c3", "type": "claude"}]});
        assert_eq!(Settings::from_value(&v, &|_| None).connections.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["a", "claude"]);
        assert!(is_key_slot("ai-c2-key") && is_key_slot(OPENAI_SECRET) && !is_key_slot(OLD_SECRET) && !is_key_slot("admin-key"));
    }

    #[test]
    fn save_and_load_through_the_file_and_the_test_keystore() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        let old = json!({"provider": 0, "base": "http://old/v1", "model": "m", "renderMode": 2});
        std::fs::create_dir_all(crate::config_dir()).unwrap();
        std::fs::write(path(), old.to_string()).unwrap();
        let mut s = Settings::load();
        s.set_key("openai", "sk-stored-openai");
        s.add_named("anthropic", Kind::Anthropic, "").unwrap();
        s.set_key("anthropic", "  sk-stored-ant-saved  ");
        s.add_named("claude", Kind::Claude, "").unwrap();
        s.save().unwrap();
        let file: Value = serde_json::from_str(&std::fs::read_to_string(path()).unwrap()).unwrap();
        assert_eq!(file["renderMode"], 2, "the earlier entries are kept");
        assert_eq!(file["assistant"]["connections"][2]["type"], "claude");
        assert!(!file.to_string().contains("sk-"), "no key in the file");
        assert_eq!(crate::secrets::get(OPENAI_SECRET).as_deref(), Some(r#"{"key":"sk-stored-openai","origin":"http://old"}"#));
        let back = Settings::load();
        assert_eq!(of(&back, Kind::Anthropic).key, "sk-stored-ant-saved");
        assert!(of(&back, Kind::Claude).enabled);
        // the earlier settings page saving again keeps the new object
        crate::ai::Config::load().save();
        assert!(of(&Settings::load(), Kind::Claude).enabled);
        // a blank key removes its entry
        s.set_key("openai", " ");
        s.save().unwrap();
        assert_eq!(crate::secrets::get(OPENAI_SECRET), None);
        // a damaged file is not replaced
        std::fs::write(path(), "{not json").unwrap();
        assert!(s.save().is_err());
        assert_eq!(std::fs::read_to_string(path()).unwrap(), "{not json");
        let _ = std::fs::remove_file(path());
        crate::secrets::delete(ANTHROPIC_SECRET);
    }

    #[test]
    fn a_save_after_the_migration_leaves_the_legacy_key_slots_alone() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        // key sync brought a legacy slot; Assistant sync is paused so no local connection names it
        write_file(&json!({"assistant": {"version": 3, "connections": [
            {"id": "c2", "type": "openai", "name": "Two", "baseUrl": "https://two.example.test/v1"}],
            "defaultConnection": "c2"}})).unwrap();
        assert!(write_entry(ANTHROPIC_SECRET, "sk-synced-ant", "https://api.anthropic.com"));
        let mut s = Settings::load();
        s.set_key("c2", "sk-two");
        s.save().unwrap();
        assert!(crate::secrets::get(ANTHROPIC_SECRET).is_some(), "the synced key survives a save");
        assert!(crate::secrets::get(&secret_name("c2")).is_some());
        // a device with no assistant object at all (key sync only) keeps them too
        clean_store();
        assert!(write_entry(ANTHROPIC_SECRET, "sk-synced-ant", "https://api.anthropic.com"));
        let mut s = Settings::load();
        s.add_named("c3", Kind::OpenAi, CUSTOM).unwrap();
        s.save().unwrap();
        assert!(crate::secrets::get(ANTHROPIC_SECRET).is_some(), "no object yet is not a migration");
        // the migration itself still removes a legacy slot nothing uses: a version 2 object
        // with only an Anthropic key (default address and model)
        clean_store();
        write_file(&json!({"assistant": {"version": 2}})).unwrap();
        assert!(write_entry(ANTHROPIC_SECRET, "sk-ant", "https://api.anthropic.com"));
        let mut s = Settings::load();
        s.remove_connection("anthropic");
        s.save().unwrap();
        assert_eq!(crate::secrets::get(ANTHROPIC_SECRET), None);
        clean_store();
    }

    #[test]
    fn each_connection_has_its_own_key_entry_and_removing_it_deletes_the_key() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        // a version 2 object with an entry this build does not know
        write_file(&json!({"other": 1, "assistant": {"version": 2, "openaiBaseUrl": "https://one.example.test/v1", "openaiModel": "m", "future": {"x": 1}}})).unwrap();
        assert!(write_entry(OPENAI_SECRET, "sk-stored-one", "https://one.example.test"));
        let mut s = Settings::load();
        let two = s.add_named("c2", Kind::OpenAi, CUSTOM).unwrap();
        s.set_base_url(&two, "https://two.example.test/v1");
        s.set_key(&two, "sk-stored-two");
        s.save().unwrap();
        let file = read_file().unwrap();
        assert_eq!((file["other"].clone(), file["assistant"]["future"].clone()), (json!(1), json!({"x": 1})), "unknown entries are kept");
        assert!(file["assistant"].get("openaiBaseUrl").is_none(), "the version 2 fields are replaced");
        assert_eq!(origin_in_store(OPENAI_SECRET).as_deref(), Some("https://one.example.test"), "the migrated key keeps its entry and origin");
        assert_eq!(origin_in_store(&secret_name(&two)).as_deref(), Some("https://two.example.test"));
        let loaded = Settings::load();
        assert_eq!(loaded.conn(&two).unwrap().key, "sk-stored-two");
        assert!(key_check(loaded.conn("openai").unwrap(), "https://two.example.test/v1").is_err(), "a key goes only to its own origin");
        // the redactor knows every connection's key
        assert!(!loaded.redact("sk-stored-one sk-stored-two").contains("sk-stored"));
        let mut s = loaded;
        s.remove_connection("openai");
        s.save().unwrap();
        assert_eq!(crate::secrets::get(OPENAI_SECRET), None);
        assert!(crate::secrets::get(&secret_name(&two)).is_some());
        let mut s = Settings::load();
        assert!(s.set_kind(&two, Kind::Claude));
        s.save().unwrap();
        assert_eq!(crate::secrets::get(&secret_name(&two)), None, "a connection that no longer has a key loses its entry");
        clean_store();
    }

    #[test]
    fn none_of_the_assistant_settings_sync() {
        for f in FIELDS {
            assert!(!crate::settings_sync::is_synced(&row_key(f)), "{f}");
        }
        // the earlier page's rows too
        for k in ["ai.provider", "ai.base", "ai.key", "ai.model", "ai.actions", "ai.instructions", "ai.prompts", "ai.memory", "ai.lang", "ai.visible"] {
            assert!(!crate::settings_sync::is_synced(k), "{k}");
        }
    }

    #[test]
    fn assistant_rail_uses_saved_key_presence_and_respects_hidden() {
        use crate::secrets::{self, testkit::Fake};
        let store = Fake::default();
        let key_exists = |slot: &str| secrets::contains(&store, "default", slot);
        let mut file = json!({"assistant": {}});
        assert!(!configured_from(&file, key_exists));
        let name = secrets::target("default", ANTHROPIC_SECRET);
        store.new.borrow_mut().insert(name.clone(), "unbound fixture".into());
        assert!(configured_from(&file, key_exists));
        assert_eq!(store.new.borrow().get(&name).map(String::as_str), Some("unbound fixture"));
        file["assistant"]["hidden"] = json!(true);
        assert!(!configured_from(&file, |_| panic!("hidden settings queried the store")));
        store.new.borrow_mut().remove(&name);
        assert!(!configured_from(&json!({"assistant": {}}), key_exists));

        store.old.borrow_mut().insert(OLD_SECRET.into(), "legacy fixture".into());
        assert!(configured_from(&json!({}), key_exists));
        assert!(store.new.borrow().is_empty());
        assert_eq!(store.old.borrow().get(OLD_SECRET).map(String::as_str), Some("legacy fixture"));
    }

    #[test]
    fn keyless_openai_compatible_slots_follow_the_picker_on_lan_hostnames() {
        let none = |_: &str| false;
        let mut settings = s(Slots { openai_base_url: "http://ollama.lan:11434/v1".into(), openai_model: "qwen".into(), ..Slots::default() });
        assert!(configured_from(&json!({"assistant": settings.to_value()}), |_| panic!("keyless slot queried the store")));
        assert_eq!(pick_provider(&settings, None).unwrap().kind, Kind::OpenAi);
        of_mut(&mut settings, Kind::OpenAi).model.clear();
        assert!(!configured_from(&json!({"assistant": settings.to_value()}), none));
        assert!(pick_provider(&settings, None).is_none());
    }

    #[test]
    fn assistant_rail_accepts_a_configured_claude_executable() {
        let scratch = crate::assistant::claude::TestScratch::new();
        let mut claude = s(Slots {
            claude_local: true,
            claude_path: scratch.fake_cli().to_string_lossy().into_owned(),
            ..Slots::default()
        });
        assert!(configured_from(&json!({"assistant": claude.to_value()}), |_| false));
        of_mut(&mut claude, Kind::Claude).path.clear();
        assert!(!configured_from(&json!({"assistant": claude.to_value()}), |_| false));
    }

    #[test]
    fn providers_per_slot() {
        let st = s(Slots { openai_base_url: "http://localhost:11434/v1/".into(), openai_model: " qwen3 ".into(), ..Slots::default() });
        let list = available_providers(&st);
        assert_eq!(list, [Provider { id: "openai".into(), kind: Kind::OpenAi, label: "OpenAI-compatible", title: Some("Ollama · qwen3".into()), model: "qwen3".into(), base_url: "http://localhost:11434/v1".into() }]);
        // an address without a model, a model without an address: not usable
        assert!(available_providers(&s(Slots { openai_base_url: "http://h/v1".into(), ..Slots::default() })).is_empty());
        assert!(available_providers(&s(Slots { openai_model: "m".into(), ..Slots::default() })).is_empty());
        // Anthropic needs a key, then lists every built-in model
        assert!(available_providers(&s(with_anthropic(" "))).is_empty());
        let a = available_providers(&s(with_anthropic("k")));
        assert_eq!(ids(&a), ["anthropic:claude-opus-5-5", "anthropic:claude-sonnet-5-5", "anthropic:claude-haiku-5-5", "anthropic:claude-fable-5-1"]);
        assert_eq!(a[0].title.as_deref(), Some("Anthropic · Opus 5.5"));
        assert_eq!(a[0].base_url, DEFAULT_ANTHROPIC_URL);
        // all three at once, in menu order
        let all = s(Slots { openai_base_url: "http://h/v1".into(), openai_model: "m".into(), anthropic_key: "k".into(), claude_local: true, ..Slots::default() });
        let list = available_providers(&all);
        assert_eq!(list.len(), 1 + 4 + 6);
        assert_eq!(list[5].id, "claude:claude-fable-5-2");
        assert_eq!(list[10].title.as_deref(), Some("Claude · Claude Code default"));
        assert_eq!(list[10].base_url, "");
    }

    #[test]
    fn visible_models_and_hidden_ones() {
        // a chosen model not in the list goes first
        let st = s(Slots { anthropic_model: "claude-opus-4-6".into(), ..with_anthropic("k") });
        assert_eq!(available_providers(&st)[0].id, "anthropic:claude-opus-4-6");
        assert_eq!(available_providers(&st)[0].title.as_deref(), Some("Anthropic · Opus 4.6"));
        // hiding takes models out, the default included while another stays
        let st = s(Slots { hidden_models: vec!["anthropic:claude-haiku-5-5".into(), "anthropic:claude-fable-5-1".into()], ..with_anthropic("k") });
        assert_eq!(ids(&available_providers(&st)), ["anthropic:claude-opus-5-5", "anthropic:claude-sonnet-5-5"]);
        // everything hidden: just the default
        let all: Vec<String> = anthropic::CLAUDE_API_MODELS.iter().map(|(id, _)| hidden_key("anthropic", id)).collect();
        let st = s(Slots { hidden_models: all, ..with_anthropic("k") });
        assert_eq!(ids(&available_providers(&st)), ["anthropic:claude-haiku-5-5"]);
        // a fetched list replaces the built-in one and names the models
        let st = s(Slots { anthropic_model_list: vec![ModelInfo { id: "claude-haiku-5-5".into(), name: "Claude Haiku 5.5".into() }, ModelInfo { id: "claude-mythos-5".into(), name: "Claude Mythos 5".into() }], ..with_anthropic("k") });
        let list = available_providers(&st);
        assert_eq!(ids(&list), ["anthropic:claude-haiku-5-5", "anthropic:claude-mythos-5"]);
        assert_eq!(list[1].title.as_deref(), Some("Anthropic · Claude Mythos 5"));
        // an empty chosen model is the default
        let st = s(Slots { claude_local: true, claude_model: " ".into(), hidden_models: CLAUDE_MODELS.iter().map(|(id, _)| hidden_key("claude", id)).collect(), ..Slots::default() });
        assert_eq!(ids(&available_providers(&st)), ["claude:claude-sonnet-5-5"]);
    }

    #[test]
    fn the_pick() {
        let all = Slots { openai_base_url: "http://h/v1".into(), openai_model: "m".into(), anthropic_key: "k".into(), claude_local: true, ..Slots::default() };
        let pick = |st: &Slots, p: Option<&str>| pick_provider(&s(st.clone()), p).map(|p| p.id);
        // the menu id itself
        assert_eq!(pick(&all, Some("claude:claude-opus-5-5")).as_deref(), Some("claude:claude-opus-5-5"));
        // nothing preferred: the default connection (OpenAI-compatible)
        assert_eq!(pick(&all, None).as_deref(), Some("openai"));
        assert_eq!(pick(&all, Some("")).as_deref(), Some("openai"));
        // default Anthropic: its default model, not the first of the list
        let a = Slots { default_provider: Kind::Anthropic, ..all.clone() };
        assert_eq!(pick(&a, None).as_deref(), Some("anthropic:claude-haiku-5-5"));
        // the one old-value rule: a bare "anthropic" maps to the default Anthropic model
        assert_eq!(pick(&a, Some("anthropic")).as_deref(), Some("anthropic:claude-haiku-5-5"));
        // ... which is the default connection's model: with another default it is the first
        assert_eq!(pick(&all, Some("anthropic")).as_deref(), Some("anthropic:claude-opus-5-5"));
        // a hidden or unknown model of a connection: its default, else its first
        assert_eq!(pick(&a, Some("anthropic:claude-gone")).as_deref(), Some("anthropic:claude-haiku-5-5"));
        assert_eq!(pick(&all, Some("claude:old-model")).as_deref(), Some("claude:claude-fable-5-2"));
        let c = Slots { default_provider: Kind::Claude, ..all.clone() };
        assert_eq!(pick(&c, Some("claude:old-model")).as_deref(), Some("claude:claude-sonnet-5-5"));
        // a preferred connection that is not usable: the default
        let no_claude = Slots { claude_local: false, ..a.clone() };
        assert_eq!(pick(&no_claude, Some("claude:claude-opus-5-5")).as_deref(), Some("anthropic:claude-haiku-5-5"));
        // the default not usable: the first entry
        let only_claude = Slots { default_provider: Kind::Anthropic, claude_local: true, ..Slots::default() };
        assert_eq!(pick(&only_claude, None).as_deref(), Some("claude:claude-fable-5-2"));
        // default model hidden: another model of the default connection
        let hidden = Slots { hidden_models: vec!["anthropic:claude-haiku-5-5".into()], ..a.clone() };
        assert_eq!(pick(&hidden, None).as_deref(), Some("anthropic:claude-opus-5-5"));
    }

    #[test]
    fn saved_prompts_rules() {
        let st = Settings { prompts: "Key dates: List every date.\r\n: no name\nno colon\nName:\n  Sum up : Summarise: briefly \n# Note: kept".into(), ..Settings::default() };
        assert_eq!(
            saved_prompts(&st),
            [("Key dates".into(), "List every date.".into()), ("Sum up".into(), "Summarise: briefly".into()), ("# Note".into(), "kept".into())]
        );
    }

    #[test]
    fn claude_model_names() {
        assert_eq!(claude_model_name("default"), "Claude Code default");
        assert_eq!(claude_model_name("opus"), "opus");
    }

    #[test]
    fn connection_test_texts() {
        let mut st = Settings::default();
        st.add_named("openai", Kind::OpenAi, CUSTOM);
        st.add_named("anthropic", Kind::Anthropic, "");
        assert_eq!(test_connection(&st, "openai", &Cancel::new()), ("Fill in the address and the model first.".into(), false));
        assert_eq!(test_connection(&st, "anthropic", &Cancel::new()), ("Fill in the address and the key first.".into(), false));
        assert_eq!(test_connection(&st, "gone", &Cancel::new()).1, false);
        let answer = "data: {\"choices\":[{\"delta\":{\"content\":\"  OK, this connection works fine and the answer is long.  \"}}]}\n\ndata: [DONE]\n\n";
        let server = FakeServer::start(vec![Reply::stream(200, vec![answer.as_bytes().to_vec()]), Reply::stream(200, vec![b"data: [DONE]\n\n".to_vec()]), Reply::json(401, r#"{"error":{"message":"bad key"}}"#)]);
        let st = s(Slots { openai_base_url: format!("{}/v1", server.base), openai_model: "m1".into(), ..Slots::default() });
        assert_eq!(test_connection(&st, "openai", &Cancel::new()), ("Works (m1 said: OK, this connection works fine and the a).".into(), true));
        assert_eq!(server.requests()[0].header("authorization"), None, "the Settings test also accepts a keyless service");
        let body: Value = serde_json::from_str(&server.requests()[0].body).unwrap();
        assert_eq!(body["messages"], json!([{"role": "system", "content": TEST_SYSTEM}, {"role": "user", "content": TEST_PROMPT}]));
        assert!(body.get("tools").is_none());
        assert_eq!(test_connection(&st, "openai", &Cancel::new()), ("Works (m1 said: nothing).".into(), true));
        assert_eq!(test_connection(&st, "openai", &Cancel::new()), ("401: bad key".into(), false));
    }

    #[test]
    fn the_anthropic_test_uses_the_effort_and_the_typed_model() {
        let ok = "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"OK\"}}\n\n";
        let server = FakeServer::start(vec![Reply::stream(200, vec![ok.as_bytes().to_vec()]), Reply::stream(200, vec![ok.as_bytes().to_vec()])]);
        let mut st = s(Slots { anthropic_base_url: format!("{}/v1", server.base), anthropic_model: "claude-sonnet-5-5".into(), effort: "low".into(),
            hidden_models: vec!["anthropic:claude-sonnet-5-5".into()], ..with_anthropic("sk-ant-test") });
        assert_eq!(available_providers(&st)[0].model, "claude-opus-5-5");
        assert_eq!(test_connection(&st, "anthropic", &Cancel::new()), ("Works (claude-sonnet-5-5 said: OK).".into(), true));
        let req = &server.requests()[0];
        assert_eq!(req.header("x-api-key").as_deref(), Some("sk-ant-test"));
        let body: Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(body["output_config"], json!({"effort": "low"}));
        assert_eq!(body["model"], "claude-sonnet-5-5");
        of_mut(&mut st, Kind::Anthropic).model = "claude-opus-5-5".into();
        assert_eq!(test_connection(&st, "anthropic", &Cancel::new()), ("Works (claude-opus-5-5 said: OK).".into(), true));
        let body: Value = serde_json::from_str(&server.requests()[1].body).unwrap();
        assert_eq!(body["model"], "claude-opus-5-5");
    }

    #[test]
    fn a_stored_key_goes_only_to_the_origin_it_was_saved_for() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        let home = FakeServer::start(vec![answer()]);
        let elsewhere = FakeServer::start(vec![answer()]);
        let mut st = s(Slots { openai_base_url: format!("{}/v1", home.base), openai_model: "m".into(), openai_key: "sk-stored-bound".into(), ..Slots::default() });
        st.save().unwrap();
        let stored: Value = serde_json::from_str(&crate::secrets::get(OPENAI_SECRET).unwrap()).unwrap();
        assert_eq!(stored["origin"], home.base.as_str());
        assert!(test_connection(&Settings::load(), "openai", &Cancel::new()).1);
        // an imported settings file points the connection elsewhere: the stored key is not sent
        let mut file = read_file().unwrap();
        file["assistant"]["connections"][0]["baseUrl"] = json!(format!("{}/v1", elsewhere.base));
        write_file(&file).unwrap();
        let mut moved = Settings::load();
        let (text, ok) = test_connection(&moved, "openai", &Cancel::new());
        assert!(!ok);
        assert_eq!(text, refusal("OpenAI-compatible", &home.base, &elsewhere.base));
        assert!(elsewhere.requests().is_empty());
        // saving without typing the key again keeps it bound to the old origin
        moved.save().unwrap();
        assert!(test_connection(&Settings::load(), "openai", &Cancel::new()).0.starts_with("The OpenAI-compatible API key was saved for"));
        assert!(elsewhere.requests().is_empty());
        // typing it again binds it to the new address
        let mut retyped = Settings::load();
        retyped.set_key("openai", "sk-stored-retyped2");
        let c = retyped.conn("openai").unwrap();
        assert!(key_check(c, &c.base_url).is_ok(), "a typed key is not bound yet");
        retyped.save().unwrap();
        assert_eq!(test_connection(&Settings::load(), "openai", &Cancel::new()), ("Works (m said: OK).".into(), true));
        assert_eq!(elsewhere.requests()[0].header("authorization").as_deref(), Some("Bearer sk-stored-retyped2"));
        // back on the first address it is refused; another path on the same origin is fine
        let back = Settings::load();
        assert!(key_check(back.conn("openai").unwrap(), &format!("{}/v1", home.base)).is_err());
        assert!(key_check(back.conn("openai").unwrap(), &format!("{}/other/v1", elsewhere.base)).is_ok());
        assert_eq!(home.requests().len(), 1);
        let _ = std::fs::remove_file(path());
        crate::secrets::delete(OPENAI_SECRET);
    }

    // Keys a test stores start with `sk-stored-`, and every test that stores one or reaches
    // `key_check` with one holds `TEST_FILES`: the test keystore is shared, and a stored key is
    // refused for any other origin. Tests without the lock use other keys.

    /// Under `TEST_FILES`: no settings file and none of the key entries.
    fn clean_store() {
        let _ = std::fs::remove_file(path());
        for name in [OLD_SECRET, OPENAI_SECRET, ANTHROPIC_SECRET, "ai-c2-key", "ai-c3-key", "ai-claude-key"] {
            crate::secrets::delete(name);
        }
    }

    #[test]
    fn changing_panel_effort_migrates_the_legacy_anthropic_key_before_creating_the_object() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        let mut file = json!({"provider": 1, "base": "https://gateway.example.test"});
        assert!(write_entry(OLD_SECRET, "sk-stored-effort", "https://approved.example.test"));
        write_file(&file).unwrap();
        let mut panel = Settings::load_from(&file, &crate::secrets::get);
        panel.save_effort("high").unwrap();
        assert_eq!(panel.effort, "high");
        file = read_file().unwrap();
        let settings = Settings::load_from(&file, &crate::secrets::get);
        assert_eq!(settings.default_connection, "anthropic");
        assert_eq!(of(&settings, Kind::Anthropic).key, "sk-stored-effort");
        assert_eq!(settings.effort, "high");
        assert_eq!(origin_in_store(ANTHROPIC_SECRET).as_deref(), Some("https://approved.example.test"));
        assert!(key_check(of(&settings, Kind::Anthropic), "https://gateway.example.test").is_err());
        clean_store();
    }

    fn origin_in_store(name: &str) -> Option<String> {
        read_entry(name).and_then(|(_, o)| o)
    }

    fn refusal(label: &str, from: &str, to: &str) -> String {
        format!("The {label} API key was saved for {from}, but the address is now {to}. If you did not change it (an import can), set it back to {from}. To use {to}, clear the key and enter it again.")
    }

    fn answer() -> Reply {
        Reply::stream(200, vec![b"data: {\"choices\":[{\"delta\":{\"content\":\"OK\"}}]}\n\ndata: [DONE]\n\n".to_vec()])
    }

    #[test]
    fn first_save_and_a_panel_effort_edit_both_migrate_the_legacy_anthropic_slot() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let server = FakeServer::start(vec![]);
        let base = format!("{}/v1", server.base);
        for effort_edit in [false, true] {
            clean_store();
            write_file(&json!({"provider": 1, "base": base, "model": "claude-fixture", "instructions": "Use short sentences."})).unwrap();
            assert!(save_old_key("migration-credential-23614", &base));
            let saved = if effort_edit {
                update_v2_settings(|s| s.effort = "high".into()).unwrap()
            } else {
                let mut form = Settings::load();
                form.effort = "low".into();
                form.save().unwrap();
                form
            };
            assert_eq!(saved.default_connection, "anthropic");
            assert_eq!(of(&saved, Kind::Anthropic).model, "claude-fixture");
            assert_eq!(saved.instructions, "Use short sentences.");
            assert_eq!(saved.effort, if effort_edit { "high" } else { "low" });
            assert_eq!(origin_in_store(ANTHROPIC_SECRET).as_deref(), Some(server.base.as_str()));
            assert_eq!(Settings::load(), saved);
            crate::secrets::delete(OLD_SECRET);
            assert_eq!(of(&Settings::load(), Kind::Anthropic).key, "migration-credential-23614");
            assert!(key_check(of(&Settings::load(), Kind::Anthropic), &base).is_ok());
            assert!(!read_file().unwrap().to_string().contains("migration-credential-23614"));
        }
        clean_store();
    }

    #[test]
    fn model_refresh_drops_ids_with_full_keys_and_redacts_names_before_display_or_backup() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        let openai_key = "zZ";
        let anthropic_key = "AnthropicKeyFixture-62819";
        let prefix = &anthropic_key[..16];
        let page = json!({
            "has_more": true, "last_id": format!("cursor-{openai_key}"),
            "data": [
                {"id": "claude-plain", "display_name": "Plain"},
                {"id": format!("claude-{openai_key}"), "display_name": "Bad short ID"},
                {"id": format!("claude-{anthropic_key}"), "display_name": "Bad long ID"},
                {"id": format!("claude-{prefix}"), "display_name": format!("Echo {prefix}")},
                {"id": "claude-other", "display_name": format!("Echo {openai_key} and {anthropic_key}")}
            ]
        });
        let auth = format!("{} {prefix} {openai_key}", "x".repeat(189));
        let server = FakeServer::start(vec![
            Reply::json(200, &page.to_string()),
            Reply::json(401, &auth),
        ]);
        let mut form = Settings::default();
        form.add_named("openai", Kind::OpenAi, CUSTOM);
        form.set_base_url("openai", &format!("{}/v1", server.base));
        form.set_key("openai", openai_key);
        form.add_named("anthropic", Kind::Anthropic, "");
        form.set_base_url("anthropic", &format!("{}/v1", server.base));
        form.set_key("anthropic", anthropic_key);
        form.save().unwrap();
        assert!(refresh_models(&mut form, "anthropic", &Cancel::new()).1);
        let list = &form.conn("anthropic").unwrap().model_list;
        assert_eq!(list.iter().map(|m| m.id.clone()).collect::<Vec<_>>(),
            ["claude-plain".into(), format!("claude-{prefix}"), "claude-other".into()]);
        assert_eq!(list[1].name, format!("Echo {prefix}"));
        assert_eq!(list[2].name, "Echo ••• and •••");
        assert_eq!(server.requests().len(), 1);
        form.save_model_menu().unwrap();
        let error = refresh_models(&mut form, "anthropic", &Cancel::new()).0;
        assert!(!error.contains("Anthr") && !error.contains(openai_key) && error.contains("•••"));

        // Also prove backups and the form handle a list written by an older build.
        let mut poisoned = read_file().unwrap();
        poisoned["assistant"]["connections"][1]["modelList"].as_array_mut().unwrap().extend([
            json!({"id": "claude-stale", "name": format!("Echo {openai_key}")}),
            json!({"id": format!("claude-stale-{openai_key}"), "name": "Old ID"}),
        ]);
        std::fs::write(path(), poisoned.to_string()).unwrap();
        let export = crate::settings::Settings::load().export().to_string();
        assert!(!export.contains(openai_key) && !export.contains(anthropic_key) && export.contains("claude-stale"));
        let reloaded = Settings::load();
        let list = &reloaded.conn("anthropic").unwrap().model_list;
        assert_eq!(list.len(), 4);
        assert_eq!(list[3].name, "Echo •••");
        clean_store();
    }

    #[test]
    fn connection_test_redacts_before_cutting_the_answer_and_redacts_partial_errors() {
        let key = "TestConnectionFixture-2026";
        let other = "~";
        let echo = format!("{other}{}{key}", "A".repeat(33));
        let event = json!({"choices":[{"delta":{"content":echo}}]});
        let error_near_limit = json!({"error":{"message":format!("{}{}", "A".repeat(493), &key[..16])}});
        let server = FakeServer::start(vec![
            Reply::stream(200, vec![format!("data: {event}\n\ndata: [DONE]\n\n").into_bytes()]),
            Reply::json(401, &error_near_limit.to_string()),
            Reply::json(401, r#"{"error":{"message":"TestConn ~ denied"}}"#),
        ]);
        let mut form = s(Slots { openai_model: "test".into(), ..Slots::default() });
        form.set_base_url("openai", &format!("{}/v1", server.base));
        form.set_key("openai", key);
        form.add_named("anthropic", Kind::Anthropic, "");
        form.set_key("anthropic", other);
        let (message, ok) = test_connection(&form, "openai", &Cancel::new());
        assert!(ok && !message.contains("Test") && !message.contains(other) && message.contains("•••"), "{message}");
        assert_eq!(test_connection(&form, "openai", &Cancel::new()), (format!("401: {}•••", "A".repeat(493)), false));
        assert_eq!(test_connection(&form, "openai", &Cancel::new()), ("401: TestConn ••• denied".into(), false));
    }

    #[test]
    fn exports_scan_every_setting_and_final_writes_refuse_keys_anywhere() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        let key = "whole-settings-credential-8742";
        let clean = json!({"unrelated":{"keep":true}});
        write_file(&clean).unwrap();
        assert!(write_entry(OPENAI_SECRET, key, "https://example.test"));
        let bad = json!({"unrelated":{"nested":[{"text":format!("Uses {key}")}], (format!("dynamic-{key}")):true}});
        assert!(write_file(&bad).unwrap_err().contains("configured API key"));
        assert_eq!(read_file().unwrap(), clean);

        // Simulate data already written by older builds in both independent settings stores.
        std::fs::write(path(), bad.to_string()).unwrap();
        let prefs = json!({"custom":{"nested":[format!("Uses {key}")], (key):"value"}});
        let settings = crate::settings::Settings::with_prefs(prefs.as_object().unwrap().clone());
        let exported = settings.export();
        assert!(!exported.to_string().contains(key));
        assert_eq!(exported["settings"]["custom"]["nested"][0], "Uses [redacted key]");
        assert_eq!(exported["desktop"]["unrelated"]["nested"][0]["text"], "Uses [redacted key]");
        let mut form = Settings::load();
        assert!(form.save().unwrap_err().contains("configured API key"));
        clean_store();
    }

    #[test]
    fn provider_protocol_tokens_as_keys_fail_locally_before_the_request() {
        let server = FakeServer::start(vec![]);
        for key in ["messages", "role", "user", "text"] {
            let mut settings = s(Slots { openai_model: "fixture".into(), openai_base_url: server.base.clone(), ..Slots::default() });
            settings.set_key("openai", key);
            let provider = pick_provider(&settings, None).unwrap();
            let error = complete(&settings, &provider, "write", "draft", &Cancel::new(), &mut |_| {}).unwrap_err();
            assert_eq!(error.message, super::super::redact::Redactor::PROTOCOL_ERROR);
        }
        assert!(server.requests().is_empty());
    }

    #[test]
    fn configured_keys_are_refused_in_non_secret_fields_at_save_and_before_use() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        let server = FakeServer::start(vec![]);
        let credential = "synthetic-private-57049681";
        let mut clean = s(Slots { openai_model: "model".into(), openai_base_url: format!("{}/v1", server.base), claude_local: true, ..Slots::default() });
        clean.add_named("anthropic", Kind::Anthropic, "");
        clean.set_key("anthropic", credential);
        clean.save().unwrap();
        let original = read_file().unwrap();
        for field in ["model", "path", "escaped path", "name", "instructions", "prompt", "language", "cli"] {
            let mut form = clean.clone();
            let o = form.conn_mut("openai").unwrap();
            match field {
                "model" => o.model = format!("name/{credential}"),
                "path" => o.base_url = format!("{}/{credential}/v1", server.base),
                "escaped path" => o.base_url = format!("{}/{}/v1", server.base, credential.replacen('s', "%73", 1)),
                "name" => o.name = format!("My {credential}"),
                "instructions" => form.instructions = format!("Include {credential}"),
                "prompt" => form.prompts = format!("Saved: {credential}"),
                "language" => form.translate_to = credential.into(),
                "cli" => form.conn_mut("claude").unwrap().path = format!("C:/somewhere/{credential}/claude.exe"),
                _ => unreachable!(),
            }
            let error = form.save().unwrap_err();
            assert!(error.contains("configured API key") && !error.contains(credential), "{field}");
            assert_eq!(read_file().unwrap(), original);
            assert!(!test_connection(&form, "openai", &Cancel::new()).1);
        }
        let mut provider = pick_provider(&clean, None).unwrap();
        provider.model.push_str(credential);
        assert!(complete(&clean, &provider, "system", "prompt", &Cancel::new(), &mut |_| {}).is_err());
        assert!(server.requests().is_empty());
        clean_store();
    }

    #[test]
    fn chat_replay_and_writing_help_redact_every_providers_keys_in_request_bodies() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        let server = FakeServer::start(vec![answer(), answer()]);
        let (active, other, old) = ("synthetic-openai-469", "synthetic-anthropic-741", "synthetic-legacy-956");
        let mut settings = s(Slots { openai_model: "model".into(), openai_base_url: format!("{}/v1", server.base), ..Slots::default() });
        settings.set_key("openai", active);
        let second = settings.add_named("c2", Kind::OpenAi, CUSTOM).unwrap();
        settings.set_key(&second, other);
        assert!(crate::secrets::set(OLD_SECRET, old));
        let provider = pick_provider(&settings, None).unwrap();
        let history = [
            Entry::User { text: format!("quoted {active}") },
            Entry::Assistant(super::super::history::AssistantTurn {
                text: format!("replay {other}"), raw: super::super::history::Raw::OpenAi,
                tool_calls: vec![super::super::history::ToolCall { id: "c".into(), name: "test".into(),
                    args: json!({"argument": format!("called with {other}")}), invalid: false }],
            }),
            Entry::Tool { results: vec![super::super::history::ToolResult {
                id: "c".into(), name: "test".into(), content: format!("result {old}"), is_error: false,
            }] },
        ];
        chat(&settings, &provider, &format!("system {other}"), &history, &[], &Cancel::new(), &mut |_| {}).unwrap();
        complete(&settings, &provider, "write", &format!("draft {old} and {active}"), &Cancel::new(), &mut |_| {}).unwrap();
        for request in server.requests() {
            assert_eq!(request.header("authorization"), Some(format!("Bearer {active}")));
            assert!([active, other, old].iter().all(|key| !request.body.contains(key)));
            assert!(request.body.contains("[redacted key]"));
        }
        clean_store();
    }

    #[test]
    fn a_crafted_import_before_the_first_save_cannot_move_the_earlier_key() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        let home = FakeServer::start(vec![answer()]);
        let elsewhere = FakeServer::start(vec![answer(), answer()]);
        std::fs::create_dir_all(crate::config_dir()).unwrap();
        std::fs::write(path(), json!({"provider": 0, "base": format!("{}/v1", home.base), "model": "m"}).to_string()).unwrap();
        assert!(write_entry(OLD_SECRET, "sk-stored-old", &home.base));
        // Startup retains the verified origin from the older settings.
        let _ = crate::ai::Config::load();
        assert_eq!(origin_in_store(OLD_SECRET).as_deref(), Some(home.base.as_str()));
        // an imported earlier-style file points it elsewhere; the load after the import keeps the origin
        std::fs::write(path(), json!({"provider": 0, "base": format!("{}/v1", elsewhere.base), "model": "m"}).to_string()).unwrap();
        let _ = crate::ai::Config::load();
        assert_eq!(origin_in_store(OLD_SECRET).as_deref(), Some(home.base.as_str()));
        // the migration takes the key, never an origin from the file
        let mut moved = Settings::load();
        assert_eq!(of(&moved, Kind::OpenAi).key, "sk-stored-old");
        assert_eq!(test_connection(&moved, "openai", &Cancel::new()), (refusal("OpenAI-compatible", &home.base, &elsewhere.base), false));
        assert_eq!(
            check_old_key("sk-stored-old", &format!("{}/v1", elsewhere.base), Kind::OpenAi),
            Err(refusal("OpenAI-compatible", &home.base, &elsewhere.base))
        );
        // the earlier settings page saving it keeps the origin too
        crate::ai::Config::load().save();
        assert_eq!(origin_in_store(OLD_SECRET).as_deref(), Some(home.base.as_str()));
        // switching the provider in the import moves it to the Anthropic connection, refused the same way
        std::fs::write(path(), json!({"provider": 1, "base": format!("{}/v1", elsewhere.base)}).to_string()).unwrap();
        let st = Settings::load();
        let a = of(&st, Kind::Anthropic);
        assert_eq!(a.key, "sk-stored-old");
        assert_eq!(key_check(a, &a.base_url).unwrap_err().message, refusal("Anthropic", &home.base, &elsewhere.base));
        // the first save of the new settings carries the stored origin into the new entry
        std::fs::write(path(), json!({"provider": 0, "base": format!("{}/v1", elsewhere.base), "model": "m"}).to_string()).unwrap();
        moved.save().unwrap();
        assert_eq!(origin_in_store(OPENAI_SECRET).as_deref(), Some(home.base.as_str()));
        assert!(!test_connection(&Settings::load(), "openai", &Cancel::new()).1);
        assert!(elsewhere.requests().is_empty());
        // on its own address it still works
        let mut back = Settings::load();
        back.conn_mut("openai").unwrap().base_url = format!("{}/v1", home.base);
        assert_eq!(test_connection(&back, "openai", &Cancel::new()), ("Works (m said: OK).".into(), true));
        clean_store();
    }

    #[test]
    fn a_crafted_import_after_the_first_save_cannot_move_a_key() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        let (home, elsewhere) = ("https://home.example.test", "https://elsewhere.example.test");
        let mut st = s(Slots { openai_base_url: format!("{home}/v1"), openai_key: "sk-stored-first".into(), ..Slots::default() });
        st.save().unwrap();
        assert_eq!(origin_in_store(OPENAI_SECRET).as_deref(), Some(home));
        // an import with an "assistant" object pointing the connection elsewhere
        let mut file = read_file().unwrap();
        file["assistant"]["connections"][0]["baseUrl"] = json!(format!("{elsewhere}/v1"));
        write_file(&file).unwrap();
        assert_eq!(
            key_check(Settings::load().conn("openai").unwrap(), &format!("{elsewhere}/v1")).unwrap_err().message,
            refusal("OpenAI-compatible", home, elsewhere)
        );
        // an import of a version 2 object pointing the slot elsewhere
        write_file(&json!({"assistant": {"openaiBaseUrl": format!("{elsewhere}/v1")}})).unwrap();
        let o = Settings::load();
        let c = o.conn("openai").unwrap();
        assert_eq!(key_check(c, &c.base_url).unwrap_err().message, refusal("OpenAI-compatible", home, elsewhere));
        // an import without one: the migration of the earlier key, bound by the earlier page
        crate::secrets::delete(OPENAI_SECRET);
        assert!(save_old_key("sk-stored-earlier", &format!("{home}/v1")));
        write_file(&json!({"provider": 0, "base": format!("{elsewhere}/v1")})).unwrap();
        let st = Settings::load();
        let c = of(&st, Kind::OpenAi);
        assert_eq!(c.key, "sk-stored-earlier");
        assert_eq!(key_check(c, &c.base_url).unwrap_err().message, refusal("OpenAI-compatible", home, elsewhere));
        clean_store();
    }

    #[test]
    fn an_originless_slot_is_refused_until_the_key_is_reentered() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        let server = FakeServer::start(vec![answer()]);
        let base = format!("{}/v1", server.base);
        write_file(&json!({"assistant": {"openaiBaseUrl": base, "openaiModel": "m"}})).unwrap();
        assert!(crate::secrets::set(OPENAI_SECRET, "sk-stored-bare"));
        assert!(crate::secrets::set(ANTHROPIC_SECRET, r#"{"key":"sk-stored-ant"}"#));
        let mut settings = Settings::load();
        assert!(settings.key_needs_reentry("openai") && settings.key_needs_reentry("anthropic"));
        assert_eq!(origin_in_store(OPENAI_SECRET), None);
        assert_eq!(origin_in_store(ANTHROPIC_SECRET), None);
        assert!(refresh_models(&mut settings, "anthropic", &Cancel::new()).0.contains("Re-enter"));
        assert!(test_connection(&settings, "openai", &Cancel::new()).0.contains("Re-enter"));
        assert!(server.requests().is_empty());
        settings.set_key("openai", "sk-stored-bare");
        settings.save().unwrap();
        assert!(!Settings::load().key_needs_reentry("openai"));
        assert!(test_connection(&settings, "openai", &Cancel::new()).1);
        clean_store();
    }

    #[test]
    fn changing_the_form_address_requires_key_reentry_even_if_the_store_entry_disappears() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        let first = FakeServer::start(vec![]);
        let other = FakeServer::start(vec![answer()]);
        let mut form = s(Slots { openai_model: "m".into(), ..Slots::default() });
        form.set_base_url("openai", &format!("{}/v1", first.base));
        form.set_key("openai", "former-cached-key");
        form.save().unwrap();

        let mut stale = Settings::load();
        crate::secrets::delete(OPENAI_SECRET);
        let c = stale.conn("openai").unwrap();
        assert!(key_check(c, &c.base_url).is_err());
        stale.conn_mut("openai").unwrap().base_url = format!("{}/v1", other.base);
        assert!(!test_connection(&stale, "openai", &Cancel::new()).1);
        assert!(stale.save().is_err());
        assert!(other.requests().is_empty());
        assert!(crate::secrets::get(OPENAI_SECRET).is_none());

        form.set_base_url("openai", &format!("{}/v1", other.base));
        assert!(form.conn("openai").unwrap().key.is_empty());
        form.set_key("openai", "explicit-new-key");
        form.save().unwrap();
        assert_eq!(origin_in_store(OPENAI_SECRET).as_deref(), Some(other.base.as_str()));
        assert!(test_connection(&form, "openai", &Cancel::new()).1);
        assert_eq!(other.requests()[0].header("authorization").as_deref(), Some("Bearer explicit-new-key"));
        clean_store();
    }

    #[test]
    fn migrating_an_originless_legacy_key_keeps_it_unverified() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        let server = FakeServer::start(vec![]);
        write_file(&json!({"provider": 0, "base": format!("{}/v1", server.base), "model": "m"})).unwrap();
        assert!(crate::secrets::set(OLD_SECRET, r#"{"key":"sk-stored-legacy"}"#));
        let _ = crate::ai::Config::load();
        let mut settings = Settings::load();
        assert!(settings.key_needs_reentry("openai"));
        settings.save_effort("high").unwrap();
        let settings = Settings::load();
        assert!(settings.key_needs_reentry("openai"));
        assert!(origin_in_store(OPENAI_SECRET).unwrap_or_default().is_empty());
        assert_eq!(origin_in_store(OLD_SECRET), None);
        assert!(!test_connection(&settings, "openai", &Cancel::new()).1);
        assert!(server.requests().is_empty());
        clean_store();
    }

    #[test]
    fn the_keystore_decides_for_settings_built_anywhere() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        let (home, imported) = ("https://home.example.test", "https://imported.example.test");
        assert!(save_key(OPENAI_SECRET, "sk-stored-truth", &format!("{home}/v1")));
        // built from a value or the defaults, with the stored key and an imported address
        let mut st = Settings::from_value(&json!({"openaiBaseUrl": format!("{imported}/v1")}), &secrets(&[(OPENAI_SECRET, "sk-stored-truth")]));
        let c = st.conn("openai").unwrap();
        assert_eq!(key_check(c, &c.base_url).unwrap_err().message, refusal("OpenAI-compatible", home, imported));
        let d = s(Slots { openai_base_url: format!("{imported}/v1"), openai_key: " sk-stored-truth ".into(), ..Slots::default() });
        let c = d.conn("openai").unwrap();
        assert!(key_check(c, &c.base_url).is_err());
        // saving it keeps the old origin
        st.save().unwrap();
        assert_eq!(origin_in_store(OPENAI_SECRET).as_deref(), Some(home));
        let c = st.conn("openai").unwrap();
        assert!(key_check(c, &c.base_url).is_err());
        // an entry with no origin at all refuses every address
        assert!(crate::secrets::set(ANTHROPIC_SECRET, r#"{"key":"sk-stored-none","origin":""}"#));
        let a = s(with_anthropic("sk-stored-none"));
        assert_eq!(
            key_check(a.conn("anthropic").unwrap(), DEFAULT_ANTHROPIC_URL).unwrap_err().message,
            "Re-enter the Anthropic API key in Settings. The saved key has no verified address."
        );
        // only a key that differs from the stored one binds to the current address
        st.set_key("openai", "sk-stored-retyped");
        let c = st.conn("openai").unwrap();
        assert!(key_check(c, &c.base_url).is_ok(), "a typed key is not stored yet");
        st.save().unwrap();
        assert_eq!(origin_in_store(OPENAI_SECRET).as_deref(), Some(imported));
        assert!(key_check(st.conn("openai").unwrap(), &format!("{home}/v1")).is_err());
        // no key, nothing to refuse
        assert!(key_check(&Connection::new("openai", Kind::OpenAi), "http://any/v1").is_ok());
        clean_store();
    }

    #[test]
    fn the_model_list_keeps_only_claude_ids() {
        let mut st = s(with_anthropic(""));
        assert_eq!(refresh_models(&mut st, "anthropic", &Cancel::new()), ("Fill in the address and the key first.".into(), false));
        let page = |data: Value| Reply::json(200, &json!({"data": data, "has_more": false}).to_string());
        let server = FakeServer::start(vec![
            page(json!([{"id": "claude-opus-5-5", "display_name": "Claude Opus 5.5"}, {"id": "embed-1"}, {"id": "claude-haiku-5-5"}])),
            page(json!([{"id": "not-claude"}])),
        ]);
        let mut st = s(Slots { anthropic_base_url: format!("{}/v1/", server.base), ..with_anthropic("synthetic-list-credential") });
        assert_eq!(refresh_models(&mut st, "anthropic", &Cancel::new()), ("2 models.".into(), true));
        assert_eq!(st.conn("anthropic").unwrap().model_list, [ModelInfo { id: "claude-opus-5-5".into(), name: "Claude Opus 5.5".into() }, ModelInfo { id: "claude-haiku-5-5".into(), name: "Haiku 5.5".into() }]);
        let before = st.conn("anthropic").unwrap().model_list.clone();
        assert_eq!(refresh_models(&mut st, "anthropic", &Cancel::new()), ("The list came back empty.".into(), false));
        assert_eq!(st.conn("anthropic").unwrap().model_list, before, "an empty list keeps the one before");
    }

    #[test]
    fn sync_keeps_this_computers_claude_path_and_reads_version_2() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        write_file(&json!({"assistant": {"claudeLocal": true, "claudePath": "C:/here/claude.exe", "instructions": "a"}})).unwrap();
        let synced = sync_settings().unwrap();
        assert_eq!(synced["connections"][0]["type"], "claude");
        assert!(synced["connections"][0].get("path").is_none(), "the path is this computer's");
        let mut remote = synced["connections"].clone();
        remote[0]["model"] = json!("default");
        remote[0]["path"] = json!("D:/elsewhere/claude.exe");
        let applied = apply_sync_settings(&[("connections".into(), synced["connections"].clone(), remote)]).unwrap();
        assert_eq!(applied.len(), 1);
        let st = Settings::load();
        let c = st.conn("claude").unwrap();
        assert_eq!((c.model.as_str(), c.path.as_str()), ("default", "C:/here/claude.exe"));
        assert_eq!(st.instructions, "a");
        clean_store();
    }

    #[test]
    fn synced_connections_apply_by_id_around_an_edit_made_during_the_sync() {
        let c = |id: &str, name: &str| json!({"id": id, "type": "openai", "name": name});
        // the sync read ca, cb, cc; meanwhile this device renamed ca, removed cb and added cd
        let expected = json!([c("ca", "A"), c("cb", "B"), c("cc", "C")]);
        let local = json!([c("ca", "A here"), c("cc", "C"), c("cd", "D")]);
        // the merged list renames ca and cb, removes cc and adds ce
        let incoming = json!([c("ca", "A there"), c("cb", "B there"), c("ce", "E")]);
        let (list, applied) = connections_by_id(&local, &expected, &incoming);
        assert_eq!(list, json!([c("ca", "A here"), c("cd", "D"), c("ce", "E")]));
        // the connections kept here are recorded as read, so their edits go out next
        assert_eq!(applied, json!([c("ca", "A"), c("cb", "B"), c("ce", "E")]));
    }

    #[test]
    fn new_connections_get_random_ids_that_devices_do_not_share() {
        let (mut a, mut b) = (Settings::default(), Settings::default());
        let ids: Vec<String> = (0..20).map(|_| a.add_connection(Kind::OpenAi, CUSTOM).unwrap()).collect();
        let other = b.add_connection(Kind::OpenAi, CUSTOM).unwrap();
        for id in &ids {
            assert!(valid_id(id) && id.len() == 9 && id.starts_with('c'), "{id}");
            assert!(is_key_slot(&secret_name(id)));
        }
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), ids.len());
        assert!(!ids.contains(&other), "another device's first connection has its own id");
        assert_eq!(a.default_connection, ids[0]);
    }

    #[test]
    fn a_stale_form_keeps_connections_another_device_added() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        let mut first = s(Slots { openai_base_url: "https://one.example.test/v1".into(), openai_model: "m".into(), ..Slots::default() });
        first.add_named("c2", Kind::OpenAi, "groq");
        first.set_key("c2", "sk-stored-c2");
        first.save().unwrap();
        // the form is opened
        let base = Settings::load();
        let mut form = base.clone();
        // sync adds c3 with its key and a hidden model, behind the form's back
        let mut synced = Settings::load();
        synced.add_named("c3", Kind::Anthropic, "");
        synced.set_key("c3", "sk-stored-synced");
        synced.hidden_models.push("c3:claude-fable-5-1".into());
        synced.save().unwrap();
        // the user removes c2 and saves the stale form
        form.remove_connection("c2");
        form.instructions = "Edited.".into();
        form.save_since(&base).unwrap();
        let after = Settings::load();
        assert!(after.conn("c2").is_none());
        assert_eq!(crate::secrets::get(&secret_name("c2")), None, "the removed connection's key is deleted");
        assert_eq!(after.conn("c3").unwrap().key, "sk-stored-synced", "the connection the form never saw stays");
        assert!(crate::secrets::get(&secret_name("c3")).is_some());
        assert!(after.hidden_models.contains(&"c3:claude-fable-5-1".to_string()));
        assert_eq!(after.instructions, "Edited.");
        assert_eq!(form, after, "the form now shows it");
        crate::secrets::delete(&secret_name("c3"));
        clean_store();
    }

    #[test]
    fn a_stale_form_does_not_clobber_a_key_sync_brought_or_changed() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        let mut first = s(Slots { openai_base_url: "https://one.example.test/v1".into(), openai_model: "m".into(), ..Slots::default() });
        first.add_named("c2", Kind::OpenAi, "groq");
        first.add_named("c4", Kind::OpenAi, "groq");
        first.set_key("c4", "sk-stored-c4-old");
        first.save().unwrap();
        // the form is opened: c2 has no key yet, c4 the old one
        let base = Settings::load();
        let mut form = base.clone();
        // sync brings c2's key and changes c4's behind the form's back
        let mut synced = Settings::load();
        synced.set_key("c2", "sk-stored-synced-c2");
        synced.set_key("c4", "sk-stored-synced-c4");
        synced.save().unwrap();
        // the user edits something else and saves the stale form
        form.instructions = "Edited.".into();
        form.save_since(&base).unwrap();
        let after = Settings::load();
        assert_eq!(after.conn("c2").unwrap().key, "sk-stored-synced-c2", "a blank stale key is not saved");
        assert_eq!(after.conn("c4").unwrap().key, "sk-stored-synced-c4", "an old stale key is not saved");
        assert_eq!(after.instructions, "Edited.");
        // a key the user clears in the form is still removed
        let base = Settings::load();
        let mut form = base.clone();
        form.set_key("c4", "");
        form.save_since(&base).unwrap();
        assert_eq!(crate::secrets::get(&secret_name("c4")), None, "an explicit clear deletes the key");
        assert_eq!(Settings::load().conn("c2").unwrap().key, "sk-stored-synced-c2");
        crate::secrets::delete(&secret_name("c2"));
        clean_store();
    }

    #[test]
    fn tests_never_discover_the_installed_claude() {
        let st = s(Slots { claude_local: true, ..Slots::default() });
        let p = pick_provider(&st, None).unwrap();
        let error = complete(&st, &p, "system", "prompt", &Cancel::new(), &mut |_| {}).unwrap_err();
        assert!(error.message.contains("wasn't found"));
    }

    #[test]
    fn model_list_and_menu_models_round_trip_old_files_and_drop_on_change() {
        let mut st = Settings::default();
        st.add_named("openai", Kind::OpenAi, "openrouter");
        st.add_named("anthropic", Kind::Anthropic, "");
        st.add_named("claude", Kind::Claude, "");
        let o = st.conn_mut("openai").unwrap();
        o.model = "openai/gpt-4o-mini".into();
        o.model_list = vec![
            ModelInfo { id: "openai/gpt-4o-mini".into(), name: "GPT-4o mini".into() },
            ModelInfo { id: "openai/gpt-4o".into(), name: "GPT-4o".into() },
        ];
        o.menu_models = vec!["openai/gpt-4o".into(), "qwen2.5:7b".into()];
        st.conn_mut("anthropic").unwrap().model_list = vec![ModelInfo { id: "claude-opus-5-5".into(), name: "Opus 5.5".into() }];
        st.conn_mut("claude").unwrap().model_list = vec![
            ModelInfo { id: "claude-fable-5-2".into(), name: "Fable 5.2".into() },
            ModelInfo { id: "default".into(), name: "Claude Code default".into() },
        ];
        let val = st.to_value();
        let back = Settings::from_value(&val, &|_| None);
        assert_eq!(back, st);
        assert_eq!(back.conn("openai").unwrap().known_models().len(), 2);
        assert_eq!(back.conn("claude").unwrap().known_models().len(), 2);
        // Older v3 file (no modelList/menuModels on openai or claude) loads unchanged.
        let old_v3 = json!({
            "version": 3, "defaultConnection": "openai",
            "connections": [
                {"id": "openai", "type": "openai", "name": "OpenAI", "preset": "openai", "baseUrl": "https://api.openai.com/v1", "model": "gpt-4o", "enabled": true},
                {"id": "claude", "type": "claude", "name": "Claude on this computer", "model": "claude-sonnet-5-5", "path": "", "enabled": true}
            ]
        });
        let loaded = Settings::from_value(&old_v3, &|_| None);
        assert!(loaded.conn("openai").unwrap().model_list.is_empty());
        assert!(loaded.conn("openai").unwrap().menu_models.is_empty());
        assert_eq!(loaded.conn("openai").unwrap().model, "gpt-4o");
        assert!(loaded.conn("claude").unwrap().known_models().iter().any(|m| m.id == "claude-fable-5-2"));
        // Trailing slash keeps the list; changing address or type drops it.
        st.set_base_url("openai", "https://openrouter.ai/api/v1/");
        assert_eq!(st.conn("openai").unwrap().model_list.len(), 2);
        st.set_base_url("openai", "http://localhost:11434/v1");
        assert!(st.conn("openai").unwrap().model_list.is_empty());
        st.conn_mut("openai").unwrap().model_list.push(ModelInfo { id: "m".into(), name: String::new() });
        assert!(st.set_kind("openai", Kind::Anthropic));
        assert!(st.conn("openai").unwrap().model_list.is_empty());
        assert!(st.conn("openai").unwrap().menu_models.is_empty());
    }

    #[test]
    fn openai_refresh_models_checks_key_origin_errors_and_keeps_prior_list() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        let home = FakeServer::start(vec![
            Reply::json(200, r#"{"data":[{"id":"gpt-4o-mini"},{"id":"gpt-4o"}]}"#),
            Reply::json(404, ""),
            Reply::json(401, r#"{"error":{"message":"Incorrect API key"}}"#),
            Reply::json(200, r#"{"data":[]}"#),
        ]);
        let elsewhere = FakeServer::start(vec![Reply::json(200, r#"{"data":[{"id":"stolen"}]}"#)]);
        let mut st = Settings::default();
        st.add_named("openai", Kind::OpenAi, CUSTOM);
        assert_eq!(refresh_models(&mut st, "openai", &Cancel::new()), ("Fill in the address first.".into(), false));
        st.set_base_url("openai", &format!("{}/v1", home.base));
        // Works without a key (Ollama / LM Studio)
        assert_eq!(refresh_models(&mut st, "openai", &Cancel::new()), ("2 models.".into(), true));
        assert_eq!(home.requests()[0].header("authorization"), None);
        let saved_list = st.conn("openai").unwrap().model_list.clone();
        // 404, 401, empty list, unreachable all keep the prior list
        assert_eq!(refresh_models(&mut st, "openai", &Cancel::new()),
            ("This service doesn't offer a model list. Enter the model's name.".into(), false));
        assert_eq!(st.conn("openai").unwrap().model_list, saved_list);
        let (msg401, ok401) = refresh_models(&mut st, "openai", &Cancel::new());
        assert!(!ok401 && msg401.contains("refused the key") && msg401.contains("401"), "{msg401}");
        assert_eq!(st.conn("openai").unwrap().model_list, saved_list);
        assert_eq!(refresh_models(&mut st, "openai", &Cancel::new()), ("The list came back empty.".into(), false));
        assert_eq!(st.conn("openai").unwrap().model_list, saved_list);
        // Stored key bound to `home` is NOT sent to `elsewhere`
        st.set_key("openai", "sk-stored-models-origin");
        st.save().unwrap();
        let mut file = read_file().unwrap();
        file["assistant"]["connections"][0]["baseUrl"] = json!(format!("{}/v1", elsewhere.base));
        write_file(&file).unwrap();
        let mut moved = Settings::load();
        let (msg, ok) = refresh_models(&mut moved, "openai", &Cancel::new());
        assert!(!ok && msg.contains("saved for"), "{msg}");
        assert!(elsewhere.requests().is_empty());
        // Unreachable address says can't reach
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        st.set_base_url("openai", &format!("http://127.0.0.1:{port}/v1"));
        let (net, ok) = refresh_models(&mut st, "openai", &Cancel::new());
        assert!(!ok && net.contains("Can't reach"), "{net}");
        clean_store();
    }

    #[test]
    fn openai_menu_models_offer_pick_and_chat_with_the_selected_model() {
        let server = FakeServer::start(vec![answer()]);
        let mut st = Settings::default();
        st.add_named("openai", Kind::OpenAi, CUSTOM);
        let c = st.conn_mut("openai").unwrap();
        c.name = "Local".into();
        c.base_url = format!("{}/v1", server.base);
        c.model = "gpt-4o-mini".into();
        c.model_list = vec![ModelInfo { id: "qwen2.5:7b".into(), name: "Qwen 2.5 7B".into() }];
        c.menu_models = vec!["gpt-4o".into(), "qwen2.5:7b".into(), "gpt-4o-mini".into()];
        let list = available_providers(&st);
        assert_eq!(ids(&list), ["openai", "openai:gpt-4o", "openai:qwen2.5:7b"]);
        assert_eq!(list[2].title.as_deref(), Some("Local · Qwen 2.5 7B"));
        assert_eq!(list[2].model, "qwen2.5:7b");
        assert_eq!(pick_provider(&st, None).unwrap().id, "openai");
        let picked = pick_provider(&st, Some("openai:qwen2.5:7b")).unwrap();
        assert_eq!(picked.model, "qwen2.5:7b");
        assert_eq!(pick_provider(&st, Some("openai:removed")).unwrap().id, "openai");
        let reply = complete(&st, &picked, "sys", "hi", &Cancel::new(), &mut |_| {}).unwrap();
        assert_eq!(reply, "OK");
        let body: Value = serde_json::from_str(&server.requests()[0].body).unwrap();
        assert_eq!(body["model"], "qwen2.5:7b");
    }

    #[test]
    fn save_model_menu_does_not_overwrite_saved_list_for_an_unsaved_address() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        clean_store();
        let server = FakeServer::start(vec![Reply::json(200, r#"{"data":[{"id":"openrouter/new-model"}]}"#)]);
        let mut st = Settings::default();
        st.add_named("openai", Kind::OpenAi, "openai");
        st.conn_mut("openai").unwrap().model_list = vec![ModelInfo { id: "gpt-4o".into(), name: "GPT-4o".into() }];
        st.save().unwrap();
        // Switch the form to another address (unsaved), fetch its models, then discard (no Save)
        let mut form = Settings::load();
        form.set_base_url("openai", &format!("{}/v1", server.base));
        assert_eq!(refresh_models(&mut form, "openai", &Cancel::new()), ("1 models.".into(), true));
        assert_eq!(form.conn("openai").unwrap().model_list[0].id, "openrouter/new-model");
        form.save_model_menu().unwrap();
        let on_disk = Settings::load();
        assert_eq!(on_disk.conn("openai").unwrap().base_url, "https://api.openai.com/v1");
        assert_eq!(on_disk.conn("openai").unwrap().model_list, [ModelInfo { id: "gpt-4o".into(), name: "GPT-4o".into() }]);
        // Saving the form writes both the new address and its fetched model list
        form.save().unwrap();
        let saved = Settings::load();
        assert_eq!(saved.conn("openai").unwrap().base_url, format!("{}/v1", server.base));
        assert_eq!(saved.conn("openai").unwrap().model_list[0].id, "openrouter/new-model");
        clean_store();
    }
}

#[cfg(test)]
impl Settings {
    /// Test fixtures: the key of the first connection of `kind`, added when there is none.
    /// Test fixtures: [`add_connection`](Settings::add_connection) under a chosen id.
    pub(crate) fn add_named(&mut self, id: &str, kind: Kind, preset_id: &str) -> Option<String> {
        let new = self.add_connection(kind, preset_id)?;
        if self.default_connection == new { self.default_connection = id.into(); }
        self.conn_mut(&new).unwrap().id = id.into();
        Some(id.into())
    }

    pub(crate) fn test_key(&mut self, kind: Kind, key: &str) {
        if !self.connections.iter().any(|c| c.kind == kind) {
            let id = self.new_id(kind);
            self.connections.push(Connection::new(&id, kind));
        }
        self.connections.iter_mut().find(|c| c.kind == kind).unwrap().key = key.into();
    }
}
