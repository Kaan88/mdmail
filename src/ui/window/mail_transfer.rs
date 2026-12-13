//! Folder import/export and the follow-up on the exact messages written to disk.
use super::*;
use crate::ui::press::{Press, Pressed};
use super::folder_menu::{Ask, FCmd};
use crate::mailexport::{self, MsgRef};
use mdshared_ui::controls::button;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

#[derive(Clone, Copy)]
pub(super) enum JobKind { Export, ExportAll, Import, Copy }

impl JobKind {
    fn title(self) -> &'static str {
        match self { Self::Export | Self::ExportAll => "Exporting", Self::Import => "Importing", Self::Copy => "Copying" }
    }
}

pub(super) struct Job {
    kind: JobKind,
    cancel: Arc<AtomicBool>,
    progress: Option<(usize, usize)>,
    hover: bool,
    press: Press<()>,
}

impl Job {
    pub(super) fn cancellable(&self) -> bool { !self.cancel.load(Ordering::Relaxed) }

    pub(super) fn cancel_label(&self) -> &'static str {
        match self.kind { JobKind::Export | JobKind::ExportAll => "Cancel export", JobKind::Import => "Cancel import", JobKind::Copy => "Cancel copy" }
    }
}

/// Keep worker progress separate from ordinary status/undo toasts and bound UI updates.
pub(super) fn progress_for(cancel: &Arc<AtomicBool>) -> impl FnMut(usize, usize) + use<> {
    let cancel = cancel.clone();
    let mut last = None::<Instant>;
    move |done, total| {
        let now = Instant::now();
        if last.is_some_and(|t| now.duration_since(t) < Duration::from_millis(100)) { return; }
        last = Some(now);
        let cancel = cancel.clone();
        post::hop(move |sh, cx| {
            if let Some(job) = sh.fm.transfer.as_mut().filter(|job| Arc::ptr_eq(&job.cancel, &cancel)) {
                job.progress = Some((done, total));
                cx.request_redraw_all();
            }
        });
    }
}

impl Shell {
    pub(super) fn start_transfer(&mut self, kind: JobKind) -> Option<Arc<AtomicBool>> {
        if self.fm.transfer.is_some() {
            self.status = "A mail transfer is already running.".as_warning();
            return None;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.fm.transfer = Some(Job { kind, cancel: cancel.clone(), progress: None, hover: false, press: Press::new() });
        Some(cancel)
    }

    pub(super) fn finish_transfer(&mut self, cancel: &Arc<AtomicBool>) -> bool {
        if !self.fm.transfer.as_ref().is_some_and(|job| Arc::ptr_eq(&job.cancel, cancel)) { return false; }
        self.fm.transfer = None;
        true
    }

    pub(super) fn transfer_card(&self, cx: &Cx<'_, Msg>) -> Rect {
        let content = self.frame(cx).content;
        let width = 340.0_f32.min((content.w - 48.0).max(0.0));
        Rect::new(content.right() - width - 24.0, content.y + 24.0, width, 66.0)
    }

    pub(super) fn transfer_button(&self, cx: &Cx<'_, Msg>) -> Rect {
        let card = self.transfer_card(cx);
        Rect::new(card.right() - 78.0, card.y + 11.0, 66.0, 30.0)
    }

    pub(super) fn transfer_pointer_rects(&self, cx: &Cx<'_, Msg>) -> Option<(Rect, Rect)> {
        let job = self.fm.transfer.as_ref()?;
        let button = if job.cancellable() { self.transfer_button(cx) } else { Rect::default() };
        Some((self.transfer_card(cx), button))
    }

    pub(super) fn draw_transfer(&self, cx: &Cx<'_, Msg>, p: &mut Painter) -> Option<Rect> {
        let job = self.fm.transfer.as_ref()?;
        let pal = self.col.pal;
        let card = self.transfer_card(cx);
        crate::ui::elevation::mid(p, card, 8.0, pal.dark);
        p.frame(card, 8.0, pal.popup, pal.popup_line);
        let cancel = self.transfer_button(cx);
        let title = job.kind.title();
        let (text, fraction) = match job.progress {
            _ if !job.cancellable() => ("Cancelling…".into(), None),
            Some((done, pct)) if matches!(job.kind, JobKind::Import) =>
                (format!("{title} · {done} messages processed ({pct}%)"), Some(pct as f32 / 100.0)),
            Some((done, total)) if total > 0 =>
                (format!("{title} · {done} of {total} messages processed"), Some(done as f32 / total as f32)),
            _ => (format!("{title} messages…"), None),
        };
        p.text(Face::Ui, self.m.text, card.x + 12.0, cancel.cy(), &text, pal.text, (cancel.x - card.x - 20.0).max(0.0));
        button::draw(p, &pal, cancel, "Cancel", button::Kind::Secondary, button::Look {
            hovered: job.hover, pressed: job.press.is(&()) && job.hover, disabled: !job.cancellable(), ..Default::default()
        });
        if self.focus.ring_visible(Fid::TransferCancel) { focus::draw_ring(p, &pal, cancel, 6.0); }
        let bar = Rect::new(card.x + 12.0, card.bottom() - 15.0, (card.w - 24.0).max(0.0), 4.0);
        mdshared_ui::slider::draw_progress(p, &pal, bar, fraction.unwrap_or(0.0));
        Some(card)
    }

    pub(super) fn transfer_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if self.fm.transfer.is_none() { return false; }
        let button = self.transfer_button(cx);
        let card = self.transfer_card(cx);
        let Some(job) = self.fm.transfer.as_mut() else { return false };
        // Cancel answers on release over the button the press was on
        let live = job.cancellable();
        if job.press.escape(event) { cx.request_redraw_all(); return true; }
        match event {
            Event::Press { .. } | Event::Release { .. } | Event::PressLost { .. } | Event::Focus(false) => {
                let act = job.press.event(event, |x, y| (live && button.contains(x, y)).then_some(()));
                match act {
                    Some(Pressed::Armed(())) => { self.focus.focus(Fid::TransferCancel); self.focus.pointer_used(); }
                    Some(Pressed::Fire(())) => { self.cancel_transfer(); }
                    _ => {}
                }
                if act.is_some() { cx.request_redraw_all(); return true; }
                // a press on the card is not the window's
                return matches!(event, Event::Press { x, y, .. } if card.contains(*x, *y));
            }
            Event::Key(k) if self.focus.focused() == Some(Fid::TransferCancel) &&
                matches!(k.name, Some(KeyName::Enter | KeyName::Space)) => {
                if k.repeat { return true; }
                job.press.cancel();
            }
            Event::PointerMove { x, y } => {
                let hover = button.contains(*x, *y);
                if job.hover != hover { job.hover = hover; cx.request_redraw_all(); }
                return false;
            }
            _ => return false,
        }
        self.cancel_transfer();
        cx.request_redraw_all();
        true
    }

