//! Presentation for Settings > Backup & sync (round 3 mockup `docs/mockups/rd-settings-backup-sync.html`):
//! a left-aligned column of white section boxes, an icon before each section heading, the
//! "This device only" switches as an Advanced section the sidebar's "Show advanced settings"
//! hides, and the sync account's drop-down wide enough for its addresses. What the rows are and
//! what they do stay with `Settings::rows` (`"sync"`), `Page::apply` and the window's
//! `settings_button` (sync now, passphrase, upload again, export, import, mail files).

use super::{catalog, Page, SettingRow, WrappedSetting, DROPDOWN_CHROME, FORM_HELP_SIZE};
use crate::settings;
use crate::ui::icons;
use mdshared_ui::gfx::{mix, Face, Painter, Rect, Wrap};
use mdshared_ui::theme::Palette;

pub(super) const COLUMN: f32 = 720.0;
/// The status row: the first line of the last sync's note, the whole note in View details.
pub(super) const STATUS: &str = "deviceSync.status";
/// The Advanced section of the per-section "this device only" switches.
pub(super) const THIS_DEVICE_ONLY: &str = "This device only";
const ONLY_PREFIX: &str = "deviceSync.only.";

pub(super) fn handles(id: &str) -> bool { id == settings::page::BACKUP }

/// The rows the mockup marks Advanced: the "This device only" heading and its switches.
pub(super) fn advanced(row: &SettingRow) -> bool {
    if row.kind == "section" { return row.label == THIS_DEVICE_ONLY; }
    row.key.starts_with(ONLY_PREFIX)
}

pub(super) fn hide_advanced(rows: &mut Vec<SettingRow>) {
    rows.retain(|row| !advanced(row));
}

/// The page's rows as the mockup shows them: outside a search, a section left with no rows
/// (Devices before the first sync, Device sync without a settings store) goes with its heading.
/// ("Available when Sync between devices is on." is said only by an unavailable row: `Page::load`.)
pub(super) fn prepare_rows(rows: &mut Vec<SettingRow>, searching: bool) {
    if searching { return; }
    let mut keep = vec![true; rows.len()];
    for (i, _) in rows.iter().enumerate().filter(|(_, row)| row.kind == "section") {
        keep[i] = rows.get(i + 1).is_some_and(|next| next.kind != "section");
    }
    let mut keep = keep.into_iter();
    rows.retain(|_| keep.next().unwrap_or(true));
}

/// One drop-down width for the page (its only drop-down is the sync account): wide enough for
/// the longest address so none is cut short, at least the mockups' 200, and leaving the label
/// its room beside it. An address too long even then wraps (`wrap_row`).
pub(super) fn dropdown_width(p: &mut Painter, rows: &[SettingRow], width: f32) -> Option<f32> {
    let widest = rows.iter().filter(|r| r.kind == "select").flat_map(|r| &r.options)
        .map(|option| p.measure(Face::Ui, 13.0, option).ceil() + DROPDOWN_CHROME).reduce(f32::max)?;
    Some(widest.max(200.0).min((width * 0.6).floor().max(200.0)).min(super::dropdown_room(width)))
}

/// A row's layout: help wraps as on the other redesigned pages (the status row's too, an action
/// the shared wrap does not take); the sync account stays a drop-down and, when an address is too
/// long for it, shows its choice on lines of its own above a Change button; a label too long to
/// stand beside its switch, field or button (large text in a narrow window) goes on lines of its
/// own above it instead of being cut short.
pub(super) fn wrap_row(page: &Page, p: &mut Painter, row: &SettingRow, fi: usize, width: f32) -> Option<WrappedSetting> {
    if row.kind == "select" { return account_choice(page, p, row, width); }
    let help = if row.kind == "details" {
        let mut action = row.clone();
        action.kind = "button".into();
        page.wrap_boxed_help(p, &action, fi)
    } else {
        page.wrap_boxed_help(p, row, fi)
    };
    if !matches!(row.kind.as_str(), "toggle" | "text" | "password" | "button" | "details") || row.label.is_empty() { return help; }
    let rect = page.form.rect_of_row(fi);
    let control = page.form.control_rect(fi);
    let room = control.x - rect.x - indent(&row.key) - LABEL_GAP;
    if control.w <= 0.0 || p.measure(Face::Ui, 13.5, &row.label).ceil() <= room { return help; }
    let lines = p.paragraph_height_wrapped(Face::Ui, 13.0, (width - 30.0).max(1.0), &row.label, Wrap::Anywhere);
    let mut layout = help.unwrap_or(WrappedSetting {
        key: row.key.clone(), label_rows: 0, help_rows: 0, pad_help: false, dropdown: false, above_control: false, wrap_choice: false,
    });
    layout.label_rows = ((lines + 6.0) / 30.0).ceil() as usize;
    Some(layout)
}

/// The space the form keeps between a row's label and its control (`mdshared_ui::settings`, an
/// inline row's label width): a label wider than the room left by it is cut short.
pub(super) const LABEL_GAP: f32 = 12.0;

fn indent(key: &str) -> f32 {
    if catalog::dependency(key).is_some() { mdshared_ui::settings::INLINE_CHILD_INDENT } else { mdshared_ui::settings::INLINE_ROW_PAD_X }
}

