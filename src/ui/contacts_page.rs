//! The Contacts screen (Bulwark contacts-app; mockups contacts-list-detail, contacts-editor,
//! contacts-groups): the sidebar (New contact, All contacts, address books, groups, categories,
//! Duplicates, Import vCard), the list (search, letter headings), and the right pane: a contact's
//! detail, a group, the duplicates, an import's summary, or the editor. The data is
//! `crate::contacts` (AddressBook / ContactCard, JMAP for Contacts) and `crate::contacts_x`; this
//! module only draws, hit-tests and turns presses and keys into [`Act`]s. The window's side
//! (loading, the workers, the demo, the automation commands) is `window/contacts_view.rs`.

pub mod editor;

use super::kit;
use crate::ui::tokens as tk;
use crate::ui::textin::UndoPass;
use super::icons;
use super::layout;
use super::skeleton;
use super::list as mlist;
use super::metrics::{Colours, Metrics};
use crate::contacts::{self, ContactRow};
use crate::contact_merge;
use crate::contacts_x::{self, CtLine, ImportPlan, PhotoEdit};
use editor::Editor;
use mdshared_ui::controls::button;
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::host::{Cx, Event};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::controls::icon_button::IconButton;
use mdshared_ui::glyph;
use mdshared_ui::propgrid::{self, PropGrid, Tone};
use mdshared_ui::picture::Picture;
use mdshared_ui::textfield::{FieldInput, FieldOutcome};
use mdshared_ui::theme::Palette;
use serde_json::Value;

/// The list pane's width (the mockups' `.pane.list`).
pub const LIST_W: f32 = 320.0;
const PANE_HEAD: f32 = 44.0;
const ROW_H: f32 = 48.0;
const ROW_GAP: f32 = 2.0;
const HEAD_H: f32 = 26.0;
const CARD_HEAD: f32 = 38.0;
const LINE_H: f32 = 22.0;
const PAD: f32 = 28.0;

// icons the mockups use that the shared set does not have (16 grid, stroke)
pub const MERGE: &str = "M3 3.5l5 5v5M13 3.5l-5 5";
pub const GLOBE: &str = "M2 8a6 6 0 1 0 12 0a6 6 0 1 0-12 0zM2 8h12M8 2c2 1.8 2.8 3.8 2.8 6S10 12.2 8 14c-2-1.8-2.8-3.8-2.8-6S6 3.8 8 2z";
pub const CAKE: &str = "M3 13.5h10v-4H3zM3 9.5c1.3 0 1.3-1.2 2.6-1.2s1.3 1.2 2.7 1.2 1.3-1.2 2.6-1.2 1.3 1.2 2.1 1.2M8 8V5M8 2.8v.7";
pub const PIN: &str = "M8 14s4.5-4 4.5-7.5a4.5 4.5 0 1 0-9 0C3.5 10 8 14 8 14zM6.5 6.5a1.5 1.5 0 1 0 3 0a1.5 1.5 0 1 0-3 0z";
const COPY_SMALL: &str = "M5.5 5.5h7a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1zM3 10.5v-7a1 1 0 0 1 1-1h7";

/// A name as the avatar letters (the first letters of the first two words).
pub fn initials_of(name: &str) -> String {
    crate::app::initials(name)
}

/// What the pointer can hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hit {
    /// One pane wide: back from a contact to the list.
    DetailBack,
    NewContact, SideRow(usize), SideHead(usize), SidePlus(usize),
    Search, SearchClear, SortBtn, MoreBtn, ListRow(usize),
    Email, Edit, More, Star, CopyLine(usize), WriteLine(usize), RetryRead,
    GroupEmail, GroupRename, GroupMore, GroupRemove(usize), GroupAdd, Suggest(usize),
    DupMerge(usize), DupMergeAll, DupInclude(usize, usize), DupName(usize, usize),
    /// The failed load's "Try again".
    Retry,
    ImportAll, ImportSkip, ImportCancel, ImportBook,
    NameOk, NameCancel, NameField,
    EdSave, EdCancel, EdKind(usize), EdRemove(usize), EdAdd(&'static str), EdPhoto, EdPhotoRemove, EdBook, EdGroups, EdCategories, EdInput(usize),
}

/// What a menu entry of the page does.
#[derive(Clone, Debug, PartialEq)]
pub enum MenuCmd {
    SortLast, GroupLetter,
    Import, ExportShown, ExportOne(String),
    EditContact(String), DeleteContact(String),
    Write(Vec<String>),
    ContactEmail(Rect),
    ImportBook(String),
    Favourite { id: String, on: bool },
    /// A contact joins or leaves a group.
    InGroup { contact: String, group: String, on: bool },
    DeleteGroup(String), RenameGroup(String),
    /// The editor: row `.0` takes kind `.1`.
    Kind(usize, i32),
    Book(String),
    EdGroup(String),
    Category(String),
}

/// A menu the page asks the window for.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuItem { pub label: String, pub cmd: MenuCmd, pub checked: bool, pub danger: bool, pub sep: bool }

fn mi(label: &str, cmd: MenuCmd) -> MenuItem { MenuItem { label: label.into(), cmd, checked: false, danger: false, sep: false } }

/// The editor's Save: the form, the photo edit, the address book, the group changes.
pub struct SaveJob { pub id: Option<String>, pub orig: Option<Value>, pub form: contacts_x::Form, pub fields: Vec<contacts_x::Field>, pub photo: PhotoEdit, pub book: Option<String>, pub groups: Vec<(String, bool)> }
impl std::fmt::Debug for SaveJob { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "SaveJob({:?})", self.id) } }
impl Clone for SaveJob { fn clone(&self) -> SaveJob { SaveJob { id: self.id.clone(), orig: self.orig.clone(), form: self.form.clone(), fields: self.fields.clone(), photo: self.photo.clone(), book: self.book.clone(), groups: self.groups.clone() } } }
impl PartialEq for SaveJob { fn eq(&self, o: &SaveJob) -> bool { self.id == o.id && self.orig == o.orig } }

/// What a press or a key asks of the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    None,
    Redraw,
    ClearSearch,
    /// A key the page does not use.
    Unused,
    Say(String),
    /// The filter or the search changed: nothing to fetch, the page reads the held contacts again.
    Reload,
    /// F5: read the address books and cards from the server again.
    Refetch,
    RetryRead,
    /// Write to these addresses (the composer, the existing call).
    Write(Vec<String>),
    Copy(String),
    /// The editor's Save: the form, the photo edit, the address book, the group changes.
    Save(Box<SaveJob>),
    Delete(String),
    NewGroup(String),
    RenameGroup(String, String),
    DeleteGroup(String),
    Member { group: String, contact: String, on: bool },
    /// Merge duplicate group `n` (None: all of them).
    Merge(Option<usize>),
    /// Esc or Cancel on an editor with unsaved changes: the window asks Save, Discard or Cancel.
    CloseEditor,
    ImportPick,
    ImportRun { skip: bool },
    /// Export one contact (None: what the list shows).
    Export(Option<String>),
    PickPhoto,
    /// The star: mark the contact a favourite (or not).
    Favourite { id: String, on: bool },
    Menu(Rect, Vec<MenuItem>),
}

