//! The reader's message document, rebuilt here so Servo gets what WebView2, WKWebView and
//! WebKitGTK get. This mirrors `page()` and `csp_with()` in `src/main.rs`, `html_uncolored`,
//! `dark_mail::css_on` and the dark script (`src/email_dark.js`, included as is) with the reader's
//! defaults: no accessibility override, remote content blocked, links on, `messageSpacing` auto,
//! sans plain text, not in a conversation card. mdmail is a binary crate that does not build on
//! a machine without GTK, so the spike copies these few functions instead of calling them; they
//! must be kept in step by hand if the experiment goes on.
//!
//! Not mirrored: `sanitize_mail_html_opts` (it removes `<base>`, meta refresh, forms and
//! shadowing names: none of the corpus mails depend on those) and `blocked_images` (remote
//! pictures become placeholder boxes there; here the CSP simply blocks them).

use base64::Engine;
use sha2::Digest;

pub const DARK_SCRIPT: &str = include_str!("../../../src/email_dark.js");
const PENDING_CLASS: &str = "mdmail-dark-pending";
const LIGHT_PAGE: &str = "#fbfbfb";
const DARK_PAGE: &str = "#202020";
const NO_DNS_PREFETCH: &str = "<meta http-equiv=\"x-dns-prefetch-control\" content=\"off\">";
const BLOCKED_IMG_CSS: &str = "img[data-blocked]{display:inline-block;box-sizing:border-box;background:rgba(128,128,128,.16)!important;border-radius:2px;color:transparent;font-size:0;overflow:hidden;vertical-align:middle}";
const BROKEN_IMG_CSS: &str = "img[data-broken]{display:none!important}";

fn csp_with(images: bool, script: Option<&str>) -> String {
    let scripts = match script {
        Some(s) => format!("'sha256-{}'", base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(s.as_bytes()))),
        None => "'none'".into(),
    };
    let (style, font, img) = if images { ("'unsafe-inline' http: https:", "http: https: data:", "http: https: data:") } else { ("'unsafe-inline'", "data:", "data:") };
    format!(
        "{NO_DNS_PREFETCH}<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src {style}; font-src {font}; img-src {img}; script-src {scripts}; object-src 'none'; base-uri 'none'; frame-src 'none'; form-action 'none'\">"
    )
}

fn html_uncolored(h: &str) -> bool {
    let l = h.to_ascii_lowercase();
    !["color", "background", "<style", "<font", "<svg", "<body"].iter().any(|k| l.contains(k))
}

/// Crude stand-in for `html_sets_background` (main.rs): a background or bgcolor anywhere.
fn sets_background(h: &str) -> bool {
    let l = h.to_ascii_lowercase();
    l.contains("bgcolor") || l.contains("background")
}

fn dark_css_on(canvas: &str) -> String {
    format!("html{{background:{canvas}}}body{{color:#e6e6e6;background:{canvas}}}a{{color:#8ab4f8}}\
@keyframes mdmail-dark-reveal{{to{{visibility:visible}}}}\
html.{PENDING_CLASS}{{background-color:{canvas}!important}}\
html.{PENDING_CLASS} body{{visibility:hidden;animation:mdmail-dark-reveal 0s 1.5s forwards}}")
}

fn scrollbar_css() -> &'static str {
    "::-webkit-scrollbar{width:12px;height:12px;background:transparent}::-webkit-scrollbar-thumb{background-color:rgba(128,128,128,.55)}"
}

pub enum Mode { Light, Themed, Recolor }

/// The document for one message body and whether it carries the dark script.
#[allow(dead_code)]
pub fn page(body: &str, dark: bool) -> (String, Mode) { page_with(body, dark, false) }

