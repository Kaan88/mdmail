//! The Files view (Bulwark files-app, file-browser, files-header) and the "Attach from Files"
//! picker (Bulwark file-picker-dialog): one page that draws a folder of the JMAP file storage
//! (`crate::files`, FileNode) in a rect. The window's side (workers, the server, the demo) is
//! `window/files_view.rs`; this module only draws, hit-tests and turns presses and keys into
//! [`Act`]s.
//!
//! Browse mode: the breadcrumb, a toolbar (Upload, New folder, Download, Rename, Move, Delete,
//! Trash / Restore, Refresh), the rows (name, size, modified), a quota line at the foot. Pick
//! mode: the same folders, files get a check box, and the footer has Cancel and Attach (n); it
//! keeps its own folder, so the Files view's place is left alone (Bulwark).

use super::kit;
use crate::ui::tokens as tk;
use crate::ui::textin::UndoPass;
use super::icons;
use super::layout;
use super::metrics::Metrics;
use super::skeleton;
use crate::files::{self, FileRow};
use crate::files_view::{Dir, SortKey};
use mdshared_ui::check::Tick;
use std::collections::HashSet;
use mdshared_ui::controls::button;
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::gfx::{Face, Painter, Rect, Rgb, mix};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::table::{self, Align, Column, HeaderHit, Sort, Table};
use mdshared_ui::theme::Palette;
use mdshared_ui::textfield::FieldInput;
use super::textin::{self, Field, Slot};

/// The measured sizes of the mockups' Files screens (docs/mockups/files-*.html).
const CAL_H: f32 = 52.0;
const DETAILS_W: f32 = 300.0;
const TABLE_MIN_W: f32 = 460.0;
const COMPACT_BREADCRUMB_W: f32 = 740.0;
const COL_CHECK: u32 = 0;
const COL_NAME: u32 = 1;
const COL_MODIFIED: u32 = 2;
const COL_SIZE: u32 = 3;
const COL_TYPE: u32 = 4;
const HEAD_H: f32 = 44.0;
const EDIT_H: f32 = 44.0;
const COLS_H: f32 = 26.0;
const ROW_H: f32 = 32.0;
const FOOT_H: f32 = 30.0;
const LIST_ROW_GAP: f32 = 2.0;
const LIST_ROW_H: f32 = 28.0;
const TILE_H: f32 = 168.0;
const GRID_GAP: f32 = 10.0;
const PAD: f32 = 16.0;

/// A toolbar button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool { Upload, EmptyTrash, New, NewFolder, NewFile, Download, Zip, Rename, Move, Cut, Copy, Paste, Duplicate, Delete, Trash, Restore, Refresh, Attach, Cancel, Open, Star, More, ToolbarMore, SelectionMore, Sort, SortName, SortModified, SortSize, Ancestor(usize) }

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::Upload => "Upload",
            Tool::EmptyTrash => "Empty trash",
            Tool::New => "New",
            Tool::NewFile => "New text file",
            Tool::Zip => "Download ZIP",
            Tool::NewFolder => "New folder",
            Tool::Download => "Download",
            Tool::Rename => "Rename",
            Tool::Move => "Move",
            Tool::Cut => "Cut",
            Tool::Copy => "Copy",
            Tool::Paste => "Paste",
            Tool::Duplicate => "Duplicate",
            Tool::Delete => "Delete",
            Tool::Trash => "Trash",
            Tool::Restore => "Restore",
            Tool::Refresh => "Refresh",
            Tool::Attach => "Attach",
            Tool::Cancel => "Cancel",
            Tool::Open => "Open",
            Tool::Star => "Star",
            Tool::More | Tool::ToolbarMore | Tool::SelectionMore => "More",
            Tool::Sort => "Sort",
            Tool::SortName => "Sort by name",
            Tool::SortModified => "Sort by modified",
            Tool::SortSize => "Sort by size",
            Tool::Ancestor(_) => "Parent folder",
        }
    }
    pub fn parse(s: &str) -> Option<Tool> {
        [Tool::Upload, Tool::EmptyTrash, Tool::New, Tool::NewFolder, Tool::NewFile, Tool::Download, Tool::Zip, Tool::Rename, Tool::Move, Tool::Cut, Tool::Copy, Tool::Paste, Tool::Duplicate, Tool::Delete, Tool::Trash, Tool::Restore, Tool::Refresh, Tool::Attach, Tool::Cancel, Tool::Open, Tool::Star, Tool::More, Tool::Sort, Tool::SortName, Tool::SortModified, Tool::SortSize]
            .into_iter().find(|t| t.label().eq_ignore_ascii_case(s) || format!("{t:?}").eq_ignore_ascii_case(s))
    }
}

/// What a press or a key asks of the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    None,
    Redraw,
    /// A key the page does not use.
    Unused,
    /// Pick files on disk and upload them into the folder on screen.
    Upload,
    /// Save a file where the user says.
    Download(String),
    Zip(Vec<String>),
    CancelZip,
    /// Open a file (a double click or Enter).
    Open(String),
    /// Make a folder of this name in the folder on screen.
    NewFolder(String),
    NewFile(String),
    /// Rename node (key) to the name.
    Rename(String, String),
    MoveMany(Vec<String>, String),
    MovePicker(Vec<String>, Vec<(String, String)>),
    DeleteMany(Vec<String>),
    Restore(String),
    Refresh,
    /// Pick mode: attach these files (keys).
    Attach(Vec<String>),
    /// Pick mode: closed without a pick.
    Cancel,
    /// A line for the status.
    Say(String),
    /// Paste what Cut or Copy took into the folder on screen (`files::paste_op`).
    Paste,
    /// Copy a file next to itself as "name (copy).ext" (`files::duplicate_op`).
    Duplicate(String),
    /// A menu of tools under a rect (the details' More, the sort button, a right click).
    Menu(Rect, Vec<MenuEntry>),
    SelectionMenu(Rect, Vec<MenuEntry>, MenuSelection),
}

/// The selection whose overflow actions were drawn, pinned through the lifetime of the menu.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuSelection {
    cwd: String,
    ids: Vec<String>,
}

/// One row of a menu the page asks the window for.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuEntry { pub tool: Tool, pub label: String, pub checked: bool, pub danger: bool, pub sep: bool }

impl MenuEntry {
    fn new(tool: Tool, label: &str) -> MenuEntry { MenuEntry { tool, label: label.into(), checked: false, danger: false, sep: false } }
}

/// A name being typed: a new folder, or a rename of a node.
#[derive(Clone)]
pub struct Edit {
    pub rename: Option<String>,
    text_file: bool,
    pub field: FramedField,
}

/// What the pointer can hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hit {
    Tool(Tool), Crumb(usize), CrumbOverflow, Row(usize), Check(usize), EditOk, EditCancel, Field,
    /// A sidebar row (My files, Recent, ..., a folder of the tree), its chevron, the Folders head.
    Nav(usize), NavChev(usize), NavHead,
    /// A column head, the head's check box.
    Col(usize), CheckAll,
    /// The grid (true) or the list switch, the Details button, the Details close button.
    View(bool), Info, CloseDetails, DetailsPanel,
    /// The failed load's "Try again".
    Retry,
}

/// A row of the sidebar.
#[derive(Clone, Debug, PartialEq)]
struct Nav {
    /// What opens: a folder key, "" for My files, or one of the list locations.
    loc: String,
    label: String,
    icon: &'static str,
    /// 0: a place; 1 and more: a folder of the tree.
    depth: i32,
    kids: bool,
    open: bool,
    count: String,
}

pub struct Page {
    /// The picker (Attach from Files) rather than the Files view.
    pub pick: bool,
    pub login: String,
    /// The folder on screen (a key, "" = My files, or `files::TRASH_LOC`).
    pub cwd: String,
    pub rows: Vec<FileRow>,
    pub crumbs: Vec<(String, String)>,
    pub sel: Option<usize>,
    selected_keys: HashSet<String>,
    /// The row a right-click menu is open for outside the selection (`ctxtarget`): the menu acts on it alone.
    ctx: Option<String>,
    anchor: Option<String>,
    pub thumbs: crate::files_view::Lru<Option<crate::ui_types::Raster>>,
    pub drag: mdshared_ui::dnd::Drag<Vec<String>, Hit>,
    deferred: Option<usize>,
    /// Pick mode: the files ticked (keys), across folders.
    pub picked: Vec<String>,
    pub edit: Option<Edit>,
    /// The pointer's editing of the name being typed (`ui::textin`).
    edit_in: FieldInput,
    /// Shown instead of the rows: no file storage, loading, a failed load.
    pub note: Option<String>,
    /// The note is a failed load: a "Try again" button under it (the window's retry).
    pub note_retry: bool,
    /// The nodes are on their way: the table shows its skeleton (`skel`: its phase once the load
    /// is due, None before: blank) instead of words.
    pub loading: bool,
    pub skel: Option<f32>,
    /// The quota line, when the server reports one.
    pub quota: Option<String>,
    pub separate_quota: bool,
    /// A running job ("Uploading…").
    pub busy: Option<String>,
    pub zip_progress: Option<f32>,
    pub hover: Option<Hit>,
    /// The Details panel is open (the Info button).
    pub details: bool,
    /// The tiles rather than the table.
    pub grid: bool,
    /// The sidebar's Folders section is open.
    side_open: bool,
    /// The sidebar row the keyboard is on, and whether the sidebar has the keyboard (v27).
    nav_at: usize,
    /// The title row's search text: only names containing it are listed.
    pub query: String,
    pub side_on: bool,
    nav: Vec<Nav>,
    /// The mail-style storage meter at the sidebar's foot: (used, total).
    pub meter: Option<(u64, u64)>,
    table: Table,
    detail_overlay: Option<Rect>,
    ancestor_menu: Vec<(String, String)>,
    sort: (SortKey, Dir),
    more_rect: Option<Rect>,
    toolbar_more: Option<(Rect, Vec<MenuEntry>)>,
    selection_more: Option<(Rect, Vec<MenuEntry>, MenuSelection)>,
    sort_rect: Option<Rect>,
    /// The tiles per row of the grid as last drawn.
    cols: usize,
    scroll: f32,
    pub(super) bar: crate::ui::kit::scroll::Scroll,
    hits: Vec<(Hit, Rect)>,
    list_area: Rect,
    list_row_h: f32,
    /// The pressed hit, acted on at the release over it (buttons).
    pressed: Option<Hit>,
    new_rect: Option<Rect>,
}

fn control_key(hit: Hit) -> u64 {
    kit::key(("files", hit))
}

fn file_table(count: usize, sort: (SortKey, Dir)) -> Table {
    let mut check = table::check_column(COL_CHECK);
    check.width = 44.0;
    check.min = 44.0;
    let mut columns = vec![
        check,
        Column::new(COL_NAME, "Name", 160.0).min(80.0).flex(1.0).fixed(),
        Column::new(COL_MODIFIED, "Modified", 150.0).min(130.0).fixed(),
        Column::new(COL_SIZE, "Size", 90.0).min(60.0).align(Align::Right).fixed(),
        Column::new(COL_TYPE, "Type", 120.0).min(64.0).unsortable().fixed(),
    ];
    columns.truncate(count);
    let column = match sort.0 {
        SortKey::Name => COL_NAME,
        SortKey::Modified => COL_MODIFIED,
        SortKey::Size => COL_SIZE,
    };
    let mut table = Table::new(columns);
    table.set_sort(Some(Sort { column, descending: sort.1 == Dir::Desc }));
    table
}

impl Page {
    fn ix(&self, hit: Hit) -> kit::Ix {
        kit::Ix::of(self.hover == Some(hit), self.pressed == Some(hit))
    }

    /// How far the folder is scrolled: a change of it is new pixels, not a motion.
    pub fn scroll_key(&self) -> f32 { self.scroll }

    pub fn new(pick: bool) -> Page {
        let fs = crate::files_view::settings();
        let table = file_table(5, (fs.sort_key, fs.sort_dir));
        Page { pick, login: files::view_login(), cwd: String::new(), rows: vec![], crumbs: vec![], sel: None, selected_keys: HashSet::new(), ctx: None, anchor: None, thumbs: crate::files_view::Lru::new(256, 24 * 1024 * 1024), drag: Default::default(), deferred: None, picked: vec![], edit: None,
            detail_overlay: None, ancestor_menu: vec![],
            note: None, note_retry: false, loading: false, skel: None, quota: None, separate_quota: false, busy: None, zip_progress: None, hover: None, details: pick || crate::settings::bool_pref(crate::files_view::DETAILS_KEY, true), grid: fs.grid, side_open: true, nav_at: 0, query: String::new(), side_on: false, nav: vec![], meter: None, table, sort: (fs.sort_key, fs.sort_dir), more_rect: None, toolbar_more: None, selection_more: None, sort_rect: None, cols: 1, scroll: 0.0, bar: crate::ui::kit::scroll::Scroll::new("files-bar"), hits: vec![], list_area: Rect::default(), list_row_h: LIST_ROW_H, pressed: None, new_rect: None, edit_in: textin::input("mdmail.field.files-name") }
    }

    /// Reads the folder on screen again from the nodes held in memory. A folder that went away
    /// falls back to My files.
    pub fn refresh(&mut self) {
        self.cancel_drag();
        self.hits.clear();
        if !self.is_place() && files::node(&self.cwd).is_none_or(|n| !files::is_dir(&n)) { self.cwd.clear(); }
        if self.pick && self.is_place() && !self.cwd.is_empty() { self.cwd.clear(); }
        let keep = self.sel.and_then(|i| self.rows.get(i)).map(|r| r.id.clone());
        let fs = crate::files_view::settings();
        let before = files::cwd();
        files::set_cwd(&self.cwd);
        let (rows, ..) = files::listing(&fs, self.sort, &self.query);
        self.crumbs = files::crumbs();
        // the other page's folder is left as it was
        files::set_cwd(&before);
        self.rows = rows;
        let visible: HashSet<&str> = self.rows.iter().map(|r| r.id.as_str()).collect();
        self.selected_keys.retain(|key| visible.contains(key.as_str()));
        if self.anchor.as_ref().is_some_and(|key| !self.rows.iter().any(|r| &r.id == key)) { self.anchor = None; }
        self.sel = keep.and_then(|k| self.rows.iter().position(|r| r.id == k));
        if self.pick { self.picked.retain(|k| files::node(k).is_some()); }
        if !self.pick { files::expand_to(&self.cwd); self.build_nav(); }
    }

    /// The rows of the sidebar: the places, then the Folders section's tree.
    fn build_nav(&mut self) {
        let place = |loc: &str, label: &str, icon: &'static str, count: usize| Nav { loc: loc.into(), label: label.into(), icon, depth: 0, kids: false, open: false, count: if count > 0 { count.to_string() } else { String::new() } };
        let mut v = vec![
            place("", "My files", icons::FOLDER, 0),
            place(files::RECENT_LOC, "Recent", icons::RECENT, 0),
            place(files::STARRED_LOC, "Starred", icons::STAR, 0),
            place(files::TRASH_LOC, "Trash", icons::DELETE, 0),
        ];
        if self.side_open {
            let tree = files::tree();
            for t in tree {
                v.push(Nav { icon: if t.key == self.cwd { icons::FOLDER_OPEN } else { icons::FOLDER }, loc: t.key, label: t.name, depth: t.depth, kids: t.has_kids, open: t.open, count: String::new() });
            }
        }
        self.nav = v;
    }

    /// The folder on screen is My files, the trash or a list (Recent, Starred).
    pub fn is_place(&self) -> bool { self.cwd.is_empty() || self.cwd == files::TRASH_LOC || files::virtual_label(&self.cwd).is_some() }

    /// A list that is no folder (Recent, Starred): nothing is uploaded or made in it.
    pub fn in_list(&self) -> bool { files::virtual_label(&self.cwd).is_some() }

    pub fn open(&mut self, key: &str) {
        self.cwd = key.to_string();
        self.sel = None;
        self.selected_keys.clear();
        self.anchor = None;
        self.drag.cancel();
        self.deferred = None;
        self.scroll = 0.0;
        self.edit = None;
        self.refresh();
    }

    pub fn in_trash(&self) -> bool { self.cwd == files::TRASH_LOC }

    fn selected(&self) -> Option<&FileRow> {
        if self.selected_keys.len() != 1 { return None; }
        self.rows.iter().find(|r| self.selected_keys.contains(&r.id))
    }

    /// What a menu acts on: the row a right click targeted alone (`ctx`), else the selection.
    fn targets(&self) -> Vec<String> {
        match self.ctx.as_ref() {
            Some(id) => self.rows.iter().filter(|r| &r.id == id).map(|r| r.id.clone()).collect(),
            None => self.selection(),
        }
    }

    /// The one row a menu acts on, when it is one (`targets`).
    fn target_row(&self) -> Option<&FileRow> {
        match self.ctx.as_ref() {
            Some(id) => self.rows.iter().find(|r| &r.id == id),
            None => self.selected(),
        }
    }

    /// The row a right-click menu is open for outside the selection.
    pub fn ctx_row(&self) -> Option<&str> { self.ctx.as_deref() }

    /// The menu is gone: the target goes with it. True when there was one.
    pub fn set_ctx(&mut self, id: Option<String>) -> bool {
        let ch = self.ctx != id;
        self.ctx = id;
        ch
    }

