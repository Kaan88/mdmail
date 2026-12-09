//! Row-level RichView geometry and the transcript layout cache.
use super::*;
use mdshared_ui::gfx::Brush;
use mdshared_ui::seltext::rich::{self, Flow, Piece, Scroller};
use parley::Layout;
use std::{collections::BTreeMap, rc::Rc};

pub(super) const TIMER: &str = "mdmail.assistant.rich";
const CACHE_BUDGET: usize = 1 << 20;
const ENTRY_COST: usize = 1024;

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct LayoutKey {
    row: u64,
    piece: u64,
    width: u32,
    revision: u64,
    scale: u32,
}

impl LayoutKey {
    pub(super) fn new(row: u64, piece: u64, width: Option<f32>, scale: f32, revision: u64) -> Self {
        Self { row, piece, width: width.map_or(0, f32::to_bits), revision, scale: scale.to_bits() }
    }
}

type LayoutsByKey = BTreeMap<LayoutKey, (Rc<Layout<Brush>>, usize)>;

#[derive(Default)]
pub(super) struct Layouts {
    recent: LayoutsByKey,
    older: LayoutsByKey,
    bytes: usize,
    #[cfg(test)]
    shapes: usize,
}

impl Layouts {
    #[cfg(test)]
    pub(super) fn shapes(&self) -> usize { self.shapes }

    pub(super) fn get(&mut self, key: LayoutKey, len: usize, shape: impl FnOnce() -> Layout<Brush>) -> Rc<Layout<Brush>> {
        if let Some((layout, _)) = self.recent.get(&key) { return layout.clone(); }
        let min = LayoutKey { revision: 0, scale: 0, ..key };
        let max = LayoutKey { revision: u64::MAX, scale: u32::MAX, ..key };
        let stale = |generation: &mut LayoutsByKey| -> usize {
            let keys: Vec<_> = generation.range(min..=max).map(|(k, _)| *k)
                .filter(|k| k.revision != key.revision).collect();
            keys.into_iter().filter_map(|k| generation.remove(&k)).map(|(_, cost)| cost).sum()
        };
        self.bytes -= stale(&mut self.recent);
        stale(&mut self.older);
        let (layout, cost) = self.older.remove(&key).unwrap_or_else(|| {
            #[cfg(test)]
            { self.shapes += 1; }
            (Rc::new(shape()), len.saturating_add(ENTRY_COST))
        });
        if cost > CACHE_BUDGET { return layout; }
        if self.bytes + cost > CACHE_BUDGET {
            self.older = std::mem::take(&mut self.recent);
            self.bytes = 0;
        }
        self.bytes += cost;
        self.recent.insert(key, (layout.clone(), cost));
        layout
    }

    pub(super) fn forget(&mut self, row: u64) {
        self.recent.retain(|key, _| key.row != row);
        self.older.retain(|key, _| key.row != row);
        self.bytes = self.recent.values().map(|(_, cost)| cost).sum();
    }
}

pub(super) struct RowFlow<'a> {
    pub pieces: Vec<Piece<'a>>,
    scrollers: Vec<Scroller>,
    pub texts: Vec<(&'a render::Text, Option<u64>)>,
}

impl<'a> RowFlow<'a> {
    pub fn new(items: &'a [render::Item], x: f32, y: f32) -> Self {
        let mut row = Self { pieces: Vec::new(), scrollers: Vec::new(), texts: Vec::new() };
        row.append(items, x, y, None);
        row
    }

    fn append(&mut self, items: &'a [render::Item], x: f32, y: f32, scroll: Option<u64>) {
        for item in items {
            let rect = Rect::new(x + item.rect.x, y + item.rect.y, item.rect.w, item.rect.h);
            match &item.shape {
                render::Shape::Text(text) => {
                    let (Some(key), Some(layout)) = (text.key, text.layout.as_deref()) else { continue; };
                    let mut piece = Piece::text(key, rect, layout, &text.text).links(&text.spans);
                    if let Some(id) = scroll { piece = piece.in_scroller(id); }
                    self.pieces.push(piece);
                    self.texts.push((text, scroll));
                }
                render::Shape::Scroll { children, extent, key: Some(id), .. } => {
                    self.scrollers.push(Scroller::across(*id, rect, *extent));
                    self.append(children, 0.0, 0.0, Some(*id));
                }
                _ => {}
            }
        }
    }

    pub fn flow(&self, scale: f32) -> Flow<'_> {
        Flow::new(scale, &self.pieces).scrollers(&self.scrollers)
    }

    pub fn link(&self, target: rich::Target) -> Option<(&'a str, &'a str)> {
        let rich::Target::Link { piece, id } = target else { return None; };
        let text = self.texts.iter().find_map(|(text, _)| (text.key == Some(piece)).then_some(*text))?;
        let (range, href) = text.links.get(usize::try_from(id).ok()?)?;
        Some((text.text.get(range.clone())?, href))
    }

    pub fn presented_href(&self, target: rich::Target, expected: &str) -> Option<&'a str> {
        self.link(target).map(|(_, href)| href).filter(|href| *href == expected && safe_link(href))
    }
}

pub(super) fn safe_link(href: &str) -> bool {
    reqwest::Url::parse(href).is_ok_and(|url| match url.scheme() {
        "http" | "https" => url.has_host(),
        "mailto" => crate::mailto::parse(href).is_some(),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_budget_charges_empty_pieces_and_discards_old_revisions_at_each_width() {
        let mut layouts = Layouts::default();
        let first = layouts.get(LayoutKey::new(1, 0, Some(35.0), 1.0, 0), 0, Layout::new);
        let weak = Rc::downgrade(&first);
        drop(first);
        for id in 1..5000 {
            layouts.get(LayoutKey::new(1, id, Some(35.0), 1.0, 0), 0, Layout::new);
        }
        assert!(weak.upgrade().is_none());
        assert!(layouts.recent.len() + layouts.older.len() <= 2 * CACHE_BUDGET / ENTRY_COST);
        for rev in 1..2000 {
            layouts.get(LayoutKey::new(2, 0, Some(35.0), 1.0, rev), 0, Layout::new);
            layouts.get(LayoutKey::new(2, 0, Some(42.0), 1.5, rev), 0, Layout::new);
        }
        let by_row = layouts.recent.keys().chain(layouts.older.keys()).filter(|k| k.row == 2).collect::<Vec<_>>();
        assert_eq!(by_row.len(), 2);
        assert!(by_row.iter().all(|k| k.revision == 1999));
    }

    #[test]
    fn allowed_links_use_the_reader_destinations_and_malformed_ones_are_filtered() {
        use crate::ui::webview::{self, LinkAct};
        for href in ["https://example.test/a", "http://example.test/", "mailto:person@example.test"] {
            assert!(safe_link(href), "{href}");
            assert!(matches!(webview::link_action(href, false), LinkAct::Browser(_) | LinkAct::Compose(_)));
            assert!(matches!(webview::link_action(href, true), LinkAct::Refuse));
        }
        for href in ["http://", "https://%", "javascript:alert(1)", "file:///etc/passwd", "feed://example.test", "https://host:bad/"] {
            assert!(!safe_link(href), "{href}");
        }
    }
}
