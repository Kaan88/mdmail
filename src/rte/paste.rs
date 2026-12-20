//! Browser-grade cleaning for pasted clipboard HTML (Word, Word Online, Google Docs, Chrome,
//! Edge, Firefox): parses with `html5ever`, resolves simple `<style>` rules with `cssparser`,
//! and emits clean HTML that `html::import` reads well. Used ONLY for clipboard paste.
use crate::rte::html::safe_html_link;
use crate::rte::model::{Align, Border};
use cssparser::{
    AtRuleParser, CowRcStr, DeclarationParser, ParseError, Parser, ParserState,
    QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser, StyleSheetParser, Token,
};
use html5ever::interface::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::{parse_document, Attribute, ParseOpts, QualName};
use std::borrow::Cow;
use std::cell::{Cell, Ref, RefCell};
use std::collections::HashMap;

/// Maximum `<head>` bytes parsed for `<style>` rules; larger heads lose their styles, not the paste.
const MAX_STYLE_HEAD: usize = 512 * 1024;
/// Maximum total CSS bytes parsed from `<style>` elements.
const MAX_STYLE_BYTES: usize = 512 * 1024;
/// Maximum number of simple selector rules kept from `<style>` elements.
const MAX_STYLE_RULES: usize = 4096;
/// Maximum stylesheet rule inspections across one paste (guards hostile N-rules × M-elements).
const MAX_RULE_MATCHES: usize = 2_000_000;
/// Maximum element nesting depth tracked for styles and emitted wrappers (deeper nodes flatten).
const MAX_DEPTH: usize = 128;
/// Maximum list nesting depth emitted.
const MAX_LIST_LEVEL: usize = 8;

/// Returned by [`prepare_cf_html`] when the fragment itself exceeds the clipboard HTML limit.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, PartialEq, Eq)]
pub struct Oversized;

// ---------------------------------------------------------------- CF_HTML extraction

/// Prepare raw Windows `"HTML Format"` UTF-8 bytes for [`clean_for_import`], respecting
/// `max_bytes`. Returns `Ok(None)` when the clipboard format or fragment is empty so callers can
/// fall back to tab-separated plain text. An over-long head drops its styles instead of rejecting
/// the paste; only an oversized fragment returns `Err(Oversized)`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn prepare_cf_html(raw: &[u8], max_bytes: usize) -> Result<Option<String>, Oversized> {
    let raw = trim_nul(raw);
    if raw.is_empty() { return Ok(None); }
    let (head, frag) = extract_cf_html_bytes(raw);
    if frag.iter().all(u8::is_ascii_whitespace) { return Ok(None); }
    if frag.len() > max_bytes { return Err(Oversized); }
    if raw.len() <= max_bytes && head.is_none_or(|h| h.len() <= MAX_STYLE_HEAD) {
        Ok(Some(String::from_utf8_lossy(raw).into_owned()))
    } else {
        Ok(Some(String::from_utf8_lossy(frag).into_owned()))
    }
}

fn trim_nul(mut b: &[u8]) -> &[u8] {
    while b.last() == Some(&0) { b = &b[..b.len() - 1]; }
    b
}

fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() { return None; }
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Move `i` back to a UTF-8 character boundary (never inside a continuation byte `10xxxxxx`).
fn snap_char_start(b: &[u8], i: usize) -> usize {
    let mut i = i.min(b.len());
    while i > 0 && i < b.len() && (b[i] & 0xC0) == 0x80 { i -= 1; }
    i
}

/// Move `i` forward to a UTF-8 character boundary.
fn snap_char_end(b: &[u8], i: usize) -> usize {
    let mut i = i.min(b.len());
    while i < b.len() && (b[i] & 0xC0) == 0x80 { i += 1; }
    i
}

/// Split CF_HTML raw bytes into `(optional_head_context, fragment_bytes)`. Every header offset is
/// checked against bounds and UTF-8 character boundaries; broken offsets fall back cleanly.
pub(crate) fn extract_cf_html_bytes(raw: &[u8]) -> (Option<&[u8]>, &[u8]) {
    const START_MARK: &[u8] = b"<!--StartFragment-->";
    const END_MARK: &[u8] = b"<!--EndFragment-->";
    let raw = trim_nul(raw);
    let has_header = raw.len() >= 8 && raw[..8].eq_ignore_ascii_case(b"version:");
    if !has_header {
        if let (Some(a), Some(b)) = (find_bytes(raw, START_MARK), find_bytes(raw, END_MARK)) {
            if a < b {
                let head = (a > 0).then_some(&raw[..a]);
                return (head, &raw[a + START_MARK.len()..b]);
            }
        }
        return (None, raw);
    }

    let first_lt = raw.iter().position(|&b| b == b'<').unwrap_or(raw.len());
    let header_end = first_lt.min(4096);
    let mut start_html: Option<usize> = None;
    let mut end_html: Option<usize> = None;
    let mut start_frag: Option<usize> = None;
    let mut end_frag: Option<usize> = None;
    for line in raw[..header_end].split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some(colon) = line.iter().position(|&b| b == b':') else { continue; };
        let Ok(key) = std::str::from_utf8(&line[..colon]) else { continue; };
        let Ok(val) = std::str::from_utf8(&line[colon + 1..]) else { continue; };
        let parsed = val.trim().parse::<usize>().ok();
        match key.trim().to_ascii_lowercase().as_str() {
            "starthtml" => start_html = parsed,
            "endhtml" => end_html = parsed,
            "startfragment" => start_frag = parsed,
            "endfragment" => end_frag = parsed,
            _ => {}
        }
    }

    let html_start = start_html
        .filter(|&s| s >= first_lt && s <= raw.len() && raw.get(s) == Some(&b'<'))
        .unwrap_or(first_lt);
    let html_end = end_html
        .filter(|&e| e >= html_start && e <= raw.len())
        .map(|e| snap_char_end(raw, e))
        .unwrap_or(raw.len());
    let html_slice = &raw[html_start..html_end];

    // Exact fragment comment markers win when present (they stay right even if an app wrote UTF-16
    // or character offsets into the header instead of UTF-8 byte offsets).
    if let (Some(a), Some(b)) = (find_bytes(html_slice, START_MARK), find_bytes(html_slice, END_MARK)) {
        if a < b {
            let head = (a > 0).then_some(&html_slice[..a]);
            return (head, &html_slice[a + START_MARK.len()..b]);
        }
    }
    if let (Some(sf), Some(ef)) = (start_frag, end_frag) {
        if sf <= ef && sf >= html_start && sf < raw.len() {
            let sf = snap_char_start(raw, sf).max(html_start);
            let ef = snap_char_end(raw, ef.min(raw.len())).max(sf);
            let head = (sf > html_start).then_some(&raw[html_start..sf]);
            return (head, &raw[sf..ef]);
        }
    }
    (None, html_slice)
}

// ---------------------------------------------------------------- Arena DOM (non-recursive Drop)

type NodeId = usize;

struct Node {
    parent: Option<NodeId>,
    first_child: Option<NodeId>,
    last_child: Option<NodeId>,
    prev_sibling: Option<NodeId>,
    next_sibling: Option<NodeId>,
    data: NodeData,
}

enum NodeData {
    Document,
    Element {
        name: QualName,
        attrs: Vec<Attribute>,
        template_contents: Option<NodeId>,
    },
    Text(String),
    Comment(String),
    Other,
}

impl Node {
    fn new(data: NodeData) -> Self {
        Self { parent: None, first_child: None, last_child: None, prev_sibling: None, next_sibling: None, data }
    }
}

/// Flat arena tree for `html5ever`. Dropping `Vec<Node>` is iterative and never overflows the stack.
struct Arena {
    nodes: RefCell<Vec<Node>>,
    quirks: Cell<QuirksMode>,
}

impl Arena {
    fn new() -> Self {
        Self { nodes: RefCell::new(vec![Node::new(NodeData::Document)]), quirks: Cell::new(QuirksMode::NoQuirks) }
    }

    fn alloc(&self, data: NodeData) -> NodeId {
        let mut nodes = self.nodes.borrow_mut();
        let id = nodes.len();
        nodes.push(Node::new(data));
        id
    }

    fn detach_mut(nodes: &mut [Node], id: NodeId) {
        let Some(parent) = nodes[id].parent.take() else { return; };
        let prev = nodes[id].prev_sibling.take();
        let next = nodes[id].next_sibling.take();
        match prev {
            Some(p) => nodes[p].next_sibling = next,
            None => nodes[parent].first_child = next,
        }
        match next {
            Some(n) => nodes[n].prev_sibling = prev,
            None => nodes[parent].last_child = prev,
        }
    }

    fn append_node_mut(nodes: &mut [Node], parent: NodeId, child: NodeId) {
        Self::detach_mut(nodes, child);
        let last = nodes[parent].last_child;
        nodes[child].parent = Some(parent);
        nodes[child].prev_sibling = last;
        nodes[child].next_sibling = None;
        match last {
            Some(l) => nodes[l].next_sibling = Some(child),
            None => nodes[parent].first_child = Some(child),
        }
        nodes[parent].last_child = Some(child);
    }

    fn insert_before_mut(nodes: &mut [Node], sibling: NodeId, child: NodeId) {
        let Some(parent) = nodes[sibling].parent else { return; };
        Self::detach_mut(nodes, child);
        let prev = nodes[sibling].prev_sibling;
        nodes[child].parent = Some(parent);
        nodes[child].prev_sibling = prev;
        nodes[child].next_sibling = Some(sibling);
        nodes[sibling].prev_sibling = Some(child);
        match prev {
            Some(p) => nodes[p].next_sibling = Some(child),
            None => nodes[parent].first_child = Some(child),
        }
    }
}

impl TreeSink for Arena {
    type Handle = NodeId;
    type Output = Arena;
    type ElemName<'a> = Ref<'a, QualName> where Self: 'a;

    fn finish(self) -> Self::Output { self }
    fn parse_error(&self, _msg: Cow<'static, str>) {}
    fn get_document(&self) -> NodeId { 0 }

    fn elem_name<'a>(&'a self, target: &'a NodeId) -> Ref<'a, QualName> {
        Ref::map(self.nodes.borrow(), |nodes| match &nodes[*target].data {
            NodeData::Element { name, .. } => name,
            _ => panic!("elem_name called on non-element"),
        })
    }

    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> NodeId {
        let template_contents = flags.template.then(|| self.alloc(NodeData::Document));
        self.alloc(NodeData::Element { name, attrs, template_contents })
    }

    fn create_comment(&self, text: StrTendril) -> NodeId {
        self.alloc(NodeData::Comment(text.into()))
    }

    fn create_pi(&self, _target: StrTendril, _data: StrTendril) -> NodeId {
        self.alloc(NodeData::Other)
    }

    fn append(&self, parent: &NodeId, child: NodeOrText<NodeId>) {
        let mut nodes = self.nodes.borrow_mut();
        match child {
            NodeOrText::AppendNode(id) => Self::append_node_mut(&mut nodes, *parent, id),
            NodeOrText::AppendText(text) => {
                if let Some(last) = nodes[*parent].last_child {
                    if let NodeData::Text(s) = &mut nodes[last].data {
                        s.push_str(&text);
                        return;
                    }
                }
                let id = nodes.len();
                nodes.push(Node::new(NodeData::Text(text.into())));
                Self::append_node_mut(&mut nodes, *parent, id);
            }
        }
    }

    fn append_based_on_parent_node(&self, element: &NodeId, prev_element: &NodeId, child: NodeOrText<NodeId>) {
        let has_parent = self.nodes.borrow()[*element].parent.is_some();
        if has_parent { self.append_before_sibling(element, child); } else { self.append(prev_element, child); }
    }

    fn append_doctype_to_document(&self, _name: StrTendril, _public_id: StrTendril, _system_id: StrTendril) {}

    fn get_template_contents(&self, target: &NodeId) -> NodeId {
        let nodes = self.nodes.borrow();
        match &nodes[*target].data {
            NodeData::Element { template_contents: Some(id), .. } => *id,
            _ => panic!("get_template_contents called on non-template"),
        }
    }

    fn same_node(&self, x: &NodeId, y: &NodeId) -> bool { x == y }
    fn set_quirks_mode(&self, mode: QuirksMode) { self.quirks.set(mode); }

    fn append_before_sibling(&self, sibling: &NodeId, new_node: NodeOrText<NodeId>) {
        let mut nodes = self.nodes.borrow_mut();
        if nodes[*sibling].parent.is_none() { return; }
        match new_node {
            NodeOrText::AppendNode(id) => Self::insert_before_mut(&mut nodes, *sibling, id),
            NodeOrText::AppendText(text) => {
                if let Some(prev) = nodes[*sibling].prev_sibling {
                    if let NodeData::Text(s) = &mut nodes[prev].data {
                        s.push_str(&text);
                        return;
                    }
                }
                let id = nodes.len();
                nodes.push(Node::new(NodeData::Text(text.into())));
                Self::insert_before_mut(&mut nodes, *sibling, id);
            }
        }
    }

    fn add_attrs_if_missing(&self, target: &NodeId, attrs: Vec<Attribute>) {
        let mut nodes = self.nodes.borrow_mut();
        if let NodeData::Element { attrs: existing, .. } = &mut nodes[*target].data {
            for attr in attrs {
                if !existing.iter().any(|a| a.name == attr.name) { existing.push(attr); }
            }
        }
    }

    fn remove_from_parent(&self, target: &NodeId) {
        let mut nodes = self.nodes.borrow_mut();
        Self::detach_mut(&mut nodes, *target);
    }

    fn reparent_children(&self, node: &NodeId, new_parent: &NodeId) {
        let mut nodes = self.nodes.borrow_mut();
        while let Some(child) = nodes[*node].first_child {
            Self::append_node_mut(&mut nodes, *new_parent, child);
        }
    }
}

fn find_ascii_ci(hay: &[u8], needle_lower: &[u8]) -> Option<usize> {
    if needle_lower.is_empty() || needle_lower.len() > hay.len() { return None; }
    hay.windows(needle_lower.len()).position(|w| {
        w.iter().zip(needle_lower).all(|(&a, &b)| a.to_ascii_lowercase() == b)
    })
}

/// Flatten tags nested deeper than `max_depth` in O(N) before `html5ever`, preventing
/// `html5ever`'s quadratic `in_scope("p")` scan on adversarial 100k-deep trees while leaving
/// normal HTML untouched (`Cow::Borrowed`).
fn cap_html_depth(html: &str, max_depth: usize) -> Cow<'_, str> {
    let b = html.as_bytes();
    if b.iter().filter(|&&c| c == b'<').take(max_depth + 1).count() <= max_depth {
        return Cow::Borrowed(html);
    }
    let mut stack: Vec<String> = Vec::new();
    let mut excess: usize = 0;
    let mut out = String::new();
    let mut copied = 0;
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'<' {
            i = html[i..].find('<').map_or(b.len(), |p| i + p);
            continue;
        }
        if b[i..].starts_with(b"<!--") {
            i = find_bytes(&b[i + 4..], b"-->").map_or(b.len(), |p| i + 4 + p + 3);
            continue;
        }
        if b[i..].starts_with(b"<!") || b[i..].starts_with(b"<?") {
            i = b[i + 2..].iter().position(|&c| c == b'>').map_or(b.len(), |p| i + 2 + p + 1);
            continue;
        }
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
        if j >= b.len() { break; }
        let tag_end = j + 1;
        let inner = html[i + 1..j].trim();
        if let Some(rest) = inner.strip_prefix('/') {
            let name = rest.split_ascii_whitespace().next().unwrap_or("").to_ascii_lowercase();
            if !name.is_empty() {
                if excess > 0 {
                    out.push_str(&html[copied..i]);
                    copied = tag_end;
                    excess -= 1;
                } else if let Some(pos) = stack.iter().rposition(|t| t == &name) {
                    stack.truncate(pos);
                }
            }
        } else if inner.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) {
            let self_close = inner.ends_with('/');
            let name_end = inner.find(|c: char| c.is_ascii_whitespace() || c == '/').unwrap_or(inner.len());
            let name = inner[..name_end].to_ascii_lowercase();
            if !self_close && matches!(name.as_str(), "script" | "style") {
                let close = if name == "script" { b"</script" as &[u8] } else { b"</style" };
                i = find_ascii_ci(&b[tag_end..], close)
                    .and_then(|p| b[tag_end + p..].iter().position(|&c| c == b'>').map(|g| tag_end + p + g + 1))
                    .unwrap_or(b.len());
                continue;
            }
            let void = self_close || matches!(
                name.as_str(),
                "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input"
                | "link" | "meta" | "param" | "source" | "track" | "wbr"
            );
            if !void {
                if excess > 0 {
                    out.push_str(&html[copied..i]);
                    copied = tag_end;
                    excess += 1;
                } else if stack.last().map(String::as_str) == Some(name.as_str())
                    && matches!(name.as_str(), "p" | "li" | "dt" | "dd" | "option" | "tr" | "td" | "th")
                {
                    // Auto-closing sibling tag keeps depth constant
                } else if stack.len() < max_depth {
                    stack.push(name);
                } else {
                    out.push_str(&html[copied..i]);
                    copied = tag_end;
                    excess = 1;
                }
            }
        }
        i = tag_end;
    }
    if copied == 0 {
        Cow::Borrowed(html)
    } else {
        out.push_str(&html[copied..]);
        Cow::Owned(out)
    }
}

fn parse_html(html: &str) -> (Vec<Node>, QuirksMode) {
    let bounded = cap_html_depth(html, MAX_DEPTH);
    let arena = parse_document(Arena::new(), ParseOpts::default()).one(bounded.as_ref());
    let quirks = arena.quirks.get();
    (arena.nodes.into_inner(), quirks)
}

