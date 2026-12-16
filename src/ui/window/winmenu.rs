//! The window's one open menu: a plain menu, or a cascade whose rows open submenus at their
//! side (toolkit `submenu::Cascade`, rich rows at every level: K-e, #183). The message menu's
//! Tag row and a tag's Colour row open their lists beside them this way, where the menu used to
//! be swapped for a second one in the same place.
//!
//! Reading the menu (`Deref`) gives the menu that has the keys: the plain menu, or the
//! cascade's focused level. The Tag submenu keeps its filters and multi-check actions at that
//! level. [`WinMenu::root`] is the first level.

use super::reading::Pick;
use mdshared_ui::gfx::{Painter, Rect};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::menu::{Item, Look, Menu};
use mdshared_ui::popup::PointerOutcome;
use mdshared_ui::submenu::{Cascade, FolderPicker, MarkedNode, Outcome};
use mdshared_ui::theme::Palette;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::time::Instant;

/// The host timer of a cascade's hover delay (a submenu opens or closes when the pointer rests).
pub(super) const TIMER: &str = "mdmail.menu.cascade";

pub(super) enum WinMenu {
    Flat(Box<Menu<Pick>>),
    Tree(Box<Cascade<Pick>>, TreeState),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PickerOwner { Reader, Other }

pub(super) struct TreeState {
    pub generation: Arc<()>,
    pub copy_loads: std::collections::HashMap<crate::copymsg::Place, Option<crate::copymsg::Choices>>,
    pub standalone: Option<PickerOwner>,
    picker_path: Option<Vec<usize>>,
    queries: std::collections::HashMap<Vec<usize>, String>,
}

impl Default for TreeState {
    fn default() -> Self {
        Self { generation: Arc::new(()), copy_loads: Default::default(), standalone: None, picker_path: None, queries: Default::default() }
    }
}

/// What a key did to the open menu.
pub(super) enum KeyOut {
    /// A row was chosen; true when it keeps the menu open (a multi-check row).
    Chose(Pick, bool),
    /// Escape or Tab: the menu closes.
    Close,
    /// Taken (a move, a submenu opened or closed).
    Taken,
}

impl From<Menu<Pick>> for WinMenu {
    fn from(m: Menu<Pick>) -> WinMenu { WinMenu::Flat(Box::new(m)) }
}

impl WinMenu {
    /// A cascade of `nodes` at the point `at` (a right click's place), its root at least
    /// `min_width` wide, with access keys, in high contrast or not.
    pub fn tree(nodes: Vec<MarkedNode<Pick>>, at: (f32, f32), min_width: f32, high_contrast: bool) -> WinMenu {
        let cascade = Self::cascade(nodes, Rect::new(at.0, at.1, 0.0, 0.0), min_width, high_contrast).slide_to_fit();
        WinMenu::Tree(Box::new(cascade), TreeState::default())
    }

    /// A cascade under a toolbar button, with its right edge aligned to the button.
    pub fn tree_right(nodes: Vec<MarkedNode<Pick>>, anchor: Rect, min_width: f32, high_contrast: bool) -> WinMenu {
        let cascade = Self::cascade(nodes, anchor, min_width, high_contrast).align_right();
        WinMenu::Tree(Box::new(cascade), TreeState::default())
    }

    pub fn picker(item: Item<Pick>, picker: FolderPicker<Pick>, anchor: Rect, owner: PickerOwner, high_contrast: bool) -> Self {
        let mut cascade = Self::cascade(vec![MarkedNode::folder_picker(item, picker)], anchor, 0.0, high_contrast).align_right();
        cascade.highlight(0, 0);
        cascade.key(&KeyName::Right);
        WinMenu::Tree(Box::new(cascade), TreeState { standalone: Some(owner), ..Default::default() })
    }

    pub fn picker_owner(&self) -> Option<PickerOwner> {
        match self { Self::Tree(_, state) => state.standalone, _ => None }
    }

    pub fn folder_level(&self) -> Option<(usize, &Menu<Pick>)> {
        let Self::Tree(c, _) = self else { return None };
        let level = c.folder_picker_level()?;
        Some((level, c.menu(level)?))
    }