    /// The menu of row `i` (a right click or Shift+F10 on it), by the one rule (`ctxtarget`): a
    /// selected row's menu acts on the selection, another row's on that row alone with the
    /// selection untouched.
    fn row_context(&mut self, i: usize, at: Rect) -> Act {
        let Some(id) = self.rows.get(i).map(|r| r.id.clone()) else { return Act::None };
        match super::ctxtarget::context_target(self.selected_keys.contains(&id)) {
            super::ctxtarget::Target::Selection => { self.ctx = None; self.sel = Some(i); }
            super::ctxtarget::Target::Item => self.ctx = Some(id),
        }
        let menu = self.row_menu();
        if menu.is_empty() { self.ctx = None; return Act::None; }
        Act::Menu(at, menu)
    }

    pub fn selection(&self) -> Vec<String> {
        if self.selected_keys.is_empty() {
            return Vec::new();
        }
        self.rows.iter().filter(|r| self.selected_keys.contains(&r.id)).map(|r| r.id.clone()).collect()
    }

    pub fn select(&mut self, i: usize, mods: Mods, toggle: bool) {
        let Some(row) = self.rows.get(i) else { return };
        let key = row.id.clone();
        let previous = self.sel;
        self.sel = Some(i);
        if self.pick { return; }
        if mods.shift {
            let from = self.anchor.as_ref().and_then(|k| self.rows.iter().position(|r| &r.id == k)).or(previous).unwrap_or(i);
            self.anchor = Some(self.rows[from].id.clone());
            if !mods.ctrl { self.selected_keys.clear(); }
            self.selected_keys.extend(self.rows[from.min(i)..=from.max(i)].iter().map(|r| r.id.clone()));
        } else {
            self.anchor = Some(key.clone());
            if toggle || mods.ctrl {
                if !self.selected_keys.remove(&key) { self.selected_keys.insert(key); }
            } else {
                self.selected_keys.clear();
                self.selected_keys.insert(key);
            }
        }
    }

    fn select_all(&mut self) {
        if self.selected_keys.len() == self.rows.len() {
            self.selected_keys.clear();
        } else {
            self.selected_keys = self.rows.iter().map(|r| r.id.clone()).collect();
            if self.sel.is_none() && !self.rows.is_empty() { self.sel = Some(0); }
        }
    }

    fn navigate(&mut self, i: usize, mods: Mods) -> Act {
        if mods.ctrl && !mods.shift && !self.pick { self.sel = Some(i); }
        else { self.select(i, mods, false); }
        self.reveal();
        Act::Redraw
    }

    /// The toolbar for the state the page is in.
    pub fn tools(&self) -> Vec<Tool> {
        if self.pick { return vec![Tool::Cancel, Tool::Attach]; }
        if self.zip_progress.is_some() { return vec![Tool::Cancel]; }
        // nothing to act on: no file storage, a load running or failed
        if self.note.is_some() { return vec![Tool::Refresh]; }
        let sel = self.selected();
        let file = sel.is_some_and(|r| !r.folder);
        let mut v = vec![];
        if self.in_trash() {
            if sel.is_some() { v.extend([Tool::Restore, Tool::Delete]); }
            if !files::trashed_keys().is_empty() { v.push(Tool::EmptyTrash); }
        } else {
            if !self.in_list() { v.extend([Tool::Upload, Tool::NewFolder]); }
            if file { v.push(Tool::Download); }
            if sel.is_some() { v.extend([Tool::Rename, Tool::Move, Tool::Delete]); }
        }
        v.extend([Tool::Trash, Tool::Refresh]);
        v
    }

    pub fn matches_menu_selection(&self, selection: &MenuSelection) -> bool {
        self.cwd == selection.cwd && selection.ids.len() > 1
            && self.selected_keys.len() == selection.ids.len()
            && selection.ids.iter().all(|id| self.selected_keys.contains(id) && files::node(id).is_some())
    }

    pub fn selection_tool(&mut self, tool: Tool, selection: &MenuSelection) -> Act {
        if !self.matches_menu_selection(selection) { return Act::None; }
        self.tool(tool)
    }

    /// Runs a toolbar button.
    pub fn tool(&mut self, t: Tool) -> Act {
        let keys = self.targets();
        let sel = self.target_row().map(|r| (r.id.clone(), r.name.clone(), r.folder));
        if self.busy.is_some() && !matches!(t, Tool::Cancel | Tool::Trash | Tool::Refresh | Tool::ToolbarMore | Tool::SelectionMore | Tool::Ancestor(_)) {
            return Act::Say("Wait for the running job to finish.".into());
        }
        match (t, sel) {
            (Tool::Upload, _) if !self.in_trash() && !self.in_list() => Act::Upload,
            (Tool::New, _) if !self.in_trash() && !self.in_list() => match self.new_rect {
                Some(rect) => Act::Menu(rect, vec![MenuEntry::new(Tool::NewFolder, "Folder"), MenuEntry::new(Tool::NewFile, "Text file")]),
                None => Act::None,
            },
            (Tool::NewFolder, _) if !self.in_trash() && !self.in_list() => { self.start_edit(None, false, ""); Act::Redraw }
            (Tool::NewFile, _) if !self.in_trash() && !self.in_list() => { self.start_edit(None, true, &crate::files_x::default_new_file_name()); Act::Redraw }
            (Tool::Open, Some((k, _, true))) if !self.in_trash() => { self.open(&k); Act::Redraw }
            (Tool::Open, Some((k, _, false))) if !self.in_trash() => Act::Open(k),
            (Tool::Star, Some((k, _, _))) if !self.in_trash() => { files::toggle_star(&self.login, &k); self.refresh(); Act::Redraw }
            (Tool::ToolbarMore, _) => self.toolbar_more.clone().map_or(Act::None, |(r, items)| Act::Menu(r, items)),
            (Tool::SelectionMore, _) => match self.selection_more.as_ref() {
                Some((r, items, selection)) if self.matches_menu_selection(selection) =>
                    Act::SelectionMenu(*r, items.clone(), selection.clone()),
                _ => Act::None,
            },
            (Tool::More, _) => match self.more_rect { Some(r) => Act::Menu(r, self.row_menu()), None => Act::None },
            (Tool::Sort, _) => match self.sort_rect { Some(r) => Act::Menu(r, self.sort_menu()), None => Act::None },
            (Tool::SortName, _) => { self.set_sort(SortKey::Name); Act::Redraw }
            (Tool::SortModified, _) => { self.set_sort(SortKey::Modified); Act::Redraw }
            (Tool::SortSize, _) => { self.set_sort(SortKey::Size); Act::Redraw }
            (Tool::Ancestor(i), _) => {
                let Some((key, _)) = self.ancestor_menu.get(i).cloned() else { return Act::None; };
                if !self.crumbs[..self.crumbs.len().saturating_sub(1)].iter().any(|(id, _)| *id == key) { return Act::None; }
                self.open(&key);
                Act::Redraw
            }
            (Tool::Download, Some((k, _, false))) => Act::Download(k),
            (Tool::Download | Tool::Zip, _) if !keys.is_empty() => Act::Zip(keys),
            (Tool::Rename, Some((k, name, _))) => { self.start_edit(Some(k), false, &name); Act::Redraw }
            // Bulwark 1.22.2 file-browser: Cut, Copy and Paste (Mod+X, C, V), Duplicate on a file
            (Tool::Cut | Tool::Copy, _) if !keys.is_empty() && !self.in_trash() => {
                let keys = files::top_level_selection(&keys);
                files::set_clipboard_keys(keys, t == Tool::Cut);
                Act::Redraw
            }
            (Tool::Paste, _) if files::has_clipboard() && !self.in_trash() && !self.in_list() => Act::Paste,
            (Tool::Paste, _) if files::has_clipboard() => Act::Say("Open a folder to paste into.".into()),
            (Tool::Duplicate, Some((k, _, false))) if !self.in_trash() => Act::Duplicate(k),
            (Tool::Move, _) if !keys.is_empty() && !self.in_trash() => {
                let keys = files::top_level_selection(&keys);
                let targets = files::common_move_targets(&keys);
                if targets.is_empty() { return Act::Say("There is no folder these items can move to.".into()); }
                self.edit = None;
                Act::MovePicker(keys, targets)
            }
            (Tool::EmptyTrash, _) if self.in_trash() => {
                let all = files::trashed_keys();
                if all.is_empty() { Act::Say("The trash is already empty.".into()) } else { Act::DeleteMany(all) }
            }
            (Tool::Delete, _) if !keys.is_empty() => Act::DeleteMany(keys),
            (Tool::Restore, Some((k, _, _))) => Act::Restore(k),
            (Tool::Trash, _) => { if self.in_trash() { self.open("") } else { self.open(files::TRASH_LOC) } Act::Redraw }
            (Tool::Refresh, _) => Act::Refresh,
            (Tool::Attach, _) if self.picked.is_empty() => Act::Say("Select files to attach.".into()),
            (Tool::Attach, _) => Act::Attach(self.picked.clone()),
            (Tool::Cancel, _) if self.zip_progress.is_some() => Act::CancelZip,
            (Tool::Cancel, _) if !self.pick => Act::None,
            (Tool::Cancel, _) => Act::Cancel,
            _ => Act::None,
        }
    }

    /// What the More button and a right click on a row offer.
    pub fn row_menu(&self) -> Vec<MenuEntry> {
        let keys = self.targets();
        if keys.len() > 1 {
            let mut items = vec![];
            if !self.in_trash() {
                items.push(MenuEntry::new(Tool::Zip, "Download ZIP"));
                items.push(MenuEntry::new(Tool::Move, "Move to…"));
                items.push(MenuEntry::new(Tool::Cut, "Cut"));
                items.push(MenuEntry::new(Tool::Copy, "Copy"));
            }
            items.push(MenuEntry { danger: true, ..MenuEntry::new(Tool::Delete, if self.in_trash() { "Delete for good" } else { "Delete" }) });
            return items;
        }
        let Some(r) = self.target_row() else { return vec![] };
        let mut v = vec![];
        if self.in_trash() {
            v.push(MenuEntry::new(Tool::Restore, "Restore"));
            v.push(MenuEntry { danger: true, ..MenuEntry::new(Tool::Delete, "Delete for good") });
            return v;
        }
        v.push(MenuEntry::new(Tool::Open, "Open"));
        if !r.folder { v.push(MenuEntry::new(Tool::Download, "Download")); }
        v.push(MenuEntry::new(Tool::Zip, "Download ZIP"));
        v.push(MenuEntry { sep: true, ..MenuEntry::new(Tool::Rename, "Rename") });
        if !r.folder { v.push(MenuEntry::new(Tool::Duplicate, "Duplicate")); }
        v.push(MenuEntry::new(Tool::Move, "Move to\u{2026}"));
        v.push(MenuEntry::new(Tool::Cut, "Cut"));
        v.push(MenuEntry::new(Tool::Copy, "Copy"));
        v.push(MenuEntry::new(Tool::Star, if files::is_starred(&r.id) { "Unstar" } else { "Star" }));
        v.push(MenuEntry { danger: true, sep: true, ..MenuEntry::new(Tool::Delete, "Delete") });
        v
    }

    /// The sort button's menu: the order, and a reload.
    fn sort_menu(&self) -> Vec<MenuEntry> {
        let on = |k: SortKey| self.sort.0 == k;
        vec![
            MenuEntry { checked: on(SortKey::Name), ..MenuEntry::new(Tool::SortName, "Name") },
            MenuEntry { checked: on(SortKey::Modified), ..MenuEntry::new(Tool::SortModified, "Modified") },
            MenuEntry { checked: on(SortKey::Size), ..MenuEntry::new(Tool::SortSize, "Size") },
            MenuEntry { sep: true, ..MenuEntry::new(Tool::Refresh, "Refresh") },
        ]
    }

    /// The Details panel's state is kept for the next start (not the composer's picker's).
    fn save_details(&self) { if !self.pick { crate::settings::set_pref(crate::files_view::DETAILS_KEY, serde_json::json!(self.details)); } }

    /// A Settings > Files row changed while the page is open: the layout and the order follow
    /// at once (the icons, thumbnails and hidden files are read at every draw and refresh).
    pub fn settings_changed(&mut self, key: &str) {
        let fs = crate::files_view::settings();
        match key.strip_prefix("files:").unwrap_or(key) {
            "defaultViewMode" => { if self.grid != fs.grid { self.grid = fs.grid; self.scroll = 0.0; } }
            "defaultSortKey" | "defaultSortDir" => {
                self.sort = (fs.sort_key, fs.sort_dir);
                let col = match fs.sort_key { SortKey::Name => COL_NAME, SortKey::Modified => COL_MODIFIED, SortKey::Size => COL_SIZE };
                self.table.set_sort(Some(Sort { column: col, descending: fs.sort_dir == Dir::Desc }));
            }
            _ => {}
        }
        self.refresh();
    }

    /// Sorts by a key: a second ask for the same key turns the order round.
    fn set_sort(&mut self, k: SortKey) {
        let dir = if self.sort.0 == k { if self.sort.1 == Dir::Asc { Dir::Desc } else { Dir::Asc } } else { Dir::Asc };
        self.sort = (k, dir);
        let col = match k { SortKey::Name => COL_NAME, SortKey::Modified => COL_MODIFIED, SortKey::Size => COL_SIZE };
        self.table.set_sort(Some(Sort { column: col, descending: dir == Dir::Desc }));
        self.refresh();
    }

    fn start_edit(&mut self, rename: Option<String>, text_file: bool, text: &str) {
        let mut field = FramedField::new().with_undo().with_placeholder(if rename.is_some() { "New name" } else if text_file { "File name" } else { "Folder name" });
        field.field_mut().set_text(text);
        field.field_mut().select_all();
        self.edit_in.cancel();
        self.edit = Some(Edit { rename, text_file, field });
    }

    /// Enter on the name: what it asks for (an empty name does nothing).
    pub fn commit_edit(&mut self) -> Act {
        let Some(e) = self.edit.as_ref() else { return Act::None };
        if self.busy.is_some() { return Act::Say("Wait for the running job to finish.".into()); }
        let name = e.field.text().trim().to_string();
        if name.is_empty() { return Act::Say("Type a name first.".into()); }
        if e.text_file { return Act::NewFile(name); }
        let e = self.edit.take().unwrap();
        match e.rename {
            Some(k) if files::node(&k).is_some_and(|n| n["name"].as_str() == Some(name.as_str())) => Act::Redraw,
            Some(k) => Act::Rename(k, name),
            None => Act::NewFolder(name),
        }
    }

    /// Pick mode: tick or untick a file.
    pub fn toggle_pick(&mut self, i: usize) {
        let Some(r) = self.rows.get(i) else { return };
        if r.folder { return; }
        match self.picked.iter().position(|k| *k == r.id) { Some(at) => { self.picked.remove(at); } None => self.picked.push(r.id.clone()) }
    }

    /// Opens or acts on row `i` (Enter, a double click).
    pub fn activate(&mut self, i: usize) -> Act {
        let Some(r) = self.rows.get(i).cloned() else { return Act::None };
        if r.folder && !self.in_trash() { self.open(&r.id); return Act::Redraw; }
        if self.pick { self.toggle_pick(i); return Act::Redraw; }
        if r.folder || self.in_trash() { return Act::None; }
        Act::Open(r.id)
    }

    /// Up one folder (Backspace, Alt+Up).
    pub fn up(&mut self) -> Act {
        if self.cwd.is_empty() { return Act::None; }
        let parent = if self.is_place() { String::new() } else { files::parent_of(&self.cwd).unwrap_or_default() };
        self.open(&parent);
        Act::Redraw
    }

