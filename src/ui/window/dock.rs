//! Drafts set aside (the rules: `crate::parked`): the open composer parked into a slot when the
//! user goes elsewhere (another message under an inline reply, a folder, the search, Compose,
//! another reply, a draft, undo send), its save to the server, the dock of chips at the foot of
//! the mail view that brings each back, and where the toasts go so they never cover the
//! composer's Send button or the dock.

use super::*;
use crate::parked::{self, Save, Step, Then};
use crate::compose;
use crate::ui::composer::{self, Composer};
use mdshared_ui::controls::button;
use super::folder_menu::{Ask, EditorKind};

/// Where a sign-in repair started from Settings returns, and what the sign-in form says: kept
/// when an unsaved-changes question comes first.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RepairReturn {
    pub tab: &'static str,
    pub hint: Option<&'static str>,
    /// The account uses two-step sign-in: the form starts at its browser step.
    pub two_step: bool,
    /// The browser sign-in starts at once (the Stalwart scopes are asked for).
    pub sso: bool,
}

pub(super) enum AccountChange {
    Switch { login: String, message: Option<crate::notify::MailRef>, settings_tab: Option<String> },
    Add,
    /// Repairing a sign-in, with the Settings page to return to and the form's hint
    /// (`Shell::repair_account_for`).
    Repair(Account, Option<RepairReturn>),
    SignOut,
    /// Removing the shown account (Settings > Accounts): asked before the removal starts, so a
    /// Cancel of the removal never loses Settings' edits.
    Remove(crate::oauth::LoginId, bool),
    /// Esc or Cancel on a changed editor: nothing more to do once it is saved or discarded.
    CloseEditor,
    DuplicateEvent(String, Option<Box<crate::ui::calendar_editor::Out>>),
}

struct EditorChange { source: String, editor: EditorKind, change: AccountChange }

/// What the status line says when a composer was parked.
pub(super) const PARKED_NOTE: &str = "Draft kept: its chip at the bottom brings it back.";

/// The dock's height under the mail view's panes.
pub(super) const DOCK_H: f32 = 40.0;
const CHIP_H: f32 = 28.0;
const CHIP_MAX: f32 = 260.0;
const CHIP_X: f32 = 24.0;

/// A parked draft: the composer as it was, `compose`'s state and the editor's document with it,
/// and where its save stands.
pub(super) struct Slot {
    pub id: u64,
    pub comp: Composer,
    pub state: compose::Snapshot,
    pub doc: crate::rte::model::Doc,
    /// The content key of what it holds (`compose::content_key`).
    pub key: u64,
    /// What a save of it sends (worked out while it was the open composer).
    pub out: crate::jmap::Outgoing,
    pub save: Save,
    pub then: Then,
    /// The identities were still being read when it was parked: what picks its From then.
    pub reply: Option<compose::ReplyFrom>,
}

impl Slot {
    fn recovery_entry(&self, account: &str) -> crate::recovery::Entry {
        let mut entry = crate::recovery::Entry::from_outgoing(&self.comp.recovery, account, &self.comp.title, &self.comp.of, self.comp.from_index, &self.out);
        entry.source_row_id = self.comp.source_row_id.clone();
        self.comp.keep_local_images(&mut entry);
        entry
    }

    /// A save of this parked composer stored `draft`: that is its own draft from now on (an
    /// assistant revision's earlier draft was replaced by it), and a recovery entry keeps it.
    fn saved_as(&mut self, draft: String) {
        self.state.set_draft_id(&draft);
        self.out.replaces_draft = Some(draft);
        self.out.assistant_revision = false;
    }

    fn land_attachments(&mut self, atts: Vec<jmap::Attachment>) {
        let _mode = self.out.rich_compose.map(compose::RichEditorScope::for_mode);
        let blobs: Vec<_> = atts.iter().map(|a| a.blob_id.clone()).collect();
        self.state.add_attachments(atts.clone());
        if compose::rich_editor_enabled() {
            self.state.refresh_parked_body(&self.doc, &mut self.out);
        } else {
            self.out.attachments.extend(atts);
        }
        (self.out.missing_attachments, self.out.missing_files) = self.state.missing_attachments(
            self.comp.missing.as_deref(), &self.comp.missing_files, &self.out.inline,
        );
        self.key = parked::rekey(self.key, &blobs);
        if !self.save.busy() { self.save = Save::Unsaved; }
    }
}

/// What of the dock is under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DockHit { Chip(u64), Close(u64), PopoutChip, PopoutClose, PopoutPutBack, Restore, Discard, Removed }

#[derive(Default)]
pub(super) struct Dock {
    pub slots: Vec<Slot>,
    pub(super) protected_drafts: Arc<jmap::ProtectedDrafts>,
    seq: u64,
    pub(super) hits: Vec<(DockHit, Rect)>,
    hover: Option<DockHit>,
    pressed: Option<DockHit>,
    /// The autosave generation of each upload on its way (one entry per upload).
    uploads: Vec<u64>,
    /// Generations a resumed composer left behind (old, new): a late upload follows its draft.
    pub(super) renames: Vec<(u64, u64)>,
    /// An account switch or sign-out asked failed drafts to be saved again: their answer says
    /// whether it can go now.
    switch_wait: bool,
    editor_change: Option<EditorChange>,
    /// The open composer's recovery entry (`crate::recovery`) and the content it holds.
    rec_written: Option<String>,
    rec_key: u64,
    rec_slots: HashSet<u64>,
    /// Drafts the last run left unsaved, offered (Restore or Discard) at the dock.
    pub recovered: Vec<crate::recovery::Entry>,
    removed_recovery: bool,
}

impl Dock {
    fn slot(&mut self, id: u64) -> Option<&mut Slot> { self.slots.iter_mut().find(|s| s.id == id) }
    /// A slot waits for a quit (or a close): its content is not on the server.
    pub fn unsaved(&self) -> usize {
        let saving = parked::quit_waits(&self.slots.iter().map(|s| &s.save).collect::<Vec<_>>());
        saving + self.slots.iter().filter(|s| s.save == Save::Saved && self.uploading(s.comp.gen) > 0).count()
    }
    /// An upload for the composer of generation `gen` started.
    pub fn upload_started(&mut self, gen: u64) { self.uploads.push(gen); }
    fn upload_done(&mut self, gen: u64) { if let Some(i) = self.uploads.iter().position(|g| *g == gen) { self.uploads.remove(i); } }
    pub(super) fn uploading(&self, gen: u64) -> usize { self.uploads.iter().filter(|g| parked::resolve_gen(&self.renames, **g) == gen).count() }
}

impl Shell {
    /// The dock shows: a draft is open in its own window, drafts are parked (or recovered drafts
    /// are offered) and the mail view is on screen.
    pub(super) fn dock_shown(&self) -> bool {
        (self.composer_popped_out() || !self.dock.slots.is_empty() || !self.dock.recovered.is_empty() || self.dock.removed_recovery)
            && self.view == RailItem::Mail && self.has_folders() && !self.signed_out()
    }