fn account_choice(page: &Page, p: &mut Painter, row: &SettingRow, width: f32) -> Option<WrappedSetting> {
    let control = dropdown_width(p, std::slice::from_ref(row), width).unwrap_or(200.0);
    let indent = if catalog::dependency(&row.key).is_some() { 16.0 } else { 0.0 };
    let side = (width - control - 42.0 - indent).max(0.0);
    let label_fits = p.measure(Face::Ui, 13.5, &row.label) <= side;
    let wrap_choice = row.options.iter().any(|option| p.measure(Face::Ui, 13.0, option) > control - DROPDOWN_CHROME);
    let help = page.wrapped_help(row);
    let help_fits = p.measure(Face::Ui, FORM_HELP_SIZE, &help).ceil() <= side;
    let mut layout = WrappedSetting {
        key: row.key.clone(), label_rows: 0, help_rows: 0, pad_help: false, dropdown: true, above_control: false, wrap_choice,
    };
    if !wrap_choice && label_fits && help_fits { return Some(layout); }
    let height = |p: &mut Painter, text: &str, size: f32, room: f32| p.paragraph_height_wrapped(Face::Ui, size, room.max(1.0), text, Wrap::Anywhere);
    let note_rows = |h: f32| ((h + 6.0) / 30.0).ceil() as usize;
    if !label_fits || wrap_choice {
        // room for the longest address, so picking another does not move the control
        let value = if wrap_choice {
            3.0 + row.options.iter().map(|option| height(p, option, 13.0, width - 30.0)).fold(0.0, f32::max)
        } else { 0.0 };
        layout.label_rows = note_rows(height(p, &row.label, 13.0, width - 30.0) + value);
    }
    if !help.is_empty() {
        (layout.help_rows, layout.pad_help) = super::boxed_help_rows(height(p, &help, FORM_HELP_SIZE, width - 30.0 - indent));
    }
    Some(layout)
}

/// The sync account is a drop-down as in the mockup, even with one address (the toolkit would
/// show a short list as segments), unless its choice wraps above a Change button.
pub(super) fn decorate(page: &mut Page) {
    let Some(i) = page.rows.iter().position(|r| r.kind == "select" && r.key == crate::device_sync::ACCOUNT) else { return };
    if page.wrapped_for_row(&page.rows[i]).is_some_and(|layout| layout.wrap_choice) { return; }
    // the form's id: a row that depends on another carries the child mark (`form_row`)
    let Some(id) = super::form_row(page.control_id(i), &page.rows[i]).and_then(|row| row.id()) else { return };
    page.form.show_as_dropdown(id);
}

fn icon(label: &str) -> Option<&'static str> {
    Some(match label {
        "Device sync" => icons::CLOUD,
        "Devices" | THIS_DEVICE_ONLY => icons::MONITOR,
        "Backup" => icons::DOWNLOAD,
        "Mail files" => icons::ARCHIVE,
        _ => return None,
    })
}

/// Section headings as the mockup draws them: the icon before the title, and the Advanced tag
/// after "This device only". The form has drawn the heading already; this paints its title line
/// again. They look the same while a drop-down is open: only what the open menu may cover is left
/// alone (`Page::draw_clear_of_popup`), so the menu stays on top.
pub(super) fn draw_sections(page: &Page, p: &mut Painter, pal: &Palette, body: Rect) {
    page.draw_clear_of_popup(p, body, |p, area| draw_headings(page, p, pal, area));
}