    // ---------------- pointer ----------------

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h)
    }

    /// The tooltip of the icon-only button at `x, y` (`ui::tips`): a key naming it, its text and
    /// its place. A toolbar button with its word drawn (narrower than an icon button is not) has
    /// none.
    /// Something of the page's own has the keyboard: a rename or new-folder name, the delete
    /// question, or the move target list. Its menus are the window's.
    pub fn popup_open(&self) -> bool { self.edit.is_some() }

    pub fn edit_menu_rect(&self) -> Option<Rect> {
        self.edit.as_ref().and_then(|_| self.edit_in.edit_menu_bounds())
    }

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
        use crate::ui::tips::{self as tip, Cmd};
        let icon_only = r.w <= 36.0;
        let text = match h {
            Hit::Tool(Tool::Sort) => format!("Sort by {}", self.sort.0.as_str()),
            Hit::Tool(Tool::Refresh) => tip::keyed("Refresh", Cmd::FileRefresh),
            Hit::Tool(Tool::Rename) if icon_only => tip::keyed("Rename", Cmd::FileRename),
            Hit::Tool(Tool::Delete) if icon_only => tip::keyed("Delete", Cmd::FileDelete),
            Hit::Tool(Tool::More | Tool::ToolbarMore | Tool::SelectionMore) => "More actions".into(),
            Hit::Tool(t) if icon_only => t.label().to_string(),
            Hit::View(true) => "Grid view".into(),
            Hit::View(false) => "List view".into(),
            Hit::Info => (if self.details { "Hide details" } else { "Show details" }).into(),
            Hit::CloseDetails => "Close details".into(),
            Hit::CrumbOverflow => "Parent folders".into(),
            _ => return None,
        };
        Some((format!("{h:?}"), text, r))
    }

    fn dest_for(&self, hit: Hit) -> Option<String> {
        match hit {
            Hit::Nav(i) | Hit::NavChev(i) => self.nav.get(i).map(|n| n.loc.clone()),
            Hit::Row(i) | Hit::Check(i) => self.rows.get(i).filter(|r| r.folder).map(|r| r.id.clone()),
            _ => None,
        }
    }

    /// Windows Explorer can upload into a visible folder row or tile.
    pub(super) fn upload_folder_at(&self, x: f32, y: f32) -> Option<String> {
        if self.in_trash() || !self.list_area.contains(x, y) { return None; }
        let hit = self.hit(x, y)?;
        matches!(hit, Hit::Row(_) | Hit::Check(_)).then(|| self.dest_for(hit)).flatten()
    }

    fn drop_hit(&self, x: f32, y: f32) -> Option<Hit> {
        let hit = match self.hit(x, y)? {
            Hit::Check(i) => Hit::Row(i),
            Hit::NavChev(i) => Hit::Nav(i),
            hit => hit,
        };
        if matches!(hit, Hit::Row(_)) && !self.list_area.contains(x, y) { return None; }
        let dest = self.dest_for(hit)?;
        let source = self.drag.source()?;
        (!source.is_empty() && source.iter().all(|key| files::can_move(key, &dest))).then_some(hit)
    }

    fn drop_move(&self, source: Vec<String>, target: Hit) -> Act {
        self.dest_for(target).map_or(Act::Redraw, |dest| Act::MoveMany(source, dest))
    }

    pub fn cancel_drag(&mut self) {
        self.drag.cancel();
        self.deferred = None;
        self.pressed = None;
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        if self.drag.move_to(x, y) != mdshared_ui::dnd::Step::Nothing {
            let target = self.drop_hit(x, y);
            self.drag.set_target(target);
            self.hover = None;
            return true;
        }
        let h = self.hit(x, y);
        let changed = h != self.hover;
        self.hover = h;
        changed
    }

    /// [`pointer_move`](Self::pointer_move), saying what it changed on screen: the controls the
    /// hover left and entered, when those are all it changed (a drag draws its drop target too).
    pub fn pointer_move_redraw(&mut self, x: f32, y: f32) -> crate::ui::fx::Redraw {
        use crate::ui::fx::{hover_redraw, Redraw};
        let old = self.hover;
        if !self.pointer_move(x, y) { return Redraw::Nothing; }
        if self.drag.is_dragging() || self.drag.is_pressed() { return Redraw::Whole; }
        hover_redraw(old.as_ref(), self.hover.as_ref(), |h| match h {
            // a row's hover fills the whole row, whichever part (its check box) is hit
            Hit::Row(i) | Hit::Check(i) => self.rect_of(Hit::Row(*i)).map(Some).ok_or(()),
            Hit::Nav(_) | Hit::Tool(_) | Hit::Crumb(_) | Hit::View(_) => self.rect_of(*h).map(Some).ok_or(()),
            _ => Err(()),
        })
    }

    pub fn press(&mut self, x: f32, y: f32, clicks: u8, mods: Mods) -> Act {
        let h = self.hit(x, y);
        self.hover = h;
        self.pressed = h;
        match h {
            Some(Hit::Retry) => Act::Redraw,
            Some(Hit::Nav(i)) => { self.nav_at = i; Act::Redraw }
            Some(Hit::Row(i)) => {
                let Some(row) = self.rows.get(i) else { self.pressed = None; return Act::None };
                if self.pick {
                    self.sel = Some(i);
                    if clicks >= 2 { return self.activate(i); }
                    self.toggle_pick(i);
                } else {
                    let plain = !mods.ctrl && !mods.shift && !mods.alt;
                    let many = self.selected_keys.len() > 1 && self.selected_keys.contains(&row.id);
                    if clicks == 1 && plain && many && !self.in_trash() && self.busy.is_none() {
                        self.deferred = Some(i);
                    } else {
                        self.select(i, mods, false);
                    }
                    if clicks >= 2 && plain { return self.activate(i); }
                    if clicks == 1 && plain && !self.in_trash() && self.busy.is_none() {
                        if let Some(rect) = self.rect_of(Hit::Row(i)) { self.drag.press(x, y, files::top_level_selection(&self.selection()), rect); }
                    }
                }
                Act::Redraw
            }
            Some(Hit::Check(i)) if self.rows.get(i).is_none() => { self.pressed = None; Act::None }
            Some(Hit::Check(i)) if self.pick => { self.sel = Some(i); self.toggle_pick(i); Act::Redraw }
            Some(Hit::Check(i)) => { self.select(i, mods, true); Act::Redraw }
            // the name's own input puts the caret where the press is (`ui::textin`)
            Some(Hit::Field) => Act::Redraw,
            Some(_) => Act::Redraw,
            None => Act::None,
        }
    }

    pub fn release(&mut self, x: f32, y: f32) -> Act {
        use mdshared_ui::dnd::Release;
        let hit = self.pressed.take();
        let target = self.drop_hit(x, y);
        self.drag.set_target(target);
        match self.drag.release() {
            Release::Drop { source, target } => {
                self.deferred = None;
                return self.drop_move(source, target);
            }
            Release::Cancel(_) => { self.deferred = None; return Act::Redraw; }
            _ => {}
        }
        let Some(p) = hit else { return Act::None };
        if let Some(i) = self.deferred.take() {
            if self.hit(x, y) == Some(p) { self.select(i, Mods::default(), false); }
            return Act::Redraw;
        }
        if self.hit(x, y) != Some(p) { return Act::Redraw; }
        match p {
            Hit::Retry => Act::Refresh,
            Hit::Tool(t) => self.tool(t),
            Hit::Crumb(i) => { let k = self.crumbs.get(i).map(|c| c.0.clone()).unwrap_or_default(); self.open(&k); Act::Redraw }
            Hit::CrumbOverflow => {
                let Some(rect) = self.rect_of(Hit::CrumbOverflow) else { return Act::None; };
                self.ancestor_menu = self.crumbs[..self.crumbs.len().saturating_sub(1)].to_vec();
                Act::Menu(rect, self.ancestor_menu.iter().enumerate()
                    .map(|(i, (_, name))| MenuEntry::new(Tool::Ancestor(i), name)).collect())
            }
            Hit::Nav(i) => {
                let Some(loc) = self.nav.get(i).map(|n| n.loc.clone()) else { return Act::None };
                self.open(&loc);
                Act::Redraw
            }
            Hit::NavChev(i) => {
                if let Some(n) = self.nav.get(i) { files::toggle_expand(&n.loc); }
                self.build_nav();
                Act::Redraw
            }
            Hit::NavHead => { self.side_open = !self.side_open; self.build_nav(); Act::Redraw }
            Hit::Col(k) => {
                let key = match self.table.columns().get(k).map(|c| c.id) { Some(COL_NAME) => SortKey::Name, Some(COL_MODIFIED) => SortKey::Modified, Some(COL_SIZE) => SortKey::Size, _ => return Act::None };
                self.set_sort(key);
                Act::Redraw
            }
            Hit::CheckAll => { self.select_all(); Act::Redraw }
            Hit::View(grid) => { self.grid = grid; self.scroll = 0.0; Act::Redraw }
            Hit::Info => { self.details = !self.details; self.save_details(); Act::Redraw }
            Hit::CloseDetails => { self.details = false; self.save_details(); Act::Redraw }
            Hit::EditOk => self.commit_edit(),
            Hit::EditCancel => { self.edit = None; Act::Redraw }
            _ => Act::None,
        }
    }

    /// A right click: on a row, its menu at the pointer, by the one rule (`row_context`): the
    /// selection and the details stay as they are when the row is outside the selection.
    pub fn context(&mut self, x: f32, y: f32) -> Act {
        if self.pick || self.edit.is_some() || self.details_cover(x, y) { return Act::None; }
        self.ctx = None;
        match self.hit(x, y) {
            Some(Hit::Row(i) | Hit::Check(i)) => self.row_context(i, Rect::new(x, y, 0.0, 0.0)),
            // the folder's empty space: Paste, while Cut or Copy holds something (Bulwark)
            _ if self.list_area.contains(x, y) && files::has_clipboard() && !self.in_trash() && !self.in_list() =>
                Act::Menu(Rect::new(x, y, 0.0, 0.0), vec![MenuEntry::new(Tool::Paste, "Paste")]),
            _ => Act::None,
        }
    }

    /// The height of what the list shows, and where row `i` starts in it.
    fn list_pitch(&self) -> f32 { self.list_row_h + LIST_ROW_GAP }

    fn content_h(&self) -> f32 {
        if self.pick { return self.rows.len() as f32 * ROW_H; }
        if self.grid { return 12.0 + self.grid_rows() as f32 * (TILE_H + GRID_GAP) + 2.0; }
        4.0 + self.rows.len() as f32 * self.list_pitch() + 8.0
    }

    fn grid_rows(&self) -> usize { self.rows.len().div_ceil(self.cols.max(1)) }

    /// The top and bottom of row (or tile) `i` in the scrolled content.
    fn item_span(&self, i: usize) -> (f32, f32) {
        if self.pick { return (i as f32 * ROW_H, (i + 1) as f32 * ROW_H); }
        if self.grid {
            let top = 12.0 + (i / self.cols.max(1)) as f32 * (TILE_H + GRID_GAP);
            return (top, top + TILE_H);
        }
        let top = 4.0 + i as f32 * self.list_pitch();
        (top, top + self.list_row_h)
    }

    pub fn wheel(&mut self, dy: f32) -> bool {
        let max = (self.content_h() - self.list_area.h).max(0.0);
        let s = (self.scroll + dy).clamp(0.0, max);
        let changed = s != self.scroll;
        self.scroll = s;
        changed
    }

    fn reveal(&mut self) {
        let Some(i) = self.sel else { return };
        let (top, bottom) = self.item_span(i);
        if top < self.scroll { self.scroll = (top - 4.0).max(0.0); }
        let h = self.list_area.h.max(ROW_H);
        if bottom > self.scroll + h { self.scroll = bottom - h + 4.0; }
    }

    // ---------------- keys ----------------

    /// The sidebar's keys (it is a stop of its own, Tab and F6 reach it): Up and Down walk the rows,
    /// Home and End jump, Enter or Space opens the row, Right and Left open and close a folder.
    pub fn side_key(&mut self, name: &KeyName, mods: Mods) -> Act {
        if mods.ctrl || mods.alt { return Act::Unused; }
        let n = self.nav.len();
        if n == 0 { return Act::Unused; }
        self.nav_at = self.nav_at.min(n - 1);
        match name {
            KeyName::Down => { self.nav_at = (self.nav_at + 1).min(n - 1); Act::Redraw }
            KeyName::Up => { self.nav_at = self.nav_at.saturating_sub(1); Act::Redraw }
            KeyName::Home => { self.nav_at = 0; Act::Redraw }
            KeyName::End => { self.nav_at = n - 1; Act::Redraw }
            KeyName::Enter | KeyName::Space => { let loc = self.nav[self.nav_at].loc.clone(); self.open(&loc); Act::Redraw }
            KeyName::Right | KeyName::Left => {
                let r = self.nav[self.nav_at].clone();
                let opens = *name == KeyName::Right;
                if r.kids && r.open != opens { files::toggle_expand(&r.loc); self.build_nav(); Act::Redraw } else { Act::Unused }
            }
            _ => Act::Unused,
        }
    }

    pub fn key(&mut self, name: &KeyName, mods: Mods, typed: Option<&str>) -> Act {
        if *name == KeyName::Escape && self.drag.is_pressed() { self.cancel_drag(); return Act::Redraw; }
        if let Some(e) = self.edit.as_mut() {
            match name {
                KeyName::Enter => return self.commit_edit(),
                KeyName::Escape => { self.edit = None; return Act::Redraw; }
                _ => return match e.field.key_pass(name, mods, typed) { field::Outcome::Unused => Act::None, _ => Act::Redraw },
            }
        }
        if !self.pick && mods.ctrl && !mods.shift && !mods.alt {
            let t = match name { KeyName::Char('c' | 'C') => Some(Tool::Copy), KeyName::Char('x' | 'X') => Some(Tool::Cut), KeyName::Char('v' | 'V') => Some(Tool::Paste), _ => None };
            if let Some(t) = t { return self.tool(t); }
        }
        if !self.pick && mods.ctrl && matches!(name, KeyName::Char('a' | 'A')) {
            self.selected_keys = self.rows.iter().map(|r| r.id.clone()).collect();
            if self.sel.is_none() && !self.rows.is_empty() { self.sel = Some(0); }
            return Act::Redraw;
        }
        if mods.alt && *name != KeyName::Up || mods.ctrl && (self.pick || !matches!(name, KeyName::Down | KeyName::Up | KeyName::Left | KeyName::Right | KeyName::Home | KeyName::End | KeyName::Space)) { return Act::Unused; }
        let n = self.rows.len();
        match name {
            KeyName::Down if n > 0 => { let by = if self.grid && !self.pick { self.cols.max(1) } else { 1 }; self.navigate(self.sel.map(|i| (i + by).min(n - 1)).unwrap_or(0), mods) }
            KeyName::Right if n > 0 && self.grid && !self.pick => self.navigate(self.sel.map(|i| (i + 1).min(n - 1)).unwrap_or(0), mods),
            KeyName::Left if n > 0 && self.grid && !self.pick => self.navigate(self.sel.map(|i| i.saturating_sub(1)).unwrap_or(0), mods),
            KeyName::Up if mods.alt => self.up(),
            KeyName::Up if n > 0 => { let by = if self.grid && !self.pick { self.cols.max(1) } else { 1 }; self.navigate(self.sel.map(|i| i.saturating_sub(by)).unwrap_or(0), mods) }
            KeyName::Home if n > 0 => self.navigate(0, mods),
            KeyName::End if n > 0 => self.navigate(n - 1, mods),
            KeyName::Enter => self.sel.map(|i| self.activate(i)).unwrap_or(Act::None),
            KeyName::Space if self.pick => { if let Some(i) = self.sel { self.toggle_pick(i); } Act::Redraw }
            KeyName::Space => { if let Some(i) = self.sel { self.select(i, mods, true); } Act::Redraw }
            KeyName::Escape if self.detail_overlay.is_some() && self.details => {
                self.details = false;
                self.save_details();
                Act::Redraw
            }
            KeyName::Escape if !self.pick && !self.selected_keys.is_empty() => { self.selected_keys.clear(); Act::Redraw }
            KeyName::Backspace => self.up(),
            KeyName::F(10) if !self.pick && crate::shortcuts::resolve_key(crate::shortcuts::Place::Files, Default::default(), name, mods) == crate::shortcuts::Action::ContextMenu => {
                let Some(i) = self.sel.filter(|i| *i < self.rows.len()) else { return Act::None };
                let rect = self.rect_of(Hit::Row(i)).unwrap_or(self.list_area);
                self.ctx = None;
                self.row_context(i, rect)
            }
            KeyName::F(2) if !self.pick && !self.in_trash() => self.tool(Tool::Rename),
            KeyName::Delete if !self.pick => self.tool(Tool::Delete),
            KeyName::F(5) => Act::Refresh,
            KeyName::Escape if self.zip_progress.is_some() => Act::CancelZip,
            KeyName::Escape if self.pick => Act::Cancel,
            _ => Act::Unused,
        }
    }

    // ---------------- drawing ----------------

    /// Draws the picker (Attach from Files) in `r`. `focused`: the keyboard is on it (the edit's caret).
    pub fn draw_pick(&mut self, p: &mut Painter, pal: &Palette, r: Rect, text: f32, small: f32, focused: bool) {
        self.hits.clear();
        p.fill(r, pal.page);
        let inner = Rect::new(r.x + PAD, r.y, (r.w - 2.0 * PAD).max(0.0), r.h);
        // the head: the title in the picker, the breadcrumb
        let head = Rect::new(inner.x, inner.y, inner.w, HEAD_H);
        let mut x = head.x;
        if self.pick {
            let t = "Attach from Files";
            p.text(Face::Semibold, text + 2.0, x, head.cy(), t, pal.text, head.w);
            x += p.measure(Face::Semibold, text + 2.0, t) + 16.0;
        }
        let last = self.crumbs.len().saturating_sub(1);
        for (i, (_, name)) in self.crumbs.iter().enumerate() {
            let face = if i == last { Face::Semibold } else { Face::Ui };
            let w = p.measure(face, text, name).min((head.right() - x).max(0.0));
            let crumb = Rect::new(x - 4.0, head.cy() - 13.0, w + 8.0, 26.0);
            if i != last {
                kit::fill(p, control_key(Hit::Crumb(i)), crumb, tk::RADIUS_SM, pal.hover, pal.press, self.ix(Hit::Crumb(i)));
                self.hits.push((Hit::Crumb(i), crumb));
            }
            p.text(face, text, x, head.cy(), name, if i == last { pal.text } else { pal.muted }, w);
            x += w + 6.0;
            if i != last {
                p.icon(icons::CHEV_RIGHT, 10.0, x + 4.0, head.cy(), pal.faint);
                x += 14.0;
            }
        }
        let mut y = head.bottom();
        // the name being typed
        if let Some(e) = self.edit.as_mut() {
            let row = Rect::new(inner.x, y, inner.w, EDIT_H);
            let label = if e.rename.is_some() { "Rename to" } else if e.text_file { "New text file" } else { "New folder" };
            p.text(Face::Ui, small, row.x, row.cy(), label, pal.muted, 90.0);
            let ok_w = button::width(p, "OK", button::Kind::Primary);
            let cancel_w = button::width(p, "Cancel", button::Kind::Secondary);
            let fr = Rect::new(row.x + 96.0, row.cy() - tk::FIELD_H / 2.0, (row.w - 96.0 - ok_w - cancel_w - 24.0).clamp(60.0, 420.0), tk::FIELD_H);
            crate::ui::fieldstyle::draw_framed(p, pal, fr, &mut e.field, field::Look { focused, ..Default::default() }, crate::ui::caret::on(focused, fr));
            self.hits.push((Hit::Field, fr));
            let okr = Rect::new(fr.right() + 8.0, fr.y, ok_w, tk::BTN_H);
            kit::button(p, pal, control_key(Hit::EditOk), okr, None, "OK", kit::Role::Primary, self.ix(Hit::EditOk));
            self.hits.push((Hit::EditOk, okr));
            let cr = Rect::new(okr.right() + 8.0, fr.y, cancel_w, tk::BTN_H);
            kit::button(p, pal, control_key(Hit::EditCancel), cr, None, "Cancel", kit::Role::Secondary, self.ix(Hit::EditCancel));
            self.hits.push((Hit::EditCancel, cr));
            y = row.bottom();
        }
        let foot = Rect::new(inner.x, r.bottom() - 52.0, inner.w, 52.0);
        p.fill(Rect::new(r.x, y, r.w, 1.0), pal.line);
        if let Some(n) = self.note.clone() {
            let area = Rect::new(inner.x, y, inner.w, (foot.y - y).max(0.0));
            if self.note_retry {
                let r = crate::ui::states::load_error(p, pal, text, area, &n, control_key(Hit::Retry), self.ix(Hit::Retry));
                self.hits.push((Hit::Retry, r));
            } else {
                p.text_center(Face::Ui, text, area, &n, pal.muted);
            }
            self.list_area = Rect::default();
        } else {
            // the column heads
            let cols = Rect::new(inner.x, y, inner.w, COLS_H);
            let layout = pick_columns(cols, self.pick);
            p.text(Face::Semibold, small, layout.name_x, cols.cy(), "Name", pal.muted, layout.name_w);
            if let Some(size_x) = layout.size_x {
                p.text_right(Face::Semibold, small, size_x + PICK_SIZE_W, cols.cy(), "Size", pal.muted);
            }
            if let Some(date_x) = layout.date_x {
                p.text(Face::Semibold, small, date_x + 12.0, cols.cy(), "Modified", pal.muted, PICK_DATE_W);
            }
            let area = Rect::new(inner.x, cols.bottom(), inner.w, (foot.y - cols.bottom()).max(0.0));
            self.list_area = area;
            if self.loading && self.rows.is_empty() {
                if let Some(phase) = self.skel {
                    let c = skeleton::fill(pal, phase);
                    let clip = p.clip(area);
                    let mut i = 0usize;
                    while area.y + i as f32 * ROW_H < area.bottom() {
                        let rr = Rect::new(area.x, area.y + i as f32 * ROW_H, area.w, ROW_H);
                        let mut ix = rr.x + 10.0;
                        if self.pick { p.rbox(Rect::new(ix, rr.cy() - 8.0, 16.0, 16.0), tk::RADIUS_XS, c); ix += 28.0; }
                        p.rbox(Rect::new(ix, rr.cy() - 7.5, 16.0, 15.0), tk::RADIUS_SM, c);
                        let nw = layout.name_w * [0.55, 0.4, 0.7, 0.35, 0.6][i % 5];
                        skeleton::bar(p, c, layout.name_x, rr.cy(), nw, 10.0);
                        if let Some(size_x) = layout.size_x {
                            skeleton::bar(p, c, size_x + PICK_SIZE_W - 36.0, rr.cy(), 36.0, 10.0);
                        }
                        if let Some(date_x) = layout.date_x {
                            skeleton::bar(p, c, date_x + 12.0, rr.cy(), (PICK_DATE_W - 12.0) * 0.7, 10.0);
                        }
                        i += 1;
                    }
                    p.restore(clip);
                }
            }
            if self.rows.is_empty() && !self.loading {
                let empty = if self.in_trash() { "The trash is empty." } else if self.pick { "No files here." } else { "This folder is empty. Upload files or make a folder." };
                p.text_center(Face::Ui, text, Rect::new(area.x, area.y, area.w, area.h.min(120.0)), empty, pal.muted);
            }
            let clip = p.clip(area);
            for (i, row) in self.rows.iter().enumerate() {
                let rr = Rect::new(area.x, area.y + i as f32 * ROW_H - self.scroll, area.w, ROW_H);
                if rr.bottom() < area.y || rr.y > area.bottom() { continue; }
                let picked = self.pick && self.picked.contains(&row.id);
                if self.sel == Some(i) { p.rbox(rr, tk::RADIUS_SM, pal.selection); }
                else { kit::fill(p, kit::key(("file-picker-row", &row.id)), rr, tk::RADIUS_SM, pal.hover, pal.press, kit::Ix::of(matches!(self.hover, Some(Hit::Row(j) | Hit::Check(j)) if j == i), matches!(self.pressed, Some(Hit::Row(j) | Hit::Check(j)) if j == i))); }
                let mut ix = rr.x + 10.0;
                if self.pick {
                    let cb = Rect::new(ix, rr.cy() - 8.0, 16.0, 16.0);
                    if !row.folder {
                        if picked { p.rbox(cb, tk::RADIUS_XS, pal.accent); p.icon(icons::CHECK, 12.0, cb.cx(), cb.cy(), pal.on_accent); } else { p.frame(cb, tk::RADIUS_XS, pal.field, pal.muted); }
                        self.hits.push((Hit::Row(i), rr));
                        self.hits.push((Hit::Check(i), cb.inset(-4.0)));
                    } else {
                        self.hits.push((Hit::Row(i), rr));
                    }
                    ix += 28.0;
                } else {
                    self.hits.push((Hit::Row(i), rr));
                }
                let (icon, tint) = if row.folder { (icons::FOLDER, pal.folder) } else { (file_icon(&row.name), pal.muted) };
                p.icon(icon, 15.0, ix + 8.0, rr.cy(), tint);
                let tc = if row.cut { pal.faint } else { pal.text };
                p.text(Face::Ui, text, layout.name_x, rr.cy(), &row.name, tc, layout.name_w);
                if let Some(size_x) = layout.size_x {
                    p.text_right(Face::Ui, small, size_x + PICK_SIZE_W, rr.cy(), &row.size, pal.muted);
                }
                if let Some(date_x) = layout.date_x {
                    p.text(Face::Ui, small, date_x + 12.0, rr.cy(), &row.modified, pal.muted, PICK_DATE_W - 12.0);
                }
                if row.folder && self.pick { p.icon(icons::CHEV_RIGHT, 10.0, rr.right() - 14.0, rr.cy(), pal.faint); }
            }
            p.restore(clip);
        }
        // the foot: the job, the count and the quota
        p.fill(Rect::new(r.x, foot.y, r.w, 1.0), pal.line);
        let left = match (&self.busy, self.pick) {
            (Some(b), _) => b.clone(),
            (None, true) => match self.picked.len() { 0 => "No files selected".into(), 1 => "1 file selected".into(), n => format!("{n} files selected") },
            (None, false) => match self.rows.len() { 1 => "1 item".into(), n => format!("{n} items") },
        };
        let attach = if self.picked.is_empty() { "Attach".into() } else { format!("Attach ({})", self.picked.len()) };
        let aw = button::width(p, &attach, button::Kind::Primary);
        let cw = button::width(p, "Cancel", button::Kind::Secondary);
        let ar = Rect::new(foot.right() - aw, foot.cy() - tk::BTN_H / 2.0, aw, tk::BTN_H);
        let cancel_r = Rect::new(ar.x - 8.0 - cw, ar.y, cw, ar.h);
        let label_w = (cancel_r.x - foot.x - 12.0).max(0.0);
        let count_y = if self.quota.is_some() { foot.cy() - 8.0 } else { foot.cy() };
        p.text(Face::Ui, small, foot.x, count_y, &left, pal.muted, label_w);
        if let Some(q) = &self.quota { p.text(Face::Ui, small, foot.x, foot.cy() + 8.0, q, pal.muted, label_w); }
        for (tool, rect, label, kind) in [(Tool::Cancel, cancel_r, "Cancel", button::Kind::Secondary), (Tool::Attach, ar, &attach, button::Kind::Primary)] {
            let hit = Hit::Tool(tool);
            let disabled = tool == Tool::Attach && (self.picked.is_empty() || self.busy.is_some());
            kit::button(p, pal, control_key(hit), rect, None, label, kind.into(), self.ix(hit).disabled(disabled));
            if !disabled { self.hits.push((hit, rect)); }
        }
    }

    // ---------------- the Files view (the mockups' files-list, files-grid) ----------------

    /// Draws the Files view: the sidebar in `side`, the page in `r` (the head, the table or the
    /// tiles, the Details panel). `focused`: the keyboard is on it (the edit's caret).
    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, side: Rect, r: Rect, m: &Metrics, focused: bool) {
        self.list_row_h = (LIST_ROW_H * m.data_row_scale).max(m.text + 4.0);
        let (text, small) = (m.text, m.text_small);
        self.hits.clear();
        self.more_rect = None;
        self.toolbar_more = None;
        self.selection_more = None;
        self.sort_rect = None;
        self.new_rect = None;
        self.draw_side(p, pal, side, m);
        p.fill(r, pal.page);
        let docked = self.details && r.w >= TABLE_MIN_W + DETAILS_W;
        let main = Rect::new(r.x, r.y, r.w - if docked { DETAILS_W } else { 0.0 }, r.h);
        self.detail_overlay = (self.details && !docked).then(|| {
            let width = r.w.min(DETAILS_W);
            let top = CAL_H + if self.edit.is_some() { EDIT_H } else { 0.0 };
            Rect::new(r.right() - width, r.y + top, width, (r.h - top).max(0.0))
        });
        self.draw_calhead(p, pal, main, m);
        let mut y = main.y + CAL_H;
        // the name being typed
        if let Some(e) = self.edit.as_mut() {
            let row = Rect::new(main.x + PAD, y, main.w - 2.0 * PAD, EDIT_H);
            let label = if e.rename.is_some() { "Rename to" } else if e.text_file { "New text file" } else { "New folder" };
            p.text(Face::Ui, small, row.x, row.cy(), label, pal.muted, 90.0);
            let ok_w = button::width(p, "OK", button::Kind::Primary);
            let cancel_w = button::width(p, "Cancel", button::Kind::Secondary);
            let fr = Rect::new(row.x + 96.0, row.cy() - tk::FIELD_H / 2.0, (row.w - 96.0 - ok_w - cancel_w - 24.0).clamp(60.0, 420.0), tk::FIELD_H);
            crate::ui::fieldstyle::draw_framed(p, pal, fr, &mut e.field, field::Look { focused, ..Default::default() }, crate::ui::caret::on(focused, fr));
            self.hits.push((Hit::Field, fr));
            let okr = Rect::new(fr.right() + 8.0, fr.y, ok_w, tk::BTN_H);
            kit::button(p, pal, control_key(Hit::EditOk), okr, None, "OK", kit::Role::Primary, self.ix(Hit::EditOk));
            self.hits.push((Hit::EditOk, okr));
            let cr = Rect::new(okr.right() + 8.0, fr.y, cancel_w, tk::BTN_H);
            kit::button(p, pal, control_key(Hit::EditCancel), cr, None, "Cancel", kit::Role::Secondary, self.ix(Hit::EditCancel));
            self.hits.push((Hit::EditCancel, cr));
            y = row.bottom();
        }
        let foot_h = if self.busy.is_some() || self.selected_keys.len() > 1 { FOOT_H } else { 0.0 };
        let body = Rect::new(main.x, y, main.w, (main.bottom() - foot_h - y).max(0.0));
        if let Some(n) = self.note.clone() {
            if self.note_retry {
                let r = crate::ui::states::load_error(p, pal, text, body, &n, control_key(Hit::Retry), self.ix(Hit::Retry));
                self.hits.push((Hit::Retry, r));
            } else {
                p.text_center(Face::Ui, text, Rect::new(body.x, body.y, body.w, body.h.min(160.0)), &n, pal.muted);
            }
            self.list_area = Rect::default();
        } else if self.grid {
            self.draw_grid(p, pal, body, m);
        } else {
            self.draw_table(p, pal, body, m);
        }
        if let Some(b) = &self.busy {
            let foot = Rect::new(main.x + PAD, main.bottom() - FOOT_H, main.w - 2.0 * PAD, FOOT_H);
            p.fill(Rect::new(main.x, foot.y, main.w, 1.0), pal.line);
            if let Some(fraction) = self.zip_progress {
                let button_w = button::width(p, "Cancel", button::Kind::Secondary);
                let cancel = Rect::new(foot.right() - button_w, foot.y + 1.0, button_w, tk::BTN_H_SMALL);
                let bar = Rect::new(foot.x, foot.bottom() - 4.0, (cancel.x - foot.x - 10.0).max(0.0), 3.0);
                let hit = Hit::Tool(Tool::Cancel);
                p.text(Face::Ui, small, foot.x, foot.cy() - 2.0, b, pal.muted, bar.w);
                p.rbox(bar, tk::RADIUS_BAR, pal.line);
                p.rbox(Rect::new(bar.x, bar.y, bar.w * fraction.clamp(0.0, 1.0), 3.0), tk::RADIUS_BAR, pal.accent);
                kit::button(p, pal, control_key(hit), cancel, None, "Cancel", kit::Role::Secondary, self.ix(hit));
                self.hits.push((hit, cancel));
            } else {
                p.text(Face::Ui, small, foot.x, foot.cy(), b, pal.muted, foot.w);
            }
        }
        if self.busy.is_none() && self.selected_keys.len() > 1 {
            let foot = Rect::new(main.x + 8.0, main.bottom() - FOOT_H, main.w - 16.0, FOOT_H);
            p.fill(foot, pal.bar);
            let label = format!("{} selected", self.selected_keys.len());
            p.text(Face::Ui, small, foot.x + 8.0, foot.cy(), &label, pal.text, 100.0);
            let mut x = foot.x + 110.0;
            let tools: &[Tool] = if self.in_trash() { &[Tool::Delete] } else { &[Tool::Zip, Tool::Move, Tool::Delete] };
            let widths = tools.iter().map(|t| button::width(p, t.label(), button::Kind::Subtle) + 4.0).collect::<Vec<_>>();
            let shown = super::layout::toolbar_prefix(foot.right() - x, &widths, 32.0, false);
            for (&t, w) in tools[..shown].iter().zip(widths) {
                let rect = Rect::new(x, foot.y, w - 4.0, foot.h);
                let h = Hit::Tool(t);
                kit::button(p, pal, control_key(h), rect, None, t.label(), kit::Role::Subtle, self.ix(h));
                self.hits.push((h, rect));
                x += w;
            }
            if shown < tools.len() {
                let rect = Rect::new(x, foot.y, 32.0, foot.h);
                let items = tools[shown..].iter().map(|&t| MenuEntry {
                    danger: t == Tool::Delete,
                    ..MenuEntry::new(t, if t == Tool::Delete && self.in_trash() { "Delete for good" } else { t.label() })
                }).collect();
                let selection = MenuSelection { cwd: self.cwd.clone(), ids: self.selection() };
                self.selection_more = Some((rect, items, selection));
                let hit = Hit::Tool(Tool::SelectionMore);
                kit::button(p, pal, control_key(hit), rect, Some(icons::MORE), "", kit::Role::Subtle, self.ix(hit));
                self.hits.push((hit, rect));
            }
        }
        if docked {
            self.draw_details(p, pal, Rect::new(main.right(), r.y, DETAILS_W, r.h), m);
        } else if let Some(overlay) = self.detail_overlay {
            crate::ui::elevation::high(p, overlay, tk::RADIUS_CARD, pal.dark);
            self.hits.push((Hit::DetailsPanel, overlay));
            let clip = p.clip(overlay);
            self.draw_details(p, pal, overlay, m);
            p.restore(clip);
        }
    }

    pub(super) fn details_cover(&self, x: f32, y: f32) -> bool {
        self.detail_overlay.is_some_and(|r| r.contains(x, y))
    }

    pub fn draw_drag(&self, p: &mut Painter, pal: &Palette, m: &Metrics) {
        use mdshared_ui::dnd;
        if let Some(rect) = self.drag.target().and_then(|hit| self.rect_of(*hit)) {
            p.fill_a(rect.inset(1.0), pal.accent, 0.14);
            p.outline(rect.inset(1.0), 5.0, pal.accent);
        }
        let (Some((x, y)), Some(img), Some(keys)) = (self.drag.pointer(), self.drag.image(), self.drag.source()) else { return };
        let label = if keys.len() == 1 {
            self.rows.iter().find(|row| row.id == keys[0]).map(|row| row.name.clone()).unwrap_or_default()
        } else { format!("{} items", keys.len()) };
        let width = p.measure(Face::Ui, m.text, &label).clamp(55.0, 240.0);
        let badge = if keys.len() > 1 { 24.0 } else { 0.0 };
        let card = Rect::new(x + 14.0, y + 10.0, width + 46.0 + badge, 32.0);
        let image = dnd::Image { rect: card.inset(-24.0), opacity: img.opacity };
        let under = dnd::begin_image(p, &image);
        crate::ui::elevation::mid(p, card, 8.0, pal.dark);
        p.frame(card, tk::RADIUS_POPUP, pal.popup, pal.popup_line);
        p.icon(icons::FOLDER, m.icon, card.x + 16.0, card.cy(), pal.accent);
        p.text(Face::Ui, m.text, card.x + 32.0, card.cy(), &label, pal.text, width);
        if badge > 0.0 {
            let count = Rect::new(card.right() - 29.0, card.cy() - 10.0, 21.0, 20.0);
            p.rbox(count, tk::RADIUS_CHIP, pal.accent);
            p.text_center(Face::Semibold, m.text_small, count, &keys.len().to_string(), pal.on_accent);
        }
        dnd::end_image(p, &under, &image);
    }

    /// The head: the breadcrumb, then New, Upload, a line, Sort, the grid / list switch, Details.
    fn draw_calhead(&mut self, p: &mut Painter, pal: &Palette, main: Rect, m: &Metrics) {
        let head = Rect::new(main.x, main.y, main.w, CAL_H);
        let cy = head.cy();
        // the right side, from the end: padding 12, gap 6
        let mut x = head.right() - 12.0;
        let sq = tk::BTN_H;
        let info = Rect::new(x - sq, cy - sq / 2.0, sq, sq);
        x = info.x - 6.0;
        let seg = Rect::new(x - 66.0, cy - 14.0, 66.0, tk::BTN_H_SMALL);
        x = seg.x - 6.0;
        let sort = Rect::new(x - sq, cy - sq / 2.0, sq, sq);
        x = sort.x - 6.0;
        let sep = Rect::new(x - 9.0, cy - 18.0, 9.0, 36.0);
        x = sep.x - 6.0;
        let lbl_w = |p: &mut Painter, t: &str, chev: bool| 10.0 + 16.0 + 6.0 + p.measure(Face::Ui, button::TEXT, t) + if chev { 4.0 + 12.0 } else { 0.0 } + 10.0;
        let can_make = !self.in_trash() && !self.in_list();
        let widths = [lbl_w(p, "New", true) + 6.0, lbl_w(p, "Upload", false) + 6.0];
        let current = self.crumbs.last().map(|(_, name)| p.measure(Face::Semibold, m.text_title, name)).unwrap_or(0.0);
        let reserve = current.clamp(64.0, 220.0) + 22.0 + if self.crumbs.len() > 1 { 36.0 } else { 0.0 };
        let shown = if can_make {
            super::layout::toolbar_prefix(x - head.x - reserve, &widths, sq + 6.0, false)
        } else { 0 };
        let mut more = None;
        if can_make && shown < widths.len() {
            let more_r = Rect::new(x - sq, cy - sq / 2.0, sq, sq);
            let mut items = Vec::new();
            if shown == 0 {
                items.extend([MenuEntry::new(Tool::NewFolder, "New folder"), MenuEntry::new(Tool::NewFile, "New text file")]);
            }
            items.push(MenuEntry::new(Tool::Upload, "Upload"));
            self.toolbar_more = Some((more_r, items));
            more = Some(more_r);
            x -= sq + 6.0;
        }
        let mut actions = Vec::new();
        for (i, t) in [Tool::New, Tool::Upload].into_iter().take(shown).enumerate().rev() {
            x -= widths[i];
            actions.push((t, Rect::new(x + 6.0, cy - sq / 2.0, widths[i] - 6.0, sq)));
        }
        let start = head.x + 16.0;
        let limit = if can_make { x - 2.0 } else { sort.x - 8.0 };
        self.draw_breadcrumb(p, pal, Rect::new(start, cy - 14.0, (limit - start).max(0.0), tk::BTN_H_SMALL),
            m.text_title, main.w < COMPACT_BREADCRUMB_W);
        for (t, rect) in actions.into_iter().rev() {
            let h = Hit::Tool(t);
            let (icon, label) = if t == Tool::New { (icons::PLUS, "New") } else { (icons::UPLOAD, "Upload") };
            kit::button(p, pal, control_key(h), rect, Some(icon), label, kit::Role::Subtle, self.ix(h));
            if t == Tool::New {
                self.new_rect = Some(rect);
                p.icon(icons::DOWN, 12.0, rect.right() - 16.0, cy, pal.muted);
            }
            self.hits.push((h, rect));
        }
        if let Some(br) = more {
            let hit = Hit::Tool(Tool::ToolbarMore);
            kit::button(p, pal, control_key(hit), br, Some(icons::MORE), "", kit::Role::Subtle, self.ix(hit));
            self.hits.push((hit, br));
        }
        if can_make { p.fill(Rect::new(sep.x + 4.0, sep.y + 8.0, 1.0, sep.h - 16.0), pal.line); }
        // Sort
        let h = Hit::Tool(Tool::Sort);
        self.sort_rect = Some(sort);
        kit::button(p, pal, control_key(h), sort, Some(if self.sort.1 == Dir::Desc { icons::SORT_DESC } else { icons::SORT }), "", kit::Role::Subtle, self.ix(h));
        self.hits.push((h, sort));
        // the grid / list switch
        p.frame(seg, tk::RADIUS_CARD, pal.popup, pal.popup_line);
        for (k, (grid, icon)) in [(true, icons::GRID), (false, icons::LIST)].into_iter().enumerate() {
            let cell = Rect::new(seg.x + 1.0 + k as f32 * 32.0, seg.y + 1.0, 32.0, seg.h - 2.0);
            let on = self.grid == grid;
            if on { p.rbox(cell, tk::RADIUS, pal.accent); } else { kit::fill(p, control_key(Hit::View(grid)), cell, tk::RADIUS, pal.hover, pal.press, self.ix(Hit::View(grid))); }
            p.icon(icon, 14.0, cell.cx(), cell.cy(), if on { pal.on_accent } else { pal.text });
            self.hits.push((Hit::View(grid), cell));
        }
        // Details
        if self.details { p.rbox(info, tk::RADIUS, if self.hover == Some(Hit::Info) { mix(pal.on, pal.text, 0.06) } else { pal.on }); }
        let h = Hit::Info;
        kit::button(p, pal, control_key(h), info, Some(icons::INFO), "", kit::Role::Subtle, self.ix(h));
        self.hits.push((h, info));
    }

    fn draw_breadcrumb(&mut self, p: &mut Painter, pal: &Palette, area: Rect, text: f32, compact: bool) {
        let Some(((_, current), ancestors)) = self.crumbs.split_last() else { return; };
        let widths: Vec<_> = ancestors.iter().map(|(_, name)| p.measure(Face::Ui, text, name) + 12.0).collect();
        let trail = widths.iter().sum::<f32>() + 14.0 * widths.len() as f32;
        let current_w = p.measure(Face::Semibold, text, current) + 12.0;
        let mut x = area.x;
        if !ancestors.is_empty() && (compact || trail + current_w > area.w) {
            let w = current_w.min((area.w - 32.0).max(0.0));
            p.text(Face::Semibold, text, x + 6.0, area.cy(), current, pal.text, (w - 12.0).max(0.0));
            let hit = Hit::CrumbOverflow;
            let rect = Rect::new(x + w, area.y, 30.0, area.h);
            kit::button(p, pal, control_key(hit), rect, Some(icons::MORE), "", kit::Role::Subtle, self.ix(hit));
            self.hits.push((hit, rect));
            return;
        }
        for (i, ((_, name), w)) in ancestors.iter().zip(widths).enumerate() {
            let rect = Rect::new(x, area.y, w, area.h);
            let hit = Hit::Crumb(i);
            kit::fill(p, control_key(hit), rect, tk::RADIUS, pal.hover, pal.press, self.ix(hit));
            self.hits.push((hit, rect));
            p.text(Face::Ui, text, x + 6.0, area.cy(), name, pal.text, w - 12.0);
            p.icon(icons::CHEV_RIGHT, 12.0, rect.right() + 7.0, area.cy(), pal.faint);
            x = rect.right() + 14.0;
        }
        p.text(Face::Semibold, text, x + 6.0, area.cy(), current, pal.text, (area.right() - x - 12.0).max(0.0));
    }

    /// The table: the head with its check box, the rows.
    /// An empty folder, trash, list or search: a line, and in an empty folder an Upload button
    /// (the sidebar's, where a narrow window has folded it away).
    fn draw_empty(&mut self, p: &mut Painter, pal: &Palette, m: &Metrics, area: Rect, text: f32) {
        let searching = !self.query.trim().is_empty();
        if !searching && !self.in_trash() && !self.in_list() && !self.pick && self.note.is_none() {
            let hit = Hit::Tool(Tool::Upload);
            let button = super::states::Extra::Button { icon: icons::UPLOAD, label: "Upload", key: kit::key("files-empty-upload"), ix: self.ix(hit) };
            if let Some(r) = super::states::empty(p, pal, m, area, icons::FOLDER, None, "This folder is empty", "Upload files, or make a folder from New.", button) {
                self.hits.push((Hit::Tool(Tool::Upload), r));
            }
            return;
        }
        let line = if searching { "No matching files." } else if self.in_trash() { "The trash is empty." } else { "Nothing here yet." };
        p.text_center(Face::Ui, text, Rect::new(area.x, area.y, area.w, area.h.min(120.0)), line, pal.muted);
    }

    fn draw_table(&mut self, p: &mut Painter, pal: &Palette, body: Rect, m: &Metrics) {
        let (text, small) = (m.text, m.text_small);
        let count = match body.w {
            w if w >= 620.0 => 5,
            w if w >= 500.0 => 4,
            w if w >= 410.0 => 3,
            _ => 2,
        };
        if self.table.columns().len() != count { self.table = file_table(count, self.sort); }
        self.table.layout(body.w);
        let head = Rect::new(body.x, body.y, body.w, table::HEADER_H);
        let hot = match self.hover { Some(Hit::Col(k)) => Some(HeaderHit::Title(k)), _ => None };
        // the mockups' head (kit `.thead`): column lines the head's whole height, a 12 px chevron
        // as the sort mark (`ic-up s12`), K-files
        let style = table::HeaderStyle::new().edges(table::HeaderEdges::Full).sort_mark(table::SortMark::Chevron);
        table::draw_header_styled(p, pal, &self.table, head, hot, matches!(self.pressed, Some(Hit::Col(_))), style);
        let check = self.table.cell(head, 0);
        table::draw_check(p, pal, check, Tick::new(!self.rows.is_empty() && self.selected_keys.len() == self.rows.len()));
        self.hits.push((Hit::CheckAll, check));
        for (k, c) in self.table.columns().iter().enumerate() {
            if c.sortable { self.hits.push((Hit::Col(k), self.table.cell(head, k))); }
        }
        let area = Rect::new(body.x, head.bottom(), body.w, (body.bottom() - head.bottom()).max(0.0));
        self.list_area = area;
        if self.loading { if let Some(phase) = self.skel { self.skeleton_rows(p, pal, area, phase); } }
        if self.rows.is_empty() && !self.loading {
            self.draw_empty(p, pal, m, area, text);
        }
        let fs = crate::files_view::settings();
        let clip = p.clip(area);
        // the rows' columns: the check 40 wide, the others 4 left of the head's (the mockups' rows
        // are inset 4 on each side)
        let cell = |t: &Table, row: Rect, k: usize| -> Rect {
            let c = t.cell(head, k);
            match k {
                0 => Rect::new(row.x, row.y, 40.0, row.h),
                1 => Rect::new(row.x + 40.0, row.y, (c.right() - 4.0 - row.x - 40.0).max(0.0), row.h),
                _ => Rect::new(c.x - 4.0, row.y, c.w, row.h),
            }
        };
        for (i, row) in self.rows.iter().enumerate() {
            let rr = Rect::new(area.x + 4.0, area.y + 4.0 + i as f32 * self.list_pitch() - self.scroll, area.w - 8.0, self.list_row_h);
            if rr.bottom() < area.y || rr.y > area.bottom() { continue; }
            let selected = self.selected_keys.contains(&row.id);
            let hot = matches!(self.hover, Some(Hit::Row(j) | Hit::Check(j)) if j == i);
            kit::row_fill(p, pal, kit::key(("files-row", &row.id)), rr, selected, kit::Ix::of(hot, matches!(self.pressed, Some(Hit::Row(j) | Hit::Check(j)) if j == i)));
            if !selected && self.ctx.as_deref() == Some(row.id.as_str()) { super::ctxtarget::mark(p, pal, rr, 5.0); }
            let cy = rr.cy();
            let c0 = cell(&self.table, rr, 0);
            table::draw_check(p, pal, c0, Tick::new(selected));
            let c1 = cell(&self.table, rr, 1);
            let (icon, tint) = row_icon(row, &fs, pal);
            // "Show file icons" off: the name starts where the icon did
            let thumb = fs.show_thumbnails && draw_thumb(&mut self.thumbs, p, &row.id, Rect::new(c1.x + 9.0, cy - 9.0, 18.0, 18.0));
            if fs.show_icons && !thumb {
                p.icon(icon, 16.0, c1.x + 10.0 + 8.0, cy, tint);
            }
            let lead = if fs.show_icons || thumb { 16.0 + 8.0 } else { 0.0 };
            let tc = if row.cut { pal.faint } else { pal.text };
            p.text(Face::Ui, text, c1.x + 10.0 + lead, cy - 1.0, &row.name, tc, (c1.w - 10.0 - lead - 10.0).max(0.0));
            if count > 2 {
                let c = cell(&self.table, rr, 2);
                p.text(Face::Ui, text, c.x + 10.0, cy - 1.0, &row.modified, pal.muted, (c.w - 20.0).max(0.0));
            }
            if count > 3 {
                let c = cell(&self.table, rr, 3);
                p.text_right(Face::Ui, text, c.right() - 10.0, cy - 1.0, if row.size.is_empty() { "-" } else { &row.size }, pal.muted);
            }
            if count > 4 {
                let c = cell(&self.table, rr, 4);
                p.text(Face::Ui, text, c.x + 10.0, cy - 1.0, &type_label(&row.name, row.folder, false), pal.muted, (c.w - 20.0).max(0.0));
            }
            self.hits.push((Hit::Row(i), rr));
            self.hits.push((Hit::Check(i), c0));
        }
        p.restore(clip);
        let _ = small;
        self.bar.draw(p, pal, self.scroll_extent(), false);
    }

    /// The table's skeleton: rows at the real pitch, a bar where each cell's text goes.
    fn skeleton_rows(&self, p: &mut Painter, pal: &Palette, area: Rect, phase: f32) {
        let head = Rect::new(area.x, area.y - table::HEADER_H, area.w, table::HEADER_H);
        let c = skeleton::fill(pal, phase);
        let clip = p.clip(area);
        let mut i = 0usize;
        while area.y + 4.0 + i as f32 * self.list_pitch() < area.bottom() {
            let rr = Rect::new(area.x + 4.0, area.y + 4.0 + i as f32 * self.list_pitch(), area.w - 8.0, self.list_row_h);
            let cy = rr.cy() - 1.0;
            let c1 = self.table.cell(head, 1);
            p.rbox(Rect::new(c1.x + 10.0, cy - 8.0, 16.0, 16.0), tk::RADIUS_SM, c);
            skeleton::bar(p, c, c1.x + 10.0 + 24.0, cy, ((c1.w - 44.0) * [0.55, 0.4, 0.7, 0.35, 0.6][i % 5]).max(0.0), 10.0);
            let c2 = self.table.cell(head, 2);
            skeleton::bar(p, c, c2.x + 10.0, cy, (c2.w - 20.0).max(0.0) * 0.7, 10.0);
            let c3 = self.table.cell(head, 3);
            skeleton::bar(p, c, c3.right() - 10.0 - 36.0, cy, 36.0, 10.0);
            let c4 = self.table.cell(head, 4);
            skeleton::bar(p, c, c4.x + 10.0, cy, (c4.w - 20.0).max(0.0) * 0.5, 10.0);
            i += 1;
        }
        p.restore(clip);
    }

    pub(super) fn scroll_extent(&self) -> super::kit::scroll::Extent {
        super::kit::scroll::Extent::vertical(self.list_area, self.content_h(), self.scroll)
    }

    pub(super) fn scroll_to(&mut self, offset: f64) {
        self.scroll = offset as f32;
    }

    pub(super) fn clear_hover(&mut self) -> super::fx::Redraw {
        let Some(hit) = self.hover.take() else { return super::fx::Redraw::Nothing };
        self.rect_of(hit).map(|r| super::fx::Redraw::Rect(r.inset(-4.0))).unwrap_or(super::fx::Redraw::Whole)
    }

    pub fn visible_images(&self) -> Vec<String> {
        self.hits.iter().filter_map(|(hit, rect)| {
            let Hit::Row(i) = hit else { return None };
            let row = self.rows.get(*i)?;
            (!row.folder && rect.y < self.list_area.bottom() && rect.bottom() > self.list_area.y).then(|| row.id.clone())
        }).collect()
    }

    fn draw_thumb(&mut self, p: &mut Painter, key: &str, r: Rect) -> bool {
        draw_thumb(&mut self.thumbs, p, key, r)
    }

    /// The tiles: a folder or a file, its picture or icon, the name and the size.
    fn draw_grid(&mut self, p: &mut Painter, pal: &Palette, area: Rect, m: &Metrics) {
        let text = m.text;
        self.list_area = area;
        let name_line = (text * 1.38).ceil();
        let caption_line = (m.text_caption * 1.38).ceil();
        let thumb_h = (TILE_H - 9.0 - 6.0 - name_line - 6.0 - caption_line - 9.0).min(104.0);
        let usable = (area.w - 32.0).max(0.0);
        self.cols = (((usable + GRID_GAP) / (148.0 + GRID_GAP)).floor() as usize).max(1);
        let tw = (usable - (self.cols as f32 - 1.0) * GRID_GAP) / self.cols as f32;
        if self.rows.is_empty() && !self.loading {
            self.draw_empty(p, pal, m, area, text);
        }
        let fs = crate::files_view::settings();
        let clip = p.clip(area);
        if self.loading && self.rows.is_empty() {
            if let Some(phase) = self.skel {
                let c = skeleton::fill(pal, phase);
                let mut i = 0usize;
                loop {
                    let (col, line) = (i % self.cols, i / self.cols);
                    let t = Rect::new(area.x + 16.0 + col as f32 * (tw + GRID_GAP), area.y + 12.0 + line as f32 * (TILE_H + GRID_GAP), tw, TILE_H);
                    if t.y > area.bottom() { break; }
                    let th = Rect::new(t.x + 9.0, t.y + 9.0, t.w - 18.0, thumb_h);
                    p.rbox(th, tk::RADIUS_CARD, c);
                    let ny = th.bottom() + 6.0 + name_line / 2.0;
                    skeleton::bar(p, c, t.x + 9.0, ny, (t.w - 18.0) * [0.7, 0.5, 0.6][i % 3], 10.0);
                    skeleton::bar(p, c, t.x + 9.0, ny + name_line / 2.0 + 6.0 + caption_line / 2.0, (t.w - 18.0) * 0.45, 8.0);
                    i += 1;
                }
            }
        }
        for (i, row) in self.rows.iter().enumerate() {
            let (col, line) = (i % self.cols, i / self.cols);
            let t = Rect::new(area.x + 16.0 + col as f32 * (tw + GRID_GAP), area.y + 12.0 + line as f32 * (TILE_H + GRID_GAP) - self.scroll, tw, TILE_H);
            if t.bottom() < area.y || t.y > area.bottom() { continue; }
            let selected = self.selected_keys.contains(&row.id);
            let hot = matches!(self.hover, Some(Hit::Row(j) | Hit::Check(j)) if j == i);
            if selected { p.frame(t, tk::RADIUS_POPUP, pal.on, mix(pal.on, pal.accent, 0.40)); }
            else { kit::fill(p, kit::key(("files-tile", &row.id)), t, tk::RADIUS_POPUP, pal.hover, pal.press, kit::Ix::of(hot, matches!(self.pressed, Some(Hit::Row(j) | Hit::Check(j)) if j == i))); }
            if !selected && self.ctx.as_deref() == Some(row.id.as_str()) { super::ctxtarget::mark(p, pal, t, tk::RADIUS_POPUP); }
            let th = Rect::new(t.x + 9.0, t.y + 9.0, t.w - 18.0, thumb_h);
            if !row.folder { p.frame(th, tk::RADIUS_CARD, pal.pane, pal.line); }
            let (icon, tint) = row_icon(row, &fs, pal);
            if !fs.show_thumbnails || !draw_thumb(&mut self.thumbs, p, &row.id, th.inset(1.0)) {
                if fs.show_icons { p.icon(icon, 40.0, th.cx(), th.cy(), tint); }
            }
            if selected || hot { table::draw_check(p, pal, Rect::new(t.x + 6.0, t.y + 6.0, 32.0, 32.0), Tick::new(selected)); }
            let ny = th.bottom() + 6.0 + name_line / 2.0;
            p.text(Face::Ui, text, t.x + 9.0, ny, &row.name, if row.cut { pal.faint } else { pal.text }, t.w - 18.0);
            let sub = if row.folder { format!("{} \u{b7} {}", items_text(files::children(&row.id).len()), row.modified) } else { format!("{} \u{b7} {}", row.size, row.modified) };
            p.text(Face::Ui, m.text_caption, t.x + 9.0, ny + name_line / 2.0 + 6.0 + caption_line / 2.0, &sub, pal.muted, t.w - 18.0);
            self.hits.push((Hit::Row(i), t));
            self.hits.push((Hit::Check(i), Rect::new(t.x + 6.0, t.y + 6.0, 32.0, 32.0)));
        }
        p.restore(clip);
        self.bar.draw(p, pal, self.scroll_extent(), false);
    }

    /// The Details panel: the preview, the name, the actions, the facts.
    fn draw_details(&mut self, p: &mut Painter, pal: &Palette, r: Rect, m: &Metrics) {
        let (text, small) = (m.text, m.text_small);
        p.fill(r, pal.page);
        p.fill(Rect::new(r.x, r.y, 1.0, r.h), pal.line);
        // the head: "Details" and a close button
        let head = Rect::new(r.x + 1.0, r.y, r.w - 1.0, m.pane_head);
        p.text(Face::Semibold, m.text_title, head.x + 14.0, head.cy() - 1.0, "Details", pal.text, head.w - 60.0);
        let close = Rect::new(head.right() - 8.0 - 28.0, head.cy() - 14.0, 28.0, 28.0);
        let ch = Hit::CloseDetails;
        kit::button(p, pal, control_key(ch), close, Some(icons::CROSS), "", kit::Role::Subtle, self.ix(ch));
        self.hits.push((ch, close));
        if self.selected_keys.len() > 1 {
            p.text_center(Face::Ui, small, Rect::new(r.x, head.bottom(), r.w, 60.0), &format!("{} items selected", self.selected_keys.len()), pal.muted);
            return;
        }
        let Some(row) = self.rows.iter().find(|r| self.selected_keys.contains(&r.id)).cloned() else {
            p.text_center(Face::Ui, small, Rect::new(r.x + 16.0, head.bottom(), r.w - 32.0, 60.0), "Select a file to see its details.", pal.muted);
            return;
        };
        let fs = crate::files_view::settings();
        let x = r.x + 1.0 + 16.0;
        let w = r.w - 1.0 - 32.0;
        let mut y = head.bottom();
        // the preview: the type's icon on the pane colour
        let prev = Rect::new(x, y, w, 150.0);
        p.frame(prev, tk::RADIUS_POPUP, pal.pane, pal.line);
        let (icon, tint) = row_icon(&row, &fs, pal);
        if !fs.show_thumbnails || !self.draw_thumb(p, &row.id, prev.inset(1.0)) { p.icon(icon, 48.0, prev.cx(), prev.cy(), tint); }
        y = prev.bottom() + 14.0;
        let name_line = 18.0 * m.text_scale.max(1.0);
        p.text(Face::Semibold, tk::TEXT_SECTION * m.text_scale, x, y + name_line / 2.0, &row.name, pal.text, w);
        y += name_line + 14.0;
        // the actions: Open, Download, more
        let open_w = p.measure(Face::Semibold, button::TEXT, "Open") + 24.0;
        let mut bx = x;
        let acts = [(Tool::Open, open_w, button::Kind::Primary, ""), (Tool::Download, 28.0, button::Kind::Secondary, icons::DOWNLOAD), (Tool::More, 28.0, button::Kind::Subtle, icons::MORE)];
        let trash = self.in_trash();
        for (t, bw, kind, icon) in acts {
            if trash && t != Tool::More { continue; }

            let br = Rect::new(bx, y, bw, tk::BTN_H_SMALL);
            let h = Hit::Tool(t);
            kit::button(p, pal, control_key(h), br, (!icon.is_empty()).then_some(icon), if icon.is_empty() { "Open" } else { "" }, kind.into(), self.ix(h));
            self.hits.push((h, br));
            if t == Tool::More { self.more_rect = Some(br); }
            bx += bw + 8.0;
        }
        y += 28.0 + 18.0;
        // the facts
        let size = if row.folder { "-".to_string() } else { row.size.clone() };
        let created = files::created_of(&row.id);
        let facts = [
            ("Type", type_label(&row.name, row.folder, true)),
            ("Size", size),
            ("Modified", row.modified.clone()),
            ("Created", created),
            ("Location", files::location(&row.id)),
        ];
        let fact_line = 18.0 * m.text_scale.max(1.0);
        for (i, (k, v)) in facts.iter().enumerate() {
            if v.is_empty() { continue; }
            let cy = y + fact_line / 2.0 - 1.0;
            p.text(Face::Ui, text, x, cy, k, pal.muted, 96.0);
            let c = if *k == "Location" { pal.accent } else { pal.text };
            p.text(Face::Ui, text, x + 96.0 + 12.0, cy, v, c, w - 108.0);
            y += fact_line + if i + 1 < facts.len() { 6.0 } else { 0.0 };
        }
    }

    /// The sidebar: Upload, the places, the folder tree, the storage meter.
    fn draw_side(&mut self, p: &mut Painter, pal: &Palette, side: Rect, m: &Metrics) {
        // folded away (the window narrow, or by hand): no sidebar, and nothing of it drawn at the corner
        if side.w <= 0.0 {  return; }
        let s = layout::side_parts(side, m, false, self.meter.is_some());
        // Upload (the accent button) where Compose stands in the mail view
        let can_upload = !self.in_trash() && !self.in_list() && self.note.is_none();
        let up_w = (10.0 + 16.0 + 6.0 + p.measure(Face::Semibold, button::TEXT, "Upload") + 24.0 + 10.0).round();
        let up = Rect::new(s.compose.x, s.compose.y, up_w.min(s.compose.w.max(up_w)), s.compose.h);
        let h = Hit::Tool(Tool::Upload);
        if can_upload {
            kit::button(p, pal, control_key(h), up, Some(icons::UPLOAD), "Upload", kit::Role::Primary, self.ix(h));
            self.hits.push((h, up));
        }
        // the rows
        let area = s.tree;
        let clip = p.clip(area);
        let mut y = area.y;
        let mut sec_drawn = false;
        for i in 0..self.nav.len() {
            let n = self.nav[i].clone();
            if n.depth > 0 && !sec_drawn {
                sec_drawn = true;
                y += 4.0;
                self.draw_section(p, pal, Rect::new(area.x, y, area.w, 32.0));
                y += 32.0;
            }
            let b = Rect::new(area.x, y, area.w, m.row_h);
            y += m.row_pitch;
            if b.bottom() < area.y || b.y > area.bottom() { continue; }
            let selected = self.cwd == n.loc && !(n.loc.is_empty() && n.depth > 0);
            if !self.side_on && selected { self.nav_at = i; }
            self.hits.push((Hit::Nav(i), b));
            kit::row_fill(p, pal, control_key(Hit::Nav(i)), b, selected, self.ix(Hit::Nav(i)));
            if self.side_on && self.nav_at == i { p.outline(b.inset(1.0), 5.0, pal.accent); }
            let (icon_cx, text_x);
            if n.depth == 0 {
                icon_cx = b.x + 18.0;
            } else {
                let step = (n.depth - 1) as f32 * m.indent;
                let chev_cx = b.x + 16.0 + step;
                if n.kids {
                    glyph_chevron(p, chev_cx, b.cy(), m.chevron, n.open, pal.muted);
                    self.hits.push((Hit::NavChev(i), Rect::new(chev_cx - 10.0, b.y, 20.0, b.h)));
                }
                icon_cx = b.x + 40.0 + step;
            }
            text_x = icon_cx + 18.0;
            let tint = if n.depth > 0 { pal.folder } else if selected { pal.text } else { pal.muted };
            p.icon(n.icon, m.icon, icon_cx, b.cy(), tint);
            let cw = if n.count.is_empty() { 0.0 } else { p.measure(Face::Ui, m.text_small, &n.count) + 8.0 };
            p.text(Face::Ui, m.text, text_x, b.cy() - 1.0, &n.label, pal.text, (b.right() - text_x - cw - 6.0).max(0.0));
            if !n.count.is_empty() { p.text_right(Face::Ui, m.text_small, b.right() - 10.0, b.cy() - 1.0, &n.count, pal.muted); }
        }
        p.restore(clip);
        // the storage meter
        if let (Some(meter), Some(quota)) = (s.meter, self.meter) {
            let bar = layout::meter_bar(meter);
            let ty = bar.y - 6.0 - 9.0;
            let (text, frac) = crate::glance::quota_meter(Some(quota));
            let label = if self.separate_quota { "Files storage" } else { "Storage" };
            p.text(Face::Ui, tk::TEXT_SMALL, meter.x, ty, label, pal.muted, 85.0);
            p.text_right(Face::Ui, tk::TEXT_SMALL, meter.right(), ty, &text, pal.muted);
            if frac >= 0.0 {
                p.rbox(bar, tk::RADIUS_TRACK, mix(pal.line, pal.text, 0.18));
                if frac > 0.0 { p.rbox(Rect::new(bar.x, bar.y, (bar.w * frac).max(4.0), bar.h), tk::RADIUS_TRACK, pal.accent); }
            }
        }
    }

    /// The Folders section's head: a chevron and the title.
    fn draw_section(&mut self, p: &mut Painter, pal: &Palette, b: Rect) {
        kit::fill(p, control_key(Hit::NavHead), b, tk::RADIUS_CARD, pal.hover, pal.press, self.ix(Hit::NavHead));
        glyph_chevron(p, b.x + 16.0, b.cy(), 12.0, self.side_open, pal.muted);
        p.text(Face::Semibold, tk::TEXT_SMALL, b.x + 30.0, b.cy() - 2.0, "Folders", pal.muted, b.w - 40.0);
        self.hits.push((Hit::NavHead, b));
    }

    /// The rect of a hit as last drawn (automation).
    pub fn rect_of(&self, h: Hit) -> Option<Rect> { self.hits.iter().find(|x| x.0 == h).map(|x| x.1) }

    pub fn folder_rect(&self, key: &str) -> Option<Rect> {
        let index = self.nav.iter().position(|n| n.loc == key)?;
        self.rect_of(Hit::Nav(index))
    }
}


