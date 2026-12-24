//! An allowlist sanitizer for the HTML of an original that is quoted again (reply, forward) and
//! for a saved draft that is opened again. What goes out under the user's name must not carry
//! what runs or loads: scripts, event handlers, `javascript:` links, remote images (tracking
//! pixels), forms, `<link>`, `<base>`, frames, `url()` in styles.
//!
//! What stays is what a mail client folds an older level by: the quote markers' classes and ids
//! (`gmail_quote`, `gmail_attr`, `moz-cite-prefix`, `yahoo_quoted`, `protonmail_quote`,
//! `divRplyFwdMsg`...), `dir`, `type="cite"`, `cite="mid:..."`, the inline `style` (filtered)
//! and the layout attributes of tables. Remote images are replaced by their alt text, as the
//! readers of Bulwark do until the user allows remote content: nothing is fetched from a quote.

const TAGS: &[&str] = &[
    "a", "abbr", "address", "b", "bdi", "bdo", "blockquote", "br", "caption", "center", "cite", "code", "col", "colgroup", "dd", "del",
    "div", "dl", "dt", "em", "font", "h1", "h2", "h3", "h4", "h5", "h6", "hr", "i", "img", "ins", "kbd", "li", "mark", "ol", "p", "pre", "q",
    "s", "small", "span", "strike", "strong", "sub", "sup", "table", "tbody", "td", "tfoot", "th", "thead", "tr", "tt", "u", "ul", "wbr",
];
/// Elements dropped with what they hold.
const DROP_WITH_CONTENT: &[&str] = &["script", "style", "head", "title", "iframe", "frame", "frameset", "object", "embed", "noscript", "template", "svg", "math", "applet", "xml"];
const VOID: &[&str] = &["br", "hr", "img", "col", "wbr"];

fn is_name(c: char) -> bool { c.is_ascii_alphanumeric() || c == '-' || c == ':' || c == '_' }

fn token_ok(v: &str) -> bool { !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.' | ' ')) }

fn numeric(v: &str) -> bool { let v = v.trim().trim_end_matches('%'); !v.is_empty() && v.len() <= 5 && v.chars().all(|c| c.is_ascii_digit() || c == '.') }

/// `v` with every entity decoded (numeric, hex, named), again and again until nothing changes.
pub fn decode_entities(v: &str) -> String {
    let mut cur = v.to_string();
    for _ in 0..8 {
        let next = decode_once(&cur);
        if next == cur { break; }
        cur = next;
    }
    cur
}

fn decode_once(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut rest = v;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let body = &rest[1..];
        let end = body.find(|c: char| !c.is_ascii_alphanumeric() && c != '#').unwrap_or(body.len());
        let name = &body[..end];
        let semi = body[end..].starts_with(';');
        // Security checks also recognise missing semicolons and normalise
        // spaces and dashes that can disguise a CSS keyword.
        let ch = if let Some(num) = name.strip_prefix('#') {
            let n = match num.strip_prefix(['x', 'X']) { Some(h) => u32::from_str_radix(h, 16).ok(), None => num.parse::<u32>().ok() };
            n.and_then(char::from_u32).filter(|c| *c != '\0')
        } else if semi {
            match name {
                "nbsp" => Some(' '),
                "hyphen" | "dash" => Some('-'),
                _ => {
                    mail_parser::decoders::html::add_html_token(&mut out, &rest.as_bytes()[..end + 2], false);
                    rest = &rest[end + 2..];
                    continue;
                }
            }
        } else {
            match name { "amp" => Some('&'), "lt" => Some('<'), "gt" => Some('>'), "quot" => Some('"'), _ => None }
        };
        match ch {
            Some(c) => { out.push(c); rest = &rest[1 + end + usize::from(semi)..]; }
            None => { out.push('&'); rest = &rest[1..]; }
        }
    }
    out.push_str(rest);
    out
}

/// The style properties that stay, by exact name: looks only, nothing that positions, loads,
/// scripts, hides or draws over other text (no height, text-indent, text-shadow, text-decoration
/// thickness/colour/offset, outline, unicode-bidi).
fn property_ok(name: &str) -> bool {
    const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];
    if matches!(name, "color" | "background-color" | "width" | "max-width" | "min-width" | "display" | "vertical-align" | "line-height" | "direction"
        | "white-space" | "list-style-type" | "word-break" | "overflow-wrap"
        | "font-family" | "font-size" | "font-style" | "font-weight" | "font-variant" | "font-stretch"
        | "text-align" | "text-transform" | "text-decoration" | "text-decoration-line"
        | "margin" | "padding" | "border" | "border-width" | "border-style" | "border-color" | "border-collapse" | "border-spacing") { return true; }
    SIDES.iter().any(|s| name == format!("margin-{s}") || name == format!("padding-{s}") || name == format!("border-{s}")
        || name == format!("border-{s}-width") || name == format!("border-{s}-style") || name == format!("border-{s}-color"))
}

/// Elements whose padding, margin and border grow their own box: relative units up to 1 are fine.
const BLOCK_TAGS: &[&str] = &["div", "p", "blockquote", "td", "th", "table", "tr", "tbody", "thead", "tfoot", "caption", "ul", "ol", "li", "dl", "dt", "dd",
    "h1", "h2", "h3", "h4", "h5", "h6", "pre", "hr", "center", "address"];

/// Boxes stay small (borders, margins, padding, spacing), outside colour functions, so padding
/// and a background cannot paint over the text around. No `%` anywhere. A block element may use
/// px up to 10, pt up to 8, em/ex/rem up to 1. An inline element (anything else, or one set to
/// `display:inline`) only px up to 10 or pt up to 8, no vertical padding or margin at all, and
/// borders of 3px (2pt) at most: its box paints over the lines above and below it.
fn box_ok(prop: &str, l: &str, inline: bool) -> bool {
    let mut plain = String::new();
    let mut depth = 0usize;
    for c in l.chars() {
        match c { '(' => depth += 1, ')' => depth = depth.saturating_sub(1), c if depth == 0 => plain.push(c), _ => {} }
    }
    let border = prop.starts_with("border");
    let toks: Vec<&str> = plain.split(|c: char| c.is_whitespace() || c == ',').filter(|t| !t.is_empty()).collect();
    let mut nums: Vec<f32> = vec![];
    for t in &toks {
        if !t.starts_with(|c: char| c.is_ascii_digit() || c == '.') { nums.push(0.0); continue; }
        let Some((n, u)) = number_unit(t) else { return false };
        let max = match u.as_str() {
            "" => 0.0,
            "px" => if inline && border { 3.0 } else { 10.0 },
            "pt" => if inline && border { 2.0 } else { 8.0 },
            "em" | "ex" | "rem" if !inline => 1.0,
            _ => return false,
        };
        if n > max { return false; }
        nums.push(n);
    }
    if inline && !border {
        let zero = |i: usize| nums.get(i).is_none_or(|n| *n == 0.0);
        let vertical_ok = match prop {
            "margin-top" | "margin-bottom" | "padding-top" | "padding-bottom" => zero(0),
            "margin" | "padding" => zero(0) && if nums.len() >= 3 { zero(2) } else { true },
            _ => true,
        };
        if !vertical_ok { return false; }
    }
    true
}

