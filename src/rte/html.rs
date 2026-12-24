//! HTML in (tolerant subset parser for replies, drafts, templates, signatures, pasted
//! HTML) and email-safe HTML out (inline styles), plus the text/plain rendering.
use super::model::*;
use std::sync::Arc;

// ---------------------------------------------------------------- tokenizer

#[derive(Debug)]
enum Tok {
    Open { name: String, attrs: Vec<(String, String)>, self_close: bool, span: std::ops::Range<usize>,
        raw_style: Option<std::ops::Range<usize>> },
    Close(String),
    Text(String),
}

/// Decode just once for display. A bounded scan also keeps a run of stray
/// ampersands linear. Unknown names stay exactly as written.
pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') { return s.to_owned(); }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.bytes().take(34).position(|b| b == b';');
        if let Some(e) = end.filter(|&e| !rest[1..e].contains('&')) {
            mail_parser::decoders::html::add_html_token(&mut out, &rest.as_bytes()[..=e], false);
            rest = &rest[e + 1..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

/// First byte past a tag, ignoring '>' inside attribute values.
pub(crate) fn past_tag(h: &str, start: usize) -> usize {
    let mut quote = None;
    for (i, b) in h[start + 1..].bytes().enumerate() {
        match (quote, b) {
            (None, b'"' | b'\'') => quote = Some(b),
            (Some(q), _) if q == b => quote = None,
            (None, b'>') => return start + i + 2,
            _ => {}
        }
    }
    h.len()
}

/// Return the body opener or the position after </head>. A body tag in
/// script text, CSS, an attribute or a comment isn't a boundary.
pub(crate) fn past_head(h: &str, mut at: usize) -> usize {
    while let Some(i) = h[at..].find('<').map(|n| n + at) {
        let tag = &h[i..];
        if tag.starts_with("<!--") {
            at = tag.find("-->").map_or(h.len(), |n| i + n + 3);
            continue;
        }
        let name = tag[1..].split(|c: char| c.is_ascii_whitespace() || c == '>').next().unwrap_or("");
        if name.eq_ignore_ascii_case("body") { return i; }
        at = past_tag(h, i);
        if name.eq_ignore_ascii_case("/head") { return at; }
        if ["script", "style", "title", "xml", "noscript", "template"].iter().any(|t| t.eq_ignore_ascii_case(name)) {
            let Some(close) = raw_close(h, at, name) else { return h.len() };
            at = past_tag(h, close);
        }
    }
    h.len()
}

fn raw_close(h: &str, at: usize, name: &str) -> Option<usize> {
    h[at..].match_indices("</").map(|(i, _)| at + i).find(|&i| {
        let end = i + 2 + name.len();
        h.get(i + 2..end).is_some_and(|s| s.eq_ignore_ascii_case(name))
            && h.as_bytes().get(end).is_some_and(|b| b.is_ascii_whitespace() || *b == b'>')
    })
}

fn tokenize(h: &str) -> Vec<Tok> { tokenize_with_raw_tags(h, false) }

fn tokenize_with_raw_tags(h: &str, preserve_raw_tags: bool) -> Vec<Tok> {
    tokenize_html(h, preserve_raw_tags, false)
}

fn tokenize_html(h: &str, preserve_raw_tags: bool, scan_head: bool) -> Vec<Tok> {
    let mut out = vec![];
    let b = h.as_bytes();
    let mut i = 0;
    while i < b.len() {
        #[cfg(test)]
        super::work::step();
        if b[i] == b'<' {
            let start = i;
            if h[i..].starts_with("<!--") {
                i = h[i..].find("-->").map(|e| i + e + 3).unwrap_or(b.len());
                continue;
            }
            if h[i..].starts_with("<!") || h[i..].starts_with("<?") {
                i = h[i..].find('>').map(|e| i + e + 1).unwrap_or(b.len());
                continue;
            }
            // find the end of the tag, respecting quotes
            let mut j = i + 1;
            let mut q: Option<u8> = None;
            while j < b.len() {
                match (q, b[j]) {
                    (None, b'"') | (None, b'\'') => q = Some(b[j]),
                    (Some(c), x) if c == x => q = None,
                    (None, b'>') => break,
                    _ => {}
                }
                j += 1;
            }
            let inner = &h[i + 1..j.min(b.len())];
            i = j + 1;
            if inner.is_empty() || !(inner.as_bytes()[0].is_ascii_alphabetic() || inner.starts_with('/')) {
                out.push(Tok::Text(format!("<{inner}>")));
                continue;
            }
            if let Some(name) = inner.strip_prefix('/') {
                out.push(Tok::Close(name.trim().split_whitespace().next().unwrap_or("").to_ascii_lowercase()));
                continue;
            }
            let self_close = inner.trim_end().ends_with('/');
            let inner = inner.trim_end().trim_end_matches('/');
            let name_end = inner.find(|c: char| c.is_whitespace()).unwrap_or(inner.len());
            let name = inner[..name_end].to_ascii_lowercase();
            let attrs = parse_attrs(&inner[name_end..]);
            let mut raw_style = None;
            // raw text elements
            if (matches!(name.as_str(), "style" | "script" | "title" | "xml") || (name == "head" && !scan_head))
                && !self_close {
                i = i.min(h.len());
                if name == "head" {
                    i = past_head(h, i);
                } else if let Some(close) = raw_close(h, i, &name) {
                    if name == "style" && preserve_raw_tags { raw_style = Some(i..close); }
                    i = past_tag(h, close);
                } else { i = h.len(); }
                if !preserve_raw_tags { continue; }
            }
            out.push(Tok::Open { name, attrs, self_close, span: start..(j + 1).min(h.len()), raw_style });
        } else {
            let next = h[i..].find('<').map(|e| i + e).unwrap_or(b.len());
            out.push(Tok::Text(decode_entities(&h[i..next])));
            i = next;
        }
    }
    out
}

fn parse_attrs(s: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < c.len() {
        while i < c.len() && (c[i].is_whitespace() || c[i] == '/') { i += 1; }
        let ks = i;
        while i < c.len() && !c[i].is_whitespace() && c[i] != '=' { i += 1; }
        let key: String = c[ks..i].iter().collect::<String>().to_ascii_lowercase();
        while i < c.len() && c[i].is_whitespace() { i += 1; }
        let mut val = String::new();
        if i < c.len() && c[i] == '=' {
            i += 1;
            while i < c.len() && c[i].is_whitespace() { i += 1; }
            if i < c.len() && (c[i] == '"' || c[i] == '\'') {
                let qc = c[i];
                i += 1;
                let vs = i;
                while i < c.len() && c[i] != qc { i += 1; }
                val = c[vs..i].iter().collect();
                i += 1;
            } else {
                let vs = i;
                while i < c.len() && !c[i].is_whitespace() { i += 1; }
                val = c[vs..i].iter().collect();
            }
        }
        if !key.is_empty() { out.push((key, decode_entities(&val))); }
    }
    out
}

fn attr<'a>(attrs: &'a [(String, String)], k: &str) -> Option<&'a str> {
    attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
}

/// Link labels and decoded hrefs from the HTML part that will be sent.
pub(crate) fn outgoing_links(html: &str) -> Vec<(String, String)> {
    let mut links = Vec::new();
    let mut active: Option<(String, String)> = None;
    for token in tokenize(html) {
        match token {
            Tok::Open { name, attrs, .. } if name == "a" => {
                links.extend(active.take());
                active = attr(&attrs, "href").map(|href| (String::new(), href.to_owned()));
            }
            Tok::Open { name, attrs, .. } if name == "area" => {
                if let Some(href) = attr(&attrs, "href") {
                    links.push((attr(&attrs, "alt").unwrap_or("").into(), href.into()));
                }
            }
            Tok::Close(name) if name == "a" => links.extend(active.take()),
            Tok::Text(text) => {
                if let Some((label, _)) = &mut active { label.push_str(&text); }
            }
            Tok::Open { name, attrs, .. } if name == "img" || name == "br" => {
                if let Some((label, _)) = &mut active {
                    label.push_str(attr(&attrs, "alt").unwrap_or(" "));
                }
            }
            _ => {}
        }
    }
    links.extend(active);
    links
}

fn style_prop(attrs: &[(String, String)], prop: &str) -> Option<String> {
    let st = attr(attrs, "style")?;
    // the last declaration wins, as in CSS
    st.split(';').filter_map(|d| d.split_once(':')).filter(|(k, _)| k.trim().eq_ignore_ascii_case(prop)).last()
        .map(|(_, v)| v.trim().trim_end_matches("!important").trim().to_string())
}

/// Normalize a CSS colour to `#rrggbb` when possible (hex, `rgb(0 0 0)`, `rgba`, `hsl`, and CSS names).
pub fn norm_color(v: &str) -> Option<String> {
    match super::paste::parse_css_color(v)? {
        super::paste::CssColor::Rgba(r, g, b, a) if a > 0 => Some(format!("#{r:02x}{g:02x}{b:02x}")),
        _ => None,
    }
}

fn css_rgb(v: &str) -> Option<[u8; 3]> {
    match super::paste::parse_css_color(v)? {
        super::paste::CssColor::Rgba(r, g, b, a) if a >= 38 => Some([r, g, b]),
        _ => None,
    }
}

fn css_bg_rgb(v: &str) -> Option<[u8; 3]> {
    match super::paste::parse_background_color(v)? {
        super::paste::CssColor::Rgba(r, g, b, a) if a >= 38 => Some([r, g, b]),
        _ => None,
    }
}

fn css_size_px(v: &str) -> Option<u8> {
    let v = v.trim().to_ascii_lowercase();
    let (num, mul) = if let Some(n) = v.strip_suffix("px") { (n, 1.0) } else if let Some(n) = v.strip_suffix("pt") { (n, 4.0 / 3.0) }
        else if let Some(n) = v.strip_suffix("em") { (n, 14.0) } else if let Some(n) = v.strip_suffix("rem") { (n, 14.0) }
        else { match v.as_str() { "small" | "x-small" => return Some(12), "large" => return Some(18), "x-large" => return Some(24), "xx-large" => return Some(30), _ => return None } };
    let n = num.trim().parse::<f32>().ok()?;
    (n.is_finite() && n > 0.0).then(|| (n * mul).round().clamp(6.0, 72.0) as u8)
}

fn font_size_attr(v: &str) -> Option<u8> {
    Some(match v.trim() { "1" => 10, "2" => 12, "3" => 14, "4" => 18, "5" => 24, "6" => 32, "7" => 48, _ => return None })
}

// ---------------------------------------------------------------- import

struct Builder {
    blocks: Vec<Block>,
    cur: Option<Block>,
    marks: Vec<(String, Marks)>,
    lists: Vec<bool>,
    quote: usize,
    pre: usize,
    aligns: Vec<(String, Align)>,
    table: Option<(u32, i32, i32)>,
    table_depth: usize,
    next_table: u32,
    /// The current row's next free column, and the places later rows' cells take from a
    /// `rowspan` above them.
    next_col: u32,
    spanned: std::collections::HashSet<(i32, u32)>,
    table_start: usize,
    table_width_px: f32,
    col_widths: Vec<u16>,
    cell_widths: Vec<u16>,
    look_cache: std::collections::HashMap<CellLook, Arc<CellLook>>,
    heading: Option<u8>,
    pending_space: bool,
    verbatim_spans: Vec<bool>,
    keep_trailing_space: bool,
}

impl Builder {
    fn marks(&self) -> Marks { self.marks.last().map(|m| m.1.clone()).unwrap_or_default() }
    fn align(&self) -> Align { self.aligns.last().map(|a| a.1).unwrap_or_default() }

    fn kind(&self) -> Kind {
        if let Some((t, r, c)) = self.table { if self.table_depth == 1 { return Kind::cell(t, r.max(0) as u32, (c - 1).max(0) as u32, false); } }
        if self.pre > 0 { return Kind::Code; }
        if let Some(h) = self.heading { return Kind::Heading(h); }
        if self.quote > 0 { return Kind::Quote; }
        Kind::Para
    }

    fn intern_look(&mut self, look: CellLook) -> Option<Arc<CellLook>> {
        if look.is_empty() { return None; }
        if let Some(cached) = self.look_cache.get(&look) { return Some(Arc::clone(cached)); }
        let arc = Arc::new(look.clone());
        if self.look_cache.len() < 1024 { self.look_cache.insert(look, Arc::clone(&arc)); }
        Some(arc)
    }

    fn finish_table_widths(&mut self) {
        if self.col_widths.iter().all(|&w| w == 0) && self.cell_widths.iter().all(|&w| w == 0) { return; }
        for blk in &mut self.blocks[self.table_start..] {
            if let Kind::Cell { col, width, .. } = &mut blk.kind {
                let ci = *col as usize;
                let cw = self.col_widths.get(ci).copied().unwrap_or(0);
                *width = if cw > 0 { cw } else { self.cell_widths.get(ci).copied().unwrap_or(0) };
            }
        }
    }

    fn in_cell(&self) -> bool { self.table.is_some() && self.table_depth >= 1 && self.cur.as_ref().is_some_and(|b| b.kind.is_cell()) }

    fn ensure(&mut self) -> &mut Block {
        if self.cur.is_none() {
            let mut b = Block::new(self.kind());
            b.align = self.align();
            self.cur = Some(b);
        }
        self.cur.as_mut().unwrap()
    }

    fn flush(&mut self) {
        if let Some(mut b) = self.cur.take() {
            // trailing <br> placeholder and trailing whitespace
            if let Some(r) = b.runs.last_mut() {
                if b.kind != Kind::Code && !self.keep_trailing_space {
                    r.text.truncate(r.text.trim_end_matches([' ', '\t']).len());
                }
                if b.kind != Kind::Code && r.text.ends_with('\n') { r.text.pop(); }
            }
            b.normalize();
            self.blocks.push(b);
        }
        self.pending_space = false;
        self.keep_trailing_space = false;
    }

    /// Start a block-level element: inside table cells this is just a line break.
    fn block_break(&mut self) {
        if self.in_cell() {
            let b = self.cur.as_mut().unwrap();
            if !b.is_empty() && !b.text().ends_with('\n') { let m = b.marks_at(b.len()); let l = b.len(); b.insert(l, "\n", &m); }
            self.pending_space = false;
            return;
        }
        if let Some(c) = &self.cur {
            if c.is_empty() { if !c.kind.is_list() { self.cur = None; } return; }
            // a <p> inside a list item continues the item on a new line
            if c.kind.is_list() && !self.lists.is_empty() {
                let b = self.cur.as_mut().unwrap();
                if !b.text().ends_with('\n') { let m = b.marks_at(b.len()); let l = b.len(); b.insert(l, "\n", &m); }
                return;
            }
        }
        self.flush();
    }

    fn text(&mut self, t: &str) {
        let verbatim = self.verbatim_spans.iter().any(|preserve| *preserve);
        if self.pre > 0 || verbatim {
            self.keep_trailing_space = verbatim || crate::compose::rich_editor_enabled();
            let m = self.marks();
            let b = self.ensure();
            let l = b.len();
            b.insert(l, t, &m);
            return;
        }
        // collapse whitespace (a space stays with the text it followed)
        let mut prev_space = self.cur.as_ref().is_none_or(|b| { let t = b.text(); t.is_empty() || t.ends_with(' ') || t.ends_with('\n') });
        let mut s = String::new();
        for c in t.chars() {
            if c.is_whitespace() && c != '\u{a0}' {
                if !prev_space { s.push(' '); prev_space = true; }
                continue;
            }
            s.push(if c == '\u{a0}' { ' ' } else { c });
            prev_space = false;
        }
        if s.is_empty() { return; }
        self.keep_trailing_space = false;
        let m = self.marks();
        let b = self.ensure();
        let l = b.len();
        b.insert(l, &s, &m);
    }

    fn push_marks(&mut self, name: &str, f: impl FnOnce(&mut Marks)) {
        let mut m = self.marks();
        f(&mut m);
        self.marks.push((name.to_string(), m));
    }

    fn pop_to(&mut self, name: &str) {
        if let Some(i) = self.marks.iter().rposition(|(n, _)| n == name) { self.marks.truncate(i); }
    }
}

fn inline_style(m: &mut Marks, attrs: &[(String, String)]) {
    if let Some(w) = style_prop(attrs, "font-weight") { m.bold = w == "bold" || w == "bolder" || w.parse::<u32>().is_ok_and(|n| n >= 600); }
    if let Some(s) = style_prop(attrs, "font-style") { m.italic = s == "italic" || s == "oblique"; }
    if let Some(d) = style_prop(attrs, "text-decoration").or_else(|| style_prop(attrs, "text-decoration-line")) {
        if d.contains("underline") { m.underline = true; }
        if d.contains("line-through") { m.strike = true; }
    }
    if let Some(c) = style_prop(attrs, "color").and_then(|c| norm_color(&c)) { m.color = Some(c); }
    if let Some(c) = style_prop(attrs, "background-color").or_else(|| style_prop(attrs, "background")).and_then(|c| norm_color(&c)) {
        if c != "#ffffff" { m.highlight = Some(c); }
    }
    if let Some(s) = style_prop(attrs, "font-size").and_then(|s| css_size_px(&s)) { m.size = (s != 14).then_some(s); }
}

