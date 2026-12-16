//! Route drops from the OS using window-client logical pixels.
use super::*;
use crate::ui::composer::Part as CPart;
use crate::ui::files_page::Page;
use std::io::Read;
use std::path::Path;

const GUIDE: &str = "Drop files on a message you're writing, or in Files.";
pub(super) const REFUSAL_TIMER: &str = "file-drop-refusal";

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(in crate::ui) enum DropSource {
    Host,
    #[cfg(any(windows, test))]
    Web(u64),
}

#[derive(Default)]
pub(super) struct DropUi {
    sources: HashSet<DropSource>,
    pub(super) refusal: Option<&'static str>,
}

impl DropUi {
    pub(super) fn hovered(&self) -> bool { !self.sources.is_empty() }

    fn hover(&mut self, source: DropSource, over: bool) -> bool {
        let hovered = self.hovered();
        if over { self.sources.insert(source); }
        else { self.sources.remove(&source); }
        hovered != self.hovered()
    }
}

#[derive(Debug, PartialEq)]
enum Destination {
    Composer,
    Parked(u64),
    NewMessage,
    Folder(String),
    Calendar,
    Contacts,
    Guide,
}

fn destination(
    view: RailItem,
    at: Option<(f32, f32)>,
    composer: Option<Rect>,
    parked: impl Iterator<Item = (u64, Rect)>,
    files: Option<&Page>,
) -> Destination {
    if composer.is_some_and(|r| at.is_none_or(|(x, y)| r.contains(x, y))) {
        return Destination::Composer;
    }
    if let Some((x, y)) = at {
        if let Some((id, _)) = parked.filter(|(_, r)| r.contains(x, y)).last() {
            return Destination::Parked(id);
        }
    }
    if view == RailItem::Files {
        return files.map_or(Destination::Guide, |page| {
            let folder = at.and_then(|(x, y)| page.upload_folder_at(x, y)).unwrap_or_else(|| page.cwd.clone());
            Destination::Folder(folder)
        });
    }
    match view {
        RailItem::Mail if composer.is_none() => Destination::NewMessage,
        RailItem::Calendar => Destination::Calendar,
        RailItem::Contacts => Destination::Contacts,
        _ => Destination::Guide,
    }
}

fn has_extension(path: &Path, ext: &str) -> bool {
    path.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case(ext))
}

fn import_paths(paths: Vec<PathBuf>, ext: &str) -> (Vec<PathBuf>, bool) {
    let total = paths.len();
    let matches: Vec<_> = paths.into_iter().filter(|path| has_extension(path, ext)).collect();
    let other = matches.len() != total;
    (matches, other)
}