    /// The toolkit creates a fresh field on opening a level. Restore the last query for that
    /// opener in this cascade, keeping other folder pickers and the next popup independent.
    pub fn sync_picker_query(&mut self) {
        let Self::Tree(c, state) = self else { return };
        let Some(level) = c.folder_picker_level() else {
            state.picker_path = None;
            return;
        };
        let path = c.path()[..level].to_vec();
        let menu = c.menu_mut(level).expect("open folder picker");
        if state.picker_path.as_ref() == Some(&path) {
            state.queries.insert(path, menu.query().to_owned());
        } else {
            if let Some(query) = state.queries.get(&path) { menu.set_query(query); }
            state.picker_path = Some(path);
        }
    }

    fn cascade(nodes: Vec<MarkedNode<Pick>>, anchor: Rect, min_width: f32, high_contrast: bool) -> Cascade<Pick> {
        Cascade::new_marked(nodes, anchor).access_keys(true).keys_cancel_wait(true).min_width(min_width).high_contrast(high_contrast)
    }

    pub fn take_wanted(&mut self) -> Option<(Arc<()>, Vec<mdshared_ui::submenu::ChildrenWanted<Pick>>)> {
        let WinMenu::Tree(c, generation) = self else { return None };
        let wanted = c.take_wanted();
        (!wanted.is_empty()).then(|| (generation.generation.clone(), wanted))
    }

    /// The first level: the menu that was opened.
    pub fn root(&self) -> &Menu<Pick> {
        match self {
            WinMenu::Flat(m) => m,
            WinMenu::Tree(c, _) => c.menu(0).expect("a cascade has its root"),
        }
    }

    /// Every open level's rectangle together (a menu and its submenu).
    pub fn bounds(&self) -> Rect {
        match self {
            WinMenu::Flat(m) => m.rect(),
            WinMenu::Tree(c, _) => (0..c.depth()).filter_map(|k| c.menu(k)).map(|m| m.rect()).reduce(union).unwrap_or_default(),
        }
    }

