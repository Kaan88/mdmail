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
    // "prefers-color-scheme" and "supported-color-schemes" both contain it
    let lower = html.to_ascii_lowercase();
    if !lower.contains("color-scheme") { return html.to_string(); }
    const RAW: &[&str] = &["script", "xmp", "iframe", "noembed", "noframes", "noscript", "textarea", "title"];
    let b = html.as_bytes();
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut i = 0;
    // inside <svg> a `<style/>` is self-closing (in HTML it is not); its content is CSS all the
    // same (an Illustrator `<![CDATA[ … ]]>` section included: the delimiters are no hook)
    let mut svg = 0usize;
    // every offset below is where an ASCII byte stands (`<`, `>`) or the end, so a char boundary
    while let Some(k) = html[i..].find('<').map(|k| k + i) {
        let next = b.get(k + 1).copied();
        let close = next == Some(b'/');
        let n0 = if close { k + 2 } else { k + 1 };
        if !b.get(n0).is_some_and(u8::is_ascii_alphabetic) {
            // a comment ends at `-->` (or `--!>`), any other `<!` or `<?` (and `</` + non-letter) at the next `>`
            let ends = if b[k..].starts_with(b"<!--") {
                comment_end(b, k + 2)
            } else if close || matches!(next, Some(b'!' | b'?')) { b[k..].iter().position(|&c| c == b'>').map(|e| k + e + 1) } else { Some(k + 1) };
            let Some(e) = ends else { break };
            i = e;
            continue;
        }
        let mut j = n0;
        while j < b.len() && !b[j].is_ascii_whitespace() && b[j] != b'/' && b[j] != b'>' { j += 1; }
        let name = &lower[n0..j];
        // a tag the text ends inside is no tag (and nothing after it is one)
        let Some((attrs, gt)) = crate::mailview::tag_attrs(html, j) else { break };
        i = gt + 1;
        if close {
            if name == "svg" { svg = svg.saturating_sub(1); }
            continue;
        }
        // `/>`: the slash ends no attribute value (`<style x=a/>` has a value `a/`)
        let self_closing = gt > 0 && b[gt - 1] == b'/' && attrs.last().map_or(true, |a| a.end < gt);
        for a in &attrs {
            if name == "meta" && a.name == "name" {
                let v = a.value(html).trim().to_ascii_lowercase();
                // an entity can spell the name another way: any with `&` goes too
                if v == "color-scheme" || v == "supported-color-schemes" || v.contains('&') {
                    edits.push((a.start, a.name_end, "data-name".into()));
                }
            } else if (a.name == "media" && matches!(name, "style" | "link" | "source") || a.name == "style") && lower[a.start..a.end].contains("color-scheme") {
                // the value alone: its quotes are the attribute's, not CSS strings
                let v = a.value(html);
                let vs = v.as_ptr() as usize - html.as_ptr() as usize;
                edits.push((vs, vs + v.len(), pin_css(v, dark)));
            }
        }
        if name == "svg" && !self_closing { svg += 1; }
        if name == "style" && !(svg > 0 && self_closing) {
            // raw text up to `</style` + white space, `/` or `>`; unclosed, to the end
            let close_at = end_tag(&lower, i, "style").unwrap_or(b.len());
            if lower[i..close_at].contains("color-scheme") { edits.push((i, close_at, pin_css(&html[i..close_at], dark))); }
            i = close_at;
        } else if RAW.contains(&name) && svg == 0 {
            i = end_tag(&lower, i, name).unwrap_or(b.len());
        }
    }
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