/// The composer link dialog only creates HTTP, HTTPS and mailto links.
fn safe_edit_link(value: &str) -> bool {
    if value.is_empty() || value.len() > 2048 || value.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\') {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(value) else { return false; };
    match url.scheme() {
        "http" | "https" => value.split_once("://").is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case(url.scheme())) && url.has_host()
            && url.username().is_empty() && url.password().is_none(),
        "mailto" => url.path().contains('@') && !url.path().contains('/'),
        _ => false,
    }
}

/// Existing HTML links can also use relative addresses, fragments, telephone and MIME links.
pub(crate) fn safe_html_link(value: &str) -> bool {
    let scheme: String = value.chars().filter(|c| !c.is_whitespace() && !c.is_control())
        .take_while(|c| !matches!(c, '/' | '?' | '#')).collect();
    !value.trim().is_empty() && scheme.split_once(':').is_none_or(|(name, _)| {
        if name.eq_ignore_ascii_case("cid") { return cid_url(value.trim()).is_some(); }
        ["http", "https", "mailto", "tel"].iter().any(|allowed| name.eq_ignore_ascii_case(allowed))
    })
}

pub(crate) fn link_url(value: &str) -> Option<String> {
    let value = value.trim();
    let scheme = value.split_once(':').is_some_and(|(prefix, rest)| {
        if ["http", "https", "mailto", "tel", "cid", "file", "data", "javascript", "vbscript", "ftp", "ftps",
            "sms", "ssh", "sftp", "ws", "wss", "blob", "about"].iter().any(|s| prefix.eq_ignore_ascii_case(s)) {
            return true;
        }
        let port = rest.split(['/', '?', '#']).next().unwrap_or_default();
        prefix.starts_with(|c: char| c.is_ascii_alphabetic())
            && prefix.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
            && (port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()))
    });
    if scheme { return safe_edit_link(value).then(|| value.to_owned()); }
    let url = if value.starts_with("//") { format!("https:{value}") }
        else if value.contains('@') && !value.contains(['/', ':', '?', '#']) { format!("mailto:{value}") }
        else { format!("https://{value}") };
    safe_edit_link(&url).then_some(url)
}

fn image_from(attrs: &[(String, String)]) -> Option<ImageData> {
    let src = attr(attrs, "src")?.trim().to_string();
    if src.is_empty() { return None; }
    let mut img = ImageData {
        src: src.clone(), alt: attr(attrs, "alt").unwrap_or("").into(),
        width: attr(attrs, "width").and_then(|w| w.trim().trim_end_matches("px").parse().ok())
            .or_else(|| style_prop(attrs, "width").and_then(|w| w.trim().strip_suffix("px")?.trim().parse::<f32>().ok()).map(|w| w as u32))
            .unwrap_or(0),
        height: attr(attrs, "height").and_then(|w| w.trim_end_matches("px").parse().ok()).unwrap_or(0),
        ..Default::default()
    };
    img.cid = image_cid(&src).map(std::borrow::Cow::into_owned);
    if let Some(data) = src.strip_prefix("data:") {
        if let Some((meta, b64)) = data.split_once(',') {
            if meta.ends_with(";base64") {
                use base64::Engine;
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
                    img.mime = meta.trim_end_matches(";base64").into();
                    img.bytes = Some(Arc::new(bytes));
                }
            }
        }
    }
    Some(img)
}

/// Parse an HTML fragment into blocks.
pub fn import(html: &str) -> Vec<Block> {
    import_blocks(html, false)
}

fn import_blocks(html: &str, preserve_empty_tail: bool) -> Vec<Block> {
    parse_blocks(html, preserve_empty_tail, false)
}

fn parse_blocks(html: &str, preserve_empty_tail: bool, omit_quotes: bool) -> Vec<Block> {
    let rich = crate::compose::rich_editor_enabled();
    let mut b = Builder {
        blocks: vec![], cur: None, marks: vec![], lists: vec![], quote: 0, pre: 0, aligns: vec![], table: None,
        table_depth: 0, next_table: 0, next_col: 0, spanned: Default::default(), table_start: 0,
        table_width_px: 680.0, col_widths: Vec::new(), cell_widths: Vec::new(), look_cache: Default::default(),
        heading: None, pending_space: false, verbatim_spans: Vec::new(), keep_trailing_space: false,
    };
    let mut para_start = None;
    let mut omitted: Option<(String, usize)> = None;
    for t in tokenize(html) {
        if omit_quotes {
            if let Some((tag, depth)) = &mut omitted {
                match &t {
                    Tok::Open { name, self_close: false, .. } if name == tag => *depth += 1,
                    Tok::Close(name) if name == tag => *depth -= 1,
                    _ => {}
                }
                if *depth == 0 { omitted = None; }
                continue;
            }
            if let Tok::Open { name, attrs, self_close, .. } = &t {
                let wrapper = name == "div" && attr(attrs, "class").is_some_and(|class|
                    class.split_ascii_whitespace().any(|part| part.eq_ignore_ascii_case("gmail_quote")));
                if name == "blockquote" || wrapper {
                    b.block_break();
                    b.flush();
                    if !self_close { omitted = Some((name.clone(), 1)); }
                    continue;
                }
            }
        }
        match t {
            Tok::Text(s) => b.text(&s),
            Tok::Open { name, attrs, self_close, .. } => {
                let n = name.as_str();
                // block alignment
                let align = style_prop(&attrs, "text-align").or_else(|| attr(&attrs, "align").map(String::from)).map(|a| match a.to_ascii_lowercase().as_str() {
                    "center" => Align::Center, "right" | "end" => Align::Right, "justify" => Align::Justify, _ => Align::Left,
                });
                match n {
                    "br" => {
                        let m = b.marks();
                        let blk = b.ensure();
                        let l = blk.len();
                        blk.insert(l, "\n", &m);
                        b.pending_space = false;
                    }
                    "p" | "div" | "section" | "article" | "header" | "footer" | "center" | "address" | "main" | "aside" | "nav" | "figure" | "dd" | "dt" | "dl" => {
                        b.block_break();
                        if rich && n == "p" { para_start = Some(b.blocks.len()); }
                        let a = if n == "center" { Some(Align::Center) } else { align };
                        if !self_close { b.aligns.push((n.to_string(), a.unwrap_or(b.align()))); }
                        if let Some(c) = &mut b.cur { if let Some(a) = a { c.align = a; } }
                        // block-level inline styles (e.g. <div style="font-weight:bold">)
                        if !self_close && attr(&attrs, "style").is_some() { b.push_marks(n, |m| inline_style(m, &attrs)); }
                    }
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        b.block_break();
                        if rich && b.in_cell() { continue; }
                        b.flush();
                        b.heading = Some((n.as_bytes()[1] - b'0').min(3));
                        b.aligns.push((n.to_string(), align.unwrap_or(b.align())));
                        if rich { b.ensure(); }
                    }
                    "blockquote" => { b.block_break(); b.flush(); b.quote += 1; }
                    "pre" => { b.block_break(); b.flush(); b.pre += 1; b.ensure(); }
                    "ul" | "ol" => { b.block_break(); if !b.in_cell() { b.flush(); } b.lists.push(n == "ol"); }
                    "li" => {
                        if b.in_cell() { b.block_break(); continue; }
                        b.flush();
                        // The exporter may supply an invisible parent for an orphaned nested
                        // list. It supplies depth, never an editable bullet of its own.
                        if rich && attr(&attrs, "style") == Some("list-style:none") { continue; }
                        let mut blk = Block::new(if b.lists.last().copied().unwrap_or(false) { Kind::Ordered } else { Kind::Bullet });
                        blk.indent = b.lists.len().saturating_sub(1) as u8;
                        blk.align = b.align();
                        b.cur = Some(blk);
                    }
                    "hr" => { b.block_break(); b.flush(); b.blocks.push(Block::new(Kind::Rule)); }
                    "table" => {
                        b.table_depth += 1;
                        if b.table_depth == 1 {
                            b.block_break(); b.flush();
                            b.table = Some((b.next_table, -1, 0));
                            b.next_table += 1;
                            b.spanned.clear();
                            b.table_start = b.blocks.len();
                            b.table_width_px = style_prop(&attrs, "width")
                                .and_then(|v| super::paste::parse_css_width_px(&v, 680.0))
                                .or_else(|| attr(&attrs, "width").and_then(|v| super::paste::parse_html_width_px(v, 680.0)))
                                .map(f32::from).unwrap_or(680.0);
                            b.col_widths.clear();
                            b.cell_widths.clear();
                        } else { b.block_break(); }
                    }
                    "col" => {
                        if b.table_depth == 1 {
                            let span = attr(&attrs, "span").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, 256);
                            let w = style_prop(&attrs, "width")
                                .and_then(|v| super::paste::parse_css_width_px(&v, b.table_width_px))
                                .or_else(|| attr(&attrs, "width").and_then(|v| super::paste::parse_html_width_px(v, b.table_width_px)))
                                .unwrap_or(0);
                            for _ in 0..span {
                                if b.col_widths.len() < 512 { b.col_widths.push(w); }
                            }
                        }
                    }
                    "tr" => {
                        if b.table_depth == 1 { if let Some(t) = &mut b.table { t.1 += 1; t.2 = 0; } b.next_col = 0; b.flush(); } else { b.block_break(); }
                    }
                    "td" | "th" => {
                        if b.table_depth == 1 {
                            b.flush();
                            // an unclosed cell's marks end where the next cell starts
                            b.pop_to("th");
                            let is_mdmail_cell = style_prop(&attrs, "padding").as_deref() == Some("6px 10px")
                                && style_prop(&attrs, "vertical-align").as_deref() == Some("top");
                            let bg = style_prop(&attrs, "background-color")
                                .or_else(|| style_prop(&attrs, "background"))
                                .and_then(|v| css_bg_rgb(&v))
                                .or_else(|| attr(&attrs, "bgcolor").and_then(css_rgb))
                                .filter(|&c| c != [255, 255, 255] && !(n == "th" && is_mdmail_cell && c == [0xf4, 0xf4, 0xf5]));
                            let mut borders = attr(&attrs, "style").and_then(super::paste::parse_inline_borders);
                            if is_mdmail_cell && borders == Some([Some(Border { width: 1, color: [0xd4, 0xd4, 0xd8] }); 4]) {
                                borders = None;
                            }
                            let cell_color = style_prop(&attrs, "color").and_then(|c| css_rgb(&c));
                            // bold and italic set on the cell itself (Google Sheets, Outlook, Excel)
                            // (in the formatted editor a header cell is bold as a header, not by
                            // marks on its text: its own weight is not read, so a saved table
                            // reopens the same; the text editor keeps marking it bold)
                            let weight = style_prop(&attrs, "font-weight").map(|w| w.to_ascii_lowercase()).filter(|_| !rich || n != "th");
                            let slant = style_prop(&attrs, "font-style").map(|s| s.to_ascii_lowercase());
                            let cell_bold = weight.as_deref().is_some_and(|w| w == "bold" || w == "bolder" || w.parse::<u32>().is_ok_and(|n| n >= 600));
                            let cell_italic = slant.as_deref().is_some_and(|s| s == "italic" || s == "oblique");
                            let cell_size = style_prop(&attrs, "font-size").and_then(|s| css_size_px(&s)).filter(|&s| s != 14);
                            let look = b.intern_look(CellLook {
                                bg, borders, color: cell_color, bold: cell_bold, italic: cell_italic, size: cell_size,
                            });
                            if let Some(t) = &mut b.table {
                                if t.1 < 0 { t.1 = 0; b.next_col = 0; }
                                // a merged cell (colspan, rowspan) keeps its place; the places
                                // it covers stay empty cells, so later values stay in their column
                                let span = |name| attr(&attrs, name).and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(1).clamp(1, MAX_SPAN);
                                let (cols, rows) = (span("colspan"), span("rowspan"));
                                let mut col = b.next_col;
                                while b.spanned.contains(&(t.1, col)) { col += 1; }
                                if (col + cols) <= MAX_GRID_CELLS && b.spanned.len() < MAX_GRID_CELLS as usize {
                                    for r in 1..rows as i32 {
                                        for c in col..col + cols { b.spanned.insert((t.1 + r, c)); }
                                    }
                                }
                                b.next_col = col + cols;
                                t.2 = col as i32 + 1;
                                if cols == 1 && (col as usize) < 512 {
                                    // mdmail exports the outer column width in `width` and content-box
                                    // width (`w - 20`) in `style`, so prefer the attribute on its cells.
                                    let w = if is_mdmail_cell {
                                        attr(&attrs, "width").and_then(|v| super::paste::parse_html_width_px(v, b.table_width_px))
                                            .or_else(|| style_prop(&attrs, "width").and_then(|v| super::paste::parse_css_width_px(&v, b.table_width_px)))
                                    } else {
                                        style_prop(&attrs, "width").and_then(|v| super::paste::parse_css_width_px(&v, b.table_width_px))
                                            .or_else(|| attr(&attrs, "width").and_then(|v| super::paste::parse_html_width_px(v, b.table_width_px)))
                                    }.unwrap_or(0);
                                    if w > 0 {
                                        if b.cell_widths.len() <= col as usize { b.cell_widths.resize(col as usize + 1, 0); }
                                        if b.cell_widths[col as usize] == 0 { b.cell_widths[col as usize] = w; }
                                    }
                                }
                                let mut blk = Block::new(Kind::Cell { table: t.0, row: t.1 as u32, col, header: n == "th", width: 0, look });
                                if cols > 1 || rows > 1 { blk.merge = Some((cols as u8, rows as u8)); }
                                blk.align = align.unwrap_or_default();
                                b.cur = Some(blk);
                            }
                            let header_bold = !rich && n == "th";
                            if !self_close && (header_bold || weight.is_some() || slant.is_some() || cell_color.is_some() || cell_size.is_some()) {
                                b.push_marks("th", |m| {
                                    m.bold |= header_bold;
                                    if weight.is_some() { m.bold = cell_bold; }
                                    if slant.is_some() { m.italic = cell_italic; }
                                    if let Some([r, g, b]) = cell_color { m.color = Some(format!("#{r:02x}{g:02x}{b:02x}")); }
                                    if let Some(s) = cell_size { m.size = Some(s); }
                                });
                            }
                        } else {
                            let m = b.marks();
                            if let Some(c) = &mut b.cur { if !c.is_empty() { let l = c.len(); c.insert(l, " ", &m); } }
                        }
                    }
                    "img" => {
                        if let Some(img) = image_from(&attrs) {
                            if b.in_cell() { b.text(&format!("[{}]", if img.alt.is_empty() { "image" } else { &img.alt })); continue; }
                            b.block_break();
                            b.flush();
                            let mut blk = Block::new(Kind::Image(img));
                            blk.align = b.align();
                            b.blocks.push(blk);
                        }
                    }
                    "b" | "strong" => b.push_marks(n, |m| { m.bold = true; inline_style(m, &attrs) }),
                    "i" | "em" | "cite" | "var" => b.push_marks(n, |m| { m.italic = true; inline_style(m, &attrs) }),
                    "u" | "ins" => b.push_marks(n, |m| { m.underline = true; inline_style(m, &attrs) }),
                    "s" | "strike" | "del" => b.push_marks(n, |m| { m.strike = true; inline_style(m, &attrs) }),
                    "code" | "tt" | "kbd" | "samp" => { let pre = b.pre > 0; b.push_marks(n, |m| m.code = !pre) }
                    "mark" => b.push_marks(n, |m| { m.highlight = Some("#fef08a".into()); inline_style(m, &attrs) }),
                    "a" => {
                        let href = attr(&attrs, "href").map(String::from);
                        b.push_marks(n, |m| {
                            m.link = href.filter(|href| if rich { safe_html_link(href) } else { !href.is_empty() && !href.starts_with('#') });
                            // The exporter's default link paint is separate from explicit marks.
                            if !rich || attr(&attrs, "style") != Some("color:#2563eb;text-decoration:underline") {
                                inline_style(m, &attrs);
                            }
                        })
                    }
                    "font" => b.push_marks(n, |m| {
                        if let Some(c) = attr(&attrs, "color").and_then(norm_color) { m.color = Some(c); }
                        if let Some(s) = attr(&attrs, "size").and_then(font_size_attr) { m.size = (s != 14).then_some(s); }
                        inline_style(m, &attrs);
                    }),
                    "span" | "sub" | "sup" | "small" | "big" | "abbr" | "label" | "o:p" => {
                        if rich && n == "span" && !self_close {
                            b.verbatim_spans.push(attr(&attrs, "style") == Some("white-space:pre-wrap"));
                        }
                        if !self_close { b.push_marks(n, |m| { if n == "small" { m.size = Some(12); } inline_style(m, &attrs) }); }
                    }
                    _ => {}
                }
            }
            Tok::Close(name) => {
                let n = name.as_str();
                if n == "span" { b.verbatim_spans.pop(); }
                match n {
                    "p" | "div" | "section" | "article" | "header" | "footer" | "center" | "address" | "main" | "aside" | "nav" | "figure" | "dd" | "dt" | "dl" => {
                        let para_had_atomic_content = n == "p" && para_start.take().is_some_and(|start| b.blocks.len() > start);
                        if b.in_cell() {
                            b.block_break();
                        } else if b.cur.as_ref().is_some_and(|c| c.kind.is_list()) {
                            // </p> inside <li>: keep the item open
                        } else if b.cur.is_none() && n == "p" && !para_had_atomic_content {
                            // empty <p></p> still makes a line
                            let mut e = Block::new(b.kind());
                            e.align = b.align();
                            b.blocks.push(e);
                        } else {
                            b.flush();
                        }
                        if let Some(i) = b.aligns.iter().rposition(|(t, _)| t == n) { b.aligns.truncate(i); }
                        b.pop_to(n);
                    }
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        if rich && b.in_cell() { b.block_break(); continue; }
                        b.flush();
                        b.heading = None;
                        if let Some(i) = b.aligns.iter().rposition(|(t, _)| t == n) { b.aligns.truncate(i); }
                    }
                    "blockquote" => { b.flush(); b.quote = b.quote.saturating_sub(1); }
                    "pre" => { b.flush(); b.pre = b.pre.saturating_sub(1); }
                    "ul" | "ol" => { if !b.in_cell() { b.flush(); } b.lists.pop(); }
                    "li" => { if !b.in_cell() { b.flush(); } }
                    "td" | "th" => {
                        if b.table_depth == 1 { b.flush(); b.pop_to("th"); }
                    }
                    "tr" => { if b.table_depth == 1 { b.flush(); b.pop_to("th"); } }
                    "table" => {
                        if b.table_depth == 1 { b.flush(); b.pop_to("th"); b.finish_table_widths(); b.table = None; }
                        b.table_depth = b.table_depth.saturating_sub(1);
                    }
                    _ => b.pop_to(n),
                }
            }
        }
    }
    b.flush();
    if b.table.is_some() { b.finish_table_widths(); }
    let mut blocks = b.blocks;
    // drop leading/trailing empty paragraphs produced by wrappers
    if !rich || !preserve_empty_tail {
        while blocks.len() > 1 && blocks.last().is_some_and(|x| x.kind == Kind::Para && x.is_empty()) { blocks.pop(); }
    }
    pad_tables(&mut blocks);
    blocks
}

