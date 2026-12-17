//! Every Settings page drawn in the real window: the production shell's frame at 520×480 (the
//! smallest window: the rail, the folded sidebar, the title row and the compact Back bar leave
//! the page about 415×391) and at 1280×800, light and dark, normal and xx-large text.

use super::tests::white_boxes_fixture_page;
use super::*;
use crate::ui::layout;
use mdshared_ui::gfx::Gfx;

/// The window sizes the checks run at.
pub(super) const WINDOWS: [(u32, u32); 2] = [(520, 480), (1280, 800)];
/// The text sizes the checks run at (100%, 150% and 200%).
pub(super) const TEXT_SIZES: [&str; 3] = ["medium", "xx-large", "huge"];

/// The window's metrics at text size `font` (`fontSize`), as `Metrics::apply_readability` makes them.
pub(super) fn window_metrics(font: &str) -> Metrics {
    let mut m = Metrics::DEFAULT;
    m.apply_readability(&Settings::with_prefs(json!({"fontSize": font}).as_object().unwrap().clone()));
    m
}

/// Where the window puts the Settings page at `w`×`h`, and whether the page list is in the
/// side pane (`draw_settings`): the shell's `layout::frame` with the sidebar folded as the
/// responsive layout folds it.
pub(super) fn window_content(w: u32, h: u32, m: &Metrics) -> (Rect, bool, bool) {
    let responsive = layout::Responsive::at(w as f32);
    let (side, list) = layout::splitters(m);
    let frame = layout::frame(w as f32, h as f32, m, &side, &list, Some(responsive.fold));
    (frame.content, !responsive.fold, responsive.single)
}

/// Draws `page` as the window does at `w`×`h` (`WindowState::draw_settings`).
pub(super) fn draw_in_window(page: &mut Page, gfx: &mut Gfx, w: u32, h: u32, dark: bool, m: &Metrics) -> mdshared_text::Bitmap {
    let pal = crate::ui::metrics::Colours::new(dark).pal;
    let mut bmp = mdshared_text::Bitmap::new(w, h);
    bmp.clear(pal.page);
    paint_in_window(page, &mut bmp, gfx, w, h, &pal, m);
    bmp
}

/// [`draw_in_window`] into an existing bitmap (the same page drawn again, scrolled).
pub(super) fn paint_in_window(page: &mut Page, bmp: &mut mdshared_text::Bitmap, gfx: &mut Gfx, w: u32, h: u32, pal: &Palette, m: &Metrics) {
    let (content, side, single) = window_content(w, h, m);
    bmp.clear(pal.page);
    let mut p = Painter::new(bmp, gfx, 1.0);
    if side {
        page.single = false;
        page.draw_page(&mut p, pal, content, m, false, &mut Animator::new());
    } else {
        page.single = single;
        page.draw(&mut p, pal, content, m, false, &mut Animator::new());
    }
}

/// Every page id, in the list's order.
pub(super) fn all_pages() -> Vec<&'static str> { settings::PAGES.iter().map(|d| d.id).collect() }

/// What is wrong with the drawn page's labels and controls: a control's label shortened or
/// under the control (it must fit beside it, 12 px clear, or be stacked above it), and a
/// control outside its card.
/// `window` is the window it was drawn in (width, height).
pub(super) fn label_problems(page: &Page, gfx: &mut Gfx, window: (u32, u32)) -> Vec<String> {
    let mut out = Vec::new();
    let mut scratch = mdshared_text::Bitmap::new(1, 1);
    let mut p = Painter::new(&mut scratch, gfx, 1.0);
    p.scale = page.zoom;
    let pad = mdshared_ui::settings::INLINE_ROW_PAD_X;
    for (i, row) in page.rows.iter().enumerate() {
        let Some(fi) = page.form_index(i) else { continue };
        let Some(form_row) = page.form.rows().get(fi) else { continue };
        let (id, label) = match form_row {
            Row::Toggle { id, label, .. } | Row::Choice { id, label, .. } | Row::Text { id, label, .. }
            | Row::Action { id, label, .. } => (*id, label.as_str()),
            _ => continue,
        };
        // a note or a read-only value has no control to cover it
        if id & (NOTE_ID | VALUE_ID) != 0 { continue; }
        let rect = page.form.rect_of_row(fi);
        let ctrl = page.form.control_rect(fi);
        if rect.w <= 0.0 || ctrl.w <= 0.0 { continue; }
        // the theme pictures are the whole row (its control is the row) and named by its heading
        if row.key == "theme" { continue; }
        let what = format!("{} {:?} ({})", row.kind, row.label, row.key);
        // a key field's Show word and Test connection button follow its box in the row
        let suffix = page.form.slot_rect(fi, Slot::Button);
        let right = if suffix.w > 0.0 { ctrl.right().max(suffix.right()) } else { ctrl.right() };
        // the buttons whose caption alone is wider than their row's insides at 200% text in
        // the 520x480 window: four with Segoe UI, two more (Password, Create an app password)
        // with a wider interface font such as DejaVu Sans (the form's buttons do not wrap their
        // caption; listed in GAPS); in no other window or size
        let caption_too_wide = window == (520, 480) && (page.zoom - 2.0).abs() < 0.01 && matches!(form_row, Row::Action { .. }) && ctrl.w > rect.w - 2.0 * pad
            && (matches!(row.key.as_str(), "server.sec.totp.start" | "contacts.manage.newBook" | "contacts.carddav" | "server.sec.pw.open" | "server.sec.app.new")
                || row.key.starts_with("server.rule.condition.remove:"));
        if !caption_too_wide && (ctrl.x < rect.x + pad - 0.5 || right > rect.right() - pad + 0.5) {
            out.push(format!("{what}: control {ctrl:?} leaves its card's padding {rect:?}"));
        }
        // cards and headings the page paints itself, over the form's label, with their own fit:
        // only the label check is theirs (their buttons and menus are checked above)
        if matches!(row.kind.as_str(), "account-card" | "calendar-days" | "calendar-card" | "folder-card" | "tag-card") { continue; }
        // a filter's card paints its own name over its row (`draw_filter_card`)
        if row.kind == "rule" { continue; }
        if label.trim().is_empty() { continue; }
        let child = catalog::dependency(&row.key).is_some();
        let label_x = rect.x + if child { mdshared_ui::settings::INLINE_CHILD_INDENT } else { pad };
        let pill = page.form.slot_rect(fi, Slot::Pill);
        // Out of office's Active/Off badge before its switch takes the label's room too
        let pill_room = if pill.w > 0.0 { pill.w + 8.0 } else { 0.0 } + super::vacation::status_badge_room(&mut p, row);
        let room = ctrl.x - 12.0 - label_x - pill_room;
        let need = p.measure(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, label) + page.advanced_tag_room(&mut p, row);
        if need > room + 0.5 {
            out.push(format!("{what}: label needs {need:.0} px, has {room:.0} beside {ctrl:?}"));
        }
    }
    out
}

/// Item 5: at the smallest window and the largest text, no label is shortened or covered by its
/// control, and no control leaves its card.
#[test]
fn labels_and_controls_fit_on_every_page_in_the_real_window() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    let mut failures = Vec::new();
    for tab in all_pages() {
        for (w, h) in WINDOWS {
            for font in TEXT_SIZES {
                for dark in [false, true] {
                    let m = window_metrics(font);
                    let mut page = white_boxes_fixture_page(tab);
                    draw_in_window(&mut page, &mut gfx, w, h, dark, &m);
                    for problem in label_problems(&page, &mut gfx, (w, h)) {
                        failures.push(format!("{tab} {w}x{h} {font} dark={dark}: {problem}"));
                    }
                }
            }
        }
    }
    failures.dedup_by(|a, b| a.replace("dark=true", "dark=false") == b.replace("dark=true", "dark=false"));
    assert!(failures.is_empty(), "{} problems:\n{}", failures.len(), failures.join("\n"));
}

/// Each control of the form against the row it was made from: a switch's state, a choice and a
/// text (or read-only value) as the row holds them. Empty when all agree.
pub(super) fn value_mismatches(page: &Page) -> Vec<String> {
    let mut out = Vec::new();
    for (i, row) in page.rows.iter().enumerate() {
        let Some(fi) = page.form_index(i) else { continue };
        let what = format!("{} {:?} ({})", row.kind, row.label, row.key);
        match page.form.rows().get(fi) {
            Some(Row::Toggle { value, .. }) if matches!(row.kind.as_str(), "toggle" | "rule" | "model" | "account-folder") && *value != row.on =>
                out.push(format!("{what}: switch shows {value}, the setting is {}", row.on)),
            Some(Row::Choice { value, .. }) if row.kind == "select" && *value != choice_index(row) =>
                out.push(format!("{what}: choice shows {value}, the setting is {}", choice_index(row))),
            Some(Row::Text { value, .. }) if matches!(row.kind.as_str(), "value" | "text" | "password") && !row.text.is_empty() && *value != row.text =>
                out.push(format!("{what}: shows {value:?}, the row holds {:?}", row.text)),
            _ => {}
        }
    }
    out
}

/// The key of the row the form's focus is on.
fn focused_key(page: &Page) -> Option<String> {
    let id = page.form.focus_id()?;
    page.form_row_index(id).map(|i| page.rows[i].key.clone())
}

/// Item 1 (look H01): at the smallest window, wrapped help inserts rows above Account's
/// details, and the form used to restore each control's value by its place: Email address and
/// Account type then showed another row's "Demo". Every control on every page shows its own
/// row's value at both window sizes and text sizes, scrolled to the end as well.
#[test]
fn every_control_shows_its_own_setting_after_the_page_reflows() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    let mut failures = Vec::new();
    for tab in all_pages() {
        for (w, h) in WINDOWS {
            for font in TEXT_SIZES {
                let m = window_metrics(font);
                let pal = crate::ui::metrics::Colours::new(false).pal;
                let mut page = white_boxes_fixture_page(tab);
                // the page first drawn wide, then in this window: the reflow keeps what the form holds
                draw_in_window(&mut page, &mut gfx, 1280, 800, false, &m);
                let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, false, &m);
                for _ in 0..40 {
                    for problem in value_mismatches(&page) {
                        failures.push(format!("{tab} {w}x{h} {font} scroll={}: {problem}", page.form.scroll()));
                    }
                    let body = page.form.body_rect();
                    if !page.form.wheel(body.cx(), body.cy(), 390.0) { break; }
                    paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
                }
            }
        }
    }
    failures.dedup();
    assert!(failures.is_empty(), "{} problems:\n{}", failures.len(), failures.join("\n"));
}

/// Item 1 (code H2): Desktop app, Recover deleted items, Troubleshooting and About & updates
/// named their controls by place. Narrowing the window wraps rows above a focused control, and
/// the focus then moved to another control (on Recover, another item's Restore). The focus
/// stays on its setting.
#[test]
fn focus_stays_on_its_setting_when_the_window_narrows() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    let m = window_metrics("xx-large");
    for tab in [settings::page::DESKTOP, settings::page::RECOVERY, settings::page::TROUBLESHOOTING, settings::page::ABOUT] {
        let mut page = if tab == settings::page::RECOVERY { super::small_pages::tests::recover_page("items") }
            else if tab == settings::page::ABOUT { super::small_pages::tests::about_page(true) }
            else { white_boxes_fixture_page(tab) };
        draw_in_window(&mut page, &mut gfx, 1280, 800, false, &m);
        // the last control of the page: every row the narrow window wraps comes before it
        let i = page.rows.iter().rposition(|r| !r.key.is_empty() && page.form_index(page.rows.iter().position(|o| std::ptr::eq(o, r)).unwrap())
            .and_then(|fi| page.form.rows().get(fi)).and_then(Row::id).is_some_and(|id| id & (NOTE_ID | VALUE_ID) == 0))
            .unwrap_or_else(|| panic!("{tab} has a control"));
        let key = page.rows[i].key.clone();
        assert!(page.form.focus_row(page.control_id(i)), "{tab}: focus {key}");
        let before = page.rows.len();
        draw_in_window(&mut page, &mut gfx, 520, 480, false, &m);
        assert!(page.rows.len() > before, "{tab}: the narrow window wraps rows ({before} -> {})", page.rows.len());
        assert_eq!(focused_key(&page).as_deref(), Some(key.as_str()), "{tab}: the focus left {key}");
        draw_in_window(&mut page, &mut gfx, 1280, 800, false, &m);
        assert_eq!(focused_key(&page).as_deref(), Some(key.as_str()), "{tab}: the focus left {key} when the window widened");
    }
}

/// Each dependent row on the page: its key, its reason, whether it is unavailable and whether
/// its help says the reason.
fn dependents(page: &Page) -> Vec<(String, &'static str, bool, bool)> {
    page.rows.iter().filter_map(|r| {
        let (_, reason) = catalog::dependency(&r.key)?;
        Some((r.key.clone(), reason, page.disabled.contains(&r.key), r.desc.contains(reason)))
    }).collect()
}

/// Item 3 (code H3, flows M09): "Available when … is on" is said by a row only while it is
/// unavailable, on every page. Message list, Composing and Calendar used to say it with the
/// parent on as well; Files' Coloured icons stayed usable with the icons off.
#[test]
fn a_dependent_row_says_why_only_while_it_is_unavailable_on_every_page() {
    let _scope = settings::CacheScope::new();
    let mut failures = Vec::new();
    let mut flipped = 0;
    for tab in all_pages() {
        let mut page = white_boxes_fixture_page(tab);
        let parents: Vec<&str> = page.rows.iter().filter_map(|r| catalog::dependency(&r.key).map(|(p, _)| p)).collect();
        let mut parents: Vec<String> = parents.into_iter().map(str::to_string).collect();
        parents.dedup();
        // each parent both ways: off (the rows are unavailable and say why) and on (they do not)
        for parent in std::iter::once(None).chain(parents.iter().map(Some)) {
            for _ in 0..2 {
                if let Some(parent) = parent {
                    let Some(i) = page.row_by_key(tab, parent) else { continue };
                    let id = page.control_id(i);
                    let row = page.rows[i].clone();
                    let value = match row.kind.as_str() {
                        "select" => FormValue::Choice(if row.index == 1 { 0 } else { 1 }),
                        _ => FormValue::Bool(!row.on),
                    };
                    page.apply(id, value);
                    page.load();
                    flipped += 1;
                }
                for (key, reason, off, says) in dependents(&page) {
                    if off != says {
                        failures.push(format!("{tab} {key} (parent {parent:?}): unavailable={off} but says {reason:?}={says}"));
                    }
                }
            }
        }
    }
    assert!(flipped >= 20, "parents switched ({flipped})");
    failures.dedup();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // Files: Coloured icons waits for Show file icons
    let mut page = white_boxes_fixture_page(settings::page::FILES);
    let icons = page.row_by_key(settings::page::FILES, "files:showIcons").unwrap();
    page.apply(page.control_id(icons), FormValue::Bool(false));
    page.load();
    assert!(page.disabled.contains("files:coloredIcons"), "Coloured icons is unavailable while the icons are off");
    let i = page.row_by_key(settings::page::FILES, "files:coloredIcons").unwrap();
    assert!(page.rows[i].desc.starts_with("Available when Show file icons is on."), "{}", page.rows[i].desc);
    page.apply(page.control_id(icons), FormValue::Bool(true));
    page.load();
    assert!(!page.disabled.contains("files:coloredIcons"));
}

/// Item 4 (code H5): Advanced is decided by setting keys and section ids, never by a row's
/// words. An address called "Mail server" or "Account type" stays on Account, and a folder
/// called "Standard folder roles" no longer takes every folder and tag below it off Folders.
#[test]
fn advanced_off_hides_settings_by_key_not_by_their_words() {
    let _scope = settings::CacheScope::new();
    Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(false)));
    // Account: addresses named like the details Advanced hides
    let mut page = white_boxes_fixture_page(settings::page::ACCOUNT);
    {
        let mut k = page.srv.as_ref().unwrap().lock().unwrap();
        k.identities = vec![
            json!({"id":"id1", "name":"Mail server", "email":"mail@kweb.ovh"}),
            json!({"id":"id2", "name":"Account type", "email":"postmaster@kweb.ovh"}),
            json!({"id":"id3", "name":"Username", "email":"user@kweb.ovh"}),
        ];
    }
    page.account_view.show_addresses();
    page.load();
    for name in ["Mail server", "Account type", "Username"] {
        assert!(page.rows.iter().any(|r| r.kind == "identity" && r.label == name), "the address {name:?} is shown");
    }
    for key in [settings::account_detail::SERVER, settings::account_detail::KIND, settings::account_detail::USERNAME] {
        assert!(!page.rows.iter().any(|r| r.key == key), "the Advanced detail {key} is hidden");
    }
    assert!(page.rows.iter().any(|r| r.key == settings::account_detail::EMAIL), "Email address stays");
    // Folders: a folder named like the roles heading, with folders and tags after it
    let mut page = white_boxes_fixture_page(settings::page::FOLDERS);
    {
        let mut k = page.srv.as_ref().unwrap().lock().unwrap();
        k.mailboxes.insert(1, json!({"id":"r", "name":"Standard folder roles", "totalEmails":2}));
    }
    page.load();
    assert!(page.rows.iter().any(|r| r.label == "Standard folder roles" && r.kind == super::folders::FOLDER_CARD), "the folder is listed");
    for name in ["Projects", "Clients", "Archive"] {
        assert!(page.rows.iter().any(|r| r.label == name), "{name} is still listed after it");
    }
    assert!(page.rows.iter().any(|r| r.kind == "section" && r.key == super::folders::TAGS_HEADING), "the tags section stays");
    assert!(!page.rows.iter().any(|r| r.key == super::folders::ROLES_SECTION || r.key.starts_with("folder.role:")),
        "the roles section is Advanced");
    // with Advanced on, the roles section is back, found by its key
    Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(true)));
    page.load();
    assert!(page.rows.iter().any(|r| r.kind == "section" && r.key == super::folders::ROLES_SECTION));
}

