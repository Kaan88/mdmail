//! The window's side of the Files view (Bulwark files-app) and of the composer's "Attach from
//! Files" picker (Bulwark file-picker-dialog): loading the file storage (`files::fetch_nodes`,
//! FileNode/query + FileNode/get of every account with `urn:ietf:params:jmap:filenode`), the
//! quota line (`Client::files_quota`), the workers for upload (streamed from disk), download
//! (streamed to disk), new folder, rename, move, delete and restore, the demo's files, and the
//! `files` automation command. The page itself is `ui::files_page`.

use super::*;
use crate::{files, files_x as transfer};

struct UploadQuestion {
    cwd: String,
    job: transfer::Job,
    asking: transfer::Asking,
    original: Vec<Value>,
    all: bool,
    hits: Vec<(ConflictButton, Rect)>,
    pressed: Option<ConflictButton>,
    focus: usize,
    sample: Option<LocalFileSample>,
    sample_stamp: Arc<()>,
    wait_enter_release: bool,
}

/// The upload conflict as a dialog of the builder. Keep both is the safe answer (the accent, the
/// keyboard starts there); Replace overwrites what is there, so it is a plain button; Skip stands
/// left of them. Escape is not one of its buttons: it gives the whole upload up.
pub(super) fn conflict_dialog(name: &str, w: f32) -> crate::ui::dialog::Dialog {
    use crate::ui::dialog::{Dialog, Role};
    Dialog::new(format!("{name} already exists."), "").no_escape().width(w).content(376.0 - 56.0 - 20.0 - mdshared_ui::overlay::DIALOG_FOOTER)
        .button(Role::Cancel, "Skip").button(Role::SafeDefault, "Keep both").button(Role::Secondary, "Replace")
}

struct LocalFileSample {
    size: u64,
    modified: Option<chrono::DateTime<chrono::Local>>,
    picture: Option<crate::ui_types::Raster>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConflictButton { All, Skip, Keep, Replace }

#[derive(Clone, Copy, PartialEq, Eq)]
enum StatusButton { Undo, RetiredUndo, Close }

const FILES_STATUS_INSET: f32 = 74.0;
pub(super) const FILES_CLEAR_TIMER: &str = "mdmail.files-clear";

use crate::ui::files_page::{self, Act, Page};

#[path = "files_preview.rs"]
mod preview;
pub(super) use preview::{att_can_preview, PreviewAction};
use preview::FilePreview;

const CAP: &str = "urn:ietf:params:jmap:filenode";

/// The Files view's and the picker's state.
#[derive(Default)]
pub(super) struct FilesUi {
    pub page: Option<Page>,
    /// The composer's "Attach from Files" picker, drawn over the composer.
    pub picker: Option<Page>,
    pub(super) loaded: bool,
    pub(super) loading: bool,
    load_epoch: u64,
    /// The server has no file storage: the view says so.
    no_storage: bool,
    error: Option<String>,
    quota: Option<String>,
    /// The drive's (used, total) for the sidebar's meter.
    quota_raw: Option<(u64, u64)>,
    separate_quota: bool,
    /// A reload was asked for while one ran.
    pub(super) again: bool,
    search_file: Option<(String, String)>,
    upload: Option<UploadQuestion>,
    undo: Vec<(String, String)>,
    undo_rect: Option<Rect>,
    retired_undo: Option<(Rect, std::time::Instant)>,
    status_close_rect: Option<Rect>,
    status_pressed: Option<StatusButton>,
    undo_until: Option<std::time::Instant>,
    preview: Option<FilePreview>,
    preview_web: Option<crate::ui::webview::MailWeb>,
    preview_seq: u64,
    preview_web_place: crate::ui::webview::Place,
    preview_web_starts: u32,
    thumb_retry: std::collections::HashMap<String, std::time::Instant>,
    zip_job: Option<Arc<transfer::ZipJob>>,
    thumb_work: Option<String>,
}

impl Drop for FilesUi {
    fn drop(&mut self) {
        if let Some(job) = &self.zip_job { job.abandon(); }
    }
}

impl Shell {
    /// Another session or account: nothing of the last one's files is kept.
    pub(super) fn files_reset(&mut self, cx: &mut Cx<'_, Msg>) {
        self.files_close_preview(cx);
        self.timers.cancel(Timer::FilesUndo);
        self.timers.cancel(Timer::FilesThumb);
        let web = self.files.preview_web.take();
        let seq = self.files.preview_seq;
        let starts = self.files.preview_web_starts;
        let load_epoch = self.files.load_epoch.wrapping_add(1);
        files::reset();
        self.files = FilesUi::default();
        self.files.preview_web = web;
        self.files.preview_seq = seq;
        self.files.preview_web_starts = starts;
        self.files.load_epoch = load_epoch;
    }

    /// The rail's Files.
    pub(super) fn open_files(&mut self, cx: &mut Cx<'_, Msg>) {
        let notice = self.leave_settings_notice();
        files::bind_view(&self.rec_account());
        if self.files.page.is_none() { self.files.page = Some(Page::new(false)); }
        self.set_view(cx, RailItem::Files);
        self.files_load(!crate::livesync::push_supported(crate::livesync::View::Files));
        if let Some(notice) = notice { self.status = notice; }
        self.focus.focus(Fid::Files);
    }

    pub(super) fn open_global_file(&mut self, cx: &mut Cx<'_, Msg>, id: String, place: String) {
        self.open_files(cx);
        self.files.search_file = Some((id, place));
        self.select_global_file();
    }

    fn select_global_file(&mut self) {
        if !self.files.loaded || self.view != RailItem::Files { return; }
        let Some((id, place)) = self.files.search_file.take() else { return };
        if let Some(page) = self.files.page.as_mut() {
            page.open(&place);
            if id != place {
                if let Some(i) = page.rows.iter().position(|row| row.id == id) { page.select(i, Mods::default(), false); }
                page.details = page.sel.is_some();
            }
        }
    }

    /// The composer's "From Files".
    pub(super) fn open_file_picker(&mut self, cx: &mut Cx<'_, Msg>) {
        if !matches!(self.session, Session::Live { .. } | Session::Demo { .. }) { return cx.request_redraw_all(); }
        self.status.clear();
        files::bind_view(&self.rec_account());
        self.files.picker = Some(Page::new(true));
        self.files_load(false);
        if self.files.no_storage {
            self.files.picker = None;
            if let Some(k) = self.composer.as_mut() { k.note = "This server has no file storage.".into(); k.note_error = true; }
        } else {
            self.focus.focus(Fid::Files);
        }
        cx.request_redraw_all();
    }

    /// Refresh a loaded tree (also used by search), or queue one refresh behind its first read.
    pub(super) fn files_pushed(&mut self) {
        if self.files.loaded || self.files.loading || self.view == RailItem::Files || self.files.picker.is_some() {
            self.files_load(true);
        }
    }

    /// Reads the file storage (once, or `again`), then shows it.
    pub(super) fn files_load(&mut self, again: bool) {
        let epoch = self.files.load_epoch;
        match &self.session {
            // the demo's artificial delay (`MDMAIL_DEMO_LATENCY_MS`): the files come after it, as a server's would
            Session::Demo { account } if !self.files.loaded && !super::preload::demo_latency().is_zero() => {
                if !self.files.loading {
                    self.files.loading = true;
                    let (account, lat) = (*account, super::preload::demo_latency());
                    std::thread::spawn(move || {
                        std::thread::sleep(lat);
                        post::hop(move |sh, cx| {
                            if sh.files.load_epoch != epoch { return; }
                            sh.files.loading = false;
                            match demo::files(account) {
                                Some(nodes) => {
                                    files::install(nodes, &format!("demo{account}"));
                                    sh.files.loaded = true;
                                    sh.files.quota = files_page::quota_line(demo::files_quota(account));
                                    sh.files.quota_raw = demo::files_quota(account);
                                }
                                None => sh.files.no_storage = true,
                            }
                            sh.files_refresh();
                            cx.request_redraw_all();
                        });
                    });
                }
            }
            Session::Demo { account } => {
                match demo::files(*account) {
                    Some(nodes) => {
                        if !self.files.loaded { files::install(nodes, &format!("demo{account}")); }
                        self.files.loaded = true;
                        self.files.quota = files_page::quota_line(demo::files_quota(*account));
                        self.files.quota_raw = demo::files_quota(*account);
                    }
                    None => self.files.no_storage = true,
                }
            }
            Session::Live { client, .. } => {
                if !client.has(CAP) { self.files.no_storage = true; }
                // a reload asked while one runs: read again once it lands (it may predate the change)
                else if self.files.loading { if again { self.files.again = true; } }
                else if again || !self.files.loaded {
                    self.files.loading = true;
                    let c = client.clone();
                    let view = crate::livesync::View::Files;
                    let gen = crate::livesync::begin_load(view);
                    std::thread::spawn(move || {
                        let res = files::fetch_nodes(&c);
                        let quota = c.files_quota().ok().flatten();
                        post::hop(move |sh, cx| {
                            if sh.files.load_epoch != epoch || !sh.is_live(&c) { return; }
                            sh.files.loading = false;
                            match res {
                                Ok(l) => {
                                    if crate::livesync::loaded(view, &c.state_key(), &l.states, l.complete, gen) {
                                        sh.pim_reconnect_pending.insert(view);
                                    }
                                    files::store(l);
                                    sh.files.loaded = true;
                                    sh.files.error = None;
                                }
                                Err(e) => {
                                    crate::livesync::load_failed(view, &c.state_key(), gen);
                                    sh.files.error = Some(e);
                                }
                            }
                            sh.files.quota_raw = quota.map(|(amount, _)| amount);
                            sh.files.separate_quota = quota.is_some_and(|(_, separate)| separate);
                            sh.files.quota = quota.and_then(|(amount, separate)| {
                                let line = files_page::quota_line(Some(amount))?;
                                Some(if separate { format!("Files storage: {line}") } else { line })
                            });
                            sh.files_refresh();
                            if std::mem::take(&mut sh.files.again) { sh.files_load(true); }
                            sh.retry_pim_after_load(view);
                            cx.request_redraw_all();
                        });
                    });
                }
            }
            _ => {}
        }
        self.files_refresh();
    }

    pub(super) fn apply_files_push(&mut self, ds: &[crate::livesync::Applied]) {
        files::apply_live(ds);
        self.files_refresh();
    }

    /// The pages read the nodes held in memory again.
    fn files_refresh(&mut self) {
        let note = if self.files.no_storage {
            Some("This server has no file storage. Files needs a server with JMAP file storage (FileNode), such as Stalwart with it turned on.".to_string())
        } else if let Some(e) = &self.files.error.clone().filter(|_| !self.files.loaded) {
            Some(format!("Could not load the files: {e}"))
        } else { None };
        // not loaded and nothing to say: the table shows its skeleton, not words
        let loading = note.is_none() && !self.files.loaded;
        let retry = !self.files.no_storage && note.is_some();
        let quota = self.files.quota.clone();
        let raw = self.files.quota_raw;
        for p in [self.files.page.as_mut(), self.files.picker.as_mut()].into_iter().flatten() {
            p.note = note.clone();
            p.note_retry = retry;
            p.loading = loading;
            p.quota = quota.clone();
            p.meter = raw;
            p.separate_quota = self.files.separate_quota;
            p.refresh();
        }
        self.select_global_file();
    }