/// Make every table rectangular without cloning blocks when already rectangular.
fn pad_tables(blocks: &mut Vec<Block>) {
    let mut i = 0;
    while i < blocks.len() {
        let Some(t) = blocks[i].kind.table() else { i += 1; continue };
        let s = i;
        let (mut rows, mut cols) = (0u32, 0u32);
        while i < blocks.len() && blocks[i].kind.table() == Some(t) {
            if let Kind::Cell { row, col, .. } = blocks[i].kind {
                rows = rows.max(row + 1);
                cols = cols.max(col + blocks[i].merge.map_or(1, |(w, _)| u32::from(w)));
            }
            i += 1;
        }
        // One very wide row in a tall table must not amplify a few KB of
        // clipboard HTML into millions of empty Blocks. Retain its text in order.
        let slots = rows.saturating_mul(cols);
        if slots > MAX_GRID_CELLS && slots as usize != i - s {
            for cell in &mut blocks[s..i] {
                cell.kind = Kind::Para;
                cell.merge = None;
            }
        } else if slots as usize != i - s {
            let d = Doc { blocks: blocks[s..i].to_vec() };
            let r = 0..d.blocks.len();
            let grid = d.grid_with_dims(&r, rows, cols);
            let mut cells = Vec::with_capacity(rows as usize * cols as usize);
            for (ri, row) in grid.into_iter().enumerate() {
                for (ci, mut c) in row.into_iter().enumerate() {
                    let (header, width, look) = match c.kind {
                        Kind::Cell { header, width, look, .. } => (header, width, look),
                        _ => (false, 0, None),
                    };
                    c.kind = Kind::Cell { table: t, row: ri as u32, col: ci as u32, header, width, look };
                    cells.push(c);
                }
            }
            let n = cells.len();
            blocks.splice(s..i, cells);
            i = s + n;
        }
    }
}

/// Plain text → blocks (one paragraph per line).
pub fn import_text(text: &str) -> Vec<Block> {
    text.replace("\r\n", "\n").split('\n').map(Block::para).collect()
}

/// The most columns or rows one HTML table cell spans.
const MAX_SPAN: u32 = 64;
/// Ten times the TSV limit for formatted spreadsheets with merged headings.
const MAX_GRID_CELLS: u32 = 100_000;

/// The most cells a tab-separated paste becomes; a bigger one stays text.
const MAX_TSV_CELLS: usize = 10_000;

/// Tab-separated text copied from a spreadsheet (Google Sheets, LibreOffice) → one table. Only
/// a grid counts: at least two rows, every row with the same number (two or more) of cells,
/// and not every first cell empty (tab-indented text). Otherwise `None`.
pub fn import_tsv(text: &str) -> Option<Vec<Block>> {
    let text = text.replace("\r\n", "\n");
    let rows: Vec<Vec<&str>> = text.trim_end_matches('\n').split('\n').map(|line| line.split('\t').collect()).collect();
    let cols = rows.first()?.len();
    if rows.len() < 2 || cols < 2 || rows.len().saturating_mul(cols) > MAX_TSV_CELLS
        || rows.iter().any(|row| row.len() != cols) || rows.iter().all(|row| row[0].trim().is_empty()) {
        return None;
    }
    Some(rows.into_iter().enumerate().flat_map(|(r, row)| row.into_iter().enumerate().map(move |(c, cell)| {
        Block::with_text(Kind::cell(0, r as u32, c as u32, false), cell.trim(), Marks::default())
    })).collect())
}

// ---------------------------------------------------------------- export

pub fn esc(s: &str) -> String {
    let mut prev_space = true;
    esc_run(s, &mut prev_space)
}

/// Escape text for HTML, keeping runs of spaces visible (`prev_space` carries across runs).
fn esc_run(s: &str, prev_space: &mut bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => { out.push_str("<br>"); *prev_space = true; continue; }
            ' ' if *prev_space => { out.push_str("&nbsp;"); *prev_space = false; continue; }
            '\t' => { out.push_str("&nbsp;&nbsp;&nbsp;&nbsp;"); *prev_space = false; continue; }
            c => out.push(c),
        }
        *prev_space = c == ' ';
    }
    out
}