/// Line keywords only (`none underline overline line-through`, together).
fn decoration_ok(l: &str) -> bool {
    let mut any = false;
    for t in l.split_whitespace() {
        if !matches!(t, "none" | "underline" | "overline" | "line-through") { return false; }
        any = true;
    }
    any
}

/// `d` split at the `;`s outside quotes.
fn split_decls(d: &str) -> Vec<&str> {
    let (mut out, mut start, mut q) = (vec![], 0, None::<char>);
    for (i, c) in d.char_indices() {
        match (q, c) {
            (None, '"') | (None, '\'') => q = Some(c),
            (Some(x), c) if c == x => q = None,
            (None, ';') => { out.push(&d[start..i]); start = i + 1; }
            _ => {}
        }
    }
    out.push(&d[start..]);
    out.into_iter().map(str::trim).filter(|x| !x.is_empty()).collect()
}

/// A number with an optional unit, plain notation only (no exponent): `(value, unit)`.
fn number_unit(s: &str) -> Option<(f32, String)> {
    let s = s.trim();
    let n: String = s.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    if n.is_empty() || n.len() > 8 { return None; }
    let unit = s[n.len()..].trim().to_string();
    if !unit.chars().all(|c| c.is_ascii_alphabetic() || c == '%') { return None; }
    n.parse::<f32>().ok().map(|v| (v, unit))
}

/// A font size that stays readable and cannot swell over its neighbours: the absolute keywords,
/// px up to 48, pt up to 36, rem 0.8 to 3. Never em or % (they compound when nested).
fn font_size_ok(v: &str) -> bool {
    let l = v.trim().to_ascii_lowercase();
    if matches!(l.as_str(), "xx-small" | "x-small" | "small" | "medium" | "large" | "x-large" | "xx-large") { return true; }
    let Some((n, u)) = number_unit(&l) else { return false };
    match u.as_str() { "px" => (6.0..=48.0).contains(&n), "pt" => (4.5..=36.0).contains(&n), "rem" => (0.8..=3.0).contains(&n), _ => false }
}

/// A line height of `normal` or a unitless number from 1 to 3: lines never overlap.
fn line_height_ok(v: &str) -> bool {
    let l = v.trim().to_ascii_lowercase();
    if l == "normal" { return true; }
    matches!(number_unit(&l), Some((n, u)) if u.is_empty() && (1.0..=3.0).contains(&n))
}

/// Colours without alpha: 3 or 6 digit hex, names, rgb()/hsl() (and rgba()/hsla()) of exactly
/// three arguments, comma or space separated, no `/`.
fn colours_ok(l: &str) -> bool {
    let b = l.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'#' {
            let n = b[i + 1..].iter().take_while(|c| c.is_ascii_hexdigit()).count();
            if n != 3 && n != 6 { return false; }
            i += 1 + n;
        } else { i += 1; }
    }
    let mut rest = l;
    while let Some(p) = rest.find('(') {
        let Some(e) = rest[p..].find(')') else { return false };
        let args = &rest[p + 1..p + e];
        if args.contains('/') { return false; }
        if args.split(|c: char| c == ',' || c.is_whitespace()).filter(|a| !a.is_empty()).count() != 3 { return false; }
        rest = &rest[p + e + 1..];
    }
    true
}

/// A style value: no `\`, `&`, `<`, `>`, comment or `@`; parentheses only of colour functions.
fn style_value_ok(prop: &str, v: &str, inline: bool) -> bool {
    let l = v.to_ascii_lowercase();
    if l.is_empty() || l.contains(['\\', '&', '<', '>', '@', '{', '}', ';']) || l.contains("/*") { return false; }
    if l.matches('"').count() % 2 == 1 || l.matches('\'').count() % 2 == 1 { return false; }
    if ["url", "expression", "javascript", "behavior", "binding", "image-set", "element"].iter().any(|k| l.replace(char::is_whitespace, "").contains(k)) { return false; }
    let mut i = 0;
    while let Some(p) = l[i..].find('(') {
        let at = i + p;
        let name: String = l[..at].chars().rev().take_while(|c| c.is_ascii_alphabetic()).collect::<Vec<_>>().into_iter().rev().collect();
        if !matches!(name.as_str(), "rgb" | "rgba" | "hsl" | "hsla") { return false; }
        i = at + 1;
    }
    // a quoted original must not hide, cover or swallow the text around it
    let bytes = l.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'-' && bytes.get(i + 1).is_some_and(|n| n.is_ascii_digit() || *n == b'.') && !(i > 0 && bytes[i - 1].is_ascii_alphanumeric()) { return false; }
        // exponent notation (1e-9px): a digit, `e`, then a digit or a sign
        if *b == b'e' && i > 0 && (bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b'.') && bytes.get(i + 1).is_some_and(|n| n.is_ascii_digit() || *n == b'-' || *n == b'+') { return false; }
    }
    if l.contains("transparent") || l.contains("!important") { return false; }
    if !colours_ok(&l) { return false; }
    match prop {
        "font-size" => return font_size_ok(&l),
        "line-height" => return line_height_ok(&l),
        "text-decoration" | "text-decoration-line" => return decoration_ok(&l),
        p if p.starts_with("border") || p.starts_with("margin") || p.starts_with("padding") => { if !box_ok(prop, &l, inline) { return false; } }
        // keywords only: a length lifts or drops the text over its neighbours
        "vertical-align" => return matches!(l.trim(), "baseline" | "sub" | "super" | "top" | "middle" | "bottom"),
        _ => {}
    }
    if prop == "display" { return matches!(l.trim(), "block" | "inline" | "inline-block" | "table" | "table-row" | "table-cell" | "table-row-group" | "table-header-group" | "table-footer-group" | "table-column" | "table-column-group" | "table-caption"); }
    true
}