#[derive(Clone, Debug, PartialEq)]
enum Side {
    Head { title: String, plus: bool, folded: bool },
    Row { filter: String, label: String, icon: &'static str, count: String },
    Sep,
    Tool { label: String, icon: &'static str, count: String, import: bool },
}

#[derive(Clone, Debug, PartialEq)]
enum Ent { Letter(String), Row(usize) }

#[derive(Clone, Debug, PartialEq)]
pub enum NameFor { NewGroup, Rename(String) }

/// Where the keyboard is inside the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kb { List, Search, Name, GroupAdd, Detail(Hit) }

pub enum Mode {
    View,
    Edit(Box<Editor>),
    Import(ImportReview),
}

pub struct ImportReview {
    pub plan: ImportPlan,
    pub books: Vec<(String, String)>,
    pub book: Option<String>,
}

impl ImportReview {
    pub fn destination(&self) -> Option<&(String, String)> {
        self.books.iter().find(|(id, _)| Some(id) == self.book.as_ref())
    }
}

enum SavedRead { Waiting(u64), InFlight(u64), Failed(u64, String) }

struct Detail {
    id: String,
    account: String,
    photo_key: String,
    name: String,
    subtitle: String,
    chips: Vec<(String, bool)>,
    fav: bool,
    lines: Vec<CtLine>,
    emails: Vec<(String, String)>,
    preferred_email: Option<String>,
}

struct GroupData {
    id: String,
    account: String,
    name: String,
    book: String,
    members: Vec<(String, String, String)>,
}

pub struct Page {
    side: Vec<Side>,
    pub rows: Vec<ContactRow>,
    ents: Vec<Ent>,
    /// The selected contact (its id).
    pub sel: Option<String>,
    /// The contact a right-click menu is open for (its id): outlined while the menu is up, and the
    /// selection and the details stay as they are (`set_ctx(None)` when the menu goes).
    ctx: Option<String>,
    /// A group's page is open (its id).
    pub group: Option<String>,
    pub mode: Mode,
    pub kb: Kb,
    pub search: FramedField,
    pub search_input: FieldInput,
    pub name_edit: Option<(NameFor, FramedField, FieldInput)>,
    pub group_add: FramedField,
    pub group_add_input: FieldInput,
    suggest_at: usize,
    /// Shown instead of the list: nothing loaded yet, no contacts.
    pub note: Option<String>,
    /// The note is a failed load: a "Try again" button under it (the window's retry).
    pub note_retry: bool,
    /// The contacts are on their way: the list shows its skeleton (`skel`: its phase once the load
    /// is due, None before: blank) instead of words.
    pub loading: bool,
    pub skel: Option<f32>,
    /// A running job ("Importing...").
    pub busy: Option<String>,
    detail: Option<Detail>,
    gdata: Option<GroupData>,
    /// Photos by card id and its change stamp; None: the card has none that can be read.
    photos: std::collections::HashMap<String, Option<Picture>>,
    want_photo: Option<(String, Value)>,
    saved_reads: std::collections::HashMap<String, SavedRead>,
    favs: std::collections::HashSet<String>,
    dupes: Vec<Vec<Value>>,
    merge_blocks: Vec<(contact_merge::Selection, String)>,
    merge_report: Vec<String>,
    excluded_dupes: std::collections::HashSet<String>,
    dupe_names: std::collections::HashSet<String>,
    folded: std::collections::HashSet<String>,
    pub hover: Option<Hit>,
    pressed: Option<Hit>,
    hits: Vec<(Hit, Rect)>,
    side_scroll: f32,
    bars: [super::kit::scroll::Scroll; 3],
    side_height: f32,
    list_height: f32,
    list_scroll: f32,
    list_row_h: f32,
    detail_scroll: f32,
    side_area: Rect,
    /// The window is one pane wide (`layout::Responsive::single`), set before each draw: the list
    /// and a contact take turns.
    pub single: bool,
    /// One pane wide: a contact was chosen from the list and shows instead of it.
    detail_open: bool,
    list_area: Rect,
    detail_area: Rect,
    detail_h: f32,
    /// The side row the keyboard is on (an index into `side`).
    pub side_at: usize,
    menu_cmds: Vec<MenuCmd>,
    list_sort_hidden: bool,
    detail_hidden: Vec<Hit>,
    /// A search box's rect, for the window's text routing.
    search_rect: Rect,
    name_rect: Rect,
    gadd_rect: Rect,
}

fn control_key(hit: Hit) -> u64 {
    kit::key(("contacts", hit))
}

impl Page {
    fn ix(&self, hit: Hit) -> kit::Ix {
        kit::Ix::of(self.hover == Some(hit), self.pressed == Some(hit))
    }

    /// The three scroll offsets summed: a change of it is new pixels, not a motion.
    pub fn scroll_key(&self) -> f32 { self.side_scroll + self.list_scroll + self.detail_scroll }

    pub fn new() -> Page {
        Page {
            side: vec![], rows: vec![], ents: vec![], sel: None, ctx: None, group: None, mode: Mode::View, kb: Kb::List,
            search: FramedField::new().with_undo().with_icon(icons::SEARCH).with_placeholder("Search contacts"), search_input: crate::ui::textin::input("mdmail.field.contacts-search"),
            name_edit: None, group_add: FramedField::new().with_undo().with_icon(icons::PLUS).with_placeholder("Add a contact to the group"), group_add_input: crate::ui::textin::input("mdmail.field.contacts-group-add"), suggest_at: 0,
            note: None, note_retry: false, loading: false, skel: None, busy: None, detail: None, gdata: None, photos: Default::default(), want_photo: None, favs: Default::default(), dupes: vec![], folded: Default::default(),
            saved_reads: Default::default(), hover: None, pressed: None, hits: vec![], side_scroll: 0.0, list_scroll: 0.0, list_row_h: ROW_H, detail_scroll: 0.0,
            excluded_dupes: Default::default(), dupe_names: Default::default(), merge_blocks: vec![], merge_report: vec![],
            bars: ["contacts-side-bar", "contacts-list-bar", "contacts-detail-bar"].map(super::kit::scroll::Scroll::new),
            side_height: 0.0, list_height: 0.0,
            side_area: Rect::default(), single: false, detail_open: false, list_area: Rect::default(), detail_area: Rect::default(), detail_h: 0.0, side_at: 0, menu_cmds: vec![], list_sort_hidden: false, detail_hidden: vec![],
            search_rect: Rect::default(), name_rect: Rect::default(), gadd_rect: Rect::default(),
        }
    }

    pub fn editing(&self) -> bool { matches!(self.mode, Mode::Edit(_)) }

    /// Something of the page's own has the keyboard: the editor, the import review, the delete
    /// banner or a name being typed (a new or renamed group). Its menus are the window's.
    pub fn popup_open(&self) -> bool { !matches!(self.mode, Mode::View) || self.name_edit.is_some() }
    pub fn filter(&self) -> String { contacts::current_filter() }

    // ---------------- data ----------------

    /// Reads the held contacts again: the sidebar, the list, the open detail.
    pub fn refresh(&mut self) {
        self.build_side();
        self.rows = contacts::contact_rows();
        self.favs = contacts::cards().iter().filter(|c| contacts::is_favourite(c)).filter_map(|c| c["id"].as_str().map(String::from)).collect();
        self.ents.clear();
        for (i, r) in self.rows.iter().enumerate() {
            if !r.header.is_empty() { self.ents.push(Ent::Letter(r.header.clone())); }
            self.ents.push(Ent::Row(i));
        }
        if self.sel.as_ref().is_some_and(|s| !self.saved_reads.contains_key(s) && !self.rows.iter().any(|r| &r.id == s)) { self.sel = None; }
        if self.sel.is_none() && self.group.is_none() && !self.editing() { self.sel = self.rows.first().map(|r| r.id.clone()); }
        self.merge_blocks.clear();
        if self.filter() == "dupes:" { self.dupes = contacts_x::dupe_groups(); } else { self.dupes.clear(); }
        if let Some(g) = &self.group { if contacts::group_name(g).is_empty() { self.group = None; } }
        self.load_detail();
    }

    fn load_detail(&mut self) {
        self.build_detail();
    }

    fn build_detail(&mut self) {
        self.detail = None;
        self.gdata = None;
        if let Some(g) = self.group.clone() {
            let all = contacts::groups();
            if let Some(gc) = all.iter().find(|x| x["id"] == g) {
                let book = gc["addressBookIds"].as_object().and_then(|o| o.keys().next().cloned()).and_then(|b| contacts::book_info(&b).map(|x| x.0)).unwrap_or_default();
                let members: Vec<(String, String, String)> = contacts::cards().iter().filter(|c| contacts::is_member(gc, c))
                    .map(|c| (c["id"].as_str().unwrap_or("").to_string(), contacts::display_name(c), contacts::first(c, "emails", "address").unwrap_or_default())).collect();
                self.gdata = Some(GroupData { id: g, account: contacts::source(gc).into(), name: contacts::display_name(gc), book, members });
            }
            return;
        }
        let Some(id) = self.sel.clone() else { return };
        if self.saved_reads.contains_key(&id) { return; }
        let Some(c) = contacts::card(&id) else { return };
        let today = chrono::Local::now().date_naive();
        // the address book(s) as outline chips, then the categories, then the groups
        let mut chips: Vec<(String, bool)> = c["addressBookIds"].as_object().into_iter().flat_map(|o| o.iter().filter(|(_, v)| **v == true).filter_map(|(b, _)| contacts::book_info(b).map(|x| (x.0, false)))).collect();
        chips.extend(contacts_x::chips(&c).into_iter().map(|x| (x, false)));
        chips.extend(contacts::groups_for(&id).into_iter().filter(|g| g.2).map(|g| (g.1, true)));
        let lines = contacts_x::detail_lines(&c, today);
        let emails = lines.iter().filter(|l| l.section == "EMAIL" && !l.value.trim().is_empty())
            .map(|l| (l.label.clone(), l.value.clone())).collect();
        let ranked = c["emails"].as_object().into_iter().flat_map(|map| map.values())
            .filter_map(|entry| {
                let rank = entry["pref"].as_u64().filter(|rank| (1..=100).contains(rank))?;
                let address = entry["address"].as_str().filter(|address| !address.trim().is_empty())?;
                Some((rank, address))
            });
        let preferred_email = ranked.clone().map(|(rank, _)| rank).min().and_then(|best| {
            let mut winners = ranked.filter(|(rank, _)| *rank == best);
            let (_, address) = winners.next()?;
            winners.next().is_none().then(|| address.to_owned())
        });
        let photo_key = format!("{id}|{}", c["updated"].as_str().unwrap_or(""));
        if !self.photos.contains_key(&photo_key) {
            if let Some(r) = contacts_x::load_photo(None, &c) { self.photos.insert(photo_key.clone(), to_picture(&r)); }
            else if c["media"].as_object().is_some_and(|m| m.values().any(|x| x["kind"] == "photo" && x["blobId"].is_string())) { self.want_photo = Some((photo_key.clone(), c.clone())); }
        }
        self.detail = Some(Detail { id, account: contacts::source(&c).into(), photo_key, fav: contacts::is_favourite(&c), name: contacts::display_name(&c), subtitle: contacts_x::subtitle(&c), chips, lines, emails, preferred_email });
    }

    fn build_side(&mut self) {
        let (nav, _) = contacts::nav_rows();
        let mut v: Vec<Side> = vec![];
        let mut dupes = None;
        let mut keywords = false;
        let head = |v: &mut Vec<Side>, folded: &std::collections::HashSet<String>, title: &str, plus: bool| v.push(Side::Head { title: title.into(), plus, folded: folded.contains(title) });
        for r in nav {
            let count = if r.count == "0" && r.kind != "all" { String::new() } else { r.count.clone() };
            match r.kind.as_str() {
                "all" => v.push(Side::Row { filter: String::new(), label: r.label, icon: icons::CONTACTS, count }),
                "fav" => v.push(Side::Row { filter: "fav".into(), label: r.label, icon: icons::STAR, count }),
                "book" => {
                    if !r.header.is_empty() { head(&mut v, &self.folded, "Address books", false); }
                    if self.folded.contains("Address books") { continue; }
                    let work = r.label.to_lowercase().contains("work");
                    v.push(Side::Row { filter: format!("book:{}", r.id), label: r.label, icon: if work { icons::BUILDING } else { icons::USER }, count });
                }
                "group" => {
                    if !r.header.is_empty() { head(&mut v, &self.folded, "Groups", true); }
                    if self.folded.contains("Groups") { continue; }
                    v.push(Side::Row { filter: format!("group:{}", r.id), label: r.label, icon: icons::PEOPLE, count });
                }
                "section" => head(&mut v, &self.folded, "Groups", true),
                "dupes" => dupes = Some(r.count),
                "keyword" => {
                    if !keywords { head(&mut v, &self.folded, "Categories", false); keywords = true; }
                    if self.folded.contains("Categories") { continue; }
                    v.push(Side::Row { filter: format!("kw:{}", r.id), label: r.label, icon: icons::TAG, count });
                }
                "uncat" if keywords && !self.folded.contains("Categories") => v.push(Side::Row { filter: "uncat".into(), label: r.label, icon: icons::TAG, count }),
                _ => {}
            }
        }
        v.push(Side::Sep);
        if let Some(n) = dupes { v.push(Side::Tool { label: "Duplicates".into(), icon: MERGE, count: n, import: false }); }
        v.push(Side::Tool { label: "Import vCard".into(), icon: icons::DOWNLOAD, count: String::new(), import: true });
        self.side = v;
        if self.side_at >= self.side.len() { self.side_at = 0; }
    }

    fn side_selected(&self, i: usize) -> bool {
        match &self.side[i] {
            Side::Row { filter, .. } => match &self.group {
                Some(g) => *filter == format!("group:{g}"),
                None => {
                    let active = self.filter();
                    match (filter.strip_prefix("kw:"), active.strip_prefix("kw:")) {
                        (Some(a), Some(b)) => contacts::category_key(a) == contacts::category_key(b),
                        _ => *filter == active,
                    }
                }
            },
            Side::Tool { import: false, .. } => self.filter() == "dupes:",
            _ => false,
        }
    }

    fn side_target(&self, i: usize) -> bool { matches!(self.side.get(i), Some(Side::Row { .. } | Side::Tool { .. })) }

    /// Opens a sidebar row: a filter, a group's page, the duplicates, or the import.
    fn open_side(&mut self, i: usize) -> Act {
        match self.side.get(i).cloned() {
            Some(Side::Row { filter, .. }) => {
                self.detail_open = false;
                if let Mode::Edit(_) = self.mode { self.mode = Mode::View; }
                if let Some(g) = filter.strip_prefix("group:") {
                    contacts::set_filter("");
                    self.group = Some(g.to_string());
                } else {
                    contacts::set_filter(&filter);
                    self.group = None;
                    self.sel = None;
                }
                self.list_scroll = 0.0;
                self.detail_scroll = 0.0;
                self.refresh();
                Act::Reload
            }
            Some(Side::Tool { import: false, .. }) => {
                if let Mode::Edit(_) = self.mode { self.mode = Mode::View; }
                contacts::set_filter("dupes:");
                self.group = None;
                self.sel = None;
                self.excluded_dupes.clear();
                self.dupe_names.clear();
                self.merge_report.clear();
                self.detail_scroll = 0.0;
                self.refresh();
                Act::Reload
            }
            Some(Side::Tool { import: true, .. }) => Act::ImportPick,
            Some(Side::Head { title, .. }) => {
                if !self.folded.remove(&title) { self.folded.insert(title); }
                self.build_side();
                Act::Redraw
            }
            _ => Act::None,
        }
    }

    pub fn select(&mut self, id: &str) {
        self.kb = Kb::List;
        self.sel = Some(id.to_string());
        self.group = None;
        self.detail_scroll = 0.0;
        if let Mode::Edit(_) = self.mode { self.mode = Mode::View; }
        self.load_detail();
        self.reveal();
    }

    fn sel_row(&self) -> Option<usize> { let s = self.sel.as_ref()?; self.rows.iter().position(|r| &r.id == s) }

    fn ent_y(&self, k: usize) -> (f32, f32) {
        let mut y = 0.0;
        for (i, e) in self.ents.iter().enumerate() {
            let h = match e { Ent::Letter(_) => HEAD_H, Ent::Row(_) => self.list_row_h + ROW_GAP };
            if i == k { return (y, h); }
            y += h;
        }
        (y, 0.0)
    }

    fn reveal(&mut self) {
        let Some(r) = self.sel_row() else { return };
        let Some(k) = self.ents.iter().position(|e| *e == Ent::Row(r)) else { return };
        let (y, h) = self.ent_y(k);
        let view = self.list_area.h.max(100.0);
        if y < self.list_scroll { self.list_scroll = y; } else if y + h > self.list_scroll + view { self.list_scroll = y + h - view; }
    }

    // ---------------- editor entry points ----------------

    pub fn start_new(&mut self) {
        self.mode = Mode::Edit(Box::new(Editor::new(None)));
        self.kb = Kb::List;
    }

    /// A new contact for an address seen in a message (its body's "Add to contacts").
    pub fn start_new_for(&mut self, name: &str, email: &str) {
        self.start_new();
        if let Mode::Edit(ed) = &mut self.mode { ed.prefill(name, email); }
    }

    pub fn start_edit(&mut self) {
        let Some(id) = self.sel.clone() else { return };
        if self.group.is_some() || self.saved_reads.contains_key(&id) { return; }
        let Some(c) = contacts::card(&id) else { return };
        self.mode = Mode::Edit(Box::new(Editor::new(Some(&c))));
    }

    pub fn await_saved_read(&mut self, id: &str) {
        self.saved_reads.insert(id.into(), SavedRead::Waiting(contacts::begin_refresh()));
        if self.sel.as_deref() == Some(id) {
            self.detail_scroll = 0.0;
            self.load_detail();
        }
    }

    pub fn start_saved_reads(&mut self) -> Vec<(String, u64)> {
        self.saved_reads.iter_mut().filter_map(|(id, read)| {
            if !matches!(read, SavedRead::Waiting(_)) { return None; }
            let generation = contacts::begin_refresh();
            *read = SavedRead::InFlight(generation);
            Some((id.clone(), generation))
        }).collect()
    }

    pub fn confirm_bulk_read(&mut self, generation: u64, installed: &std::collections::HashSet<String>) {
        self.saved_reads.retain(|id, read| {
            let (SavedRead::Waiting(start) | SavedRead::InFlight(start) | SavedRead::Failed(start, _)) = read;
            generation <= *start || !installed.contains(id)
        });
        if self.kb == Kb::Detail(Hit::RetryRead) && self.sel.as_ref().is_none_or(|id| !self.saved_reads.contains_key(id)) { self.kb = Kb::List; }
    }

    pub fn finish_saved_read(&mut self, id: &str, generation: u64, result: Result<Option<Value>, String>) -> bool {
        if !matches!(self.saved_reads.get(id), Some(SavedRead::InFlight(start)) if *start == generation) { return false; }
        let applied = match (contacts::refresh_is_newer(id, generation), result) {
            (true, Err(e)) => {
                self.saved_reads.insert(id.into(), SavedRead::Failed(generation, e));
                false
            }
            (newer, result) => {
                if let (true, Ok(card)) = (newer, result) { contacts::install_read_card(id, card, generation); }
                self.saved_reads.remove(id);
                if self.sel.as_deref() == Some(id) && self.kb == Kb::Detail(Hit::RetryRead) { self.kb = Kb::List; }
                newer
            }
        };
        self.refresh();
        applied
    }

    pub(super) fn reveal_detail_rect(&mut self, rect: Rect) {
        let viewport = self.detail_area;
        let offset = (rect.bottom() - viewport.bottom() + 6.0).max(0.0) + (rect.y - viewport.y - 6.0).min(0.0);
        self.detail_scroll = (self.detail_scroll + offset).clamp(0.0, (self.detail_h - viewport.h).max(0.0));
    }

    fn retry_saved_read(&mut self) -> Act {
        let Some(read) = self.sel.as_ref().and_then(|id| self.saved_reads.get_mut(id)) else { return Act::None };
        let SavedRead::Failed(generation, _) = read else { return Act::None };
        *read = SavedRead::Waiting(*generation);
        Act::RetryRead
    }

    pub fn open_import(&mut self, plan: ImportPlan) {
        let client = contacts::client();
        let books: Vec<_> = contacts::books().into_iter()
            .filter(|book| contacts::writable_book(client.as_deref(), book)).collect();
        let selected = self.filter();
        let book = selected.strip_prefix("book:")
            .filter(|id| books.iter().any(|book| book["id"] == *id))
            .map(str::to_owned).or_else(|| contacts::default_book_in(&books));
        let books = books.iter().filter_map(|b| Some((
            b["id"].as_str()?.to_owned(), b["name"].as_str().unwrap_or("Address book").to_owned()
        ))).collect();
        self.detail_scroll = 0.0;
        self.mode = Mode::Import(ImportReview { plan, books, book });
    }

    /// Esc or Cancel on the editor: it closes at once, or (changes not saved) asks first.
    fn cancel_edit(&mut self) -> Act {
        if self.has_unsaved_changes() { return Act::CloseEditor; }
        self.mode = Mode::View;
        Act::Redraw
    }

    pub fn close_editor(&mut self) { if self.editing() { self.mode = Mode::View; } }

    pub fn has_unsaved_changes(&mut self) -> bool {
        let Mode::Edit(editor) = &mut self.mode else { return false };
        editor.has_unsaved_changes()
    }

    pub(crate) fn take_unsaved_editor(&mut self) -> Option<Box<Editor>> {
        if !self.has_unsaved_changes() { return None; }
        match std::mem::replace(&mut self.mode, Mode::View) {
            Mode::Edit(editor) => Some(editor),
            _ => None,
        }
    }

    pub(crate) fn restore_editor(&mut self, editor: Box<Editor>) {
        self.sel = editor.orig.as_ref().and_then(|card| card["id"].as_str()).map(String::from);
        self.mode = Mode::Edit(editor);
    }

    pub fn save(&mut self) -> Act {
        let Mode::Edit(ed) = &mut self.mode else { return Act::None };
        match ed.collect() {
            Ok((form, fields)) => Act::Save(Box::new(SaveJob {
                id: ed.orig.as_ref().and_then(|o| o["id"].as_str().map(String::from)), orig: ed.orig.clone(), form, fields,
                photo: ed.photo.clone(), book: ed.book.clone(), groups: ed.group_changes(),
            })),
            Err(_) => Act::Redraw,
        }
    }

    pub fn photo_picked(&mut self, mime: String, bytes: Vec<u8>) { if let Mode::Edit(ed) = &mut self.mode { ed.set_photo(mime, bytes); } }

    // ---------------- menus ----------------

    pub fn take_menu(&mut self, items: &[MenuItem]) { self.menu_cmds = items.iter().map(|i| i.cmd.clone()).collect(); }
    pub fn menu_cmd(&self, i: usize) -> Option<MenuCmd> { self.menu_cmds.get(i).cloned() }

    pub fn menu_pick(&mut self, cmd: MenuCmd) -> Act {
        match cmd {
            MenuCmd::SortLast => { let on = crate::settings::bool_pref("sortContactsByLastName", false); crate::settings::set_pref("sortContactsByLastName", Value::Bool(!on)); self.refresh(); Act::Redraw }
            MenuCmd::GroupLetter => { let on = crate::settings::bool_pref("groupContactsByLetter", true); crate::settings::set_pref("groupContactsByLetter", Value::Bool(!on)); self.refresh(); Act::Redraw }
            MenuCmd::Import => Act::ImportPick,
            MenuCmd::ExportShown => Act::Export(None),
            MenuCmd::ExportOne(id) => Act::Export(Some(id)),
            MenuCmd::EditContact(id) => { self.select(&id); self.start_edit(); Act::Redraw }
            MenuCmd::DeleteContact(id) => Act::Delete(id),
            MenuCmd::Write(addresses) => Act::Write(addresses),
            MenuCmd::ContactEmail(anchor) => self.write_contact(anchor),
            MenuCmd::ImportBook(id) => {
                if let Mode::Import(review) = &mut self.mode { review.book = Some(id); }
                Act::Redraw
            }
            MenuCmd::Favourite { id, on } => Act::Favourite { id, on },
            MenuCmd::InGroup { contact, group, on } => Act::Member { group, contact, on },
            MenuCmd::DeleteGroup(id) => Act::DeleteGroup(id),
            MenuCmd::RenameGroup(id) => { self.begin_name(NameFor::Rename(id)); Act::Redraw }
            MenuCmd::Kind(i, k) => { if let Mode::Edit(ed) = &mut self.mode { ed.set_kind(i, k); } Act::Redraw }
            MenuCmd::Book(b) => { if let Mode::Edit(ed) = &mut self.mode { if ed.books.iter().any(|(id, _)| *id == b) { ed.book = Some(b); } } Act::Redraw }
            MenuCmd::EdGroup(g) => { if let Mode::Edit(ed) = &mut self.mode { ed.toggle_group(&g); } Act::Redraw }
            MenuCmd::Category(name) => { if let Mode::Edit(ed) = &mut self.mode { ed.toggle_category(name); } Act::Redraw }
        }
    }

    /// A new group: its name is asked (the sidebar's plus).
    pub fn begin_group(&mut self) { self.begin_name(NameFor::NewGroup); }

    fn begin_name(&mut self, what: NameFor) {
        let mut f = FramedField::new().with_undo().with_placeholder("Group name");
        if let NameFor::Rename(id) = &what { f.field_mut().set_text(&contacts::group_name(id)); f.field_mut().select_all(); }
        self.name_edit = Some((what, f, crate::ui::textin::input("mdmail.field.contacts-name")));
        self.kb = Kb::Name;
    }

    fn commit_name(&mut self) -> Act {
        let Some((what, f, _)) = self.name_edit.take() else { return Act::None };
        self.kb = Kb::List;
        let name = f.text().trim().to_string();
        if name.is_empty() { return Act::Redraw; }
        match what { NameFor::NewGroup => Act::NewGroup(name), NameFor::Rename(id) => Act::RenameGroup(id, name) }
    }

    fn more_menu(&self, anchor: Rect) -> Act {
        let Some(d) = &self.detail else { return Act::None };
        let Act::Menu(_, mut items) = self.contact_menu(anchor, &d.id) else { return Act::None };
        let mut overflow = Vec::new();
        for hit in &self.detail_hidden {
            match hit {
                Hit::Email => overflow.push(mi("Email", MenuCmd::ContactEmail(anchor))),
                Hit::Edit => overflow.push(items.remove(0)),
                Hit::Star => overflow.push(mi(if d.fav { "Remove from favourites" } else { "Add to favourites" },
                    MenuCmd::Favourite { id: d.id.clone(), on: !d.fav })),
                _ => {}
            }
        }
        overflow.extend(items);
        Act::Menu(anchor, overflow)
    }

    /// The target of a right-click menu (none: the menu is gone); true when it changed.
    pub fn set_ctx(&mut self, id: Option<String>) -> bool {
        let ch = self.ctx != id;
        self.ctx = id;
        ch
    }

    /// The menu of contact `id` (the details' More, and a row's right-click menu).
    fn contact_menu(&self, anchor: Rect, id: &str) -> Act {
        if self.saved_reads.contains_key(id) { return Act::None; }
        let id = id.to_string();
        let mut v = vec![mi("Edit", MenuCmd::EditContact(id.clone())), mi("Export as vCard", MenuCmd::ExportOne(id.clone()))];
        let gs = contacts::groups_for(&id);
        for (k, (g, name, on)) in gs.iter().enumerate() {
            let mut it = mi(&format!("In group: {name}"), MenuCmd::InGroup { contact: id.clone(), group: g.clone(), on: !on });
            it.checked = *on;
            it.sep = k == 0;
            v.push(it);
        }
        let mut del = mi("Delete contact", MenuCmd::DeleteContact(id.clone()));
        del.danger = true;
        del.sep = true;
        v.push(del);
        Act::Menu(anchor, v)
    }

    fn list_more_menu(&self, anchor: Rect) -> Act {
        let mut items = if self.list_sort_hidden { self.sort_items() } else { Vec::new() };
        let mut import = mi("Import vCard…", MenuCmd::Import);
        import.sep = !items.is_empty();
        items.extend([import, mi("Export the list as vCard", MenuCmd::ExportShown)]);
        Act::Menu(anchor, items)
    }

    fn sort_items(&self) -> Vec<MenuItem> {
        let mut a = mi("Sort by last name", MenuCmd::SortLast);
        a.checked = crate::settings::bool_pref("sortContactsByLastName", false);
        let mut b = mi("Group by letter", MenuCmd::GroupLetter);
        b.checked = crate::settings::bool_pref("groupContactsByLetter", true);
        vec![a, b]
    }

    fn group_more_menu(&self, anchor: Rect) -> Act {
        let Some(g) = &self.gdata else { return Act::None };
        let mut del = mi("Delete group", MenuCmd::DeleteGroup(g.id.clone()));
        del.danger = true;
        let mut items = Vec::new();
        if self.detail_hidden.contains(&Hit::GroupEmail) {
            let addresses = g.members.iter().filter(|m| !m.2.is_empty()).map(|m| m.2.clone()).collect();
            items.push(mi("Email the group", MenuCmd::Write(addresses)));
        }
        items.extend([mi("Rename group", MenuCmd::RenameGroup(g.id.clone())), del]);
        Act::Menu(anchor, items)
    }

    // ---------------- pointer ----------------

    pub(super) fn accepts_pane_press(&self, x: f32, y: f32) -> bool {
        // The other panes can scroll while a form is open, but their controls cannot
        // replace the form or change the contact it belongs to.
        matches!(self.mode, Mode::View) || self.detail_area.contains(x, y)
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if !self.accepts_pane_press(x, y) { return None; }
        self.hits.iter().rev().find(|(h, r)| r.contains(x, y)
            && (*h != Hit::RetryRead || self.detail_area.contains(x, y))).map(|(h, _)| *h)
    }

    /// The tooltip of the icon-only button at `x, y` (`ui::tips`): a key naming it, its text and
    /// its place.
    pub fn tip_at(&self, x: f32, y: f32) -> Option<(String, String, Rect)> {
        let (h, r) = self.hits.iter().rev().find(|(_, r)| r.contains(x, y))?;
        self.tip_for(h, *r)
    }

    /// Every icon-only button on screen with its tip, in reading order: the keyboard's stops of
    /// the page's buttons (the window's page-tools stop walks them with the arrows).
    pub fn tip_targets(&self) -> Vec<(String, String, Rect)> {
        let mut v: Vec<(String, String, Rect)> = self.hits.iter().filter_map(|(h, r)| self.tip_for(h, *r)).collect();
        v.sort_by(|a, b| ((a.2.cy() / 24.0).round(), a.2.x).partial_cmp(&((b.2.cy() / 24.0).round(), b.2.x)).unwrap_or(std::cmp::Ordering::Equal));
        v.dedup_by(|a, b| a.0 == b.0);
        v
    }

    fn tip_for(&self, h: &Hit, r: Rect) -> Option<(String, String, Rect)> {
        let text = match h {
            Hit::SortBtn => "Sort",
            Hit::MoreBtn => "More actions",
            Hit::SearchClear => "Clear the search",
            Hit::Star if self.detail.as_ref().is_some_and(|d| d.fav) => "Unstar",
            Hit::Star => "Star",
            Hit::More | Hit::GroupMore => "More actions",
            Hit::SidePlus(_) => "New group",
            Hit::CopyLine(_) => "Copy",
            Hit::GroupRemove(_) => "Remove from the group",
            Hit::EdRemove(_) => "Remove this line",
            Hit::EdPhotoRemove => "Remove the photo",
            _ => return None,
        };
        Some((format!("{h:?}"), text.to_string(), r))
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        let h = self.hit(x, y);
        let changed = h != self.hover;
        self.hover = h;
        changed
    }

    /// [`pointer_move`](Self::pointer_move), saying what it changed on screen: the controls the
    /// hover left and entered, when those are all it changed.
    pub fn pointer_move_redraw(&mut self, x: f32, y: f32) -> crate::ui::fx::Redraw {
        use crate::ui::fx::{hover_redraw, Redraw};
        let old = self.hover;
        if !self.pointer_move(x, y) { return Redraw::Nothing; }
        hover_redraw(old.as_ref(), self.hover.as_ref(), |h| match h {
            // rows and buttons drawn inside the rectangle they are hit by
            Hit::SideRow(_) | Hit::SideHead(_) | Hit::SidePlus(_) | Hit::ListRow(_) | Hit::NewContact | Hit::SortBtn | Hit::MoreBtn
            | Hit::Edit | Hit::More | Hit::Star => self.rect_of(*h).map(Some).ok_or(()),
            _ => Err(()),
        })
    }

    pub fn press(&mut self, x: f32, y: f32) -> Act {
        let h = self.hit(x, y);
        self.hover = h;
        self.pressed = h;
        match h {
            Some(Hit::Retry) => Act::Redraw,
            Some(Hit::Search) => { self.kb = Kb::Search; Act::Redraw }
            Some(Hit::NameField) => { self.kb = Kb::Name; Act::Redraw }
            Some(Hit::GroupAdd) => { self.kb = Kb::GroupAdd; Act::Redraw }
            Some(Hit::ListRow(i)) => {
                self.kb = Kb::List;
                if let Some(id) = self.rows.get(i).map(|r| r.id.clone()) { self.select(&id); }
                self.detail_open = true;
                Act::Redraw
            }
            Some(Hit::EdInput(n)) => { if let Mode::Edit(ed) = &mut self.mode { ed.kb = editor::Kb::Input(n); } Act::Redraw }
            Some(hit) => {
                if hit == Hit::RetryRead { self.kb = Kb::Detail(hit); }
                Act::Redraw
            }
            None => Act::None,
        }
    }

    pub fn release(&mut self, x: f32, y: f32) -> Act {
        let Some(p) = self.pressed.take() else { return Act::None };
        if self.hit(x, y) != Some(p) { return Act::Redraw; }
        let rect = self.hits.iter().rev().find(|(h, _)| *h == p).map(|x| x.1).unwrap_or_default();
        match p {
            Hit::NewContact => { self.start_new(); Act::Redraw }
            Hit::DetailBack => { self.detail_open = false; self.kb = Kb::List; Act::Redraw }
            Hit::SideRow(i) | Hit::SideHead(i) => { self.side_at = i; self.open_side(i) }
            Hit::SidePlus(_) => { self.begin_name(NameFor::NewGroup); Act::Redraw }
            Hit::SearchClear => { self.search.field_mut().clear(); contacts::search(""); self.refresh(); Act::Reload }
            Hit::SortBtn => Act::Menu(rect, self.sort_items()),
            Hit::MoreBtn => self.list_more_menu(rect),
            Hit::Email => self.write_contact(rect),
            Hit::Edit => { self.start_edit(); Act::Redraw }
            Hit::More => self.more_menu(rect),
            Hit::Star => self.detail.as_ref().map(|d| Act::Favourite { id: d.id.clone(), on: !d.fav }).unwrap_or(Act::None),
            Hit::Retry => Act::Refetch,
            Hit::RetryRead => self.retry_saved_read(),
            Hit::CopyLine(i) => self.detail.as_ref().and_then(|d| d.lines.get(i)).map(|l| Act::Copy(l.value.clone())).unwrap_or(Act::None),
            Hit::WriteLine(i) => match self.detail.as_ref().and_then(|d| d.lines.get(i)) {
                Some(l) if l.act == "mail" => Act::Write(vec![l.value.clone()]),
                Some(l) if l.act == "url" => { crate::platform::open_url(&l.value); Act::None }
                _ => Act::None,
            },
            Hit::GroupEmail => Act::Write(self.gdata.as_ref().map(|g| g.members.iter().filter(|m| !m.2.is_empty()).map(|m| m.2.clone()).collect()).unwrap_or_default()),
            Hit::GroupRename => { if let Some(g) = self.gdata.as_ref().map(|g| g.id.clone()) { self.begin_name(NameFor::Rename(g)); } Act::Redraw }
            Hit::GroupMore => self.group_more_menu(rect),
            Hit::GroupRemove(i) => match self.gdata.as_ref().and_then(|g| g.members.get(i).map(|m| (g.id.clone(), m.0.clone()))) {
                Some((group, contact)) => Act::Member { group, contact, on: false },
                None => Act::None,
            },
            Hit::Suggest(i) => self.add_suggested(i),
            Hit::DupMerge(n) => Act::Merge(Some(n)),
            Hit::DupMergeAll => Act::Merge(None),
            Hit::DupInclude(g, i) => {
                if let Some(id) = self.dupes.get(g).and_then(|cards| cards.get(i)).and_then(|c| c["id"].as_str()) {
                    if !self.excluded_dupes.remove(id) { self.excluded_dupes.insert(id.to_owned()); }
                    self.dupe_names.remove(id);
                }
                Act::Redraw
            }
            Hit::DupName(g, i) => {
                if let Some(cards) = self.dupes.get(g) {
                    if let Some(id) = cards.get(i).and_then(|c| c["id"].as_str()).filter(|id| !self.excluded_dupes.contains(*id)) {
                        for id in cards.iter().filter_map(|c| c["id"].as_str()) { self.dupe_names.remove(id); }
                        self.dupe_names.insert(id.to_owned());
                    }
                }
                Act::Redraw
            }
            Hit::ImportAll => Act::ImportRun { skip: false },
            Hit::ImportSkip => Act::ImportRun { skip: true },
            Hit::ImportCancel => { self.mode = Mode::View; Act::Redraw }
            Hit::ImportBook => match &self.mode {
                Mode::Import(review) => Act::Menu(rect, review.books.iter().map(|(id, name)| {
                    let mut item = mi(name, MenuCmd::ImportBook(id.clone()));
                    item.checked = review.book.as_ref() == Some(id);
                    item
                }).collect()),
                _ => Act::None,
            },
            Hit::NameOk => self.commit_name(),
            Hit::NameCancel => { self.name_edit = None; self.kb = Kb::List; Act::Redraw }
            Hit::EdSave => self.save(),
            Hit::EdCancel => self.cancel_edit(),
            Hit::EdKind(i) => match &self.mode { Mode::Edit(ed) => Act::Menu(rect, ed.kind_menu(i).into_iter().map(|(l, c, on)| MenuItem { label: l, cmd: c, checked: on, danger: false, sep: false }).collect()), _ => Act::None },
            Hit::EdRemove(i) => { if let Mode::Edit(ed) = &mut self.mode { ed.remove(i); } Act::Redraw }
            Hit::EdAdd(s) => {
                if let Mode::Edit(ed) = &mut self.mode {
                    if s == "category" { ed.add_category(); } else { ed.add(s); }
                }
                Act::Redraw
            }
            Hit::EdPhoto => Act::PickPhoto,
            Hit::EdPhotoRemove => { if let Mode::Edit(ed) = &mut self.mode { ed.remove_photo(); } Act::Redraw }
            Hit::EdBook => match &self.mode {
                Mode::Edit(ed) => Act::Menu(rect, ed.books.iter().map(|(id, n)| MenuItem { label: n.clone(), cmd: MenuCmd::Book(id.clone()), checked: ed.book.as_deref() == Some(id), danger: false, sep: false }).collect()),
                _ => Act::None,
            },
            Hit::EdGroups => match &self.mode {
                Mode::Edit(ed) => Act::Menu(rect, ed.groups.iter().map(|g| MenuItem { label: g.1.clone(), cmd: MenuCmd::EdGroup(g.0.clone()), checked: g.3, danger: false, sep: false }).collect()),
                _ => Act::None,
            },
            Hit::EdCategories => match &self.mode {
                Mode::Edit(ed) => Act::Menu(rect, ed.category_menu().into_iter()
                    .map(|(label, cmd, checked)| MenuItem { label, cmd, checked, danger: false, sep: false }).collect()),
                _ => Act::None,
            },
            _ => Act::None,
        }
    }

    pub(super) fn cancel_press(&mut self) -> bool { self.pressed.take().is_some() }

    /// Shift+F10 or the Menu key on the list: the selected contact's menu beside its row, the row
    /// outlined as a right click on it would (`ctxtarget`).
    pub fn context_key(&mut self) -> Act {
        if !matches!(self.mode, Mode::View) || self.group.is_some() { return Act::None; }
        let Some(i) = self.sel_row() else { return Act::None };
        let Some(id) = self.rows.get(i).map(|r| r.id.clone()) else { return Act::None };
        let row = self.rect_of(Hit::ListRow(i)).unwrap_or(self.list_area);
        self.ctx = Some(id.clone());
        let act = self.contact_menu(Rect::new(row.x + 80.0, row.cy(), 0.0, 0.0), &id);
        if matches!(act, Act::None) { self.ctx = None; }
        act
    }

    /// A right click: on a list row it opens that contact's menu, the row outlined as its target;
    /// the selection and the details stay as they are.
    pub fn context(&mut self, x: f32, y: f32) -> Act {
        if self.editing() { return Act::None; }
        match self.hit(x, y) {
            Some(Hit::ListRow(i)) => {
                let Some(id) = self.rows.get(i).map(|r| r.id.clone()) else { return Act::None };
                self.ctx = Some(id.clone());
                self.contact_menu(Rect::new(x, y, 0.0, 0.0), &id)
            }
            Some(Hit::SideRow(i)) => match self.side.get(i) {
                Some(Side::Row { filter, .. }) if filter.starts_with("group:") => {
                    let id = filter["group:".len()..].to_string();
                    Act::Menu(Rect::new(x, y, 0.0, 0.0), vec![mi("Rename group", MenuCmd::RenameGroup(id.clone())), { let mut d = mi("Delete group", MenuCmd::DeleteGroup(id)); d.danger = true; d }])
                }
                _ => Act::None,
            },
            _ => Act::None,
        }
    }

    fn scroll_extents(&self) -> [super::kit::scroll::Extent; 3] {
        use super::kit::scroll::Extent;
        [
            Extent::vertical(self.side_area, self.side_height, self.side_scroll),
            Extent::vertical(self.list_area, self.list_height, self.list_scroll),
            Extent::vertical(self.detail_area, self.detail_h, self.detail_scroll),
        ]
    }

    pub(super) fn scrollbar<M: 'static>(&mut self, cx: &mut mdshared_ui::host::Cx<'_, M>, input: super::kit::scroll::Input<'_>, blocked: bool, obstructed: bool) -> bool {
        let taken = self.route_scrollbars(input, blocked, obstructed, |bar, extent, blocked| {
            if blocked {
                bar.block(cx);
                return Default::default();
            }
            input.handle(cx, bar, extent, extent.area)
        });
        if taken && self.hover.take().is_some() { cx.request_redraw_all(); }
        taken
    }

    fn route_scrollbars(
        &mut self, input: kit::scroll::Input<'_>, blocked: bool, obstructed: bool,
        mut route: impl FnMut(&mut kit::scroll::Scroll, kit::scroll::Extent, bool) -> kit::scroll::Outcome,
    ) -> bool {
        let blocked = blocked || self.text_menu_open() || self.name_edit.is_some();
        let extents = self.scroll_extents();
        let scrolls = [&mut self.side_scroll, &mut self.list_scroll, &mut self.detail_scroll];
        let editor = match &mut self.mode {
            Mode::Edit(ed) => {
                let extent = ed.scroll_extent();
                Some(((&mut ed.bar, extent), &mut ed.scroll))
            }
            _ => None,
        };
        let held = self.bars.iter().any(|bar| bar.holding())
            || editor.as_ref().is_some_and(|((bar, _), _)| bar.holding());
        // A bar that saw a press elsewhere must see the matching release to hover again.
        let releasing = matches!(input, kit::scroll::Input::Event(Event::Release { .. }));
        let mut taken = false;
        for ((bar, extent), offset) in self.bars.iter_mut().zip(extents).zip(scrolls).chain(editor) {
            if blocked || releasing || bar.holding() || (!held && !obstructed) {
                let out = route(bar, extent, blocked);
                if let Some(to) = out.offset { *offset = to as f32; }
                taken |= out.taken;
            }
        }
        taken
    }

    pub fn wheel(&mut self, x: f32, y: f32, by: f32) -> bool {
        for (area, height, scroll) in [
            (self.side_area, self.side_height, &mut self.side_scroll),
            (self.list_area, self.list_height, &mut self.list_scroll),
        ] {
            if area.contains(x, y) {
                *scroll = (*scroll + by).clamp(0.0, (height - area.h).max(0.0));
                return true;
            }
        }
        if !self.detail_area.contains(x, y) { return false; }
        if let Mode::Edit(ed) = &mut self.mode { ed.wheel(by); }
        else { self.detail_scroll = (self.detail_scroll + by).clamp(0.0, (self.detail_h - self.detail_area.h).max(0.0)); }
        true
    }

    // ---------------- text boxes ----------------

    /// A host timer of a text box's input (a drag past its ends, its menu's submenu delay). True
    /// when it was one of theirs.
    pub fn timer<M: 'static>(&mut self, cx: &mut Cx<'_, M>, name: &str, text: f32) -> bool {
        if let Mode::Edit(ed) = &mut self.mode {
            if ed.timer(cx, name, text) { return true; }
        }
        if let Some((_, f, i)) = self.name_edit.as_mut() {
            if f.on_timer(cx, i, self.name_rect, name).taken() { return true; }
        }
        if self.group_add.on_timer(cx, &mut self.group_add_input, self.gadd_rect, name).taken() { return true; }
        self.search.on_timer(cx, &mut self.search_input, self.search_rect, name).taken()
    }