/// A disclosure chevron (right closed, down open).
pub fn draw_raster(p: &mut Painter, image: &crate::ui_types::Raster, area: Rect, zoom: f32) {
    let w = image.width() as f32;
    let h = image.height() as f32;
    let scale = (area.w / w).min(area.h / h) * zoom;
    let rect = Rect::new(area.cx() - w * scale / 2.0, area.cy() - h * scale / 2.0, w * scale, h * scale);
    let clip = p.clip(area);
    p.image(image.as_raw(), image.width(), image.height(), rect, 4.0, 1.0);
    p.restore(clip);
}

pub fn draw_thumb_raster(p: &mut Painter, image: &crate::ui_types::Raster, area: Rect) {
    let x = area.w / image.width() as f32;
    let y = area.h / image.height() as f32;
    draw_raster(p, image, area, x.max(y) / x.min(y));
}

fn draw_thumb(cache: &mut crate::files_view::Lru<Option<crate::ui_types::Raster>>, p: &mut Painter, key: &str, area: Rect) -> bool {
    let Some(blob_key) = files::node(key).and_then(|n| crate::files_view::thumb_key(&n)) else { return false };
    let Some(Some(image)) = cache.get(&blob_key) else { return false };
    draw_thumb_raster(p, &image, area);
    true
}