/// Past the end of the comment whose `<!--` opens before `from` (`from` is just after `<!`): the
/// first `-->` or `--!>` (`<!-->` and `<!--->` end at once), one forward pass; None when it never ends.
fn comment_end(b: &[u8], from: usize) -> Option<usize> {
    let mut p = from;
    while p + 2 < b.len() {
        if b[p] == b'-' && b[p + 1] == b'-' {
            if b[p + 2] == b'>' { return Some(p + 3); }
            if p >= from + 2 && b[p + 2] == b'!' && b.get(p + 3) == Some(&b'>') { return Some(p + 4); }
        }
        p += 1;
    }
    None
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
/// Comments and strings are skipped (`css_skip`). A value is plain words up to `;`, `}`, `)`, `{`,
/// `!` or the end (so `@supports (color-scheme: dark)` stays valid and what follows stays whole);
/// one with a function, a string or markup in it (`var(--x, light dark)`) is left as it is.
/// Compares bytes only: the text may hold any UTF-8.
fn pin_css(css: &str, dark: bool) -> String {
    const NAME: &[u8] = b"color-scheme";
    const QUERY: &[u8] = b"prefers-color-scheme";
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
            if b[j..].starts_with(QUERY) {
                j += QUERY.len();
                ws(&mut j);
                if b.get(j) == Some(&b':') {
                    j += 1;
                    ws(&mut j);
                    let scheme = if b[j..].starts_with(b"dark") { Some(true) } else if b[j..].starts_with(b"light") { Some(false) } else { None };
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
        } else if b[i..].starts_with(NAME) && (i == 0 || !(b[i - 1] == b'-' || b[i - 1] == b'_' || b[i - 1].is_ascii_alphanumeric())) {
            let mut j = i + NAME.len();
            ws(&mut j);
            if b.get(j) == Some(&b':') {
                let mut end = j + 1;
                let mut plain = true;
                while end < b.len() {
                    let skip = crate::css_skip(css, end);
                    if skip != end { if b[end] != b'/' { plain = false; } end = skip; continue; }
                    match b[end] {
                        b';' | b'}' | b')' | b'{' | b'!' => break,
                        b'(' | b'<' | b'>' | b'"' | b'\'' | b'\\' => { plain = false; end += 1; }
                        _ => end += 1,
                    }
                }
                if plain {
                    out.push_str(&css[last..i + NAME.len()]);
                    out.push_str(if dark { ":dark" } else { ":light" });
                    last = end;
                }
                i = end;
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
    fn multibyte_text_around_the_hooks_is_safe() {
        // NBSP (Outlook), BOM, CJK, accents: before, between and after the hooks, in blocks and attributes
        let h = "<style>\u{feff}.caf\u{e9}\u{a0}{color:red}\u{a0}:root\u{a0}{color-scheme:light dark}\u{a0}\u{5fae}\u{8f6f}\u{96c5}\u{9ed1}{font-family:\u{5fae}\u{8f6f}\u{96c5}\u{9ed1}}\
\u{a0}@media (prefers-color-scheme: dark){.\u{e9}{color:#fff}}\u{a0}body{color-scheme:dark;font-family:\"\u{5fae}\u{8f6f}\"}\u{a0}</style>\
<p style=\"font-family:\u{5fae}\u{8f6f};color-scheme:\u{a0}dark\u{a0}\">\u{e9}</p><source media=\"\u{a0}(prefers-color-scheme:dark)\u{a0}\"><p\u{a0}style=\"color-scheme:dark\">\u{e9}</p>\u{5fae}<!-- \u{a0} --><style>\u{a0}";
        for dark in [false, true] {
            let o = resolve_color_scheme_media(h, dark);
            let want = if dark { ":dark" } else { ":light" };
            assert!(o.contains(&format!(":root\u{a0}{{color-scheme{want}}}")), "{o}");
            assert!(o.contains(&format!("body{{color-scheme{want};font-family")), "{o}");
            assert!(!o.contains("prefers-color-scheme"), "{o}");
        }
        // no hook: the text comes back as it was, whatever the characters
        let plain = "<style>\u{feff}.caf\u{e9}\u{a0}{color:red}\u{5fae}{a:b}</style><p style=\"x:\u{a0}\u{5fae}\">\u{e9}</p><!--\u{a0}-->";
        assert_eq!(resolve_color_scheme_media(plain, true), plain);
    }

    #[test]
    fn any_mix_of_fragments_neither_panics_nor_changes_what_has_no_hook() {
        let frags = ["<style>", "</style>", "<svg>", "</svg>", "<style/>", "<!--", "-->", "--!>", "<", ">", "\u{a0}", "\u{feff}", "\u{5fae}", "\u{1f600}", "\u{e9}",
            "color-scheme", ":", "dark", "light dark", ";", "{", "}", "(", ")", "!important", "/*", "*/", "\"", "'", "\\", "<![CDATA[", "]]>", "<meta name=color-scheme>",
            "(prefers-color-scheme:", " ", "media=", "<source ", "style=", "<p ", "=", "/"];
        let mut seed = 0x9e3779b97f4a7c15u64;
        for _ in 0..4000 {
            let mut h = String::new();
            for _ in 0..(1 + seed % 24) {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                h.push_str(frags[(seed >> 33) as usize % frags.len()]);
            }
            for dark in [false, true] {
                let o = resolve_color_scheme_media(&h, dark);
                if !h.to_ascii_lowercase().contains("color-scheme") { assert_eq!(o, h); }
            }
        }
    }

    #[test]
    fn a_value_with_a_function_or_a_comment_is_read_whole() {
        let l = resolve_color_scheme_media("<style>:root{color-scheme:var(--mail-scheme, light dark);margin:0}.a{color-scheme: light dark /* ; */ }.b{color-scheme:dark;x:y}</style>", false);
        assert_eq!(l, "<style>:root{color-scheme:var(--mail-scheme, light dark);margin:0}.a{color-scheme:light}.b{color-scheme:light;x:y}</style>");
    }

    #[test]
    fn svg_styles_are_one_css_text() {
        // a `<` in a comment, a CDATA section, `<style x=a/>` (a value `a/`, not self-closing), `<style/>`
        let h = "<svg><style>/* a < b */ .a{color-scheme:dark}@media (prefers-color-scheme:dark){.b{}}</style>\
<style><![CDATA[@media (prefers-color-scheme: dark){.c{}} .d{color-scheme:light dark}]]></style>\
<style x=a/>.e{color-scheme:dark}</style><style/><p>x</p></svg>";
        let l = resolve_color_scheme_media(h, false);
        assert_eq!(l, "<svg><style>/* a < b */ .a{color-scheme:light}@media (min-width:999999px){.b{}}</style>\
<style><![CDATA[@media (min-width:999999px){.c{}} .d{color-scheme:light}]]></style>\
<style x=a/>.e{color-scheme:light}</style><style/><p>x</p></svg>");
    }

    #[test]
    fn many_comments_are_scanned_once() {
        let h = format!("{}<style>a{{color-scheme:dark}}</style>", "<!--[if mso]>x<![endif]-->".repeat(30000));
        let t = std::time::Instant::now();
        let o = resolve_color_scheme_media(&h, false);
        assert!(o.ends_with("<style>a{color-scheme:light}</style>"));
        assert!(t.elapsed() < std::time::Duration::from_secs(5), "{:?}", t.elapsed());
        // `-->` and `--!>`, and the abrupt `<!-->` and `<!--->`
        assert_eq!(resolve_color_scheme_media("<!--->x<!-->y<!-- a --!>z<style>a{color-scheme:dark}</style>", true), "<!--->x<!-->y<!-- a --!>z<style>a{color-scheme:dark}</style>");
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