    /// The view is left: every text box's drag and edit menu end, their timers are cancelled.
    pub fn text_cancel<M: 'static>(&mut self, cx: &mut Cx<'_, M>) -> bool {
        let mut any = false;
        let mut one = |cx: &mut Cx<'_, M>, i: &mut FieldInput| { any |= i.cancel(); let _ = cx.cancel_timer(i.timer()); };
        one(cx, &mut self.search_input);
        one(cx, &mut self.group_add_input);
        if let Some((_, _, i)) = self.name_edit.as_mut() { one(cx, i); }
        if let Mode::Edit(ed) = &mut self.mode {
            for inp in ed.inputs.iter_mut() { one(cx, &mut inp.i); }
            any |= crate::ui::textin::cancel_area(cx, &mut ed.notes);
        }
        any
    }

    /// The input method's rectangle: the box with the page's keyboard (the editor's, the name
    /// being typed, the group's add box, the search), through the `textin` rule.
    pub fn ime_rect<M: 'static>(&mut self, cx: &mut Cx<'_, M>, text: f32) -> Option<Rect> {
        if let Mode::Edit(ed) = &mut self.mode { return ed.ime_rect(cx, text); }
        match self.kb {
            Kb::Name => self.name_edit.as_ref().and_then(|(_, f, _)| crate::ui::textin::framed_ime(f, self.name_rect)),
            Kb::GroupAdd if self.gdata.is_some() => crate::ui::textin::framed_ime(&self.group_add, self.gadd_rect),
            Kb::Search => crate::ui::textin::framed_ime(&self.search, self.search_rect),
            _ => None,
        }
    }

    /// A text box's edit menu is open (it has the pointer).
    pub fn text_menu_open(&self) -> bool {
        self.search_input.menu_open() || self.group_add_input.menu_open() || self.name_edit.as_ref().is_some_and(|(_, _, i)| i.menu_open())
            || matches!(&self.mode, Mode::Edit(ed) if ed.text_menu_open())
    }

    /// Routes an event to the text boxes (search, the name being typed, the group's add box, the
    /// editor's). True when one took it.
    pub fn route<M: 'static>(&mut self, cx: &mut Cx<'_, M>, event: &Event, keyed: bool, text: f32) -> bool {
        if let Mode::Edit(ed) = &mut self.mode {
            if ed.route(cx, event, keyed, text) { return true; }
        }
        if let Some((_, f, i)) = self.name_edit.as_mut() {
            let r = self.name_rect;
            match f.on_event_pass(cx, i, r, keyed && self.kb == Kb::Name, event) {
                FieldOutcome::Focus => { self.kb = Kb::Name; cx.request_redraw_all(); return true; }
                o if o.taken() => return true,
                _ => {}
            }
        }
        if self.gdata.is_some() {
            let r = self.gadd_rect;
            match self.group_add.on_event_pass(cx, &mut self.group_add_input, r, keyed && self.kb == Kb::GroupAdd, event) {
                FieldOutcome::Focus => { self.kb = Kb::GroupAdd; cx.request_redraw_all(); return true; }
                FieldOutcome::Edited => { self.suggest_at = 0; return true; }
                o if o.taken() => return true,
                _ => {}
            }
        }
        if !self.editing() && self.search_rect.w > 0.0 {
            let r = self.search_rect;
            match self.search.on_event_pass(cx, &mut self.search_input, r, keyed && self.kb == Kb::Search, event) {
                FieldOutcome::Focus => { self.kb = Kb::Search; cx.request_redraw_all(); return true; }
                FieldOutcome::Edited => {
                    let q = self.search.text().to_string();
                    contacts::search(&q);
                    self.list_scroll = 0.0;
                    self.refresh();
                    cx.request_redraw_all();
                    return true;
                }
                o if o.taken() => return true,
                _ => {}
            }
        }
        false
    }

    /// The people the group's add box suggests: not yet members first filtered by what is typed.
    fn suggestions(&self) -> Vec<(String, String, String, bool)> {
        let q = self.group_add.text().trim().to_lowercase();
        let Some(g) = &self.gdata else { return vec![] };
        if q.is_empty() { return vec![]; }
        contacts::cards().iter().filter_map(|c| {
            if contacts::source(c) != g.account { return None; }
            let name = contacts::display_name(c);
            let email = contacts::first(c, "emails", "address").unwrap_or_default();
            if !(name.to_lowercase().contains(&q) || email.to_lowercase().contains(&q)) { return None; }
            let id = c["id"].as_str()?.to_string();
            Some((id.clone(), name, email, g.members.iter().any(|m| m.0 == id)))
        }).take(6).collect()
    }

    fn add_suggested(&mut self, i: usize) -> Act {
        let s = self.suggestions();
        let Some((id, _, _, member)) = s.get(i).cloned() else { return Act::None };
        if member { return Act::Say("Already in the group".into()); }
        let Some(group) = self.gdata.as_ref().map(|g| g.id.clone()) else { return Act::None };
        self.group_add.field_mut().clear();
        Act::Member { group, contact: id, on: true }
    }

    // ---------------- keys ----------------

    /// The sidebar's keys (it has its own stop): Up and Down walk the rows and open them.
    pub fn side_key(&mut self, name: &KeyName, mods: Mods) -> Act {
        if !matches!(self.mode, Mode::View) { return Act::Unused; }
        if mods.ctrl || mods.alt { return Act::Unused; }
        let n = self.side.len();
        let step = |from: usize, d: i64, s: &Page| -> Option<usize> {
            let mut i = from as i64 + d;
            while i >= 0 && (i as usize) < n { if s.side_target(i as usize) { return Some(i as usize); } i += d; }
            None
        };
        match name {
            KeyName::Down => { if let Some(i) = step(self.side_at, 1, self) { self.side_at = i; return self.open_if_filter(i); } Act::Redraw }
            KeyName::Up => { if let Some(i) = step(self.side_at, -1, self) { self.side_at = i; return self.open_if_filter(i); } Act::Redraw }
            KeyName::Home => { if let Some(i) = step(0, 0, self).or_else(|| step(0, 1, self)) { self.side_at = i; return self.open_if_filter(i); } Act::Redraw }
            KeyName::End => { if let Some(i) = step(n, -1, self) { self.side_at = i; return self.open_if_filter(i); } Act::Redraw }
            KeyName::Enter | KeyName::Space => { let i = self.side_at; self.open_side(i) }
            _ => Act::Unused,
        }
    }

    fn open_if_filter(&mut self, i: usize) -> Act {
        // the import row only acts on Enter
        if matches!(self.side.get(i), Some(Side::Tool { import: true, .. })) { return Act::Redraw; }
        self.open_side(i)
    }

    pub fn key(&mut self, name: &KeyName, mods: Mods, typed: Option<&str>) -> Act {
        let _ = typed;
        if let Mode::Edit(ed) = &mut self.mode {
            return match name {
                KeyName::Escape => self.cancel_edit(),
                KeyName::Enter if mods.ctrl => self.save(),
                KeyName::Char('s') if mods.ctrl => self.save(),
                _ => match ed.key(name, mods) { Some(_) => Act::Redraw, None => Act::Unused },
            };
        }
        if let Mode::Import(_) = &self.mode {
            return match name { KeyName::Escape => { self.mode = Mode::View; Act::Redraw } KeyName::Enter => Act::ImportRun { skip: true }, _ => Act::Unused };
        }
        match self.kb {
            Kb::Name => match name {
                KeyName::Enter => return self.commit_name(),
                KeyName::Escape => { self.name_edit = None; self.kb = Kb::List; return Act::Redraw; }
                _ => return Act::Unused,
            },
            Kb::GroupAdd => match name {
                KeyName::Enter => return self.add_suggested(self.suggest_at),
                KeyName::Down => { self.suggest_at = (self.suggest_at + 1).min(self.suggestions().len().saturating_sub(1)); return Act::Redraw; }
                KeyName::Up => { self.suggest_at = self.suggest_at.saturating_sub(1); return Act::Redraw; }
                KeyName::Escape => { if self.group_add.text().is_empty() { self.kb = Kb::List; } else { self.group_add.field_mut().clear(); } return Act::Redraw; }
                _ => return Act::Unused,
            },
            Kb::Search => match name {
                KeyName::Enter | KeyName::Down => { self.kb = Kb::List; return Act::Redraw; }
                KeyName::Escape => {
                    if self.search.text().is_empty() { self.kb = Kb::List; } else { self.search.field_mut().clear(); contacts::search(""); self.refresh(); }
                    return Act::Reload;
                }
                _ => return Act::Unused,
            },
            Kb::List | Kb::Detail(_) => {}
        }
        if mods.alt { return Act::Unused; }
        if mods.ctrl {
            return match name { KeyName::Char('n') => { self.start_new(); Act::Redraw } KeyName::Char('f') => { self.kb = Kb::Search; Act::Redraw } _ => Act::Unused };
        }
        if *name == KeyName::Tab {
            if !mods.shift && self.kb == Kb::List {
                if let Some(rect) = self.rect_of(Hit::RetryRead) {
                    self.kb = Kb::Detail(Hit::RetryRead);
                    self.reveal_detail_rect(rect);
                    return Act::Redraw;
                }
            }
            if matches!(self.kb, Kb::Detail(_)) {
                self.kb = Kb::List;
                if mods.shift { return Act::Redraw; }
            }
            return Act::Unused;
        }
        if let Kb::Detail(Hit::RetryRead) = self.kb {
            match name {
                KeyName::Enter | KeyName::Space => {
                    return if self.rect_of(Hit::RetryRead).is_some() { self.retry_saved_read() } else { Act::Redraw };
                }
                KeyName::Escape => { self.kb = Kb::List; return Act::Redraw; }
                KeyName::Delete => return Act::Unused,
                _ => {}
            }
        }
        let n = self.rows.len();
        let go = |s: &mut Page, i: usize| { if let Some(id) = s.rows.get(i).map(|r| r.id.clone()) { s.select(&id); } Act::Redraw };
        match name {
            KeyName::Down if n > 0 => { let i = self.sel_row().map(|i| (i + 1).min(n - 1)).unwrap_or(0); go(self, i) }
            KeyName::Up if n > 0 => { let i = self.sel_row().map(|i| i.saturating_sub(1)).unwrap_or(0); go(self, i) }
            KeyName::Home if n > 0 => go(self, 0),
            KeyName::End if n > 0 => go(self, n - 1),
            KeyName::PageDown if n > 0 => { let i = self.sel_row().map(|i| (i + 8).min(n - 1)).unwrap_or(0); go(self, i) }
            KeyName::PageUp if n > 0 => { let i = self.sel_row().map(|i| i.saturating_sub(8)).unwrap_or(0); go(self, i) }
            KeyName::Enter => { if self.group.is_none() && self.sel.is_some() { self.start_edit(); Act::Redraw } else { Act::None } }
            KeyName::Delete => {
                if let (Some(d), None) = (&self.detail, &self.group) { Act::Delete(d.id.clone()) } else { Act::None }
            }
            // a single key: nothing while single-key shortcuts are off
            KeyName::Char('/') if crate::shortcuts::resolve_key(crate::shortcuts::Place::Contacts,
                crate::shortcuts::Ctx { single_keys: crate::shortcuts::single_keys_on(), ..Default::default() }, name, mods) == crate::shortcuts::Action::FocusSearch => { self.kb = Kb::Search; Act::Redraw }
            // Shift+F10 / the Menu key: the menu of the selected contact beside its row (the one right-click rule)
            KeyName::F(10) if self.kb == Kb::List && crate::shortcuts::resolve_key(crate::shortcuts::Place::Contacts, Default::default(), name, mods) == crate::shortcuts::Action::ContextMenu => self.context_key(),
            KeyName::F(5) => Act::Refetch,
            _ => Act::Unused,
        }
    }

    // ---------------- drawing ----------------

    /// Draws the sidebar in `side` and the screen in `r`.
    pub fn draw(&mut self, p: &mut Painter, cols: &Colours, side: Rect, r: Rect, m: &Metrics, focused_main: bool, focused_side: bool) {
        let pal = cols.pal;
        self.hits.clear();
        self.list_height = 0.0;
        self.detail_h = 0.0;
        self.detail_hidden.clear();
        self.draw_side(p, &pal, side, m, focused_side);
        p.fill(r, pal.page);
        let mut list = Rect::new(r.x, r.y, LIST_W.min(r.w * 0.45), r.h);
        let mut detail = Rect::new(list.right(), r.y, (r.w - list.w).max(0.0), r.h);
        // one pane wide: the list fills the view, or a contact does under a Back button (no list
        // when there is none to go back to, or an editor, an import or the contact asked for is open)
        let mut back = None;
        if self.single {
            let detail_shown = self.detail_open || !matches!(self.mode, Mode::View) || (self.rows.is_empty() && self.search.text().is_empty());
            if detail_shown {
                if matches!(self.mode, Mode::View) && !self.rows.is_empty() { back = Some(Rect::new(r.x + 8.0, r.y + 8.0, button::width_with_icon(p, "Contacts", button::Kind::Subtle), button::HEIGHT)); }
                let top = if back.is_some() { button::HEIGHT + 16.0 } else { 0.0 };
                list = Rect::new(r.x, r.y, 0.0, r.h);
                detail = Rect::new(r.x, r.y + top, r.w, (r.h - top).max(0.0));
            } else {
                list = r;
                detail = Rect::new(r.right(), r.y, 0.0, r.h);
            }
        }
        self.list_row_h = (ROW_H * m.data_row_scale).max(32.0);
        if list.w > 0.0 {
            self.draw_list(p, cols, list, m, focused_main);
            if !self.single { p.fill(Rect::new(list.right() - 1.0, list.y, 1.0, list.h), pal.line); }
        } else {
            // no list on screen: its search box takes no pointer and no keys
            self.list_area = Rect::default();
            self.search_rect = Rect::default();
        }
        if let Some(b) = back {
            kit::button(p, &pal, control_key(Hit::DetailBack), b, Some(icons::CHEV_LEFT), "Contacts", button::Kind::Subtle.into(), self.ix(Hit::DetailBack));
            self.hits.push((Hit::DetailBack, b));
            p.fill(Rect::new(r.x, r.y + b.h + 15.0, r.w, 1.0), pal.line);
        }
        self.detail_area = detail;
        if detail.w <= 0.0 {
        } else if let Mode::Edit(ed) = &mut self.mode {
            ed.draw(p, cols, detail, m, self.hover, self.pressed, &mut self.hits, focused_main);
        } else {
            self.draw_detail(p, cols, detail, m, focused_main);
        }
        for (bar, extent) in self.bars.iter().zip(self.scroll_extents()) {
            bar.draw(p, &pal, extent, false);
        }
        // the inputs' menus, over everything
        let win = r;
        self.search_input.draw_menu(p, &pal, win);
        if let Some((_, _, i)) = self.name_edit.as_mut() { i.draw_menu(p, &pal, win); }
        self.group_add_input.draw_menu(p, &pal, win);
    }


    fn draw_side(&mut self, p: &mut Painter, pal: &Palette, side: Rect, m: &Metrics, focused: bool) {
        // folded away (the window narrow, or by hand): no sidebar, and nothing of it drawn at the corner
        if side.w <= 0.0 { self.side_area = Rect::default(); return; }
        let s = layout::side_parts(side, m, false, false);
        // New contact (the accent button where Compose stands)
        let w = (10.0 + 16.0 + 6.0 + p.measure(Face::Semibold, button::TEXT, "New contact") + 24.0 + 10.0).round();
        let nb = Rect::new(s.compose.x, s.compose.y, w.min(s.compose.w.max(w)), s.compose.h);
        kit::button(p, pal, control_key(Hit::NewContact), nb, Some(icons::PLUS), "New contact", button::Kind::Primary.into(), self.ix(Hit::NewContact));
        self.hits.push((Hit::NewContact, nb));
        let area = Rect::new(s.tree.x, s.tree.y, s.tree.w, (side.bottom() - s.tree.y - 8.0).max(0.0));
        self.side_area = area;
        let total: f32 = self.side.iter().map(|e| match e { Side::Head { .. } => 32.0 + 4.0, Side::Sep => 21.0, _ => m.row_pitch }).sum();
        self.side_height = total;
        self.side_scroll = self.side_scroll.min((total - area.h).max(0.0));
        let clip = p.clip(area);
        let mut y = area.y - self.side_scroll;
        for i in 0..self.side.len() {
            match self.side[i].clone() {
                Side::Head { title, plus, folded } => {
                    y += 4.0;
                    let b = Rect::new(area.x, y, area.w, 32.0);
                    y += 32.0;
                    if b.bottom() < area.y || b.y > area.bottom() { continue; }
                    kit::fill(p, control_key(Hit::SideHead(i)), b, tk::RADIUS_CARD, pal.hover, pal.press, self.ix(Hit::SideHead(i)));
                    p.icon(if folded { icons::CHEV_RIGHT } else { icons::DOWN }, 12.0, b.x + 16.0, b.cy(), pal.muted);
                    p.text(Face::Semibold, m.text_secondary, b.x + 30.0, b.cy(), &title, pal.muted, b.w - 70.0);
                    self.hits.push((Hit::SideHead(i), b));
                    if plus {
                        let pb = Rect::new(b.right() - 30.0, b.cy() - 12.0, 24.0, 24.0);
                        kit::fill(p, control_key(Hit::SidePlus(i)), pb, tk::RADIUS, pal.hover, pal.press, self.ix(Hit::SidePlus(i)));
                        p.icon(icons::PLUS, 12.0, pb.cx(), pb.cy(), pal.muted);
                        self.hits.push((Hit::SidePlus(i), pb));
                    }
                }
                Side::Sep => {
                    y += 10.0;
                    p.fill(Rect::new(area.x + 6.0, y, area.w - 12.0, 1.0), pal.line);
                    y += 11.0;
                }
                Side::Row { label, icon, count, .. } | Side::Tool { label, icon, count, .. } => {
                    let b = Rect::new(area.x, y, area.w, m.row_h);
                    y += m.row_pitch;
                    if b.bottom() < area.y || b.y > area.bottom() { continue; }
                    let selected = self.side_selected(i);
                    self.hits.push((Hit::SideRow(i), b));
                    kit::row_fill(p, pal, control_key(Hit::SideRow(i)), b, selected, self.ix(Hit::SideRow(i)));
                    if focused && self.side_at == i { p.outline(b.inset(1.0), 5.0, pal.accent); }
                    p.icon(icon, m.icon, b.x + 18.0, b.cy(), if selected { pal.text } else { pal.muted });
                    let cw = if count.is_empty() { 0.0 } else { p.measure(Face::Ui, m.text_small, &count) + 8.0 };
                    p.text(Face::Ui, m.text, b.x + 36.0, b.cy() - 1.0, &label, pal.text, (b.right() - b.x - 36.0 - cw - 6.0).max(0.0));
                    if !count.is_empty() { p.text_right(Face::Ui, m.text_small, b.right() - 10.0, b.cy() - 1.0, &count, pal.muted); }
                }
            }
        }
        p.restore(clip);
    }

    fn draw_list(&mut self, p: &mut Painter, cols: &Colours, r: Rect, m: &Metrics, focused: bool) {
        let pal = cols.pal;
        // the pane head: the search box, sort, more
        let head = Rect::new(r.x, r.y, r.w, PANE_HEAD);
        let more = Rect::new(head.right() - 8.0 - 28.0, head.cy() - 14.0, 28.0, 28.0);
        let sort = Rect::new(more.x - 4.0 - 28.0, more.y, 28.0, 28.0);
        self.list_sort_hidden = sort.x - head.x < 76.0;
        let end = if self.list_sort_hidden { more.x } else { sort.x };
        let sr = Rect::new(head.x + 8.0, head.cy() - 16.0, (end - head.x - 16.0).max(0.0), 32.0);
        self.search_rect = sr;
        let on = focused && self.kb == Kb::Search;
        crate::ui::fieldstyle::draw_framed(p, &pal, sr, &mut self.search, field::Look { focused: on, ..Default::default() }, crate::ui::caret::on(on, sr));
        self.hits.push((Hit::Search, sr));
        for (rect, icon, h) in [(sort, icons::SORT, Hit::SortBtn), (more, icons::MORE, Hit::MoreBtn)] {
            if h == Hit::SortBtn && self.list_sort_hidden { continue; }
            kit::button(p, &pal, control_key(h), rect, Some(icon), "", button::Kind::Subtle.into(), self.ix(h));
            self.hits.push((h, rect));
        }
        let area = Rect::new(r.x, head.bottom(), r.w, (r.h - PANE_HEAD).max(0.0));
        self.list_area = area;
        if self.loading {
            if let Some(phase) = self.skel { skeleton::contact_rows(p, cols, area, HEAD_H, self.list_row_h, self.list_row_h + ROW_GAP, phase); }
            return;
        }
        if let Some(n) = self.note.clone().filter(|_| self.note_retry) {
            let r = crate::ui::states::load_error(p, &pal, m.text, Rect::new(area.x, area.y + 12.0, area.w, 160.0), &n, control_key(Hit::Retry), self.ix(Hit::Retry));
            self.hits.push((Hit::Retry, r));
            return;
        }
        if let Some(n) = self.note.clone().or_else(|| self.rows.is_empty().then(|| if self.search.text().is_empty() { "No contacts here yet.".to_string() } else { "No contact matches the search.".to_string() })) {
            p.text_center(Face::Ui, m.text, Rect::new(area.x, area.y + 20.0, area.w, 40.0), &n, pal.muted);
            return;
        }
        let total: f32 = self.ents.iter().map(|e| match e { Ent::Letter(_) => HEAD_H, Ent::Row(_) => self.list_row_h + ROW_GAP }).sum();
        self.list_height = total;
        self.list_scroll = self.list_scroll.clamp(0.0, (total - area.h).max(0.0));
        let clip = p.clip(area);
        let mut y = area.y - self.list_scroll;
        for e in self.ents.clone() {
            match e {
                Ent::Letter(l) => {
                    if y + HEAD_H >= area.y && y <= area.bottom() { p.text(Face::Semibold, m.text_label, area.x + 16.0, y + HEAD_H / 2.0, &l, pal.muted, 40.0); }
                    y += HEAD_H;
                }
                Ent::Row(i) => {
                    let b = Rect::new(area.x + 6.0, y, area.w - 12.0, self.list_row_h);
                    y += self.list_row_h + ROW_GAP;
                    if b.bottom() < area.y || b.y > area.bottom() { continue; }
                    let row = &self.rows[i];
                    let selected = self.sel.as_deref() == Some(row.id.as_str()) && self.group.is_none();
                    let hot = self.hover == Some(Hit::ListRow(i));
                    kit::row_fill(p, &pal, kit::key(("contacts-row", &row.id)), b, selected, kit::Ix::of(hot || self.ctx.as_deref() == Some(row.id.as_str()), hot && self.pressed == Some(Hit::ListRow(i))));
                    if selected && focused && self.kb == Kb::List { p.outline(b.inset(1.0), 5.0, pal.accent); }
                    // the row a right-click menu is open for
                    else if self.ctx.as_deref() == Some(row.id.as_str()) { super::ctxtarget::mark(p, &pal, b, 5.0); }
                    let av = Rect::new(b.x + 10.0, b.cy() - 16.0, 32.0, 32.0);
                    mlist::draw_tile(p, cols, av, &row.name, &row.initials);
                    let tx = av.right() + 10.0;
                    p.text(Face::Ui, m.text, tx, b.cy() - 9.0 * m.text_scale.max(1.0), &row.name, pal.text, b.right() - tx - 8.0);
                    let fav = self.favs.contains(&row.id);
                    let tw = b.right() - tx - if fav { 28.0 } else { 8.0 };
                    p.text(Face::Ui, m.text_small, tx, b.cy() + 9.0 * m.text_scale.max(1.0), &row.email, pal.muted, tw);
                    if fav { p.icon(icons::STAR, 13.0, b.right() - 18.0, b.cy(), pal.accent); }
                    self.hits.push((Hit::ListRow(i), b));
                }
            }
        }
        p.restore(clip);
    }

    fn draw_detail(&mut self, p: &mut Painter, cols: &Colours, r: Rect, m: &Metrics, focused: bool) {
        let pal = cols.pal;
        let (text, small) = (m.text, m.text_small);
        p.fill(r, pal.page);
        let clip = p.clip(r);
        let w = (r.w - 2.0 * PAD).clamp(0.0, 760.0);
        let x = r.x + PAD;
        let mut y = r.y + 24.0 - self.detail_scroll;
        // the import's summary, the delete question, the name being typed
        if let Mode::Import(review) = &self.mode {
            let plan = &review.plan;
            let destination = review.destination();
            p.text(Face::Semibold, m.text_title, x, y + 12.0, "Import contacts", pal.text, w);
            y += 36.0;
            p.paragraph(Face::Ui, text, x, y, w, &plan.summary, pal.muted);
            y += p.paragraph_height(Face::Ui, text, w, &plan.summary) + 8.0;
            if !plan.dupes.is_empty() {
                let t = format!("{} of them look like contacts you already have.", plan.dupes.len());
                p.text(Face::Ui, text, x, y + 10.0, &t, pal.text, w);
                y += 28.0;
            }
            let dest = Rect::new(x, y, w.min(320.0), tk::BTN_H);
            let label = destination.map(|(_, name)| format!("Import into {name}"))
                .unwrap_or_else(|| "No writable address book".into());
            if review.books.len() > 1 {
                kit::button(p, &pal, control_key(Hit::ImportBook), dest, Some(icons::DOWN), &label, kit::Role::Secondary, self.ix(Hit::ImportBook));
                self.hits.push((Hit::ImportBook, dest));
            } else {
                p.text(Face::Semibold, text, x, dest.cy(), &label, pal.text, w);
            }
            y = dest.bottom() + 16.0;
            let mut bx = x;
            for (label, kind, h) in [("Import all", button::Kind::Primary, Hit::ImportAll), ("Skip duplicates", button::Kind::Secondary, Hit::ImportSkip), ("Cancel", button::Kind::Secondary, Hit::ImportCancel)] {
                if h == Hit::ImportSkip && plan.dupes.is_empty() { continue; }
                let enabled = destination.is_some() || h == Hit::ImportCancel;
                let bw = button::width(p, label, kind);
                let br = Rect::new(bx, y, bw, tk::BTN_H_SMALL);
                kit::button(p, &pal, control_key(h), br, None, label, kind.into(), self.ix(h).disabled(!enabled));
                if enabled { self.hits.push((h, br)); }
                bx = br.right() + 8.0;
            }
            p.restore(clip);
            return;
        }
        if self.name_edit.is_some() {
            let label = if matches!(self.name_edit, Some((NameFor::Rename(_), ..))) { "Group name" } else { "New group" };
            p.text(Face::Ui, small, x, y + 16.0, label, pal.muted, 90.0);
            let ok_w = button::width(p, "OK", button::Kind::Primary);
            let cn_w = button::width(p, "Cancel", button::Kind::Secondary);
            let fr = Rect::new(x + 96.0, y, (w - 96.0 - ok_w - cn_w - 24.0).clamp(80.0, 380.0), 32.0);
            self.name_rect = fr;
            let on = focused && self.kb == Kb::Name;
            if let Some((_, f, _)) = self.name_edit.as_mut() { crate::ui::fieldstyle::draw_framed(p, &pal, fr, f, field::Look { focused: on, ..Default::default() }, crate::ui::caret::on(on, fr)); }
            self.hits.push((Hit::NameField, fr));
            let okr = Rect::new(fr.right() + 8.0, fr.y, ok_w, tk::BTN_H);
            let cr = Rect::new(okr.right() + 8.0, okr.y, cn_w, tk::BTN_H);
            kit::button(p, &pal, control_key(Hit::NameOk), okr, None, "OK", button::Kind::Primary.into(), self.ix(Hit::NameOk));
            kit::button(p, &pal, control_key(Hit::NameCancel), cr, None, "Cancel", button::Kind::Secondary.into(), self.ix(Hit::NameCancel));
            self.hits.push((Hit::NameOk, okr));
            self.hits.push((Hit::NameCancel, cr));
            y += 48.0;
        }
        if self.filter() == "dupes:" && self.group.is_none() {
            y = self.draw_dupes(p, cols, x, y, w, m);
        } else if let Some(g) = self.gdata.take() {
            y = self.draw_group(p, cols, &g, x, y, w, m, focused);
            self.gdata = Some(g);
        } else if let Some(read) = self.sel.as_ref().and_then(|id| self.saved_reads.get(id)) {
            if let SavedRead::Failed(_, error) = read {
                let message = format!("Could not refresh the contact: {error}");
                p.paragraph(Face::Ui, text, x, y, w, &message, pal.muted);
                y += p.paragraph_height(Face::Ui, text, w, &message) + 12.0;
                let kind = button::Kind::Secondary;
                let retry = Rect::new(x, y, button::width(p, "Retry", kind), tk::BTN_H_SMALL);
                kit::button(p, &pal, control_key(Hit::RetryRead), retry, None, "Retry", kind.into(), self.ix(Hit::RetryRead));
                self.hits.push((Hit::RetryRead, retry));
                y += retry.h;
            } else {
                p.text(Face::Ui, text, x, y + 10.0, "Refreshing contact…", pal.muted, w);
                y += 24.0;
            }
        } else if let Some(d) = self.detail.take() {
            y = self.draw_contact(p, cols, &d, x, y, w, m);
            self.detail = Some(d);
        } else if self.loading {
            // the first card's shape, with no words: the real detail takes its place
            if let Some(phase) = self.skel { skeleton::contact_detail(p, cols, x, y, w, phase); }
        } else {
            if self.rows.is_empty() && self.search.text().is_empty() && self.group.is_none() && contacts::current_filter().is_empty() {
                let button = crate::ui::states::Extra::Button { icon: icons::PLUS, label: "New contact", key: kit::key("contacts-empty-new"), ix: self.ix(Hit::NewContact) };
                if let Some(b) = crate::ui::states::empty(p, &pal, m, r, icons::CONTACTS, None, "No contacts yet", "Add the people you write to.", button) {
                    self.hits.push((Hit::NewContact, b));
                }
            } else {
                p.text_center(Face::Ui, text, Rect::new(r.x, r.y + 60.0, r.w, 40.0), if self.rows.is_empty() { if self.search.text().is_empty() { "No contacts here." } else { "No contact matches." } } else { "Select a contact." }, pal.muted);
            }
        }
        self.detail_h = y + self.detail_scroll - r.y + 24.0;
        self.detail_scroll = self.detail_scroll.min((self.detail_h - r.h).max(0.0));
        p.restore(clip);
        if focused {
            if let Kb::Detail(hit) = self.kb {
                if let Some((_, rect)) = self.hits.iter().find(|(h, _)| *h == hit) {
                    let clip = p.clip(r);
                    p.outline(rect.inset(1.0), 4.0, pal.accent);
                    p.restore(clip);
                }
            }
        }
        if self.busy.is_some() {
            let b = self.busy.clone().unwrap_or_default();
            let foot = Rect::new(r.x + PAD, r.bottom() - 30.0, r.w - 2.0 * PAD, 30.0);
            p.fill(Rect::new(r.x, foot.y, r.w, 1.0), pal.line);
            p.text(Face::Ui, small, foot.x, foot.cy(), &b, pal.muted, foot.w);
        }
    }

    fn detail_toolbar(&mut self, p: &mut Painter, pal: &Palette, r: Rect,
        actions: &[(Hit, &str, &str, button::Kind)], more: Hit, favourite: bool,
    ) {
        let widths: Vec<_> = actions.iter().map(|(_, _, label, kind)| {
            if label.is_empty() { 32.0 } else { button::width_with_icon(p, label, *kind) + 8.0 }
        }).collect();
        let shown = layout::toolbar_prefix(r.w, &widths, 28.0, true);
        self.detail_hidden.extend(actions[shown..].iter().map(|a| a.0));
        let mut x = r.x;
        for ((hit, icon, label, kind), width) in actions[..shown].iter().copied().zip(widths) {
            let tb = Rect::new(x, r.y, width - if hit == Hit::Star { 4.0 } else { 8.0 }, r.h);
            if hit == Hit::Star && favourite { p.rbox(tb, tk::RADIUS_CARD, pal.on); }
            kit::button(p, pal, control_key(hit), tb, Some(icon), label, kind.into(), self.ix(hit));
            if hit == Hit::Star && favourite { p.icon(icon, 14.0, tb.cx(), tb.cy(), pal.accent); }
            self.hits.push((hit, tb));
            x += width;
        }
        let tb = Rect::new(x, r.y, 28.0, r.h);
        kit::button(p, pal, control_key(more), tb, Some(icons::MORE), "", button::Kind::Subtle.into(), self.ix(more));
        self.hits.push((more, tb));
    }

    fn draw_contact(&mut self, p: &mut Painter, cols: &Colours, d: &Detail, x: f32, mut y: f32, w: f32, m: &Metrics) -> f32 {
        let pal = cols.pal;
        let (text, small) = (m.text, m.text_small);
        let av = Rect::new(x, y, 80.0, 80.0);
        if let Some(Some(pic)) = self.photos.get_mut(&d.photo_key) {
            pic.draw(p, av, (av.w * 0.23).round(), 1.0);
        } else {
            mlist::draw_tile(p, cols, av, &d.name, &initials_of(&d.name));
        }
        let tx = av.right() + 18.0;
        let scale = m.text_scale.max(1.0);
        p.text(Face::Semibold, tk::TEXT_PAGE_TITLE * m.text_scale, tx, y + 18.0 * scale, &d.name, pal.text, x + w - tx);
        if !d.subtitle.is_empty() { p.text(Face::Ui, text, tx, y + 42.0 * scale, &d.subtitle, pal.muted, x + w - tx); }
        let chip_h = 22.0 * scale;
        let mut cx_ = tx;
        for (c, group) in &d.chips {
            let cw = p.measure(Face::Ui, small, c) + if *group { 30.0 } else { 18.0 };
            if cx_ + cw > x + w { break; }
            let chip = Rect::new(cx_, y + 56.0 * scale, cw, chip_h);
            if *group { p.rbox(chip, chip_h / 2.0, pal.on); p.icon(icons::PEOPLE, 12.0, chip.x + 12.0, chip.cy(), pal.muted); } else { p.frame(chip, chip_h / 2.0, pal.page, pal.line); }
            p.text(Face::Ui, small, chip.x + if *group { 22.0 } else { 9.0 }, chip.cy(), c, pal.text, cw);
            cx_ = chip.right() + 6.0;
        }
        y += av.h.max(78.0 * scale) + 16.0;
        let mut actions = Vec::new();
        if !d.emails.is_empty() { actions.push((Hit::Email, icons::MAIL, "Email", button::Kind::Primary)); }
        actions.extend([
            (Hit::Edit, icons::EDIT, "Edit", button::Kind::Secondary),
            (Hit::Star, icons::STAR, "", button::Kind::Subtle),
        ]);
        self.detail_toolbar(p, &pal, Rect::new(x, y, w, 28.0), &actions, Hit::More, d.fav);
        y += 28.0 + 16.0;
        // the cards, two columns when there is room
        let two = w >= 520.0;
        let colw = if two { (w - 12.0) / 2.0 } else { w };
        let titles: [(&str, &[&str]); 5] = [
            ("Email addresses", &["EMAIL"]), ("Phone numbers", &["PHONE"]), ("Address", &["ADDRESS"]),
            ("More", &["DATES", "WEB", "MESSAGING & SOCIAL", "ABOUT"]), ("Related people", &["RELATED PEOPLE"]),
        ];
        let mut cards: Vec<(&str, Vec<usize>)> = vec![];
        for (t, secs) in titles {
            let idx: Vec<usize> = d.lines.iter().enumerate().filter(|(_, l)| secs.contains(&l.section.as_str())).map(|(i, _)| i).collect();
            if !idx.is_empty() { cards.push((t, idx)); }
        }
        // a grid: each row of cards is as tall as its tallest card
        let per = if two { 2 } else { 1 };
        for row in cards.chunks(per) {
            let row_h = row.iter().map(|(_, idx)| Self::card_h(d, idx)).fold(0.0f32, f32::max);
            for (c, (title, idx)) in row.iter().enumerate() {
                let cx0 = x + c as f32 * (colw + 12.0);
                self.draw_card(p, cols, Rect::new(cx0, y, colw, row_h), title, idx, d, m);
            }
            y += row_h + 12.0;
        }
        // notes, full width
        for n in d.lines.iter().filter(|l| l.section == "NOTES") {
            let ph = p.paragraph_height(Face::Ui, small, w - 28.0, &n.value);
            let h = CARD_HEAD + ph + 18.0;
            let r = Rect::new(x, y, w, h);
            p.frame(r, tk::RADIUS_POPUP, cols.card_fill(), pal.line);
            p.text(Face::Semibold, text, r.x + 14.0, r.y + CARD_HEAD / 2.0, "Notes", pal.text, r.w - 28.0);
            p.fill(Rect::new(r.x, r.y + CARD_HEAD - 1.0, r.w, 1.0), pal.line);
            p.paragraph(Face::Ui, small, r.x + 14.0, r.y + CARD_HEAD + 8.0, r.w - 28.0, &n.value, pal.text);
            y += h + 12.0;
        }
        y
    }

    /// One card of the detail: a heading and its lines; the height it took.
    /// The row heights of a card's lines.
    fn line_hs(d: &Detail, idx: &[usize]) -> Vec<f32> {
        idx.iter().map(|&i| d.lines[i].value.lines().count().max(1) as f32 * LINE_H + 12.0).collect()
    }

    /// A card's own height.
    fn card_h(d: &Detail, idx: &[usize]) -> f32 { CARD_HEAD + Self::line_hs(d, idx).iter().sum::<f32>() }

    fn contact_grid() -> PropGrid {
        PropGrid::new()
            .with_label_size(11.0).with_label_tone(Tone::Muted)
            .with_note_size(11.0).with_note_tone(Tone::Muted)
            .with_lead_icon_size(12.0).with_lead_icon_tone(Tone::Muted)
            .with_button_icon_size(12.0).with_button_icon_tone(Tone::Muted)
    }

    /// One card; `r.h` is the height to fill (the grid row's), at least its own.
    fn draw_card(&mut self, p: &mut Painter, cols: &Colours, r: Rect, title: &str, idx: &[usize], d: &Detail, m: &Metrics) -> f32 {
        let pal = cols.pal;
        let style = Self::contact_grid();
        let label_w = idx.iter().map(|&i| {
            let line = &d.lines[i];
            let lead = if line.act == "mail" { style.lead_width() } else { 0.0 };
            p.measure(Face::Ui, style.label_size(), &line.label).ceil() + lead + 4.0
        })
            .fold(60.0_f32, f32::max).min((r.w * 0.4).max(60.0));
        let hs = Self::line_hs(d, idx);
        let total = Self::card_h(d, idx).max(r.h);
        let box_ = Rect::new(r.x, r.y, r.w, total);
        p.frame(box_, tk::RADIUS_POPUP, cols.card_fill(), pal.line);
        p.text(Face::Semibold, m.text, box_.x + 14.0, box_.y + CARD_HEAD / 2.0, title, pal.text, box_.w - 28.0);
        let mut y = box_.y + CARD_HEAD;
        for (k, &i) in idx.iter().enumerate() {
            let l = &d.lines[i];
            let rr = Rect::new(box_.x, y, box_.w, hs[k]);
            p.fill(Rect::new(rr.x, rr.y, rr.w, 1.0), pal.line);
            let mut palette = pal;
            if l.tint == "rose" { palette.text = pal.accent; }
            let icon = match l.section.as_str() {
                "DATES" => Some(CAKE),
                "WEB" => Some(GLOBE),
                _ if l.act == "mail" => Some(glyph::MAIL),
                _ => None,
            };
            let icon_only = matches!(l.section.as_str(), "DATES" | "WEB");
            let lead_w = if icon_only { style.lead_width() } else { label_w };
            let clickable = matches!(l.act.as_str(), "mail" | "url");
            let hit = Hit::WriteLine(i);
            let mut grid = Self::contact_grid().with_columns(lead_w, if icon_only { 2.0 } else { 14.0 });
            if l.value.lines().count() <= 1 || clickable { grid = grid.with_overflow(propgrid::Overflow::Ellipsis); }
            let label = if icon_only { "" } else { l.label.as_str() };
            let entry = if clickable { grid.link_row(label, &l.value) } else { grid.row(label, &l.value) };
            if let Some(icon) = icon { grid.set_lead_icon(entry, Some(icon)); }
            if l.section == "DATES" { grid.set_note(entry, &l.label); }
            let copy = matches!(l.act.as_str(), "mail" | "tel");
            if copy { grid.set_button(entry, Some(IconButton::new(COPY_SMALL, "Copy"))); }
            let line_h = propgrid::line_height(p);
            let right_pad = if copy { 11.0 } else { 14.0 };
            let layout = propgrid::measure(p, &palette, &grid, rr.x + 14.0, rr.y + 17.0 - line_h / 2.0, rr.w - 14.0 - right_pad);
            let parts = grid.parts(&layout, entry);
            if let Some(place) = layout.place(entry).filter(|_| clickable) {
                self.hits.push((hit, place.value));
                if self.hover == Some(hit) { grid.hover(&layout, place.value.cx(), place.value.cy()); }
                if self.pressed == Some(hit) {
                    grid.press(&layout, &[], place.value.cx(), place.value.cy(), Mods::default(), 1);
                }
            }
            if let Some(button) = parts.button {
                self.hits.push((Hit::CopyLine(i), button.inset(-3.0)));
                if self.hover == Some(Hit::CopyLine(i)) { grid.hover(&layout, button.cx(), button.cy()); }
            }
            let clip = p.clip(rr);
            propgrid::draw(p, &palette, &grid, &layout, false);
            p.restore(clip);
            y += hs[k];
        }
        total
    }

    fn draw_group(&mut self, p: &mut Painter, cols: &Colours, g: &GroupData, x: f32, mut y: f32, w: f32, m: &Metrics, focused: bool) -> f32 {
        let pal = cols.pal;
        let (text, small) = (m.text, m.text_small);
        let av = Rect::new(x, y, 56.0, 56.0);
        p.rbox(av, tk::RADIUS_TILE_LG, cols.tile(&g.name));
        p.icon(icons::PEOPLE, 24.0, av.cx(), av.cy(), tk::INK_WHITE);
        let sub = format!("{} member{}{}", g.members.len(), if g.members.len() == 1 { "" } else { "s" }, if g.book.is_empty() { String::new() } else { format!(" \u{b7} {}", g.book) });
        p.text(Face::Semibold, tk::TEXT_PAGE_TITLE, av.right() + 16.0, y + 18.0, &g.name, pal.text, x + w - av.right() - 16.0);
        p.text(Face::Ui, text, av.right() + 16.0, y + 42.0, &sub, pal.muted, x + w - av.right() - 16.0);
        y = av.bottom() + 16.0;
        let mut actions = Vec::new();
        if g.members.iter().any(|m| !m.2.is_empty()) {
            actions.push((Hit::GroupEmail, icons::MAIL, "Email the group", button::Kind::Primary));
        }
        actions.push((Hit::GroupRename, icons::EDIT, "Rename", button::Kind::Secondary));
        self.detail_toolbar(p, &pal, Rect::new(x, y, w, 28.0), &actions, Hit::GroupMore, false);
        y += 28.0 + 14.0;
        // the add box, its suggestions under it
        let fr = Rect::new(x, y, w, 32.0);
        self.gadd_rect = fr;
        let on = focused && self.kb == Kb::GroupAdd;
        crate::ui::fieldstyle::draw_framed(p, &pal, fr, &mut self.group_add, field::Look { focused: on, ..Default::default() }, crate::ui::caret::on(on, fr));
        self.hits.push((Hit::GroupAdd, fr));
        y += 32.0 + 14.0;
        // the members
        let rows_h = 46.0;
        let list_h = (g.members.len() as f32 * rows_h).max(rows_h);
        let card = Rect::new(x, y, w, list_h);
        p.frame(card, tk::RADIUS_POPUP, cols.card_fill(), pal.line);
        if g.members.is_empty() { p.text_center(Face::Ui, small, card, "No members yet. Type a name above to add one.", pal.muted); }
        for (i, mem) in g.members.iter().enumerate() {
            let rr = Rect::new(card.x, card.y + i as f32 * rows_h, card.w, rows_h);
            if i > 0 { p.fill(Rect::new(rr.x, rr.y, rr.w, 1.0), pal.line); }
            let av = Rect::new(rr.x + 14.0, rr.cy() - 14.0, 28.0, 28.0);
            mlist::draw_tile(p, cols, av, &mem.1, &initials_of(&mem.1));
            p.text(Face::Ui, text, av.right() + 10.0, rr.cy() - 8.0, &mem.1, pal.text, rr.w - 120.0);
            p.text(Face::Ui, small, av.right() + 10.0, rr.cy() + 9.0, &mem.2, pal.muted, rr.w - 120.0);
            let xb = Rect::new(rr.right() - 8.0 - 28.0, rr.cy() - 14.0, 28.0, 28.0);
            kit::button(p, &pal, control_key(Hit::GroupRemove(i)), xb, Some(icons::CROSS), "", button::Kind::Subtle.into(), self.ix(Hit::GroupRemove(i)));
            self.hits.push((Hit::GroupRemove(i), xb));
        }
        let end = card.bottom() + 12.0;
        // the suggestions float over the members
        let sug = self.suggestions();
        if !sug.is_empty() && on {
            let sh = sug.len() as f32 * 34.0 + 8.0;
            let sr = Rect::new(x, fr.bottom() + 4.0, w.min(380.0), sh);
            crate::ui::elevation::mid(p, sr, 8.0, pal.dark);
            p.frame(sr, tk::RADIUS_POPUP, pal.popup, pal.popup_line);
            for (i, (_, name, email, member)) in sug.iter().enumerate() {
                let rr = Rect::new(sr.x + 4.0, sr.y + 4.0 + i as f32 * 34.0, sr.w - 8.0, 34.0);
                if i == self.suggest_at.min(sug.len() - 1) { p.rbox(rr, tk::RADIUS, pal.hover); }
                else { kit::fill(p, control_key(Hit::Suggest(i)), rr, tk::RADIUS, pal.hover, pal.press, self.ix(Hit::Suggest(i))); }
                let ink = if *member { pal.faint } else { pal.text };
                mlist::draw_tile(p, cols, Rect::new(rr.x + 8.0, rr.cy() - 10.0, 20.0, 20.0), name, &initials_of(name));
                p.text(Face::Ui, text, rr.x + 36.0, rr.cy(), name, ink, rr.w - 200.0);
                let hint = if *member { "already in the group".to_string() } else { email.clone() };
                p.text_right(Face::Ui, small, rr.right() - 8.0, rr.cy(), &hint, pal.muted);
                self.hits.push((Hit::Suggest(i), rr));
            }
        }
        end
    }

    fn selected_dupes(&self, group: usize) -> Vec<Value> {
        self.dupes.get(group).into_iter().flatten()
            .filter(|card| card["id"].as_str().is_some_and(|id| !self.excluded_dupes.contains(id)))
            .cloned().collect()
    }

    fn dupe_selection(&self, selected: &[Value]) -> Option<contact_merge::Selection> {
        if !matches!(contact_merge::find_groups(selected).as_slice(), [ids] if ids.len() == selected.len()) { return None; }
        let ids: Vec<_> = selected.iter().filter_map(|c| c["id"].as_str().map(str::to_owned)).collect();
        let name_from = ids.iter().find(|id| self.dupe_names.contains(id.as_str())).cloned();
        Some(contact_merge::Selection { ids, name_from })
    }

    fn merge_block(&self, selection: &contact_merge::Selection, cards: &[Value]) -> Option<String> {
        if let Some((_, reason)) = self.merge_blocks.iter().find(|(blocked, _)| blocked == selection) {
            return Some(reason.clone());
        }
        contacts_x::merge_plan(cards, &[], selection.name_from.as_deref()).err()
    }

    pub fn merge_candidates(&self, group: Option<usize>) -> Vec<contact_merge::Selection> {
        match group {
            Some(group) => self.merge_selections(Some(group)),
            None if self.can_merge_all() => self.dupes.iter().filter_map(|cards| self.dupe_selection(cards)).collect(),
            None => Vec::new(),
        }
    }

    pub fn merge_selections(&self, group: Option<usize>) -> Vec<contact_merge::Selection> {
        let enabled = |cards: &[Value]| {
            self.dupe_selection(cards).filter(|selection| self.merge_block(selection, cards).is_none())
        };
        match group {
            Some(group) => enabled(&self.selected_dupes(group)).into_iter().collect(),
            None if self.excluded_dupes.is_empty() => {
                self.dupes.iter().filter_map(|cards| enabled(cards)).collect()
            }
            None => Vec::new(),
        }
    }

    fn can_merge_all(&self) -> bool {
        !self.merge_selections(None).is_empty()
    }

    pub(crate) fn set_merge_blocks(&mut self, blocks: Vec<(contact_merge::Selection, String)>) {
        self.merge_blocks = blocks;
    }

    pub(crate) fn show_merge_report(&mut self, lines: Vec<String>) {
        self.merge_report = lines;
        self.detail_scroll = 0.0;
    }

    fn draw_dupes(&mut self, p: &mut Painter, cols: &Colours, x: f32, mut y: f32, w: f32, m: &Metrics) -> f32 {
        use mdshared_ui::gfx::Wrap;
        let pal = cols.pal;
        let (text, small) = (m.text, m.text_small);
        let viewport = self.detail_area;
        let visible = |r: Rect| {
            let left = r.x.max(viewport.x);
            let top = r.y.max(viewport.y);
            let width = r.right().min(viewport.right()) - left;
            let height = r.bottom().min(viewport.bottom()) - top;
            (width > 0.0 && height > 0.0).then(|| Rect::new(left, top, width, height))
        };
        p.text(Face::Semibold, tk::TEXT_PAGE_TITLE, x, y + 16.0, "Duplicates", pal.text, w);
        y += 40.0;
        for line in &self.merge_report {
            let height = p.paragraph_height_wrapped(Face::Ui, text, w, line, Wrap::Anywhere);
            p.paragraph_wrapped(Face::Ui, text, x, y, w, line, pal.text, Wrap::Anywhere);
            y += height + 8.0;
        }
        if self.dupes.is_empty() {
            p.text(Face::Ui, text, x, y + 10.0, "No duplicate contacts found.", pal.muted, w);
            return y + 30.0;
        }
        if self.can_merge_all() {
            let label = "Merge all";
            let ar = Rect::new(x, y, button::width_with_icon(p, label, button::Kind::Primary), 28.0);
            kit::button(p, &pal, control_key(Hit::DupMergeAll), ar, Some(MERGE), label, kit::Role::Primary, self.ix(Hit::DupMergeAll));
            if let Some(rect) = visible(ar) { self.hits.push((Hit::DupMergeAll, rect)); }
            y += 42.0;
        }
        for (g, cards) in self.dupes.iter().enumerate() {
            let evidence = contact_merge::match_evidence(cards);
            let labels = contacts_x::duplicate_labels(cards);
            let selected = self.selected_dupes(g);
            let conflict = contact_merge::conflicting_names(&selected);
            let selection = self.dupe_selection(&selected);
            let block = selection.as_ref().and_then(|selection| self.merge_block(selection, &selected));
            let enabled = selection.is_some() && block.is_none();
            let merge = Hit::DupMerge(g);
            let label = format!("Merge {}", selected.len());
            let mw = button::width(p, &label, button::Kind::Secondary);
            let mr = Rect::new(x + w - mw, y, mw, 28.0);
            kit::button(p, &pal, control_key(merge), mr, None, &label, kit::Role::Secondary, self.ix(merge).disabled(!enabled));
            if let Some(rect) = visible(mr).filter(|_| enabled) { self.hits.push((merge, rect)); }
            let needs_name = conflict && selection.as_ref().is_some_and(|selection| selection.name_from.is_none());
            let hint = if needs_name { "Choose which name to keep".into() }
                else if let Some(reason) = block { format!("Not mergeable · {reason}") }
                else if selected.len() < 2 { "Select at least two cards".into() }
                else if !enabled { "Selected cards must share a match".into() }
                else { "Uncheck any card to leave it separate".into() };
            let hint_w = (w - mw - 8.0).max(1.0);
            let hint_h = p.paragraph_height_wrapped(Face::Ui, small, hint_w, &hint, Wrap::Anywhere);
            p.paragraph_wrapped(Face::Ui, small, x, y + (28.0 - hint_h).max(0.0) / 2.0, hint_w, &hint, pal.muted, Wrap::Anywhere);
            y += 36.0_f32.max(hint_h + 8.0);
            for (i, ((card, matches), label)) in cards.iter().zip(evidence).zip(labels).enumerate() {
                let Some(id) = card["id"].as_str() else { continue };
                let included = !self.excluded_dupes.contains(id);
                let tx = x + 44.0;
                let body_w = (w - 54.0).max(1.0);
                let choose = conflict && included && contact_merge::has_name(card);
                let choice = if self.dupe_names.contains(id) { "Name chosen" } else { "Keep this name" };
                let choose_w = if choose { button::width(p, choice, button::Kind::Secondary) } else { 0.0 };
                let name_w = (body_w - choose_w - 6.0).max(1.0);
                let name_h = p.paragraph_height_wrapped(Face::Semibold, text, name_w, &label.name, Wrap::Anywhere);
                let detail_y = y + (name_h + 10.0).max(28.0);
                let extra = contacts_x::card_summary(card);
                let detail = label.details.iter().chain([&label.book])
                    .chain(extra.iter().filter(|value| !label.details.contains(value)))
                    .map(String::as_str).chain(label.preferred_name.then_some("More detailed name"))
                    .collect::<Vec<_>>().join(" · ");
                let detail_h = p.paragraph_height_wrapped(Face::Ui, small, body_w, &detail, Wrap::Anywhere);
                let reasons_y = detail_y + detail_h + 5.0;
                let reasons = format!("Matches  {}", matches.join("  /  "));
                let reason_h = p.paragraph_height(Face::Ui, small, body_w, &reasons);
                let rr = Rect::new(x, y, w, (reasons_y - y + reason_h + 9.0).max(76.0));
                if let Some(hit_rect) = visible(rr) {
                    p.frame(rr, tk::RADIUS_CARD, cols.card_fill(), pal.line);
                    let include = Hit::DupInclude(g, i);
                    kit::fill(p, control_key(include), rr.inset(1.0), tk::RADIUS_CARD, pal.hover, pal.press, self.ix(include));
                    self.hits.push((include, hit_rect));
                    let check = Rect::new(x + 2.0, y + 1.0, 36.0, rr.h - 2.0);
                    mdshared_ui::table::draw_check(p, &pal, check, mdshared_ui::check::Tick::new(included));
                    p.paragraph_wrapped(Face::Semibold, text, tx, y + 6.0, name_w, &label.name,
                        if included { pal.text } else { pal.muted }, Wrap::Anywhere);
                    p.paragraph_wrapped(Face::Ui, small, tx, detail_y, body_w, &detail, pal.muted, Wrap::Anywhere);
                    p.paragraph(Face::Ui, small, tx, reasons_y, body_w, &reasons, pal.muted);
                    if choose {
                        let hit = Hit::DupName(g, i);
                        let rect = Rect::new(rr.right() - choose_w - 8.0, y + 4.0, choose_w, 24.0);
                        kit::button(p, &pal, control_key(hit), rect, None, choice, kit::Role::Secondary, self.ix(hit));
                        if let Some(rect) = visible(rect) { self.hits.push((hit, rect)); }
                    }
                }
                y += rr.h + 4.0;
            }
            y += 12.0;
        }
        y
    }

    // ---------------- automation ----------------

    pub fn rect_of(&self, h: Hit) -> Option<Rect> { self.hits.iter().find(|x| x.0 == h).map(|x| x.1) }
    pub fn side_len(&self) -> usize { self.side.len() }
    pub fn side_label(&self, i: usize) -> String {
        match self.side.get(i) {
            Some(Side::Row { label, count, .. } | Side::Tool { label, count, .. }) => format!("{label}{}", if count.is_empty() { String::new() } else { format!(" ({count})") }),
            Some(Side::Head { title, .. }) => format!("[{title}]"),
            _ => "-".into(),
        }
    }
    pub fn side_is_target(&self, i: usize) -> bool { self.side_target(i) }
    pub fn open_side_at(&mut self, i: usize) -> Act { self.side_at = i; self.open_side(i) }
    pub fn detail_name(&self) -> Option<String> { self.detail.as_ref().map(|d| d.name.clone()).or_else(|| self.gdata.as_ref().map(|g| g.name.clone())) }
    pub fn dupe_count(&self) -> usize { self.dupes.len() }
    /// The title row's search: the list is filtered by it (the pane's own box shows it too).
    pub fn set_query(&mut self, q: &str) {
        self.search.field_mut().set_text(q);
        contacts::search(q);
        self.list_scroll = 0.0;
        self.refresh();
    }
    /// A photo kept on the server that the window should fetch: (key, card).
    pub fn photo_wanted(&mut self) -> Option<(String, Value)> { self.want_photo.take() }
    pub fn photo_loaded(&mut self, key: String, r: Option<crate::ui_types::Raster>) {
        self.photos.insert(key, r.and_then(|r| to_picture(&r)));
    }
    pub fn write_contact(&self, anchor: Rect) -> Act {
        let Some(detail) = &self.detail else { return Act::None; };
        if let Some(address) = &detail.preferred_email { return Act::Write(vec![address.clone()]); }
        if detail.emails.len() <= 1 {
            return Act::Write(detail.emails.iter().map(|(_, address)| address.clone()).collect());
        }
        Act::Menu(anchor, detail.emails.iter().map(|(label, address)| {
            mi(&format!("{label} · {address}"), MenuCmd::Write(vec![address.clone()]))
        }).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn load() {
        contacts::install(
            vec![json!({"id": "b1", "name": "Personal", "isDefault": true})],
            vec![
                json!({"id": "c1", "uid": "u1", "name": {"full": "Ada Fernwood"}, "emails": {"e1": {"address": "ada@example.com"}}, "addressBookIds": {"b1": true}}),
                json!({"id": "c2", "uid": "u2", "name": {"full": "Basil Quarry"}, "emails": {"e1": {"address": "basil@example.org"}}, "addressBookIds": {"b1": true}}),
                json!({"id": "g1", "kind": "group", "name": {"full": "Offsite"}, "members": {"u1": true}, "addressBookIds": {"b1": true}}),
            ],
        );
        contacts::set_filter("");
        contacts::search("");
    }

    #[test]
    fn narrow_contact_detail_moves_edit_and_favourite_to_more_in_order() {
        load();
        let mut page = Page::new();
        page.refresh();
        let mut bmp = mdshared_text::Bitmap::new(520, 480);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        let r = Rect::new(366.0, 40.0, 154.0, 440.0);
        page.draw_detail(&mut painter, &Colours::new(false), r, &Metrics::DEFAULT, true);
        let more = page.hits.iter().find(|(h, _)| *h == Hit::More).unwrap().1;
        let Act::Menu(_, items) = page.more_menu(more) else { panic!("More is missing"); };
        let menus = items.iter().map(|i| &i.cmd).collect::<Vec<_>>();
        let edit = menus.iter().position(|i| matches!(i, MenuCmd::EditContact(_))).unwrap();
        let favourite = menus.iter().position(|i| matches!(i, MenuCmd::Favourite { .. })).unwrap();
        let export = menus.iter().position(|i| matches!(i, MenuCmd::ExportOne(_))).unwrap();
        assert!(edit < favourite && favourite < export);
        assert!(more.right() <= r.right());
    }

    #[test]
    fn a_hover_over_contact_rows_draws_the_rows_not_the_window() {
        let _prefs = crate::settings::CacheScope::new();
        use crate::ui::fx::Redraw;
        load();
        let mut page = Page::new();
        page.refresh();
        let mut bmp = mdshared_text::Bitmap::new(1280, 800);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        page.draw(&mut painter, &Colours::new(false), Rect::new(60.0, 40.0, 240.0, 760.0), Rect::new(300.0, 40.0, 980.0, 760.0), &Metrics::DEFAULT, true, false);
        let rows: Vec<Rect> = (0..2).filter_map(|i| page.rect_of(Hit::ListRow(i))).collect();
        assert_eq!(rows.len(), 2, "two contact rows were drawn");
        let (a, b) = (rows[0], rows[1]);
        let _ = page.pointer_move_redraw(a.cx(), a.cy());
        let Redraw::Rect(r) = page.pointer_move_redraw(b.cx(), b.cy()) else { panic!("the two rows") };
        assert!(r.y <= a.y && r.bottom() >= b.bottom());
        assert!(r.w * r.h < 0.1 * 1280.0 * 800.0, "{r:?}");
        assert_eq!(page.pointer_move_redraw(b.cx() + 1.0, b.cy()), Redraw::Nothing);
    }

    #[test]
    fn the_list_has_letters_and_the_first_contact_is_open() {
        load();
        let mut p = Page::new();
        p.refresh();
        assert_eq!(p.rows.len(), 2);
        assert_eq!(p.ents.iter().filter(|e| matches!(e, Ent::Letter(_))).count(), 2);
        assert_eq!(p.sel.as_deref(), Some("c1"));
        assert_eq!(p.detail.as_ref().map(|d| d.name.as_str()), Some("Ada Fernwood"));
    }

    #[test]
    fn contact_groups_are_hidden() {
        load();
        let mut p = Page::new();
        p.refresh();
        assert!((0..p.side_len()).all(|i| !p.side_label(i).contains("Offsite")));
        assert!(p.group.is_none());
        assert_eq!(p.rows.len(), 2);
    }

    #[test]
    fn the_editor_wants_a_name_or_an_email() {
        load();
        let mut p = Page::new();
        p.refresh();
        p.start_new();
        assert!(matches!(p.save(), Act::Redraw), "an empty form is not saved");
        let Mode::Edit(ed) = &mut p.mode else { panic!() };
        ed.inputs[1].f.field_mut().set_text("Hana");
        let Act::Save(job) = p.save() else { panic!("a named contact saves") };
        assert_eq!(job.form.given, "Hana");
    }

    #[test]
    fn an_inline_photo_is_decoded_for_the_detail() {
        use base64::Engine;
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 10, 10, 255]))).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let uri = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png.into_inner()));
        contacts::install(vec![json!({"id": "b1", "name": "P"})], vec![json!({"id": "c1", "uid": "u1", "name": {"full": "Pia"}, "media": {"m1": {"kind": "photo", "uri": uri}}, "addressBookIds": {"b1": true}})]);
        contacts::set_filter("");
        contacts::search("");
        let mut p = Page::new();
        p.refresh();
        assert!(p.photos.values().any(|x| x.is_some()));
        assert!(p.photo_wanted().is_none());
    }

    #[test]
    fn delete_requests_the_selected_contact() {
        load();
        let mut p = Page::new();
        p.refresh();
        assert_eq!(p.key(&KeyName::Delete, Mods::default(), None), Act::Delete("c1".into()));
    }
}

