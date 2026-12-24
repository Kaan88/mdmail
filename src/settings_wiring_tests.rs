//! Settings rows must do something: every row with a key is read by code (or is left out as not
//! applicable), and the ones wired in the v27-settings lane are checked for their effect.

use crate::settings::{self, Account, Settings};
use serde_json::{json, Map, Value};

fn sources() -> String {
    fn walk(dir: &std::path::Path, out: &mut String) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() { walk(&p, out); continue; }
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            // the page that lists the rows and the sync that copies them do not "read" a setting
            if p.extension().is_some_and(|x| x == "rs") && name != "settings.rs" && name != "settings_sync.rs" && !name.ends_with("_tests.rs") {
                out.push_str(&std::fs::read_to_string(&p).unwrap_or_default());
            }
        }
    }
    let mut s = String::new();
    walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut s);
    s
}

fn shown_keys() -> Vec<(String, String, String)> {
    let s = Settings::with_prefs(Map::new());
    let cfg = crate::ai::Config::default();
    let acc = Account::default();
    let mut v = vec![];
    for (id, ..) in s.tab_list() {
        for r in s.rows(&id, &cfg, &acc) {
            if !r.key.is_empty() && r.kind != "section" { v.push((id.clone(), r.key.clone(), r.label.clone())); }
        }
    }
    v
}

// ---------------- a shown row must have a reader that does something with its value ----------------

/// `src` with comments and `#[cfg(test)]` items taken out, so that only code that runs in the
/// program is left (string contents stay: they are the keys).
fn strip_code(src: &str) -> String {
    let c: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < c.len() {
        if c[i] == '/' && c.get(i + 1) == Some(&'/') {
            while i < c.len() && c[i] != '\n' { i += 1; }
            continue;
        }
        if c[i] == '/' && c.get(i + 1) == Some(&'*') {
            let mut depth = 0;
            while i < c.len() {
                if c[i] == '/' && c.get(i + 1) == Some(&'*') { depth += 1; i += 2; }
                else if c[i] == '*' && c.get(i + 1) == Some(&'/') { depth -= 1; i += 2; if depth == 0 { break; } }
                else { i += 1; }
            }
            continue;
        }
        if c[i] == '#' && c[i..].iter().take(12).collect::<String>() == "#[cfg(test)]" {
            i = skip_item(&c, i + 12);
            continue;
        }
        let end = literal_end(&c, i).unwrap_or(i + 1);
        out.extend(&c[i..end]);
        i = end;
    }
    out
}

/// Where the string or character literal that starts at `i` ends, if one starts there.
fn literal_end(c: &[char], i: usize) -> Option<usize> {
    // `j` is on the opening quote of a string closed by a quote and `hashes` hashes
    let quoted = |j: usize, hashes: usize| -> usize {
        let mut j = j + 1;
        while j < c.len() {
            if hashes == 0 && c[j] == '\\' { j += 2; continue; }
            if c[j] == '"' && (0..hashes).all(|h| c.get(j + 1 + h) == Some(&'#')) { return j + 1 + hashes; }
            j += 1;
        }
        c.len()
    };
    let starts_word = i == 0 || !(c[i - 1].is_alphanumeric() || c[i - 1] == '_');
    match c[i] {
        '"' => Some(quoted(i, 0)),
        'r' | 'b' if starts_word => {
            let mut j = i;
            if c[j] == 'b' { j += 1; }
            if c.get(j) == Some(&'"') && j > i { return Some(quoted(j, 0)); }
            if c.get(j) != Some(&'r') { return None; }
            j += 1;
            let hashes = c[j..].iter().take_while(|x| **x == '#').count();
            (c.get(j + hashes) == Some(&'"')).then(|| quoted(j + hashes, hashes))
        }
        '\'' => {
            if c.get(i + 1) == Some(&'\\') {
                let mut j = i + 2;
                while j < c.len() && c[j] != '\'' { j += 1; }
                Some((j + 1).min(c.len()))
            } else if c.get(i + 2) == Some(&'\'') { Some(i + 3) } else { None }
        }
        _ => None,
    }
}

/// The end of the item that follows an attribute, from `i`: its `;`, or the `}` that closes its body.
fn skip_item(c: &[char], mut i: usize) -> usize {
    let mut depth = 0usize;
    while i < c.len() {
        if let Some(end) = literal_end(c, i) { i = end; continue; }
        if c[i] == '/' && c.get(i + 1) == Some(&'/') { while i < c.len() && c[i] != '\n' { i += 1; } continue; }
        match c[i] {
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => { depth = depth.saturating_sub(1); if depth == 0 && c[i] == '}' { return i + 1; } }
            ';' if depth == 0 => return i + 1,
            _ => {}
        }
        i += 1;
    }
    c.len()
}

