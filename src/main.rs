//! mdmail: a mail, calendar and contacts client for Stalwart. The UI is built on the
//! owner's toolkit (`src/ui`): the executable hands a
//! mailto: link to a running mdmail, installs an approved update, and otherwise opens the
//! window (with the opt-in automation channel when asked for).
// A GUI app: no console window opens with it (mailto: and update starts included).
#![cfg_attr(not(test), windows_subsystem = "windows")]
// Much of the logic waits for the new UI to call it again.
#![allow(dead_code)]

mod a11y;
mod app;
mod vacation;
mod winstate;
mod auth;
mod attachments;
mod avatars;
mod bimi;
mod quota;
mod crashguard;
mod tags;
mod mail_apps;
mod mailexport;
mod mailimport;
mod tnef;
mod admin;
mod dashboard;
mod automation;
mod otp;
mod ai;
mod assistant;
mod bodycache;
mod listcache;
mod cachedata;
mod allday;
mod calendar;
mod cal_editor;
mod cal_extra;
mod cal_fmt;
mod feed_guard;
mod recurrence;
mod zone;
mod reminders;
mod compose;
mod classification;
mod contacts;
mod contacts_x;
mod filters_x;
mod rule_settings;
#[cfg(test)]
mod settings_live_tests;
mod contact_merge;
mod vcard;
mod ctxmenu;
mod folders;
mod copymsg;
mod files;
mod files_x;
mod files_view;
mod picture;
mod dlnames;
mod glance;
mod identities;
mod masked;
mod server_rules;
mod subaddr;
mod jmap;
#[cfg(test)]
mod live_stalwart;
mod jmap_discovery;
mod mail_operations;
mod mailview;
mod code_preview;
mod msgload;
mod rte;
mod mail;
mod mail_scope;
mod undo;
mod trash_origin;
mod unified;
mod shared_mail;
mod oauth;
mod other_addresses;
mod local_file;
mod login_store;
mod fresh_start;
mod profile;
mod redirect;
mod retention;
mod restore;
mod secrets;
mod security;
mod server_settings;
mod settings;
mod settings_sync;
mod device_sync;
#[cfg(test)]
mod settings_wiring_tests;
#[cfg(test)]
mod dead_entries_tests;
#[cfg(test)]
mod packaging_tests;
mod sieve;
mod smime;
mod templates;
mod tplflow;
mod spam;
// composer extras (p2-composer)
mod autosave;
mod parked;
mod recovery;
mod chips;
mod instance;
mod mailto;
mod protocol_links;
mod recipients;
mod schedule;
mod dark_mail;
mod invite;
mod jmap_compat;
mod mdn;
mod quick_rules;
mod reader;
mod zip;
mod writeq;
mod shortcuts;
mod gsearch;
mod palette;
mod saved_searches;
mod search_history;
mod signout;
mod smart_compose;
mod trust;
mod thread_rows;
mod similar;
mod trustbook;
mod search_ui;
mod dnd;
// distribution: platform layer, notifications, updater
mod desktop;
mod icon;
mod notify;
mod platform;
#[cfg_attr(unix, path = "updater/desktop.rs")]
mod updater;
#[cfg(test)]
mod release_manifest;
mod livesync;
mod notices;
mod motion;
// plain view data the logic hands to the UI
mod ui_types;
// the window
mod ui;

use chrono::{DateTime, Local};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

pub(crate) use app::chat_file;

/// The reader's CSP; `script` (our own accessibility script) is allowed by its hash only.
fn csp_with(images: bool, script: Option<&str>) -> String {
    use base64::Engine;
    use sha2::Digest;
    let scripts = match script {
        Some(s) => format!("'sha256-{}'", base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(s.as_bytes()))),
        None => "'none'".into(),
    };
    // with remote content blocked, a remote stylesheet or font is a tracking beacon like an image
    let (style, font, img) = if images { ("'unsafe-inline' http: https:", "http: https: data:", "http: https: data:") } else { ("'unsafe-inline'", "data:", "data:") };
    // link host names are not resolved ahead of a click either (mailview::NO_DNS_PREFETCH)
    format!(
        "{}<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src {style}; font-src {font}; img-src {img}; script-src {scripts}; object-src 'none'; base-uri 'none'; frame-src 'none'; form-action 'none'\">",
        mailview::NO_DNS_PREFETCH
    )
}

/// The Servo reader reads a page's own policy to know whether its web requests may go
/// (`mailview::page_allows_remote`): it must read what `csp_with` writes.
#[cfg(test)]
#[test]
fn the_servo_reader_reads_the_pages_remote_content_switch() {
    for script in [None, Some("x()")] {
        assert!(mailview::page_allows_remote(&csp_with(true, script)));
        assert!(!mailview::page_allows_remote(&csp_with(false, script)));
    }
}

#[cfg(test)]
mod webview_env_tests {
    use super::webview_env_to_clear;
    use std::ffi::OsString;

