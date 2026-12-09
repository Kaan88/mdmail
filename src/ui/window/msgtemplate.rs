//! "Save as template…" on a message (Bulwark 1.22.2, components/templates/save-as-template-flow.tsx):
//! a name, started from the subject without its Re:/Fwd: prefixes, and Save. The message's body
//! without its quoted original becomes one of the user's templates, kept with the login the
//! message is in; a message of the user's own also keeps its recipients. The template editor in
//! Settings is where details (category, favourite) are set afterwards.
use super::*;
use crate::ui::composer_dialog::{Action as DialogAction, Dialog};
use mdshared_ui::theme::Palette;

/// The name dialog and the message it was opened for.
pub struct TplUi {
    dialog: Dialog,
    msg: Arc<Value>,
    /// The folder the message was opened in (a message in Sent or Drafts is the user's own).
    folder: String,
    client: Option<Arc<jmap::Client>>,
}

impl Shell {
    /// Whether the open message can be saved as a template: the demo, or a connected login whose
    /// server keeps metadata.
    pub(super) fn can_save_template(&self) -> bool {
        self.demo || self.reader_client().is_some_and(|c| crate::templates::supported(&c))
    }

    pub(super) fn tpl_modal(&self) -> bool { self.tpl.is_some() }

    /// The name field's input method rectangle while the dialog is up.
    pub(super) fn tpl_ime(&self) -> Option<Rect> { self.tpl.as_ref().and_then(|t| t.dialog.ime_rect()) }

    /// "Save as template…" on the open message: asks for the name.
    pub(super) fn save_message_as_template(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(m) = self.rx.msg.clone() else { return };
        if matches!(self.session, Session::Live { .. }) && self.reader_client().is_none() {
            self.status = "That account is not connected.".as_warning();
            return;
        }
        let name = crate::reader::strip_subject_prefixes(m["subject"].as_str().unwrap_or(""));
        let client = self.reader_client();
        self.tpl = Some(TplUi { dialog: Dialog::save(&name), msg: m, folder: self.open.clone().unwrap_or_default(), client });
        cx.request_redraw_all();
    }

    pub(super) fn tpl_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        let Some(t) = self.tpl.as_mut() else { return false };
        if matches!(event, Event::Focus(_) | Event::Resize { .. } | Event::Scale(_) | Event::CloseRequested | Event::Theme { .. } | Event::Contrast { .. } | Event::Wake(_)) { return false; }
        match t.dialog.event(cx, event) {
            DialogAction::Cancel => self.tpl = None,
            DialogAction::Save(name) if !name.is_empty() => self.tpl_save(cx, &name),
            _ => {}
        }
        cx.request_redraw_all();
        true
    }

    pub(super) fn draw_tpl(&mut self, p: &mut Painter, pal: &Palette, window: Rect, hc: bool) {
        if let Some(t) = self.tpl.as_mut() { t.dialog.draw(p, pal, window, hc); }
    }

    fn tpl_save(&mut self, cx: &mut Cx<'_, Msg>, name: &str) {
        let Some(t) = self.tpl.take() else { return };
        let from = t.msg["from"][0]["email"].as_str().unwrap_or("").to_lowercase();
        let role = mail::mailbox_role(&t.folder);
        let own = matches!(role.as_str(), "sent" | "drafts") || (!from.is_empty() && crate::own_addresses().iter().any(|a| a.to_lowercase() == from));
        let name = name.to_string();
        match (&self.session, t.client) {
            (Session::Live { .. }, Some(c)) => {
                let guard = c.clone();
                let (m, id) = (t.msg, self.shown_id());
                self.status = Status::info("Saving template…");
                crate::writeq::other(crate::writeq::global(), &c, move |c| {
                    // the list has the head of a long message only
                    let m = if crate::reader::displayed_truncated(&m) {
                        crate::reader::fetch_full_body(c, &id, &m).map(|(full, _)| full)?
                    } else { (*m).clone() };
                    let (fields, dropped) = crate::tplflow::message_fields(&m, own, &name);
                    crate::tplflow::save_fields(c, &fields, dropped)
                }, move |result| { post::hop(move |sh, cx| {
                    if sh.is_live(&guard) { sh.status = match result { Ok(m) => Status::success(m), Err(e) => Status::error(e) }; }
                    cx.request_redraw_all();
                }); });
            }
            (Session::Demo { .. }, _) => {
                let (fields, dropped) = crate::tplflow::message_fields(&t.msg, own, &name);
                match crate::templates::build(None, &fields, "1970-01-01T00:00:00.000Z", || "demo-template".into()) {
                    Ok(entry) => {
                        self.demo_out.templates.insert(0, entry);
                        self.status = Status::success(if dropped { "Saved as template (inline images omitted)" } else { "Saved as template" });
                    }
                    Err(e) => self.status = Status::error(e),
                }
            }
            _ => {}
        }
        cx.request_redraw_all();
    }

    /// The id the open message is read by.
    fn shown_id(&self) -> String {
        self.rx.shown_row.clone().unwrap_or_default()
    }
}