impl Shell {
    pub(super) fn file_drop_refusal(&self) -> Option<&'static str> {
        if self.account_transition_active() {
            return Some("Wait for the account change to finish, then drop the files again.");
        }
        if self.signed_out() || !matches!(self.session, Session::Live { .. } | Session::Demo { .. }) {
            return Some("Sign in first, then drop the files again.");
        }
        if self.comp.quitting {
            return Some("mdmail is closing. Reopen it before dropping files.");
        }
        if self.editor_write_pending() || self.fm.rename.is_some() {
            return Some("Finish editing first, then drop the files again.");
        }
        if self.composer_in_main() && self.composer_modal() {
            return Some("Answer the message question first, then drop the files again.");
        }
        if self.composer_in_main() && self.composer.as_ref().is_some_and(|k| k.busy.is_some() || k.sending.is_some()) {
            return Some("Wait until the composer is ready, then drop the files again.");
        }
        let pops = self.popups();
        if self.menu_in_main() || pops.field_menu {
            return Some("Close the open menu first, then drop the files again.");
        }
        if pops.menu.is_some() || self.ai_settings_popover_open() || (self.composer_in_main() && self.composer.as_ref().is_some_and(|k| k.writing.is_some())) {
            return Some("Close the open popover first, then drop the files again.");
        }
        if pops.modal {
            return Some("Close the open dialog first, then drop the files again.");
        }
        match self.view {
            RailItem::Calendar => self.cal.page.as_ref().and_then(|p| p.file_drop_refusal()),
            RailItem::Contacts if self.contacts.page.as_ref().is_some_and(|p| p.popup_open() || p.busy.is_some()) =>
                Some("Finish what you’re doing in Contacts, then drop the files again."),
            _ => self.files_drop_refusal(),
        }
    }

    pub(in crate::ui) fn file_hover(&mut self, cx: &mut Cx<'_, Msg>, source: DropSource, over: bool) {
        if self.file_drop.hover(source, over) {
            cx.request_redraw_all();
        }
    }

    pub(in crate::ui) fn files_dropped(&mut self, cx: &mut Cx<'_, Msg>, source: DropSource, at: Option<(f32, f32)>, paths: Vec<PathBuf>) -> Option<&'static str> {
        self.file_hover(cx, source, false);
        if paths.is_empty() { return None; }
        if let Some(note) = self.file_drop_refusal() {
            self.file_drop.refusal = Some(note);
            cx.timer_at(REFUSAL_TIMER, cx.now() + Duration::from_secs(6));
            cx.request_redraw_all();
            return Some(note);
        }
        if self.file_drop.refusal.take().is_some() { cx.request_redraw_all(); }
        let frame = self.frame(cx);
        let composer = self.composer_in_main()
            .then_some(())
            .filter(|_| at.is_none() || self.view == RailItem::Mail)
            .map(|_| self.comp_area(&frame));
        let parked = self.parked_drop_hits().filter(|_| self.dock_shown());
        let target = destination(self.view, at, composer, parked, self.files.page.as_ref());
        let mut paths = if matches!(target, Destination::Composer | Destination::Parked(_) | Destination::NewMessage) {
            paths
        } else {
            let (accepted, rejected) = regular_paths(paths);
            if !rejected.is_empty() {
                self.status = rejected.as_warning();
                cx.request_redraw_all();
                if accepted.is_empty() { return None; }
                self.sync_toasts(cx);
            }
            accepted
        };
        if let Some(ext) = match target {
            Destination::Calendar => Some("ics"),
            Destination::Contacts => Some("vcf"),
            _ => None,
        } {
            let other;
            (paths, other) = import_paths(paths, ext);
            if other {
                self.status = GUIDE.as_info();
                if paths.is_empty() { cx.request_redraw_all(); return None; }
                self.sync_toasts(cx);
            }
        }
        match target {
            Destination::Composer => self.compose_drop_paths(cx, at, cx.scale(), paths),
            Destination::Parked(id) => self.compose_attach_paths(cx, Some(id), paths),
            Destination::NewMessage => {
                // Refuse a batch with no regular files before opening a blank draft.
                if let Err(error) = check_new_attachments(&paths) { self.status = format!("Not attached: {error}").as_warning(); }
                else if self.composer_popped_out() {
                    self.status = "Drop files onto the compose window to attach them to the open draft.".as_info();
                    self.raise_popout_window(cx);
                } else {
                    self.compose_new(cx, "", "", "", "", "");
                    self.compose_attach_paths(cx, None, paths);
                }
            }
            Destination::Folder(cwd) => self.files_upload_paths(cx, cwd, paths),
            Destination::Calendar => {
                if paths.len() > 1 {
                    self.status = "Calendar reviews one file at a time.".as_warning();
                    self.sync_toasts(cx);
                }
                if let Some(path) = paths.into_iter().next() { self.cal_import_path(path); }
            }
            Destination::Contacts => {
                if self.contacts.page.as_ref().is_some_and(|p| matches!(p.mode, crate::ui::contacts_page::Mode::View) && p.name_edit.is_none()) {
                    self.contacts_import_paths(&paths);
                } else { self.status = "Finish what you're doing in Contacts before importing.".as_warning(); }
            }
            Destination::Guide => self.status = GUIDE.as_info(),
        }
        cx.request_redraw_all();
        None
    }

    /// Refusal check for files dropped onto the detached compose window.
    pub(super) fn popout_drop_refusal(&self, expected_gen: Option<u64>) -> Option<&'static str> {
        if self.account_transition_active() {
            return Some("Wait for the account change to finish, then drop the files again.");
        }
        if self.signed_out() || !matches!(self.session, Session::Live { .. } | Session::Demo { .. }) {
            return Some("Sign in first, then drop the files again.");
        }
        if self.comp.quitting {
            return Some("mdmail is closing. Reopen it before dropping files.");
        }
        if !self.composer_popped_out() {
            return Some("The compose window is no longer open.");
        }
        let Some(k) = self.composer.as_ref() else {
            return Some("The draft is no longer open.");
        };
        if expected_gen.is_some_and(|g| k.gen != g) {
            return Some("That draft changed. Drop the files again.");
        }
        if self.composer_modal() || self.ask_in_popout() || self.picker_in_popout() {
            return Some("Answer the message question first, then drop the files again.");
        }
        if k.busy.is_some() || k.sending.is_some() {
            return Some("Wait until the composer is ready, then drop the files again.");
        }
        if self.menu_in_popout() || k.any_menu_open() {
            return Some("Close the open menu first, then drop the files again.");
        }
        if k.writing.is_some() {
            return Some("Close the open popover first, then drop the files again.");
        }
        None
    }

    /// Validated file-drop entry point for the detached compose window.
    pub(super) fn popout_files_dropped(&mut self, cx: &mut Cx<'_, Msg>, expected_gen: Option<u64>,
        at: Option<(f32, f32)>, paths: Vec<PathBuf>) -> Option<&'static str> {
        if paths.is_empty() { return None; }
        if let Some(note) = self.popout_drop_refusal(expected_gen) {
            if let Some(k) = self.composer.as_mut() {
                k.note = note.into();
                k.note_error = true;
            }
            self.mark_popout_dirty();
            self.paint_popout_now(cx);
            cx.request_redraw_all();
            return Some(note);
        }
        if let Some(scale) = self.popout.as_ref().map(|p| p.scale) {
            self.run_in_popout_context(cx, |sh, cx| sh.compose_drop_paths(cx, at, scale, paths));
        }
        self.mark_popout_dirty();
        self.paint_popout_now(cx);
        None
    }

    fn compose_drop_paths(&mut self, cx: &mut Cx<'_, Msg>, at: Option<(f32, f32)>, scale: f32, paths: Vec<PathBuf>) {
        let target = at.and_then(|at| {
            let c = self.composer.as_ref()?;
            let area = c.body_area(&self.m, scale);
            (c.rich_body_active() && c.rich_format_active() && area.rect.contains(at.0, at.1)).then_some((at, area))
        });
        let Some((at, area)) = target else { return self.compose_attach_paths(cx, None, paths); };
        let mut files = Vec::new();
        let mut image_paths = Vec::new();
        let mut images = Vec::new();
        for path in paths {
            if let Some(image) = drop_image(&path) {
                image_paths.push(path);
                images.push(image);
            } else {
                files.push(path);
            }
        }
        if !images.is_empty() {
            let c = self.composer.as_mut().unwrap();
            c.cancel_body_ime(cx);
            if cx.gfx().is_some_and(|gfx| c.drop_body_images(gfx, area, at, images)) {
                c.sync_body();
                self.focus.focus(Fid::Comp(CPart::Body));
                self.focus.pointer_used();
                self.upload_template_images(cx);
                self.ghost_refresh();
            } else {
                files.extend(image_paths);
            }
        }
        if !files.is_empty() { self.compose_attach_paths(cx, None, files); }
    }

    pub(super) fn file_drop_refusal_rect(&self, p: &mut Painter, w: f32, h: f32) -> Option<Rect> {
        let note = self.file_drop.refusal?;
        let width = (w - 32.0).min(p.measure(Face::Ui, self.m.text, note) + 28.0);
        let text_width = (width - 28.0).max(1.0);
        let height = p.paragraph_height(Face::Ui, self.m.text, text_width, note) + 16.0;
        Some(Rect::new((w - width) / 2.0, h - height - 16.0, width, height))
    }

    pub(super) fn draw_file_drop_refusal(&mut self, p: &mut Painter, w: f32, h: f32) {
        self.ov.drop_refusal = self.file_drop_refusal_rect(p, w, h);
        let (Some(note), Some(rect)) = (self.file_drop.refusal, self.ov.drop_refusal) else { return };
        let text_width = (rect.w - 28.0).max(1.0);
        let pal = self.col.pal;
        p.frame(rect, self.m.radius, pal.popup, pal.popup_line);
        p.paragraph(Face::Ui, self.m.text, rect.x + 14.0, rect.y + 8.0, text_width, note, pal.text);
    }

    /// Inject the payload of a host drop for private-desktop probes.
    pub(super) fn file_drop_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        let Some((first, rest)) = rest.split_once(' ') else { return "usage: drop-files X Y PATH|PATH or drop-files default PATH".into() };
        let (at, paths) = if first == "default" { (None, rest) } else {
            let Some((y, paths)) = rest.split_once(' ') else { return "error missing drop coordinates or files".into() };
            let (Ok(x), Ok(y)) = (first.parse::<f32>(), y.parse::<f32>()) else { return "error invalid drop coordinates".into() };
            (Some((x, y)), paths)
        };
        let paths = paths.split('|').filter(|p| !p.is_empty()).map(PathBuf::from).collect();
        self.files_dropped(cx, DropSource::Host, at, paths).unwrap_or("ok").into()
    }
}