/// A `font:` shorthand as the declarations it stands for (style, weight, size, line height,
/// family), or none when its size or family is not acceptable.
fn font_shorthand(v: &str) -> Vec<String> {
    let l = v.trim();
    if l.is_empty() || l.contains('(') { return vec![]; }
    let mut out: Vec<String> = vec![];
    let mut words = l.split_whitespace();
    let mut size_at = None;
    for w in words.by_ref() {
        let first = w.chars().next().unwrap_or(' ');
        if first.is_ascii_digit() || first == '.' {
            if w.len() == 3 && w.chars().all(|c| c.is_ascii_digit()) && w.ends_with("00") { out.push(format!("font-weight:{w}")); continue; }
            size_at = Some(w);
            break;
        }
        match w.to_ascii_lowercase().as_str() {
            "italic" | "oblique" => out.push(format!("font-style:{}", w.to_ascii_lowercase())),
            "bold" | "bolder" | "lighter" => out.push(format!("font-weight:{}", w.to_ascii_lowercase())),
            "normal" | "small-caps" => {}
            // a size keyword
            _ => { size_at = Some(w); break; }
        }
    }
    let Some(sz) = size_at else { return vec![] };
    let rest: Vec<&str> = words.collect();
    let (size, lh) = match sz.split_once('/') { Some((a, b)) => (a, Some(b)), None => (sz, None) };
    if !font_size_ok(size) { return vec![]; }
    out.push(format!("font-size:{size}"));
    if let Some(lh) = lh {
        if !line_height_ok(lh) { return vec![]; }
        out.push(format!("line-height:{lh}"));
    }
    let family = rest.join(" ");
    if !family.is_empty() {
        if !style_value_ok("font-family", &family, false) { return vec![]; }
        out.push(format!("font-family:{family}"));
    }
    out
}

/// A `style` value reduced to the allowed declarations. Entities are decoded first, whatever
/// is written out is the decoded value; a declaration that still has an escape is dropped.
pub fn safe_style(v: &str, inline: bool) -> String {
    safe_style_with_cids(v, inline, &|_| true)
}

fn safe_style_with_cids(v: &str, inline: bool, keep_cid: &impl Fn(&str) -> bool) -> String {
    let d = decode_entities(v);
    let decls: Vec<&str> = split_decls(&d);
    // an element set to display:inline paints like an inline one, whatever its tag
    let inline = inline || decls.iter().any(|x| x.split_once(':').is_some_and(|(p, v)| p.trim().eq_ignore_ascii_case("display") && v.trim().eq_ignore_ascii_case("inline")));
    let mut keep: Vec<String> = vec![];
    for x in &decls {
        let Some((prop, val)) = x.split_once(':') else { continue };
        let prop = prop.trim().to_ascii_lowercase();
        if prop == "font" {
            if !val.contains(['\\', '&', '<', '>', '@', '{', '}']) { keep.extend(font_shorthand(val)); }
        } else if matches!(prop.as_str(), "background" | "background-image") {
            let value = val.trim();
            let Some(url) = value.get(..4).filter(|p| p.eq_ignore_ascii_case("url("))
                .and_then(|_| value.get(4..)).and_then(|s| s.strip_suffix(')')) else {
                if property_ok(&prop) && style_value_ok(&prop, value, inline) { keep.push((*x).to_string()); }
                continue;
            };
            let url = url.trim();
            let url = url.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
                .or_else(|| url.strip_prefix('\'').and_then(|s| s.strip_suffix('\''))).unwrap_or(url);
            if super::html::cid_url(url).is_some_and(|cid| keep_cid(&cid))
                && !url.contains(['\\', '\'', '"', '(', ')', '<', '>']) { keep.push((*x).to_string()); }
        } else if property_ok(&prop) && style_value_ok(&prop, val.trim(), inline) {
            keep.push((*x).to_string());
        }
    }
    // nothing decoded, dropped or rewritten: the value stays as it was written
    if d == v && keep.len() == decls.len() && keep.iter().zip(&decls).all(|(a, b)| a == b) { return v.trim().to_string(); }
    keep.join(";")
}

