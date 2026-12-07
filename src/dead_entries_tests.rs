//! Nothing offered may do nothing: every palette command has a handler in the window, and no
//! source line tells the user that something "is not built yet".

use crate::palette::{commands, Ctx};

fn rs_files(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() { rs_files(&p, out); continue; }
        if p.extension().is_some_and(|x| x == "rs") {
            out.push((p.display().to_string(), std::fs::read_to_string(&p).unwrap_or_default()));
        }
    }
}

fn src() -> Vec<(String, String)> {
    let mut v = vec![];
    rs_files(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut v);
    v
}

#[test]
fn every_palette_command_has_a_handler() {
    let overlays = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui/window/overlays.rs")).unwrap();
    let mut ids = std::collections::BTreeSet::new();
    for app in 0..4 {
        for bits in 0..(1u32 << 9) {
            let b = |i: u32| bits & (1 << i) != 0;
            let x = Ctx {
                app, has_mail: b(0), mail_many: b(1), conversation: b(2), mail_unread: b(3), mail_flagged: b(4),
                in_junk: b(5), tasks_enabled: b(6), in_trash: b(7), single_keys: b(8),
                calendars: true, contacts: true, files: true, admin: true, dark: b(0),
                cal_view: (bits % 5) as i32,
                accounts: vec![("a".into(), "A".into()), ("b".into(), "B".into())], account: "a".into(),
                ..Ctx::default()
            };
            for c in commands(&x) { ids.insert(c.id); }
        }
    }
    let settings = Ctx { settings_open: true, settings_tab: "general".into(), settings_tabs: vec![("mail".into(), "Mail".into())], ..Ctx::default() };
    for c in commands(&settings) { ids.insert(c.id); }
    assert!(ids.len() > 30, "the sweep found only {} commands", ids.len());
    let missing: Vec<_> = ids.iter()
        .filter(|id| !id.starts_with("settings:") && !id.starts_with("account:"))
        .filter(|id| !overlays.contains(&format!("\"{id}\"")))
        .collect();
    assert!(missing.is_empty(), "palette commands with no handler in overlays.rs: {missing:?}");
}

#[test]
fn no_entry_says_it_is_not_built_yet() {
    let needle = ["not built", "yet"].join(" ");
    let hits: Vec<_> = src().into_iter()
        .filter(|(path, text)| !path.ends_with("dead_entries_tests.rs") && text.to_lowercase().contains(&needle))
        .map(|(path, _)| path).collect();
    assert!(hits.is_empty(), "text that says something is not built yet: {hits:?}");
}