    pub(super) fn parked_drop_hits(&self) -> impl Iterator<Item = (u64, Rect)> + '_ {
        self.dock.hits.iter().filter_map(|(hit, rect)| match hit {
            DockHit::Chip(id) if self.dock.slots.iter().any(|s| s.id == *id) => Some((*id, *rect)),
            _ => None,
        })
    }

    /// The dock's place: under the panes (`frame` takes its height off them).
    pub(super) fn dock_rect(&self, f: &Frame) -> Rect { Rect::new(f.content.x, f.content.bottom(), f.content.w, DOCK_H) }

    // ---------------- parking ----------------

    /// Sets the open composer aside so the user can go elsewhere. True when no composer is open
    /// any more (parked, or closed because nothing was typed in it); false when it must stay (it
    /// is sending, saving or discarding, or its send warning is up): the status says why.
    pub(super) fn park(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        let Some(k) = self.composer.as_mut() else { return true };
        if composer::modal_open(k) || k.busy.is_some() || k.sending.is_some() {
            self.status = match k.busy { Some(b) => format!("{b} Wait a moment before going on.").as_warning(), None => "Answer the question about the message first.".as_warning() };
            cx.request_redraw_all();
            return false;
        }
        k.sync_body();
        k.sugg = None;
        k.disarm();
        // a chosen identity is kept by its address: the list may be read again in another order
        if k.from_chosen && k.from_override.is_none() {
            let a = compose::from_address(k.from_index as i32);
            if !a.is_empty() { k.from_addr = a; k.from_id = compose::identity_id_at(k.from_index); }
        }
        let f = k.saved_form();
        let key = compose::content_key(&f);
        let state = compose::snapshot();
        let has_draft = state.draft_id().is_some();
        let uploading = self.dock.uploading(k.gen) > 0;
        let blank = !k.should_keep_draft(has_draft, uploading);
        // an answered message's attachments on their way in from its own account (the quote's
        // pictures land only in the open composer)
        if self.comp.carrying == Some(k.gen) {
            self.status = super::composing::CARRYING.as_warning();
            cx.request_redraw_all();
            return false;
        }
        // nothing typed and nothing on the server: closed, as Close would (nothing kept)
        if blank {
            if crate::autosave::in_flight() { crate::autosave::queue(crate::autosave::Queued::Discard); return false; }
            self.compose_discard(cx);
            return self.composer.is_none();
        }
        let save = if crate::autosave::in_flight() { Save::Waiting(crate::autosave::gen()) }
            else if has_draft && crate::autosave::is_saved(key) && !uploading && !k.unresolved_clipboard_images() { Save::Saved }
            else { Save::Unsaved };
        let mut out = compose::outgoing(&f);
        if k.recovery.is_empty() { k.recovery = crate::recovery::new_id(); }
        out.operation_scope = Some(k.recovery.clone());
        let doc = crate::rte::doc();
        self.suspend_writing(cx);
        self.close_popout_host();
        let Some(mut comp) = self.composer.take() else { return true };
        comp.cancel_body_ime(cx);
        self.dock.seq += 1;
        let id = self.dock.seq;
        let unsaved = save == Save::Unsaved;
        let saved = save == Save::Saved;
        let reply = self.comp.ids_pending.take();
        self.dock.slots.push(Slot { id, comp, state, doc, key, out, save, then: Then::Stay, reply });
        // not on the server yet: the recovery store keeps it until it is
        self.dock.rec_written = None;
        if saved { self.rec_remove_slot(id); } else { self.rec_put_slot(id); }
        // the open composer's state goes (the slot has it); the next composer starts clean
        self.files.picker = None;
        if self.dock.rec_slots.is_empty() { self.timers.cancel(Timer::Autosave); }
        else { self.timers.arm(Timer::Autosave, cx.now()); }
        self.timers.cancel(Timer::SendWait);
        crate::autosave::reset();
        compose::reset();
        if unsaved { self.park_save(cx, id); }
        self.status = if self.dock.rec_slots.contains(&id) { crate::recovery::WRITE_FAILED.as_error() } else { PARKED_NOTE.as_info() };
        self.focus.focus(if self.list_shown() { Fid::List } else { Fid::Reader });
        cx.request_redraw_all();
        true
    }

    pub(super) fn protect_draft(&self, id: &str) {
        crate::jmap::watch_protected(&self.dock.protected_drafts);
        self.dock.protected_drafts.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string());
    }

    pub(super) fn refresh_protected_drafts(&self) {
        crate::jmap::watch_protected(&self.dock.protected_drafts);
        let active = self.composer.as_ref().and_then(|_| compose::snapshot().draft_id().map(String::from));
        // the draft an assistant revision replaces stays too, until the composer saves over it
        let revised = self.composer.as_ref().and_then(|_| compose::assistant_replaces());
        let mut protected = self.dock.protected_drafts.lock().unwrap_or_else(|e| e.into_inner());
        *protected = active.into_iter().chain(revised).chain(self.dock.slots.iter().flat_map(|s| [s.state.draft_id(), s.state.assistant_replaces()]).flatten().map(String::from)).collect();
    }

    /// Saves parked draft `id` to the server (over its earlier draft, if it has one).
    fn park_save(&mut self, cx: &mut Cx<'_, Msg>, id: u64) {
        let protected = self.dock.protected_drafts.clone();
        let offline = !matches!(self.session, Session::Live { .. } | Session::Demo { .. });
        let uploading = self.dock.slots.iter().find(|s| s.id == id).is_some_and(|s| self.dock.uploading(s.comp.gen) > 0);
        let Some(s) = self.dock.slot(id) else { return };
        if parked::wait_for_inline_upload(s.comp.pending_clipboard_image(None), uploading, &mut s.save) {
            s.then = Then::Stay;
            return cx.request_redraw_all();
        }
        if uploading { return; }
        if s.comp.unresolved_clipboard_images() {
            return self.park_saved(cx, id, Err("Retry or remove the failed inline images before saving to the server.".into()), None);
        }
        if offline { s.save = Save::Failed("Not connected".into()); s.then = Then::Stay; return cx.request_redraw_all(); }
        let mut o = s.out.clone();
        s.comp.saved_without_from = o.from.is_empty();
        o.replaces_draft = s.state.draft_id().or(s.state.assistant_replaces()).map(String::from);
        let key = s.key;
        s.save = Save::Saving;
        match &self.session {
            Session::Live { client, .. } => {
                let c = client.clone();
                let replace = o.replaces_draft.clone();
                std::thread::spawn(move || {
                    use crate::mail_operations::RecoveredSend;
                    let writing = c.in_account(o.mail_account.as_deref());
                    let outcome = writing.recovered_send(&o);
                    let sent = matches!(outcome, Ok(RecoveredSend::Sent { .. }));
                    let r = outcome.and_then(|outcome| match outcome {
                        RecoveredSend::Sent { same_content: true } => Ok(None),
                        RecoveredSend::Sent { same_content: false } => {
                            writing.save_recovered_edit(&o, &protected).map(Some)
                        }
                        RecoveredSend::Draft(id) => {
                            o.replaces_draft = Some(id.clone());
                            writing.save_draft(&o, Some(&id), &protected).map(Some)
                        }
                        RecoveredSend::None => writing.save_draft(&o, replace.as_deref(), &protected).map(Some),
                    });
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) { return; }
                        match r {
                            Ok(None) => {
                                let Some(slot) = sh.dock.slot(id) else { return };
                                if slot.key != key {
                                    slot.state.clear_draft_id();
                                    slot.out.replaces_draft = None;
                                    sh.rec_put_slot(id);
                                    sh.park_save(cx, id);
                                    return;
                                }
                                if let Some(scope) = o.operation_scope.as_deref() {
                                    let _ = writing.finish_recovered_send(scope, crate::recovery::remove_checked);
                                }
                                sh.dock.rec_slots.remove(&id);
                                sh.dock.slots.retain(|s| s.id != id);
                                sh.refresh_protected_drafts();
                                sh.status = "The server confirmed that the recovered message was sent.".into();
                                sh.reload_folders();
                                sh.sync_list();
                                sh.quit_when_done(cx);
                                cx.request_redraw_all();
                            }
                            Ok(Some(draft)) => sh.park_saved(cx, id, Ok((draft, key)), sent.then_some(writing.as_ref())),
                            Err(error) => sh.park_saved(cx, id, Err(error), None),
                        }
                    });
                });
            }
            Session::Demo { .. } if !self.demo_out.hold_park_save => {
                self.demo_out.drafts += 1;
                let d = format!("demo-draft-{}", self.demo_out.drafts);
                self.park_saved(cx, id, Ok((d, key)), None);
            }
            Session::Demo { .. } | Session::Restoring | Session::SignIn(_) => {}
        }
        cx.request_redraw_all();
    }

    pub(super) fn resume_demo_park_saves(&mut self, cx: &mut Cx<'_, Msg>) {
        self.demo_out.hold_park_save = false;
        let pending: Vec<_> = self.dock.slots.iter().filter(|s| matches!(s.save, Save::Saving)).map(|s| s.id).collect();
        for id in pending { self.park_save(cx, id); }
    }

    /// A save of parked draft `id` landed: `Ok((draft id, content key saved))`.
    fn park_saved(&mut self, cx: &mut Cx<'_, Msg>, id: u64, r: Result<(String, u64), String>, confirmed_send: Option<&jmap::Client>) {
        if r.is_err() { compose::note_save_failed(); }
        let quitting = self.comp.quitting;
        let Some(s) = self.dock.slot(id) else { return };
        let res = match r {
            Ok((draft, saved)) => {
                s.saved_as(draft);
                Ok(saved)
            }
            Err(e) => Err(e),
        };
        let failed = res.is_err();
        let (save, then) = parked::on_saved(res, s.key, s.then);
        s.save = save;
        s.then = then;
        let mut cleanup_failed = false;
        if s.save == Save::Saved {
            s.comp.draft_attachments_saved(s.out.missing_files.clone());
            s.state.confirm_saved_attachments();
            if let Some(draft) = s.state.draft_id() {
                let recovery = &s.comp.recovery;
                let confirm = |scope: &str| crate::recovery::confirm_saved(scope, draft);
                cleanup_failed = if let Some(client) = confirmed_send {
                    self.status = "Earlier message sent. Your edits were saved as a separate draft.".into();
                    client.finish_recovered_send(recovery, confirm).is_err()
                } else {
                    confirm(recovery).is_err()
                };
            }
        }
        // newer content than the save carried: the rest goes now; nothing reopens while quitting
        match parked::next_after_save(&s.save, s.then, quitting) {
            parked::Next::Resave => self.park_save(cx, id),
            parked::Next::Resume => self.resume(cx, id),
            parked::Next::Close => {
                self.dock.slots.retain(|s| s.id != id);
                self.status = "Draft saved.".into();
            }
            parked::Next::Stay => { if let Some(s) = self.dock.slot(id) { if s.then == Then::Resume { s.then = Then::Stay; } } }
        }
        self.refresh_protected_drafts();
        if self.dock.switch_wait {
            if failed { self.dock.switch_wait = false; self.status = parked::switch_note(true).as_warning(); }
            else if self.dock.unsaved() == 0 { self.dock.switch_wait = false; self.status = "Drafts saved: you can switch accounts or sign out now.".into(); }
        }
        if cleanup_failed { self.status = crate::recovery::CLEANUP_FAILED.as_warning(); }
        if quitting && failed { self.quit_refused(cx, "A draft was not saved"); }
        self.quit_when_done(cx);
        cx.request_redraw_all();
    }

    /// The open composer's autosave of generation `gen` finished after its composer was parked:
    /// the answer is the slot's. True when it was one of ours (the open composer is not told).
    pub(super) fn park_route(&mut self, cx: &mut Cx<'_, Msg>, gen: u64, key: u64, r: &Result<String, String>) -> bool {
        let Some(id) = self.dock.slots.iter().find(|s| s.save == Save::Waiting(gen)).map(|s| s.id) else { return false };
        // a failed autosave: the slot saves its whole content itself
        let res = match r { Ok(d) => Ok((d.clone(), key)), Err(_) => { if let Some(s) = self.dock.slot(id) { s.save = Save::Unsaved; } self.park_save(cx, id); return true; } };
        self.park_saved(cx, id, res, None);
        true
    }

    // ---------------- bringing a draft back ----------------

    /// The chip of draft `id` was clicked: its composer comes back (the open one is parked first).
    pub(super) fn resume(&mut self, cx: &mut Cx<'_, Msg>, id: u64) {
        if self.draft_open_blocked(cx) { return; }
        // a quit waits for the drafts: none comes back into a composer meanwhile
        if self.comp.quitting { return; }
        let Some(s) = self.dock.slot(id) else { return };
        if parked::on_resume(&s.save, &mut s.then) == Step::Later {
            self.status = "Saving the draft\u{2026}".as_info();
            return cx.request_redraw_all();
        }
        if self.composer.is_some() && !self.park(cx) { return; }
        let Some(i) = self.dock.slots.iter().position(|s| s.id == id) else { return };
        let s = self.dock.slots.remove(i);
        self.dock.rec_slots.remove(&id);
        let saved = s.save == Save::Saved;
        // the reply goes under its message again when that one is in the list (else full)
        let of = s.comp.restore_row_id().unwrap_or_default().to_string();
        let mut open_here = !of.is_empty() && self.reader.guard.is_open(&of);
        if s.comp.inline.is_some() && !open_here && !self.list_only() && !self.reading && self.view == RailItem::Mail {
            if let Some(r) = self.mlist.index_of(&of) {
                self.mlist.click(r, Mods::default());
                self.selection_changed(cx);
                open_here = self.reader.guard.is_open(&of);
            }
        }
        crate::autosave::reset();
        compose::restore(s.state);
        crate::rte::set_doc(s.doc);
        let mut k = s.comp;
        k.retain_draft();
        if !parked::back_inline(k.inline.is_some(), open_here && !self.list_only() && !self.reading) { k.inline = None; }
        // a file still uploading for it follows it to its new generation
        self.dock.renames.push((k.gen, crate::autosave::gen()));
        k.gen = crate::autosave::gen();
        k.spelling.rearm();
        k.busy = None;
        k.body_dirty = true;
        k.sync_body();
        let f = k.saved_form();
        crate::autosave::start(s.key, compose::cheap_key(&f), saved);
        self.leave_settings();
        self.set_view(cx, RailItem::Mail);
        self.composer = Some(k);
        self.menu = None;
        self.rx.draft = None; self.rx.draft_press.cancel();
        self.load_recipients();
        self.load_inline_previews();
        self.upload_template_images(cx);
        // parked before its identities came (or recovered): read them again; a From the user
        // picked stays (`identities_loaded` keeps a chosen one)
        if matches!(self.session, Session::Live { .. } | Session::Demo { .. }) && compose::from_list().is_empty() {
            self.load_identities(s.reply.unwrap_or_default());
        } else if let Some(k) = self.composer.as_mut() {
            // the list it holds may not be the one it was parked with: the kept From by id/address
            if !k.from_addr.is_empty() || !k.from_id.is_empty() { super::composing::keep_chosen_from(k, 0); }
        }
        self.dock.rec_written = self.composer.as_ref().map(|k| k.recovery.clone()).filter(|r| !r.is_empty());
        self.dock.rec_key = 0;
        self.focus.focus(Fid::Comp(composer::Part::Body));
        self.timers.arm(Timer::Autosave, cx.now());
        // not on the server yet: saved now, or a Close of the unedited composer would keep nothing
        if !saved { self.compose_save(cx, false); }
        cx.request_redraw_all();
    }

    // ---------------- uploads that land late ----------------

    pub(super) fn clipboard_image_landed(&mut self, cx: &mut Cx<'_, Msg>, gen: u64, cid: &str, result: Result<String, String>) {
        let g = parked::resolve_gen(&self.dock.renames, gen);
        let mut present = false;
        let mut parked = None;
        if let Some(k) = self.composer.as_mut().filter(|k| k.gen == g) {
            if k.clipboard_image_result(cid, &result).is_some() {
                k.body_dirty = true;
                k.sync_body();
                present = true;
                if result.is_err() { self.dock.rec_key = 0; }
            }
        } else if let Some(slot) = self.dock.slots.iter_mut().find(|slot| slot.comp.gen == g) {
            if let Some(doc) = slot.comp.clipboard_image_result(cid, &result) {
                slot.doc = doc;
                let _mode = slot.out.rich_compose.map(compose::RichEditorScope::for_mode);
                slot.state.refresh_parked_body(&slot.doc, &mut slot.out);
                slot.key = parked::rekey(slot.key, &[cid.to_string(), result.as_ref().cloned().unwrap_or_default()]);
                if !slot.save.busy() { slot.save = Save::Unsaved; }
                parked = Some((slot.id, slot.save.busy()));
                present = true;
            }
        }
        let error = result.err().filter(|_| present).map(|error| format!("Clipboard image: {error}"));
        self.attachments_landed(cx, gen, Vec::new(), error);
        if let Some((id, saving)) = parked {
            self.rec_put_slot(id);
            if !saving { self.park_save(cx, id); }
        }
        cx.request_redraw_all();
    }

    /// Files picked for the composer of generation `gen` finished uploading (or failed): into
    /// that composer if it is the open one, else into the parked slot that holds it now (then
    /// saved again), so a park or resume during an upload loses no file.
    pub(super) fn attachments_landed(&mut self, cx: &mut Cx<'_, Msg>, gen: u64, atts: Vec<crate::jmap::Attachment>, err: Option<String>) {
        self.dock.upload_done(gen);
        let g = parked::resolve_gen(&self.dock.renames, gen);
        let uploading = self.dock.uploading(g) > 0;
        let error_note = err.map(|e| format!("Not attached: {e}"));
        let note = |k: &mut Composer| match &error_note {
            Some(e) => { k.note.clone_from(e); k.note_error = true; }
            None => { k.note = if uploading { "Uploading…".into() } else { String::new() }; k.note_error = false; }
        };
        if self.composer.as_ref().is_some_and(|k| k.gen == g) && crate::autosave::gen() == g {
            if let Some(k) = self.composer.as_mut() {
                note(k);
                if !atts.is_empty() { k.retain_draft(); }
            }
            compose::add_attachments(atts);
            if self.comp.quitting {
                if let Some(why) = &error_note { self.quit_refused(cx, why); }
                else if !uploading && self.composer.as_ref().is_some_and(|k| k.busy.is_none()) {
                    self.compose_save(cx, true);
                    self.quit_when_done(cx);
                }
            }
            return cx.request_redraw_all();
        }
        let Some(id) = self.dock.slots.iter().find(|s| s.comp.gen == g).map(|s| s.id) else { return };
        if let Some(why) = &error_note {
            if self.comp.quitting { self.quit_refused(cx, why); }
            else { self.status = why.clone().as_error(); }
        }
        if atts.is_empty() {
            if let Some(s) = self.dock.slot(id) {
                note(&mut s.comp);
                if !uploading && error_note.is_some() && s.save == Save::Unsaved && !s.comp.unresolved_clipboard_images() {
                    self.park_save(cx, id);
                }
            }
            self.quit_when_done(cx);
            return cx.request_redraw_all();
        }
        let Some(s) = self.dock.slot(id) else { return };
        s.land_attachments(atts);
        note(&mut s.comp);
        // a save on its way carries the old content: its answer sees the new key and saves again
        let busy = s.save.busy();
        self.rec_put_slot(id);
        if self.dock.rec_slots.contains(&id) { self.timers.arm(Timer::Autosave, cx.now()); }
        if !busy { self.park_save(cx, id); }
        cx.request_redraw_all();
    }

    // ---------------- account switch, sign-out ----------------

    pub(super) fn editor_change_pending(&self) -> bool { self.dock.editor_change.is_some() }

    pub(super) fn editor_write_pending(&self) -> bool {
        match self.dock.editor_change.as_ref().map(|pending| pending.editor) {
            Some(EditorKind::Contact) => self.contacts.page.as_ref().is_some_and(|page| page.busy.is_some()),
            Some(EditorKind::Calendar) => self.cal.page.as_ref().and_then(|page| page.editor.as_ref()).is_some_and(|editor| editor.busy),
            Some(EditorKind::Settings) => self.settings_account_wait(),
            None => false,
        }
    }

    /// An account change waits for Settings' writes after its Save: input waits too (the switch
    /// is made with this account's session). The question itself, or a leave waiting on a Save,
    /// takes input as usual.
    fn settings_account_wait(&self) -> bool {
        self.fm.settings_after == Some(super::folder_menu::AfterSave::Account) && self.fm.settings_writes > 0
    }

    /// Esc while an account change waits for Settings' writes: the change is called off (the
    /// writes go on). False when nothing waits.
    pub(super) fn cancel_settings_wait(&mut self) -> bool {
        if !self.settings_account_wait() { return false; }
        self.fm.settings_after = None;
        self.dock.editor_change = None;
        self.status = "Account change cancelled. Your settings are still being saved.".as_info();
        true
    }

    pub(super) fn guard_editor_change(&mut self, cx: &mut Cx<'_, Msg>, change: AccountChange) -> bool {
        match self.editor_change_prompt(change) {
            Ok(None) => return true,
            Ok(Some(ask)) => {
                self.menu = None;
                self.ask_open(ask);
            }
            Err(message) => self.status = message.as_warning(),
        }
        cx.request_redraw_all();
        false
    }

    fn editor_change_prompt(&mut self, change: AccountChange) -> Result<Option<Ask>, &'static str> {
        self.editor_change_next(change).map(Result::ok)
    }

    /// The question an account change asks first (the change then waits in `editor_change`),
    /// or the change itself, back, when nothing is asked about.
    fn editor_change_next(&mut self, change: AccountChange) -> Result<Result<Ask, AccountChange>, &'static str> {
        if matches!(&change, AccountChange::DuplicateEvent(..)) {
            let page = self.cal.page.as_ref();
            let editor = page.and_then(|p| p.editor.as_ref());
            if self.dock.editor_change.is_some() || page.is_some_and(|p| p.has_ask()) || editor.is_some_and(|e| e.busy) {
                return Err("Finish editing the event before duplicating it.");
            }
            if !editor.is_some_and(|e| e.has_unsaved_changes()) { return Ok(Err(change)); }
            self.dock.editor_change = Some(EditorChange { source: self.editor_change_source(), editor: EditorKind::Calendar, change });
            return Ok(Ok(Ask::SaveEditor(EditorKind::Calendar)));
        }
        self.settings_drop_foreign_drafts();
        self.settings_commit_typing();
        // signing out or removing the account ends its Settings writes' chance to be answered:
        // a write still on its way is let finish first (a refusal can then still be corrected)
        if matches!(change, AccountChange::Remove(..) | AccountChange::SignOut) && self.fm.settings_writes > 0 {
            return Err("Settings are still being saved. Try again when they are saved.");
        }
        let contact = self.contacts.page.as_mut().filter(|page| page.editing());
        let calendar = self.cal.page.as_ref();
        let scope = calendar.is_some_and(|page| page.has_scope_question());
        if (!scope && self.dock.editor_change.is_some())
            || contact.as_ref().is_some_and(|page| page.busy.is_some())
            || calendar.and_then(|page| page.editor.as_ref()).is_some_and(|editor| editor.busy)
            || calendar.is_some_and(|page| page.editor.is_some() && page.has_ask() && !scope)
        {
            return Err("Finish saving your changes before changing accounts.");
        }
        let editor = if scope {
            EditorKind::Calendar
        } else if contact.is_some_and(|page| page.has_unsaved_changes()) {
            EditorKind::Contact
        } else if calendar.and_then(|page| page.editor.as_ref()).is_some_and(|editor| editor.has_unsaved_changes()) {
            EditorKind::Calendar
        } else if let Some(form) = self.settings_page.as_ref().and_then(|page| page.discard_only_unsaved()) {
            // a changed password change, two-step form, encryption choice or New app password /
            // API key is never saved on the way: Discard / Keep editing first, one at a time (its
            // Discard asks again about what else is unsaved, `settings_discard_resume_account`)
            let epoch = self.settings_cache().lock().unwrap_or_else(|e| e.into_inner()).sec.epoch;
            self.dock.editor_change = Some(EditorChange { source: self.editor_change_source(), editor: EditorKind::Settings, change });
            return Ok(Ok(Ask::SettingsDiscard { key: String::new(), form, leave: None, epoch }));
        } else if self.settings_page.as_ref().is_some_and(|page| page.has_unsaved()) {
            // Settings' drafts are this account's: asked here, never applied to the next one
            EditorKind::Settings
        } else { return Ok(Err(change)); };
        self.dock.editor_change = Some(EditorChange { source: self.editor_change_source(), editor, change });
        Ok(Ok(if scope { Ask::DiscardCalendarScope } else { Ask::SaveEditor(editor) }))
    }

    /// Esc or Cancel on an editor with unsaved changes: Save, Discard or Cancel (the account-change question).
    pub(super) fn ask_close_editor(&mut self, cx: &mut Cx<'_, Msg>, editor: EditorKind) {
        if self.dock.editor_change.is_some() { return; }
        self.dock.editor_change = Some(EditorChange { source: self.editor_change_source(), editor, change: AccountChange::CloseEditor });
        self.ask_open(Ask::SaveEditor(editor));
        cx.request_redraw_all();
    }

    /// Whether the editor question is about closing the editor (not changing accounts).
    pub(super) fn editor_change_is_close(&self) -> bool {
        self.dock.editor_change.as_ref().is_some_and(|p| matches!(p.change, AccountChange::CloseEditor | AccountChange::DuplicateEvent(..)))
    }

    /// Only a successful write resumes the pending copy. Keep its input through the reload.
    pub(super) fn capture_duplicate_save(&mut self, out: &crate::ui::calendar_editor::Out) {
        if let Some(EditorChange { change: AccountChange::DuplicateEvent(id, source), .. }) = self.dock.editor_change.as_mut() {
            if out.id.as_ref() == Some(id) { *source = Some(Box::new(out.clone())); }
        }
    }

    fn editor_change_source(&self) -> String {
        match &self.session {
            Session::Live { client } => client.state_key(),
            _ => self.rec_account(),
        }
    }

    pub(super) fn answer_editor_change(&mut self, cx: &mut Cx<'_, Msg>, editor: EditorKind, choice: crate::ui::confirm::SaveChoice) {
        use crate::ui::confirm::SaveChoice;
        if editor == EditorKind::Settings && self.fm.settings_leave.is_some() { return self.answer_settings_leave(cx, choice); }
        let Some(pending) = self.dock.editor_change.take() else { return };
        if pending.editor != editor || pending.source != self.editor_change_source() { return; }
        if editor == EditorKind::Settings {
            match choice {
                // keep editing, as after leaving's question: the switcher had the keyboard
                SaveChoice::Cancel => self.settings_keep_editing(),
                SaveChoice::Discard => { self.drop_settings_drafts(); self.resume_editor_change(cx, pending.change); }
                SaveChoice::Save => match self.settings_save_unsaved(cx) {
                    Some(true) => self.resume_editor_change(cx, pending.change),
                    Some(false) => {}
                    // the switch waits for the writes, made with this account's session
                    None => {
                        self.dock.editor_change = Some(pending);
                        self.fm.settings_after = Some(super::folder_menu::AfterSave::Account);
                    }
                },
            }
            cx.request_redraw_all();
            return;
        }
        match choice {
            SaveChoice::Cancel => {}
            SaveChoice::Discard => {
                match editor {
                    EditorKind::Settings => {}
                    EditorKind::Contact => self.contacts_close_editor(),
                    EditorKind::Calendar => if let Some(page) = self.cal.page.as_mut() { page.cancel_ask(); page.editor = None; },
                }
                self.resume_editor_change(cx, pending.change);
            }
            SaveChoice::Save => match editor {
                EditorKind::Settings => {}
                EditorKind::Contact => {
                    let Some(act) = self.contacts.page.as_mut().map(|page| page.save()) else { return };
                    if matches!(act, crate::ui::contacts_page::Act::Save(_)) { self.dock.editor_change = Some(pending); }
                    self.go_view(cx, RailItem::Contacts);
                    self.contacts_act(cx, act);
                }
                EditorKind::Calendar => {
                    let Some(page) = self.cal.page.as_mut() else { return };
                    let act = page.press_save();
                    if matches!(act, crate::ui::calendar_page::Act::Save(_)) || page.has_ask() { self.dock.editor_change = Some(pending); }
                    self.go_view(cx, RailItem::Calendar);
                    self.cal_act(cx, act);
                }
            },
        }
        cx.request_redraw_all();
    }

    /// The account change's discard question (`Ask::SettingsDiscard` with no press and no
    /// leave) was answered Keep editing, or the account changed meanwhile: the change is called off.
    pub(super) fn settings_discard_drop_account(&mut self) {
        if self.dock.editor_change.as_ref().is_some_and(|p| p.editor == EditorKind::Settings) { self.dock.editor_change = None; }
    }

    /// The account change's discard question was answered Discard: the change goes on, asking
    /// first about what else is unsaved (another such form, the Save / Discard / Cancel question).
    pub(super) fn settings_discard_resume_account(&mut self, cx: &mut Cx<'_, Msg>) {
        if let Some(change) = self.settings_discard_account_next() { self.resume_editor_change(cx, change); }
    }

    /// [`settings_discard_resume_account`](Self::settings_discard_resume_account) without the
    /// window: the next question opened (the change waits on it), or the change to make now.
    fn settings_discard_account_next(&mut self) -> Option<AccountChange> {
        let pending = self.dock.editor_change.take()?;
        if pending.editor != EditorKind::Settings || pending.source != self.editor_change_source() { return None; }
        match self.editor_change_next(pending.change) {
            Ok(Err(change)) => Some(change),
            Ok(Ok(ask)) => {
                self.menu = None;
                self.ask_open(ask);
                None
            }
            Err(message) => {
                self.status = message.as_warning();
                None
            }
        }
    }

    pub(super) fn editor_save_done(&mut self, cx: &mut Cx<'_, Msg>, editor: EditorKind, saved: bool) {
        if self.dock.editor_change.as_ref().is_none_or(|pending| pending.editor != editor) { return; }
        if let Some(pending) = self.dock.editor_change.take().filter(|pending| saved && pending.source == self.editor_change_source()) {
            self.resume_editor_change(cx, pending.change);
        }
    }

    fn resume_editor_change(&mut self, cx: &mut Cx<'_, Msg>, change: AccountChange) {
        match change {
            AccountChange::Switch { login, message, settings_tab } => {
                if let Some(index) = self.accounts.iter().position(|row| row.login.key == login) {
                    self.switch_account_to(cx, index, message, settings_tab);
                } else { self.status = "That account is no longer available.".as_warning(); }
            }
            AccountChange::Add => self.add_account(cx),
            AccountChange::Repair(account, back) => self.repair_account_for(cx, &account, back),
            AccountChange::SignOut => self.sign_out(cx),
            AccountChange::Remove(login, sign_out) => self.remove_login_asked(cx, &login, sign_out),
            AccountChange::CloseEditor => {}
            AccountChange::DuplicateEvent(id, saved) => self.cal_duplicate(&id, saved.as_deref()),
        }
    }

    /// Every route that can leave or remove an account must let its drafts finish saving first.
    pub(super) fn prepare_account_change(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        if self.switching || self.signing_out {
            self.status = "Still changing accounts. Wait for it to finish.".as_warning();
        } else if self.composer.is_some() {
            self.status = if !self.write_open_composer_recovery() {
                crate::recovery::WRITE_FAILED.as_error()
            } else { "Send or close the message you are writing first.".as_warning() };
        } else {
            return !self.switch_blocked(cx);
        }
        cx.request_redraw_all();
        false
    }

    /// Flush the body and persist unsaved text under the outgoing login before leaving it.
    pub(super) fn write_open_composer_recovery(&mut self) -> bool {
        let Some(composer) = self.composer.as_mut() else { return true };
        composer.sync_body();
        let fields = composer.saved_form();
        self.recovery_tick(compose::content_key(&fields), &fields);
        self.composer.as_ref().is_none_or(|composer| !composer.recovery_failed)
    }

    /// An account switch or sign-out while parked drafts are not on the server: failed ones are
    /// saved again, and it waits. True when it must wait (the status says why).
    pub(super) fn switch_blocked(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        if self.dock.unsaved() == 0 { return false; }
        let failed: Vec<u64> = self.dock.slots.iter().filter(|s| matches!(s.save, Save::Failed(_) | Save::Unsaved)).map(|s| s.id).collect();
        for id in &failed { self.park_save(cx, *id); }
        // offline, the retry fails at once: the user settles it from the chip
        let again = self.dock.slots.iter().any(|s| matches!(s.save, Save::Failed(_) | Save::NeedsOpening));
        self.dock.switch_wait = !failed.is_empty() && !again;
        self.status = if again { parked::switch_note(true).as_warning() }
            else if failed.is_empty() { parked::switch_note(false).as_warning() }
            else { "Saving the drafts first\u{2026} try again in a moment.".as_info() };
        if self.dock.unsaved() == 0 { self.dock.switch_wait = false; self.status = "Drafts saved: you can switch accounts or sign out now.".into(); }
        cx.request_redraw_all();
        true
    }

    // ---------------- draft recovery ----------------

    /// The login the recovery store files drafts under.
    pub(super) fn rec_account(&self) -> String {
        match &self.session {
            Session::Live { client, .. } => client.login.as_ref().map(|row| row.key.clone()).unwrap_or_default(),
            Session::Demo { account } => self.demo_login(*account),
            _ => String::new(),
        }
    }

    /// Writes parked draft `id` to the recovery store.
    fn rec_put_slot(&mut self, id: u64) {
        let account = self.rec_account();
        let Some(s) = self.dock.slot(id).filter(|s| s.save != Save::Saved) else {
            self.dock.rec_slots.remove(&id);
            return;
        };
        if s.comp.recovery.is_empty() { s.comp.recovery = crate::recovery::new_id(); }
        s.comp.recovery_failed = crate::recovery::put(s.recovery_entry(&account)).is_err();
        if !s.comp.recovery_failed { self.dock.rec_slots.remove(&id); }
        else { self.dock.rec_slots.insert(id); }
    }

    pub(super) fn recovery_slots_tick(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.dock.rec_slots.is_empty() { return; }
        for id in self.dock.rec_slots.iter().copied().collect::<Vec<_>>() { self.rec_put_slot(id); }
        if !self.dock.rec_slots.is_empty() { self.status = crate::recovery::WRITE_FAILED.as_error(); }
        else if self.status == crate::recovery::WRITE_FAILED { self.status.clear(); }
        cx.request_redraw_all();
    }

    pub(super) fn recovery_slots_pending(&self) -> bool { !self.dock.rec_slots.is_empty() }

    fn rec_remove_slot(&mut self, id: u64) {
        self.dock.rec_slots.remove(&id);
        if let Some(s) = self.dock.slot(id) {
            if let Some(draft) = s.state.draft_id() {
                let _ = crate::recovery::confirm_saved(&s.comp.recovery, draft);
            }
        }
    }

    /// The autosave tick with the open composer's content `key`: while the server lacks it, the
    /// recovery store holds it (written when it changed); once the server has it, it goes.
    pub(super) fn recovery_tick(&mut self, key: u64, f: &compose::Fields) {
        let Some(k) = self.composer.as_ref() else { return };
        if !k.should_keep_draft(compose::snapshot().draft_id().is_some(), self.dock.uploading(k.gen) > 0) { return; }
        let retry = k.recovery_failed;
        let local_images = k.unresolved_clipboard_images();
        if crate::autosave::is_saved(key) && !retry && !local_images {
            if let Some(draft) = compose::snapshot().draft_id() { self.recovery_saved(key, draft); }
            return;
        }
        if !retry && key == self.dock.rec_key && self.dock.rec_written.is_some() { return; }
        self.rec_put_open(key, f);
    }

    fn rec_put_open(&mut self, key: u64, f: &compose::Fields) {
        let account = self.rec_account();
        let Some(k) = self.composer.as_mut() else { return };
        if k.busy == Some("Sending\u{2026}") { return; }
        if k.recovery.is_empty() { k.recovery = crate::recovery::new_id(); }
        let o = compose::outgoing(f);
        let mut entry = crate::recovery::Entry::from_outgoing(&k.recovery, &account, &k.title, &k.of, k.from_index, &o);
        entry.source_row_id = k.source_row_id.clone();
        k.keep_local_images(&mut entry);
        k.recovery_failed = crate::recovery::put(entry).is_err();
        if !k.recovery_failed {
            self.dock.rec_written = Some(k.recovery.clone());
            self.dock.rec_key = key;
        }
    }

    /// A save of the open composer landed with content `key`: when that is what the recovery
    /// store holds for it, its entry goes.
    pub(super) fn recovery_saved(&mut self, key: u64, draft: &str) -> bool {
        if parked::recovery_settled(key, self.dock.rec_key, self.dock.rec_written.is_some()) {
            if self.dock.rec_written.as_deref().is_some_and(|id| crate::recovery::confirm_saved(id, draft).is_err()) {
                return false;
            }
            self.dock.rec_written = None;
            self.dock.rec_key = 0;
        }
        true
    }

    /// The automation channel's view of the open composer's recovery entry: (id, content key).
    pub(super) fn dock_rec_debug(&self) -> (Option<String>, String) { (self.dock.rec_written.clone(), format!("{:x}", self.dock.rec_key)) }

    /// The composer went (sent, discarded, or saved and closed): its recovery entry goes.
    pub(super) fn recovery_done(&mut self, id: &str, account: Option<&str>) {
        if crate::recovery::remove_checked(id).is_ok() {
            if let Session::Live { client, .. } = &self.session {
                let client = client.in_account(account);
                client.acknowledge_mail_operation("draft", id);
                client.acknowledge_mail_operation("send", id);
            }
        }
        if self.dock.rec_written.as_deref() == Some(id) { self.dock.rec_written = None; }
        self.dock.rec_key = 0;
    }

    /// A session began for an account: what the last run left unsaved for it is offered.
    pub(super) fn recovery_offer(&mut self, cx: &mut Cx<'_, Msg>) {
        let mut live: Vec<String> = self.dock.slots.iter().map(|s| s.comp.recovery.clone()).collect();
        if let Some(k) = self.composer.as_ref() { live.push(k.recovery.clone()); }
        if let Session::Live { client } = &self.session {
            let client = client.clone();
            std::thread::spawn(move || {
                let (removed, targets) = crate::recovery::removed().unwrap_or_default();
                let verified = client.login.as_ref().is_some_and(|login| login.verified_descriptor()
                    && targets.iter().any(|row| row.key == login.key && row.descriptor_eq(login)));
                let entries = if verified { crate::recovery::left_for(client.login_key(), &live) } else { Vec::new() };
                post::hop(move |sh, cx| {
                    if sh.is_live(&client) { sh.show_recovery_offer(cx, entries, !removed.is_empty()); }
                });
            });
        } else if matches!(self.session, Session::Demo { .. }) {
            let removed = crate::recovery::removed().is_ok_and(|(drafts, _)| !drafts.is_empty());
            self.show_recovery_offer(cx, crate::recovery::left_for(&self.rec_account(), &live), removed);
        } else {
            self.show_recovery_offer(cx, Vec::new(), false);
        }
    }

    fn show_recovery_offer(&mut self, cx: &mut Cx<'_, Msg>, mut entries: Vec<crate::recovery::Entry>, removed: bool) {
        entries.retain(|entry| !self.dock.slots.iter().any(|slot| slot.comp.recovery == entry.id)
            && !self.composer.as_ref().is_some_and(|composer| composer.recovery == entry.id));
        self.dock.removed_recovery = removed;
        self.dock.recovered = entries;
        if !self.dock.recovered.is_empty() && self.status.is_empty() {
            let n = self.dock.recovered.len();
            self.status = if n == 1 { "A draft that was not saved last time was recovered.".as_info() } else { format!("{n} drafts that were not saved last time were recovered.").as_info() };
        }
        cx.request_redraw_all();
    }

    /// Restore: each recovered draft becomes a parked one (a chip) and is saved to the server.
    fn recovery_restore(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.draft_open_blocked(cx) { return; }
        if let Session::Live { client, .. } = &self.session {
            let client = client.clone();
            std::thread::spawn(move || {
                let verified = client.login.as_ref().is_some_and(crate::oauth::can_restore_drafts);
                post::hop(move |sh, cx| {
                    if !sh.is_live(&client) || sh.account_transition_active() { return; }
                    if !verified || sh.dock.recovered.iter().any(|entry| entry.account != client.login_key()) {
                        sh.status = "The saved sign-in could not be verified. The drafts were kept.".as_warning();
                        cx.request_redraw_all();
                    } else if !sh.draft_open_blocked(cx) {
                        sh.recovery_restore_verified(cx);
                    }
                });
            });
        } else if matches!(self.session, Session::Demo { .. }) { self.recovery_restore_verified(cx); }
    }

    fn recovery_restore_verified(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.dock.recovered.is_empty() { return; }
        let (ids, kept_original) = self.recover_slots();
        for &id in &ids { self.park_save(cx, id); }
        self.status = if self.dock.slots.iter().any(|s| ids.contains(&s.id) && s.save == Save::NeedsOpening) {
            "Open the recovered draft to finish uploading its images."
        } else if self.dock.slots.iter().any(|s| ids.contains(&s.id) && s.comp.unresolved_clipboard_images()) {
            "Open the recovered draft to retry its inline images."
        } else if kept_original {
            "Recovered copies are being saved to Drafts. The original drafts were kept."
        } else {
            "Recovered drafts restored: they are being saved to Drafts."
        }.into();
        cx.request_redraw_all();
    }

    /// Protect every recovered slot before the caller can start any of their saves.
    fn recover_slots(&mut self) -> (Vec<u64>, bool) {
        let entries = std::mem::take(&mut self.dock.recovered);
        // the open composer's own state is put aside while the slots are built, and given back
        let (cur, cur_doc) = (compose::snapshot(), crate::rte::doc());
        let mut ids = vec![];
        let mut kept_original = false;
        for e in entries {
            let _mode = compose::RichEditorScope::for_mode(e.rich_origin);
            let (doc, quoted_inline, complete) = e.document();
            kept_original |= (!complete || e.reassigned) && e.draft_id.is_some();
            let out = e.to_outgoing();
            compose::set_recovered(compose::Recovered {
                in_reply_to: e.in_reply_to.clone(), references: e.references.clone(), answering: out.answering.clone(),
                forwarding: e.forwarding, attachments: out.attachments.clone(),
                draft_id: out.replaces_draft.clone(), draft_account: out.mail_account.clone(), quoted_inline,
            });
            compose::assistant_origins(out.assistant_origins.clone());
            compose::set_recovery_mode(e.rich_origin);
            if e.rich_origin { compose::restore_inline_attachment_rows(&out.forward_cid_attachments); }
            compose::restore_sub_address(e.sub_address.clone());
            compose::commit_rich_document(doc);
            let o = compose::Opening { to: e.to.clone(), cc: e.cc.clone(), bcc: e.bcc.clone(), subject: e.subject.clone(), ..Default::default() };
            let mut comp = Composer::new(&e.title, &e.of, &o);
            comp.source_row_id = e.source_row_id.clone();
            comp.retain_draft();
            comp.restore_local_image_failures(&e);
            comp.recovery = e.id.clone();
            comp.priority = e.priority;
            comp.read_receipt = e.read_receipt;
            comp.request_dsn = e.request_dsn;
            comp.recovered_html = e.html.is_some();
            comp.recovered_keywords.clone_from(&e.keywords);
            comp.classification = e.classification;
            comp.from_index = e.from_index;
            comp.from_override = e.from_override.clone();
            // the identity is found again by its address when the list is read (not its place)
            comp.from_chosen = !e.from.is_empty();
            comp.from_addr = e.from.clone();
            comp.from_id = out.identity_id.clone().unwrap_or_default();
            // the answered message's attachments were not copied: Send still asks
            comp.missing.clone_from(&out.missing_attachments);
            comp.missing_files.clone_from(&out.missing_files);
            // a list read earlier this session (a composer opened before): its place in it now
            if !compose::from_list().is_empty() { super::composing::keep_chosen_from(&mut comp, 0); }
            // a generation no composer has (only uploads look slots up by it)
            comp.gen = u64::MAX - self.dock.seq;
            comp.body_dirty = true;
            comp.sync_body();
            let key = compose::content_key(&comp.saved_form());
            self.dock.seq += 1;
            let id = self.dock.seq;
            self.dock.slots.push(Slot { id, comp, state: compose::snapshot(), doc: crate::rte::doc(), key, out, save: Save::Unsaved, then: Then::Stay, reply: None });
            ids.push(id);
        }
        compose::restore(cur);
        crate::rte::set_doc(cur_doc);
        self.refresh_protected_drafts();
        (ids, kept_original)
    }

    /// Discard: the recovered drafts are dropped for good.
    pub(super) fn recovery_discard(&mut self, cx: &mut Cx<'_, Msg>, ids: &[String]) {
        self.dock.recovered.retain(|e| {
            if !ids.contains(&e.id) { return true; }
            crate::recovery::remove(&e.id);
            false
        });
        self.status = "Recovered drafts discarded.".into();
        cx.request_redraw_all();
    }

    /// The chip's close button: it goes once the server holds the draft (it stays in Drafts).
    fn dock_close(&mut self, cx: &mut Cx<'_, Msg>, id: u64) {
        if self.dock.slots.iter().any(|s| s.id == id && self.dock.uploading(s.comp.gen) > 0) {
            self.status = "Wait for the attachments to finish uploading.".as_info();
            return cx.request_redraw_all();
        }
        let Some(s) = self.dock.slot(id) else { return };
        match parked::on_close(&s.save, &mut s.then) {
            Step::Now => { self.rec_remove_slot(id); self.dock.slots.retain(|s| s.id != id); self.refresh_protected_drafts(); self.status = "Draft saved.".into(); }
            Step::Later => {}
            Step::SaveFirst => self.park_save(cx, id),
        }
        cx.request_redraw_all();
    }

    /// The parked draft whose server draft is `draft` (a draft opened from Drafts that is
    /// already parked comes back from its slot instead of a second composer on it).
    pub(super) fn parked_with_draft(&self, draft: &str, account: Option<&str>) -> Option<u64> {
        self.dock.slots.iter().find(|s| (s.state.draft_id() == Some(draft) || s.state.assistant_replaces() == Some(draft))
            && self.same_draft_account(s.state.draft_account(), account)).map(|s| s.id)
    }

    pub(super) fn parked_draft_message(&self, message: &Value) -> Option<u64> {
        self.parked_with_draft(message["id"].as_str()?, message["__draftAccount"].as_str())
    }

    pub(super) fn parked_rich_draft(&self, message: &Value) -> Option<u64> {
        let id = self.parked_draft_message(message)?;
        self.dock.slots.iter().any(|s| s.id == id && s.out.rich_compose == Some(true)).then_some(id)
    }

    /// Quitting: every parked draft the server lacks is saved (true when any must be waited for).
    pub(super) fn park_quit(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        let ids: Vec<u64> = self.dock.slots.iter().filter(|s| matches!(s.save, Save::Unsaved | Save::Failed(_))).map(|s| s.id).collect();
        for id in ids {
            if !self.comp.quitting { break; }
            self.park_save(cx, id);
        }
        self.dock.unsaved() > 0
    }

    /// Confirm fresh recovery copies of content the server does not yet hold.
    pub(super) fn persist_quit_drafts(&mut self) -> bool {
        let open = self.composer.as_mut().and_then(|k| {
            if !k.should_keep_draft(compose::snapshot().draft_id().is_some(), self.dock.uploading(k.gen) > 0) { return None; }
            k.sync_body();
            let fields = k.saved_form();
            let key = compose::content_key(&fields);
            (!crate::autosave::is_saved(key) || k.unresolved_clipboard_images()).then_some((key, fields))
        });
        if let Some((key, fields)) = open { self.rec_put_open(key, &fields); }
        let ids: Vec<_> = self.dock.slots.iter().filter(|s| s.save != Save::Saved).map(|s| s.id).collect();
        for id in ids { self.rec_put_slot(id); }
        self.dock.rec_slots.is_empty() && self.composer.as_ref().is_none_or(|k| !k.recovery_failed)
    }

    pub(super) fn discard_parked_draft(&mut self, id: u64) -> bool {
        let Some(i) = self.dock.slots.iter().position(|s| s.id == id && !s.save.busy()) else { return false };
        let slot = self.dock.slots.remove(i);
        self.dock.rec_slots.remove(&id);
        self.recovery_done(&slot.comp.recovery, slot.state.draft_account());
        if let Some(draft) = slot.state.draft_id() { self.destroy_draft(draft.to_owned(), slot.state.draft_account(), true); }
        self.refresh_protected_drafts();
        true
    }

    // ---------------- the dock on screen ----------------

    /// The pointer and presses over the dock. True when the event was the dock's.
    pub(super) fn dock_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if !self.dock_shown() { return false; }
        let at = |d: &Dock, x: f32, y: f32| d.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h);
        let area = self.dock_rect(&self.frame(cx));
        match event {
            Event::PointerMove { x, y } => {
                let h = at(&self.dock, *x, *y);
                if h != self.dock.hover { self.dock.hover = h; cx.request_redraw(area); }
                if area.contains(*x, *y) {
                    // nothing of the panes above stays lit while the pointer is on the dock
                    let old = self.hover.take();
                    self.redraw_targets(cx, old, None);
                    cx.set_cursor(Cursor::Default);
                    return true;
                }
                false
            }
            Event::Press { x, y, button: Button::Left, .. } if area.contains(*x, *y) => {
                self.dock.pressed = at(&self.dock, *x, *y);
                cx.request_redraw(area);
                true
            }
            Event::Release { x, y, button: Button::Left } => {
                let Some(p) = self.dock.pressed.take() else { return false };
                if at(&self.dock, *x, *y) == Some(p) {
                    match p {
                        DockHit::Chip(id) => self.resume(cx, id),
                        DockHit::Close(id) => self.dock_close(cx, id),
                        DockHit::PopoutChip => self.raise_popout_window(cx),
                        DockHit::PopoutClose => self.composer_act(cx, crate::ui::composer::Part::Close),
                        DockHit::PopoutPutBack => self.put_back_composer(cx),
                        DockHit::Restore => self.recovery_restore(cx),
                        DockHit::Removed => self.manage_accounts(cx),
                        DockHit::Discard => self.ask_open(super::folder_menu::Ask::Recovered(
                            self.dock.recovered.iter().map(|e| e.id.clone()).collect())),
                    }
                }
                cx.request_redraw_all();
                true
            }
            Event::PointerLeave => { if self.dock.hover.take().is_some() { cx.request_redraw(area); } false }
            _ => false,
        }
    }

    /// The tip of the chip or close button under the pointer.
    pub(super) fn dock_tip_at(&self, x: f32, y: f32) -> Option<mdshared_ui::tooltip::Over<String>> {
        if !self.dock_shown() { return None; }
        let (h, r) = self.dock.hits.iter().rev().find(|(_, r)| r.contains(x, y))?;
        let (key, text) = match h {
            DockHit::Chip(id) => {
                let s = self.dock.slots.iter().find(|s| s.id == *id)?;
                let what = match &s.save { Save::Failed(e) => format!("Not saved ({e}): click to go on writing"), _ => "Go on writing".into() };
                let what = if s.comp.note.starts_with("Not attached:") { format!("{} · {what}", s.comp.note) } else { what };
                (format!("dock:{id}"), what)
            }
            DockHit::Close(id) => (format!("dockx:{id}"), "Close (it stays in Drafts)".into()),
            DockHit::PopoutChip => ("dock:popout".into(), "Bring the window with the draft to the front".into()),
            DockHit::PopoutClose => ("dockx:popout".into(), "Close that window (the draft is kept)".into()),
            DockHit::PopoutPutBack => {
                let inline = self.composer.as_ref().is_some_and(|c| c.inline.is_some());
                ("dock:putback".into(), compose_win::put_back_tip(inline, false))
            }
            DockHit::Removed => ("dock-removed".into(), "Recover drafts from removed accounts".into()),
            DockHit::Restore => ("dock-restore".into(), "Put them back as drafts and save them".into()),
            DockHit::Discard => ("dock-discard".into(), "Drop them for good".into()),
        };
        Some(mdshared_ui::tooltip::Over { key, text, anchor: *r })
    }

    /// Draws the dock: a chip per parked draft (an icon, its subject, a note while it is not
    /// saved, a close button), from the left; what does not fit says "+N".
    pub(super) fn draw_dock(&mut self, p: &mut Painter, area: Rect) {
        let pal = self.col.pal;
        let m = self.m;
        p.fill(area, pal.page);
        p.fill(Rect::new(area.x, area.y, area.w, p.px()), pal.line);
        self.dock.hits.clear();
        let mut x = area.x + 12.0;
        let cy = area.cy();
        // drafts the last run left unsaved: what they are, Restore, Discard
        if !self.dock.recovered.is_empty() {
            let n = self.dock.recovered.len();
            let what = if n == 1 { "1 unsaved draft recovered".to_string() } else { format!("{n} unsaved drafts recovered") };
            p.icon(icons::EDIT, 14.0, x + 7.0, cy, pal.accent);
            x += 22.0;
            let tw = p.text(Face::Semibold, m.text, x, cy, &what, pal.text, 260.0);
            x += tw + 10.0;
            for (hit, label, kind) in [(DockHit::Restore, "Restore", button::Kind::Primary), (DockHit::Discard, "Discard", button::Kind::Secondary)] {
                let bw = button::width(p, label, kind);
                let r = Rect::new(x, cy - 14.0, bw, 28.0);
                let look = button::Look { hovered: self.dock.hover == Some(hit), pressed: self.dock.pressed == Some(hit), ..Default::default() };
                button::draw(p, &pal, r, label, kind, look);
                self.dock.hits.push((hit, r));
                x = r.right() + 8.0;
            }
            if !self.dock.slots.is_empty() {
                p.fill(Rect::new(x + 4.0, cy - 10.0, 1.0, 20.0), pal.line);
                x += 16.0;
            }
        }
        if self.dock.removed_recovery {
            let label = "Recover drafts";
            let kind = button::Kind::Secondary;
            let r = Rect::new(x, cy - 14.0, button::width(p, label, kind), 28.0);
            let look = button::Look { hovered: self.dock.hover == Some(DockHit::Removed),
                pressed: self.dock.pressed == Some(DockHit::Removed), ..Default::default() };
            button::draw(p, &pal, r, label, kind, look);
            self.dock.hits.push((DockHit::Removed, r));
            x = r.right() + 8.0;
        }
        if self.composer_popped_out() {
            if let Some(c) = self.composer.as_ref() {
                let label = parked::chip_label(&c.text(composer::Fld::Subject), &c.title);
                let (note_str, note_err) = compose_win::popout_chip_note(c, self.dock.uploading(c.gen));
                let put_back_label = "Put back";
                let pb_w = (p.measure(Face::Ui, m.text_small, put_back_label).ceil() + 20.0).max(60.0);
                let hint = "Open in its own window";
                let hint_w = p.measure(Face::Ui, m.text_small, hint).ceil();
                let avail = (area.right() - 12.0 - x).max(0.0);
                let lw = p.measure(Face::Ui, m.text, &label);
                let note_max = if note_err { 120.0 } else { 220.0 };
                let nw = if note_str.is_empty() { 0.0 } else { p.measure(Face::Ui, m.text_small, &note_str).ceil().min(note_max) + 9.0 };
                let natural_chip_w = (12.0 + 16.0 + 8.0 + lw + nw + 4.0 + CHIP_X + 4.0).min(360.0);
                let show_hint = avail >= natural_chip_w + 10.0 + hint_w + 10.0 + pb_w;
                let reserved = 10.0 + pb_w + if show_hint { 10.0 + hint_w } else { 0.0 };
                let chip_w = natural_chip_w.min((avail - reserved).max(100.0)).min((avail - pb_w - 8.0).max(0.0));
                if chip_w >= 64.0 {
                    let chip = Rect::new(x, cy - CHIP_H / 2.0, chip_w, CHIP_H);
                    let hot = self.dock.hover == Some(DockHit::PopoutChip);
                    let fill = if hot { pal.hover } else { mix(pal.page, pal.text, 0.05) };
                    p.frame(chip, CHIP_H / 2.0, fill, pal.line);
                    let glyph = composer::title_glyph(&c.title, &c.of);
                    p.icon(glyph, 14.0, chip.x + 12.0 + 7.0, cy, pal.muted);
                    let tx = chip.x + 12.0 + 16.0 + 8.0;
                    let show_note = !note_str.is_empty() && chip.right() - CHIP_X - 8.0 - tx >= nw + 24.0;
                    let used_nw = if show_note { nw } else { 0.0 };
                    let room = (chip.right() - CHIP_X - 8.0 - used_nw - tx).max(0.0);
                    p.text(Face::Ui, m.text, tx, cy, &label, pal.text, room);
                    if show_note {
                        let ink = if note_err { tk::danger_ink(&pal) } else { pal.muted };
                        p.text(Face::Ui, m.text_small, tx + room + 8.0, cy, &note_str, ink, used_nw - 8.0);
                    }
                    let xr = Rect::new(chip.right() - CHIP_X - 4.0, cy - CHIP_X / 2.0, CHIP_X, CHIP_X);
                    if self.dock.hover == Some(DockHit::PopoutClose) { p.rbox(xr, CHIP_X / 2.0, mix(pal.hover, pal.text, 0.08)); }
                    p.icon(icons::CROSS, 10.0, xr.cx(), xr.cy(), pal.muted);
                    self.dock.hits.push((DockHit::PopoutChip, chip));
                    self.dock.hits.push((DockHit::PopoutClose, xr));
                    x = chip.right() + 10.0;
                }
                if show_hint {
                    p.text(Face::Ui, m.text_small, x, cy, hint, pal.muted, hint_w + 2.0);
                    x += hint_w + 10.0;
                }
                let pbr = Rect::new(x, cy - CHIP_H / 2.0, pb_w.min((area.right() - 12.0 - x).max(0.0)), CHIP_H);
                if pbr.w >= 32.0 {
                    let look = button::Look {
                        hovered: self.dock.hover == Some(DockHit::PopoutPutBack),
                        pressed: self.dock.pressed == Some(DockHit::PopoutPutBack) && self.dock.hover == Some(DockHit::PopoutPutBack),
                        disabled: c.busy.is_some(),
                        ..Default::default()
                    };
                    button::draw(p, &pal, pbr, "", button::Kind::Subtle, look);
                    let ink = if c.busy.is_some() { pal.faint } else { pal.text };
                    p.text_center(Face::Ui, m.text_small, pbr, put_back_label, ink);
                    self.dock.hits.push((DockHit::PopoutPutBack, pbr));
                    x = pbr.right() + 8.0;
                }
                if !self.dock.slots.is_empty() && x + 16.0 < area.right() - 12.0 {
                    p.fill(Rect::new(x + 2.0, cy - 10.0, 1.0, 20.0), pal.line);
                    x += 12.0;
                }
            }
        }
        let n = self.dock.slots.len();
        for (i, s) in self.dock.slots.iter().enumerate() {
            let label = parked::chip_label(&s.comp.text(composer::Fld::Subject), &s.comp.title);
            let attach_error = s.comp.note.starts_with("Not attached:");
            let note = if self.dock.uploading(s.comp.gen) > 0 { Some("Uploading…") }
                else if attach_error { Some(s.comp.note.as_str()) } else { parked::chip_note(&s.save) };
            let lw = p.measure(Face::Ui, m.text, &label);
            let nw = note.map(|t| p.measure(Face::Ui, m.text_small, t).min(CHIP_MAX * 0.53) + 8.0).unwrap_or(0.0);
            let w = (12.0 + 16.0 + 8.0 + lw + nw + 4.0 + CHIP_X + 4.0).min(CHIP_MAX);
            let left = n - i - 1;
            // room for this chip and, when more follow, the "+N" after it
            let more_w = if left > 0 { 40.0 } else { 0.0 };
            if x + w + more_w > area.right() - 12.0 && i > 0 {
                let t = format!("+{}", n - i);
                p.text(Face::Semibold, m.text_small, x + 4.0, cy, &t, pal.muted, 40.0);
                break;
            }
            let chip = Rect::new(x, cy - CHIP_H / 2.0, w, CHIP_H);
            let hot = self.dock.hover == Some(DockHit::Chip(s.id));
            let fill = if hot { pal.hover } else { mix(pal.page, pal.text, 0.05) };
            p.frame(chip, CHIP_H / 2.0, fill, pal.line);
            let glyph = if s.comp.of.is_empty() { icons::EDIT } else { icons::REPLY };
            p.icon(glyph, 14.0, chip.x + 12.0 + 7.0, cy, pal.muted);
            let tx = chip.x + 12.0 + 16.0 + 8.0;
            let room = (chip.right() - CHIP_X - 8.0 - nw - tx).max(0.0);
            let drawn = p.text(Face::Ui, m.text, tx, cy, &label, pal.text, room);
            if let Some(t) = note {
                let ink = if attach_error || matches!(s.save, Save::Failed(_)) { pal.danger } else { pal.muted };
                p.text(Face::Ui, m.text_small, tx + drawn + 8.0, cy, t, ink, nw);
            }
            let xr = Rect::new(chip.right() - CHIP_X - 4.0, cy - CHIP_X / 2.0, CHIP_X, CHIP_X);
            if self.dock.hover == Some(DockHit::Close(s.id)) { p.rbox(xr, CHIP_X / 2.0, mix(pal.hover, pal.text, 0.08)); }
            p.icon(icons::CROSS, 10.0, xr.cx(), xr.cy(), pal.muted);
            self.dock.hits.push((DockHit::Chip(s.id), chip));
            self.dock.hits.push((DockHit::Close(s.id), xr));
            x = chip.right() + 8.0;
        }
    }

    /// Where the toasts go: centred over the pane the user is looking at (the reading pane in the
    /// mail view, the content elsewhere), and above the composer's footer (Send, Attach, the bin)
    /// and the dock, so a toast never covers the button it may be talking about.
    pub(super) fn toast_page(&self, f: &Frame, w: f32, h: f32) -> Rect {
        if self.signed_out() { return Rect::new(0.0, 0.0, w, h); }
        let mail = self.view == RailItem::Mail && self.has_folders();
        let pane = if !mail { f.content }
            else if self.composer_in_main() { if self.composer.as_ref().is_some_and(|k| k.inline.is_some()) { f.reader } else { f.content } }
            else if self.reader_shown() && !self.list_only() { f.reader } else { f.content };
        let dock = self.dock_shown().then(|| self.dock_rect(f).y);
        let footer = if mail && self.composer_in_main() { self.composer_footer_top() } else { None };
        Rect::new(pane.x, 0.0, pane.w, toast_bottom(h, dock, footer, f.content.y + 80.0))
    }

    /// The top of the open composer's footer row (Send and its neighbours), as last drawn.
    pub(super) fn composer_footer_top(&self) -> Option<f32> {
        if !self.composer_in_main() { return None; }
        let k = self.composer.as_ref()?;
        k.rect(composer::Part::Send).map(|_| k.footer_top)
    }
}