fn drop_image(path: &Path) -> Option<crate::rte::model::ImageData> {
    let name = path.file_name()?.to_string_lossy();
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico") { return None; }
    let (file, meta) = crate::local_file::open(path).ok()?;
    let limit = crate::jmap::DEFAULT_MAX_UPLOAD;
    if meta.len() > limit as u64 { return None; }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > limit { return None; }
    crate::rte::dropped_image(bytes, &name)
}

fn check_new_attachments(paths: &[PathBuf]) -> Result<(), String> {
    let mut failures = Vec::new();
    for path in paths {
        match crate::local_file::metadata(path) {
            Ok(_) => return Ok(()),
            Err(error) => {
                let name = path.file_name().map_or_else(|| "file".into(), |name| name.to_string_lossy());
                failures.push(format!("{name} ({error})"));
            }
        }
    }
    Err(failures.join(", "))
}

fn regular_paths(paths: Vec<PathBuf>) -> (Vec<PathBuf>, String) {
    let mut notes = Vec::new();
    let files = paths.into_iter().filter(|path| {
        let Err(e) = crate::local_file::metadata(path) else { return true };
        let note = if e.kind() == std::io::ErrorKind::InvalidInput { e.to_string() }
            else { "Could not read a dropped file.".into() };
        if !notes.contains(&note) { notes.push(note); }
        false
    }).collect();
    (files, notes.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_geometry_routes_mail_drops_to_the_composer_or_parked_chip() {
        let reply = Rect::new(665.0, 40.0, 615.0, 720.0);
        let chip = Rect::new(297.0, 766.0, 160.0, 28.0);
        let route = |at, composer| destination(RailItem::Mail, at, composer, [(42, chip)].into_iter(), None);
        assert_eq!(route(Some((745.0, 420.0)), Some(reply)), Destination::Composer);
        assert_eq!(route(None, Some(reply)), Destination::Composer);
        assert_eq!(route(Some((315.0, 776.0)), Some(reply)), Destination::Parked(42));
        assert_eq!(route(Some((315.0, 100.0)), Some(reply)), Destination::Guide);
        assert_eq!(route(Some((745.0, 420.0)), None), Destination::NewMessage);
        assert_eq!(route(None, None), Destination::NewMessage);
    }

    #[test]
    fn positioned_view_imports_and_positionless_view_defaults() {
        let point = Some((600.0, 330.0));
        let route = |view, at| destination(view, at, None, std::iter::empty(), None);
        assert_eq!(route(RailItem::Calendar, point), Destination::Calendar);
        assert_eq!(route(RailItem::Contacts, point), Destination::Contacts);
        assert_eq!(route(RailItem::Calendar, None), Destination::Calendar);
        assert_eq!(route(RailItem::Contacts, None), Destination::Contacts);
        let mut page = Page::new(false);
        page.cwd = "current-folder".into();
        for at in [point, None] {
            assert_eq!(destination(RailItem::Files, at, None, std::iter::empty(), Some(&page)),
                Destination::Folder("current-folder".into()));
        }
        for view in [RailItem::Calendar, RailItem::Contacts, RailItem::Files] {
            let composer = Rect::new(665.0, 40.0, 615.0, 720.0);
            assert_eq!(destination(view, None, Some(composer), std::iter::empty(), Some(&page)),
                Destination::Composer);
        }
    }

    #[test]
    fn late_leave_from_another_native_surface_does_not_clear_the_outline() {
        let mut ui = DropUi::default();
        let a = DropSource::Web(1);
        let b = DropSource::Web(2);
        assert!(ui.hover(DropSource::Host, true));
        assert!(!ui.hover(DropSource::Host, true), "one enter per dragged path");
        assert!(!ui.hover(a, true));
        assert!(!ui.hover(DropSource::Host, false));
        assert!(!ui.hover(b, true));
        assert!(!ui.hover(a, false));
        assert!(ui.hover(b, false));
        assert!(!ui.hovered());
    }

    #[test]
    fn a_switch_and_pending_quit_have_distinct_refusal_notes() {
        let mut shell = Shell::new(true);
        shell.session = Session::Demo { account: 0 };
        shell.switching = true;
        assert!(shell.file_drop_refusal().unwrap().contains("account change"));
        shell.switching = false;
        shell.comp.quitting = true;
        assert!(shell.file_drop_refusal().unwrap().contains("mdmail is closing"));
    }

    #[test]
    fn batches_keep_regular_paths_and_import_only_the_matching_extension() {
        let calendar = PathBuf::from("docs/mockups/assets/team-offsite.ics");
        let (kept, note) = regular_paths(vec!["docs/mockups/assets".into(), calendar.clone()]);
        assert_eq!(kept, vec![calendar]);
        assert_eq!(note, crate::local_file::FOLDER);
        let paths = || ["a.VCF", "b.IcS", "c.ics.txt", "d.vcf"].into_iter().map(PathBuf::from).collect();
        assert_eq!(import_paths(paths(), "ics"), (vec![PathBuf::from("b.IcS")], true));
        assert_eq!(import_paths(paths(), "vcf"), (vec![PathBuf::from("a.VCF"), PathBuf::from("d.vcf")], true));
    }
}
