//! Settings > Message list and Settings > Reading (round 3 mockups
//! `docs/mockups/rd-settings-message-list.html` and `rd-settings-reading.html`): which of their
//! rows are Advanced (Retention, Message engine: hidden while "Show advanced settings" is off)
//! and which of their choices take the measured layout. The column, the boxes, the headings and
//! their icons are every page's (`registry`); the rows, their controls and what a change does
//! stay with `Settings::rows` and the shared form.

use super::SettingRow;
use crate::settings;

/// The section of Message list that holds the two retention fields (`settings.rs` layout).
pub(crate) const RETENTION: &str = "Retention";
/// Reading's section of the Servo reader's engine choice (builds with `servo-reader`).
pub(crate) const ENGINE: &str = "Message engine";

fn advanced_section(label: &str) -> bool { matches!(label, RETENTION | ENGINE) }

/// The rows the mockups mark Advanced: the retention fields and the message engine, with their
/// section headings.
pub(super) fn advanced(row: &SettingRow) -> bool {
    if row.kind == "section" { return advanced_section(&row.label); }
    settings::is_retention_key(&row.key) || row.key == settings::MESSAGE_ENGINE_KEY
}

/// The choices of these pages that are not numbers. They take the page's quantity layout: segments
/// while they fit beside the label, else a drop-down; a label or a choice too long for the row
/// wraps instead of being cut short.
pub(super) fn choice_setting(key: &str) -> bool {
    matches!(key,
        "mvInboxType" | "hoverActionsMode" | "hoverActionsCorner" | "deleteAction" | "archiveMode"
        | "searchDefaultScope" | "messageSpacing" | "mailAttachmentAction" | "filenameSpaceReplacement"
        | "postExportAction" | settings::MESSAGE_ENGINE_KEY)
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::{advanced, ENGINE, RETENTION};
    use super::super::registry::{self, metrics::COLUMN};

    fn page(tab: &str) -> Page {
        let mut page = Page::new(false, settings::Account {
            email: "mail@kweb.ovh".into(),
            username: "mail@kweb.ovh".into(),
            kind: "Personal".into(),
            server: "https://mail.kweb.ovh".into(),
            auth: "Password".into(),
        });
        page.login = Some("mail@kweb.ovh".into());
        assert!(page.open_id(tab), "open {tab}");
        page.server_ready = true;
        page.load();
        page
    }

    /// As the mockups show them: settings synced between devices, in a build with the Servo reader.
    fn as_mockups() {
        Settings::put(crate::device_sync::ENABLED, Some(json!(true)));
        settings::OFFER_ENGINE_IN_TEST.with(|offer| offer.set(true));
    }

    fn keys(page: &Page) -> Vec<&str> { page.rows.iter().map(|r| r.key.as_str()).collect() }

    fn has_section(page: &Page, label: &str) -> bool {
        page.rows.iter().any(|r| r.kind == "section" && r.label == label)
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

    #[test]
    fn list_reading_boxes_are_left_aligned_wrap_and_keep_text_off_their_edges() {
        let _scope = settings::CacheScope::new();
        as_mockups();
        let mut gfx = crate::ui::settings_page::test_gfx();
        for tab in [settings::page::MESSAGE_LIST, settings::page::READING] {
            for (w, h) in [(1280u32, 800u32), (520, 480)] {
                for font_size in ["medium", "xx-large"] {
                    for dark in [false, true] {
                        let case = format!("{tab} {w}x{h} {font_size} dark={dark}");
                        let pal = super::super::super::metrics::Colours::new(dark).pal;
                        let mut m = Metrics::DEFAULT;
                        m.apply_readability(&Settings::with_prefs(json!({"fontSize": font_size}).as_object().unwrap().clone()));
                        let zoom = m.text_scale;
                        let area = if w == 1280 {
                            Rect::new(NAV_W + 52.0, 32.0, w as f32 - NAV_W - 52.0, h as f32 - 32.0)
                        } else {
                            Rect::new(0.0, 0.0, w as f32, h as f32)
                        };
                        let mut page = page(tab);
                        let mut bmp = render(&mut page, &mut gfx, area, w, h, &m, &pal);
                        assert!(page.storage_statement.is_some(), "{case}: the page says once where its settings are kept");
                        let col = page.form.column_rect();
                        let body = page.form.body_rect();
                        // left-aligned: the column starts at the page's margin and stops at its limit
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
                        assert!(boxes.len() >= 4, "{case}: {} section boxes", boxes.len());

                        // nothing is cut short: a label, a help line and a choice either fit their row or wrap
                        let mut measure = mdshared_text::Bitmap::new(1, 1);
                        // at the page's scale: text is measured and drawn there, and a font with
                        // size-dependent tracking (macOS's) is not as wide at 1.5x as 1.5 times its width at 1x
                        let mut mp = Painter::new(&mut measure, &mut gfx, zoom);
                        for (i, row) in page.rows.iter().enumerate() {
                            if !matches!(row.kind.as_str(), "toggle" | "select" | "text") { continue; }
                            let Some(fi) = page.form_index(i) else { continue };
                            let rect = page.form.rect_of_row(fi);
                            let control = page.form.control_rect(fi);
                            let left = if catalog::dependency(&row.key).is_some() { mdshared_ui::settings::INLINE_CHILD_INDENT } else { mdshared_ui::settings::INLINE_ROW_PAD_X };
                            let room = control.x - rect.x - left - 6.0;
                            let layout = page.wrapped_for_row(row);
                            let label = mp.measure(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, &row.label);
                            if row.kind == "toggle" && label > room + 0.5 {
                                // as on every page: a label too long for its switch's row stands above the switch
                                let l = layout.unwrap_or_else(|| panic!("{case}: {} is cut short", row.key));
                                assert!(l.label_rows > 0 && page.rows[i - l.label_rows].kind == "wrapped-label", "{case}: {} stacks above its switch", row.key);
                                // and the wrapped label ends inside the rows reserved for it, above the switch
                                let first = i - l.label_rows;
                                let (_, top, h) = page.stacked_text(&mut mp, first).unwrap();
                                assert!(top >= page.row_rect_of(first).unwrap().y && top + h <= rect.y + 0.5,
                                    "{case}: {}'s label ({top}+{h}) leaves its rows (to {})", row.key, rect.y);
                                continue;
                            }
                            if layout.is_none_or(|l| l.label_rows == 0) {
                                assert!(label <= room + 0.5, "{case}: label of {} is {label} px in {room} px", row.key);
                            }
                            let help = page.wrapped_help(row);
                            if !help.is_empty() && !page.is_wrapped_help(row) {
                                let width = mp.measure(Face::Ui, FORM_HELP_SIZE, &help);
                                assert!(width <= room + 0.5, "{case}: help of {} is {width} px in {room} px", row.key);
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
    fn narrow_choices_stack_their_label_instead_of_cutting_it() {
        let _scope = settings::CacheScope::new();
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pal = super::super::super::metrics::Colours::new(false).pal;
        let mut page = page(settings::page::READING);
        render(&mut page, &mut gfx, Rect::new(0.0, 0.0, 1000.0, 800.0), 1000, 800, &Metrics::DEFAULT, &pal);
        assert!(page.wrapped_for("mailAttachmentAction").is_none_or(|l| l.label_rows == 0), "wide: one line");
        // the page the smallest window (520×480) leaves (`window_tests`): too narrow for the
        // label beside the segments in any face, where a narrow one fits both in a 520 px page
        render(&mut page, &mut gfx, Rect::new(0.0, 0.0, 415.0, 391.0), 415, 391, &Metrics::DEFAULT, &pal);
        // narrow: the label goes above its choice unless it fits beside it (a wider interface
        // font turns the segments into a drop-down, which leaves the label its room); never cut
        let i = page.row_by_key(settings::page::READING, "mailAttachmentAction").unwrap();
        let (row, control) = { let fi = page.form_index(i).unwrap(); (page.form.rect_of_row(fi), page.form.control_rect(fi)) };
        let label = Painter::new(&mut mdshared_text::Bitmap::new(1, 1), &mut gfx, 1.0).measure(crate::ui::settings_page::rd::LABEL_FACE, crate::ui::settings_page::rd::LABEL_SIZE, &page.rows[i].label);
        let beside = label + crate::ui::settings_page::LABEL_GAP <= control.x - row.x - mdshared_ui::settings::INLINE_ROW_PAD_X;
        let stacked = page.wrapped_for("mailAttachmentAction").is_some_and(|l| l.label_rows > 0);
        assert!(stacked || (beside && !page.form.is_segmented(page.form_index(i).unwrap())), "narrow: the label goes above its choice or fits beside its drop-down");
        let mut page = super::tests::page(settings::page::MESSAGE_LIST);
        render(&mut page, &mut gfx, Rect::new(0.0, 0.0, 1000.0, 800.0), 1000, 800, &Metrics::DEFAULT, &pal);
        let i = page.row_by_key(settings::page::MESSAGE_LIST, "searchDefaultScope").unwrap();
        let control = page.form.control_rect(page.form_index(i).unwrap());
        let mut measure = mdshared_text::Bitmap::new(1, 1);
        let widest = Painter::new(&mut measure, &mut gfx, 1.0).measure(Face::Ui, 13.0, "All folders except Spam and Trash");
        assert!(widest + DROPDOWN_CHROME <= control.w + 1.0, "Search in shows its whole choice: {widest} in {control:?}");
    }

    #[test]
    fn advanced_sections_follow_the_sidebar_switch_and_return_in_search() {
        let _scope = settings::CacheScope::new();
        settings::OFFER_ENGINE_IN_TEST.with(|offer| offer.set(true));
        let mut list = page(settings::page::MESSAGE_LIST);
        let mut reading = page(settings::page::READING);
        assert!(list.show_advanced, "a fresh profile shows advanced settings");
        let (list_all, reading_all) = (list.rows.len(), reading.rows.len());
        for key in ["retentionTrashDays", "retentionJunkDays"] { assert!(keys(&list).contains(&key), "{key}"); }
        assert!(has_section(&list, RETENTION));
        assert!(keys(&reading).contains(&settings::MESSAGE_ENGINE_KEY) && has_section(&reading, ENGINE));

        // the one sidebar switch, off: the advanced sections go and nothing else does
        list.button_act(SetHit::Advanced);
        reading.load();
        assert!(!list.show_advanced && !reading.show_advanced);
        assert!(!list.rows.iter().any(advanced) && !reading.rows.iter().any(advanced));
        assert_eq!(list.rows.len(), list_all - 3, "Retention's heading and its two fields");
        assert_eq!(reading.rows.len(), reading_all - 2, "Message engine's heading and its choice");
        for key in ["deleteAction", "archiveMode", "confirmBulkDelete", "permanentlyDeleteJunk", "emailsPerPage", "hoverAction:delete"] {
            assert!(keys(&list).contains(&key), "{key} is not advanced");
        }
        for key in ["markAsReadDelay", "filenameSpaceReplacement", "postExportAction", "emailAlwaysLightMode"] {
            assert!(keys(&reading).contains(&key), "{key} is not advanced");
        }
        // a search still finds them
        list.search("trash retention");
        assert_eq!(list.tab_id(), settings::page::MESSAGE_LIST);
        assert!(keys(&list).contains(&"retentionTrashDays"), "{:?}", keys(&list));
        reading.search("servo");
        assert_eq!(reading.tab_id(), settings::page::READING);
        assert!(keys(&reading).contains(&settings::MESSAGE_ENGINE_KEY), "{:?}", keys(&reading));

        // and on again
        let mut list = page(settings::page::MESSAGE_LIST);
        list.button_act(SetHit::Advanced);
        assert!(list.show_advanced && has_section(&list, RETENTION) && list.rows.len() == list_all);
    }

    #[test]
    fn advanced_sections_draw_their_tag_and_the_others_their_icon() {
        let _scope = settings::CacheScope::new();
        as_mockups();
        let mut gfx = crate::ui::settings_page::test_gfx();
        for dark in [false, true] {
            let pal = super::super::super::metrics::Colours::new(dark).pal;
            for (tab, section) in [(settings::page::MESSAGE_LIST, RETENTION), (settings::page::READING, ENGINE)] {
                let mut page = page(tab);
                let (w, h) = (900u32, 2600u32);
                let bmp = render(&mut page, &mut gfx, Rect::new(0.0, 0.0, w as f32, h as f32), w, h, &Metrics::DEFAULT, &pal);
                for (i, row) in page.rows.iter().enumerate().filter(|(_, r)| r.kind == "section") {
                    let rect = page.row_rect_of(i).unwrap();
                    // a muted icon before the title, or the title itself at the column's edge
                    let icon_box = Rect::new(rect.x, rect.y + 1.0, 17.0, 17.0);
                    let title_at_edge = ink_near(&bmp, w, h, icon_box, pal.text, 30);
                    let x0 = icon_box.x as u32;
                    let ink = (icon_box.y as u32..icon_box.bottom() as u32).any(|y| (x0..x0 + 17).any(|x| {
                        let i = ((y * w + x) * 4) as usize;
                        let px = [bmp.pixels[i + 2], bmp.pixels[i + 1], bmp.pixels[i]];
                        (0..3).any(|c| px[c].abs_diff(pal.page[c]) > 40)
                    }));
                    // every heading has its icon (`registry`), the title after it
                    let label_x = rect.x + registry::TITLE_INSET;
                    assert!(ink, "{tab} {}: nothing before the title", row.label);
                    assert!(!title_at_edge, "{tab} {}: icon", row.label);
                    assert!(ink_near(&bmp, w, h, Rect::new(label_x, rect.y + 2.0, 12.0, 15.0), pal.text, 30), "{tab} {}: title", row.label);
                    let mut measure = mdshared_text::Bitmap::new(1, 1);
                    let title = Painter::new(&mut measure, &mut gfx, 1.0).measure(Face::Semibold, 14.0, &row.label).ceil();
                    let after = Rect::new(label_x + title + 8.0, rect.y + 1.0, 70.0, 17.0);
                    let tagged = ink_near(&bmp, w, h, after, pal.accent, 40);
                    assert_eq!(tagged, row.label == section, "{tab} {}: Advanced tag", row.label);
                }
            }
        }
    }

    #[test]
    fn message_engine_choice_keeps_saving_what_the_reader_reads() {
        let _scope = settings::CacheScope::new();
        if !cfg!(feature = "servo-reader") {
            assert!(!keys(&page(settings::page::READING)).contains(&settings::MESSAGE_ENGINE_KEY), "only builds with Servo offer it");
        }
        settings::OFFER_ENGINE_IN_TEST.with(|offer| offer.set(true));
        let mut reading = page(settings::page::READING);
        let i = reading.row_by_key(settings::page::READING, settings::MESSAGE_ENGINE_KEY).unwrap();
        let row = &reading.rows[i];
        assert_eq!(row.options, ["System (default)", "Servo (experimental)"]);
        assert_eq!(row.index, 0, "the system engine by default");
        let id = reading.control_id(i);
        assert!(matches!(reading.apply(id, FormValue::Choice(1)), Act::Applied(_)));
        assert_eq!(settings::int_pref(settings::MESSAGE_ENGINE_KEY, 0), 1, "Servo, as ui::webview::servo reads it");
        reading.load();
        let i = reading.row_by_key(settings::page::READING, settings::MESSAGE_ENGINE_KEY).unwrap();
        assert_eq!(reading.rows[i].index, 1);
        assert!(matches!(reading.apply(reading.control_id(i), FormValue::Choice(0)), Act::Applied(_)));
        assert_eq!(settings::int_pref(settings::MESSAGE_ENGINE_KEY, 0), 0);
    }

    #[test]
    fn retention_moved_to_its_own_section_and_still_saves() {
        let _scope = settings::CacheScope::new();
        let mut list = page(settings::page::MESSAGE_LIST);
        let section_of = |page: &Page, key: &str| {
            let at = page.rows.iter().position(|r| r.key == key).unwrap();
            page.rows[..at].iter().rev().find(|r| r.kind == "section").map(|r| r.label.clone()).unwrap()
        };
        assert_eq!(section_of(&list, "retentionTrashDays"), RETENTION);
        assert_eq!(section_of(&list, "retentionJunkDays"), RETENTION);
        assert_eq!(section_of(&list, "permanentlyDeleteJunk"), "Deleting & archiving");
        let heading = list.rows.iter().find(|r| r.kind == "section" && r.label == RETENTION).unwrap();
        assert!(list.section_desc(heading).ends_with("Your server may have a separate retention policy."));
        let i = list.row_by_key(settings::page::MESSAGE_LIST, "retentionTrashDays").unwrap();
        assert_eq!(list.apply(list.control_id(i), FormValue::Text("30".into())), Act::Applied("retentionTrashDays".into()));
        assert_eq!(Settings::load().int("retentionTrashDays", 0), 30);
        // quick actions and the dependent rows are wired as before
        let i = list.row_by_key(settings::page::MESSAGE_LIST, "hoverAction:tag").unwrap();
        assert!(matches!(list.apply(list.control_id(i), FormValue::Bool(true)), Act::Applied(_)));
        assert!(Settings::load().hover_actions().iter().any(|a| a == "tag"));
        assert!(list.disabled.contains("hoverActionsCorner") && list.disabled.contains("mvUnreadSectionSize"));
    }

    #[test]
    fn list_reading_renders_for_review() {
        let _scope = settings::CacheScope::new();
        let Some(out) = std::env::var_os("MDMAIL_SETTINGS_RENDER_OUT").map(std::path::PathBuf::from) else { return };
        as_mockups();
        let mut gfx = crate::ui::settings_page::test_gfx();
        for tab in [settings::page::MESSAGE_LIST, settings::page::READING] {
            for (theme, dark) in [("light", false), ("dark", true)] {
                let pal = super::super::super::metrics::Colours::new(dark).pal;
                for (w, h, font_size) in [(760u32, 2400u32, "medium"), (520, 2800, "medium"), (520, 480, "medium"), (520, 4000, "xx-large")] {
                    let mut m = Metrics::DEFAULT;
                    m.apply_readability(&Settings::with_prefs(json!({"fontSize": font_size}).as_object().unwrap().clone()));
                    let mut p = page(tab);
                    let bmp = render(&mut p, &mut gfx, Rect::new(0.0, 0.0, w as f32, h as f32), w, h, &m, &pal);
                    let height = if h > 1000 {
                        let bottom = p.form.rect_of_row(p.form.rows().len() - 1).bottom() * m.text_scale;
                        (bottom + 8.0).ceil().min(h as f32) as u32
                    } else { h };
                    let size = if font_size == "medium" { String::new() } else { format!("-{font_size}") };
                    super::super::super::shot::write_png(&out.join(format!("{tab}-{theme}-{w}x{h}{size}.png")), w, height, &bmp.pixels).unwrap();
                }
            }
        }
    }
}
