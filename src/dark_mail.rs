//! Dark mode for HTML mail bodies (Bulwark lib/email-dark-mode.ts). The colour rewrite itself
//! runs in the WebView (email_dark.js, allowed by its CSP hash); this module holds the page
//! parts around it: the fallback colours, the pending class that hides the light original
//! until the pass ran, and the pinning of the mail's own `prefers-color-scheme` queries to
//! the theme the app shows it in (inside the WebView they would follow the OS).

/// The recolouring script.
pub const SCRIPT: &str = include_str!("email_dark.js");
/// Class on <html> that keeps the body hidden until the script ran (1.5 s failsafe).
pub const PENDING_CLASS: &str = "mdmail-dark-pending";
/// The canvas the converted mail sits on: the reader's dark page colour (`pal.page`, tokens.css
/// --page); the page hands it to email_dark.js as `<html data-canvas>` and white maps onto it.
pub const BACKGROUND: &str = "#202020";
const TEXT: &str = "#e6e6e6";
const LINK: &str = "#8ab4f8";

const ALWAYS: &str = "(min-width: 0px)";
const NEVER: &str = "(max-width: 0.001px)";

/// The fallback colours and the pending rules (Bulwark emailDarkModeCss).
pub fn css() -> String { css_on(BACKGROUND) }

/// The same on another canvas (a conversation's card fill, v29-thread); the page hands the same
/// colour to the script as `data-canvas`.
pub fn css_on(canvas: &str) -> String {
    format!("html{{background:{canvas}}}body{{color:{TEXT};background:{canvas}}}a{{color:{LINK}}}\
@keyframes mdmail-dark-reveal{{to{{visibility:visible}}}}\
html.{PENDING_CLASS}{{background-color:{canvas}!important}}\
html.{PENDING_CLASS} body{{visibility:hidden;animation:mdmail-dark-reveal 0s 1.5s forwards}}")
}

/// Rewrite `(prefers-color-scheme: dark|light)` inside <style> blocks so the matching one always
/// applies and the other never does (Bulwark resolveColorSchemeMedia). Only <style> blocks are
/// touched; ASCII case-insensitive.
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