fn to_picture(r: &crate::ui_types::Raster) -> Option<Picture> {
    mdshared_text::image::Image::new(r.width(), r.height(), r.as_raw().clone()).map(Picture::new)
}

#[cfg(test)]
mod saved_read_tests {
    use super::*;
    use serde_json::json;

    fn page() -> Page {
        contacts::set_client(None);
        contacts::set_filter("");
        contacts::search("");
        let card = |account: &str, id: &str| json!({
            "_acc":account, "id":id, "name":{"full":id}, "emails":{"e":{"address":"bob@example.test"}}
        });
        contacts::install(vec![], vec![card("account-a", "a"), card("account-b", "b")]);
        let mut page = Page::new();
        page.refresh();
        page.select("a");
        page
    }

    fn draw(page: &mut Page) {
        let mut bitmap = mdshared_text::Bitmap::new(1280, 800);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        page.draw(&mut Painter::new(&mut bitmap, &mut gfx, 1.0), &Colours::new(false),
            Rect::new(0.0, 0.0, 240.0, 800.0), Rect::new(240.0, 0.0, 1040.0, 800.0), &Metrics::DEFAULT, true, false);
    }

    #[test]
    fn cal_4_contact_email_chooses_one_address() {
        let mut page = page();
        let mut card = contacts::card("a").unwrap();
        card["emails"]["e2"] = json!({"address":"home@example.test", "contexts":{"private":true}});
        contacts::install(vec![], vec![card.clone()]);
        page.refresh();
        assert!(matches!(page.write_contact(Rect::default()), Act::Menu(_, entries)
            if entries.len() == 2 && entries.iter().any(|item| item.label.starts_with("Personal ·"))));
        card["emails"]["e2"]["pref"] = json!(1);
        contacts::install(vec![], vec![card]);
        page.refresh();
        assert_eq!(page.write_contact(Rect::default()), Act::Write(vec!["home@example.test".into()]));
    }