fn esc_attr(s: &str) -> String { s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;") }

const LINK_COLOR: &str = "#2563eb";
const CODE_STYLE: &str = "font-family:Consolas,'Courier New',monospace;background-color:#f1f5f9;border-radius:3px;padding:1px 4px;font-size:90%";

pub fn runs_html(runs: &[Run], in_code: bool) -> String {
    runs_html_with_whitespace(runs, in_code, true)
}

fn runs_html_with_whitespace(runs: &[Run], in_code: bool, exact_whitespace: bool) -> String {
    let mut h = String::new();
    let mut prev_space = true;
    let rich = crate::compose::rich_editor_enabled();
    for r in runs {
        let m = &r.marks;
        if let super::model::TextOrigin::Image(Some(cid)) = &m.origin {
            h.push_str(&origin_image_html(cid, &r.text));
            prev_space = false;
            continue;
        }
        let significant_space = rich && exact_whitespace && !in_code
            && (r.text.ends_with(' ') || r.text.contains(|c: char| c.is_whitespace() && c != ' ' && c != '\n'));
        let mut t = if significant_space {
            prev_space = r.text.ends_with(' ');
            let escaped = r.text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
                .replace('\t', "&#9;").replace('\u{a0}', "&nbsp;").replace('\n', "<br>");
            format!("<span style=\"white-space:pre-wrap\">{escaped}</span>")
        } else if in_code {
            r.text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        } else { esc_run(&r.text, &mut prev_space) };
        if m.code && !in_code { t = format!("<code style=\"{CODE_STYLE}\">{t}</code>"); }
        if m.strike { t = format!("<s>{t}</s>"); }
        if m.underline { t = format!("<u>{t}</u>"); }
        if m.italic { t = format!("<em>{t}</em>"); }
        if m.bold { t = format!("<strong>{t}</strong>"); }
        let mut style = String::new();
        if let Some(c) = &m.color { style.push_str(&format!("color:{c};")); }
        if let Some(c) = &m.highlight { style.push_str(&format!("background-color:{c};")); }
        if let Some(s) = m.size { style.push_str(&format!("font-size:{s}px;")); }
        if !style.is_empty() { t = format!("<span style=\"{style}\">{t}</span>"); }
        if let Some(l) = m.link.as_deref().filter(|link| !rich || safe_html_link(link)) {
            let c = m.color.as_deref().unwrap_or(LINK_COLOR);
            t = format!("<a href=\"{}\" style=\"color:{c};text-decoration:underline\">{t}</a>", esc_attr(l));
        }
        h.push_str(&t);
    }
    h
}

pub(crate) fn origin_image_html(cid: &str, label: &str) -> String {
    let alt = label.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(label);
    format!("<img src=\"{}\" alt=\"{}\">", esc_attr(&cid_image_src(cid)), esc_attr(alt))
}

fn align_style(a: Align) -> String {
    if a == Align::Left { String::new() } else { format!("text-align:{};", a.css()) }
}

/// The importer removes one trailing break as the HTML block's placeholder.
fn block_html(block: &Block, empty_break: bool, exact_whitespace: bool) -> String {
    let mut inner = runs_html_with_whitespace(&block.runs, false, exact_whitespace);
    if (empty_break && inner.is_empty()) || block.runs.last().is_some_and(|run| run.text.ends_with('\n')) {
        inner.push_str("<br>");
    }
    inner
}

pub fn image_src(img: &ImageData) -> String {
    let Some(id) = &img.cid else { return img.src.clone(); };
    cid_image_src(id)
}

fn cid_image_src(id: &str) -> String {
    if !crate::compose::rich_editor_enabled() { return format!("cid:{id}"); }
    let mut url = String::from("cid:");
    for c in id.chars() {
        if c.is_ascii() && (c.is_ascii_whitespace() || matches!(c, '%' | '/' | '?' | '#' | '<' | '>' | '"')) {
            use std::fmt::Write;
            let _ = write!(url, "%{:02X}", c as u8);
        } else {
            url.push(c);
        }
    }
    url
}

pub(crate) const BODY_WRAPPER: &str = "<div style=\"font-family:'Segoe UI',-apple-system,Roboto,Helvetica,Arial,sans-serif;font-size:14px;line-height:1.5\">";

/// Export the document as an email-safe HTML body (all styles inline).
pub fn export(doc: &Doc) -> String {
    export_with_whitespace(doc, true)
}

fn export_with_whitespace(doc: &Doc, exact_whitespace: bool) -> String {
    let bl = &doc.blocks;
    let rich = crate::compose::rich_editor_enabled();
    let mut h = String::from(BODY_WRAPPER);
    let mut i = 0;
    while i < bl.len() {
        let b = &bl[i];
        let al = align_style(b.align);
        match &b.kind {
            Kind::Para if !b.signature && is_attribution(&b.text()) && matches!(bl.get(i + 1).map(|x| &x.kind), Some(Kind::Quoted { cite: true, .. })) => {
                // the reply's attribution goes inside the quote's wrapper, as Gmail writes it
                let Kind::Quoted { html, open, .. } = &bl[i + 1].kind else { unreachable!() };
                h.push_str(&quote_wrapper(Some(&b.text()), html, *open));
                i += 2;
            }
            Kind::Para => {
                let inner = if rich { block_html(b, true, exact_whitespace) } else {
                    let inner = runs_html(&b.runs, false);
                    if inner.is_empty() || b.text().ends_with('\n') { format!("{inner}<br>") } else { inner }
                };
                h.push_str(&format!("<p style=\"margin:4px 0;{al}\">{inner}</p>"));
                i += 1;
            }
            Kind::Heading(l) => {
                let (size, weight) = match l { 1 => (24, 700), 2 => (20, 600), _ => (17, 600) };
                h.push_str(&format!("<h{l} style=\"font-size:{size}px;font-weight:{weight};line-height:1.3;margin:8px 0;{al}\">{}</h{l}>", if rich { block_html(b, true, exact_whitespace) } else { runs_html(&b.runs, false) }));
                i += 1;
            }
            Kind::Quote => {
                h.push_str("<blockquote style=\"margin:8px 0;padding:0 0 0 16px;border-left:3px solid #d4d4d8;color:#52525b\">");
                while i < bl.len() && bl[i].kind == Kind::Quote {
                    let inner = if rich { block_html(&bl[i], true, exact_whitespace) } else {
                        let inner = runs_html(&bl[i].runs, false);
                        if inner.is_empty() { "<br>".into() } else { inner }
                    };
                    let al = align_style(bl[i].align);
                    h.push_str(&format!("<p style=\"margin:4px 0;{al}\">{inner}</p>"));
                    i += 1;
                }
                h.push_str("</blockquote>");
            }
            Kind::Code => {
                h.push_str("<pre style=\"font-family:Consolas,'Courier New',monospace;font-size:13px;line-height:1.45;background-color:#f4f4f5;color:#18181b;border:1px solid #e4e4e7;border-radius:6px;padding:12px;margin:8px 0;white-space:pre-wrap;overflow-wrap:anywhere;tab-size:4\"><code>");
                h.push_str(&runs_html(&b.runs, true));
                h.push_str("</code></pre>");
                i += 1;
            }
            Kind::Bullet | Kind::Ordered => {
                // nested lists from indent levels
                let mut stack: Vec<Kind> = vec![];
                while i < bl.len() && bl[i].kind.is_list() {
                    let it = &bl[i];
                    let lvl = it.indent as usize;
                    while stack.len() > lvl + 1 { let k = stack.pop().unwrap(); h.push_str(if k == Kind::Ordered { "</li></ol>" } else { "</li></ul>" }); }
                    if stack.len() == lvl + 1 {
                        if stack[lvl] != it.kind {
                            let k = stack.pop().unwrap();
                            h.push_str(if k == Kind::Ordered { "</li></ol>" } else { "</li></ul>" });
                        } else {
                            h.push_str("</li>");
                        }
                    }
                    while stack.len() < lvl + 1 {
                        let k = if stack.len() == lvl { it.kind.clone() } else { Kind::Bullet };
                        let style = "margin:4px 0;padding-left:24px";
                        h.push_str(&if k == Kind::Ordered { format!("<ol style=\"{style}\">") } else { format!("<ul style=\"{style}\">") });
                        if stack.len() < lvl { h.push_str("<li style=\"list-style:none\">"); }
                        stack.push(k);
                    }
                    let al = align_style(it.align);
                    h.push_str(&format!("<li style=\"margin:2px 0;{al}\">{}", if rich { block_html(it, false, exact_whitespace) } else { runs_html(&it.runs, false) }));
                    i += 1;
                }
                while let Some(k) = stack.pop() { h.push_str(if k == Kind::Ordered { "</li></ol>" } else { "</li></ul>" }); }
            }
            Kind::Cell { .. } => {
                let r = doc.table_range(i).unwrap_or(i..i + 1);
                let (rows, cols) = doc.table_dims(&r);
                let mut col_widths = vec![0u16; cols as usize];
                let mut grid: Vec<Vec<Option<&Block>>> = vec![vec![None; cols as usize]; rows as usize];
                for blk in &doc.blocks[r.clone()] {
                    if let Kind::Cell { row, col, width, .. } = blk.kind {
                        if width > 0 && col_widths[col as usize] == 0 { col_widths[col as usize] = width; }
                        grid[row as usize][col as usize] = Some(blk);
                    }
                }
                let has_widths = col_widths.iter().any(|&w| w > 0);
                let total_w: u32 = if has_widths && col_widths.iter().all(|&w| w > 0) {
                    col_widths.iter().map(|&w| u32::from(w)).sum()
                } else { 0 };
                if total_w > 0 && total_w <= 99_999 {
                    h.push_str(&format!("<table width=\"{total_w}\" style=\"border-collapse:collapse;margin:6px 0;width:{total_w}px\" cellpadding=\"0\" cellspacing=\"0\">"));
                } else {
                    h.push_str("<table style=\"border-collapse:collapse;margin:6px 0\" cellpadding=\"0\" cellspacing=\"0\">");
                }
                if has_widths {
                    h.push_str("<colgroup>");
                    for &w in &col_widths {
                        if w > 0 { h.push_str(&format!("<col width=\"{w}\" style=\"width:{w}px\">")); }
                        else { h.push_str("<col>"); }
                    }
                    h.push_str("</colgroup>");
                }
                let owners = doc.merge_owners(&r, cols);
                let empty_cell = Block::new(Kind::cell(0, 0, 0, false));
                for (ri, row) in grid.iter().enumerate() {
                    h.push_str("<tr>");
                    for (ci, cell) in row.iter().enumerate() {
                        let index = r.start + ri * cols as usize + ci;
                        let c = cell.unwrap_or(&empty_cell);
                        let mut span = String::new();
                        if let Some(&owner) = owners.get(&index) {
                            if index != owner { continue; }
                            if let Some((w, h)) = c.merge {
                                if w > 1 { span.push_str(&format!(" colspan=\"{w}\"")); }
                                if h > 1 { span.push_str(&format!(" rowspan=\"{h}\"")); }
                            }
                        }
                        let header = matches!(c.kind, Kind::Cell { header: true, .. });
                        let look = c.kind.cell_look();
                        let tag = if header { "th" } else { "td" };
                        let col_w = if ri == 0 && !span.contains("colspan") { col_widths[ci] } else { 0 };
                        const CELL: &str = "border:1px solid #d4d4d8;padding:6px 10px;vertical-align:top;";
                        if look.is_none() && col_w == 0 {
                            let bg = if header { "background-color:#f4f4f5;font-weight:700;" } else { "" };
                            if rich {
                                // one text-align, and the cell's text exactly (a trailing break kept),
                                // so a saved draft reopens with the same table
                                let inner = block_html(c, true, exact_whitespace);
                                h.push_str(&format!("<{tag}{span} style=\"{CELL}{bg}text-align:{}\">{inner}</{tag}>", c.align.css()));
                            } else {
                                // the text editor's tables are sent as before
                                let inner = runs_html(&c.runs, false);
                                let al = align_style(c.align);
                                h.push_str(&format!("<{tag}{span} style=\"{CELL}text-align:left;{bg}{al}\">{}</{tag}>", if inner.is_empty() { "<br>".into() } else { inner }));
                            }
                        } else {
                            let mut style = String::new();
                            if let Some(borders) = look.and_then(|l| l.borders) {
                                super::paste::write_borders_css(&borders, &mut style);
                            } else {
                                style.push_str("border:1px solid #d4d4d8;");
                            }
                            style.push_str("padding:6px 10px;vertical-align:top;");
                            // Content-box CSS width excludes the 20 px horizontal padding so Gmail
                            // and Apple Mail match the outer `width` attribute and the editor.
                            if col_w > 0 { style.push_str(&format!("width:{}px;", col_w.saturating_sub(20).max(1))); }
                            if let Some([r, g, b]) = look.and_then(|l| l.bg) {
                                style.push_str(&format!("background-color:#{r:02x}{g:02x}{b:02x};"));
                            } else if header {
                                style.push_str("background-color:#f4f4f5;");
                            }
                            if header { style.push_str("font-weight:700;"); }
                            if let Some(l) = look {
                                let empty = c.runs.is_empty();
                                if let Some([r, g, b]) = l.color {
                                    let hex = format!("#{r:02x}{g:02x}{b:02x}");
                                    if empty || c.runs.iter().all(|run| run.marks.color.as_deref() == Some(hex.as_str())) {
                                        style.push_str(&format!("color:{hex};"));
                                    }
                                }
                                if l.bold && !header && (empty || c.runs.iter().all(|run| run.marks.bold)) {
                                    style.push_str("font-weight:700;");
                                }
                                if l.italic && (empty || c.runs.iter().all(|run| run.marks.italic)) {
                                    style.push_str("font-style:italic;");
                                }
                                if let Some(sz) = l.size {
                                    if empty || c.runs.iter().all(|run| run.marks.size == Some(sz)) {
                                        style.push_str(&format!("font-size:{sz}px;"));
                                    }
                                }
                            }
                            let w_attr = if col_w > 0 { format!(" width=\"{col_w}\"") } else { String::new() };
                            if rich {
                                style.push_str(&format!("text-align:{}", c.align.css()));
                                let inner = block_html(c, true, exact_whitespace);
                                h.push_str(&format!("<{tag}{span}{w_attr} style=\"{style}\">{inner}</{tag}>"));
                            } else {
                                style.push_str("text-align:left;");
                                style.push_str(&align_style(c.align));
                                let inner = runs_html(&c.runs, false);
                                h.push_str(&format!("<{tag}{span}{w_attr} style=\"{style}\">{}</{tag}>", if inner.is_empty() { "<br>".into() } else { inner }));
                            }
                        }
                    }
                    h.push_str("</tr>");
                }
                h.push_str("</table>");
                i = r.end;
            }
            Kind::Image(img) => {
                let mut attrs = format!("src=\"{}\" alt=\"{}\"", esc_attr(&image_src(img)), esc_attr(&img.alt));
                let mut style = String::new();
                if img.width > 0 {
                    attrs.push_str(&format!(" width=\"{}\"", img.width));
                    style = format!("width:{}px;", img.width);
                }
                h.push_str(&format!("<div style=\"{al}\"><img {attrs} style=\"{style}max-width:100%;height:auto\"></div>"));
                i += 1;
            }
            Kind::Quoted { html, cite, open, .. } => {
                if *cite {
                    h.push_str(&quote_wrapper(None, html, *open));
                } else {
                    // a forward's original: marked, so a saved draft opens as a forward again
                    h.push_str(&format!("{}<div>{html}</div>{}", fwd_open(), fwd_close()));
                }
                i += 1;
            }
            Kind::Rule => { h.push_str("<hr style=\"border:none;border-top:1px solid #d4d4d8;margin:16px 0\">"); i += 1; }
        }
    }
    h.push_str("</div>");
    h
}

/// Old composer markup collapsed trailing whitespace in HTML. Its plain MIME
/// alternative can restore it when the reconstructed document reproduces the
/// original HTML exactly.
pub(crate) fn restore_draft_whitespace(source: &str, plain: &str, doc: &Doc) -> Option<Doc> {
    let source = source.trim();
    if !source.starts_with(BODY_WRAPPER) || !rich_compose_supported(doc) { return None; }
    let parts = text_parts(doc);
    let lines: Vec<_> = plain.split('\n').collect();
    if lines.len() != parts.len() { return None; }
    let mut restored = doc.clone();
    let space = |c: char| c.is_whitespace() && c != '\n';
    for ((index, projected), line) in parts.into_iter().zip(lines) {
        if projected == line { continue; }
        let expected = projected.trim_end_matches(space);
        let actual = line.trim_end_matches(space);
        if actual != expected || projected != expected { return None; }
        let block = &mut restored.blocks[index];
        let last = block.runs.last_mut()?;
        last.text.push_str(&line[actual.len()..]);
    }
    (&restored != doc && export_with_whitespace(&restored, false) == source).then_some(restored)
}

/// The text/plain alternative.
pub fn to_text(doc: &Doc) -> String {
    let mut parts = text_parts(doc);
    while parts.last().is_some_and(|(i, text)| text.is_empty() && doc.blocks[*i].kind != Kind::Code) {
        parts.pop();
    }
    let trailing_code = parts.last().is_some_and(|(i, _)| doc.blocks[*i].kind == Kind::Code);
    let mut text = parts.into_iter().map(|(_, text)| text).collect::<Vec<_>>().join("\n");
    if !trailing_code { text.truncate(text.trim_end_matches('\n').len()); }
    text
}

/// Signature position in the draft's text projection, in zero-based lines.
pub(crate) fn signature_lines(doc: &Doc) -> Option<(usize, usize)> {
    if !doc.blocks.iter().any(|b| b.signature) { return None; }
    let mut span = None::<(usize, usize)>;
    let mut line = 0;
    for (index, part) in text_parts(doc) {
        let end = line + part.bytes().filter(|b| *b == b'\n').count() + 1;
        if doc.blocks[index].signature {
            span = Some((span.map_or(line, |(first, _)| first), end));
        }
        line = end;
    }
    span
}

pub(crate) fn restore_signature_lines(doc: &mut Doc, (start, end): (usize, usize)) {
    if start >= end { return; }
    let mut line = 0;
    let mut parts = text_parts(doc).into_iter().peekable();
    while let Some((index, text)) = parts.next() {
        let next = line + text.bytes().filter(|b| *b == b'\n').count() + 1;
        if line < end && next > start {
            let to = parts.peek().map_or(doc.blocks.len(), |(i, _)| *i);
            for block in &mut doc.blocks[index..to] {
                if !matches!(block.kind, Kind::Quoted { .. }) { block.signature = true; }
            }
        }
        line = next;
    }
}

fn visit_run_text(mut runs: &[Run], mut write: impl FnMut(&str, bool, bool)) {
    while let Some((first, rest)) = runs.split_first() {
        if let Some(link) = first.marks.link.as_ref().filter(|link| safe_html_link(link)) {
            let count = 1 + rest.iter().take_while(|r| r.marks.link.as_ref() == Some(link)).count();
            for (index, run) in runs[..count].iter().enumerate() { write(&run.text, false, index == 0); }
            let visible = runs[..count].iter().map(|r| r.text.as_str()).collect::<String>();
            if !link.trim_start().starts_with('#') && link.trim_start_matches("mailto:") != visible.trim() && !visible.contains(link.as_str()) {
                write(&format!(" <{link}>"), true, false);
            }
            runs = &runs[count..];
        } else {
            write(&first.text, false, false);
            runs = rest;
        }
    }
}

/// Share the projection with the offset mapper so link suffixes and padding after soft
/// returns are counted as display text, never as bytes in the editor.
fn block_text(doc: &Doc, index: usize, point: Option<usize>, mut suffix: impl FnMut(usize, std::ops::Range<usize>))
    -> (String, Option<(usize, bool)>)
{
    let block = &doc.blocks[index];
    if block.kind == Kind::Code {
        let text = block.text();
        let mapped = point.filter(|&offset| text.is_char_boundary(offset)).map(|offset| (offset, false));
        return (text, mapped);
    }
    let (first, continuation) = match block.kind {
        Kind::Quote => ("> ".to_owned(), "> ".to_owned()),
        Kind::Bullet | Kind::Ordered => {
            let pad = "   ".repeat(block.indent as usize);
            let marker = if block.kind == Kind::Ordered { format!("{}. ", doc.ordinal(index)) } else { "- ".into() };
            (format!("{pad}{marker}"), format!("{pad}  "))
        }
        _ => (String::new(), String::new()),
    };
    let mut text = first;
    let mut raw = 0;
    let mut mapped = None;
    let mut link_start = 0;
    visit_run_text(&block.runs, |run, link_suffix, starts_link| {
        if starts_link { link_start = text.len(); }
        for line in run.split_inclusive('\n') {
            let (start, end) = (text.len(), text.len() + line.len());
            if link_suffix { suffix(link_start, start..end); }
            if let Some(at) = point.filter(|p| (start..=end).contains(p)) {
                if link_suffix && at > start {
                    mapped = Some((raw, true));
                } else if !link_suffix && mapped.is_none() && line.is_char_boundary(at - start) {
                    mapped = Some((raw + at - start, false));
                }
            }
            if !link_suffix { raw += line.len(); }
            text.push_str(line);
            if line.ends_with('\n') { text.push_str(&continuation); }
        }
    });
    if mapped.is_none() && point == Some(text.len()) { mapped = Some((raw, false)); }
    (text, mapped)
}

pub(crate) fn projected_offset(doc: &Doc, index: usize, point: usize) -> Option<(usize, bool)> {
    let (raw, offset) = block_text(doc, index, Some(point), |_, _| {});
    if super::quote::clean(&raw) != raw { return None; }
    offset
}

pub(crate) fn partial_link_suffix(doc: &Doc, body: &str, edit: std::ops::Range<usize>) -> bool {
    super::quote::visible_blocks(doc, body).into_iter().any(|(index, block)| {
        if edit.end < block.start || edit.start > block.end { return false; }
        let mut inside_suffix = false;
        let check = |link, suffix: std::ops::Range<usize>| {
            let link = block.start + link;
            let (start, end) = (block.start + suffix.start, block.start + suffix.end);
            inside_suffix |= if edit.is_empty() {
                start < edit.start && edit.start < end
            } else {
                // An entire displayed link may be removed in one action.
                edit.start < end && edit.end > start && !(edit.start <= link && edit.end >= end)
            };
        };
        if doc.blocks[index].kind.is_cell() { table_text(doc, index, check); }
        else { block_text(doc, index, None, check); }
        inside_suffix
    })
}

fn table_text(doc: &Doc, start: usize, mut suffix: impl FnMut(usize, std::ops::Range<usize>)) -> (usize, String) {
    let range = doc.table_range(start).unwrap_or(start..start + 1);
    let grid = doc.table_grid(&range);
    let widths = column_widths(&grid, |cell| {
        let mut width = 0;
        visit_run_text(&cell.runs, |run, _, _| width += run.chars().count());
        width
    });
    let mut text = String::new();
    for (row, cells) in grid.into_iter().enumerate() {
        if row != 0 { text.push('\n'); }
        let last = cells.len().saturating_sub(1);
        for (column, cell) in cells.into_iter().enumerate() {
            if column != 0 { text.push_str(" | "); }
            let mut link = 0;
            let mut width = 0;
            visit_run_text(&cell.runs, |run, is_suffix, starts_link| {
                let at = text.len();
                if starts_link { link = at; }
                if is_suffix { suffix(link, at..at + run.len()); }
                width += run.chars().count();
                text.push_str(&run.replace('\n', " "));
            });
            if column < last { pad_to(&mut text, width, widths[column]); }
        }
    }
    (range.end, text)
}

/// The widest cell text of each column, so the text/plain table lines up in a monospace font.
fn column_widths(grid: &[Vec<Block>], width: impl Fn(&Block) -> usize) -> Vec<usize> {
    let cols = grid.iter().map(Vec::len).max().unwrap_or(0);
    (0..cols).map(|c| grid.iter().filter_map(|row| row.get(c)).map(&width).max().unwrap_or(0)).collect()
}

fn pad_to(text: &mut String, width: usize, column: usize) {
    text.extend(std::iter::repeat_n(' ', column.saturating_sub(width)));
}

/// Text projected by each editable block or atomic group, indexed into the source document.
pub(crate) fn text_parts(doc: &Doc) -> Vec<(usize, String)> {
    if !crate::compose::rich_editor_enabled() { return legacy_text_parts(doc); }
    let bl = &doc.blocks;
    let mut out = vec![];
    let mut i = 0;
    while i < bl.len() {
        let b = &bl[i];
        let part = match &b.kind {
            Kind::Para | Kind::Code | Kind::Heading(_) | Kind::Quote | Kind::Bullet | Kind::Ordered =>
                block_text(doc, i, None, |_, _| {}).0,
            Kind::Cell { .. } => {
                let (end, table) = table_text(doc, i, |_, _| {});
                out.push((i, table));
                i = end;
                continue;
            }
            Kind::Image(img) => format!("[{}]", if img.alt.is_empty() { if img.name.is_empty() { "image" } else { &img.name } } else { &img.alt }),
            Kind::Quoted { text, cite, .. } => {
                if *cite { super::quote::reply_lines(text).collect::<Vec<_>>().join("\n") }
                else { text.clone() }
            }
            Kind::Rule => "----------".into(),
        };
        out.push((i, part));
        i += 1;
    }
    out
}

fn legacy_text_parts(doc: &Doc) -> Vec<(usize, String)> {
    let bl = &doc.blocks;
    let mut out = vec![];
    let runs_text = |runs: &[Run]| -> String {
        runs.iter().map(|r| match &r.marks.link {
            Some(l) if l.trim_start_matches("mailto:") != r.text.trim() && !r.text.contains(l.as_str()) => format!("{} <{l}>", r.text),
            _ => r.text.clone(),
        }).collect()
    };
    let mut i = 0;
    while i < bl.len() {
        let b = &bl[i];
        let part = match &b.kind {
            Kind::Code => b.text(),
            Kind::Para | Kind::Heading(_) => runs_text(&b.runs),
            Kind::Quote => runs_text(&b.runs).split('\n').map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n"),
            Kind::Bullet | Kind::Ordered => {
                let pad = "   ".repeat(b.indent as usize);
                let marker = if b.kind == Kind::Ordered { format!("{}. ", doc.ordinal(i)) } else { "- ".into() };
                let t = runs_text(&b.runs).replace('\n', &format!("\n{pad}  "));
                format!("{pad}{marker}{t}")
            }
            Kind::Cell { .. } => {
                let r = doc.table_range(i).unwrap_or(i..i + 1);
                let grid = doc.table_grid(&r);
                let widths = column_widths(&grid, |c| runs_text(&c.runs).chars().count());
                let table = grid.iter().map(|row| {
                    let last = row.len().saturating_sub(1);
                    row.iter().enumerate().map(|(column, c)| {
                        let mut cell = runs_text(&c.runs).replace('\n', " ");
                        if column < last { let width = cell.chars().count(); pad_to(&mut cell, width, widths[column]); }
                        cell
                    }).collect::<Vec<_>>().join(" | ")
                }).collect::<Vec<_>>().join("\n");
                out.push((i, table));
                i = r.end;
                continue;
            }
            Kind::Image(img) => format!("[{}]", if img.alt.is_empty() { if img.name.is_empty() { "image" } else { &img.name } } else { &img.alt }),
            Kind::Quoted { text, cite: true, .. } if text.is_empty() => { i += 1; continue; }
            Kind::Quoted { text, cite, .. } => {
                if *cite { text.lines().map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") }).collect::<Vec<_>>().join("\n") }
                else { text.clone() }
            }
            Kind::Rule => "----------".into(),
        };
        out.push((i, part));
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_projects_literal_text_even_when_the_runs_have_links() {
        let url = "https://example.test/docs";
        let code = "    Open the docs\n\tContinue\n";
        let linked = Marks { link: Some(url.into()), ..Marks::default() };
        let doc = Doc { blocks: vec![
            Block::with_text(Kind::Para, "Docs", linked.clone()),
            Block::with_text(Kind::Code, code, linked),
        ] };
        for rich in [false, true] {
            let _mode = crate::compose::RichEditorScope::for_mode(rich);
            assert_eq!(to_text(&doc), format!("Docs <{url}>\n{code}"));
            assert_eq!(projected_offset(&doc, 1, code.len()), Some((code.len(), false)));
        }
    }

    fn texts(b: &[Block]) -> Vec<String> { b.iter().map(|x| x.text()).collect() }

    /// A whole Excel CF_HTML clipboard entry (made up, in Excel's shape): its header, stylesheet,
    /// conditional comments, and a fragment that opens inside the table, at its columns.
    const EXCEL_CF_HTML: &str = "Version:1.0\r\nStartHTML:0000000105\r\nEndHTML:0000001000\r\n\
        StartFragment:0000000700\r\nEndFragment:0000000900\r\n\
        <html xmlns:o=\"urn:schemas-microsoft-com:office:office\" xmlns:x=\"urn:schemas-microsoft-com:office:excel\">\r\n\
        <head><meta name=ProgId content=Excel.Sheet><style><!--table {mso-displayed-decimal-separator:\"\\.\";}\r\n\
        .xl65 {font-weight:700; mso-number-format:General;}--></style>\r\n\
        <!--[if gte mso 9]><xml><x:ExcelWorkbook><x:ActiveSheet>0</x:ActiveSheet></x:ExcelWorkbook></xml><![endif]--></head>\r\n\
        <body link=\"#0563C1\" vlink=\"#954F72\">\r\n<table border=0 cellpadding=0 cellspacing=0 width=208>\r\n\
        <!--StartFragment-->\r\n <col width=64 span=2 style='width:48pt'>\r\n <col width=80 style='width:60pt'>\r\n \
        <tr height=20 style='height:15.0pt'>\r\n  \
        <td height=20 class=xl65 width=64>Item</td>\r\n  <td class=xl65>Qty</td>\r\n  <td class=xl65>Note</td>\r\n </tr>\r\n \
        <tr height=20>\r\n  <td height=20><b>Apples</b></td>\r\n  <td align=right>3</td>\r\n  <td class=xl66></td>\r\n </tr>\r\n\
        <!--EndFragment-->\r\n</table>\r\n</body>\r\n</html>\r\n";

    #[test]
    fn excel_clipboard_fragment_imports_as_one_table() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let fragment = crate::rte::clipboard_fragment(EXCEL_CF_HTML);
        let b = import(&fragment);
        assert!(b.iter().all(|block| block.kind.is_cell()), "{b:?}");
        assert_eq!(texts(&b), ["Item", "Qty", "Note", "Apples", "3", ""]);
        assert!(matches!(b[5].kind, Kind::Cell { table: 0, row: 1, col: 2, header: false, .. }));
        assert!(b[3].runs[0].marks.bold && !b[0].runs[0].marks.bold, "the stylesheet is not read");
        assert_eq!(b[4].align, Align::Right);
        // Windows hands over only the fragment; one that starts at any part of a table works too
        let start = EXCEL_CF_HTML.find("<!--StartFragment-->").unwrap() + 20;
        let windows = &EXCEL_CF_HTML[start..EXCEL_CF_HTML.find("<!--EndFragment-->").unwrap()];
        assert_eq!(texts(&import(&crate::rte::clipboard_fragment(windows))), texts(&b));
        assert!(windows.trim_start().starts_with("<col "));
        let rows = "<tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr>";
        for part in [rows.to_string(), format!("<colgroup><col><col></colgroup><tbody>{rows}</tbody>"), format!("<TBODY>{rows}</TBODY>"), rows[4..].to_string()] {
            let b = import(&crate::rte::clipboard_fragment(&part));
            assert_eq!(texts(&b), ["a", "b", "c", "d"], "{part}");
            assert!(matches!(b[3].kind, Kind::Cell { table: 0, row: 1, col: 1, .. }), "{part}");
        }
        assert_eq!(crate::rte::clipboard_fragment("<p>Hi</p><table><tr><td>x</td></tr></table>"), "<p>Hi</p><table><tr><td>x</td></tr></table>");
        // bold and italic set on a cell itself (Google Sheets) are kept
        let sheets = import("<table><tr><td style=\"font-weight:bold\">Head</td><td style=\"font-style:italic\">note</td><td>plain</td></tr></table>");
        assert!(sheets[0].runs[0].marks.bold && sheets[1].runs[0].marks.italic && sheets[2].runs[0].marks.is_plain());
    }

    #[test]
    fn a_sparse_table_cannot_allocate_a_huge_rectangle() {
        let first = "<td colspan=64>wide</td>".repeat(16);
        let rest = "<tr><td>narrow</td></tr>".repeat(100);
        let blocks = import(&format!("<table><tr>{first}</tr>{rest}</table>"));
        assert!(blocks.len() < 200);
        assert!(blocks.iter().all(|b| !b.kind.is_cell()));
        assert_eq!(blocks.iter().filter(|b| b.text() == "narrow").count(), 100);
    }

    #[test]
    fn a_caption_stays_outside_a_ragged_table() {
        let doc = Doc { blocks: import("<table><caption>Title</caption><tr><td>A</td><td>B</td></tr><tr><td>C</td></tr></table>") };
        assert_eq!(doc.blocks[0].text(), "Title");
        let r = doc.table_range(1).unwrap();
        assert_eq!(doc.table_dims(&r), (2, 2));
        assert_eq!(r.len(), 4);
    }

    #[test]
    fn plain_editor_retains_a_merge_when_sending_the_table() {
        let _mode = crate::compose::RichEditorScope::for_mode(false);
        let doc = Doc { blocks: import("<table><tr><td colspan=2>Title</td></tr><tr><td>A</td><td>B</td></tr></table>") };
        let sent = export(&doc);
        assert!(sent.contains("colspan=\"2\""));
        assert_eq!(sent.matches("<td").count(), 3);
    }

    #[test]
    fn merged_cells_keep_later_values_under_their_headers() {
        let rows = |html: &str| {
            let doc = Doc { blocks: import(html) };
            let range = doc.table_range(0).unwrap();
            doc.table_grid(&range).into_iter().map(|row| row.iter().map(Block::text).collect::<Vec<_>>()).collect::<Vec<_>>()
        };
        assert_eq!(rows("<table><tr><td colspan=2>Name</td><td>Qty</td></tr>\
            <tr><td rowspan=2>Fruit</td><td>Apple</td><td>3</td></tr><tr><td>Pear</td><td>12</td></tr></table>"),
            [["Name", "", "Qty"], ["Fruit", "Apple", "3"], ["", "Pear", "12"]]);
        // a span is at most 64 wide
        let wide = Doc { blocks: import("<table><tr><td colspan=100000 rowspan=0>x</td><td>y</td></tr><tr><td>a</td></tr></table>") };
        assert_eq!(wide.table_dims(&wide.table_range(0).unwrap()), (2, 65));
    }

    #[test]
    fn a_table_exports_and_imports_back_the_same() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let cell = |row, col, header, text: &str| Block::with_text(Kind::cell(0, row, col, header), text, Marks::default());
        let mut right = cell(1, 1, false, "3");
        right.align = Align::Right;
        let mut bold = cell(1, 0, false, "");
        bold.insert(0, "Apples", &Marks { bold: true, ..Default::default() });
        let mut doc = Doc { blocks: vec![Block::para("Order:"), cell(0, 0, true, "Item"), cell(0, 1, true, "Qty"), bold, right,
            cell(2, 0, false, "two\nlines"), cell(2, 1, false, "ends in a break\n"), Block::para("")] };
        doc.fix();
        let html = export(&doc);
        assert!(html.matches("text-align").count() == 6 && html.contains("text-align:right"), "{html}");
        let mut back = Doc { blocks: import(&html) };
        back.fix();
        assert_eq!(back.blocks[1..7], doc.blocks[1..7], "{html}");
        assert_eq!(export(&back), html);
    }

    #[test]
    fn a_styled_empty_or_unclosed_cell_does_not_bold_what_follows() {
        let _rich = crate::compose::RichEditorScope::enabled();
        for html in [
            "<table><tr><td style=\"font-weight:bold\"/><td>after</td></tr><tr><td>x</td><td>y</td></tr></table><p>Below</p>",
            "<table><tr><td style=\"font-weight:BOLD\"></td><td>after</td></tr><tr><td>x</td><td>y</td></tr></table><p>Below</p>",
            "<table><tr><td style=\"font-weight:700\">Head<td>after</tr><tr><td style=\"font-style:italic\">x<td>y</table><p>Below</p>",
        ] {
            let b = import(html);
            for block in b.iter().filter(|block| ["after", "x", "y", "Below"].contains(&block.text().as_str())) {
                let marks = &block.runs[0].marks;
                if block.text() == "x" && html.contains("italic") { assert!(marks.italic && !marks.bold, "{html}: {b:?}"); continue; }
                assert!(marks.is_plain(), "{html}: {:?} in {b:?}", block.text());
            }
            assert!(b.iter().any(|block| block.text() == "Below"), "{html}: {b:?}");
        }
    }

    #[test]
    fn tab_separated_grids_import_as_a_table_and_other_text_does_not() {
        let b = import_tsv("Item\tQty\r\nApples\t3\r\nPears\t\r\n").unwrap();
        assert_eq!(texts(&b), ["Item", "Qty", "Apples", "3", "Pears", ""]);
        assert!(matches!(b[5].kind, Kind::Cell { row: 2, col: 1, .. }));
        for text in ["one\ttwo", "a\tb\nc", "plain\ntext", "\tindented\n\tcode", ""] {
            assert!(import_tsv(text).is_none(), "{text:?}");
        }
        let wide = format!("{}\n{}", "x\t".repeat(MAX_TSV_CELLS / 2), "x\t".repeat(MAX_TSV_CELLS / 2));
        assert!(import_tsv(&wide).is_none());
    }

    #[test]
    fn plain_text_tables_line_up_their_columns() {
        for rich in [true, false] {
            let _mode = crate::compose::RichEditorScope::for_mode(rich);
            let doc = Doc { blocks: import("<table><tr><td>Item</td><td>Qty</td><td>Note</td></tr><tr><td>Apples</td><td>3</td><td></td></tr><tr><td>Fig</td><td>12</td><td>ripe</td></tr></table>") };
            assert_eq!(to_text(&doc), "Item   | Qty | Note\nApples | 3   | \nFig    | 12  | ripe", "rich {rich}");
        }
    }

    #[test]
    fn import_inline_marks() {
        let b = import("<p>Hello <b>bold</b> <i>it</i> <a href=\"https://x.y\">link</a> <span style=\"color: rgb(255,0,0); font-size:18px\">red</span></p>");
        assert_eq!(b.len(), 1);
        let r = &b[0].runs;
        assert!(r.iter().any(|r| r.text == "bold" && r.marks.bold));
        assert!(r.iter().any(|r| r.text == "it" && r.marks.italic));
        assert!(r.iter().any(|r| r.text == "link" && r.marks.link.as_deref() == Some("https://x.y")));
        assert!(r.iter().any(|r| r.text == "red" && r.marks.color.as_deref() == Some("#ff0000") && r.marks.size == Some(18)));
    }

    #[test]
    fn import_blocks_and_lists() {
        let b = import("<h1>T</h1><div>a<br>b</div><div><br></div><ul><li><p>one</p></li><li>two<ul><li>sub</li></ul></li></ul><ol><li>n</li></ol><blockquote><p>q</p></blockquote><pre>x\n  y</pre>");
        let kinds: Vec<Kind> = b.iter().map(|x| x.kind.clone()).collect();
        assert_eq!(kinds, vec![Kind::Heading(1), Kind::Para, Kind::Para, Kind::Bullet, Kind::Bullet, Kind::Bullet, Kind::Ordered, Kind::Quote, Kind::Code]);
        assert_eq!(texts(&b), vec!["T", "a\nb", "", "one", "two", "sub", "n", "q", "x\n  y"]);
        assert_eq!(b[5].indent, 1);
    }

    #[test]
    fn import_table() {
        let b = import("<table><tr><th>A</th><th>B</th></tr><tr><td>1</td></tr></table><p>after</p>");
        assert_eq!(b.len(), 5);
        assert!(matches!(b[0].kind, Kind::Cell { row: 0, col: 0, header: true, .. }));
        assert!(matches!(b[3].kind, Kind::Cell { row: 1, col: 1, .. }));
        assert_eq!(b[4].text(), "after");
    }

    #[test]
    fn named_entities_in_mail_and_import() {
        let h = "<p>&uuml;&ouml;&ccedil;</p>";
        assert_eq!(reader_text(h).trim(), "üöç");
        assert_eq!(html_text(h).trim(), "üöç");
        assert_eq!(texts(&import(h)), ["üöç"]);
        assert_eq!(crate::html_to_text(h), "üöç");
        assert_eq!(decode_entities("&unknown; &amp;lt; &#x26;"), "&unknown; &lt; &");
    }

    #[test]
    fn numeric_entity_in_plain_summary() {
        assert_eq!(crate::html_to_text("&#8217;"), "’");
    }

    #[test]
    fn body_implicitly_ends_head() {
        let h = "<head><title>hidden</title><style>p{}</style><BODY class='x'><p>visible</p></body>";
        assert_eq!(reader_text(h).trim(), "visible");
        assert_eq!(texts(&import(h)), ["visible"]);
        assert_eq!(crate::rte::sanitize::quoted(h), "<p>visible</p>");
        let nested = "<head><script>let s='<body>bad';</script><body>ok";
        assert_eq!(reader_text(nested).trim(), "ok");
        assert_eq!(crate::rte::sanitize::quoted(nested), "ok");
    }

    #[test]
    fn import_whitespace_and_entities() {
        let b = import("<div>\n   a  &amp;   b&nbsp;&nbsp;c\n</div>");
        assert_eq!(texts(&b), vec!["a & b  c"]);
        let b = import("<style>p{}</style><!-- x --><p>ok</p>");
        assert_eq!(texts(&b), vec!["ok"]);
    }

    #[test]
    fn round_trip() {
        // both editors: the rich one (the default) and the plain one ("Plain text only")
        for rich in [true, false] {
            let _mode = crate::compose::RichEditorScope::for_mode(rich);
            let src = "<h2>Title</h2><div>Plain <strong>bold</strong> and <em>it</em></div><ul><li>a</li><li>b<ol><li>c</li></ol></li></ul><table><tr><td>x</td><td>y</td></tr></table><blockquote><div>quote</div></blockquote>";
            let d1 = Doc { blocks: import(src) };
            let html = export(&d1);
            let d2 = Doc { blocks: import(&html) };
            assert_eq!(d1.blocks.iter().map(|b| (&b.kind, b.indent, b.text(), b.runs.iter().map(|r| r.marks.clone()).collect::<Vec<_>>())).collect::<Vec<_>>(),
                       d2.blocks.iter().map(|b| (&b.kind, b.indent, b.text(), b.runs.iter().map(|r| r.marks.clone()).collect::<Vec<_>>())).collect::<Vec<_>>(), "rich {rich}: {html}");
            assert!(html.contains("<strong>bold</strong>") && html.contains("<em>it</em>"), "rich {rich}: {html}");
            assert!(html.contains("<ol"));
        }
    }

    #[test]
    fn heading_placeholders_are_preserved_without_opening_a_second_table_cell() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let h = Doc { blocks: vec![Block::new(Kind::Heading(1)), Block::new(Kind::Heading(3))] };
        let output = export(&h);
        assert!(output.contains("<br></h1>") && output.contains("<br></h3>"));
        assert_eq!(import(&output), h.blocks);
        assert_eq!(import("<h6>Small</h6>")[0].kind, Kind::Heading(3));
        let cell = import("<table><tr><td><h2></h2>Still one cell</td><td>Next</td></tr></table>");
        assert_eq!(cell.len(), 2);
        assert!(cell.iter().all(|block| block.kind.is_cell()));
        assert_eq!(cell[0].text(), "Still one cell");
    }

    #[test]
    fn spacer_list_item_is_not_imported_as_an_editable_bullet() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let blocks = import("<ul><li style=\"list-style:none\"><ul><li>Nested</li></ul></li></ul>");
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].text(), "Nested");
        assert_eq!(blocks[0].indent, 1);
    }

    #[test]
    fn html_and_draft_round_trip_existing_links_without_dangerous_schemes() {
        let _rich = crate::compose::RichEditorScope::enabled();
        for href in ["javascript:alert(1)", "JavA\tScript:alert(1)", "data:text/plain,hello", "file:///unsafe", "vbscript:bad"] {
            let html = format!("<p><a href=\"{href}\">Text</a></p>");
            assert!(import(&html)[0].runs[0].marks.link.is_none(), "{href}");
            assert!(!clean_draft_html(&html).contains("href="), "{href}");
            let mut block = Block::para("Text");
            block.runs[0].marks.link = Some(href.into());
            let doc = Doc { blocks: vec![block] };
            assert!(!export(&doc).contains("href="), "{href}");
            assert_eq!(to_text(&doc), "Text");
        }
        for href in ["http://example.test", "https://example.test/a?x=1&amp;y=2", "mailto:demo@example.test",
            "tel:+15550100", "./contact", "#anchor", "cid:contact-card"] {
            let html = format!("<a href=\"{href}\">Text</a>");
            let blocks = import(&html);
            assert_eq!(blocks[0].runs[0].marks.link.as_deref(), Some(decode_entities(href).as_str()));
            let exported = export(&Doc { blocks: blocks.clone() });
            assert!(exported.contains(&format!("href=\"{href}\"")), "{exported}");
            assert_eq!(import(&clean_draft_html(&exported)), blocks);
        }
        let nested = clean_draft_html(r#"<a href="java&amp;#115;cript:bad">Text</a>"#);
        assert!(!nested.contains("href"));
        assert!(!clean_draft_html(r#"<a href="java&#115;cript:bad">Text</a>"#).contains("href"));
    }

    #[test]
    fn plain_text_output() {
        let d = Doc { blocks: import("<p>Hi <a href=\"https://a.b\">site</a></p><ul><li>x</li></ul><ol><li>y</li><li>z</li></ol><blockquote>q</blockquote>") };
        assert_eq!(to_text(&d), "Hi site <https://a.b>\n- x\n1. y\n2. z\n> q");
    }

    #[test]
    fn export_escapes() {
        let d = Doc { blocks: vec![Block::para("a<b>&  c")] };
        let h = export(&d);
        assert!(h.contains("a&lt;b&gt;&amp; &nbsp;c"));
    }

    #[test]
    fn styled_table_round_trips_through_export_sanitize_and_import() {
        let _rich = crate::compose::RichEditorScope::enabled();
        assert_eq!(norm_color("cornflowerblue").as_deref(), Some("#6495ed"));
        assert_eq!(norm_color("rgb(0 0 0)").as_deref(), Some("#000000"));
        assert_eq!(norm_color("rgb(255 128 0 / 1)").as_deref(), Some("#ff8000"));
        let hdr_look = Arc::new(CellLook {
            bg: Some([0x44, 0x72, 0xc4]),
            borders: Some([None, None, Some(Border { width: 2, color: [0, 0, 0] }), None]),
            color: Some([255, 255, 255]),
            bold: true,
            italic: false,
            size: Some(18),
        });
        let empty_look = Arc::new(CellLook {
            bg: Some([0xff, 0xf2, 0xcc]),
            borders: Some([None; 4]),
            color: Some([0xc0, 0x00, 0x00]),
            bold: false,
            italic: true,
            size: Some(11),
        });
        let mut c0 = Block::with_text(
            Kind::Cell { table: 0, row: 0, col: 0, header: false, width: 140, look: Some(hdr_look) },
            "Item",
            Marks { bold: true, color: Some("#ffffff".into()), size: Some(18), ..Default::default() },
        );
        c0.align = Align::Center;
        let c1 = Block::with_text(
            Kind::Cell { table: 0, row: 0, col: 1, header: false, width: 64, look: Some(Arc::new(CellLook { borders: Some([None; 4]), ..Default::default() })) },
            "Qty",
            Marks::default(),
        );
        let c2 = Block::with_text(
            Kind::Cell { table: 0, row: 1, col: 0, header: false, width: 140, look: Some(empty_look) },
            "",
            Marks::default(),
        );
        let mut c3 = Block::with_text(
            Kind::Cell { table: 0, row: 1, col: 1, header: false, width: 64, look: Some(Arc::new(CellLook {
                borders: Some([Some(Border { width: 1, color: [0x64, 0x95, 0xed] }); 4]),
                ..Default::default()
            })) },
            "42",
            Marks::default(),
        );
        c3.align = Align::Right;
        let doc = Doc { blocks: vec![Block::para("Order:"), c0, c1, c2, c3, Block::para("")] };
        let html = export(&doc);
        assert!(html.contains("border-collapse:collapse"), "{html}");
        assert!(html.contains("<table width=\"204\" style=\"border-collapse:collapse;margin:6px 0;width:204px\""), "{html}");
        assert!(html.contains("<colgroup><col width=\"140\" style=\"width:140px\"><col width=\"64\" style=\"width:64px\"></colgroup>"), "{html}");
        assert!(html.contains("<td width=\"140\""), "{html}");
        assert!(html.contains("width:120px;"), "{html}");
        assert!(html.contains("border-bottom:2px solid #000000;"), "{html}");
        assert!(html.contains("border:none;"), "{html}");
        let cleaned = clean_draft_html(&html);
        let back = Doc { blocks: import_with_quotes(&cleaned) };
        assert_eq!(back.blocks[1..5], doc.blocks[1..5], "{cleaned}");
        assert_eq!(export(&back), html);
    }

    #[test]
    fn old_draft_table_without_looks_imports_unchanged() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let old_html = format!(
            "{BODY_WRAPPER}<p style=\"margin:4px 0;\">Before</p>\
            <table style=\"border-collapse:collapse;margin:6px 0\" cellpadding=\"0\" cellspacing=\"0\">\
            <tr><th style=\"border:1px solid #d4d4d8;padding:6px 10px;vertical-align:top;background-color:#f4f4f5;font-weight:700;text-align:left\">Item</th>\
            <th style=\"border:1px solid #d4d4d8;padding:6px 10px;vertical-align:top;background-color:#f4f4f5;font-weight:700;text-align:right\">Qty</th></tr>\
            <tr><td style=\"border:1px solid #d4d4d8;padding:6px 10px;vertical-align:top;text-align:left\">Apples</td>\
            <td style=\"border:1px solid #d4d4d8;padding:6px 10px;vertical-align:top;text-align:right\">3</td></tr>\
            </table><p style=\"margin:4px 0;\"><br></p></div>"
        );
        let doc = Doc { blocks: import_with_quotes(&clean_draft_html(&old_html)) };
        let cells: Vec<_> = doc.blocks.iter().filter(|b| b.kind.is_cell()).collect();
        assert_eq!(cells.len(), 4);
        for c in &cells {
            assert_eq!(c.kind.cell_width(), 0, "{c:?}");
            assert_eq!(c.kind.cell_look(), None, "{c:?}");
        }
        assert_eq!(export(&doc), old_html);
    }

    #[test]
    fn css_size_px_keeps_large_sizes_and_rejects_non_finite() {
        let _rich = crate::compose::RichEditorScope::enabled();
        assert_eq!(css_size_px("60px"), Some(60));
        assert_eq!(css_size_px("72px"), Some(72));
        assert_eq!(css_size_px("NaNpx"), None);
        assert_eq!(css_size_px("infpx"), None);
        assert_eq!(css_size_px("-10px"), None);
        assert_eq!(css_size_px("0px"), None);
        // Existing draft with 60px text round-trips without shrinking to 48px
        let blocks = import("<p><span style=\"font-size:60px\">Big</span></p>");
        assert_eq!(blocks[0].runs[0].marks.size, Some(60));
        // Narrow column (< 20px) clamps CSS content-box width to 1px while keeping outer width attr
        let narrow = Doc { blocks: vec![
            Block::with_text(Kind::Cell { table: 0, row: 0, col: 0, header: false, width: 15, look: None }, "A", Marks::default()),
            Block::with_text(Kind::Cell { table: 0, row: 0, col: 1, header: false, width: 40, look: None }, "B", Marks::default()),
        ] };
        let html = export(&narrow);
        assert!(html.contains("<td width=\"15\" style=\"border:1px solid #d4d4d8;padding:6px 10px;vertical-align:top;width:1px;"), "{html}");
        assert!(html.contains("<td width=\"40\" style=\"border:1px solid #d4d4d8;padding:6px 10px;vertical-align:top;width:20px;"), "{html}");
        assert_eq!(import(&html)[0].kind.cell_width(), 15);
    }
}

// ---------------------------------------------------------------- quoted originals

/// An original message's HTML cleaned for quoting (see [`super::sanitize`]): nothing that runs or
/// loads, the quote markers of the clients kept.
pub fn clean_quoted_html(h: &str) -> String {
    super::sanitize::quoted(h).trim().to_string()
}

/// Plain text of an HTML fragment (for the collapsed quote and text/plain).
pub fn html_text(h: &str) -> String {
    let d = Doc { blocks: import(h) };
    to_text(&d)
}

/// Text for a reader without a WebView. A link contributes its target once, even when the
/// label spans several inline elements.
pub(crate) fn reader_text(html: &str) -> String {
    /// `blank`: the line being written has no text yet.
    fn finish_link(out: &mut String, link: Option<(usize, String)>, blank: &mut bool) {
        let Some((start, url)) = link else { return };
        let label = out[start..].trim();
        if label == url { return; }
        if label.is_empty() {
            out.push_str(&url);
            *blank = false;
        } else {
            let end = out.trim_end().len();
            out.insert_str(end, &format!(" ({url})"));
        }
    }

    fn new_line(out: &mut String, blank: &mut bool) {
        if !*blank { out.push('\n'); }
        *blank = true;
    }

    let mut out = String::new();
    let mut link = None;
    let mut blank = true;
    for token in tokenize(html) {
        match token {
            Tok::Text(text) => {
                let last = text.rsplit_once('\n').map(|(_, last)| last);
                blank = (blank || last.is_some()) && last.unwrap_or(&text).trim().is_empty();
                out.push_str(&text.replace('\u{a0}', " "));
            }
            Tok::Open { name, attrs, .. } if name == "a" => {
                finish_link(&mut out, link.take(), &mut blank);
                link = attr(&attrs, "href").map(str::trim).filter(|url| !url.is_empty())
                    .map(|url| (out.len(), url.to_owned()));
            }
            Tok::Close(name) if name == "a" => finish_link(&mut out, link.take(), &mut blank),
            Tok::Open { name, .. } if name == "br" => { out.push('\n'); blank = true; }
            // a block starts a line of its own, also after loose text ("Hello<div>World</div>")
            Tok::Open { name, .. } | Tok::Close(name) if matches!(name.as_str(), "li" | "ul" | "ol") => new_line(&mut out, &mut blank),
            Tok::Open { name, .. } if matches!(name.as_str(), "p" | "div" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "pre") => new_line(&mut out, &mut blank),
            Tok::Close(name) if matches!(name.as_str(), "p" | "div" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6") => { out.push('\n'); blank = true; }
            _ => {}
        }
    }
    finish_link(&mut out, link, &mut blank);
    let mut text = String::new();
    for line in out.trim().lines().map(str::trim) {
        if !line.is_empty() || !text.ends_with("\n\n") {
            text.push_str(line);
            text.push('\n');
        }
    }
    text.truncate(text.trim_end().len());
    text
}

/// The look of a quote's blockquote: Gmail's own, so Gmail folds it.
// overflow-x:auto keeps whatever the original paints inside the quote's box (a wide table scrolls)
pub const QUOTE_STYLE: &str = "margin:0px 0px 0px 0.8ex;border-left:1px solid rgb(204,204,204);padding-left:1ex;overflow-x:auto";
/// What earlier drafts wrote.
const OLD_QUOTE_STYLE: &str = "margin:0 0 0 .8ex;border-left:2px solid #d4d4d8;padding-left:1ex";
/// The start of the blockquote of a reply's quote (`type="cite"` is what Thunderbird and Apple
/// Mail write, the class what Gmail trims by).
const QUOTE_OPEN: &str = "<blockquote class=\"gmail_quote\" type=\"cite\"";

const QUOTE_CONTAINER: &str = "<div class=\"gmail_quote gmail_quote_container\">";
const QUOTE_ATTR: &str = "<div dir=\"ltr\" class=\"gmail_attr\">";

/// Accept the composer's own quote format if the authored content around it is plain.
pub fn plain_quote_draft(html: &str) -> bool {
    let Some(body) = html.strip_prefix(WRAP_OPEN).and_then(|h| h.strip_suffix("</div>")) else { return false };
    let start = fwd_open();
    let end = fwd_close();
    if let Some((head, quoted)) = body.split_once(&start) {
        return quoted.rsplit_once(&end).is_some_and(|(_, tail)| plain_image_draft(head) && plain_image_draft(tail));
    }
    let legacy = format!("<blockquote type=\"cite\" style=\"{OLD_QUOTE_STYLE}\">");
    if let Some((head, quote)) = body.split_once(&legacy) {
        return quote_end(&quote.to_ascii_lowercase(), 0)
            .is_some_and(|(_, after)| plain_image_draft(head) && plain_image_draft(&quote[after..]));
    }
    let Some((head, rest)) = body.split_once(QUOTE_CONTAINER) else { return false };
    let opening = format!("{QUOTE_OPEN} style=\"{QUOTE_STYLE}\">");
    let Some((attr, quote)) = rest.split_once(&opening) else { return false };
    // The attribution in an mdmail draft is escaped text followed by a line break.
    if !attr.is_empty() && !attr.strip_prefix(QUOTE_ATTR).and_then(|a| a.strip_suffix("<br></div>"))
        .is_some_and(|a| !a.contains('<')) { return false; }
    let Some((_, after)) = quote_end(&quote.to_ascii_lowercase(), 0) else { return false };
    quote[after..].strip_prefix("</div>").is_some_and(|tail| plain_image_draft(head) && plain_image_draft(tail))
}

/// Accept only structures the plain composer can round-trip. Check source attributes as
/// well as the imported document, since the importer ignores some styles and tags.
pub fn plain_image_draft(html: &str) -> bool {
    tokenize_with_raw_tags(html, true).into_iter().all(|token| match token {
        Tok::Text(_) => true,
        Tok::Close(name) => matches!(name.as_str(), "p" | "div" | "br" | "img" | "html" | "body")
            || (crate::compose::rich_editor_enabled() && name == "span"),
        Tok::Open { name, attrs, .. } => match name.as_str() {
            "html" | "body" | "br" => attrs.is_empty(),
            "span" if crate::compose::rich_editor_enabled() => attrs.len() == 1
                && attr(&attrs, "style") == Some("white-space:pre-wrap"),
            "p" | "div" => attrs.iter().all(|(key, value)| key == "style" && (
                value.is_empty() || value == "margin:4px 0;"
                || (name == "div" && value == "font-family:'Segoe UI',-apple-system,Roboto,Helvetica,Arial,sans-serif;font-size:14px;line-height:1.5")
            )),
            "img" => attr(&attrs, "src").and_then(image_cid).is_some()
                && attrs.iter().all(|(key, value)| match key.as_str() {
                    "src" | "alt" => true,
                    "width" => value.parse::<u32>().is_ok(),
                    "style" => value == "max-width:100%;height:auto"
                        || value.split_once("px;").is_some_and(|(width, tail)| {
                            width.strip_prefix("width:").is_some_and(|n| n.parse::<u32>().is_ok())
                                && tail == "max-width:100%;height:auto"
                        }),
                    _ => false,
                }),
            _ => false,
        },
    })
}

/// Decode an RFC 2392 URL for matching against a MIME Content-ID.
/// The scheme is case-insensitive. The ID is compared verbatim after decoding.
pub fn cid_url(url: &str) -> Option<std::borrow::Cow<'_, str>> {
    if !crate::compose::rich_editor_enabled() {
        let prefix = url.get(..4)?;
        let id = &url[4..];
        return (prefix.eq_ignore_ascii_case("cid:") && !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"@_+.-%!=~".contains(&b)))
            .then_some(std::borrow::Cow::Borrowed(id));
    }
    rich_cid_url(url)
}