/// `(prefers-color-scheme: x)` with any spacing, replaced in one CSS text.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_media_queries_to_the_app_theme() {
        let h = "<style>@media (prefers-color-scheme: dark){a{}} @media ( prefers-color-scheme : light ){b{}}</style><p>(prefers-color-scheme: dark)</p>";
        let d = resolve_color_scheme_media(h, true);
        assert_eq!(d, "<style>@media (min-width: 0px){a{}} @media (max-width: 0.001px){b{}}</style><p>(prefers-color-scheme: dark)</p>");
        let l = resolve_color_scheme_media(h, false);
        assert!(l.starts_with("<style>@media (max-width: 0.001px){a{}} @media (min-width: 0px){b{}}"));
        // <style media=…> and several blocks; a <styles> tag is not a style block
        let m = resolve_color_scheme_media("<styles>(prefers-color-scheme: dark)</styles><style type=\"text/css\">(prefers-color-scheme:dark)</style><style>(prefers-color-scheme: light)</style>", true);
        assert_eq!(m, "<styles>(prefers-color-scheme: dark)</styles><style type=\"text/css\">(min-width: 0px)</style><style>(max-width: 0.001px)</style>");
        assert_eq!(resolve_color_scheme_media("<p>plain</p>", true), "<p>plain</p>");
    }

    #[test]
    fn css_hides_until_the_pass_ran() {
        let c = css();
        assert!(c.contains("html.mdmail-dark-pending body{visibility:hidden"));
        assert!(c.contains("body{color:#e6e6e6;background:#202020}"));
        // the script takes the canvas from <html data-canvas> (its fallback is the same colour)
        // and looks for the same pending class
        assert!(SCRIPT.contains("getAttribute('data-canvas')"));
        assert!(SCRIPT.contains("{ r: 32, g: 32, b: 32, a: 1 }") && BACKGROUND == "#202020");
        assert!(SCRIPT.contains(&format!("'{PENDING_CLASS}'")));
    }

    /// Inline SVG gets the contrast pass too, read with the rest and written with the rest.
    #[test]
    fn inline_svg_shapes_get_the_contrast_pass() {
        assert!(SCRIPT.contains("body.querySelectorAll('svg path, svg rect, svg circle,"));
        assert!(SCRIPT.contains("if (el.closest('defs, mask, clipPath, pattern, marker, symbol')) return;"));
        assert!(SCRIPT.contains("writes.push(function () { el.style.setProperty(p, fmt(n), 'important'); });"));
        // it runs before the writes are made: every read comes first
        let svg = SCRIPT.find("svg path, svg rect").unwrap();
        assert!(svg < SCRIPT.find("writes.forEach(function (w) { w(); });").unwrap());
    }

    /// The pass on inline SVG in a real browser (headless Microsoft Edge, as WebView2): a dark
    /// logo is lightened on the dark canvas; `none`, a gradient, a light shape, a shape on a dark
    /// box of its own and a mask's shapes keep their colours; currentColor comes out as the text.
    /// `cargo test --release -- --ignored dark_svg_in_a_real_browser`
    #[test]
    #[ignore = "needs Microsoft Edge"]
    fn dark_svg_in_a_real_browser() {
        let mail = concat!(
            "<svg width=20 height=20><path id=dflt d='M0 0h20v20z'/></svg>",
            "<svg width=20 height=20><rect id=dark width=20 height=20 fill='#000' stroke='#111'/></svg>",
            "<svg width=20 height=20><rect id=none width=20 height=20 fill='none' stroke='none'/></svg>",
            "<svg width=20 height=20><defs><linearGradient id=g><stop offset=0 stop-color='#000'/></linearGradient></defs><rect id=grad width=20 height=20 fill='url(#g)'/></svg>",
            "<svg width=20 height=20><rect id=light width=20 height=20 fill='#fff'/></svg>",
            "<div style='background:#000'><svg width=20 height=20><rect id=onblack width=20 height=20 fill='#fff'/></svg></div>",
            "<svg width=20 height=20><mask id=m><rect id=masked width=20 height=20 fill='#000'/></mask><clipPath id=c><rect id=clipped width=9 height=9 fill='#000'/></clipPath><rect id=shown width=20 height=20 fill='#eee' mask='url(#m)'/></svg>",
            "<p id=para style='color:#111'>Text <svg width=20 height=20><rect id=cur width=20 height=20 fill='currentColor'/></svg></p>",
            "<svg width=60 height=20><text id=txt y=15 fill='#333'>Hi</text></svg>",
        );
        let page = format!("<!doctype html><html class=\"{PENDING_CLASS}\" data-canvas=\"{BACKGROUND}\"><head><style>{}</style></head><body>{mail}<script>{SCRIPT}</script>\
<script>document.addEventListener('DOMContentLoaded',function(){{setTimeout(function(){{var o={{}};['dflt','dark','none','grad','light','onblack','masked','clipped','shown','cur','txt','para'].forEach(function(id){{\
var el=document.getElementById(id),cs=getComputedStyle(el);o[id]={{style:el.getAttribute('style')||'',fill:cs.fill,stroke:cs.stroke,color:cs.color}}}});\
console.log('RESULT'+JSON.stringify(o)+'END')}},100)}})</script></body></html>", css());
        let v = crate::mailview::tests::edge_page(&page);
        let style = |id: &str| v[id]["style"].as_str().unwrap_or_default().to_string();
        let lum = |c: &str| {
            let n: Vec<f64> = c.trim_start_matches("rgb(").trim_end_matches(')').split(',').filter_map(|x| x.trim().parse().ok()).collect();
            assert_eq!(n.len(), 3, "{c}");
            n[0] + n[1] + n[2]
        };
        // the dark ones are lightened: a black default fill, an explicit fill and stroke, SVG text
        assert!(lum(v["dflt"]["fill"].as_str().unwrap()) > 300.0, "{v}");
        assert!(lum(v["dark"]["fill"].as_str().unwrap()) > 300.0 && lum(v["dark"]["stroke"].as_str().unwrap()) > 300.0, "{v}");
        assert!(lum(v["txt"]["fill"].as_str().unwrap()) > 400.0, "{v}");
        // the rest keep theirs
        for id in ["none", "grad", "light", "onblack", "masked", "clipped", "shown"] {
            assert!(!style(id).contains("fill") && !style(id).contains("stroke"), "{id}: {v}");
        }
        assert_eq!(v["grad"]["fill"], "url(\"#g\")", "{v}");
        // currentColor ends as the text around it does
        assert_eq!(v["cur"]["fill"], v["para"]["color"], "{v}");
        assert!(lum(v["para"]["color"].as_str().unwrap()) > 400.0, "{v}");
    }
}