pub(super) fn move_label(keys: &[String]) -> String {
    if let [key] = keys {
        return files::node(key).and_then(|n| n["name"].as_str().map(str::to_owned)).unwrap_or_default();
    }
    format!("{} items", keys.len())
}

fn glyph_chevron(p: &mut Painter, cx: f32, cy: f32, size: f32, open: bool, c: Rgb) {
    mdshared_ui::glyph::draw_disclosure(p, cx, cy, size, if open { 1.0 } else { 0.0 }, c);
}

/// The icon of a row and its colour: the type's own colour (Settings > Files, coloured icons) or muted.
fn row_icon(row: &FileRow, fs: &crate::files_view::FilesSettings, pal: &Palette) -> (&'static str, Rgb) {
    if row.folder { return (icons::FOLDER, if fs.colored_icons { pal.folder } else { pal.muted }); }
    let icon = file_icon(&row.name);
    (icon, if fs.colored_icons { file_tint(&row.name) } else { pal.muted })
}

/// The colour of a file type's icon (the mockups' `.fc-*`).
pub fn file_tint(name: &str) -> Rgb {
    use tk::FileKind::*;
    tk::file_colour(match file_icon(name) {
        i if i == icons::PDF => Pdf,
        i if i == icons::SHEET => Sheet,
        i if i == icons::IMAGE => Image,
        i if i == icons::ZIP => Archive,
        i if i == icons::VIDEO => Video,
        _ => Other,
    })
}

