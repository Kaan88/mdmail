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

// no spaces: they stand in unquoted attributes too; the never-query is false at any real width
const ALWAYS: &str = "(min-width:0px)";
const NEVER: &str = "(min-width:999999px)";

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

/// Pin everything in a mail that reacts to the colour scheme to the theme the page shows it in
/// (`dark`), so the engine's own setting (WebView2 follows Windows' app mode, WebKit the desktop's)
/// never decides. Bulwark resolveColorSchemeMedia covered the <style> blocks; here also:
/// `(prefers-color-scheme: dark|light)` becomes always/never in <style> blocks and in the `media`
/// attribute of <style>, <link> and <source> (a `<picture>` dark-mode image); `color-scheme`
/// declarations (blocks and `style` attributes) take the page's scheme; `<meta name=color-scheme>`
/// and `supported-color-schemes` lose their `name`. ASCII case-insensitive.
///
/// The text is read as the HTML tokenizer reads it (comments and raw-text elements are skipped)
/// and only ever edited inside an attribute's name or value, or inside CSS text: no edit adds,
/// removes or moves a `<`, `>` or quote, so no two tokens can join and nothing the sanitiser took
/// out can come back. Edits use no spaces, so they hold in unquoted attributes.
pub fn resolve_color_scheme_media(html: &str, dark: bool) -> String {
    let lower = html.to_ascii_lowercase();
    if !lower.contains("color-scheme") && !lower.contains("supported-color-schemes") { return html.to_string(); }
    const RAW: &[&str] = &["script", "xmp", "iframe", "noembed", "noframes", "noscript", "textarea", "title"];
    let b = html.as_bytes();
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut i = 0;
    // inside <svg>, <style> is not raw text: its text is CSS between the tags it holds
    let mut svg = 0usize;
    let mut svg_style = false;
    let mut text_from = 0;
    let css_text = |from: usize, to: usize, edits: &mut Vec<(usize, usize, String)>| {
        if from < to && lower[from..to].contains("color-scheme") { edits.push((from, to, pin_css(&html[from..to], dark))); }
    };
    while let Some(k) = html[i..].find('<').map(|k| k + i) {
        if svg_style { css_text(text_from, k, &mut edits); }
        let next = b.get(k + 1).copied();
        let close = next == Some(b'/');
        let n0 = if close { k + 2 } else { k + 1 };
        if !b.get(n0).is_some_and(u8::is_ascii_alphabetic) {
            // a comment ends at `-->` (or `--!>`), any other `<!` or `<?` (and `</` + non-letter) at the next `>`
            let ends = if lower[k..].starts_with("<!--") {
                [lower[k + 2..].find("-->").map(|e| k + 2 + e + 3), lower[k + 4..].find("--!>").map(|e| k + 4 + e + 4)].into_iter().flatten().min()
            } else if close || matches!(next, Some(b'!' | b'?')) { lower[k..].find('>').map(|e| k + e + 1) } else { Some(k + 1) };
            let Some(e) = ends else { break };
            i = e;
            if e != k + 1 { text_from = e; }
            continue;
        }
        let mut j = n0;
        while j < b.len() && !b[j].is_ascii_whitespace() && b[j] != b'/' && b[j] != b'>' { j += 1; }
        let name = &lower[n0..j];
        // a tag the text ends inside is no tag (and nothing after it is one)
        let Some((attrs, gt)) = crate::mailview::tag_attrs(html, j) else { break };
        i = gt + 1;
        text_from = i;
        if close {
            if name == "svg" { svg = svg.saturating_sub(1); }
            if name == "style" { svg_style = false; }
            continue;
        }
        let self_closing = html[..gt].trim_end().ends_with('/');
        for a in &attrs {
            let text = &html[a.start..a.end];
            if name == "meta" && a.name == "name" {
                let v = a.value(html).trim().to_ascii_lowercase();
                // an entity can spell the name another way: any with `&` goes too
                if v == "color-scheme" || v == "supported-color-schemes" || v.contains('&') {
                    edits.push((a.start, a.name_end, "data-name".into()));
                }
            } else if (a.name == "media" && matches!(name, "style" | "link" | "source") || a.name == "style") && text.to_ascii_lowercase().contains("color-scheme") {
                // the value alone: its quotes are the attribute's, not CSS strings
                let v = a.value(html);
                let vs = v.as_ptr() as usize - html.as_ptr() as usize;
                edits.push((vs, vs + v.len(), pin_css(v, dark)));
            }
        }
        if name == "svg" && !self_closing { svg += 1; }
        if name == "style" {
            if svg > 0 {
                svg_style = !self_closing;
            } else {
                // raw text up to `</style` + white space, `/` or `>`; unclosed, to the end
                let close_at = end_tag(&lower, i, "style").unwrap_or(b.len());
                css_text(i, close_at, &mut edits);
                i = close_at;
                text_from = i;
            }
        } else if RAW.contains(&name) && svg == 0 {
            let close_at = end_tag(&lower, i, name).unwrap_or(b.len());
            i = close_at;
            text_from = i;
        }
    }
    if svg_style { css_text(text_from, b.len(), &mut edits); }
    let mut out = String::with_capacity(html.len());
    let mut last = 0;
    for (s, e, r) in edits {
        if s < last { continue; }
        out.push_str(&html[last..s]);
        out.push_str(&r);
        last = e;
    }
    out.push_str(&html[last..]);
    out
}