fn image_cid(url: &str) -> Option<std::borrow::Cow<'_, str>> {
    if crate::compose::rich_editor_enabled() { rich_cid_url(url) }
    else { url.strip_prefix("cid:").map(std::borrow::Cow::Borrowed) }
}

pub(crate) fn rich_cid_url(url: &str) -> Option<std::borrow::Cow<'_, str>> {
    use std::borrow::Cow;
    let (scheme, id) = url.trim().split_once(':')?;
    if !scheme.eq_ignore_ascii_case("cid") || id.is_empty()
        || id.contains(|c: char| c.is_whitespace() || c.is_control()) {
        return None;
    }
    if !id.contains('%') { return Some(Cow::Borrowed(id)); }
    let mut bytes = id.bytes().peekable();
    let mut decoded = Vec::with_capacity(id.len());
    let hex = |b: u8| (b as char).to_digit(16).map(|n| n as u8);
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let mut lookahead = bytes.clone();
            if let Some((hi, lo)) = lookahead.next().and_then(hex).zip(lookahead.next().and_then(hex)) {
                decoded.push(hi * 16 + lo);
                bytes = lookahead;
                continue;
            }
        }
        decoded.push(b);
    }
    let id = String::from_utf8(decoded).ok()?;
    (!id.contains(char::is_control)).then_some(Cow::Owned(id))
}