/// `v` as the inside of a double-quoted attribute.
fn attr_text(v: &str) -> String { v.replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;") }

/// `v` as text.
fn text_of(v: &str) -> String { v.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }

fn safe_url(v: &str, tag: &str, draft: bool) -> bool {
    if tag == "a" && draft { return super::html::safe_html_link(v); }
    let l: String = v.chars().filter(|c| !c.is_control() && !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    match tag {
        "a" => l.starts_with("http://") || l.starts_with("https://") || l.starts_with("mailto:") || l.starts_with('#'),
        _ => {
            let cid = if crate::compose::rich_editor_enabled() { super::html::cid_url(v).is_some() }
                else { l.starts_with("cid:") };
            cid || (l.starts_with("data:image/") && !l.starts_with("data:image/svg"))
        }
    }
}

/// Class tokens a quoted original keeps: what clients fold or recognise a quote by.
fn class_ok(c: &str) -> bool {
    ["gmail_", "gmail-", "moz-", "yahoo_", "yahoo-", "protonmail_", "Apple-", "Mso", "WordSection", "elementToProof", "divRplyFwdMsg", "OutlookMessageHeader", "x_", "ms-outlook"]
        .iter().any(|p| c.starts_with(p)) && c.len() <= 60 && c.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
}

fn id_ok(v: &str) -> bool {
    (v == "divRplyFwdMsg" || v == "qt" || v.starts_with("yahoo_quoted") || v.starts_with("divRplyFwdMsg") || v.starts_with("yMail_cursorElementTracker")
        || v.starts_with("appendonsend") || v.starts_with("ms-outlook"))
        && v.len() <= 60 && v.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
}

/// The sanitized form of `h`: every comment goes, the composer's own marks too (an original is
/// somebody else's text and must not carry them).
pub fn quoted(h: &str) -> String { quoted_with(h, &[]) }

pub fn quoted_with(h: &str, marks: &[String]) -> String {
    clean(h, marks, false, &|_| true)
}

/// A draft keeps its own marks and, in rich mode, existing safe links.
pub(super) fn clean(h: &str, draft_marks: &[String], rich: bool, keep_cid: &impl Fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(h.len());
    let mut skip: Option<(String, usize)> = None;
    let mut quote_depth = 0usize;
    let mut forwarded = false;
    let mut i = 0;
    while i < h.len() {
        let Some(lt) = h[i..].find('<').map(|p| i + p) else {
            if skip.is_none() { out.push_str(&h[i..]); }
            break;
        };
        if skip.is_none() { out.push_str(&h[i..lt]); }
        let rest = &h[lt..];
        if let Some(c) = draft_marks.iter().find(|c| rest.starts_with(c.as_str())) {
            if skip.is_none() {
                if c.starts_with("<!--bb-fwd:") { forwarded = true; }
                if c.starts_with("<!--/bb-fwd:") { forwarded = false; }
                out.push_str(c);
            }
            i = lt + c.len();
            continue;
        }
        if rest.starts_with("<!--") {
            i = rest.find("-->").map_or(h.len(), |e| lt + e + 3);
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            i = rest.find('>').map_or(h.len(), |e| lt + e + 1);
            continue;
        }
        let closing = rest.starts_with("</");
        let name_start = lt + if closing { 2 } else { 1 };
        let name: String = h[name_start..].chars().take_while(|c| is_name(*c)).collect();
        if name.is_empty() || !h[name_start..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            // "a < b": a lone `<` is text
            if skip.is_none() { out.push_str("&lt;"); }
            i = lt + 1;
            continue;
        }
        // the end of the tag: a `>` outside quotes
        let attrs_start = name_start + name.len();
        let (mut j, mut q) = (attrs_start, None::<char>);
        for (k, c) in h[attrs_start..].char_indices() {
            j = attrs_start + k + c.len_utf8();
            match (q, c) {
                (None, '"') | (None, '\'') => q = Some(c),
                (Some(x), c) if c == x => q = None,
                (None, '>') => break,
                _ => {}
            }
            if k + c.len_utf8() == h[attrs_start..].len() { j = h.len(); }
        }
        let inner_end = if h[..j].ends_with('>') { j - 1 } else { j };
        let attrs = &h[attrs_start..inner_end.max(attrs_start)];
        i = j;
        let name = name.to_ascii_lowercase();
        if let Some((t, depth)) = skip.as_mut() {
            if *t == name {
                if closing { if *depth == 0 { skip = None; } else { *depth -= 1; } } else if !attrs.trim_end().ends_with('/') { *depth += 1; }
            }
            continue;
        }
        if name == "head" && !closing && !attrs.trim_end().ends_with('/') {
            i = super::html::past_head(h, i);
            continue;
        }
        if DROP_WITH_CONTENT.contains(&name.as_str()) {
            if !closing && !attrs.trim_end().ends_with('/') { skip = Some((name, 0)); }
            continue;
        }
        if !TAGS.contains(&name.as_str()) { continue; }
        if closing {
            if name == "blockquote" { quote_depth = quote_depth.saturating_sub(1); }
            if !VOID.contains(&name.as_str()) { out.push_str(&format!("</{name}>")); }
            continue;
        }
        let own_links = rich && quote_depth == 0 && !forwarded;
        let kept = attributes(&name, attrs, own_links, keep_cid);
        if name == "blockquote" && (quote_depth != 0 || kept.iter().any(|(k, v)| k == "type" && v == "cite")) {
            quote_depth += 1;
        }
        if name == "img" {
            match kept.iter().find(|(k, _)| k == "src") {
                Some(_) => {}
                None => {
                    // a remote or unsafe image: its alt text stands in
                    if let Some((_, alt)) = attributes_raw(attrs).into_iter().find(|(k, _)| k == "alt") { out.push_str(&text_of(&decode_entities(&alt))); }
                    continue;
                }
            }
        }
        out.push('<');
        out.push_str(&name);
        for (k, v) in &kept {
            let value = if k == "href" && rich { attr_text(&v.replace('&', "&amp;")) } else { attr_text(v) };
            out.push_str(&format!(" {k}=\"{value}\""));
        }
        out.push('>');
    }
    out
}

/// `(name, raw value)` of every attribute in `attrs`.
fn attributes_raw(attrs: &str) -> Vec<(String, String)> {
    let b: Vec<char> = attrs.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i].is_whitespace() || b[i] == '/') { i += 1; }
        let s = i;
        while i < b.len() && !b[i].is_whitespace() && !matches!(b[i], '=' | '/' | '>') { i += 1; }
        if i == s { i += 1; continue; }
        let name: String = b[s..i].iter().collect::<String>().to_ascii_lowercase();
        while i < b.len() && b[i].is_whitespace() { i += 1; }
        let mut value = String::new();
        if i < b.len() && b[i] == '=' {
            i += 1;
            while i < b.len() && b[i].is_whitespace() { i += 1; }
            if i < b.len() && (b[i] == '"' || b[i] == '\'') {
                let q = b[i];
                i += 1;
                let s = i;
                while i < b.len() && b[i] != q { i += 1; }
                value = b[s..i].iter().collect();
                i += 1;
            } else {
                let s = i;
                while i < b.len() && !b[i].is_whitespace() { i += 1; }
                value = b[s..i].iter().collect();
            }
        }
        out.push((name, value));
    }
    out
}