/// Scrolls `page` (drawn in the window) until row `i` is wholly in view, drawing it again.
pub(super) fn scroll_into_view(page: &mut Page, bmp: &mut mdshared_text::Bitmap, gfx: &mut Gfx, w: u32, h: u32, pal: &Palette, m: &Metrics, i: usize) {
    // a header that scrolls with the rows makes way first when the rows have no room for the
    // row (200% text in the smallest window), as the pointer's wheel does
    if let (Some(r), true) = (page.row_rect_of(i), page.form_heading.together.is_some()) {
        let body = page.form.body_rect();
        if r.h > body.h {
            page.wheel(body.cx(), body.cy(), 10_000.0);
            paint_in_window(page, bmp, gfx, w, h, pal, m);
        }
    }
    for _ in 0..60 {
        let (Some(r), body) = (page.row_rect_of(i), page.form.body_rect()) else { return };
        if r.y >= body.y && r.bottom() <= body.bottom() { return; }
        let dy = if r.y < body.y { r.y - body.y - 8.0 } else { r.bottom() - body.bottom() + 8.0 };
        if !page.form.wheel(body.cx(), body.cy(), dy) { return; }
        paint_in_window(page, bmp, gfx, w, h, pal, m);
    }
}

/// Item 11 (code M5): a masked address's description, website and state are said once. When
/// its help wraps under the row (the smallest window), Password & sign-in used to paint its
/// own metadata line in the row as well.
#[test]
fn a_masked_address_says_its_details_once_when_they_wrap() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    let m = window_metrics("medium");
    let pal = crate::ui::metrics::Colours::new(false).pal;
    let mut page = white_boxes_fixture_page(settings::page::SECURITY);
    {
        let mut k = page.srv.as_ref().unwrap().lock().unwrap();
        k.masked_state = 1;
        k.masked_shown = true;
        k.masked = vec![crate::masked::Masked { id: "m1".into(), email: "shop@mask.example.test".into(),
            for_domain: Some("a-shop-with-a-long-name.example".into()),
            description: Some("Newsletters and order receipts from the online shop".into()), enabled: true }];
    }
    page.load();
    let (w, h) = (520, 480);
    let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, false, &m);
    let i = page.rows.iter().position(|r| r.key == "server.masked.open:m1").expect("the masked address");
    scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, i + 1);
    scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, i);
    assert!(page.is_wrapped_help(&page.rows[i]), "the details wrap at the smallest window");
    assert_eq!(page.rows[i + 1].kind, "wrapped-help");
    let row = page.row_rect_of(i).unwrap();
    let edit = page.control_rect_of(i, None).unwrap();
    // the lower half of the row's second line (clear of the Copy pill on the first), left of
    // Edit: no muted text (the wrapped paragraph below has it)
    let line = Rect::new(row.x + 14.0, row.cy() + 10.0, (edit.x - row.x - 22.0).max(1.0), 6.0);
    if let Some(out) = std::env::var_os("MDMAIL_SETTINGS_RENDER_OUT") {
        crate::ui::shot::write_png(&std::path::PathBuf::from(out).join("masked.png"), w, h, &bmp.pixels).unwrap();
    }
    assert!(!super::tests::rect_has_rgb(&bmp, w, h, line, pal.muted, 12), "metadata painted in the row at {line:?}");
    let help = page.row_rect_of(i + 1).unwrap();
    assert!(super::tests::rect_has_rgb(&bmp, w, h, Rect::new(help.x + 14.0, help.y, 120.0, 14.0), pal.muted, 12), "the wrapped details");
}

/// Item 11 (look L03): Recover's load error says "Could not load from the server" once, not as
/// its title and again as its caption.
#[test]
fn a_load_error_is_not_said_twice() {
    let _scope = settings::CacheScope::new();
    let page = super::small_pages::tests::recover_page("error");
    let i = page.rows.iter().position(|r| r.label == crate::server_settings::LOAD_FAILED).expect("the error line");
    assert!(page.rows[i].desc.is_empty() && page.rows[i].text.is_empty(), "{:?}", page.rows[i]);
    // a server's own words that say more stay under it
    let srv = crate::server_settings::demo_identities();
    { let mut k = srv.lock().unwrap(); k.demo = false; k.error = "The archive is offline for maintenance.".into(); }
    let rows = crate::server_settings::rows("recover", &srv, &Settings::load()).unwrap();
    assert!(rows.iter().any(|r| r.label == crate::server_settings::LOAD_FAILED && r.desc == "The archive is offline for maintenance."));
}

/// How many pixels differ between `a` and `b` outside `skip`.
fn changed_outside(a: &mdshared_text::Bitmap, b: &mdshared_text::Bitmap, w: u32, h: u32, skip: &[Rect]) -> (usize, Option<(u32, u32)>) {
    let mut n = 0;
    let mut first = None;
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            if skip.iter().any(|r| r.contains(fx, fy)) { continue; }
            let i = ((y * w + x) * 4) as usize;
            if (0..3).any(|c| a.pixels[i + c].abs_diff(b.pixels[i + c]) > 2) {
                n += 1;
                first.get_or_insert((x, y));
            }
        }
    }
    (n, first)
}

/// A drop-down of five choices inserted into the page before row `at` (for a page whose own
/// drop-downs are elsewhere), as `composing::tests::security_page` does.
fn with_test_choice(page: &mut Page, at: usize) {
    let mut rows = page.rows.clone();
    rows.insert(at, SettingRow { kind: "select".into(), key: "test.choice".into(), label: "Choice".into(),
        options: ["One", "Two", "Three", "Four", "Five"].map(String::from).to_vec(), ..Default::default() });
    page.set_form_rows(rows);
}

/// Opens the popup of row `key` (its drop-down, or the slot's menu) with the pointer.
fn open_popup(page: &mut Page, key: &str, slot: Option<Slot>) -> Rect {
    let i = page.rows.iter().position(|r| r.key == key).unwrap_or_else(|| panic!("no row {key}"));
    let target = page.control_rect_of(i, slot).unwrap_or_else(|| panic!("{key} is not in view"));
    page.press(target.cx(), target.cy(), Mods::default(), 1);
    page.release(target.cx(), target.cy());
    assert!(page.dropdown_open(), "{key} opens its popup");
    target
}

/// Item 2 (code H1, look H02): with a drop-down or a "⋯" menu open, nothing outside it changes.
/// Calendar's rows used to turn into colour buttons, Folders lost its icons and nesting,
/// Account its avatars, Out of office its preview and Filters its editor's preview link,
/// because their painters were skipped while any popup was open.
#[test]
fn nothing_outside_an_open_popup_changes() {
    let _scope = settings::CacheScope::new();
    crate::tags::save_for("mail@kweb.ovh", &crate::tags::defaults());
    let mut gfx = crate::ui::settings_page::test_gfx();
    let m = window_metrics("medium");
    let pal = crate::ui::metrics::Colours::new(false).pal;
    let (w, h) = (1280, 800);
    let mut failures = Vec::new();
    type Setup = fn(&mut Page) -> (String, Option<Slot>);
    let cases: [(&str, &str, Setup); 7] = [
        ("calendar", settings::page::CALENDAR, |_| ("defaultEventLength".into(), None)),
        ("calendar cards", settings::page::CALENDAR, |page| {
            // a drop-down just above the calendars, so their cards stand beside and under it
            let at = page.rows.iter().position(|r| r.kind == "calendar-card").unwrap();
            with_test_choice(page, at - 1);
            ("test.choice".into(), None)
        }),
        ("folders", settings::page::FOLDERS, |page| {
            let key = page.rows.iter().find(|r| r.kind == "tag-card").unwrap().key.clone();
            (key, Some(Slot::More))
        }),
        ("account", settings::page::ACCOUNT, |_| ("accounts.remove.1".into(), Some(Slot::More))),
        ("out of office", settings::page::VACATION, |page| {
            page.vacation_view.preview_open = true;
            page.load();
            let at = page.rows.iter().position(|r| r.key == super::vacation::PREVIEW_PANEL).unwrap();
            with_test_choice(page, at);
            ("test.choice".into(), None)
        }),
        ("filters editor", settings::page::FILTERS, |page| {
            crate::server_settings::button("server.rule.edit:reviews", page.srv.as_ref().unwrap());
            page.load();
            // a drop-down (the most choices), not segments
            let key = page.rows.iter().filter(|r| r.kind == "select").max_by_key(|r| r.options.len()).unwrap().key.clone();
            (key, None)
        }),
        ("contacts", settings::page::CONTACTS, |page| {
            with_test_choice(page, 1);
            ("test.choice".into(), None)
        }),
    ];
    for (name, tab, setup) in cases {
        let mut page = white_boxes_fixture_page(tab);
        let (key, slot) = setup(&mut page);
        let mut closed = draw_in_window(&mut page, &mut gfx, w, h, false, &m);
        let i = page.rows.iter().position(|r| r.key == key).unwrap();
        scroll_into_view(&mut page, &mut closed, &mut gfx, w, h, &pal, &m, i);
        let (hits, cards) = (page.calendar.hit_count(), page.calendar.card_rects());
        let target = open_popup(&mut page, &key, slot);
        let mut open = mdshared_text::Bitmap::new(w, h);
        paint_in_window(&mut page, &mut open, &mut gfx, w, h, &pal, &m);
        assert!(page.dropdown_open(), "{name}: the popup stays open");
        // painted once for each band around the popup, the calendar records each part once
        assert_eq!((page.calendar.hit_count(), page.calendar.card_rects()), (hits, cards), "{name}: the cards' parts");
        let body = page.form.body_rect();
        let cover = page.popup_cover(&mut Painter::new(&mut mdshared_text::Bitmap::new(1, 1), &mut gfx, 1.0), body).unwrap();
        assert!(cover.w < body.w, "{name}: the popup's place is known");
        if let Some(out) = std::env::var_os("MDMAIL_SETTINGS_RENDER_OUT").map(std::path::PathBuf::from) {
            crate::ui::shot::write_png(&out.join(format!("popup-{}-closed.png", name.replace(' ', "-"))), w, h, &closed.pixels).unwrap();
            crate::ui::shot::write_png(&out.join(format!("popup-{}-open.png", name.replace(' ', "-"))), w, h, &open.pixels).unwrap();
        }
        // the popup and its shadow, and the control that opened it (its open and focused look)
        let skip = [cover.inset(-16.0), target.inset(-6.0)];
        let (n, first) = changed_outside(&closed, &open, w, h, &skip);
        if n > 0 { failures.push(format!("{name}: {n} pixels changed outside the popup {cover:?}, first at {first:?}")); }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Item 2: an overlay never paints over an open popup. Account's storage meter used to paint
/// its bar over a menu opened above it.
#[test]
fn nothing_paints_over_an_open_popup() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    let m = window_metrics("medium");
    let pal = crate::ui::metrics::Colours::new(false).pal;
    let (w, h) = (1280, 800);
    let mut page = white_boxes_fixture_page(settings::page::ACCOUNT);
    let meter = page.rows.iter().position(|r| r.kind == "meter").expect("the storage meter");
    with_test_choice(&mut page, meter);
    let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, false, &m);
    let i = page.rows.iter().position(|r| r.key == "test.choice").unwrap();
    scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, i + 1);
    open_popup(&mut page, "test.choice", None);
    let body = page.form.body_rect();
    let menu = page.choice_popup_rect(&mut Painter::new(&mut mdshared_text::Bitmap::new(1, 1), &mut gfx, 1.0), body).unwrap();
    let meter = page.rows.iter().position(|r| r.kind == "meter").unwrap();
    let bar = meter_bar(page.row_rect_of(meter).unwrap(), page.rows[meter].index).expect("a bar");
    assert!(menu.y < bar.y && menu.bottom() > bar.bottom() && menu.x < bar.right() && bar.x < menu.right(),
        "the menu {menu:?} covers the bar {bar:?}");
    let inside = menu.inset(3.0);
    let outside = [Rect::new(0.0, 0.0, w as f32, inside.y), Rect::new(0.0, inside.bottom(), w as f32, h as f32),
        Rect::new(0.0, 0.0, inside.x, h as f32), Rect::new(inside.right(), 0.0, w as f32, h as f32)];
    // the positive control: with the menu closed, another usage does change that region
    let original = page.rows[meter].index;
    assert_eq!(page.key(&KeyName::Escape, Mods::default(), None), Act::Redraw);
    assert!(!page.dropdown_open());
    let mut a = mdshared_text::Bitmap::new(w, h);
    paint_in_window(&mut page, &mut a, &mut gfx, w, h, &pal, &m);
    page.rows[meter].index = if original > 50 { 5 } else { 95 };
    let mut b = mdshared_text::Bitmap::new(w, h);
    paint_in_window(&mut page, &mut b, &mut gfx, w, h, &pal, &m);
    assert!(changed_outside(&a, &b, w, h, &outside).0 > 0, "the meter's bar lies in the menu's region");
    page.rows[meter].index = original;
    open_popup(&mut page, "test.choice", None);
    // the same menu over another usage: what is in the menu does not change
    let mut a = mdshared_text::Bitmap::new(w, h);
    paint_in_window(&mut page, &mut a, &mut gfx, w, h, &pal, &m);
    page.rows[meter].index = if page.rows[meter].index > 50 { 5 } else { 95 };
    let mut b = mdshared_text::Bitmap::new(w, h);
    paint_in_window(&mut page, &mut b, &mut gfx, w, h, &pal, &m);
    assert!(page.dropdown_open());
    let (n, first) = changed_outside(&a, &b, w, h, &outside);
    assert_eq!(n, 0, "the meter painted over the menu {menu:?} (first at {first:?})");
}

/// `MDMAIL_SETTINGS_RENDER_OUT=<dir>` writes the cases of this review in the real window
/// (docs/reviews/c17-render): Account at 520×480 scrolled to its details, Calendar with a
/// drop-down open, Appearance's Density and Desktop's "How links open" at 520×480, light and dark.
#[test]
fn render_window_cases() {
    let _scope = settings::CacheScope::new();
    let Some(out) = std::env::var_os("MDMAIL_SETTINGS_RENDER_OUT").map(std::path::PathBuf::from) else { return };
    let mut gfx = crate::ui::settings_page::test_gfx();
    for (theme, dark) in [("light", false), ("dark", true)] {
        let pal = crate::ui::metrics::Colours::new(dark).pal;
        for font in ["medium", "xx-large"] {
            let m = window_metrics(font);
            let size = if font == "medium" { "" } else { "-xl" };
            let shots: [(&str, &str, &str, u32, u32); 5] = [
                ("account", settings::page::ACCOUNT, "", 520, 480),
                ("appearance", settings::page::APPEARANCE, "density", 520, 480),
                ("desktop", settings::page::DESKTOP, "protocolOpenMode", 520, 480),
                ("calendar", settings::page::CALENDAR, "calendarViewMode", 520, 480),
                ("calendar-caldav", settings::page::CALENDAR, "calendar.link.caldav", 520, 480),
            ];
            for (name, tab, key, w, h) in shots {
                let mut page = white_boxes_fixture_page(tab);
                let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, dark, &m);
                if name == "account" {
                    // the look review's case: scrolled about 390 px, to Email address and Account type
                    let body = page.form.body_rect();
                    page.form.wheel(body.cx(), body.cy(), 390.0);
                    paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
                } else if let Some(i) = page.rows.iter().position(|r| r.key == key) {
                    // the row with a label stacked above it
                    let first = (0..i).rev().take_while(|&j| page.rows[j].kind == "wrapped-label" || page.rows[j].kind == "wrapped-space")
                        .last().unwrap_or(i);
                    scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, i);
                    scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, first);
                }
                crate::ui::shot::write_png(&out.join(format!("{name}-{w}x{h}{size}-{theme}.png")), w, h, &bmp.pixels).unwrap();
            }
            if font != "medium" { continue; }
            // Calendar with Default event length open, wide and in the smallest window
            for (w, h) in [(1280u32, 800u32), (520, 480)] {
                let mut page = white_boxes_fixture_page(settings::page::CALENDAR);
                let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, dark, &m);
                let i = page.rows.iter().position(|r| r.key == "defaultEventLength").unwrap();
                // the calendars above the drop-down stay in view beside its menu
                let cards = page.rows.iter().position(|r| r.kind == "calendar-card").unwrap();
                scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, cards);
                scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, i);
                let Some(target) = page.control_rect_of(i, None) else { continue };
                page.press(target.cx(), target.cy(), Mods::default(), 1);
                page.release(target.cx(), target.cy());
                paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
                crate::ui::shot::write_png(&out.join(format!("calendar-menu-{w}x{h}-{theme}.png")), w, h, &bmp.pixels).unwrap();
            }
        }
    }
}

