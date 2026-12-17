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

/// Pin everything in a mail that reacts to the colour scheme to the theme the app shows it in
/// (`dark`), so the engine's own setting (WebView2 follows Windows' app mode, WebKit the desktop's)
/// never decides. Bulwark resolveColorSchemeMedia covered the <style> blocks; here also:
/// `(prefers-color-scheme: dark|light)` becomes always/never in <style> blocks and in the `media`
/// attribute of <style>, <link> and <source> (a `<picture>` dark-mode image); `color-scheme`
/// declarations (blocks and `style` attributes) take the page's scheme; `<meta name=color-scheme>`
/// and `supported-color-schemes` go (the page declares its own). ASCII case-insensitive.
pub fn resolve_color_scheme_media(html: &str, dark: bool) -> String {
    let lower = html.to_ascii_lowercase();
    if !lower.contains("prefers-color-scheme") && !lower.contains("color-scheme") && !lower.contains("supported-color-schemes") {
        return html.to_string();
    }
    let b = html.as_bytes();
    let mut out = String::with_capacity(html.len());
    let mut last = 0;
    let mut i = 0;
    while let Some(p) = lower[i..].find('<') {
        let start = i + p;
        if !b.get(start + 1).is_some_and(|c| c.is_ascii_alphabetic()) { i = start + 1; continue; }
        let mut j = start + 1;
        while j < b.len() && !b[j].is_ascii_whitespace() && b[j] != b'/' && b[j] != b'>' { j += 1; }
        let name = &lower[start + 1..j];
        let Some((attrs, gt)) = crate::mailview::tag_attrs(html, j) else { break };
        i = gt + 1;
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        let mut drop_tag = false;
        for a in &attrs {
            let text = &html[a.start..a.end];
            if name == "meta" && a.name == "name" {
                let v = a.value(html).trim().to_ascii_lowercase();
                if v == "color-scheme" || v == "supported-color-schemes" { drop_tag = true; }
            } else if a.name == "media" && matches!(name, "style" | "link" | "source") {
                edits.push((a.start, a.end, pin_queries(text, dark)));
            } else if a.name == "style" {
                edits.push((a.start, a.end, pin_declarations(text, dark)));
            }
        }
        if drop_tag {
            out.push_str(&html[last..start]);
            last = i;
            continue;
        }
        if name == "style" {
            // the block: queries and declarations, up to its end tag
            let Some(close) = lower[i..].find("</style").map(|e| i + e) else { break };
            for (s, e, r) in edits { out.push_str(&html[last..s]); out.push_str(&r); last = e; }
            out.push_str(&html[last..i]);
            out.push_str(&pin_declarations(&pin_queries(&html[i..close], dark), dark));
            last = close;
            i = close;
            continue;
        }
        for (s, e, r) in edits { out.push_str(&html[last..s]); out.push_str(&r); last = e; }
    }
    out.push_str(&html[last..]);
    out
}

/// Every `color-scheme: …` declaration in one CSS text takes the page's scheme (`light`, or
/// `dark`); `prefers-color-scheme` and names that merely end in it are left alone.
fn pin_declarations(css: &str, dark: bool) -> String {
    const NAME: &str = "color-scheme";
    let lower = css.to_ascii_lowercase();
    let b = lower.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut last = 0;
    let mut from = 0;
    while let Some(p) = lower[from..].find(NAME) {
        let at = from + p;
        from = at + NAME.len();
        if at > 0 && (b[at - 1] == b'-' || b[at - 1] == b'_' || b[at - 1].is_ascii_alphanumeric()) { continue; }
        let mut j = from;
        while j < b.len() && b[j].is_ascii_whitespace() { j += 1; }
        if b.get(j) != Some(&b':') { continue; }
        j += 1;
        let mut end = j;
        while end < b.len() && !matches!(b[end], b';' | b'}' | b'"' | b'\'') { end += 1; }
        out.push_str(&css[last..from]);
        out.push_str(if dark { ": dark" } else { ": light" });
        last = end;
        from = end;
    }
    out.push_str(&css[last..]);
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

    // Amazon-style mail: every hook a mail has to follow the OS scheme (markup only, no personal data)
    const AMAZON: &str = "<meta content=\"light dark\" name=\"color-scheme\"><META NAME=\"Supported-Color-Schemes\" content=\"light dark\">\
<style media=\"screen and (min-width:600px)\">.a{}</style>\
<style media=\"(prefers-color-scheme: dark)\">.b{color:#fff}</style>\
<link rel=\"stylesheet\" media=\"(prefers-color-scheme:dark)\" href=\"cid:x\">\
<style>:root{color-scheme:light dark;supported-color-schemes:light dark}body{COLOR-SCHEME : dark !important;margin:0}\
@media (prefers-color-scheme:dark){.h{color:#FFF !important}}.k{prefers-color-scheme-x:1}</style>\
<picture><source media=\"(prefers-color-scheme: dark)\" srcset=\"d.png\"><img src=\"l.png\"></picture>\
<div style=\"color-scheme: dark; color:#111\">t (prefers-color-scheme: dark) color-scheme: dark</div>";

    #[test]
    fn pins_every_scheme_hook_of_a_mail() {
        let l = resolve_color_scheme_media(AMAZON, false);
        let ll = l.to_ascii_lowercase();
        // the metas go, no query survives, every declaration says light
        assert!(!ll.contains("<meta"), "{l}");
        assert_eq!(ll.matches("prefers-color-scheme").count(), 2, "{l}"); // the text and the look-alike
        assert!(l.contains("<style media=\"screen and (min-width:600px)\">"));
        assert!(l.contains("<style media=\"(max-width: 0.001px)\">"), "{l}");
        assert!(l.contains("media=\"(max-width: 0.001px)\" href"), "{l}");
        assert!(l.contains("<source media=\"(max-width: 0.001px)\" srcset"), "{l}");
        assert!(l.contains("@media (max-width: 0.001px){.h{"), "{l}");
        assert!(l.contains(":root{color-scheme: light;supported-color-schemes:light dark}body{COLOR-SCHEME: light;margin:0}"), "{l}");
        assert!(l.contains("style=\"color-scheme: light; color:#111\""), "{l}");
        // text and look-alike names stay
        assert!(l.contains(">t (prefers-color-scheme: dark) color-scheme: dark</div>") && l.contains("prefers-color-scheme-x:1"), "{l}");
        // dark: the dark side applies, the light one never does
        let d = resolve_color_scheme_media(AMAZON, true);
        assert!(!d.to_ascii_lowercase().contains("<meta"));
        assert!(d.contains("<style media=\"(min-width: 0px)\">") && d.contains("<source media=\"(min-width: 0px)\""), "{d}");
        assert!(d.contains("@media (min-width: 0px){.h{") && d.contains("COLOR-SCHEME: dark;margin:0}"), "{d}");
        assert!(!d.contains("color-scheme: light"));
    }

    #[test]
    fn unrelated_markup_is_untouched() {
        let h = "<meta name=\"viewport\" content=\"width=device-width\"><p style=\"color:red\">a</p><style media=\"print\">p{}</style><a href=\"x?color-scheme=dark\">c</a>";
        assert_eq!(resolve_color_scheme_media(h, false), h);
        assert_eq!(resolve_color_scheme_media("<p>x</p><style>a{", true), "<p>x</p><style>a{");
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