    /// A change went through (or failed): the status, then the storage read again (the demo's
    /// nodes are already changed).
    fn files_done(&mut self, cx: &mut Cx<'_, Msg>, said: Status) {
        if let Some(p) = self.files.page.as_mut() { p.busy = None; }
        self.status = said;
        if matches!(self.session, Session::Live { .. }) { self.files_load(true); } else { self.files_refresh(); }
        cx.request_redraw_all();
    }

    /// Runs a FileNode/set (account, arguments) off the UI thread, or on the demo's nodes.
    fn files_set(&mut self, cx: &mut Cx<'_, Msg>, plan: Option<(String, Value)>, ok: String) {
        let Some((acc, args)) = plan else { return self.files_done(cx, Status::warning("That item is no longer there.")) };
        match &self.session {
            Session::Live { client, .. } => {
                let c = client.clone();
                std::thread::spawn(move || {
                    let res = files::node_set(&c, &acc, args);
                    post::hop(move |sh, cx| { if sh.is_live(&c) { sh.files_done(cx, match res { Ok(_) => Status::success(ok), Err(e) => Status::error(format!("Failed: {e}")) }); } });
                });
            }
            _ => { demo_set(&args); self.files_done(cx, Status::success(ok)); }
        }
    }

    fn files_act(&mut self, cx: &mut Cx<'_, Msg>, a: Act) {
        let login = self.files.picker.as_ref().or(self.files.page.as_ref()).map(|page| page.login.clone()).unwrap_or_default();
        let name_of = |k: &str| files::node(k).and_then(|n| n["name"].as_str().map(String::from)).unwrap_or_default();
        match a {
            Act::None | Act::Unused => return,
            Act::Redraw => {}
            Act::Menu(anchor, entries) => return self.files_menu(cx, anchor, entries, None),
            Act::SelectionMenu(anchor, entries, selection) =>
                return self.files_menu(cx, anchor, entries, Some(Arc::new(selection))),
            Act::Say(s) => self.status = s.as_warning(),
            Act::Refresh => { self.status.clear(); self.files_load(true); }
            Act::Upload => self.files_upload(cx),
            Act::Download(k) => self.files_download(cx, &login, &k),
            Act::Zip(keys) => self.files_zip(cx, &keys),
            Act::CancelZip => self.files_cancel_zip(),
            Act::NewFile(name) => self.files_new_text(cx, &name),
            Act::Open(k) => {
                let Some(n) = files::node(&k) else { return };
                if crate::files_view::opens_in_app(&n) { self.files_preview(cx, &k); return; }
                // the name as it is written to disk (bidi marks and bad characters gone), so
                // the check sees the type Windows will see
                let name = crate::attachments::safe_file_name(&name_of(&k));
                let (acc, blob, mime) = (files::acc_of(&n), n["blobId"].as_str().unwrap_or("").to_string(), files::mime(&n));
                match &self.session {
                    // a type Windows runs is never opened from here: saved only
                    _ if crate::platform::risky_attachment(&name) => self.status = format!("{name} could run code: download it instead.").as_warning(),
                    _ if crate::automation::enabled() => {
                        files::note_recent(&login, &k);
                        self.status = format!("Automation: external open requested for {name}.").into();
                    }
                    Session::Live { client, .. } => {
                        files::note_recent(&login, &k);
                        self.status = format!("Opening {name}\u{2026}").as_info();
                        let c = client.clone();
                        std::thread::spawn(move || {
                            let res = open_copy(&name, |out| c.download_to(&acc, &blob, &name, &mime, out).map(|_| ()));
                            post::hop(move |sh, cx| {
                                if !sh.is_live(&c) { return; }
                                match res {
                                    Ok(p) => { crate::oauth::open_browser(&p.to_string_lossy()); sh.status.clear(); }
                                    Err(e) => sh.status = says::file_open_failed(&name, &e),
                                }
                                cx.request_redraw_all();
                            });
                        });
                    }
                    _ => {
                        let res = open_copy(&name, |out| out.write_all(&demo::blob_bytes(&blob, &name)).map_err(|e| e.to_string()));
                        self.status = match res { Ok(_) => Status::success(format!("Demo: {name} was written to the temp folder; it is not opened.")), Err(e) => says::file_open_failed(&name, &e) };
                    }
                }
            }
            Act::NewFolder(name) => {
                let cwd = self.files.page.as_ref().map(|p| p.cwd.clone()).unwrap_or_default();
                match files::new_folder_plan(&cwd, &name) {
                    Err(e) => self.status = e.as_error(),
                    Ok((draft, acc, parent, name)) => {
                        let node = if draft { json!({"@type": "Directory", "parentId": parent, "name": name}) } else { json!({"parentId": parent, "name": name}) };
                        let ok = format!("Made the folder {name}");
                        self.files_set(cx, Some((acc, json!({"create": {"n": node}, "onExists": "rename"}))), ok);
                    }
                }
            }
            Act::Rename(k, name) => {
                let plan = files::node(&k).map(|n| (files::acc_of(&n), json!({"update": {files::raw_id(&n): {"name": name}}})));
                self.files_set(cx, plan, format!("Renamed to {name}"));
            }
            Act::MoveMany(keys, to) => self.files_move_many(cx, &keys, &to),
            Act::MovePicker(keys, targets) => {
                let login = files::view_login();
                let label = format!("Move “{}” to", files_page::move_label(&keys));
                let keys: Arc<[String]> = keys.into();
                let rows = targets.into_iter().map(|(to, label)| {
                    let name = label.trim_start();
                    let depth = (label.len() - name.len()) / 3;
                    let pick = Pick::FileMove { login: login.clone(), keys: keys.clone(), to };
                    mdshared_ui::submenu::FolderRow::new(pick, name, depth).with_icon(icons::FOLDER)
                });
                let content = self.frame(cx).content;
                let anchor = Rect::new(content.cx(), content.y + self.m.pane_head, 0.0, 0.0);
                self.open_folder_popup(cx, Item::new(Pick::File(files_page::Tool::Move), label).icon(icons::MOVE_TO),
                    super::reading::folder_picker(rows, None), anchor, super::winmenu::PickerOwner::Other);
            }
            Act::Restore(k) => { let what = name_of(&k); self.files_set(cx, files::restore_plan(&k), format!("Restored {what}")); }
            Act::DeleteMany(keys) => {
                let items = files::top_level_selection(&keys).into_iter()
                    .filter(|key| files::node(key).is_some())
                    .map(|key| { let permanent = files::deletes_permanently(&key); (key, permanent) }).collect::<Vec<_>>();
                if !items.is_empty() { self.ask_open(super::folder_menu::Ask::Files(items)); }
            }
            Act::Attach(keys) => self.files_attach(cx, keys),
            Act::Paste => self.files_paste(),
            Act::Duplicate(k) => self.files_duplicate(cx, &k),
            Act::Cancel => { self.files.picker = None; self.focus.focus(Fid::Comp(super::super::composer::Part::Body)); }
        }
        cx.request_redraw_all();
    }