/// Item 5 (look M02): at large text a page's title wraps instead of ending in "…" (Recover
/// deleted items at 150%), and when the header leaves too little room for two rows (Backup &
/// sync at 200%) the header scrolls away with the rows: down, the header goes first and the
/// rows get its room; up, it comes back once the rows are at their top.
#[test]
fn a_large_header_wraps_and_scrolls_away_with_the_rows() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    let pal = crate::ui::metrics::Colours::new(false).pal;
    let m = window_metrics("xx-large");
    let mut page = super::small_pages::tests::recover_page("items");
    draw_in_window(&mut page, &mut gfx, 520, 480, false, &m);
    assert!(page.title_lines >= 2, "the long title wraps ({} line)", page.title_lines);
    let m = window_metrics("huge");
    assert!(m.text_scale >= 2.0, "200% text");
    for tab in [settings::page::BACKUP, settings::page::RECOVERY, settings::page::AI] {
        let mut page = white_boxes_fixture_page(tab);
        let mut bmp = draw_in_window(&mut page, &mut gfx, 520, 480, false, &m);
        let before = page.form.body_rect();
        assert!(page.form_heading.together.is_some(), "{tab}: too little room under the header for two rows");
        if tab == settings::page::AI {
            // it opens with its title whole above the rows (it used to open with none at 200%)
            // and a control's room above its Save footer
            assert!(before.y + 0.5 >= page.title_end && page.title_end > 0.0, "{tab}: the title shows whole at rest ({before:?}, title to {})", page.title_end);
            assert!(before.h >= 60.0 - 0.5, "{tab}: the rows keep some room ({before:?})");
        } else {
            // round 2 (look M02): at first display no room is kept for the rows at the
            // header's cost: the whole header shows, or (taller than the page) fills it
            assert!(page.form_heading.overflow == 0.0 || before.h <= 2.5, "{tab}: the header is whole at rest ({before:?})");
        }
        // down: the header scrolls away first, the rows stay at their top and grow
        // (the form may have scrolled its first control into the small room already)
        let scroll = page.form.scroll();
        // (first the part of the header under the rows scrolls into view, then the rows grow)
        let max = page.form_heading.together.unwrap();
        while page.form_heading.from_end < max {
            assert!(page.wheel(before.cx(), before.cy(), 40.0));
            paint_in_window(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m);
            // (the step that takes the last of the header passes the rest to the rows)
            if page.form_heading.from_end < max { assert_eq!(page.form.scroll(), scroll, "{tab}: the header goes before the rows move"); }
        }
        let after = page.form.body_rect();
        assert!(after.y < before.y - 30.0 && after.h > before.h + 30.0, "{tab}: the rows get the header's room ({before:?} -> {after:?})");
        // with the header gone, AI's rows have a control's room above Save in any case
        assert!(tab != settings::page::AI || after.h + 0.5 >= 60.0, "{tab}: a control's room once the header has gone ({after:?})");
        // far down: the rows scroll once the header has gone (when they are longer than the room)
        let longer = page.form.rect_of_row(page.form.rows().len() - 1).bottom() > after.bottom() + 1.0;
        page.wheel(after.cx(), after.cy(), 2000.0);
        paint_in_window(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m);
        assert!(!longer || page.form.scroll() > scroll, "{tab}: the rows scroll after the header");
        // all the way up: the rows reach their top, then the header is back
        for _ in 0..20 { page.wheel(after.cx(), after.cy(), -400.0); paint_in_window(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m); }
        assert_eq!(page.form.scroll(), 0.0);
        assert_eq!(page.form.body_rect(), before, "{tab}: the header is back");
    }
}

/// Round 3 (code 4): while a text field had the keyboard, every frame scrolled the header away
/// again, so at 200% text the heading could not be scrolled back into view. Focusing the field
/// or typing in it still makes way for it; scrolling back up then keeps the heading in view.
#[test]
fn a_focused_field_lets_the_header_scroll_back_into_view() {
    let _scope = settings::CacheScope::new();
    let mut gfx = crate::ui::settings_page::test_gfx();
    let pal = crate::ui::metrics::Colours::new(false).pal;
    let m = window_metrics("huge");
    let mut checked = Vec::new();
    for tab in all_pages() {
        let mut page = white_boxes_fixture_page(tab);
        let mut bmp = draw_in_window(&mut page, &mut gfx, 520, 480, false, &m);
        let Some(max) = page.form_heading.together.filter(|&max| max > 0.0) else { continue };
        let Some(id) = page.rows.iter().enumerate()
            .filter(|(i, r)| r.kind == "text" && !page.disabled.contains(&r.key) && page.form_index(*i).is_some())
            .map(|(i, _)| page.control_id(i)).collect::<Vec<_>>().into_iter()
            .find(|&id| page.form.focus_row(id) && page.form.focused_text_id() == Some(id)) else { continue };
        let draw = |page: &mut Page, bmp: &mut mdshared_text::Bitmap, gfx: &mut Gfx| paint_in_window(page, bmp, gfx, 520, 480, &pal, &m);
        // the field takes the keyboard: the header makes way
        draw(&mut page, &mut bmp, &mut gfx);
        assert_eq!(page.form_heading.from_end, max, "{tab}: the header makes way for the focused field");
        // scrolled all the way up with the field still focused: the heading comes back and stays
        let body = page.form.body_rect();
        for _ in 0..20 { page.wheel(body.cx(), body.cy(), -400.0); draw(&mut page, &mut bmp, &mut gfx); }
        assert_eq!(page.form.focused_text_id(), Some(id), "{tab}: the field keeps the keyboard");
        for _ in 0..3 { draw(&mut page, &mut bmp, &mut gfx); }
        assert_eq!(page.form_heading.from_end, 0.0, "{tab}: the heading stays in view while the field is idle");
        // typing in it makes way again
        page.key(&KeyName::Char('x'), Mods::default(), Some("x"));
        draw(&mut page, &mut bmp, &mut gfx);
        if page.form.focused_text_id() == Some(id) {
            assert_eq!(page.form_heading.from_end, max, "{tab}: typing makes way for the field");
        }
        checked.push(tab);
    }
    assert!(!checked.is_empty(), "a page whose header scrolls with its rows has a text field");
}

/// Chooses option `k` of row `key` shown as a long choice under its label (`wrap_choice`): its
/// Change button opens the menu, then the option is pressed, as a pointer does.
fn pick_wrapped_choice(page: &mut Page, gfx: &mut Gfx, key: &str, k: usize) -> Act {
    let i = page.rows.iter().position(|r| r.key == key).unwrap();
    assert!(page.wrapped_for(key).is_some_and(|l| l.wrap_choice), "{key} is a long choice with Change");
    open_popup(page, key, Some(Slot::More));
    // the menu is placed where it is drawn
    let m = window_metrics("medium");
    draw_in_window(page, gfx, 520, 480, false, &m);
    let fi = page.form_index(i).unwrap();
    let anchor = page.form.slot_rect(fi, Slot::More);
    let items = page.rows[i].options.iter().enumerate().map(|(n, label)| Item::new(n, label)).collect();
    let mut menu = Menu::new(items, anchor.x, anchor.bottom() + 4.0, false).around(anchor).min_width(anchor.w);
    menu.place_in(&mut Painter::new(&mut mdshared_text::Bitmap::new(1, 1), gfx, 1.0), page.form.body_rect());
    let item = menu.row_rect(k);
    page.press(item.cx(), item.cy(), Mods::default(), 1);
    page.release(item.cx(), item.cy())
}

/// Round 2, item 1 (code H1): New folder's "Place inside" is a long choice under its label with
/// Change when a folder's path is long. Choosing a parent kept the row's old selection, so the
/// caption still named the first parent, choosing that one again was ignored as already chosen,
/// and Create made the folder under the other. Edit, resize, edit again and submit in the real
/// window: the caption, the menu's check and what Create uses agree each time.
#[test]
fn a_long_choice_shows_and_submits_what_was_chosen_across_a_resize() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let m = window_metrics("medium");
    let mut page = white_boxes_fixture_page(settings::page::FOLDERS);
    page.srv.as_ref().unwrap().lock().unwrap().mailboxes.push(
        json!({"id":"l", "parentId":"p", "name":"Receipts from the long-running renovation of the house", "totalEmails":1}));
    page.load();
    let choices = super::folders::parent_choices(&page.folder_boxes(), None);
    let names: Vec<String> = choices.iter().map(|(_, n)| n.clone()).collect();
    page.folders_editor(super::folders::Editor::NewFolder { choices: choices.clone(), anchor: "".into(), parent: "".into(), name: "Tiles".into() },
        super::folders::NEW_NAME);
    let parent = |page: &Page| match &page.folders_view.editor {
        Some(super::folders::Editor::NewFolder { parent, .. }) => parent.clone(),
        _ => panic!("the New folder editor is open"),
    };
    // the caption above Change: the wrapped label's second line names the choice
    let caption = |page: &Page| {
        let i = page.rows.iter().position(|r| r.key == super::folders::PARENT).unwrap();
        let above = page.rows[..i].iter().rposition(|r| r.kind == "wrapped-label").unwrap();
        page.rows[above].desc.clone()
    };
    let projects = choices.iter().position(|(id, _)| id == "p").unwrap();
    let archive = choices.iter().position(|(id, _)| id == "a").unwrap();
    let mut bmp = draw_in_window(&mut page, &mut gfx, 520, 480, false, &m);
    let pal = crate::ui::metrics::Colours::new(false).pal;
    let at = page.rows.iter().position(|r| r.key == super::folders::PARENT).unwrap();
    scroll_into_view(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m, at);
    // edit: inside Projects
    assert_eq!(pick_wrapped_choice(&mut page, &mut gfx, super::folders::PARENT, projects), Act::Redraw);
    paint_in_window(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m);
    assert_eq!((parent(&page), caption(&page)), ("p".to_string(), names[projects].clone()), "after the first choice");
    // resize: the wide window, then back
    draw_in_window(&mut page, &mut gfx, 1280, 800, false, &m);
    let mut bmp = draw_in_window(&mut page, &mut gfx, 520, 480, false, &m);
    let at = page.rows.iter().position(|r| r.key == super::folders::PARENT).unwrap();
    scroll_into_view(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m, at);
    assert_eq!(caption(&page), names[projects], "after the resize");
    // edit again: Archive, then back to Projects (no longer ignored as "already chosen")
    pick_wrapped_choice(&mut page, &mut gfx, super::folders::PARENT, archive);
    paint_in_window(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m);
    assert_eq!((parent(&page), caption(&page)), ("a".to_string(), names[archive].clone()));
    pick_wrapped_choice(&mut page, &mut gfx, super::folders::PARENT, projects);
    paint_in_window(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m);
    assert_eq!((parent(&page), caption(&page)), ("p".to_string(), names[projects].clone()), "choosing the first parent again");
    // submit: Create asks for the folder the caption names
    let create = page.rows.iter().position(|r| r.key == "server.folder.create").unwrap();
    scroll_into_view(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m, create);
    let button = page.control_rect_of(create, Some(Slot::Button)).expect("Create");
    page.press(button.cx(), button.cy(), Mods::default(), 1);
    assert_eq!(page.release(button.cx(), button.cy()), Act::Button("server.folder.create".into()));
    assert_eq!(parent(&page), "p", "Create uses the parent shown");
}

/// Round 2, item 2 (look R01, code M1, flows R7) and the M01 leftover: the shown account's card
/// has nothing to press (its Sign out is the page's own row): it is read-only, with no button,
/// no hit and no Tab stop, and its name and caption take the row. Every card's caption is said
/// in full: on one line, or wrapped under the name (the smallest window cut all three).
#[test]
fn account_cards_have_no_empty_button_and_say_their_caption_in_full() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    for (w, h) in WINDOWS {
        for font in TEXT_SIZES {
            let m = window_metrics(font);
            let mut page = white_boxes_fixture_page(settings::page::ACCOUNT);
            draw_in_window(&mut page, &mut gfx, w, h, false, &m);
            let case = format!("{w}x{h} {font}");
            let current = page.rows.iter().position(|r| r.key == "accounts.remove.0").unwrap();
            assert!(page.rows[current].text.is_empty(), "{case}: the shown account's Sign out is its own row");
            let fi = page.form_index(current).unwrap();
            let id = page.form.rows()[fi].id().unwrap();
            assert!(!matches!(page.form.rows()[fi], Row::Action { .. }) && id & VALUE_ID != 0, "{case}: the card is read-only");
            // no Tab stop: focus every control in turn and never land on the card
            assert!(!page.form.focus_row(id) || page.form.focus_id() != Some(id), "{case}: the card takes no focus");
            // a press on it does nothing
            let rect = page.row_rect_of(current).unwrap();
            page.press(rect.right() - 40.0, rect.cy(), Mods::default(), 1);
            assert_eq!(page.release(rect.right() - 40.0, rect.cy()), Act::None, "{case}: nothing to press on the card");
            let mut scratch = mdshared_text::Bitmap::new(1, 1);
            let mut p = Painter::new(&mut scratch, &mut gfx, 1.0);
            p.scale = page.zoom;
            for (i, row) in page.rows.iter().enumerate().filter(|(_, r)| r.kind == "account-card") {
                let fi = page.form_index(i).unwrap();
                let rect = page.form.rect_of_row(fi);
                let (_, width) = account::caption_span(&page, row, fi, rect);
                // the name (the empty button used to take its room) and the caption: each on one
                // line, or wrapped with the rows after the card reserved for them
                let one_line = p.measure(Face::Ui, 12.0, &row.desc).ceil() <= width
                    && p.measure(Face::Semibold, 14.0, &row.label).ceil() <= width;
                let wrapped = page.wrapped_for_row(row).filter(|l| l.help_rows > 0);
                assert!(one_line || wrapped.is_some(), "{case}: {:?} / {:?} is cut ({width} px)", row.label, row.desc);
                if let Some(layout) = wrapped {
                    let last = page.row_rect_of(i + layout.help_rows).unwrap();
                    // as the card paints it (`card_layout`): beside the avatar, or across the card under it
                    let bottom = account::card_layout(&page, &mut p, row, fi, rect).caption.bottom();
                    assert!(bottom <= last.bottom(), "{case}: {:?}'s wrapped text fits its rows", row.label);
                }
            }
        }
    }
}

/// Whether `bmp` (`w` wide) has a pixel within `tol` of `target` in `r`.
fn ink_in(bmp: &mdshared_text::Bitmap, w: u32, h: u32, r: Rect, target: [u8; 3], tol: u8) -> bool {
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

/// Whether `bmp` (`w` wide) has a letter's pixel of colour `target` on the page `page` in `r`:
/// one channel within `tol` of it, the pixel well off the page. Light text is drawn with
/// coloured edges (`[92, 92, 144]` for grey `[92, 92, 92]`), which [`ink_in`] misses.
fn letter_ink_in(bmp: &mdshared_text::Bitmap, w: u32, h: u32, r: Rect, target: [u8; 3], page: [u8; 3], tol: u8) -> bool {
    let x0 = (r.x.floor().max(0.0) as u32).min(w);
    let x1 = (r.right().ceil().max(0.0) as u32).min(w);
    let y0 = (r.y.floor().max(0.0) as u32).min(h);
    let y1 = (r.bottom().ceil().max(0.0) as u32).min(h);
    (y0..y1).any(|y| (x0..x1).any(|x| {
        let i = ((y * w + x) * 4) as usize;
        let px = [bmp.pixels[i + 2], bmp.pixels[i + 1], bmp.pixels[i]];
        (0..3).any(|c| px[c].abs_diff(target[c]) <= tol) && (0..3).any(|c| px[c].abs_diff(page[c]) > 60)
    }))
}

/// Round 3 (look N01): an account card whose caption wraps onto the rows after it was drawn only
/// while its first row showed, so one more pixel of scrolling (81 to 82 px at 100%) wiped the
/// caption lines still in view, leaving empty rows. Scrolled a pixel at a time across that
/// point, every caption line in view is painted, at 100%, 150% and 200% text, light and dark.
#[test]
fn a_wrapped_account_caption_stays_painted_while_its_card_scrolls_away() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let (w, h) = (520, 480);
    for font in ["medium", "xx-large", "huge"] {
        for dark in [false, true] {
            let m = window_metrics(font);
            let pal = crate::ui::metrics::Colours::new(dark).pal;
            let mut page = white_boxes_fixture_page(settings::page::ACCOUNT);
            let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, dark, &m);
            let case = format!("{font} dark={dark}");
            let wrapped: Vec<usize> = page.rows.iter().enumerate()
                .filter(|(_, r)| r.kind == "account-card" && page.wrapped_for_row(r).is_some_and(|l| l.help_rows > 0))
                .map(|(i, _)| i).collect();
            assert!(!wrapped.is_empty(), "{case}: the fixture has a card with a wrapped caption");
            for i in wrapped {
                // bring the card's first row just under the top of the body
                for _ in 0..80 {
                    let (Some(r), body) = (page.row_rect_of(i), page.form.body_rect()) else { break };
                    let dy = r.y - body.y - 2.0;
                    if dy.abs() < 1.0 || !page.form.wheel(body.cx(), body.cy(), dy) { break; }
                    paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
                }
                let mut checked = 0;
                // then a pixel at a time until the caption has left the body
                for step in 0..160 {
                    let body = page.form.body_rect();
                    let row = &page.rows[i];
                    let fi = page.form_index(i).unwrap();
                    let rect = page.form.rect_of_row(fi);
                    let mut scratch = mdshared_text::Bitmap::new(1, 1);
                    let mut p = Painter::new(&mut scratch, &mut gfx, 1.0);
                    p.scale = page.zoom;
                    // where the card paints its caption (`card_layout`)
                    let (_, width) = account::caption_span(&page, row, fi, rect);
                    let (_, _, caption_line, _) = account::card_text(&mut p, row, width);
                    let text = account::card_layout(&page, &mut p, row, fi, rect);
                    let (x, width, top, caption) = (text.caption.x, text.caption.w, text.caption.y, text.caption.h);
                    if top + caption <= body.y { break; }
                    // the caption's part in view: three quarters of a line show its letters
                    let shown = Rect::new(x, top.max(body.y), width, (top + caption).min(body.bottom()) - top.max(body.y));
                    if shown.h >= 0.75 * caption_line && rect.y < body.y {
                        assert!(ink_in(&bmp, w, h, scale_rect(shown, page.zoom), pal.muted, 48),
                            "{case}: card {i} at step {step} (row top {} vs body {}): its caption lines in {shown:?} are blank", rect.y, body.y);
                        checked += 1;
                    }
                    if !page.form.wheel(body.cx(), body.cy(), 1.0) { break; }
                    paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
                }
                assert!(checked > 0, "{case}: card {i}'s first row scrolled away with caption lines still in view");
            }
        }
    }
}