    pub(super) fn preview_transfer(&mut self, kind: JobKind) {
        self.fm.transfer = Some(Job { kind, cancel: Arc::new(AtomicBool::new(false)), hover: false, press: Press::new(),
            progress: Some((8, if matches!(kind, JobKind::Import) { 40 } else { 20 })) });
    }

    pub(super) fn transfer_state(&self) -> String {
        self.fm.transfer.as_ref().map_or_else(|| "idle".into(), |job| {
            format!("{}: {}", job.kind.title(), if job.cancellable() { "running" } else { "cancelling" })
        })
    }

    /// The Export (or Import) choices as a menu of their own: a chosen Export row whose formats
    /// were not opened beside it (the automation's way; the folder menu opens them beside it).
    pub(super) fn folder_transfer_menu(&mut self, cx: &mut Cx<'_, Msg>, id: &str, exporting: bool, at: (f32, f32)) {
        let cmd = if exporting { FCmd::ExportAs } else { FCmd::ImportFiles };
        let (heading, first, second, glyph) = if exporting {
            ("Export messages", "EML files (.zip)…", "Mailbox (.mbox)…", mdshared_ui::glyph::DOWNLOAD)
        } else {
            ("Import messages", "Choose .eml or .mbox files…", "Keep MBOX folders…", icons::FOLDER)
        };
        let login = mail::view_login();
        let mut m = Menu::new_marked(vec![
            Item::new(Pick::Folder(login.to_owned(), cmd(id.into(), false)), heading).heading(),
            Item::new(Pick::Folder(login.to_owned(), cmd(id.into(), false)), first).icon(glyph).into(),
            Item::new(Pick::Folder(login.to_owned(), cmd(id.into(), true)), second).icon(glyph).into(),
        ], at.0, at.1, false).min_width(220.0);
        m.set_high_contrast(cx.high_contrast());
        self.menu = Some(m.into());
    }

    pub(super) fn cancel_transfer(&mut self) {
        if let Some(job) = &self.fm.transfer {
            job.cancel.store(true, Ordering::Relaxed);
            // the whole-account export keeps its own flag
            if matches!(job.kind, JobKind::ExportAll) { mailexport::cancel(); }
        }
    }