    /// Paste what Cut or Copy took into the folder on screen (Bulwark 1.22.2): a cut within one
    /// account moves, anything else copies.
    fn files_paste(&mut self) {
        if self.files.page.as_ref().is_none_or(|p| p.busy.is_some()) { return; }
        let Session::Live { client, .. } = &self.session else { self.status = "Paste needs a server: the demo's files stay as they are.".as_warning(); return };
        let Some(op) = files::paste_op() else { return };
        let c = client.clone();
        self.files_busy("Pasting\u{2026}".into());
        std::thread::spawn(move || {
            let res = files::paste(&c, &op);
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                if matches!(res, Ok(true)) { files::clear_cut(&op.keys); }
                sh.files_done(cx, match res { Ok(true) => Status::success("Moved here"), Ok(false) => Status::success("Pasted"), Err(e) => Status::error(format!("Paste failed: {e}")) });
            });
        });
    }

    /// "Duplicate": a copy of a file next to it, "name (copy).ext".
    fn files_duplicate(&mut self, cx: &mut Cx<'_, Msg>, k: &str) {
        if self.files.page.as_ref().is_none_or(|p| p.busy.is_some()) { return; }
        let Session::Live { client, .. } = &self.session else { self.status = "Duplicate needs a server: the demo's files stay as they are.".as_warning(); return };
        let Some(op) = files::duplicate_op(k) else { return self.files_done(cx, Status::warning("That item is no longer there.")) };
        let c = client.clone();
        let name = op.name.clone();
        self.files_busy("Duplicating\u{2026}".into());
        std::thread::spawn(move || {
            let res = files::duplicate(&c, &op);
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                sh.files_done(cx, match res { Ok(()) => Status::success(format!("Made {name}")), Err(e) => Status::error(format!("Duplicate failed: {e}")) });
            });
        });
    }

    fn files_busy(&mut self, msg: String) {
        if let Some(page) = self.files.page.as_mut() { page.busy = Some(msg); }
    }

    pub(super) fn files_picker_move(&mut self, cx: &mut Cx<'_, Msg>, login: &str, keys: &[String], to: &str) {
        if self.view == RailItem::Files && login == files::view_login() {
            self.files_move_many(cx, keys, to);
        }
    }

    fn files_move_many(&mut self, cx: &mut Cx<'_, Msg>, keys: &[String], to: &str) {
        if self.files.page.as_ref().is_none_or(|p| p.busy.is_some()) { return; }
        let keys = files::top_level_selection(keys);
        let plans: Option<Vec<_>> = keys.iter().map(|key| files::move_plan(key, to)).collect();
        let Some(plans) = plans.filter(|p| !p.is_empty()) else {
            self.status = "That folder can no longer accept the selection.".as_warning();
            return;
        };
        // where each item is now: the toast's Undo moves them back
        let back: Vec<_> = keys.iter().filter_map(|key| files::back_plan(key)).collect();
        let undo = (back.len() == plans.len()).then(|| self.undo_action(UndoOp::FilesMove(back)));
        self.files_run_plans(cx, plans, "Moving items…", "Moved", undo);
    }

    /// The Undo of a move: the items go back to the folders they came from.
    pub(super) fn files_undo_move(&mut self, cx: &mut Cx<'_, Msg>, plans: Vec<(String, Value)>) {
        match self.files.page.as_ref() {
            None => { self.status = Status::warning("Open Files to undo the move.").with_action(self.undo_action(UndoOp::FilesMove(plans))); return cx.request_redraw_all(); }
            Some(p) if p.busy.is_some() => { self.status = Status::warning("Files is still working. Try Undo again when it is done.").with_action(self.undo_action(UndoOp::FilesMove(plans))); return cx.request_redraw_all(); }
            Some(_) => {}
        }
        self.files_run_plans(cx, plans, "Moving items back…", "Moved back", None);
    }

    fn files_run_plans(&mut self, cx: &mut Cx<'_, Msg>, plans: Vec<(String, Value)>, busy: &str, verb: &'static str, undo: Option<StatusAction>) {
        let total = plans.len();
        self.files_busy(busy.into());
        // the line says what was done; when all of it went, it offers Undo
        let said = move |errors: &[String]| {
            let line = operation_result(verb, total, errors);
            match undo { Some(a) if errors.is_empty() => line.with_action(a), _ => line }
        };
        if let Session::Live { client, .. } = &self.session {
            let c = client.clone();
            std::thread::spawn(move || {
                let errors = plans.into_iter().filter_map(|(acc, args)| files::node_set(&c, &acc, args).err()).collect::<Vec<_>>();
                let message = said(&errors);
                post::hop(move |sh, cx| { if sh.is_live(&c) { sh.files_done(cx, message); } });
            });
        } else {
            for (_, args) in plans { demo_set(&args); }
            self.files_done(cx, said(&[]));
        }
    }

    pub(super) fn files_delete(&mut self, cx: &mut Cx<'_, Msg>, items: Vec<(String, bool)>) {
        if self.files.page.as_ref().is_none_or(|p| p.busy.is_some()) { return; }
        if items.iter().any(|(key, permanent)| files::node(key).is_none() || files::deletes_permanently(key) != *permanent) {
            self.status = "The selection changed. Review it and try again.".as_warning();
            return;
        }
        let total = items.len();
        self.files_busy("Deleting items…".into());
        if let Session::Live { client, .. } = &self.session {
            let c = client.clone();
            let ops: Vec<_> = items.into_iter().filter_map(|(key, _)| files::delete_op(&key).map(|op| (key, op))).collect();
            std::thread::spawn(move || {
                let attempted = ops.len();
                let mut undo = Vec::new();
                let mut purged = 0;
                let mut errors = Vec::new();
                let mut trash_folders = std::collections::BTreeMap::new();
                for (key, mut op) in ops {
                    if let files::DeleteOp::Trash { acc, draft, trash, .. } = &mut op {
                        if trash.is_none() {
                            let created = trash_folders.entry(acc.clone()).or_insert_with(|| files::create_in(&c, *draft, acc, None, files::TRASH_NAME, None));
                            match created {
                                Ok(id) => *trash = Some(id.clone()),
                                Err(e) => { errors.push(e.clone()); continue; }
                            }
                        }
                    }
                    match files::delete(&c, &op) {
                        Ok(Some(batch)) => undo.push((key, batch)),
                        Ok(None) => purged += 1,
                        Err(e) => errors.push(e),
                    }
                }
                post::hop(move |sh, cx| { if sh.is_live(&c) { sh.files_deleted(cx, total, attempted, purged, undo, errors); } });
            });
        } else {
            let mut undo = vec![];
            let mut purged = 0;
            for (i, (key, permanent)) in items.into_iter().enumerate() {
                let Some(node) = files::node(&key) else { continue };
                let id = files::raw_id(&node);
                if permanent {
                    demo_set(&json!({"destroy": [id]}));
                    purged += 1;
                    continue;
                }
                let trash = files::with_nodes(|ns| ns.iter().find(|n| n["name"] == files::TRASH_NAME && n["parentId"].is_null()).map(files::raw_id));
                let trash = trash.unwrap_or_else(|| {
                    demo_set(&json!({"create": {"trash": {"@type": "Directory", "name": files::TRASH_NAME}}}));
                    "demo-new-trash".into()
                });
                let ms = chrono::Utc::now().timestamp_millis();
                let cid = format!("batch-{ms}-{i}");
                let batch = format!("demo-new-{cid}");
                let name = files::trash_batch_name(node["parentId"].as_str(), ms + i as i64);
                demo_set(&json!({"create": {cid: {"@type": "Directory", "parentId": trash, "name": name}}}));
                demo_set(&json!({"update": {id: {"parentId": batch}}}));
                undo.push((key, batch));
            }
            self.files_deleted(cx, total, purged + undo.len(), purged, undo, vec![]);
        }
    }

    fn files_deleted(&mut self, cx: &mut Cx<'_, Msg>, requested: usize, attempted: usize, purged: usize, undo: Vec<(String, String)>, errors: Vec<String>) {
        self.timers.cancel(Timer::FilesUndo);
        self.files.retired_undo = None;
        let now = cx.now();
        self.files.undo_until = (!undo.is_empty()).then(|| now + Timer::FilesUndo.delay());
        if self.files.undo_until.is_some() { self.timers.arm(Timer::FilesUndo, now); }
        let trashed = undo.len();
        self.files.undo = undo;
        let count = |n: usize| format!("{n} {}", if n == 1 { "item" } else { "items" });
        let mut parts = vec![];
        if trashed > 0 { parts.push(format!("Moved {} to Trash", count(trashed))); }
        if purged > 0 { parts.push(format!("Deleted {} for good", count(purged))); }
        if let Some(error) = errors.first() { parts.push(format!("Failed to delete {} ({error})", count(errors.len()))); }
        let skipped = requested.saturating_sub(attempted);
        if skipped > 0 { parts.push(format!("Skipped {}", count(skipped))); }
        let said = parts.join(" · ");
        // some of it did not go (or was left out): a warning, an error when none of it went
        self.files_done(cx, if errors.is_empty() && skipped == 0 { Status::success(said) }
            else if trashed + purged == 0 && !errors.is_empty() { Status::error(said) } else { Status::warning(said) });
    }

    fn files_can_undo(&self) -> bool {
        !self.files.undo.is_empty() && !self.files.loading
            && self.files.undo_until.is_some_and(|t| t > std::time::Instant::now())
            && self.files.page.as_ref().is_some_and(|p| p.busy.is_none())
    }

    fn files_undo_at(&self) -> Option<std::time::Instant> {
        self.files.undo_until.filter(|_| self.files_can_undo()).map(|until| until - Timer::FilesUndo.delay())
    }

    pub(super) fn refresh_files_preview_undo(&self) {
        let app_undo = self.files_has_preview() && !self.popups().any() && self.preview_undo_is_latest(self.files_undo_at());
        if let Some(web) = &self.files.preview_web { web.set_file_undo(app_undo); }
    }

    fn files_undo(&mut self, cx: &mut Cx<'_, Msg>) {
        if !self.files_can_undo() { return; }
        self.timers.cancel(Timer::FilesUndo);
        let undo = std::mem::take(&mut self.files.undo);
        let total = undo.len();
        let plans: Vec<_> = undo.into_iter().filter_map(|(key, batch)| {
            let node = files::node(&key)?;
            (node["parentId"] == batch).then(|| files::restore_plan(&key)).flatten()
        }).collect();
        if plans.len() != total {
            self.status = "The deleted items changed. Check Trash before restoring them.".as_warning();
            cx.request_redraw_all();
            return;
        }
        self.files_run_plans(cx, plans, "Restoring items…", "Restored", None);
    }

    fn files_upload(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(page) = self.files.page.as_ref() else { return };
        if page.busy.is_some() || page.in_list() || page.in_trash() { return; }
        let cwd = page.cwd.clone();
        let Some(picked) = crate::automation::pick_files().filter(|f| !f.is_empty()) else { return };
        self.files_upload_paths(cx, cwd, picked);
    }

    pub(super) fn files_drop_refusal(&self) -> Option<&'static str> {
        if self.files_has_preview() {
            Some("Close the file preview first, then drop the files again.")
        } else if self.files.picker.is_some() {
            Some("Close the attachment picker first, then drop the files again.")
        } else if self.view == RailItem::Files {
            if self.files.upload.is_some() {
                Some("Answer the upload question first, then drop the files again.")
            } else if self.files.page.as_ref().is_some_and(Page::popup_open) {
                Some("Finish editing in Files first, then drop the files again.")
            } else if self.files.page.as_ref().is_some_and(|p| p.busy.is_some()) {
                Some("Wait until Files is ready, then drop the files again.")
            } else {
                None
            }
        } else {
            None
        }
    }

    pub(super) fn files_upload_paths(&mut self, cx: &mut Cx<'_, Msg>, cwd: String, paths: Vec<std::path::PathBuf>) {
        self.files_upload_job(cx, cwd, transfer::Job::Files(paths));
    }

    /// "Upload folder": pick a folder on disk and upload it, with its contents, into the folder on screen.
    pub(super) fn files_upload_folder(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(page) = self.files.page.as_ref() else { return };
        if page.busy.is_some() || page.popup_open() {
            self.status = "Wait until Files is ready to upload.".as_warning();
            return cx.request_redraw_all();
        }
        if page.in_list() || page.in_trash() {
            self.status = "Open a folder in Files to upload there.".as_warning();
            return cx.request_redraw_all();
        }
        let cwd = page.cwd.clone();
        let Some(folder) = crate::automation::pick_folder() else { return };
        self.files_upload_job(cx, cwd, transfer::Job::Folder(folder));
    }

    fn files_upload_job(&mut self, cx: &mut Cx<'_, Msg>, cwd: String, job: transfer::Job) {
        let Some(page) = self.files.page.as_ref() else { return };
        if page.busy.is_some() || page.popup_open() {
            self.status = "Wait until Files is ready to upload.".as_warning();
            return cx.request_redraw_all();
        }
        if self.files.no_storage {
            self.status = "Files storage is unavailable.".as_warning();
            return cx.request_redraw_all();
        }
        if files::virtual_label(&cwd).is_some() || cwd == files::TRASH_LOC
            || (!cwd.is_empty() && files::node(&cwd).is_none_or(|n| !files::is_dir(&n) || files::is_trashed(&cwd))) {
            self.status = "Open a folder in Files to upload there.".as_warning();
            return cx.request_redraw_all();
        }
        let children = files::children(&cwd);
        let existing = transfer::existing_entries(&children);
        let conflicts = transfer::find_conflicts(&transfer::incoming(&job), &existing);
        if conflicts.is_empty() {
            self.files_run_upload(cx, &cwd, job, Default::default());
        } else {
            self.files.upload = Some(UploadQuestion {
                cwd, job, asking: transfer::Asking::new(conflicts), original: children,
                all: false, hits: vec![], pressed: None, focus: 2, sample: None, sample_stamp: Arc::new(()),
                wait_enter_release: native_enter_held(),
            });
            self.files_busy("Upload waiting for your choices".into());
            self.files_inspect_conflict();
        }
    }

    fn files_conflict_answer(&mut self, cx: &mut Cx<'_, Msg>, choice: transfer::Choice) {
        let Some(question) = self.files.upload.as_mut() else { return };
        question.asking.answer(choice, question.all);
        if !question.asking.done() {
            question.pressed = None;
            question.focus = 2;
            self.files_inspect_conflict();
            cx.request_redraw_all();
            return;
        }
        let question = self.files.upload.take().unwrap();
        let existing = files::children(&question.cwd);
        let version = |nodes: &[Value], name: &str| nodes.iter()
            .find(|n| n["name"] == name && !files::is_dir(n))
            .map(|n| (files::raw_id(n), n["blobId"].clone(), n["modified"].clone()));
        if question.asking.choices.iter().any(|(name, choice)| *choice == transfer::Choice::Replace
            && version(&question.original, name) != version(&existing, name)) {
            self.files_done(cx, Status::warning("An existing file changed. Start the upload again to review the conflict."));
            return;
        }
        self.files_run_upload(cx, &question.cwd, question.job, question.asking.choices);
    }

    fn files_inspect_conflict(&mut self) {
        let Some(u) = self.files.upload.as_mut() else { return; };
        let Some((conflict, _)) = u.asking.current() else { return; };
        let path = match &u.job {
            transfer::Job::Files(paths) => paths.iter().find(|p| p.file_name().is_some_and(|n| n.to_string_lossy() == conflict.name)),
            transfer::Job::Folder(path) => Some(path),
        }.cloned();
        let Some(path) = path else { return; };
        u.sample = None;
        u.sample_stamp = Arc::new(());
        let stamp = u.sample_stamp.clone();
        let name = conflict.name.clone();
        let limit = match &self.session {
            Session::Live { client } => client.max_upload(),
            _ => crate::jmap::DEFAULT_MAX_UPLOAD,
        } as u64;
        std::thread::spawn(move || {
            use std::io::Read;
            let sample = crate::local_file::metadata(&path).ok().map(|meta| {
                let cap = crate::files_view::MAX_THUMB_BYTES.min(limit);
                let mime = crate::compose::mime_for(&name);
                let picture = if crate::files_view::can_thumb(&name, mime, meta.len(), true, true) {
                    crate::local_file::open(&path).ok().filter(|(_, meta)| meta.len() <= cap).and_then(|(file, _)| {
                        let mut bytes = Vec::new();
                        file.take(cap + 1).read_to_end(&mut bytes).ok()?;
                        (bytes.len() as u64 <= cap).then(|| crate::files_view::thumbnail(&name, mime, &bytes)).flatten()
                    })
                } else { None };
                LocalFileSample { size: meta.len(), modified: meta.modified().ok().map(chrono::DateTime::from), picture }
            });
            post::hop(move |sh, cx| {
                let Some(u) = sh.files.upload.as_mut().filter(|u| Arc::ptr_eq(&u.sample_stamp, &stamp)) else { return; };
                u.sample = sample;
                cx.request_redraw_all();
            });
        });
    }

    fn files_run_upload(&mut self, cx: &mut Cx<'_, Msg>, cwd: &str, job: transfer::Job, choices: std::collections::HashMap<String, transfer::Choice>) {
        if !cwd.is_empty() && files::node(cwd).is_none_or(|n| !files::is_dir(&n) || files::is_trashed(cwd)) {
            self.files_done(cx, Status::warning("The upload folder is no longer available."));
            return;
        }
        let target = match transfer::upload_target(&job, cwd, &choices) {
            Ok(target) => target,
            Err(error) => { self.files_done(cx, Status::error(error)); return; }
        };
        let names: Vec<_> = transfer::incoming(&job).into_iter().map(|item| item.name).collect();
        self.files_busy(format!("Uploading {}…", if names.len() == 1 { names[0].clone() } else { format!("{} files", names.len()) }));
        if let Session::Live { client, .. } = &self.session {
            let c = client.clone();
            std::thread::spawn(move || {
                let (said, problem) = transfer::run_upload(&c, &target, job, &choices);
                post::hop(move |sh, cx| { if sh.is_live(&c) { sh.files_done(cx, if problem { Status::warning(said) } else { Status::success(said) }); } });
            });
        } else if let transfer::Job::Files(paths) = job {
            let mut changes = 0;
            let mut skipped = Vec::new();
            let steps = transfer::plan_file_uploads(&names, &target.existing, &target.taken, &choices);
            for (i, (path, step)) in paths.iter().zip(steps).enumerate() {
                let name = &names[i];
                if matches!(step, transfer::Step::Skip) {
                    skipped.push(name.clone());
                    continue;
                }
                let meta = match crate::local_file::metadata(path) {
                    Ok(meta) => meta,
                    Err(error) => { skipped.push(format!("{name} ({error})")); continue; }
                };
                let size = meta.len();
                if size > crate::jmap::DEFAULT_MAX_UPLOAD as u64 {
                    skipped.push(format!("{name} (larger than the server allows)"));
                    continue;
                }
                let mime = crate::compose::mime_for(name);
                let args = match step {
                    transfer::Step::Skip => continue,
                    transfer::Step::Replace(id) => json!({"update": {id: {"size": size, "mediaType": mime, "blobId": format!("demo-replacement-{}", demo_blob_serial())}}}),
                    transfer::Step::Create(name) => json!({"create": {"upload": {"@type": "File", "parentId": target.parent, "name": name, "blobId": "demo-upload", "size": size, "mediaType": mime}}}),
                };
                demo_set(&args);
                changes += 1;
            }
            let mut report = format!("Uploaded {changes} of {} files", names.len());
            if !skipped.is_empty() {
                report.push_str(&format!(", {} skipped ({})", skipped.len(), skipped.join(", ")));
            }
            self.files_done(cx, if skipped.is_empty() { Status::success(report) } else { Status::warning(report) });
        } else if let transfer::Job::Folder(root) = job {
            // the demo keeps the folder's top only: the files inside are counted, not copied
            let top = names.first().cloned().unwrap_or_else(|| "Folder".into());
            let count = crate::files_x::count_files(&root);
            let said = match choices.get(&top) {
                Some(transfer::Choice::Skip) => Status::warning(format!("Skipped {top}: {count} files left out")),
                Some(transfer::Choice::Replace) if target.existing.iter().any(|e| e.1 && e.0 == top) => Status::success(format!("Merged {top} ({count} files)")),
                _ => {
                    let name = transfer::numbered_name(&top, &target.taken);
                    demo_set(&json!({"create": {"upload": {"@type": "Directory", "parentId": target.parent, "name": name}}}));
                    Status::success(format!("Uploaded folder {name} ({count} files)"))
                }
            };
            self.files_done(cx, said);
        }
    }

    fn files_new_text(&mut self, cx: &mut Cx<'_, Msg>, name: &str) {
        let Some(page) = self.files.page.as_ref() else { return };
        if page.in_list() || page.in_trash() { return; }
        let cwd = page.cwd.clone();
        if let Session::Live { client, .. } = &self.session {
            let c = client.clone();
            let (name, draft, acc, parent) = match transfer::new_file_plan(&c, &cwd, name) {
                Ok(plan) => plan,
                Err(error) => { self.status = error.as_error(); return; }
            };
            if let Some(page) = self.files.page.as_mut() { page.edit = None; }
            self.files_busy(format!("Creating {name}…"));
            std::thread::spawn(move || {
                let result = transfer::create_new_file(&c, draft, &acc, parent.as_deref(), &name);
                let message = match result { Ok(_) => Status::success(format!("Created {name}")), Err(e) => Status::error(format!("Could not create {name}: {e}")) };
                post::hop(move |sh, cx| { if sh.is_live(&c) { sh.files_done(cx, message); } });
            });
        } else {
            let (_, parent) = files::target(&cwd);
            if let Some(page) = self.files.page.as_mut() { page.edit = None; }
            let name = transfer::numbered_name(name, &transfer::taken_names(&files::children(&cwd)));
            demo_set(&json!({"create": {"text": {"@type": "File", "parentId": parent, "name": name, "blobId": "demo-empty-text", "size": 0, "mediaType": "text/plain"}}}));
            self.files_done(cx, Status::success(format!("Created {name}")));
        }
    }

    fn files_zip(&mut self, cx: &mut Cx<'_, Msg>, keys: &[String]) {
        let folder = self.files.page.as_ref().and_then(|page| page.crumbs.last()).map_or("", |crumb| crumb.1.as_str());
        let (plan, name) = match transfer::zip_of(&files::top_level_selection(keys), folder) {
            Ok(plan) => plan,
            Err(error) => { self.status = error.as_error(); return; }
        };
        let name = download_name(&name);
        let Some(path) = crate::automation::save_file(&name, "ZIP archive", &["zip"]) else { return };
        let job = Arc::new(transfer::ZipJob::default());
        self.files.zip_job = Some(job.clone());
        if let Some(page) = self.files.page.as_mut() { page.zip_progress = Some(0.0); }
        self.files_busy(format!("Downloading {name}…"));
        cx.request_redraw_all();
        let demo_delay = super::preload::demo_latency();
        let client = match &self.session { Session::Live { client, .. } => Some(client.clone()), _ => None };
        std::thread::spawn(move || {
            let mut last = std::time::Instant::now();
            let mut progress = |fraction: f32, file: &str| {
                if last.elapsed() < std::time::Duration::from_millis(100) && fraction < 1.0 { return; }
                last = std::time::Instant::now();
                let job = job.clone();
                let message = format!("Downloading ZIP · {:.0}% · {file}", fraction * 100.0);
                post::hop(move |sh, cx| {
                    if job.cancelled() || !sh.files_same_zip(&job) { return; }
                    if let Some(page) = sh.files.page.as_mut() { page.zip_progress = Some(fraction); page.busy = Some(message); }
                    cx.request_redraw_all();
                });
            };
            let message = if let Some(client) = client {
                transfer::download_zip(&client, &plan, &path, &name, &job, &mut progress)
            } else {
                let mut fetch = |f: &transfer::ZipFile, out: &mut dyn std::io::Write| {
                    if f.blob == "demo-zip-stream" {
                        let block = vec![b'x'; 256 * 1024];
                        let mut remaining = f.size;
                        while remaining > 0 {
                            std::thread::sleep(std::time::Duration::from_millis(30));
                            let n = remaining.min(block.len() as u64);
                            out.write_all(&block[..n as usize]).map_err(|e| e.to_string())?;
                            remaining -= n;
                        }
                        return Ok(f.size);
                    }
                    if !demo_delay.is_zero() { std::thread::sleep(demo_delay); }
                    let data = demo_file_bytes(&f.blob, &f.name);
                    out.write_all(&data).map_err(|e| e.to_string())?;
                    Ok(data.len() as u64)
                };
                match transfer::save_zip(&plan, &path, &job, &mut fetch, &mut progress) {
                    Ok(()) => (format!("Saved {name}"), false),
                    Err(_) if job.cancelled() => ("Download cancelled".into(), false),
                    Err(e) => (format!("Could not save {name}: {e}"), true),
                }
            };
            post::hop(move |sh, cx| {
                if !sh.files_same_zip(&job) { return; }
                sh.files.zip_job = None;
                if let Some(page) = sh.files.page.as_mut() { page.zip_progress = None; }
                sh.files_done(cx, if message.1 { Status::error(message.0) } else { Status::success(message.0) });
            });
        });
    }

    fn files_same_zip(&self, job: &Arc<transfer::ZipJob>) -> bool {
        self.files.zip_job.as_ref().is_some_and(|current| Arc::ptr_eq(current, job))
    }

    fn files_cancel_zip(&mut self) {
        if let Some(job) = &self.files.zip_job {
            job.cancel();
            self.files_busy("Cancelling ZIP…".into());
        }
    }

    /// Download: saved where the user says, streamed into a part file beside it and moved into
    /// place once whole; marked as from the internet.
    fn files_download(&mut self, cx: &mut Cx<'_, Msg>, login: &str, k: &str) {
        let Some(n) = files::node(k) else { return };
        let source_name = n["name"].as_str().unwrap_or("file");
        let name = download_name(source_name);
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_string()).unwrap_or_default();
        let exts: Vec<&str> = if ext.is_empty() { vec![] } else { vec![ext.as_str()] };
        let Some(path) = crate::automation::save_file(&name, "File", &exts) else { self.status = "Download cancelled".into(); return };
        let blob = n["blobId"].as_str().unwrap_or("").to_string();
        let (acc, mime) = (files::acc_of(&n), files::mime(&n));
        files::note_recent(login, k);
        match &self.session {
            Session::Live { client, .. } => {
                let c = client.clone();
                if let Some(p) = self.files.page.as_mut() { p.busy = Some(format!("Downloading {name}\u{2026}")); }
                std::thread::spawn(move || {
                    let res = save_blob(&c, &acc, &blob, &name, &mime, &path);
                    post::hop(move |sh, cx| { if sh.is_live(&c) { sh.files_done(cx, match res { Ok(_) => Status::success(format!("Saved {}", path.display())), Err(e) => Status::error(format!("Could not save {name}: {e}")) }); } });
                });
            }
            _ => {
                let res = crate::platform::save_from_internet(&path, &demo_file_bytes(&blob, source_name));
                self.status = match res { Ok(()) => Status::success(format!("Saved {}", path.display())), Err(e) => Status::error(format!("Could not save {name}: {e}")) };
                if let Some(p) = self.files.page.as_mut() { p.busy = None; }
            }
        }
        cx.request_redraw_all();
    }

    /// The picker's Attach: each file's blob goes on the message as it is (no download, no
    /// upload); a file of another account (shared with the user) is copied into the mail
    /// account first (Blob/copy, RFC 8620 §6.3), as Bulwark copies a part of another login.
    fn files_attach(&mut self, cx: &mut Cx<'_, Msg>, keys: Vec<String>) {
        self.files.picker = None;
        self.focus.focus(Fid::Comp(super::super::composer::Part::Body));
        let picked: Vec<Value> = keys.iter().filter_map(|k| files::node(k)).filter(|n| !files::is_dir(n) && n["blobId"].is_string()).collect();
        if picked.is_empty() { return; }
        if let Some(k) = self.composer.as_mut() { k.retain_draft(); }
        let att = |n: &Value, blob: String| crate::jmap::Attachment {
            blob_id: blob,
            name: n["name"].as_str().unwrap_or("file").to_string(),
            mime: files::mime(n),
            size: n["size"].as_u64().unwrap_or(0) as usize,
        };
        match &self.session {
            Session::Live { client, .. } => {
                let c = client.clone();
                let gen = crate::autosave::gen();
                if let Some(k) = self.composer.as_mut() { k.note = "Attaching\u{2026}".into(); k.note_error = false; }
                self.dock.upload_started(gen);
                let writing = c.in_account(crate::compose::draft_account().as_deref());
                std::thread::spawn(move || {
                    let mut atts = vec![];
                    let mut err = None;
                    for n in &picked {
                        let blob = n["blobId"].as_str().unwrap_or("").to_string();
                        let from = files::acc_of(n);
                        let res = match crate::reader::blob_copy_request(&from, &writing.account, &blob) {
                            None => Ok(blob.clone()),
                            Some(req) => c.call(req).and_then(|r| crate::reader::copied_blob(&Value::from(r), &blob)),
                        };
                        match res { Ok(b) => atts.push(att(n, b)), Err(e) => { err = Some(format!("{}: {e}", n["name"].as_str().unwrap_or(""))); break; } }
                    }
                    post::hop(move |sh, cx| {
                        // into the composer it was picked for, open or parked (`window/dock.rs`)
                        if !sh.is_live(&c) { return; }
                        sh.attachments_landed(cx, gen, atts, err);
                    });
                });
            }
            _ => crate::compose::add_attachments(picked.iter().map(|n| att(n, n["blobId"].as_str().unwrap_or("demo").to_string())).collect()),
        }
        cx.request_redraw_all();
    }

    /// The picker's rect, over `c`.
    pub(super) fn picker_rect_in(&self, c: Rect) -> Rect {
        let w = (c.w - 48.0).clamp(0.0, 760.0);
        let h = (c.h - 48.0).clamp(0.0, 560.0);
        Rect::new((c.cx() - w / 2.0).round(), (c.cy() - h / 2.0).round(), w, h)
    }

    /// The picker's rect, over the composer.
    fn picker_rect(&self, f: &Frame) -> Rect { self.picker_rect_in(f.content) }

    /// Events for the Attach from Files picker inside a popped-out compose window.
    pub(super) fn files_picker_event_in(&mut self, cx: &mut Cx<'_, Msg>, content: Rect, event: &Event) -> bool {
        if self.composer.is_none() { self.files.picker = None; }
        let area = self.picker_rect_in(content);
        let Some(page) = self.files.picker.as_mut() else { return false };
        if crate::ui::textin::before(cx, page, true, event) { cx.request_redraw_all(); return true; }
        let act = match *event {
            Event::PointerMove { x, y } => {
                let _ = page.pointer_move_redraw(x, y);
                let mine = area.contains(x, y) || content.contains(x, y);
                if mine { cx.set_cursor(crate::ui::textin::cursor(page, x, y).unwrap_or(Cursor::Default)); }
                return mine;
            }
            Event::Press { x, y, button: Button::Left, clicks } if area.contains(x, y) => {
                self.status.clear();
                self.focus.focus(Fid::Files);
                self.focus.pointer_used();
                let at = crate::ui::textin::Fields::text_at(&*page, x, y);
                let a = page.press(x, y, clicks.min(3) as u8, cx.mods());
                crate::ui::textin::after_press(cx, page, at, true, event);
                a
            }
            Event::Press { x, y, button: Button::Right, .. } if area.contains(x, y) && crate::ui::textin::Fields::text_at(&*page, x, y).is_some() => {
                self.focus.focus(Fid::Files);
                self.focus.pointer_used();
                let at = crate::ui::textin::Fields::text_at(&*page, x, y);
                crate::ui::textin::after_press(cx, page, at, true, event);
                Act::Redraw
            }
            Event::Press { x, y, .. } if content.contains(x, y) && !area.contains(x, y) => Act::Cancel,
            Event::Press { x, y, .. } if area.contains(x, y) => return true,
            Event::Release { x, y, button: Button::Left } => {
                let a = page.release(x, y);
                if a == Act::None && !area.contains(x, y) { return false; }
                a
            }
            Event::PressLost { .. } | Event::Focus(false) => { page.cancel_drag(); return false; }
            Event::Wheel { dy, .. } if area.contains(self.pointer.0, self.pointer.1) => {
                if !page.details_cover(self.pointer.0, self.pointer.1) { let _ = page.wheel(-dy); }
                return true;
            }
            Event::Key(ref k) => {
                let Some(name) = k.name.clone() else { return false };
                if matches!(name, KeyName::F(6)) { return false; }
                if k.repeat && matches!(name, KeyName::Delete | KeyName::Enter | KeyName::Space) { return true; }
                page.key(&name, k.mods, k.text.as_deref())
            }
            Event::Text(ref t) => {
                let Some(c) = t.chars().next() else { return true };
                page.key(&KeyName::Char(c), Mods::default(), Some(t))
            }
            _ => return false,
        };
        if act == Act::Unused { return true; }
        self.files_act(cx, act);
        true
    }

    /// The Files view's and the picker's events; false for what is not theirs.
    pub(super) fn files_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        // the picker goes with the composer it was opened for
        if self.composer.is_none() { self.files.picker = None; }
        let f = self.frame(cx);
        let (area, picker) = if self.files.picker.is_some() && self.view == RailItem::Mail && self.composer_in_main() {
            (self.picker_rect(&f), true)
        } else if self.view == RailItem::Files && self.files.page.is_some() {
            // the sidebar is the page's too (folded, the strip's unfold button stays the shell's)
            let side = if self.folded() { f.content } else { f.side };
            (Rect::new(side.x, f.content.y, f.content.right() - side.x, f.content.h), false)
        } else { return false };
        let folded = self.folded();
        let keys_here = picker || self.focus.focused() == Some(Fid::Files);
        let side_keys = !picker && self.focus.focused() == Some(Fid::FilesSide);
        let page = if picker { self.files.picker.as_mut().unwrap() } else { self.files.page.as_mut().unwrap() };
        // the name field's edit menu, drag and Shift+F10 (`ui::textin`)
        if crate::ui::textin::before(cx, page, keys_here, event) { cx.request_redraw_all(); return true; }
        let act = match *event {
            Event::PointerMove { x, y } => {
                { let d = page.pointer_move_redraw(x, y); super::redraw_for(cx, d); }
                // the picker is modal over the content
                let mine = area.contains(x, y) || (picker && f.content.contains(x, y));
                if mine { cx.set_cursor(crate::ui::textin::cursor(page, x, y).unwrap_or(Cursor::Default)); }
                return mine;
            }
            Event::Press { x, y, button: Button::Left, clicks } if area.contains(x, y) => {
                self.status.clear();
                // a press in the sidebar gives it the keyboard (it is a stop of its own)
                let to_side = !picker && !folded && f.side.contains(x, y);
                self.focus.focus(if to_side { Fid::FilesSide } else { Fid::Files });
                self.focus.pointer_used();
                // a press on the name being typed puts its caret there
                let at = crate::ui::textin::Fields::text_at(&*page, x, y);
                let a = page.press(x, y, clicks.min(3) as u8, cx.mods());
                crate::ui::textin::after_press(cx, page, at, true, event);
                a
            }
            // a right press on the name: its edit menu
            Event::Press { x, y, button: Button::Right, .. } if area.contains(x, y) && crate::ui::textin::Fields::text_at(&*page, x, y).is_some() => {
                self.focus.focus(Fid::Files);
                self.focus.pointer_used();
                let at = crate::ui::textin::Fields::text_at(&*page, x, y);
                crate::ui::textin::after_press(cx, page, at, true, event);
                Act::Redraw
            }
            // a press beside the picker closes it (as Bulwark's dialog backdrop)
            Event::Press { x, y, .. } if picker && f.content.contains(x, y) && !area.contains(x, y) => Act::Cancel,
            Event::Press { x, y, button: Button::Right, .. } if area.contains(x, y) && !picker => {
                self.focus.focus(Fid::Files);
                self.focus.pointer_used();
                page.context(x, y)
            }
            Event::Press { x, y, .. } if area.contains(x, y) => return true,
            Event::Release { x, y, button: Button::Left } => {
                let a = page.release(x, y);
                if a == Act::None && !area.contains(x, y) { return false; }
                a
            }
            Event::PressLost { .. } | Event::Focus(false) => { page.cancel_drag(); cx.request_redraw_all(); return false; }
            Event::Wheel { dy, .. } if area.contains(self.pointer.0, self.pointer.1) => {
                if !page.details_cover(self.pointer.0, self.pointer.1) && page.wheel(-dy) { cx.request_redraw_all(); }
                return true;
            }
            Event::Key(ref k) if side_keys => {
                let Some(name) = k.name.clone() else { return false };
                if matches!(name, KeyName::F(6)) { return false; }
                page.side_key(&name, k.mods)
            }
            Event::Key(ref k) if keys_here => {
                let Some(name) = k.name.clone() else { return false };
                if matches!(name, KeyName::F(6)) { return false; }
                if k.repeat && matches!(name, KeyName::Delete | KeyName::Enter | KeyName::Space) { return true; }
                page.key(&name, k.mods, k.text.as_deref())
            }
            Event::Text(ref t) if keys_here => {
                let Some(c) = t.chars().next() else { return true };
                page.key(&KeyName::Char(c), Mods::default(), Some(t))
            }
            _ => return false,
        };
        if act == Act::Unused { return picker; }
        self.files_act(cx, act);
        true
    }

    /// Files' overlays get input before global shortcuts and the title search.
    pub(super) fn files_bar_blocked(&self) -> bool { self.files_has_preview() || self.files.upload.is_some() }

    pub(super) fn files_notice_at(&self, x: f32, y: f32) -> bool {
        [self.files.undo_rect, self.files.status_close_rect].into_iter().flatten().any(|r| r.contains(x, y))
    }

    pub(super) fn files_overlay_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if self.signed_out() { return false; }
        // an attachment's preview over the reader takes the input as Files' does (under the popups)
        if self.view != RailItem::Files {
            return self.files_has_preview() && !self.popups().any() && self.files_preview_event(cx, event);
        }
        if matches!(event, Event::PointerMove { .. } | Event::PointerLeave) { self.files.retired_undo = None; }
        if !self.popups().any() {
            if self.files_status_event(cx, event) { return true; }
            if self.files_preview_event(cx, event) { return true; }
        } else {
            self.files.status_pressed = None;
            if self.files.preview.is_some() { return false; }
        }
        if let Some(u) = self.files.upload.as_mut() {
            let at = |x, y| u.hits.iter().find(|(_, r)| r.contains(x, y)).map(|(b, _)| *b);
            let choice = match event {
                Event::Press { x, y, button: Button::Left, .. } => { u.pressed = at(*x, *y); None }
                Event::Release { x, y, button: Button::Left } => {
                    let hit = at(*x, *y);
                    u.pressed.take().filter(|b| Some(*b) == hit)
                }
                Event::PressLost { .. } => { u.pressed = None; None }
                Event::Key(k) if !k.repeat => match k.name {
                    Some(KeyName::Escape) => {
                        self.files.upload = None;
                        self.files_done(cx, Status::info("Upload cancelled"));
                        return true;
                    }
                    Some(KeyName::Tab) => {
                        let step = if k.mods.shift { 3 } else { 1 };
                        u.focus = (u.focus + step) % 4;
                        if u.focus == 0 && u.asking.current().is_some_and(|(_, n)| n == 1) {
                            u.focus = (u.focus + step) % 4;
                        }
                        None
                    }
                    Some(KeyName::Enter) if u.wait_enter_release => None,
                    Some(KeyName::Space | KeyName::Enter) => Some([ConflictButton::All, ConflictButton::Skip, ConflictButton::Keep, ConflictButton::Replace][u.focus]),
                    _ => None,
                },
                Event::PointerMove { .. } => { cx.set_cursor(Cursor::Default); None }
                Event::Key(_) | Event::Text(_) | Event::Wheel { .. } | Event::Press { .. } | Event::Release { .. } => None,
                _ => return false,
            };
            match choice {
                Some(ConflictButton::All) => u.all = !u.all,
                Some(ConflictButton::Skip) => self.files_conflict_answer(cx, transfer::Choice::Skip),
                Some(ConflictButton::Keep) => self.files_conflict_answer(cx, transfer::Choice::Keep),
                Some(ConflictButton::Replace) => self.files_conflict_answer(cx, transfer::Choice::Replace),
                None => {}
            }
            cx.request_redraw_all();
            return true;
        }
        if let Event::Key(k) = event {
            if k.mods.ctrl && !k.repeat && matches!(k.name, Some(KeyName::Char('z' | 'Z')))
                && self.focus.focused() != Some(Fid::Search)
                && self.files.page.as_ref().is_some_and(|p| !p.popup_open()) && self.files_can_undo() {
                self.files_undo(cx);
                return true;
            }
        }
        false
    }

    fn files_status_at(&self, x: f32, y: f32, now: std::time::Instant) -> Option<StatusButton> {
        if self.files.undo_rect.is_some_and(|r| r.contains(x, y)) { return Some(StatusButton::Undo); }
        if self.files.status_close_rect.is_some_and(|r| r.contains(x, y)) { return Some(StatusButton::Close); }
        self.files.retired_undo.filter(|(r, until)| now < *until && r.contains(x, y)).map(|_| StatusButton::RetiredUndo)
    }

    fn files_status_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        match *event {
            Event::Press { x, y, button: Button::Left, .. } => {
                self.files.status_pressed = self.files_status_at(x, y, cx.now());
                return self.files.status_pressed.is_some();
            }
            Event::Release { x, y, button: Button::Left } => {
                let Some(pressed) = self.files.status_pressed.take() else { return false; };
                if Some(pressed) == self.files_status_at(x, y, cx.now()) {
                    match pressed {
                        StatusButton::Undo => self.files_undo(cx),
                        StatusButton::Close => { self.status.clear(); cx.request_redraw_all(); }
                        StatusButton::RetiredUndo => {}
                    }
                }
                return true;
            }
            Event::PressLost { .. } => self.files.status_pressed = None,
            _ => {}
        }
        false
    }

    pub(super) fn files_enter_released(&mut self) {
        if let Some(question) = self.files.upload.as_mut() { question.wait_enter_release = false; }
    }

    pub(super) fn files_undo_expired(&mut self, cx: &mut Cx<'_, Msg>) {
        self.files.undo.clear();
        self.files.undo_until = None;
        // Discard a late click on the expired button at the current pointer position.
        self.files.retired_undo = self.files.undo_rect.take().filter(|r| r.contains(self.pointer.0, self.pointer.1))
            .map(|r| (r, cx.now() + std::time::Duration::from_secs(1)));
        cx.request_redraw_all();
    }

    pub(super) fn draw_files_overlays(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame, toast_height: f32) {
        if self.view != RailItem::Files && self.files_has_preview() && !self.signed_out() {
            // an attachment's preview, over the reader
            self.draw_files_preview(p, f, toast_height);
            if self.files.preview.as_ref().is_some_and(|preview| preview.refining()) { cx.request_redraw_all(); }
        } else if self.view == RailItem::Files && !self.signed_out() {
            self.draw_upload_question(p, f);
            self.draw_files_preview(p, f, toast_height);
            // the rendered Markdown page measures the rest of its document between frames:
            // another one while the renderer still has estimates (its scrollbar corrects as
            // they go exact)
            if self.files.preview.as_ref().is_some_and(|preview| preview.refining()) { cx.request_redraw_all(); }
            self.draw_files_status(p, f);
        }
    }

    fn draw_upload_question(&mut self, p: &mut Painter, f: &Frame) {
        let Some(question) = self.files.upload.as_mut() else { return; };
        let Some((conflict, remaining)) = question.asking.current() else { return; };
        let pal = &self.col.pal;
        let area = Rect::new(0.0, 0.0, f.content.right(), f.content.bottom());
        let w = (area.w - 24.0).clamp(1.0, 480.0);
        let queue = transfer::incoming(&question.job);
        let panel_w = 340.0_f32.min(area.w - 24.0);
        let panel_h = 44.0 + queue.len().min(4) as f32 * 40.0;
        let panel = Rect::new(area.right() - panel_w - 20.0, area.bottom() - panel_h - 20.0, panel_w, panel_h);
        crate::ui::elevation::low(p, panel, 8.0, pal.dark);
        p.frame(panel, 8.0, pal.popup, pal.popup_line);
        p.text(Face::Semibold, 13.0, panel.x + 14.0, panel.y + 22.0,
            &format!("Upload · {} {}", queue.len(), match (queue.first().map(|q| q.kind), queue.len()) { (Some(transfer::Kind::Folder), 1) => "folder", (_, 1) => "file", _ => "files" }), pal.text, panel.w - 28.0);
        p.fill(Rect::new(panel.x + 1.0, panel.y + 43.0, panel.w - 2.0, 1.0), pal.line);
        for (i, item) in queue.iter().take(4).enumerate() {
            let y = panel.y + 60.0 + i as f32 * 40.0;
            let status = if item.name == conflict.name { "Waiting for you" } else { "Queued" };
            if item.kind == transfer::Kind::Folder { p.icon(icons::FOLDER, 14.0, panel.x + 22.0, y, pal.folder); }
            else { p.icon(files_page::file_icon(&item.name), 14.0, panel.x + 22.0, y, files_page::file_tint(&item.name)); }
            p.text(Face::Ui, 12.0, panel.x + 38.0, y, &item.name, pal.text, (panel.w - 155.0).max(1.0));
            p.text_right(Face::Ui, 11.0, panel.right() - 14.0, y, status, pal.muted);
            p.rbox(Rect::new(panel.x + 38.0, y + 12.0, panel.w - 52.0, 4.0), 2.0, pal.line);
        }
        // Keep both is the safe answer (the accent, the keyboard starts there); Replace overwrites
        // what is there, so it is a plain button; Skip stands left of them
        let name = &conflict.name;
        let dlg = conflict_dialog(name, w);
        let look = crate::ui::dialog::Look { disabled: 0,
            // the buttons as the last frame placed them
            hover: question.hits.iter().find(|(_, r)| r.contains(self.pointer.0, self.pointer.1)).and_then(|(c, _)| match c { ConflictButton::Skip => Some(0), ConflictButton::Keep => Some(1), ConflictButton::Replace => Some(2), ConflictButton::All => None }),
            pressed: question.pressed.and_then(|c| match c { ConflictButton::Skip => Some(0), ConflictButton::Keep => Some(1), ConflictButton::Replace => Some(2), ConflictButton::All => None }),
            focus: question.focus.checked_sub(1),
        };
        let (fr, _) = dlg.frame(p, pal, area, crate::ui::metrics::Metrics::DEFAULT.text, look, 1.0, crate::ui::kit::key("files-upload-conflict"));
        let rect = fr.card;
        let is_folder = conflict.kind == transfer::Kind::Folder;
        let x = rect.x + 25.0;
        let existing = question.original.iter().find(|n| n["name"] == *name && files::is_dir(n) == is_folder);
        let (icon, tint) = if is_folder { (icons::FOLDER, pal.folder) } else { (files_page::file_icon(name), files_page::file_tint(name)) };
        let folder = if question.cwd.is_empty() { "My files".into() } else {
            files::node(&question.cwd).and_then(|n| n["name"].as_str().map(str::to_owned)).unwrap_or_else(|| "Folder".into())
        };
        let existed = existing.as_ref().map(|n| {
            let size = crate::human_size(n["size"].as_u64().unwrap_or(0));
            let changed = crate::mail::parse_time(&n["modified"]).map(|t| crate::settings::long_stamp(&t)).unwrap_or_default();
            if changed.is_empty() { size } else { format!("{size} · {changed}") }
        }).unwrap_or_default();
        let arrives = question.sample.as_ref().map(|sample| {
            let size = crate::human_size(sample.size);
            sample.modified.as_ref().map_or(size.clone(), |date| format!("{size} · {}", crate::settings::long_stamp(date)))
        }).unwrap_or_default();
        for (i, (label, sub)) in [(format!("In {folder}"), existed), ("Uploading".into(), arrives)].into_iter().enumerate() {
            let y = rect.y + 62.0 + i as f32 * 70.0;
            let tile = Rect::new(x, y, 56.0, 56.0);
            p.frame(tile, 6.0, pal.pane, pal.line);
            let image = if i == 0 {
                existing.and_then(crate::files_view::thumb_key)
                    .and_then(|key| self.files.page.as_mut()?.thumbs.get(&key)).flatten()
            } else {
                question.sample.as_ref().and_then(|sample| sample.picture.clone())
                    .or_else(|| self.demo.then(|| demo::files_picture("lake-house-2.jpg")).flatten().filter(|_| crate::files_view::is_image_name(name)))
            };
            if let Some(image) = image { files_page::draw_thumb_raster(p, &image, tile); }
            else { p.icon(icon, 26.0, tile.cx(), tile.cy(), tint); }
            p.text(Face::Semibold, 13.0, x + 64.0, y + 16.0, &label, pal.text, w - 110.0);
            p.text(Face::Ui, 12.0, x + 64.0, y + 35.0, &sub, pal.muted, w - 110.0);
        }
        p.paragraph(Face::Ui, 12.0, x, rect.y + 202.0, w - 44.0,
            if is_folder { "Replace merges the folder into the existing one, updating files of the same name. Keep both adds a numbered copy." }
            else { "Replace updates the existing file. Keep both adds a numbered copy." }, pal.muted);
        let all = Rect::new(x, rect.y + 250.0, w - 44.0, 26.0);
        let tick = Rect::new(x, all.y + 5.0, 16.0, 16.0);
        question.hits.clear();
        if remaining > 1 {
            p.frame(tick, 3.0, if question.all { pal.accent } else { pal.field }, if question.focus == 0 { pal.accent } else { pal.muted });
            if question.all { p.icon(icons::CHECK, 12.0, tick.cx(), tick.cy(), pal.on_accent); }
            p.text(Face::Ui, 13.0, x + 24.0, all.cy(), &format!("Do this for all {remaining} conflicts"), pal.text, all.w - 24.0);
            question.hits.push((ConflictButton::All, all));
        }
        dlg.finish(p, pal, &fr);
        for (choice, r) in [ConflictButton::Skip, ConflictButton::Keep, ConflictButton::Replace].into_iter().zip(fr.buttons.iter().copied()) {
            question.hits.push((choice, r));
        }
    }

    /// A menu of the page's tools (the details' More, the sort button, a right click).
    fn files_menu(&mut self, cx: &mut Cx<'_, Msg>, anchor: Rect, entries: Vec<files_page::MenuEntry>,
        selection: Option<Arc<files_page::MenuSelection>>,
    ) {
        if entries.is_empty() { return; }
        let items: Vec<MarkedItem<Pick>> = entries.into_iter().map(|e| {
            let id = match &selection {
                Some(selection) => Pick::FileSelection(e.tool, selection.clone()),
                None => Pick::File(e.tool),
            };
            let mut it = Item::new(id, e.label).checked(e.checked);
            if e.sep { it = it.sep(); }
            if e.danger { it.danger() } else { it.into() }
        }).collect();
        let mut m = Menu::new_marked(items, anchor.x, anchor.bottom(), false).min_width(200.0);
        if anchor.w > 0.0 { m = m.around(anchor); }
        m.set_high_contrast(cx.high_contrast());
        self.menu = Some(m.into());
        cx.request_redraw_all();
    }

    pub(super) fn dismiss_stale_files_menu(&mut self, cx: &mut Cx<'_, Msg>) {
        let pinned = self.menu.as_ref().and_then(|m| m.root().items.iter().find_map(|item| match &item.id {
            Pick::FileSelection(_, selection) => Some(selection.as_ref()),
            _ => None,
        }));
        if pinned.is_some_and(|selection| self.view != RailItem::Files
            || !self.files.page.as_ref().is_some_and(|page| page.matches_menu_selection(selection)))
        {
            self.menu = None;
            cx.request_redraw_all();
        }
    }

    pub(super) fn files_selection_tool(&mut self, cx: &mut Cx<'_, Msg>, tool: files_page::Tool, selection: &files_page::MenuSelection) {
        if self.view != RailItem::Files { return; }
        let Some(page) = self.files.page.as_mut() else { return };
        let act = page.selection_tool(tool, selection);
        self.files_act(cx, act);
        cx.request_redraw_all();
    }

    /// A tool chosen in a menu of the page's.
    pub(super) fn files_tool(&mut self, cx: &mut Cx<'_, Msg>, t: files_page::Tool) {
        let act = match self.files.page.as_mut() { Some(p) => p.tool(t), None => return };
        self.files_act(cx, act);
        cx.request_redraw_all();
    }

    /// The Files view in the content area.
    pub(super) fn draw_files(&mut self, p: &mut Painter, f: &Frame, focused: bool) {
        let pal = self.col.pal;
        let m = self.m;
        let on = focused && self.focus.is_focused(Fid::Files);
        // another account or session since the last load (its files were dropped)
        if !self.files.loaded && !self.files.loading && !self.files.no_storage && self.files.error.is_none() { self.files_load(false); }
        let side = if self.folded() { Rect::default() } else { f.side };
        if let Some(page) = self.files.page.as_mut() { page.side_on = focused && self.focus.is_focused(Fid::FilesSide); page.draw(p, &pal, side, f.content, &m, on); }
        if let Some(page) = self.files.page.as_ref() { page.draw_drag(p, &pal, &m); }
    }

    /// The picker over the composer.
    pub(super) fn draw_files_picker(&mut self, p: &mut Painter, f: &Frame, focused: bool) {
        self.draw_files_picker_in(p, f.content, focused);
    }

    /// The picker over `content` (main window content or popped-out composer body).
    pub(super) fn draw_files_picker_in(&mut self, p: &mut Painter, content: Rect, focused: bool) {
        let pal = self.col.pal;
        let m = self.m;
        let r = self.picker_rect_in(content);
        p.fill_a(content, [0, 0, 0], 0.35);
        crate::ui::elevation::high(p, r, 10.0, pal.dark);
        let clip = p.clip(r);
        if let Some(page) = self.files.picker.as_mut() { page.draw_pick(p, &pal, r, m.text, m.text_small, focused); }
        p.restore(clip);
        p.frame(Rect::new(r.x, r.y, r.w, 1.0), 0.0, pal.line, pal.line);
    }

    pub(super) fn files_toast_offset(&self) -> f32 {
        if !self.files_has_preview() { return 0.0; }
        let status = if self.view == RailItem::Files && self.files_can_undo() { FILES_STATUS_INSET - 16.0 } else { 0.0 };
        let gallery = self.files.preview.as_ref().map_or(0.0, FilePreview::gallery_height);
        status.max(gallery - 20.0)
    }

    fn draw_files_status(&mut self, p: &mut Painter, f: &Frame) {
        self.files.undo_rect = None;
        self.files.status_close_rect = None;
        let undo = self.files_can_undo();
        if self.status.is_empty() && !undo { return; }
        let label = if self.files_has_preview() {
            if !undo { return; }
            "Items moved to Trash"
        } else if undo && self.status.is_empty() { "Items moved to Trash" } else { self.status.text() };
        let pal = self.col.pal;
        let m = self.m;
        let trailing = if undo { 62.0 } else { 32.0 };
        let w = (p.measure(Face::Ui, m.text_small, label) + 22.0 + trailing).min((f.content.w - 24.0).max(0.0));
        let r = Rect::new((f.content.cx() - w / 2.0).round(), f.content.bottom() - FILES_STATUS_INSET, w, 30.0);
        crate::ui::elevation::low(p, r, 6.0, pal.dark);
        p.frame(r, 6.0, pal.popup, pal.line);
        let text = Rect::new(r.x + 8.0, r.y, (r.w - trailing - 11.0).max(0.0), r.h);
        p.text_center(Face::Ui, m.text_small, text, label, pal.text);
        if undo {
            let btn = Rect::new(r.right() - 60.0, r.y, 58.0, r.h);
            p.text_center(Face::Semibold, m.text_small, btn, "Undo", pal.accent);
            self.files.undo_rect = Some(btn);
            self.files.retired_undo = None;
        } else {
            let close = Rect::new(r.right() - 29.0, r.y + 2.0, 26.0, 26.0);
            if close.contains(self.pointer.0, self.pointer.1) { p.rbox(close, 4.0, pal.hover); }
            p.icon(icons::CROSS, 12.0, close.cx(), close.cy(), pal.muted);
            self.files.status_close_rect = Some(close);
        }
    }

    /// `files open|state|rows|cd KEY|up|select N|tool NAME|name TEXT|enter|target N|pick N|picker`
    /// for the automation channel (the picker's commands act on the picker while it is open).
    pub(super) fn files_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        let (sub, arg) = rest.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
        if self.signed_out() { return "error signed out".into(); }
        if sub == "preview" { return self.files_preview_command(cx, arg); }
        if sub == "fixture-signout" && self.demo && crate::automation::enabled() {
            self.sign_out(cx);
            return "ok".into();
        }
        if sub == "fixture-conflict-key" && self.demo && crate::automation::enabled() {
            let Some(question) = self.files.upload.as_mut() else { return "error no upload conflict".into(); };
            if arg == "held" { question.wait_enter_release = true; }
            if arg == "released" { self.files_enter_released(); return "ok".into(); }
            let event = Event::Key(KeyPress { name: Some(KeyName::Enter), mods: Mods::default(), text: None, repeat: arg == "repeat" });
            self.files_overlay_event(cx, &event);
            return "ok".into();
        }
        if sub == "undo" {
            self.files_undo(cx);
            return format!("ok {}", self.status);
        }
        if sub == "conflict" {
            if arg == "state" {
                return self.files.upload.as_ref().and_then(|u| u.asking.current()).map(|(c, count)| json!({"name": c.name, "remaining": count}).to_string()).unwrap_or_else(|| "closed".into());
            }
            let (choice, all) = arg.split_once(' ').unwrap_or((arg, ""));
            let Some(choice) = transfer::Choice::parse(choice) else { return "error conflict choice".into() };
            if let Some(u) = self.files.upload.as_mut() { u.all = all == "all"; }
            self.files_conflict_answer(cx, choice);
            return "ok".into();
        }
        if sub == "open" || (self.view != RailItem::Files && self.files.picker.is_none()) {
            if sub != "open" { return "error the Files view is not open (files open)".into(); }
            self.open_files(cx);
            cx.request_redraw_all();
        }
        let picker = self.files.picker.is_some() && self.view == RailItem::Mail;
        let page = if picker { self.files.picker.as_mut() } else { self.files.page.as_mut() };
        let Some(page) = page else { return "error no page".into() };
        let moving = self.menu.as_ref().and_then(super::winmenu::WinMenu::folder_level).map(|(_, menu)| {
            menu.items.iter().filter(|it| matches!(it.id, Pick::FileMove { .. })).collect::<Vec<_>>()
        }).filter(|rows| !rows.is_empty());
        let act = match sub {
            "fixture-folder-rect" if self.demo && crate::automation::enabled() => {
                return page.folder_rect(arg).map(|r| json!([r.cx(), r.cy()]).to_string()).unwrap_or_else(|| "error no folder hit".into());
            }
            "fixture-size" | "fixture-zip-stream" if self.demo && crate::automation::enabled() && !picker => {
                let Some((key, size)) = arg.split_once(' ') else { return "error fixture-size KEY BYTES".into(); };
                let Some(size) = size.parse::<u64>().ok() else { return "error fixture-size KEY BYTES".into(); };
                let Some(node) = files::node(key) else { return "error no fixture node".into(); };
                let mut update = json!({"size": size});
                if sub == "fixture-zip-stream" { update["blobId"] = json!("demo-zip-stream"); }
                demo_set(&json!({"update": {files::raw_id(&node): update}}));
                self.files_refresh();
                Act::Redraw
            }
            "open" | "state" => {
                return json!({"picker": picker, "cwd": page.cwd, "crumbs": page.crumbs.iter().map(|c| c.1.clone()).collect::<Vec<_>>(),
                    "rows": page.rows.len(), "sel": page.sel, "selected": page.selection(),
                    "undo_rect": self.files.undo_rect.map(|r| [r.cx(), r.cy()]), "zip_progress": page.zip_progress, "picked": page.picked, "note": page.note, "quota": page.quota, "busy": page.busy,
                    "status_close_rect": self.files.status_close_rect.map(|r| [r.cx(), r.cy()]),
                    "editing": page.edit.as_ref().map(|e| e.field.text().to_string()), "moving": moving.as_ref().map(|rows| rows.iter().map(|it| &it.label).collect::<Vec<_>>()),
                    "tools": page.tools().iter().map(|t| t.label()).collect::<Vec<_>>(), "status": self.status}).to_string();
            }
            "rows" => return page.rows.iter().enumerate().map(|(i, r)| format!("{i} {} {} {} {}", if r.folder { "dir" } else { "file" }, r.id, if r.size.is_empty() { "-" } else { &r.size }, r.name)).collect::<Vec<_>>().join(" | "),
            "cd" => { page.open(arg); Act::Redraw }
            "view" => { page.grid = arg == "grid"; Act::Redraw }
            "details" => { page.details = arg != "off"; Act::Redraw }
            "up" => page.up(),
            "select" => {
                let row = arg.parse::<usize>().ok().filter(|i| *i < page.rows.len())
                    .or_else(|| page.rows.iter().position(|r| r.id == arg));
                let Some(i) = row else { return "error no such row".into() };
                page.select(i, Mods::default(), false);
                Act::Redraw
            }
            "toggle" | "range" => {
                let Some(i) = arg.parse::<usize>().ok().filter(|i| *i < page.rows.len()) else { return "error no such row".into() };
                page.select(i, Mods { shift: sub == "range", ..Mods::default() }, sub == "toggle");
                Act::Redraw
            }
            "activate" => match page.sel { Some(i) => page.activate(i), None => return "error nothing selected".into() },
            "tool" => match files_page::Tool::parse(arg) { Some(t) => page.tool(t), None => return "error no such tool".into() },
            "name" => match page.edit.as_mut() { Some(e) => { e.field.field_mut().set_text(arg); Act::Redraw } None => return "error no name is being typed".into() },
            "enter" => page.commit_edit(),
            "target" => {
                let Some(rows) = moving else { return "error not moving".into() };
                let Some(i) = arg.parse::<usize>().ok().and_then(|i| rows.get(i)) else { return "error no such folder".into() };
                self.menu_chose(cx, i.id.clone());
                return format!("ok {}", self.status);
            }
            "pick" => match arg.parse::<usize>() { Ok(i) => { page.toggle_pick(i); Act::Redraw } Err(_) => return "usage: files pick N".into() },
            // the press of a drawn tool (after a frame), as the pointer would
            "press" => {
                let Some(t) = files_page::Tool::parse(arg) else { return "error no such tool".into() };
                let Some(r) = page.rect_of(files_page::Hit::Tool(t)) else { return "error not drawn".into() };
                page.press(r.cx(), r.cy(), 1, Mods::default());
                page.release(r.cx(), r.cy())
            }
            _ => return "usage: files open|view grid|list|details on|off|state|rows|cd KEY|up|select N|activate|tool NAME|press NAME|name TEXT|enter|target N|pick N".into(),
        };
        self.files_act(cx, act);
        cx.request_redraw_all();
        format!("ok {}", self.status)
    }
}