/// "6 items".
fn items_text(n: usize) -> String { if n == 1 { "1 item".into() } else { format!("{n} items") } }

/// The type column's words ("PDF", "JPEG image"); `long`: the Details panel's ("PDF document").
pub fn type_label(name: &str, folder: bool, long: bool) -> String {
    if folder { return "Folder".into(); }
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let s = match ext.as_str() {
        "pdf" => if long { "PDF document" } else { "PDF" }.to_string(),
        "jpg" | "jpeg" => "JPEG image".into(),
        "png" => "PNG image".into(),
        "gif" => "GIF image".into(),
        "webp" | "bmp" | "heic" | "svg" => format!("{} image", ext.to_uppercase()),
        "xls" | "xlsx" | "ods" | "csv" => "Spreadsheet".into(),
        "doc" | "docx" | "odt" | "rtf" => "Document".into(),
        "mp4" | "mov" | "mkv" | "avi" | "webm" => "Video".into(),
        "mp3" | "wav" | "flac" | "ogg" | "m4a" => "Audio".into(),
        "zip" | "7z" | "rar" | "tar" | "gz" => "ZIP archive".into(),
        "txt" | "md" | "log" => "Text".into(),
        "" => "File".into(),
        e => format!("{} file", e.to_uppercase()),
    };
    s
}

/// The type icon of a file, by its name (Bulwark file-icons, reduced to the icons the app has).
pub fn file_icon(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default().as_str() {
        "pdf" => icons::PDF,
        "xls" | "xlsx" | "csv" | "ods" => icons::SHEET,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "heic" => icons::IMAGE,
        "zip" | "7z" | "rar" | "tar" | "gz" => icons::ZIP,
        "mp4" | "mov" | "mkv" | "avi" | "webm" => icons::VIDEO,
        _ => icons::DOC,
    }
}

/// The quota line (Bulwark storage line): "1.2 GB of 5 GB used", or what is used when there is
/// no limit. None: the server reports none.
pub fn quota_line(q: Option<(u64, u64)>) -> Option<String> {
    let (text, frac) = crate::glance::quota_meter(q);
    q.map(|_| if frac < 0.0 { text } else { format!("{text} used ({:.0}%)", frac * 100.0) })
}

impl textin::Fields for Page {
    /// One field: the name being typed.
    type Key = ();