    #[test]
    fn pr68_r6_7_tied_best_email_ranks_use_the_labelled_picker_in_either_order() {
        let mut page = page();
        let mut card = contacts::card("a").unwrap();
        let work = json!({"address":"work@example.test","pref":1,"contexts":{"work":true}});
        let home = json!({"address":"home@example.test","pref":1,"contexts":{"private":true}});
        for (first, second) in [(&work, &home), (&home, &work)] {
            card["emails"] = json!({"e1":first,"e2":second});
            contacts::install(vec![], vec![card.clone()]);
            page.refresh();
            assert!(matches!(page.write_contact(Rect::default()), Act::Menu(_, entries)
                if entries.len() == 2 && entries.iter().any(|item| item.label.starts_with("Work ·"))
                    && entries.iter().any(|item| item.label.starts_with("Personal ·"))));
        }
        card["emails"]["e1"]["pref"] = json!(2);
        contacts::install(vec![], vec![card]);
        page.refresh();
        assert_eq!(page.write_contact(Rect::default()), Act::Write(vec!["work@example.test".into()]));
    }

    #[test]
    fn cal_5_import_review_names_the_selected_writable_book() {
        let mut page = page();
        contacts::install(vec![
            json!({"id":"personal","name":"Personal","isDefault":true}),
            json!({"id":"work","name":"Work"}),
            json!({"id":"read-only","name":"Read-only","myRights":{"mayWrite":false}}),
        ], vec![]);
        contacts::set_filter("book:work");
        page.open_import(ImportPlan::default());
        let Mode::Import(review) = &page.mode else { panic!("import review") };
        assert_eq!(review.destination(), Some(&("work".into(), "Work".into())));
        let (id, name) = review.destination().unwrap();
        let imported = contacts_x::import_batch(&[json!({"name":{"full":"Mira"}})], &[], false, id);
        assert_eq!(imported[0]["addressBookIds"], json!({"work":true}));
        assert_eq!(contacts_x::import_message(&Ok((1, vec![])), name), "Imported 1 contact into Work");
        contacts::set_filter("book:read-only");
        page.open_import(ImportPlan::default());
        let Mode::Import(review) = &page.mode else { panic!("import review") };
        assert_eq!(review.destination(), Some(&("personal".into(), "Personal".into())));
    }

