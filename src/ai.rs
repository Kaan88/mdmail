//! Compatibility settings for the current Settings and reader screens.
use serde_json::{json, Value};

#[derive(Clone, Default)]
pub struct Config {
    pub provider: i32, // 0 = OpenAI-compatible, 1 = Anthropic
    pub base: String,
    pub model: String,
    pub lang: String,
    pub key: String,
    pub show_clean_spam: bool,
    pub actions: i32, // 0 off, 1 ask first, 2 automatic
    pub instructions: String,
    pub prompts: String, // "Name: what to ask" per line
    pub memory_on: bool,
    pub hidden: bool,
    pub render_mode: i32, // 0 WebView2, 2 plain text (see [`render_mode_of`])
    pub remote_images: bool,
    /// Only edits of the compatibility key field may write the legacy slot.
    pub key_edited: bool,
    pub key_origin: Option<String>,
}

/// "Show email content with" as stored (`renderMode`): 0 WebView2, 2 plain text. 1 was the light
/// renderer (Blitz), which is gone: a file that still says 1 (or anything else) gets WebView2.
/// The numbers stay as they were, so a settings file reads the same in older builds.
pub fn render_mode_of(stored: i64) -> i32 { if stored == 2 { 2 } else { 0 } }

/// The settings row's choice (0 WebView2, 1 Plain text) for a mode, and the mode for a choice.
pub fn render_choice(mode: i32) -> i32 { if mode == 2 { 1 } else { 0 } }
pub fn render_mode_for_choice(choice: i32) -> i32 { if choice == 1 { 2 } else { 0 } }

pub const DEFAULTS: [(&str, &str); 2] = [
    ("https://api.openai.com/v1", "gpt-4o-mini"),
    ("https://api.anthropic.com/v1", "claude-haiku-5-5"),
];

fn path() -> std::path::PathBuf {
    crate::config_dir().join("settings.json")
}

const SECRET: &str = "ai-api-key";

impl Config {
    /// This reader preference shares the old config file, but changing it needs no AI key.
    pub fn save_show_clean_spam(show: bool) {
        let _guard = crate::assistant::config::SYNC_SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
        let saved = crate::assistant::config::read_file().and_then(|mut v| {
            if !v.is_object() { v = json!({}); }
            v["showCleanSpam"] = json!(show);
            crate::assistant::config::write_file(&v)
        });
        if let Err(e) = saved { eprintln!("{e}"); } else { crate::device_sync::changed(); }
    }

    pub fn load() -> Config {
        let (key, origin) = crate::assistant::config::legacy_key();
        Config { key, key_origin: origin, ..Config::load_local() }
    }

    /// The file's part only: the key is left empty and the keystore is not read (the settings
    /// page in the demo and under automation). Never `save` what this gave: it would store the
    /// empty key.
    pub fn load_local() -> Config {
        let v: Value = std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(json!({}));
        let provider = (v["provider"].as_i64().unwrap_or(0) as i32).clamp(0, 1);
        let d = DEFAULTS[provider as usize];
        let shared = &v["assistant"];
        let actions = match shared["actions"].as_str() {
            Some("off") => 0, Some("auto") => 2, Some(_) => 1,
            None => (v["actions"].as_i64().unwrap_or(1) as i32).clamp(0, 2),
        };
        Config {
            provider,
            base: v["base"].as_str().unwrap_or(d.0).into(),
            model: v["model"].as_str().unwrap_or(d.1).into(),
            lang: shared["translateTo"].as_str().or_else(|| v["lang"].as_str()).unwrap_or("English").into(),
            key: String::new(),
            show_clean_spam: clean_spam_from(&v),
            actions,
            instructions: shared["instructions"].as_str().or_else(|| v["instructions"].as_str()).unwrap_or("").into(),
            prompts: shared["prompts"].as_str().or_else(|| v["prompts"].as_str()).unwrap_or("").into(),
            memory_on: v["memory"].as_bool().unwrap_or(true),
            hidden: shared["hidden"].as_bool().or_else(|| v["hidden"].as_bool()).unwrap_or(false),
            render_mode: render_mode_of(v["renderMode"].as_i64().unwrap_or(0)),
            remote_images: v["remoteImages"].as_bool().unwrap_or(false),
            key_edited: false,
            key_origin: None,
        }
    }

    /// An address change clears the compatibility form's cached key.
    pub fn set_base(&mut self, base: &str) {
        let base = base.trim();
        if self.base != base {
            self.set_key("");
            self.base = base.into();
        }
    }

    pub fn edit_base(&mut self, base: &str) {
        self.set_base(base);
    }

    pub fn set_key(&mut self, key: &str) {
        self.key = key.trim().into();
        self.key_origin = Some(crate::assistant::config::origin_of(&self.base));
        self.key_edited = true;
    }

    pub fn save(&self) {
        let _guard = crate::assistant::config::SYNC_SETTINGS.lock().unwrap_or_else(|e| e.into_inner());
        // the file is shared with the new assistant settings (src/assistant/config.rs, the
        // "assistant" entry) and may hold entries of other versions: only this struct's own
        // entries change, and a file that is there but does not parse is left as it is
        match crate::assistant::config::read_file() {
            Ok(mut v) => {
                if !v.is_object() { v = json!({}); }
                let own = json!({"provider": self.provider, "base": self.base, "model": self.model, "lang": self.lang,
                    "showCleanSpam": self.show_clean_spam, "actions": self.actions, "instructions": self.instructions,
                    "prompts": self.prompts, "memory": self.memory_on, "hidden": self.hidden,
                    "renderMode": self.render_mode, "remoteImages": self.remote_images});
                if let (Some(o), Some(own)) = (v.as_object_mut(), own.as_object()) {
                    for (k, val) in own { o.insert(k.clone(), val.clone()); }
                }
                if let Err(e) = crate::assistant::config::write_file(&v) { eprintln!("{e}"); return; }
            }
            Err(e) => { eprintln!("{e}"); return; }
        }
        if self.key_edited {
            let origin = crate::assistant::config::origin_of(&self.base);
            let ok = if self.key.is_empty() {
                crate::secrets::delete(SECRET);
                crate::secrets::get(SECRET).is_none()
            } else {
                self.key_origin.as_ref() == Some(&origin)
                    && crate::assistant::config::save_entered_legacy_key(&self.key, &origin)
            };
            if !ok { eprintln!("The AI key could not be saved."); }
        }
        crate::device_sync::changed();
    }