/// The Account fixture with two more cards: the demo's saved sign-in (its caption's address is
/// wider than the card at 200% text) and a name that is one long address.
fn account_page_with_long_cards() -> Page {
    let mut page = white_boxes_fixture_page(settings::page::ACCOUNT);
    let at = page.managed_accounts.len() - 1;
    page.managed_accounts.insert(at, row_of("account-card", "accounts.remove.2".into(), "Support desk",
        "Saved sign-in · support@example.org · demo.example.invalid · Password", "Remove"));
    page.managed_accounts.insert(at + 1, row_of("account-card", "accounts.remove.3".into(),
        "someone.with.a.rather.long.address@a-long-company-domain.example", "Saved sign-in · mail.example.test · Password", "Remove"));
    page.load();
    page
}

/// Round 3 (look N03): at 200% text the second card's caption put an address wider than the
/// card on a line of its own and ran 28 px past the card's border. A word that cannot fit breaks
/// inside, so no card's name or caption leaves the card, at any size, light and dark.
#[test]
fn account_card_text_never_runs_past_its_card() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let (w, h) = (520, 480);
    for font in ["medium", "xx-large", "huge"] {
        for dark in [false, true] {
            let m = window_metrics(font);
            let pal = crate::ui::metrics::Colours::new(dark).pal;
            let mut page = account_page_with_long_cards();
            let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, dark, &m);
            let case = format!("{font} dark={dark}");
            let cards: Vec<usize> = page.rows.iter().enumerate().filter(|(_, r)| r.kind == "account-card").map(|(i, _)| i).collect();
            let mut seen = 0;
            // down the whole page a few pixels at a time: every card's part in view
            for _ in 0..240 {
                let body = page.form.body_rect();
                for &i in &cards {
                    let extra = page.wrapped_for_row(&page.rows[i]).map_or(0, |l| l.help_rows);
                    let (Some(first), Some(last)) = (page.row_rect_of(i), page.row_rect_of(i + extra)) else { continue };
                    let top = first.y.max(body.y);
                    let bottom = last.bottom().min(body.bottom());
                    if bottom - top < 4.0 { continue; }
                    // past the card's right edge, short of the scroll bar's lane
                    let outside = Rect::new(first.right() + 1.0, top, 10.0, bottom - top);
                    for (colour, what) in [(pal.muted, "caption"), (pal.text, "name")] {
                        assert!(!letter_ink_in(&bmp, w, h, scale_rect(outside, page.zoom), colour, pal.page, 40),
                            "{case}: card {i}'s {what} ({:?} / {:?}) runs past its card at {outside:?}", page.rows[i].label, page.rows[i].desc);
                    }
                    seen += 1;
                }
                if !page.form.wheel(body.cx(), body.cy(), 12.0) { break; }
                paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
            }
            assert!(seen > 0, "{case}: no card was checked");
        }
    }
}

/// Round 2, item 3 (look R02): a label above an unavailable control is drawn dim, as the form
/// dims one beside it. Composing's Received address matching (unavailable until replies come
/// from the receiving address) turned full black once it stacked at 520×480.
#[test]
fn a_stacked_label_is_dim_while_its_control_is_unavailable() {
    let _scope = settings::CacheScope::new();
    Settings::put("autoSelectReplyIdentity", Some(json!(false)));
    let mut gfx = test_gfx();
    let mut checked = 0;
    for font in TEXT_SIZES {
        let m = window_metrics(font);
        for dark in [false, true] {
            let pal = crate::ui::metrics::Colours::new(dark).pal;
            let mut page = super::composing::tests::page();
            let mut bmp = draw_in_window(&mut page, &mut gfx, 520, 480, dark, &m);
            let i = page.row_by_key(settings::page::COMPOSING, "replyIdentityMatch").unwrap();
            assert!(page.disabled.contains("replyIdentityMatch"));
            let Some(layout) = page.wrapped_for_row(&page.rows[i]).filter(|l| l.label_rows > 0) else { continue };
            let label = i - layout.label_rows;
            scroll_into_view(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m, label);
            let r = page.row_rect_of(label).unwrap();
            // where the stacked label stands in its rows (`stacked_text`)
            let (_, top, _) = page.stacked_text(&mut Painter::new(&mut mdshared_text::Bitmap::new(1, 1), &mut gfx, page.zoom), label).unwrap();
            let text = scale_rect(Rect::new(r.x + 14.0, top, (r.w - 28.0).max(1.0), 18.0), page.zoom);
            assert!(super::tests::rect_has_rgb(&bmp, 520, 480, text, pal.faint, 24), "{font} dark={dark}: the label is drawn dim");
            assert!(!super::tests::rect_has_rgb(&bmp, 520, 480, text, pal.text, 4), "{font} dark={dark}: the label is not in full text colour");
            checked += 1;
        }
    }
    assert!(checked > 0, "the label stacks in the smallest window");
}

/// Round 2, item 4 (look M01): a filter's conflict warning ("… catches this mail first and
/// stops.") ended in "firs…" in its one-line banner at 520×480. It wraps, with Move above it
/// under the text, and its card makes room for it; on one line where it fits.
#[test]
fn a_filter_warning_wraps_with_its_fix_under_it() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let mut stacked = 0;
    for (w, h) in WINDOWS {
        for font in TEXT_SIZES {
            let m = window_metrics(font);
            let pal = crate::ui::metrics::Colours::new(false).pal;
            let mut page = white_boxes_fixture_page(settings::page::FILTERS);
            let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, false, &m);
            let i = page.rows.iter().position(|r| r.kind == "rule" && !r.text.is_empty()).expect("a filter with a warning");
            let rule = page.rows[i].clone();
            assert!(rule.text.contains("first and stops"), "{}", rule.text);
            let col = page.form.column_rect();
            let small = Metrics::DEFAULT.text_small;
            let mut scratch = mdshared_text::Bitmap::new(1, 1);
            let layout = {
                let mut p = Painter::new(&mut scratch, &mut gfx, 1.0);
                p.scale = page.zoom;
                super::filters::warning_layout(&mut p, &rule.text, col.w - 20.0, small)
            };
            let case = format!("{w}x{h} {font}");
            let extra = page.warning_extra(&rule);
            assert_eq!(extra > 0, layout.stacked, "{case}: a wrapped warning has spaces of its own");
            // a name too long for its line wraps into spaces of its own, above the summary and
            // the warning (`filter_name_rows`), as the card lays them out
            let names = page.filter_name_extra(&rule);
            let warning_row = i + usize::from(rule.filter_summary.is_some()) + 1 + extra + names;
            scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, warning_row);
            // the banner's top, under the card's head, its name's spaces and its summary
            let banner_top = |page: &Page| {
                let head = page.row_rect_of(i).unwrap().bottom() + names as f32 * page.filter_space_pitch();
                if rule.filter_summary.is_some() { head + 40.0 } else { head + 2.0 }
            };
            let top = banner_top(&page);
            let room = page.row_rect_of(warning_row).unwrap().bottom() - top - 8.0;
            assert!(room + 0.5 >= layout.height, "{case}: the banner has {room} px for {} px", layout.height);
            if layout.stacked {
                stacked += 1;
                // Move above it, in the accent, on the banner's last line, in view: the band is
                // inside the banner, so no other text can lend it the accent's colour (a band
                // above the body once passed on the ClearType fringes of the page's black title).
                // The spaces come in whole rows, so the banner can end well above its last space:
                // the line itself is scrolled into view.
                let body = page.form.body_rect();
                let line_at = |top: f32| Rect::new(col.x + 20.0, top + layout.height - 22.0, 120.0_f32.min(col.w - 40.0), 18.0);
                let line = line_at(top);
                if line.y < body.y || line.bottom() > body.bottom() {
                    let dy = if line.y < body.y { line.y - body.y - 8.0 } else { line.bottom() - body.bottom() + 8.0 };
                    page.form.wheel(body.cx(), body.cy(), dy);
                    paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
                }
                let top = banner_top(&page);
                let note = Rect::new(col.x + 10.0, top, col.w - 20.0, layout.height);
                let line = line_at(top);
                let body = page.form.body_rect();
                assert!(line.y >= body.y && line.bottom() <= body.bottom(), "{case}: Move above it's line {line:?} is in view in {body:?}");
                let fix = page.filter_fix_rect(i).expect("Move above it is drawn");
                assert!((fix.bottom() - (note.bottom() - 5.0)).abs() < 0.5 && fix.x >= note.x && fix.right() <= note.right(),
                    "{case}: Move above it ({fix:?}) is pressed on the banner's last line ({note:?})");
                assert!(super::tests::rect_has_rgb(&bmp, w, h, scale_rect(line, page.zoom), pal.accent, 40), "{case}: Move above it under the warning");
            }
        }
    }
    assert!(stacked > 0, "the warning wraps in the smallest window");
}

/// Round 2, item 4 (look M01): an Advanced row keeps its tag at every size. At 150% Contacts and
/// Composing stacked the label above the control and the tag, measured against the control's
/// row, no longer fitted and was dropped. A stacked label's tag has its own line under it.
#[test]
fn every_advanced_row_keeps_its_tag_in_the_real_window() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let mut failures = Vec::new();
    let mut stacked = 0;
    for tab in all_pages() {
        for (w, h) in WINDOWS {
            for font in TEXT_SIZES {
                let m = window_metrics(font);
                let pal = crate::ui::metrics::Colours::new(false).pal;
                let mut page = white_boxes_fixture_page(tab);
                let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, false, &m);
                let tagged: Vec<String> = page.rows.iter().filter(|r| page.shows_advanced_tag(r)).map(|r| r.key.clone()).collect();
                for key in tagged {
                    let i = page.rows.iter().position(|r| r.key == key).unwrap();
                    let above = page.wrapped_for_row(&page.rows[i]).map_or(0, |l| l.label_rows);
                    stacked += usize::from(above > 0);
                    scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, i);
                    scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, i - above);
                    let (Some(top), Some(row)) = (page.row_rect_of(i - above), page.row_rect_of(i)) else { continue };
                    // a stacked label's rows, or the row left of its control
                    let area = if above > 0 { Rect::new(top.x, top.y, top.w, row.y - top.y) } else {
                        let right = page.control_rect_of(i, None).map_or(row.right(), |c| c.x - 2.0);
                        Rect::new(row.x, row.y, right - row.x, row.h)
                    };
                    let area = scale_rect(area, page.zoom);
                    if !super::tests::rect_has_rgb(&bmp, w, h, area, super::registry::tag_fill(&pal, card_fill(&pal)), 6) {
                        failures.push(format!("{tab} {w}x{h} {font}: {key} (label {}) has no Advanced tag", if above > 0 { "stacked" } else { "beside" }));
                    }
                }
            }
        }
    }
    assert!(stacked > 0, "some tagged labels stack");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Round 2, item 5 (look M02, code M4): a single word too long for the title's line breaks
/// inside it ("Troubleshooting" at 200%), and the account chooser beside the title scrolls and
/// clips with the header: it is drawn and pressed where it shows, never under the rows.
#[test]
fn a_long_title_word_wraps_and_the_account_chooser_scrolls_with_the_header() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let pal = crate::ui::metrics::Colours::new(false).pal;
    let m = window_metrics("huge");
    let mut page = white_boxes_fixture_page(settings::page::TROUBLESHOOTING);
    draw_in_window(&mut page, &mut gfx, 520, 480, false, &m);
    let mut scratch = mdshared_text::Bitmap::new(1, 1);
    let wide = Painter::new(&mut scratch, &mut gfx, 1.0).measure(Face::Semibold, Metrics::DEFAULT.text_display, &page.title)
        > page.form.column_rect().w;
    assert!(!wide || page.title_lines >= 2, "the long title wraps inside its word ({} line)", page.title_lines);
    let mut checked = 0;
    for (w, h, font) in [(1280u32, 480u32, "huge"), (1000, 480, "xx-large")] {
        let m = window_metrics(font);
        // a page of the selected account (the chooser names it beside the title) whose header
        // leaves too little room for two rows: a storage line long enough for that in any face
        let mut page = white_boxes_fixture_page(settings::page::CALENDAR);
        page.storage_statement = Some(catalog::StorageStatement { icon: crate::ui::icons::MONITOR,
            text: "Kept on this computer for this account, and saved with the account's other settings when Sync between devices is on, so every installation shows the same calendars, \
                the same colours, the same reminders and the same working hours, whichever of your computers you open them on.".into() });
        let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, false, &m);
        let chooser = page.account_heading.chooser;
        if chooser.w == 0.0 || page.form_heading.together.is_none() { continue; }
        checked += 1;
        let body = page.form.body_rect();
        assert!(page.wheel(body.cx(), body.cy(), 30.0));
        paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
        let now = page.account_heading.chooser;
        let rows = page.form.body_rect();
        // (no value of the chooser in the messages: it is an account's control)
        assert!(now == Rect::default() || (now.y == chooser.y - 30.0 && now.bottom() <= rows.y),
            "{w}x{h}: the chooser moved with the header, clear of the rows");
        // scrolled further, it is gone and takes no press under the rows
        page.wheel(body.cx(), body.cy(), 400.0);
        paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
        let now = page.account_heading.chooser;
        assert!(now == Rect::default() || now.bottom() <= page.form.body_rect().y, "{w}x{h}: the chooser stays out of the rows");
    }
    assert!(checked > 0, "a window with the chooser beside a header that scrolls away");
}

/// Round 2, item 6 (look R03, R04): Filters' toolbar measures its own title and buttons, so the
/// shared label measure leaves it alone (at 200% "Your filters" was drawn twice); and a stacked
/// label keeps its help in the control's row while it fits there (Recover's long file name kept
/// its details 19 px further down, under Restore).
#[test]
fn new_filter_is_a_form_row_and_a_stacked_name_keeps_its_details() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    for font in ["medium", "xx-large", "huge"] {
        let m = window_metrics(font);
        let mut page = white_boxes_fixture_page(settings::page::FILTERS);
        draw_in_window(&mut page, &mut gfx, 520, 480, false, &m);
        // "Your filters" is the section's heading, painted once by the pages' heading painter
        let heading = page.rows.iter().position(|r| r.kind == "section" && r.key == "server.rule.toolbar").expect("the list's heading");
        assert!(page.rows[heading].label.starts_with("Your filters  \u{b7}  "), "{font}: {:?}", page.rows[heading].label);
        assert!(!page.rows.iter().any(|r| r.kind.starts_with("wrapped-") && r.label.starts_with("Your filters")), "{font}: no second title");
        // New filter is the form's own button row ("Create a filter"), measured as every row:
        // its label beside the button, or above it in the rows right after the heading
        let new = page.rows.iter().position(|r| r.key == super::filters::NEW).expect("New filter");
        let stacked = page.wrapped_for(super::filters::NEW).map_or(0, |l| l.label_rows);
        assert_eq!(new, heading + 1 + stacked, "{font}: New filter is the box's first row");
        if font == "huge" { assert!(stacked > 0, "huge: \"Create a filter\" stands above New filter in the smallest window"); }
        let problems: Vec<_> = label_problems(&page, &mut gfx, (520, 480)).into_iter().filter(|p| p.contains(super::filters::NEW)).collect();
        assert!(problems.is_empty(), "{font}: {problems:?}");
    }
    let m = window_metrics("medium");
    let mut page = super::small_pages::tests::recover_page("items");
    draw_in_window(&mut page, &mut gfx, 520, 480, false, &m);
    let i = page.rows.iter().position(|r| r.key == "server.restore:4").unwrap();
    let layout = page.wrapped_for_row(&page.rows[i]).expect("the long name stands above Restore");
    assert!(layout.label_rows > 0);
    let fi = page.form_index(i).unwrap();
    let (rect, control) = (page.form.rect_of_row(fi), page.form.control_rect(fi));
    let mut scratch = mdshared_text::Bitmap::new(1, 1);
    let fits = Painter::new(&mut scratch, &mut gfx, 1.0).measure(Face::Ui, FORM_HELP_SIZE, &page.wrapped_help(&page.rows[i])).ceil()
        <= control.x - rect.x - mdshared_ui::settings::INLINE_ROW_PAD_X - 12.0;
    assert_eq!(layout.help_rows == 0, fits, "the details stay beside Restore while they fit there");
}