    #[test]
    fn pr68_r8_2_merge_all_only_offers_sets_that_can_merge() {
        let mut page = page();
        let card = |id, name, email, kind, gender| json!({"id":id,"kind":kind,"name":{"full":name},
            "emails":{"e":{"address":email}},"speakToAs":{"grammaticalGender":gender}});
        contacts::install(vec![], vec![
            card("a","Dana","dana@example.test","individual","neutral"),
            card("b","Dana","dana@example.test","individual","neutral"),
            card("c","Robin","robin@example.test","individual","neutral"),
            card("d","Robin","robin@example.test","org","neutral"),
            card("e","Zoe","zoe@example.test","individual","feminine"),
            card("f","Zoe","zoe@example.test","individual","masculine"),
        ]);
        contacts::set_filter("dupes:");
        page.refresh();
        draw(&mut page);
        let selected = page.merge_selections(None);
        assert_eq!(selected.len(), 1, "{selected:?}");
        assert_eq!(selected[0].ids, ["a", "b"]);
        let robin = page.dupes.iter().position(|cards| cards.iter().any(|card| card["id"] == "d")).unwrap();
        assert!(page.rect_of(Hit::DupMerge(robin)).is_none());
        assert!(page.merge_selections(Some(robin)).is_empty());
    }

    #[test]
    fn cal_7_mixed_name_duplicates_cannot_be_merged_as_a_batch() {
        let mut page = page();
        let card = |id, name| json!({"id":id,"name":{"full":name},"emails":{"e":{"address":"shared@example.test"}}});
        contacts::install(vec![], vec![card("a","Ada"), card("b","Ada"), card("c","Lena")]);
        contacts::set_filter("dupes:");
        page.refresh();
        draw(&mut page);
        assert_eq!(page.dupe_count(), 1);
        assert!(page.rect_of(Hit::DupMergeAll).is_none());
        assert!(page.merge_selections(Some(0)).is_empty());
        let evidence = contact_merge::match_evidence(&page.dupes[0]);
        assert!(evidence.iter().flatten().any(|reason| reason == "Email · shared@example.test"));
        let click = |page: &mut Page, hit| {
            let r = page.rect_of(hit).expect("drawn review control");
            page.press(r.cx(), r.cy());
            page.release(r.cx(), r.cy())
        };
        let lena = page.dupes[0].iter().position(|card| card["id"] == "c").unwrap();
        click(&mut page, Hit::DupName(0, lena));
        let all = page.merge_selections(Some(0));
        assert_eq!(all[0].name_from.as_deref(), Some("c"));
        assert_eq!(all[0].ids.len(), 3);
        let plan = contacts_x::merge_plan(&page.dupes[0], &[], Some("c")).unwrap().unwrap();
        assert!(plan.0.values().any(|updated| updated["name"]["full"] == "Lena"));
        click(&mut page, Hit::DupInclude(0, lena));
        let picked = page.merge_selections(Some(0));
        assert_eq!(picked[0].ids.iter().map(String::as_str).collect::<std::collections::BTreeSet<_>>(),
            ["a", "b"].into_iter().collect());
        assert_eq!(picked[0].name_from, None);
    }