fn demo_blob_serial() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn native_enter_held() -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_RETURN};
        // SAFETY: only samples the current key state.
        unsafe { GetAsyncKeyState(VK_RETURN.0.into()) < 0 }
    }
    #[cfg(not(windows))]
    { false }
}

fn operation_result(verb: &str, total: usize, errors: &[String]) -> Status {
    let done = total.saturating_sub(errors.len());
    match errors.first() {
        None => Status::success(format!("{verb} {done} {}", if done == 1 { "item" } else { "items" })),
        // some went: a warning; none did: an error
        Some(error) => {
            let said = format!("{verb} {done} of {total} items ({error})");
            if done == 0 { Status::error(said) } else { Status::warning(said) }
        }
    }
}

fn download_name(name: &str) -> String {
    crate::attachments::safe_file_name(&crate::dlnames::attachment_download_filename(name, &crate::dlnames::Opts::load()))
}

fn demo_file_bytes(blob: &str, name: &str) -> Vec<u8> {
    if blob == "demo-empty-text" { return vec![]; }
    if name.to_ascii_lowercase().ends_with(".pdf") { return demo::files_pdf(); }
    if name.to_ascii_lowercase().ends_with(".html") {
        return b"<h1>Offsite</h1><p>Venue, travel and meeting notes.</p>".to_vec();
    }
    if crate::files_view::is_image_name(name) { return demo::image_bytes(640, 420); }
    demo::blob_bytes(blob, name)
}