/// Round 2, item 8 (code M7): Password & sign-in paints some rows itself (the mail app
/// settings, a credential's fields, a revoke question, a shown secret). When the shared measure
/// stacks such a row's label above its control, the page no longer paints the label again in
/// the control's row.
#[test]
fn security_rows_painted_by_the_page_do_not_repeat_a_stacked_label() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let mut checked = 0;
    let mut wide = 0;
    for (w, h) in WINDOWS {
        for font in ["medium", "xx-large", "huge"] {
            let m = window_metrics(font);
            let pal = crate::ui::metrics::Colours::new(false).pal;
            let mut page = white_boxes_fixture_page(settings::page::SECURITY);
            {
                let mut k = page.srv.as_ref().unwrap().lock().unwrap();
                k.sec.account = k.account.clone();
                k.sec.mail_apps_read = true;
                // a user name long enough to stand above its Copy button in a wide window
                k.sec.mail_apps = Some(crate::mail_apps::MailApps {
                    username: "robin.ashgrove.for.the.long-running.renovation.project.of.the.old.house.on.the.hill.above.the.harbour.and.the.station@mail.kweb.ovh".into(), ..Default::default() });
            }
            page.load();
            let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, false, &m);
            let own = |key: &str| key.starts_with("server.sec.mailapp.copy:") || key.starts_with("server.sec.revoke.")
                || key == "server.sec.permission-warning" || key == "server.sec.shown"
                || key.strip_prefix("server.sec.app.").or_else(|| key.strip_prefix("server.sec.key.")).is_some();
            let keys: Vec<String> = page.rows.iter().filter(|r| own(&r.key) && page.wrapped_for_row(r).is_some_and(|l| l.label_rows > 0))
                .map(|r| r.key.clone()).collect();
            for key in keys {
                let i = page.rows.iter().position(|r| r.key == key).unwrap();
                scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, i);
                let (Some(row), Some(control)) = (page.row_rect_of(i), page.control_rect_of(i, None)) else { continue };
                // the label's line of the control's row, left of the control
                let band = scale_rect(Rect::new(row.x + 14.0, row.cy() - 13.0, (control.x - row.x - 22.0).max(1.0), 8.0), page.zoom);
                assert!(!super::tests::rect_has_rgb(&bmp, w, h, band, pal.text, 4), "{w}x{h} {font}: {key}'s label is painted again in its row");
                wide += usize::from(key.starts_with("server.sec.mailapp.copy:") && row.w >= 480.0);
                checked += 1;
            }
        }
    }
    assert!(checked > 0 && wide > 0, "some of these rows stack their label, a mail app row in a wide window too ({checked}, {wide})");
}

/// Round 2, item 9 (code M3): the memory-sync link focuses its switch after the page is drawn,
/// by the id the form drew it with (a dependent switch carries a child mark the raw control id
/// lacks: the focus used to be asked for an id the form had not got, and nothing was focused).
#[test]
fn the_memory_sync_link_really_focuses_its_switch_after_drawing() {
    let _scope = settings::CacheScope::new();
    Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(true)));
    Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
    let mut gfx = test_gfx();
    for (w, h) in WINDOWS {
        let mut p = Page::new(true, settings::Account { email: "memory-sync@example.test".into(), ..Default::default() });
        p.login = Some(crate::login_store::new_id());
        assert!(p.open_id(settings::page::AI));
        assert_eq!(p.open_memory_sync(), None);
        let m = window_metrics("medium");
        draw_in_window(&mut p, &mut gfx, w, h, false, &m);
        let i = p.row_by_key(settings::page::BACKUP, "deviceSync.only.history").expect("the switch");
        assert!(catalog::dependency("deviceSync.only.history").is_some(), "a dependent switch (its form id has the child mark)");
        assert_eq!(p.form.focus_id(), p.form_id(i), "{w}x{h}: the switch has the focus");
        let r = p.form.control_rect(p.form_index(i).unwrap());
        let body = p.form.body_rect();
        assert!(r.y >= body.y && r.bottom() <= body.bottom(), "{w}x{h}: the switch is in view ({r:?} in {body:?})");
    }
}

/// Round 2, item 10 (code L1): a calendar found by search shows its heading and its Edit button
/// together; the button has a key of its own (it had the heading's `calset:<id>`, so a lookup by
/// key found the heading, which takes no focus). Pressing it opens that calendar's editor.
#[test]
fn a_calendar_search_result_has_its_own_key() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let mut page = white_boxes_fixture_page(settings::page::CALENDAR);
    page.find.field_mut().set_text("Work");
    page.search("Work");
    assert!(page.open_id(settings::page::CALENDAR));
    let m = window_metrics("medium");
    draw_in_window(&mut page, &mut gfx, 1280, 800, false, &m);
    let mut keys: Vec<&str> = page.rows.iter().filter(|r| !r.key.is_empty()).map(|r| r.key.as_str()).collect();
    let all = keys.len();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), all, "one row per key");
    let edit = format!("{}b", super::calendar::SEARCH_EDIT);
    let i = page.row_by_key(settings::page::CALENDAR, &edit).expect("Work's Edit button");
    assert!(page.rows.iter().any(|r| r.key == "calset:b" && r.kind == "section"), "its heading");
    assert!(page.form.focus_row(page.form_id(i).unwrap()), "the button takes focus by its key");
    let button = page.control_rect_of(i, None).unwrap();
    page.press(button.cx(), button.cy(), Mods::default(), 1);
    page.release(button.cx(), button.cy());
    assert_eq!(page.calendar.panel_id(), Some("b"), "Work's editor opens");
}


/// The AI page with a connection that has an API key (OpenAI) and one with a long address, its
/// details shown: the page as `ai_split`'s sample (docs/mockups/rd-settings-ai-assistant.html).
fn ai_connections_page() -> Page {
    use crate::assistant::config::{Kind, Settings as AiSettings};
    let mut page = white_boxes_fixture_page(settings::page::AI);
    let mut config = AiSettings::default();
    config.add_named("openai", Kind::OpenAi, "openai");
    config.conn_mut("openai").unwrap().name = "OpenAI".into();
    config.add_named("anthropic", Kind::Anthropic, "");
    config.conn_mut("anthropic").unwrap().name = "Anthropic".into();
    page.ai_saved = Some(config.clone());
    page.ai_form = Some(config);
    page.load();
    page
}

/// Round 2, item 11: an AI connection's key field with its Show word and Test connection button
/// stays inside its card in the smallest window (it was 11 px past the card's padding at 520×480
/// and 7 px at 150%, and the real-window label test skipped it).
#[test]
fn an_api_key_field_and_its_test_button_stay_in_their_card() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let mut failures = Vec::new();
    let mut keys = 0;
    for (w, h) in WINDOWS {
        for font in TEXT_SIZES {
            let m = window_metrics(font);
            let mut page = ai_connections_page();
            draw_in_window(&mut page, &mut gfx, w, h, false, &m);
            keys += page.rows.iter().filter(|r| ai::key_test(&r.key).is_some()).count();
            for problem in label_problems(&page, &mut gfx, (w, h)) {
                failures.push(format!("{w}x{h} {font}: {problem}"));
            }
            // where the button cannot follow the field, it stands under it and still tests
            let pal = crate::ui::metrics::Colours::new(false).pal;
            let mut bmp = mdshared_text::Bitmap::new(w, h);
            if page.form_heading.together.is_some() {
                // a header that scrolls with the rows makes way first, as the pointer's wheel does
                let body = page.form.body_rect();
                page.wheel(body.cx(), body.cy(), 1000.0);
                paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
            }
            for key in page.tests_below.clone() {
                let test = ai::key_test(&key).unwrap();
                let i = page.rows.iter().position(|r| r.key == test).expect("Test connection under the field");
                let field = page.rows.iter().position(|r| r.key == key).unwrap();
                // right under its field, or under the field's Show word when that went under it too
                let show = page.key_show_below.then_some(field + 1);
                assert_eq!(field + 1 + usize::from(show.is_some()), i, "right under its field");
                if let Some(s) = show {
                    // the key keeps room for its text: the Show word is a button of its own under it
                    assert_eq!(page.rows[s].kind, "wrapped-ai-show", "{w}x{h} {font}: Show under the field");
                    scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, s);
                    let id = page.control_id(field);
                    let shown = page.form.is_secret_shown(id);
                    let b = page.control_rect_of(s, None).expect("the Show button");
                    page.press(b.cx(), b.cy(), Mods::default(), 1);
                    page.release(b.cx(), b.cy());
                    assert_eq!(page.form.is_secret_shown(id), !shown, "{w}x{h} {font}: Show shows the key");
                    let s = page.rows.iter().position(|r| r.kind == "wrapped-ai-show" && r.key == format!("{key}#show")).unwrap();
                    assert_eq!(page.rows[s].text, if shown { "Show" } else { "Hide" }, "{w}x{h} {font}: the word follows");
                    // and follows Ctrl+Shift+U in the field, both ways
                    for _ in 0..2 {
                        let id = page.control_id(field);
                        assert!(page.form.focus_row(id));
                        let before = page.form.is_secret_shown(id);
                        page.key(&KeyName::Char('U'), Mods { ctrl: true, shift: true, ..Mods::default() }, None);
                        assert_eq!(page.form.is_secret_shown(id), !before, "{w}x{h} {font}: Ctrl+Shift+U");
                        let s = page.rows.iter().position(|r| r.kind == "wrapped-ai-show" && r.key == format!("{key}#show")).unwrap();
                        assert_eq!(page.rows[s].text, if before { "Show" } else { "Hide" }, "{w}x{h} {font}: the word follows Ctrl+Shift+U");
                    }
                }
                let i = page.rows.iter().position(|r| r.key == test).unwrap();
                scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, i);
                let b = page.control_rect_of(i, None).expect("its button");
                page.press(b.cx(), b.cy(), Mods::default(), 1);
                assert_eq!(page.release(b.cx(), b.cy()), Act::Button(test), "{w}x{h} {font}: it tests the connection");
            }
            assert!(font != "huge" || w != 520 || page.key_show_below, "{w}x{h} {font}: at 200% in this window the key's Show word goes under it");
        }
    }
    assert!(keys > 0, "a key field is shown");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// `MDMAIL_SETTINGS_RENDER_OUT=<dir>` writes round 2's cases in the real window
/// (docs/reviews/c17-render/round2): each scrolled to its row.
#[test]
fn render_round2_cases() {
    let _scope = settings::CacheScope::new();
    let Some(out) = std::env::var_os("MDMAIL_SETTINGS_RENDER_OUT").map(std::path::PathBuf::from) else { return };
    let mut gfx = test_gfx();
    let pal = crate::ui::metrics::Colours::new(false).pal;
    let cases: [(&str, &str, &str, &str, u32, u32); 10] = [
        ("account-cards", settings::page::ACCOUNT, "accounts.remove.0", "medium", 520, 480),
        ("account-cards-xl", settings::page::ACCOUNT, "accounts.remove.0", "xx-large", 520, 480),
        ("composing-disabled-label", settings::page::COMPOSING, "replyIdentityMatch", "medium", 520, 480),
        ("composing-tag-xl", settings::page::COMPOSING, "replyIdentityMatch", "xx-large", 520, 480),
        ("contacts-tag-xl", settings::page::CONTACTS, "contacts.carddav", "xx-large", 520, 480),
        ("filters-warning", settings::page::FILTERS, "disk", "medium", 520, 480),
        ("filters-toolbar-huge", settings::page::FILTERS, "", "huge", 520, 480),
        ("recovery-header-xl", settings::page::RECOVERY, "", "xx-large", 520, 480),
        ("troubleshooting-huge", settings::page::TROUBLESHOOTING, "", "huge", 520, 480),
        ("ai-header-xl", settings::page::AI, "", "xx-large", 520, 480),
    ];
    for (name, tab, key, font, w, h) in cases {
        let m = window_metrics(font);
        let mut page = if tab == settings::page::RECOVERY { super::small_pages::tests::recover_page("items") } else { white_boxes_fixture_page(tab) };
        if tab == settings::page::COMPOSING { Settings::put("autoSelectReplyIdentity", Some(json!(false))); page.load(); }
        let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, false, &m);
        if let Some(i) = page.rows.iter().position(|r| !key.is_empty() && r.key == key) {
            let first = (0..i).rev().take_while(|&j| page.rows[j].kind.starts_with("wrapped-")).last().unwrap_or(i);
            // a filter's card with its warning spaces, else the row and what stands above it
            let last = if page.rows[i].kind == "rule" { i + page.rows[i + 1..].iter().take_while(|r| r.kind.ends_with("filter-space")).count() } else { i + 1 };
            scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, last);
            scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, first);
        }
        crate::ui::shot::write_png(&out.join(format!("{name}.png")), w, h, &bmp.pixels).unwrap();
    }
    // Recover's long file name with its details (the 520 px page the look review measured)
    let mut page = super::small_pages::tests::recover_page("items");
    let m = window_metrics("medium");
    let mut bmp = draw_in_window(&mut page, &mut gfx, 520, 480, false, &m);
    if let Some(i) = page.rows.iter().position(|r| r.key == "server.restore:4") {
        scroll_into_view(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m, i);
    }
    crate::ui::shot::write_png(&out.join("recovery-long-name.png"), 520, 480, &bmp.pixels).unwrap();
}

/// `MDMAIL_SETTINGS_RENDER_OUT=<dir>` writes round 3's cases in the real 520×480 window
/// (docs/reviews/c17-render/round3), light and dark, at 100%, 150% and 200% text: Account at
/// rest, with its first wrapped card's first row just scrolled away (look N01), with the demo's
/// saved sign-in in view (N03), and at 200% scrolled back up with a field focused (code 4); and
/// Move folder after the first real destination was picked (code 1).
#[test]
fn render_round3_cases() {
    let _scope = settings::CacheScope::new();
    let Some(out) = std::env::var_os("MDMAIL_SETTINGS_RENDER_OUT").map(std::path::PathBuf::from) else { return };
    let mut gfx = test_gfx();
    let (w, h) = (520, 480);
    for font in ["medium", "xx-large", "huge"] {
        for dark in [false, true] {
            let m = window_metrics(font);
            let pal = crate::ui::metrics::Colours::new(dark).pal;
            let name = |what: &str| out.join(format!("{what}-{font}-{}.png", if dark { "dark" } else { "light" }));
            let mut page = account_page_with_long_cards();
            let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, dark, &m);
            crate::ui::shot::write_png(&name("account-top"), w, h, &bmp.pixels).unwrap();
            // the first card whose caption wraps: its first row one pixel above the body
            if let Some(i) = page.rows.iter().position(|r| r.kind == "account-card" && page.wrapped_for_row(r).is_some_and(|l| l.help_rows > 0)) {
                for _ in 0..80 {
                    let (Some(r), body) = (page.row_rect_of(i), page.form.body_rect()) else { break };
                    let dy = r.bottom() - body.y + 1.0;
                    if dy.abs() < 0.5 || !page.form.wheel(body.cx(), body.cy(), dy) { break; }
                    paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
                }
                crate::ui::shot::write_png(&name("account-threshold"), w, h, &bmp.pixels).unwrap();
            }
            if let Some(i) = page.rows.iter().position(|r| r.key == "accounts.remove.2") {
                // wheeled as a pointer does (the header goes first) until the card tops the body
                for _ in 0..200 {
                    let (Some(r), body) = (page.row_rect_of(i), page.form.body_rect()) else { break };
                    if r.y <= body.y + 4.0 || !page.wheel(body.cx(), body.cy(), 8.0) { break; }
                    paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
                }
                crate::ui::shot::write_png(&name("account-support"), w, h, &bmp.pixels).unwrap();
            }
            if font == "huge" {
                let mut page = white_boxes_fixture_page(settings::page::ACCOUNT);
                let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, dark, &m);
                let ids: Vec<u32> = page.rows.iter().enumerate().filter(|(i, r)| r.kind == "text" && page.form_index(*i).is_some()).map(|(i, _)| page.control_id(i)).collect();
                if ids.into_iter().any(|id| page.form.focus_row(id) && page.form.focused_text_id() == Some(id)) {
                    paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
                    crate::ui::shot::write_png(&name("account-field-focused"), w, h, &bmp.pixels).unwrap();
                    let body = page.form.body_rect();
                    for _ in 0..20 { page.wheel(body.cx(), body.cy(), -400.0); paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m); }
                    crate::ui::shot::write_png(&name("account-field-scrolled-up"), w, h, &bmp.pixels).unwrap();
                }
            }
            // Move folder: the first real destination picked, the placeholder gone
            let mut page = white_boxes_fixture_page(settings::page::FOLDERS);
            let first = "Projects / Clients / A rather long client name that needs its own lines / Archive 2025";
            let second = "Projects / Suppliers / Another long supplier name that needs its own lines / Receipts";
            let choices = vec![("a".to_string(), first.to_string()), ("c".to_string(), second.to_string())];
            if page.folders_editor(super::folders::Editor::Move { id: "in".into(), choices, parent: None }, super::folders::PARENT) {
                let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, dark, &m);
                if let Some(i) = page.row_by_key(settings::page::FOLDERS, super::folders::PARENT) {
                    page.apply(page.control_id(i), FormValue::Choice(1));
                    paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
                    let i = page.row_by_key(settings::page::FOLDERS, super::folders::PARENT).unwrap();
                    let first_row = page.wrapped_for(super::folders::PARENT).map_or(i, |l| i - l.label_rows);
                    scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, i + 1);
                    scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, first_row);
                    crate::ui::shot::write_png(&name("move-folder-picked"), w, h, &bmp.pixels).unwrap();
                }
            }
        }
    }
}