    #[test]
    fn cal_9_positive_contact_scroll_moves_toward_the_end_of_every_pane() {
        let mut page = page();
        draw(&mut page);
        page.side_height = page.side_area.h + 100.0;
        page.list_height = page.list_area.h + 100.0;
        page.detail_h = page.detail_area.h + 100.0;
        for area in [page.side_area, page.list_area, page.detail_area] {
            assert!(page.wheel(area.cx(), area.cy(), 60.0));
        }
        assert_eq!([page.side_scroll, page.list_scroll, page.detail_scroll], [60.0; 3]);
        page.start_edit();
        let Mode::Edit(ed) = &mut page.mode else { panic!("editor") };
        for _ in 0..24 { ed.add("phone"); }
        draw(&mut page);
        assert!(page.wheel(page.detail_area.cx(), page.detail_area.cy(), 60.0));
        let Mode::Edit(ed) = &page.mode else { panic!("editor") };
        assert_eq!(ed.scroll, 60.0);
    }

    #[test]
    fn pr68_r3_1_scrolled_duplicate_rows_cannot_take_back_clicks() {
        let mut page = page();
        page.single = true;
        let cards = (0..12).map(|i| json!({"id":format!("c{i}"),"name":{"full":format!("Person {i:02}")},
            "emails":{"e":{"address":"shared@example.test"}}})).collect();
        contacts::install(vec![], cards);
        contacts::set_filter("dupes:");
        page.refresh();
        let mut bitmap = mdshared_text::Bitmap::new(620, 480);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let area = Rect::new(105.0, 40.0, 515.0, 440.0);
        let mut paint = |page: &mut Page| page.draw(&mut Painter::new(&mut bitmap, &mut gfx, 1.0),
            &Colours::new(false), Rect::default(), area, &Metrics::DEFAULT, true, false);
        paint(&mut page);
        let row = page.rect_of(Hit::ListRow(0)).unwrap();
        page.press(row.cx(), row.cy());
        page.release(row.cx(), row.cy());
        paint(&mut page);
        assert!(page.wheel(300.0, 270.0, 160.0));
        paint(&mut page);
        let back = page.rect_of(Hit::DetailBack).unwrap();
        assert_eq!(page.hit(back.cx(), back.cy()), Some(Hit::DetailBack));
        page.press(back.cx(), back.cy());
        page.release(back.cx(), back.cy());
        assert!(!page.detail_open);
        assert!(page.excluded_dupes.is_empty());
    }