fn draw_headings(page: &Page, p: &mut Painter, pal: &Palette, area: Rect) {
    let clip = p.clip(area);
    for (i, row) in page.rows.iter().enumerate() {
        if row.kind != "section" { continue; }
        let icon = icon(&row.label);
        let advanced = row.label == THIS_DEVICE_ONLY;
        if icon.is_none() && !advanced { continue; }
        let Some(rect) = page.row_rect_of(i) else { continue };
        if rect.bottom() < area.y || rect.y > area.bottom() { continue; }
        let wrapped = page.is_wrapped_help(row);
        let (x, right) = (rect.x, rect.right());
        p.fill(Rect::new(rect.x, rect.y, rect.w, if wrapped { 20.0 } else { rect.h }), pal.page);
        let y = rect.y + 9.5;
        let label_x = match icon {
            Some(icon) => {
                p.icon(icon, 16.0, x + 8.0, y, pal.muted);
                x + 23.0
            }
            None => x,
        };
        let title_w = p.measure(Face::Semibold, 14.0, &row.label).ceil();
        p.text(Face::Semibold, 14.0, label_x, y, &row.label, pal.text, (right - label_x).max(0.0));
        if advanced {
            let tag_w = p.measure(Face::Semibold, 10.0, "Advanced").ceil() + 12.0;
            let tag = Rect::new(label_x + title_w + 9.0, y - 8.0, tag_w, 16.0);
            if tag.right() <= right {
                p.rbox(tag, 4.0, mix(pal.page, pal.accent, 0.12));
                p.text(Face::Semibold, 10.0, tag.x + 6.0, y, "Advanced", pal.accent, tag.w - 12.0);
            }
        }
        let desc = page.section_desc(row);
        if !desc.is_empty() && !wrapped {
            p.text(Face::Ui, 12.0, x, y + 18.0, &desc, pal.muted, (right - x).max(0.0));
        }
    }
    p.restore(clip);
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::{advanced, icon, COLUMN, STATUS, THIS_DEVICE_ONLY};
    use mdshared_ui::gfx::Face;
    use crate::device_sync::{TestView, TEST_VIEW};

    const ROBIN: &str = "robin@example.test · mail.example.test";
    const WORK: &str = "work@example.test · mail.example.test";

    fn page() -> Page {
        let mut page = Page::new(true, settings::Account {
            email: "robin@example.test".into(),
            username: "robin@example.test".into(),
            kind: "Personal".into(),
            server: "https://mail.example.test".into(),
            auth: "Password".into(),
        });
        page.login = Some("robin".into());
        assert!(page.open_id(settings::page::BACKUP), "open Backup & sync");
        page.load();
        page
    }

    /// Device sync as on this thread: its status, the logins to choose from, a missing document.
    fn view(note: &str, devices: &[(&str, i64)], choices: &[(&str, &str)], missing: bool) {
        let mut test = TestView::default();
        test.status.note = note.into();
        test.status.devices = devices.iter().map(|(label, at)| ((*label).into(), *at)).collect();
        TEST_VIEW.with(|view| *view.borrow_mut() = Some(TestView {
            status: test.status,
            choices: choices.iter().map(|(key, label)| ((*key).into(), (*label).into())).collect(),
            missing,
        }));
    }

    /// The mockup's "Files sync" example: sync on through robin's Files, two devices, moved off Inbox sync.
    fn as_mockup() {
        let now = chrono::Local::now().timestamp_millis();
        Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
        Settings::put(crate::device_sync::ACCOUNT, Some(json!("robin")));
        Settings::put(crate::settings_sync::FILES_MIGRATED, Some(json!(true)));
        view("Synced with your Files.", &[("This computer", now), ("Laptop", now - 86_400_000)], &[("robin", ROBIN), ("work", WORK)], false);
    }

    fn keys(page: &Page) -> Vec<&str> { page.rows.iter().map(|r| r.key.as_str()).collect() }

    fn has_section(page: &Page, label: &str) -> bool {
        page.rows.iter().any(|r| r.kind == "section" && r.label == label)
    }

    fn row<'a>(page: &'a Page, key: &str) -> &'a SettingRow {
        page.rows.iter().find(|r| r.key == key).unwrap_or_else(|| panic!("{key} on Backup & sync"))
    }

    fn render(page: &mut Page, gfx: &mut mdshared_ui::gfx::Gfx, area: Rect, w: u32, h: u32, m: &Metrics, pal: &Palette) -> mdshared_text::Bitmap {
        let mut bmp = mdshared_text::Bitmap::new(w, h);
        bmp.clear(pal.page);
        page.draw_page(&mut Painter::new(&mut bmp, gfx, 1.0), pal, area, m, false, &mut Animator::new());
        bmp
    }

    fn ink_near(bmp: &mdshared_text::Bitmap, w: u32, h: u32, r: Rect, target: [u8; 3], tol: u8) -> bool {
        let x0 = (r.x.floor().max(0.0) as u32).min(w);
        let x1 = (r.right().ceil().max(0.0) as u32).min(w);
        let y0 = (r.y.floor().max(0.0) as u32).min(h);
        let y1 = (r.bottom().ceil().max(0.0) as u32).min(h);
        (y0..y1).any(|y| (x0..x1).any(|x| {
            let i = ((y * w + x) * 4) as usize;
            let px = [bmp.pixels[i + 2], bmp.pixels[i + 1], bmp.pixels[i]];
            (0..3).all(|c| px[c].abs_diff(target[c]) <= tol)
        }))
    }

    fn pixels(bmp: &mdshared_text::Bitmap, w: u32, h: u32, r: Rect) -> Vec<u8> {
        let x0 = (r.x.floor().max(0.0) as u32).min(w);
        let x1 = (r.right().ceil().max(0.0) as u32).min(w);
        let y0 = (r.y.floor().max(0.0) as u32).min(h);
        let y1 = (r.bottom().ceil().max(0.0) as u32).min(h);
        (y0..y1).flat_map(|y| (x0..x1).flat_map(move |x| {
            let i = ((y * w + x) * 4) as usize;
            [bmp.pixels[i], bmp.pixels[i + 1], bmp.pixels[i + 2]]
        })).collect()
    }

    /// Every control and action of the mockup's feature inventory is on the page, under the keys the
    /// window's handlers act on (`settings_button`, `Page::apply`).
    #[test]
    fn every_control_of_the_inventory_is_kept() {
        let _scope = settings::CacheScope::new();
        Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
        view("Synced with your Files.", &[("This computer", 0)], &[("robin", ROBIN)], true);
        let page = page();
        let mut expected = vec![
            crate::device_sync::ENABLED, STATUS, crate::settings_sync::DISABLED_KEY, crate::device_sync::ACCOUNT,
            "deviceSync.reupload", "deviceSync.refresh", "deviceSync.passphrase", "deviceSync.unlock", "deviceSync.rotate",
            "backup.export", "backup.import", "backup.mail.eml", "backup.mail.mbox",
        ];
        let only: Vec<String> = crate::device_sync::SECTIONS.iter().map(|(section, _)| format!("deviceSync.only.{section}")).collect();
        expected.extend(only.iter().map(String::as_str));
        assert_eq!(only.len(), 8);
        for key in expected { assert!(keys(&page).contains(&key), "{key} is on the page: {:?}", keys(&page)); }
        for (key, kind) in [("deviceSync.reupload", "button"), ("deviceSync.refresh", "button"), ("deviceSync.unlock", "button"),
            ("deviceSync.rotate", "button"), ("backup.export", "button"), ("backup.import", "button"), (STATUS, "details"),
            ("deviceSync.passphrase", "password"), (crate::device_sync::ACCOUNT, "select")] {
            assert_eq!(row(&page, key).kind, kind, "{key}");
        }
        for section in ["Device sync", "Devices", THIS_DEVICE_ONLY, "Backup", "Mail files"] {
            assert!(has_section(&page, section), "{section}");
        }
        // the keys' "this device only" override still takes the passphrase controls away (M1)
        Settings::put("deviceSync.only.keys", Some(json!(true)));
        let page = super::tests::page();
        for key in ["deviceSync.passphrase", "deviceSync.unlock", "deviceSync.rotate"] { assert!(!keys(&page).contains(&key), "{key}"); }
    }

    #[test]
    fn the_status_row_shows_the_first_line_and_opens_the_whole_note() {
        let _scope = settings::CacheScope::new();
        Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
        let note = "Preferences synced. AI API keys are locked.\nA migration warning.";
        view(note, &[], &[("robin", ROBIN)], false);
        let mut page = page();
        let i = page.row_by_key(settings::page::BACKUP, STATUS).unwrap();
        assert_eq!(page.rows[i].desc, "Preferences synced. AI API keys are locked. (+1 more in View details)");
        assert_eq!(action_help(&page.rows[i]), page.rows[i].desc, "the line shows under the row");
        assert!(matches!(form_row(0, &page.rows[i]), Some(Row::Action { button, .. }) if button == "View details\u{2026}"));
        let toggle = row(&page, crate::device_sync::ENABLED);
        assert_eq!(toggle.desc, "Share supported settings and history through Stalwart Files.");
        assert_eq!(page.outcome(Outcome::Action(page.control_id(i))), Act::Redraw);
        assert_eq!(page.lines.as_ref().unwrap().area.text(), note);
        assert_eq!(page.close_lines(true), Act::Redraw);
        // no note (sync off): no status row
        Settings::put(crate::device_sync::ENABLED, Some(json!(false)));
        view("", &[], &[("robin", ROBIN)], false);
        page.load();
        assert!(!keys(&page).contains(&STATUS));
        assert_eq!(settings::status_summary("One line."), "One line.");
        assert_eq!(settings::status_summary(""), "");
    }

    #[test]
    fn availability_is_said_only_by_unavailable_rows() {
        let _scope = settings::CacheScope::new();
        view("", &[], &[("robin", ROBIN)], false);
        Settings::put(crate::device_sync::ENABLED, Some(json!(false)));
        let mut page = page();
        for key in ["deviceSync.refresh", crate::device_sync::ACCOUNT, "deviceSync.only.search"] {
            assert!(page.disabled.contains(key), "{key} waits for sync");
            assert!(row(&page, key).desc.starts_with("Available when Sync between devices is on."), "{key}: {}", row(&page, key).desc);
        }
        Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
        page.load();
        for key in ["deviceSync.refresh", crate::device_sync::ACCOUNT, "deviceSync.only.search"] {
            assert!(!page.disabled.contains(key), "{key}");
            assert!(!row(&page, key).desc.contains("Available when"), "{key}: {}", row(&page, key).desc);
        }
        assert_eq!(row(&page, "deviceSync.refresh").desc, "Check the selected account’s Files for changes.");
        assert_eq!(row(&page, "deviceSync.only.search").desc, "");
    }

    #[test]
    fn sections_without_rows_go_but_search_keeps_its_headings() {
        let _scope = settings::CacheScope::new();
        Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
        view("Synced with your Files.", &[], &[("robin", ROBIN)], false);
        let page = page();
        assert!(!has_section(&page, "Devices"), "no device has reported a sync yet");
        assert!(has_section(&page, THIS_DEVICE_ONLY) && has_section(&page, "Backup"));
        view("Synced with your Files.", &[("This computer", chrono::Local::now().timestamp_millis())], &[("robin", ROBIN)], false);
        let page = super::tests::page();
        let at = page.rows.iter().position(|r| r.kind == "section" && r.label == "Devices").expect("Devices");
        assert_eq!(page.rows[at + 1].label, "This computer");
        assert!(page.rows[at + 1].text.starts_with("Today, "), "{}", page.rows[at + 1].text);
        // without a settings store (the demo) and after the move to Files, Device sync has nothing to show
        Settings::put(crate::settings_sync::FILES_MIGRATED, Some(json!(true)));
        let mut demo = Page::new(false, settings::Account::default());
        assert!(demo.open_id(settings::page::BACKUP));
        assert!(!has_section(&demo, "Device sync"), "{:?}", keys(&demo));
        assert!(has_section(&demo, "Backup") && has_section(&demo, "Mail files"));
        let mut i = 0;
        while i < demo.rows.len() {
            if demo.rows[i].kind == "section" { assert!(demo.rows.get(i + 1).is_some_and(|r| r.kind != "section"), "{} has rows", demo.rows[i].label); }
            i += 1;
        }
    }

    #[test]
    fn device_times_read_today_and_yesterday() {
        use chrono::TimeZone;
        let now = chrono::Local.with_ymd_and_hms(2026, 12, 16, 12, 0, 0).unwrap();
        let at = |d, h, m| chrono::Local.with_ymd_and_hms(2026, 12, d, h, m, 0).unwrap();
        assert_eq!(settings::device_sync_time(at(16, 9, 28), now), "Today, 09:28");
        assert_eq!(settings::device_sync_time(at(15, 18, 42), now), "Yesterday, 18:42");
        assert_eq!(settings::device_sync_time(at(3, 7, 5), now), "2026-12-03 07:05");
    }

    #[test]
    fn advanced_section_follows_the_sidebar_switch_and_returns_in_search() {
        let _scope = settings::CacheScope::new();
        as_mockup();
        let mut page = page();
        assert!(page.show_advanced, "a fresh profile shows advanced settings");
        let all = page.rows.len();
        assert!(has_section(&page, THIS_DEVICE_ONLY) && page.rows.iter().filter(|r| advanced(r)).count() == 9);
        page.button_act(SetHit::Advanced);
        assert!(!page.show_advanced);
        assert!(!page.rows.iter().any(advanced), "{:?}", keys(&page));
        assert_eq!(page.rows.len(), all - 9, "the heading and its eight switches, nothing else");
        for key in [crate::device_sync::ENABLED, crate::device_sync::ACCOUNT, "deviceSync.refresh", "deviceSync.passphrase", "backup.export", "backup.mail.mbox"] {
            assert!(keys(&page).contains(&key), "{key} is not advanced");
        }
        page.search("this device only");
        assert_eq!(page.tab_id(), settings::page::BACKUP);
        assert!(keys(&page).contains(&"deviceSync.only.keys"), "{:?}", keys(&page));
        page.search("");
        assert!(!page.rows.iter().any(advanced));
        page.button_act(SetHit::Advanced);
        assert!(page.show_advanced && page.rows.len() == all);
        // the old wording's searches still find their rows
        assert!(catalog::page_has_rows(settings::page::BACKUP, "download settings", true));
        assert!(catalog::page_has_rows(settings::page::BACKUP, "export all mail", true));
    }

    #[test]
    fn the_sync_account_is_a_drop_down_that_pins_the_choice() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pal = super::super::super::metrics::Colours::new(false).pal;
        Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
        view("", &[], &[("robin", ROBIN)], false);
        let mut page = page();
        render(&mut page, &mut gfx, Rect::new(0.0, 0.0, 900.0, 900.0), 900, 900, &Metrics::DEFAULT, &pal);
        let i = page.row_by_key(settings::page::BACKUP, crate::device_sync::ACCOUNT).unwrap();
        assert_eq!(page.rows[i].options, ["Choose an account", ROBIN], "nothing pinned: a placeholder first");
        let fi = page.form_index(i).unwrap();
        assert!(!page.form.is_segmented(fi), "one address is still a drop-down");
        let control = page.form.control_rect(fi);
        let mut measure = mdshared_text::Bitmap::new(1, 1);
        let address = Painter::new(&mut measure, &mut gfx, 1.0).measure(Face::Ui, 13.0, ROBIN);
        assert!(address + DROPDOWN_CHROME <= control.w + 1.0, "the whole address shows: {address} in {control:?}");
        let id = form_row(page.control_id(i), &page.rows[i]).and_then(|r| r.id()).unwrap();
        assert_eq!(page.apply(id, FormValue::Choice(1)), Act::Redraw);
        assert_eq!(settings::str_pref(crate::device_sync::ACCOUNT, ""), "robin");
        let i = page.row_by_key(settings::page::BACKUP, crate::device_sync::ACCOUNT).unwrap();
        assert_eq!(page.rows[i].options, [ROBIN]);
        // an address too long for the row: its choice goes on lines of its own above Change
        let long = "someone.with.a.rather.long.name@a-long-company-domain.example · mail.a-long-company-domain.example";
        view("", &[], &[("robin", long)], false);
        page.load();
        render(&mut page, &mut gfx, Rect::new(0.0, 0.0, 520.0, 480.0), 520, 480, &Metrics::DEFAULT, &pal);
        let layout = page.wrapped_for(crate::device_sync::ACCOUNT).expect("wrapped");
        assert!(layout.wrap_choice && layout.label_rows > 0);
        let i = page.row_by_key(settings::page::BACKUP, crate::device_sync::ACCOUNT).unwrap();
        assert_eq!(page.rows[i - layout.label_rows].kind, "wrapped-label");
        assert_eq!(page.rows[i - layout.label_rows].desc, long, "the chosen address, whole");
    }

    /// Round 3 #1: picking from a list that starts with the placeholder drops the placeholder,
    /// so the old position names the next account. The row must show the pinned one.
    #[test]
    fn a_disappearing_placeholder_never_shifts_the_shown_sync_account() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pal = super::super::super::metrics::Colours::new(false).pal;
        Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
        // addresses too long for the row: the chosen one shows whole above Change
        let robin = "robin.with.a.rather.long.name@a-long-company-domain.example · mail.a-long-company-domain.example";
        let sam = "sam.with.another.long.name@a-second-company-domain.example · mail.a-second-company-domain.example";
        let caption = |page: &Page| {
            let layout = page.wrapped_for(crate::device_sync::ACCOUNT).expect("wrapped");
            assert!(layout.wrap_choice);
            let i = page.row_by_key(settings::page::BACKUP, crate::device_sync::ACCOUNT).unwrap();
            (page.rows[i].options[choice_index(&page.rows[i])].clone(), page.rows[i - layout.label_rows].desc.clone())
        };
        for size in [(520.0, 480.0), (900.0, 700.0)] {
            Settings::put(crate::device_sync::ACCOUNT, None);
            view("", &[], &[("robin", robin), ("sam", sam)], false);
            let mut page = page();
            let draw = |page: &mut Page, gfx: &mut _, (w, h): (f32, f32)| {
                render(page, gfx, Rect::new(0.0, 0.0, w, h), w as u32, h as u32, &Metrics::DEFAULT, &pal);
            };
            draw(&mut page, &mut gfx, size);
            let i = page.row_by_key(settings::page::BACKUP, crate::device_sync::ACCOUNT).unwrap();
            assert_eq!(page.rows[i].options.len(), 3, "a placeholder and two accounts");
            // the first real account
            assert_eq!(page.apply(page.control_id(i), FormValue::Choice(1)), Act::Redraw);
            assert_eq!(settings::str_pref(crate::device_sync::ACCOUNT, ""), "robin");
            draw(&mut page, &mut gfx, size);
            assert_eq!(caption(&page), (robin.to_string(), robin.to_string()), "shows the pinned account");
            // a resize lays the row out again from the row's selection
            draw(&mut page, &mut gfx, (640.0, 520.0));
            assert_eq!(caption(&page).1, robin);
            // then the next one
            let i = page.row_by_key(settings::page::BACKUP, crate::device_sync::ACCOUNT).unwrap();
            assert_eq!(page.apply(page.control_id(i), FormValue::Choice(1)), Act::Redraw);
            assert_eq!(settings::str_pref(crate::device_sync::ACCOUNT, ""), "sam");
            draw(&mut page, &mut gfx, size);
            assert_eq!(caption(&page), (sam.to_string(), sam.to_string()));
        }
    }

    #[test]
    fn headings_stay_put_while_the_account_menu_is_open_and_never_cover_it() {
        let _scope = settings::CacheScope::new();
        as_mockup();
        // choices that fit the drop-down with any interface font (a longer one wraps under the
        // label with Change, moving the row away from the heading the menu must reach)
        let choices: Vec<(String, String)> = (0..6).map(|n| (format!("login{n}"), format!("p{n}@example.test"))).collect();
        let pairs: Vec<(&str, &str)> = choices.iter().map(|(k, l)| (k.as_str(), l.as_str())).collect();
        view("Synced with your Files.", &[("This computer", 0)], &pairs, false);
        Settings::put(crate::device_sync::ACCOUNT, Some(json!("login0")));
        let mut gfx = crate::ui::settings_page::test_gfx();
        for dark in [false, true] {
            let pal = super::super::super::metrics::Colours::new(dark).pal;
            let mut page = page();
            let w = 520u32;
            render(&mut page, &mut gfx, Rect::new(0.0, 0.0, w as f32, 2000.0), w, 2000, &Metrics::DEFAULT, &pal);
            let i = page.row_by_key(settings::page::BACKUP, crate::device_sync::ACCOUNT).unwrap();
            // end the window just under the account row, so its menu opens upwards over Device sync's heading
            let h = (page.control_rect_of(i, None).unwrap().bottom() + 14.0).ceil() as u32;
            let area = Rect::new(0.0, 0.0, w as f32, h as f32);
            let before = render(&mut page, &mut gfx, area, w, h, &Metrics::DEFAULT, &pal);
            let anchor = page.control_rect_of(i, None).unwrap();
            page.press(anchor.cx(), anchor.cy(), Mods::default(), 1);
            page.release(anchor.cx(), anchor.cy());
            assert!(page.dropdown_open());
            let mut after = render(&mut page, &mut gfx, area, w, h, &Metrics::DEFAULT, &pal);
            let body = page.form.body_rect();
            let menu = page.choice_popup_rect(&mut Painter::new(&mut after, &mut gfx, 1.0), body).unwrap();
            let mut covered = 0;
            for (s, section) in page.rows.iter().enumerate().filter(|(_, r)| r.kind == "section") {
                let Some(rect) = page.row_rect_of(s) else { continue };
                let title = Rect::new(rect.x, rect.y, rect.w, 20.0);
                if title.bottom() <= body.y || title.y >= body.bottom() { continue; }
                let outside = |r: Rect| r.right() <= menu.x - 2.0 || r.x >= menu.right() + 2.0 || r.bottom() <= menu.y - 2.0 || r.y >= menu.bottom() + 2.0;
                // the icon, the title and the tag look as they did before the menu opened
                let left = Rect::new(title.x, title.y, (menu.x - 2.0 - title.x).min(title.w), title.h);
                if left.w > 0.0 && (outside(title) || left.right() <= menu.x - 2.0) {
                    assert_eq!(pixels(&before, w, h, left), pixels(&after, w, h, left), "dark={dark} {}: heading changed while the menu is open", section.label);
                }
                if !outside(title) {
                    // where the menu lies over the heading, the menu shows, not the heading's page fill
                    let x0 = title.x.max(menu.x) + 3.0;
                    let x1 = title.right().min(menu.right()) - 3.0;
                    let y0 = title.y.max(menu.y) + 3.0;
                    let y1 = title.bottom().min(menu.bottom()) - 3.0;
                    if x1 > x0 && y1 > y0 {
                        covered += 1;
                        assert!(!ink_near(&after, w, h, Rect::new(x0, y0, x1 - x0, y1 - y0), pal.page, 0), "dark={dark} {}: heading painted over the menu", section.label);
                    }
                }
            }
            assert!(covered > 0, "dark={dark}: the menu {menu:?} lies over a heading");
            if let Some(icon_rect) = page.rows.iter().position(|r| r.kind == "section" && r.label == "Device sync").and_then(|s| page.row_rect_of(s)) {
                let icon_box = Rect::new(icon_rect.x, icon_rect.y + 1.0, 17.0, 17.0);
                if icon_box.right() < menu.x { assert!(ink_near(&after, w, h, icon_box, pal.muted, 40), "dark={dark}: the cloud stays while the menu is open"); }
            }
        }
    }

    #[test]
    fn backup_boxes_are_left_aligned_wrap_and_keep_text_off_their_edges() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let long = "someone.with.a.rather.long.name@a-long-company-domain.example · mail.a-long-company-domain.example";
        for (example, choices) in [("files", vec![("robin", ROBIN), ("work", WORK)]), ("long", vec![("robin", long)])] {
            as_mockup();
            view("Synced with your Files.", &[("This computer", 0), ("Laptop", 0)], &choices, example == "long");
            for (w, h) in [(1280u32, 800u32), (520, 480)] {
                for font_size in ["medium", "xx-large"] {
                    for dark in [false, true] {
                        let case = format!("{example} {w}x{h} {font_size} dark={dark}");
                        let pal = super::super::super::metrics::Colours::new(dark).pal;
                        let mut m = Metrics::DEFAULT;
                        m.apply_readability(&Settings::with_prefs(json!({"fontSize": font_size}).as_object().unwrap().clone()));
                        let zoom = m.text_scale;
                        let area = if w == 1280 {
                            Rect::new(NAV_W + 52.0, 32.0, w as f32 - NAV_W - 52.0, h as f32 - 32.0)
                        } else {
                            Rect::new(0.0, 0.0, w as f32, h as f32)
                        };
                        let mut page = page();
                        let mut bmp = render(&mut page, &mut gfx, area, w, h, &m, &pal);
                        assert!(page.storage_statement.is_some(), "{case}: the page says once where its settings are kept");
                        assert!(page.scope_notes.is_empty() && page.section_notes.is_empty(), "{case}: no per-row storage notes");
                        let col = page.form.column_rect();
                        let body = page.form.body_rect();
                        assert!(col.w <= COLUMN + 1.0, "{case}: column {col:?} wider than {COLUMN}");
                        assert!(col.x - area.x / zoom <= PAGE_PAD + 1.0, "{case}: column {col:?} is not at the left margin of {area:?}");

                        // every section heading sits at the column's edge over one box as wide as the column
                        let form_rows = page.form.rows().to_vec();
                        let source: Vec<_> = page.rows.iter().filter(|r| form_row(0, r).is_some()).collect();
                        let mut header = 0usize;
                        let mut boxes = Vec::new();
                        for (fi, row) in form_rows.iter().enumerate() {
                            if !matches!(row, Row::Header(_)) { continue; }
                            let c = header;
                            header += 1;
                            if fi + 1 == form_rows.len() || source[fi].kind != "section" { continue; }
                            let hr = page.form.rect_of_row(fi);
                            assert!((hr.x - col.x).abs() <= 1.0, "{case}: heading {} at {} not {}", source[fi].label, hr.x, col.x);
                            let wrapped = source[fi + 1..].iter().take_while(|r| r.kind.starts_with("wrapped-") && r.text == "section").count();
                            let group = page.form.group_rect(c + wrapped);
                            assert!(group.w > 0.0 && group.h > 0.0, "{case}: no box under {}", source[fi].label);
                            assert!((group.x - col.x).abs() <= 1.0 && (group.w - col.w).abs() <= 1.0, "{case}: box {group:?} not the column {col:?}");
                            for ri in fi + wrapped + 1..form_rows.len() {
                                if matches!(form_rows[ri], Row::Header(_)) { break; }
                                let rr = page.form.rect_of_row(ri);
                                assert!(rr.x >= group.x - 0.5 && rr.right() <= group.right() + 0.5 && rr.y >= group.y - 0.5 && rr.bottom() <= group.bottom() + 0.5,
                                    "{case}: row {} {rr:?} outside its box {group:?}", source[ri].label);
                            }
                            boxes.push(group);
                        }
                        assert_eq!(boxes.len(), 5, "{case}: Device sync, Devices, This device only, Backup and Mail files");

                        // nothing is cut short: a label, a help line and a choice either fit their row or wrap
                        let mut measure = mdshared_text::Bitmap::new(1, 1);
                        // at the page's scale: text is measured and drawn there, and a font with
                        // size-dependent tracking (macOS's) is not as wide at 1.5x as 1.5 times its width at 1x
                        let mut mp = Painter::new(&mut measure, &mut gfx, zoom);
                        for (i, row) in page.rows.iter().enumerate() {
                            if !matches!(row.kind.as_str(), "toggle" | "select" | "password" | "button" | "details") { continue; }
                            let Some(fi) = page.form_index(i) else { continue };
                            let rect = page.form.rect_of_row(fi);
                            let control = page.form.control_rect(fi);
                            let left = super::indent(&row.key);
                            let room = control.x - rect.x - left - super::LABEL_GAP;
                            let layout = page.wrapped_for_row(row);
                            if layout.is_none_or(|l| l.label_rows == 0) && control.w > 0.0 {
                                let label = mp.measure(Face::Ui, 13.5, &row.label);
                                assert!(label <= room + 0.5, "{case}: label of {} is {label} px in {room} px", row.key);
                            }
                            let help = if matches!(row.kind.as_str(), "button" | "details") { action_help(row) } else { page.wrapped_help(row) };
                            if !help.is_empty() && !page.is_wrapped_help(row) && control.w > 0.0 {
                                let width = mp.measure(Face::Ui, FORM_HELP_SIZE, &help);
                                assert!(width <= control.x - rect.x - left + 0.5, "{case}: help of {} is {width} px", row.key);
                            }
                            if row.kind == "select" && layout.is_none_or(|l| !l.wrap_choice) {
                                for option in &row.options {
                                    let width = mp.measure(Face::Ui, 13.0, option) + DROPDOWN_CHROME;
                                    assert!(width <= control.w + 1.0, "{case}: choice {option:?} of {} is {width} px in {} px", row.key, control.w);
                                }
                            }
                        }

                        // no text touches a box's left or right edge, all the way down
                        loop {
                            for group in &boxes {
                                let scroll = page.form.scroll();
                                let visible = Rect::new(group.x, group.y - scroll, group.w, group.h);
                                let top = visible.y.max(body.y) + 6.0;
                                let bottom = visible.bottom().min(body.bottom()) - 6.0;
                                if bottom <= top { continue; }
                                for x in [visible.x + 2.0, visible.right() - 8.0] {
                                    let edge = scale_rect(Rect::new(x, top, 6.0, bottom - top), zoom);
                                    for ink in [pal.text, pal.muted] {
                                        assert!(!ink_near(&bmp, w, h, edge, ink, 4), "{case}: text at box edge {edge:?}");
                                    }
                                }
                            }
                            if !page.form.wheel(body.cx(), body.cy(), body.h - 16.0) { break; }
                            bmp = render(&mut page, &mut gfx, area, w, h, &m, &pal);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn section_headings_draw_their_icon_and_the_advanced_tag() {
        let _scope = settings::CacheScope::new();
        as_mockup();
        let mut gfx = crate::ui::settings_page::test_gfx();
        for dark in [false, true] {
            let pal = super::super::super::metrics::Colours::new(dark).pal;
            let mut page = page();
            let (w, h) = (900u32, 2400u32);
            let bmp = render(&mut page, &mut gfx, Rect::new(0.0, 0.0, w as f32, h as f32), w, h, &Metrics::DEFAULT, &pal);
            for (i, row) in page.rows.iter().enumerate().filter(|(_, r)| r.kind == "section") {
                assert!(icon(&row.label).is_some(), "{}: every heading has its icon", row.label);
                let rect = page.row_rect_of(i).unwrap();
                assert!(ink_near(&bmp, w, h, Rect::new(rect.x, rect.y + 1.0, 17.0, 17.0), pal.muted, 40), "dark={dark} {}: icon", row.label);
                assert!(ink_near(&bmp, w, h, Rect::new(rect.x + 23.0, rect.y + 2.0, 12.0, 15.0), pal.text, 30), "dark={dark} {}: title after the icon", row.label);
                let mut measure = mdshared_text::Bitmap::new(1, 1);
                let title = Painter::new(&mut measure, &mut gfx, 1.0).measure(Face::Semibold, 14.0, &row.label).ceil();
                let after = Rect::new(rect.x + 23.0 + title + 8.0, rect.y + 1.0, 70.0, 17.0);
                assert_eq!(ink_near(&bmp, w, h, after, pal.accent, 40), row.label == THIS_DEVICE_ONLY, "dark={dark} {}: Advanced tag", row.label);
            }
        }
    }

    #[test]
    fn backup_renders_for_review() {
        let _scope = settings::CacheScope::new();
        let Some(out) = std::env::var_os("MDMAIL_SETTINGS_RENDER_OUT").map(std::path::PathBuf::from) else { return };
        let mut gfx = crate::ui::settings_page::test_gfx();
        let now = chrono::Local::now().timestamp_millis();
        let examples: [(&str, &dyn Fn()); 3] = [
            ("files", &as_mockup),
            ("off", &|| {
                Settings::put(crate::device_sync::ENABLED, Some(json!(false)));
                Settings::put(crate::device_sync::ACCOUNT, Some(json!("")));
                Settings::put(crate::settings_sync::FILES_MIGRATED, Some(json!(false)));
                view("", &[], &[("robin", ROBIN), ("work", WORK)], false);
            }),
            ("missing", &|| {
                Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
                Settings::put(crate::device_sync::ACCOUNT, Some(json!("robin")));
                Settings::put(crate::settings_sync::FILES_MIGRATED, Some(json!(true)));
                view("The previously synced Files document is missing. Use “Upload again” to recreate it from this device’s settings.\nA second line.",
                    &[("This computer", now)], &[("robin", ROBIN)], true);
            }),
        ];
        for (name, example) in examples {
            example();
            for (theme, dark) in [("light", false), ("dark", true)] {
                let pal = super::super::super::metrics::Colours::new(dark).pal;
                for (w, h, font_size) in [(900u32, 2400u32, "medium"), (520, 3000, "medium"), (520, 480, "medium"), (520, 4800, "xx-large")] {
                    if name != "files" && (h == 480 || font_size != "medium") { continue; }
                    let mut m = Metrics::DEFAULT;
                    m.apply_readability(&Settings::with_prefs(json!({"fontSize": font_size}).as_object().unwrap().clone()));
                    let mut p = page();
                    let bmp = render(&mut p, &mut gfx, Rect::new(0.0, 0.0, w as f32, h as f32), w, h, &m, &pal);
                    let height = if h > 1000 {
                        let bottom = p.form.rect_of_row(p.form.rows().len() - 1).bottom() * m.text_scale;
                        (bottom + 8.0).ceil().min(h as f32) as u32
                    } else { h };
                    let size = if font_size == "medium" { String::new() } else { format!("-{font_size}") };
                    super::super::super::shot::write_png(&out.join(format!("backup-{name}-{theme}-{w}x{h}{size}.png")), w, height, &bmp.pixels).unwrap();
                }
            }
        }
    }
}