    /// Backup & sync > Save all mail: every folder of the signed-in account, as .eml files or
    /// .mbox files, in a new "Mail export" folder inside the one the person picks.
    pub(super) fn export_account(&mut self, mbox: bool) {
        if self.fm.transfer.is_some() {
            self.status = "A mail transfer is already running.".as_warning();
            return;
        }
        let Session::Live { client, .. } = &self.session else {
            self.status = "Sign in to save your mail.".as_warning();
            return;
        };
        let c = client.clone();
        let Some(target) = crate::automation::pick_folder() else { return };
        let Some(cancel) = self.start_transfer(JobKind::ExportAll) else { return };
        std::thread::spawn(move || {
            let mut progress = progress_for(&cancel);
            let result = mailexport::export_account(&c, &target, mbox, &mut progress);
            post::hop(move |sh, cx| {
                if !sh.finish_transfer(&cancel) { return; }
                cx.request_redraw_all();
                // said for the account it was run for, even when the person has gone elsewhere
                sh.status = match result {
                    Ok(said) if said.contains("not exported") => Status::warning(said),
                    Ok(said) => Status::success(said),
                    Err(e) => Status::error(e),
                };
            });
        });
    }

    pub(super) fn export_folder(&mut self, _cx: &mut Cx<'_, Msg>, id: String, mbox: bool) {
        if self.fm.transfer.is_some() { return; }
        let name = self.tree.label(&Key::Folder(id.clone()));
        let ext = if mbox { "mbox" } else { "zip" };
        let suggested = format!("{}.{ext}", mailexport::safe_name(&name, "Mail", 80));
        let Some(path) = crate::automation::save_file(&suggested, "Mail export", &[ext]) else { return };
        let from = match &self.session {
            Session::Live { client, .. } => Some(client.clone()),
            Session::Demo { .. } => None,
            _ => return,
        };
        let demo_account = self.active;
        let demo_now = self.demo_now;
        let after = crate::dlnames::post_export();
        let Some(cancel) = self.start_transfer(JobKind::Export) else { return };
        std::thread::spawn(move || {
            let mut progress = progress_for(&cancel);
            let result = if let Some(c) = &from {
                mailexport::list_entries(c, &id).and_then(|entries| mailexport::save_archive(entries, &path, mbox,
                    &mut |m| c.download_capped(&c.account, &m.blob_id, "message/rfc822", mailexport::MAX_MESSAGE),
                    &cancel, &mut progress))
            } else {
                let page = demo::page(demo_account, &id, 0, demo::total(demo_account, &id), demo_now, false);
                let entries = page.emails.iter().filter_map(|m| {
                    let id = m["id"].as_str()?.to_string();
                    let keywords = m["keywords"].as_object().into_iter().flatten()
                        .filter(|(_, v)| **v == true).map(|(k, _)| k.clone()).collect();
                    Some((id.clone(), MsgRef { blob_id: id, keywords, received_at: m["receivedAt"].as_str().map(String::from),
                        subject: m["subject"].as_str().unwrap_or_default().into() }))
                }).collect();
                mailexport::save_archive(entries, &path, mbox, &mut |m| Ok(format!(
                    "Message-ID: <{}@example.test>\r\nSubject: {}\r\n\r\nDemo export.\r\n", m.blob_id, m.subject
                ).into_bytes()), &cancel, &mut progress)
            };
            post::hop(move |sh, cx| {
                if !sh.finish_transfer(&cancel) { return; }
                cx.request_redraw_all();
                let same = match &from {
                    Some(c) => sh.is_live(c),
                    None => matches!(sh.session, Session::Demo { account } if account == demo_account),
                };
                if !same { return; }
                match result {
                    Ok((out, ids)) => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        let summary = mailexport::summary(&out, &name);
                        sh.status = if out.failed > 0 { summary.clone().as_warning() } else { summary.clone().into() };
                        if let Some(action) = after.filter(|_| !ids.is_empty()) {
                            if sh.fm.ask.is_none() {
                                sh.ask_open(Ask::AfterFolderExport { folder: id, ids, action, summary });
                            } else {
                                sh.status.append(". After export was skipped because another confirmation is open.");
                            }
                        }
                    }
                    Err(e) => sh.status = format!("Could not export: {e}").as_error(),
                }
            });
        });
    }

    pub(super) fn import_folder(&mut self, id: String, keep: bool) {
        if self.fm.transfer.is_some() { return; }
        let Some(files) = crate::automation::pick_filtered_files("Email and mailbox files", &["eml", "mbox", "mbx", "mbs"]) else { return };
        if files.is_empty() { return; }
        if files.iter().any(|p| !p.extension().and_then(|x| x.to_str()).is_some_and(|x|
            matches!(x.to_ascii_lowercase().as_str(), "eml" | "mbox" | "mbx" | "mbs"))) {
            self.status = "Choose .eml or .mbox files to import.".as_warning();
            return;
        }
        let Session::Live { client, .. } = &self.session else {
            self.status = "Sign in to import messages into a folder.".as_warning();
            return;
        };
        let c = client.clone();
        let Some(cancel) = self.start_transfer(JobKind::Import) else { return };
        std::thread::spawn(move || {
            let mut progress = progress_for(&cancel);
            let res = crate::mailimport::import_files(&c, &id, &files, keep, &cancel, |done, pct| progress(done, pct as usize));
            post::hop(move |sh, cx| {
                if !sh.finish_transfer(&cancel) { return; }
                cx.request_redraw_all();
                if !sh.is_live(&c) { return; }
                sh.status = match res {
                    Ok((said, false)) => Status::success(said),
                    Ok((said, true)) => Status::warning(said),
                    Err(e) => Status::error(format!("Could not import: {e}")),
                };
                sh.reload_folders_from(true);
                sh.sync_list();
            });
        });
    }

    pub(super) fn after_folder_export(&mut self, cx: &mut Cx<'_, Msg>, folder: String, ids: Vec<String>, action: &'static str, summary: String) {
        let role = if action == "archive" { "archive" } else { "trash" };
        if self.demo {
            if let Some(target) = mail::role_id(role).filter(|id| id != &folder) {
                self.act(cx, ids, &format!("move:{target}"), false);
            }
            return;
        }
        let Session::Live { client, .. } = &self.session else { return };
        let c = client.clone();
        self.status = "Moving saved messages…".as_info();
        crate::writeq::other(crate::writeq::global(), client,
            move |c| mailexport::move_saved(c, &folder, &ids, role),
            move |res| {
                post::hop(move |sh, cx| {
                    if !sh.is_live(&c) { return; }
                    sh.status = match res {
                        Ok(n) => Status::success(format!("{summary}. {n} moved to {}.", if role == "trash" { "Trash" } else { "Archive" })),
                        Err(e) => Status::error(format!("{summary}. Could not finish moving messages: {e}")),
                    };
                    sh.reload_folders_from(true);
                    sh.sync_list();
                    cx.request_redraw_all();
                });
            });
    }
}

