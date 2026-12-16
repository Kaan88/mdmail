//! Recover deleted items, Troubleshooting and About & updates: pages of actions and status.
//! Their rows come from the generic white-box machinery; this holds what is specific to them:
//! the line under each title, and the Recover page's notes when the server has nothing to list.

use super::catalog::StorageStatement;
use super::{Painter, NOTE_ROW_HEIGHT};
use crate::settings;
use mdshared_ui::gfx::{Face, Rect};
use crate::ui_types::SettingRow;

/// The pages this module belongs to.
pub(super) fn handles(id: &str) -> bool {
    matches!(id, settings::page::RECOVERY | settings::page::TROUBLESHOOTING | settings::page::ABOUT)
}

/// The line under the title. Recover and Troubleshooting only run actions, so theirs says which
/// data they act on, not where settings are stored; About keeps the storage line.
pub(super) fn statement(id: &str) -> Option<StorageStatement> {
    let (icon, text) = match id {
        settings::page::RECOVERY => (crate::ui::icons::CLOUD, "Recoverable items live in your mail server\u{2019}s archive."),
        settings::page::TROUBLESHOOTING => (crate::ui::icons::MONITOR, "These actions work on this computer\u{2019}s cached data and settings."),
        settings::page::ABOUT => (crate::ui::icons::MONITOR, "Kept on this computer."),
        _ => return None,
    };
    Some(StorageStatement { icon, text: text.into() })
}

/// How many note rows a button row's label needs when it is too long to sit beside its button:
/// the name of a deleted item is the user's own text, so it wraps rather than ending in "\u{2026}".
/// 0 when it fits, and on every other page.
pub(super) fn label_rows(page: &super::Page, p: &mut Painter, row: &SettingRow, rect: Rect, control: Rect) -> usize {
    if !handles(page.tab_id()) || row.kind != "button" || row.label.is_empty() { return 0; }
    let pad = mdshared_ui::settings::INLINE_ROW_PAD_X;
    let beside = if control.w > 0.0 { control.x - rect.x - pad - 12.0 } else { rect.w - 2.0 * pad };
    if p.measure(Face::Ui, 13.5, &row.label).ceil() <= beside.max(1.0) { return 0; }
    let height = p.paragraph_height_wrapped(Face::Ui, 13.0, (rect.w - 2.0 * pad).max(1.0), &row.label, mdshared_ui::gfx::Wrap::Anywhere);
    (height / NOTE_ROW_HEIGHT).ceil().max(1.0) as usize
}

/// How far a wrapped name sits lower in its rows, so it stays close to the line and button it names.
pub(super) fn label_nudge(id: &str, row: &SettingRow) -> f32 {
    if handles(id) && row.kind == "wrapped-label" { 10.0 } else { 0.0 }
}