/// Saves a blob at `path`, streamed into a part file beside it and moved over it once whole
/// (a failure never leaves half a file, nor destroys the file chosen to be replaced).
fn save_blob(c: &jmap::Client, acc: &str, blob: &str, name: &str, mime: &str, path: &std::path::Path) -> Result<(), String> {
    let (part, file) = crate::files_x::create_part(path).map_err(|e| e.to_string())?;
    // the part file goes on any way out but the rename (an error, a panic)
    let mut guard = crate::files_x::PartGuard { part, keep: false };
    let mut out = std::io::BufWriter::new(file);
    c.download_to(acc, blob, name, mime, &mut out)
        .and_then(|_| out.into_inner().map_err(|e| e.to_string()))
        .and_then(|f| f.sync_all().map_err(|e| e.to_string()))
        .and_then(|_| std::fs::rename(&guard.part, path).map_err(|e| e.to_string()))?;
    guard.keep = true;
    let _ = crate::platform::mark_from_internet(path);
    Ok(())
}

/// A file to open: written by `fill` into its own new folder under the mail temp folder (no
/// other copy is overwritten), streamed, and marked as from the internet. A file that could
/// run code and cannot be marked is not kept (as `open_att_confirmed`).
fn open_copy(name: &str, fill: impl FnOnce(&mut dyn std::io::Write) -> Result<(), String>) -> Result<std::path::PathBuf, String> {
    let dir = crate::platform::fresh_open_dir().map_err(|e| e.to_string())?;
    let path = dir.join(name);
    let res = (|| {
        let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| e.to_string())?;
        let mut out = std::io::BufWriter::new(file);
        fill(&mut out)?;
        out.into_inner().map_err(|e| e.to_string())?;
        if let Err(e) = crate::platform::mark_from_internet(&path) {
            if crate::platform::risky_attachment(name) { return Err(format!("the file could not be marked as downloaded: {e}")); }
        }
        Ok(())
    })();
    match res { Ok(()) => Ok(path), Err(e) => { let _ = std::fs::remove_dir_all(&dir); Err(e) } }
}