    pub(super) fn panel_rects(&self) -> Vec<Rect> {
        match self {
            WinMenu::Flat(menu) => vec![menu.rect()],
            WinMenu::Tree(cascade, _) => (0..cascade.depth()).filter_map(|level| cascade.menu(level)).map(Menu::rect).collect(),
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        match self {
            WinMenu::Flat(m) => m.contains(x, y),
            WinMenu::Tree(c, _) => c.contains(x, y),
        }
    }

    /// The pointer moved (at `now`, for a cascade's hover delay).
    pub fn route_pointer(&mut self, x: f32, y: f32, now: Instant) -> PointerOutcome {
        match self {
            WinMenu::Flat(m) => m.route_pointer(x, y),
            WinMenu::Tree(c, _) => c.route_pointer(x, y, now),
        }
    }

    pub fn route_wheel(&mut self, x: f32, y: f32, dy: f32) -> PointerOutcome {
        match self {
            WinMenu::Flat(m) => m.route_wheel(x, y, dy),
            WinMenu::Tree(c, _) => c.route_wheel(x, y, dy),
        }
    }

    /// The left button came up at `x`, `y` inside the menu: the row chosen there (and whether
    /// it keeps the menu open), or nothing (a row that opens a submenu opens it).
    pub fn release(&mut self, x: f32, y: f32) -> Option<(Pick, bool)> {
        match self {
            WinMenu::Flat(m) => { m.pointer(x, y); m.activate() }
            WinMenu::Tree(c, _) => match c.click(x, y) {
                Outcome::Chosen(p) => Some((p, c.keeps_open())),
                _ => None,
            },
        }
    }

    /// A key on a test cascade.
    #[cfg(test)]
    pub fn key(&mut self, name: &KeyName) -> KeyOut { self.key_typed(name, Mods::default(), None, false) }

    pub fn key_typed(&mut self, name: &KeyName, mods: Mods, typed: Option<&str>, repeat: bool) -> KeyOut {
        match self {
            WinMenu::Flat(m) => {
                if m.filter_key(name, mods, typed, repeat) != mdshared_ui::menu::FilterKey::Unused { return KeyOut::Taken; }
                match name {
                KeyName::Down => { m.step(true); KeyOut::Taken }
                KeyName::Up => { m.step(false); KeyOut::Taken }
                KeyName::Escape | KeyName::Tab => KeyOut::Close,
                KeyName::Enter | KeyName::Space => match m.activate() { Some((p, keep)) => KeyOut::Chose(p, keep), None => KeyOut::Taken },
                KeyName::Char(ch) => match m.access_key(*ch) { Some(p) => KeyOut::Chose(p, false), None => KeyOut::Taken },
                _ => KeyOut::Taken,
                }
            },
            WinMenu::Tree(c, _) => {
                if *name == KeyName::Tab { return KeyOut::Close; }
                // a key chooses the row that is lit: a change the pointer asked for and that still
                // waits (resting in the aim triangle, crossing a row) is dropped first, so Enter
                // never picks a row the pointer only passed over (Escape and Left do this
                // themselves: `keys_cancel_wait`)
                if matches!(name, KeyName::Enter | KeyName::Space | KeyName::Char(_)) { c.cancel_wait(); }
                match c.key_typed(name, mods, typed, repeat) {
                    Outcome::Chosen(p) => KeyOut::Chose(p, c.keeps_open()),
                    Outcome::Close => KeyOut::Close,
                    _ => KeyOut::Taken,
                }
            }
        }
    }

    /// Runs `f` on every open level, the root first: to bring rows up to date (the tag ticks).
    pub fn each_level(&mut self, mut f: impl FnMut(&mut Menu<Pick>)) {
        match self {
            WinMenu::Flat(m) => f(m),
            WinMenu::Tree(c, _) => {
                for k in 0..c.depth() { if let Some(m) = c.menu_mut(k) { f(m); } }
            }
        }
    }

    /// The innermost open level, to read in tests.
    #[cfg(test)]
    pub fn deepest(&self) -> &Menu<Pick> {
        match self {
            WinMenu::Flat(m) => m,
            WinMenu::Tree(c, _) => c.menu(c.depth().saturating_sub(1)).expect("a cascade has its root"),
        }
    }

    /// The innermost open level, including the Tag submenu's filter when it is open.
    pub fn deepest_mut(&mut self) -> &mut Menu<Pick> {
        match self {
            WinMenu::Flat(m) => m,
            WinMenu::Tree(c, _) => {
                let k = c.depth().saturating_sub(1);
                c.menu_mut(k).expect("a cascade has its root")
            }
        }
    }

    /// How many menus are open (a submenu makes two).
    pub fn depth_open(&self) -> usize {
        match self { WinMenu::Flat(_) => 1, WinMenu::Tree(c, _) => c.depth() }
    }

    /// When a cascade's waiting change is due (`TIMER`).
    pub fn deadline(&self) -> Option<Instant> {
        match self { WinMenu::Flat(_) => None, WinMenu::Tree(c, _) => c.deadline() }
    }

    /// The hover delay ran out: the submenu opens or closes. True: draw again.
    pub fn tick(&mut self, now: Instant) -> bool {
        match self { WinMenu::Flat(_) => false, WinMenu::Tree(c, _) => c.tick(now) }
    }

    /// Every open level in `look` (the window's menu look and shadow), in high contrast or not,
    /// placed inside `area` and drawn.
    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, area: Rect, look: Look, high_contrast: bool) {
        self.place(p, area, look, high_contrast);
        match self {
            WinMenu::Flat(m) => m.draw_in(p, pal, area),
            WinMenu::Tree(c, _) => c.draw_in(p, pal, area),
        }
    }

    /// [`Self::draw`] at presence `t` (0 gone, 1 there), with the kit's motion: the menu drops
    /// into place and fades from the pixels under it this frame, its rows' hover fades, a
    /// submenu slides in from its side (`kit::menu`). At 1 and at rest it is `draw`'s pixels.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_motion(&mut self, p: &mut Painter, pal: &Palette, area: Rect, look: Look, high_contrast: bool, t: f32, k: u64) {
        self.place(p, area, look, high_contrast);
        match self {
            WinMenu::Flat(m) => crate::ui::kit::menu::draw_open(p, pal, area, m, t, k),
            WinMenu::Tree(c, _) => {
                let b = c.presence_bounds();
                crate::ui::kit::with_anim(b, |a| c.draw_animated(p, pal, area, t, a, mdshared_ui::anim::Id::new(k)));
            }
        }
    }

    /// Everything the menu touches as it comes and goes, as last placed.
    pub fn presence_bounds(&self) -> Rect {
        match self {
            WinMenu::Flat(m) => m.presence_bounds(),
            WinMenu::Tree(c, _) => c.presence_bounds(),
        }
    }

    /// Which menu this is: the same number for as long as this menu is open (filtering its
    /// rows, moving the pointer, a submenu opening, the place it is pushed to near an edge), a
    /// new one for a menu that replaced it (a right click on another row). The address of what
    /// the menu holds on the heap: a replacement is built before the old one is dropped.
    pub fn identity(&self) -> usize {
        match self {
            WinMenu::Flat(m) => m.items.as_ptr() as usize,
            WinMenu::Tree(c, _) => std::ptr::addr_of!(**c) as usize,
        }
    }