/// Why this session lacks page `id`, said where a search hit or a link opened it anyway: on
/// Recover a plain line in its box (nothing else is listed), elsewhere a heading above the rows.
pub(super) fn unavailable(id: &str, reason: &str, rows: &mut Vec<SettingRow>) {
    if id == settings::page::RECOVERY {
        *rows = vec![SettingRow { kind: "section".into(), label: crate::server_settings::RECOVER_HEADING.into(), ..Default::default() },
            crate::server_settings::note(reason)];
    } else {
        rows.insert(0, crate::server_settings::unavailable_note(reason));
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{rect_has_rgb, white_boxes_fixture_page};
    use super::statement;
    use super::super::*;
    use serde_json::json;

    fn archived() -> Vec<serde_json::Value> {
        vec![
            json!({"id":"1", "@type":"Email", "subject":"Project handover", "from":"Ellis Morgan", "archivedAt":"2026-12-15T09:40:00Z"}),
            json!({"id":"2", "@type":"CalendarEvent", "title":"Design review", "startTime":"2026-12-17T14:00:00Z", "archivedAt":"2026-12-14T17:05:00Z"}),
            json!({"id":"3", "@type":"ContactCard", "name":"Sam Rivera", "archivedAt":"2026-12-14T12:18:00Z"}),
            json!({"id":"4", "@type":"FileNode", "name":"Draft budget with a rather long file name that has to wrap inside its box.csv", "archivedAt":"2026-12-13T15:22:00Z"}),
            json!({"id":"5", "@type":"SieveScript", "name":"Route receipts", "archivedAt":"2026-12-12T11:05:00Z"}),
        ]
    }

    /// The page as the app shows it in one of the Recover deleted items states.
    pub(super) fn recover_page(state: &str) -> Page {
        let mut page = white_boxes_fixture_page(settings::page::RECOVERY);
        {
            let srv = page.srv.clone().unwrap();
            let mut k = srv.lock().unwrap();
            match state {
                "items" => { k.archived = archived(); k.archived_more = true; }
                "browser" => k.archived_oauth = true,
                "error" => k.error = "Could not load from the server.".into(),
                _ => {}
            }
        }
        page.load();
        page
    }

    /// About & updates with the Updates section of the default profile (a test process runs under a
    /// throwaway profile, which only gets the explaining note).
    pub(super) fn about_page(enabled: bool) -> Page {
        let mut page = white_boxes_fixture_page(settings::page::ABOUT);
        if enabled {
            let mut rows: Vec<SettingRow> = page.rows.iter().take_while(|r| r.label != "Updates").cloned().collect();
            rows.extend(crate::desktop::about_rows(true, &Settings::load()));
            page.set_form_rows(rows);
        }
        page
    }

    fn pages() -> Vec<(String, Page)> {
        let mut out = vec![];
        for state in ["items", "empty", "browser", "error"] { out.push((format!("recover-{state}"), recover_page(state))); }
        out.push(("troubleshooting".into(), white_boxes_fixture_page(settings::page::TROUBLESHOOTING)));
        out.push(("about-default".into(), about_page(true)));
        out.push(("about-other-profile".into(), about_page(false)));
        out
    }

    fn draw(page: &mut Page, gfx: &mut mdshared_ui::gfx::Gfx, dark: bool, w: u32, h: u32) -> mdshared_text::Bitmap {
        let pal = super::super::super::metrics::Colours::new(dark).pal;
        let mut bmp = mdshared_text::Bitmap::new(w, h);
        bmp.clear(pal.page);
        page.draw_page(&mut Painter::new(&mut bmp, gfx, 1.0), &pal, Rect::new(0.0, 0.0, w as f32, h as f32), &Metrics::DEFAULT, false, &mut Animator::new());
        bmp
    }

    #[test]
    fn small_pages_boxes_keep_text_off_their_edges_and_long_names_wrap_across_sizes_and_themes() {
        let _scope = settings::CacheScope::new();
        let out = std::env::var_os("MDMAIL_SETTINGS_RENDER_OUT").map(std::path::PathBuf::from);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        for (name, mut page) in pages() {
            for (theme, dark) in [("light", false), ("dark", true)] {
                for (w, h) in [(580u32, 700u32), (520u32, 480u32)] {
                    let case = format!("{name} {theme} {w}x{h}");
                    let pal = super::super::super::metrics::Colours::new(dark).pal;
                    let mut bmp = draw(&mut page, &mut gfx, dark, w, h);
                    if let Some(out) = &out {
                        super::super::super::shot::write_png(&out.join(format!("{name}-{theme}-{w}x{h}.png")), w, h, &bmp.pixels).unwrap();
                    }
                    let col = page.form.column_rect();
                    let body = page.form.body_rect();
                    assert!(col.w > 0.0 && body.h > 16.0, "{case}: empty viewport");
                    assert!(col.x < w as f32 * 0.2, "{case}: column starts at {}", col.x);
                    let card = card_fill(&pal);
                    let mut boxes = 0;
                    loop {
                        let groups: Vec<Rect> = (0..page.form.rows().iter().filter(|r| matches!(r, Row::Header(_))).count()).map(|g| page.form.group_rect(g)).collect();
                        // a box taller than the viewport is checked where it shows
                        for rect in groups.iter().filter(|r| r.w > 0.0 && r.bottom() > body.y + 24.0 && r.y < body.bottom() - 24.0) {
                            boxes += 1;
                            let (top, bottom) = (rect.y.max(body.y), rect.bottom().min(body.bottom()));
                            let inside = Rect::new(rect.x + 3.0, top + 10.0, 5.0, 5.0);
                            assert!(rect_has_rgb(&bmp, w, h, inside, card, 6), "{case}: box {rect:?} is not a white box");
                            for x in [rect.x + 2.0, rect.right() - 8.0] {
                                let edge = Rect::new(x, top + 6.0, 6.0, (bottom - top - 12.0).max(0.0));
                                for ink in [pal.text, pal.muted] {
                                    assert!(!rect_has_rgb(&bmp, w, h, edge, ink, 4), "{case}: text at box edge {edge:?}");
                                }
                            }
                        }
                        if !page.form.wheel(body.cx(), body.cy(), body.h - 16.0) { break; }
                        bmp = draw(&mut page, &mut gfx, dark, w, h);
                    }
                    assert!(boxes > 0, "{case}: no section box was painted");
                    // a button row's name is never cut short: it fits beside its button or it wraps
                    let pad = mdshared_ui::settings::INLINE_ROW_PAD_X;
                    let mut painter_bmp = mdshared_text::Bitmap::new(w, h);
                    let mut painter = Painter::new(&mut painter_bmp, &mut gfx, 1.0);
                    for (i, row) in page.rows.iter().enumerate().filter(|(_, r)| r.kind == "button") {
                        let Some(rect) = page.row_rect_of(i) else { continue };
                        let control = page.control_rect_of(i, None).unwrap_or_default();
                        let fits = painter.measure(Face::Ui, 13.5, &row.label).ceil() <= control.x - rect.x - pad - 12.0;
                        let wrapped = page.wrapped_for_row(row).is_some_and(|l| l.label_rows > 0);
                        assert!(fits || wrapped, "{case}: {:?} is cut short", row.label);
                    }
                }
            }
        }
    }

    #[test]
    fn recover_wraps_the_name_of_a_long_item_and_leaves_short_ones_alone() {
        let _scope = settings::CacheScope::new();
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut page = recover_page("items");
        let _ = draw(&mut page, &mut gfx, false, 520, 700);
        let layout = |page: &Page, key: &str| page.wrapped_for_row(page.rows.iter().find(|r| r.key == key).unwrap()).map_or(0, |l| l.label_rows);
        assert!(layout(&page, "server.restore:4") > 0);
        for short in ["server.restore:1", "server.restore:2", "server.restore:3", "server.restore:5"] { assert_eq!(layout(&page, short), 0, "{short}"); }
    }

    #[test]
    fn small_pages_say_what_the_mockups_say() {
        let _scope = settings::CacheScope::new();
        assert_eq!(subtitle(settings::page::RECOVERY), "Restore items your mail server still has after permanent deletion.");
        assert_eq!(subtitle(settings::page::TROUBLESHOOTING), "");
        assert_eq!(subtitle(settings::page::ABOUT), "Version and update settings for mdmail.");
        // the two action-only pages say which data they act on, not where settings are stored; About keeps its storage line
        let said = |id: &str| statement(id).map(|s| s.text);
        assert_eq!(said(settings::page::RECOVERY).as_deref(), Some("Recoverable items live in your mail server\u{2019}s archive."));
        assert_eq!(said(settings::page::TROUBLESHOOTING).as_deref(), Some("These actions work on this computer\u{2019}s cached data and settings."));
        assert_eq!(said(settings::page::ABOUT).as_deref(), Some("Kept on this computer."));
        for id in [settings::page::RECOVERY, settings::page::TROUBLESHOOTING] {
            let text = said(id).unwrap().to_lowercase();
            assert!(!text.contains("kept") && !text.contains("saved") && !text.contains("stored"), "{id}: {text}");
        }
        assert!(statement(settings::page::PRIVACY).is_none());
        for (tab, page) in [("recover", recover_page("items")), ("troubleshooting", white_boxes_fixture_page(settings::page::TROUBLESHOOTING)), ("about", about_page(true))] {
            let want = match tab { "recover" => settings::page::RECOVERY, "troubleshooting" => settings::page::TROUBLESHOOTING, _ => settings::page::ABOUT };
            assert_eq!(page.storage_statement.as_ref().map(|s| s.text.clone()), said(want), "{tab}");
        }
    }

    #[test]
    fn recover_lists_each_item_with_restore_and_load_more_as_the_mockup_does() {
        let _scope = settings::CacheScope::new();
        let page = recover_page("items");
        let rows: Vec<(&str, &str, &str, &str)> = page.rows.iter().map(|r| (r.kind.as_str(), r.key.as_str(), r.label.as_str(), r.text.as_str())).collect();
        assert_eq!(rows[0], ("section", "", "Recoverable items", ""));
        let restore: Vec<_> = page.rows.iter().filter(|r| r.key.starts_with("server.restore:")).collect();
        assert_eq!(restore.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(), ["server.restore:1", "server.restore:2", "server.restore:3", "server.restore:4", "server.restore:5"]);
        assert!(restore.iter().all(|r| r.kind == "button" && r.text == "Restore"));
        let kinds: Vec<_> = restore.iter().map(|r| r.desc.split(" \u{b7} ").next().unwrap()).collect();
        assert_eq!(kinds, ["Message", "Event", "Contact", "File", "Filter script"]);
        assert!(restore[0].desc.starts_with("Message \u{b7} Ellis Morgan \u{b7} Deleted "), "{}", restore[0].desc);
        assert!(restore[1].desc.contains(" \u{b7} Starts ") && restore[1].desc.contains(" \u{b7} Deleted "), "{}", restore[1].desc);
        let more = page.rows.iter().find(|r| r.key == "server.recover.more").expect("Load more");
        assert_eq!((more.label.as_str(), more.desc.as_str(), more.text.as_str()), ("Older items", "There are more deleted items in the archive.", "Load more"));
        // the box says nothing else: no empty note beside the items
        assert!(!page.rows.iter().any(|r| r.label.starts_with("Nothing to recover")));
        // without more items there is no Load more
        let srv = page.srv.clone().unwrap();
        srv.lock().unwrap().archived_more = false;
        let mut page = page;
        page.load();
        assert!(!page.rows.iter().any(|r| r.key == "server.recover.more"));
    }

    #[test]
    fn recover_says_why_there_is_nothing_to_list() {
        let _scope = settings::CacheScope::new();
        let note = |page: &Page| page.rows.iter().filter(|r| r.kind == "value" && r.key.is_empty() && r.text.is_empty()).map(|r| r.label.clone()).collect::<Vec<_>>();
        assert_eq!(note(&recover_page("empty")), ["Nothing to recover. There are no recoverable items in the server\u{2019}s archive."]);
        // a browser sign-in cannot open the archive: one row with the way out
        let page = recover_page("browser");
        let row = page.rows.iter().find(|r| r.key == crate::security::SIGN_IN_AGAIN_KEY).expect("Sign in again");
        assert_eq!((row.kind.as_str(), row.label.as_str(), row.desc.as_str(), row.text.as_str()), ("button", "Not available with this sign-in",
            "Use your password or an app password to open this server\u{2019}s archive.", "Sign in again\u{2026}"));
        assert!(note(&page).is_empty(), "no empty note beside the sign-in row");
        // an error keeps its Retry
        let page = recover_page("error");
        assert!(page.rows.iter().any(|r| r.label == "Could not load from the server"));
        assert!(page.rows.iter().any(|r| r.key == "server.rule.reload" && r.text == "Retry"));
        assert_eq!(page.rows[0].label, "Recoverable items", "the heading comes first");
        // signed out, an unsupported server and a missing licence are plain lines in the same box
        let mut shown = vec![SettingRow { kind: "section".into(), label: "x".into(), ..Default::default() }];
        super::unavailable(settings::page::RECOVERY, "This server does not keep deleted items for recovery.", &mut shown);
        assert_eq!(shown.iter().map(|r| (r.kind.as_str(), r.label.as_str())).collect::<Vec<_>>(),
            [("section", "Recoverable items"), ("value", "This server does not keep deleted items for recovery.")]);
        assert_eq!(crate::server_settings::UNLICENSED, "Recovering deleted items requires a Stalwart Enterprise licence.");
        let offline = crate::server_settings::offline_rows("recover").unwrap();
        assert_eq!(offline.iter().map(|r| (r.kind.as_str(), r.label.as_str())).collect::<Vec<_>>(),
            [("section", "Recoverable items"), ("value", "Sign in to check for recoverable items.")]);
        let mut other = vec![];
        super::unavailable(settings::page::FILTERS, "reason", &mut other);
        assert_eq!(other[0].label, "Not available on this server");
    }

    #[test]
    fn troubleshooting_keeps_every_action_and_its_confirmation() {
        let _scope = settings::CacheScope::new();
        let page = white_boxes_fixture_page(settings::page::TROUBLESHOOTING);
        let rows: Vec<(&str, &str, &str)> = page.rows.iter().map(|r| (r.key.as_str(), r.label.as_str(), r.text.as_str())).collect();
        assert_eq!(rows, [("", "Fix problems", ""), ("cache.refresh", "Refresh cached data", "Refresh"), ("backup.reset", "Reset settings", "Reset\u{2026}")]);
        assert_eq!(page.rows[0].desc, "Use these actions if mail, contacts or settings look out of date.");
        assert_eq!(page.rows[2].desc, "Restore default settings. Your mail stays on the server.");
        // Reset still asks first: the row is a button, not a direct action, and the question is
        // tested with the others in src/ui/window/safety_tests.rs
        assert!(crate::ui::settings_page::commit::of(&page.rows[2]).is_some());
    }

    #[test]
    fn about_shows_the_version_and_keeps_every_update_action() {
        let _scope = settings::CacheScope::new();
        let page = about_page(true);
        let rows: Vec<(&str, &str, &str, &str)> = page.rows.iter().map(|r| (r.kind.as_str(), r.key.as_str(), r.label.as_str(), r.text.as_str())).collect();
        assert_eq!(rows[0], ("section", "", "About", ""));
        assert_eq!(rows[1], ("value", "", "mdmail", format!("Version {}", crate::updater::VERSION).as_str()));
        assert_eq!(page.rows[1].desc, "Mail, calendar and contacts for Stalwart.");
        assert_eq!(rows[2], ("section", "", "Updates", ""));
        let update = &page.rows[3];
        assert_eq!((update.kind.as_str(), update.label.as_str()), ("button", "Updates"));
        assert!(update.key.starts_with("desktop.update.") && !update.text.is_empty());
        assert!(!update.desc.contains(crate::updater::VERSION) || update.desc.contains("Version"), "{}", update.desc);
        let auto = page.rows.iter().find(|r| r.key == "desktop.autoUpdate").expect("automatic checks");
        assert_eq!((auto.kind.as_str(), auto.label.as_str(), auto.desc.as_str()), ("toggle", "Check for updates automatically",
            "Check in the background every few hours. Installation requires your approval."));
        // another profile does not update: one explaining line
        let page = about_page(false);
        assert_eq!(page.rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["About", "mdmail", "Updates", "The default profile checks for and installs updates."]);
        assert!(!page.rows.iter().any(|r| r.key == "desktop.autoUpdate" || r.key.starts_with("desktop.update.")));
    }

    #[test]
    fn small_pages_keep_their_search_words() {
        let _scope = settings::CacheScope::new();
        for (query, page) in [("load more", settings::page::RECOVERY), ("restore deleted contacts", settings::page::RECOVERY),
            ("filter scripts", settings::page::RECOVERY), ("sign in again", settings::page::RECOVERY)] {
            assert!(catalog::sections(page, query).next().is_some(), "{query}");
        }
    }
}
