//! The sidebar's folder tree on the toolkit's `outline::Outline` (decisions.md: "do NOT build our
//! own"). The rows come from `mail::folder_rows` (the same rows for a server's folders and the
//! demo's), which lists every folder depth first with its depth; this module turns them into
//! the outline's parents and children and keeps the labels, icons and counts in its own table
//! under the same ids, as the outline asks. What is open and what is selected live in the
//! outline and survive a reload by id.
//!
//! The shape follows the mockups (shell-sidebar-expanded): the system folders (and "All inboxes",
//! "Scheduled") at the top, then a "Folders" section holding the user's own top-level folders,
//! then a "Tags" section when there are tags. A folder's own subfolders stay under it, a system
//! folder's included. Every folder starts open, as the old sidebar did; the sections too.
use crate::mail::{Folder, Tag};
use mdshared_ui::outline::{Node, Outline};
use std::collections::{HashMap, HashSet};

/// A section heading in the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section { AcrossAccounts, Favourites, Folders, Tags }

impl Section {
    pub fn label(self) -> &'static str {
        match self {
            Section::AcrossAccounts => "Across accounts",
            Section::Favourites => "Favourites",
            Section::Folders => "Folders",
            Section::Tags => "Tags",
        }
    }
}

/// A node of the tree.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// The active account's header row above its folders and tags (opens the account switcher).
    Account,
    Folder(String),
    /// A favourite folder's row under Favourites (Bulwark 1.22.2): the folder stays in the tree too.
    Favourite(String),
    Tag(String),
    /// A level of the tag tree with no tag of its own (nestedTags): a heading, not a tag.
    TagGroup(String),
    Section(Section),
}

#[derive(Default)]
pub struct FolderTree {
    pub outline: Outline<Key>,
    folders: HashMap<String, Folder>,
    /// The favourite folders' ids, in order (`set_favourites`); listed at the top.
    favourites: Vec<String>,
    /// The active account's (name, email) for the account row above its folders.
    account: Option<(String, String)>,
    /// Whether the combined-views group spans multiple accounts (`unifiedCrossAccount`).
    combined_cross_account: bool,
    tags: HashMap<String, Tag>,
    /// The tag rows are a tree (nestedTags and a tag under another, or a group): every tag row
    /// then takes the folder rows' chevron gutter.
    tags_nested: bool,
    /// Every node seen so far: a node seen for the first time is opened.
    seen: HashSet<Key>,
    /// A new folder being named in place (the sidebar's "New subfolder"): the parent (a
    /// folder, or the Folders section for a top-level one) of the row that stands for it.
    pending: Option<Key>,
    /// The row a right-click or Shift+F10 menu is open for (`ctxtarget`): marked while it is open.
    ctx: Option<Key>,
}

/// The id of the row that stands for a folder being created (`FolderTree::add_pending`).
pub const PENDING: &str = "\u{1}new-folder";

impl FolderTree {
    pub fn new() -> FolderTree { FolderTree::default() }

    /// The row a context menu is open for (none: no menu); true when it changed.
    pub fn set_ctx(&mut self, key: Option<Key>) -> bool { let ch = self.ctx != key; self.ctx = key; ch }
    pub fn ctx(&self) -> Option<&Key> { self.ctx.as_ref() }

    /// The favourite folders (ids, in order) the next `sync` lists under Favourites.
    pub fn set_favourites(&mut self, ids: Vec<String>) { self.favourites = ids; }

    /// The active account's (name, email) shown as a header row above its own folders.
    pub fn set_account(&mut self, account: Option<(String, String)>) { self.account = account; }

    /// The active account's (name, email), if shown in the tree.
    pub fn account(&self) -> Option<(&str, &str)> {
        self.account.as_ref().map(|(n, e)| (n.as_str(), e.as_str()))
    }

    /// Whether the combined-views group spans multiple accounts (`unifiedCrossAccount`).
    pub fn set_combined_cross_account(&mut self, cross: bool) { self.combined_cross_account = cross; }