    /// A copy of every open level as last placed: what plays the menu's exit once it closed.
    pub fn levels(&self) -> Vec<Menu<Pick>> {
        match self {
            WinMenu::Flat(m) => vec![m.as_ref().clone()],
            WinMenu::Tree(c, _) => (0..c.depth()).filter_map(|k| c.menu(k)).cloned().collect(),
        }
    }

    /// Every open level in `look`, placed inside `area` as [`Self::draw`] places it, without
    /// drawing: [`Self::bounds`] is then where the menu is drawn. The window's motion reads the
    /// bounds before the frame draws (the fade-in of a menu that just opened is of its own
    /// rectangle; unplaced, it was an empty one at the window's corner and the menu came in at
    /// once, v32-flicker).
    pub fn place(&mut self, p: &mut Painter, area: Rect, look: Look, high_contrast: bool) {
        match self {
            WinMenu::Flat(m) => {
                m.set_look(look);
                m.set_high_contrast(high_contrast);
                m.place_in(p, area);
            }
            WinMenu::Tree(c, _) => {
                c.set_high_contrast(high_contrast);
                for k in 0..c.depth() {
                    if let Some(m) = c.menu_mut(k) {
                        m.set_look(look);
                        m.set_filter_undo(true);
                    }
                }
                c.place_in(p, area);
            }
        }
    }

    /// Chooses the first available row with this label prefix, starting at the innermost
    /// open level. An opener expands its submenu even before the first layout.
    pub fn pick_label(&mut self, label: &str) -> Option<Option<Pick>> {
        let WinMenu::Tree(c, _) = self else { return None };
        let want = label.trim().to_lowercase();
        let (level, index) = (0..c.depth()).rev().find_map(|level| {
            let m = c.menu(level)?;
            m.items.iter().enumerate().position(|(i, it)| {
                m.is_shown(i) && it.enabled && it.label.replace('&', "").to_lowercase().starts_with(&want)
            }).map(|i| (level, i))
        })?;
        if c.path().get(level) == Some(&index) { return Some(None); }
        if !c.highlight(level, index) { return None; }
        match c.key(&KeyName::Enter) {
            Outcome::Chosen(id) => Some(Some(id)),
            _ if c.path().get(level) == Some(&index) => Some(None),
            _ => None,
        }
    }
}

impl Deref for WinMenu {
    type Target = Menu<Pick>;
    /// The menu that has the keys (see the module).
    fn deref(&self) -> &Menu<Pick> {
        match self {
            WinMenu::Flat(m) => m,
            WinMenu::Tree(c, _) => c.menu(c.focus()).or_else(|| c.menu(0)).expect("a cascade has its root"),
        }
    }
}

impl DerefMut for WinMenu {
    fn deref_mut(&mut self) -> &mut Menu<Pick> {
        match self {
            WinMenu::Flat(m) => m,
            WinMenu::Tree(c, _) => {
                let k = if c.menu(c.focus()).is_some() { c.focus() } else { 0 };
                c.menu_mut(k).expect("a cascade has its root")
            }
        }
    }
}