/// Phase 2: every page in the one column (AI Assistant in its wide one), left-aligned at the
/// same edge, in the real 1280×800 window and the smallest, at normal and large text.
#[test]
fn every_page_takes_the_one_column_in_the_real_window() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let mut failures = Vec::new();
    for (w, h) in WINDOWS {
        for font in TEXT_SIZES {
            let m = window_metrics(font);
            let mut edge = None;
            for tab in all_pages() {
                let mut page = white_boxes_fixture_page(tab);
                draw_in_window(&mut page, &mut gfx, w, h, false, &m);
                let col = page.form.column_rect();
                let limit = super::registry::spec(tab).column;
                let body = page.form.body_rect();
                // as wide as the page allows, up to the one column, clear of the scrollbar's lane
                let room = body.w - super::rd::SCROLLBAR_LANE;
                if (col.w - limit.min(room)).abs() > 1.0 && !page.ai_split.wide {
                    failures.push(format!("{tab} {w}x{h} {font}: column {} wide, not {}", col.w, limit.min(room)));
                }
                if col.right() > body.right() - super::rd::SCROLLBAR_LANE + 0.5 {
                    failures.push(format!("{tab} {w}x{h} {font}: column {col:?} in the scrollbar's lane of {body:?}"));
                }
                // one left edge for every page's column
                let x = page.window_rect(col).x;
                match edge {
                    None => edge = Some(x),
                    Some(e) if (x - e).abs() > 1.0 && !page.ai_split.wide => failures.push(format!("{tab} {w}x{h} {font}: column at x={x}, the others at {e}")),
                    _ => {}
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Phase 2: one row rule on every page: every row with a control has the round 3 padding
/// above and below it (11 px), every row with a control at least `rd::ROW_MIN` high.
#[test]
fn every_row_follows_the_one_row_rule_on_every_page() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let mut failures = Vec::new();
    for (w, h) in WINDOWS {
        for font in TEXT_SIZES {
            let m = window_metrics(font);
            for tab in all_pages() {
                let mut page = white_boxes_fixture_page(tab);
                draw_in_window(&mut page, &mut gfx, w, h, false, &m);
                for (fi, row) in page.form.rows().iter().enumerate() {
                    let id = match row {
                        Row::Toggle { id, .. } | Row::Choice { id, .. } | Row::Text { id, .. } | Row::Action { id, .. } => *id,
                        _ => continue,
                    };
                    if id & (NOTE_ID | VALUE_ID) != 0 { continue; }
                    let (rect, ctrl) = (page.form.rect_of_row(fi), page.form.control_rect(fi));
                    if ctrl.h <= 0.0 || rect.h <= 0.0 { continue; }
                    // the toolkit's theme pictures are a row of their own measure
                    if ctrl.h > 40.0 { continue; }
                    let what = format!("{tab} {w}x{h} {font}: row {fi} ({:?})", page.form_row_index(id).map(|i| page.rows[i].key.as_str()));
                    if rect.h + 0.5 < ctrl.h + 2.0 * super::rd::ROW_PAD_Y {
                        failures.push(format!("{what} is {} high for a {} px control", rect.h, ctrl.h));
                    }
                    // every row with a control, a switch row too, at least 48 high
                    if rect.h + 0.5 < super::rd::ROW_MIN {
                        failures.push(format!("{what} is {} high, under {}", rect.h, super::rd::ROW_MIN));
                    }
                    // the controls as round 3 draws them: a 34×18 switch, 31 px drop-downs,
                    // segments, fields and buttons (a model's check box is its own)
                    let checkbox = page.form_row_index(id).is_some_and(|i| matches!(page.rows[i].kind.as_str(), "model" | "account-folder"));
                    match row {
                        Row::Toggle { .. } if !checkbox && ((ctrl.w - super::rd::SWITCH_W).abs() > 0.5 || (ctrl.h - super::rd::SWITCH_H).abs() > 0.5) =>
                            failures.push(format!("{what}: switch {ctrl:?}, not {}x{}", super::rd::SWITCH_W, super::rd::SWITCH_H)),
                        Row::Choice { .. } | Row::Text { .. } | Row::Action { .. } if (ctrl.h - super::rd::CONTROL_H).abs() > 0.5 =>
                            failures.push(format!("{what}: control {} high, not {}", ctrl.h, super::rd::CONTROL_H)),
                        _ => {}
                    }
                }
            }
        }
    }
    failures.dedup();
    assert!(failures.is_empty(), "{} problems:\n{}", failures.len(), failures.join("\n"));
}

/// Phase 2: one heading painter: every section heading on every page has its icon before its
/// title, in both windows, light and dark, normal and large text.
#[test]
fn every_section_heading_has_its_icon_on_every_page() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let mut failures = Vec::new();
    let mut seen = 0;
    for (w, h) in WINDOWS {
        for font in TEXT_SIZES {
            for dark in [false, true] {
                let m = window_metrics(font);
                let pal = crate::ui::metrics::Colours::new(dark).pal;
                for tab in all_pages() {
                    let mut page = white_boxes_fixture_page(tab);
                    let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, dark, &m);
                    let headings: Vec<usize> = page.rows.iter().enumerate().filter(|(_, r)| r.kind == "section").map(|(i, _)| i).collect();
                    for i in headings {
                        scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, i);
                        // every heading of every page is checked: none is skipped (AI's
                        // Connections heading is its list's own when the list stands beside the details)
                        let split = (page.ai_split.wide && page.rows[i].key == ai::LIST_HEADING).then_some(page.ai_split.heading);
                        let Some(rect) = split.or_else(|| page.row_rect_of(i)) else {
                            failures.push(format!("{tab} {w}x{h} {font} dark={dark}: {:?} is not laid out", page.rows[i].label));
                            continue;
                        };
                        let body = if split.is_some() { rect } else { page.form.body_rect() };
                        if rect.y < body.y - 0.5 || rect.y + 19.0 > body.bottom() + 0.5 {
                            failures.push(format!("{tab} {w}x{h} {font} dark={dark}: {:?} could not be brought into view ({rect:?} in {body:?})", page.rows[i].label));
                            continue;
                        }
                        // the 16 px icon in the muted ink at the column's edge; the title after it
                        let icon = scale_rect(Rect::new(rect.x, rect.y + 1.0, 17.0, 17.0), page.zoom);
                        let title = scale_rect(Rect::new(rect.x + super::registry::TITLE_INSET, rect.y + 2.0, 14.0, 15.0), page.zoom);
                        // (a thin stroke's pixels are lighter than the muted ink itself; the
                        // title's text colour never reaches into the icon's place)
                        if !off_page(&bmp, w, h, icon, pal.page, 40) || ink_in(&bmp, w, h, icon, pal.text, 20) {
                            failures.push(format!("{tab} {w}x{h} {font} dark={dark}: {:?} has no icon", page.rows[i].label));
                        }
                        if !letter_ink_in(&bmp, w, h, title, pal.text, pal.page, 40) {
                            failures.push(format!("{tab} {w}x{h} {font} dark={dark}: {:?}'s title is not after its icon", page.rows[i].label));
                        }
                        seen += 1;
                    }
                }
            }
        }
    }
    assert!(seen > 0);
    failures.dedup();
    assert!(failures.is_empty(), "{} problems:\n{}", failures.len(), failures.join("\n"));
}

/// Whether `bmp` (`w` wide) has a pixel in `r` at least `by` off the page colour `page` in a channel.
fn off_page(bmp: &mdshared_text::Bitmap, w: u32, h: u32, r: Rect, page: [u8; 3], by: u8) -> bool {
    let x0 = (r.x.floor().max(0.0) as u32).min(w);
    let x1 = (r.right().ceil().max(0.0) as u32).min(w);
    let y0 = (r.y.floor().max(0.0) as u32).min(h);
    let y1 = (r.bottom().ceil().max(0.0) as u32).min(h);
    (y0..y1).any(|y| (x0..x1).any(|x| {
        let i = ((y * w + x) * 4) as usize;
        let px = [bmp.pixels[i + 2], bmp.pixels[i + 1], bmp.pixels[i]];
        (0..3).any(|c| px[c].abs_diff(page[c]) > by)
    }))
}

/// Phase 2, with a menu open on every page: a drop-down opened before the page's first
/// section's rows leaves everything outside it (and its shadow) as it was, in both windows.
#[test]
fn every_page_keeps_its_look_around_an_open_menu() {
    let _scope = settings::CacheScope::new();
    crate::tags::save_for("mail@kweb.ovh", &crate::tags::defaults());
    let mut gfx = test_gfx();
    let mut failures = Vec::new();
    let mut checked = Vec::new();
    for (w, h) in WINDOWS {
        for (dark, font) in [(false, "medium"), (true, "medium"), (false, "huge"), (true, "huge")] {
            let m = window_metrics(font);
            let pal = crate::ui::metrics::Colours::new(dark).pal;
            for tab in all_pages() {
                // AI Assistant with connections: its details beside the list when wide
                let mut page = if tab == settings::page::AI { ai_connections_page() } else { white_boxes_fixture_page(tab) };
                let case = format!("{tab} {w}x{h} {font}");
                // before the first row of the page's form (AI Assistant's details beside its list)
                let at = page.rows.iter().position(|r| r.kind != "section" && !r.kind.starts_with("wrapped-") && Page::in_ai_details_form(r))
                    .unwrap_or_else(|| panic!("{case}: a row"));
                with_test_choice(&mut page, at);
                let mut closed = draw_in_window(&mut page, &mut gfx, w, h, dark, &m);
                let i = page.rows.iter().position(|r| r.key == "test.choice").unwrap_or_else(|| panic!("{case}: the drop-down"));
                scroll_into_view(&mut page, &mut closed, &mut gfx, w, h, &pal, &m, i);
                assert!(page.control_rect_of(i, None).is_some(), "{case}: the drop-down is in view");
                let target = open_popup(&mut page, "test.choice", None);
                let mut open = mdshared_text::Bitmap::new(w, h);
                paint_in_window(&mut page, &mut open, &mut gfx, w, h, &pal, &m);
                let body = page.form.body_rect();
                let Some(cover) = page.popup_cover(&mut Painter::new(&mut mdshared_text::Bitmap::new(1, 1), &mut gfx, 1.0), body) else {
                    failures.push(format!("{tab} {w}x{h} dark={dark}: the menu closed"));
                    continue;
                };
                let zoom = page.zoom;
                let skip = [scale_rect(cover.inset(-16.0), zoom), scale_rect(target.inset(-6.0), zoom)];
                let (n, first) = changed_outside(&closed, &open, w, h, &skip);
                if n > 0 { failures.push(format!("{tab} {w}x{h} dark={dark}: {n} pixels changed outside the menu {cover:?}, first at {first:?}")); }
                checked.push(case);
            }
        }
    }
    // every page, in both windows, both themes, at normal and 200% text
    assert_eq!(checked.len(), all_pages().len() * 8, "pages checked: {checked:?}");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Round 2 review: the filter editor's × is painted after its heading (it was under the
/// heading's fill: invisible and still pressed), the title keeps clear of it, and it closes the
/// editor, in both windows at normal and 200% text.
#[test]
fn the_filter_editor_close_button_shows_and_closes() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    for (w, h) in WINDOWS {
        for font in ["medium", "huge"] {
            for dark in [false, true] {
                let m = window_metrics(font);
                let pal = crate::ui::metrics::Colours::new(dark).pal;
                let mut page = white_boxes_fixture_page(settings::page::FILTERS);
                crate::server_settings::button("server.rule.edit:reviews", page.srv.as_ref().unwrap());
                page.load();
                let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, dark, &m);
                // the editor's top in view (it may have scrolled to its first field)
                let body = page.form.body_rect();
                page.form.wheel(body.cx(), body.cy(), -10_000.0);
                paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
                let case = format!("{w}x{h} {font} dark={dark}");
                let close = page.filter_close_rect().unwrap_or_else(|| panic!("{case}: the × is drawn"));
                let shown = scale_rect(close.inset(6.0), page.zoom);
                // the editor's own surface is the popup colour
                assert!(off_page(&bmp, w, h, shown, pal.popup, 40), "{case}: the × is painted");
                assert!(!ink_in(&bmp, w, h, shown, pal.text, 20), "{case}: the title keeps clear of the ×");
                page.press(close.cx(), close.cy(), Mods::default(), 1);
                assert_eq!(page.release(close.cx(), close.cy()), Act::Button("server.rule.close".into()), "{case}: the × closes");
            }
        }
    }
}

/// Round 2 review: AI Assistant's forms take the one column on every tab; only its tab strip
/// and its connection list beside their details are wider (the approved list and detail).
#[test]
fn ai_assistant_forms_take_the_one_column_on_every_tab() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let m = window_metrics("medium");
    for tab in [ai::Tab::Connections, ai::Tab::Assistant, ai::Tab::Memory] {
        let mut page = ai_connections_page();
        page.ai_view.tab = tab;
        page.load();
        draw_in_window(&mut page, &mut gfx, 1280, 800, false, &m);
        assert!(page.ai_split.wide, "{tab:?}: the wide layout at 1280x800");
        let col = page.form.column_rect();
        assert!(col.w <= super::rd::COLUMN + 1.0, "{tab:?}: form column {col:?} wider than {}", super::rd::COLUMN);
        if tab != ai::Tab::Connections {
            assert!((col.w - super::rd::COLUMN).abs() <= 1.0, "{tab:?}: form column {col:?} is the one column");
        }
    }
}

/// Round 2 review: Account's address-tag character sits in "My other addresses", an Advanced
/// section: the section's heading carries the tag (one tag for the section), in both windows.
#[test]
fn the_address_tag_characters_advanced_section_keeps_its_tag() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    for (w, h) in WINDOWS {
        for font in TEXT_SIZES {
            let m = window_metrics(font);
            let pal = crate::ui::metrics::Colours::new(false).pal;
            let mut page = white_boxes_fixture_page(settings::page::ACCOUNT);
            let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, false, &m);
            let spec = super::registry::spec(settings::page::ACCOUNT);
            let delimiter = page.rows.iter().position(|r| r.key == "subAddressDelimiter").expect("the delimiter");
            let section = page.rows[..delimiter].iter().rposition(|r| r.kind == "section").unwrap();
            assert_eq!(page.rows[section].key, super::OTHER_ADDRESSES_SECTION, "its section");
            assert!((spec.advanced)(&page.rows[section]) && !spec.tags_row(&page.rows, delimiter), "one tag, on the section");
            let wrapped = page.wrapped_for_row(&page.rows[section]).map_or(0, |l| l.help_rows);
            scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, section + wrapped);
            scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, section);
            let rect = page.row_rect_of(section).unwrap();
            // the tag after the title, or after its first line when the title wraps
            let line = Rect::new(rect.x, rect.y, rect.w, 19.0);
            assert!(super::tests::rect_has_rgb(&bmp, w, h, scale_rect(line, page.zoom), super::registry::tag_fill(&pal, pal.page), 6),
                "{w}x{h} {font}: My other addresses has its Advanced tag");
        }
    }
}