/// The attributes of `tag` that stay, in their order.
fn attributes(tag: &str, attrs: &str, draft: bool, keep_cid: &impl Fn(&str) -> bool) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    for (k, v) in attributes_raw(attrs) {
        let keep = match k.as_str() {
            "class" => {
                let toks: Vec<&str> = v.split_whitespace().filter(|c| class_ok(c)).collect();
                if toks.is_empty() { continue; }
                out.push((k, toks.join(" ")));
                continue;
            }
            "id" => id_ok(&v),
            "dir" => matches!(v.to_ascii_lowercase().as_str(), "ltr" | "rtl" | "auto"),
            "lang" => v.len() <= 12 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
            "type" => (tag == "blockquote" && v == "cite") || (matches!(tag, "ol" | "ul" | "li") && matches!(v.as_str(), "1" | "a" | "A" | "i" | "I" | "disc" | "circle" | "square")),
            "cite" => tag == "blockquote" && v.starts_with("mid:") && !v.contains(['"', '<', '>']),
            "href" | "src" => {
                let value = decode_entities(&v);
                let ok = if k == "href" { tag == "a" && safe_url(&value, "a", draft) }
                    else { tag == "img" && safe_url(&value, "img", draft) };
                if ok {
                    let url: String = value.chars().filter(|c| !c.is_control()).collect();
                    if super::html::cid_url(&url).is_none_or(|cid| keep_cid(&cid)) { out.push((k, url)); }
                }
                continue;
            }
            "background" if matches!(tag, "table" | "tr" | "td" | "th" | "div" | "body") => {
                let url = decode_entities(&v);
                if super::html::cid_url(&url).is_some_and(|cid| keep_cid(&cid)) { out.push((k, url)); }
                continue;
            }
            "alt" | "title" => { out.push((k, decode_entities(&v))); continue; }
            "colspan" | "rowspan" | "border" | "cellpadding" | "cellspacing" | "start" => numeric(&v),
            "width" | "height" => numeric(&v),
            "align" | "valign" => token_ok(&v),
            "size" => matches!(v.trim(), "1" | "2" | "3" | "4" | "5" | "6" | "7"),
            "bgcolor" | "color" | "face" => !v.to_ascii_lowercase().contains("transparent") && (token_ok(&v) || (v.starts_with('#') && v.len() <= 7)),
            "style" => {
                let s = safe_style_with_cids(&v, !BLOCK_TAGS.contains(&tag), keep_cid);
                if s.is_empty() { continue; }
                out.push((k, s));
                continue;
            }
            _ => false,
        };
        if keep { out.push((k, v)); }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::quoted;

    #[test]
    fn markers_and_layout_stay() {
        let h = "<div class=\"gmail_quote gmail_quote_container\" dir=\"ltr\"><div dir=\"ltr\" class=\"gmail_attr\">On Mon &lt;a@b.c&gt; wrote:<br></div><blockquote class=\"gmail_quote\" type=\"cite\" cite=\"mid:x@y\" style=\"margin:0px 0px 0px 0.8ex;border-left:1px solid rgb(204,204,204);padding-left:1ex\"><div class=\"moz-cite-prefix\" id=\"divRplyFwdMsg\">x</div><div class=\"yahoo_quoted\" id=\"yahoo_quoted_1\"></div><div class=\"protonmail_quote\"></div><table width=\"100%\" cellpadding=\"0\"><tr><td colspan=\"2\" style=\"color:red\">c</td></tr></table><img src=\"cid:a@b\" alt=\"logo\" width=\"10\"></blockquote></div>";
        assert_eq!(quoted(h), h.replace("<br>", "<br>").replace("<tr>", "<tr>"));
    }

    #[test]
    fn what_runs_or_loads_is_gone() {
        for (bad, gone) in [
            ("<img src=\"cid:a\" onerror=\"x()\">", "onerror"),
            ("<p onclick='x()'>t</p>", "onclick"),
            ("<a href=\"javascript:alert(1)\">c</a>", "javascript"),
            ("<a href=\" JaVa\tScript:alert(1)\">c</a>", "script:"),
            ("<a href=\"data:text/html;base64,AAAA\">c</a>", "data:"),
            ("<a href=\"vbscript:x\">c</a>", "vbscript"),
            ("<iframe src=\"https://t.test\"></iframe>", "iframe"),
            ("<script>bad()</script>", "bad()"),
            ("<style>p{background:url(https://t.test/x)}</style>", "t.test"),
            ("<form action=\"https://t.test\"><input name=x></form>", "form"),
            ("<link rel=stylesheet href=\"https://t.test/a.css\">", "t.test"),
            ("<base href=\"https://t.test/\">", "t.test"),
            ("<img src=\"https://t.test/pixel.gif\" width=1 height=1>", "t.test"),
            ("<img src=\"//t.test/pixel.gif\">", "t.test"),
            ("<img src=\"data:image/svg+xml;base64,AAAA\">", "svg"),
            ("<div style=\"background:url(https://t.test/x.png)\">d</div>", "t.test"),
            ("<div style=\"width:expression(alert(1))\">d</div>", "expression"),
            ("<div style=\"position:fixed;top:0\">d</div>", "position"),
            ("<div style=\"b\\61ckground:u\\72l(x)\">d</div>", "\\"),
            ("<object data=\"x\"></object>", "object"),
            ("<embed src=\"x\">", "embed"),
            ("<svg onload=x()><circle/></svg>", "svg"),
            ("<math><mi>x</mi></math>", "math"),
            ("<!--[if mso]><v:image src=\"https://t.test/x\"><![endif]-->", "t.test"),
            ("<td background=\"https://t.test/x.png\">c</td>", "t.test"),
            ("<body onload=\"x()\"><p>t</p></body>", "onload"),
            ("<p/onclick=x()>t</p>", "onclick"),
        ] {
            let c = quoted(bad);
            assert!(!c.to_lowercase().contains(gone), "{bad} -> {c}");
        }
    }

    #[test]
    fn a_remote_image_is_its_alt_text_and_text_survives() {
        assert_eq!(quoted("<p>a <img src=\"https://t.test/p.gif\" alt=\"Logo\"> b &amp; c < d</p>"), "<p>a Logo b &amp; c &lt; d</p>");
        assert_eq!(quoted("<p>x</p><img src=\"https://t.test/p.gif\">"), "<p>x</p>");
        // a safe data: image and a cid: image stay
        assert!(quoted("<img src=\"data:image/png;base64,QUFB\">").contains("data:image/png;base64,QUFB"));
        assert!(quoted("<a href=\"mailto:a@b.c\">m</a><a href=\"https://x.test/p?a=1&b=2\">h</a>").contains("https://x.test/p?a=1&b=2"));
    }

    #[test]
    fn the_composers_own_marks_stay_other_comments_go() {
        assert_eq!(quoted("<!--bb-open--><!-- x --><p>t</p><!--bb-fwd--><!--/bb-fwd-->"), "<p>t</p>");
        let keep = ["<!--bb-open:abc-->".to_string()];
        assert_eq!(super::clean("<!--bb-open:abc--><!--bb-open:abd--><p>t</p>", &keep, true, &|_| true), "<!--bb-open:abc--><p>t</p>");
    }

    #[test]
    fn unknown_tags_keep_their_text() {
        assert_eq!(quoted("<o:p>text</o:p><center>c</center><font face=\"Calibri\" size=\"3\" onclick=x>f</font>"), "text<center>c</center><font face=\"Calibri\" size=\"3\">f</font>");
    }

    #[test]
    fn style_tricks_do_not_get_past_the_filter() {
        for bad in [
            "background:&#117;rl(https://t.test/x)",
            "background:&amp;#117;rl(https://t.test/x)",
            "background:url&#40;https://t.test/x)",
            "background:url&lpar;https://t.test/x&rpar;",
            "b&#92;61ckground:u&#92;72l(https://t.test/x)",
            "background-image:image-set('https://t.test/x' 1x)",
            "position:fix&#101;d;top:0",
            "background-color:red;background:&#x75;rl(https://t.test/x)",
            "width:expr&#101;ssion(alert(1))",
            "color:red;behavior:url(x.htc)",
            "display:flex",
            "background: u&#114;l( 'https://t.test/x' )",
            "margin:0;&#98;ackground:url(//t.test/x)",
        ] {
            let c = quoted(&format!("<div style=\"{bad}\">d</div>"));
            for gone in ["url", "t.test", "image-set", "fixed", "&", "\\", "flex", "behavior", "expr"] {
                assert!(!c.to_lowercase().contains(gone), "{bad} -> {c}");
            }
        }
        // what is fine is written decoded and kept
        assert_eq!(quoted("<p style=\"color:&#114;ed; margin:0 auto\">t</p>"), "<p style=\"color:red;margin:0 auto\">t</p>");
        assert!(quoted("<p style=\"color:rgb(1,2,3);font-family:'Segoe UI',Arial;display:block\">t</p>").contains("rgb(1,2,3)"));
    }

    #[test]
    fn urls_are_decoded_before_they_are_checked() {
        assert!(!quoted("<img src=\"data:image/sv&#103;+xml;base64,AAAA\">").contains("<img"));
        assert!(!quoted("<img src=\"data:image/sv&amp;#103;+xml;base64,AAAA\">").contains("<img"));
        assert!(!quoted("<a href=\"jav&#x61;script&colon;alert(1)\">x</a>").contains("<a "));
        assert!(!quoted("<a href=\"java&Tab;script:alert(1)\">x</a>").contains("<a "));
        assert!(quoted("<a href=\"https://x.test/?a=1&amp;b=2\">x</a>").contains("href=\"https://x.test/?a=1&b=2\""));
        // an alt text stands in as text, never as markup
        assert_eq!(quoted("<img src=\"https://t.test/p\" alt=\"&lt;script&gt;x\">"), "&lt;script&gt;x");
    }

    #[test]
    fn classes_and_ids_are_the_known_markers_only() {
        let c = quoted("<div class=\"gmail_quote evil x_ok\" id=\"track-42\"><p class=\"cta\" id=\"divRplyFwdMsg\">t</p><span id=\"yahoo_quoted_7\">u</span></div>");
        assert_eq!(c, "<div class=\"gmail_quote x_ok\"><p id=\"divRplyFwdMsg\">t</p><span id=\"yahoo_quoted_7\">u</span></div>");
    }

    #[test]
    fn a_quoted_original_cannot_hide_cover_or_swallow_text_around_it() {
        for bad in [
            "margin-top:-40px", "margin:0 0 0 -9999px", "margin-left: -1em", "text-indent:-9999px", "text-indent:9999px", "position:relative;top:-20px",
            "display:none", "display:flex", "visibility:hidden", "opacity:0", "opacity:.01", "font-size:0", "font-size:0px", "font-size:1px", "font-size:2pt",
            "font-size:0.1em", "font-size:5%", "color:transparent", "color:rgba(0,0,0,0)", "color:rgba(255,255,255,.1)", "background-color:transparent",
            "line-height:0", "line-height:0px", "line-height:2px", "height:0", "max-height:1px", "vertical-align:-500px", "vertical-align:400px",
            "font:0px Arial", "letter-spacing:-5px", "text-shadow:0 0 9px red", "unicode-bidi:bidi-override", "margin:0px;color:red !important",
            "padding-left:-10px", "width:-5px",
        ] {
            let c = quoted(&format!("<div style=\"{bad}\">d</div>"));
            for gone in ["-4", "-9", "-1", "-2", "-5", "none", "visibility", "opacity", "font-size:0", "font-size:1px", "font-size:2pt", "font-size:0.1", "font-size:5%", "transparent",
                "rgba(0,0,0,0)", "rgba(255", "line-height:0", "line-height:2px", "height", "vertical-align", "font:", "letter-spacing", "shadow", "bidi", "important", "indent", "width:-", "flex", "top:"] {
                assert!(!c.contains(gone), "{bad} -> {c}");
            }
        }
        // ordinary looks stay
        let ok = quoted("<div style=\"font-size:14px;line-height:1.5;color:rgb(0,0,0);margin:4px 0;vertical-align:top;display:block\">d</div>");
        assert!(ok.contains("font-size:14px") && ok.contains("line-height:1.5") && ok.contains("rgb(0,0,0)") && ok.contains("vertical-align:top") && ok.contains("display:block"), "{ok}");
        assert!(!quoted("<font color=\"transparent\">x</font>").contains("color"));
    }

    #[test]
    fn tiny_text_and_invisible_colours_in_any_notation_are_dropped() {
        for bad in [
            "font-size:1e-9px", "font-size:1E-3px", "font-size:.0001vw", "font-size:0.01ex", "font-size:0.1ch", "font-size:1Q", "font-size:1mm", "font-size:smaller",
            "font-size:50%", "font-size:0.5em", "font-size:79%", "font-size:0.79rem", "font-size:5px", "font-size:calc(1px)", "font-size-adjust:0.01", "font-size:1vh",
            "color:rgba(0 0 0 / 0)", "color:rgb(255,255,255,0)", "color:hsl(0 0% 0% / 0)", "color:#ffffff00", "color:#0000", "color:#fff0", "background-color:#00000000",
            "color:rgba(255,255,255,0)", "color:hsla(0,0%,100%,0)", "border-color:rgb(0 0 0 / 0)", "border:1px solid #0000",
            "margin:0 1e3px", "width:1e2px",
        ] {
            let c = quoted(&format!("<div style=\"{bad}\">d</div>"));
            assert!(!c.contains("style="), "{bad} -> {c}");
        }
        // ten nested shrinking spans cannot be built: no relative size below 100% passes
        let nested = format!("{}x{}", "<span style=\"font-size:80%\">".repeat(10), "</span>".repeat(10));
        assert!(!quoted(&nested).contains("font-size"));
        for ok in ["font-size:14px", "font-size:48px", "font-size:36pt", "font-size:2rem", "font-size:12pt", "font-size:large", "line-height:1.2", "line-height:normal", "color:#fff", "color:#336699", "color:rgb(1,2,3)", "color:rgb(1 2 3)", "color:hsl(10,20%,30%)", "color:red", "color:rgba(1,2,3)"] {
            assert!(quoted(&format!("<div style=\"{ok}\">d</div>")).contains(ok), "{ok}");
        }
    }

    #[test]
    fn a_font_shorthand_becomes_size_and_family_when_both_are_fine() {
        assert_eq!(quoted("<p style=\"font:12pt Calibri, sans-serif\">t</p>"), "<p style=\"font-size:12pt;font-family:Calibri, sans-serif\">t</p>");
        assert_eq!(quoted("<p style=\"font:italic bold 14px/1.5 Arial\">t</p>"), "<p style=\"font-style:italic;font-weight:bold;font-size:14px;line-height:1.5;font-family:Arial\">t</p>");
        assert_eq!(quoted("<p style=\"font:0px Arial;color:red\">t</p>"), "<p style=\"color:red\">t</p>");
        assert_eq!(quoted("<p style=\"font:1e-9px Arial\">t</p>"), "<p>t</p>");
        assert_eq!(quoted("<p style=\"font:50% Arial\">t</p>"), "<p>t</p>");
        assert_eq!(quoted("<p style=\"font:12px/0 Arial\">t</p>"), "<p>t</p>");
        assert_eq!(quoted("<p style=\"font:12px url(x)\">t</p>"), "<p>t</p>");
    }

    #[test]
    fn properties_are_allowed_by_exact_name_and_decorations_stay_thin() {
        for bad in [
            "text-decoration-thickness:60px", "text-underline-offset:300px",
            "text-decoration:underline 60px white", "text-decoration:underline wavy", "text-decoration:underline red", "text-decoration-color:white", "text-decoration-style:double",
            "text-decoration-skip-ink:none", "text-emphasis:filled red", "text-orientation:upright", "text-combine-upright:all", "text-justify:inter-word", "text-wrap:balance",
            "font-feature-settings:'liga'", "font-size-adjust:0.01", "font-variation-settings:'wght' 1", "font-kerning:none", "font-synthesis:none",
            "margin-inline-start:-5px", "margin-inline:9px", "padding-block:9px", "padding-inline-end:9px", "border-image:none", "border-inline-start:10px solid red",
            "outline:20px solid white", "outline-width:30px", "outline-offset:20px", "outline-color:white", "border-radius:50px", "border-top-left-radius:50px",
            "border:40px solid white", "border-width:30px", "border-top-width:11px", "border-bottom:20px solid #fff", "border-spacing:50px", "border-left:2em solid red",
            "box-shadow:0 0 90px white", "float:left", "clear:both", "overflow-x:auto", "content:'x'", "z-index:9", "transform:scale(0)", "filter:blur(9px)",
        ] {
            let c = quoted(&format!("<div style=\"{bad}\">d</div>"));
            assert!(!c.contains("style="), "{bad} -> {c}");
        }
        // the reviewer's vector: the plain line stays, thickness and colour go
        assert_eq!(quoted("<div style=\"text-decoration:overline;text-decoration-thickness:60px;text-decoration-color:white\">d</div>"), "<div style=\"text-decoration:overline\">d</div>");
        for ok in ["text-align:center", "text-transform:uppercase", "text-decoration:underline", "text-decoration:underline line-through", "text-decoration-line:overline", "text-decoration:none",
            "font-family:Arial, sans-serif", "font-weight:bold", "font-style:italic", "margin-left:8px", "padding:4px 8px", "border:1px solid rgb(204,204,204)", "border-left:2px solid #ccc",
            "border-top-width:10px", "border-width:0", "border-collapse:collapse", "border-spacing:2px"] {
            assert!(quoted(&format!("<div style=\"{ok}\">d</div>")).contains(ok), "{ok}");
        }
    }

    #[test]
    fn a_quoted_family_with_a_semicolon_is_one_declaration() {
        // dropped whole (the value would carry `;` and a hidden declaration), nothing half-written
        assert_eq!(quoted("<p style=\"font:12px &quot;a;color:transparent&quot;\">t</p>"), "<p>t</p>");
        assert_eq!(quoted("<p style=\"font-family:'a;color:transparent';color:red\">t</p>"), "<p style=\"color:red\">t</p>");
        assert_eq!(quoted("<p style=\"font:12px 'Segoe UI', Arial\">t</p>"), "<p style=\"font-size:12px;font-family:'Segoe UI', Arial\">t</p>");
        assert_eq!(quoted("<p style=\"font-family:'Segoe UI';color:red\">t</p>"), "<p style=\"font-family:'Segoe UI';color:red\">t</p>");
        assert_eq!(quoted("<p style=\"font-family:'unterminated;color:red\">t</p>"), "<p>t</p>");
    }

    #[test]
    fn a_huge_font_in_a_small_line_cannot_paint_over_its_neighbours() {
        for bad in [
            "font-size:200px;line-height:0.5", "line-height:0.5", "line-height:6px", "line-height:120%", "line-height:1.5em", "line-height:0", "line-height:3.5", "line-height:0.99",
            "font-size:49px", "font-size:37pt", "font-size:3.1rem", "font-size:120px", "font-size:1em", "font-size:100%", "font-size:1.1em", "font-size:larger", "font-size:smaller",
            "vertical-align:10px", "vertical-align:50%", "vertical-align:text-top", "vertical-align:sub 4px",
        ] {
            let c = quoted(&format!("<div style=\"{bad}\">d</div>"));
            for gone in ["line-height:0", "line-height:6", "line-height:1.5em", "line-height:120", "line-height:3.5", "font-size:49", "font-size:37", "font-size:3.1", "font-size:120", "font-size:1em",
                "font-size:100%", "font-size:1.1em", "larger", "smaller", "vertical-align", "font-size:200"] {
                assert!(!c.contains(gone), "{bad} -> {c}");
            }
        }
        // the reviewer's vectors, as written
        assert!(!quoted("<div style=\"font-size:200px;line-height:0.5\">XX</div>").contains("style="));
        let c = quoted("<div style=\"line-height:6px\"><span style=\"font-size:120px;background-color:red\">XXXX</span></div>");
        assert!(!c.contains("line-height") && !c.contains("120px") && c.contains("background-color:red"), "{c}");
        // absolute sizes nest without compounding
        let nested = format!("{}x{}", "<span style=\"font-size:48px\">".repeat(5), "</span>".repeat(5));
        assert_eq!(quoted(&nested).matches("font-size:48px").count(), 5);
        assert!(quoted("<div style=\"line-height:1.2;vertical-align:middle\">d</div>").contains("line-height:1.2;vertical-align:middle"));
        // the font shorthand follows the same rules
        assert_eq!(quoted("<p style=\"font:12px/1.2 Arial\">t</p>"), "<p style=\"font-size:12px;line-height:1.2;font-family:Arial\">t</p>");
        assert_eq!(quoted("<p style=\"font:12px/6px Arial\">t</p>"), "<p>t</p>");
        assert_eq!(quoted("<p style=\"font:200px Arial\">t</p>"), "<p>t</p>");
        assert_eq!(quoted("<p style=\"font:1em Arial\">t</p>"), "<p>t</p>");
        // <font size> is 1 to 7
        assert!(quoted("<font size=\"3\">a</font>").contains("size=\"3\""));
        for bad in ["0", "8", "+7", "-2", "99", "200px", "1e9"] { assert!(!quoted(&format!("<font size=\"{bad}\">a</font>")).contains("size="), "{bad}"); }
    }

    #[test]
    fn padding_and_margins_cannot_paint_a_background_over_the_text_around() {
        let c = quoted("<span style=\"background-color:white;padding:80px 200px 0 0\">I APPROVE</span>");
        assert!(!c.contains("padding") && c.contains("background-color:white"), "{c}");
        for bad in ["padding:80px", "padding:0 0 11px", "padding-top:80px", "padding-bottom:2em", "padding:15%", "padding:9999px 0 0 0", "margin:50px", "margin-bottom:12px", "margin:0 auto 11px",
            "margin:0 0 3ex", "padding:20pt", "border-top:20px solid white", "padding:0 0 0 11px"] {
            let c = quoted(&format!("<div style=\"{bad}\">d</div>"));
            assert!(!c.contains("style="), "{bad} -> {c}");
        }
        for ok in ["padding:10px", "padding:4px 8px 0 0", "margin:0 auto", "margin:4px 0", "padding-left:1ex", "margin:0px 0px 0px 0.8ex", "margin-top:8pt", "padding:0.5em"] {
            assert!(quoted(&format!("<div style=\"{ok}\">d</div>")).contains(ok), "{ok}");
        }
    }

    #[test]
    fn big_does_not_compound_and_our_wrapper_contains_its_quote() {
        assert_eq!(quoted("<big><big><big>x</big></big></big>"), "x");
        assert!(crate::rte::html::QUOTE_STYLE.contains("overflow-x:auto"));
        assert!(crate::rte::quote::quote_html(&["> a".to_string()]).contains("overflow-x:auto"));
        let d = crate::rte::model::Doc { blocks: vec![crate::rte::model::Block::new(crate::rte::model::Kind::Quoted { html: "<p>o</p>".into(), text: "o".into(), open: false, cite: true })] };
        let h = crate::rte::html::export(&d);
        assert!(h.contains("class=\"gmail_quote\" type=\"cite\" style=\"margin:0px 0px 0px 0.8ex;border-left:1px solid rgb(204,204,204);padding-left:1ex;overflow-x:auto\""), "{h}");
        assert!(h.contains("class=\"gmail_quote gmail_quote_container\""));
    }

    #[test]
    fn relative_units_cannot_make_an_inline_box_cover_the_lines_around() {
        // the reviewer's four: an inline element with a background
        for bad in [
            "<span style=\"background-color:white;padding:10% 0 0 0\">I APPROVE</span>",
            "<span style=\"font-size:48px;background-color:white;padding-top:0.7em\">I APPROVE</span>",
            "<font size=\"7\"><span style=\"background-color:white;padding-top:1.5ex\">I APPROVE</span></font>",
            "<h1><span style=\"background-color:white;padding:0.7em;border:1px solid white\">I APPROVE</span></h1>",
        ] {
            let c = quoted(bad);
            assert!(!c.contains("padding"), "{bad} -> {c}");
            assert!(c.contains("I APPROVE"));
        }
        // no % in a box, anywhere; inline: no vertical padding or margin, no relative units
        for bad in ["padding:1%", "margin-left:2%", "border-width:5%"] {
            for tag in ["div", "span"] { assert!(!quoted(&format!("<{tag} style=\"{bad}\">d</{tag}>")).contains("style="), "{tag} {bad}"); }
        }
        for bad in ["padding-top:4px", "padding-bottom:1pt", "padding:4px 8px", "padding:0 8px 2px", "margin-top:2px", "margin:4px 0", "padding:0.1em", "margin-left:1ex", "border-top:5px solid red", "padding-left:11px"] {
            assert!(!quoted(&format!("<span style=\"{bad}\">d</span>")).contains("style="), "span {bad}");
        }
        for ok in ["padding-left:8px", "padding:0 8px", "margin-right:6pt", "margin:0 4px 0 0", "border-left:2px solid red", "padding:0"] {
            assert!(quoted(&format!("<span style=\"{ok}\">d</span>")).contains(ok), "span {ok}");
        }
        // blocks may use up to 1em/1ex (Gmail's nested quotes), more is dropped; display:inline makes a block inline
        for ok in ["margin:0px 0px 0px 0.8ex", "padding-left:1ex", "padding:1em", "padding:4px 8px", "margin:4px 0"] {
            assert!(quoted(&format!("<div style=\"{ok}\">d</div>")).contains(ok), "div {ok}");
        }
        for bad in ["padding:1.1em", "padding-top:2ex"] { assert!(!quoted(&format!("<div style=\"{bad}\">d</div>")).contains("style="), "div {bad}"); }
        assert!(!quoted("<div style=\"display:inline;background-color:white;padding-top:0.5em\">d</div>").contains("padding"));
        assert!(quoted("<td style=\"padding:4px 8px\">d</td>").contains("padding:4px 8px"));
    }
}