/// Where `</name` + white space, `/` or `>` first stands at or after `from`.
fn end_tag(lower: &str, from: usize, name: &str) -> Option<usize> {
    let pat = format!("</{name}");
    let mut at = from;
    while let Some(p) = lower[at..].find(&pat).map(|p| p + at) {
        let after = lower.as_bytes().get(p + pat.len()).copied();
        if after.map_or(true, |c| c == b'>' || c == b'/' || c.is_ascii_whitespace()) { return Some(p); }
        at = p + pat.len();
    }
    None
}

/// One CSS text (a <style> block, a `style` or `media` attribute): `(prefers-color-scheme: x)`
/// becomes always/never, every `color-scheme: …` declaration value takes the page's scheme.
/// Comments and strings are skipped (`css_skip`); a value ends at `;`, `}`, `)`, `{`, `!`, a quote
/// or the end, so what follows it stays whole (`@supports (color-scheme: dark)` stays valid).
fn pin_css(css: &str, dark: bool) -> String {
    const NAME: &str = "color-scheme";
    let lower = css.to_ascii_lowercase();
    let b = lower.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut last = 0;
    let mut i = 0;
    while i < b.len() {
        let skip = crate::css_skip(css, i);
        if skip != i { i = skip; continue; }
        let ws = |j: &mut usize| while *j < b.len() && b[*j].is_ascii_whitespace() { *j += 1; };
        if b[i] == b'(' {
            let mut j = i + 1;
            ws(&mut j);
            if lower[j..].starts_with("prefers-color-scheme") {
                j += "prefers-color-scheme".len();
                ws(&mut j);
                if b.get(j) == Some(&b':') {
                    j += 1;
                    ws(&mut j);
                    let scheme = if lower[j..].starts_with("dark") { Some(true) } else if lower[j..].starts_with("light") { Some(false) } else { None };
                    if let Some(is_dark) = scheme {
                        j += if is_dark { 4 } else { 5 };
                        ws(&mut j);
                        if b.get(j) == Some(&b')') {
                            out.push_str(&css[last..i]);
                            out.push_str(if is_dark == dark { ALWAYS } else { NEVER });
                            i = j + 1;
                            last = i;
                            continue;
                        }
                    }
                }
            }
        } else if lower[i..].starts_with(NAME) && (i == 0 || !(b[i - 1] == b'-' || b[i - 1] == b'_' || b[i - 1].is_ascii_alphanumeric())) {
            let mut j = i + NAME.len();
            ws(&mut j);
            if b.get(j) == Some(&b':') {
                let mut end = j + 1;
                while end < b.len() && !matches!(b[end], b';' | b'}' | b')' | b'{' | b'!' | b'"' | b'\'') { end += 1; }
                out.push_str(&css[last..i + NAME.len()]);
                out.push_str(if dark { ":dark" } else { ":light" });
                i = end;
                last = end;
                continue;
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
        assert_eq!(d, "<style>@media (min-width:0px){a{}} @media (min-width:999999px){b{}}</style><p>(prefers-color-scheme: dark)</p>");
        let l = resolve_color_scheme_media(h, false);
        assert!(l.starts_with("<style>@media (min-width:999999px){a{}} @media (min-width:0px){b{}}"));
        // <style media=…> and several blocks; a <styles> tag is not a style block
        let m = resolve_color_scheme_media("<styles>(prefers-color-scheme: dark)</styles><style type=\"text/css\">(prefers-color-scheme:dark)</style><style>(prefers-color-scheme: light)</style>", true);
        assert_eq!(m, "<styles>(prefers-color-scheme: dark)</styles><style type=\"text/css\">(min-width:0px)</style><style>(min-width:999999px)</style>");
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
        assert!(ll.contains("<meta content=\"light dark\" data-name=\"color-scheme\">") && !ll.contains(" name="), "{l}");
        assert_eq!(ll.matches("prefers-color-scheme").count(), 2, "{l}"); // the text and the look-alike
        assert!(l.contains("<style media=\"screen and (min-width:600px)\">"));
        assert!(l.contains("<style media=\"(min-width:999999px)\">"), "{l}");
        assert!(l.contains("media=\"(min-width:999999px)\" href"), "{l}");
        assert!(l.contains("<source media=\"(min-width:999999px)\" srcset"), "{l}");
        assert!(l.contains("@media (min-width:999999px){.h{"), "{l}");
        assert!(l.contains(":root{color-scheme:light;supported-color-schemes:light dark}body{COLOR-SCHEME:light!important;margin:0}"), "{l}");
        assert!(l.contains("style=\"color-scheme:light; color:#111\""), "{l}");
        // text and look-alike names stay
        assert!(l.contains(">t (prefers-color-scheme: dark) color-scheme: dark</div>") && l.contains("prefers-color-scheme-x:1"), "{l}");
        // dark: the dark side applies, the light one never does
        let d = resolve_color_scheme_media(AMAZON, true);
        assert!(!d.to_ascii_lowercase().contains(" name="));
        assert!(d.contains("<style media=\"(min-width:0px)\">") && d.contains("<source media=\"(min-width:0px)\""), "{d}");
        assert!(d.contains("@media (min-width:0px){.h{") && d.contains("COLOR-SCHEME:dark!important;margin:0}"), "{d}");
        assert!(!d.contains("color-scheme:light"));
    }

    #[test]
    fn unrelated_markup_is_untouched() {
        let h = "<meta name=\"viewport\" content=\"width=device-width\"><p style=\"color:red\">a</p><style media=\"print\">p{}</style><a href=\"x?color-scheme=dark\">c</a>";
        assert_eq!(resolve_color_scheme_media(h, false), h);
        assert_eq!(resolve_color_scheme_media("<p>x</p><style>a{", true), "<p>x</p><style>a{");
    }

    #[test]
    fn no_edit_joins_or_splits_a_tag() {
        // the metas keep their tag: what the sanitiser left around them stays around them
        let h = "<<meta name=\"color-scheme\">link rel=\"preconnect\" href=\"https://t.example/\">";
        let o = resolve_color_scheme_media(h, false);
        assert_eq!(o, "<<meta data-name=\"color-scheme\">link rel=\"preconnect\" href=\"https://t.example/\">");
        assert!(!o.contains("<link"), "{o}");
        for h in ["<a<meta name=color-scheme content=dark>href=\"x\">", "<tem<meta name=\"supported-color-schemes\">plate shadowrootmode=open>",
                  "<im<meta name='color-scheme'>g src=https://t.example/p.png>", "<fo<meta name=\"color&#45;scheme\">rm>"] {
            let o = resolve_color_scheme_media(h, true);
            let tags = |s: &str| s.matches('<').count();
            assert_eq!(tags(&o), tags(h), "{o}");
            assert!(!o.contains("<a href") && !o.contains("<template") && !o.contains("<img") && !o.contains("<form"), "{o}");
            assert_eq!(o.len(), h.len() + o.matches("data-name").count() * 5, "{o}");
        }
    }

    #[test]
    fn comments_strings_and_feature_queries_stay_whole() {
        let h = "<style>/* Apple Mail color-scheme: light dark */ body{background:#fff}\
@supports (color-scheme: dark) { .a{color:#fff} } .footer{color:#555}\
.q::after{content:\"color-scheme: dark\"} @media (prefers-color-scheme:dark){.z{color:red}} /* (prefers-color-scheme: dark) */</style>";
        let l = resolve_color_scheme_media(h, false);
        assert!(l.contains("/* Apple Mail color-scheme: light dark */ body{background:#fff}"), "{l}");
        assert!(l.contains("@supports (color-scheme:light) { .a{color:#fff} } .footer{color:#555}"), "{l}");
        assert!(l.contains("content:\"color-scheme: dark\"}") && l.contains("/* (prefers-color-scheme: dark) */</style>"), "{l}");
        assert!(l.contains("@media (min-width:999999px){.z{color:red}}"), "{l}");
        // the rest of the sheet stays: same braces
        assert_eq!(l.matches('{').count(), h.matches('{').count());
        assert_eq!(l.matches('}').count(), h.matches('}').count());
    }

    #[test]
    fn unquoted_attributes_stay_one_attribute() {
        let h = "<picture><source media=(prefers-color-scheme:dark) srcset=d.png><img src=l.png></picture><style media=(prefers-color-scheme:dark)>a{}</style><body style=color-scheme:dark;background:#fff>x";
        let l = resolve_color_scheme_media(h, false);
        assert_eq!(l, "<picture><source media=(min-width:999999px) srcset=d.png><img src=l.png></picture><style media=(min-width:999999px)>a{}</style><body style=color-scheme:light;background:#fff>x");
        let d = resolve_color_scheme_media(h, true);
        assert!(d.contains("<source media=(min-width:0px) srcset=d.png>") && d.contains("style=color-scheme:dark;background:#fff>"), "{d}");
    }

    #[test]
    fn the_scan_reads_html_as_the_tokenizer_does() {
        // comments and raw-text elements hold no tags; an svg <style/> opens no raw text; an
        // unclosed <style> is still rewritten; a broken tag at the end leaves what came before
        let h = "<!-- <meta name=color-scheme content=dark> --><script type=\"application/ld+json\">{\"a\":\"<style>color-scheme:dark\"}</script>\
<textarea><style>color-scheme:dark</style></textarea><svg><style/><meta name=color-scheme content=dark></svg>\
<style>p{color-scheme:light dark}";
        let l = resolve_color_scheme_media(h, false);
        assert!(l.contains("<!-- <meta name=color-scheme content=dark> -->"), "{l}");
        assert!(l.contains("{\"a\":\"<style>color-scheme:dark\"}</script>") && l.contains("<textarea><style>color-scheme:dark</style></textarea>"), "{l}");
        assert!(l.contains("<svg><style/><meta data-name=color-scheme content=dark></svg>"), "{l}");
        assert!(l.ends_with("<style>p{color-scheme:light}"), "{l}");
        let cut = format!("<style>a{{color-scheme:dark}}</style><p x=\"{}", "y");
        assert_eq!(resolve_color_scheme_media(&cut, false), "<style>a{color-scheme:light}</style><p x=\"y");
        // svg: <style> text is CSS between its tags
        assert_eq!(resolve_color_scheme_media("<svg><style>a{color-scheme:dark}</style></svg><p>x</p>", false), "<svg><style>a{color-scheme:light}</style></svg><p>x</p>");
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