/// Round 2 review: a row's label is drawn in round 3's face, 13 px semibold: the ink of
/// General's "Date format" label ends where that face's measure ends it (not the form's former
/// 13.5 px regular), and a text field is 210 px wide.
#[test]
fn row_labels_take_the_round_three_face_and_fields_their_width() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let m = window_metrics("medium");
    let pal = crate::ui::metrics::Colours::new(false).pal;
    let mut page = white_boxes_fixture_page(settings::page::GENERAL);
    let bmp = draw_in_window(&mut page, &mut gfx, 1280, 800, false, &m);
    let mut scratch = mdshared_text::Bitmap::new(1, 1);
    let mut p = Painter::new(&mut scratch, &mut gfx, 1.0);
    // the label the two faces measure farthest apart
    let i = (0..page.rows.len()).filter(|&i| matches!(page.rows[i].kind.as_str(), "select" | "toggle") && page.row_rect_of(i).is_some())
        .max_by(|&a, &b| {
            let d = |i: usize, p: &mut Painter| (p.measure(super::rd::LABEL_FACE, super::rd::LABEL_SIZE, &page.rows[i].label) - p.measure(Face::Ui, 13.5, &page.rows[i].label)).abs();
            d(a, &mut p).total_cmp(&d(b, &mut p))
        }).unwrap();
    let rect = page.row_rect_of(i).unwrap();
    let label = &page.rows[i].label;
    let want = p.measure(super::rd::LABEL_FACE, super::rd::LABEL_SIZE, label);
    let old = p.measure(Face::Ui, 13.5, label);
    // the label's dark ink on its line (above the help line), against the same words painted
    // in each face: a semibold label has the weight of the first
    let dark = |bmp: &mdshared_text::Bitmap, w: u32, r: Rect| -> usize {
        (r.y as u32..r.bottom() as u32).flat_map(|y| (r.x as u32..r.right() as u32).map(move |x| (x, y))).filter(|&(x, y)| {
            let k = ((y * w + x) * 4) as usize;
            (0..3).all(|c| [bmp.pixels[k + 2], bmp.pixels[k + 1], bmp.pixels[k]][c].abs_diff(pal.text[c]) <= 40)
        }).count()
    };
    let x0 = rect.x + mdshared_ui::settings::INLINE_ROW_PAD_X;
    let drawn = dark(&bmp, 1280, Rect::new(x0, rect.y + 2.0, want.max(old) + 6.0, 27.0));
    let painted = |face: Face, size: f32, gfx: &mut mdshared_ui::gfx::Gfx| {
        let mut b = mdshared_text::Bitmap::new(400, 40);
        b.clear(card_fill(&pal));
        Painter::new(&mut b, gfx, 1.0).text(face, size, 10.0, 20.0, label, pal.text, 380.0);
        dark(&b, 400, Rect::new(0.0, 0.0, 400.0, 40.0))
    };
    let semibold = painted(super::rd::LABEL_FACE, super::rd::LABEL_SIZE, &mut gfx);
    let regular = painted(Face::Ui, 13.5, &mut gfx);
    assert!(semibold.abs_diff(regular) > 4, "the two faces' weights differ ({semibold} / {regular})");
    assert!(drawn.abs_diff(semibold) < drawn.abs_diff(regular), "{label:?}: {drawn} dark pixels, 13 px semibold {semibold}, 13.5 regular {regular}");
    let _ = want;
    // a field: round 3's 210 px
    let mut page = white_boxes_fixture_page(settings::page::ACCOUNT);
    draw_in_window(&mut page, &mut gfx, 1280, 800, false, &m);
    let f = page.rows.iter().position(|r| r.kind == "text").expect("a text field");
    let field = page.form.control_rect(page.form_index(f).unwrap());
    assert!((field.w - super::rd::FIELD_W).abs() <= 0.5, "field {field:?}, not {} wide", super::rd::FIELD_W);
}

/// Round 3 review: the open filter editor's labels and fields stay inside their cards in the
/// smallest window at every text size (its 210 px fields crossed the row's padding at 150%).
#[test]
fn the_filter_editors_fields_stay_in_their_cards() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let mut failures = Vec::new();
    for (w, h) in WINDOWS {
        for font in TEXT_SIZES {
            let m = window_metrics(font);
            let mut page = white_boxes_fixture_page(settings::page::FILTERS);
            crate::server_settings::button("server.rule.edit:reviews", page.srv.as_ref().unwrap());
            page.load();
            draw_in_window(&mut page, &mut gfx, w, h, false, &m);
            assert!(page.rows.iter().any(|r| r.key == "server.rule.heading"), "{w}x{h} {font}: the editor is open");
            for problem in label_problems(&page, &mut gfx, (w, h)) {
                failures.push(format!("{w}x{h} {font}: {problem}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Phase 3 (M02): the calendars' heading is the pages' one section heading ("Your calendars  ·
/// N", its icon and description painted as every section's), and New calendar the first row of
/// its box, a form row ("Create a calendar" / New calendar) measured as every row (it was a
/// button the page painted beside the heading's title), at every window and text size.
#[test]
fn the_calendar_heading_is_a_section_and_new_calendar_its_first_row() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let mut failures = Vec::new();
    for (w, h) in WINDOWS {
        for font in TEXT_SIZES {
            let m = window_metrics(font);
            let mut page = white_boxes_fixture_page(settings::page::CALENDAR);
            draw_in_window(&mut page, &mut gfx, w, h, false, &m);
            let case = format!("{w}x{h} {font}");
            let cards = page.rows.iter().filter(|r| r.kind == "calendar-card").count();
            let i = page.rows.iter().position(|r| r.kind == "section" && r.label.starts_with("Your calendars")).expect("the heading");
            assert_eq!(page.rows[i].label, format!("Your calendars  \u{b7}  {cards}"), "{case}");
            assert_eq!(super::registry::spec(settings::page::CALENDAR).section_icon(&page.rows[i]), crate::ui::icons::CALENDAR, "{case}: its icon");
            // its description's own rows (when it wraps), then New calendar and its label above it
            let desc_rows = page.wrapped_for_row(&page.rows[i]).map_or(0, |l| l.help_rows);
            let new = page.rows.iter().position(|r| r.key == super::calendar::NEW).expect("New calendar");
            assert_eq!((page.rows[new].kind.as_str(), page.rows[new].label.as_str(), page.rows[new].text.as_str()), ("button", "Create a calendar", "New calendar"), "{case}");
            let stacked = page.wrapped_for(super::calendar::NEW).map_or(0, |l| l.label_rows);
            if new != i + 1 + desc_rows + stacked { failures.push(format!("{case}: New calendar is row {new}, not the box's first after the heading {i}")); }
            // in its card's padding and under the heading's rows
            let fi = page.form_index(new).unwrap();
            let (rect, control) = (page.form.rect_of_row(fi), page.form.control_rect(fi));
            let pad = mdshared_ui::settings::INLINE_ROW_PAD_X;
            if control.x < rect.x + pad - 0.5 || control.right() > rect.right() - pad + 0.5 { failures.push(format!("{case}: New calendar {control:?} leaves its card {rect:?}")); }
            let heading_end = page.row_rect_of(i + desc_rows).unwrap().bottom();
            if control.y < heading_end - 0.5 { failures.push(format!("{case}: New calendar {control:?} under the heading's rows ending at {heading_end}")); }
            let problems: Vec<_> = label_problems(&page, &mut gfx, (w, h)).into_iter().filter(|p| p.contains(super::calendar::NEW)).collect();
            failures.extend(problems.into_iter().map(|p| format!("{case}: {p}")));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Phase 3 (M03): a calendar's Edit and ⋯ are drawn without a hover; in a narrow card (200%
/// text in the smallest window) they take a row of their own under its name, inside the card,
/// so the name keeps its line. A filter's take a line of their own at its foot; its Delete is
/// its ⋯ menu's red last item (or Alt+Delete), asked by the shared dialog, never on the card.
#[test]
fn narrow_cards_keep_their_name_beside_their_actions() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let m = window_metrics("huge");
    let pal = crate::ui::metrics::Colours::new(false).pal;
    // a calendar that is not the default
    let mut page = white_boxes_fixture_page(settings::page::CALENDAR);
    let mut bmp = draw_in_window(&mut page, &mut gfx, 520, 480, false, &m);
    let key = page.rows.iter().filter(|r| r.kind == "calendar-card").nth(1).expect("a second calendar").key.clone();
    let i = page.rows.iter().position(|r| r.key == key).unwrap();
    scroll_into_view(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m, i);
    let rect = page.row_rect_of(i).unwrap();
    let card = page.calendar_card_rect(i).expect("the card");
    let (edit, more, switch) = page.calendar_buttons(i).expect("Edit and ⋯ show without a hover");
    assert_eq!(page.rows[i + 1].kind, "wrapped-help", "the card's own row for its buttons");
    // on the card's own row under the name's: Edit, then ⋯, at the card's right, in the card
    for r in [edit, more] {
        assert!(r.y >= rect.bottom() - 1.0 && r.bottom() <= card.bottom() + 0.5 && r.x >= card.x && r.right() <= card.right(),
            "calendar button {r:?} on the name's line {rect:?} or outside the card {card:?}");
    }
    assert!(edit.right() < more.x && (more.right() - (card.right() - mdshared_ui::settings::INLINE_ROW_PAD_X)).abs() < 0.5, "Edit {edit:?}, then ⋯ {more:?} at the right");
    assert!(switch.cy() < rect.bottom() && switch.right() <= card.right(), "the switch {switch:?} stays on the name's line");
    // a filter
    let mut page = white_boxes_fixture_page(settings::page::FILTERS);
    let mut bmp = draw_in_window(&mut page, &mut gfx, 520, 480, false, &m);
    let i = page.rows.iter().position(|r| r.kind == "rule").expect("a filter");
    scroll_into_view(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m, i);
    let head = page.row_rect_of(i).unwrap();
    let (edit, more, _) = page.filter_buttons(i).expect("the filter's Edit and ⋯ show without a hover");
    for r in [edit, more] { assert!(r.y >= head.bottom() - 1.0, "filter button {r:?} on the name's line {head:?}"); }
    // its Delete is the ⋯ menu's red last item, asked by the shared dialog (the window's): the
    // card keeps its buttons and grows no question line
    let key = page.rows[i].key.clone();
    page.press(more.cx(), more.cy(), Mods::default(), 1);
    assert_eq!(page.release(more.cx(), more.cy()), Act::Button(format!("{}{key}", super::filters::MORE)));
    let menu = page.filter_menu(&key);
    assert_eq!(menu.last().map(|(k, label, _, enabled, danger)| (k.as_str(), *label, *enabled, *danger)),
        Some((format!("server.rule.delete:{key}").as_str(), "Delete filter\u{2026}", true, true)));
    assert_eq!(page.key(&KeyName::Delete, Mods { alt: true, ..Default::default() }, None), Act::Button(format!("server.rule.delete:{key}")));
    let rows = page.rows.len();
    paint_in_window(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m);
    assert_eq!(page.rows.len(), rows, "no question rows on the card");
}

/// Round 3 review: a section heading on more lines stays painted while its first line has
/// scrolled away (it was culled by its first line's height), on every page that has one.
#[test]
fn a_wrapped_heading_stays_while_its_first_line_scrolls_away() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let m = window_metrics("huge");
    let pal = crate::ui::metrics::Colours::new(false).pal;
    let mut checked = 0;
    for tab in all_pages() {
        let mut page = white_boxes_fixture_page(tab);
        let mut bmp = draw_in_window(&mut page, &mut gfx, 520, 480, false, &m);
        let spec = super::registry::spec(tab);
        let mut scratch = mdshared_text::Bitmap::new(1, 1);
        let wrapped = (0..page.rows.len()).filter(|&i| page.rows[i].kind == "section").find_map(|i| {
            let rect = page.row_rect_of(i)?;
            let row = &page.rows[i];
            let mut p = Painter::new(&mut scratch, &mut gfx, page.zoom);
            let (h, _) = super::registry::heading_layout(&mut p, &row.label, super::registry::heading_width(row, rect.w), (spec.advanced)(row));
            (h > super::rd::HEADING_LINE + 10.0).then_some((i, h))
        });
        let Some((i, h)) = wrapped else { continue };
        // the header scrolled away first (as the wheel does), then its first line just above
        // the rows' top, the rest under it
        if page.form_heading.together.is_some() {
            let body = page.form.body_rect();
            page.wheel(body.cx(), body.cy(), 10_000.0);
            paint_in_window(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m);
        }
        for _ in 0..8 {
            let (rect, body) = (page.row_rect_of(i).unwrap(), page.form.body_rect());
            let delta = rect.y - (body.y - super::rd::HEADING_LINE - 2.0);
            if delta.abs() < 1.0 { break; }
            page.form.wheel(body.cx(), body.cy(), delta);
            paint_in_window(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m);
        }
        let (rect, body) = (page.row_rect_of(i).unwrap(), page.form.body_rect());
        if body.h < 40.0 || rect.y + super::rd::HEADING_LINE > body.y || rect.y + h < body.y + 12.0 { continue; }
        let shown = Rect::new(rect.x, body.y, rect.w, (rect.y + h - body.y).min(body.h));
        assert!(ink_in(&bmp, 520, 480, scale_rect(shown, page.zoom), pal.text, 60),
            "{tab}: {:?}'s lines under the rows' top are painted ({shown:?})", page.rows[i].label);
        checked += 1;
    }
    assert!(checked > 0, "some page has a wrapped heading at 200% in the smallest window");
}

/// Round 3 review: the filter editor's × with its heading scrolled a few pixels up is pressed
/// where it still shows (it was drawn and not pressable).
#[test]
fn a_partly_scrolled_filter_editor_close_button_still_closes() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let m = window_metrics("medium");
    let pal = crate::ui::metrics::Colours::new(false).pal;
    let mut page = white_boxes_fixture_page(settings::page::FILTERS);
    crate::server_settings::button("server.rule.edit:reviews", page.srv.as_ref().unwrap());
    page.load();
    let mut bmp = draw_in_window(&mut page, &mut gfx, 520, 480, false, &m);
    let body = page.form.body_rect();
    page.form.wheel(body.cx(), body.cy(), -10_000.0);
    paint_in_window(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m);
    let whole = page.filter_close_rect().expect("the × at the top");
    // a few pixels up: its top under the rows' top edge
    let step = page.form.body_rect().y - whole.y + 8.0;
    page.form.wheel(body.cx(), body.cy(), step);
    paint_in_window(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m);
    let shown = page.filter_close_rect().expect("the × still pressable where it shows");
    assert!(shown.h < whole.h && shown.h > 0.0 && shown.y >= page.form.body_rect().y - 0.5, "{shown:?} of {whole:?}");
    page.press(shown.cx(), shown.cy(), Mods::default(), 1);
    assert_eq!(page.release(shown.cx(), shown.cy()), Act::Button("server.rule.close".into()));
}

/// Round 3 review: Out of office's labels are the pages' face; the help of Automatic reply and
/// Forward messages is never inline under their Active/Off badge; a forwarding address being
/// typed keeps its Unsaved badge in view when its label stands above the field.
#[test]
fn out_of_office_keeps_its_badges_clear_and_in_view() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let mut failures = Vec::new();
    for (w, h) in WINDOWS {
        for font in TEXT_SIZES {
            let m = window_metrics(font);
            let pal = crate::ui::metrics::Colours::new(false).pal;
            let mut page = white_boxes_fixture_page(settings::page::VACATION);
            let f = page.rows.iter().position(|r| r.key == super::vacation::FORWARD_TO).expect("Forward to");
            page.rows[f].on = true;
            let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, false, &m);
            let case = format!("{w}x{h} {font}");
            for key in ["server.vacation.isEnabled", "server.vacation.forwardEnabled"] {
                let Some(i) = page.rows.iter().position(|r| r.key == key) else { continue };
                let row = &page.rows[i];
                let help = page.wrapped_help(row);
                if help.is_empty() || page.wrapped_for_row(row).is_some_and(|l| l.help_rows > 0) { continue; }
                let fi = page.form_index(i).unwrap();
                let (rect, ctrl) = (page.form.rect_of_row(fi), page.form.control_rect(fi));
                let mut scratch = mdshared_text::Bitmap::new(1, 1);
                let mut p = Painter::new(&mut scratch, &mut gfx, page.zoom);
                let room = ctrl.x - rect.x - mdshared_ui::settings::INLINE_ROW_PAD_X - 12.0 - page.vacation_label_room(&mut p, row);
                let need = p.measure(Face::Ui, FORM_HELP_SIZE, &help);
                if need > room + 0.5 { failures.push(format!("{case}: {key}'s help ({need} px) runs under its badge ({room} px)")); }
            }
            // the Unsaved badge shows on Forward to's row, beside or under its label (found
            // again: drawing adds the wrapped rows)
            let f = page.rows.iter().position(|r| r.key == super::vacation::FORWARD_TO).unwrap();
            scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, f);
            let f = page.rows.iter().position(|r| r.key == super::vacation::FORWARD_TO).unwrap();
            assert!(page.control_rect_of(f, None).is_some(), "{case}: Forward to is in view");
            let rect = page.row_rect_of(f).unwrap();
            let above = page.wrapped_for_row(&page.rows[f]).map_or(0, |l| l.label_rows);
            let top = page.row_rect_of(f - above).unwrap_or(rect);
            let area = Rect::new(rect.x, top.y, rect.w, rect.bottom() - top.y);
            let fill = crate::ui::tokens::warn_fill(pal.dark);
            if !super::tests::rect_has_rgb(&bmp, w, h, scale_rect(area, page.zoom), fill, 8) { failures.push(format!("{case}: no Unsaved badge on Forward to (label above: {above})")); }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Round 3 review: the warning under a credential just created ("Copy this … now") is painted
/// once: by the rows under it when it wraps (it was also painted in its own row).
#[test]
fn a_new_credentials_warning_is_painted_once() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let mut wrapped = 0;
    for (w, h) in WINDOWS {
        for font in TEXT_SIZES {
            let m = window_metrics(font);
            let pal = crate::ui::metrics::Colours::new(false).pal;
            let mut page = white_boxes_fixture_page(settings::page::SECURITY);
            {
                let mut k = page.srv.as_ref().unwrap().lock().unwrap();
                k.sec.account = k.account.clone();
                k.sec.shown = Some(crate::security::Shown { label: "Phone".into(), secret: "s3cret".into(), kind: crate::security::Kind::AppPassword });
            }
            page.load();
            let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, false, &m);
            let Some(i) = page.rows.iter().position(|r| r.key == "server.sec.shown") else { panic!("{w}x{h} {font}: the new credential") };
            if !page.is_wrapped_help(&page.rows[i]) { continue; }
            wrapped += 1;
            scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, i);
            let row = page.row_rect_of(i).unwrap();
            let control = page.control_rect_of(i, None).unwrap();
            // under the secret, in its own row: no muted text (the warning is in the rows after)
            // (where the page painted it: 15 px under the middle, clear of the secret)
            let band = Rect::new(row.x + 35.0, row.cy() + 10.0, (control.x - row.x - 43.0).max(1.0), 10.0);
            assert!(!ink_in(&bmp, w, h, scale_rect(band, page.zoom), pal.muted, 24), "{w}x{h} {font}: the warning is painted in its row too ({band:?})");
        }
    }
    assert!(wrapped > 0, "the warning wraps in the smallest window");
}

/// Round 4 review: pressing a filter's Edit or ⋯ in a tall card whose heading has
/// scrolled above the view keeps the rows still until the release (the press used to scroll
/// the heading into view, and the release missed), at 200% text in the smallest window, with a
/// repaint between the press and the release as in the app.
#[test]
fn pressing_a_partly_scrolled_filters_edit_keeps_it_under_the_pointer() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let m = window_metrics("huge");
    let pal = crate::ui::metrics::Colours::new(false).pal;
    // the card's buttons on its foot line: Edit, then ⋯
    for (which, name) in [(0usize, "Edit"), (1, "⋯")] {
    let mut page = white_boxes_fixture_page(settings::page::FILTERS);
    let mut bmp = draw_in_window(&mut page, &mut gfx, 520, 480, false, &m);
    let i = page.rows.iter().position(|r| r.kind == "rule" && !r.text.is_empty()).expect("a filter with a warning");
    let key = page.rows[i].key.clone();
    // the header away, then the card's heading just above the rows' top
    let body = page.form.body_rect();
    page.wheel(body.cx(), body.cy(), 10_000.0);
    paint_in_window(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m);
    for _ in 0..6 {
        let (head, body) = (page.row_rect_of(i).unwrap(), page.form.body_rect());
        let delta = head.bottom() + 4.0 - body.y;
        if delta.abs() < 1.0 { break; }
        page.form.wheel(body.cx(), body.cy(), delta);
        paint_in_window(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m);
    }
    // the card's buttons on their own line at its foot (shown without a hover); the rows
    // scrolled until that line is at the bottom of the view
    let mut edit = Rect::default();
    for _ in 0..6 {
        let body = page.form.body_rect();
        let (e, more, _) = page.filter_buttons(i).expect("Edit and ⋯ are drawn");
        assert!(e.right() < more.x && (e.cy() - more.cy()).abs() < 0.5, "Edit {e:?}, then ⋯ {more:?} on one line");
        edit = [e, more][which];
        let delta = edit.bottom() + 4.0 - body.bottom();
        if delta <= 0.0 { break; }
        page.form.wheel(body.cx(), body.cy(), delta);
        paint_in_window(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m);
    }
    let (head, body) = (page.row_rect_of(i).unwrap(), page.form.body_rect());
    assert!(head.bottom() <= body.y + 0.5, "the heading {head:?} is above the rows {body:?}");
    assert!(edit.y >= body.y && edit.bottom() <= body.bottom(), "{name} {edit:?} is in view {body:?}");
    let scroll = page.form.scroll();
    page.press(edit.cx(), edit.cy(), Mods::default(), 1);
    paint_in_window(&mut page, &mut bmp, &mut gfx, 520, 480, &pal, &m);
    assert_eq!(page.form.scroll(), scroll, "{name}: the press does not scroll the rows");
    let act = page.release(edit.cx(), edit.cy());
    if which == 0 {
        assert_eq!(act, Act::Button(format!("server.rule.edit:{key}")), "the release opens the filter");
    } else {
        // the release asks the window for the row's menu (its last item the red Delete…)
        assert_eq!(act, Act::Button(format!("{}{key}", super::filters::MORE)), "the release opens the filter's menu");
    }
    }
}