fn union(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::window::reading::Cmd;
    use mdshared_ui::submenu::FolderRow;

    fn tag(t: &str) -> Pick { Pick::Do(Cmd::Mail(format!("tag:{t}"))) }

    #[test]
    fn a_menu_keeps_its_identity_while_it_moves_or_shrinks_and_a_replacement_gets_a_new_one() {
        let nodes = || vec![MarkedNode::new(Item::new(tag("a"), "Alpha")), MarkedNode::new(Item::new(tag("b"), "Beta")), MarkedNode::new(Item::new(tag("c"), "Gamma"))];
        let mut bmp = mdshared_text::Bitmap::new(800, 600);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        // opened at a row near the window's foot: pushed up (its top moves, it is not "above")
        let mut menu = WinMenu::tree(nodes(), (100.0, 580.0), 200.0, false);
        menu.place(&mut p, Rect::new(0.0, 0.0, 800.0, 600.0), Look::ROUNDED, false);
        let (id, top) = (menu.identity(), menu.root().rect().y);
        // the window shorter, the keys moving the highlight: the same menu, wherever it stands
        menu.place(&mut p, Rect::new(0.0, 0.0, 800.0, 590.0), Look::ROUNDED, false);
        menu.key(&KeyName::Down);
        assert_ne!(menu.root().rect().y, top, "the placed top moved");
        assert_eq!(menu.identity(), id);
        // a menu that replaces it (another row's) is another one
        let other = WinMenu::tree(nodes(), (100.0, 580.0), 200.0, false);
        assert_ne!(other.identity(), id);
        let flat: WinMenu = Menu::new(vec![Item::new(tag("a"), "Alpha")], 10.0, 10.0, false).into();
        let flat2: WinMenu = Menu::new(vec![Item::new(tag("a"), "Alpha")], 10.0, 10.0, false).into();
        assert_ne!(flat.identity(), flat2.identity());
    }

    #[test]
    fn a_loading_account_gets_its_folders_inside_the_same_cascade() {
        let copy = Pick::Do(Cmd::CopyAccount);
        let place = crate::copymsg::Place { login: "work".into(), account: "other".into() };
        let account = Pick::Do(Cmd::CopyFolders(place.clone()));
        let inbox = Pick::Do(Cmd::CopyTo(crate::copymsg::Dest { place, mailbox: "inbox".into() }));
        let nodes = vec![MarkedNode::submenu(Item::new(copy, "Copy to"), vec![
            MarkedNode::lazy(Item::new(account.clone(), "Work"), "Loading…"),
        ])];
        let mut menu = WinMenu::tree(nodes, (10.0, 10.0), 240.0, false);
        for key in [KeyName::Down, KeyName::Right, KeyName::Right] { menu.key(&key); }
        let (generation, wanted) = menu.take_wanted().expect("the account's folders");
        assert_eq!(wanted.len(), 1);
        assert_eq!(wanted[0].id, account);
        assert_eq!(wanted[0].path, [0, 0]);
        assert_eq!(menu.depth_open(), 3);
        assert_eq!(menu.deepest().items[0].label, "Loading…");
        assert!(menu.take_wanted().is_none());
        menu.key(&KeyName::Left);
        let WinMenu::Tree(cascade, current) = &mut menu else { panic!("expected cascade") };
        assert!(Arc::ptr_eq(&generation, &current.generation));
        assert!(cascade.set_children(&wanted[0].path, [MarkedNode::new(Item::new(inbox.clone(), "Inbox"))]));
        menu.key(&KeyName::Right);
        assert_eq!(menu.depth_open(), 3);
        assert!(matches!(menu.key(&KeyName::Enter), KeyOut::Chose(id, false) if id == inbox));
    }

    #[test]
    fn a_move_level_reopens_with_its_own_query_and_live_destinations() {
        use crate::ui::window::reading::folder_picker;

        let dest = |id: &str| Pick::Do(Cmd::MoveTo { source: "work".into(), mailbox: id.into() });
        let picker = folder_picker([
            FolderRow::new(dest("old"), "Current", 0),
            FolderRow::new(dest("apple"), "Café A", 1),
            FolderRow::new(dest("coffee"), "Café Z", 0),
            FolderRow::new(dest("other"), "Elsewhere", 0),
        ], Some(&dest("old")));
        let make_menu = || WinMenu::tree(vec![
            MarkedNode::folder_picker(Item::new(Pick::Do(Cmd::Move), "&Move to"), picker.clone()),
            MarkedNode::submenu(Item::new(Pick::Do(Cmd::Tag), "&Tag"), vec![
                MarkedNode::new(Item::new(tag("tag"), "Tag")),
            ]),
        ], (0.0, 0.0), 220.0, false);

        let mut m = make_menu();
        m.key(&KeyName::Char('m'));
        m.sync_picker_query();
        let (_, level) = m.folder_level().expect("Move opens by access key");
        assert!(level.items.iter().all(|it| it.id != dest("old")));
        assert!(level.items.iter().any(|it| it.id == dest("apple")), "the current folder's child stays");
        let key = KeyName::Char('c');
        m.key_typed(&key, Mods::default(), Some("cafe"), false);
        m.sync_picker_query();
        // Navigation out of an active picker is done by the parent menu.
        if let WinMenu::Tree(c, _) = &mut m {
            c.highlight(0, 1);
            c.key(&KeyName::Right);
        }
        m.sync_picker_query();
        assert!(m.folder_level().is_none());
        m.key(&KeyName::Escape);
        m.key(&KeyName::Char('m'));
        m.sync_picker_query();
        let (_, level) = m.folder_level().expect("Move reopened");
        assert_eq!(level.query(), "cafe");
        assert_eq!(level.items.len(), 2);
        m.key(&KeyName::End);
        assert!(matches!(m.key(&KeyName::Enter), KeyOut::Chose(p, false) if p == dest("coffee")));
        let mut next = make_menu();
        next.key(&KeyName::Char('m'));
        next.sync_picker_query();
        assert_eq!(next.folder_level().unwrap().1.query(), "");
    }

    #[test]
    fn a_tag_row_opens_beside_and_a_tick_keeps_the_menu_open() {
        let nodes = vec![
            MarkedNode::new(Item::new(Pick::Do(Cmd::Move), "&Move to")),
            MarkedNode::submenu(Item::new(Pick::Do(Cmd::Tag), "&Tag"), vec![
                MarkedNode::new(Item::new(tag("work"), "Work").multi_check(false)),
                MarkedNode::new(Item::new(Pick::Do(Cmd::ManageTags), "Manage tags")),
            ]),
        ];
        let mut m = WinMenu::tree(nodes, (10.0, 10.0), 200.0, false);
        let mut bmp = mdshared_text::Bitmap::new(800, 600);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let area = Rect::new(0.0, 0.0, 800.0, 600.0);
        m.draw(&mut p, &mdshared_ui::theme::DARK, area, Look::ROUNDED, false);
        assert_eq!(m.depth_open(), 1);
        assert_eq!(m.root().items.len(), 2);
        for k in [KeyName::Down, KeyName::Down, KeyName::Right] { assert!(matches!(m.key(&k), KeyOut::Taken)); }
        m.draw(&mut p, &mdshared_ui::theme::DARK, area, Look::ROUNDED, false);
        assert_eq!(m.depth_open(), 2, "Right opens the tags beside the Tag row");
        // the rows with the keys are the tags
        assert_eq!(m.items.len(), 2);
        assert!(m.bounds().w > m.root().rect().w, "the bounds take both menus");
        // Right lit the first tag
        match m.key(&KeyName::Enter) {
            KeyOut::Chose(p, keep) => { assert_eq!(p, tag("work")); assert!(keep, "a tick row keeps the menu open"); }
            _ => panic!("Enter chose nothing"),
        }
        assert!(matches!(m.key(&KeyName::Escape), KeyOut::Taken));
        assert_eq!(m.depth_open(), 1);
        assert!(matches!(m.key_typed(&KeyName::Escape, Mods::default(), None, true), KeyOut::Close));
        // Tab closes it, as the window's plain menus
        assert!(matches!(m.key(&KeyName::Tab), KeyOut::Close));
    }

    /// With the tags open, the pointer crossing a row of the menu below them asks for a change
    /// that waits (the hover delay). Enter then picks the lit tag, never the row the pointer
    /// crossed (Delete here), and Escape closes only the tags.
    #[test]
    fn a_waiting_pointer_change_never_picks_the_row_for_a_key() {
        let build = || {
            let nodes = vec![
                MarkedNode::submenu(Item::new(Pick::Do(Cmd::Tag), "&Tag"), vec![
                    MarkedNode::new(Item::new(tag("work"), "Work").multi_check(false)),
                ]),
                MarkedNode::new(Item::new(Pick::Do(Cmd::Mail("delete".into())), "&Delete").danger()),
            ];
            WinMenu::tree(nodes, (10.0, 10.0), 200.0, false)
        };
        let mut bmp = mdshared_text::Bitmap::new(800, 600);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let area = Rect::new(0.0, 0.0, 800.0, 600.0);
        let open = |m: &mut WinMenu, p: &mut Painter| {
            m.draw(p, &mdshared_ui::theme::DARK, area, Look::ROUNDED, false);
            for k in [KeyName::Down, KeyName::Right] { m.key(&k); }
            m.draw(p, &mdshared_ui::theme::DARK, area, Look::ROUNDED, false);
            assert_eq!(m.depth_open(), 2);
            // the pointer onto Delete, in the root: a change that waits
            let r = m.root().row_rect(1);
            let now = Instant::now();
            let _ = m.route_pointer(r.cx(), r.cy(), now);
            assert!(m.deadline().is_some(), "the change waits for the delay");
        };
        let mut m = build();
        open(&mut m, &mut p);
        match m.key(&KeyName::Enter) {
            KeyOut::Chose(id, keep) => { assert_eq!(id, tag("work"), "the lit tag, not Delete"); assert!(keep); }
            _ => panic!("Enter chose nothing"),
        }
        let mut m = build();
        open(&mut m, &mut p);
        assert!(matches!(m.key(&KeyName::Escape), KeyOut::Taken), "Escape closes the tags, not the menu");
        assert_eq!(m.depth_open(), 1);
    }
}