/// The program's code (no tests), by path under `src`. The pages that list the rows and the syncs
/// that copy them are left out: they show or carry a value, they do not use it.
fn production_code() -> Vec<(String, String)> {
    fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() { walk(&p, root, out); continue; }
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            let lists_or_copies = matches!(rel.as_str(), "settings.rs" | "settings_sync.rs" | "ui/settings_page.rs") || rel.starts_with("device_sync/");
            let test_file = name.ends_with("_tests.rs") || name == "tests.rs";
            if p.extension().is_some_and(|x| x == "rs") && !lists_or_copies && !test_file {
                out.push((rel, strip_code(&std::fs::read_to_string(&p).unwrap_or_default())));
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut v = vec![];
    walk(&root, &root, &mut v);
    v
}

/// Calls that take a setting's value out of the preferences.
const READ_CALLS: [&str; 16] = [".bool(", ".str(", ".int(", "flag(", "bool_pref(", "str_pref(", "int_pref(", "flag_pref(",
    "get_bool(", "get_str(", "get_int(", "default_bool(", ".get(", "toggle(", "num(", "pref("];

/// `ident` as a whole word in `line`.
fn has_word(line: &str, ident: &str) -> bool {
    line.match_indices(ident).any(|(at, _)| {
        let before = line[..at].chars().next_back();
        let after = line[at + ident.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '_') && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

/// Whether `line` takes the value of `key` from the preferences: the key in quotes (or the name
/// of a constant that holds it) given to one of [`READ_CALLS`], or used as an index. A line that
/// only lists the key (a table of names and defaults, `json!({"key": ..})`, a label) is not one.
fn reads_key(line: &str, key: &str, constants: &[String]) -> bool {
    let quoted = format!("\"{key}\"");
    let named = line.contains(&quoted) || constants.iter().any(|c| has_word(line, c) && !line.contains(&format!("const {c}")));
    named && (READ_CALLS.iter().any(|c| line.contains(c)) || line.contains(&format!("[{quoted}]")) || constants.iter().any(|c| line.contains(&format!("[{c}]"))))
}

/// Settings read through a function of the preferences code that has no literal at its readers:
/// the row's key and the helper (see `settings::mail_layout` and `settings::inbox_type`).
const READ_THROUGH: [(&str, &str); 2] = [("mailLayout", "mail_layout_pref"), ("mvInboxType", "inbox_type")];

/// Rows of Settings > Files: the field of `files_view::FilesSettings` whose value the row sets.
/// The Files page must use that field when it lists, draws or sorts.
const FILES_FIELDS: [(&str, &str); 7] = [("defaultViewMode", "grid"), ("showIcons", "show_icons"), ("coloredIcons", "colored_icons"),
    ("defaultSortKey", "sort_key"), ("defaultSortDir", "sort_dir"), ("showHiddenFiles", "show_hidden"), ("showThumbnails", "show_thumbnails")];

/// Rows that are shown, are saved and come back, and are known not to act yet. Each is a gap in
/// GAPS.md; `a_known_gap_is_still_a_gap` fails when one starts to act, so the entry goes.
const KNOWN_GAPS: [&str; 0] = [];

/// Why `key` has no reader, or `None` when something uses its value.
fn unread_reason(code: &[(String, String)], key: &str) -> Option<String> {
    let (head, tail) = (key.split([':', '.']).next().unwrap_or(key), key.split_once(':').map_or("", |s| s.1));
    // rows that edit one part of a stored list
    let key = match head { "workday" => "calendarWorkingDays", "hoverAction" => "hoverActions", _ => key };
    if key == crate::settings_sync::DISABLED_KEY { return None; }
    if head == "files" {
        let field = FILES_FIELDS.iter().find(|f| f.0 == tail).map(|f| f.1)?;
        let used = code.iter().any(|(rel, text)| rel != "files_view.rs" && text.contains(&format!(".{field}")));
        return (!used).then(|| format!("nothing outside files_view.rs uses FilesSettings::{field}"));
    }
    // a dotted or prefixed key belongs to a page mdmail builds (desktop, assistant, backup, ...)
    // that reads it by the prefix; its buttons are checked by `every_button_row_has_an_action`
    if key.contains(['.', ':']) { return None; }
    let constants: Vec<String> = code.iter().flat_map(|(_, text)| text.lines().filter_map(|l| {
        let l = l.trim();
        let rest = l.strip_prefix("pub(crate) const ").or_else(|| l.strip_prefix("pub const ")).or_else(|| l.strip_prefix("const "))?;
        let (name, value) = rest.split_once(": &str = ")?;
        (value.trim_end_matches(';').trim() == format!("\"{key}\"")).then(|| name.to_string())
    })).collect();
    let helper = READ_THROUGH.iter().find(|r| r.0 == key).map(|r| r.1);
    let read = code.iter().any(|(_, text)| text.lines().any(|l| reads_key(l, key, &constants) || helper.is_some_and(|h| has_word(l, h))));
    (!read).then(|| "no code reads its value (it is only listed, defaulted or saved)".to_string())
}

#[test]
fn every_shown_row_is_read_somewhere() {
    let code = production_code();
    let mut unread = vec![];
    for (tab, key, label) in shown_keys() {
        if KNOWN_GAPS.contains(&key.as_str()) { continue; }
        if let Some(why) = unread_reason(&code, &key) { unread.push(format!("{tab}: {key} ({label}): {why}")); }
    }
    assert!(unread.is_empty(), "rows shown that nothing acts on (wire them, or remove them from the schema and add the key to settings::removed_key):\n{}", unread.join("\n"));
}

#[test]
fn a_known_gap_is_still_a_gap() {
    let code = production_code();
    let shown: Vec<String> = shown_keys().into_iter().map(|k| k.1).collect();
    for key in KNOWN_GAPS {
        assert!(shown.iter().any(|k| k == key), "{key} is not shown any more: take it out of KNOWN_GAPS");
        assert!(unread_reason(&code, key).is_some(), "{key} acts now: take it out of KNOWN_GAPS and out of GAPS.md");
    }
}

#[test]
fn the_check_tells_a_reader_from_a_listing() {
    let code = |src: &str| vec![("x.rs".to_string(), strip_code(src))];
    // the reader of a row is a call that takes its value
    assert!(reads_key(r#"let on = p.bool("underlineLinks", false);"#, "underlineLinks", &[]));
    assert!(reads_key(r#"settings::str_pref("mailLayout", "split") == "focus""#, "mailLayout", &[]));
    assert!(reads_key(r#"let v = prefs["accent"].as_str();"#, "accent", &[]));
    assert!(reads_key("settings::str_pref(POLICY_KEY, \"ask\")", "externalContentPolicy", &["POLICY_KEY".into()]));
    // a table of names and defaults, a serialized value and a label are not
    assert!(!reads_key(r#"("focusRing", "off"), ("focusAlwaysVisible", "false"),"#, "focusRing", &[]));
    assert!(!reads_key(r#"json!({"renderMode": self.render_mode, "remoteImages": self.remote_images});"#, "renderMode", &[]));
    assert!(!reads_key(r#"if let Some(id) = id_of(&self.rows, "mailLayout") {"#, "mailLayout", &[]));
    assert!(!reads_key("pub const POLICY_KEY: &str = \"externalContentPolicy\";", "externalContentPolicy", &["POLICY_KEY".into()]));
    // comments and tests are not code
    let c = code("// p.bool(\"onlyInAComment\", true)\nfn f() {}\n#[cfg(test)]\nmod tests {\n    fn t() { let _ = \"}\"; p.bool(\"onlyInATest\", true); }\n}\nfn g() { p.bool(\"real\", true); }\n");
    assert!(!c[0].1.contains("onlyInAComment") && !c[0].1.contains("onlyInATest"), "{}", c[0].1);
    assert!(c[0].1.contains("\"real\""));
    // a key that nothing but a listing and a test mention has no reader
    let listed = code("pub const TABLE: &[(&str, &str)] = &[(\"ghostKey\", \"off\")];\n#[cfg(test)]\nfn t() { assert_eq!(s.str(\"ghostKey\", \"\"), \"off\"); }\n");
    assert!(unread_reason(&listed, "ghostKey").is_some());
    let used = code("fn f(p: &P) -> bool { p.bool(\"ghostKey\", false) }\n");
    assert!(unread_reason(&used, "ghostKey").is_none());
    // a row read through a constant
    let through = code("pub const GHOST: &str = \"ghostKey\";\nfn f() { let _ = str_pref(GHOST, \"\"); }\n");
    assert!(unread_reason(&through, "ghostKey").is_none());
    let only_defined = code("pub const GHOST: &str = \"ghostKey\";\n");
    assert!(unread_reason(&only_defined, "ghostKey").is_some());
}

#[test]
fn the_not_applicable_rows_are_not_shown() {
    let keys: Vec<String> = shown_keys().into_iter().map(|k| k.1).collect();
    for (k, why) in settings::NOT_APPLICABLE {
        assert!(!keys.iter().any(|x| x == k), "{k} is shown ({why})");
        assert!(!why.is_empty());
    }
}

#[test]
fn the_date_region_orders_dates() {
    use crate::cal_fmt::{DateFmt, Region};
    let t = chrono::NaiveDate::from_ymd_opt(2026, 11, 4).unwrap().and_hms_opt(14, 3, 0).unwrap();
    for (locale, h12, stamp, numeric) in [
        ("auto", false, "Wed 4 Nov 2026, 14:03", "04/11/2026, 14:03"),
        ("en-US", true, "Wed Nov 4, 2026, 2:03 PM", "11/04/2026, 2:03 PM"),
        ("iso", false, "Wed 2026-11-04, 14:03", "2026-11-04, 14:03"),
    ] {
        let f = DateFmt::new(Region::of(locale), h12);
        assert_eq!(f.stamp(t, true, true), stamp);
        assert_eq!(f.numeric_stamp(t), numeric);
    }
}

#[test]
fn a_changed_date_region_persists_and_applies() {
    let _prefs = settings::CacheScope::new();
    let mut s = Settings::with_prefs(Map::new());
    let mut cfg = crate::ai::Config::default();
    s.set("dateLocale", json!("en-US"), &mut cfg);
    assert_eq!(s.str("dateLocale", "auto"), "en-US");
    let row = s.rows("general", &cfg, &Account::default()).into_iter().find(|r| r.key == "dateLocale").expect("the row is shown");
    assert_eq!(row.options.get(row.index as usize).map(String::as_str), Some("Month/Day/Year"));
    let _: Value = json!(null);
}

#[test]
fn every_button_row_has_an_action() {
    let view = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui/window/settings_view.rs")).unwrap();
    let s = Settings::with_prefs(Map::new());
    let cfg = crate::ai::Config::default();
    let acc = Account::default();
    let mut dead = vec![];
    for (id, ..) in s.tab_list() {
        for r in s.rows(&id, &cfg, &acc).into_iter().filter(|r| r.kind == "button") {
            let head = r.key.split('.').next().unwrap_or("");
            let handled = view.contains(&format!("\"{}\"", r.key)) || view.contains(&format!("starts_with(\"{head}.\")"))
                || r.key == crate::trustbook::SAVE_KEY;
            if !handled { dead.push(format!("{id}: {} ({})", r.key, r.label)); }
        }
    }
    // the update buttons only show in the default profile
    assert!(dead.is_empty(), "buttons with no action:
{}", dead.join("
"));
}

#[test]
fn the_trusted_senders_book_is_read_and_follows_its_switch() {
    // `trustbook::refresh` and `trustbook::toggled` do nothing until the window calls them
    let read = |f: &str| strip_code(&std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap());
    let window = read("src/ui/window.rs");
    let view = read("src/ui/window/settings_view.rs");
    // forced: a load of the last account still running would drop an unforced one
    assert!(window.contains("crate::trustbook::refresh(settings_view::trustbook_done(), client.clone(), true);"), "sign-in and an account switch read the book");
    assert!(view.contains("== crate::settings::page::PRIVACY { crate::trustbook::refresh("), "opening Privacy reads the book");
    let arm = view.split_once("crate::trustbook::SETTING_KEY =>").map(|(_, rest)| rest).expect("settings_applied has an arm for the switch");
    let arm = &arm[..arm.find("\"enableCalendarTasks\"").expect("the next arm")];
    assert!(arm.contains("crate::trustbook::toggled(on, trustbook_done(), c);"), "the switch runs the migration");
    assert!(!arm.contains("if let Session::Live"), "off with no live session still says that nothing was copied");
    // the book read (or the switch turned off) decides the open message's images again
    let done = view.split_once("fn trustbook_done()").map(|(_, rest)| rest).expect("trustbook_done");
    let done = &done[..done.find("\nfn ").or_else(|| done.find("mod tests")).unwrap_or(done.len())];
    assert!(done.contains("if crate::redecide_remote() { sh.show_page(); }") && done.contains("sh.refresh_banners();"), "a loaded book reaches the open message");
}

fn acc() -> Account { Account::default() }

/// What the Appearance page shows for `key`: the chosen option's label.
fn shown(s: &Settings, key: &str) -> String {
    let r = s.rows("appearance", &crate::ai::Config::default(), &acc()).into_iter().find(|r| r.key == key).unwrap_or_else(|| panic!("no {key} row"));
    r.options.get(r.index as usize).cloned().unwrap_or_default()
}

#[test]
fn the_theme_choices_persist_and_come_back_as_the_shown_choice() {
    let mut s = Settings::with_prefs(Map::new());
    let mut cfg = crate::ai::Config::default();
    assert_eq!(shown(&s, "theme"), "Dark", "dark until chosen");
    let labels = s.rows("appearance", &cfg, &acc()).into_iter().find(|r| r.key == "theme").unwrap().options;
    assert_eq!(labels, ["System", "Light", "Dark", "Warm", "Cool"]);
    for (i, want) in ["system", "light", "dark", "warm", "cool"].iter().enumerate() {
        let v = s.select_value("theme", i as i32);
        assert_eq!(v, json!(want));
        s.set("theme", v, &mut cfg);
        assert_eq!(s.str("theme", ""), *want);
        assert_eq!(shown(&s, "theme"), labels[i]);
    }
    // a backup keeps it, and so does an import from one
    s.set("theme", json!("warm"), &mut cfg);
    let export = s.export();
    let mut other = Settings::with_prefs(Map::new());
    other.import(&export).unwrap();
    assert_eq!(other.str("theme", ""), "warm");
    // a theme this app does not have is left out of an import
    let mut other = Settings::with_prefs(Map::new());
    let _ = other.import(&json!({"app": "mdmail", "settings": {"theme": "purple", "density": "compact"}}));
    assert_eq!(other.str("theme", "dark"), "dark");
    assert_eq!(other.str("density", ""), "compact");
}

#[test]
fn the_accent_and_the_shape_persist_and_reach_the_colours() {
    use crate::ui::metrics::{branded, Colours};
    let mut s = Settings::with_prefs(Map::new());
    let mut cfg = crate::ai::Config::default();
    assert_eq!(shown(&s, "accent"), "Default (brand)");
    assert_eq!(shown(&s, "menuShadow"), "Normal");
    assert!(!s.rows("appearance", &cfg, &acc()).iter().any(|r| r.key == "backdrop"), "the backdrop row is gone");
    assert!(s.rows("appearance", &cfg, &acc()).iter().any(|r| r.key == "accentCustom"), "the field keeps its place");
    // a swatch
    let green = s.select_value("accent", settings::ACCENTS.iter().position(|a| a.1 == "Green").unwrap() as i32);
    assert_eq!(green, json!("#0f7b5f"));
    s.set("accent", green, &mut cfg);
    assert_eq!(shown(&s, "accent"), "Green");
    let accent = s.str("accent", "theme");
    assert_ne!(Colours::resolve("light", None, &accent, "").pal.accent, branded(false).accent);
    // Custom colour takes its value from the text field.
    s.set("accent", json!("custom"), &mut cfg);
    assert!(s.rows("appearance", &cfg, &acc()).iter().any(|r| r.key == "accentCustom"));
    s.set("accentCustom", json!("#7a3fbf"), &mut cfg);
    assert_eq!(s.str("accentCustom", ""), "#7a3fbf");
    assert_eq!(Colours::resolve("dark", None, &s.str("accent", ""), &s.str("accentCustom", "")).pal, Colours::resolve("dark", None, "#7a3fbf", "").pal);
    // shape
    s.set("menuShadow", json!("none"), &mut cfg);
    assert_eq!(shown(&s, "menuShadow"), "None");
    // all of it round trips through a backup
    let mut other = Settings::with_prefs(Map::new());
    assert_eq!(other.import(&s.export()).unwrap(), 0, "nothing was left out");
    for k in ["accent", "accentCustom", "menuShadow"] { assert_eq!(other.prefs.get(k), s.prefs.get(k), "{k}"); }
}

// ---------------- v28-settings: one default per setting, fewer pages ----------------

fn page_rows(s: &Settings, page: &str) -> Vec<crate::ui_types::SettingRow> { s.rows(page, &crate::ai::Config::default(), &acc()) }

fn row_on(s: &Settings, page: &str, key: &str) -> crate::ui_types::SettingRow {
    page_rows(s, page).into_iter().find(|r| r.key == key).unwrap_or_else(|| panic!("no {key} row on {page}"))
}

/// Every place that reads a shown switch with a literal default (`bool("key", true)`,
/// `bool_pref("key", false)`, `get_bool(p, "key", true)`) uses the default the row shows, so a
/// fresh profile never shows Off for something that is on (the old Group by date).
#[test]
fn every_reader_uses_the_default_its_row_shows() {
    let src = sources();
    let s = Settings::with_prefs(Map::new());
    // each switch with the value its row shows on a fresh profile (as stored: an inverted row shows the opposite)
    let mut keys: Vec<(String, bool)> = vec![];
    for (id, ..) in s.tab_list() {
        for r in page_rows(&s, &id) {
            if r.kind == "toggle" && !r.key.contains(':') && !keys.iter().any(|k| k.0 == r.key) { let inv = s.is_inverted(&r.key); keys.push((r.key, r.on != inv)); }
        }
    }
    let mut wrong = vec![];
    for (key, want) in &keys {
        let want = *want;
        for lit in [true, false] {
            let pat = format!("\"{key}\", {lit})");
            for (at, _) in src.match_indices(&pat) {
                let before = &src[at.saturating_sub(24)..at];
                if before.contains("bool") && lit != want { wrong.push(format!("{key}: a reader says {lit}, the row shows {want}")); }
            }
        }
    }
    assert!(wrong.is_empty(), "defaults that disagree (fix the reader or settings::ROW_DEFAULTS):\n{}", wrong.join("\n"));
}

#[test]
fn group_by_date_shows_on_like_the_list_and_a_change_is_saved() {
    let scope = settings::CacheScope::new();
    let mut cfg = crate::ai::Config::default();
    let mut s = Settings::load();
    // a fresh profile: the list is grouped, and the row says so
    assert!(s.flag("groupListByDate"));
    assert!(row_on(&s, "message_list", "groupListByDate").on);
    // the limit on the calendar's hours is off until chosen, as the calendar draws it
    assert!(!row_on(&s, "calendar", "calendarLimitHours").on);
    s.set("groupListByDate", json!(false), &mut cfg);
    let disk: Map<String, Value> = serde_json::from_str(&std::fs::read_to_string(scope.file()).unwrap()).unwrap();
    assert_eq!(disk["groupListByDate"], json!(false));
    let again = Settings::load();
    assert!(!again.flag("groupListByDate"));
    assert!(!row_on(&again, "message_list", "groupListByDate").on);
}

#[test]
fn the_inbox_type_works_in_every_layout_and_shows_what_applies() {
    let mut cfg = crate::ai::Config::default();
    let mut s = Settings::with_prefs(Map::new());
    let chosen = |s: &Settings| { let r = row_on(s, "message_list", "mvInboxType"); r.options[r.index as usize].clone() };
    assert_eq!(settings::inbox_type(&s.prefs), "default");
    assert_eq!(chosen(&s), "Default");
    // the section size only means something for the unread-first Inbox
    assert!(page_rows(&s, "message_list").iter().any(|r| r.key == "mvUnreadSectionSize"));
    s.set("mvInboxType", s.select_value("mvInboxType", 1), &mut cfg);
    assert_eq!(settings::inbox_type(&s.prefs), "unread-first");
    assert_eq!(chosen(&s), "Unread first");
    assert!(page_rows(&s, "message_list").iter().any(|r| r.key == "mvUnreadSectionSize"));
    // a profile that chose Bulwark's Mountain View layout keeps its unread-first Inbox
    let old = Settings::with_prefs([("interfaceLayout".to_string(), json!("mountain-view"))].into_iter().collect());
    assert_eq!(settings::inbox_type(&old.prefs), "unread-first");
    assert_eq!(chosen(&old), "Unread first");
    // and the layout row, which moved nothing, is gone
    assert!(!page_rows(&old, "appearance").iter().any(|r| r.key == "interfaceLayout"));
}

#[test]
fn every_setting_has_one_page() {
    let s = Settings::with_prefs(Map::new());
    let mut seen: std::collections::HashMap<String, String> = Default::default();
    let mut twice = vec![];
    for (id, ..) in s.tab_list() {
        for r in page_rows(&s, &id).into_iter().filter(|r| !r.key.is_empty() && r.kind != "section") {
            if let Some(other) = seen.insert(r.key.clone(), id.clone()) { twice.push(format!("{} on {other} and {id}", r.key)); }
        }
    }
    assert!(twice.is_empty(), "settings shown on two pages:\n{}", twice.join("\n"));
    for key in ["fontSize", "plainTextFont", "sendConfirmation", "confirmDelete", "confirmArchive", "mailViewMode", "spellCheck"] {
        assert!(seen.contains_key(key), "{key} has no page");
    }
    // Bulwark's Accessibility homes (settings-plan.md lane 10)
    for key in ["fontSize", "mailTextScale", "mailViewMode", "plainTextFont", "showRowActionButton", "unreadCountStyle",
        "toastDuration", "sendConfirmation", "confirmDelete", "confirmArchive"] {
        assert_eq!(seen.get(key).map(String::as_str), Some(settings::page::ACCESSIBILITY), "{key}");
    }
}

#[test]
fn accessibility_and_appearance_sections_follow_bulwark() {
    let s = Settings::with_prefs(Map::new());
    let heads = |id: &str| -> Vec<String> { page_rows(&s, id).into_iter().filter(|r| r.kind == "section").map(|r| r.label).collect() };
    assert_eq!(heads(settings::page::APPEARANCE), ["Light or dark", "Colour", "Text & motion", "Layout", "Sidebar", "Shape"]);
    assert_eq!(heads(settings::page::ACCESSIBILITY), ["Text and reading", "Colour and contrast", "Motion", "Keyboard and focus",
        "Pointer and touch", "Mail", "Timing and mistakes", "Alerts and distractions", "Reset"]);
    assert!(!heads(settings::page::NOTIFICATIONS).iter().any(|h| h == "In-app notices"));
    let section_of = |id: &str, key: &str| -> String {
        let mut cur = String::new();
        for r in page_rows(&s, id) {
            if r.kind == "section" { cur = r.label; } else if r.key == key { return cur; }
        }
        panic!("{key} not on {id}")
    };
    for (key, head) in [("fontSize", "Text and reading"), ("plainTextFont", "Text and reading"), ("showRowActionButton", "Pointer and touch"),
        ("mailViewMode", "Mail"), ("mailTextScale", "Mail"), ("toastDuration", "Timing and mistakes"), ("sendConfirmation", "Timing and mistakes"),
        ("confirmDelete", "Timing and mistakes"), ("confirmArchive", "Timing and mistakes"), ("unreadCountStyle", "Alerts and distractions")] {
        assert_eq!(section_of(settings::page::ACCESSIBILITY, key), head, "{key}");
    }
}

/// After every move (lanes 1-13): no page ends on a heading or shows two headings in a row unless the
/// heading carries its own line (a note), and the Accessibility schema keeps no keyless "info" row that
/// only points to another page.
#[test]
fn no_page_has_an_empty_heading_and_accessibility_has_no_pointer_rows() {
    let s = Settings::with_prefs(Map::new());
    for (id, ..) in s.tab_list() {
        let rows = page_rows(&s, &id);
        for (i, r) in rows.iter().enumerate() {
            if r.kind == "section" && r.desc.is_empty() {
                assert!(rows.get(i + 1).is_some_and(|n| n.kind != "section"), "{id}: heading {:?} has no rows", r.label);
            }
        }
    }
    let schema = settings::schema_value();
    let tab = schema["tabs"].as_array().unwrap().iter().find(|t| t["id"] == "accessibility").unwrap();
    let pointers: Vec<&str> = tab["rows"].as_array().unwrap().iter()
        .filter(|r| r["kind"] == "info" && r["key"].as_str().unwrap_or("").is_empty() && r["label"] != "Keyboard shortcuts")
        .filter_map(|r| r["label"].as_str()).collect();
    assert!(pointers.is_empty(), "pointer rows left: {pointers:?}");
}

#[test]
fn the_pages_are_few_and_none_is_empty() {
    // the target structure has 22 pages here (settings-plan.md §3; lane 6 added Desktop app, lane 7 merged Deleting & retention into Message list)
    assert!(settings::PAGES.len() <= 22);
    let mut p = crate::ui::settings_page::Page::new(false, acc());
    let ids: Vec<String> = p.tabs.iter().map(|t| t.id.clone()).collect();
    // the demo's list: no keystore pages
    assert!(!ids.iter().any(|i| i == "ai"));
    // the demo has no session capabilities: it keeps every page (L11)
    assert_eq!(p.shown().len(), ids.len());
    for id in &ids {
        assert!(p.open_id(id), "{id}");
        let settings = p.rows.iter().filter(|r| r.kind != "section").count();
        // a note is a heading with a line, or a plain line in the page's box (Recover deleted items)
        let notes = p.rows.iter().filter(|r| (r.kind == "section" && !r.desc.is_empty()) || (r.kind == "value" && r.text.is_empty() && r.desc.is_empty())).count();
        assert!(settings >= 3 || notes > 0, "{id} shows almost nothing: {:?}", p.rows.iter().map(|r| &r.label).collect::<Vec<_>>());
        assert!(!p.rows.iter().any(|r| r.label == "Loading…"), "{id} says Loading… without a server");
        assert!(!p.title.is_empty(), "{id} has a title");
    }
    // without the keystore the admin key is not offered
    assert!(p.open_id("admin"));
    assert!(!p.rows.iter().any(|r| r.key == "admin.key"));
}

/// Lane 1 of the reorganisation (settings-plan.md §7, F67): every page and every id the later
/// lanes move pages to is a `settings::page` constant, so a rename changes one place.
#[test]
fn page_ids_are_constants_and_labels_follow_bulwark() {
    use settings::page;
    use crate::ui::settings_page::{subtitle, tab_icon};
    let current = [page::ACCOUNT, page::SECURITY, page::GENERAL, page::DESKTOP, page::APPEARANCE, page::NOTIFICATIONS,
        page::ACCESSIBILITY, page::MESSAGE_LIST, page::PRIVACY, page::READING, page::COMPOSING, page::FILTERS, page::VACATION, page::RECOVERY, page::FOLDERS,
        page::CALENDAR, page::CONTACTS, page::FILES, page::AI, page::BACKUP, page::TROUBLESHOOTING, page::ABOUT];
    let ids: Vec<&str> = settings::PAGES.iter().map(|p| p.id).collect();
    assert_eq!(ids.len(), current.len());
    for id in current { assert!(ids.contains(&id), "{id} is a page"); }
    for id in &ids {
        // General's and Troubleshooting's approved mockups have no line under their title (Troubleshooting says which data it acts on instead)
        assert!(matches!(*id, page::GENERAL | page::TROUBLESHOOTING) || !subtitle(id).is_empty(), "{id} has a subtitle");
        assert!(*id == page::GENERAL || tab_icon(id) != crate::ui::icons::GEAR, "{id} has its own icon");
    }
    // the target ids that are not pages yet still open their page as aliases
    for (future, today) in [(page::ORGANIZE, Some(page::FOLDERS))] {
        assert!(!ids.contains(&future), "{future} is not a page yet");
        assert_eq!(settings::page_def(future).map(|p| p.id), today, "{future}");
    }
    // lane 4: Account took in Addresses & signatures; the old id still opens it
    assert!(!ids.contains(&page::ADDRESSES));
    assert_eq!(settings::page_def(page::ADDRESSES).map(|p| p.id), Some(page::ACCOUNT));
    assert_eq!(settings::page_def("identities").map(|p| p.id), Some(page::ACCOUNT));
    // lane 7: Message list took in Deleting & retention; its old id and name still find it
    assert!(!ids.contains(&page::RETENTION));
    assert_eq!(settings::page_def(page::RETENTION).map(|p| p.id), Some(page::MESSAGE_LIST));
    assert!(settings::page_def(page::MESSAGE_LIST).unwrap().earlier_names.contains(&"Deleting & retention"));
    let mut ml = crate::ui::settings_page::Page::new(false, acc());
    assert!(ml.open_id(page::RETENTION));
    assert_eq!(ml.tab_id(), page::MESSAGE_LIST);
    let section_of = |ml: &crate::ui::settings_page::Page, key: &str| {
        let at = ml.rows.iter().position(|r| r.key == key).unwrap_or_else(|| panic!("{key} is on Message list"));
        ml.rows[..at].iter().rev().find(|r| r.kind == "section").map(|r| r.label.to_string()).unwrap_or_default()
    };
    for key in ["deleteAction", "archiveMode", "confirmBulkDelete", "permanentlyDeleteJunk"] {
        assert_eq!(section_of(&ml, key), "Deleting & archiving", "{key}");
    }
    for key in ["retentionTrashDays", "retentionJunkDays"] {
        assert_eq!(section_of(&ml, key), "Retention", "{key}");
    }
    for key in ["emailsPerPage", "searchDefaultScope", "clearSearchOnFolderChange"] {
        assert_eq!(section_of(&ml, key), "Loading & search", "{key}");
    }
    assert_eq!(section_of(&ml, "disableThreading"), "Display");
    // Reading owns the download settings. Scores are available in message details.
    let mut rd = crate::ui::settings_page::Page::new(false, acc());
    assert!(rd.open_id(page::READING));
    for key in ["filenameSpaceReplacement", "filenameLowercase", "filenameStripDiacritics", "filenameCollapseSeparators", "postExportAction"] {
        assert_eq!(section_of(&rd, key), "Downloads", "{key}");
    }
    assert!(!rd.rows.iter().any(|row| row.key == "spam.showClean"));
    assert_eq!(settings::page_def("spam").map(|p| p.id), Some(page::MESSAGE_LIST));
    let mut files = crate::ui::settings_page::Page::new(false, acc());
    assert!(files.open_id(page::FILES));
    assert!(!files.rows.is_empty());
    assert!(files.rows.iter().all(|r| r.key != "postExportAction" && !(r.kind == "section" && r.label == "Downloads")));
    let label = |id| settings::page_def(id).unwrap().label;
    assert_eq!(label(page::ACCOUNT), "Account");
    assert_eq!(label(page::SECURITY), "Password & sign-in");
    assert_eq!(label(page::BACKUP), "Backup & sync");
    assert_eq!(label(page::TROUBLESHOOTING), "Troubleshooting");
    assert_eq!(label(page::ABOUT), "About & updates");
    // no earlier name is a current label
    for p in &settings::PAGES {
        for name in p.earlier_names { assert!(!settings::PAGES.iter().any(|q| q.label == *name), "{name}"); }
    }
    // nav headings: none / Mail / Apps / none
    let tabs = Settings::with_prefs(Default::default()).tab_models();
    let heads: Vec<&str> = tabs.iter().map(|t| t.header.as_str()).filter(|h| !h.is_empty()).collect();
    assert_eq!(heads, ["Mail", "Apps", "-"]);
    // search still finds pages by the names they had
    let mut p = crate::ui::settings_page::Page::new(false, acc());
    for (q, id) in [("accounts", page::ACCOUNT), ("security", page::SECURITY), ("sync & backup", page::BACKUP), ("password", page::SECURITY),
        ("backup & reset", page::TROUBLESHOOTING), ("about & backup", page::ABOUT),
        ("addresses & signatures", page::ACCOUNT)] {
        p.search(q);
        assert!(p.shown().iter().any(|&i| p.tabs[i].id == id), "{q} finds {id}");
    }
}

#[test]
fn the_old_page_ids_open_their_new_page_and_search_finds_rows_there() {
    // lane 2 (settings-plan.md §6.2): `privacy` and `backup` changed meaning; the old `sync` and
    // `admin` still open their page, and a keyed `privacy/<key>` link routes by the key
    for (old, new) in [("message_list", "message_list"), ("vacation", "vacation"), ("filters", "filters"), ("rules", "filters"), ("organize", "folders"),
        ("recover", "recovery"), ("recovery", "recovery"), ("calendars", "calendar"), ("addressbooks", "contacts"), ("desktop", "desktop"), ("spam", "message_list"),
        ("security", "security"), ("admin", "security"), ("privacy", "privacy"), ("sync", "backup"), ("backup", "backup"),
        ("about", "about"), ("troubleshooting", "troubleshooting")] {
        assert_eq!(settings::page_def(old).map(|d| d.id), Some(new), "{old}");
    }
    let mut p = crate::ui::settings_page::Page::new(false, acc());
    assert!(p.open_id("accessibility"));
    let shown = |p: &crate::ui::settings_page::Page| p.shown().iter().map(|&i| p.tabs[i].id.clone()).collect::<Vec<_>>();
    p.search("undo send");
    assert_eq!(shown(&p), ["composing"]);
    assert_eq!(p.tab_id(), "composing");
    assert!(p.rows.iter().any(|r| r.key == "sendDelaySeconds"));
    p.search("trash retention");
    assert!(shown(&p).contains(&settings::page::MESSAGE_LIST.to_string()));
    p.search("out of office");
    assert!(shown(&p).contains(&"vacation".to_string()));
    p.search("refresh cached data");
    assert_eq!(shown(&p), ["troubleshooting"]);
    p.search("check for updates");
    assert!(shown(&p).contains(&"about".to_string()));
    // lane 12: Bulwark's word-prefix rule finds the words in any order within one row, so a
    // Composing row whose description has "start", "when", "you" and "signature" matches too
    p.search("start when you sign in");
    assert_eq!(shown(&p).first().map(String::as_str), Some(settings::page::DESKTOP));
    assert!(p.rows.iter().any(|r| r.key == "desktop.startAtLogin"));
    p.search("");
    assert_eq!(p.shown().len(), p.tabs.len());
}

#[test]
fn a_bulwark_import_turns_the_unread_first_inbox_on_only_when_it_was_chosen() {
    let m = |v: Value| v.as_object().unwrap().clone();
    // Bulwark stores its default for everyone: not chosen, so it goes
    let mut p = m(json!({"mvInboxType": "unread-first", "theme": "dark"}));
    settings::migrate_inbox_type(&mut p);
    assert!(!p.contains_key("mvInboxType"));
    // its Mountain View layout was chosen, or the Inbox type itself: kept
    let mut mountain = m(json!({"mvInboxType": "unread-first", "interfaceLayout": "mountain-view"}));
    settings::migrate_inbox_type(&mut mountain);
    assert_eq!(mountain["mvInboxType"], json!("unread-first"));
    let mut chosen = m(json!({"mvInboxType": "unread-first", "explicitSettings": ["mvInboxType"]}));
    settings::migrate_inbox_type(&mut chosen);
    assert_eq!(chosen["mvInboxType"], json!("unread-first"));
    let mut other = m(json!({"mvInboxType": "unread-first", "explicitSettings": ["theme"]}));
    settings::migrate_inbox_type(&mut other);
    assert!(!other.contains_key("mvInboxType"));
    // through an import: a Bulwark file keeps the plain Inbox, mdmail's own export keeps the choice
    let mut s = Settings::with_prefs(Map::new());
    s.import(&json!({"mvInboxType": "unread-first", "theme": "dark", "showPreview": true})).unwrap();
    assert_eq!(settings::inbox_type(&s.prefs), "default");
    let mut s = Settings::with_prefs(Map::new());
    s.import(&json!({"version": 2, "settings": {"mvInboxType": "unread-first", "interfaceLayout": "mountain-view"}})).unwrap();
    assert_eq!(settings::inbox_type(&s.prefs), "unread-first");
    let mut s = Settings::with_prefs(Map::new());
    s.import(&json!({"app": "mdmail", "settings": {"mvInboxType": "unread-first"}})).unwrap();
    assert_eq!(settings::inbox_type(&s.prefs), "unread-first");
}

// ---------------- the calendar page takes Settings > Calendar ----------------

/// What a user does on the calendar page before it is looked at.
#[derive(Clone, Copy, Debug)]
enum CalDo {
    Nothing,
    /// The pointer comes to rest on a timed event (and the preview's delay runs out, if `wait`).
    Hover { wait: bool },
    /// The wheel: across (`dx`, later dates) and down.
    Wheel(f32, f32),
    /// Nothing, and the page is left in the view its settings open it in (Calendar opens in).
    Opened,
    /// The page's New event: the editor it asks for opens on these times (Default event length).
    NewEvent,
}

/// The calendar page with the mockups' demo calendars, given settings `s` the way the window
/// gives them (`calendar::cal_prefs_of` into `Page::apply_prefs`), in `view`, after `act`, drawn
/// into a picture: its pixels and the page's state.
fn cal_picture(s: &Settings, view: crate::ui::calendar_page::View, act: CalDo) -> (Vec<u8>, Value) {
    use crate::ui::calendar_page::{self as cp, CalInfo, Group, Page};
    use mdshared_ui::gfx::{Painter, Rect};
    let today = crate::ui::demo_cal::mock_today();
    let data = crate::ui::demo_cal::data(0, today).expect("the demo's calendars");
    let mut prefs = crate::calendar::cal_prefs_of(s);
    let mut page = Page::new(today, today.and_hms_opt(10, 42, 0).unwrap());
    page.frozen = true;
    page.apply_prefs(&prefs, false);
    if !matches!(act, CalDo::Opened) { page.set_view(view); }
    page.cals = data.cals.iter().map(|c| {
        let id = c["id"].as_str().unwrap_or("").to_string();
        CalInfo { name: c["name"].as_str().unwrap_or("").into(), color: cp::color_of(&data.cals, &id), shown: c["isVisible"] != false, writable: true, group: Group::Mine, tasks: false, id }
    }).collect();
    // the grid shows events only (as the mockups' demo does)
    prefs.tasks_on_calendar = false;
    prefs.birthdays = false;
    let expand = |page: &mut Page| { let (f, t) = page.range(); page.occs = crate::calendar::expand(&data.events, &[], &prefs, f, t); };
    expand(&mut page);
    let (w, h) = (1300u32, 820u32);
    let pal = crate::ui::metrics::Colours::new(false);
    let m = crate::ui::metrics::Metrics::DEFAULT;
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut draw = |page: &mut Page| {
        let mut bmp = mdshared_text::Bitmap::new(w, h);
        bmp.clear([255, 255, 255]);
        {
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            page.draw(&mut p, &pal, Rect::new(0.0, 40.0, 260.0, h as f32 - 40.0), Rect::new(260.0, 40.0, w as f32 - 260.0, h as f32 - 40.0), Rect::new(0.0, 0.0, w as f32, h as f32), &m, false);
        }
        bmp.pixels
    };
    draw(&mut page);
    match act {
        CalDo::Nothing | CalDo::Opened => {}
        CalDo::Hover { wait } => {
            let id = page.visible_occs().into_iter().find(|o| !o.all_day && page.rect_of_event(&o.id).is_some()).map(|o| o.id).expect("a timed event on screen");
            let r = page.rect_of_event(&id).unwrap();
            page.pointer_move(r.x + r.w / 2.0, r.y + r.h / 2.0);
            if page.take_peek_arm().is_some() && wait { page.peek_fire(); }
        }
        CalDo::Wheel(dx, dy) => { page.wheel(dx, dy); }
        CalDo::NewEvent => {}
    }
    expand(&mut page);
    let mut px = draw(&mut page);
    // the new event's length is what the page hands the editor: it counts as what the page shows
    if let (CalDo::NewEvent, cp::Act::New(start, end, _)) = (act, page.new_event()) { px.extend((end - start).num_minutes().to_le_bytes()); }
    (px, page.state_json())
}

/// Every row of Settings > Calendar's Views and Working days changes what the calendar page
/// shows: the page is drawn with the row as a fresh profile has it and with the row changed (by
/// the row's own setter), and the two pictures must differ. A row that is read but never used by
/// the page (the old dead rows: Limit visible hours, Light event colors, Free scrolling...) fails
/// here, and so does a new row nobody has given a case.
#[test]
fn every_calendar_view_row_changes_the_calendar_page() {
    // the pictures compared are drawn at one shadow scale: no shadow test changes it meanwhile
    let _scale = crate::ui::elevation::scale_lock::hold();
    use crate::ui::calendar_page::View;
    // the row, its changed value, other rows it needs (set on both sides), the view, the doing
    let cases: Vec<(&str, Value, Vec<(&str, Value)>, View, CalDo)> = vec![
        ("calendarViewMode", json!("week"), vec![], View::Month, CalDo::Opened),
        ("calendarViewMode", json!("agenda"), vec![], View::Month, CalDo::Opened),
        ("calendarDayStartHour", json!(10), vec![], View::Week, CalDo::Nothing),
        ("calendarDayStartHour", json!(10), vec![("calendarLimitHours", json!(true))], View::Day, CalDo::Nothing),
        ("calendarLimitHours", json!(true), vec![], View::Week, CalDo::Nothing),
        ("calendarDayEndHour", json!(15), vec![("calendarLimitHours", json!(true))], View::Week, CalDo::Nothing),
        ("calendarHideNonWorkingDays", json!(true), vec![], View::Week, CalDo::Nothing),
        ("showWeekNumbers", json!(true), vec![], View::Week, CalDo::Nothing),
        ("showTimeInMonthView", json!(true), vec![], View::Month, CalDo::Nothing),
        ("calendarMonthTimedEvents", json!("text"), vec![], View::Month, CalDo::Nothing),
        ("calendarMonthTimedEvents", json!("dot"), vec![], View::Month, CalDo::Nothing),
        ("calendarTintedEvents", json!(false), vec![], View::Week, CalDo::Nothing),
        ("calendarTintedEvents", json!(false), vec![], View::Month, CalDo::Nothing),
        ("calendarFreeScroll", json!(false), vec![], View::Month, CalDo::Wheel(0.0, 48.0)),
        ("calendarFreeScroll", json!(false), vec![], View::Week, CalDo::Wheel(48.0, 0.0)),
        ("calendarHoverPreview", json!("off"), vec![], View::Week, CalDo::Hover { wait: true }),
        ("calendarHoverPreview", json!("instant"), vec![], View::Week, CalDo::Hover { wait: false }),
        ("defaultEventLength", json!(30), vec![], View::Week, CalDo::NewEvent),
    ];
    let _scope = settings::CacheScope::new();
    let mut cfg = crate::ai::Config::default();
    let fresh = Settings::with_prefs(Map::new());
    // the rows of the two groups the calendar page draws from
    let mut rows = vec![];
    let mut group = String::new();
    for r in page_rows(&fresh, "calendar") {
        if r.kind == "section" { group = r.label.clone(); continue; }
        if (group == "Views" || group == "Working days") && !r.key.is_empty() { rows.push(r); }
    }
    for want in ["defaultEventLength", "calendarLimitHours", "calendarDayStartHour", "calendarDayEndHour", "calendarHideNonWorkingDays", "calendarTintedEvents", "calendarMonthTimedEvents", "calendarFreeScroll", "calendarHoverPreview", "workday:1"] {
        assert!(rows.iter().any(|r| r.key == want), "{want} is not shown under Calendar > Views / Working days");
    }
    let mut dead = vec![];
    for r in &rows {
        // a working day: its switch flipped, with non-working days hidden and without
        let mine: Vec<(Value, Vec<(&str, Value)>, View, CalDo)> = if r.key.starts_with("workday:") {
            vec![(json!(!r.on), vec![("calendarHideNonWorkingDays", json!(true))], View::Week, CalDo::Nothing),
                 (json!(!r.on), vec![], View::Week, CalDo::Nothing)]
        } else {
            cases.iter().filter(|c| c.0 == r.key).map(|c| (c.1.clone(), c.2.clone(), c.3, c.4)).collect()
        };
        if mine.is_empty() { dead.push(format!("{} ({}): no case; give it one that shows its effect on the page", r.key, r.label)); continue; }
        for (value, needs, view, act) in mine {
            let mut base = Settings::with_prefs(Map::new());
            for (k, v) in &needs { base.set(k, v.clone(), &mut cfg); }
            let mut changed = Settings::with_prefs(base.prefs.clone());
            changed.set(&r.key, value.clone(), &mut cfg);
            let (a, sa) = cal_picture(&base, view, act);
            let (b, sb) = cal_picture(&changed, view, act);
            if a == b { dead.push(format!("{} = {value} with {needs:?} in {view:?} after {act:?}: the page looks the same\n  before {sa}\n  after  {sb}", r.key)); }
        }
    }
    assert!(dead.is_empty(), "Settings > Calendar rows that do not change the calendar page:\n{}", dead.join("\n"));
}

// ---------------- settings that did nothing are gone, and old data that holds them still loads ----------------

fn schema_text() -> String { include_str!("../ui/settings-schema.json").to_string() }

#[test]
fn removed_settings_have_no_row_no_default_and_no_sync() {
    let schema = schema_text();
    let s = Settings::with_prefs(Map::new());
    let shown: Vec<String> = settings::PAGES.iter().flat_map(|p| page_rows(&s, p.id)).map(|r| r.key).collect();
    for key in settings::REMOVED_KEYS {
        assert!(!schema.contains(&format!("\"key\": \"{key}\"")), "{key} is still a schema row");
        assert!(!shown.iter().any(|k| k == key), "{key} is shown");
        assert!(!crate::a11y::DEFAULTS.iter().any(|d| d.0 == key), "{key} is still an accessibility default");
        assert!(!crate::settings_sync::is_synced(key), "{key} still syncs");
        assert!(!crate::settings_sync::is_preference(key), "{key} is still a known preference of the sync");
        assert!(!crate::a11y::reset_keys().contains(&key), "{key} is still reset by Reset accessibility settings");
    }
    // what stays: the interface layout's Mountain View value (the unread-first Inbox), the spelling
    // control that the proofreading row stands for, and the Files object
    assert!(schema.contains("Check spelling and grammar while I type"), "the row that stands for the spelling control");
    assert!(shown.iter().any(|k| k == "spellCheck"));
    assert!(!settings::removed_key("interfaceLayout") && !settings::removed_key("proofreading") && !settings::removed_key("filesSettings"));
    // the dead heading and the cut layout
    assert!(!schema.contains("Shared with me"));
    assert!(!schema.contains("Reading pane at bottom") && !schema.contains("\"horizontal\""));
    let layout = row_on(&s, "appearance", "mailLayout");
    assert_eq!(layout.options, ["Split pane", "Focused list"]);
}

#[test]
fn a_saved_bottom_reading_pane_is_split_pane() {
    let mut p = Map::new();
    p.insert("mailLayout".into(), json!("horizontal"));
    assert_eq!(settings::mail_layout(&p), "split");
    let s = Settings::with_prefs(p);
    let r = row_on(&s, "appearance", "mailLayout");
    assert_eq!(r.options[r.index as usize], "Split pane");
    p = Map::new();
    p.insert("mailLayout".into(), json!("focus"));
    assert_eq!(settings::mail_layout(&p), "focus");
    assert_eq!(settings::mail_layout(&Map::new()), "split");
    // the profile's own file: read as Split pane, and everything else in it is kept as it was
    let scope = settings::CacheScope::new();
    std::fs::write(scope.file(), json!({"mailLayout": "horizontal", "theme": "light", "focusRing": "thick", "debugMode": true}).to_string()).unwrap();
    let loaded = Settings::load();
    assert_eq!(loaded.str("mailLayout", ""), "split");
    assert_eq!(settings::mail_layout_pref(), "split");
    assert_eq!(loaded.str("theme", ""), "light");
    assert_eq!(loaded.prefs["focusRing"], json!("thick"), "an old key is left in the file, not read");
    // a backup
    for v in [json!({"app": "mdmail", "settings": {"mailLayout": "horizontal"}}), json!({"mailLayout": "horizontal", "theme": "dark"})] {
        let mut other = Settings::with_prefs(Map::new());
        other.import(&v).unwrap();
        assert_eq!(other.str("mailLayout", ""), "split");
    }
}

#[test]
fn a_backup_that_holds_removed_settings_imports_without_them() {
    let mut old = Map::new();
    for key in settings::REMOVED_KEYS { old.insert(key.to_string(), json!(true)); }
    old.insert("theme".into(), json!("light"));
    old.insert("interfaceLayout".into(), json!("mountain-view"));
    old.insert("explicitSettings".into(), json!(["theme", "focusRing", "debugMode"]));
    for backup in [json!({"app": "mdmail", "version": 1, "settings": old}), Value::Object(old.clone())] {
        let mut s = Settings::with_prefs(Map::new());
        let summary = s.import_backup_for(&backup, None).expect("loads without error");
        assert!(summary.applied);
        assert!(summary.message().contains(&format!("{} retired settings skipped", settings::REMOVED_KEYS.len())), "{}", summary.message());
        for key in settings::REMOVED_KEYS { assert!(!s.prefs.contains_key(key), "{key} was taken"); }
        assert_eq!(s.str("theme", ""), "light");
        assert_eq!(s.prefs["explicitSettings"], json!(["theme"]));
        // the one that still means something is kept, and does what it did
        assert_eq!(settings::inbox_type(&s.prefs), "unread-first");
        // and what is exported is without them
        let exported = s.export();
        for key in settings::REMOVED_KEYS { assert!(exported["settings"].get(key).is_none(), "{key} was exported"); }
    }
    // a file of nothing else is still a backup, and imports nothing
    let mut s = Settings::with_prefs(Map::new());
    let only = s.import_backup_for(&json!({"focusRing": "thick", "uiStyle": "nordic"}), None).expect("a flat file of old keys is not an error");
    assert!(!only.applied && only.message().contains("2 retired settings skipped"), "{}", only.message());
    assert!(s.prefs.is_empty());
    // a settings file that holds them loads, and a save keeps what else it has
    let scope = settings::CacheScope::new();
    std::fs::write(scope.file(), json!({"focusRing": "thick", "proInterface": true, "theme": "warm"}).to_string()).unwrap();
    let mut loaded = Settings::load();
    assert_eq!(loaded.str("theme", ""), "warm");
    loaded.remember("density", json!("compact"));
    let disk: Map<String, Value> = serde_json::from_str(&std::fs::read_to_string(scope.file()).unwrap()).unwrap();
    assert_eq!(disk["theme"], json!("warm"));
    assert_eq!(disk["density"], json!("compact"));
}

#[test]
fn accessibility_reset_puts_back_exactly_its_page_rows() {
    let _scope = settings::CacheScope::new();
    let mut s = Settings::with_prefs(Map::new());
    let page_keys: Vec<String> = page_rows(&s, "accessibility").into_iter().map(|r| r.key).collect();
    // exactly the page's rows, no more, no less
    let mut shown: Vec<&str> = page_keys.iter().map(String::as_str).filter(|k| !k.is_empty() && *k != "a11y.reset").collect();
    let mut reset = crate::a11y::reset_keys();
    shown.sort_unstable();
    reset.sort_unstable();
    assert_eq!(reset, shown);
    assert!(!crate::a11y::reset_keys().contains(&"doNotDisturb"), "Do not disturb belongs to Notifications");
    let before = serde_json::json!({
        "underlineLinks": true, "mailTextScale": 2, "fontSize": "huge", "plainTextFont": "mono",
        "mailViewMode": "plain", "confirmDelete": true, "doNotDisturb": true, "theme": "light",
    });
    s.prefs = before.as_object().unwrap().clone();
    let start = s.prefs.clone();
    s.set("a11y.reset", serde_json::Value::Null, &mut crate::ai::Config::default());
    let changed = settings::changed_keys(&start, &settings::snapshot());
    assert_eq!(changed, ["confirmDelete", "fontSize", "mailTextScale", "mailViewMode", "plainTextFont", "underlineLinks"]);
    let after = settings::snapshot();
    for k in ["doNotDisturb", "theme"] { assert_eq!(after.get(k), start.get(k), "{k}"); }
}

#[test]
fn a_reset_reports_every_key_it_changed_and_an_import_only_those_it_moved() {
    let _files = settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
    let _scope = settings::CacheScope::new();
    let mut s = Settings::with_prefs(Map::new());
    s.prefs = serde_json::json!({"theme": "light", "fontSize": "huge", "density": "compact", "mailLayout": "focus"}).as_object().unwrap().clone();
    let before = s.prefs.clone();
    s.reset();
    let after = settings::snapshot();
    assert_eq!(settings::changed_keys(&before, &after), ["density", "fontSize", "mailLayout", "theme"]);
    // importing a file that sets one new value and repeats another moves only the first
    let now = after.as_ref().clone();
    let mut s = Settings::with_prefs(now.clone());
    s.import_backup_for(&serde_json::json!({"app": "mdmail", "version": 1, "settings": {"fontSize": "large", "theme": "dark"}}), None).unwrap();
    let mid = settings::snapshot();
    assert_eq!(settings::changed_keys(&now, &mid), ["fontSize", "theme"]);
    let mut s = Settings::with_prefs(mid.as_ref().clone());
    s.import_backup_for(&serde_json::json!({"app": "mdmail", "version": 1, "settings": {"fontSize": "large"}}), None).unwrap();
    assert!(settings::changed_keys(&mid, &settings::snapshot()).is_empty());
}

/// Lane 3 of the reorganisation: the privacy rows are on their own page, off Reading and Composing.
#[test]
fn privacy_rows_live_on_the_privacy_page_only() {
    use settings::page;
    let mut p = crate::ui::settings_page::Page::new(false, acc());
    let keys = |p: &crate::ui::settings_page::Page| p.rows.iter().map(|r| r.key.clone()).collect::<Vec<_>>();
    let moved = ["externalContentPolicy", "requestReadReceiptDefault", "readReceiptResponse", "senderFavicons", "gravatarAvatars"];
    assert!(p.open_id(page::PRIVACY));
    assert_eq!(p.tab_id(), page::PRIVACY);
    let privacy = keys(&p);
    for key in moved { assert!(privacy.iter().any(|k| k == key), "{key} is on Privacy & security"); }
    assert!(p.rows.iter().any(|r| r.label == "Trusted senders"));
    // the sections follow the plan: Images & external content, Read receipts, Sender pictures
    let heads: Vec<&str> = p.rows.iter().filter(|r| r.kind == "section").map(|r| r.label.as_str()).collect();
    let at = |name: &str| heads.iter().position(|h| *h == name).unwrap_or_else(|| panic!("{name} in {heads:?}"));
    assert!(at("Images & external content") < at("Read receipts") && at("Read receipts") < at("Sender pictures"), "{heads:?}");
    let keys_in_order: Vec<&str> = p.rows.iter().map(|r| r.key.as_str()).collect();
    let key_at = |k: &str| keys_in_order.iter().position(|x| *x == k).unwrap();
    assert!(key_at("requestReadReceiptDefault") < key_at("senderFavicons") && key_at("readReceiptResponse") < key_at("senderFavicons"));
    for other in [page::READING, page::COMPOSING] {
        assert!(p.open_id(other));
        let rows = keys(&p);
        for key in moved { assert!(!rows.iter().any(|k| k == key), "{key} left {other}"); }
        assert!(!p.rows.iter().any(|r| r.label == "Trusted senders"));
    }
    // keyed links for the moved rows open the new page
    for (link, key) in [("reading/externalContentPolicy", "externalContentPolicy"), ("composing/requestReadReceiptDefault", "requestReadReceiptDefault"), ("reading/senderFavicons", "senderFavicons")] {
        assert!(p.open_id(link), "{link}");
        assert_eq!(p.tab_id(), page::PRIVACY, "{link}");
        assert!(p.rows.iter().any(|r| r.key == key));
    }
}
#[test]
fn the_accessibility_reset_says_what_it_resets_and_text_size_reads_old_values() {
    let t = crate::a11y::RESET_TEXT;
    // every key the page shows (but the button) is reset: the text promises "every setting on this page"
    assert!(t.contains("every setting on this page") && t.contains("advanced"));
    let s0 = Settings::with_prefs(Map::new());
    for r in page_rows(&s0, settings::page::ACCESSIBILITY).iter().filter(|r| !r.key.is_empty() && r.kind != "button" && r.kind != "info") {
        assert!(crate::a11y::reset_keys().contains(&r.key.as_str()), "{} is shown on Accessibility but not reset", r.key);
    }
    assert!(t.contains("confirmations"));
    assert!(t.contains("Do not disturb is not changed") && !crate::a11y::reset_keys().contains(&"doNotDisturb"));
    for (stored, shown) in [("extra-large", "Larger (125%)"), ("bogus", "Normal (100%)"), ("huge", "Maximum (200%)")] {
        let s = Settings::with_prefs(serde_json::json!({"fontSize": stored}).as_object().unwrap().clone());
        let r = page_rows(&s, settings::page::ACCESSIBILITY).into_iter().find(|r| r.key == "fontSize").unwrap();
        assert_eq!(r.options[r.index as usize], shown, "{stored}");
    }
}

/// wave4/parity-smalls: Notifications comes before General (Bulwark, settings-plan.md §3 rows 4 and 5).
#[test]
fn notifications_comes_before_general_in_the_top_group() {
    use settings::page;
    let top: Vec<&str> = settings::PAGES.iter().filter(|p| p.group == "top").map(|p| p.id).collect();
    assert_eq!(top, [page::NOTIFICATIONS, page::GENERAL, page::DESKTOP, page::APPEARANCE, page::ACCESSIBILITY]);
    let all: Vec<&str> = settings::PAGES.iter().map(|p| p.id).collect();
    assert_eq!(&all[..5], [page::ACCOUNT, page::SECURITY, page::PRIVACY, page::NOTIFICATIONS, page::GENERAL]);
    // the page list the window shows follows the same order
    let tabs: Vec<String> = Settings::with_prefs(Default::default()).tab_models().into_iter().map(|t| t.id).collect();
    let at = |id: &str| tabs.iter().position(|t| t == id).unwrap();
    assert!(at(page::NOTIFICATIONS) + 1 == at(page::GENERAL));
}

/// wave4/parity-smalls: Composing has Proofreading (spell check, Writing language) after Writing,
/// and the old words still find those rows.
#[test]
fn composing_has_a_proofreading_section_and_the_old_names_still_find_its_rows() {
    let s = Settings::with_prefs(Default::default());
    let rows = page_rows(&s, settings::page::COMPOSING);
    let heads: Vec<&str> = rows.iter().filter(|r| r.kind == "section").map(|r| r.label.as_str()).collect();
    assert_eq!(&heads[..2], ["Writing", "Proofreading"], "{heads:?}");
    let section_of = |key: &str| {
        let at = rows.iter().position(|r| r.key == key).unwrap_or_else(|| panic!("no {key}"));
        rows[..at].iter().rev().find(|r| r.kind == "section").map(|r| r.label.clone()).unwrap()
    };
    assert_eq!(section_of("spellCheck"), "Proofreading");
    assert_eq!(section_of("writingLanguage"), "Proofreading");
    assert_eq!(section_of("plainTextMode"), "Writing");
    assert_eq!(section_of("smartGreetingsEnabled"), "Writing");
    assert!(rows.iter().find(|r| r.key == "spellCheck").is_some_and(|r| r.label == "Underline misspelled words"));
    let mut p = crate::ui::settings_page::Page::new(false, acc());
    for q in ["underline misspelled words", "writing language", "spell check", "proofreading"] {
        p.search(q);
        assert!(p.shown().iter().any(|&i| p.tabs[i].id == settings::page::COMPOSING), "{q}");
        assert!(p.rows.iter().any(|r| r.key == "spellCheck" || r.key == "writingLanguage"), "{q}");
    }
}

/// wave4/parity-smalls: "Request delivery notifications by default" sits in Read receipts next to
/// the read-receipt default, is never synced, and is a switch that saves.
#[test]
fn the_delivery_notification_default_is_in_read_receipts_and_stays_on_this_device() {
    let s = Settings::with_prefs(Default::default());
    let rows = page_rows(&s, settings::page::PRIVACY);
    let key_at = |k: &str| rows.iter().position(|r| r.key == k).unwrap_or_else(|| panic!("no {k}"));
    let head = rows.iter().position(|r| r.kind == "section" && r.label == "Read receipts").unwrap();
    assert!(head < key_at("requestReadReceiptDefault") && key_at("requestReadReceiptDefault") + 1 == key_at("requestDsnDefault"));
    assert!(key_at("requestDsnDefault") < key_at("readReceiptResponse"));
    let r = &rows[key_at("requestDsnDefault")];
    assert_eq!((r.kind.as_str(), r.label.as_str()), ("toggle", "Request delivery notifications by default"));
    assert!(!r.on);
    let on = Settings::with_prefs(json!({"requestDsnDefault": true}).as_object().unwrap().clone());
    assert!(page_rows(&on, settings::page::PRIVACY).into_iter().find(|r| r.key == "requestDsnDefault").unwrap().on);
    // it makes this computer ask other servers for reports: like the read-receipt default, never synced
    assert!(!crate::settings_sync::is_synced("requestDsnDefault"));
}

#[test]
fn trust_book_changes_refresh_current_permissions_only() {
    let reading = include_str!("ui/window/reading.rs");
    let trust = reading.split_once("(\"images\", \"trust\") =>").unwrap().1.split_once("(\"spam\",").unwrap().0;
    assert!(trust.contains("trustbook_done()"), "re-evaluate the open page after adding the sender");
    let view = include_str!("ui/window/settings_view.rs");
    let done = view.split_once("fn trustbook_done()").unwrap().1.split_once("\n}").unwrap().0;
    assert!(done.contains("trustbook::generation() !="), "drop old callbacks at UI delivery");
    let sync = include_str!("ui/window.rs").split_once("fn catch_up_pim(").unwrap().1.split_once("\n    }").unwrap().0;
    assert!(sync.contains("trustbook::refresh("), "contact changes refresh the book");
}