    /// Outside the automation mode every WEBVIEW2_ variable goes (any case); others stay; the
    /// automation mode keeps them all.
    #[test]
    fn webview_switches_from_the_environment_are_dropped() {
        let names = || ["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "webview2_browser_executable_folder", "WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER", "PATH", "MDMAIL_PROFILE", "XWEBVIEW2_Y"]
            .iter().map(OsString::from).collect::<Vec<_>>().into_iter();
        let gone: Vec<String> = webview_env_to_clear(names(), false).into_iter().map(|n| n.to_string_lossy().into_owned()).collect();
        assert_eq!(gone, ["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "webview2_browser_executable_folder", "WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER"]);
        assert!(webview_env_to_clear(names(), true).is_empty());
    }
}

#[cfg(test)]
mod csp_tests {
    #[test]
    fn blocked_remote_content_includes_stylesheets_and_fonts() {
        let c = super::csp_with(false, None);
        assert!(c.contains("style-src 'unsafe-inline';") && c.contains("font-src data:;") && c.contains("img-src data:;"), "{c}");
        assert!(c.contains("script-src 'none'") && c.contains("base-uri 'none'"));
        assert!(c.starts_with(super::mailview::NO_DNS_PREFETCH));
        let c = super::csp_with(true, Some("x"));
        assert!(c.contains("style-src 'unsafe-inline' http: https:;") && c.contains("font-src http: https: data:;") && c.contains("img-src http: https: data:;"));
        assert!(c.contains("script-src 'sha256-"));
    }
}

#[cfg(test)]
mod reader_page_tests {
    use super::*;

    #[test]
    fn every_message_page_draws_the_windows_scrollbar() {
        let prefs = settings::Snapshot::default();
        let a = a11y::A11y::from(&prefs, a11y::System::default());
        for dark in [true, false] {
            set_dark(dark);
            for body in ["<p>x</p>", "<pre>x</pre>", "<style>p{color:#333}</style><p>x</p>"] {
                let (h, _, _) = page(body, false, true, &prefs, &a);
                assert!(h.contains("::-webkit-scrollbar-button{display:none"), "{h}");
                assert!(!h.contains("scrollbar-width") && !h.contains("scrollbar-color"), "the standard properties switch the webkit rules off");
            }
        }
        set_dark(true);
    }

    #[test]
    fn every_message_page_falls_back_to_the_system_font() {
        // 'Segoe UI' is Windows': macOS and Linux take the system UI font next, not the engine's
        // default sans (all three templates: themed, recoloured dark and light)
        let prefs = settings::Snapshot::default();
        let a = a11y::A11y::from(&prefs, a11y::System::default());
        for dark in [true, false] {
            set_dark(dark);
            for body in ["<p>x</p>", "<pre>x</pre>", "<style>p{color:#333}</style><p>x</p>"] {
                let (h, _, _) = page(body, false, true, &prefs, &a);
                assert!(h.contains("font-family:'Segoe UI',system-ui,sans-serif;"), "{h}");
            }
        }
        set_dark(true);
    }

    #[test]
    fn a_plain_light_message_with_pictures_gets_no_script_and_the_frame_stays_sandboxed_as_before() {
        let prefs = settings::Snapshot::default();
        let a = a11y::A11y::from(&prefs, a11y::System::default());
        set_dark(false);
        for images in [false, true] {
            let (h, script, _) = page("<p><img src=\"cid:logo\" width=600 height=300 alt=\"Logo\"></p>", images, true, &prefs, &a);
            assert!(!script && !h.contains("<script>"), "no script of ours for a message with pictures: {h}");
            assert!(h.contains("script-src 'none'"), "{h}");
            assert!(h.contains("img[data-blocked]{") && h.contains("img[data-broken]{display:none!important}"), "{h}");
        }
        assert_eq!(mailview::mail_sandbox(false), "allow-same-origin allow-popups allow-popups-to-escape-sandbox");
        set_dark(true);
    }

    #[test]
    fn a_mail_follows_the_apps_theme_not_the_engines() {
        let prefs = settings::Snapshot::default();
        let a = a11y::A11y::from(&prefs, a11y::System::default());
        let mail = "<meta content=\"light dark\" name=\"color-scheme\"><meta name=\"supported-color-schemes\" content=\"light dark\">\
<style media=\"(prefers-color-scheme: dark)\">p{color:#fff}</style><style>:root{color-scheme:light dark}p{color:#111}@media (prefers-color-scheme:dark){p{color:#fff}}</style>\
<picture><source media=\"(prefers-color-scheme: dark)\" srcset=\"d.png\"><img src=\"l.png\"></picture><p style=\"color:red\">x</p>";
        set_dark(false);
        let (h, _, _) = page(mail, true, true, &prefs, &a);
        assert!(h.contains("<html data-scheme=\"light\" style=\"color-scheme:light!important\">") && h.contains("<meta name=color-scheme content=light>"), "{h}");
        assert!(!h.contains(" name=\"color-scheme\"") && !h.contains(" name=\"supported-color-schemes\"") && !h.contains("prefers-color-scheme"), "{h}");
        assert!(h.contains("@media (min-width:999999px){p{color:#fff}}") && h.contains(":root{color-scheme:light}"), "{h}");
        set_dark(true);
        let (h, _, _) = page(mail, true, true, &prefs, &a);
        assert!(h.contains("style=\"color-scheme:dark!important\"") && !h.contains(" name=\"color-scheme\"") && !h.contains(" name=\"supported-color-schemes\"") && !h.contains("prefers-color-scheme"), "{h}");
        assert!(h.contains("@media (min-width:0px){p{color:#fff}}") && h.contains(":root{color-scheme:dark}"), "{h}");
        // "always show emails in light mode" in the dark app: the page is light, so its hooks are
        let light: settings::Snapshot = std::sync::Arc::new(serde_json::from_str(r#"{"emailAlwaysLightMode":true}"#).unwrap());
        let (h, _, _) = page(mail, true, true, &light, &a);
        assert!(h.contains("<html data-scheme=\"light\" style=\"color-scheme:light!important\">") && h.contains("@media (min-width:999999px){p{color:#fff}}"), "{h}");
        set_dark(true);
    }


    #[test]
    fn spliced_tags_cannot_come_back_through_the_scheme_pass() {
        let prefs = settings::Snapshot::default();
        let a = a11y::A11y::from(&prefs, a11y::System::default());
        let payloads = [
            "<<meta name=\"color-scheme\">link rel=\"preconnect\" href=\"https://tracker.example/\">",
            "<<meta name=\"supported-color-schemes\">a href=\"https://x.example/\">go</a>",
            "<<meta name=color-scheme>template shadowrootmode=open>",
            "<<meta name=color-scheme>img src=\"https://t.example/p.png\">",
            "<<meta name=color-scheme>form><<meta name=color-scheme>img name=URL>",
        ];
        for dark in [false, true] {
            set_dark(dark);
            for (k, p) in payloads.iter().enumerate() {
                let sanitized = mailview::sanitize_mail_html_opts(&format!("<p>{p}</p>"), k == 1);
                let (h, _, _) = page(&sanitized, false, true, &prefs, &a);
                for bad in ["<link", "<a href", "<template", "<img", "<form"] {
                    assert_eq!(h.matches(bad).count(), sanitized.matches(bad).count(), "dark={dark} {p} -> {bad}\n{sanitized}\n{h}");
                }
                // no tag boundary moved: every `<` and `>` of the sanitised body is still there
                assert!(h.matches('<').count() >= sanitized.matches('<').count());
                assert!(h.contains("<<meta data-name="), "{h}");
            }
        }
        set_dark(true);
    }

    #[test]
    fn an_accessibility_override_page_is_dark_and_pinned_dark() {
        let prefs: settings::Snapshot = std::sync::Arc::new(serde_json::from_str(r#"{"mailOverrideStyles":"always"}"#).unwrap());
        let a = a11y::A11y::from(&prefs, a11y::System::default());
        assert!(a.override_active());
        let pic = "<meta name=\"color-scheme\" content=\"light dark\"><picture><source media=\"(prefers-color-scheme: dark)\" srcset=\"dark.png\"><img src=\"light.png\"></picture><p>x</p>";
        set_dark(true);
        let (h, _, bg) = page(pic, true, true, &prefs, &a);
        assert_eq!(bg, "#0a0a0a");
        assert!(h.contains("<html data-scheme=\"dark\" style=\"color-scheme:dark!important\">") && h.contains("<meta name=color-scheme content=dark>"), "{h}");
        assert!(h.contains("<source media=\"(min-width:0px)\" srcset=\"dark.png\">"), "{h}");
        // the light theme with the override: a light page
        set_dark(false);
        let (h, _, _) = page(pic, true, true, &prefs, &a);
        assert!(h.contains("data-scheme=\"light\"") && h.contains("<source media=\"(min-width:999999px)\""), "{h}");
        set_dark(true);
    }

    #[test]
    fn the_page_names_its_scheme_first() {
        // webview.rs reads it off the front of the page to tell the engine
        let prefs = settings::Snapshot::default();
        let a = a11y::A11y::from(&prefs, a11y::System::default());
        set_dark(true);
        for (body, dark) in [("<pre>x</pre>", true), ("<style>p{color:#333}</style><p>x</p>", true)] {
            assert_eq!(page(body, false, true, &prefs, &a).0.starts_with("<!doctype html><html data-scheme=\"dark\""), dark, "{body}");
        }
        let light: settings::Snapshot = std::sync::Arc::new(serde_json::from_str(r#"{"emailAlwaysLightMode":true}"#).unwrap());
        assert!(page("<p>x</p>", false, true, &light, &a).0.starts_with("<!doctype html><html data-scheme=\"light\" "));
        set_dark(false);
        assert!(page("<p>x</p>", false, true, &prefs, &a).0.starts_with("<!doctype html><html data-scheme=\"light\" "));
        set_dark(true);
    }

    #[test]
    fn the_body_sits_on_the_page_colour() {
        let prefs = settings::Snapshot::default();
        let a = a11y::A11y::from(&prefs, a11y::System::default());
        set_dark(true);
        // dark: recoloured mail on #202020, told to the script, with a dark scrollbar
        let (h, _, bg) = page("<style>p{color:#333}</style><p>x</p>", false, true, &prefs, &a);
        assert_eq!(bg, "#202020");
        assert!(h.contains("data-canvas=\"#202020\"") && h.contains("color-scheme:dark"), "{h}");
        // dark: plain text on the page colour
        assert_eq!(page("<pre>x</pre>", false, true, &prefs, &a).2, "#202020");
        set_dark(false);
        // light: the page colour, white only under a mail that paints its own background
        assert_eq!(page("<p style=\"color:red\">x</p>", false, true, &prefs, &a).2, "#fbfbfb");
        assert_eq!(page("<body bgcolor=\"#fff\"><p>x</p></body>", false, true, &prefs, &a).2, "#ffffff");
        // a transparent body paints nothing: the mail sits on the reader's page colour, not on white
        for h in [
            "<body style=\"background:transparent\"><p>x</p></body>",
            "<body style=\"background:none\"><p>x</p></body>",
            "<body style=\"background-color:rgba(0,0,0,0)\"><p>x</p></body>",
            "<body style=\"background:rgb(0 0 0 / 0)\"><p>x</p></body>",
            "<body style=\"background:rgba(255, 255, 255, 0%) !important\"><p>x</p></body>",
            "<body style=\"background:#0000\"><p>x</p></body>",
            "<html style=\"background:#FFFFFF00\"><body><p>x</p></body></html>",
            "<style>body{background:transparent}</style><p>x</p>",
            "<style>html, body { background-color: transparent none }</style><p>x</p>",
        ] {
            assert_eq!(page(h, false, true, &prefs, &a).2, "#fbfbfb", "{h}");
        }
        // a colour that paints, even a half-transparent one, still does
        for h in ["<body style=\"background:rgba(0,0,0,.5)\"><p>x</p></body>", "<body style=\"background:#000f\"><p>x</p></body>", "<style>body{background:transparent url(x.png)}</style><p>x</p>"] {
            assert_eq!(page(h, false, true, &prefs, &a).2, "#ffffff", "{h}");
        }
        // a picture's or a coloured cell's background is not the page's; a white box is: the mail was made on white
        assert_eq!(page("<p><img src=\"x.png\" style=\"background:#e8eef7\"></p>", false, true, &prefs, &a).2, "#fbfbfb");
        assert_eq!(page("<table><tr><td bgcolor=\"#fff\">x</td></tr></table>", false, true, &prefs, &a).2, "#ffffff");
        assert_eq!(page("<table><tr><td bgcolor=\"#1a1a2e\">x</td></tr></table>", false, true, &prefs, &a).2, "#fbfbfb");
        assert_eq!(page("<style>body{background:#fff}</style><p>x</p>", false, true, &prefs, &a).2, "#ffffff");
        assert_eq!(page("<style>td.a{background:#eee}</style><p>x</p>", false, true, &prefs, &a).2, "#fbfbfb");
        assert_eq!(page("<body style=\"background:#eee\"><p>x</p></body>", false, true, &prefs, &a).2, "#ffffff");
        set_dark(true);
    }

    /// A folded reply is classed as the same reply unfolded: the fold adds no colour, background
    /// or stylesheet to the body (its toggle CSS is in the head), so an uncoloured reply keeps the
    /// themed, scriptless dark page and a full-width one keeps its 16 px margin.
    #[test]
    fn a_folded_reply_keeps_the_page_it_had_unfolded() {
        let prefs = settings::Snapshot::default();
        let a = a11y::A11y::from(&prefs, a11y::System::default());
        set_dark(true);
        for reply in [
            "<div>Thanks</div><div class=\"gmail_quote\"><div class=\"gmail_attr\">On Mon, Ada wrote:</div><blockquote class=\"gmail_quote\" type=\"cite\"><div>old</div></blockquote></div>",
            "<table width=\"100%\"><tr><td>Thanks</td></tr></table><div>On Mon, Ada wrote:</div><blockquote type=\"cite\"><p>old</p></blockquote>",
        ] {
            let folded = ui::reader_pane::fold_html(reply);
            assert!(folded.contains("<details"), "{folded}");
            let (plain, plain_script, plain_bg) = page(reply, false, true, &prefs, &a);
            let (h, script, bg) = page(&folded, false, true, &prefs, &a);
            assert!(!script && !plain_script, "themed pages run no script");
            assert_eq!((bg.as_str(), plain_bg.as_str()), ("#202020", "#202020"));
            assert!(h.contains("color:#d4d4d4") && plain.contains("color:#d4d4d4"), "the themed page: {h}");
            assert!(h.contains("body{margin:16px") && plain.contains("body{margin:16px"), "the gutter stays: {h}");
            let head = &h[..h.find("<body>").unwrap()];
            assert!(head.contains(ui::reader_pane::QUOTE_FOLD_CSS), "the toggle CSS is in the head: {head}");
            let body = &h[h.find("<body>").unwrap()..];
            assert!(!body.contains("<style") && !body.to_ascii_lowercase().contains("background"), "{body}");
        }
        // messageSpacing auto: a full-width layout with a stylesheet still goes edge to edge, folded too
        let bleed = "<style>p{margin:0}</style><table width=\"100%\"><tr><td>Thanks</td></tr></table><div>On Mon, Ada wrote:</div><blockquote type=\"cite\"><p>old</p></blockquote>";
        assert!(page(&ui::reader_pane::fold_html(bleed), false, true, &prefs, &a).0.contains("body{margin:0px"));
    }

    #[test]
    fn a_light_mail_in_the_dark_app_sits_on_the_light_page() {
        // dark app, "Always show emails in light mode", a mail with no background: dark text on
        // the light page colour, never on the dark one
        let prefs: settings::Snapshot = std::sync::Arc::new(serde_json::from_str(r#"{"emailAlwaysLightMode":true}"#).unwrap());
        let a = a11y::A11y::from(&prefs, a11y::System::default());
        set_dark(true);
        let (h, _, bg) = page("<p style=\"color:#333\">x</p>", false, true, &prefs, &a);
        assert_eq!(bg, "#fbfbfb");
        assert!(h.contains("color:#111;background:#fbfbfb") && !h.contains("#202020"), "{h}");
    }

    fn html_msg(html: &str) -> Value {
        json!({
            "htmlBody": [{"partId": "1", "type": "text/html"}],
            "textBody": [{"partId": "2", "type": "text/plain"}],
            "bodyValues": {"1": {"value": html}, "2": {"value": "plain"}},
            "keywords": {}
        })
    }

    #[test]
    fn prepare_sanitises_like_the_reader_path() {
        // the prepared body's sanitised HTML is exactly what the old path produced
        for h in [
            "<base href=\"http://evil/\"><p>hi</p>",
            "<meta http-equiv=\"refresh\" content=\"0;url=http://evil/\">x",
            "<form><input name=closest></form><img src=x name=URL>",
            "<link rel=\"dns-prefetch\" href=\"//track.example\">",
            "<img name=\"body\" src=\"x.png\">",
        ] {
            let m = html_msg(h);
            let prepared = prepare_message_body(&m);
            let (html, _) = body_text(&m);
            assert_eq!(prepared.sanitized.as_ref(), mailview::sanitize_mail_html_opts(&html, false), "{h}");
            assert!(prepared.html.is_some());
            assert!(!prepared.sanitized.to_ascii_lowercase().contains("<base") && !prepared.sanitized.to_ascii_lowercase().contains("http-equiv"), "{h}");
        }
    }

    #[test]
    fn prepare_detects_remote_images_and_runs_off_the_ui_thread() {
        // prepare_message_body is pure of any UI state: it runs on a worker thread and yields the
        // sanitised document, so the UI thread only wraps it
        let m = html_msg("<p>Hi <img src=\"http://example.com/x.png\"><base href=\"http://evil/\"></p>");
        let prepared = std::thread::spawn(move || prepare_message_body(&m)).join().unwrap();
        assert!(prepared.remote, "the remote image is detected");
        assert!(!prepared.sanitized.to_ascii_lowercase().contains("<base"), "{}", prepared.sanitized);
        assert!(prepared.sanitized.contains("http://example.com/x.png"), "the image src stays");
        // white space around the `=` is valid HTML: the image is remote all the same
        assert!(prepare_message_body(&html_msg("<p><img src = \"https://example.com/x.png\"></p>")).remote, "a spaced src");
    }

    #[test]
    fn a_remote_stylesheet_or_import_is_remote_content() {
        // the CSP blocks a remote stylesheet until remote content is allowed: without the banner
        // the mail stays unstyled and there is no way to load it
        let remote = |h: &str| prepare_message_body(&html_msg(h)).remote;
        for h in [
            "<link rel=\"stylesheet\" href=\"https://example.com/x.css\"><p>Hi</p>",
            "<LINK REL=StyleSheet HREF=//example.com/x.css><p>Hi</p>",
            "<link href = ' http://example.com/x.css' rel = \" stylesheet \"><p>Hi</p>",
            "<style>@import url(https://example.com/x.css);</style><p>Hi</p>",
            "<style>@import \"https://example.com/x.css\";</style><p>Hi</p>",
            "<style>@import 'http://example.com/x.css';</style><p>Hi</p>",
            "<style>@import url( 'https://example.com/x.css' );</style><p>Hi</p>",
        ] {
            assert!(remote(h), "{h}");
        }
        for h in [
            // dropped by the sanitiser: no content, no banner
            "<link rel=\"preconnect\" href=\"https://tracker.example/\"><p>Hi</p>",
            "<link rel=\"dns-prefetch\" href=\"//tracker.example\"><p>Hi</p>",
            // the sanitiser keeps only rel exactly "stylesheet": this one goes, so it is no content
            "<link rel=\"alternate stylesheet\" href=\"https://example.com/x.css\"><p>Hi</p>",
            // a local stylesheet is not remote
            "<link rel=stylesheet href=data:text/css,p{color:red}><p>Hi</p>",
            "<link rel=stylesheet href=\"cid:s.css\"><p>Hi</p>",
            // a local stylesheet and a web link in the text are not a remote stylesheet
            "<link rel=stylesheet href=s.css><p>See the stylesheet at <a href=\"https://example.com/x.css\">our site</a></p>",
        ] {
            assert!(!remote(h), "{h}");
        }
    }

    #[test]
    fn text_only_message_prepares_an_empty_sanitized_html() {
        let m = json!({"textBody": [{"partId": "2", "type": "text/plain"}], "bodyValues": {"2": {"value": "just text"}}, "keywords": {}});
        let prepared = prepare_message_body(&m);
        assert_eq!(prepared.html, None);
        assert_eq!(prepared.text.as_ref(), "just text");
        assert!(!prepared.remote);
        assert_eq!(prepared.sanitized.as_ref(), "");
    }

    #[test]
    fn a_reported_message_is_sanitised_again_with_its_links_off() {
        // the cached copy is sanitised with links on (the usual case); a message reported as
        // phishing is sanitised again at render with its links off, as before
        let m = html_msg("<p><a href=\"http://example.com/\">x</a></p>");
        let prepared = prepare_message_body(&m);
        assert!(prepared.sanitized.contains("href=\"http://example.com/\""), "{}", prepared.sanitized);
        let off = mailview::sanitize_mail_html_opts(prepared.html.as_deref().unwrap_or_default(), true);
        assert!(!off.contains("http://example.com/"), "{}", off);
    }

    fn prepared(body: &str) -> Prepared {
        Prepared { html: Some(body.into()), text: "x".into(), remote: false, sanitized: mailview::sanitize_mail_html_opts(body, false).into() }
    }

    #[test]
    fn cached_open_reuses_the_body_buffers() {
        let cached = prepared("<p>cached</p>");
        let cur = current_for(cached.clone(), false, false);
        assert!(std::ptr::eq(cached.html.as_deref().unwrap(), cur.html.as_deref().unwrap()));
        let shown = shown_body(&cur, false);
        assert_eq!(cached.sanitized.as_ptr(), shown.as_ptr());
        assert_eq!(cached.text.as_ptr(), cur.text.as_ptr());
        let blocked = current_for(cached.clone(), false, true);
        assert!(blocked.sanitized.is_none());
    }

    #[test]
    fn a_reported_message_drops_the_prepared_links_on_copy() {
        // the real reader paths (msgload's present and reader's show_message_body both build the
        // body state with current_for) must not keep the links-on copy of a reported message,
        // and the page must get the links-off body
        let link = "<p><a href=\"http://example.com/\">x</a></p>";
        let off = current_for(prepared(link), true, true);
        assert!(off.sanitized.is_none(), "the cached links-on copy is dropped");
        assert!(!shown_body(&off, false).contains("http://example.com/"), "{}", shown_body(&off, false));
        // the ordinary case keeps it: nothing is sanitised again at render
        let on = current_for(prepared(link), true, false);
        assert!(on.sanitized.as_deref().is_some_and(|s| s.contains("http://example.com/")));
        assert!(shown_body(&on, false).contains("http://example.com/"));
        // a text-only message has no HTML to sanitise either way
        let text = current_for(Prepared { html: None, text: "just text".into(), remote: false, sanitized: "".into() }, false, false);
        assert_eq!(shown_body(&text, false), "<pre>just text</pre>");
    }

    #[test]
    fn a_reported_message_comes_back_from_its_source_with_its_links_off() {
        // the source view stashes the message's body; reporting the message while its source is
        // shown must not bring the body back with its links working
        let link = "<p><a href=\"http://example.com/\">x</a></p>";
        let stash = || Some(current_for(prepared(link), true, false));
        let back = restore_stashed(stash(), false).unwrap();
        assert!(!back.links_off && back.sanitized.is_some());
        assert!(shown_body(&back, false).contains("http://example.com/"), "not reported: as it was");
        let back = restore_stashed(stash(), true).unwrap();
        assert!(back.links_off && back.sanitized.is_none(), "the links-on copy goes");
        assert!(!shown_body(&back, false).contains("http://example.com/"), "{}", shown_body(&back, false));
        assert!(restore_stashed(None, true).is_none(), "nothing stashed, nothing put back");
    }

    #[test]
    fn the_links_switch_follows_the_open_message() {
        let _g = mailview::LINKS_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let link = "<p><a href=\"http://example.com/\">x</a></p>";
        set_current(Some(current_for(prepared(link), false, true)), None);
        assert!(mailview::links_off());
        // the next message is text only and not reported: no page is built, the switch must still drop
        set_current(Some(current_for(Prepared { html: None, text: "t".into(), remote: false, sanitized: "".into() }, false, false)), None);
        assert!(!mailview::links_off());
        set_current(Some(current_for(prepared(link), false, true)), None);
        set_current(None, None);
        assert!(!mailview::links_off(), "closing the reader turns it off");
    }

    #[test]
    fn plain_view_reads_the_raw_html_when_the_sanitiser_gives_up() {
        // a body the sanitiser gives up on comes back as its whole escaped source in <pre>
        // (mailview::sanitize_mail_html_opts); the plain text view shows the message's text,
        // not that source
        let raw = "<p>Hi <b>there</b></p>";
        let gave_up = format!("<pre>{}</pre>", esc(raw));
        let cur = Current { html: Some(raw.into()), text: "".into(), remote: false, allow: false, links_off: false, sanitized: Some(gave_up.into()) };
        assert_eq!(shown_body(&cur, true), "<pre>Hi there</pre>");
        // with a text part, that is what plain view shows
        let cur = Current { text: "Hi there".into(), ..cur };
        assert_eq!(shown_body(&cur, true), "<pre>Hi there</pre>");
    }
}

/// The open message's body, kept so it can be re-rendered (mode change, resize, "Load images").
struct Current {
    /// The raw (cid-inlined) HTML, or `None` for a text-only message.
    html: Option<Arc<str>>,
    text: Arc<str>,
    remote: bool,
    allow: bool,
    /// Reported as phishing (`$phishing`): its links are turned off.
    links_off: bool,
    /// `html` sanitised (links on), built on the fetch thread; `None` when it must be sanitised
    /// again now (the message is reported as phishing).
    sanitized: Option<Arc<str>>,
}

thread_local! {
    static CUR: std::cell::RefCell<Option<Current>> = const { std::cell::RefCell::new(None) };
}

/// The reader's body state for a message prepared on the fetch thread. The prepared sanitised
/// copy is used as it is; a message reported as phishing (`links_off`) drops it, so the body is
/// sanitised again at render with its links off, as before.
pub(crate) fn current_for(prepared: Prepared, allow: bool, links_off: bool) -> Current {
    let has_html = prepared.html.is_some();
    Current {
        html: prepared.html,
        text: prepared.text,
        remote: prepared.remote,
        allow,
        links_off,
        sanitized: if links_off { None } else { has_html.then_some(prepared.sanitized) },
    }
}

/// The message on screen was reported as phishing: its links go off, and so does the sanitised
/// copy made with them on (it is made again at render).
pub(crate) fn drop_links(cur: &mut Current) {
    cur.links_off = true;
    cur.sanitized = None;
}

/// A body put back as it was stashed (the source view closing): a message reported as phishing
/// meanwhile comes back with its links off, not with the copy it had when it was stashed.
pub(crate) fn restore_stashed(stash: Option<Current>, links_off: bool) -> Option<Current> {
    stash.map(|mut cur| { if links_off { drop_links(&mut cur); } cur })
}

/// The body the page shows. The HTML is the copy sanitised on the fetch thread; a message
/// reported as phishing is sanitised again here, so its links lose their address (that state
/// can arrive after it opened). In plain text view: the message's text part, else the text of
/// the raw HTML — never of the sanitised copy, which for a body the sanitiser gives up on is
/// that body's escaped source (`mailview::sanitize_mail_html_opts`).
pub(crate) fn shown_body(cur: &Current, plain_view: bool) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    let Some(raw) = cur.html.as_deref() else { return Cow::Owned(format!("<pre>{}</pre>", esc(&cur.text))); };
    if !plain_view {
        if let Some(body) = cur.sanitized.as_deref() {
            return ui::reader_pane::fold_html(body);
        }
        // A phishing report discarded the cached links-on copy.
        let body = mailview::sanitize_mail_html_opts(raw, cur.links_off);
        return Cow::Owned(ui::reader_pane::fold_html(&body).into_owned());
    }
    let text = if cur.text.trim().is_empty() { Cow::Owned(html_to_text(raw)) } else { Cow::Borrowed(cur.text.as_ref()) };
    Cow::Owned(format!("<pre>{}</pre>", esc(&text)))
}

/// A message body prepared once, on the fetch thread: the HTML and text parts joined once and
/// the HTML sanitised (links on; a message reported as phishing is sanitised again at render).
/// Kept in the body cache, so reopening a message skips the sanitisation — the expensive part of
/// the open path.
#[derive(Clone)]
pub(crate) struct Prepared {
    pub html: Option<Arc<str>>,
    pub text: Arc<str>,
    pub remote: bool,
    pub sanitized: Arc<str>,
}

/// Extract and sanitise a message's body once. Pure of any UI state (theme, settings, the
/// remote-content policy are applied when the page is wrapped), so it runs on the fetch thread
/// and its result is cacheable. `m` must already have its cid: images inlined.
pub(crate) fn prepare_message_body(m: &Value) -> Prepared {
    let (html, text) = body_text(m);
    let is_html = m["htmlBody"].as_array().map(|a| a.iter().any(|p| p["type"] == "text/html")).unwrap_or(false);
    // a draft's marks (the composer's own comments) are not part of what is shown
    let mut html = (is_html && !html.is_empty()).then(|| rte::html::without_marks(&html));
    let mut text = text;
    if m["_tnefBody"].is_object() && !tnef::has_real_html_body(m) {
        if let Some(body) = m["_tnefBody"]["html"].as_str() {
            html = Some(body.to_string());
            text = html_to_text(body);
        } else if let Some(body) = m["_tnefBody"]["text"].as_str() {
            html = None;
            text = body.to_string();
        }
    }
    let sanitized = html.as_deref().map(|h| mailview::sanitize_mail_html_opts(h, false)).unwrap_or_default();
    // decided on what the page will show: the sanitiser has taken the preconnect/prefetch links out
    let remote = html.is_some() && has_remote_images(&sanitized);
    Prepared { html: html.map(Arc::from), text: text.into(), remote, sanitized: sanitized.into() }
}

/// Whether a sanitised body refers to the web: an image, a poster, a remote stylesheet `<link>`
/// or an `@import`. Quotes and white space are taken out first, so `src = "http://..."` and
/// `@import "http://..."` count too.
fn has_remote_images(h: &str) -> bool {
    let l = h.to_lowercase().replace(['"', '\'', ' ', '\t', '\r', '\n', '\x0c'], "");
    ["src=http", "url(http", "background=http", "srcset=http", "poster=http", "src=//", "url(//", "@importhttp", "@import//"].iter().any(|p| l.contains(p))
        || mailview::has_remote_stylesheet(h)
}

/// Addresses treated as the user in the current mail view.
pub fn own_addresses() -> Vec<String> {
    match msgload::SHARED.with(|s| s.borrow().clone()) {
        Some(st) => my_addrs(&st),
        None => my_addrs_cached().into_iter().chain(other_addresses::for_login(&mail::view_login())).collect(),
    }
}

/// Identity addresses and the login, for choosing the composer’s sender.
pub fn identity_addresses() -> Vec<String> {
    let shared = msgload::SHARED.with(|s| s.borrow().clone());
    addresses_and_login(shared.as_ref()).0
}

/// Whether the remote content of message `m` loads when it opens: policy `allow`, or a trusted
/// sender (Bulwark email-viewer.tsx:3129). A trusted From vouches only for a message that is not
/// forged (its auth results do not tie it to the From domain) and not in Junk (F38): a spoofed
/// "trusted" sender must not get its tracking pixels loaded. Policy `allow` still loads.
pub fn allow_remote(m: &Value) -> bool {
    remote_verdict(m, mail::in_junk(m), || reader::open_trust(m))
}

/// [`allow_remote`] for message `m` of list row `row`, read through `client` (None: the demo), before
/// it is the open message: its own account's authentication results, never the open message's
/// login's. The same verdict its open then gives.
pub fn allow_remote_for(m: &Value, row: &str, client: Option<&jmap::Client>) -> bool {
    remote_verdict(m, mail::in_junk_row(row, m), || client.map(|c| reader::trust_of(row, m, c)).unwrap_or_default())
}

fn remote_verdict(m: &Value, junk: bool, trust: impl FnOnce() -> auth::Trust) -> bool {
    let prefs = settings::snapshot();
    let from = m["from"][0]["email"].as_str().unwrap_or("");
    let policy = trust::policy(&prefs);
    if policy == trust::ContentPolicy::Allow { return true; }
    let trusted = trustbook::is_trusted(&prefs, from)
        && !junk && !trust::forged(&trust(), from);
    trust::loads_on_open(policy, trusted)
}

/// What the "remote images blocked" banner offers for the open message.
pub(crate) fn images_offers() -> trust::Offers {
    let prefs = settings::snapshot();
    let (from, forged) = CUR_MSG.with(|x| x.borrow().as_ref().map(|(m, _)| {
        let from = m["from"][0]["email"].as_str().unwrap_or("").to_string();
        let forged = trust::forged(&reader::open_trust(m), &from);
        (from, forged)
    }).unwrap_or_default());
    trust::offers(trust::policy(&prefs), &from, trustbook::is_trusted(&prefs, &from), forged)
}

/// The policy or the trusted list changed: decide again whether the open message's remote
/// content loads. True when the page must be drawn again.
pub(crate) fn redecide_remote() -> bool {
    let Some(m) = CUR_MSG.with(|x| x.borrow().as_ref().map(|(m, _)| m.clone())) else { return false };
    let decided = allow_remote(&m);
    // under Ask a one-off "Load images" grant for this message stays
    let ask = trust::policy(&settings::snapshot()) == trust::ContentPolicy::Ask;
    CUR.with(|c| c.borrow_mut().as_mut().is_some_and(|c| { let was = c.allow; c.allow = decided || (ask && was); c.remote && was != c.allow }))
}

/// The reader (U5, src/ui/window/reading.rs) shows message `m`: its body state (None: nothing
/// open) and the message with its listed attachments, for the page, the remote-content offers and
/// the local patches (`mail::patch_local`).
pub(crate) fn set_current(cur: Option<Current>, msg: Option<(Arc<Value>, Vec<Value>)>) {
    // the click-time link switch follows the message shown: never the one before (also when this one has no HTML page)
    mailview::set_links_off(cur.as_ref().is_some_and(|c| c.links_off));
    CUR.with(|c| *c.borrow_mut() = cur);
    CUR_MSG.with(|c| *c.borrow_mut() = msg);
}

/// "Show images" for the open message: its remote content loads. True when the page must be
/// shown again (it had remote content that was blocked).
pub(crate) fn allow_images_now() -> bool {
    CUR.with(|c| c.borrow_mut().as_mut().is_some_and(|c| { let was = c.allow; c.allow = true; c.remote && !was }))
}

/// The open body: (it is HTML, it has remote content, the remote content loads, its links are off).
pub(crate) fn current_state() -> Option<(bool, bool, bool, bool)> {
    CUR.with(|c| c.borrow().as_ref().map(|c| (c.html.is_some(), c.remote, c.allow, c.links_off)))
}

/// The open message's reader page: the document, whether it carries our script, and its colour.
pub(crate) fn current_page(prefs: &settings::Snapshot, flip: bool) -> Option<(String, bool, String)> {
    let a = a11y::A11y::from(prefs, a11y::System::detect());
    CUR.with(|c| {
        let c = c.borrow();
        let cur = c.as_ref()?;
        mailview::set_links_off(cur.links_off);
        Some(message_page(&shown_body(cur, a.plain_view), cur.allow, true, prefs, &a, flip))
    })
}

/// A conversation card's page (v29-thread): message `m` as the reader shows it, without making
/// it the open message. Its remote content loads by the policy and the sender (or `images`), its
/// links are off when it was reported as phishing. The document, whether it carries our script,
/// its colour, and whether remote content was there and blocked.
pub(crate) fn page_for(m: &Value, prepared: Prepared, images: bool, prefs: &settings::Snapshot, flip: bool) -> (String, bool, String, bool) {
    let a = a11y::A11y::from(prefs, a11y::System::detect());
    let links_off = ui::actions::links_off_at_open(m, false);
    let cur = current_for(prepared, images || allow_remote(m), links_off);
    let blocked = cur.remote && !cur.allow;
    // `page` reads the click-time link switch, which is the open message's: set for this page, put back
    let was = mailview::links_off();
    mailview::set_links_off(links_off);
    let (html, script, bg) = message_page(&shown_body(&cur, a.plain_view), cur.allow, true, prefs, &a, flip);
    mailview::set_links_off(was);
    (html, script, bg, blocked)
}

/// The reader's page for message `m` as opening it shows it (`carried`: its links stay on, see
/// `ui::actions::links_off_at_open`), made before it is the open message: the document, whether it
/// carries our script, its colour. The same as [`current_page`] gives once the message is open on
/// its own (not in a conversation); None for a message with no HTML.
pub(crate) fn page_for_open(m: &Value, prepared: Prepared, carried: bool, row: &str, client: Option<&jmap::Client>, prefs: &settings::Snapshot) -> Option<(String, bool, String, bool, bool)> {
    prepared.html.as_ref()?;
    let a = a11y::A11y::from(prefs, a11y::System::detect());
    let links_off = ui::actions::links_off_at_open(m, carried);
    let allow = allow_remote_for(m, row, client);
    let cur = current_for(prepared, allow, links_off);
    // `page` reads the click-time link switch and the conversation's card colour, which are the
    // message on screen's: set for this page, put back
    let was = mailview::links_off();
    mailview::set_links_off(links_off);
    let (html, script, bg) = mailview::with_conv_bg(None, || page(&shown_body(&cur, a.plain_view), cur.allow, true, prefs, &a));
    mailview::set_links_off(was);
    Some((html, script, bg, allow, links_off))
}

/// Whether a mail paints a background of its own (then it keeps the white it was made on): on the
/// body or html, or a white or near-white one on any element (Outlook signatures and blocks are
/// made on white; on the reader's cream they would show as white boxes).
///
/// Only the mail's CSS and colour attributes count: the declarations in `style` attributes and
/// in `<style>` rules, and `bgcolor` (and, on the body or html, `background`) attributes. Text,
/// comments and every other attribute's value (`title`, `alt`, `data-*`, a link's address) are
/// not looked at. One forward pass (`css_scan`): linear, and every offset sliced at is an ASCII
/// delimiter's, so a char boundary.
fn html_sets_background(h: &str) -> bool {
    let l = h.to_ascii_lowercase();
    let mut found = false;
    css_scan(&l, |what| {
        found = match what {
            // the page's own: any background on the body or html tag, or in a rule for body,
            // html, :root or everything (a picture's or a coloured box's background is the
            // message's box on the reader's page colour)
            Css::Attr { tag: "body" | "html", name: "bgcolor" | "background", .. } => true,
            // (a transparent one paints nothing: the mail sits on the reader's page colour)
            Css::Decl { tag: Some("body" | "html"), prop, value, .. } if prop.starts_with("background") => background_paints(value),
            Css::Decl { tag: None, page_rule: true, prop, value } if prop.starts_with("background") => background_paints(value),
            // a white box anywhere: `background` / `background-color` (not `background-image`)
            Css::Decl { prop: "background" | "background-color", value, .. } => value_has_white(value, false),
            Css::Attr { name: "bgcolor", value, .. } => value_has_white(value.trim(), true),
            _ => false,
        };
        found
    });
    found
}

/// A rule's selector for the page itself: one selector of its list is made of the elements
/// body, html, :root or everything (`*`) only, each alone or with classes, ids, attributes or
/// pseudo-classes on that same element (`body.x`, `html[lang]`), joined by combinators or not
/// (`html body`, `:root > body`). Any other element, a class alone or a pseudo-element makes it
/// another box's rule (`body .x`, `td.body`, `body::before`). One of the list is enough:
/// `body, .wrap` is the page's too.
fn page_selector(selector: &str) -> bool {
    // one compound: the element's name ends after it (`bodyx` is another element)
    let page = |c: &str| ["body", "html", ":root", "*"].into_iter().find_map(|e| c.strip_prefix(e))
        .is_some_and(|r| !r.starts_with(|c: char| c.is_alphanumeric() || c == '-' || c == '_'));
    selector.split(',').any(|s| {
        // the compounds, cut at the combinators outside brackets and parentheses (a comment
        // is a space)
        let b = s.as_bytes();
        let (mut depth, mut start, mut any, mut i) = (0i32, 0, false, 0);
        while i <= b.len() {
            let c = b.get(i).copied();
            let past = if c == Some(b'/') { css_skip(s, i) } else { i };
            match c {
                Some(b'[' | b'(') => depth += 1,
                Some(b']' | b')') => depth -= 1,
                _ => {}
            }
            let top = depth <= 0;
            if top && b[i..].starts_with(b"::") { return false; }
            if past > i || c.is_none_or(|c| top && (c.is_ascii_whitespace() || matches!(c, b'>' | b'+' | b'~'))) {
                if i > start {
                    if !page(&s[start..i]) { return false; }
                    any = true;
                }
                start = past.max(i + 1);
                i = start;
                continue;
            }
            i += 1;
        }
        any
    })
}

/// A white colour value (`white`, `#fff`, `#fefefe`, `rgb(255,255,255)`; every channel >= 0xF5,
/// opaque). `bare_hex`: a `bgcolor` attribute may leave out the `#`.
fn is_near_white(t: &str, bare_hex: bool) -> bool {
    let t = t.trim().trim_end_matches("!important").trim();
    if matches!(t, "white" | "whitesmoke" | "snow" | "ivory" | "ghostwhite" | "floralwhite" | "mintcream" | "seashell") { return true; }
    let hex = t.strip_prefix('#').or_else(|| bare_hex.then_some(t).filter(|h| matches!(h.len(), 3 | 6)));
    if let Some(h) = hex {
        if !h.bytes().all(|b| b.is_ascii_hexdigit()) { return false; }
        let b = h.as_bytes();
        return match h.len() {
            3 | 4 => b.iter().all(|&c| c == b'f'),
            6 | 8 => (0..h.len() / 2).all(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).is_ok_and(|v| v >= if i == 3 { 0xFA } else { 0xF5 })),
            _ => false,
        };
    }
    if let Some(r) = t.strip_prefix("rgb(").or_else(|| t.strip_prefix("rgba(")) {
        let inner = r.split(')').next().unwrap_or("");
        let ch: Vec<f32> = inner.split(|c: char| c == ',' || c == '/' || c.is_whitespace()).filter(|x| !x.is_empty()).enumerate().map(|(n, x)| match x.strip_suffix('%') {
            Some(p) => p.parse::<f32>().map_or(-1.0, |v| if n == 3 { v / 100.0 } else { v * 2.55 }),
            None => x.parse().unwrap_or(-1.0),
        }).collect();
        return ch.len() >= 3 && ch[..3].iter().all(|&v| v >= 245.0) && ch.get(3).is_none_or(|&a| a >= 0.98);
    }
    false
}

/// A CSS value's space-separated parts, a function's parentheses kept whole (`rgb(0 0 0 / 0)`).
fn css_tokens(v: &str) -> Vec<&str> {
    let (mut depth, mut start) = (0i32, 0);
    let mut toks = Vec::new();
    for (i, c) in v.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            c if c.is_whitespace() && depth <= 0 => { if i > start { toks.push(&v[start..i]); } start = i + c.len_utf8(); }
            _ => {}
        }
    }
    if start < v.len() { toks.push(&v[start..]); }
    toks
}

/// Whether a background value (a colour or a shorthand such as `#fff url(x) no-repeat`) has a white colour in it.
fn value_has_white(v: &str, bare_hex: bool) -> bool {
    css_tokens(v).iter().any(|t| is_near_white(t, bare_hex))
}

/// Whether a body/html/page-rule background value (lower case) paints anything: one made only of
/// `transparent`, `none`, a global keyword or a colour with a zero alpha (`rgba(0,0,0,0)`,
/// `rgb(0 0 0 / 0%)`, `#0000`, `#00000000`) paints nothing and the reader's page colour shows.
/// Anything else (an opaque colour, a picture, a position) paints, as before.
fn background_paints(v: &str) -> bool {
    let v = v.trim().trim_end_matches("!important").trim();
    let clear = |t: &str| {
        if matches!(t, "transparent" | "none" | "initial" | "inherit" | "unset" | "revert" | "revert-layer") { return true; }
        if let Some(h) = t.strip_prefix('#') {
            return h.bytes().all(|b| b.is_ascii_hexdigit()) && match h.len() { 4 => h.ends_with('0'), 8 => h.ends_with("00"), _ => false };
        }
        let Some(inner) = ["rgba(", "rgb(", "hsla(", "hsl("].iter().find_map(|f| t.strip_prefix(f)).and_then(|r| r.strip_suffix(')')) else { return false };
        let parts: Vec<&str> = inner.split(|c: char| c == ',' || c == '/' || c.is_whitespace()).filter(|x| !x.is_empty()).collect();
        parts.len() == 4 && parts[3].strip_suffix('%').unwrap_or(parts[3]).parse::<f32>().is_ok_and(|a| a == 0.0)
    };
    let toks = css_tokens(v);
    toks.is_empty() || !toks.iter().all(|t| clear(t))
}

/// What [`css_scan`] finds in lower-case HTML.
#[derive(Debug)]
enum Css<'a> {
    /// An attribute of a tag (`tag` its name): `name="value"` (quoted or not; empty without `=`).
    Attr { tag: &'a str, name: &'a str, value: &'a str },
    /// A CSS declaration `prop: value`: in a tag's `style` attribute (`tag`), or in a `<style>`
    /// rule (`tag` None; `page_rule`: the rule's selector is the page's own, [`page_selector`],
    /// judged once per rule so a long selector with many declarations stays linear).
    Decl { tag: Option<&'a str>, page_rule: bool, prop: &'a str, value: &'a str },
}

/// One forward pass over lower-case HTML: each tag's attributes and each CSS declaration (of a
/// `style` attribute or a `<style>` element's rules), in order, to `seen` until it answers true.
/// Comments are skipped; inside `<style>` the text is CSS to `</style` (a comment's `<!--` and
/// `-->` there are how Word and Outlook wrap their rules: those rules count).
fn css_scan<'a>(l: &'a str, mut seen: impl FnMut(Css<'a>) -> bool) {
    let b = l.as_bytes();
    let n = b.len();
    let ws = |c: u8| c.is_ascii_whitespace();
    let mut i = 0;
    while i < n {
        let Some(lt) = l[i..].find('<').map(|k| i + k) else { return };
        i = lt + 1;
        if b[i..].starts_with(b"!--") {
            i = l[i + 3..].find("-->").map_or(n, |e| i + 3 + e + 3);
            continue;
        }
        let closing = b.get(i) == Some(&b'/');
        let name_at = i + usize::from(closing);
        if !b.get(name_at).is_some_and(u8::is_ascii_alphabetic) {
            // `<!doctype …>`, `<?xml …>`, `</ >`: to its end; a `<` of the text (`a < b`): text
            if matches!(b.get(i), Some(b'!' | b'?' | b'/')) { i = l[i..].find('>').map_or(n, |e| i + e + 1); }
            continue;
        }
        let mut j = name_at;
        while j < n && !ws(b[j]) && b[j] != b'>' && b[j] != b'/' { j += 1; }
        let tag = &l[name_at..j];
        // the attributes, to the tag's `>`
        loop {
            while j < n && (ws(b[j]) || b[j] == b'/') { j += 1; }
            if j >= n { return; }
            if b[j] == b'>' { j += 1; break; }
            let a = j;
            while j < n && !ws(b[j]) && !matches!(b[j], b'>' | b'/' | b'=') { j += 1; }
            // a lone `=` (`<td =x>`): taken as a name's first character, as browsers do
            if j == a { j += 1; }
            let name = &l[a..j];
            let mut k = j;
            while k < n && ws(b[k]) { k += 1; }
            let mut value = "";
            if b.get(k) == Some(&b'=') {
                k += 1;
                while k < n && ws(b[k]) { k += 1; }
                match b.get(k) {
                    Some(&q @ (b'"' | b'\'')) => {
                        let e = l[k + 1..].find(q as char).map_or(n, |e| k + 1 + e);
                        value = &l[k + 1..e];
                        k = (e + 1).min(n);
                    }
                    _ => {
                        let s = k;
                        while k < n && !ws(b[k]) && b[k] != b'>' { k += 1; }
                        value = &l[s..k];
                    }
                }
                j = k;
            }
            if closing { continue; }
            if seen(Css::Attr { tag, name, value }) { return; }
            if name == "style" && css_declarations(value, |prop, v| seen(Css::Decl { tag: Some(tag), page_rule: false, prop, value: v })) { return; }
        }
        if tag == "style" && !closing {
            let end = l[j..].find("</style").map_or(n, |e| j + e);
            if css_rules(&l[j..end], &mut seen) { return; }
            i = end;
        } else {
            i = j;
        }
    }
}

/// Past a CSS comment or quoted string (`\` escapes) that starts at `i`, or `i` itself when none
/// does. One not closed runs to the end of `css`; a string also ends at a line break, as CSS has
/// it. Always an ASCII byte's offset or the end, so a char boundary.
fn css_skip(css: &str, i: usize) -> usize {
    let b = css.as_bytes();
    match b.get(i) {
        Some(b'/') if b.get(i + 1) == Some(&b'*') => css[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2),
        Some(&q @ (b'"' | b'\'')) => {
            let mut k = i + 1;
            while k < b.len() {
                match b[k] {
                    b'\\' => k += 2,
                    b'\n' | b'\r' | b'\x0c' => return k,
                    c if c == q => return k + 1,
                    _ => k += 1,
                }
            }
            b.len()
        }
        _ => i,
    }
}

/// The rules of a stylesheet: each block's declarations with the selector before its `{` (an
/// `@media` block's rules each with their own). Braces in comments and strings are none (one
/// pass, `css_skip`). True when `seen` answered true.
fn css_rules<'a>(css: &'a str, seen: &mut impl FnMut(Css<'a>) -> bool) -> bool {
    // the open rule: whether its selector is the page's own (None: no rule open); `blank`: only
    // white space since `start`, so a comment or a `<!--` / `-->` there is no part of a selector
    let b = css.as_bytes();
    let (mut start, mut rule, mut blank, mut i) = (0, None, true, 0);
    while i < b.len() {
        let next = css_skip(css, i);
        if next > i {
            if blank && b[i] == b'/' { start = next; } else { blank = false; }
            i = next;
            continue;
        }
        match b[i] {
            b'{' => { rule = Some(page_selector(&css[start..i])); start = i + 1; blank = true; }
            // a statement outside a rule (`@import …;`, `@charset …;`, a stray `;`) ends there
            b';' if rule.is_none() => { start = i + 1; blank = true; }
            b'}' => {
                if let Some(page_rule) = rule.take() {
                    if css_declarations(&css[start..i], |prop, value| seen(Css::Decl { tag: None, page_rule, prop, value })) { return true; }
                }
                start = i + 1;
                blank = true;
            }
            _ if blank && (b[i..].starts_with(b"<!--") || b[i..].starts_with(b"-->")) => {
                i += if b[i] == b'<' { 4 } else { 3 };
                start = i;
                continue;
            }
            c => if !c.is_ascii_whitespace() { blank = false; },
        }
        i += 1;
    }
    false
}

/// The declarations of a CSS block (`prop: value; …`, a `;` in parentheses, a comment or a
/// string kept in its value; a comment before a property is none of it), properties trimmed.
/// True when `seen` answered true.
fn css_declarations<'a>(css: &'a str, mut seen: impl FnMut(&'a str, &'a str) -> bool) -> bool {
    let (mut depth, mut start, mut blank, mut i) = (0i32, 0, true, 0);
    let b = css.as_bytes();
    while i <= b.len() {
        let next = css_skip(css, i);
        if next > i {
            if blank && b[i] == b'/' { start = next; } else { blank = false; }
            i = next;
            continue;
        }
        let end = match b.get(i) {
            Some(b'(') => { depth += 1; false }
            Some(b')') => { depth -= 1; false }
            Some(b';') => depth <= 0,
            Some(c) => { if !c.is_ascii_whitespace() { blank = false; } false }
            None => true,
        };
        i += 1;
        if !end { continue; }
        let decl = &css[start..i - 1];
        start = i;
        depth = 0;
        blank = true;
        if let Some((prop, value)) = decl.split_once(':') {
            if seen(prop.trim(), value) { return true; }
        }
    }
    false
}

/// HTML without colours, backgrounds or a stylesheet: simple prose (most personal mail).
fn html_uncolored(h: &str) -> bool {
    let l = h.to_ascii_lowercase();
    !["color", "background", "<style", "<font", "<svg", "<body"].iter().any(|k| l.contains(k))
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

thread_local! { static DARK: std::cell::Cell<bool> = const { std::cell::Cell::new(true) }; }

/// The app is drawn dark (UI thread).
pub fn is_dark() -> bool { DARK.with(|d| d.get()) }

/// Bulwark's Appearance > Light or dark: "light" | "dark" | "system" (the system's app theme).
pub fn theme_is_dark() -> bool {
    match settings::str_pref("theme", "dark").as_str() {
        // Warm and Cool are light schemes
        "light" | "warm" | "cool" => false,
        // Windows app theme or the XDG portal colour scheme (platform layer)
        "system" => platform::system_dark().unwrap_or(true),
        _ => true,
    }
}

/// Switch between dark and light (in memory; [`theme_is_dark`] reads the setting). True when it
/// changed: the open message's page is drawn again (plain text and the reader are themed).
pub fn set_dark(dark: bool) -> bool { DARK.with(|d| d.replace(dark)) != dark }

/// The reader page, whether it carries a script of ours (then, and only then, its frame may
/// run scripts: the CSP admits our scripts by their hashes) and the colour it paints (the shell,
/// the body area and the page agree on it, so nothing flashes as it is swapped in).
///
/// In the dark theme (unless "Always show emails in light mode"): plain text and HTML that sets
/// no colours of its own take the reader's colours; other HTML gets Bulwark's dark conversion
/// when `recolor` (dark_mail.rs, email_dark.js) and the accessibility colour override is off;
/// anything else is on white.
fn page(sanitized_body: &str, images: bool, recolor: bool, prefs: &settings::Snapshot, a: &a11y::A11y) -> (String, bool, String) {
    message_page(sanitized_body, images, recolor, prefs, a, false)
}

fn message_dark(dark: bool, always: bool, flip: bool) -> bool {
    dark && (always == flip)
}

#[test]
fn a_message_can_invert_either_reading_preference_only_in_dark_mode() {
    for always in [false, true] {
        assert_eq!(message_dark(true, always, false), !always);
        assert_eq!(message_dark(true, always, true), always);
        assert!(!message_dark(false, always, true));
        assert!(!message_dark(false, always, false));
    }
}

#[test]
fn temporary_message_colours_switch_the_scheme_and_script() {
    let was = is_dark();
    set_dark(true);
    for always in [false, true] {
        let prefs = Arc::new(serde_json::Map::from_iter([("emailAlwaysLightMode".into(), Value::Bool(always))]));
        let a = a11y::A11y::from(&prefs, a11y::System::default());
        for flip in [false, true] {
            let (html, script, _) = message_page("<p style='color:red'>x</p>", false, true, &prefs, &a, flip);
            assert_eq!(html.contains("data-scheme=\"dark\""), always == flip);
            assert_eq!(script, always == flip);
        }
        assert_eq!(settings::get_bool(&prefs, "emailAlwaysLightMode", false), always);
    }
    set_dark(was);
}

fn message_page(sanitized_body: &str, images: bool, recolor: bool, prefs: &settings::Snapshot, a: &a11y::A11y, flip: bool) -> (String, bool, String) {
    // no <base>, no meta refresh, no names that shadow `document` (mailview::sanitize_mail_html,
    // already applied on the fetch thread); in a message reported as phishing also no link
    // address (mailview::links_off), applied at render since that state can arrive later
    let links_off = mailview::links_off();
    // remote pictures that are blocked draw as quiet boxes, not the engine's broken-image glyph
    let placed = (!images).then(|| mailview::blocked_images(sanitized_body));
    let body: &str = placed.as_deref().unwrap_or(sanitized_body);
    let dark = message_dark(is_dark(), settings::get_bool(prefs, "emailAlwaysLightMode", false), flip);
    let plain = body.starts_with("<pre>");
    let themed = dark && (plain || html_uncolored(body));
    let recolor = recolor && dark && !themed && !a.override_active();
    let script = match (a.mail_script(), recolor) {
        (Some(s), true) => Some(format!("{s}\n{}", dark_mail::SCRIPT)),
        (None, true) => Some(dark_mail::SCRIPT.to_string()),
        (s, false) => s,
    };
    // the HTML parser turns CRLF into LF before the CSP hashes a script: hash (and send) it in that
    // form, or a script read from a CRLF checkout (include_str!) is blocked
    let script = script.map(|s| s.replace("\r\n", "\n").replace('\r', "\n"));
    let has_script = script.is_some();
    // the accessibility override paints its own page colour (a11y.rs); otherwise the page colour
    // of the theme the mail is shown in (a light mail in the dark app, "Always show emails in light
    // mode", takes the light one), white only under a light mail that brings its own background
    let bg: String = if dark && a.override_active() { "#0a0a0a".into() } else if themed { mailview::reader_bg() } else if recolor { mailview::reader_bg() } else if plain || !html_sets_background(body) { mailview::light_page() } else { "#ffffff".into() };
    // the mail's own scheme hooks (prefers-color-scheme, color-scheme, meta) follow the page it is
    // shown on, never the engine's or the OS's setting (dark_mail::resolve_color_scheme_media)
    // the scheme the page is drawn in: dark for the recoloured and themed pages and under the
    // accessibility override in the dark app (its page is #0a0a0a), else light
    let page_dark = themed || recolor || (dark && a.override_active());
    let scheme = if page_dark { "dark" } else { "light" };
    let pinned = dark_mail::resolve_color_scheme_media(body, page_dark);
    let body: &str = &pinned;
    let csp = csp_with(images, script.as_deref());
    // a link with no address (a reported message) reads as plain text, and says it is off
    let off_css = if links_off { "a:not([href]),area:not([href]){color:inherit!important;text-decoration:underline dotted!important;cursor:not-allowed!important}" } else { "" };
    let blocked_css = format!("{}{}", mailview::BLOCKED_IMG_CSS, mailview::BROKEN_IMG_CSS);
    // the quote fold's toggle CSS lives here, never in the body, so a folded reply is classed
    // (themed, full bleed) exactly as it would be unfolded (reader_pane::fold_html)
    let fold_css = ui::reader_pane::QUOTE_FOLD_CSS;
    let extra = format!("<style>{}{off_css}{blocked_css}{fold_css}</style>{}", a.mail_css(dark), script.map(|s| format!("<script>{s}</script>")).unwrap_or_default());
    let csp = format!("{csp}{extra}");
    // Bulwark plainTextFont: sans (default) or mono for text/plain bodies
    let pre_font = if settings::get_str(prefs, "plainTextFont", "sans") == "mono" { "ui-monospace,Consolas,'Cascadia Mono',monospace" } else { "inherit" };
    // Bulwark messageSpacing: auto drops the gutter for full-bleed HTML layouts, edge always, always never
    let full_bleed = || { let l = body.to_ascii_lowercase(); l.contains("<style") && (l.contains("width=\"100%\"") || l.contains("width:100%") || l.contains("width: 100%")) };
    let margin = match settings::get_str(prefs, "messageSpacing", "auto").as_str() {
        "edge" => 0,
        "always" => 16,
        _ => if !plain && full_bleed() { 0 } else { 16 },
    };
    // the page's own scrollbar looks like the window's (V6): thin, no arrows, the theme's thumb
    let bars = mailview::scrollbar_css(crate::DARK.with(|d| d.get()));
    if themed {
        // plain text, and HTML that sets no colours of its own, take the dark reader's colours
        return (format!("<!doctype html><html data-scheme=\"dark\"><head><meta charset=utf-8>{csp}<base target=_blank><style>:root{{color-scheme:dark}}html,body{{background:{bg};color:#d4d4d4}}body{{margin:{margin}px;font-family:'Segoe UI',system-ui,sans-serif;font-size:14px;word-wrap:break-word}}pre{{white-space:pre-wrap;font-family:{pre_font};margin:0}}a{{color:#f0577a}}img{{max-width:100%;height:auto}}{bars}</style></head><body>{body}</body></html>"), has_script, bg);
    }
    if recolor {
        // the mail's own dark styles follow the app's theme, not the OS (pinned above)
        // and the page is dark, so its scrollbar is too (dark_mail::css paints the canvas)
        return (format!("<!doctype html><html data-scheme=\"dark\" class=\"{}\" data-canvas=\"{}\" style=\"color-scheme:dark!important\"><head><meta charset=utf-8>{csp}<base target=_blank><style>body{{margin:{margin}px;font-family:'Segoe UI',system-ui,sans-serif;font-size:14px;word-wrap:break-word}}pre{{white-space:pre-wrap;font-family:{pre_font}}}img{{max-width:100%;height:auto}}{bars}{}</style></head><body>{body}</body></html>", dark_mail::PENDING_CLASS, bg, dark_mail::css_on(&bg)), has_script, bg);
    }
    // the page says which scheme it is: a mail's `color-scheme: light dark` must not decide the canvas
    (format!("<!doctype html><html data-scheme=\"{scheme}\" style=\"color-scheme:{scheme}!important\"><head><meta charset=utf-8><meta name=color-scheme content={scheme}>{csp}<base target=_blank><style>body{{margin:{margin}px;font-family:'Segoe UI',system-ui,sans-serif;font-size:14px;color:#111;background:{bg};word-wrap:break-word}}pre{{white-space:pre-wrap;font-family:{pre_font}}}img{{max-width:100%;height:auto}}{bars}</style></head><body>{body}</body></html>"), has_script, bg)
}

pub(crate) type Shared = Arc<Mutex<Option<Arc<jmap::Client>>>>;

pub fn account_data_dir() -> std::path::PathBuf { config_dir().join(fresh_start::DATA_DIR) }

pub fn login_data_dir(login: &str) -> Option<std::path::PathBuf> {
    login_store::valid_id(login).then(|| account_data_dir().join("local").join(login))
}

pub fn config_dir() -> std::path::PathBuf {
    platform::config_dir()
}

fn config_path() -> std::path::PathBuf {
    account_data_dir().join("login.txt")
}

pub fn html_to_text(h: &str) -> String {
    let mut out = String::new();
    let mut i = 0;
    let b = h.as_bytes();
    // ASCII case-insensitive on the bytes of `h` itself: lower-casing the text first can change its
    // length (`İ`), which made the positions point into the middle of a character
    let starts = |i: usize, pat: &str| b.get(i..i + pat.len()).is_some_and(|s| s.eq_ignore_ascii_case(pat.as_bytes()));
    while i < b.len() {
        if b[i] == b'<' {
            if starts(i, "<head") && b.get(i + 5).is_some_and(|c| *c == b'>' || c.is_ascii_whitespace()) {
                i = rte::html::past_head(h, rte::html::past_tag(h, i));
                continue;
            }
            for (open, close) in [("<style", "</style>"), ("<script", "</script>")] {
                if starts(i, open) {
                    if let Some(e) = (i..b.len()).find(|&j| starts(j, close)) { i = e; }
                }
            }
            if ["<br", "</p", "</div", "</tr", "<li", "</h"].iter().any(|t| starts(i, t)) { out.push('\n'); }
            match h[i..].find('>') { Some(e) => i += e + 1, None => break }
        } else {
            let next = h[i..].find('<').map(|e| i + e).unwrap_or(h.len());
            out.push_str(&h[i..next]);
            i = next;
        }
    }
    let out = rte::html::decode_entities(&out).replace('\u{a0}', " ");
    let mut res = String::new();
    let mut blank = 0;
    for l in out.lines().map(str::trim) {
        if l.is_empty() { blank += 1; if blank > 1 { continue; } } else { blank = 0; }
        res.push_str(l);
        res.push('\n');
    }
    res.trim().to_string()
}

/// One message of the open conversation's strip.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThreadLine {
    pub id: String,
    pub sender: String,
    pub date: String,
    pub preview: String,
    pub current: bool,
    pub unread: bool,
}

/// The open message's conversation (blocking), oldest first, and its thread id; nothing when
/// threading is turned off (Bulwark disableThreading).
pub(crate) fn thread_lines(c: &jmap::Client, id: &str) -> Option<(Option<String>, Vec<ThreadLine>)> {
    if settings::bool_pref("disableThreading", false) { return None; }
    let mut list = c.thread_emails(unified::real_id(id)).ok()?;
    list.sort_by_key(|m| m["receivedAt"].as_str().unwrap_or("").to_string());
    let tid = list.first().and_then(|m| m["threadId"].as_str().map(String::from));
    let rows = list.iter().map(|m| ThreadLine {
        id: unified::same_source(id, m["id"].as_str().unwrap_or("")),
        sender: mail::sender(m),
        date: mail::parse_time(&m["receivedAt"]).map(|t| cal_fmt::DateFmt::current().stamp(t.naive_local(), false, false)).unwrap_or_default(),
        preview: mail::clean_preview(m["preview"].as_str().unwrap_or("")),
        current: m["id"] == unified::real_id(id),
        unread: m["keywords"]["$seen"].as_bool() != Some(true),
    }).collect();
    Some((tid, rows))
}

thread_local! {
    /// Client of the account the open message belongs to (unified inbox) and of the open composer.
    static READER_CLIENT: std::cell::RefCell<Option<Arc<jmap::Client>>> = const { std::cell::RefCell::new(None) };
    static COMPOSE_CLIENT: std::cell::RefCell<Option<Arc<jmap::Client>>> = const { std::cell::RefCell::new(None) };
}

/// Login that owns a listed message: another account's client for unified-inbox rows, else the active one.
fn login_for(st: &Shared, id: &str) -> Option<Arc<jmap::Client>> {
    if let Some(o) = mail::owner(id) {
        if o != unified::active_user() { return unified::cached(&o); }
    }
    st.lock().unwrap().clone()
}

/// Client that reads a listed message: its login, addressing the shared/group account the
/// row came from (unified inbox) when there is one.
fn client_for(st: &Shared, id: &str) -> Option<Arc<jmap::Client>> {
    let c = login_for(st, id)?;
    Some(match mail::shared_account(id) { Some(a) => Arc::new(c.scoped(&a)), None => c })
}

/// The open message's client (falls back to the active one).
fn reader_client(st: &Shared) -> Option<Arc<jmap::Client>> {
    READER_CLIENT.with(|r| r.borrow().clone()).or_else(|| st.lock().unwrap().clone())
}

/// The composer's client (a reply from the unified inbox sends from that account).
fn compose_client(st: &Shared) -> Option<Arc<jmap::Client>> {
    COMPOSE_CLIENT.with(|r| r.borrow().clone()).or_else(|| st.lock().unwrap().clone())
}

/// Listed messages grouped for an action: one group per login and, for group inboxes, per shared
/// JMAP account (`None` login: the active one), so unified-inbox rows use their own client.
pub(crate) fn route_groups(ids: Vec<String>) -> Vec<((Option<String>, Option<String>), Vec<String>)> {
    let mut groups: Vec<((Option<String>, Option<String>), Vec<String>)> = vec![];
    for id in ids {
        let o = mail::owner(&id).filter(|o| *o != unified::active_user());
        let key = (o, mail::shared_account(&id));
        match groups.iter_mut().find(|g| g.0 == key) { Some(g) => g.1.push(id), None => groups.push((key, vec![id])) }
    }
    groups
}

/// A move to a folder of the active account: its own rows move directly; other accounts' rows
/// (and group inboxes) go to their own folder with the same role, else the same name (Bulwark
/// move targets, `unified::moveto_action`). Returns (own, other).
pub(crate) fn split_move(ids: Vec<String>) -> (Vec<String>, Vec<String>) {
    ids.into_iter().filter(|i| !i.is_empty())
        .partition(|i| mail::owner(i).is_none_or(|o| o == unified::active_user()) && mail::shared_account(i).is_none())
}

thread_local! { static MY_ADDRS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) }; }

/// The own addresses of a session that has no server identities (the demo: its accounts).
pub fn set_own_addresses(addrs: Vec<String>) { MY_ADDRS.with(|a| *a.borrow_mut() = addrs); }

/// The login's identities, read at sign-in and kept current by push (livesync): the own
/// addresses and the name on the mail screen.
/// Returns them in the order shown (the first names the user).
pub fn set_identities(c: &jmap::Client, list: &[Value]) -> Vec<Value> {
    let ids = identities::ordered_for_client(list, c);
    let addrs: Vec<String> = ids.iter().filter_map(|i| i["email"].as_str().map(String::from)).collect();
    MY_ADDRS.with(|a| *a.borrow_mut() = addrs);
    ids
}

/// The identities' addresses loaded at sign-in (UI thread).
pub fn my_addrs_cached() -> Vec<String> { MY_ADDRS.with(|a| a.borrow().clone()) }

fn addresses_and_login(shared: Option<&Shared>) -> (Vec<String>, String) {
    let mut addresses = my_addrs_cached();
    let active = shared.and_then(|st| st.lock().unwrap().as_ref().map(|c| (c.username.clone(), c.login_key().to_owned())));
    let login = if let Some((username, login)) = active {
        addresses.push(username);
        login
    } else { mail::view_login() };
    (addresses, login)
}

/// Login, identities and the login's other addresses, for "is this me" checks.
pub fn my_addrs(st: &Shared) -> Vec<String> {
    let (mut addresses, login) = addresses_and_login(Some(st));
    addresses.extend(other_addresses::for_login(&login));
    addresses
}

thread_local! {
    /// The open message and its listed attachments.
    static CUR_MSG: std::cell::RefCell<Option<(Arc<Value>, Vec<Value>)>> = const { std::cell::RefCell::new(None) };
}

fn sanitize_name(n: &str) -> String { attachments::safe_file_name(n) }

pub fn human_size(n: u64) -> String {
    if n >= 1_000_000 { format!("{:.1} MB", n as f64 / 1e6) } else if n >= 1000 { format!("{} KB", n / 1000) } else { format!("{n} B") }
}

/// Replace cid: references in the HTML body with data: URIs of the inline parts.
fn inline_cid_images(c: &jmap::Client, m: &mut Value) {
    use base64::Engine;
    let _mode = compose::RichEditorScope::for_mode(compose::configured_editor_mode());
    let parts: Vec<Value> = inline_raster_candidates(m).cloned().collect();
    if parts.is_empty() { return; }
    let Some(html_parts) = m["htmlBody"].as_array().cloned() else { return };
    for hp in html_parts {
        let Some(pid) = hp["partId"].as_str() else { continue };
        let Some(mut html) = m["bodyValues"][pid]["value"].as_str().map(String::from) else { continue };
        let refs = rte::html::cid_references(&html);
        if refs.is_empty() { continue; }
        // keep the cid: original: a reply/forward quotes it and sends the parts inline again
        m["__cidBodyValues"][pid] = json!(html.clone());
        for p in &parts {
            let cid = rte::html::content_id(p["cid"].as_str().unwrap_or(""));
            if !refs.iter().any(|r| r == cid) { continue; }
            let (blob, mime) = (p["blobId"].as_str().unwrap_or(""), p["type"].as_str().unwrap_or("image/png"));
            if p["size"].as_u64().unwrap_or(0) > 5_000_000 { continue; }
            if let Ok(bytes) = c.download(blob, p["name"].as_str().unwrap_or("image"), mime) {
                let mime = if mime.eq_ignore_ascii_case("application/octet-stream") {
                    let Some(sniffed) = compose::raster_mime(&bytes) else { continue };
                    m["__cidImageMime"][cid] = json!(sniffed);
                    sniffed
                } else { mime };
                let uri = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
                html = rte::html::replace_cid(&html, cid, &uri);
            }
        }
        m["bodyValues"][pid]["value"] = json!(html);
    }
}

fn inline_raster_candidates(m: &Value) -> impl Iterator<Item = &Value> {
    m["attachments"].as_array().into_iter().flatten().filter(|a| {
        a["cid"].is_string() && a["type"].as_str().is_some_and(|t| t.starts_with("image/")
            || t.eq_ignore_ascii_case("application/octet-stream"))
    })
}

#[test]
fn reader_replaces_an_apostrophe_cid_for_an_octet_stream_image() {
    let _rich = compose::RichEditorScope::enabled();
    let source = r#"<img src="CiD:team&#39;s-chart@example.test"><p>cid:team's-chart@example.test</p>"#;
    let message = json!({"attachments":[
        {"cid":"<team's-chart@example.test>","blobId":"chart","type":"application/octet-stream"}
    ]});
    let references = rte::html::cid_references(source);
    let part = inline_raster_candidates(&message).find(|a| {
        let cid = rte::html::content_id(a["cid"].as_str().unwrap());
        references.iter().any(|id| id == cid)
    }).unwrap();
    assert_eq!(part["blobId"], "chart");
    let cid = rte::html::content_id(part["cid"].as_str().unwrap());
    let replaced = rte::html::replace_cid(source, cid, "data:image/png;base64,AA==");
    assert_eq!(replaced, r#"<img src="data:image/png;base64,AA=="><p>cid:team's-chart@example.test</p>"#);
}

#[test]
fn reader_rewrites_cids_in_srcset_and_in_the_stylesheet_in_head() {
    let _rich = compose::RichEditorScope::enabled();
    let source = r#"<html><head><style>.logo{background:url(CID:logo%2Fsmall)}</style></head><body><img srcset="cid:logo%2Fsmall 1x, CID:logo%2Fbig 2x"></body></html>"#;
    assert_eq!(rte::html::cid_references(source), ["logo/small", "logo/small", "logo/big"]);
    let small = rte::html::replace_cid(source, "logo/small", "data:image/png;base64,AA==");
    let both = rte::html::replace_cid(&small, "logo/big", "data:image/png;base64,BB==");
    assert!(both.contains(r#"background:url("data:image/png;base64,AA==")"#));
    assert!(both.contains(r#"srcset="data:image/png;base64,AA== 1x, data:image/png;base64,BB== 2x""#));
}

fn parse_time(v: &Value) -> Option<DateTime<Local>> {
    DateTime::parse_from_rfc3339(v.as_str()?).ok().map(|d| d.with_timezone(&Local))
}

fn body_text(m: &Value) -> (String, String) {
    let collect = |key: &str| -> String {
        m[key].as_array().map(|parts| {
            parts.iter().filter_map(|p| {
                let pid = p["partId"].as_str()?;
                m["bodyValues"][pid]["value"].as_str().map(|s| s.to_string())
            }).collect::<Vec<_>>().join("\n")
        }).unwrap_or_default()
    };
    let html = collect("htmlBody");
    let text = collect("textBody");
    (html, text)
}

#[allow(dead_code)]
fn body_html(m: &Value) -> String {
    let (html, text) = body_text(m);
    let is_html = m["htmlBody"].as_array().map(|a| a.iter().any(|p| p["type"] == "text/html")).unwrap_or(false);
    if is_html && !html.is_empty() { html } else { format!("<pre>{}</pre>", esc(&text)) }
}

/// The list query for a folder and/or a search: a search in All inboxes stays within the merged
/// inboxes (Bulwark searchUnifiedEmails); the Scheduled view lists held sends.
pub(crate) fn folder_filter_for(mailbox: Option<String>, text: Option<String>) -> Value {
    if let Some(m) = mailbox.as_deref().filter(|id| unified::parse_row(id).is_some_and(|(_, a, _)| a.is_some())) {
        return mail::folder_filter(m, text.as_deref());
    }
    match (mailbox, text) {
        (Some(m), t) if unified::is_folder(&m) || shared_mail::is_shared(&m) => mail::folder_filter(&m, t.as_deref()),
        (m, Some(t)) => search_filter(m.as_deref(), &t, &settings::str_pref("searchDefaultScope", "all")),
        (Some(m), None) if m == "__scheduled" => json!({"scheduled": true}),
        (Some(m), None) if m == mail::STARRED => mail::folder_filter(&m, None),
        (Some(m), None) => json!({"inMailbox": m}),
        _ => json!({}),
    }
}

/// The filter of a search kept across a folder switch: it runs in the folder opened whatever the
/// default scope is (that one is for new searches); All inboxes keeps its merged inboxes.
pub(crate) fn folder_search_filter(mailbox: Option<String>, text: Option<String>) -> Value {
    match (mailbox, text) {
        (Some(m), Some(t)) if unified::is_folder(&m) || shared_mail::is_shared(&m) => mail::folder_filter(&m, Some(&t)),
        (m, Some(t)) => search_filter(m.as_deref(), &t, "folder"),
        (m, None) => folder_filter_for(m, None),
    }
}

/// The filter of a typed search (Settings > Message list > Search in): "folder" looks in the open
/// folder (all of them when none is open), anything else in every folder except Spam and Trash;
/// an `in:` operator in the query always names its folder.
fn search_filter(folder: Option<&str>, text: &str, scope: &str) -> Value {
    if scope == "folder" {
        return match folder {
            Some(f) if f != "__scheduled" => mail::folder_filter(f, Some(text)),
            _ => gsearch::mailbox_search_filter(text, None, mail::role_id),
        };
    }
    let p = gsearch::parse(text);
    if p.include_trash_and_junk || p.mailbox_role.is_some() || p.account.is_some() {
        return gsearch::global_mail_filter(&p, mail::role_id);
    }
    if gsearch::mail_conditions(&p).is_empty() { return gsearch::mailbox_search_filter(text, None, mail::role_id); }
    gsearch::global_mail_filter(&p, mail::role_id)
}

#[cfg(test)]
mod search_scope_tests {
    use super::*;

    fn roles(r: &str) -> Option<String> { Some(format!("mb-{r}")) }

    #[test]
    fn a_search_looks_in_the_open_folder_or_everywhere_but_junk_and_trash() {
        let in_folder = mail::folder_filter("inbox1", Some("cats"));
        assert_eq!(search_filter(Some("inbox1"), "cats", "folder"), in_folder);
        assert!(in_folder.to_string().contains("inbox1"));
        // "all": no folder condition, Spam and Trash left out (the roles are the mailbox ids here)
        let all = gsearch::global_mail_filter(&gsearch::parse("cats"), roles);
        assert!(all.to_string().contains("inMailboxOtherThan") && !all.to_string().contains("inbox1"));
        // no folder open: the folder scope falls back to every folder
        assert!(!search_filter(None, "cats", "folder").to_string().contains("inbox1"));
        // "all" goes through search_filter too, whatever folder is open
        let via = search_filter(Some("inbox1"), "cats", "all");
        assert_eq!(via, gsearch::global_mail_filter(&gsearch::parse("cats"), mail::role_id));
        assert!(!via.to_string().contains("inbox1"));
        // a search kept across a folder switch runs in the folder opened, scope all or not
        assert!(folder_search_filter(Some("inbox1".into()), Some("cats".into())).to_string().contains("inbox1"));
    }

    #[test]
    fn including_spam_and_trash_expands_only_the_mailbox_condition() {
        let expanded = gsearch::mailbox_search_filter("cats is:unread is:anything", Some("inbox1"), roles);
        assert_eq!(expanded, json!({"operator": "AND", "conditions": [
            {"operator": "OR", "conditions": [{"inMailbox": "inbox1"}, {"inMailbox": "mb-junk"}, {"inMailbox": "mb-trash"}]},
            {"text": "cats"}, {"notKeyword": "$seen"}
        ]}));
        assert_eq!(gsearch::mailbox_search_filter("cats in:trash is:anything", Some("inbox1"), roles),
            json!({"operator": "AND", "conditions": [{"inMailbox": "mb-trash"}, {"text": "cats"}]}));
        assert_eq!(search_filter(Some("inbox1"), "cats is:unread is:anything", "folder"),
            gsearch::mailbox_search_filter("cats is:unread is:anything", Some("inbox1"), mail::role_id));
        assert_eq!(search_filter(Some("inbox1"), "cats is:anything", "all"), json!({"text": "cats"}));
    }
}

/// The process's `WEBVIEW2_*` variables to drop before any WebView2 starts: all of them unless
/// `keep` (the automation mode on a throwaway, non-default profile). From the user's environment they would reach every page
/// this app shows: `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=...` opens a
/// debugging port onto the mail on screen; others choose the browser binary, its data folder or a
/// script debugger. The automation mode keeps them (`tools/cdp_bodymenu.py` drives the page so).
fn webview_env_to_clear(names: impl Iterator<Item = std::ffi::OsString>, keep: bool) -> Vec<std::ffi::OsString> {
    if keep { return Vec::new(); }
    names.filter(|n| n.to_string_lossy().to_ascii_uppercase().starts_with("WEBVIEW2_")).collect()
}

/// `mdmail --smime-import CERT KEY`: parse the certificate and private key (PEM or DER),
/// check they belong together, store them in the OS keystore (macOS Keychain, Windows
/// Credential Manager, Linux Secret Service) and print what Settings would show. The
/// passphrase is not taken here (a script unwraps an encrypted key first with openssl);
/// errors never echo key material.
fn smime_import_cli(args: &[std::ffi::OsString]) -> std::io::Result<()> {
    let paths: Vec<&std::ffi::OsString> = args.iter().filter(|a| a.to_str() != Some("--")).collect();
    if paths.len() != 2 {
        eprintln!("usage: mdmail --smime-import CERT.pem KEY.pem");
        std::process::exit(2);
    }
    let read = |p: &std::ffi::OsString| {
        std::fs::read(p).map_err(|e| format!("{}: {e}", p.to_string_lossy()))
    };
    let imported = read(paths[0])
        .and_then(|cert| Ok((cert, read(paths[1])?)))
        .and_then(|(cert, key)| smime::import_pem(&cert, &key, None));
    match imported {
        Ok(i) => {
            println!("S/MIME key imported: {} (expires {})", i.subject, i.not_after);
            Ok(())
        }
        Err(e) => {
            eprintln!("mdmail --smime-import: {e}");
            std::process::exit(1);
        }
    }
}

fn main() -> std::io::Result<()> {
    #[cfg(all(target_os = "linux", feature = "linux-appimage-loader", not(feature = "linux-web")))]
    if let Some(result) = appimage_engine::start() {
        return result;
    }
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    // Claude starts another copy of this exe with stdio pipes. Dispatch before the
    // instance mutex, the updater and any profile or window initialization.
    if args.first().is_some_and(|arg| arg == "--ai-mcp-bridge") {
        return assistant::bridge::stdio(&args[1..]);
    }
    // A desktop-session script imports an S/MIME pair without the window (`--smime-import
    // CERT KEY`): the same import Settings runs, into the OS keystore; nothing opens.
    if args.first().is_some_and(|arg| arg == "--smime-import") {
        return smime_import_cli(&args[1..]);
    }
    struct ClaudeCleanup;
    impl Drop for ClaudeCleanup {
        fn drop(&mut self) { assistant::claude::shutdown(); }
    }
    let _claude_cleanup = ClaudeCleanup;
    // before anything (and any thread) starts: no WebView2 switch from the user's environment
    // (kept only for the automation mode on a throwaway profile: the tools drive the page so)
    let keep = automation::enabled() && !profile::is_default(profile::current());
    for name in webview_env_to_clear(std::env::vars_os().map(|(k, _)| k), keep) {
        // SAFETY: nothing else runs yet in this process (no thread is started before this point)
        unsafe { std::env::remove_var(&name); }
    }
    // WebView2 policies (the registry, not this process) can also set its switches: said in the
    // start log, without their values
    #[cfg(windows)]
    for (root, n) in platform::win::webview2_policy_overrides() {
        restore::log(&format!("webview2: {n} policy setting(s) under {root}\\Software\\Policies\\Microsoft\\Edge\\WebView2 apply to mdmail's message view"));
    }
    // The instance mutex lives for the process. Only the first default profile
    // process schedules the previously approved setup.
    #[cfg(not(unix))]
    let first = platform::first_instance();
    // a mailto: link from the OS while mdmail already runs: hand it over and quit
    let link = instance::launch_arg(&args.iter().filter_map(|arg| arg.to_str().map(str::to_owned)).collect::<Vec<_>>());
    if link.as_deref().is_some_and(instance::forward) { return Ok(()); }
    #[cfg(unix)]
    let first = {
        platform::unix_instance::acquire()?;
        platform::first_instance()
    };
    // the window; the opt-in automation channel (a test profile only) is served from it, and
    // the demo data source runs only there (ui::demo::enabled)
    let demo_asked = std::env::var("MDMAIL_DEMO").is_ok_and(|v| !v.is_empty() && v != "0");
    match start_decision(demo_asked, ui::demo::enabled(), platform::first_of_profile(), automation::enabled()) {
        Start::Window { demo } => {
            #[cfg(unix)]
            instance::listen(ui::receive_instance_request);
            assistant::claude::sweep_startup();
            let root = config_dir();
            if let Err(error) = fresh_start::prepare(&root) { fresh_start::record_problem(&root, error); }
            let _ = recovery::prune_saved();
            // before the first view: the last session's WebView2 browsing data (cookies and
            // storage of remote content the user allowed) is set aside and deleted off the UI
            // thread, as macOS's and Linux's incognito stores leave nothing; only as the first
            // mdmail of the profile, and never while a WebView2 still holds it
            #[cfg(windows)]
            if platform::first_of_profile() {
                let dir = platform::webview_dir();
                let _ = platform::clear_webview_profile(&dir);
                std::thread::spawn(move || platform::remove_old_webview_profiles(&dir));
            }
            if first && updater::enabled() { updater::on_start(); }
            ui::run(demo)
        },
        Start::DemoRefused => {
            platform::attach_parent_console();
            eprintln!("MDMAIL_DEMO runs only with MDMAIL_AUTOMATION=1 on a test profile (MDMAIL_PROFILE); not starting on this profile.");
            std::process::exit(2)
        }
        Start::AlreadyRunning => {
            #[cfg(unix)]
            {
                if let Some(link) = link {
                    return if instance::forward_to_primary(instance::Request::Link(link)) { Ok(()) }
                        else { Err(std::io::Error::other("The running mdmail did not accept the link.")) };
                }
                if args.iter().any(|arg| arg == platform::AUTOSTART_ARG)
                    || instance::forward_to_primary(instance::Request::ShowWindow)
                {
                    return Ok(());
                }
            }
            platform::attach_parent_console();
            eprintln!("mdmail is already running for this profile.");
            Ok(())
        }
    }
}

#[cfg(all(target_os = "linux", feature = "linux-appimage-engine"))]
#[no_mangle]
extern "C" fn mdmail_web_engine_main() -> i32 {
    match main() {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("mdmail: {error}");
            1
        }
    }
}

#[cfg(all(target_os = "linux", feature = "linux-appimage-loader", not(feature = "linux-web")))]
mod appimage_engine;

/// How a start goes on (see [`start_decision`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Start {
    Window { demo: bool },
    /// The demo was asked for where it may not run: never fall back to the real profile.
    DemoRefused,
    /// Another mdmail of this profile has its window: a second one would share its files.
    AlreadyRunning,
}

/// What a start does: `demo_asked` (MDMAIL_DEMO set), `demo_allowed` (`ui::demo::enabled`),
/// `first` (no other mdmail of this profile runs), `automation` (a test run, which may start
/// beside another on its own port).
fn start_decision(demo_asked: bool, demo_allowed: bool, first: bool, automation: bool) -> Start {
    if demo_asked && !demo_allowed { return Start::DemoRefused; }
    if !first && !automation { return Start::AlreadyRunning; }
    Start::Window { demo: demo_allowed }
}

#[cfg(test)]
mod start_tests {
    use super::{start_decision, Start};

    #[test]
    fn a_refused_demo_never_starts_the_real_profile_and_a_second_window_is_not_opened() {
        assert_eq!(start_decision(true, false, true, false), Start::DemoRefused);
        assert_eq!(start_decision(true, false, true, true), Start::DemoRefused, "automation on the default profile");
        assert_eq!(start_decision(true, true, true, true), Start::Window { demo: true });
        assert_eq!(start_decision(false, false, true, false), Start::Window { demo: false });
        assert_eq!(start_decision(false, false, false, false), Start::AlreadyRunning);
        assert_eq!(start_decision(false, false, false, true), Start::Window { demo: false }, "a test run beside another");
    }
}

#[cfg(test)]
mod draft_marks_tests {
    #[test]
    fn the_reader_never_gets_a_drafts_marks() {
        let m = serde_json::json!({"id": "d", "htmlBody": [{"partId": "1", "type": "text/html"}], "textBody": [{"partId": "1", "type": "text/html"}],
            "bodyValues": {"1": {"value": "<p>a</p><!--bb-open:0123456789abcdef0123456789abcdef--><!--bb-fwd:00--><!-- keep --><p>b</p>"}}});
        let p = super::prepare_message_body(&m);
        let h = p.html.unwrap();
        assert!(!h.contains("bb-") && h.contains("<p>a</p>") && h.contains("<p>b</p>"), "{h}");
    }
}

/// Lowercase hex of a digest (sha2 0.11 digests no longer implement `LowerHex`).
pub(crate) fn hex_lower(bytes: impl AsRef<[u8]>) -> String {
    use std::fmt::Write;
    bytes.as_ref().iter().fold(String::new(), |mut s, b| { let _ = write!(s, "{b:02x}"); s })
}

#[cfg(test)]
mod page_background_tests {
    use super::html_sets_background as sets;

    #[test]
    fn a_white_box_anywhere_keeps_the_mail_on_white() {
        assert!(sets("<p>Hi</p><table bgcolor=\"#ffffff\"><tr><td>Regards</td></tr></table>"));
        assert!(sets("<table BGCOLOR=white><tr><td>x</td></tr></table>"));
        assert!(sets("<div style=\"background-color:#ffffff;padding:4px\">x</div>"));
        assert!(sets("<div style='color:#000; background: #FEFEFE'>x</div>"));
        assert!(sets("<table><tr><td style=\"background:rgb(255,255,255)\">x</td></tr></table>"));
        assert!(sets("<td style=\"background-color: rgb( 255, 255, 255 ) !important\">x</td>"));
        assert!(sets("<p style=\"background:#fff url(x.png) no-repeat\">x</p>"));
        assert!(sets("<style>.sig{background-color:white}</style><p class=sig>x</p>"));
        assert!(sets("<style>td { background: #fdfdfd; }</style><table><tr><td>x</td></tr></table>"));
    }

    #[test]
    fn body_and_html_still_count() {
        assert!(sets("<body bgcolor=\"#336699\"><p>x</p></body>"));
        assert!(sets("<html style=\"background:#123456\"><body>x</body></html>"));
        assert!(sets("<style>body{background:#123456}</style><p>x</p>"));
        assert!(sets("<style>html,:root{background-color:#eee}</style><p>x</p>"));
    }

    #[test]
    fn other_boxes_and_words_stay_on_the_page_colour() {
        assert!(!sets("<table bgcolor=\"#1a1a2e\"><tr><td>Banner</td></tr></table>"));
        assert!(!sets("<div style=\"background:#0b3d91\">x</div>"));
        assert!(!sets("<blockquote style=\"background:#f0f0f0\">quote</blockquote>"));
        assert!(!sets("<td bgcolor=\"#f4f4f4\">x</td>"));
        assert!(!sets("<div style=\"background-image:url(white.png)\">x</div>"));
        assert!(!sets("<div style=\"background:url(white.png)\">x</div>"));
        assert!(!sets("<p>The background: white and bgcolor=#fff words</p>"));
        assert!(!sets("<p>Hello</p><div>plain</div>"));
    }

    #[test]
    fn non_ascii_spaces_and_text_around_values_do_not_panic() {
        assert!(!sets("<p style=\"background:#eee\u{a0}\">x</p>"));
        assert!(sets("<p style=\"background:#fff\u{3000}url(x.png)\">x</p>"));
        assert!(sets("<p style=\"background:url(x.png)\u{2003}#ffffff\u{2028}\">x</p>"));
        let mixed = "<p>日本語\u{a0}テキスト</p><td style=\"color:#000;\u{3000}background:\u{a0}#fefefe\u{2003}\">é</td><div style='background:\u{a0}\u{a0}#123\u{3000}'>ß</div><td bgcolor=\"\u{a0}\u{3000}\">ü</td>";
        assert!(sets(mixed));
        assert!(!sets("<p>日本語\u{a0}x</p><td style=\"background:\u{a0}#123\u{3000}\">é</td><b>background:\u{3000}</b>"));
        for cut in 0..mixed.len() { if mixed.is_char_boundary(cut) { let _ = sets(&mixed[..cut]); } }
    }

    #[test]
    fn a_hostile_mail_is_scanned_in_linear_time() {
        let big = format!("<p style=\"{}\">x</p>", "background:".repeat(190_000));
        let t = std::time::Instant::now();
        assert!(!sets(&big));
        let big = format!("<style>a{{{}}}</style>", "background:".repeat(190_000));
        assert!(!sets(&big));
        let big = "<p>background: white</p>".repeat(90_000);
        assert!(!sets(&big));
        assert!(t.elapsed().as_millis() < 15_000, "{:?}", t.elapsed());
        // a long selector with many background declarations: the selector is judged once
        let t = std::time::Instant::now();
        let big = format!("<style>{}{{{}}}</style>", ".a ".repeat(170_000), "background:x;".repeat(50_000));
        assert!(big.len() > 500_000 + 50_000 * 13);
        assert!(!sets(&big));
        assert!(t.elapsed().as_millis() < 15_000, "{:?}", t.elapsed());
    }

    /// A rule is the page's own only when one selector of its list is the body, html, :root or
    /// `*` element itself: a class named `body` or a descendant of the body is another box.
    #[test]
    fn only_the_page_elements_own_rules_are_the_pages() {
        assert!(!sets("<style>td.body{background:#123}</style>"));
        assert!(!sets("<style>.body{background:#123}</style>"));
        assert!(!sets("<style>body .x{background:#123}</style>"));
        assert!(!sets("<style>body > .x{background:#123}</style>"));
        assert!(!sets("<style>#html{background:#123}</style>"));
        assert!(!sets("<style>bodyx{background:#123}</style>"));
        assert!(!sets("<style>body::before{background:#123}</style>"));
        assert!(!sets("<style>html .x{background:#123}</style>"));
        assert!(!sets("<style>div body{background:#123}</style>"));
        assert!(!sets("<style>html body p{background:#123}</style>"));
        assert!(!sets("<style>html body::after{background:#123}</style>"));
        // page elements joined by combinators are the page still
        assert!(sets("<style>html body{background:#123}</style>"));
        assert!(sets("<style>html > body{background:#123}</style>"));
        assert!(sets("<style>:root body{background:#123}</style>"));
        assert!(sets("<style>html[lang] body.x{background:#123}</style>"));
        assert!(sets("<style>body /* note */ {background:#222}</style>"));
        assert!(sets("<style>html/* a */body{background:#222}</style>"));
        assert!(!sets("<style>body /* note */ .x{background:#222}</style>"));
        // a statement before the rule is no part of its selector
        assert!(sets("<style>@import url('https://fonts.googleapis.com/css?family=Roboto'); body{background:#222}</style>"));
        assert!(sets("<style>@charset \"utf-8\"; body{background:#222}</style>"));
        assert!(sets("<style>p{margin:0}; body{background:#222}</style>"));
        // one of the list is enough (a dark mail keeps its dark page)
        assert!(sets("<style>body, .wrap{background:#222}</style>"));
        assert!(sets("<style>.wrap,body{background:#222}</style>"));
        assert!(sets("<style>html,:root{background:#222}</style>"));
        assert!(sets("<style>body.x{background:#123}</style>"));
        assert!(sets("<style>body[lang=\"a b\"]:not(.a .b){background:#123}</style>"));
        assert!(sets("<style>*{background:#123}</style>"));
        assert!(sets("<style><!-- body{background:#123} --></style>"));
        assert!(sets("<style>/* page */ body{background:#123}</style>"));
    }

    /// Braces and semicolons in CSS comments and strings are none of the rules'.
    #[test]
    fn css_comments_and_strings_are_skipped() {
        assert!(sets("<style>body{content:\"}\";background:#123}</style>"));
        assert!(sets("<style>body{content:'a;b';background:#123}</style>"));
        assert!(sets("<style>body{content:\"\\\"}\";background:#123}</style>"), "an escaped quote");
        assert!(sets("<style>/* } */ body{background:#123}</style>"));
        assert!(sets("<style>.a{color:red}/* { */ body{background:#123}</style>"));
        assert!(sets("<style>body{color:red;/* x */background:#123}</style>"));
        // a comment that hides a declaration: it does not count
        assert!(!sets("<style>body{color:red;/* x; background:#123 */}</style>"));
        assert!(!sets("<style>.a{color:red;/* x; background:#fff */}</style>"));
        assert!(!sets("<p style=\"color:red;/* x; background:#fff */\">x</p>"));
        // nothing closed: no panic, nothing found past it
        assert!(!sets("<style>/* body{background:#123}</style>"));
        assert!(!sets("<style>body{content:\"x;background:#123}</style>"));
        assert!(!sets("<style>body{content:'é\\"));
        assert!(!sets("<style>body{content:\"é\\é"));
        // a string ends at a line break, as in CSS
        assert!(sets("<style>.a{content:\"x\n}body{background:#123}</style>"));
        let mixed = "<style>body{content:\"日\\本\";/* é */background:#123}é{x:'ü\\";
        for cut in 0..mixed.len() { if mixed.is_char_boundary(cut) { let _ = sets(&mixed[..cut]); } }
    }

    #[test]
    fn open_comments_and_strings_are_scanned_in_linear_time() {
        let t = std::time::Instant::now();
        for big in ["{", "\"", "/*", "'", "{/*", "\"\\", "body{", "}"] {
            let big = format!("<style>{}</style>", big.repeat(1 << 20));
            assert!(!sets(&big));
            let big = format!("<p style=\"{}\">x</p>", big.replace('"', "'"));
            assert!(!sets(&big));
        }
        assert!(t.elapsed().as_millis() < 15_000, "{:?}", t.elapsed());
    }

    /// L1: only CSS and colour attributes count, never another attribute's words.
    #[test]
    fn other_attributes_words_do_not_count() {
        assert!(!sets("<span title=\"background: white\">x</span>"));
        assert!(!sets("<span title='background:#fff'>x</span>"));
        assert!(!sets("<img alt=\"background:white\" src=\"a.png\">"));
        assert!(!sets("<div data-style=\"background:#ffffff\" data-bgcolor=\"#fff\">x</div>"));
        assert!(!sets("<div data-x='x\" style=\"background:#fff'>x</div>"), "a quote of the other kind is the value's");
        assert!(!sets("<a title=\"bgcolor=#fff\" href=\"#\">x</a>"));
        assert!(!sets("<body title=\"background\"><p>x</p></body>"), "the body's own title");
        assert!(!sets("<body data-background=\"x\"><p>x</p></body>"));
        // style= and bgcolor= still do, after other attributes, unquoted or with spaces round `=`
        assert!(sets("<span title=\"background: white\" style=\"background:#fff\">x</span>"));
        assert!(sets("<td title=\"x\" bgcolor = \"#ffffff\">x</td>"));
        assert!(sets("<td class=a style = 'background-color: white'>x</td>"));
        assert!(sets("<div style=\"color:red;background:url(data:image/png;base64,AAAA) white\">x</div>"));
        assert!(sets("<body background=\"paper.png\"><p>x</p></body>"));
        assert!(sets("<style>@media screen { .sig { background: #fff } }</style>"));
        assert!(!sets("<style>.a{color:red}</style><p>background:#fff</p>"));
        // text that looks like a tag's start, a doctype, a stray `=`
        assert!(!sets("<!doctype html><p>a < b and background:#fff</p>"));
        assert!(sets("<!doctype html><td =x bgcolor=#fff>x</td>"));
        // a closing tag's attributes are nothing
        assert!(!sets("<p>x</p style=\"background:#fff\">"));
    }

    #[test]
    fn links_comments_and_clear_whites_do_not_count() {
        assert!(sets("<style><!-- .sig{background:#fff} --></style><p class=sig>x</p>"));
        assert!(!sets("<style><!-- .sig{background:#123} --></style><p>x</p>"));
        assert!(sets("<td style=\"background:rgb(255 255 255 / 100%)\">x</td>"));
        assert!(!sets("<td style=\"background:rgb(255 255 255 / 0%)\">x</td>"));
        assert!(sets("<td style=background:#fff>x</td>"));
        assert!(!sets("<a href=\"https://x/?background=white\">x</a>"));
        assert!(!sets("<a href=\"https://x/?a=1&bgcolor=ffffff\">x</a>"));
        assert!(!sets("<!-- <td bgcolor=\"#fff\"> --><p>x</p>"));
        assert!(sets("<!-- c --><td bgcolor=\"#fff\">x</td>"));
        assert!(!sets("<td style=\"background:rgba(255,255,255,0)\">x</td>"));
        assert!(!sets("<td style=\"background:#fff0\">x</td>"));
        assert!(!sets("<td style=\"background:#ffffff00\">x</td>"));
        assert!(sets("<td style=\"background:rgba(255,255,255,1)\">x</td>"));
        assert!(sets("<td style=\"background:#ffff\">x</td>"));
        assert!(sets("<td bgcolor=\"ffffff\">x</td>"));
        assert!(sets("<td bgcolor=ffffff>x</td>"));
        for c in ["whitesmoke", "snow", "ivory", "#fffafa", "#f5f5f5"] { assert!(sets(&format!("<td style=\"background:{c}\">x</td>")), "{c}"); }
        assert!(sets("<td style=\"background:url('a.png') white\">x</td>"));
        assert!(!sets("<td style=\"background:url('a.png') #123\">x</td>"));
    }
}