pub(crate) fn content_id(header: &str) -> &str {
    if !crate::compose::rich_editor_enabled() { return header.trim_matches(['<', '>']); }
    let header = header.trim();
    header.strip_prefix('<').and_then(|id| id.strip_suffix('>')).unwrap_or(header)
}

// The flag-off reader and composer use dfca648's exact matching, including
// stylesheets, conditional comments and raw percent escapes.
fn legacy_cid_pattern() -> &'static regex::Regex {
    static CID: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"(?i)\bcid:([^\s"'<>();,]+)"#).unwrap()
    });
    &CID
}

fn rewrite_cid_css(css: &str, visit: &mut impl FnMut(&str) -> Option<String>) -> Option<String> {
    static CSS_URL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"(?i)(?:^|[\s:,(])url\s*\(\s*("[^"]*"|'[^']*'|[^)\s]+)\s*\)"#).unwrap()
    });
    let mut output = String::new();
    let mut at = 0;
    for matched in CSS_URL.captures_iter(css).filter_map(|m| m.get(1)) {
        let argument = matched.as_str();
        let url = argument.strip_prefix('"').and_then(|v| v.strip_suffix('"'))
            .or_else(|| argument.strip_prefix('\'').and_then(|v| v.strip_suffix('\''))).unwrap_or(argument);
        if let Some(replacement) = rich_cid_url(url).and_then(|id| visit(&id)) {
            output.push_str(&css[at..matched.start()]);
            output.push('"');
            output.push_str(&replacement);
            output.push('"');
            at = matched.end();
        }
    }
    if at == 0 { return None; }
    output.push_str(&css[at..]);
    Some(output)
}