    fn text_at(&self, x: f32, y: f32) -> Option<()> {
        if self.details_cover(x, y) { return None; }
        (self.edit.is_some() && self.hit(x, y) == Some(Hit::Field)).then_some(())
    }

    fn text_focus(&self) -> Option<()> { self.edit.as_ref().map(|_| ()) }

    fn text_slots(&mut self) -> Vec<Slot<'_, ()>> {
        let r = self.hits.iter().rev().find(|(h, _)| *h == Hit::Field).map(|(_, r)| *r).unwrap_or_default();
        match self.edit.as_mut() {
            Some(e) => vec![Slot { key: (), field: Field::Framed(&mut e.field), input: &mut self.edit_in, r }],
            None => vec![],
        }
    }

    fn text_edited(&mut self, _: ()) {}

    fn text_menu_open(&self) -> bool { self.edit.is_some() && self.edit_in.menu_open() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn load() {
        let nodes = vec![
            json!({"id": "d1", "parentId": null, "name": "Documents", "@type": "Directory"}),
            json!({"id": "f1", "parentId": "d1", "name": "Plan.pdf", "@type": "File", "blobId": "b1", "size": 2048, "mediaType": "application/pdf"}),
            json!({"id": "f2", "parentId": null, "name": "notes.txt", "@type": "File", "blobId": "b2", "size": 10, "mediaType": "text/plain"}),
        ];
        files::install(nodes, "A");
    }

    #[test]
    fn files_table_and_grid_have_draggable_bars() {
        let _prefs = crate::settings::CacheScope::new();
        let nodes = (0..80).map(|i| json!({
            "id": format!("file-{i}"), "parentId": null, "name": format!("File {i}"),
            "@type": "File", "blobId": "demo", "size": 10
        })).collect();
        files::install(nodes, "A");
        let mut page = Page::new(false);
        page.refresh();
        let mut bmp = mdshared_text::Bitmap::new(800, 480);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        for grid in [false, true] {
            page.grid = grid;
            page.scroll = 0.0;
            page.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &mdshared_ui::theme::LIGHT,
                Rect::default(), Rect::new(0.0, 0.0, 800.0, 480.0), &Metrics::DEFAULT, true);
            let extent = page.scroll_extent();
            let bottom = kit::scroll::exercise_vertical_bar(&mut page.bar, extent);
            page.scroll_to(bottom);
            assert_eq!(f64::from(page.scroll), bottom);
        }
    }

    #[test]
    fn a_hover_over_file_rows_draws_the_rows_not_the_window() {
        let _prefs = crate::settings::CacheScope::new();
        use crate::ui::fx::Redraw;
        load();
        let mut page = Page::new(false);
        page.refresh();
        let (w, h) = (1280u32, 800u32);
        let mut bmp = mdshared_text::Bitmap::new(w, h);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        let (side, main) = (Rect::new(60.0, 40.0, 240.0, 760.0), Rect::new(300.0, 40.0, 980.0, 760.0));
        page.draw(&mut painter, &mdshared_ui::theme::LIGHT, side, main, &Metrics::DEFAULT, true);
        let rows: Vec<Rect> = (0..page.rows.len()).filter_map(|i| page.rect_of(Hit::Row(i))).collect();
        assert!(rows.len() >= 2, "rows were drawn");
        // onto the first row, then the second: the two rows, no more
        let (a, b) = (rows[0], rows[1]);
        assert!(matches!(page.pointer_move_redraw(a.cx(), a.cy()), Redraw::Rect(_) | Redraw::Whole));
        let Redraw::Rect(r) = page.pointer_move_redraw(b.cx(), b.cy()) else { panic!("the two rows") };
        assert!(r.y <= a.y && r.bottom() >= b.bottom());
        assert!(r.w * r.h < 0.25 * (w * h) as f32, "{r:?}");
        // over the same row again nothing changes
        assert_eq!(page.pointer_move_redraw(b.cx() + 1.0, b.cy()), Redraw::Nothing);
    }

    /// An empty folder offers Upload where it says so (the sidebar's button is folded away in a
    /// narrow window); the trash and a search say a line and offer nothing. Narrow, no column
    /// runs off the view's edge.
    #[test]
    fn pr68_3_narrow_details_leave_both_inline_editors_clickable() {
        let _prefs = crate::settings::CacheScope::new();
        load();
        let mut page = Page::new(false);
        page.refresh();
        page.details = true;
        let mut bmp = mdshared_text::Bitmap::new(800, 600);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let area = Rect::new(105.0, 40.0, 695.0, 560.0);
        for rename in [Some("file".to_string()), None] {
            page.start_edit(rename, false, "Example");
            page.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &mdshared_ui::theme::LIGHT, Rect::default(), area, &Metrics::DEFAULT, true);
            assert!(page.details && page.rect_of(Hit::CloseDetails).is_some());
            for hit in [Hit::Field, Hit::EditOk, Hit::EditCancel] {
                let rect = page.rect_of(hit).unwrap();
                assert_eq!(page.hit(rect.right() - 1.0, rect.cy()), Some(hit));
            }
        }
    }

    #[test]
    fn cal_12_narrow_details_leave_the_table_at_full_width() {
        let _prefs = crate::settings::CacheScope::new();
        load();
        let mut page = Page::new(false);
        page.refresh();
        page.details = true;
        page.grid = false;
        page.crumbs = vec![("".into(), "My files".into()), ("projects".into(), "Projects".into()), ("offsite".into(), "Offsite".into())];
        let mut bmp = mdshared_text::Bitmap::new(720, 500);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let area = Rect::new(0.0, 0.0, 720.0, 500.0);
        page.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &mdshared_ui::theme::LIGHT, Rect::default(), area, &Metrics::DEFAULT, true);
        assert_eq!(page.list_area.w, area.w);
        assert!(page.rect_of(Hit::CloseDetails).is_some());
        assert_eq!(page.hit(700.0, 420.0), Some(Hit::DetailsPanel));
        let crumb = page.rect_of(Hit::CrumbOverflow).expect("parents in overflow");
        page.press(crumb.cx(), crumb.cy(), 1, Mods::default());
        let Act::Menu(_, parents) = page.release(crumb.cx(), crumb.cy()) else { panic!("parent menu"); };
        assert_eq!(parents.iter().map(|item| item.label.as_str()).collect::<Vec<_>>(), ["My files", "Projects"]);
        let narrower = Rect::new(0.0, 0.0, 380.0, 500.0);
        page.details = false;
        page.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &mdshared_ui::theme::LIGHT, Rect::default(), narrower, &Metrics::DEFAULT, true);
        assert_eq!(page.table.columns().len(), 2);
        assert!(page.table.cell(narrower, 1).w > 300.0);
    }

    #[test]
    fn an_empty_folder_offers_upload_and_a_narrow_table_fits() {
        let _prefs = crate::settings::CacheScope::new();
        load();
        let mut page = Page::new(false);
        page.refresh();
        page.rows.clear();
        let mut bmp = mdshared_text::Bitmap::new(520, 480);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut draw = |page: &mut Page| {
            let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
            page.draw(&mut painter, &mdshared_ui::theme::LIGHT, Rect::default(), Rect::new(48.0, 40.0, 472.0, 440.0), &Metrics::DEFAULT, true);
        };
        draw(&mut page);
        let in_list = |page: &Page| page.hits.iter().any(|(h, r)| *h == Hit::Tool(Tool::Upload) && page.list_area.contains(r.cx(), r.cy()));
        assert!(in_list(&page), "Upload in the empty folder");
        page.query = "zzz".into();
        draw(&mut page);
        assert!(!in_list(&page), "a search offers no upload");
        page.query.clear();
        page.refresh();
        draw(&mut page);
        let last = page.table.spans().last().unwrap();
        assert!(page.table.width() <= 472.5 && last.x + last.w <= 472.5, "the table is {} wide in 472", page.table.width());
    }

    #[test]
    fn settings_apply_live_and_the_details_panel_is_remembered() {
        let _prefs = crate::settings::CacheScope::new();
        load();
        let mut page = Page::new(false);
        assert!(page.details && !page.grid);
        let mut prefs = serde_json::Map::new();
        crate::files_view::set_field(&mut prefs, "files:defaultViewMode", &json!("grid"));
        crate::files_view::set_field(&mut prefs, "files:defaultSortKey", &json!("size"));
        crate::files_view::set_field(&mut prefs, "files:defaultSortDir", &json!("desc"));
        crate::settings::set_pref(crate::files_view::SETTINGS_KEY, prefs[crate::files_view::SETTINGS_KEY].clone());
        page.settings_changed("files:defaultViewMode");
        page.settings_changed("files:defaultSortKey");
        assert!(page.grid);
        assert_eq!(page.sort, (SortKey::Size, Dir::Desc));
        page.details = true;
        page.save_details();
        page.details = false;
        page.save_details();
        assert!(!Page::new(false).details, "closed stays closed");
        assert!(Page::new(true).details, "the picker is not remembered");
        page.details = true;
        page.save_details();
        assert!(Page::new(false).details);
    }

    #[test]
    fn narrow_file_toolbar_places_creation_and_upload_in_more() {
        load();
        let mut page = Page::new(false);
        page.refresh();
        let mut bmp = mdshared_text::Bitmap::new(520, 480);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        let main = Rect::new(240.0, 40.0, 280.0, 440.0);
        page.draw_calhead(&mut painter, &mdshared_ui::theme::LIGHT, main, &Metrics::DEFAULT);
        let Act::Menu(anchor, items) = page.tool(Tool::ToolbarMore) else { panic!("More is missing"); };
        assert!(anchor.x >= main.x && anchor.right() <= main.right());
        assert_eq!(items.into_iter().map(|i| i.tool).collect::<Vec<_>>(), [Tool::NewFolder, Tool::NewFile, Tool::Upload]);
        let mut menu = mdshared_ui::menu::Menu::new(
            vec![mdshared_ui::menu::Item::new(Tool::NewFolder, "New folder"), mdshared_ui::menu::Item::new(Tool::Upload, "Upload")],
            anchor.x, anchor.bottom(), false,
        );
        menu.step(true);
        assert_eq!(menu.activate().map(|(tool, _)| tool), Some(Tool::NewFolder));
    }

    #[test]
    fn selection_more_cannot_act_on_the_remaining_files_after_live_removal() {
        load();
        let mut page = Page::new(false);
        page.refresh();
        page.select_all();
        let selection = MenuSelection { cwd: page.cwd.clone(), ids: page.selection() };
        assert!(page.matches_menu_selection(&selection));
        assert_eq!(page.selection_tool(Tool::Delete, &selection), Act::DeleteMany(selection.ids.clone()));
        // Apply a removal to the store first, even before the page has repainted or refreshed.
        files::install(vec![json!({"id":"f2","parentId":null,"name":"notes.txt","@type":"File"})], "A");
        assert_eq!(page.selection_tool(Tool::Delete, &selection), Act::None);
        page.refresh();
        assert!(!page.matches_menu_selection(&selection));
        assert_eq!(page.selection_tool(Tool::Delete, &selection), Act::None);
    }

    #[test]
    fn a_press_on_the_name_puts_the_caret_there_instead_of_selecting_it_all() {
        use crate::ui::textin::{Field, Fields};
        use mdshared_ui::textfield::FieldOutcome;
        load();
        let mut p = Page::new(false);
        p.refresh();
        p.start_edit(None, false, "Quarterly reports");
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        {
            let mut bmp = mdshared_text::Bitmap::new(1280, 800);
            let mut pt = Painter::new(&mut bmp, &mut gfx, 1.0);
            p.draw(&mut pt, &mdshared_ui::theme::LIGHT, Rect::new(0.0, 40.0, 240.0, 760.0), Rect::new(240.0, 40.0, 1040.0, 760.0), &Metrics::DEFAULT, true);
        }
        let r = p.hits.iter().find(|(h, _)| *h == Hit::Field).map(|(_, r)| *r).expect("the name was drawn");
        let x = {
            let mut bmp = mdshared_text::Bitmap::new(4, 4);
            let mut pt = Painter::new(&mut bmp, &mut gfx, 1.0);
            r.x + field::PAD + pt.measure(Face::Ui, field::TEXT, "Quarterly rep") + 0.5
        };
        assert_eq!(p.text_at(x, r.cy()), Some(()));
        // the page's own press no longer selects the whole name; its input puts the caret there
        assert_eq!(p.press(x, r.cy(), 1, Mods::default()), Act::Redraw);
        {
            let mut slots = p.text_slots();
            let s = &mut slots[0];
            let Field::Framed(f) = &mut s.field else { panic!("a framed field") };
            let area = f.input_area(s.r, 1.0);
            assert_eq!(s.input.press(f.field_mut(), &mut gfx, area, (x, r.cy()), Mods::default(), std::time::Instant::now()), FieldOutcome::Focus);
            assert_eq!(f.field().caret(), (13, 13));
            assert!(!f.field().has_selection());
        }
    }

    #[test]
    fn the_sidebar_is_walked_with_the_arrow_keys_and_enter() {
        load();
        let mut p = Page::new(false);
        p.refresh();
        let none = Mods::default();
        assert_eq!(p.nav_at, 0);
        assert_eq!(p.side_key(&KeyName::Down, none), Act::Redraw);
        assert_eq!(p.nav_at, 1, "Recent");
        assert_eq!(p.side_key(&KeyName::Enter, none), Act::Redraw);
        assert_eq!(p.cwd, files::RECENT_LOC);
        assert_eq!(p.side_key(&KeyName::End, none), Act::Redraw);
        let last = p.nav.len() - 1;
        assert_eq!(p.nav_at, last);
        assert_eq!(p.side_key(&KeyName::Up, Mods { ctrl: true, ..none }), Act::Unused, "a shortcut is not the sidebar's");
        assert_eq!(p.side_key(&KeyName::Tab, none), Act::Unused, "Tab leaves it");
        // the Folders tree: Right opens a folder with children, Left closes it
        let i = p.nav.iter().position(|n| n.depth > 0 && n.kids);
        if let Some(i) = i {
            p.nav_at = i;
            let open = p.nav[i].open;
            assert_eq!(p.side_key(if open { &KeyName::Left } else { &KeyName::Right }, none), Act::Redraw);
            assert_ne!(p.nav[i].open, open);
        }
    }

    #[test]
    fn browses_into_a_folder_and_back() {
        load();
        let mut p = Page::new(false);
        p.refresh();
        assert_eq!(p.rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Documents", "notes.txt"]);
        assert_eq!(p.activate(0), Act::Redraw);
        assert_eq!(p.cwd, "d1");
        assert_eq!(p.rows[0].name, "Plan.pdf");
        assert_eq!(p.crumbs.iter().map(|c| c.1.as_str()).collect::<Vec<_>>(), ["My files", "Documents"]);
        assert_eq!(p.activate(0), Act::Open("f1".into()));
        p.up();
        assert_eq!(p.cwd, "");
    }

    #[test]
    fn external_upload_hits_only_visible_folder_rows_and_tiles() {
        load();
        let mut p = Page::new(false);
        p.refresh();
        for (grid, row_height) in [(false, 28.0), (true, 160.0)] {
            p.grid = grid;
            p.list_area = Rect::new(300.0, 140.0, 300.0, 380.0);
            let folder = Rect::new(310.0, 135.0, 145.0, row_height);
            let check = Rect::new(314.0, 141.0, 18.0, 18.0);
            let file = Rect::new(465.0, 140.0, 130.0, row_height);
            p.hits = vec![(Hit::Row(0), folder), (Hit::Check(0), check), (Hit::Row(1), file)];
            assert_eq!(p.upload_folder_at(360.0, 150.0).as_deref(), Some("d1"));
            assert_eq!(p.upload_folder_at(check.cx(), check.cy()).as_deref(), Some("d1"));
            assert_eq!(p.upload_folder_at(360.0, 137.0), None, "the folder is clipped");
            assert_eq!(p.upload_folder_at(file.cx(), file.cy()), None);
        }
        p.cwd = files::TRASH_LOC.into();
        assert_eq!(p.upload_folder_at(360.0, 150.0), None);
    }

    #[test]
    fn the_toolbar_follows_the_selection() {
        load();
        let mut p = Page::new(false);
        p.refresh();
        assert!(!p.tools().contains(&Tool::Download));
        p.select(1, Mods::default(), false);
        assert!(p.tools().contains(&Tool::Download) && p.tools().contains(&Tool::Move));
        assert_eq!(p.tool(Tool::Download), Act::Download("f2".into()));
        assert_eq!(p.tool(Tool::Delete), Act::DeleteMany(vec!["f2".into()]));
    }

    /// Ctrl+Z and Ctrl+Y undo and redo typing in a one-line field (toolkit K-undo, on in every
    /// field mdmail makes): here the new folder's name.
    #[test]
    fn ctrl_z_undoes_typing_in_a_one_line_field() {
        load();
        let mut p = Page::new(false);
        p.refresh();
        assert_eq!(p.tool(Tool::NewFolder), Act::Redraw);
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        // nothing typed yet: Ctrl+Z is not the field's (the window's own goes on: a held send)
        assert_eq!(p.key(&KeyName::Char('z'), ctrl, None), Act::None);
        assert_eq!(p.key(&KeyName::Char('y'), ctrl, None), Act::None);
        for c in "Photos".chars() { p.key(&KeyName::Char(c), Mods::default(), Some(&c.to_string())); }
        assert_eq!(p.edit.as_ref().unwrap().field.text(), "Photos");
        assert_eq!(p.key(&KeyName::Char('z'), ctrl, None), Act::Redraw);
        assert_eq!(p.edit.as_ref().unwrap().field.text(), "");
        assert_eq!(p.key(&KeyName::Char('y'), ctrl, None), Act::Redraw);
        assert_eq!(p.edit.as_ref().unwrap().field.text(), "Photos");
        // nothing left to redo: Ctrl+Y goes on
        assert_eq!(p.key(&KeyName::Char('y'), ctrl, None), Act::None);
        // a caret move ends a typing step, even when it comes back: "a", Left, Right, "b", then
        // Ctrl+Z takes only the "b" (toolkit #199 D13)
        p.edit.as_mut().unwrap().field.field_mut().set_text("");
        p.key(&KeyName::Char('a'), Mods::default(), Some("a"));
        p.key(&KeyName::Left, Mods::default(), None);
        p.key(&KeyName::Right, Mods::default(), None);
        p.key(&KeyName::Char('b'), Mods::default(), Some("b"));
        assert_eq!(p.edit.as_ref().unwrap().field.text(), "ab");
        assert_eq!(p.key(&KeyName::Char('z'), ctrl, None), Act::Redraw);
        assert_eq!(p.edit.as_ref().unwrap().field.text(), "a");
    }

    #[test]
    fn a_new_folder_and_a_rename_are_typed_then_sent() {
        load();
        let mut p = Page::new(false);
        p.refresh();
        assert_eq!(p.tool(Tool::NewFolder), Act::Redraw);
        assert!(matches!(p.commit_edit(), Act::Say(_)), "no empty name");
        p.edit.as_mut().unwrap().field.field_mut().set_text(" Photos ");
        assert_eq!(p.key(&KeyName::Enter, Mods::default(), None), Act::NewFolder("Photos".into()));
        p.select(1, Mods::default(), false);
        p.tool(Tool::Rename);
        assert_eq!(p.edit.as_ref().unwrap().field.text(), "notes.txt");
        // the same name changes nothing
        assert_eq!(p.commit_edit(), Act::Redraw);
        p.tool(Tool::Rename);
        p.edit.as_mut().unwrap().field.field_mut().set_text("todo.txt");
        assert_eq!(p.commit_edit(), Act::Rename("f2".into(), "todo.txt".into()));
    }

    #[test]
    fn move_offers_only_valid_destinations() {
        load();
        let mut p = Page::new(false);
        p.refresh();
        p.select(1, Mods::default(), false);
        let Act::MovePicker(k, targets) = p.tool(Tool::Move) else { panic!("expected the folder picker") };
        assert_eq!(k, ["f2"]);
        assert_eq!(targets.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["d1"]);
        // a target that went away is no move
        assert!(files::move_plan("f2", "gone").is_none());
    }

    #[test]
    fn delete_requests_confirmation_for_trash_and_permanent_delete() {
        let nodes = vec![
            json!({"id": "t", "parentId": null, "name": files::TRASH_NAME, "@type": "Directory"}),
            json!({"id": "x", "parentId": "t", "name": "old.txt", "@type": "File", "blobId": "b", "size": 1}),
            json!({"id": "y", "parentId": null, "name": "keep.txt", "@type": "File", "blobId": "c", "size": 1}),
        ];
        files::install(nodes, "A");
        let mut p = Page::new(false);
        p.refresh();
        p.select(0, Mods::default(), false);
        assert_eq!(p.tool(Tool::Delete), Act::DeleteMany(vec!["y".into()]));
        p.open(files::TRASH_LOC);
        p.select(0, Mods::default(), false);
        assert_eq!(p.key(&KeyName::Delete, Mods::default(), None), Act::DeleteMany(vec!["x".into()]));
        assert_eq!(p.key(&KeyName::F(2), Mods::default(), None), Act::Unused);
        assert!(p.edit.is_none());
    }

    #[test]
    fn the_picker_ticks_files_only_and_keeps_the_views_folder() {
        load();
        files::set_cwd("d1");
        let mut p = Page::new(true);
        p.refresh();
        assert_eq!(files::cwd(), "d1", "the Files view's folder is left alone");
        assert_eq!(p.tool(Tool::Attach), Act::Say("Select files to attach.".into()));
        p.toggle_pick(0);
        assert!(p.picked.is_empty(), "a folder is not ticked");
        p.toggle_pick(1);
        p.activate(0);
        p.toggle_pick(0);
        assert_eq!(p.tool(Tool::Attach), Act::Attach(vec!["f2".into(), "f1".into()]));
        assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::Cancel);
        assert_eq!(p.tools(), [Tool::Cancel, Tool::Attach]);
    }

    #[test]
    fn lists_that_are_no_folder_and_the_sort() {
        load();
        files::bind_view(&crate::login_store::new_id());
        files::toggle_star(&files::view_login(), "f2");
        let mut p = Page::new(false);
        p.refresh();
        p.open(files::STARRED_LOC);
        assert_eq!(p.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["f2"]);
        assert_eq!(p.crumbs.iter().map(|c| c.1.as_str()).collect::<Vec<_>>(), ["Starred"]);
        assert!(!p.tools().contains(&Tool::Upload) && p.tool(Tool::Upload) == Act::None, "nothing is uploaded into a list");
        assert_eq!(p.up(), Act::Redraw);
        assert_eq!(p.cwd, "");
        files::toggle_star(&files::view_login(), "f2");
        // a second ask for the same order turns it round
        p.refresh();
        p.set_sort(SortKey::Name);
        assert_eq!(p.sort, (SortKey::Name, Dir::Desc));
        assert_eq!(p.rows[0].name, "Documents", "folders stay first");
        p.set_sort(SortKey::Size);
        assert_eq!(p.sort, (SortKey::Size, Dir::Asc));
    }

    #[test]
    fn cut_copy_paste_and_duplicate_follow_bulwark() {
        load();
        let mut p = Page::new(false);
        p.refresh();
        assert!(matches!(p.tool(Tool::Paste), Act::None), "nothing to paste yet");
        let file = p.rows.iter().position(|r| !r.folder).expect("a file");
        p.select(file, Mods::default(), false);
        let k = p.rows[file].id.clone();
        assert!(matches!(p.tool(Tool::Duplicate), Act::Duplicate(ref d) if *d == k));
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        assert!(matches!(p.key(&KeyName::Char('c'), ctrl, Some("c")), Act::Redraw));
        assert!(files::has_clipboard());
        assert!(matches!(p.key(&KeyName::Char('v'), ctrl, Some("v")), Act::Paste));
        // a folder is not duplicated (Bulwark offers Duplicate on files only)
        if let Some(dir) = p.rows.iter().position(|r| r.folder) {
            p.select(dir, Mods::default(), false);
            assert!(!p.row_menu().iter().any(|e| e.tool == Tool::Duplicate));
            assert!(matches!(p.tool(Tool::Duplicate), Act::None));
        }
        // Paste in the folder's empty space
        p.selected_keys.clear();
        files::set_clipboard_keys(vec![k], true);
        let mut bmp = mdshared_text::Bitmap::new(900, 600);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
        p.draw(&mut painter, &mdshared_ui::theme::LIGHT, Rect::new(0.0, 0.0, 200.0, 600.0), Rect::new(200.0, 0.0, 700.0, 600.0), &Metrics::DEFAULT, false);
        let a = p.list_area;
        let Act::Menu(_, items) = p.context(a.x + 4.0, a.bottom() - 2.0) else { panic!("no menu in the empty space") };
        assert_eq!(items.iter().map(|i| i.tool).collect::<Vec<_>>(), [Tool::Paste]);
        files::set_clipboard_keys(vec![], false);
    }

    #[test]
    fn the_row_menu_and_the_type_words() {
        load();
        let mut p = Page::new(false);
        p.refresh();
        assert!(p.row_menu().is_empty());
        p.select(1, Mods::default(), false);
        let tools: Vec<Tool> = p.row_menu().iter().map(|e| e.tool).collect();
        assert_eq!(tools, [Tool::Open, Tool::Download, Tool::Zip, Tool::Rename, Tool::Duplicate, Tool::Move, Tool::Cut, Tool::Copy, Tool::Star, Tool::Delete]);
        assert_eq!(type_label("a.JPG", false, false), "JPEG image");
        assert_eq!(type_label("a.pdf", false, true), "PDF document");
        assert_eq!(type_label("x", true, false), "Folder");
        assert_eq!(type_label("a.rs", false, false), "RS file");
    }

    #[test]
    fn a_right_click_selects_the_target_and_trash_has_no_star() {
        let nodes = vec![
            json!({"id": "t", "parentId": null, "name": files::TRASH_NAME, "@type": "Directory"}),
            json!({"id": "x", "parentId": "t", "name": "a.txt", "@type": "File", "blobId": "b", "size": 1}),
            json!({"id": "z", "parentId": "t", "name": "b.txt", "@type": "File", "blobId": "c", "size": 1}),
        ];
        files::install(nodes, "A");
        let mut p = Page::new(false);
        p.open(files::TRASH_LOC);
        p.hits = vec![(Hit::Row(0), Rect::new(0.0, 0.0, 100.0, 20.0)), (Hit::Row(1), Rect::new(0.0, 20.0, 100.0, 20.0))];
        p.select(0, Mods::default(), false);
        assert!(matches!(p.context(5.0, 5.0), Act::Menu(..)));
        assert_eq!(p.tool(Tool::Delete), Act::DeleteMany(vec!["x".into()]));
        p.context(5.0, 25.0);
        assert_eq!(p.tool(Tool::Delete), Act::DeleteMany(vec!["z".into()]));
        assert_eq!(p.tool(Tool::Star), Act::None);
        assert!(!files::is_starred("x"), "nothing is starred in the trash");
    }

    #[test]
    fn the_quota_line() {
        assert_eq!(quota_line(None), None);
        assert!(quota_line(Some((5, 0))).unwrap().ends_with(" used"));
        assert!(quota_line(Some((1, 4))).unwrap().ends_with("(25%)"));
        assert_eq!(quota_line(Some((2_100_000_000, 10_000_000_000))).as_deref(), Some("2.1 GB of 10 GB used (21%)"));
    }

    #[test]
    fn tools_parse_by_label_or_name() {
        assert_eq!(Tool::parse("new folder"), Some(Tool::NewFolder));
        assert_eq!(Tool::parse("NewFolder"), Some(Tool::NewFolder));
        assert_eq!(Tool::parse("x"), None);
    }
}

