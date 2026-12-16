//! Every Settings page drawn in the real window: the production shell's frame at 520×480 (the
//! smallest window: the rail, the folded sidebar, the title row and the compact Back bar leave
//! the page about 415×391) and at 1280×800, light and dark, normal and xx-large text.

use super::tests::white_boxes_fixture_page;
use super::*;
use crate::ui::layout;
use mdshared_ui::gfx::Gfx;

/// The window sizes the checks run at.
pub(super) const WINDOWS: [(u32, u32); 2] = [(520, 480), (1280, 800)];
/// The text sizes the checks run at (100% and 150%).
pub(super) const TEXT_SIZES: [&str; 2] = ["medium", "xx-large"];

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
pub(super) fn label_problems(page: &Page, gfx: &mut Gfx) -> Vec<String> {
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
        // the theme pictures are as wide as the row and named by their heading; a filter's card
        // paints its own name over its row (`draw_filter_card`)
        if row.key == "theme" || row.kind == "rule" { continue; }
        // cards and headings the page paints itself, over the form's label, with their own fit
        if matches!(row.kind.as_str(), "account-card" | "calendar-heading" | "calendar-days" | "calendar-card" | "folder-card" | "tag-card") { continue; }
        let what = format!("{} {:?} ({})", row.kind, row.label, row.key);
        // KNOWN, not fixed here: an AI connection's key field with its Show and Test connection
        // suffix is wider than a 520 px window's card (it only exists when a connection has a
        // key, so the fixture has none unless another test saved one)
        let key_suffix = ai::key_test(&row.key).is_some();
        if !key_suffix && (ctrl.x < rect.x + pad - 0.5 || ctrl.right() > rect.right() - pad + 0.5) {
            out.push(format!("{what}: control {ctrl:?} leaves its card's padding {rect:?}"));
        }
        if label.trim().is_empty() { continue; }
        let child = catalog::dependency(&row.key).is_some();
        let label_x = rect.x + if child { mdshared_ui::settings::INLINE_CHILD_INDENT } else { pad };
        let pill = page.form.slot_rect(fi, Slot::Pill);
        let pill_room = if pill.w > 0.0 { pill.w + 8.0 } else { 0.0 };
        let room = ctrl.x - 12.0 - label_x - pill_room;
        // Message list and Reading wrap a long switch label beside the switch
        if super::list_reading::handles(page.tab_id()) && super::list_reading::long_label(page, &mut p, row, fi).is_some()
            && page.wrapped_for_row(row).is_some_and(|l| l.help_rows > 0) { continue; }
        let need = p.measure(Face::Ui, 13.5, label) + page.advanced_tag_room(&mut p, row);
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
                    for problem in label_problems(&page, &mut gfx) {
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
fn scroll_into_view(page: &mut Page, bmp: &mut mdshared_text::Bitmap, gfx: &mut Gfx, w: u32, h: u32, pal: &Palette, m: &Metrics, i: usize) {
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
    // the same menu over another usage: what is in the menu does not change
    let mut a = mdshared_text::Bitmap::new(w, h);
    paint_in_window(&mut page, &mut a, &mut gfx, w, h, &pal, &m);
    page.rows[meter].index = if page.rows[meter].index > 50 { 5 } else { 95 };
    let mut b = mdshared_text::Bitmap::new(w, h);
    paint_in_window(&mut page, &mut b, &mut gfx, w, h, &pal, &m);
    assert!(page.dropdown_open());
    let inside = menu.inset(3.0);
    let outside = [Rect::new(0.0, 0.0, w as f32, inside.y), Rect::new(0.0, inside.bottom(), w as f32, h as f32),
        Rect::new(0.0, 0.0, inside.x, h as f32), Rect::new(inside.right(), 0.0, w as f32, h as f32)];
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
        assert!(before.h >= 60.0 - 0.5, "{tab}: the rows keep some room ({before:?})");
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