    /// The scope-aware label for a section heading: "Across accounts" only when
    /// `unifiedCrossAccount` is on, otherwise "Combined views".
    pub fn section_label(&self, sec: Section) -> &'static str {
        match sec {
            Section::AcrossAccounts if self.combined_cross_account => "Across accounts",
            Section::AcrossAccounts => "Combined views",
            other => other.label(),
        }
    }

    /// Whether the sidebar currently has a combined-views group.
    pub fn has_combined(&self) -> bool {
        self.outline.contains(&Key::Section(Section::AcrossAccounts))
    }

    /// Whether the "Across accounts" group is expanded.
    pub fn combined_expanded(&self) -> bool {
        self.outline.is_expanded(&Key::Section(Section::AcrossAccounts))
    }

    /// The favourites listed now (a favourite whose folder is not in the tree is left out).
    pub fn favourites(&self) -> Vec<String> {
        self.outline.children(Some(&Key::Section(Section::Favourites))).iter()
            .filter_map(|k| match k { Key::Favourite(id) => Some(id.clone()), _ => None }).collect()
    }

    /// Takes the folder rows (`mail::folder_rows`, every folder listed, depth first) and the tag
    /// rows (`mail::tag_rows`: the tree with nestedTags, a flat list of roots without). `system`
    /// says which top-level folders sit at the top rather than in "Folders".
    pub fn sync(&mut self, rows: &[Folder], tags: &[Tag], system: impl Fn(&Folder) -> bool) {
        // parents from the depths: the row's parent is the nearest row above it one level up
        let mut stack: Vec<String> = Vec::new();
        let mut kids: HashMap<Option<Key>, Vec<Key>> = HashMap::new();
        let mut order: Vec<Key> = Vec::new();
        let mut combined: Vec<Key> = Vec::new();
        let mut roots: Vec<Key> = Vec::new();
        let mut user: Vec<Key> = Vec::new();
        for f in rows {
            let d = f.depth.max(0) as usize;
            stack.truncate(d);
            let key = Key::Folder(f.id.clone());
            match stack.last() {
                // a row deeper than one below the last is a gap in the list: under the last row
                Some(p) => kids.entry(Some(Key::Folder(p.clone()))).or_default().push(key.clone()),
                None if crate::unified::is_folder(&f.id) => combined.push(key.clone()),
                None if system(f) => roots.push(key.clone()),
                None => user.push(key.clone()),
            }
            stack.push(f.id.clone());
            order.push(key);
        }
        // the favourites: a section of their own under the account, in the order the user put them
        let favs: Vec<Key> = self.favourites.iter().filter(|id| rows.iter().any(|f| f.id == **id))
            .map(|id| Key::Favourite(id.clone())).collect();
        let mut top: Vec<Key> = Vec::new();
        if !combined.is_empty() {
            top.push(Key::Section(Section::AcrossAccounts));
            kids.insert(Some(Key::Section(Section::AcrossAccounts)), combined);
        }
        if self.account.is_some() {
            top.push(Key::Account);
        }
        if !favs.is_empty() {
            top.push(Key::Section(Section::Favourites));
            kids.insert(Some(Key::Section(Section::Favourites)), favs);
        }
        top.extend(roots);
        let mut roots = top;
        if !user.is_empty() {
            roots.push(Key::Section(Section::Folders));
            kids.insert(Some(Key::Section(Section::Folders)), user);
        }
        // the tags: their own section, and (nestedTags) the tree their rows' depths describe,
        // a group row standing for a level that has no tag of its own
        let group_of: HashMap<&str, bool> = tags.iter().map(|t| (t.id.as_str(), t.group)).collect();
        let mut tag_roots: Vec<Key> = Vec::new();
        let mut tag_keys: Vec<Key> = Vec::new();
        stack.clear();
        for t in tags {
            let d = t.depth.max(0) as usize;
            stack.truncate(d);
            let key = if t.group { Key::TagGroup(t.id.clone()) } else { Key::Tag(t.id.clone()) };
            match stack.last() {
                Some(p) => {
                    let parent = if *group_of.get(p.as_str()).unwrap_or(&false) { Key::TagGroup(p.clone()) } else { Key::Tag(p.clone()) };
                    kids.entry(Some(parent)).or_default().push(key.clone());
                }
                None => tag_roots.push(key.clone()),
            }
            stack.push(t.id.clone());
            tag_keys.push(key);
        }
        if !tags.is_empty() {
            roots.push(Key::Section(Section::Tags));
            kids.insert(Some(Key::Section(Section::Tags)), tag_roots);
        }
        self.folders = rows.iter().map(|f| (f.id.clone(), f.clone())).collect();
        self.tags = tags.iter().map(|t| (t.id.clone(), t.clone())).collect();
        self.tags_nested = tags.iter().any(|t| t.depth > 0 || t.group);

        // top down: the roots, the sections, then every folder and tag in list order (a parent
        // before its children); a node that lost its children is answered with none
        self.outline.set_children(None, roots.iter().cloned().map(Node::leaf));
        let parents = roots.iter().filter(|k| matches!(k, Key::Section(_))).cloned()
            .chain(order.iter().cloned()).chain(tag_keys.iter().cloned());
        for p in parents.collect::<Vec<_>>() {
            let list = kids.remove(&Some(p.clone())).unwrap_or_default();
            if list.is_empty() && !self.outline.has_children(&p) { continue; }
            self.outline.set_children(Some(&p), list.into_iter().map(Node::leaf));
        }
        // what is new opens (a section, a folder or tag with children); what was there keeps its
        // state. A row is only remembered once it has children, so a tag that gains tags under it
        // (nesting turned on) opens then, as a new folder with subfolders does.
        let all: Vec<Key> = roots.into_iter().chain(order).chain(tag_keys).collect();
        for k in all {
            if self.outline.has_children(&k) && self.seen.insert(k.clone()) { self.outline.expand(&k); }
        }
        // Forget nodes removed from the tree so re-enabling a group (e.g. Unified inbox) reopens it.
        self.seen.retain(|k| self.outline.contains(k));
        // a folder being named keeps its row through a reload
        if let Some(p) = self.pending.clone() { self.place_pending(&p); }
        // a selection that went away (the folder was deleted) leaves nothing selected
        if let Some(sel) = self.outline.selected().cloned() {
            if !self.outline.contains(&sel) { self.outline.deselect(); }
        }
    }

    /// A row for a new folder, named in place, as the last child of `parent` (a folder, or None
    /// for the top level), which opens. Its index in `outline.visible()`.
    pub fn add_pending(&mut self, parent: Option<&str>) -> Option<usize> {
        self.drop_pending();
        let p = match parent { Some(id) => Key::Folder(id.to_string()), None => Key::Section(Section::Folders) };
        self.pending = Some(p.clone());
        self.place_pending(&p);
        self.pending_row()
    }

    fn place_pending(&mut self, p: &Key) {
        let k = Key::Folder(PENDING.to_string());
        if matches!(p, Key::Section(_)) && !self.outline.contains(p) {
            // no folders of the user's yet: the section comes with the first
            let mut roots = self.outline.children(None).to_vec();
            let at = roots.iter().position(|r| matches!(r, Key::Section(Section::Tags))).unwrap_or(roots.len());
            roots.insert(at, p.clone());
            self.outline.set_children(None, roots.into_iter().map(Node::leaf));
        }
        if !self.outline.contains(p) { self.pending = None; return; }
        let mut kids: Vec<Key> = self.outline.children(Some(p)).to_vec();
        if !kids.contains(&k) { kids.push(k); }
        self.outline.set_children(Some(p), kids.into_iter().map(Node::leaf));
        self.outline.reveal(p);
        self.outline.expand(p);
    }

    /// The new folder's row, while one is being named.
    pub fn pending_row(&self) -> Option<usize> {
        self.pending.as_ref()?;
        let k = Key::Folder(PENDING.to_string());
        self.outline.visible().iter().position(|r| r.id == k)
    }

    /// The parent the new folder is made in (None: the top level), while one is being named.
    pub fn pending_parent(&self) -> Option<Option<String>> {
        self.pending.as_ref().map(|p| match p { Key::Folder(id) => Some(id.clone()), _ => None })
    }

    /// The new folder's row goes (named or given up).
    pub fn drop_pending(&mut self) {
        let Some(p) = self.pending.take() else { return };
        let k = Key::Folder(PENDING.to_string());
        if !self.outline.contains(&p) { return; }
        let kids: Vec<Key> = self.outline.children(Some(&p)).iter().filter(|c| **c != k).cloned().collect();
        self.outline.set_children(Some(&p), kids.into_iter().map(Node::leaf));
    }

    /// Forgets everything (sign-out, another account).
    pub fn clear(&mut self) {
        self.pending = None;
        self.account = None;
        self.combined_cross_account = false;
        self.outline.clear();
        self.folders.clear();
        self.tags.clear();
        self.tags_nested = false;
        self.seen.clear();
    }

    pub fn folder(&self, id: &str) -> Option<&Folder> { self.folders.get(id) }

    /// The Archive folder (the one with the archive icon), for the empty Inbox's "Go to Archive".
    pub fn archive_id(&self) -> Option<String> { self.folders.values().find(|f| f.icon == "\u{E7B8}").map(|f| f.id.clone()) }

    pub fn tag(&self, id: &str) -> Option<&Tag> { self.tags.get(id).filter(|t| !t.group) }

    /// Whether the tag rows are a tree: every tag row then keeps the chevron gutter the folder
    /// rows have, and a nested tag's dot sits at its depth (flat mode is the mockups' list).
    pub fn tags_nested(&self) -> bool { self.tags_nested }

    /// Selects a folder (opening what is above it). False when it is not in the tree.
    pub fn select_folder(&mut self, id: &str) -> bool {
        let k = Key::Folder(id.to_string());
        if !self.outline.contains(&k) { return false; }
        self.outline.reveal(&k);
        self.outline.select(&k).is_some()
    }

    /// The selected folder's id.
    pub fn selected_folder(&self) -> Option<&str> {
        match self.outline.selected() { Some(Key::Folder(id)) => Some(id), _ => None }
    }

    /// What the folded strip shows, top to bottom: the system folders, the user's top-level
    /// folders, then the tags (the mockup's shell-sidebar-folded), each nested tag after its
    /// parent. A tag group is no tag: it stays out, with the tags inside it reaching the strip
    /// themselves.
    pub fn strip(&self) -> Vec<Key> {
        self.strip_entries().into_iter().map(|(_, key)| key).collect()
    }

    /// Strip buttons paired with the number of group breaks above them.
    pub(super) fn strip_entries(&self) -> Vec<(usize, Key)> {
        fn tags_under(t: &FolderTree, k: &Key, group: usize, out: &mut Vec<(usize, Key)>) {
            for c in t.outline.children(Some(k)) {
                match c {
                    Key::Tag(_) => { out.push((group, c.clone())); tags_under(t, c, group, out); }
                    Key::TagGroup(_) => tags_under(t, c, group, out),
                    _ => {}
                }
            }
        }

        // The strip shows top-level folders, plus the active folder if it is nested.
        let selected = self.outline.selected().and_then(|key| match key {
            Key::Folder(_) => Some(key.clone()),
            Key::Favourite(id) => Some(Key::Folder(id.clone())),
            _ => None,
        });
        let parent = selected.as_ref().and_then(|key| {
            let mut ancestor = key;
            while let Some(parent @ Key::Folder(_)) = self.outline.parent(ancestor) { ancestor = parent; }
            (ancestor != key).then_some(ancestor)
        });
        let mut out = Vec::new();
        let mut push = |key: &Key, group| {
            match key {
                Key::Tag(_) => {
                    out.push((group, key.clone()));
                    tags_under(self, key, group, &mut out);
                }
                Key::TagGroup(_) => tags_under(self, key, group, &mut out),
                _ => {
                    out.push((group, key.clone()));
                    if Some(key) == parent {
                        if let Some(selected) = &selected { out.push((group, selected.clone())); }
                    }
                }
            }
        };
        for k in self.outline.children(None) {
            match k {
                Key::Account | Key::Section(Section::Favourites) => {}
                Key::Section(Section::AcrossAccounts) => self.outline.children(Some(k)).iter().for_each(|child| push(child, 0)),
                Key::Section(Section::Folders) => self.outline.children(Some(k)).iter().for_each(|child| push(child, 2)),
                Key::Section(Section::Tags) => self.outline.children(Some(k)).iter().for_each(|child| push(child, 3)),
                _ => push(k, 1),
            }
        }
        let mut last_group = out.first().map_or(0, |(group, _)| *group);
        let mut breaks = 0;
        for (group, _) in &mut out {
            breaks += usize::from(*group != last_group);
            last_group = *group;
            *group = breaks;
        }
        out
    }

    pub fn strip_selected(&self, key: &Key) -> bool {
        match self.outline.selected() {
            Some(Key::Favourite(id)) => matches!(key, Key::Folder(folder) if folder == id),
            selected => selected == Some(key),
        }
    }

    /// The unread count shown for a node (folders only; a folded parent adds its subtree's, as
    /// Bulwark's sidebar does for a collapsed folder).
    pub fn unread(&self, k: &Key) -> i64 {
        if let Key::Favourite(id) = k { return self.folders.get(id).map(|f| f.unread as i64).unwrap_or(0); }
        let Key::Folder(id) = k else { return 0 };
        let own = self.folders.get(id).map(|f| f.unread as i64).unwrap_or(0);
        if self.outline.is_expanded(k) || !self.outline.has_children(k) { return own; }
        let mut sum = own;
        let mut todo: Vec<Key> = self.outline.children(Some(k)).to_vec();
        while let Some(c) = todo.pop() {
            if let Key::Folder(cid) = &c { sum += self.folders.get(cid).map(|f| f.unread as i64).unwrap_or(0); }
            todo.extend(self.outline.children(Some(&c)).iter().cloned());
        }
        sum
    }

    /// A node's label.
    pub fn label(&self, k: &Key) -> String {
        match k {
            Key::Account => self.account.as_ref().map(|(_, email)| email.clone()).unwrap_or_default(),
            Key::Folder(id) | Key::Favourite(id) => self.folders.get(id).map(|f| f.name.clone()).unwrap_or_default(),
            Key::Tag(id) | Key::TagGroup(id) => self.tags.get(id).map(|t| t.name.clone()).unwrap_or_default(),
            Key::Section(s) => self.section_label(*s).to_string(),
        }
    }

    /// The short label shown inside the sidebar and grouped folder menu: under "Across accounts",
    /// combined Starred keeps its short name ("Starred") while `label` / list title keeps the full one.
    pub fn sidebar_label(&self, k: &Key) -> String {
        match k {
            Key::Folder(id) if id == crate::unified::STARRED_FOLDER => "Starred".to_string(),
            _ => self.label(k),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdshared_ui::outline::Key as K;

    fn f(id: &str, depth: i32, unread: i32) -> Folder {
        Folder { id: id.into(), name: id.to_uppercase(), depth, unread, ..Default::default() }
    }

    fn system(x: &Folder) -> bool { ["inbox", "sent", "trash", "__scheduled"].contains(&x.id.as_str()) }

    fn ids(t: &FolderTree) -> Vec<(String, usize)> {
        t.outline.visible().iter().map(|r| (match &r.id { Key::Account => "@account".into(), Key::Folder(s) | Key::Tag(s) | Key::TagGroup(s) => s.clone(), Key::Favourite(s) => format!("*{s}"), Key::Section(s) => s.label().into() }, r.depth)).collect()
    }

    fn rows() -> Vec<Folder> {
        vec![f("inbox", 0, 3), f("team", 1, 1), f("sent", 0, 0), f("__scheduled", 0, 0), f("trash", 0, 0),
             f("projects", 0, 2), f("q3", 1, 0), f("offsite", 1, 4), f("venue", 2, 1), f("receipts", 0, 0)]
    }


    /// The tree's target: one row, set by a right click or Shift+F10, gone with its menu.
    #[test]
    fn the_tree_marks_one_target_and_forgets_it() {
        let mut t = FolderTree::new();
        t.sync(&rows(), &[], system);
        assert!(t.ctx().is_none());
        assert!(t.set_ctx(Some(Key::Folder("projects".into()))));
        assert_eq!(t.ctx(), Some(&Key::Folder("projects".into())));
        assert!(t.set_ctx(Some(Key::Folder("q3".into()))), "a second right click retargets");
        assert!(t.set_ctx(None));
        assert!(!t.set_ctx(None), "nothing changed");
    }
    #[test]
    fn a_new_folder_row_stands_under_its_parent_until_it_is_named() {
        let mut t = FolderTree::new();
        t.sync(&rows(), &[], system);
        let at = t.add_pending(Some("projects")).expect("a row for it");
        assert_eq!(t.outline.visible()[at].id, Key::Folder(PENDING.into()));
        assert_eq!(t.pending_parent(), Some(Some("projects".to_string())));
        // a reload keeps it
        t.sync(&rows(), &[], system);
        assert!(t.pending_row().is_some());
        t.drop_pending();
        assert!(t.pending_row().is_none());
        assert!(!t.outline.contains(&Key::Folder(PENDING.into())));
        // a top-level one: under the Folders section
        let at = t.add_pending(None).unwrap();
        assert_eq!(t.outline.visible()[at].depth, 1);
        assert_eq!(t.pending_parent(), Some(None));
    }

    #[test]
    fn rows_become_a_tree_with_a_folders_section() {
        let mut t = FolderTree::new();
        t.sync(&rows(), &[], system);
        let s = |x: &str, d| (x.to_string(), d);
        assert_eq!(ids(&t), vec![s("inbox", 0), s("team", 1), s("sent", 0), s("__scheduled", 0), s("trash", 0),
            s("Folders", 0), s("projects", 1), s("q3", 2), s("offsite", 2), s("venue", 3), s("receipts", 1)]);
        assert_eq!(t.label(&Key::Folder("q3".into())), "Q3");
        assert!(t.outline.wanted().is_empty(), "every listing is known: nothing is asked for late");
    }

    #[test]
    fn favourites_are_listed_again_at_the_top_in_their_order() {
        let mut t = FolderTree::new();
        t.set_favourites(vec!["venue".into(), "gone".into(), "inbox".into()]);
        t.sync(&rows(), &[], system);
        let v = ids(&t);
        let s = |x: &str, d| (x.to_string(), d);
        assert_eq!(&v[..3], &[s("Favourites", 0), s("*venue", 1), s("*inbox", 1)]);
        assert!(v.contains(&s("venue", 3)), "the folder stays in the tree");
        assert_eq!(t.label(&Key::Favourite("venue".into())), "VENUE");
        assert_eq!(t.unread(&Key::Favourite("venue".into())), 1);
        assert_eq!(t.favourites(), vec!["venue".to_string(), "inbox".to_string()]);
        assert!(!t.strip().iter().any(|k| matches!(k, Key::Favourite(_))), "the folded strip lists the folders once");
        // none left: the section goes
        t.set_favourites(vec![]);
        t.sync(&rows(), &[], system);
        assert!(!t.outline.contains(&Key::Section(Section::Favourites)));
    }

    #[test]
    fn tags_get_their_own_section() {
        let mut t = FolderTree::new();
        let tag = Tag { id: "work".into(), name: "Work".into(), ..Default::default() };
        t.sync(&rows(), &[tag], system);
        let v = ids(&t);
        assert_eq!(&v[v.len() - 2..], &[("Tags".to_string(), 0), ("work".to_string(), 1)]);
        assert_eq!(t.strip().last(), Some(&Key::Tag("work".into())));
        assert!(!t.tags_nested(), "one root tag: the flat list");
    }

    #[test]
    fn nested_tags_become_a_collapsible_tree() {
        // mail::tag_rows with nestedTags on: paths and depths (a level with no tag is a group)
        let tag = |id: &str, name: &str, depth: i32, group: bool| Tag {
            id: id.into(), name: name.into(), depth, group, ..Default::default()
        };
        let tags = vec![tag("work", "Work", 0, false), tag("work/clients", "Clients", 1, false),
            tag("lost", "lost", 0, true), tag("lost/child", "Child", 1, false)];
        let mut t = FolderTree::new();
        t.sync(&rows(), &tags, system);
        assert!(t.tags_nested());
        let v = ids(&t);
        assert_eq!(&v[v.len() - 5..], &[
            ("Tags".to_string(), 0), ("work".to_string(), 1), ("work/clients".to_string(), 2),
            ("lost".to_string(), 1), ("lost/child".to_string(), 2)]);
        assert_eq!(t.label(&Key::TagGroup("lost".into())), "lost");
        assert!(t.outline.select(&Key::Tag("lost/child".into())).is_some());
        t.outline.collapse(&Key::TagGroup("lost".into()));
        assert_eq!(t.outline.selected(), Some(&Key::TagGroup("lost".into())));
        t.outline.expand(&Key::TagGroup("lost".into()));
        assert!(t.tag("lost").is_none(), "a group is no tag");
        assert!(t.tag("work/clients").is_some());
        // a group is not a strip button; the tags are, nested or not
        let strip: Vec<String> = t.strip().iter().map(|k| t.label(k)).collect();
        assert!(strip.contains(&"Clients".to_string()) && !strip.contains(&"lost".to_string()), "{strip:?}");
        // a reload keeps what is folded: closing Work hides its child only until it is opened again
        t.outline.collapse(&Key::Tag("work".into()));
        t.sync(&rows(), &tags, system);
        assert!(!t.outline.is_expanded(&Key::Tag("work".into())));
        assert!(ids(&t).iter().all(|(id, _)| id != "work/clients"));
        assert!(t.outline.expand(&Key::Tag("work".into())));
        assert!(ids(&t).iter().any(|(id, _)| id == "work/clients"));
        // a nested tag stays selected while its parent is folded (the outline hands it to the parent)
        assert!(t.outline.select(&Key::Tag("work/clients".into())).is_some());
        t.outline.collapse(&Key::Tag("work".into()));
        assert_eq!(t.outline.selected(), Some(&Key::Tag("work".into())));
        // a tag whose nesting went away (nestedTags off) is a root again, and the groups go
        let flat: Vec<Tag> = tags.iter().map(|x| Tag { depth: 0, group: false, ..x.clone() }).collect();
        t.sync(&rows(), &flat, system);
        assert!(!t.tags_nested());
        assert!(t.outline.children(Some(&Key::Section(Section::Tags))).iter().all(|k| !matches!(k, Key::TagGroup(_))));
    }

    #[test]
    fn a_reload_keeps_what_is_open_and_selected() {
        let mut t = FolderTree::new();
        t.sync(&rows(), &[], system);
        assert!(t.select_folder("offsite"));
        t.outline.collapse(&Key::Folder("projects".into()));
        assert_eq!(t.unread(&Key::Folder("projects".into())), 2 + 4 + 1, "a folded folder shows its subtree's unread");
        // the outline moves a selection that folding hid to the folded folder, as a tree view does
        assert_eq!(t.selected_folder(), Some("projects"));
        // the server sends the tree again with a new folder and new counts
        let mut again = rows();
        again.push(f("travel", 0, 0));
        again[0].unread = 9;
        t.sync(&again, &[], system);
        assert!(!t.outline.is_expanded(&Key::Folder("projects".into())), "still folded");
        assert_eq!(t.selected_folder(), Some("projects"), "still selected");
        assert_eq!(t.folder("inbox").unwrap().unread, 9);
        assert!(ids(&t).contains(&("travel".to_string(), 1)));
        // selecting a folder inside a folded one opens the way to it
        assert!(t.select_folder("venue"));
        assert!(t.outline.is_expanded(&Key::Folder("projects".into())));
    }

    #[test]
    fn a_deleted_folder_leaves_the_tree_and_the_selection() {
        let mut t = FolderTree::new();
        t.sync(&rows(), &[], system);
        t.select_folder("venue");
        let fewer: Vec<Folder> = rows().into_iter().filter(|x| x.id != "venue" && x.id != "offsite").collect();
        t.sync(&fewer, &[], system);
        assert!(!t.outline.contains(&Key::Folder("venue".into())));
        // the outline hands the selection to a neighbour (the shell then opens that folder)
        assert!(t.selected_folder().is_some_and(|s| s != "venue" && s != "offsite"));
        assert!(!t.select_folder("venue"));
        // a folder that lost its only child loses its chevron
        let no_team: Vec<Folder> = rows().into_iter().filter(|x| x.id != "team").collect();
        t.sync(&no_team, &[], system);
        assert!(!t.outline.has_children(&Key::Folder("inbox".into())));
    }

    #[test]
    fn a_folder_moved_to_another_parent_follows() {
        let mut t = FolderTree::new();
        t.sync(&rows(), &[], system);
        // receipts moves under projects
        let moved = vec![f("inbox", 0, 3), f("team", 1, 1), f("sent", 0, 0), f("__scheduled", 0, 0), f("trash", 0, 0),
             f("projects", 0, 2), f("q3", 1, 0), f("offsite", 1, 4), f("venue", 2, 1), f("receipts", 1, 0)];
        t.sync(&moved, &[], system);
        assert_eq!(t.outline.parent(&Key::Folder("receipts".into())), Some(&Key::Folder("projects".into())));
    }

    #[test]
    fn tree_keys_move_through_the_rows() {
        let mut t = FolderTree::new();
        t.sync(&rows(), &[], system);
        t.select_folder("inbox");
        assert!(t.outline.key(K::Down, 10));
        assert_eq!(t.selected_folder(), Some("team"));
        assert!(t.outline.key(K::Left, 10), "Left goes to the parent");
        assert_eq!(t.selected_folder(), Some("inbox"));
        assert!(t.outline.key(K::Left, 10), "Left on an open folder closes it");
        assert!(!t.outline.is_expanded(&Key::Folder("inbox".into())));
        assert!(t.outline.key(K::Right, 10));
        assert!(t.outline.is_expanded(&Key::Folder("inbox".into())));
    }

    #[test]
    fn the_strip_lists_system_then_own_folders() {
        let mut t = FolderTree::new();
        t.sync(&rows(), &[], system);
        let strip: Vec<String> = t.strip().iter().map(|k| t.label(k)).collect();
        assert_eq!(strip, ["INBOX", "SENT", "__SCHEDULED", "TRASH", "PROJECTS", "RECEIPTS"]);
    }

    #[test]
    fn the_real_rows_feed_it() {
        // the folder rows of the demo's tree, through the same `mail::folder_rows` as a server's
        crate::mail::install_mailboxes("demo0", "scope", super::super::demo::mailboxes(0));
        let rows = crate::mail::folder_rows();
        let mut t = FolderTree::new();
        t.sync(&rows, &[], |x| x.id.starts_with("__") || !crate::mail::mailbox_role(&x.id).is_empty());
        assert_eq!(t.outline.children(None).first(), Some(&Key::Folder("a0-inbox".into())));
        assert_eq!(t.outline.parent(&Key::Folder("a0-venue".into())), Some(&Key::Folder("a0-offsite".into())));
        assert_eq!(t.outline.parent(&Key::Folder("a0-projects".into())), Some(&Key::Section(Section::Folders)));
        assert_eq!(t.outline.parent(&Key::Folder("a0-team".into())), Some(&Key::Folder("a0-inbox".into())));
        assert!(t.folder("a0-inbox").is_some_and(|x| x.unread > 0));
        crate::mail::install_mailboxes("", "", vec![]);
    }

    #[test]
    fn combined_views_sit_under_across_accounts_above_account_row_and_folders() {
        let mut t = FolderTree::new();
        t.set_account(Some(("Robin Ashgrove".into(), "robin@example.com".into())));
        t.set_favourites(vec!["venue".into()]);
        let mut all_rows = vec![
            Folder { id: crate::unified::FOLDER_ID.into(), name: "All inboxes".into(), unread: 39, count: "39".into(), ..Default::default() },
            Folder { id: crate::unified::UNREAD_FOLDER.into(), name: "Unread".into(), ..Default::default() },
            Folder { id: crate::unified::STARRED_FOLDER.into(), name: "Starred across accounts".into(), ..Default::default() },
            Folder { id: crate::shared_mail::ALL_MAIL.into(), name: "All mail".into(), ..Default::default() },
        ];
        all_rows.extend(rows());
        let tag = Tag { id: "work".into(), name: "Work".into(), ..Default::default() };
        t.sync(&all_rows, &[tag], |x| x.id.starts_with("__") || ["inbox", "sent", "trash"].contains(&x.id.as_str()));

        assert!(t.has_combined());
        assert!(t.combined_expanded());
        let s = |x: &str, d| (x.to_string(), d);
        let vis = ids(&t);
        assert_eq!(&vis[..8], &[
            s("Across accounts", 0),
            s(crate::unified::FOLDER_ID, 1),
            s(crate::unified::UNREAD_FOLDER, 1),
            s(crate::unified::STARRED_FOLDER, 1),
            s(crate::shared_mail::ALL_MAIL, 1),
            s("@account", 0),
            s("Favourites", 0),
            s("*venue", 1),
        ]);
        assert_eq!(t.label(&Key::Account), "robin@example.com");
        assert_eq!(t.sidebar_label(&Key::Folder(crate::unified::STARRED_FOLDER.into())), "Starred");
        assert_eq!(t.label(&Key::Folder(crate::unified::STARRED_FOLDER.into())), "Starred across accounts");

        // Collapsing "Across accounts" hides combined views while keeping the account row and folders visible, and survives reload.
        t.outline.collapse(&Key::Section(Section::AcrossAccounts));
        assert!(!t.combined_expanded());
        t.sync(&all_rows, &[Tag { id: "work".into(), name: "Work".into(), ..Default::default() }],
            |x| x.id.starts_with("__") || ["inbox", "sent", "trash"].contains(&x.id.as_str()));
        assert!(!t.combined_expanded());
        let vis = ids(&t);
        assert_eq!(&vis[..3], &[s("Across accounts", 0), s("@account", 0), s("Favourites", 0)]);

        // Folded strip separates combined views (group 0) from system folders (group 1), user folders (group 2), and tags (group 3).
        let strip = t.strip_entries();
        assert!(!strip.iter().any(|(_, k)| matches!(k, Key::Account | Key::Favourite(_))));
        assert_eq!(strip[0], (0, Key::Folder(crate::unified::FOLDER_ID.into())));
        assert_eq!(strip[3], (0, Key::Folder(crate::shared_mail::ALL_MAIL.into())));
        assert_eq!(strip[4], (1, Key::Folder("inbox".into())));
        let proj = strip.iter().find(|(_, k)| *k == Key::Folder("projects".into())).unwrap();
        assert_eq!(proj.0, 2);
        let work = strip.iter().find(|(_, k)| *k == Key::Tag("work".into())).unwrap();
        assert_eq!(work.0, 3);
    }

    #[test]
    fn without_combined_views_account_row_still_heads_folders_and_strip_starts_at_zero() {
        let mut t = FolderTree::new();
        t.set_account(Some(("Robin Ashgrove".into(), "robin@example.com".into())));
        t.sync(&rows(), &[], system);
        assert!(!t.has_combined());
        assert_eq!(ids(&t)[0], ("@account".to_string(), 0));
        assert_eq!(ids(&t)[1], ("inbox".to_string(), 0));
        let strip = t.strip_entries();
        assert_eq!(strip[0], (0, Key::Folder("inbox".into())));
        let proj = strip.iter().find(|(_, k)| *k == Key::Folder("projects".into())).unwrap();
        assert_eq!(proj.0, 1);
    }

    #[test]
    fn combined_heading_follows_cross_account_scope_and_re_enabling_reopens_group() {
        let mut t = FolderTree::new();
        let combined_rows = || {
            let mut r = vec![Folder { id: crate::unified::FOLDER_ID.into(), name: "All inboxes".into(), ..Default::default() }];
            r.extend(rows());
            r
        };
        let sys = |x: &Folder| x.id.starts_with("__") || ["inbox", "sent", "trash"].contains(&x.id.as_str());

        // Account-local default: "Combined views".
        t.set_combined_cross_account(false);
        t.sync(&combined_rows(), &[], sys);
        assert_eq!(t.section_label(Section::AcrossAccounts), "Combined views");
        assert_eq!(t.label(&Key::Section(Section::AcrossAccounts)), "Combined views");
        assert!(t.combined_expanded());

        // Cross-account on: "Across accounts".
        t.set_combined_cross_account(true);
        assert_eq!(t.section_label(Section::AcrossAccounts), "Across accounts");
        assert_eq!(t.label(&Key::Section(Section::AcrossAccounts)), "Across accounts");

        // Disabling and re-enabling Unified inbox reopens the combined group expanded (SG-7).
        t.sync(&rows(), &[], sys);
        assert!(!t.has_combined());
        t.sync(&combined_rows(), &[], sys);
        assert!(t.has_combined());
        assert!(t.combined_expanded(), "re-enabling Unified inbox must reopen the combined group");
    }
}