/// The foot of the toasts' page in a window `h` high: above the dock's top and the composer
/// footer's (4 px clear of it), never above `least` (a toast always has a place).
fn toast_bottom(h: f32, dock_top: Option<f32>, footer_top: Option<f32>, least: f32) -> f32 {
    let mut b = h;
    if let Some(d) = dock_top { b = b.min(d); }
    if let Some(t) = footer_top { b = b.min(t - 4.0); }
    b.max(least)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shell in Settings whose Privacy & security page has a typed, unsaved Trusted senders editor.
    fn shell_with_settings_draft() -> Shell {
        let mut shell = Shell::new(true);
        shell.session = Session::Demo { account: 0 };
        let mut page = crate::ui::settings_page::Page::new(false, crate::settings::Account::default());
        page.login = Some(shell.rec_account());
        assert!(page.open_id(crate::settings::page::PRIVACY));
        let i = page.rows.iter().position(|r| r.kind == "textarea").expect("an editor row");
        page.open_lines(i);
        page.lines.as_mut().unwrap().area = mdshared_ui::textarea::TextArea::with_text("typed@example.test");
        shell.settings_page = Some(page);
        shell.view = RailItem::Settings;
        shell
    }

    #[test]
    fn only_an_account_change_waiting_on_settings_writes_holds_input_and_esc_calls_it_off() {
        use super::super::folder_menu::AfterSave;
        let mut shell = shell_with_settings_draft();
        shell.settings_write_started();
        // the question is open while an earlier write runs: it must take input
        shell.dock.editor_change = Some(EditorChange { source: shell.rec_account(), editor: EditorKind::Settings, change: AccountChange::SignOut });
        assert!(!shell.editor_write_pending(), "the question is answerable");
        shell.fm.settings_after = Some(AfterSave::Leave(super::super::folder_menu::SettingsLeave::Close));
        assert!(!shell.editor_write_pending(), "a leave waiting does not hold input");
        assert!(!shell.cancel_settings_wait());
        // Save chose to wait for the writes before the account change: input waits
        shell.fm.settings_after = Some(AfterSave::Account);
        assert!(shell.editor_write_pending());
        // Esc calls the change off; the writes go on
        assert!(shell.cancel_settings_wait());
        assert!(!shell.editor_write_pending() && shell.dock.editor_change.is_none() && shell.fm.settings_after.is_none());
        assert_eq!(shell.fm.settings_writes, 1);
        assert_eq!(shell.settings_write_ended(true), None, "nothing goes on when it ends");
    }

    #[test]
    fn leaving_settings_with_a_typed_editor_asks_first() {
        let mut shell = shell_with_settings_draft();
        assert!(!shell.settings_may_leave(super::super::folder_menu::SettingsLeave::Rail(RailItem::Mail), false));
        assert!(matches!(shell.fm.ask, Some(Ask::SaveEditor(EditorKind::Settings))));
        assert!(shell.settings_page.as_ref().unwrap().has_unsaved(), "nothing was lost by asking");
        // with nothing typed, leaving goes on without a question
        let mut quiet = Shell::new(true);
        quiet.view = RailItem::Settings;
        quiet.settings_page = Some(crate::ui::settings_page::Page::new(false, crate::settings::Account::default()));
        assert!(quiet.settings_may_leave(super::super::folder_menu::SettingsLeave::Rail(RailItem::Mail), false));
        assert!(quiet.fm.ask.is_none());
        // leaving another way keeps the draft in memory for this account
        shell.fm.ask = None;
        shell.leave_settings();
        assert!(shell.settings_page.as_ref().unwrap().has_unsaved());
    }

    #[test]
    fn an_account_switch_asks_about_settings_drafts_and_drops_them_on_change() {
        let mut shell = shell_with_settings_draft();
        let ask = shell.editor_change_prompt(AccountChange::Switch { login: "b@example.test".into(), message: None, settings_tab: Some("privacy".into()) });
        assert!(matches!(ask, Ok(Some(Ask::SaveEditor(EditorKind::Settings)))));
        assert!(shell.dock.editor_change.as_ref().is_some_and(|c| c.editor == EditorKind::Settings));
        assert!(matches!(&shell.dock.editor_change.as_ref().unwrap().change,
            AccountChange::Switch { settings_tab: Some(tab), .. } if tab == "privacy"));
        // the change itself (after Discard, or any route that changes accounts) drops them
        shell.drop_settings_drafts();
        assert!(!shell.settings_page.as_ref().unwrap().has_unsaved());
        shell.dock.editor_change = None;
        assert!(matches!(shell.editor_change_prompt(AccountChange::Add), Ok(None)));
        // a page whose drafts were typed for another account than the one shown drops them
        // before anything could save them (removing an account that is not shown keeps them)
        let mut other = shell_with_settings_draft();
        other.settings_page.as_mut().unwrap().login = Some("someone-else@example.test".into());
        assert!(other.settings_may_leave(super::super::folder_menu::SettingsLeave::Rail(RailItem::Mail), false));
        assert!(!other.settings_page.as_ref().unwrap().has_unsaved());
    }

    /// Review round 7: switching accounts or signing out with a changed password change and a
    /// typed New app password asks Discard / Keep editing about each, one at a time, before the
    /// change (it dropped them without a word); Keep editing calls the change off, Discard goes
    /// on with it, asking about the next. Nothing is ever created or sent.
    #[test]
    fn r7_an_account_change_asks_discard_or_keep_editing_about_discard_only_forms() {
        let _scope = crate::settings::CacheScope::new();
        for change in [|| AccountChange::Switch { login: "b@example.test".into(), message: None, settings_tab: None }, || AccountChange::SignOut] {
            let mut shell = Shell::new(true);
            shell.session = Session::Demo { account: 0 };
            let mut page = crate::ui::settings_page::test_pages::ended_form("app password");
            let cache = page.srv.clone().unwrap();
            assert!(crate::server_settings::button("server.sec.pw.open", &cache).is_none());
            for (field, value) in [("server.sec.app.desc", "Laptop"), ("server.sec.pw.cur", "old-secret"), ("server.sec.pw.new", "new-secret-1")] {
                assert!(crate::server_settings::edit(field, &json!(value), &cache).is_none());
            }
            page.load();
            page.login = Some(shell.rec_account());
            shell.settings_page = Some(page);
            shell.view = RailItem::Settings;
            // Keep editing: the change is called off, the forms as typed
            let ask = shell.editor_change_prompt(change()).expect("asked").expect("a question");
            let Ask::SettingsDiscard { key, form, leave, epoch } = ask.clone() else { panic!("{ask:?}") };
            assert_eq!((key.as_str(), form, &leave), ("", "server.sec.pw.change", &None));
            let (_, body, _) = shell.ask_words(&ask);
            assert!(body.ends_with("It is never saved when you change accounts."), "{body}");
            assert_eq!(shell.settings_discard_answered(&key, form, leave, epoch, false), super::super::settings_view::DiscardNext::Nothing);
            assert!(shell.dock.editor_change.is_none(), "called off");
            assert_eq!(crate::server_settings::discard_only_unsaved(&cache), Some("server.sec.pw.change"), "kept");
            // Discard: each in turn, then the change
            let mut asked = vec![];
            let mut ask = shell.editor_change_prompt(change()).expect("asked");
            let made = loop {
                let Some(Ask::SettingsDiscard { key, form, leave, epoch }) = ask.take() else { panic!("{ask:?}") };
                asked.push(form);
                if form == "server.sec.app.create" {
                    let (_, body, _) = shell.ask_words(&Ask::SettingsDiscard { key: key.clone(), form, leave: leave.clone(), epoch });
                    assert!(body.contains("No app password is created.") && body.ends_with("It is never created when you change accounts."), "{body}");
                }
                assert_eq!(shell.settings_discard_answered(&key, form, leave, epoch, true), super::super::settings_view::DiscardNext::Account);
                match shell.settings_discard_account_next() {
                    Some(change) => break change,
                    None => ask = shell.fm.ask.take(),
                }
            };
            assert!(matches!(made, AccountChange::Switch { .. } | AccountChange::SignOut));
            assert_eq!(asked, ["server.sec.pw.change", "server.sec.app.create"]);
            assert!(shell.dock.editor_change.is_none());
            let k = cache.lock().unwrap();
            assert!(!k.sec.busy && k.sec.shown.is_none() && k.sec.app_desc.is_empty() && k.sec.pw_new.is_empty(), "nothing created or sent");
            assert_eq!(shell.fm.settings_writes, 0);
        }
    }

    #[test]
    fn removing_another_login_keeps_settings_drafts() {
        let shell = shell_with_settings_draft();
        let login = |key: &str| crate::oauth::LoginId::from_entry(&json!({"loginId": key, "user": key, "server": "s"}));
        assert_eq!(login("other@example.test").key, "other@example.test");
        assert!(shell.removal_keeps_settings(&login("other@example.test")));
        assert!(!shell.removal_keeps_settings(&login(&shell.rec_account())), "removing the shown login asks about them");
        // the removal's own transition keeps Settings and its drafts: only `sign_out` drops them
        let view = include_str!("settings_view.rs");
        let remove = view.split("fn remove_login_confirmed").nth(1).unwrap().split("std::thread::spawn").next().unwrap();
        assert!(remove.contains("begin_account_transition_keeping(") && remove.contains(", true)"), "{remove}");
        let window = include_str!("../window.rs");
        let begin = window.split("fn begin_account_transition_keeping").nth(1).unwrap().split("self.menu = None").next().unwrap();
        assert!(begin.contains("if !keep_settings {"), "{begin}");
        assert!(shell.settings_page.as_ref().unwrap().has_unsaved());
    }

    /// Code H2 and flows R6: signing out or removing the shown account waits for a Settings
    /// write still on its way, and a repair asked about first keeps where it returns to.
    #[test]
    fn removal_waits_for_settings_writes_and_a_deferred_repair_keeps_its_return() {
        let mut shell = shell_with_settings_draft();
        let shown = crate::oauth::LoginId::from_entry(&json!({"loginId": shell.rec_account(), "user": "a", "server": "s"}));
        shell.settings_write_started();
        for change in [AccountChange::Remove(shown.clone(), false), AccountChange::SignOut] {
            assert_eq!(shell.editor_change_prompt(change).err(), Some("Settings are still being saved. Try again when they are saved."));
            assert!(shell.dock.editor_change.is_none(), "nothing waits on a refused change");
        }
        shell.fm.settings_writes = 0;
        let account = Account::from_saved(crate::oauth::SavedLogin { id: shown.clone(), needs_attention: false });
        let back = RepairReturn { tab: crate::settings::page::RECOVERY, hint: Some("Sign in with your password."), two_step: false, sso: false };
        let ask = shell.editor_change_prompt(AccountChange::Repair(account, Some(back.clone())));
        assert!(matches!(ask, Ok(Some(Ask::SaveEditor(EditorKind::Settings)))));
        assert!(matches!(&shell.dock.editor_change.as_ref().unwrap().change, AccountChange::Repair(_, Some(b)) if *b == back));
        // after Save or Discard the repair goes on with it
        let dock = include_str!("dock.rs");
        assert!(dock.contains("AccountChange::Repair(account, back) => self.repair_account_for(cx, &account, back)"));
    }

    #[test]
    fn removing_the_shown_account_asks_about_settings_edits_before_anything_is_dropped() {
        let mut shell = shell_with_settings_draft();
        let shown = crate::oauth::LoginId::from_entry(&json!({"loginId": shell.rec_account(), "user": "a", "server": "s"}));
        assert!(!shell.removal_keeps_settings(&shown));
        // the question comes first, with the removal to resume after Save or Discard
        let ask = shell.editor_change_prompt(AccountChange::Remove(shown.clone(), true));
        assert!(matches!(ask, Ok(Some(Ask::SaveEditor(EditorKind::Settings)))));
        assert!(matches!(&shell.dock.editor_change.as_ref().unwrap().change, AccountChange::Remove(l, _) if l.key == shown.key));
        assert!(shell.settings_page.as_ref().unwrap().has_unsaved(), "nothing is dropped by asking");
        // the removal asks before its own checks start, and its transition keeps the edits, so a
        // Cancel of the removal (pending synced settings) leaves them as they were
        let view = include_str!("settings_view.rs");
        let request = view.split("fn remove_login_asked").nth(1).unwrap().split("self.remove_login_confirmed").next().unwrap();
        let guard = request.find("AccountChange::Remove(login.clone(), sign_out)").expect("the removal asks first");
        assert!(guard < request.find("prepare_account_change").unwrap(), "{request}");
        // and before that, the Sign out or Remove question itself, which changes nothing
        let ask = view.split("fn request_remove_login").nth(1).unwrap().split("fn remove_login_asked").next().unwrap();
        assert!(ask.contains("Ask::RemoveLogin") && !ask.contains("remove_login_confirmed") && !ask.contains("prepare_account_change"), "{ask}");
        let confirmed = view.split("fn remove_login_confirmed").nth(1).unwrap().split("std::thread::spawn").next().unwrap();
        assert!(!confirmed.contains("drop_settings_drafts") && !confirmed.contains("removal_keeps_settings"), "{confirmed}");
    }

    fn switching_shell() -> Shell {
        let mut shell = shell_with_settings_draft();
        shell.switching = true;
        shell.switch_status = "Switching to a…".into();
        shell.switch_since = Some(std::time::Instant::now());
        shell.set_switch_line();
        shell
    }

    #[test]
    fn the_switch_line_is_pinned_and_cleared_when_the_switch_ends() {
        let mut shell = switching_shell();
        assert!(shell.switch_line_shown(), "pinned: the toast gets no end time while it is the line");
        assert_eq!(shell.status.text(), "Switching to a…");
        shell.finish_account_transition();
        assert!(!shell.switching && shell.status.text().is_empty() && !shell.switch_line && !shell.switch_line_shown());
        // another message said meanwhile (an error) is not the switch's: it stays and is not pinned
        let mut shell = switching_shell();
        shell.status = "Something failed".to_owned().as_error();
        assert!(!shell.switch_line_shown());
        shell.finish_account_transition();
        assert_eq!(shell.status.text(), "Something failed");
    }

    #[test]
    fn a_slow_switch_says_how_to_cancel_after_two_seconds() {
        let mut shell = switching_shell();
        assert!(shell.switch_hint_due().is_some_and(|w| w <= Duration::from_secs(2)), "not yet");
        assert_eq!(shell.status.text(), "Switching to a…");
        shell.switch_since = Some(std::time::Instant::now() - Duration::from_secs(3));
        assert!(shell.switch_hint_due().is_none());
        assert_eq!(shell.status.text(), "Switching to a… Press Esc to cancel.");
        assert!(shell.switch_line_shown(), "the hinted line is still the switch's own");
        shell.finish_account_transition();
        assert!(shell.status.text().is_empty());
    }

    #[test]
    fn a_late_cancel_updates_the_visible_line_and_the_end_clears_it() {
        let mut shell = switching_shell();
        shell.switch_since = Some(std::time::Instant::now() - Duration::from_secs(3));
        shell.switch_hint_due();
        // what Escape does after the attempt was sealed (`cancel_account_transition`)
        shell.switch_status = "Finishing account change…".into();
        shell.switch_hint = false;
        shell.switch_since = None;
        shell.set_switch_line();
        assert_eq!(shell.status.text(), "Finishing account change…");
        assert!(shell.switch_hint_due().is_none(), "no hint on a line Escape cannot act on");
        shell.finish_account_transition();
        assert!(shell.status.text().is_empty());
    }

    #[test]
    fn hubs_quit_never_asks_and_an_installed_update_checks_settings_again_first() {
        // Hub's installer signal (Msg::Quit) quits at once. An installed update (and the unix
        // update restart) checks Settings again first, as the user's own quit (window close,
        // tray Quit) does: an edit or a write made while it installed is not lost
        let window = include_str!("../window.rs");
        assert!(window.contains("Msg::Quit => self.quit(cx)"));
        let composing = include_str!("composing.rs");
        let quit = composing.split("pub(super) fn quit(&mut self").nth(1).unwrap().split("fn quit_for_update").next().unwrap();
        let prepare = composing.split("fn prepare_to_quit(").nth(1).unwrap().split("pub(super) fn quit(").next().unwrap();
        assert!(quit.contains("self.prepare_to_quit(cx)") && !prepare.contains("settings_may_leave") && prepare.contains("drop_settings_drafts"), "{prepare}");
        assert!(composing.split("fn quit_for_update").nth(1).unwrap().split("fn quit_when_done").next().unwrap().contains("self.quit_after_update(cx)"));
        let settings = include_str!("settings_view.rs");
        assert!(settings.split("fn finish_update_install").nth(1).unwrap().split("fn refresh_update_settings").next().unwrap().contains("Ok(()) => self.quit_after_update(cx)"));
        let after = settings.split("fn quit_after_update").nth(1).unwrap().split("\n    }").next().unwrap();
        assert!(after.contains("if self.settings_ready_to_end(cx, SettingsLeave::Quit) { self.quit(cx); }"), "{after}");
        let system = include_str!("system.rs");
        assert!(system.contains("desk::QUIT => self.quit_asking(cx)"));
        assert!(system.contains("return self.quit_asking(cx);"));
    }

    #[test]
    fn saved_rich_draft_prefers_its_live_parked_state_scoped_to_the_draft_account() {
        let _default = compose::RichEditorScope::for_mode(false);
        let mut shell = Shell::new(true);
        let id = "parked-rich";
        let account = "drafts-account";
        let mut message = json!({"id": id, "__draftAccount": account, "keywords":{"$draft":true},
            "htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":"<p><strong>Rich content</strong></p>"}}});
        assert!(!compose::composer_draft(&message));
        let comp = Composer::new("Draft", "", &compose::Opening::default());
        compose::set_recovered(compose::Recovered { in_reply_to: vec![], references: vec![], answering: None,
            forwarding: false, attachments: vec![], draft_id: Some(id.into()), draft_account: Some(account.into()), quoted_inline: vec![] });
        compose::set_recovery_mode(true);
        shell.dock.slots.push(Slot { id: 6, comp, state: compose::snapshot(), doc: crate::rte::doc(), key: 0,
            out: jmap::Outgoing { rich_compose: Some(true), ..Default::default() },
            save: Save::Saved, then: Then::Stay, reply: None });
        compose::clear_recovery_mode();
        assert_eq!(shell.parked_rich_draft(&message), Some(6));
        message["__draftAccount"] = json!("other-account");
        assert_eq!(shell.parked_rich_draft(&message), None);
        drop(_default);
        assert_eq!(compose::rich_editor_enabled(), compose::configured_editor_mode(),
            "closing the active composer releases its restored mode");
        compose::restore(shell.dock.slots.pop().unwrap().state);
        assert!(compose::rich_editor_enabled(), "the parked composer still owns its origin");
        compose::reset();
    }

    #[test]
    fn upload_landing_before_parked_save_does_not_count_an_inline_file_as_replaced() {
        use mdshared_ui::textarea::MenuAction;
        let _rich = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let draft = json!({
            "id":"draft", "htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":"<p>Draft</p><p><a href=\"cid:plan\">Plan</a></p><table><tr><td>Keep</td></tr></table><hr>"}},
            "attachments":[{"cid":"plan","blobId":"inline-plan","name":"Plan.pdf","type":"application/pdf","size":5}]
        });
        let (opening, _) = compose::start_draft(&draft);
        let mut comp = Composer::new("Draft", "", &opening);
        let link = "Plan <cid:plan>";
        let at = comp.body.text().find(link).unwrap();
        assert!(comp.replace_body_range(at..at + link.len(), ""));
        comp.sync_body();
        compose::remove_attachment(0);
        assert!(comp.body_menu_action(MenuAction::Undo));
        comp.body_dirty = true;
        comp.sync_body();
        assert!(compose::attachment_rows().is_empty());
        compose::add_attachments(vec![jmap::Attachment { blob_id: "inline-plan".into(),
            name: "Plan.pdf".into(), mime: "application/pdf".into(), size: 5 }]);
        assert_eq!(compose::attachment_rows()[0].0, "Plan.pdf");
        comp.missing_files = vec![("Plan.pdf".into(), 5)];
        let form = comp.saved_form();
        let out = compose::outgoing(&form);
        assert_eq!(out.missing_files, comp.missing_files);
        assert_eq!(out.inline[0].1.blob_id, "inline-plan");
        assert!(out.attachments.is_empty());
        let mut dock = Dock::default();
        let gen = comp.gen;
        dock.upload_started(gen);
        assert_eq!(dock.uploading(gen), 1);
        let key = compose::content_key(&form);
        dock.slots.push(Slot { id: 1, comp, state: compose::snapshot(), doc: crate::rte::doc(),
            key, out, save: Save::Saving, then: Then::Stay, reply: None });
        compose::reset();

        dock.upload_done(gen);
        let slot = dock.slot(1).unwrap();
        slot.land_attachments(vec![jmap::Attachment { blob_id: "other-pdf".into(),
            name: "Other.pdf".into(), mime: "application/pdf".into(), size: 5 }]);
        assert_eq!(slot.save, Save::Saving);
        assert_ne!(slot.key, key);
        let (save, then) = parked::on_saved(Ok(key), slot.key, Then::Stay);
        assert_eq!(parked::next_after_save(&save, then, false), parked::Next::Resave);
        assert_eq!(slot.out.missing_files, [("Plan.pdf".into(), 5)]);
        assert!(slot.out.missing_attachments.as_deref().unwrap().contains("Plan.pdf"));
        let wire = jmap::build_email_object(&slot.out, &json!({"email":"self@example.test"}), "drafts", true, "self@example.test").unwrap();
        let parts = &wire["bodyStructure"]["subParts"];
        assert_eq!(parts[0]["subParts"][1]["subParts"][1]["blobId"], "inline-plan");
        assert_eq!(parts[1]["blobId"], "other-pdf");
        assert_eq!(parts.as_array().unwrap().len(), 2);
    }

    #[test]
    fn readd_landing_in_a_parked_slot_rebuilds_the_link_and_mime_payload() {
        use mdshared_ui::textarea::MenuAction;
        let _rich = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(false));
        let draft = json!({"htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":r#"<p><a href="cid:plan">Plan</a></p><table><tr><td>Keep</td></tr></table><hr>"#}},
            "attachments":[{"cid":"plan","blobId":"plan-blob","name":"Plan.pdf","type":"application/pdf","size":5}]
        });
        let (opening, _) = compose::start_draft(&draft);
        let mut comp = Composer::new("Draft", "", &opening);
        let link = "Plan <cid:plan>";
        let at = comp.body.text().find(link).unwrap();
        assert!(comp.replace_body_range(at..at + link.len(), ""));
        comp.sync_body();
        compose::remove_attachment(0);
        assert!(comp.body_menu_action(MenuAction::Undo));
        comp.body_dirty = true;
        comp.sync_body();
        comp.missing_files = vec![("Plan.pdf".into(), 5)];
        let key = compose::content_key(&comp.saved_form());
        let out = compose::outgoing(&comp.saved_form());
        assert!(out.inline.is_empty() && !out.html.as_deref().unwrap().contains("cid:plan"));
        let mut dock = Dock::default();
        let gen = comp.gen;
        dock.upload_started(gen);
        dock.slots.push(Slot { id: 1, comp, state: compose::snapshot(), doc: crate::rte::doc(),
            key, out, save: Save::Saving, then: Then::Stay, reply: None });
        compose::reset();
        dock.upload_done(gen);
        let slot = dock.slot(1).unwrap();
        slot.land_attachments(vec![jmap::Attachment { blob_id:"plan-blob".into(),
            name:"Plan.pdf".into(), mime:"application/pdf".into(), size:5 }]);
        assert_eq!(slot.out.inline[0].0, "plan");
        assert!(slot.out.attachments.is_empty());
        assert_eq!(slot.out.missing_files, [("Plan.pdf".into(), 5)]);
        assert!(slot.out.html.as_deref().unwrap().contains("cid:plan"));
        let (save, then) = parked::on_saved(Ok(key), slot.key, Then::Stay);
        assert_eq!(parked::next_after_save(&save, then, false), parked::Next::Resave);
        let wire = jmap::build_email_object(&slot.out, &json!({"email":"self@example.test"}), "drafts", true, "self@example.test").unwrap();
        assert_eq!(wire["bodyStructure"]["subParts"][1]["subParts"][1]["blobId"], "plan-blob");
    }

    #[test]
    fn an_unrelated_parked_upload_respects_plain_text_only_for_a_new_reply() {
        let _rich = compose::RichEditorScope::enabled();
        let _prefs = crate::settings::CacheScope::new();
        crate::settings::set_pref("plainTextMode", json!(true));
        let source = json!({"htmlBody":[{"partId":"h","type":"text/html"}],
            "bodyValues":{"h":{"value":r#"<p>Original<img src="cid:chart"></p>"#}},
            "attachments":[{"cid":"chart","blobId":"chart-blob","name":"Chart.png","type":"image/png"}]});
        let opening = compose::start(compose::ComposeKind::Reply, Some(&source), "self@example.test", &[]);
        let mut comp = Composer::new("Reply", "", &opening);
        assert!(comp.replace_body_range(0..0, "Thanks"));
        comp.sync_body();
        let form = comp.saved_form();
        let mut slot = Slot { id: 1, comp, state: compose::snapshot(), doc: crate::rte::doc(),
            key: compose::content_key(&form), out: compose::outgoing(&form), save: Save::Saving, then: Then::Stay, reply: None };
        assert!(slot.out.html.is_none() && slot.out.inline.is_empty());
        assert_eq!(compose::attachment_rows()[0].0, "Chart.png");
        slot.land_attachments(vec![jmap::Attachment { blob_id:"report-blob".into(),
            name:"Report.pdf".into(), mime:"application/pdf".into(), size:5 }]);
        assert!(slot.out.html.is_none() && slot.out.inline.is_empty());
        assert_eq!(slot.out.attachments.iter().map(|part| part.blob_id.as_str()).collect::<Vec<_>>(), ["chart-blob", "report-blob"]);
    }

    #[test]
    fn switching_with_a_calendar_save_scope_offers_discard_or_cancel() {
        let mut shell = Shell::new(true);
        let mut page = shell.cal_new_page();
        let start = chrono::NaiveDate::from_ymd_opt(2040, 2, 7).unwrap().and_hms_opt(9, 0, 0).unwrap();
        let end = start + chrono::Duration::hours(1);
        let event = json!({"id":"series","uid":"series","title":"Old","start":"2040-02-07T09:00:00",
            "duration":"PT1H","recurrenceRule":{"frequency":"weekly"},"calendarIds":{"calendar":true}});
        let mut editor = crate::ui::calendar_editor::Editor::edit(event, "series|2040-02-07T09:00:00".into(),
            Some(("2040-02-07T09:00:00".into(), start, end)), &[json!({"id":"calendar","name":"Calendar"})], vec![]);
        editor.set_title("Edited");
        page.editor = Some(editor);
        page.press_save();
        assert!(page.has_scope_question());
        shell.cal.page = Some(page);
        assert!(matches!(shell.editor_change_prompt(AccountChange::Add), Ok(Some(Ask::DiscardCalendarScope))));
        assert!(shell.cal.page.as_ref().unwrap().has_scope_question(), "Cancel can return to this question");
        shell.cal.page.as_mut().unwrap().editor.as_mut().unwrap().busy = true;
        assert!(shell.editor_change_prompt(AccountChange::Add).is_err(), "an in-flight save still blocks changing accounts");
    }

    #[test]
    fn pr41_duplicate_prompts_for_the_event_even_when_a_contact_is_dirty() {
        let mut shell = Shell::new(true);
        let mut contact = crate::ui::contacts_page::Page::new();
        contact.start_new();
        let crate::ui::contacts_page::Mode::Edit(ed) = &mut contact.mode else { panic!("missing contact editor") };
        ed.notes.set_text("Contact draft");
        shell.contacts.page = Some(contact);
        let mut page = shell.cal_new_page();
        let event = json!({"id":"e", "title":"Old", "start":"2040-02-07T09:00:00", "calendarIds":{"c":true}});
        let mut editor = crate::ui::calendar_editor::Editor::edit(event, "e".into(), None, &[], vec![]);
        editor.set_title("Event draft");
        page.editor = Some(editor);
        shell.cal.page = Some(page);
        assert!(matches!(shell.editor_change_prompt(AccountChange::DuplicateEvent("e".into(), None)), Ok(Some(Ask::SaveEditor(EditorKind::Calendar)))));
        assert!(shell.contacts.page.as_mut().unwrap().has_unsaved_changes());
    }

    #[test]
    fn changing_only_an_editor_note_still_requires_an_account_switch_decision() {
        let mut contact = crate::ui::contacts_page::Page::new();
        contact.start_new();
        assert!(!contact.has_unsaved_changes());
        let crate::ui::contacts_page::Mode::Edit(editor) = &mut contact.mode else { panic!("missing contact editor") };
        editor.notes.set_text("Unsent contact notes");
        assert!(contact.has_unsaved_changes());

        let mut event = crate::ui::calendar_editor::Editor::edit(json!({"id":"event", "start":"2026-12-04T12:00:00", "duration":"PT1H"}),
            "event".into(), None, &[], vec![]);
        assert!(!event.has_unsaved_changes());
        event.set_notes("Unsent event notes");
        assert!(event.has_unsaved_changes());
    }

    #[test]
    fn a_forced_account_exit_flushes_the_body_under_the_outgoing_login() {
        let mut shell = Shell::new(true);
        shell.session = Session::Demo { account: 0 };
        crate::autosave::reset();
        let opening = compose::start(compose::ComposeKind::New, None, "fixture@example.test", &[]);
        let mut k = Composer::new("New message", "", &opening);
        assert!(k.insert_body_text("Last keystrokes before the connection was rejected"));
        k.body_dirty = true;
        shell.composer = Some(k);
        let login = shell.rec_account();
        assert!(shell.write_open_composer_recovery());
        let id = shell.composer.take().unwrap().recovery;
        let entries = crate::recovery::left_for(&login, &[]);
        assert!(entries.iter().any(|draft| draft.id == id && draft.text == "Last keystrokes before the connection was rejected"));
        assert!(!crate::recovery::left_for(&shell.demo_login(1), &[]).iter().any(|draft| draft.id == id));
        crate::recovery::remove_checked(&id).unwrap();
    }

    #[test]
    fn pr69_r5_22_switching_unchanged_local_drafts_keeps_pngs_and_retry() {
        use crate::rte::model::Kind;
        let account = "round-five";
        for both_fail in [false, true] {
            compose::reset();
            let mut shell = Shell::new(true);
            let fixture = |id: &str, subject: &str, fails: bool| {
                let cid = format!("{id}@example.test");
                let html = fails.then(|| format!("<p>Review the plan.</p><img src=\"cid:{cid}\" alt=\"Plan\">"));
                let mut entry = crate::recovery::Entry::from_outgoing(id, account, "New message", "", 0, &jmap::Outgoing {
                    rich_compose: Some(true), subject: subject.into(), text: "Review the plan.".into(), html,
                    replaces_draft: (!fails).then(|| "server-budget".into()),
                    ..Default::default()
                });
                if fails {
                    let mut image = crate::rte::clipboard_image(arboard::ImageData {
                        width: 1, height: 1, bytes: vec![0, 0, 255, 255].into(),
                    }).unwrap();
                    image.cid = Some(cid);
                    entry.keep_local_images([(&image, Some("Upload refused"))].into_iter());
                }
                entry
            };
            shell.dock.recovered = vec![fixture("budget", "Budget revision", both_fail), fixture("client", "Client itinerary", true)];
            shell.recover_slots();
            let dir = std::env::temp_dir().join(format!("mdmail-switch-test-{}", crate::recovery::new_id()));
            let path = dir.join("drafts.json");
            // Use the same baseline and park decision on each side of a chip switch.
            for id in ["budget", "client", "budget"] {
                let index = shell.dock.slots.iter().position(|slot| slot.comp.recovery == id).unwrap();
                let mut slot = shell.dock.slots.remove(index);
                compose::restore(slot.state.clone());
                crate::rte::set_doc(slot.doc.clone());
                let fields = slot.comp.saved_form();
                let key = compose::content_key(&fields);
                let saved = slot.state.draft_id().is_some();
                crate::autosave::start(key, compose::cheap_key(&fields), saved);
                assert!(slot.comp.should_keep_draft(saved, false), "switching away would discard {id}");
                if !saved {
                    slot.out = compose::outgoing(&fields);
                    crate::recovery::put_at(&path, slot.recovery_entry(account)).unwrap();
                }
                shell.dock.slots.push(slot);
            }
            let saved = crate::recovery::read_at(&path);
            for id in if both_fail { vec!["budget", "client"] } else { vec!["client"] } {
                let entry = saved.iter().find(|entry| entry.id == id).unwrap();
                assert_eq!(entry.subject, if id == "client" { "Client itinerary" } else { "Budget revision" });
                let cid = format!("{id}@example.test");
                assert_eq!(entry.local_image_failures().collect::<Vec<_>>(), [(cid.as_str(), "Upload refused")]);
                let (doc, _, _) = entry.document();
                let image = doc.blocks.iter().find_map(|block| match &block.kind { Kind::Image(image) => Some(image), _ => None }).unwrap();
                assert_eq!(crate::rte::image_pixels(image).unwrap().get_pixel(0, 0).0, [0, 0, 255, 255]);
                let slot = shell.dock.slots.iter_mut().find(|slot| slot.comp.recovery == id).unwrap();
                assert!(!slot.comp.upload_inline_image(&cid));
                slot.comp.resolve_failed_clipboard_images(false);
                assert!(slot.comp.upload_inline_image(&cid));
            }
            std::fs::remove_file(&path).unwrap();
            std::fs::remove_dir(dir).unwrap();
        }
        let opening = compose::start(compose::ComposeKind::New, None, "", &[]);
        let mut fresh = Composer::new("New message", "", &opening);
        assert!(!fresh.should_keep_draft(false, false));
        fresh.set_text(composer::Fld::Subject, "Temporary subject");
        fresh.set_text(composer::Fld::Subject, "");
        assert!(fresh.should_keep_draft(false, false));
    }

    #[test]
    fn recovery_protects_all_drafts_before_starting_any_saves() {
        let mut shell = Shell::new(true);
        shell.dock.recovered = ["one", "two"].into_iter().map(|id| {
            crate::recovery::Entry::from_outgoing(id, "test", "New message", "", 0, &jmap::Outgoing {
                replaces_draft: Some(id.into()),
                text: "Recovered text".into(),
                ..Default::default()
            })
        }).collect();
        let protected = shell.dock.protected_drafts.clone();
        assert!(protected.lock().unwrap().is_empty());
        let (ids, kept_original) = shell.recover_slots();
        assert_eq!(ids.len(), 2);
        assert!(!kept_original);
        assert_eq!(*protected.lock().unwrap(), HashSet::from(["one".into(), "two".into()]));
        assert!(shell.dock.slots.iter().all(|slot| slot.save == Save::Unsaved));
    }

    #[test]
    fn recovered_slots_keep_assistant_origins_and_their_saving_mode() {
        let mut shell = Shell::new(true);
        let origin = crate::assistant::tools::mail::MessageId {
            login: "source-login".into(), account: "mail".into(), id: "quoted-message".into(),
        };
        shell.dock.recovered = [false, true].into_iter().map(|rich| {
            crate::recovery::Entry::from_outgoing(if rich { "rich" } else { "plain" }, "test", "Reply", "", 0, &jmap::Outgoing {
                rich_compose: Some(rich), assistant_origins: vec![origin.clone()],
                text: "Recovered assistant reply".into(), ..Default::default()
            })
        }).collect();
        let (ids, _) = shell.recover_slots();
        assert_eq!(ids.len(), 2);
        let (initial, initial_doc) = (compose::snapshot(), crate::rte::doc());
        for (slot, rich) in shell.dock.slots.iter().zip([false, true]) {
            assert_eq!(slot.out.assistant_origins, vec![origin.clone()]);
            assert_eq!(slot.out.rich_compose, Some(rich));
            compose::restore(slot.state.clone());
            crate::rte::set_doc(slot.doc.clone());
            assert_eq!(compose::rich_editor_enabled(), rich);
            assert_eq!(compose::outgoing(&slot.comp.saved_form()).assistant_origins, vec![origin.clone()]);
        }
        compose::restore(initial);
        crate::rte::set_doc(initial_doc);
    }

    /// The toasts stand on the foot of their page: it ends above Send and the dock, so no toast
    /// covers them; with neither, the window's foot.
    #[test]
    fn the_toasts_stand_above_the_composer_footer_and_the_dock() {
        assert_eq!(toast_bottom(800.0, None, None, 120.0), 800.0);
        // the composer's Send row starts at 744: the toasts end 4 px above it
        assert_eq!(toast_bottom(800.0, None, Some(744.0), 120.0), 740.0);
        // an inline reply's footer over the dock: the higher of the two wins
        assert_eq!(toast_bottom(800.0, Some(760.0), Some(700.0), 120.0), 696.0);
        assert_eq!(toast_bottom(800.0, Some(760.0), None, 120.0), 760.0);
        // a tiny window still leaves the toasts a place under the title row
        assert_eq!(toast_bottom(200.0, None, Some(90.0), 120.0), 120.0);
    }
}

#[cfg(test)]
mod assistant_revision_tests {
    use super::*;

    #[test]
    fn a_parked_assistant_revision_is_found_by_its_draft_and_saved_over_it() {
        let mut shell = Shell::new(true);
        compose::start(compose::ComposeKind::New, None, "ann@example.test", &[]);
        compose::assistant_revision("D1", vec![], vec![]);
        let comp = Composer::new("New message", "", &compose::Opening::default());
        shell.dock.slots.push(Slot { id: 7, comp, state: compose::snapshot(), doc: crate::rte::doc(), key: 0,
            out: Default::default(), save: Save::Unsaved, then: Then::Stay, reply: None });
        assert_eq!(shell.parked_with_draft("D1", None), Some(7), "clicking the draft in Drafts resumes this composer");
        let slot = &shell.dock.slots[0];
        assert_eq!(slot.state.draft_id().or(slot.state.assistant_replaces()), Some("D1"), "the parked save replaces it");
        assert_eq!(slot.state.draft_id(), None, "Discard has no draft of its own to delete");
    }

    fn draft_d1() -> serde_json::Value {
        serde_json::json!({"id": "D1", "keywords": {"$draft": true}, "subject": "Plan", "to": [{"email": "bob@example.test"}],
            "htmlBody": [{"partId": "h", "type": "text/html"}], "bodyValues": {"h": {"value": "<p>Agent's revision</p>"}}})
    }

    /// The body-less revision `assistant_compose` opens: the draft reopened with `start_draft`,
    /// then handed over as the draft this composer replaces.
    fn assistant_revision_of_d1() -> Composer {
        let (opening, _) = compose::start_draft(&draft_d1());
        compose::assistant_take_over();
        let comp = Composer::new("New message", "", &opening);
        compose::assistant_revision("D1", vec![], vec![]);
        comp
    }

    #[test]
    fn an_untouched_assistant_revision_closes_parks_and_quits_without_writing_over_its_draft() {
        let comp = assistant_revision_of_d1();
        let has_draft = compose::snapshot().draft_id().is_some();
        assert!(!has_draft, "the composer has no draft of its own");
        // Close, park, quit, the autosave tick and the recovery store all decide by this: an
        // untouched revision is blank, so it is discarded and nothing is saved over D1
        assert!(!comp.should_keep_draft(has_draft, false), "an untouched revision is a new, unsaved composer");
        let mut shell = Shell::new(true);
        shell.composer = Some(comp);
        // the autosave tick's local copy and the quit's: none is written for it
        let fields = shell.composer.as_mut().map(|k| { k.sync_body(); k.saved_form() }).unwrap();
        shell.recovery_tick(compose::content_key(&fields), &fields);
        assert!(shell.persist_quit_drafts());
        assert!(shell.composer.as_ref().unwrap().recovery.is_empty(), "no recovery entry that could restore over D1");
        assert_eq!(shell.dock.rec_written, None);
        // the discard that follows deletes no draft: D1 is the user's
        assert_eq!(compose::take_draft_id(), None);
        assert_eq!(compose::assistant_replaces().as_deref(), Some("D1"));

        // a real edit makes it a draft like the normal composer's: its saves replace D1, and its
        // crash-recovery entry is a draft of its own that never restores over D1
        let mut comp = shell.composer.take().unwrap();
        comp.retain_draft();
        assert!(comp.should_keep_draft(false, false));
        let o = compose::outgoing(&comp.saved_form());
        assert_eq!(o.replaces_draft.as_deref(), Some("D1"));
        let entry = crate::recovery::Entry::from_outgoing("rec", "login", "New message", "", 0, &o);
        assert_eq!(entry.draft_id, None);
        // once a save (autosave or Save) stored its own draft, it is kept like any reopened draft
        assert!(compose::set_draft_id("D2", crate::autosave::gen()));
        assert!(comp.should_keep_draft(compose::snapshot().draft_id().is_some(), false));
        assert_eq!(compose::assistant_replaces(), None);

        // a draft the user reopens from Drafts is still kept as before
        let (opening, _) = compose::start_draft(&draft_d1());
        let reopened = Composer::new("Draft", "", &opening);
        assert!(reopened.should_keep_draft(compose::snapshot().draft_id().is_some(), false));
    }

    #[test]
    fn the_assistant_cannot_open_a_second_composer_on_a_parked_draft() {
        let mut shell = Shell::new(true);
        let (opening, _) = compose::start_draft(&draft_d1());
        let comp = Composer::new("Draft", "", &opening);
        shell.dock.slots.push(Slot { id: 3, comp, state: compose::snapshot(), doc: crate::rte::doc(), key: 0,
            out: Default::default(), save: Save::Saved, then: Then::Stay, reply: None });
        let refusal = shell.assistant_draft_parked(&serde_json::json!({"replacesDraft": "D1"}));
        assert!(refusal.is_some_and(|r| r.contains("parked composer")));
        assert_eq!(shell.assistant_draft_parked(&serde_json::json!({"replacesDraft": "D9"})), None);
        assert_eq!(shell.assistant_draft_parked(&serde_json::json!({})), None, "a new message is not a revision");
    }

    #[test]
    fn a_saved_parked_revision_is_recovered_as_its_own_draft() {
        compose::start(compose::ComposeKind::New, None, "ann@example.test", &[]);
        compose::assistant_revision("D1", vec![], vec![]);
        let comp = Composer::new("New message", "", &compose::Opening::default());
        let out = compose::outgoing(&compose::Fields { to: "bob@example.test".into(), plain: true, ..Default::default() });
        assert!(out.assistant_revision);
        let mut slot = Slot { id: 7, comp, state: compose::snapshot(), doc: crate::rte::doc(), key: 0,
            out, save: Save::Saving, then: Then::Stay, reply: None };
        assert_eq!(slot.recovery_entry("a").draft_id, None, "before the save: D1 is not the entry's");
        slot.saved_as("D2".into());
        assert!(!slot.out.assistant_revision);
        assert_eq!(slot.recovery_entry("a").draft_id.as_deref(), Some("D2"), "after it: the saved draft is");
        assert_eq!(slot.state.draft_id(), Some("D2"));
    }
}