#[cfg(test)]
mod confirm_tests {
    use super::*;
    use serde_json::json;


    /// The probe of the one right-click rule: select A, right-click B (the menu acts on B alone,
    /// the selection stays A), right-click inside a two-row selection (it acts on both).
    #[test]
    fn context_probe_files() {
        files::install(vec![
            json!({"id": "a", "parentId": null, "name": "a.txt", "@type": "File", "blobId": "b1", "size": 1}),
            json!({"id": "b", "parentId": null, "name": "b.txt", "@type": "File", "blobId": "b2", "size": 1}),
            json!({"id": "c", "parentId": null, "name": "c.txt", "@type": "File", "blobId": "b3", "size": 1}),
        ], "A");
        let mut p = Page::new(false);
        p.refresh();
        let at: Vec<Rect> = (0..3).map(|i| Rect::new(0.0, i as f32 * 30.0, 100.0, 28.0)).collect();
        p.hits = at.iter().enumerate().map(|(i, r)| (Hit::Row(i), *r)).collect();
        p.select(0, Mods::default(), false);
        assert!(matches!(p.context(5.0, at[1].cy()), Act::Menu(..)));
        assert_eq!(p.ctx_row(), Some("b"));
        assert_eq!(p.selection(), ["a"], "A stays selected");
        assert_eq!(p.tool(Tool::Delete), Act::DeleteMany(vec!["b".into()]), "B alone");
        p.set_ctx(None);
        p.select(1, Mods { ctrl: true, ..Mods::default() }, false);
        assert!(matches!(p.context(5.0, at[0].cy()), Act::Menu(..)));
        assert_eq!(p.ctx_row(), None);
        assert_eq!(p.tool(Tool::Delete), Act::DeleteMany(vec!["a".into(), "b".into()]), "the selection");
    }
    #[test]
    fn stale_row_and_checkbox_hits_are_ignored() {
        let mut page = Page::new(false);
        let rect = Rect::new(0.0, 0.0, 100.0, 30.0);
        for hit in [Hit::Row(22), Hit::Check(22)] {
            page.hits = vec![(hit, rect)];
            assert_eq!(page.press(5.0, 5.0, 1, Mods::default()), Act::None);
            assert_eq!(page.context(5.0, 5.0), Act::None);
            assert_eq!(page.release(5.0, 5.0), Act::None);
        }
    }

    #[test]
    fn trash_keeps_the_shift_selection_after_refresh() {
        files::install(vec![
            json!({"id": "t", "parentId": null, "name": files::TRASH_NAME, "@type": "Directory"}),
            json!({"id": "x", "parentId": "t", "name": "a.txt", "@type": "File", "blobId": "b", "size": 1}),
            json!({"id": "z", "parentId": "t", "name": "b.txt", "@type": "File", "blobId": "c", "size": 1}),
        ], "A");
        let mut p = Page::new(false);
        p.open(files::TRASH_LOC);
        p.select(0, Mods::default(), false);
        let shift = Mods { shift: true, ..Mods::default() };
        p.key(&KeyName::Down, shift, None);
        assert_eq!(p.selection(), ["x", "z"]);
        p.refresh();
        assert_eq!(p.key(&KeyName::Delete, Mods::default(), None), Act::DeleteMany(vec!["x".into(), "z".into()]));
    }

    #[test]
    fn attach_from_files_keeps_file_names_visible_at_smallest_and_normal_widths() {
        files::install(vec![
            json!({"id": "f1", "parentId": null, "name": "Quarterly-budget-2026.pdf", "@type": "File", "blobId": "b1", "size": 24576, "modified": "2026-12-10T10:00:00Z"}),
        ], "A");
        // 520x480 picker width (~368px -> inner ~328px) drops Modified first so file names stay wide.
        let narrow_cols = Rect::new(PAD, 0.0, 368.0 - 2.0 * PAD, COLS_H);
        let narrow = pick_columns(narrow_cols, true);
        assert!(narrow.name_w >= 140.0, "narrow name_w={}", narrow.name_w);
        assert!(narrow.date_x.is_none());
        // Very narrow picker drops Size too so file names never collapse.
        let tiny_cols = Rect::new(PAD, 0.0, 260.0 - 2.0 * PAD, COLS_H);
        let tiny = pick_columns(tiny_cols, true);
        assert!(tiny.name_w >= 120.0, "tiny name_w={}", tiny.name_w);
        assert!(tiny.size_x.is_none() && tiny.date_x.is_none());
        // Normal 1280x800 picker width (760px) keeps Name, Size and Modified.
        let wide_cols = Rect::new(PAD, 0.0, 760.0 - 2.0 * PAD, COLS_H);
        let wide = pick_columns(wide_cols, true);
        assert!(wide.name_w >= 250.0, "wide name_w={}", wide.name_w);
        assert!(wide.size_x.is_some() && wide.date_x.is_some());

        let mut page = Page::new(true);
        page.refresh();
        let pal = crate::ui::metrics::Colours::new(false).pal;
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        for (w, h) in [(368_u32, 432_u32), (760_u32, 560_u32)] {
            let mut bmp = mdshared_text::Bitmap::new(w, h);
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            let r = Rect::new(0.0, 0.0, w as f32, h as f32);
            page.draw_pick(&mut p, &pal, r, 13.5, 12.0, false);
            let cols = pick_columns(Rect::new(PAD, 0.0, w as f32 - 2.0 * PAD, COLS_H), true);
            let row_y = (HEAD_H + COLS_H + ROW_H * 0.5) as usize;
            let x0 = cols.name_x.ceil() as usize;
            let x1 = (cols.name_x + cols.name_w.min(100.0)).floor() as usize;
            let bg = [pal.page[0], pal.page[1], pal.page[2]];
            let has_ink = ((row_y - 6)..=(row_y + 6)).any(|y| {
                (x0..x1).any(|x| {
                    let o = (y * w as usize + x) * 4;
                    bmp.pixels[o..o + 3] != bg
                })
            });
            assert!(has_ink, "no file name ink drawn at {w}x{h}");
        }
    }
}

const PICK_SIZE_W: f32 = 90.0;
const PICK_DATE_W: f32 = 170.0;
const PICK_MIN_NAME_W: f32 = 140.0;

#[derive(Clone, Copy, Debug)]
struct PickCols {
    name_x: f32,
    name_w: f32,
    size_x: Option<f32>,
    date_x: Option<f32>,
}

fn pick_columns(cols: Rect, pick: bool) -> PickCols {
    let name_x = cols.x + if pick { 64.0 } else { 36.0 };
    let avail = (cols.right() - name_x).max(0.0);
    if avail >= PICK_MIN_NAME_W + 8.0 + PICK_SIZE_W + 12.0 + PICK_DATE_W {
        let date_x = cols.right() - PICK_DATE_W;
        let size_x = date_x - PICK_SIZE_W - 12.0;
        PickCols { name_x, name_w: (size_x - name_x - 8.0).max(0.0), size_x: Some(size_x), date_x: Some(date_x) }
    } else if avail >= PICK_MIN_NAME_W + 8.0 + PICK_SIZE_W + if pick { 20.0 } else { 0.0 } {
        let size_x = cols.right() - PICK_SIZE_W - if pick { 20.0 } else { 0.0 };
        PickCols { name_x, name_w: (size_x - name_x - 8.0).max(0.0), size_x: Some(size_x), date_x: None }
    } else {
        PickCols { name_x, name_w: (avail - if pick { 20.0 } else { 8.0 }).max(0.0), size_x: None, date_x: None }
    }
}