// ---------------------------------------------------------------- CSS engine (cssparser)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CssColor {
    /// `inherit`, `initial`, `unset`, `revert`, `auto`
    Inherit,
    /// `windowtext`, `canvastext`, `buttontext`, `fieldtext`, `currentcolor`
    Text,
    /// `transparent`, `none`, `window`
    Transparent,
    Rgba(u8, u8, u8, u8),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum CssWidth {
    Px(f32),
    Percent(f32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct BorderSideDecl {
    /// `Some(0)` = explicitly 0 width (no border); `Some(1..=3)` = px thickness.
    width: Option<u8>,
    /// `Some(false)` = `none`/`hidden`; `Some(true)` = visible style (`solid`, `double`, ...).
    visible: Option<bool>,
    color: Option<CssColor>,
}

impl BorderSideDecl {
    fn merge(&mut self, other: BorderSideDecl) {
        if other.width.is_some() { self.width = other.width; }
        if other.visible.is_some() { self.visible = other.visible; }
        if other.color.is_some() { self.color = other.color; }
    }

    fn is_set(self) -> bool {
        self.width.is_some() || self.visible.is_some() || self.color.is_some()
    }

    fn resolve(self) -> Option<Border> {
        if self.visible != Some(true) || self.width == Some(0) { return None; }
        let color = match self.color {
            Some(CssColor::Transparent) => return None,
            Some(CssColor::Rgba(r, g, b, a)) if a >= 38 => [r, g, b],
            Some(CssColor::Rgba(..)) => return None,
            _ => [0, 0, 0],
        };
        Some(Border { width: self.width.unwrap_or(1).clamp(1, 3), color })
    }
}

fn resolve_borders(sides: &[BorderSideDecl; 4], default_none: bool) -> Option<[Option<Border>; 4]> {
    if !sides.iter().any(|s| s.is_set()) {
        return default_none.then_some([None; 4]);
    }
    Some([sides[0].resolve(), sides[1].resolve(), sides[2].resolve(), sides[3].resolve()])
}

/// Parse all border CSS declarations from an inline `style` attribute into per-side borders.
pub(crate) fn parse_inline_borders(style: &str) -> Option<[Option<Border>; 4]> {
    let (normal, important) = parse_inline_decls(style);
    let mut sides = normal.borders;
    for (s, imp) in sides.iter_mut().zip(important.borders) { s.merge(imp); }
    resolve_borders(&sides, false)
}

#[derive(Clone, Copy, Debug)]
enum CssSize {
    Px(f32),
    Em(f32),
    Rem(f32),
    Percent(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WhiteSpace {
    Normal,
    Pre,
    PreWrap,
    PreLine,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum MsoListProp {
    Ignore,
    Item { list_id: String, level: u8 },
}

#[derive(Default, Clone, Debug)]
struct StyleDecls {
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    color: Option<CssColor>,
    bg_color: Option<CssColor>,
    font_size: Option<CssSize>,
    width: Option<CssWidth>,
    borders: [BorderSideDecl; 4],
    text_align: Option<Align>,
    display_none: Option<bool>,
    visibility_hidden: Option<bool>,
    white_space: Option<WhiteSpace>,
    mso_list: Option<MsoListProp>,
    mso_outline_level: Option<u8>,
    list_style_none: Option<bool>,
    list_style_ordered: Option<bool>,
    font_symbol: Option<bool>,
}

impl StyleDecls {
    fn merge(&mut self, other: &StyleDecls) {
        if other.bold.is_some() { self.bold = other.bold; }
        if other.italic.is_some() { self.italic = other.italic; }
        if other.underline.is_some() { self.underline = other.underline; }
        if other.strike.is_some() { self.strike = other.strike; }
        if other.color.is_some() { self.color = other.color; }
        if other.bg_color.is_some() { self.bg_color = other.bg_color; }
        if other.font_size.is_some() { self.font_size = other.font_size; }
        if other.width.is_some() { self.width = other.width; }
        for (s, o) in self.borders.iter_mut().zip(other.borders) { s.merge(o); }
        if other.text_align.is_some() { self.text_align = other.text_align; }
        if other.display_none.is_some() { self.display_none = other.display_none; }
        if other.visibility_hidden.is_some() { self.visibility_hidden = other.visibility_hidden; }
        if other.white_space.is_some() { self.white_space = other.white_space; }
        if other.mso_list.is_some() { self.mso_list = other.mso_list.clone(); }
        if other.mso_outline_level.is_some() { self.mso_outline_level = other.mso_outline_level; }
        if other.list_style_none.is_some() { self.list_style_none = other.list_style_none; }
        if other.list_style_ordered.is_some() { self.list_style_ordered = other.list_style_ordered; }
        if other.font_symbol.is_some() { self.font_symbol = other.font_symbol; }
    }
}

#[derive(Clone, Debug)]
struct SimpleSelector {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
}

impl SimpleSelector {
    fn specificity(&self) -> (u16, u16, u16) {
        (
            u16::from(self.id.is_some()),
            self.classes.len().min(u16::MAX as usize) as u16,
            u16::from(self.tag.is_some()),
        )
    }

    fn matches(&self, tag: &str, id: Option<&str>, classes: &[&str], quirks: bool) -> bool {
        if let Some(t) = &self.tag {
            if t != tag { return false; }
        }
        if let Some(sid) = &self.id {
            let Some(eid) = id else { return false; };
            if quirks {
                if !eid.eq_ignore_ascii_case(sid) { return false; }
            } else if eid != sid {
                return false;
            }
        }
        for sc in &self.classes {
            let hit = if quirks {
                classes.iter().any(|c| c.eq_ignore_ascii_case(sc))
            } else {
                classes.iter().any(|c| *c == sc.as_str())
            };
            if !hit { return false; }
        }
        true
    }
}

struct StyleRule {
    sel: SimpleSelector,
    order: usize,
    normal: StyleDecls,
    important: StyleDecls,
}

struct Stylesheet {
    rules: Vec<StyleRule>,
    by_id: HashMap<String, Vec<usize>>,
    by_class: HashMap<String, Vec<usize>>,
    by_tag: HashMap<String, Vec<usize>>,
    bytes_parsed: usize,
    rule_budget: Cell<usize>,
}

impl Default for Stylesheet {
    fn default() -> Self {
        Self {
            rules: Vec::new(),
            by_id: HashMap::new(),
            by_class: HashMap::new(),
            by_tag: HashMap::new(),
            bytes_parsed: 0,
            rule_budget: Cell::new(MAX_RULE_MATCHES),
        }
    }
}

impl Stylesheet {
    fn add_css(&mut self, css: &str) {
        if self.bytes_parsed >= MAX_STYLE_BYTES || self.rules.len() >= MAX_STYLE_RULES { return; }
        let remain = MAX_STYLE_BYTES - self.bytes_parsed;
        let slice = if css.len() > remain {
            &css[..snap_char_start(css.as_bytes(), remain)]
        } else {
            css
        };
        self.bytes_parsed += slice.len();
        let mut parser = Parser::new(slice);
        let mut rule_parser = TopLevelParser;
        for item in StyleSheetParser::new(&mut parser, &mut rule_parser) {
            if self.rules.len() >= MAX_STYLE_RULES { break; }
            let Ok((sels, normal, important)) = item else { continue; };
            for sel in sels {
                if self.rules.len() >= MAX_STYLE_RULES { break; }
                let idx = self.rules.len();
                if let Some(id) = &sel.id {
                    self.by_id.entry(id.to_ascii_lowercase()).or_default().push(idx);
                } else if let Some(cls) = sel.classes.first() {
                    self.by_class.entry(cls.to_ascii_lowercase()).or_default().push(idx);
                } else if let Some(tag) = &sel.tag {
                    self.by_tag.entry(tag.clone()).or_default().push(idx);
                } else {
                    continue;
                }
                self.rules.push(StyleRule { sel, order: idx, normal: normal.clone(), important: important.clone() });
            }
        }
    }

    fn resolve(&self, tag: &str, id: Option<&str>, classes: &[&str], inline: Option<&str>, quirks: bool) -> StyleDecls {
        let mut matched: Vec<usize> = Vec::new();
        let mut rem = self.rule_budget.get();
        if rem > 0 {
            let mut scan = |indices: &[usize], rem: &mut usize| {
                for &i in indices {
                    if *rem == 0 { break; }
                    *rem -= 1;
                    if self.rules[i].sel.matches(tag, id, classes, quirks) { matched.push(i); }
                }
            };
            if let Some(indices) = self.by_tag.get(tag) { scan(indices, &mut rem); }
            if rem > 0 {
                if let Some(eid) = id {
                    if let Some(indices) = self.by_id.get(&eid.to_ascii_lowercase()) { scan(indices, &mut rem); }
                }
            }
            for cls in classes {
                if rem == 0 { break; }
                if let Some(indices) = self.by_class.get(&cls.to_ascii_lowercase()) { scan(indices, &mut rem); }
            }
            self.rule_budget.set(rem);
            matched.sort_unstable_by_key(|&i| (self.rules[i].sel.specificity(), self.rules[i].order));
            matched.dedup();
        }

        let (inline_normal, inline_important) = inline.map(parse_inline_decls).unwrap_or_default();
        let mut out = StyleDecls::default();
        for &i in &matched { out.merge(&self.rules[i].normal); }
        out.merge(&inline_normal);
        for &i in &matched { out.merge(&self.rules[i].important); }
        out.merge(&inline_important);
        out
    }
}

struct TopLevelParser;

impl<'i> AtRuleParser<'i> for TopLevelParser {
    type Prelude = ();
    type AtRule = (Vec<SimpleSelector>, StyleDecls, StyleDecls);
    type Error = ();
}

impl<'i> QualifiedRuleParser<'i> for TopLevelParser {
    type Prelude = Vec<SimpleSelector>;
    type QualifiedRule = (Vec<SimpleSelector>, StyleDecls, StyleDecls);
    type Error = ();

    fn parse_prelude(&mut self, input: &mut Parser<'i>) -> Result<Self::Prelude, ParseError<()>> {
        let sels = parse_simple_selector_list(input);
        if sels.is_empty() { Err(input.new_error_for_next_token()) } else { Ok(sels) }
    }

    fn parse_block(
        &mut self,
        prelude: Self::Prelude,
        _start: &ParserState,
        input: &mut Parser<'i>,
    ) -> Result<Self::QualifiedRule, ParseError<()>> {
        let (normal, important) = parse_decls_from_parser(input);
        Ok((prelude, normal, important))
    }
}

/// Parse a comma-separated list of simple selectors (`tag`, `.class`, `tag.class`, `#id`,
/// `tag#id.class`). Complex selectors (combinators, pseudos, attributes) in the list are skipped
/// without discarding the simple ones alongside them.
fn parse_simple_selector_list(input: &mut Parser<'_>) -> Vec<SimpleSelector> {
    let mut out = Vec::new();
    while !input.is_exhausted() {
        let mut tag: Option<String> = None;
        let mut id: Option<String> = None;
        let mut classes: Vec<String> = Vec::new();
        let mut valid = true;
        let mut started = false;
        let mut saw_trailing_ws = false;

        loop {
            let tok = match input.next_including_whitespace() {
                Ok(t) => t.clone(),
                Err(_) => break,
            };
            match tok {
                Token::WhiteSpace(_) => {
                    if started { saw_trailing_ws = true; }
                }
                Token::Comma => break,
                Token::Ident(name) if !started && !saw_trailing_ws => {
                    tag = Some(name.to_ascii_lowercase());
                    started = true;
                }
                Token::IDHash(name) if !saw_trailing_ws && id.is_none() => {
                    id = Some(name.to_string());
                    started = true;
                }
                Token::Delim('.') if !saw_trailing_ws => {
                    match input.next_including_whitespace() {
                        Ok(Token::Ident(cls)) => {
                            classes.push(cls.to_string());
                            started = true;
                        }
                        Ok(Token::Comma) => { valid = false; break; }
                        _ => { valid = false; skip_to_comma(input); break; }
                    }
                }
                _ => {
                    valid = false;
                    skip_to_comma(input);
                    break;
                }
            }
        }

        if valid && (tag.is_some() || id.is_some() || !classes.is_empty()) {
            out.push(SimpleSelector { tag, id, classes });
        }
    }
    out
}

fn skip_to_comma(input: &mut Parser<'_>) {
    while let Ok(tok) = input.next() {
        if matches!(tok, Token::Comma) { break; }
    }
}

struct DeclParser;

impl<'i> AtRuleParser<'i> for DeclParser {
    type Prelude = ();
    type AtRule = (StyleDecls, bool);
    type Error = ();
}

impl<'i> QualifiedRuleParser<'i> for DeclParser {
    type Prelude = ();
    type QualifiedRule = (StyleDecls, bool);
    type Error = ();
}

impl<'i> DeclarationParser<'i> for DeclParser {
    type Declaration = (StyleDecls, bool);
    type Error = ();

    fn parse_value(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i>,
        _state: &ParserState,
    ) -> Result<Self::Declaration, ParseError<()>> {
        let start = input.position();
        let mut important = false;
        let end;
        loop {
            let before = input.position();
            if input.try_parse(cssparser::parse_important).is_ok() && input.is_exhausted() {
                important = true;
                end = before;
                break;
            }
            if input.next().is_err() {
                end = input.position();
                break;
            }
        }
        let raw_val = input.slice(start..end).trim();
        let mut d = StyleDecls::default();
        parse_property(&name.to_ascii_lowercase(), raw_val, &mut d);
        Ok((d, important))
    }
}

impl<'i> RuleBodyItemParser<'i, (StyleDecls, bool), ()> for DeclParser {
    fn parse_declarations(&self) -> bool { true }
    fn parse_qualified(&self) -> bool { false }
}

fn parse_decls_from_parser(input: &mut Parser<'_>) -> (StyleDecls, StyleDecls) {
    let mut normal = StyleDecls::default();
    let mut important = StyleDecls::default();
    let mut dp = DeclParser;
    for item in RuleBodyParser::new(input, &mut dp) {
        if let Ok((d, imp)) = item {
            if imp { important.merge(&d); } else { normal.merge(&d); }
        }
    }
    (normal, important)
}

fn parse_inline_decls(style: &str) -> (StyleDecls, StyleDecls) {
    let mut parser = Parser::new(style);
    parse_decls_from_parser(&mut parser)
}

fn parse_property(name: &str, val: &str, d: &mut StyleDecls) {
    match name {
        "font-weight" => {
            let v = val.to_ascii_lowercase();
            if v == "bold" || v == "bolder" {
                d.bold = Some(true);
            } else if v == "normal" || v == "lighter" {
                d.bold = Some(false);
            } else if let Ok(n) = v.parse::<f32>() {
                d.bold = Some(n >= 600.0);
            }
        }
        "font-style" => {
            let v = val.to_ascii_lowercase();
            if v.starts_with("italic") || v.starts_with("oblique") {
                d.italic = Some(true);
            } else if v == "normal" {
                d.italic = Some(false);
            }
        }
        "text-decoration" | "text-decoration-line" => {
            let v = val.to_ascii_lowercase();
            let mut set = false;
            for word in v.split_ascii_whitespace() {
                match word {
                    "none" => { d.underline = Some(false); d.strike = Some(false); set = true; }
                    "underline" => { d.underline = Some(true); set = true; }
                    "line-through" => { d.strike = Some(true); set = true; }
                    _ => {}
                }
            }
            let _ = set;
        }
        "color" => {
            if let Some(c) = parse_css_color(val) { d.color = Some(c); }
        }
        "background-color" => {
            if let Some(c) = parse_css_color(val) { d.bg_color = Some(c); }
        }
        "background" => {
            // Extract color token from background shorthand (e.g. "yellow", "#fff none", "rgba(0,0,0,0)")
            if let Some(c) = parse_background_color(val) { d.bg_color = Some(c); }
        }
        "font-size" => {
            if let Some(s) = parse_css_size(val) { d.font_size = Some(s); }
        }
        "width" => {
            if let Some(w) = parse_css_width(val) { d.width = Some(w); }
        }
        "border" => {
            if let Some(b) = parse_border_shorthand(val) { d.borders = [b; 4]; }
        }
        "border-top" => { if let Some(b) = parse_border_shorthand(val) { d.borders[0] = b; } }
        "border-right" => { if let Some(b) = parse_border_shorthand(val) { d.borders[1] = b; } }
        "border-bottom" => { if let Some(b) = parse_border_shorthand(val) { d.borders[2] = b; } }
        "border-left" => { if let Some(b) = parse_border_shorthand(val) { d.borders[3] = b; } }
        "border-width" => {
            let vals: Vec<u8> = css_value_tokens(val).iter().filter_map(|t| parse_border_width(t)).collect();
            for (i, w) in expand_four(&vals).into_iter().enumerate() { d.borders[i].width = Some(w); }
        }
        "border-style" => {
            let vals: Vec<bool> = css_value_tokens(val).iter().filter_map(|t| parse_border_style(t)).collect();
            for (i, v) in expand_four(&vals).into_iter().enumerate() { d.borders[i].visible = Some(v); }
        }
        "border-color" => {
            let vals: Vec<CssColor> = css_value_tokens(val).iter().filter_map(|t| parse_css_color(t)).collect();
            for (i, c) in expand_four(&vals).into_iter().enumerate() { d.borders[i].color = Some(c); }
        }
        "border-top-width" => { if let Some(w) = parse_border_width(val) { d.borders[0].width = Some(w); } }
        "border-right-width" => { if let Some(w) = parse_border_width(val) { d.borders[1].width = Some(w); } }
        "border-bottom-width" => { if let Some(w) = parse_border_width(val) { d.borders[2].width = Some(w); } }
        "border-left-width" => { if let Some(w) = parse_border_width(val) { d.borders[3].width = Some(w); } }
        "border-top-style" => { if let Some(v) = parse_border_style(val) { d.borders[0].visible = Some(v); } }
        "border-right-style" => { if let Some(v) = parse_border_style(val) { d.borders[1].visible = Some(v); } }
        "border-bottom-style" => { if let Some(v) = parse_border_style(val) { d.borders[2].visible = Some(v); } }
        "border-left-style" => { if let Some(v) = parse_border_style(val) { d.borders[3].visible = Some(v); } }
        "border-top-color" => { if let Some(c) = parse_css_color(val) { d.borders[0].color = Some(c); } }
        "border-right-color" => { if let Some(c) = parse_css_color(val) { d.borders[1].color = Some(c); } }
        "border-bottom-color" => { if let Some(c) = parse_css_color(val) { d.borders[2].color = Some(c); } }
        "border-left-color" => { if let Some(c) = parse_css_color(val) { d.borders[3].color = Some(c); } }
        "font-family" => {
            let lower = val.to_ascii_lowercase();
            let is_sym = lower.split(',').next().is_some_and(|first| {
                let f = first.trim().trim_matches(['"', '\'']);
                matches!(f, "symbol" | "wingdings" | "wingdings 2" | "wingdings 3" | "webdings")
            });
            d.font_symbol = Some(is_sym);
        }
        "text-align" => {
            d.text_align = match val.to_ascii_lowercase().as_str() {
                "center" | "-webkit-center" | "-moz-center" => Some(Align::Center),
                "right" | "end" => Some(Align::Right),
                "justify" => Some(Align::Justify),
                "left" | "start" => Some(Align::Left),
                _ => None,
            };
        }
        "display" => {
            let v = val.to_ascii_lowercase();
            if !v.is_empty() { d.display_none = Some(v == "none"); }
        }
        "visibility" => match val.to_ascii_lowercase().as_str() {
            "hidden" | "collapse" => d.visibility_hidden = Some(true),
            "visible" => d.visibility_hidden = Some(false),
            _ => {}
        },
        "white-space" => {
            d.white_space = match val.to_ascii_lowercase().as_str() {
                "pre" => Some(WhiteSpace::Pre),
                "pre-wrap" | "break-spaces" => Some(WhiteSpace::PreWrap),
                "pre-line" => Some(WhiteSpace::PreLine),
                "normal" | "nowrap" => Some(WhiteSpace::Normal),
                _ => None,
            };
        }
        "mso-list" => {
            d.mso_list = parse_mso_list(val);
        }
        "mso-outline-level" => {
            if let Ok(n) = val.parse::<u8>() {
                if (1..=6).contains(&n) { d.mso_outline_level = Some(n); }
            }
        }
        "mso-hide" => {
            if val.eq_ignore_ascii_case("all") { d.display_none = Some(true); }
        }
        "list-style-type" | "list-style" => {
            for word in val.to_ascii_lowercase().split_ascii_whitespace() {
                match word {
                    "none" => d.list_style_none = Some(true),
                    "disc" | "circle" | "square" => {
                        d.list_style_none = Some(false);
                        d.list_style_ordered = Some(false);
                    }
                    "decimal" | "decimal-leading-zero" | "lower-alpha" | "upper-alpha"
                    | "lower-latin" | "upper-latin" | "lower-roman" | "upper-roman" => {
                        d.list_style_none = Some(false);
                        d.list_style_ordered = Some(true);
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn parse_mso_list(val: &str) -> Option<MsoListProp> {
    let mut list_id: Option<String> = None;
    let mut level: Option<u8> = None;
    for part in val.split_ascii_whitespace() {
        let lower = part.to_ascii_lowercase();
        if lower == "ignore" { return Some(MsoListProp::Ignore); }
        if lower == "none" { return None; }
        if let Some(rest) = lower.strip_prefix("level") {
            if let Ok(n) = rest.parse::<u8>() {
                if n >= 1 { level = Some(n.min(MAX_LIST_LEVEL as u8)); }
            }
        } else if lower.starts_with('l') && !lower.starts_with("lfo") && lower[1..].bytes().all(|b| b.is_ascii_digit()) && lower.len() > 1 {
            list_id = Some(lower);
        }
    }
    level.map(|level| MsoListProp::Item { list_id: list_id.unwrap_or_else(|| "l0".into()), level })
}

fn parse_css_size(val: &str) -> Option<CssSize> {
    let v = val.trim().to_ascii_lowercase();
    match v.as_str() {
        "xx-small" => return Some(CssSize::Px(9.0)),
        "x-small" => return Some(CssSize::Px(10.0)),
        "small" => return Some(CssSize::Px(12.0)),
        "medium" => return Some(CssSize::Px(14.0)),
        "large" => return Some(CssSize::Px(18.0)),
        "x-large" => return Some(CssSize::Px(24.0)),
        "xx-large" => return Some(CssSize::Px(30.0)),
        "xxx-large" => return Some(CssSize::Px(36.0)),
        "smaller" => return Some(CssSize::Em(0.85)),
        "larger" => return Some(CssSize::Em(1.2)),
        _ => {}
    }
    if let Some(n) = v.strip_suffix("px") { return n.trim().parse::<f32>().ok().map(CssSize::Px); }
    if let Some(n) = v.strip_suffix("pt") { return n.trim().parse::<f32>().ok().map(|x| CssSize::Px(x * 4.0 / 3.0)); }
    if let Some(n) = v.strip_suffix("pc") { return n.trim().parse::<f32>().ok().map(|x| CssSize::Px(x * 16.0)); }
    if let Some(n) = v.strip_suffix("rem") { return n.trim().parse::<f32>().ok().map(CssSize::Rem); }
    if let Some(n) = v.strip_suffix("em") { return n.trim().parse::<f32>().ok().map(CssSize::Em); }
    if let Some(n) = v.strip_suffix('%') { return n.trim().parse::<f32>().ok().map(CssSize::Percent); }
    if let Some(n) = v.strip_suffix("in") { return n.trim().parse::<f32>().ok().map(|x| CssSize::Px(x * 96.0)); }
    if let Some(n) = v.strip_suffix("cm") { return n.trim().parse::<f32>().ok().map(|x| CssSize::Px(x * 96.0 / 2.54)); }
    if let Some(n) = v.strip_suffix("mm") { return n.trim().parse::<f32>().ok().map(|x| CssSize::Px(x * 96.0 / 25.4)); }
    None
}

fn parse_css_width(val: &str) -> Option<CssWidth> {
    let v = val.trim().to_ascii_lowercase();
    if let Some(n) = v.strip_suffix('%') {
        let p = n.trim().parse::<f32>().ok()?;
        return (p.is_finite() && p > 0.0).then_some(CssWidth::Percent(p));
    }
    let px = parse_length_px(&v)?;
    (px.is_finite() && px > 0.0).then_some(CssWidth::Px(px))
}

fn parse_length_px(v: &str) -> Option<f32> {
    let v = v.trim();
    if v == "0" { return Some(0.0); }
    let (num, mul) = if let Some(n) = v.strip_suffix("px") { (n, 1.0) }
        else if let Some(n) = v.strip_suffix("pt") { (n, 4.0 / 3.0) }
        else if let Some(n) = v.strip_suffix("pc") { (n, 16.0) }
        else if let Some(n) = v.strip_suffix("in") { (n, 96.0) }
        else if let Some(n) = v.strip_suffix("cm") { (n, 96.0 / 2.54) }
        else if let Some(n) = v.strip_suffix("mm") { (n, 96.0 / 25.4) }
        else if let Some(n) = v.strip_suffix("rem") { (n, 14.0) }
        else if let Some(n) = v.strip_suffix("em") { (n, 14.0) }
        else { return None; };
    let n = num.trim().parse::<f32>().ok()?;
    (n.is_finite() && n >= 0.0).then_some(n * mul)
}

fn resolve_width_px(w: CssWidth, ref_px: f32) -> Option<u16> {
    let px = match w {
        CssWidth::Px(p) => p,
        CssWidth::Percent(pct) => ref_px * (pct / 100.0),
    };
    if !px.is_finite() || px <= 0.0 { return None; }
    Some(px.round().clamp(1.0, 4000.0) as u16)
}

pub(crate) fn parse_css_width_px(val: &str, ref_px: f32) -> Option<u16> {
    parse_css_width(val).and_then(|w| resolve_width_px(w, ref_px))
}

pub(crate) fn parse_html_width_px(val: &str, ref_px: f32) -> Option<u16> {
    let v = val.trim();
    if let Some(w) = parse_css_width_px(v, ref_px) { return Some(w); }
    let n = v.parse::<f32>().ok()?;
    if !n.is_finite() || n <= 0.0 { return None; }
    Some(n.round().clamp(1.0, 4000.0) as u16)
}

/// Split a CSS property value into top-level tokens using `cssparser`, keeping functions like
/// `rgb(0 0 0)` intact as one item.
fn css_value_tokens(val: &str) -> Vec<String> {
    let mut parser = Parser::new(val);
    let mut out = Vec::new();
    while !parser.is_exhausted() {
        let start = parser.position();
        let Ok(tok) = parser.next().cloned() else { break; };
        if matches!(tok, Token::Function(_)) {
            let _ = parser.parse_nested_block(|p| -> Result<(), ParseError<()>> {
                while p.next().is_ok() {}
                Ok(())
            });
        }
        let slice = parser.slice(start..parser.position()).trim();
        if !slice.is_empty() { out.push(slice.to_string()); }
    }
    out
}

fn expand_four<T: Copy>(vals: &[T]) -> Vec<T> {
    match vals {
        [a] => vec![*a, *a, *a, *a],
        [a, b] => vec![*a, *b, *a, *b],
        [a, b, c] => vec![*a, *b, *c, *b],
        [a, b, c, d, ..] => vec![*a, *b, *c, *d],
        [] => Vec::new(),
    }
}

fn parse_border_width(val: &str) -> Option<u8> {
    let v = val.trim().to_ascii_lowercase();
    match v.as_str() {
        "thin" => return Some(1),
        "medium" => return Some(2),
        "thick" => return Some(3),
        _ => {}
    }
    let px = parse_length_px(&v)?;
    if px == 0.0 { Some(0) } else { Some(px.round().clamp(1.0, 3.0) as u8) }
}

fn parse_border_style(val: &str) -> Option<bool> {
    match val.trim().to_ascii_lowercase().as_str() {
        "none" | "hidden" => Some(false),
        "solid" | "double" | "dashed" | "dotted" | "groove" | "ridge" | "inset" | "outset" | "hairline" => Some(true),
        _ => None,
    }
}

fn parse_border_shorthand(val: &str) -> Option<BorderSideDecl> {
    let toks = css_value_tokens(val);
    if toks.is_empty() { return None; }
    let mut width: Option<u8> = None;
    let mut visible: Option<bool> = None;
    let mut color: Option<CssColor> = None;
    let mut any = false;
    for tok in &toks {
        if visible.is_none() {
            if let Some(v) = parse_border_style(tok) { visible = Some(v); any = true; continue; }
        }
        if width.is_none() {
            if let Some(w) = parse_border_width(tok) { width = Some(w); any = true; continue; }
        }
        if color.is_none() {
            if let Some(c) = parse_css_color(tok) { color = Some(c); any = true; continue; }
        }
    }
    if !any { return None; }
    let vis = visible.unwrap_or(false);
    let w = if !vis { Some(0) } else { Some(width.unwrap_or(1)) };
    Some(BorderSideDecl {
        width: w,
        visible: Some(vis),
        color: Some(color.unwrap_or(CssColor::Text)),
    })
}

pub(crate) fn parse_background_color(val: &str) -> Option<CssColor> {
    if let Some(c) = parse_css_color(val) { return Some(c); }
    let mut parser = Parser::new(val);
    while !parser.is_exhausted() {
        let start = parser.position();
        let Ok(tok) = parser.next().cloned() else { break; };
        match tok {
            Token::Hash(_) | Token::IDHash(_) | Token::Ident(_) => {
                if let Some(c) = parse_css_color(parser.slice(start..parser.position()).trim()) { return Some(c); }
            }
            Token::Function(ref f) if matches!(f.to_ascii_lowercase().as_str(), "rgb" | "rgba" | "hsl" | "hsla") => {
                let _ = parser.parse_nested_block(|p| -> Result<(), ParseError<()>> {
                    while p.next().is_ok() {}
                    Ok(())
                });
                if let Some(c) = parse_css_color(parser.slice(start..parser.position()).trim()) { return Some(c); }
            }
            _ => {}
        }
    }
    None
}

pub(crate) fn parse_css_color(val: &str) -> Option<CssColor> {
    let v = val.trim().to_ascii_lowercase();
    match v.as_str() {
        "inherit" | "initial" | "unset" | "revert" | "auto" => return Some(CssColor::Inherit),
        "windowtext" | "canvastext" | "buttontext" | "fieldtext" | "currentcolor" => return Some(CssColor::Text),
        "transparent" | "none" | "window" => return Some(CssColor::Transparent),
        _ => {}
    }
    if let Some(hex) = v.strip_prefix('#') {
        let b = hex.as_bytes();
        if !b.iter().all(u8::is_ascii_hexdigit) { return None; }
        let h1 = |c: u8| -> Option<u8> {
            let n = (c as char).to_digit(16)? as u8;
            Some(n * 17)
        };
        let h2 = |s: &str| u8::from_str_radix(s, 16).ok();
        return match b.len() {
            3 => Some(CssColor::Rgba(h1(b[0])?, h1(b[1])?, h1(b[2])?, 255)),
            4 => Some(CssColor::Rgba(h1(b[0])?, h1(b[1])?, h1(b[2])?, h1(b[3])?)),
            6 => Some(CssColor::Rgba(h2(&hex[0..2])?, h2(&hex[2..4])?, h2(&hex[4..6])?, 255)),
            8 => Some(CssColor::Rgba(h2(&hex[0..2])?, h2(&hex[2..4])?, h2(&hex[4..6])?, h2(&hex[6..8])?)),
            _ => None,
        };
    }
    if let Some(inner) = v.strip_prefix("rgba(").or_else(|| v.strip_prefix("rgb(")).and_then(|s| s.strip_suffix(')')) {
        return parse_rgb_args(inner);
    }
    if let Some(inner) = v.strip_prefix("hsla(").or_else(|| v.strip_prefix("hsl(")).and_then(|s| s.strip_suffix(')')) {
        return parse_hsl_args(inner);
    }
    named_css_color(&v).map(|(r, g, b)| CssColor::Rgba(r, g, b, 255))
}

fn parse_rgb_args(inner: &str) -> Option<CssColor> {
    let (rgb_part, alpha_part) = match inner.split_once('/') {
        Some((l, r)) => (l, Some(r.trim())),
        None => (inner, None),
    };
    let parts: Vec<&str> = rgb_part
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() < 3 { return None; }
    let chan = |s: &str| -> Option<u8> {
        if let Some(p) = s.strip_suffix('%') {
            Some((p.parse::<f32>().ok()?.clamp(0.0, 100.0) * 2.55).round() as u8)
        } else {
            Some(s.parse::<f32>().ok()?.clamp(0.0, 255.0).round() as u8)
        }
    };
    let alpha_str = alpha_part.or_else(|| parts.get(3).copied());
    let a = match alpha_str {
        Some(s) if s.ends_with('%') => (s.trim_end_matches('%').parse::<f32>().ok()?.clamp(0.0, 100.0) * 2.55).round() as u8,
        Some(s) => (s.parse::<f32>().ok()?.clamp(0.0, 1.0) * 255.0).round() as u8,
        None => 255,
    };
    Some(CssColor::Rgba(chan(parts[0])?, chan(parts[1])?, chan(parts[2])?, a))
}

fn parse_hsl_args(inner: &str) -> Option<CssColor> {
    let (hsl_part, alpha_part) = match inner.split_once('/') {
        Some((l, r)) => (l, Some(r.trim())),
        None => (inner, None),
    };
    let parts: Vec<&str> = hsl_part
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() < 3 { return None; }
    let h = parts[0].trim_end_matches("deg").parse::<f32>().ok()?.rem_euclid(360.0) / 360.0;
    let s = parts[1].strip_suffix('%')?.parse::<f32>().ok()?.clamp(0.0, 100.0) / 100.0;
    let l = parts[2].strip_suffix('%')?.parse::<f32>().ok()?.clamp(0.0, 100.0) / 100.0;
    let alpha_str = alpha_part.or_else(|| parts.get(3).copied());
    let a = match alpha_str {
        Some(x) if x.ends_with('%') => (x.trim_end_matches('%').parse::<f32>().ok()?.clamp(0.0, 100.0) * 2.55).round() as u8,
        Some(x) => (x.parse::<f32>().ok()?.clamp(0.0, 1.0) * 255.0).round() as u8,
        None => 255,
    };
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hue = |mut t: f32| -> u8 {
        if t < 0.0 { t += 1.0; }
        if t > 1.0 { t -= 1.0; }
        let v = if t < 1.0 / 6.0 { p + (q - p) * 6.0 * t }
            else if t < 0.5 { q }
            else if t < 2.0 / 3.0 { p + (q - p) * (2.0 / 3.0 - t) * 6.0 }
            else { p };
        (v * 255.0).round().clamp(0.0, 255.0) as u8
    };
    Some(CssColor::Rgba(hue(h + 1.0 / 3.0), hue(h), hue(h - 1.0 / 3.0), a))
}

fn named_css_color(name: &str) -> Option<(u8, u8, u8)> {
    Some(match name {
        "aliceblue" => (240, 248, 255), "antiquewhite" => (250, 235, 215), "aqua" | "cyan" => (0, 255, 255),
        "aquamarine" => (127, 255, 212), "azure" => (240, 255, 255), "beige" => (245, 245, 220),
        "bisque" => (255, 228, 196), "black" => (0, 0, 0), "blanchedalmond" => (255, 235, 205),
        "blue" => (0, 0, 255), "blueviolet" => (138, 43, 226), "brown" => (165, 42, 42),
        "burlywood" => (222, 184, 135), "cadetblue" => (95, 158, 160), "chartreuse" => (127, 255, 0),
        "chocolate" => (210, 105, 30), "coral" => (255, 127, 80), "cornflowerblue" => (100, 149, 237),
        "cornsilk" => (255, 248, 220), "crimson" => (220, 20, 60), "darkblue" => (0, 0, 139),
        "darkcyan" => (0, 139, 139), "darkgoldenrod" => (184, 134, 11), "darkgray" | "darkgrey" => (169, 169, 169),
        "darkgreen" => (0, 100, 0), "darkkhaki" => (189, 183, 107), "darkmagenta" => (139, 0, 139),
        "darkolivegreen" => (85, 107, 47), "darkorange" => (255, 140, 0), "darkorchid" => (153, 50, 204),
        "darkred" => (139, 0, 0), "darksalmon" => (233, 150, 122), "darkseagreen" => (143, 188, 143),
        "darkslateblue" => (72, 61, 139), "darkslategray" | "darkslategrey" => (47, 79, 79),
        "darkturquoise" => (0, 206, 209), "darkviolet" => (148, 0, 211), "deeppink" => (255, 20, 147),
        "deepskyblue" => (0, 191, 255), "dimgray" | "dimgrey" => (105, 105, 105), "dodgerblue" => (30, 144, 255),
        "firebrick" => (178, 34, 34), "floralwhite" => (255, 250, 240), "forestgreen" => (34, 139, 34),
        "fuchsia" | "magenta" => (255, 0, 255), "gainsboro" => (220, 220, 220), "ghostwhite" => (248, 248, 255),
        "gold" => (255, 215, 0), "goldenrod" => (218, 165, 32), "gray" | "grey" => (128, 128, 128),
        "green" => (0, 128, 0), "greenyellow" => (173, 255, 47), "honeydew" => (240, 255, 240),
        "hotpink" => (255, 105, 180), "indianred" => (205, 92, 92), "indigo" => (75, 0, 130),
        "ivory" => (255, 255, 240), "khaki" => (240, 230, 140), "lavender" => (230, 230, 250),
        "lavenderblush" => (255, 240, 245), "lawngreen" => (124, 252, 0), "lemonchiffon" => (255, 250, 205),
        "lightblue" => (173, 216, 230), "lightcoral" => (240, 128, 128), "lightcyan" => (224, 255, 255),
        "lightgoldenrodyellow" => (250, 250, 210), "lightgray" | "lightgrey" => (211, 211, 211),
        "lightgreen" => (144, 238, 144), "lightpink" => (255, 182, 193), "lightsalmon" => (255, 160, 122),
        "lightseagreen" => (32, 178, 170), "lightskyblue" => (135, 206, 250), "lightslategray" | "lightslategrey" => (119, 136, 153),
        "lightsteelblue" => (176, 196, 222), "lightyellow" => (255, 255, 224), "lime" => (0, 255, 0),
        "limegreen" => (50, 205, 50), "linen" => (250, 240, 230), "maroon" => (128, 0, 0),
        "mediumaquamarine" => (102, 205, 170), "mediumblue" => (0, 0, 205), "mediumorchid" => (186, 85, 211),
        "mediumpurple" => (147, 112, 219), "mediumseagreen" => (60, 179, 113), "mediumslateblue" => (123, 104, 238),
        "mediumspringgreen" => (0, 250, 154), "mediumturquoise" => (72, 209, 204), "mediumvioletred" => (199, 21, 133),
        "midnightblue" => (25, 25, 112), "mintcream" => (245, 255, 250), "mistyrose" => (255, 228, 225),
        "moccasin" => (255, 228, 181), "navajowhite" => (255, 222, 173), "navy" => (0, 0, 128),
        "oldlace" => (253, 245, 230), "olive" => (128, 128, 0), "olivedrab" => (107, 142, 35),
        "orange" => (255, 165, 0), "orangered" => (255, 69, 0), "orchid" => (218, 112, 214),
        "palegoldenrod" => (238, 232, 170), "palegreen" => (152, 251, 152), "paleturquoise" => (175, 238, 238),
        "palevioletred" => (219, 112, 147), "papayawhip" => (255, 239, 213), "peachpuff" => (255, 218, 185),
        "peru" => (205, 133, 63), "pink" => (255, 192, 203), "plum" => (221, 160, 221),
        "powderblue" => (176, 224, 230), "purple" => (128, 0, 128), "rebeccapurple" => (102, 51, 153),
        "red" => (255, 0, 0), "rosybrown" => (188, 143, 143), "royalblue" => (65, 105, 225),
        "saddlebrown" => (139, 69, 19), "salmon" => (250, 128, 114), "sandybrown" => (244, 164, 96),
        "seagreen" => (46, 139, 87), "seashell" => (255, 245, 238), "sienna" => (160, 82, 45),
        "silver" => (192, 192, 192), "skyblue" => (135, 206, 235), "slateblue" => (106, 90, 205),
        "slategray" | "slategrey" => (112, 128, 144), "snow" => (255, 250, 250), "springgreen" => (0, 255, 127),
        "steelblue" => (70, 130, 180), "tan" => (210, 180, 140), "teal" => (0, 128, 128),
        "thistle" => (216, 191, 216), "tomato" => (255, 99, 71), "turquoise" => (64, 224, 208),
        "violet" => (238, 130, 238), "wheat" => (245, 222, 179), "white" => (255, 255, 255),
        "whitesmoke" => (245, 245, 245), "yellow" => (255, 255, 0), "yellowgreen" => (154, 205, 50),
        _ => return None,
    })
}

/// Filter out ordinary text colours (black or near-black, transparent, inherit/windowtext) so
/// pasted body text adopts the mail's theme (including dark mode).
fn filter_text_color(c: CssColor) -> Option<(u8, u8, u8)> {
    let CssColor::Rgba(r, g, b, a) = c else { return None; };
    if a < 38 { return None; }
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    if max <= 70 && max - min <= 20 { return None; }
    Some((r, g, b))
}

/// Filter out white, near-white and transparent backgrounds so copied page backgrounds do not
/// become highlight marks.
fn filter_bg_color(c: CssColor) -> Option<(u8, u8, u8)> {
    let CssColor::Rgba(r, g, b, a) = c else { return None; };
    if a < 38 { return None; }
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    if min >= 245 && max - min <= 10 { return None; }
    Some((r, g, b))
}

fn is_light_neutral((r, g, b): (u8, u8, u8)) -> bool {
    let min = r.min(g).min(b);
    let max = r.max(g).max(b);
    min >= 180 && max - min <= 30
}

fn is_dark_neutral((r, g, b): (u8, u8, u8)) -> bool {
    let min = r.min(g).min(b);
    let max = r.max(g).max(b);
    max <= 70 && max - min <= 25
}

/// Drop light neutral text when it has no highlight or cell background (invisible on light
/// paper), drop both when paired with a dark neutral highlight (dark-mode / VS Code spans), and
/// when standing on a dropped dark block background drop any text colour whose contrast on white
/// is below 3. When a table cell keeps its dark background (`cell_bg`), light text that reads on
/// that cell background stays.
fn finalize_marks(mut marks: RunMarks, on_dark_bg: bool, cell_bg: Option<(u8, u8, u8)>) -> RunMarks {
    use crate::ui::calendar_page::contrast;
    let rgb = |(r, g, b)| [r, g, b];
    if let Some(fg) = marks.color {
        if is_light_neutral(fg) {
            match (marks.highlight, cell_bg) {
                (Some(bg), _) if is_dark_neutral(bg) => {
                    marks.color = None;
                    marks.highlight = None;
                }
                (Some(_), _) => {}
                (None, Some(cbg)) if contrast(rgb(fg), rgb(cbg)) >= 3.0 => {}
                (None, _) => marks.color = None,
            }
        }
    }
    // text on a dropped dark block/cell background (e.g. VS Code dark theme) is pale on white
    if on_dark_bg && marks.highlight.is_none() && marks.color.is_some_and(|c| contrast(rgb(c), [255; 3]) < 3.0) {
        marks.color = None;
    }
    // a link copied from a dark page is too pale for a white one: it takes the plain link colour
    if marks.link.is_some() && marks.highlight.is_none() && cell_bg.is_none()
        && marks.color.is_some_and(|c| contrast(rgb(c), [255; 3]) < 3.0)
    {
        marks.color = None;
    }
    // ordinary text is dark where the message is read: it cannot stand on a dark marking
    if marks.color.is_none() && marks.highlight.is_some_and(|c| contrast(rgb(c), [0; 3]) < 4.5) {
        marks.highlight = None;
    }
    marks
}

fn is_dark_bg_color(c: CssColor) -> Option<bool> {
    use crate::ui::calendar_page::contrast;
    let CssColor::Rgba(r, g, b, a) = c else { return None; };
    if a < 38 { return None; }
    Some(contrast([r, g, b], [255; 3]) > contrast([r, g, b], [0; 3]))
}

/// Drop ordinary body text sizes (10pt–12pt / 13px–16px); smaller and larger sizes stay.
fn filter_font_size(px: f32) -> Option<u8> {
    let rounded = px.round().clamp(6.0, 48.0) as u8;
    (!(13..=16).contains(&rounded)).then_some(rounded)
}

fn font_size_attr_px(v: &str) -> Option<f32> {
    Some(match v.trim() { "1" => 10.0, "2" => 12.0, "3" => 14.0, "4" => 18.0, "5" => 24.0, "6" => 32.0, "7" => 48.0, _ => return None })
}

// ---------------------------------------------------------------- DOM helpers

fn attr_val<'a>(attrs: &'a [Attribute], name: &str) -> Option<&'a str> {
    attrs.iter().find(|a| (&*a.name.local).eq_ignore_ascii_case(name)).map(|a| a.value.as_ref())
}

fn has_attr(attrs: &[Attribute], name: &str) -> bool {
    attrs.iter().any(|a| (&*a.name.local).eq_ignore_ascii_case(name))
}

fn is_skipped_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script" | "style" | "noscript" | "template" | "head" | "title" | "meta" | "link" | "base"
        | "svg" | "canvas" | "iframe" | "frame" | "frameset" | "object" | "embed" | "applet"
        | "audio" | "video" | "source" | "track" | "map" | "area"
        | "input" | "select" | "option" | "optgroup" | "textarea" | "datalist"
        | "meter" | "progress"
        | "xml"
    ) || tag.starts_with("w:") || tag.starts_with("v:") || tag.starts_with("m:")
        || (tag.starts_with("o:") && tag != "o:p")
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "html" | "body" | "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
        | "ul" | "ol" | "li" | "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th" | "caption"
        | "blockquote" | "pre" | "section" | "article" | "header" | "footer" | "main" | "aside"
        | "nav" | "center" | "address" | "figure" | "figcaption" | "dl" | "dt" | "dd" | "hr"
        | "form" | "fieldset" | "legend" | "details" | "summary" | "hgroup" | "menu" | "dialog"
    )
}

/// Collect text of all `<style>` elements in a parsed tree (iteratively, no recursion).
fn collect_styles(nodes: &[Node], sheet: &mut Stylesheet) {
    let mut stack = vec![0usize];
    while let Some(id) = stack.pop() {
        if let NodeData::Element { name, .. } = &nodes[id].data {
            if &*name.local == "style" {
                let mut css = String::new();
                let mut ch = nodes[id].first_child;
                while let Some(c) = ch {
                    if let NodeData::Text(t) = &nodes[c].data { css.push_str(t); }
                    ch = nodes[c].next_sibling;
                }
                sheet.add_css(&css);
                continue;
            }
        }
        let mut ch = nodes[id].last_child;
        while let Some(c) = ch {
            stack.push(c);
            ch = nodes[c].prev_sibling;
        }
    }
}

/// Opening conditional comment marker (`<![if ...]>` / `<!--[if ...]-->` parsed as a Comment).
/// A complete self-contained comment (`<!--[if supportFields]>…<![endif]-->`) contains an earlier
/// `]` and is NOT an opening marker.
fn is_cond_start(text: &str) -> bool {
    let b = text.trim().as_bytes();
    b.len() >= 5
        && b[0] == b'['
        && b[1..3].eq_ignore_ascii_case(b"if")
        && matches!(b[3], b' ' | b'!' | b'\t')
        && b[b.len() - 1] == b']'
        && !b[..b.len() - 1].contains(&b']')
}

fn is_cond_support_lists(text: &str) -> bool {
    text.trim().to_ascii_lowercase().contains("!supportlists")
}

fn is_cond_skip_in_content(text: &str) -> bool {
    let low = text.trim().to_ascii_lowercase();
    // the last one is the filler row of a table with uneven columns. `!supportLineBreakNewLine` is read:
    // Word's second break is what shows the empty line of a break that ends a paragraph
    ["!supportlists", "!vml", "!supportemptyparas", "!supportmisalignedcolumns"]
        .iter().any(|name| low.contains(name))
}

fn is_cond_empty_paras(text: &str) -> bool {
    text.trim().to_ascii_lowercase().contains("!supportemptyparas")
}

fn is_cond_end(text: &str) -> bool {
    let t = text.trim().trim_end_matches('-').trim();
    t.eq_ignore_ascii_case("[endif]")
}

/// Direct children of `parent`, skipping only the conditional-comment brackets of `is_cond_skip_in_content` when a matching `[endif]` exists under the same parent. Other
/// downlevel-revealed conditionals (such as `!supportFootnotes` holding `[1]`) are kept.
/// Also returns whether a `!supportEmptyParas` bracket was seen (marking an explicit empty line).
fn visible_children_ex(nodes: &[Node], parent: NodeId) -> (Vec<NodeId>, bool) {
    let mut raw = Vec::new();
    let mut cur = nodes[parent].first_child;
    while let Some(c) = cur {
        raw.push(c);
        cur = nodes[c].next_sibling;
    }
    let Some(last_end) = raw.iter().rposition(|&id| {
        matches!(&nodes[id].data, NodeData::Comment(e) if is_cond_end(e))
    }) else {
        return (raw, false);
    };
    let mut out = Vec::with_capacity(raw.len());
    let mut had_empty_para = false;
    let mut i = 0;
    while i < raw.len() {
        if i < last_end {
            if let NodeData::Comment(t) = &nodes[raw[i]].data {
                if is_cond_start(t) && is_cond_skip_in_content(t) {
                    if let Some(end_off) = raw[i + 1..=last_end].iter().position(|&id| {
                        matches!(&nodes[id].data, NodeData::Comment(e) if is_cond_end(e))
                    }) {
                        if is_cond_empty_paras(t) { had_empty_para = true; }
                        i += end_off + 2;
                        continue;
                    }
                }
            }
        }
        out.push(raw[i]);
        i += 1;
    }
    (out, had_empty_para)
}

fn visible_children(nodes: &[Node], parent: NodeId) -> Vec<NodeId> {
    visible_children_ex(nodes, parent).0
}

/// Extract the Word list marker text (and whether it uses a Symbol/Wingdings font) from a
/// paragraph's `[if !supportLists]` bracket or `mso-list:Ignore` spans (iteratively).
fn extract_mso_list_marker(nodes: &[Node], para: NodeId, sheet: &Stylesheet, quirks: bool) -> (String, bool) {
    let mut raw = Vec::new();
    let mut cur = nodes[para].first_child;
    while let Some(c) = cur {
        raw.push(c);
        cur = nodes[c].next_sibling;
    }
    let mut marker_roots: Vec<NodeId> = Vec::new();
    if let Some(last_end) = raw.iter().rposition(|&id| {
        matches!(&nodes[id].data, NodeData::Comment(e) if is_cond_end(e))
    }) {
        let mut i = 0;
        while i < last_end {
            if let NodeData::Comment(t) = &nodes[raw[i]].data {
                if is_cond_start(t) && is_cond_support_lists(t) {
                    if let Some(end_off) = raw[i + 1..=last_end].iter().position(|&id| {
                        matches!(&nodes[id].data, NodeData::Comment(e) if is_cond_end(e))
                    }) {
                        marker_roots.extend_from_slice(&raw[i + 1..i + 1 + end_off]);
                        i += end_off + 2;
                        continue;
                    }
                }
            }
            i += 1;
        }
    }
    // Also check direct/nested `mso-list:Ignore` elements if no `[if !supportLists]` bracket existed.
    let mut text = String::new();
    let mut symbol_font = false;
    let mut stack: Vec<(NodeId, bool, bool)> = if !marker_roots.is_empty() {
        marker_roots.into_iter().rev().map(|id| (id, true, false)).collect()
    } else {
        raw.into_iter().rev().map(|id| (id, false, false)).collect()
    };
    while let Some((id, in_marker, sym)) = stack.pop() {
        match &nodes[id].data {
            NodeData::Text(t) if in_marker => text.push_str(t),
            NodeData::Element { name, attrs, .. } => {
                let tag: &str = &name.local;
                let eid = attr_val(attrs, "id");
                let cls: Vec<&str> = attr_val(attrs, "class").map(|c| c.split_ascii_whitespace().collect()).unwrap_or_default();
                let decls = sheet.resolve(tag, eid, &cls, attr_val(attrs, "style"), quirks);
                let next_in = in_marker || decls.mso_list == Some(MsoListProp::Ignore);
                let next_sym = sym || decls.font_symbol == Some(true);
                if next_in && next_sym { symbol_font = true; }
                let mut ch = nodes[id].last_child;
                while let Some(c) = ch {
                    stack.push((c, next_in, next_sym));
                    ch = nodes[c].prev_sibling;
                }
            }
            _ => {}
        }
    }
    (text, symbol_font)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WordMarkerKind {
    Bullet,
    Ordered,
    Custom,
}

/// Classify a Word `mso-list` marker:
/// - `Bullet`: a symbol font, `"o"` alone, or a marker with no letter or digit (`·`, `•`, `-`, `§`).
/// - `Ordered`: plain number (`1.`, `2)`, `(3)`, `1`), single letter (`a.`, `b)`), or Roman numeral (`i.`, `iv)`).
/// - `Custom`: any other marker with letters/digits (`Article 1.`, `Section 2.1`, `A.1`, `aa)`, `Step 1:`).
fn classify_word_marker(marker: &str, symbol_font: bool) -> Option<WordMarkerKind> {
    if symbol_font { return Some(WordMarkerKind::Bullet); }
    let s = marker.trim_matches(|c: char| c.is_whitespace() || c == '\u{a0}');
    if s.is_empty() { return None; }
    if s == "o" || !s.chars().any(char::is_alphanumeric) {
        return Some(WordMarkerKind::Bullet);
    }
    let stripped = s.strip_prefix('(').and_then(|x| x.strip_suffix(')'))
        .or_else(|| s.strip_suffix('.'))
        .or_else(|| s.strip_suffix(')'))
        .or_else(|| s.strip_suffix(':'));
    let core = stripped.unwrap_or(s);
    if !core.is_empty() && core.bytes().all(|b| b.is_ascii_digit()) {
        return Some(WordMarkerKind::Ordered);
    }
    if let Some(core) = stripped {
        if !core.is_empty() {
            if core.len() == 1 && core.as_bytes()[0].is_ascii_alphabetic() {
                return Some(WordMarkerKind::Ordered);
            }
            if parse_roman(core).is_some() {
                return Some(WordMarkerKind::Ordered);
            }
        }
    }
    Some(WordMarkerKind::Custom)
}

fn to_roman(mut n: usize) -> String {
    const TABLE: &[(usize, &str)] = &[
        (1000, "m"), (900, "cm"), (500, "d"), (400, "cd"),
        (100, "c"), (90, "xc"), (50, "l"), (40, "xl"),
        (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i"),
    ];
    let mut out = String::new();
    for &(val, sym) in TABLE {
        while n >= val {
            out.push_str(sym);
            n -= val;
        }
    }
    out
}

fn parse_roman(s: &str) -> Option<usize> {
    if s.is_empty() || s.len() > 15 { return None; }
    let mut total = 0usize;
    let mut prev = 0usize;
    for b in s.bytes().rev() {
        let val = match b.to_ascii_lowercase() {
            b'i' => 1, b'v' => 5, b'x' => 10, b'l' => 50,
            b'c' => 100, b'd' => 500, b'm' => 1000,
            _ => return None,
        };
        if val < prev { total = total.checked_sub(val)?; } else { total += val; prev = val; }
    }
    ((1..=3999).contains(&total) && to_roman(total).eq_ignore_ascii_case(s)).then_some(total)
}

/// True when a Word ordered marker (`1.`, `a)`, `iv.`) matches the ordinal our editor (`Doc::ordinal`)
/// will display at this list position. Multi-level markers (`1.1.`) and shifted starts (`5.`, or
/// `2.` after a paragraph) return false so they stay paragraphs with their typed marker.
fn word_marker_matches_ordinal(marker: &str, expected: usize) -> bool {
    let s = marker.trim_matches(|c: char| c.is_whitespace() || c == '\u{a0}');
    if s.is_empty() { return true; }
    let core = s.strip_prefix('(').and_then(|x| x.strip_suffix(')'))
        .or_else(|| s.strip_suffix('.'))
        .or_else(|| s.strip_suffix(')'))
        .or_else(|| s.strip_suffix(':'))
        .unwrap_or(s);
    if core.is_empty() { return false; }
    if core.bytes().all(|b| b.is_ascii_digit()) {
        return core.parse::<usize>().ok() == Some(expected);
    }
    if core.len() == 1 && core.as_bytes()[0].is_ascii_alphabetic() {
        let letter_ord = (core.as_bytes()[0].to_ascii_lowercase() - b'a') as usize + 1;
        if letter_ord == expected { return true; }
    }
    parse_roman(core) == Some(expected)
}

/// Detect heading level from Word classes (`MsoTitle`, `MsoHeading1`..`MsoHeading6`, `MsoHeading`)
/// or `mso-outline-level`.
fn word_heading_level(classes: &[&str], decls: &StyleDecls) -> Option<u8> {
    for &c in classes {
        let low = c.to_ascii_lowercase();
        if low == "msotitle" { return Some(1); }
        if let Some(rest) = low.strip_prefix("msoheading") {
            if rest.is_empty() { return Some(2); }
            if let Ok(n) = rest.parse::<u8>() {
                if (1..=6).contains(&n) { return Some(n); }
            }
        }
    }
    decls.mso_outline_level
}

/// Check if an `<o:p>` element holds only whitespace / `&nbsp;` (Word's empty-paragraph marker).
fn op_is_whitespace_only(nodes: &[Node], id: NodeId) -> bool {
    let mut stack = vec![id];
    while let Some(cur) = stack.pop() {
        let mut ch = nodes[cur].first_child;
        while let Some(c) = ch {
            match &nodes[c].data {
                NodeData::Text(t) => {
                    if t.chars().any(|x| !x.is_whitespace() && x != '\u{a0}') { return false; }
                }
                NodeData::Element { .. } => stack.push(c),
                _ => {}
            }
            ch = nodes[c].next_sibling;
        }
    }
    true
}

// ---------------------------------------------------------------- Inline & Block Emission

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct RunMarks {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
    color: Option<(u8, u8, u8)>,
    highlight: Option<(u8, u8, u8)>,
    size: Option<u8>,
    link: Option<String>,
    pre_wrap: bool,
}

#[derive(Clone, Debug)]
struct Inherited {
    marks: RunMarks,
    font_px: f32,
    visible: bool,
    white_space: WhiteSpace,
    align: Align,
    /// True when standing on a dropped dark block background (ended by a light block bg or a kept cell bg).
    on_dark_bg: bool,
    /// Kept table cell/row background colour (only inside a top-level table row/cell).
    cell_bg: Option<(u8, u8, u8)>,
}

impl Default for Inherited {
    fn default() -> Self {
        Self {
            marks: RunMarks::default(),
            font_px: 14.0,
            visible: true,
            white_space: WhiteSpace::Normal,
            align: Align::Left,
            on_dark_bg: false,
            cell_bg: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    ImplicitPara,
    Para,
    Heading(u8),
    ListItem { level: usize, ordered: bool, list_style_none: bool },
}

struct OpenBlock {
    kind: BlockKind,
    align: Align,
    runs: Vec<BlockPart>,
    /// True if a hidden element (`display:none`, `hidden`, `visibility:hidden`, skipped tag)
    /// appeared inside this block, so an otherwise empty block is NOT emitted as a blank line.
    had_dropped: bool,
    /// True if an explicit blank indicator (`<br>`, `<o:p>`, or `&nbsp;`) appeared.
    had_explicit_empty: bool,
    /// A list item's number, typed before the text once the block is written.
    prefix: Option<(RunMarks, String, bool)>,
}

enum BlockPart {
    Text(RunMarks, String),
    Br,
}

impl OpenBlock {
    fn new(kind: BlockKind, align: Align) -> Self {
        Self { kind, align, runs: Vec::new(), had_dropped: false, had_explicit_empty: false, prefix: None }
    }

    fn push_br(&mut self) {
        self.runs.push(BlockPart::Br);
    }

    fn has_visible_text(&self) -> bool {
        self.runs.iter().any(|p| match p {
            BlockPart::Text(_, s) => s.chars().any(|c| !c.is_whitespace() || c == '\u{a0}'),
            BlockPart::Br => false,
        })
    }

    fn has_content(&self) -> bool {
        self.runs.iter().any(|p| match p {
            BlockPart::Text(m, s) => {
                (m.pre_wrap && !s.is_empty()) || s.chars().any(|c| !c.is_whitespace() || c == '\u{a0}')
            }
            BlockPart::Br => true,
        })
    }

    fn has_any_parts(&self) -> bool {
        self.has_content()
    }
}

fn esc_text(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

fn esc_attr(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
}

fn write_run(marks: &RunMarks, text: &str, out: &mut String) {
    if text.is_empty() { return; }
    if let Some(href) = &marks.link {
        out.push_str("<a href=\"");
        esc_attr(href, out);
        out.push_str("\">");
    }
    let has_span = marks.color.is_some() || marks.highlight.is_some() || marks.size.is_some();
    if has_span {
        out.push_str("<span style=\"");
        if let Some((r, g, b)) = marks.color { out.push_str(&format!("color:#{r:02x}{g:02x}{b:02x};")); }
        if let Some((r, g, b)) = marks.highlight { out.push_str(&format!("background-color:#{r:02x}{g:02x}{b:02x};")); }
        if let Some(s) = marks.size { out.push_str(&format!("font-size:{s}px;")); }
        out.push_str("\">");
    }
    if marks.bold { out.push_str("<strong>"); }
    if marks.italic { out.push_str("<em>"); }
    if marks.underline { out.push_str("<u>"); }
    if marks.strike { out.push_str("<s>"); }
    if marks.code { out.push_str("<code>"); }
    if marks.pre_wrap {
        out.push_str("<span style=\"white-space:pre-wrap\">");
        esc_text(text, out);
        out.push_str("</span>");
    } else {
        esc_text(text, out);
    }
    if marks.code { out.push_str("</code>"); }
    if marks.strike { out.push_str("</s>"); }
    if marks.underline { out.push_str("</u>"); }
    if marks.italic { out.push_str("</em>"); }
    if marks.bold { out.push_str("</strong>"); }
    if has_span { out.push_str("</span>"); }
    if marks.link.is_some() { out.push_str("</a>"); }
}

fn write_parts(parts: &[BlockPart], out: &mut String) {
    for part in parts {
        match part {
            BlockPart::Text(m, s) => write_run(m, s, out),
            BlockPart::Br => out.push_str("<br>"),
        }
    }
}

fn write_align_attr(align: Align, out: &mut String) {
    if align != Align::Left {
        out.push_str(" style=\"text-align:");
        out.push_str(align.css());
        out.push('"');
    }
}

struct CellBuf {
    header: bool,
    colspan: u32,
    rowspan: u32,
    align: Align,
    width: u16,
    bg: Option<(u8, u8, u8)>,
    borders: Option<[Option<Border>; 4]>,
    color: Option<(u8, u8, u8)>,
    bold: bool,
    italic: bool,
    size: Option<u8>,
    parts: Vec<BlockPart>,
    /// Typed marker (`"1."`, `"•"`) waiting for text in an `mso-list` paragraph or `<li>` in a cell.
    pending_prefix: Option<(RunMarks, String, bool)>,
}

/// An open `<ul>`/`<ol>` and the number its next item has.
struct DomList {
    ordered: bool,
    next: i64,
    style: u8,
    /// `list-style: none` on the list itself.
    no_marker: bool,
    /// It has a `start`, so its numbers are its own also where `aria-level` is not its depth.
    has_start: bool,
    /// `aria-level` of its first item.
    first_level: Option<usize>,
}

impl DomList {
    fn new(tag: &str, attrs: &[Attribute]) -> Self {
        let next = attr_val(attrs, "start").and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(1);
        let style = attr_val(attrs, "type").and_then(|v| v.trim().bytes().next()).unwrap_or(b'1');
        Self { ordered: tag == "ol", next, style, no_marker: false, has_start: has_attr(attrs, "start"), first_level: None }
    }

    /// The number and the typed marker of the item that opens now; None in a bullet list.
    fn number(&mut self, li: &[Attribute]) -> Option<(i64, String)> {
        if !self.ordered { return None; }
        let n = attr_val(li, "value").and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(self.next);
        self.next = n.saturating_add(1);
        let marker = match self.style {
            b'a' | b'A' if (1..=26).contains(&n) => ((self.style + (n - 1) as u8) as char).to_string(),
            b'i' if (1..=3999).contains(&n) => to_roman(n as usize),
            b'I' if (1..=3999).contains(&n) => to_roman(n as usize).to_ascii_uppercase(),
            _ => n.to_string(),
        };
        Some((n, marker + ". "))
    }
}

enum LeaveAction {
    PopStyle,
    /// A block that stood first in an open heading: what follows it is a line of its own.
    EndBlockInHeading,
    PopDivLike { in_summary: bool },
    EndPara,
    EndHeading,
    EndQuote,
    EndPre,
    EndCellPre,
    EndCellBlock,
    EndDomList,
    EndLi,
    OpenTable,
    EndTable,
    EndTr,
    EndCell,
    EndPreBlockLine,
    EndNestedTableRow,
}

enum Step {
    Enter(NodeId),
    Leave(LeaveAction),
}

struct Emitter<'a> {
    nodes: &'a [Node],
    sheet: &'a Stylesheet,
    quirks: bool,
    excel: bool,
    out: String,
    styles: Vec<Inherited>,
    dom_lists: Vec<DomList>,
    open_lists: Vec<bool>,
    /// Consecutive ordered-item counts per 0-based indent, mirroring `Doc::ordinal`.
    list_ordinals: Vec<usize>,
    mso_list_kinds: HashMap<(String, u8), WordMarkerKind>,
    cur_block: Option<OpenBlock>,
    /// Inside a `<td>`/`<th>` cell: metadata and inline parts accumulate here until `</td>`/`</th>`.
    cell_buf: Option<CellBuf>,
    cell_need_br: bool,
    in_pre: usize,
    pre_has_text: bool,
    table_depth: usize,
    /// Reference width in px of the active top-level table (for `%` column/cell widths).
    table_width_px: f32,
    /// Columns emitted for the active top-level table (capped at 512 to match `html.rs`).
    table_cols_emitted: usize,
    /// When `in_li` is true, nested `<p>`/`<div>` separate lines with `<br>` instead of closing `<li>`.
    in_li: usize,
    li_need_br: bool,
    /// Inside `h1`–`h6` or `<summary>`, `<button>` text is kept (FAQ accordion questions).
    in_heading_or_summary: usize,
}

impl<'a> Emitter<'a> {
    fn new(nodes: &'a [Node], sheet: &'a Stylesheet, quirks: bool, excel: bool) -> Self {
        Self {
            nodes, sheet, quirks, excel,
            out: String::new(),
            styles: vec![Inherited::default()],
            dom_lists: Vec::new(),
            open_lists: Vec::new(),
            list_ordinals: Vec::new(),
            mso_list_kinds: HashMap::new(),
            cur_block: None,
            cell_buf: None,
            cell_need_br: false,
            in_pre: 0,
            pre_has_text: false,
            table_depth: 0,
            table_width_px: 680.0,
            table_cols_emitted: 0,
            in_li: 0,
            li_need_br: false,
            in_heading_or_summary: 0,
        }
    }

    fn style(&self) -> &Inherited { self.styles.last().unwrap() }

    fn is_empty_open_heading(&self) -> bool {
        self.cur_block.as_ref().is_some_and(|b| matches!(b.kind, BlockKind::Heading(_)) && !b.has_content())
    }

    fn flush_cell_pending_prefix(&mut self) {
        if let Some(cell) = &mut self.cell_buf {
            if let Some((pm, p, dark)) = cell.pending_prefix.take() {
                if self.cell_need_br && !cell.parts.is_empty() { cell.parts.push(BlockPart::Br); }
                self.cell_need_br = false;
                push_part_text(&mut cell.parts, &pm, &p, dark, cell.bg);
            }
        }
    }

    fn close_lists(&mut self) {
        while let Some(ordered) = self.open_lists.pop() {
            self.out.push_str(if ordered { "</ol>" } else { "</ul>" });
        }
        self.list_ordinals.clear();
    }

    /// Number `Doc::ordinal` would assign to a new ordered item at 1-based `level`.
    fn expected_ordinal(&self, level: usize) -> usize {
        let indent = level.clamp(1, MAX_LIST_LEVEL) - 1;
        self.list_ordinals.get(indent).copied().unwrap_or(0) + 1
    }

    /// Drop an unpopulated `ListItem` when a nested `ul`/`ol`/`table`/`pre`/`blockquote` opens
    /// inside it before any text, so no empty bullet is emitted before the nested block.
    fn discard_empty_li(&mut self) {
        if let Some(blk) = &self.cur_block {
            if matches!(blk.kind, BlockKind::ListItem { .. }) && !blk.has_content() {
                self.cur_block = None;
            }
        }
    }

    fn emit_list_item(&mut self, level: usize, ordered: bool, align: Align, parts: &[BlockPart]) {
        let level = level.clamp(1, MAX_LIST_LEVEL);
        let indent = level - 1;
        if ordered {
            while self.list_ordinals.len() <= indent { self.list_ordinals.push(0); }
            self.list_ordinals.truncate(indent + 1);
            self.list_ordinals[indent] += 1;
        } else {
            self.list_ordinals.truncate(indent);
        }
        while self.open_lists.len() > level {
            let ord = self.open_lists.pop().unwrap();
            self.out.push_str(if ord { "</ol>" } else { "</ul>" });
        }
        if self.open_lists.len() == level && self.open_lists.last() != Some(&ordered) {
            let ord = self.open_lists.pop().unwrap();
            self.out.push_str(if ord { "</ol>" } else { "</ul>" });
        }
        while self.open_lists.len() < level {
            self.out.push_str(if ordered { "<ol>" } else { "<ul>" });
            self.open_lists.push(ordered);
        }
        self.out.push_str("<li");
        write_align_attr(align, &mut self.out);
        self.out.push('>');
        write_parts(parts, &mut self.out);
        self.out.push_str("</li>");
    }

    fn flush_block(&mut self) {
        let Some(mut blk) = self.cur_block.take() else { return; };
        let visible = blk.has_visible_text();
        let has_parts = blk.has_any_parts();
        if let Some((marks, prefix, dark)) = blk.prefix.take().filter(|_| visible || has_parts) {
            blk.runs.insert(0, BlockPart::Text(finalize_marks(marks, dark, None), prefix));
        }
        match blk.kind {
            BlockKind::ImplicitPara => {
                if !visible && !has_parts { return; }
                self.close_lists();
                self.out.push_str("<p");
                write_align_attr(blk.align, &mut self.out);
                self.out.push('>');
                write_parts(&blk.runs, &mut self.out);
                self.out.push_str("</p>");
            }
            BlockKind::Para => {
                if !visible && !has_parts {
                    // Emit empty paragraph only when it was genuinely blank (not stripped hidden text)
                    if blk.had_dropped && !blk.had_explicit_empty { return; }
                    self.close_lists();
                    self.out.push_str("<p></p>");
                    return;
                }
                self.close_lists();
                self.out.push_str("<p");
                write_align_attr(blk.align, &mut self.out);
                self.out.push('>');
                write_parts(&blk.runs, &mut self.out);
                self.out.push_str("</p>");
            }
            BlockKind::Heading(level) => {
                if !visible && !has_parts { return; }
                self.close_lists();
                let tag = format!("h{}", level.clamp(1, 6));
                self.out.push('<');
                self.out.push_str(&tag);
                write_align_attr(blk.align, &mut self.out);
                self.out.push('>');
                write_parts(&blk.runs, &mut self.out);
                self.out.push_str("</");
                self.out.push_str(&tag);
                self.out.push('>');
            }
            BlockKind::ListItem { level, ordered, list_style_none } => {
                if list_style_none && !visible { return; }
                if !visible && !has_parts && blk.had_dropped { return; }
                self.emit_list_item(level, ordered, blk.align, &blk.runs);
            }
        }
    }

    fn note_dropped(&mut self) {
        if let Some(blk) = &mut self.cur_block { blk.had_dropped = true; }
    }

    fn push_inline_text(&mut self, raw: &str) {
        if raw.is_empty() { return; }
        let st = self.style().clone();
        if !st.visible {
            if raw.chars().any(|c| !c.is_whitespace()) { self.note_dropped(); }
            return;
        }
        if self.in_pre > 0 {
            let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
            esc_text(&normalized, &mut self.out);
            self.pre_has_text = true;
            return;
        }
        let is_ws_only = raw.chars().all(|c| c.is_whitespace() && c != '\u{a0}');
        let preserve_ws = matches!(st.white_space, WhiteSpace::Pre | WhiteSpace::PreWrap);
        // Inside a table cell
        if self.cell_buf.is_some() {
            if !preserve_ws && is_ws_only {
                let skip = self.cell_need_br
                    || self.cell_buf.as_ref().is_some_and(|c| c.parts.is_empty() || c.pending_prefix.is_some());
                if skip { return; }
            }
            if self.cell_need_br {
                if let Some(cell) = &mut self.cell_buf {
                    if !cell.parts.is_empty() { cell.parts.push(BlockPart::Br); }
                }
                self.cell_need_br = false;
            }
            if let Some(cell) = &mut self.cell_buf {
                if let Some((pm, p, dark)) = cell.pending_prefix.take() {
                    push_part_text(&mut cell.parts, &pm, &format!("{p} "), dark, cell.bg);
                }
            }
            self.push_text_into_cell(&st, raw);
            return;
        }
        // Leading whitespace before any content in a block or between blocks is nothing
        if !preserve_ws && is_ws_only {
            if self.cur_block.as_ref().is_none_or(|b| !b.has_content()) { return; }
            if self.in_li > 0 && self.li_need_br { return; }
        }
        if self.cur_block.is_none() {
            self.cur_block = Some(OpenBlock::new(BlockKind::ImplicitPara, st.align));
        }
        if self.in_li > 0 && self.li_need_br && (preserve_ws || !is_ws_only) {
            if let Some(blk) = &mut self.cur_block {
                if blk.has_content() { blk.push_br(); }
            }
            self.li_need_br = false;
        }
        let blk = self.cur_block.as_mut().unwrap();
        push_ws_text(st.white_space, &st.marks, st.on_dark_bg, None, raw, &mut blk.runs);
    }

    fn push_text_into_cell(&mut self, st: &Inherited, raw: &str) {
        let cell = self.cell_buf.as_mut().unwrap();
        push_ws_text(st.white_space, &st.marks, st.on_dark_bg, st.cell_bg, raw, &mut cell.parts);
    }

    fn push_br(&mut self) {
        if !self.style().visible { return; }
        if self.in_pre > 0 {
            self.out.push('\n');
            self.pre_has_text = true;
            return;
        }
        if let Some(cell) = &mut self.cell_buf {
            cell.parts.push(BlockPart::Br);
            self.cell_need_br = false;
            return;
        }
        if self.cur_block.is_none() {
            self.cur_block = Some(OpenBlock::new(BlockKind::ImplicitPara, self.style().align));
        }
        if let Some(blk) = &mut self.cur_block {
            blk.had_explicit_empty = true;
            blk.push_br();
        }
    }

    fn compute_child_style(
        &self,
        tag: &str,
        attrs: &[Attribute],
        decls: &StyleDecls,
        heading: Option<u8>,
    ) -> Inherited {
        let mut st = self.style().clone();
        if let Some(hidden) = decls.visibility_hidden { st.visible = !hidden; }
        if let Some(ws) = decls.white_space { st.white_space = ws; }
        if let Some(a) = decls.text_align.or_else(|| attr_align(attrs)) { st.align = a; }
        if tag == "center" { st.align = Align::Center; }

        // Elements whose own presentation styles should NOT become inline text marks
        let is_heading = heading.is_some();
        let is_blockquote = tag == "blockquote";
        let is_code_tag = matches!(tag, "code" | "tt" | "kbd" | "samp");
        let is_th = tag == "th";
        let is_td = tag == "td";
        let is_mdmail_link = tag == "a" && attr_val(attrs, "style") == Some("color:#2563eb;text-decoration:underline");

        // Tag defaults (before CSS overrides, so `<b style="font-weight:normal">` clears bold!)
        match tag {
            "b" | "strong" => st.marks.bold = true,
            "i" | "em" | "cite" | "var" => st.marks.italic = true,
            "u" | "ins" => st.marks.underline = true,
            "s" | "strike" | "del" => st.marks.strike = true,
            "code" | "tt" | "kbd" | "samp" if self.in_pre == 0 => {
                st.marks.code = true;
                if decls.white_space.is_none() && st.white_space == WhiteSpace::Normal {
                    st.white_space = WhiteSpace::PreLine;
                }
            }
            "mark" => st.marks.highlight = Some((0xfe, 0xf0, 0x8a)),
            "small" => { st.font_px = 12.0; st.marks.size = Some(12); }
            "font" => {
                if let Some(c) = attr_val(attrs, "color").and_then(parse_css_color) {
                    st.marks.color = filter_text_color(c);
                }
                if let Some(px) = attr_val(attrs, "size").and_then(font_size_attr_px) {
                    st.font_px = px;
                    st.marks.size = filter_font_size(px);
                }
            }
            "a" => {
                if let Some(href) = attr_val(attrs, "href") {
                    let href = href.trim();
                    if safe_html_link(href)
                        && !href.split_once(':').is_some_and(|(s, _)| s.trim().eq_ignore_ascii_case("cid"))
                    {
                        st.marks.link = Some(href.to_string());
                    }
                }
            }
            _ => {}
        }

        // Apply resolved CSS declarations (stylesheet + inline)
        if !is_heading && !is_th && !is_blockquote {
            if let Some(b) = decls.bold { st.marks.bold = b; }
        }
        if !is_blockquote {
            if let Some(i) = decls.italic { st.marks.italic = i; }
            if !is_mdmail_link {
                if let Some(u) = decls.underline { st.marks.underline = u; }
                if let Some(s) = decls.strike { st.marks.strike = s; }
            }
        }
        if !is_blockquote && !is_mdmail_link {
            if let Some(c) = decls.color { st.marks.color = filter_text_color(c); }
        }
        // Table rows and cells keep their non-white/non-transparent background colour as part of
        // the cell look, except a dark-neutral `tr` background on a non-Excel paste (dark-mode web
        // tables like GitHub READMEs put the page's dark theme on each `tr`). Other block
        // backgrounds (including `table`) belong to the page layout and set `on_dark_bg`.
        if self.table_depth == 1 && (tag == "tr" || is_td || is_th) {
            let bg = decls.bg_color.or_else(|| attr_val(attrs, "bgcolor").and_then(parse_css_color));
            if let Some(bg) = bg {
                let kept = filter_bg_color(bg);
                if tag == "tr" && !self.excel && kept.is_some_and(is_dark_neutral) {
                    st.cell_bg = None;
                    st.on_dark_bg = true;
                } else {
                    st.cell_bg = kept;
                    if st.cell_bg.is_some() || is_dark_bg_color(bg) == Some(false) {
                        st.on_dark_bg = false;
                    }
                }
            }
        } else if is_block_tag(tag) {
            if let Some(dark) = decls.bg_color.and_then(is_dark_bg_color) {
                st.on_dark_bg = dark;
            }
        } else if !is_code_tag {
            if let Some(bg) = decls.bg_color { st.marks.highlight = filter_bg_color(bg); }
        }
        if !is_heading && !is_code_tag && !is_blockquote && tag != "pre" {
            if let Some(sz) = decls.font_size {
                let px = match sz {
                    CssSize::Px(p) => p,
                    CssSize::Em(e) => st.font_px * e,
                    CssSize::Rem(r) => 14.0 * r,
                    CssSize::Percent(p) => st.font_px * (p / 100.0),
                };
                st.font_px = px.clamp(6.0, 48.0);
                st.marks.size = filter_font_size(st.font_px);
            }
        }
        st.marks.pre_wrap = matches!(st.white_space, WhiteSpace::Pre | WhiteSpace::PreWrap);
        st
    }

    fn walk(mut self) -> String {
        let mut work = vec![Step::Enter(0)];
        while let Some(step) = work.pop() {
            match step {
                Step::Leave(action) => self.leave(action),
                Step::Enter(id) => self.enter(id, &mut work),
            }
        }
        self.flush_block();
        self.close_lists();
        self.out
    }

    fn leave(&mut self, action: LeaveAction) {
        match action {
            LeaveAction::PopStyle => {
                if self.styles.len() > 1 { self.styles.pop(); }
            }
            LeaveAction::EndBlockInHeading => {
                if let Some((kind, align)) = self.cur_block.as_ref()
                    .filter(|b| matches!(b.kind, BlockKind::Heading(_)) && b.has_content())
                    .map(|b| (b.kind, b.align))
                {
                    self.flush_block();
                    self.cur_block = Some(OpenBlock::new(kind, align));
                }
                if self.styles.len() > 1 { self.styles.pop(); }
            }
            LeaveAction::PopDivLike { in_summary } => {
                if in_summary { self.in_heading_or_summary = self.in_heading_or_summary.saturating_sub(1); }
                if self.cell_buf.is_some() {
                    if self.cell_buf.as_ref().is_some_and(|c| !c.parts.is_empty()) { self.cell_need_br = true; }
                } else if self.in_li > 0 {
                    if self.cur_block.as_ref().is_some_and(OpenBlock::has_content) { self.li_need_br = true; }
                } else {
                    self.flush_block();
                }
                if self.styles.len() > 1 { self.styles.pop(); }
            }
            LeaveAction::EndPara => {
                if self.cell_buf.is_some() {
                    self.flush_cell_pending_prefix();
                    if self.cell_buf.as_ref().is_some_and(|c| !c.parts.is_empty()) { self.cell_need_br = true; }
                } else if self.in_li > 0 {
                    if self.cur_block.as_ref().is_some_and(OpenBlock::has_content) { self.li_need_br = true; }
                } else {
                    self.flush_block();
                }
                if self.styles.len() > 1 { self.styles.pop(); }
            }
            LeaveAction::EndHeading => {
                self.in_heading_or_summary = self.in_heading_or_summary.saturating_sub(1);
                if self.cell_buf.is_some() {
                    self.flush_cell_pending_prefix();
                    if self.cell_buf.as_ref().is_some_and(|c| !c.parts.is_empty()) { self.cell_need_br = true; }
                } else if self.in_li > 0 {
                    if self.cur_block.as_ref().is_some_and(OpenBlock::has_content) { self.li_need_br = true; }
                } else {
                    self.flush_block();
                }
                if self.styles.len() > 1 { self.styles.pop(); }
            }
            LeaveAction::EndQuote => {
                self.flush_block();
                self.close_lists();
                self.out.push_str("</blockquote>");
                if self.styles.len() > 1 { self.styles.pop(); }
            }
            LeaveAction::EndPre => {
                self.in_pre = self.in_pre.saturating_sub(1);
                if self.in_pre == 0 { self.out.push_str("</pre>"); }
                if self.styles.len() > 1 { self.styles.pop(); }
            }
            LeaveAction::EndCellPre => {
                if let Some(cell) = &mut self.cell_buf {
                    if matches!(cell.parts.last(), Some(BlockPart::Br)) { cell.parts.pop(); }
                    if !cell.parts.is_empty() { self.cell_need_br = true; }
                }
                if self.styles.len() > 1 { self.styles.pop(); }
            }
            LeaveAction::EndCellBlock => {
                if self.cell_buf.as_ref().is_some_and(|c| !c.parts.is_empty()) { self.cell_need_br = true; }
                if self.styles.len() > 1 { self.styles.pop(); }
            }
            LeaveAction::EndDomList => {
                self.dom_lists.pop();
                if self.styles.len() > 1 { self.styles.pop(); }
            }
            LeaveAction::EndLi => {
                self.in_li = self.in_li.saturating_sub(1);
                self.li_need_br = false;
                if self.cell_buf.is_some() {
                    self.flush_cell_pending_prefix();
                    if self.cell_buf.as_ref().is_some_and(|c| !c.parts.is_empty()) { self.cell_need_br = true; }
                } else {
                    self.flush_block();
                }
                if self.styles.len() > 1 { self.styles.pop(); }
            }
            LeaveAction::OpenTable => {
                self.flush_block();
                self.close_lists();
                self.table_depth = 1;
                self.out.push_str("<table>");
            }
            LeaveAction::EndTable => {
                if self.table_depth == 1 { self.out.push_str("</table>"); }
                self.table_depth = self.table_depth.saturating_sub(1);
                if self.styles.len() > 1 { self.styles.pop(); }
            }
            LeaveAction::EndTr => {
                if self.table_depth == 1 { self.out.push_str("</tr>"); }
                if self.styles.len() > 1 { self.styles.pop(); }
            }
            LeaveAction::EndCell => {
                if let Some(cell) = self.cell_buf.take() {
                    self.out.push_str(if cell.header { "<th" } else { "<td" });
                    if cell.colspan > 1 { self.out.push_str(&format!(" colspan=\"{}\"", cell.colspan)); }
                    if cell.rowspan > 1 { self.out.push_str(&format!(" rowspan=\"{}\"", cell.rowspan)); }
                    if cell.width > 0 && cell.colspan == 1 {
                        self.out.push_str(&format!(" width=\"{}\"", cell.width));
                    }
                    write_cell_style(&cell, &mut self.out);
                    self.out.push('>');
                    write_parts(&cell.parts, &mut self.out);
                    self.out.push_str(if cell.header { "</th>" } else { "</td>" });
                }
                self.cell_need_br = false;
                if self.styles.len() > 1 { self.styles.pop(); }
            }
            LeaveAction::EndPreBlockLine => {
                if self.styles.len() > 1 { self.styles.pop(); }
            }
            LeaveAction::EndNestedTableRow => {
                if self.cell_buf.is_some() { self.cell_need_br = true; }
                if self.styles.len() > 1 { self.styles.pop(); }
            }
        }
    }

    fn enter(&mut self, id: NodeId, work: &mut Vec<Step>) {
        match &self.nodes[id].data {
            NodeData::Document => {
                for child in visible_children(self.nodes, id).into_iter().rev() {
                    work.push(Step::Enter(child));
                }
            }
            NodeData::Comment(_) | NodeData::Other => {}
            NodeData::Text(t) => self.push_inline_text(t),
            NodeData::Element { name, attrs, .. } => {
                let tag: &str = &name.local;
                if is_skipped_tag(tag)
                    || has_attr(attrs, "hidden")
                    || (tag == "dialog" && !has_attr(attrs, "open"))
                    || (tag == "button" && self.in_heading_or_summary == 0)
                {
                    self.note_dropped();
                    return;
                }
                // Flatten deeply nested wrappers without pushing more styles or emitting tags
                if self.styles.len() >= MAX_DEPTH {
                    for child in visible_children(self.nodes, id).into_iter().rev() {
                        work.push(Step::Enter(child));
                    }
                    return;
                }

                let eid = attr_val(attrs, "id");
                let classes: Vec<&str> = attr_val(attrs, "class")
                    .map(|c| c.split_ascii_whitespace().collect())
                    .unwrap_or_default();
                let decls = self.sheet.resolve(tag, eid, &classes, attr_val(attrs, "style"), self.quirks);

                if decls.display_none == Some(true) || decls.mso_list == Some(MsoListProp::Ignore) {
                    self.note_dropped();
                    return;
                }

                // Word `<o:p>`: empty or `&nbsp;`-only marks an explicit empty line, never emits `<o:p>`
                if tag == "o:p" {
                    if op_is_whitespace_only(self.nodes, id) {
                        if let Some(blk) = &mut self.cur_block { blk.had_explicit_empty = true; }
                        return;
                    }
                    for child in visible_children(self.nodes, id).into_iter().rev() {
                        work.push(Step::Enter(child));
                    }
                    return;
                }

                if tag == "br" {
                    if classes.iter().any(|c| c.eq_ignore_ascii_case("apple-interchange-newline")) {
                        return;
                    }
                    self.push_br();
                    return;
                }

                if tag == "hr" {
                    if let Some(cell) = &mut self.cell_buf {
                        if !cell.parts.is_empty() { self.cell_need_br = true; }
                    } else if self.in_li > 0 {
                        if self.cur_block.as_ref().is_some_and(OpenBlock::has_content) { self.li_need_br = true; }
                    } else {
                        self.flush_block();
                        self.close_lists();
                    }
                    return;
                }

                if tag == "img" {
                    self.emit_img(attrs);
                    return;
                }

                // Inside `<pre>`: block children separate lines with `\n`, inline tags just descend
                if self.in_pre > 0 {
                    let is_line = matches!(tag, "div" | "p" | "li" | "tr");
                    if is_line && self.pre_has_text && !self.out.ends_with('\n') {
                        self.out.push('\n');
                    }
                    let st = self.compute_child_style(tag, attrs, &decls, None);
                    self.styles.push(st);
                    work.push(Step::Leave(if is_line { LeaveAction::EndPreBlockLine } else { LeaveAction::PopStyle }));
                    for child in visible_children(self.nodes, id).into_iter().rev() {
                        work.push(Step::Enter(child));
                    }
                    return;
                }

                let heading = match tag {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => Some(tag.as_bytes()[1] - b'0'),
                    "p" | "div" => word_heading_level(&classes, &decls),
                    _ => None,
                };
                let mut st = self.compute_child_style(tag, attrs, &decls, heading);

                // Headings (including Word numbered headings `<h1 style='mso-list:...'>`)
                if let Some(lvl) = heading {
                    let mut prefix: Option<String> = None;
                    if matches!(decls.mso_list, Some(MsoListProp::Item { .. })) {
                        let (marker, sym) = extract_mso_list_marker(self.nodes, id, self.sheet, self.quirks);
                        let trimmed = marker.trim_matches(|c: char| c.is_whitespace() || c == '\u{a0}');
                        if !sym && !trimmed.is_empty() { prefix = Some(format!("{trimmed} ")); }
                    }
                    if let Some(cell) = &mut self.cell_buf {
                        if cell.align == Align::Left && st.align != Align::Left { cell.align = st.align; }
                        if !cell.parts.is_empty() { self.cell_need_br = true; }
                        if let Some(p) = prefix {
                            cell.pending_prefix = Some((st.marks.clone(), p.trim_end().to_string(), st.on_dark_bg));
                        }
                    } else if self.in_li > 0 {
                        // A heading inside a list item is bold text inside that item, not a new block
                        st.marks.bold = true;
                        if self.cur_block.as_ref().is_some_and(OpenBlock::has_content) { self.li_need_br = true; }
                        if let Some(p) = prefix {
                            if let Some(blk) = &mut self.cur_block {
                                push_part_text(&mut blk.runs, &st.marks, &p, st.on_dark_bg, None);
                            }
                        }
                    } else {
                        self.flush_block();
                        let mut blk = OpenBlock::new(BlockKind::Heading(lvl), st.align);
                        blk.prefix = prefix.map(|p| (st.marks.clone(), p, st.on_dark_bg));
                        self.cur_block = Some(blk);
                    }
                    self.in_heading_or_summary += 1;
                    self.styles.push(st);
                    work.push(Step::Leave(LeaveAction::EndHeading));
                    for child in visible_children(self.nodes, id).into_iter().rev() {
                        work.push(Step::Enter(child));
                    }
                    return;
                }

                // Word `mso-list` paragraph:
                // - Inside a table cell: type the marker before the text (`"1. Apples"`, `"• Dot"`, or `"1."` if empty).
                // - Outside a cell: real nested list when Bullet or Ordered matching `Doc::ordinal`;
                //   Custom markers (`Article 1.`, `Section 2.1`, `A.1`, `aa)`, `Step 1:`) and shifted
                //   ordinals stay paragraphs starting with the typed marker.
                if matches!(tag, "p" | "div") {
                    if let Some(MsoListProp::Item { list_id, level }) = &decls.mso_list {
                        let (marker, sym) = extract_mso_list_marker(self.nodes, id, self.sheet, self.quirks);
                        let key = (list_id.clone(), *level);
                        let kind = classify_word_marker(&marker, sym)
                            .or_else(|| self.mso_list_kinds.get(&key).copied())
                            .unwrap_or(WordMarkerKind::Bullet);
                        self.mso_list_kinds.insert(key, kind);
                        let trimmed = marker.trim_matches(|c: char| c.is_whitespace() || c == '\u{a0}');
                        if let Some(cell) = &mut self.cell_buf {
                            if cell.align == Align::Left && st.align != Align::Left { cell.align = st.align; }
                            if !cell.parts.is_empty() { self.cell_need_br = true; }
                            let prefix = match kind {
                                WordMarkerKind::Bullet => Some("•".to_string()),
                                WordMarkerKind::Ordered | WordMarkerKind::Custom => (!trimmed.is_empty()).then(|| trimmed.to_string()),
                            };
                            if let Some(p) = prefix {
                                cell.pending_prefix = Some((st.marks.clone(), p, st.on_dark_bg));
                            }
                        } else {
                            self.flush_block();
                            let expected = self.expected_ordinal(*level as usize);
                            match kind {
                                WordMarkerKind::Bullet => {
                                    self.cur_block = Some(OpenBlock::new(
                                        BlockKind::ListItem { level: *level as usize, ordered: false, list_style_none: false },
                                        st.align,
                                    ));
                                }
                                WordMarkerKind::Ordered => {
                                    if !trimmed.is_empty() && !word_marker_matches_ordinal(trimmed, expected) {
                                        let mut blk = OpenBlock::new(BlockKind::Para, st.align);
                                        blk.prefix = Some((st.marks.clone(), format!("{trimmed} "), st.on_dark_bg));
                                        self.cur_block = Some(blk);
                                    } else {
                                        self.cur_block = Some(OpenBlock::new(
                                            BlockKind::ListItem { level: *level as usize, ordered: true, list_style_none: false },
                                            st.align,
                                        ));
                                    }
                                }
                                WordMarkerKind::Custom => {
                                    let mut blk = OpenBlock::new(BlockKind::Para, st.align);
                                    if !trimmed.is_empty() { blk.prefix = Some((st.marks.clone(), format!("{trimmed} "), st.on_dark_bg)); }
                                    self.cur_block = Some(blk);
                                }
                            }
                        }
                        self.styles.push(st);
                        work.push(Step::Leave(LeaveAction::EndPara));
                        let (children, had_empty) = visible_children_ex(self.nodes, id);
                        if had_empty {
                            if let Some(blk) = &mut self.cur_block { blk.had_explicit_empty = true; }
                        }
                        for child in children.into_iter().rev() {
                            work.push(Step::Enter(child));
                        }
                        return;
                    }
                }

                match tag {
                    "html" | "body" => {
                        self.styles.push(st);
                        work.push(Step::Leave(LeaveAction::PopStyle));
                        for child in visible_children(self.nodes, id).into_iter().rev() {
                            work.push(Step::Enter(child));
                        }
                    }
                    "pre" => {
                        if let Some(cell) = &mut self.cell_buf {
                            if !cell.parts.is_empty() { self.cell_need_br = true; }
                            st.white_space = WhiteSpace::Pre;
                            st.marks.pre_wrap = true;
                            self.styles.push(st);
                            work.push(Step::Leave(LeaveAction::EndCellPre));
                        } else {
                            self.discard_empty_li();
                            self.flush_block();
                            self.close_lists();
                            self.out.push_str("<pre>");
                            self.in_pre += 1;
                            self.pre_has_text = false;
                            self.styles.push(st);
                            work.push(Step::Leave(LeaveAction::EndPre));
                        }
                        for child in visible_children(self.nodes, id).into_iter().rev() {
                            work.push(Step::Enter(child));
                        }
                    }
                    "blockquote" => {
                        if let Some(cell) = &mut self.cell_buf {
                            if !cell.parts.is_empty() { self.cell_need_br = true; }
                            self.styles.push(st);
                            work.push(Step::Leave(LeaveAction::EndCellBlock));
                        } else {
                            self.discard_empty_li();
                            self.flush_block();
                            self.close_lists();
                            self.out.push_str("<blockquote>");
                            self.styles.push(st);
                            work.push(Step::Leave(LeaveAction::EndQuote));
                        }
                        for child in visible_children(self.nodes, id).into_iter().rev() {
                            work.push(Step::Enter(child));
                        }
                    }
                    "ul" | "ol" => {
                        if let Some(cell) = &mut self.cell_buf {
                            cell.pending_prefix = None;
                        } else {
                            self.discard_empty_li();
                            self.flush_block();
                        }
                        let mut list = DomList::new(tag, attrs);
                        list.no_marker = decls.list_style_none == Some(true);
                        self.dom_lists.push(list);
                        self.styles.push(st);
                        work.push(Step::Leave(LeaveAction::EndDomList));
                        for child in visible_children(self.nodes, id).into_iter().rev() {
                            work.push(Step::Enter(child));
                        }
                    }
                    "li" => {
                        let ordered = decls.list_style_ordered
                            .unwrap_or_else(|| self.dom_lists.last().is_some_and(|l| l.ordered));
                        let list_style_none = decls.list_style_none == Some(true);
                        let aria_level = attr_val(attrs, "aria-level")
                            .or_else(|| attr_val(attrs, "data-aria-level"))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .filter(|&n| n >= 1);
                        // In a flat Google Docs `<ol>`, sub-items carry `aria-level` > DOM depth
                        // and do not advance or inherit the outer `<ol>`'s counter. Word Online puts every
                        // item in a list of its own: there `start` is the number of a deeper item too.
                        let own_start = self.dom_lists.last_mut().is_some_and(|l| {
                            let first = *l.first_level.get_or_insert(aria_level.unwrap_or(1));
                            l.has_start && aria_level == Some(first)
                        });
                        let use_dom_num = self.cell_buf.is_some()
                            || own_start
                            || aria_level.is_none_or(|a| a == self.dom_lists.len())
                            || has_attr(attrs, "value");
                        let number = if use_dom_num {
                            self.dom_lists.last_mut().and_then(|l| l.number(attrs))
                        } else {
                            None
                        };
                        if let Some(cell) = &mut self.cell_buf {
                            if !cell.parts.is_empty() { self.cell_need_br = true; }
                            let no_marker = decls.list_style_none
                                .unwrap_or_else(|| self.dom_lists.last().is_some_and(|l| l.no_marker));
                            if !no_marker {
                                let prefix = if ordered {
                                    number.map(|(_, m)| m.trim_end().to_string()).unwrap_or_else(|| "1.".into())
                                } else {
                                    "•".into()
                                };
                                cell.pending_prefix = Some((st.marks.clone(), prefix, st.on_dark_bg));
                            }
                        } else {
                            self.flush_block();
                            let level = aria_level.unwrap_or_else(|| self.dom_lists.len().max(1));
                            // an item whose number the editor would not show (a list that goes on after a
                            // paragraph, `start`, `value`) is a paragraph with that number typed
                            match number.filter(|&(n, _)| ordered && !list_style_none && n != self.expected_ordinal(level) as i64) {
                                Some((_, marker)) => {
                                    let mut blk = OpenBlock::new(BlockKind::Para, st.align);
                                    blk.prefix = Some((st.marks.clone(), marker, st.on_dark_bg));
                                    self.cur_block = Some(blk);
                                }
                                None => self.cur_block = Some(OpenBlock::new(
                                    BlockKind::ListItem { level, ordered, list_style_none },
                                    st.align,
                                )),
                            }
                        }
                        self.in_li += 1;
                        self.li_need_br = false;
                        self.styles.push(st);
                        work.push(Step::Leave(LeaveAction::EndLi));
                        for child in visible_children(self.nodes, id).into_iter().rev() {
                            work.push(Step::Enter(child));
                        }
                    }
                    "table" => {
                        let children = visible_children(self.nodes, id);
                        if self.table_depth == 0 {
                            self.discard_empty_li();
                            self.flush_block();
                            self.close_lists();
                            self.table_cols_emitted = 0;
                            self.table_width_px = decls.width.and_then(|w| resolve_width_px(w, 680.0))
                                .or_else(|| attr_val(attrs, "width").and_then(|v| parse_html_width_px(v, 680.0)))
                                .map(f32::from).unwrap_or(680.0);
                            let (captions, rest): (Vec<_>, Vec<_>) = children.into_iter().partition(|&c| {
                                matches!(&self.nodes[c].data, NodeData::Element { name, .. } if &*name.local == "caption")
                            });
                            self.styles.push(st);
                            if captions.is_empty() {
                                self.table_depth = 1;
                                self.out.push_str("<table>");
                                work.push(Step::Leave(LeaveAction::EndTable));
                                for child in rest.into_iter().rev() { work.push(Step::Enter(child)); }
                            } else {
                                // Emit <caption> blocks before <table> so they do not corrupt row/col indices
                                work.push(Step::Leave(LeaveAction::EndTable));
                                for child in rest.into_iter().rev() { work.push(Step::Enter(child)); }
                                work.push(Step::Leave(LeaveAction::OpenTable));
                                for cap in captions.into_iter().rev() { work.push(Step::Enter(cap)); }
                            }
                        } else {
                            self.table_depth += 1;
                            self.styles.push(st);
                            work.push(Step::Leave(LeaveAction::EndTable));
                            for child in children.into_iter().rev() { work.push(Step::Enter(child)); }
                        }
                    }
                    "colgroup" => {
                        if self.table_depth == 1 {
                            self.styles.push(st);
                            work.push(Step::Leave(LeaveAction::PopStyle));
                            for child in visible_children(self.nodes, id).into_iter().rev() {
                                work.push(Step::Enter(child));
                            }
                        }
                    }
                    "col" => {
                        if self.table_depth == 1 && self.table_cols_emitted < 512 {
                            let span = attr_val(attrs, "span").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1)
                                .clamp(1, 512 - self.table_cols_emitted);
                            let w = decls.width.and_then(|w| resolve_width_px(w, self.table_width_px))
                                .or_else(|| attr_val(attrs, "width").and_then(|v| parse_html_width_px(v, self.table_width_px)))
                                .unwrap_or(0);
                            for _ in 0..span {
                                if w > 0 { self.out.push_str(&format!("<col width=\"{w}\">")); }
                                else { self.out.push_str("<col>"); }
                            }
                            self.table_cols_emitted += span;
                        }
                    }
                    "thead" | "tbody" | "tfoot" => {
                        self.styles.push(st);
                        work.push(Step::Leave(LeaveAction::PopStyle));
                        for child in visible_children(self.nodes, id).into_iter().rev() {
                            work.push(Step::Enter(child));
                        }
                    }
                    "tr" => {
                        if self.table_depth == 1 {
                            self.out.push_str("<tr>");
                            self.styles.push(st);
                            work.push(Step::Leave(LeaveAction::EndTr));
                        } else {
                            self.styles.push(st);
                            work.push(Step::Leave(LeaveAction::EndNestedTableRow));
                        }
                        for child in visible_children(self.nodes, id).into_iter().rev() {
                            work.push(Step::Enter(child));
                        }
                    }
                    "td" | "th" => {
                        if self.table_depth == 1 {
                            let header = tag == "th";
                            let colspan = attr_val(attrs, "colspan").and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(1).clamp(1, 64);
                            let rowspan = attr_val(attrs, "rowspan").and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(1).clamp(1, 64);
                            let width = if colspan == 1 {
                                let css = decls.width.and_then(|w| resolve_width_px(w, self.table_width_px));
                                let attr = attr_val(attrs, "width").and_then(|v| parse_html_width_px(v, self.table_width_px));
                                // mdmail's own sent cells: the style's width leaves out the 20 px of padding
                                // and the attribute holds the column's width; taking the style would narrow
                                // every column by 20 px at each copy from the reader and paste
                                let sent_by_mdmail = attr_val(attrs, "style")
                                    .is_some_and(|s| s.split_whitespace().collect::<String>().contains("padding:6px10px"));
                                (if sent_by_mdmail { attr.or(css) } else { css.or(attr) }).unwrap_or(0)
                            } else { 0 };
                            let borders = resolve_borders(&decls.borders, self.excel);
                            let color = finalize_marks(RunMarks { color: st.marks.color, ..Default::default() }, st.on_dark_bg, st.cell_bg).color;
                            self.cell_buf = Some(CellBuf {
                                header, colspan, rowspan, align: st.align, width, bg: st.cell_bg, borders,
                                color, bold: !header && st.marks.bold, italic: st.marks.italic, size: st.marks.size,
                                parts: Vec::new(), pending_prefix: None,
                            });
                            self.cell_need_br = false;
                            self.styles.push(st);
                            work.push(Step::Leave(LeaveAction::EndCell));
                        } else {
                            if let Some(cell) = &mut self.cell_buf {
                                if !cell.parts.is_empty() { cell.parts.push(BlockPart::Text(RunMarks::default(), " ".into())); }
                            }
                            self.styles.push(st);
                            work.push(Step::Leave(LeaveAction::PopStyle));
                        }
                        for child in visible_children(self.nodes, id).into_iter().rev() {
                            work.push(Step::Enter(child));
                        }
                    }
                    "p" => {
                        let (children, had_empty) = visible_children_ex(self.nodes, id);
                        if self.cell_buf.is_none() && self.in_li == 0 && self.is_empty_open_heading() {
                            if let Some(blk) = &mut self.cur_block {
                                if blk.align == Align::Left && st.align != Align::Left { blk.align = st.align; }
                            }
                            self.styles.push(st);
                            work.push(Step::Leave(LeaveAction::EndBlockInHeading));
                        } else {
                            if let Some(cell) = &mut self.cell_buf {
                                if cell.align == Align::Left && st.align != Align::Left { cell.align = st.align; }
                                if !cell.parts.is_empty() { self.cell_need_br = true; }
                            } else if self.in_li > 0 {
                                if let Some(blk) = &mut self.cur_block {
                                    if blk.align == Align::Left && st.align != Align::Left { blk.align = st.align; }
                                    if blk.has_content() { self.li_need_br = true; }
                                    if had_empty { blk.had_explicit_empty = true; }
                                }
                            } else {
                                self.flush_block();
                                let mut blk = OpenBlock::new(BlockKind::Para, st.align);
                                if had_empty { blk.had_explicit_empty = true; }
                                self.cur_block = Some(blk);
                            }
                            self.styles.push(st);
                            work.push(Step::Leave(LeaveAction::EndPara));
                        }
                        for child in children.into_iter().rev() {
                            work.push(Step::Enter(child));
                        }
                    }
                    "div" | "section" | "article" | "header" | "footer" | "center" | "address"
                    | "main" | "aside" | "nav" | "figure" | "figcaption" | "dd" | "dt" | "dl"
                    | "form" | "fieldset" | "legend" | "details" | "summary" | "hgroup"
                    | "menu" | "caption" | "dialog" => {
                        let (children, had_empty) = visible_children_ex(self.nodes, id);
                        let has_block = children.iter().any(|&c| is_block_node(self.nodes, c));
                        let in_summary = tag == "summary";
                        if in_summary { self.in_heading_or_summary += 1; }
                        if self.cell_buf.is_none() && self.in_li == 0 && !in_summary && self.is_empty_open_heading() {
                            if let Some(blk) = &mut self.cur_block {
                                if blk.align == Align::Left && st.align != Align::Left { blk.align = st.align; }
                            }
                            self.styles.push(st);
                            work.push(Step::Leave(LeaveAction::EndBlockInHeading));
                        } else {
                            if let Some(cell) = &mut self.cell_buf {
                                if cell.align == Align::Left && st.align != Align::Left { cell.align = st.align; }
                                if !has_block && !cell.parts.is_empty() { self.cell_need_br = true; }
                            } else if self.in_li > 0 {
                                if !has_block && self.cur_block.as_ref().is_some_and(OpenBlock::has_content) {
                                    self.li_need_br = true;
                                }
                            } else {
                                self.flush_block();
                                if had_empty && children.is_empty() {
                                    let mut blk = OpenBlock::new(BlockKind::Para, st.align);
                                    blk.had_explicit_empty = true;
                                    self.cur_block = Some(blk);
                                }
                            }
                            self.styles.push(st);
                            work.push(Step::Leave(LeaveAction::PopDivLike { in_summary }));
                        }
                        for child in children.into_iter().rev() {
                            work.push(Step::Enter(child));
                        }
                    }
                    _ => {
                        // Inline element (span, b, i, u, s, a, code, font, mark, sub, sup, etc.)
                        self.styles.push(st);
                        work.push(Step::Leave(LeaveAction::PopStyle));
                        for child in visible_children(self.nodes, id).into_iter().rev() {
                            work.push(Step::Enter(child));
                        }
                    }
                }
            }
        }
    }

    fn emit_img(&mut self, attrs: &[Attribute]) {
        if !self.style().visible { return; }
        let Some(src) = attr_val(attrs, "src").map(str::trim) else { return; };
        // Only embedded data: images are allowed from clipboard HTML; never remote URLs or file:
        if !src.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:")) {
            self.note_dropped();
            return;
        }
        if self.cell_buf.is_some() {
            let alt = attr_val(attrs, "alt").unwrap_or("");
            let label = format!("[{}]", if alt.is_empty() { "image" } else { alt });
            self.push_inline_text(&label);
            return;
        }
        self.flush_block();
        self.close_lists();
        self.out.push_str("<img src=\"");
        esc_attr(src, &mut self.out);
        self.out.push('"');
        if let Some(alt) = attr_val(attrs, "alt") {
            self.out.push_str(" alt=\"");
            esc_attr(alt, &mut self.out);
            self.out.push('"');
        }
        if let Some(w) = attr_val(attrs, "width").or_else(|| {
            attr_val(attrs, "style").and_then(|s| {
                s.split(';').filter_map(|d| d.split_once(':'))
                    .filter(|(k, _)| k.trim().eq_ignore_ascii_case("width"))
                    .last().and_then(|(_, v)| v.trim().strip_suffix("px")).map(str::trim)
            })
        }) {
            self.out.push_str(" width=\"");
            esc_attr(w, &mut self.out);
            self.out.push('"');
        }
        if let Some(h) = attr_val(attrs, "height") {
            self.out.push_str(" height=\"");
            esc_attr(h, &mut self.out);
            self.out.push('"');
        }
        self.out.push('>');
    }
}

fn write_cell_style(cell: &CellBuf, out: &mut String) {
    let mut style = String::new();
    if cell.align != Align::Left {
        style.push_str("text-align:");
        style.push_str(cell.align.css());
        style.push(';');
    }
    if let Some((r, g, b)) = cell.bg {
        style.push_str(&format!("background-color:#{r:02x}{g:02x}{b:02x};"));
    }
    if let Some(borders) = cell.borders {
        write_borders_css(&borders, &mut style);
    }
    let text_parts = || cell.parts.iter().filter_map(|p| match p {
        BlockPart::Text(m, s) if !s.is_empty() => Some(m),
        _ => None,
    });
    let empty = text_parts().next().is_none();
    if let Some(c) = cell.color {
        if empty || text_parts().all(|m| m.color == Some(c)) {
            style.push_str(&format!("color:#{:02x}{:02x}{:02x};", c.0, c.1, c.2));
        }
    }
    if cell.bold && (empty || text_parts().all(|m| m.bold)) {
        style.push_str("font-weight:700;");
    }
    if cell.italic && (empty || text_parts().all(|m| m.italic)) {
        style.push_str("font-style:italic;");
    }
    if let Some(sz) = cell.size {
        if empty || text_parts().all(|m| m.size == Some(sz)) {
            style.push_str(&format!("font-size:{sz}px;"));
        }
    }
    if !style.is_empty() {
        out.push_str(" style=\"");
        out.push_str(&style);
        out.push('"');
    }
}

pub(crate) fn write_borders_css(borders: &[Option<Border>; 4], out: &mut String) {
    if borders[0] == borders[1] && borders[1] == borders[2] && borders[2] == borders[3] {
        match borders[0] {
            None => out.push_str("border:none;"),
            Some(Border { width, color: [r, g, b] }) => {
                out.push_str(&format!("border:{width}px solid #{r:02x}{g:02x}{b:02x};"));
            }
        }
        return;
    }
    const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];
    for (side, border) in SIDES.into_iter().zip(borders) {
        match border {
            None => out.push_str(&format!("border-{side}:none;")),
            Some(Border { width, color: [r, g, b] }) => {
                out.push_str(&format!("border-{side}:{width}px solid #{r:02x}{g:02x}{b:02x};"));
            }
        }
    }
}

fn push_part_text(runs: &mut Vec<BlockPart>, marks: &RunMarks, text: &str, on_dark_bg: bool, cell_bg: Option<(u8, u8, u8)>) {
    if text.is_empty() { return; }
    let marks = finalize_marks(marks.clone(), on_dark_bg, cell_bg);
    if let Some(BlockPart::Text(prev, s)) = runs.last_mut() {
        if *prev == marks { s.push_str(text); return; }
    }
    runs.push(BlockPart::Text(marks, text.to_string()));
}

fn push_ws_text(ws: WhiteSpace, marks: &RunMarks, on_dark_bg: bool, cell_bg: Option<(u8, u8, u8)>, raw: &str, runs: &mut Vec<BlockPart>) {
    match ws {
        WhiteSpace::Normal => {
            if raw.contains('\r') || raw.contains('\n') {
                let s = raw.replace("\r\n", " ").replace(['\r', '\n'], " ");
                push_part_text(runs, marks, &s, on_dark_bg, cell_bg);
            } else {
                push_part_text(runs, marks, raw, on_dark_bg, cell_bg);
            }
        }
        WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::PreLine => {
            let norm = raw.replace("\r\n", "\n").replace('\r', "\n");
            let mut first = true;
            for line in norm.split('\n') {
                if !first { runs.push(BlockPart::Br); }
                first = false;
                if !line.is_empty() { push_part_text(runs, marks, line, on_dark_bg, cell_bg); }
            }
        }
    }
}

fn attr_align(attrs: &[Attribute]) -> Option<Align> {
    match attr_val(attrs, "align")?.trim().to_ascii_lowercase().as_str() {
        "center" => Some(Align::Center),
        "right" | "end" => Some(Align::Right),
        "justify" => Some(Align::Justify),
        "left" | "start" => Some(Align::Left),
        _ => None,
    }
}

fn is_block_node(nodes: &[Node], id: NodeId) -> bool {
    let NodeData::Element { name, .. } = &nodes[id].data else { return false; };
    is_block_tag(&name.local)
}

/// Skip one opening ASCII tag `<tag ...>` (respecting quoted attributes), returning the slice after `>`.
fn skip_open_tag<'a>(s: &'a str, tag: &[u8]) -> Option<&'a str> {
    let b = s.as_bytes();
    if b.len() < tag.len() + 2 || b[0] != b'<' || !b[1..1 + tag.len()].eq_ignore_ascii_case(tag) {
        return None;
    }
    if !matches!(b[1 + tag.len()], b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n') {
        return None;
    }
    let mut i = 1 + tag.len();
    let mut q: Option<u8> = None;
    while i < b.len() {
        match (q, b[i]) {
            (None, b'"') | (None, b'\'') => q = Some(b[i]),
            (Some(c), x) if c == x => q = None,
            (None, b'>') => return Some(&s[i + 1..]),
            _ => {}
        }
        i += 1;
    }
    None
}

/// True when `frag` is mdmail's own `html::export` wrapper, optionally wrapped in macOS arboard's
/// `<html><head>…</head><body …>…</body></html>` (or `<!doctype>`, `<meta …>`, comments).
fn is_own_mdmail_copy(frag: &str) -> bool {
    let mut s = frag.trim_start();
    for _ in 0..16 {
        if s.starts_with(crate::rte::html::BODY_WRAPPER) { return true; }
        let b = s.as_bytes();
        if b.starts_with(b"<!--") {
            let Some(end) = find_bytes(&b[4..], b"-->") else { return false; };
            s = s[4 + end + 3..].trim_start();
        } else if b.len() >= 9 && b[..9].eq_ignore_ascii_case(b"<!doctype") {
            let Some(end) = b.iter().position(|&c| c == b'>') else { return false; };
            s = s[end + 1..].trim_start();
        } else if let Some(after) = skip_open_tag(s, b"head") {
            let Some(close) = find_ascii_ci(after.as_bytes(), b"</head") else { return false; };
            let rest = &after[close + 6..];
            let Some(gt) = rest.as_bytes().iter().position(|&c| c == b'>') else { return false; };
            s = rest[gt + 1..].trim_start();
        } else if let Some(after) = skip_open_tag(s, b"html")
            .or_else(|| skip_open_tag(s, b"body"))
            .or_else(|| skip_open_tag(s, b"meta"))
        {
            s = after.trim_start();
        } else {
            break;
        }
    }
    s.starts_with(crate::rte::html::BODY_WRAPPER)
}

// ---------------------------------------------------------------- Public entry point

/// Clean pasted clipboard HTML into simple HTML ready for `html::import`, plus whether the
/// fragment is an Excel/spreadsheet orphan-cells selection.
pub fn clean_for_import(html: &str) -> (String, bool) {
    let (head_bytes, frag_bytes) = extract_cf_html_bytes(html.as_bytes());
    let frag_str = String::from_utf8_lossy(frag_bytes);
    // Copies exported by mdmail itself already use our canonical HTML and must keep their exact
    // colours, sizes, backgrounds and whitespace without external-paste filtering.
    if is_own_mdmail_copy(&frag_str) {
        return (frag_str.into_owned(), false);
    }
    let (frag_html, excel) = match super::orphan_cells(&frag_str) {
        Some(table) => (Cow::Owned(table), true),
        None => (frag_str, false),
    };

    let mut sheet = Stylesheet::default();
    if let Some(head) = head_bytes.filter(|h| h.len() <= MAX_STYLE_HEAD) {
        let head_str = String::from_utf8_lossy(head);
        let (head_nodes, _) = parse_html(&head_str);
        collect_styles(&head_nodes, &mut sheet);
    }

    let (nodes, quirks) = parse_html(&frag_html);
    collect_styles(&nodes, &mut sheet);

    let cleaned = Emitter::new(&nodes, &sheet, quirks == QuirksMode::Quirks, excel).walk();
    (cleaned, excel)
}

/// Safe entry point: runs [`clean_for_import`] inside `catch_unwind` and falls back to the legacy
/// `clipboard_source` path on any unexpected failure so a paste is never lost.
pub fn clean_or_fallback(html: &str) -> (String, bool) {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| clean_for_import(html))) {
        Ok(res) => res,
        Err(_) => super::clipboard_source(html),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rte::html;
    use crate::rte::model::{Align, Block, Kind};

    fn make_cf_html(head: &str, fragment: &str) -> String {
        let prefix = format!("<html>\r\n{head}\r\n<body>\r\n<!--StartFragment-->");
        let suffix = "<!--EndFragment-->\r\n</body>\r\n</html>";
        let hdr = |sh: usize, eh: usize, sf: usize, ef: usize| {
            format!("Version:0.9\r\nStartHTML:{sh:010}\r\nEndHTML:{eh:010}\r\nStartFragment:{sf:010}\r\nEndFragment:{ef:010}\r\n")
        };
        let sh = hdr(0, 0, 0, 0).len();
        let sf = sh + prefix.len();
        let ef = sf + fragment.len();
        let eh = ef + suffix.len();
        format!("{}{prefix}{fragment}{suffix}", hdr(sh, eh, sf, ef))
    }

    fn import_cleaned(input: &str) -> Vec<Block> {
        let (cleaned, _) = clean_for_import(input);
        html::import(&cleaned)
    }

    fn import_legacy(input: &str) -> Vec<Block> {
        let (frag, _) = crate::rte::clipboard_source(input);
        html::import(&frag)
    }

    const WORD_HEAD: &str = r#"<head>
<meta http-equiv=Content-Type content="text/html; charset=utf-8">
<meta name=Generator content="Microsoft Word 16">
<!--[if gte mso 9]><xml>
 <w:WordDocument><w:View>Normal</w:View></w:WordDocument>
</xml><![endif]-->
<style>
<!--
 @font-face { font-family: "Calibri"; }
 @list l0 { mso-list-id: 1001; }
 p.MsoNormal, li.MsoNormal, div.MsoNormal {
   margin: 0cm;
   font-size: 11.0pt;
   font-family: "Calibri", sans-serif;
   color: windowtext;
 }
 p.MsoTitle { font-size: 28.0pt; color: #2F5496; }
 p.MsoHeading2 { font-size: 13.0pt; color: #2F5496; mso-outline-level: 2; }
 span.Accent { color: #C00000; font-weight: bold; }
 span.Muted { color: #222222; background-color: #FFFFFF; }
-->
</style>
</head>"#;

    const WORD_FRAGMENT: &str = r#"<p class=MsoTitle>Project Plan<o:p></o:p></p>
<p class=MsoHeading2>Summary<o:p></o:p></p>
<p class=MsoNormal>Check <span class=Accent>urgent</span> and <span class=Muted>plain</span> <a href="https://example.test/spec"><i>spec</i></a> <span style="font-size:20pt;text-decoration:underline line-through">big</span>.<o:p></o:p></p>
<p class=MsoNormal><o:p>&nbsp;</o:p></p>
<p class=MsoListParagraphCxSpFirst style='mso-list:l0 level1 lfo1'><![if !supportLists]><span style='font-family:Symbol'><span style='mso-list:Ignore'>·<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;&nbsp;&nbsp;</span></span></span><![endif]>Alpha bullet<o:p></o:p></p>
<p class=MsoListParagraphCxSpMiddle style='mso-list:l0 level2 lfo1'><![if !supportLists]><span style='font-family:"Courier New"'><span style='mso-list:Ignore'>o<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;&nbsp;</span></span></span><![endif]>Nested bullet<o:p></o:p></p>
<p class=MsoListParagraphCxSpMiddle style='mso-list:l1 level1 lfo2'><![if !supportLists]><span style='mso-bidi-font-family:Calibri'><span style='mso-list:Ignore'>1.<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;&nbsp;</span></span></span><![endif]>Step one<o:p></o:p></p>
<p class=MsoListParagraphCxSpLast style='mso-list:l1 level2 lfo2'><![if !supportLists]><span style='mso-bidi-font-family:Calibri'><span style='mso-list:Ignore'>a)<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;&nbsp;</span></span></span><![endif]>Substep a<o:p></o:p></p>
<!--[if gte mso 9]><p>Conditional only</p><![endif]-->
<table class=MsoTableGrid>
 <tr><td><p class=MsoNormal>Item<o:p></o:p></p></td><td><p class=MsoNormal>Count<o:p></o:p></p></td></tr>
 <tr><td><p class=MsoNormal>Widgets<o:p></o:p></p></td><td><p class=MsoNormal align=right>42<o:p></o:p></p></td></tr>
</table>"#;

    #[test]
    fn word_cf_html_parses_headings_styles_nested_lists_empty_line_and_table() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let cf = make_cf_html(WORD_HEAD, WORD_FRAGMENT);

        // Old path fails: no real list blocks, raw typed markers stay, and Accent style is lost.
        let legacy = import_legacy(&cf);
        assert!(!legacy.iter().any(|b| b.kind.is_list()), "legacy should not build lists: {legacy:?}");

        let blocks = import_cleaned(&cf);
        // Headings from MsoTitle and MsoHeading2
        assert_eq!(blocks[0].kind, Kind::Heading(1));
        assert_eq!(blocks[0].text(), "Project Plan");
        assert_eq!(blocks[1].kind, Kind::Heading(2));
        assert_eq!(blocks[1].text(), "Summary");

        // Paragraph with stylesheet class Accent (bold + red), ordinary Muted stripped, link, big size
        let p = &blocks[2];
        assert_eq!(p.kind, Kind::Para);
        let urgent = p.runs.iter().find(|r| r.text == "urgent").unwrap();
        assert!(urgent.marks.bold);
        assert_eq!(urgent.marks.color.as_deref(), Some("#c00000"));
        assert_eq!(urgent.marks.size, None, "11pt MsoNormal is ordinary body size");
        let plain = p.runs.iter().find(|r| r.text.contains("plain")).unwrap();
        assert_eq!(plain.marks.color, None, "near-black #222222 must not become a colour mark");
        assert_eq!(plain.marks.highlight, None, "white background must not become a highlight");
        let link = p.runs.iter().find(|r| r.text == "spec").unwrap();
        assert_eq!(link.marks.link.as_deref(), Some("https://example.test/spec"));
        assert!(link.marks.italic);
        let big = p.runs.iter().find(|r| r.text == "big").unwrap();
        assert_eq!(big.marks.size, Some(27)); // 20pt * 4/3 = 26.67 -> 27
        assert!(big.marks.underline && big.marks.strike);

        // <p class=MsoNormal><o:p>&nbsp;</o:p></p> produces exactly one empty paragraph
        assert_eq!(blocks[3].kind, Kind::Para);
        assert!(blocks[3].is_empty());

        // Nested Word mso-list items with typed markers removed
        let lists: Vec<_> = blocks.iter().filter(|b| b.kind.is_list()).map(|b| (&b.kind, b.indent, b.text())).collect();
        assert_eq!(
            lists,
            vec![
                (&Kind::Bullet, 0, "Alpha bullet".into()),
                (&Kind::Bullet, 1, "Nested bullet".into()),
                (&Kind::Ordered, 0, "Step one".into()),
                (&Kind::Ordered, 1, "Substep a".into()),
            ]
        );

        // No conditional comment content, no <xml>, no <o:p>
        let all_text: String = blocks.iter().map(Block::text).collect::<Vec<_>>().join("\n");
        assert!(!all_text.contains("Conditional only"), "{all_text}");
        assert!(!all_text.contains("WordDocument"), "{all_text}");
        assert!(!all_text.contains('·'), "{all_text}");

        // Table cells
        let cells: Vec<_> = blocks.iter().filter(|b| b.kind.is_cell()).collect();
        assert_eq!(cells.iter().map(|c| c.text()).collect::<Vec<_>>(), ["Item", "Count", "Widgets", "42"]);
        assert_eq!(cells[3].align, Align::Right);
    }

    #[test]
    fn google_docs_normal_b_wrapper_and_split_lists_keep_levels() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let docs = r#"<meta charset="utf-8"><b style="font-weight:normal;" id="docs-internal-guid-1234">
          <p><span style="font-size:11pt;color:#000000;background-color:transparent;font-weight:400;">Plain </span>
             <span style="font-size:11pt;color:#000000;font-weight:700;">Bold</span></p>
          <ul style="margin-top:0;margin-bottom:0;">
            <li dir="ltr" style="list-style-type:disc;" aria-level="1"><p><span>Top bullet</span></p></li>
          </ul>
          <ul style="margin-top:0;margin-bottom:0;">
            <li dir="ltr" style="list-style-type:circle;" aria-level="2"><p><span>Sub bullet</span></p></li>
          </ul>
          <ol style="margin-top:0;margin-bottom:0;">
            <li dir="ltr" style="list-style-type:decimal;" aria-level="1"><p><span>Number one</span></p></li>
            <li dir="ltr" style="list-style-type:lower-alpha;" aria-level="2"><p><span>Sub letter</span></p></li>
          </ol>
        </b>"#;
        let blocks = import_cleaned(docs);
        assert_eq!(blocks[0].kind, Kind::Para);
        let plain = blocks[0].runs.iter().find(|r| r.text.contains("Plain")).unwrap();
        assert!(!plain.marks.bold, "b[style=font-weight:normal] must not make everything bold");
        assert_eq!(plain.marks.color, None);
        assert_eq!(plain.marks.size, None);
        let bold = blocks[0].runs.iter().find(|r| r.text == "Bold").unwrap();
        assert!(bold.marks.bold);

        let lists: Vec<_> = blocks[1..].iter().map(|b| (&b.kind, b.indent, b.text())).collect();
        assert_eq!(
            lists,
            vec![
                (&Kind::Bullet, 0, "Top bullet".into()),
                (&Kind::Bullet, 1, "Sub bullet".into()),
                (&Kind::Ordered, 0, "Number one".into()),
                (&Kind::Ordered, 1, "Sub letter".into()),
            ]
        );
    }

    #[test]
    fn word_online_split_lists_with_data_aria_level_and_listid() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let word_online = r#"<b style="font-weight:normal">
          <div class="ListContainerWrapper">
            <ul class="BulletListStyle1">
              <li data-listid="7" data-aria-level="1" data-aria-posinset="1"><p><span>Parent</span></p></li>
            </ul>
          </div>
          <div class="ListContainerWrapper">
            <ul class="BulletListStyle1">
              <li data-listid="7" data-aria-level="2" data-aria-posinset="1"><p><span>Child</span></p></li>
            </ul>
          </div>
          <div class="ListContainerWrapper">
            <ol class="NumberListStyle1">
              <li data-listid="8" data-aria-level="1" data-aria-posinset="1"><p><span>First</span></p></li>
            </ol>
          </div>
        </b>"#;
        let blocks = import_cleaned(word_online);
        let lists: Vec<_> = blocks.iter().map(|b| (&b.kind, b.indent, b.text(), b.runs[0].marks.bold)).collect();
        assert_eq!(
            lists,
            vec![
                (&Kind::Bullet, 0, "Parent".into(), false),
                (&Kind::Bullet, 1, "Child".into(), false),
                (&Kind::Ordered, 0, "First".into(), false),
            ]
        );
    }

    #[test]
    fn chrome_web_copy_strips_computed_defaults_and_hidden_and_ui_elements() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let web = r#"<style>
          .sr-only { display: none; }
          .ghost { visibility: hidden; }
          .brand { color: #1d4ed8; }
        </style>
        <div style="color: rgb(31, 35, 40); background-color: rgb(255, 255, 255); font-size: 16px;">
          <p><span style="color: rgb(33, 37, 41); background-color: rgba(0, 0, 0, 0); font-size: 15px;">Ordinary body</span>
             <span class="brand" style="background-color: #fef08a; font-size: 20px;">Standout</span>
             <span style="display:none">inline hidden</span>
             <span class="sr-only">class hidden</span>
             <span hidden>attr hidden</span>
             <span class="ghost">vis hidden</span></p>
          <p style="display:none">Hidden paragraph</p>
          <script>var x = 1;</script>
          <noscript>Enable JS</noscript>
          <template><p>Template secret</p></template>
          <svg><text>SVG icon</text></svg>
          <button>Click me</button>
          <input value="typed" />
          <p>Line one<br>Line two</p>
          <pre>fn main() {
    let x = 1;
}</pre>
          <p><code>first
second</code></p>
        </div>"#;
        let blocks = import_cleaned(web);
        let all: String = blocks.iter().map(Block::text).collect::<Vec<_>>().join("\n");
        for gone in ["inline hidden", "class hidden", "attr hidden", "vis hidden", "Hidden paragraph",
            "var x", "Enable JS", "Template secret", "SVG icon", "Click me", "typed"] {
            assert!(!all.contains(gone), "should drop {gone:?}: {all}");
        }
        let ord = blocks[0].runs.iter().find(|r| r.text.contains("Ordinary body")).unwrap();
        assert_eq!(ord.marks.color, None);
        assert_eq!(ord.marks.highlight, None);
        assert_eq!(ord.marks.size, None);
        let stand = blocks[0].runs.iter().find(|r| r.text == "Standout").unwrap();
        assert_eq!(stand.marks.color.as_deref(), Some("#1d4ed8"));
        assert_eq!(stand.marks.highlight.as_deref(), Some("#fef08a"));
        assert_eq!(stand.marks.size, Some(20));
        assert_eq!(blocks[1].text(), "Line one\nLine two");
        assert_eq!(blocks[2].kind, Kind::Code);
        assert_eq!(blocks[2].text(), "fn main() {\n    let x = 1;\n}");
        assert_eq!(blocks[3].text(), "first\nsecond");
    }

    #[test]
    fn html5_named_entities_and_broken_nesting() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let sample = "<p>Gr&uuml;&szlig;e &alpha; &rarr; &infin;<b>bold <i>both</b> italic</i><p>Second unclosed";

        // Old path fails on HTML5 named entities (&uuml;, &szlig;, &alpha;, &rarr;, &infin;)
        let legacy = import_legacy(sample);
        assert!(legacy[0].text().contains("&uuml;"), "legacy should leave &uuml; undecoded: {:?}", legacy[0].text());

        let blocks = import_cleaned(sample);
        assert_eq!(blocks.len(), 2);
        assert!(blocks[0].text().starts_with("Grüße α → ∞"), "{}", blocks[0].text());
        let bold = blocks[0].runs.iter().find(|r| r.text == "bold ").unwrap();
        assert!(bold.marks.bold && !bold.marks.italic);
        let both = blocks[0].runs.iter().find(|r| r.text == "both").unwrap();
        assert!(both.marks.bold && both.marks.italic);
        let italic = blocks[0].runs.iter().find(|r| r.text == " italic").unwrap();
        assert!(!italic.marks.bold && italic.marks.italic);
        assert_eq!(blocks[1].text(), "Second unclosed");
    }

    #[test]
    fn css_specificity_inline_over_class_over_tag() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let html = r#"<style>
          p { color: #008000; }
          .warn { color: #e67e22; }
          p.warn { color: #cc0000; }
          #special { color: #6a0dad; }
        </style>
        <p>tag</p>
        <p class="warn">tag-class</p>
        <p class="warn" id="special">id</p>
        <p class="warn" id="special" style="color:#0055ff">inline</p>"#;
        let blocks = import_cleaned(html);
        assert_eq!(blocks[0].runs[0].marks.color.as_deref(), Some("#008000"));
        assert_eq!(blocks[1].runs[0].marks.color.as_deref(), Some("#cc0000"));
        assert_eq!(blocks[2].runs[0].marks.color.as_deref(), Some("#6a0dad"));
        assert_eq!(blocks[3].runs[0].marks.color.as_deref(), Some("#0055ff"));
    }

    #[test]
    fn deeply_nested_100k_tags_do_not_overflow_or_hang() {
        let depth = 100_000;
        for tag in ["div", "b"] {
            let mut huge = String::with_capacity(depth * (tag.len() * 2 + 5) + 8);
            for _ in 0..depth { huge.push('<'); huge.push_str(tag); huge.push('>'); }
            huge.push_str("deep");
            for _ in 0..depth { huge.push_str("</"); huge.push_str(tag); huge.push('>'); }
            let t0 = std::time::Instant::now();
            let (cleaned, excel) = clean_for_import(&huge);
            assert!(!excel);
            assert!(cleaned.contains("deep"), "{tag}: {cleaned}");
            assert!(cleaned.len() < 1024, "emitted HTML stays compact: {}", cleaned.len());
            assert!(t0.elapsed().as_secs() < 5, "{tag}: took {:?}", t0.elapsed());
        }
    }

    #[test]
    fn cf_html_bad_offsets_including_mid_utf8_char_and_oversized_head() {
        // Offsets inside a multi-byte UTF-8 char (without fragment comment markers)
        let body = "<html><body><p>café résumé</p></body></html>";
        let header_stub = "Version:0.9\r\nStartHTML:0000000097\r\nEndHTML:0000000145\r\nStartFragment:0000000116\r\nEndFragment:0000000125\r\n";
        let full = format!("{header_stub}{body}");
        // Point StartFragment right into the continuation byte of 'é' in "café"
        let e_byte = full.find('é').unwrap() + 1;
        assert_eq!(full.as_bytes()[e_byte] & 0xC0, 0x80, "must land mid-UTF-8 char");
        let e_end = full.rfind('é').unwrap() + 1;
        assert_eq!(full.as_bytes()[e_end] & 0xC0, 0x80, "must land mid-UTF-8 char");
        let bad_utf8 = format!(
            "Version:0.9\r\nStartHTML:{:010}\r\nEndHTML:{:010}\r\nStartFragment:{:010}\r\nEndFragment:{:010}\r\n{body}",
            header_stub.len(), full.len(), e_byte, e_end
        );
        let (_, frag) = extract_cf_html_bytes(bad_utf8.as_bytes());
        let frag_str = std::str::from_utf8(frag).expect("snapped to valid UTF-8");
        assert!(frag_str.contains('é'), "{frag_str}");

        // Reversed, negative, and out-of-range offsets must not panic and still recover HTML
        for broken in [
            "Version:0.9\r\nStartHTML:-1\r\nEndHTML:-1\r\nStartFragment:999999\r\nEndFragment:5\r\n<html><body><p>OK</p></body></html>",
            "Version:0.9\r\nStartHTML:5000\r\nEndHTML:2\r\nStartFragment:50\r\nEndFragment:10\r\n<p>OK</p>",
        ] {
            let blocks = import_cleaned(broken);
            assert_eq!(blocks[0].text(), "OK", "{broken}");
        }

        // Over-long head drops its styles instead of rejecting the paste; oversized fragment rejects
        let big_head = format!("<head><style>p {{ color: #ff0000; }} /* {} */</style></head>", "a".repeat(2048));
        let cf = make_cf_html(&big_head, "<p>Kept</p>");
        let prepared = prepare_cf_html(cf.as_bytes(), 1024).expect("over-long head should not lose paste").unwrap();
        assert_eq!(import_cleaned(&prepared)[0].text(), "Kept");
        assert_eq!(import_cleaned(&prepared)[0].runs[0].marks.color, None, "over-long head loses styles");

        let big_frag = make_cf_html("<head></head>", &format!("<p>{}</p>", "x".repeat(2048)));
        assert_eq!(prepare_cf_html(big_frag.as_bytes(), 1024), Err(Oversized));
    }

    #[test]
    fn review_1_light_neutral_text_and_dark_neutral_highlight_dropped_while_colors_stay() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let html = r#"
          <table>
            <tr><th style="background-color:#1f2937;color:#ffffff">Header</th><th style="background-color:#1f2937;color:#e5e7eb">Col</th></tr>
            <tr><td>A</td><td>B</td></tr>
          </table>
          <div style="background-color:#0d1117;color:#e6edf3">Dark page</div>
          <p><span style="background-color:#1e1e1e;color:#d4d4d4">VSCode</span>
             <span style="background-color:#1d4ed8;color:#ffffff">Badge</span>
             <span style="color:#c00000">Red</span>
             <span style="background-color:#fef08a">Yellow</span></p>"#;
        let blocks = import_cleaned(html);
        let hdr = blocks.iter().find(|b| b.text() == "Header").unwrap();
        assert_eq!(hdr.kind.cell_look().and_then(|l| l.bg), Some([0x1f, 0x29, 0x37]), "dark th keeps its background");
        assert_eq!(hdr.runs[0].marks.color.as_deref(), Some("#ffffff"), "white on kept dark th stays readable");
        assert_eq!(hdr.runs[0].marks.highlight, None);
        let dark = blocks.iter().find(|b| b.text() == "Dark page").unwrap();
        assert_eq!(dark.runs[0].marks.color, None, "light neutral on dropped dark div must be dropped");
        assert_eq!(dark.runs[0].marks.highlight, None);
        let p = blocks.last().unwrap();
        let vs = p.runs.iter().find(|r| r.text.contains("VSCode")).unwrap();
        assert_eq!(vs.marks.color, None, "light neutral on dark neutral span drops fg");
        assert_eq!(vs.marks.highlight, None, "light neutral on dark neutral span drops bg");
        let badge = p.runs.iter().find(|r| r.text == "Badge").unwrap();
        assert_eq!(badge.marks.color.as_deref(), Some("#ffffff"));
        assert_eq!(badge.marks.highlight.as_deref(), Some("#1d4ed8"));
        let red = p.runs.iter().find(|r| r.text == "Red").unwrap();
        assert_eq!(red.marks.color.as_deref(), Some("#c00000"));
        let yellow = p.runs.iter().find(|r| r.text == "Yellow").unwrap();
        assert_eq!(yellow.marks.highlight.as_deref(), Some("#fef08a"));
    }

    #[test]
    fn review_2_block_backgrounds_are_not_highlights_while_inline_highlights_stay() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let html = r#"<body style="background-color:#fef08a">
          <div style="background-color:#d0e8ff">Div text</div>
          <p style="background-color:#fef08a">Para text <span style="background-color:#fef08a">Marked</span></p>
          <section style="background-color:#fce7f3"><h2 style="background-color:#e0f2fe">Title</h2></section>
          <ul style="background-color:#dcfce7"><li style="background-color:#fef08a">Item</li></ul>
        </body>"#;
        let blocks = import_cleaned(html);
        for b in &blocks {
            for r in &b.runs {
                if r.text == "Marked" {
                    assert_eq!(r.marks.highlight.as_deref(), Some("#fef08a"));
                } else {
                    assert_eq!(r.marks.highlight, None, "block bg leaked onto {:?}: {:?}", b.kind, r);
                }
            }
        }
    }

    #[test]
    fn review_3_word_numbered_headings_and_non_matching_list_ordinals() {
        let _rich = crate::compose::RichEditorScope::enabled();
        // (a) Numbered heading keeps "1.1 " before heading text
        let heading = r#"<h1 style='mso-list:l0 level1 lfo1'><![if !supportLists]><span style='mso-list:Ignore'>1.1&nbsp;&nbsp;</span><![endif]>Scope<o:p></o:p></h1>"#;
        let hb = import_cleaned(heading);
        assert_eq!(hb[0].kind, Kind::Heading(1));
        assert_eq!(hb[0].text(), "1.1 Scope");

        // (b) Continuation "2." after a paragraph stays a paragraph starting with "2. "
        let continued = r#"
          <p style='mso-list:l0 level1 lfo1'><![if !supportLists]><span style='mso-list:Ignore'>1.&nbsp;</span><![endif]>First</p>
          <p class=MsoNormal>Interlude</p>
          <p style='mso-list:l0 level1 lfo1'><![if !supportLists]><span style='mso-list:Ignore'>2.&nbsp;</span><![endif]>Second</p>"#;
        let cb = import_cleaned(continued);
        assert_eq!(
            cb.iter().map(|b| (&b.kind, b.text())).collect::<Vec<_>>(),
            vec![
                (&Kind::Ordered, "First".into()),
                (&Kind::Para, "Interlude".into()),
                (&Kind::Para, "2. Second".into()),
            ]
        );

        // (b) List starting at 5 stays paragraphs with typed numbers
        let start5 = r#"
          <p style='mso-list:l1 level1 lfo2'><![if !supportLists]><span style='mso-list:Ignore'>5.&nbsp;</span><![endif]>Fifth</p>
          <p style='mso-list:l1 level1 lfo2'><![if !supportLists]><span style='mso-list:Ignore'>6.&nbsp;</span><![endif]>Sixth</p>"#;
        let s5 = import_cleaned(start5);
        assert_eq!(
            s5.iter().map(|b| (&b.kind, b.text())).collect::<Vec<_>>(),
            vec![(&Kind::Para, "5. Fifth".into()), (&Kind::Para, "6. Sixth".into())]
        );

        // (b) Letters and roman numerals at the right ordinal stay list items; shifted ones stay paragraphs
        let roman_and_alpha = r#"
          <p style='mso-list:l2 level1 lfo3'><![if !supportLists]><span style='mso-list:Ignore'>i.&nbsp;</span><![endif]>One</p>
          <p style='mso-list:l2 level1 lfo3'><![if !supportLists]><span style='mso-list:Ignore'>ii.&nbsp;</span><![endif]>Two</p>
          <p style='mso-list:l2 level2 lfo3'><![if !supportLists]><span style='mso-list:Ignore'>a)&nbsp;</span><![endif]>Sub A</p>
          <p style='mso-list:l2 level2 lfo3'><![if !supportLists]><span style='mso-list:Ignore'>b)&nbsp;</span><![endif]>Sub B</p>
          <p style='mso-list:l2 level1 lfo3'><![if !supportLists]><span style='mso-list:Ignore'>iii.&nbsp;</span><![endif]>Three</p>
          <p class=MsoNormal>Break</p>
          <p style='mso-list:l2 level1 lfo3'><![if !supportLists]><span style='mso-list:Ignore'>iv.&nbsp;</span><![endif]>Four</p>"#;
        let ra = import_cleaned(roman_and_alpha);
        assert_eq!(
            ra.iter().map(|b| (&b.kind, b.indent, b.text())).collect::<Vec<_>>(),
            vec![
                (&Kind::Ordered, 0, "One".into()),
                (&Kind::Ordered, 0, "Two".into()),
                (&Kind::Ordered, 1, "Sub A".into()),
                (&Kind::Ordered, 1, "Sub B".into()),
                (&Kind::Ordered, 0, "Three".into()),
                (&Kind::Para, 0, "Break".into()),
                (&Kind::Para, 0, "iv. Four".into()),
            ]
        );
    }

    #[test]
    fn review_4_div_tail_flushes_and_semantic_blocks_separate() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let blocks = import_cleaned("<div>a<p>b</p>tail</div>after");
        assert_eq!(blocks.iter().map(Block::text).collect::<Vec<_>>(), ["a", "b", "tail", "after"]);

        let semantic = "<form><fieldset><legend>Form title</legend><details><summary>More</summary>Body</details></fieldset></form>\
            <hgroup><h2>Head</h2><p>Sub</p></hgroup><menu>Menu text</menu>\
            <table><caption>Quarterly</caption><tr><td>A</td><td>B</td></tr><tr><td>C</td><td>D</td></tr></table>";
        let sb = import_cleaned(semantic);
        let texts: Vec<_> = sb.iter().map(Block::text).collect();
        assert_eq!(texts, ["Form title", "More", "Body", "Head", "Sub", "Menu text", "Quarterly", "A", "B", "C", "D"]);
        let cells: Vec<_> = sb.iter().filter(|b| b.kind.is_cell()).map(Block::text).collect();
        assert_eq!(cells, ["A", "B", "C", "D"]);
    }

    #[test]
    fn review_5_list_item_heading_and_nested_blocks_make_no_empty_bullet() {
        let _rich = crate::compose::RichEditorScope::enabled();
        // Heading inside <li> becomes bold item text, not an empty bullet + separate heading
        let card = import_cleaned("<ul><li><h3>Title</h3>text</li></ul>");
        assert_eq!(card.len(), 1, "{card:?}");
        assert_eq!(card[0].kind, Kind::Bullet);
        assert_eq!(card[0].text(), "Title\ntext");
        assert!(card[0].runs.iter().any(|r| r.text == "Title" && r.marks.bold));
        assert!(card[0].runs.iter().any(|r| r.text.contains("text") && !r.marks.bold));

        // Nested ul/ol/table/pre/blockquote opening in an item with no text yet leave no empty bullet
        for nested in [
            "<ul><li><ul><li>Deep</li></ul></li></ul>",
            "<ul><li><ol><li>One</li></ol></li></ul>",
            "<ul><li><table><tr><td>A</td><td>B</td></tr><tr><td>C</td><td>D</td></tr></table></li></ul>",
            "<ul><li><pre>code</pre></li></ul>",
            "<ul><li><blockquote>quote</blockquote></li></ul>",
        ] {
            let b = import_cleaned(nested);
            assert!(
                !b.iter().any(|x| x.kind.is_list() && x.is_empty()),
                "unexpected empty bullet for {nested}: {b:?}"
            );
        }

        // A genuinely empty <li></li> stays as today
        let empty_li = import_cleaned("<ul><li></li><li>Second</li></ul>");
        assert_eq!(empty_li.len(), 2);
        assert_eq!(empty_li[0].kind, Kind::Bullet);
        assert!(empty_li[0].is_empty());
        assert_eq!(empty_li[1].text(), "Second");
    }

    #[test]
    fn review_6_open_dialog_kept_closed_dialog_skipped() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let blocks = import_cleaned("<p>Before</p><dialog>Closed secret</dialog><dialog open>Open text</dialog>");
        assert_eq!(blocks.iter().map(Block::text).collect::<Vec<_>>(), ["Before", "Open text"]);
    }

    #[test]
    fn review_7_apple_interchange_newline_leaves_no_extra_line() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let trailing = import_cleaned(r#"<p>Hello</p><br class="Apple-interchange-newline">"#);
        assert_eq!(trailing.iter().map(Block::text).collect::<Vec<_>>(), ["Hello"]);

        let inside = import_cleaned(r#"<p>Hello<br class="Apple-interchange-newline"></p>"#);
        assert_eq!(inside.iter().map(Block::text).collect::<Vec<_>>(), ["Hello"]);
    }

    #[test]
    fn review_8_non_ascii_comment_and_hex_color_do_not_panic() {
        let _rich = crate::compose::RichEditorScope::enabled();
        // Call clean_for_import directly (no catch_unwind) so any panic fails the test
        let (cleaned, _) = clean_for_import("<!--[€ x--><p style=\"color:#€€;background-color:#€€ab\">OK</p>");
        let blocks = html::import(&cleaned);
        assert_eq!(blocks.iter().map(Block::text).collect::<Vec<_>>(), ["OK"]);
        assert_eq!(blocks[0].runs[0].marks.color, None);
        assert_eq!(blocks[0].runs[0].marks.highlight, None);
    }

    #[test]
    fn review_9_hostile_unclosed_conditionals_and_many_rules_finish_fast() {
        let _rich = crate::compose::RichEditorScope::enabled();
        // 50k unclosed conditional comments under one parent
        let mut conds = String::with_capacity(50_000 * 22 + 16);
        conds.push_str("<div>");
        for _ in 0..50_000 { conds.push_str("<![if !supportLists]>"); }
        conds.push_str("ok</div>");
        let t0 = std::time::Instant::now();
        let (cleaned, _) = clean_for_import(&conds);
        assert!(t0.elapsed().as_secs() < 5, "unclosed conditionals took {:?}", t0.elapsed());
        assert!(cleaned.contains("ok"));

        // 4,096 rules matching `p` x 50,000 `<p>` elements
        let mut css = String::with_capacity(4096 * 22);
        for _ in 0..4096 { css.push_str("p{color:#c00000;}\n"); }
        let mut doc = String::with_capacity(css.len() + 50_000 * 8 + 64);
        doc.push_str("<style>");
        doc.push_str(&css);
        doc.push_str("</style>");
        for _ in 0..50_000 { doc.push_str("<p>x</p>"); }
        doc.push_str("<p style=\"color:#1d4ed8\">end</p>");
        let t1 = std::time::Instant::now();
        let (cleaned, _) = clean_for_import(&doc);
        assert!(t1.elapsed().as_secs() < 5, "4096 rules x 50k <p> took {:?}", t1.elapsed());
        assert!(cleaned.contains("color:#1d4ed8"), "inline style still works past rule budget");
        assert!(cleaned.ends_with("</p>"));
    }

    #[test]
    fn a_copy_from_a_dark_page_reads_on_a_white_one() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let marks = |html: &str| import_cleaned(html)[0].runs[0].marks.clone();
        let pale = marks("<p><a href='https://example.org/' style='color:#a4cefe'>Pale link</a></p>");
        assert!(pale.link.is_some() && pale.color.is_none(), "{pale:?}");
        assert_eq!(marks("<p><a href='https://example.org/' style='color:#0563c1'>Link</a></p>").color.as_deref(), Some("#0563c1"));
        // a chosen text colour stays, also a light one
        assert_eq!(marks("<p><span style='color:#ffc000'>Gold</span></p>").color.as_deref(), Some("#ffc000"));
        assert_eq!(marks("<p><span style='background-color:#002040'>Dark</span></p>").highlight, None);
        assert_eq!(marks("<p><span style='background-color:#002040;color:#a4cefe'>Both</span></p>").highlight.as_deref(), Some("#002040"));
        assert_eq!(marks("<p><span style='background-color:#00ff00'>Green</span></p>").highlight.as_deref(), Some("#00ff00"));
    }

    #[test]
    fn a_numbered_list_that_goes_on_keeps_its_numbers() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let got = |html: &str| import_cleaned(html).iter().map(|b| (b.kind.clone(), b.indent, b.text())).collect::<Vec<_>>();
        let p = |t: &str| (Kind::Para, 0, t.to_string());
        let o = |i, t: &str| (Kind::Ordered, i, t.to_string());
        // Word's clipboard, as copied: top-level items in <ol start>, the deeper ones as paragraphs
        let sub = |m: &str, t: &str| format!("<p class=MsoNormal style='mso-list:l0 level2 lfo2'><![if !supportLists]><span style='mso-list:Ignore'>{m}<span style='font:7.0pt \"Times New Roman\"'>&nbsp;&nbsp; </span></span><![endif]>{t}</p>");
        let word = format!("<ol style='margin-top:0in' start=1 type=1><li class=MsoNormal style='mso-list:l0 level1 lfo2'>Step one</li>\
            <li class=MsoNormal style='mso-list:l0 level1 lfo2'>Step two</li></ol>{}{}\
            <ol style='margin-top:0in' start=3 type=1><li class=MsoNormal style='mso-list:l0 level1 lfo2'>Step three</li></ol>\
            <p class=MsoNormal>Between.</p>\
            <ol style='margin-top:0in' start=4 type=1><li class=MsoNormal style='mso-list:l0 level1 lfo2'>Step four</li>\
            <li class=MsoNormal style='mso-list:l0 level1 lfo2'>Step five</li></ol>", sub("a)", "Sub a"), sub("b)", "Sub b"));
        assert_eq!(got(&word), [o(0, "Step one"), o(0, "Step two"), o(1, "Sub a"), o(1, "Sub b"), o(0, "Step three"),
            p("Between."), p("4. Step four"), p("5. Step five")]);
        // Google Docs wraps the item's text in a paragraph
        assert_eq!(got("<ol><li><p>One</p></li></ol><p>Text</p><ol start=\"2\"><li><p>Two</p></li></ol>"), [o(0, "One"), p("Text"), p("2. Two")]);
        assert_eq!(got("<ol type=a start=3><li>C</li></ol><ol type=I start=4><li>Four</li></ol>"), [p("c. C"), p("IV. Four")]);
        assert_eq!(got("<ol><li>One</li><li value=7>Seven</li><li>Eight</li></ol>"), [o(0, "One"), p("7. Seven"), p("8. Eight")]);
        // an ordinary nested list stays a list
        assert_eq!(got("<ol><li>One<ol><li>In</li><li>Deeper</li></ol></li><li>Two</li></ol>"), [o(0, "One"), o(1, "In"), o(1, "Deeper"), o(0, "Two")]);
        assert_eq!(got("<ol><li>One<ul><li>Dot</li></ul></li><li>Two</li></ol>").last(), Some(&o(0, "Two")));
    }

    #[test]
    fn review_11_empty_cf_html_returns_none() {
        assert_eq!(prepare_cf_html(b"", 1024), Ok(None));
        assert_eq!(prepare_cf_html(b"\0\0", 1024), Ok(None));
        assert_eq!(prepare_cf_html(b"   \r\n", 1024), Ok(None));
        let empty_frag = make_cf_html("<head><style>p{color:red}</style></head>", "   ");
        assert_eq!(prepare_cf_html(empty_frag.as_bytes(), 1024), Ok(None));
    }

    #[test]
    fn r2_1_word_and_html_lists_in_table_cells_keep_numbers_and_bullets() {
        let _rich = crate::compose::RichEditorScope::enabled();
        // Shortened real Word markup from word-numbered-table.html
        let word_table = r#"<table class=MsoNormalTable>
 <tr><td><p class=MsoNormal>No.</p></td><td><p class=MsoNormal>Item</p></td><td><p class=MsoNormal>Notes</p></td></tr>
 <tr>
  <td><p class=MsoListParagraph style='text-indent:-.25in;mso-list:l2 level1 lfo1'><![if !supportLists]><span><span style='mso-list:Ignore'>1.<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;</span></span></span><![endif]><o:p>&nbsp;</o:p></p></td>
  <td><p class=MsoNormal>Apples</p></td>
  <td><p class=MsoNormal>Fresh</p></td>
 </tr>
 <tr>
  <td><p class=MsoListParagraph style='text-indent:-.25in;mso-list:l2 level1 lfo1'><![if !supportLists]><span><span style='mso-list:Ignore'>2.<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;</span></span></span><![endif]><o:p>&nbsp;</o:p></p></td>
  <td><p class=MsoNormal>Pears</p></td>
  <td>
   <p class=MsoListParagraphCxSpFirst style='text-indent:-.25in;mso-list:l2 level1 lfo1'><![if !supportLists]><span><span style='mso-list:Ignore'>3.<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;</span></span></span><![endif]>First</p>
   <p class=MsoListParagraphCxSpLast style='text-indent:-.25in;mso-list:l2 level1 lfo1'><![if !supportLists]><span><span style='mso-list:Ignore'>4.<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;</span></span></span><![endif]>Second</p>
  </td>
 </tr>
 <tr>
  <td><p class=MsoListParagraph style='text-indent:-.25in;mso-list:l2 level1 lfo1'><![if !supportLists]><span><span style='mso-list:Ignore'>5.<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;</span></span></span><![endif]><o:p>&nbsp;</o:p></p></td>
  <td><p class=MsoNormal>Plums</p></td>
  <td>
   <p class=MsoListParagraphCxSpFirst style='text-indent:-.25in;mso-list:l0 level1 lfo3'><![if !supportLists]><span style='font-family:Symbol'><span style='mso-list:Ignore'>·<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;</span></span></span><![endif]>Dot a</p>
   <p class=MsoListParagraphCxSpLast style='text-indent:-.25in;mso-list:l0 level1 lfo3'><![if !supportLists]><span style='font-family:Symbol'><span style='mso-list:Ignore'>·<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;</span></span></span><![endif]>Dot b</p>
  </td>
 </tr>
</table>"#;
        let compact = word_table.replace('\n', "").replace("  ", "");
        for sample in [word_table, compact.as_str()] {
            let cells: Vec<_> = import_cleaned(sample).into_iter().filter(|b| b.kind.is_cell()).map(|b| b.text()).collect();
            assert_eq!(
                cells,
                ["No.", "Item", "Notes", "1.", "Apples", "Fresh", "2.", "Pears", "3. First\n4. Second", "5.", "Plums", "• Dot a\n• Dot b"]
            );
        }

        // HTML <ol>/<ul> inside table cells (with and without whitespace between tags)
        let html_lists = "<table>\n<tr>\n<td>\n<ol start=\"2\">\n<li>Apples</li>\n<li>Pears</li>\n</ol>\n</td>\n\
            <td>\n<ul>\n<li>Red</li>\n<li style=\"list-style:none\">Plain</li>\n</ul>\n</td>\n</tr>\n\
            <tr><td><ol type=\"a\"><li>Alpha</li><li value=\"4\">Delta</li></ol></td><td>End</td></tr>\n</table>";
        let html_compact = html_lists.replace('\n', "");
        for sample in [html_lists, html_compact.as_str()] {
            let cells: Vec<_> = import_cleaned(sample).into_iter().filter(|b| b.kind.is_cell()).map(|b| b.text()).collect();
            assert_eq!(cells, ["2. Apples\n3. Pears", "• Red\nPlain", "a. Alpha\nd. Delta", "End"]);
        }
    }

    #[test]
    fn r2_2_word_custom_number_markers_stay_paragraphs_with_text() {
        let _rich = crate::compose::RichEditorScope::enabled();
        // Real Word markup from word-clauses.html
        let clauses = r#"
<p class=MsoListParagraphCxSpFirst style='margin-left:.25in;text-indent:-.25in;mso-list:l0 level1 lfo1'><![if !supportLists]><span style='mso-bidi-font-family:Aptos'><span style='mso-list:Ignore'>Article 1.<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;</span></span></span><![endif]>First clause</p>
<p class=MsoListParagraphCxSpMiddle style='margin-left:.25in;text-indent:-.25in;mso-list:l0 level1 lfo1'><![if !supportLists]><span style='mso-bidi-font-family:Aptos'><span style='mso-list:Ignore'>Article 2.<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;</span></span></span><![endif]>Second clause</p>
<p class=MsoListParagraphCxSpMiddle style='text-indent:-.25in;mso-list:l0 level2 lfo1'><![if !supportLists]><span style='mso-bidi-font-family:Aptos'><span style='mso-list:Ignore'>Section 2.1<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;</span></span></span><![endif]>Sub clause</p>
<p class=MsoListParagraphCxSpLast style='margin-left:.25in;text-indent:-.25in;mso-list:l0 level1 lfo1'><![if !supportLists]><span style='mso-bidi-font-family:Aptos'><span style='mso-list:Ignore'>Article 3.<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;</span></span></span><![endif]>Third clause</p>
<p class=MsoListParagraph style='mso-list:l0 level1 lfo1'>No marker follow-up</p>"#;
        let blocks = import_cleaned(clauses);
        assert_eq!(
            blocks.iter().map(|b| (&b.kind, b.text())).collect::<Vec<_>>(),
            vec![
                (&Kind::Para, "Article 1. First clause".into()),
                (&Kind::Para, "Article 2. Second clause".into()),
                (&Kind::Para, "Section 2.1 Sub clause".into()),
                (&Kind::Para, "Article 3. Third clause".into()),
                (&Kind::Para, "No marker follow-up".into()),
            ]
        );

        // Other custom markers: "A.1", "aa)", "Step 1:" must not become bullets
        for (marker, text) in [("A.1", "Appendix"), ("aa)", "Double letter"), ("Step 1:", "Begin")] {
            let html = format!(
                "<p style='mso-list:l5 level1 lfo5'><![if !supportLists]><span style='mso-list:Ignore'>{marker}&nbsp;</span><![endif]>{text}</p>"
            );
            let b = import_cleaned(&html);
            assert_eq!(b[0].kind, Kind::Para, "{marker}");
            assert_eq!(b[0].text(), format!("{marker} {text}"), "{marker}");
        }
    }

    #[test]
    fn r2_3_word_footnotes_complete_comments_and_empty_paras() {
        let _rich = crate::compose::RichEditorScope::enabled();
        // Real Word markup from word-footnote.html
        let footnote = r##"<!--StartFragment-->
<p class=MsoNormal>Text with a note<a style='mso-footnote-id:ftn1' href="#_ftn1" name="_ftnref1" title=""><span class=MsoFootnoteReference><span style='mso-special-character:footnote'><![if !supportFootnotes]><span class=MsoFootnoteReference><span style='font-size:12.0pt'>[1]</span></span><![endif]></span></span></a></p>
<p class=MsoNormal>After the note</p>
<div style='mso-element:footnote-list'><![if !supportFootnotes]><br clear=all>
<hr align=left size=1 width="33%">
<![endif]>
<div style='mso-element:footnote' id=ftn1>
<p class=MsoFootnoteText><a style='mso-footnote-id:ftn1' href="#_ftnref1" name="_ftn1" title=""><span class=MsoFootnoteReference><span style='mso-special-character:footnote'><![if !supportFootnotes]><span class=MsoFootnoteReference><span style='font-size:10.0pt'>[1]</span></span><![endif]></span></span></a> The note text<o:p></o:p></p>
</div>
</div>
<!--EndFragment-->"##;
        let blocks = import_cleaned(footnote);
        let texts: Vec<_> = blocks.iter().map(Block::text).collect();
        assert_eq!(texts[0], "Text with a note[1]");
        assert_eq!(texts[1], "After the note");
        assert_eq!(texts.last().map(String::as_str), Some("[1] The note text"));
        let empty_between = blocks[2..blocks.len() - 1].iter().filter(|b| b.is_empty()).count();
        assert!(empty_between <= 1, "at most one empty line before notes: {texts:?}");

        // Complete self-contained comment `<!--[if supportFields]>…<![endif]-->` does not eat following text
        let complete = "<p><!--[if supportFields]>PAGE<![endif]-->Kept<![if !vml]>Dropped vml<![endif]></p>";
        assert_eq!(import_cleaned(complete).iter().map(Block::text).collect::<Vec<_>>(), ["Kept"]);

        // `!supportEmptyParas` keeps its &nbsp; as an empty line, not as text
        let empty_para = "<p class=MsoNormal>Top</p><p class=MsoNormal><![if !supportEmptyParas]>&nbsp;<![endif]><o:p></o:p></p><p class=MsoNormal>Bottom</p>";
        let eb = import_cleaned(empty_para);
        assert_eq!(eb.len(), 3, "{eb:?}");
        assert!(eb[1].is_empty() && eb[1].text().is_empty(), "{:?}", eb[1]);
    }

    #[test]
    fn r3_list_start_lines_in_headings_and_markers_in_cells() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let lines = |h: &str| import_cleaned(h).iter().map(|b| b.text()).collect::<Vec<_>>();
        // Word Online: every item in its own list, a sub-item going on after a paragraph
        let online = "<ol start=\"1\"><li data-aria-level=\"2\"><p>Download</p></li></ol><p>Wait for it.</p><ol start=\"2\"><li data-aria-level=\"2\"><p>Run</p></li></ol>";
        assert_eq!(lines(online), ["Download", "Wait for it.", "2. Run"]);
        // a deeper item in a flat list still does not take the outer number
        let flat = "<ol start=\"4\"><li aria-level=\"1\">Four</li><li aria-level=\"2\">Sub</li><li aria-level=\"1\">Five</li></ol>";
        let l = lines(flat);
        assert!(l[0] == "4. Four" && l[1] == "Sub" && l[2] == "5. Five", "{l:?}");

        for (html, want) in [
            ("<h3><div>Live</div>Headline</h3>", ["Live", "Headline"]),
            ("<h2>\n<div>01</div>\n<span>Overview</span>\n</h2>", ["01", "Overview"]),
            ("<h2><div>A</div><div>B</div></h2>", ["A", "B"]),
            ("<h2><div><p>A</p></div>B</h2>", ["A", "B"]),
        ] {
            let b = import_cleaned(html);
            assert_eq!(b.iter().map(|b| b.text()).collect::<Vec<_>>(), want, "{html}");
            assert!(b.iter().all(|b| matches!(b.kind, Kind::Heading(_))), "{html}: {b:?}");
        }

        let id = "<table><tr><td><h2 style='mso-list:l1 level2 lfo3'><![if !supportLists]><span style='mso-list:Ignore'>1.1<span>&nbsp;&nbsp;</span></span><![endif]><o:p>&nbsp;</o:p></h2></td><td>Scope</td></tr></table>";
        let c = lines(id);
        assert_eq!(c.iter().map(|c| c.trim()).collect::<Vec<_>>(), ["1.1", "Scope"]);
        let plain = "<table><tr><td><ol style='list-style:none'><li>1.1 Scope</li></ol></td><td><ul style='list-style-type:none'><li>Menu</li><li style='list-style-type:disc'>Dot</li></ul></td></tr></table>";
        assert_eq!(lines(plain), ["1.1 Scope", "Menu\n• Dot"]);
    }

    #[test]
    fn word_fillers_are_not_content_and_a_heading_number_has_its_colour() {
        let _rich = crate::compose::RichEditorScope::enabled();
        // as Word writes a line break at the end of a paragraph
        let broken = "<p class=MsoNormal>Trailing break<br style='mso-special-character:line-break'> <![if !supportLineBreakNewLine]><br style='mso-special-character:line-break'> <![endif]></p><p class=MsoNormal>Next</p>";
        let b = import_cleaned(broken);
        assert_eq!(b.iter().map(|b| b.text().trim_end().to_string()).collect::<Vec<_>>(), ["Trailing break", "Next"]);
        assert_eq!(b[0].text().matches('\n').count(), 1, "{:?}", b[0].text());
        let uneven = "<table><tr><td>A</td><td>B</td></tr><tr><td>C</td><td>D</td></tr><![if !supportMisalignedColumns]><tr height=0><td width=90></td><td width=90></td></tr><![endif]></table>";
        assert_eq!(import_cleaned(uneven).iter().filter(|b| b.kind.is_cell()).count(), 4);
        let heading = "<h1 style='color:#2F5496;mso-list:l0 level1 lfo1'><![if !supportLists]><span style='mso-list:Ignore'>1<span>&nbsp;&nbsp;</span></span><![endif]>Overview</h1>";
        let h = import_cleaned(heading);
        assert_eq!((h[0].text().as_str(), h[0].runs.len()), ("1 Overview", 1), "{h:?}");
        assert_eq!(h[0].runs[0].marks.color.as_deref(), Some("#2f5496"));
    }

    #[test]
    fn r2_4_dark_block_or_cell_background_drops_pale_tokens_but_light_inside_ends_it() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let vscode = r#"<div style="color:#d4d4d4;background-color:#1e1e1e;white-space:pre"><div><span style="color:#9cdcfe">name</span> <span style="color:#dcdcaa">call</span> <span style="color:#c00000">err</span></div></div>"#;
        let vb = import_cleaned(vscode);
        let name = vb[0].runs.iter().find(|r| r.text.contains("name")).unwrap();
        let call = vb[0].runs.iter().find(|r| r.text.contains("call")).unwrap();
        let err = vb[0].runs.iter().find(|r| r.text.contains("err")).unwrap();
        assert_eq!(name.marks.color, None, "pale #9cdcfe on dropped dark #1e1e1e must drop");
        assert_eq!(call.marks.color, None, "pale #dcdcaa on dropped dark #1e1e1e must drop");
        assert_eq!(err.marks.color.as_deref(), Some("#c00000"), "high-contrast red stays");

        // Dark Word table cell (#1F3864 from word-doc.html) drops pale text; light block inside ends it
        let nested = r#"<div style="background-color:#1e1e1e"><div style="background-color:#ffffff"><span style="color:#ffc000">Gold</span></div></div>
            <table><tr><td style="background:#1F3864"><p><span style="color:#9cdcfe">Pale</span></p></td><td style="background:#D9E2F3"><p><span style="color:#ffc000">GoldCell</span></p></td></tr>
            <tr><td>A</td><td>B</td></tr></table>"#;
        let nb = import_cleaned(nested);
        assert_eq!(nb[0].runs[0].marks.color.as_deref(), Some("#ffc000"), "light inner block restores gold");
        let pale_cell = nb.iter().find(|b| b.text() == "Pale").unwrap();
        assert_eq!(pale_cell.kind.cell_look().and_then(|l| l.bg), Some([0x1f, 0x38, 0x64]), "dark cell keeps its bg");
        assert_eq!(pale_cell.runs[0].marks.color.as_deref(), Some("#9cdcfe"), "pale text on kept dark #1F3864 cell stays");
        let gold_cell = nb.iter().find(|b| b.text() == "GoldCell").unwrap();
        assert_eq!(gold_cell.runs[0].marks.color.as_deref(), Some("#ffc000"), "gold on light #D9E2F3 cell stays");
    }

    #[test]
    fn r2_5_pre_and_blockquote_in_table_cell_keep_whitespace_and_own_lines() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let html = "<table><tr>\
            <td>Run:<pre>cargo</pre>then</td>\
            <td>Run:<pre>\n  indented\n  line 2\n</pre>then</td>\
            </tr><tr>\
            <td><pre>\n  only\n  code\n</pre></td>\
            <td>Before<blockquote>Quoted</blockquote>After</td>\
            </tr></table>";
        let cells: Vec<_> = import_cleaned(html).into_iter().filter(|b| b.kind.is_cell()).map(|b| b.text()).collect();
        assert_eq!(
            cells,
            [
                "Run:\ncargo\nthen",
                "Run:\n  indented\n  line 2\nthen",
                "  only\n  code",
                "Before\nQuoted\nAfter",
            ]
        );
    }

    #[test]
    fn r2_6_loose_lists_have_no_leading_empty_line_and_discard_empty_wrapper_li() {
        let _rich = crate::compose::RichEditorScope::enabled();
        // Loose markdown list with newlines between <li> and <p>/<div>/<h3>/<ul>/<pre>/<table>
        let loose_p = "<ul>\n<li>\n<p>One</p>\n</li>\n<li>\n<p>Two</p>\n<p>Two b</p>\n</li>\n</ul>";
        let compact_p = loose_p.replace('\n', "");
        for sample in [loose_p, compact_p.as_str()] {
            let b = import_cleaned(sample);
            assert_eq!(b.iter().map(|x| (&x.kind, x.text())).collect::<Vec<_>>(),
                vec![(&Kind::Bullet, "One".into()), (&Kind::Bullet, "Two\nTwo b".into())]);
        }

        let loose_div_h = "<ul>\n<li>\n<div>Div item</div>\n</li>\n<li>\n<h3>Head</h3>\n<p>Body</p>\n</li>\n</ul>";
        let bh = import_cleaned(loose_div_h);
        assert_eq!(bh.iter().map(|x| (&x.kind, x.text())).collect::<Vec<_>>(),
            vec![(&Kind::Bullet, "Div item".into()), (&Kind::Bullet, "Head\nBody".into())]);
        assert!(bh[1].runs.iter().any(|r| r.text == "Head" && r.marks.bold));

        for wrapped in [
            "<ul>\n<li>\n<ul>\n<li>Deep</li>\n</ul>\n</li>\n</ul>",
            "<ul>\n<li>\n<pre>code</pre>\n</li>\n</ul>",
            "<ul>\n<li>\n<table>\n<tr><td>A</td><td>B</td></tr>\n<tr><td>C</td><td>D</td></tr>\n</table>\n</li>\n</ul>",
        ] {
            let b = import_cleaned(wrapped);
            assert!(!b.iter().any(|x| x.kind.is_list() && x.is_empty()), "empty bullet in {wrapped}: {b:?}");
        }

        // Really empty <li></li> still stays
        let empty = import_cleaned("<ul>\n<li></li>\n<li>Next</li>\n</ul>");
        assert_eq!(empty.len(), 2);
        assert!(empty[0].kind == Kind::Bullet && empty[0].is_empty());
        assert_eq!(empty[1].text(), "Next");
    }

    #[test]
    fn r2_7_macos_wrapped_own_copy_recognised() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let own = format!("{}<p><span style=\"color:#222222;font-size:15px;\">Mine</span></p></div>", crate::rte::html::BODY_WRAPPER);
        for wrapped in [
            format!("<html><head><meta charset=\"utf-8\"></head><body>{own}</body></html>"),
            format!("<!DOCTYPE html>\n<html>\n<head><title>t</title></head>\n<body class=\"c\">\n{own}\n</body>\n</html>"),
            format!("<meta charset=\"utf-8\">{own}"),
        ] {
            let b = import_cleaned(&wrapped);
            assert_eq!(b[0].runs[0].marks.color.as_deref(), Some("#222222"), "{wrapped}");
            assert_eq!(b[0].runs[0].marks.size, Some(15), "{wrapped}");
        }
    }

    #[test]
    fn r2_8_hr_ends_the_line() {
        let _rich = crate::compose::RichEditorScope::enabled();
        for sample in ["Regards<hr>From: X", "Regards\n<hr>\nFrom: X"] {
            let b = import_cleaned(sample);
            assert_eq!(b.iter().map(Block::text).collect::<Vec<_>>(), ["Regards", "From: X"]);
        }
    }

    #[test]
    fn r2_9_button_text_kept_in_headings_and_summary_but_dropped_elsewhere() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let faq = "<h3><button type=\"button\">How does it work?<svg><text>icon</text></svg></button></h3>\
            <details><summary><button>Shipping</button></summary><p>Two days</p></details>\
            <p>Body<button>Copy</button></p>";
        let spaced = "<h3>\n <button type=\"button\">How does it work?<svg><text>icon</text></svg></button>\n</h3>\n\
            <details>\n <summary>\n  <button>Shipping</button>\n </summary>\n <p>Two days</p>\n</details>\n\
            <p>Body<button>Copy</button></p>";
        for sample in [faq, spaced] {
            let b = import_cleaned(sample);
            assert_eq!(
                b.iter().map(|x| (&x.kind, x.text())).collect::<Vec<_>>(),
                vec![
                    (&Kind::Heading(3), "How does it work?".into()),
                    (&Kind::Para, "Shipping".into()),
                    (&Kind::Para, "Two days".into()),
                    (&Kind::Para, "Body".into()),
                ]
            );
        }
    }

    #[test]
    fn r2_10_block_inside_empty_heading_keeps_heading() {
        let _rich = crate::compose::RichEditorScope::enabled();
        for sample in [
            "<h2><div>Title</div></h2>",
            "<h2>\n  <div>Title</div>\n</h2>",
            "<h2><div><span>Title</span></div></h2>",
            "<h2><p>Title</p></h2>",
        ] {
            let b = import_cleaned(sample);
            assert_eq!(b.len(), 1, "{sample}: {b:?}");
            assert_eq!(b[0].kind, Kind::Heading(2), "{sample}");
            assert_eq!(b[0].text(), "Title", "{sample}");
        }
    }

    #[test]
    fn a_table_mdmail_sent_keeps_its_column_widths_when_copied_from_the_reader_and_pasted() {
        let cell = "border:1px solid #d4d4d8;padding:6px 10px;vertical-align:top";
        for colgroup in ["", r#"<colgroup><col width="120" style="width:120px"><col width="180" style="width:180px"></colgroup>"#] {
            let frag = format!(r#"<table width="300" style="border-collapse:collapse;width:300px">{colgroup}<tr><td width="120" style="width:100px;{cell}">A</td><td width="180" style="width:160px;{cell}">B</td></tr><tr><td style="{cell}">C</td><td style="{cell}">D</td></tr></table>"#);
            let (cleaned, _) = clean_for_import(&make_cf_html("", &frag));
            let blocks = html::import(&cleaned);
            assert_eq!(blocks.iter().map(|b| b.kind.cell_width()).collect::<Vec<_>>(), [120, 180, 120, 180], "{colgroup:?}\n{cleaned}");
        }
    }

    #[test]
    fn excel_class_styles_widths_borders_named_colors_and_gridlines() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let head = r#"<head><style><!--table {mso-displayed-decimal-separator:"\.";}
        td { color: black; font-size: 11.0pt; font-weight: 400; border: none; }
        .xl65 { background: #4472C4; color: white; font-weight: 700; font-style: italic; font-size: 16pt; border-bottom: 1.5pt solid rgb(0 0 0); text-align: center; }
        .xl66 { background-color: yellow; color: crimson; border: .5pt solid cornflowerblue; border-left: none; }
        .xl67 { border-top: 2pt solid rgb(0 128 0); border-bottom: 6px solid navy; position: fixed; }
        --></style></head>"#;
        let frag = r#"<col width=120 style='width:90pt'>
        <col width=64 span=2 style='width:48pt'>
        <tr><td class=xl65>Item</td><td class=xl65>Qty</td><td class=xl65>Total</td></tr>
        <tr><td class=xl66>Apples</td><td class=xl67 align=right>3</td><td>Plain</td></tr>"#;
        let cf = make_cf_html(head, frag);
        let (cleaned, excel) = clean_for_import(&cf);
        assert!(excel);
        assert!(!cleaned.contains("position:fixed") && !cleaned.contains("xl65"), "{cleaned}");
        let b = html::import(&cleaned);
        assert_eq!(b.len(), 6);
        // <col> widths with span=2 apply to every row
        assert_eq!(b.iter().map(|x| x.kind.cell_width()).collect::<Vec<_>>(), [120, 64, 64, 120, 64, 64]);
        // .xl65 header cell
        let l0 = b[0].kind.cell_look().expect("xl65 look");
        assert_eq!(l0.bg, Some([0x44, 0x72, 0xc4]));
        assert_eq!(l0.color, Some([255, 255, 255]));
        assert!(l0.bold && l0.italic && l0.size == Some(21));
        assert_eq!(b[0].align, Align::Center);
        assert_eq!(l0.borders, Some([None, None, Some(Border { width: 2, color: [0, 0, 0] }), None]));
        assert!(b[0].runs[0].marks.bold && b[0].runs[0].marks.italic);
        assert_eq!(b[0].runs[0].marks.color.as_deref(), Some("#ffffff"));
        assert_eq!(b[0].runs[0].marks.size, Some(21));
        // .xl66 named colours + .5pt->1px + border-left:none
        let l3 = b[3].kind.cell_look().expect("xl66 look");
        assert_eq!(l3.bg, Some([255, 255, 0]));
        assert_eq!(l3.color, Some([0xdc, 0x14, 0x3c]));
        let cb = Some(Border { width: 1, color: [0x64, 0x95, 0xed] });
        assert_eq!(l3.borders, Some([cb, cb, cb, None]));
        // .xl67 clamped 6px->3px + rgb(0 128 0)
        let l4 = b[4].kind.cell_look().expect("xl67 look");
        assert_eq!(l4.borders, Some([
            Some(Border { width: 3, color: [0, 128, 0] }),
            None,
            Some(Border { width: 3, color: [0, 0, 128] }),
            None,
        ]));
        assert_eq!(b[4].align, Align::Right);
        // Plain Excel cell: gridlines are NOT borders, body black & 11pt are not a look
        let l5 = b[5].kind.cell_look().expect("borderless Excel cell");
        assert_eq!(l5.borders, Some([None; 4]));
        assert_eq!(l5.bg, None);
        assert_eq!(l5.color, None);
        assert_eq!(l5.size, None);
        assert!(b[5].runs[0].marks.is_plain());
    }

    #[test]
    fn word_and_web_tables_keep_cell_looks_and_drop_plain_defaults() {
        let _rich = crate::compose::RichEditorScope::enabled();
        // Word-shaped table with cell widths, colspan=2 row, dark navy header and light blue zebra row
        let word = r#"<table class=MsoTableGrid style="border-collapse:collapse;border:none">
        <tr>
          <td width=160 style="width:120pt;border:solid windowtext 1.0pt;background:#1F3864"><p><b><span style="color:white">Item</span></b></p></td>
          <td width=90 style="width:67.5pt;border:solid windowtext 1.0pt;border-left:none;background:#1F3864"><p><b><span style="color:white">Qty</span></b></p></td>
        </tr>
        <tr>
          <td width=160 style="width:120pt;border:solid windowtext 1.0pt;border-top:none;background:#D9E2F3"><p><span style="color:black">Pears</span></p></td>
          <td width=90 style="width:67.5pt;border-top:none;border-left:none;border-bottom:solid windowtext 1.0pt;border-right:solid windowtext 1.0pt;background:#D9E2F3"><p>5</p></td>
        </tr>
        <tr><td width=250 colspan=2 style="width:187.5pt;border:solid windowtext 1.0pt;border-top:none"><p>Total</p></td></tr>
        </table>"#;
        let wb = import_cleaned(word);
        assert_eq!(wb[0].kind.cell_width(), 160);
        assert_eq!(wb[1].kind.cell_width(), 90);
        assert_eq!(wb[0].kind.cell_look().and_then(|l| l.bg), Some([0x1f, 0x38, 0x64]));
        assert_eq!(wb[0].runs[0].marks.color.as_deref(), Some("#ffffff"));
        let blk = Some(Border { width: 1, color: [0, 0, 0] });
        assert_eq!(wb[1].kind.cell_look().and_then(|l| l.borders), Some([blk, blk, blk, None]));
        assert_eq!(wb[2].kind.cell_look().and_then(|l| l.bg), Some([0xd9, 0xe2, 0xf3]));
        assert_eq!(wb[2].runs[0].marks.color, None, "ordinary black text is not a look");

        // Web page table: white / transparent backgrounds and ordinary dark text are NOT a look
        let web = r#"<table>
        <tr style="background-color:#ffffff;color:#111111"><td style="background:transparent">Plain</td><td>Normal</td></tr>
        <tr style="background-color:#eef2ff"><td>Striped</td><td>Row</td></tr>
        </table>"#;
        let pb = import_cleaned(web);
        assert_eq!(pb[0].kind.cell_look(), None);
        assert_eq!(pb[1].kind.cell_look(), None);
        assert_eq!(pb[2].kind.cell_look().and_then(|l| l.bg), Some([0xee, 0xf2, 0xff]));
        assert_eq!(pb[3].kind.cell_look().and_then(|l| l.bg), Some([0xee, 0xf2, 0xff]));
    }

    #[test]
    fn two_thousand_row_excel_paste_stays_fast() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let cols = 50usize;
        let head = "<head><style><!--td{border:none;}.xl65{background:#4472C4;color:white;font-weight:700;}.xl66{border-bottom:.5pt solid #d9d9d9;}--></style></head>";
        let paste = |rows: usize| {
            let mut frag = String::with_capacity(rows * cols * 24 + 2048);
            frag.push_str("<col width=80 span=50>");
            for r in 0..rows {
                frag.push_str("<tr>");
                let cls = if r == 0 { " class=xl65" } else { " class=xl66" };
                for c in 0..cols {
                    frag.push_str("<td");
                    frag.push_str(cls);
                    frag.push('>');
                    frag.push_str(if c == 0 { "A" } else { "1" });
                    frag.push_str("</td>");
                }
                frag.push_str("</tr>");
            }
            let cf = make_cf_html(head, &frag);
            let t0 = std::time::Instant::now();
            let (cleaned, excel) = clean_for_import(&cf);
            let blocks = html::import(&cleaned);
            (t0.elapsed(), excel, blocks)
        };
        // time grows with the size, not faster: ten times the rows may take ten times as long, with
        // room for noise, but not a hundred times (a fixed limit fails on slow shared CI machines)
        let small = (0..2).map(|_| paste(200).0).min().unwrap();
        let (big, excel, blocks) = paste(2000);
        assert!(excel);
        assert_eq!(blocks.len(), 2000 * cols);
        assert_eq!(blocks[0].kind.cell_width(), 80);
        assert_eq!(blocks[0].kind.cell_look().and_then(|l| l.bg), Some([0x44, 0x72, 0xc4]));
        assert_eq!(blocks[cols].kind.cell_look().and_then(|l| l.borders), Some([None, None, Some(Border { width: 1, color: [0xd9, 0xd9, 0xd9] }), None]));
        assert!(big < small * 30 + std::time::Duration::from_millis(500), "2000 rows took {big:?}, 200 rows {small:?}");
        assert!(big.as_secs() < 60, "2000x50 Excel paste took {big:?}");
    }

    #[test]
    fn github_dark_mode_table_drops_row_bg_and_pale_text() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let gh = r#"<table style="background-color:#0d1117;color:#f0f6fc">
            <thead><tr style="background-color:#0d1117;color:#e6edf3"><th>Name</th><th>Status</th></tr></thead>
            <tbody>
                <tr style="background-color:#151b23;color:#f0f6fc"><td>Alpha</td><td><span style="color:#f0f6fc">OK</span></td></tr>
                <tr style="background-color:rgb(13, 17, 23);color:#f0f6fc"><td>Beta</td><td><span style="color:#9cdcfe">Info</span></td></tr>
                <tr style="background-color:#1F3864;color:#ffffff"><td>Navy</td><td>Kept</td></tr>
            </tbody>
        </table>"#;
        let blocks = import_cleaned(gh);
        for text in ["Name", "Status", "Alpha", "OK", "Beta", "Info"] {
            let cell = blocks.iter().find(|b| b.text() == text).unwrap();
            assert_eq!(cell.kind.cell_look().and_then(|l| l.bg), None, "{text} should drop dark-neutral tr/table bg");
            assert_eq!(cell.runs[0].marks.color, None, "{text} should drop pale text on dropped dark-neutral tr bg");
        }
        // Non-neutral navy row (e.g. Word-style accent) still keeps its background and white text
        let navy = blocks.iter().find(|b| b.text() == "Navy").unwrap();
        assert_eq!(navy.kind.cell_look().and_then(|l| l.bg), Some([0x1f, 0x38, 0x64]));
        assert_eq!(navy.runs[0].marks.color.as_deref(), Some("#ffffff"));
    }

    #[test]
    fn col_span_cap_limits_emitted_cols_to_512_per_table() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let many_cols = "<col width=80 span=256>".repeat(20);
        let html = format!(
            "<table>{many_cols}<tr><td>A</td><td>B</td></tr><tr><td>C</td><td>D</td></tr></table>\
             <table><col width=120><col width=90><tr><td>E</td><td>F</td></tr><tr><td>G</td><td>H</td></tr></table>"
        );
        let (cleaned, _) = clean_for_import(&html);
        // First table caps at 512 <col> tags; second table resets its counter and keeps both columns
        assert_eq!(cleaned.matches("<col ").count(), 514, "{}", cleaned.matches("<col ").count());
        let blocks = html::import(&cleaned);
        let e = blocks.iter().find(|b| b.text() == "E").unwrap();
        let f = blocks.iter().find(|b| b.text() == "F").unwrap();
        assert_eq!((e.kind.cell_width(), f.kind.cell_width()), (120, 90));
    }
}