    #[test]
    fn pr68_r3_3_existing_category_aliases_share_one_suggestion_and_assignment() {
        let card = |id, spelling: &str| json!({"id":id,"name":{"full":id},"keywords":{spelling:true}});
        let target = json!({"id":"t","name":{"full":"Ada"},"keywords":{"$favorite":true}});
        contacts::install(vec![], vec![card("a","Fieldwork"), card("b","fieldwork"),
            card("c","fieldwork"), target.clone()]);
        let mut editor = Editor::new(Some(&target));
        let menu = editor.category_menu();
        assert_eq!(menu.iter().map(|(name, _, _)| name.as_str()).collect::<Vec<_>>(), ["fieldwork"]);
        editor.toggle_category(menu[0].0.clone());
        editor.inputs.last_mut().unwrap().f.field_mut().set_text("FIELDWORK");
        let (form, fields) = editor.collect().unwrap();
        let saved = contacts_x::build_card(Some(&target), &form, &fields).unwrap();
        assert_eq!(saved["keywords"], json!({"$favorite":true,"fieldwork":true}));
        assert_eq!(contacts::all_keywords(), [("fieldwork".into(), 3)]);
        contacts::set_filter("kw:Fieldwork");
        assert_eq!(contacts::shown_cards().len(), 3);

        let prior = json!({"id":"p","name":{"full":"Ada"},"keywords":{"$favorite":true,"Fieldwork":true,"fieldwork":true,"Keep":true}});
        let mut editor = Editor::new(Some(&prior));
        assert!(editor.category_menu().iter().any(|(name, _, selected)| name == "fieldwork" && *selected));
        editor.toggle_category("FIELDWORK".into());
        let (mut form, fields) = editor.collect().unwrap();
        let saved = contacts_x::build_card(Some(&prior), &form, &fields).unwrap();
        assert_eq!(saved["keywords"], json!({"$favorite":true,"Keep":true}));

        form.category_changes = vec![("fieldwork".into(), true), ("Fieldwork".into(), true)];
        let saved = contacts_x::build_card(Some(&prior), &form, &fields).unwrap();
        assert_eq!(saved["keywords"], json!({"$favorite":true,"fieldwork":true,"Keep":true}));

        let imported = contacts_x::import_batch(std::slice::from_ref(&prior), &[], false, "book");
        assert_eq!(imported[0]["keywords"], json!({"$favorite":true,"Fieldwork":true,"Keep":true}));
        let merged = contact_merge::plan(&[card("a", "Fieldwork"), card("b", "fieldwork")]).unwrap();
        assert_eq!(merged.result["keywords"], json!({"Fieldwork":true}));
    }

    #[test]
    fn pr68_4_categories_come_only_from_enabled_keywords() {
        let org = json!({"id":"studio","kind":"org","name":{"full":"Studio"},"keywords":{"Client":true,"$favorite":true,"Hidden":false}});
        let person = json!({"id":"a","name":{"full":"Ada"}});
        contacts::install(vec![], vec![org.clone(), person.clone()]);
        let menu = |card: &Value| Editor::new(Some(card)).category_menu().into_iter()
            .map(|(name, _, checked)| (name, checked)).collect::<Vec<_>>();
        assert_eq!(menu(&org), [("Client".to_owned(), true)]);
        assert_eq!(menu(&person), [("Client".to_owned(), false)]);
        assert!(contacts_x::chips(&org).contains(&"Organisation".into()));
    }

    #[test]
    fn pr68_6_category_entry_reuses_existing_case() {
        let card = json!({"id":"a","name":{"full":"Ada"}});
        let other = json!({"id":"b","name":{"full":"Bob"},"keywords":{"Fieldwork":true,"Équipe":true}});
        contacts::install(vec![], vec![card.clone(), other]);
        let mut editor = Editor::new(Some(&card));
        for spelling in ["Fieldwork", "fieldwork", "éQUIPE"] {
            editor.inputs.last_mut().unwrap().f.field_mut().set_text(spelling);
            assert!(editor.add_category());
        }
        let (form, _) = editor.collect().unwrap();
        assert_eq!(form.category_changes, [("Fieldwork".into(), true), ("Équipe".into(), true)]);
    }

    #[test]
    fn pr68_9_duplicate_card_body_toggles_but_name_choice_is_separate() {
        let mut page = page();
        let card = |id, name| json!({"id":id,"name":{"full":name},"emails":{"e":{"address":"same@example.test"}}});
        contacts::install(vec![], vec![card("a","Ada"), card("b","Lena")]);
        contacts::set_filter("dupes:");
        page.refresh();
        draw(&mut page);
        let row = page.rect_of(Hit::DupInclude(0, 0)).unwrap();
        let at = (row.x + 130.0, row.cy());
        assert!(page.pointer_move(at.0, at.1));
        assert_eq!(page.hover, Some(Hit::DupInclude(0, 0)));
        let name = page.rect_of(Hit::DupName(0, 0)).unwrap();
        page.press(name.cx(), name.cy());
        page.release(name.cx(), name.cy());
        assert_eq!(page.merge_selections(Some(0))[0].ids.len(), 2);
        page.press(at.0, at.1);
        page.release(at.0, at.1);
        assert!(page.merge_selections(Some(0)).is_empty());
    }

    #[test]
    fn cal_14_contact_editor_offers_category_assignment() {
        let mut page = page();
        let card = |id, keywords| json!({"id":id,"name":{"full":id},"keywords":keywords});
        contacts::install(vec![], vec![card("a", json!({"Work":true,"$favorite":true,"hidden":false})),
            card("b", json!({"Family":true}))]);
        page.refresh();
        page.select("a");
        page.start_edit();
        draw(&mut page);
        assert!(page.rect_of(Hit::EdAdd("category")).is_some());
        let Mode::Edit(ed) = &mut page.mode else { panic!("editor") };
        assert!(ed.category_menu().iter().any(|(name, _, checked)| name == "Family" && !checked));
        ed.toggle_category("Work".into());
        ed.inputs.last_mut().unwrap().f.field_mut().set_text("New / category");
        assert!(ed.has_unsaved_changes());
        let Act::Save(job) = page.save() else { panic!("valid edit") };
        let orig = job.orig.unwrap();
        let mut patch = contacts_x::build_card(Some(&orig), &job.form, &job.fields).unwrap();
        contacts_x::patch_contact(&orig, &mut patch);
        let categories: serde_json::Map<_, _> = patch.into_iter().filter(|(key, _)| key.starts_with("keywords")).collect();
        assert_eq!(Value::Object(categories), json!({"keywords/Work":null,"keywords/New ~1 category":true}));
    }


    #[test]
    fn the_contacts_list_scrollbar_tracks_the_drawn_rows() {
        let mut page = page();
        let rows = (0..80).map(|i| json!({
            "id": format!("contact-{i}"), "name": {"full": format!("Contact {i}")}
        })).collect();
        contacts::install(vec![], rows);
        page.refresh();
        draw(&mut page);
        let extent = page.scroll_extents()[1];
        let bottom = kit::scroll::exercise_vertical_bar(&mut page.bars[1], extent);
        assert!(bottom > f64::from(page.list_area.h));
    }

    #[test]
    fn scrolling_beside_contact_forms_preserves_the_form_and_releases_every_bar() {
        use kit::scroll::Input;
        use mdshared_ui::host::Button;
        let mut page = page();
        page.start_edit();
        let Mode::Edit(ed) = &mut page.mode else { panic!("the selected contact has an editor") };
        ed.prefill("An unsaved name", "draft@example.test");

        for importing in [false, true] {
            if importing { page.open_import(ImportPlan::default()); }
            draw(&mut page);
            let row = page.rect_of(Hit::ListRow(1)).expect("other contact beside the form");
            assert_eq!(page.press(row.cx(), row.cy()), Act::None);
            assert_eq!(page.release(row.cx(), row.cy()), Act::None);
            assert_eq!(page.sel.as_deref(), Some("a"));

            // Force overflow in both panes without changing their drawn rectangles.
            page.side_height = page.side_area.h * 3.0;
            page.list_height = page.list_area.h * 3.0;
            page.side_scroll = 0.0;
            page.list_scroll = 0.0;
            let extents = page.scroll_extents();
            let (list_track, thumb) = extents[1].bar().unwrap();
            let (side_track, _) = extents[0].bar().unwrap();
            let now = std::time::Instant::now();
            let route = |page: &mut Page, event: Event| {
                page.route_scrollbars(Input::Event(&event), false, false, |bar, extent, blocked| {
                    assert!(!blocked);
                    bar.route(extent, &event, now)
                })
            };
            let x = thumb.cx();
            assert!(route(&mut page, Event::Press { x, y: thumb.cy(), button: Button::Left, clicks: 1 }));
            assert!(route(&mut page, Event::PointerMove { x, y: list_track.bottom() }));
            assert!(page.list_scroll > 0.0);
            assert!(route(&mut page, Event::Release { x, y: list_track.bottom(), button: Button::Left }));
            assert!(route(&mut page, Event::PointerMove { x: side_track.cx(), y: side_track.cy() }),
                "the sidebar bar must hover after the list bar releases");

            let y = side_track.bottom() - 1.0;
            let x = side_track.cx();
            assert!(route(&mut page, Event::Press { x, y, button: Button::Left, clicks: 1 }));
            assert!(page.side_scroll > 0.0);
            assert!(route(&mut page, Event::Release { x, y, button: Button::Left }));
            if importing { assert!(matches!(page.mode, Mode::Import(_))); }
            else { assert!(page.has_unsaved_changes()); }
        }
    }

    /// One pane wide the list fills the view; a click on a contact shows the contact under a Back
    /// button, and Back returns to the list.
    #[test]
    fn one_pane_wide_the_list_and_a_contact_take_turns() {
        let mut p = page();
        p.single = true;
        let mut bitmap = mdshared_text::Bitmap::new(520, 480);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let area = Rect::new(0.0, 0.0, 472.0, 440.0);
        let mut paint = |p: &mut Page| p.draw(&mut Painter::new(&mut bitmap, &mut gfx, 1.0), &Colours::new(false), Rect::default(), area, &Metrics::DEFAULT, true, false);
        paint(&mut p);
        let row = p.rect_of(Hit::ListRow(0)).expect("the list shows");
        assert!(row.w > 400.0, "the list is the view's width: {row:?}");
        assert!(p.rect_of(Hit::DetailBack).is_none() && p.detail_area.w <= 0.0, "no contact beside it");
        p.press(row.cx(), row.cy());
        p.release(row.cx(), row.cy());
        paint(&mut p);
        let back = p.rect_of(Hit::DetailBack).expect("a Back button over the contact");
        assert_eq!(p.search_rect.w, 0.0, "the hidden list's search box takes no pointer: it would sit under Back");
        assert!(p.rect_of(Hit::ListRow(0)).is_none() && p.detail_area.w > 400.0, "the contact is the view's width");
        p.press(back.cx(), back.cy());
        p.release(back.cx(), back.cy());
        paint(&mut p);
        assert!(p.rect_of(Hit::ListRow(0)).is_some() && p.rect_of(Hit::DetailBack).is_none(), "back at the list");
        // two panes again when the window is wide
        p.single = false;
        paint(&mut p);
        assert!(p.rect_of(Hit::ListRow(0)).is_some() && p.detail_area.w > 0.0);
    }

    /// The probe of the one right-click rule: select A, right-click B (the menu is B's, the
    /// selection stays A, B is marked), right-click the selected one (the same selection).
    #[test]
    fn context_probe_contacts() {
        let mut p = page();
        draw(&mut p);
        let row = |p: &Page, id: &str| p.rows.iter().position(|r| r.id == id).and_then(|i| p.rect_of(Hit::ListRow(i))).unwrap();
        let (b, a) = (row(&p, "b"), row(&p, "a"));
        let Act::Menu(_, items) = p.context(b.cx(), b.cy()) else { panic!("a menu") };
        assert_eq!(p.ctx.as_deref(), Some("b"));
        assert_eq!(p.sel.as_deref(), Some("a"), "A stays selected");
        assert!(items.iter().any(|i| i.cmd == MenuCmd::DeleteContact("b".into())), "B alone");
        let Act::Menu(_, items) = p.context(a.cx(), a.cy()) else { panic!("a menu") };
        assert_eq!(p.sel.as_deref(), Some("a"));
        assert!(items.iter().any(|i| i.cmd == MenuCmd::DeleteContact("a".into())), "the selection");
        // Shift+F10: the selected contact's menu, the row marked
        p.set_ctx(None);
        let shift = Mods { shift: true, ..Mods::default() };
        assert!(matches!(p.key(&KeyName::F(10), shift, None), Act::Menu(..)));
        assert_eq!(p.ctx.as_deref(), Some("a"));
    }
    #[test]
    fn failed_saved_read_keeps_the_card_locked_and_retry_installs_the_fresh_card() {
        let mut p = page();
        p.await_saved_read("a");
        let [(id, generation)] = p.start_saved_reads().try_into().unwrap();
        assert_eq!(id, "a");
        p.refresh();
        p.start_edit();
        assert!(!p.editing());
        p.finish_saved_read("a", generation, Err("Connection lost".into()));
        assert!(matches!(p.saved_reads.get("a"), Some(SavedRead::Failed(_, e)) if e == "Connection lost"));
        draw(&mut p);
        assert!(p.rect_of(Hit::RetryRead).is_some());
        p.start_edit();
        assert!(!p.editing() && p.detail.is_none());

        assert_eq!(p.key(&KeyName::Tab, Mods::default(), None), Act::Redraw);
        assert_eq!(p.key(&KeyName::Enter, Mods::default(), None), Act::RetryRead);
        let [(id, generation)] = p.start_saved_reads().try_into().unwrap();
        assert_eq!(id, "a");
        let mut card = contacts::card("a").unwrap();
        card["emails"]["e"]["address"] = json!("new@example.test");
        p.finish_saved_read("a", generation, Ok(Some(card)));
        p.start_edit();
        assert!(p.editing());
        p.close_editor();
        p.await_saved_read("a");
        let [(id, generation)] = p.start_saved_reads().try_into().unwrap();
        assert_eq!(id, "a");
        p.finish_saved_read("a", generation, Ok(None));
        assert!(contacts::card("a").is_none());
    }

    #[test]
    fn bulk_contacts_reads_unlock_the_card_and_win_over_older_targeted_results() {
        let mut p = page();
        let (early, stale) = (contacts::begin_refresh(), contacts::cards());
        p.await_saved_read("a");
        let installed = contacts::install_bulk(vec![], stale.clone(), early);
        p.confirm_bulk_read(early, &installed);
        p.refresh();
        p.start_edit();
        assert!(!p.editing(), "a bulk read started before the write cannot unlock the card");

        let [(id, targeted)] = p.start_saved_reads().try_into().unwrap();
        assert_eq!(id, "a");
        let mut fresh = stale.clone();
        fresh.iter_mut().find(|c| c["id"] == "a").unwrap()["emails"]["e"]["address"] = json!("new@example.test");
        let bulk = contacts::begin_refresh();
        let installed = contacts::install_bulk(vec![], fresh, bulk);
        p.confirm_bulk_read(bulk, &installed);
        p.refresh();
        p.start_edit();
        assert!(p.editing());
        p.close_editor();

        assert!(!p.finish_saved_read("a", targeted, Ok(stale.iter().find(|c| c["id"] == "a").cloned())));
        assert!(contacts::install_bulk(vec![], stale, early).is_empty());
        assert_eq!(contacts::card("a").unwrap()["emails"]["e"]["address"], "new@example.test");
    }

}