    /// The old Settings form shares these controls with a v2 profile. Keep the current
    /// provider slots intact until the Settings milestone exposes them.
    pub fn save_shared_assistant_setting(&self, key: &str) {
        let (field, value) = match key {
            "ai.actions" => ("actions", json!(match self.actions { 0 => "off", 2 => "auto", _ => "ask" })),
            "ai.visible" => ("hidden", json!(self.hidden)),
            "ai.instructions" => ("instructions", json!(self.instructions)),
            "ai.prompts" => ("prompts", json!(self.prompts)),
            "ai.lang" => ("translateTo", json!(self.lang)),
            _ => return,
        };
        match crate::assistant::config::read_file() {
            Ok(mut file) if file["assistant"].is_object() => {
                file["assistant"][field] = value;
                if let Err(e) = crate::assistant::config::write_file(&file) { eprintln!("{e}"); }
            }
            Ok(_) => {}
            Err(e) => eprintln!("{e}"),
        }
    }

}

fn clean_spam_from(v: &Value) -> bool { v["showCleanSpam"].as_bool().unwrap_or(false) }

#[test]
fn clean_spam_needs_an_explicit_opt_in() {
    assert!(!clean_spam_from(&json!({})));
    assert!(!clean_spam_from(&json!({"showCleanSpam": false})));
    assert!(clean_spam_from(&json!({"showCleanSpam": true})));
}

#[cfg(test)]
mod render_mode_tests {
    use super::*;

    #[test]
    fn the_light_renderer_setting_reads_as_webview2() {
        assert_eq!(render_mode_of(0), 0);
        assert_eq!(render_mode_of(1), 0, "the removed light renderer falls back to WebView2");
        assert_eq!(render_mode_of(2), 2);
        assert_eq!(render_mode_of(-4), 0);
        assert_eq!(render_mode_of(9), 0);
        // the row has two choices and keeps the stored numbers
        assert_eq!((render_choice(0), render_choice(2)), (0, 1));
        assert_eq!((render_mode_for_choice(0), render_mode_for_choice(1)), (0, 2));
        assert_eq!(render_choice(render_mode_of(1)), 0);
    }
}

#[cfg(test)]
mod save_tests {
    use super::*;

    #[test]
    fn save_changes_only_its_own_entries() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::create_dir_all(crate::config_dir()).unwrap();
        let prev = json!({"assistant": {"version": 2, "claudeLocal": true}, "futureEntry": [1, 2], "model": "old", "renderMode": 2});
        std::fs::write(path(), prev.to_string()).unwrap();
        let mut c = Config::load();
        assert_eq!(c.render_mode, 2);
        c.model = "new-model".into();
        c.save();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path()).unwrap()).unwrap();
        assert_eq!(v["assistant"], prev["assistant"]);
        assert_eq!(v["futureEntry"], json!([1, 2]));
        assert_eq!(v["model"], "new-model");
        assert_eq!(v["renderMode"], 2);
        let _ = std::fs::remove_file(path());
    }

    #[test]
    fn save_leaves_an_unreadable_file_alone() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::create_dir_all(crate::config_dir()).unwrap();
        std::fs::write(path(), "{\"provider\": 1, oops").unwrap();
        Config { model: "x".into(), ..Config::default() }.save();
        assert_eq!(std::fs::read_to_string(path()).unwrap(), "{\"provider\": 1, oops");
        let _ = std::fs::remove_file(path());
    }

    #[test]
    fn the_stored_key_is_sent_only_to_its_origin() {
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let _ = std::fs::remove_file(path());
        // saved for one address; an imported file then points the earlier settings elsewhere
        let mut c = Config { base: "https://home.example.test/v1".into(), ..Config::default() };
        c.set_key("sk-stored-ai");
        c.save();
        let v: Value = serde_json::from_str(&crate::secrets::get(SECRET).unwrap()).unwrap();
        assert_eq!(v, json!({"key": "sk-stored-ai", "origin": "https://home.example.test"}));
        let mut moved = Config { base: "https://elsewhere.example.test/v1".into(), ..Config::load() };
        assert_eq!(
            crate::assistant::config::check_old_key(&moved.key, &moved.base, crate::assistant::config::Kind::OpenAi).unwrap_err(),
            "The OpenAI-compatible API key was saved for https://home.example.test, but the address is now https://elsewhere.example.test. If you did not change it (an import can), set it back to https://home.example.test. To use https://elsewhere.example.test, clear the key and enter it again."
        );
        // saving it there keeps the origin; only a changed key binds to the new address
        moved.save();
        assert!(crate::secrets::get(SECRET).unwrap().contains("\"origin\":\"https://home.example.test\""));
        moved.set_key("sk-stored-ai2");
        moved.save();
        assert!(crate::secrets::get(SECRET).unwrap().contains("\"origin\":\"https://elsewhere.example.test\""));
        crate::secrets::delete(SECRET);
        let _ = std::fs::remove_file(path());
    }
}