fn rewrite_cid_srcset(value: &str, visit: &mut impl FnMut(&str) -> Option<String>) -> Option<String> {
    let mut changed = false;
    let items = value.split(',').map(|item| {
        let trimmed = item.trim_start();
        let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
        if let Some(replacement) = rich_cid_url(&trimmed[..end]).and_then(|id| visit(&id)) {
            changed = true;
            format!("{}{replacement}{}", &item[..item.len() - trimmed.len()], &trimmed[end..])
        } else {
            item.to_owned()
        }
    }).collect::<Vec<_>>();
    changed.then(|| items.join(","))
}

/// Inspect CID URLs in attributes and CSS. Preserve unaffected markup, text,
/// and draft markers byte for byte.
fn rewrite_cid_urls(html: &str, mut visit: impl FnMut(&str) -> Option<String>) -> std::borrow::Cow<'_, str> {
    let mut output = String::new();
    let mut written = 0;
    for token in tokenize_html(html, true, true) {
        let Tok::Open { name, mut attrs, self_close, span, raw_style } = token else { continue; };
        if matches!(name.as_str(), "script" | "title" | "xml") { continue; }
        let mut changed = false;
        for (key, value) in &mut attrs {
            let replacement = match key.as_str() {
                "src" | "href" | "background" | "poster" | "xlink:href" => rich_cid_url(value).and_then(|id| visit(&id)),
                "style" => rewrite_cid_css(value, &mut visit),
                "srcset" => rewrite_cid_srcset(value, &mut visit),
                _ => None,
            };
            if let Some(replacement) = replacement {
                *value = replacement;
                changed = true;
            }
        }
        if changed {
            output.push_str(&html[written..span.start]);
            output.push('<');
            output.push_str(&name);
            for (key, value) in attrs {
                output.push_str(&format!(" {key}=\"{}\"", esc_attr(&value)));
            }
            if self_close { output.push('/'); }
            output.push('>');
            written = span.end;
        }
        if let Some(style) = raw_style {
            if let Some(replacement) = rewrite_cid_css(&html[style.clone()], &mut visit) {
                output.push_str(&html[written..style.start]);
                output.push_str(&replacement);
                written = style.end;
            }
        }
    }
    if written == 0 { return std::borrow::Cow::Borrowed(html); }
    output.push_str(&html[written..]);
    std::borrow::Cow::Owned(output)
}

pub fn cid_references(html: &str) -> Vec<String> {
    if !crate::compose::rich_editor_enabled() {
        return legacy_cid_pattern().captures_iter(&decode_entities(html)).map(|m| m[1].to_owned()).collect();
    }
    rich_cid_references(html)
}

pub(crate) fn rich_cid_references(html: &str) -> Vec<String> {
    let mut ids = Vec::new();
    rewrite_cid_urls(html, |cid| { ids.push(cid.to_owned()); None });
    ids
}

pub fn replace_cid(html: &str, cid: &str, replacement: &str) -> String {
    if !crate::compose::rich_editor_enabled() {
        return legacy_cid_pattern().replace_all(html, |m: &regex::Captures<'_>| {
            if m[1] == *cid { replacement.to_owned() } else { m[0].to_owned() }
        }).into_owned();
    }
    rewrite_cid_urls(html, |id| (id == cid).then(|| replacement.to_owned())).into_owned()
}

pub(crate) fn remove_cid_uses(doc: &mut Doc, removed: impl Fn(&str) -> bool) {
    for block in &mut doc.blocks {
        match &mut block.kind {
            Kind::Image(image) if image.cid.as_deref().is_some_and(&removed) => {
                let label = if image.alt.is_empty() { &image.name } else { &image.alt };
                let signature = block.signature;
                *block = Block::para(label);
                block.signature = signature;
            }
            Kind::Quoted { html, text, .. } => {
                let mut dangling = std::collections::HashSet::new();
                let rewritten = rewrite_cid_urls(html, |cid| removed(cid).then(|| {
                    dangling.insert(cid.to_owned());
                    String::new()
                }));
                if let std::borrow::Cow::Owned(rewritten) = rewritten {
                    *html = rewritten;
                    let stripped = remove_cid_suffixes(text, &dangling);
                    if let Some(origins) = &mut block.quote_origins {
                        for span in origins.iter_mut() {
                            if matches!(&span.origin, super::model::TextOrigin::Image(Some(cid)) if removed(cid)) {
                                span.origin = super::model::TextOrigin::Imported;
                            }
                        }
                        super::origin::edit(origins, super::quote::edit_region(text, &stripped));
                    }
                    *text = stripped;
                }
            }
            _ => {}
        }
        for run in &mut block.runs {
            if matches!(&run.marks.origin, super::model::TextOrigin::Image(Some(cid)) if removed(cid)) {
                run.marks.origin = super::model::TextOrigin::Imported;
            }
            if run.marks.link.as_deref().and_then(rich_cid_url).is_some_and(|id| removed(&id)) {
                run.marks.link = None;
            }
        }
    }
}

/// Strip only derived address suffixes for removed references, leaving authored CID text alone.
pub(crate) fn remove_cid_suffixes(text: &str, removed: &std::collections::HashSet<String>) -> String {
    static SUFFIX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    SUFFIX.get_or_init(|| regex::Regex::new(r" <([^<>\r\n]+)>").unwrap())
        .replace_all(text, |m: &regex::Captures<'_>| {
            if rich_cid_url(&m[1]).is_some_and(|cid| removed.contains(cid.as_ref())) { String::new() }
            else { m[0].to_owned() }
        }).into_owned()
}

pub fn image_cids(html: &str) -> Vec<String> {
    tokenize(html).into_iter().filter_map(|token| {
        let Tok::Open { name, attrs, .. } = token else { return None };
        if name != "img" { return None; }
        image_cid(attr(&attrs, "src")?).map(std::borrow::Cow::into_owned)
    }).collect()
}

/// Whether `t` is a reply's attribution line: "On <date>, <who> wrote:".
pub fn is_attribution(t: &str) -> bool {
    let t = t.trim();
    t.starts_with("On ") && t.ends_with("wrote:") && !t.contains('\n')
}

/// A reply's quote the way Gmail writes it: a `gmail_quote` div holding the `gmail_attr`
/// attribution and the `gmail_quote` blockquote (with `type="cite"` for the other clients and
/// the inline style, so it shows the same everywhere). An open quote is marked by a comment
/// before it, so a saved draft opens it again.
fn quote_wrapper(attr: Option<&str>, inner: &str, open: bool) -> String {
    let mut s = String::new();
    if open { s.push_str(&open_mark()); }
    s.push_str(QUOTE_CONTAINER);
    if let Some(a) = attr { s.push_str(&format!("{QUOTE_ATTR}{}<br></div>", esc(a.trim()))); }
    s.push_str(&format!("{QUOTE_OPEN} style=\"{QUOTE_STYLE}\">{inner}</blockquote></div>"));
    s
}

/// Deepest blockquote nesting that is followed (further levels flatten into it).
pub const MAX_QUOTE_DEPTH: usize = 100;

/// Text of an HTML fragment with the blockquote depth kept: a line inside two blockquotes gets
/// "> > " in front, as a mail client writes it in text/plain.
pub fn html_text_nested(h: &str) -> String {
    quote_text_nested(h, false, false).0
}

/// Editable copies represent generated image descriptions as quotations from the source.
/// The quote prefix survives plain drafting, with the description still readable.
pub(crate) fn html_text_for_copy(h: &str) -> String {
    quote_text_nested(h, false, true).0
}

pub(crate) fn html_quote_images(h: &str) -> (String, Vec<super::model::OriginSpan>) {
    quote_text_nested(h, false, false)
}

fn quote_text_nested(h: &str, preserve_empty_tail: bool, quote_images: bool) -> (String, Vec<super::model::OriginSpan>) {
    use super::model::{OriginSpan, TextOrigin};
    const OPEN: char = '\u{E000}';
    const CLOSE: char = '\u{E001}';
    let lower = h.to_ascii_lowercase();
    let mut marked = String::with_capacity(h.len());
    let (mut i, mut real) = (0usize, 0usize);
    // levels past the cap flatten into the deepest one (a mail of thousands of nested quotes
    // must not grow the text by a prefix per line)
    while i < h.len() {
        #[cfg(test)]
        super::work::step();
        let rest = &lower[i..];
        let Some(lt) = rest.find('<') else { marked.push_str(&h[i..]); break };
        marked.push_str(&h[i..i + lt]);
        let rest = &rest[lt..];
        let at = i + lt;
        if rest.starts_with("<blockquote") && rest[11..].starts_with(|c: char| c == '>' || c.is_whitespace()) {
            let end = rest.find('>').map_or(h.len(), |e| at + e + 1);
            real += 1;
            if real <= MAX_QUOTE_DEPTH { marked.push_str(&format!("<p>{OPEN}</p>")); }
            i = end;
        } else if rest.starts_with("</blockquote") {
            let end = rest.find('>').map_or(h.len(), |e| at + e + 1);
            if real > 0 {
                if real <= MAX_QUOTE_DEPTH { marked.push_str(&format!("<p>{CLOSE}</p>")); }
                real -= 1;
            }
            i = end;
        } else {
            marked.push('<');
            i = at + 1;
        }
    }
    let mut depth = 0usize;
    let mut marks = String::new();
    let mut out: Vec<String> = vec![];
    let mut images = Vec::new();
    let mut offset = 0;
    for b in import_blocks(&marked, preserve_empty_tail) {
        #[cfg(test)]
        super::work::step();
        match b.text().trim() {
            t if t == OPEN.to_string() => { depth += 1; marks.push_str("> "); }
            t if t == CLOSE.to_string() => { if depth > 0 { depth -= 1; marks.truncate(depth * 2); } }
            _ => {
                let prefix = if quote_images && depth == 0 && matches!(b.kind, Kind::Image(_)) { "> " } else { marks.as_str() };
                let image = if let Kind::Image(img) = &b.kind { Some(img.cid.clone()) } else { None };
                let t = to_text(&Doc { blocks: vec![b] });
                for l in t.split('\n') {
                    // RFC 3676: one "> " per level, ">" alone for an empty line
                    let line = if prefix.is_empty() { l.to_string() } else if l.is_empty() { prefix.trim_end().to_string() } else { format!("{prefix}{l}") };
                    if let Some(cid) = &image {
                        images.push(OriginSpan { range: offset + line.len() - l.len()..offset + line.len(), origin: TextOrigin::Image(cid.clone()) });
                    }
                    offset += line.len() + 1;
                    out.push(line);
                }
            }
        }
    }
    if !preserve_empty_tail {
        while out.last().is_some_and(|l| l.is_empty()) { out.pop(); }
    }
    (out.join("\n"), images)
}
/// Before the blockquote of a quote that was open when the draft was saved.
/// A fresh random token (32 hex digits).
fn fresh_token() -> String {
    let mut b = [0u8; 16];
    if getrandom::fill(&mut b).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        b = t.to_le_bytes();
    }
    b.iter().map(|x| format!("{x:02x}")).collect::<String>()
}

fn token_valid(t: &str) -> bool { t.len() == 32 && t.chars().all(|c| c.is_ascii_hexdigit()) }

/// The token kept in `dir`: read when there is one, else made and stored without a race (a
/// temporary file, user-only where the platform has modes, hard-linked into place, or renamed
/// over where there are no hard links: two instances starting together end with the same
/// token). An empty file may be a racing writer's, so it is read again a few times; one that
/// stays empty, or holds no token, is replaced. A file that cannot be read is left alone
/// (logged, without any token) and this session uses a token of its own; so does a failed write.
pub fn token_in(dir: &std::path::Path) -> String {
    let path = dir.join("draft-mark.txt");
    let read = || std::fs::read_to_string(&path).map(|t| t.trim().to_string());
    let mut replace = false;
    for attempt in 0..6 {
        match read() {
            Ok(t) if token_valid(&t) => return t,
            Ok(t) if t.is_empty() && attempt < 5 => std::thread::sleep(std::time::Duration::from_millis(25)),
            Ok(_) => { eprintln!("mdmail: draft-mark.txt holds no token; replacing it"); replace = true; break; }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => { eprintln!("mdmail: draft-mark.txt cannot be read ({:?}); using a token for this session", e.kind()); return fresh_token(); }
        }
    }
    let token = fresh_token();
    let _ = std::fs::create_dir_all(dir);
    let tmp = dir.join(format!("draft-mark.{}.tmp", fresh_token()));
    let written = {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        o.open(&tmp).and_then(|mut f| f.write_all(token.as_bytes()).and_then(|_| f.sync_all()))
    };
    if let Err(e) = written {
        eprintln!("mdmail: the draft mark file cannot be written ({:?}); the token lives for this session only", e.kind());
        let _ = std::fs::remove_file(&tmp);
        return token;
    }
    let adopt = |mine: String| match read() { Ok(t) if token_valid(&t) => t, _ => mine };
    let done = if replace {
        // a bad file is replaced in one step
        let r = std::fs::rename(&tmp, &path);
        let _ = std::fs::remove_file(&tmp);
        r.map(|_| adopt(token.clone()))
    } else {
        match std::fs::hard_link(&tmp, &path) {
            Ok(()) => { let _ = std::fs::remove_file(&tmp); Ok(token.clone()) }
            // another instance was first: its token is the one
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => { let _ = std::fs::remove_file(&tmp); Ok(adopt(token.clone())) }
            // no hard links (FAT, some shares): rename the finished file into place
            Err(_) => {
                if path.exists() { let _ = std::fs::remove_file(&tmp); Ok(adopt(token.clone())) }
                else { let r = std::fs::rename(&tmp, &path); let _ = std::fs::remove_file(&tmp); r.map(|_| adopt(token.clone())) }
            }
        }
    };
    done.unwrap_or_else(|e| { eprintln!("mdmail: the draft mark file cannot be stored ({:?}); the token lives for this session only", e.kind()); token })
}

/// The secret of this installation's draft marks: a mail's author cannot know it, so a received
/// message cannot plant a mark that a reopened draft would believe. Kept in the config folder.
fn mark_token() -> &'static str {
    #[cfg(test)]
    if std::thread::current().name().is_some_and(|name| name.ends_with("flag_off_matches_dfca648_outgoing")) {
        return "00112233445566778899aabbccddeeff";
    }
    static T: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        #[cfg(test)]
        { fresh_token() }
        #[cfg(not(test))]
        { token_in(&crate::config_dir()) }
    })
}

fn open_mark() -> String { format!("<!--bb-open:{}-->", mark_token()) }
fn fwd_open() -> String { format!("<!--bb-fwd:{}-->", mark_token()) }
fn fwd_close() -> String { format!("<!--/bb-fwd:{}-->", mark_token()) }

/// A saved draft's HTML cleaned (as [`clean_quoted_html`]) with this installation's marks kept.
pub fn clean_draft_html(h: &str) -> String {
    clean_draft_html_with_cids(h, |_| true)
}

pub fn clean_draft_html_with_cids(h: &str, keep_cid: impl Fn(&str) -> bool) -> String {
    let marks = [open_mark(), fwd_open(), fwd_close()];
    super::sanitize::clean(h, &marks, crate::compose::rich_editor_enabled(), &keep_cid).trim().to_string()
}

pub(crate) fn clean_quote_html_with_cids(h: &str, keep_cid: impl Fn(&str) -> bool) -> String {
    super::sanitize::clean(h, &[], false, &keep_cid)
}