/// Phase 3 (M02): New calendar is the form's own button row, pressed where the form draws it
/// (there is no painted button over an unseen one): it opens the New editor, whose rows come
/// right under it, at every window and text size.
#[test]
fn new_calendar_opens_its_editor_right_under_it() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    for (w, h) in WINDOWS {
        for font in TEXT_SIZES {
            let m = window_metrics(font);
            let pal = crate::ui::metrics::Colours::new(false).pal;
            let mut page = white_boxes_fixture_page(settings::page::CALENDAR);
            let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, false, &m);
            let case = format!("{w}x{h} {font}");
            let new = page.rows.iter().position(|r| r.key == super::calendar::NEW).expect("New calendar");
            scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, new);
            let new = page.rows.iter().position(|r| r.key == super::calendar::NEW).unwrap();
            let control = page.control_rect_of(new, None).unwrap_or_else(|| panic!("{case}: New calendar in view"));
            assert!(!page.calendar_new_editor_open(), "{case}: no editor before New calendar");
            page.press(control.cx(), control.cy(), Mods::default(), 1);
            paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
            page.release(control.cx(), control.cy());
            assert!(page.calendar_new_editor_open(), "{case}: New calendar opens its editor");
            paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
            // the editor's heading and its name field right under New calendar
            let new = page.rows.iter().position(|r| r.key == super::calendar::NEW).unwrap();
            let next: Vec<_> = page.rows[new + 1..].iter().filter(|r| !r.kind.starts_with("wrapped-")).take(2)
                .map(|r| (r.kind.as_str(), r.label.as_str())).collect();
            assert_eq!(next, [("section", "New calendar"), ("text", "Calendar name")], "{case}");
        }
    }
}

/// Phase 3 (M03): Left and Right move the keyboard's ring between a calendar card's Edit and
/// ⋯, both always drawn, and wrap; Enter presses the ringed one: Edit opens the card's editor,
/// ⋯ asks the window for its menu.
#[test]
fn a_calendar_cards_keyboard_actions_are_the_drawn_ones() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    let mut narrow = 0;
    for (w, h) in WINDOWS {
        for font in TEXT_SIZES {
            let m = window_metrics(font);
            let pal = crate::ui::metrics::Colours::new(false).pal;
            let mut page = white_boxes_fixture_page(settings::page::CALENDAR);
            let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, false, &m);
            let key = page.rows.iter().filter(|r| r.kind == "calendar-card").nth(1).expect("a second calendar").key.clone();
            let i = page.rows.iter().position(|r| r.key == key).unwrap();
            scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, i);
            let i = page.rows.iter().position(|r| r.key == key).unwrap();
            assert!(page.form.focus_row(page.control_id(i)));
            page.kb = true;
            paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
            let i = page.rows.iter().position(|r| r.key == key).unwrap();
            if page.rows.get(i + 1).is_some_and(|r| r.kind == "wrapped-help") { narrow += 1; }
            let case = format!("{w}x{h} {font}");
            let mut ringed = Vec::new();
            for (step, keyname) in [KeyName::Right, KeyName::Right, KeyName::Left].into_iter().enumerate() {
                let (button, drawn) = page.calendar_ringed_button(i);
                assert!(drawn.is_some(), "{case}: step {step}: the ring is on {button}, which is not drawn");
                ringed.push(button);
                assert_eq!(page.key(&keyname, Mods::default(), None), Act::Redraw);
                paint_in_window(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m);
            }
            ringed.push(page.calendar_ringed_button(i).0);
            assert_eq!(ringed, ["Edit", "More", "Edit", "More"], "{case}: Right, Right (wraps), Left");
            let id = key.strip_prefix("calset:").unwrap();
            assert_eq!(page.key(&KeyName::Enter, Mods::default(), None), Act::Button(format!("{}{id}", super::calendar::MORE)), "{case}: Enter on ⋯");
            page.key(&KeyName::Left, Mods::default(), None);
            assert_eq!(page.key(&KeyName::Enter, Mods::default(), None), Act::Redraw, "{case}: Enter on Edit");
            assert_eq!(page.calendar_editor(), Some((super::calendar::Editor::Edit, id)), "{case}: Edit opened the card's editor");
        }
    }
    assert!(narrow > 0, "some card has its buttons on a row of their own");
}

/// `MDMAIL_SETTINGS_RENDER_OUT=<dir>` writes every page whole (a tall 1280 window), light, and
/// the editors Phase 3 unified, for the review of one pattern per task.
#[test]
fn render_phase3_pages() {
    let _scope = settings::CacheScope::new();
    let Some(out) = std::env::var_os("MDMAIL_SETTINGS_RENDER_OUT").map(std::path::PathBuf::from) else { return };
    let mut gfx = crate::ui::settings_page::test_gfx();
    let m = window_metrics("medium");
    for def in settings::PAGES.iter() {
        let mut page = white_boxes_fixture_page(def.id);
        let bmp = draw_in_window(&mut page, &mut gfx, 1280, 2400, false, &m);
        crate::ui::shot::write_png(&out.join(format!("p3-{}.png", def.id)), 1280, 2400, &bmp.pixels).unwrap();
    }
    // the lists whose rows Phase 3 gave Edit and a ⋯ menu, in the smallest window at 200% text
    // and dark at 150%
    for (id, w, h, dark, font) in [(settings::page::CALENDAR, 520, 480, false, "huge"), (settings::page::FILTERS, 520, 480, false, "huge"),
        (settings::page::CALENDAR, 1280, 800, true, "xx-large"), (settings::page::FILTERS, 1280, 800, true, "xx-large")] {
        let mut page = white_boxes_fixture_page(id);
        let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, dark, &window_metrics(font));
        // the list's first rows in view (its heading at the top)
        if let Some(i) = page.rows.iter().position(|r| r.kind == "calendar-card" || r.kind == "rule") {
            let pal = crate::ui::metrics::Colours::new(dark).pal;
            scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &window_metrics(font), i);
        }
        crate::ui::shot::write_png(&out.join(format!("p3l-{id}-{w}-{font}{}.png", if dark { "-dark" } else { "" })), w, h, &bmp.pixels).unwrap();
    }
    // the editors, open
    let srv = |page: &Page, key: &str| { crate::server_settings::button(key, page.srv.as_ref().unwrap()); };
    let editors: [(&str, &str, &dyn Fn(&mut Page)); 7] = [
        ("contacts-rename", settings::page::CONTACTS, &|p: &mut Page| { let _ = p.contacts_action("server.book.rename:work"); }),
        ("folders-rename", settings::page::FOLDERS, &|p: &mut Page| { p.folders_editor(super::folders::Editor::RenameFolder { id: "p".into(), name: "Projects".into() }, "server.folder.rename:p"); }),
        ("calendar-new", settings::page::CALENDAR, &|p: &mut Page| { p.calendar_open(super::calendar::Editor::New, ""); }),
        ("account-address", settings::page::ACCOUNT, &|p: &mut Page| { srv(p, "server.ident.new"); p.toggle_account_addresses(); }),
        ("security-app", settings::page::SECURITY, &|p: &mut Page| { srv(p, "server.sec.app.new"); }),
        ("filter-editor", settings::page::FILTERS, &|p: &mut Page| { srv(p, "server.rule.new"); }),
        ("composing-new", settings::page::COMPOSING, &|p: &mut Page| { srv(p, "server.tpl.new"); }),
    ];
    for (name, id, open) in editors {
        let mut page = white_boxes_fixture_page(id);
        open(&mut page);
        page.load();
        let mut bmp = draw_in_window(&mut page, &mut gfx, 1280, 2400, false, &m);
        paint_in_window(&mut page, &mut bmp, &mut gfx, 1280, 2400, &crate::ui::metrics::Colours::new(false).pal, &m);
        crate::ui::shot::write_png(&out.join(format!("p3e-{name}.png")), 1280, 2400, &bmp.pixels).unwrap();
    }
    // AI Assistant's Save at the right of its form's column, its words to its left (M04)
    for (w, h, font) in [(1280u32, 800u32, "medium"), (520, 480, "huge")] {
        let mut page = ai_connections_page();
        page.ai_feedback.insert(ai::SAVE.into(), ("Address changed. Re-enter the API key for this address.".into(), None));
        let bmp = draw_in_window(&mut page, &mut gfx, w, h, false, &window_metrics(font));
        crate::ui::shot::write_png(&out.join(format!("p3f-ai-{w}-{font}.png")), w, h, &bmp.pixels).unwrap();
    }
    // every form's end (M04): its footer in view, wide and in the smallest window at 200% text
    for form in &super::phase3_tests::ENDED_FORMS {
        for (w, h, font, dark) in [(1280u32, 800u32, "medium", false), (520, 480, "huge", false), (520, 480, "huge", true)] {
            let m = window_metrics(font);
            let pal = crate::ui::metrics::Colours::new(dark).pal;
            let mut page = super::phase3_tests::open_ended_form(form.name);
            let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, dark, &m);
            if let Some(i) = page.row_by_key(page.tab_id(), form.commit) {
                scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, i);
            }
            let name = form.name.replace(' ', "-");
            crate::ui::shot::write_png(&out.join(format!("p3f-{name}-{w}-{font}{}.png", if dark { "-dark" } else { "" })), w, h, &bmp.pixels).unwrap();
        }
    }
}

/// Phase 3 (owner, 2026-12-16): the filters sit in one white box with a 1 px line between them,
/// like the other lists, not in separate cards with page between them; in the real window,
/// wide and smallest, light and dark, at 100% and 200% text.
#[test]
fn the_filters_are_one_box_with_a_line_between_them() {
    let _scope = settings::CacheScope::new();
    let mut gfx = test_gfx();
    for (w, h) in [(1280u32, 800u32), (520, 480)] {
        for dark in [false, true] {
            for font in ["medium", "huge"] {
                let m = window_metrics(font);
                let pal = crate::ui::metrics::Colours::new(dark).pal;
                let mut page = white_boxes_fixture_page(settings::page::FILTERS);
                let mut bmp = draw_in_window(&mut page, &mut gfx, w, h, dark, &m);
                // the second filter in view, with the line above it
                let second = page.rows.iter().enumerate().filter(|(_, r)| r.kind == "rule").map(|(i, _)| i).nth(1).expect("two filters");
                scroll_into_view(&mut page, &mut bmp, &mut gfx, w, h, &pal, &m, second);
                let cards = page.filters.card_rects();
                assert!(cards.len() >= 2, "{w}x{h} {font}: the fixture's filters ({cards:?})");
                let body = page.form.body_rect();
                let mut checked = 0;
                for pair in cards.windows(2) {
                    let (a, b) = (pair[0], pair[1]);
                    assert!((a.bottom() - b.y).abs() < 0.5, "{w}x{h} {font}: a gap between filters {a:?} and {b:?}");
                    if b.y - 4.0 < body.y || b.y + 2.0 > body.bottom() { continue; }
                    // (in the window's pixels: the page draws zoomed at 200% text)
                    let probe = page.window_rect(Rect::new(b.cx() - 20.0, b.y, 40.0, 1.0));
                    assert!(ink_in(&bmp, w, h, probe, pal.line, 8), "{w}x{h} {font} dark {dark}: the line between filters at {b:?}");
                    let above = page.window_rect(Rect::new(b.cx() - 20.0, b.y - 3.0, 40.0, 2.0));
                    assert!(!ink_in(&bmp, w, h, above, pal.page, 0) || pal.page == card_fill(&pal),
                        "{w}x{h} {font} dark {dark}: page background between filters at {b:?}");
                    checked += 1;
                }
                assert!(checked > 0, "{w}x{h} {font}: no two filters in view to check");
            }
        }
    }
}