/// The demo: a FileNode/set's arguments applied to the nodes held in memory (what the server
/// would do): `create` (ids "demo-new-<creation id>"), `update` (merged), `destroy` (with
/// everything below).
fn demo_set(args: &Value) {
    files::edit_nodes(|nodes, acc| {
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        if let Some(c) = args["create"].as_object() {
            for (cid, n) in c {
                let mut n = n.clone();
                n["id"] = json!(format!("demo-new-{cid}"));
                if n["blobId"] == "demo-upload" { n["blobId"] = json!(format!("demo-upload-{}", demo_blob_serial())); }
                n["modified"] = json!(now);
                let id = n["id"].as_str().unwrap_or("").to_string();
                // a creation id met again (the demo makes "n" each time): the next free one
                let mut k = 2;
                let mut fresh = id.clone();
                while nodes.iter().any(|x| files::raw_id(x) == fresh) { fresh = format!("{id}-{k}"); k += 1; }
                n["id"] = json!(fresh);
                nodes.push(files::prepared(n, acc));
            }
        }
        if let Some(u) = args["update"].as_object() {
            for (id, patch) in u {
                let Some(n) = nodes.iter_mut().find(|n| files::raw_id(n) == *id) else { continue };
                for (k, v) in patch.as_object().into_iter().flatten() { n[k] = v.clone(); }
                n["modified"] = json!(now);
            }
        }
        if let Some(d) = args["destroy"].as_array() {
            let mut gone: std::collections::HashSet<String> = d.iter().filter_map(|x| x.as_str().map(String::from)).collect();
            loop {
                let before = gone.len();
                for n in nodes.iter() { if n["parentId"].as_str().is_some_and(|p| gone.contains(p)) { gone.insert(files::raw_id(n)); } }
                if gone.len() == before { break; }
            }
            nodes.retain(|n| !gone.contains(&files::raw_id(n)));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_applies_a_set_as_the_server_would() {
        files::install(demo::files(0).unwrap(), "demo0");
        demo_set(&json!({"create": {"n": {"@type": "Directory", "parentId": null, "name": "New"}}}));
        demo_set(&json!({"create": {"n": {"@type": "Directory", "parentId": null, "name": "Newer"}}}));
        assert!(files::node("demo-new-n").is_some() && files::node("demo-new-n-2").is_some());
        demo_set(&json!({"update": {"ff-3": {"name": "todo.txt", "parentId": "demo-new-n"}}}));
        assert_eq!(files::node("ff-3").unwrap()["name"], "todo.txt");
        demo_set(&json!({"destroy": ["demo-new-n"]}));
        assert!(files::node("ff-3").is_none(), "what was inside goes with the folder");
    }

    #[test]
    fn the_demo_accounts_have_files_an_empty_drive_and_no_storage() {
        assert!(demo::files(0).is_some_and(|f| f.len() > 5));
        assert_eq!(demo::files(1), Some(vec![]));
        assert_eq!(demo::files(2), None);
        assert!(demo::files_quota(0).is_some() && demo::files_quota(2).is_none());
    }
}

#[cfg(test)]
mod open_tests {
    use super::*;

    #[test]
    fn each_open_gets_its_own_marked_copy() {
        let a = open_copy("same.txt", |o| o.write_all(b"one").map_err(|e| e.to_string())).unwrap();
        let b = open_copy("same.txt", |o| o.write_all(b"two").map_err(|e| e.to_string())).unwrap();
        assert_ne!(a, b, "a copy open already is never overwritten");
        assert_eq!(std::fs::read(&a).unwrap(), b"one");
        // a failed fill leaves nothing behind
        let dir_count = |p: &std::path::Path| std::fs::read_dir(p.parent().unwrap().parent().unwrap()).unwrap().count();
        let before = dir_count(&a);
        assert!(open_copy("bad.txt", |_| Err("x".into())).is_err());
        assert_eq!(dir_count(&a), before);
        let _ = std::fs::remove_dir_all(a.parent().unwrap());
        let _ = std::fs::remove_dir_all(b.parent().unwrap());
    }
}