/// `h` without the marks only a draft carries (a sent message has no use for them): every
/// `<!--bb-...-->` comment, those of an older version and of other installations too.
pub fn without_marks(h: &str) -> String {
    let mut out = String::with_capacity(h.len());
    let mut rest = h;
    while let Some(i) = rest.find("<!--") {
        let tail = &rest[i..];
        let Some(e) = tail.find("-->") else { break };
        if tail.starts_with("<!--bb-") || tail.starts_with("<!--/bb-") {
            out.push_str(&rest[..i]);
            rest = &tail[e + 3..];
        } else {
            out.push_str(&rest[..i + e + 3]);
            rest = &tail[e + 3..];
        }
    }
    out.push_str(rest);
    out
}

/// Import a whole message body (drafts): a top-level `<blockquote type="cite">`
/// becomes the collapsible quoted block again.
pub fn import_with_quotes(h: &str) -> Vec<Block> {
    import_message(h, false)
}

/// Keep recognised reply and forward markers and omit ordinary blockquote subtrees before
/// the importer turns their headings, lists and tables into independent editable blocks.
pub(crate) fn import_for_learning(h: &str) -> Vec<Block> {
    import_message(h, true)
}

fn import_message(h: &str, omit_quotes: bool) -> Vec<Block> {
    #[cfg(test)]
    super::work::step();
    // a forward's original comes first: it can hold blockquotes of its own
    // the marks carry this installation's secret: the first open and the last close are the composer's
    let preserve_empty_tail = crate::compose::rich_editor_enabled();
    // An exported draft represents real blank lines with explicit paragraphs on both
    // sides of the quote. Parse the fragments with the same spacing as the whole draft.
    let preserve_spacing = preserve_empty_tail && !omit_quotes && h.trim_start().starts_with(BODY_WRAPPER);
    let import_part = |part: &str| parse_blocks(part, preserve_spacing, omit_quotes);
    let (fo, fc) = (fwd_open(), fwd_close());
    if let (Some(a), Some(b)) = (h.find(&fo), h.rfind(&fc)) {
        if a + fo.len() <= b {
            let inner = h[a + fo.len()..b].trim();
            let inner = inner.strip_prefix("<div>").and_then(|i| i.strip_suffix("</div>")).unwrap_or(inner).to_string();
            let mut blocks = import_part(&h[..a]);
            blocks.push(Block::new(Kind::Quoted { text: quote_text_nested(&inner, preserve_empty_tail, false).0, html: inner, open: true, cite: false }));
            let tail = import_part(&h[b + fc.len()..]);
            if preserve_spacing || !(tail.len() == 1 && tail[0].is_empty()) { blocks.extend(tail); }
            return blocks;
        }
    }
    // Quote matching below is for reconstructing editable drafts. A nested cite marker is
    // not the start of the outer quote, so learning strips the complete trees in the tokenizer.
    if omit_quotes { return parse_blocks(h, h.trim_start().starts_with(BODY_WRAPPER), true); }
    let lower = h.to_ascii_lowercase();
    let first = |p: &str| lower.find(p);
    let a = match (first(QUOTE_OPEN), first("<blockquote type=\"cite\"")) {
        (Some(x), Some(y)) => x.min(y),
        (Some(x), None) | (None, Some(x)) => x,
        (None, None) => return parse_blocks(h, h.trim_start().starts_with(BODY_WRAPPER), omit_quotes),
    };
    let Some(gt) = lower[a..].find('>') else { return import_part(h) };
    let inner_start = a + gt + 1;
    let Some((end, after)) = quote_end(&lower, inner_start) else { return import_part(h) };
    // the wrapper div and its attribution, when the quote came from the composer
    let (head, attr) = match lower[..a].rfind("<div class=\"gmail_quote") {
        Some(w) if lower[w..a].contains("gmail_attr") && !lower[w..a].contains("<blockquote") => (&h[..w], Some(html_text(&h[w..a]))),
        _ => (&h[..a], None),
    };
    let head = head.trim_end();
    let om = open_mark();
    let open = head.ends_with(&om);
    let mut blocks = import_part(head.strip_suffix(om.as_str()).unwrap_or(head));
    if let Some(t) = attr.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) { blocks.push(Block::para(&t)); }
    let inner = h[inner_start..end].to_string();
    blocks.push(Block::new(Kind::Quoted { text: quote_text_nested(&inner, preserve_empty_tail, false).0, html: inner, open, cite: true }));
    let tail = import_part(&h[after..]);
    if preserve_spacing || !(tail.len() == 1 && tail[0].is_empty()) { blocks.extend(tail); }
    blocks
}

/// Find the matching blockquote close and the byte following it in one pass.
fn quote_end(lower: &str, inner_start: usize) -> Option<(usize, usize)> {
    let mut depth = 1usize;
    let (mut opens, mut closes) = (lower[inner_start..].match_indices("<blockquote").peekable(),
        lower[inner_start..].match_indices("</blockquote").peekable());
    loop {
        #[cfg(test)]
        super::work::step();
        let take_open = match (opens.peek(), closes.peek()) {
            (Some((open, _)), Some((close, _))) => open < close,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if take_open {
            opens.next();
            depth += 1;
        } else {
            let (close, _) = closes.next()?;
            depth -= 1;
            if depth == 0 {
                let end = inner_start + close;
                return Some((end, end + lower[end..].find('>')? + 1));
            }
        }
    }
}

#[cfg(test)]
mod quote_tests {
    use super::*;
    #[test]
    fn quoted_round_trip() {
        let mut d = Doc { blocks: vec![Block::para("Thanks!"), Block::para("On Mon, A wrote:"),
            Block::new(Kind::Quoted { html: "<p>orig <b>x</b></p><blockquote>older</blockquote>".into(), text: "orig x".into(), open: false, cite: true })] };
        d.fix();
        let h = export(&d);
        let b = import_with_quotes(&h);
        assert_eq!(b[0].text(), "Thanks!");
        assert_eq!(b[1].text(), "On Mon, A wrote:");
        assert!(matches!(&b[2].kind, Kind::Quoted { html, .. } if html.contains("<blockquote>older</blockquote>")));
        assert!(to_text(&d).contains("> orig x"));
    }
    #[test]
    fn clean_quote() {
        let h = clean_quoted_html("<!DOCTYPE html><html><head><style>p{color:red}</style></head><body><p>hi</p><script>x()</script></body></html>");
        assert_eq!(h, "<p>hi</p>");
    }
}
// ---------------------------------------------------------------- HTML source view

pub(crate) const WRAP_OPEN: &str = "<div style=\"font-family:'Segoe UI',-apple-system,Roboto,Helvetica,Arial,sans-serif;font-size:14px;line-height:1.5\">";

/// Index of the first quoted block (reply/forward original): the source view edits what comes before it.
pub fn editable_end(doc: &Doc) -> usize {
    doc.blocks.iter().position(|b| matches!(b.kind, Kind::Quoted { .. })).unwrap_or(doc.blocks.len())
}

/// The editable part of the document as readable HTML: one block per line, without the wrapper div.
pub fn source(doc: &Doc) -> String {
    let d = Doc { blocks: doc.blocks[..editable_end(doc)].to_vec() };
    if d.blocks.is_empty() { return String::new(); }
    let h = export(&d);
    let inner = h.strip_prefix(WRAP_OPEN).and_then(|x| x.strip_suffix("</div>")).unwrap_or(&h);
    pretty(inner)
}

/// Line breaks after block-level tags (the importer ignores whitespace between blocks).
pub fn pretty(h: &str) -> String {
    let mut out = String::with_capacity(h.len() + h.len() / 16);
    let lower = h.to_ascii_lowercase();
    let ends = ["</p>", "</h1>", "</h2>", "</h3>", "</li>", "</ul>", "</ol>", "</tr>", "</table>", "</blockquote>", "</pre>", "</div>"];
    let opens = ["<ul", "<ol", "<table", "<tr"];
    let mut i = 0;
    while i < h.len() {
        let rest = &lower[i..];
        if let Some(e) = ends.iter().find(|e| rest.starts_with(**e)) {
            out.push_str(&h[i..i + e.len()]);
            out.push('\n');
            i += e.len();
            continue;
        }
        if rest.starts_with("<hr") || opens.iter().any(|o| rest.starts_with(o) && rest[o.len()..].starts_with([' ', '>'])) {
            if let Some(gt) = rest.find('>') {
                out.push_str(&h[i..i + gt + 1]);
                out.push('\n');
                i += gt + 1;
                continue;
            }
        }
        let ch = h[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    while out.ends_with('\n') { out.pop(); }
    out
}

/// The document after editing the source: the new editable part plus the untouched quoted tail.
pub fn apply_source(doc: &Doc, src: &str) -> Doc {
    let mut blocks = import(src);
    if blocks.is_empty() { blocks.push(Block::new(Kind::Para)); }
    // The source only carries src/alt/size: keep the attachment data (uploaded blob, bytes,
    // type, name) of the images that were already in the document.
    let old: Vec<&ImageData> = doc.blocks[..editable_end(doc)].iter()
        .filter_map(|b| match &b.kind { Kind::Image(i) => Some(i), _ => None }).collect();
    for b in &mut blocks {
        if let Kind::Image(img) = &mut b.kind {
            let same = old.iter().find(|o| match &img.cid { Some(c) => o.cid.as_ref() == Some(c), None => o.cid.is_none() && o.src == img.src });
            if let Some(o) = same {
                if img.blob_id.is_none() { img.blob_id = o.blob_id.clone(); }
                if img.mime.is_empty() { img.mime = o.mime.clone(); }
                if img.name.is_empty() { img.name = o.name.clone(); }
                if img.bytes.is_none() { img.bytes = o.bytes.clone(); }
            }
        }
    }
    blocks.extend(doc.blocks[editable_end(doc)..].iter().cloned());
    let mut d = Doc { blocks };
    d.fix();
    d
}

#[cfg(test)]
mod source_tests {
    use super::*;

    #[test]
    fn source_round_trip() {
        let mut bold = Block::para("");
        bold.runs.push(Run { text: "Hello ".into(), marks: Marks::default() });
        bold.runs.push(Run { text: "world".into(), marks: Marks { bold: true, ..Default::default() } });
        let mut d = Doc { blocks: vec![
            bold, Block::with_text(Kind::Heading(2), "Title", Marks::default()),
            Block::with_text(Kind::Bullet, "one", Marks::default()), Block::with_text(Kind::Bullet, "two", Marks::default()),
            Block::new(Kind::Quoted { html: "<p>orig</p>".into(), text: "orig".into(), open: false, cite: true }),
        ] };
        d.fix();
        let s = source(&d);
        assert!(!s.contains("orig"), "the quote stays out of the source view");
        assert!(s.lines().count() >= 4, "one block per line: {s}");
        let back = apply_source(&d, &s);
        let texts: Vec<String> = back.blocks.iter().map(|b| b.text()).collect();
        assert_eq!(&texts[..4], &["Hello world", "Title", "one", "two"]);
        assert!(back.blocks[0].runs.iter().any(|r| r.marks.bold && r.text == "world"));
        assert_eq!(back.blocks[1].kind, Kind::Heading(2));
        assert_eq!(back.blocks.iter().filter(|b| matches!(b.kind, Kind::Quoted { .. })).count(), 1);
        // edited source
        let e = apply_source(&d, "<p>New <i>text</i></p>\n<p>Second</p>");
        assert_eq!(e.blocks[0].text(), "New text");
        assert_eq!(e.blocks[1].text(), "Second");
        assert_eq!(e.blocks.iter().filter(|b| matches!(b.kind, Kind::Quoted { .. })).count(), 1);
    }

    #[test]
    fn source_edit_keeps_inline_image_data() {
        let img = ImageData {
            src: "cid:img1@x".into(), cid: Some("img1@x".into()), blob_id: Some("B123".into()),
            mime: "image/png".into(), name: "shot.png".into(), size: 3, width: 100, height: 50,
            bytes: Some(Arc::new(vec![1, 2, 3])), alt: String::new(),
        };
        let mut d = Doc { blocks: vec![Block::para("Hi"), Block::new(Kind::Image(img)), Block::para("")] };
        d.fix();
        let s = source(&d);
        assert!(s.contains("cid:img1@x"), "{s}");
        let e = apply_source(&d, &s.replacen("Hi", "Hi there", 1));
        let back = e.blocks.iter().find_map(|b| match &b.kind { Kind::Image(i) => Some(i.clone()), _ => None }).expect("image kept");
        assert_eq!(back.blob_id.as_deref(), Some("B123"));
        assert_eq!(back.mime, "image/png");
        assert_eq!(back.name, "shot.png");
        assert_eq!(back.bytes.as_deref().map(|b| b.len()), Some(3));
        assert_eq!(e.blocks[0].text(), "Hi there");
    }

    #[test]
    fn image_width_round_trip() {
        let img = ImageData { src: "https://x.org/a.png".into(), width: 240, height: 120, ..Default::default() };
        let d = Doc { blocks: vec![Block::new(Kind::Image(img))] };
        let h = export(&d);
        assert!(h.contains("width=\"240\""), "{h}");
        assert!(h.contains("width:240px"), "{h}");
        let b = import(&h);
        let Kind::Image(i) = &b[0].kind else { panic!("{b:?}") };
        assert_eq!(i.width, 240);
        // a CSS width alone is understood too
        let b = import("<img src=\"https://x.org/a.png\" style=\"width: 300px; height:auto\">");
        let Kind::Image(i) = &b[0].kind else { panic!() };
        assert_eq!(i.width, 300);
    }
}

#[cfg(test)]
mod token_tests {
    use super::*;

    fn dir(n: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("bb-token-{n}-{}", fresh_token()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_token_is_made_once_and_read_after() {
        let d = dir("once");
        let t = token_in(&d);
        assert!(token_valid(&t));
        assert_eq!(token_in(&d), t);
        assert_eq!(std::fs::read_to_string(d.join("draft-mark.txt")).unwrap(), t);
        // no temporary files are left
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn instances_starting_together_end_with_the_same_token() {
        let d = dir("race");
        let all: Vec<String> = (0..16).map(|_| { let d = d.clone(); std::thread::spawn(move || token_in(&d)) }).collect::<Vec<_>>().into_iter().map(|h| h.join().unwrap()).collect();
        assert!(all.iter().all(|t| *t == all[0]), "{all:?}");
        assert_eq!(std::fs::read_to_string(d.join("draft-mark.txt")).unwrap(), all[0]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_invalid_or_empty_file_is_replaced_and_an_unreadable_one_is_left() {
        let d = dir("bad");
        std::fs::write(d.join("draft-mark.txt"), "not a token").unwrap();
        let t = token_in(&d);
        assert!(token_valid(&t));
        assert_eq!(std::fs::read_to_string(d.join("draft-mark.txt")).unwrap(), t, "replaced, and the same token afterwards");
        assert_eq!(token_in(&d), t);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1, "no temporary files");
        // an empty file that stays empty is replaced too
        std::fs::write(d.join("draft-mark.txt"), "").unwrap();
        let t2 = token_in(&d);
        assert!(token_valid(&t2));
        assert_eq!(std::fs::read_to_string(d.join("draft-mark.txt")).unwrap(), t2);
        let _ = std::fs::remove_dir_all(&d);
        // a file that cannot be read (here a folder of that name): left alone, a session token
        let d = dir("unreadable");
        std::fs::create_dir(d.join("draft-mark.txt")).unwrap();
        assert!(token_valid(&token_in(&d)));
        assert!(d.join("draft-mark.txt").is_dir());
        let _ = std::fs::remove_dir_all(&d);
        // a folder that cannot take the file: the token lives in memory, no panic
        let f = std::env::temp_dir().join(format!("bb-token-file-{}", fresh_token()));
        std::fs::write(&f, "x").unwrap();
        assert!(token_valid(&token_in(&f)));
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn an_empty_file_of_a_writer_still_at_work_is_waited_for() {
        let d = dir("slow");
        std::fs::write(d.join("draft-mark.txt"), "").unwrap();
        let (d2, theirs) = (d.clone(), fresh_token());
        let t = theirs.clone();
        let h = std::thread::spawn(move || { std::thread::sleep(std::time::Duration::from_millis(40)); std::fs::write(d2.join("draft-mark.txt"), t).unwrap(); });
        assert_eq!(token_in(&d), theirs);
        h.join().unwrap();
        assert_eq!(std::fs::read_to_string(d.join("draft-mark.txt")).unwrap(), theirs);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn instances_racing_over_a_bad_file_end_with_one_token_in_the_file() {
        let d = dir("badrace");
        std::fs::write(d.join("draft-mark.txt"), "junk").unwrap();
        let all: Vec<String> = (0..8).map(|_| { let d = d.clone(); std::thread::spawn(move || token_in(&d)) }).collect::<Vec<_>>().into_iter().map(|h| h.join().unwrap()).collect();
        let on_disk = std::fs::read_to_string(d.join("draft-mark.txt")).unwrap();
        assert!(token_valid(&on_disk));
        // whoever came last holds the one on disk; a later start reads it
        assert!(all.contains(&on_disk));
        assert_eq!(token_in(&d), on_disk);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_stored_token_is_read_with_its_newline() {
        let d = dir("nl");
        std::fs::write(d.join("draft-mark.txt"), "0123456789abcdef0123456789abcdef
").unwrap();
        assert_eq!(token_in(&d), "0123456789abcdef0123456789abcdef");
        let _ = std::fs::remove_dir_all(&d);
    }
}