/// The formats of a folder's Export (EML files, Mailbox) or Import (files, MBOX folders): the
/// submenu of its row in the folder menu.
pub(super) fn transfer_rows(login: &str, id: &str, exporting: bool) -> Vec<MarkedItem<Pick>> {
    let cmd = if exporting { FCmd::ExportAs } else { FCmd::ImportFiles };
    let (first, second, glyph) = if exporting {
        ("EML files (.zip)…", "Mailbox (.mbox)…", mdshared_ui::glyph::DOWNLOAD)
    } else {
        ("Choose .eml or .mbox files…", "Keep MBOX folders…", icons::FOLDER)
    };
    vec![
        Item::new(Pick::Folder(login.to_owned(), cmd(id.into(), false)), first).icon(glyph).into(),
        Item::new(Pick::Folder(login.to_owned(), cmd(id.into(), true)), second).icon(glyph).into(),
    ]
}

#[cfg(test)]
mod transfer_rows_tests {
    use super::*;

    /// The formats a folder's Export and Import rows open beside them: each picks its own format.
    #[test]
    fn export_and_import_offer_their_two_formats() {
        let rows = |exporting| -> Vec<Pick> { transfer_rows("login", "f1", exporting).into_iter().map(|m| Menu::new_marked(vec![m], 0.0, 0.0, false).items[0].id.clone()).collect() };
        assert_eq!(rows(true), vec![Pick::Folder("login".into(), FCmd::ExportAs("f1".into(), false)), Pick::Folder("login".into(), FCmd::ExportAs("f1".into(), true))]);
        assert_eq!(rows(false), vec![Pick::Folder("login".into(), FCmd::ImportFiles("f1".into(), false)), Pick::Folder("login".into(), FCmd::ImportFiles("f1".into(), true))]);
    }
}