/// The same with remote content allowed or not (the reader's "Show images").
pub fn page_with(body: &str, dark: bool, images: bool) -> (String, Mode) {
    let plain = body.starts_with("<pre>");
    let themed = dark && (plain || html_uncolored(body));
    let recolor = dark && !themed;
    let script = recolor.then(|| DARK_SCRIPT.replace("\r\n", "\n").replace('\r', "\n"));
    let csp = csp_with(images, script.as_deref());
    let extra = format!("<style>{BLOCKED_IMG_CSS}{BROKEN_IMG_CSS}</style>{}", script.as_ref().map(|s| format!("<script>{s}</script>")).unwrap_or_default());
    let csp = format!("{csp}{extra}");
    let l = body.to_ascii_lowercase();
    let full_bleed = l.contains("<style") && (l.contains("width=\"100%\"") || l.contains("width:100%") || l.contains("width: 100%"));
    let margin = if !plain && full_bleed { 0 } else { 16 };
    let bars = scrollbar_css();
    if themed {
        let bg = DARK_PAGE;
        return (format!("<!doctype html><html><head><meta charset=utf-8>{csp}<base target=_blank><style>:root{{color-scheme:dark}}html,body{{background:{bg};color:#d4d4d4}}body{{margin:{margin}px;font-family:'Segoe UI',system-ui,sans-serif;font-size:14px;word-wrap:break-word}}pre{{white-space:pre-wrap;font-family:inherit;margin:0}}a{{color:#f0577a}}img{{max-width:100%;height:auto}}{bars}</style></head><body>{body}</body></html>"), Mode::Themed);
    }
    if recolor {
        let bg = DARK_PAGE;
        let body = resolve_color_scheme_media(body, true);
        return (format!("<!doctype html><html class=\"{PENDING_CLASS}\" data-canvas=\"{bg}\" style=\"color-scheme:dark\"><head><meta charset=utf-8>{csp}<base target=_blank><style>body{{margin:{margin}px;font-family:'Segoe UI',system-ui,sans-serif;font-size:14px;word-wrap:break-word}}pre{{white-space:pre-wrap;font-family:inherit}}img{{max-width:100%;height:auto}}{bars}{}</style></head><body>{body}</body></html>", dark_css_on(bg)), Mode::Recolor);
    }
    let bg = if plain || !sets_background(body) { LIGHT_PAGE } else { "#ffffff" };
    (format!("<!doctype html><html><head><meta charset=utf-8>{csp}<base target=_blank><style>body{{margin:{margin}px;font-family:'Segoe UI',system-ui,sans-serif;font-size:14px;color:#111;background:{bg};word-wrap:break-word}}pre{{white-space:pre-wrap;font-family:inherit}}img{{max-width:100%;height:auto}}{bars}</style></head><body>{body}</body></html>"), Mode::Light)
}

// dark_mail.rs, copied as is
const ALWAYS: &str = "(min-width: 0px)";
const NEVER: &str = "(max-width: 0.001px)";
pub fn resolve_color_scheme_media(html: &str, dark: bool) -> String {
    if !html.to_ascii_lowercase().contains("prefers-color-scheme") { return html.to_string(); }
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut i = 0;
    while let Some(p) = lower[i..].find("<style") {
        let start = i + p;
        // "<style" must be the whole tag name
        let after = lower.as_bytes().get(start + 6).copied().unwrap_or(b'>');
        if !(after == b'>' || after.is_ascii_whitespace() || after == b'/') {
            out.push_str(&html[i..start + 6]);
            i = start + 6;
            continue;
        }
        let Some(open_end) = lower[start..].find('>').map(|e| start + e + 1) else { break };
        let Some(close) = lower[open_end..].find("</style").map(|e| open_end + e) else { break };
        out.push_str(&html[i..open_end]);
        out.push_str(&pin_queries(&html[open_end..close], dark));
        i = close;
    }
    out.push_str(&html[i..]);
    out
}

fn pin_queries(css: &str, dark: bool) -> String {
    let lower = css.to_ascii_lowercase();
    let b = lower.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut i = 0;
    let mut last = 0;
    while i < b.len() {
        if b[i] == b'(' {
            let mut j = i + 1;
            let skip = |j: &mut usize| while *j < b.len() && b[*j].is_ascii_whitespace() { *j += 1; };
            skip(&mut j);
            if lower[j..].starts_with("prefers-color-scheme") {
                j += "prefers-color-scheme".len();
                skip(&mut j);
                if j < b.len() && b[j] == b':' {
                    j += 1;
                    skip(&mut j);
                    let scheme = if lower[j..].starts_with("dark") { Some(true) } else if lower[j..].starts_with("light") { Some(false) } else { None };
                    if let Some(is_dark) = scheme {
                        j += if is_dark { 4 } else { 5 };
                        skip(&mut j);
                        if j < b.len() && b[j] == b')' {
                            out.push_str(&css[last..i]);
                            out.push_str(if is_dark == dark { ALWAYS } else { NEVER });
                            i = j + 1;
                            last = i;
                            continue;
                        }
                    }
                }
            }
        }
        i += 1;
    }
    out.push_str(&css[last..]);
    out
}
