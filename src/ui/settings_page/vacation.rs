//! Out-of-office presentation. VacationResponse and Sieve writes stay in server_settings.

use super::*;
use crate::server_settings::{Cache, VACATION_DRAFT_FIRST, row, sel, vac_current, vac_switch_pending, vacation_draft_dirty};
use crate::rte::{html, layout, model};

// Empty in-card note rows reserve vertical space inside the section's white box.
/// A note row's height, as the form makes it (`registry::metrics`).
const SPACE_HEIGHT: f32 = super::rd::NOTE_ROW;
const PREVIEW_INSET: f32 = 14.0;
const PREVIEW_TEXT_PAD: f32 = 12.0;

const SUBJECT: &str = "server.vacation.subject";
const TEXT: &str = "server.vacation.textBody";
const HTML: &str = "server.vacation.htmlBody";
const TEMPLATE: &str = "server.vacation.template";
const USE_TEMPLATE: &str = "server.vacation.useTemplate";
const TEMPLATE_SAMPLE: &str = "vacation.templateSample";
const TEMPLATE_TOGGLE: &str = "vacation.templateToggle";
const TEMPLATE_CANCEL: &str = "vacation.templateCancel";
const PREVIEW: &str = "vacation.replyPreview";
pub(super) const PREVIEW_PANEL: &str = "vacation.previewPanel";
const SPACE: &str = "vacation-space";
const FORWARD_ON: &str = "server.vacation.forwardEnabled";
pub(super) const FORWARD_TO: &str = "server.vacation.forwardTo";
pub(super) const INVALID_FORWARD: &str = "Enter a valid email address before saving forwarding.";
const FORWARD_SAVE: &str = "server.vacation.forwardSave";
const SAVE_MESSAGE: &str = "server.vacation.saveMessage";
const SAVE_AND_SWITCH: &str = "server.vacation.saveAndSwitch";
const DISCARD_MESSAGE: &str = "server.vacation.discardMessage";
const OFFLINE_NOTICE: &str = "Sign in to set an automatic reply";
const STILL_RUNNING: &str = "server.vacation.retry";
const REPLY_ON: &str = "server.vacation.isEnabled";

pub(crate) fn rows(k: &Cache, out: Vec<SettingRow>) -> Vec<SettingRow> {
    rows_at(k, out, chrono::Utc::now(), crate::vacation::user_tz())
}

fn rows_at(k: &Cache, mut out: Vec<SettingRow>, now: chrono::DateTime<chrono::Utc>, tz: crate::zone::Tz) -> Vec<SettingRow> {
    use crate::vacation as vac;
    out.push(row("section", "", "Out of office", "Sends an automatic reply to people who write to you while you are away.", "", false));
    // another account's reply is never shown (an edit would write it to this one)
    // still being read; a failed read says so above and is never "Loading…" for good
    let Some(v) = k.vacation.as_ref().filter(|_| vac_current(k)) else {
        if k.error.is_empty() { out.push(row("value", "", "Loading…", "", "", false)); }
        return out;
    };
    let f = k.vac_filters.clone().unwrap_or_default();
    if k.vac_off_failed && v["isEnabled"] != true && f.includes_vacation {
        // switching off reached the server, but the filters script still includes its vacation
        // script (an edit not written yet is not a failure: the script still has it until then)
        out.push(row("button", "server.vacation.retry", "Still running", "The reply is off here, but the filters script still sends it: switching it off there did not go through. It is tried again with your next change.", "Retry", false));
    }
    if f.not_running {
        out.push(row("value", "", "Not running yet", "Forwarding or reply recipients are stored, but the server's own vacation script took over. Switch the reply off and on to set it right.", "", false));
    }
    let period = vac::period_state(v["fromDate"].as_str(), v["toDate"].as_str(), now);
    let reply_on = v["isEnabled"] == true;
    let (reply_desc, reply_badge) = match (&period, reply_on) {
        (vac::PeriodState::Ended(u), true) => (format!("The reply ended on {}.", vac::show_moment(u, tz)), "Ended"),
        (vac::PeriodState::Scheduled(s), true) => (format!("The reply starts on {}.", vac::show_moment(s, tz)), "Scheduled"),
        (_, true) => ("On while the dates below apply (or always, without dates).".into(), "Active"),
        (_, false) => ("On while the dates below apply (or always, without dates).".into(), "Off"),
    };
    out.push(row("toggle", "server.vacation.isEnabled", "Automatic reply", &reply_desc, reply_badge, reply_on));
    if f.audience_available && !k.vac_domains.is_empty() {
        let opts = ["Everyone".to_string(), format!("Only people at {}", k.vac_domains.join(", ")), "Only people outside those domains".to_string()];
        let opts: Vec<&str> = opts.iter().map(String::as_str).collect();
        let mut audience = sel("server.vacation.audience", "Reply to", &opts, vac::audience_choice(f.audience.as_ref()));
        audience.desc = "Limit who receives the automatic reply.".into();
        out.push(audience);
    }
    let day = |key: &str, typed: &Option<String>| typed.clone().unwrap_or_else(|| v[key].as_str().map(|d| vac::show_moment(d, tz)).unwrap_or_default());
    let note = |pending: bool, hint: &str| if pending { "Not saved yet: the end must be after the start, and both must be dates.".to_string() } else { hint.to_string() };
    out.push(row("text", "server.vacation.fromDate", "From (optional)", &note(k.vac_from_pending, "YYYY-MM-DD or YYYY-MM-DD HH:MM (local)."), &day("fromDate", &k.vac_from_txt), false));
    out.push(row("text", "server.vacation.toDate", "Until (optional)", &note(k.vac_to_pending, "YYYY-MM-DD or YYYY-MM-DD HH:MM."), &day("toDate", &k.vac_to_txt), false));
    out.push(row("section", "", "Message", "The subject and text sent in your automatic reply.", "", false));
    template_rows(k, v, &mut out);
    let msg = k.vac_message.as_ref().unwrap_or(v);
    out.push(row("text", "server.vacation.subject", "Subject", "Leave empty to reuse the original subject.", msg["subject"].as_str().unwrap_or(""), false));
    out.push(row("textarea", "server.vacation.textBody", "Message", "Plain text. Editing it replaces the formatted version.", msg["textBody"].as_str().unwrap_or(""), false));
    out.push(row("textarea", "server.vacation.htmlBody", "Message (HTML)", "Basic formatting and http, https and mailto links. Plain text is made from this.", msg["htmlBody"].as_str().unwrap_or(""), false));
    if vacation_draft_dirty(k) {
        out.push(row("button", "server.vacation.saveMessage", "Unsaved message", VACATION_DRAFT_FIRST, "Save message", false));
        if let Some(on) = k.vac_message_switch.filter(|_| vac_switch_pending(k)) {
            let label = if on { "Save message and turn on" } else { "Save message and turn off" };
            out.push(row("button", "server.vacation.saveAndSwitch", "", "Confirms the message and automatic reply change together.", label, false));
        }
        out.push(row("button", "server.vacation.discardMessage", "", "", "Discard edits", false));
    }
    out.push(row("button", PREVIEW, "Reply preview", "See how your reply will look to recipients.", "Show preview", false));
    if f.forward_available {
        out.push(row("section", "", "Forward while away", "Forwards incoming mail during the dates above. Spam is skipped.", "", false));
        let (fwd_desc, fwd_badge) = match (&period, k.fwd_enabled) {
            (vac::PeriodState::Ended(u), true) => (format!("Forwarding ended on {}.", vac::show_moment(u, tz)), "Ended"),
            (vac::PeriodState::Scheduled(s), true) => (format!("Forwarding starts on {}.", vac::show_moment(s, tz)), "Scheduled"),
            (_, true) => ("Runs on the server while the dates above apply.".into(), "Active"),
            (_, false) => ("Runs on the server while the dates above apply.".into(), "Off"),
        };
        out.push(row("toggle", "server.vacation.forwardEnabled", "Forward messages", &fwd_desc, fwd_badge, k.fwd_enabled));
        let stored = f.forward.as_ref().and_then(|f| f["to"].as_str());
        let dirty = k.fwd_typed && k.fwd_to != stored.unwrap_or("");
        let hint = if dirty && stored.is_none() && !k.fwd_enabled {
            "Not stored yet: it is saved when you switch forwarding on."
        } else if dirty {
            "Not saved yet: press Save forwarding."

        } else {
            "Type the address, then press Save forwarding."
        };
        out.push(row("text", FORWARD_TO, "Forward to", hint, &k.fwd_to, dirty));
        out.push(row("button", FORWARD_SAVE, "", "", "Save forwarding", false));
        if dirty {
            out.push(row("button", "server.vacation.forwardDiscard", "Unsaved forwarding address", "", "Discard", false));
        }
        out.push(row("toggle", "server.vacation.forwardKeep", "Keep in inbox",
            "When off, forwards only and skips filters.", "", k.fwd_keep));
    }
    out
}

pub(crate) fn demo_rows(k: &Cache) -> Vec<SettingRow> {
    let mut rows = vec![row("value", "", OFFLINE_NOTICE,
        "The automatic reply is stored on your mail server. Sign in to change it.", "", false)];
    rows.push(row("section", "", "Template preview", "Built-in starting points available once signed in.", "", false));
    template_rows(k, &Value::Null, &mut rows);
    rows
}

pub(crate) fn template_rows(k: &Cache, v: &Value, out: &mut Vec<SettingRow>) {
    let index = k.vac_template.min(crate::vacation::MESSAGE_TEMPLATES.len() - 1);
    out.push(sel("server.vacation.template", "Out-of-office template", &crate::vacation::MESSAGE_TEMPLATES, index as i32));
    if let Some((subject, body)) = crate::vacation::message_template(index, v) {
        out.push(row("vacation-template", TEMPLATE_SAMPLE, "Template preview", &subject, &body, false));
        if !k.demo {
            out.push(row("button", USE_TEMPLATE, "Fill the subject and message", "", "Use template", false));
        }
    }
}


#[derive(Default)]
pub(super) struct View {
    templates: bool,
    pub(super) preview_open: bool,
    preview: Preview,
    pending_focus: Option<&'static str>,
    editors: Vec<(usize, Rect)>,
}

#[derive(Default)]
struct Preview {
    subject: String,
    body: String,
    doc: Option<model::Doc>,
    layout: layout::View,
    geometry: Option<(f32, f32)>,
}

impl Preview {
    fn update(&mut self, subject: &str, text: &str, html: &str) {
        let rendered = preview_html(text, html);
        self.subject = if subject.trim().is_empty() { "Reuses the sender’s subject".into() } else { subject.into() };
        if self.body != rendered || self.doc.is_none() {
            self.doc = Some(model::Doc { blocks: html::import(&rendered) });
            self.body = rendered;
            self.geometry = None;
        }
    }

    fn layout(&mut self, width: f32, size: f32) {
        if self.geometry != Some((width, size)) {
            if let Some(doc) = &self.doc {
                // The preview never resolves images or follows links.
                self.layout.build(doc, width, size, &|_| None);
            }
            self.geometry = Some((width, size));
        }
    }

    fn draw(&self, p: &mut Painter, pal: &Palette, frame: Rect, size: f32) {
        p.frame(frame, 6.0, pal.pane, pal.line);
        // the word measured, the subject after it
        let word = p.measure(Face::Ui, size - 2.0, "Subject").ceil();
        p.text(Face::Ui, size - 2.0, frame.x + 12.0, frame.y + 16.0, "Subject", pal.muted, word);
        let x = frame.x + 12.0 + word + 8.0;
        p.text(Face::Semibold, size, x, frame.y + 16.0, &self.subject, pal.text, (frame.right() - 12.0 - x).max(0.0));
        p.fill(Rect::new(frame.x + 12.0, frame.y + 32.0, (frame.w - 24.0).max(0.0), 1.0), pal.line);
        let Some(doc) = &self.doc else { return };
        let x = frame.x + PREVIEW_TEXT_PAD;
        let y = frame.y + 41.0;
        let clip = p.clip(Rect::new(x, y, preview_text_width(frame.w), (frame.bottom() - y).max(0.0)));
        let painted = self.layout.paint(doc, &model::Sel::default(), false, size);
        for b in painted.back.iter().chain(&painted.front) {
            let colour = match b.role {
                layout::Role::Line => pal.line,
                layout::Role::CodeBg => pal.field,
                layout::Role::Accent => pal.accent,
                _ => continue,
            };
            p.rbox(Rect::new(x + b.x, y + b.y, b.w, b.h), b.radius, colour);
        }

        for t in painted.texts {
            let colour = if t.role == layout::Role::Link { pal.accent } else { pal.text };
            draw_run(p, x, y, &t, colour);
        }
        p.restore(clip);
    }
}

fn preview_frame_width(column_width: f32) -> f32 { (column_width - 2.0 * PREVIEW_INSET).max(1.0) }

fn preview_text_width(frame_width: f32) -> f32 { (frame_width - 2.0 * PREVIEW_TEXT_PAD).max(1.0) }

fn preview_html(text: &str, html: &str) -> String {
    let allowed = crate::vacation::sanitize_html(html);
    let body = if allowed.trim().is_empty() {
        crate::vacation::text_to_paragraph_html(if text.trim().is_empty() { "No message yet." } else { text })
    } else { allowed };
    crate::mailview::sanitize_mail_html_opts(&body, false)
}

pub(super) fn advanced_key(key: &str) -> bool { key == HTML }

pub(super) fn placeholder(key: &str) -> &'static str {
    match key {
        SUBJECT => "Out of office",
        "server.vacation.fromDate" => "Start immediately",
        "server.vacation.toDate" => "Until turned off",
        FORWARD_TO => "colleague@example.com",
        _ => "",
    }
}

pub(super) fn form_row(id: u32, row: &SettingRow) -> Option<Row> {
    match row.kind.as_str() {
        SPACE | "vacation-template" | "vacation-preview" => Some(Row::text(NOTE_ID | id, String::new(), String::new())),
        "vacation-forward-save" => None,
        "textarea" if inline_editor(&row.key) => Some(Row::action(id, &row.label, "Edit…")),
        _ => None,
    }
}

pub(super) fn inline_editor(key: &str) -> bool { matches!(key, TEXT | HTML) }

fn append_space(rows: &mut Vec<SettingRow>, key: &str, count: usize) {
    rows.extend((0..count).map(|_| row(SPACE, "", "", "", key, false)));
}

fn spacing(row: &SettingRow, key: &str) -> bool { row.kind == SPACE && row.text == key }

fn notice(row: &SettingRow) -> bool {
    row.key == STILL_RUNNING || matches!(row.label.as_str(), "Not running yet" | "Could not load from the server" | OFFLINE_NOTICE)
}

pub(super) fn draws_own_help(row: &SettingRow) -> bool {
    notice(row) || matches!(row.key.as_str(), SAVE_MESSAGE | SAVE_AND_SWITCH | DISCARD_MESSAGE)
}

impl Page {
    pub(super) fn vacation_preview_data(&mut self, rows: &[SettingRow]) {
        if self.vacation_view.preview_open && rows.iter().any(|r| r.key == PREVIEW) {
            let value = |key| rows.iter().find(|r| r.key == key).map(|r| r.text.as_str()).unwrap_or("");
            self.vacation_view.preview.update(value(SUBJECT), value(TEXT), value(HTML));
        }
    }

    pub(super) fn prepare_vacation(&mut self, rows: &mut Vec<SettingRow>, searching: bool) {
        let live = rows.iter().any(|r| r.key == REPLY_ON || r.key == SUBJECT || r.key == USE_TEMPLATE);
        let template_open = self.vacation_view.templates || searching || !live;
        let template_exists = rows.iter().any(|r| r.key == TEMPLATE);
        let picker_open = self.vacation_view.templates && !searching && rows.iter().any(|r| r.key == USE_TEMPLATE);
        let mut visible = Vec::new();
        for mut row in rows.drain(..) {
            let key = row.key.clone();
            if row.kind == "section" && row.label == "Message" && template_exists {
                visible.push(row);
                // the open picker ends with its own Cancel and Use template (its footer): no
                // second Cancel above it, as a New form has no New while it is open
                if picker_open { continue; }
                let button_text = if searching { "Templates" } else if template_open { "Cancel" } else { "Use template…" };
                visible.push(super::row_of("button", TEMPLATE_TOGGLE.into(), "Message template",
                    "Start from a built-in out-of-office message.", button_text));
                continue;
            }
            if matches!(key.as_str(), TEMPLATE | TEMPLATE_SAMPLE | USE_TEMPLATE) && !template_open { continue; }
            if key == FORWARD_SAVE && !searching {
                self.vacation_forward_row(&mut row);
            }
            if key == PREVIEW && self.vacation_view.preview_open { row.text = "Hide preview".into(); }
            let notice = notice(&row).then(|| row.label.clone());
            visible.push(row);
            if let Some(label) = notice { append_space(&mut visible, &label, 1); }
            if inline_editor(&key) {
                append_space(&mut visible, &key, if key == HTML { 2 } else { 3 });
            }
            if key == TEMPLATE_SAMPLE { append_space(&mut visible, &key, 2); }
            if key == USE_TEMPLATE && !searching {
                visible.push(super::row_of("button", TEMPLATE_CANCEL.into(), "", "", "Cancel"));
            }
            if key == PREVIEW && self.vacation_view.preview_open {
                visible.push(super::row_of("vacation-preview", PREVIEW_PANEL.into(), "", "", ""));
                append_space(&mut visible, PREVIEW_PANEL, 3);
            }
        }
        *rows = visible;
    }

    pub(super) fn vacation_action(&mut self, key: &str, press: Option<ControlPress>) -> Option<Act> {
        match key {
            TEMPLATE_TOGGLE if !self.query.is_empty() => {
                self.vacation_view.templates = true;
                self.find.field_mut().set_text("");
                self.search("");
                self.vacation_view.pending_focus = Some(TEMPLATE);
                Some(Act::Redraw)
            }
            TEMPLATE_TOGGLE | TEMPLATE_CANCEL => {
                self.vacation_view.templates = key != TEMPLATE_CANCEL && !self.vacation_view.templates;
                self.vacation_view.pending_focus = Some(if self.vacation_view.templates { TEMPLATE } else { TEMPLATE_TOGGLE });
                self.load();
                Some(Act::Redraw)
            }
            USE_TEMPLATE => {
                self.vacation_view.templates = false;
                self.vacation_view.pending_focus = Some(SAVE_MESSAGE);
                Some(Act::Button(key.into()))
            }
            FORWARD_TO if matches!(press, Some(ControlPress { slot: Slot::Button, .. })) => {
                Some(Act::Button(FORWARD_SAVE.into()))
            }
            _ => None,
        }
    }

    pub(crate) fn toggle_vacation_preview(&mut self) {
        if self.row_by_key(settings::page::VACATION, PREVIEW).is_some() {
            self.vacation_view.preview_open = !self.vacation_view.preview_open;
            self.load();
        }
    }

    /// The out-of-office message holds edits not saved (its subject or text typed, in its
    /// fields or in the text's open editor): Use template, pressed or by Ctrl+S, asks before it
    /// replaces them (Replace / Cancel).
    pub(crate) fn vacation_message_changed(&self) -> bool {
        self.lines.as_ref().is_some_and(|l| l.tab == settings::page::VACATION && inline_editor(&l.key) && l.dirty())
            || self.srv.as_ref().is_some_and(|cache| {
                let k = cache.lock().unwrap_or_else(|e| e.into_inner());
                crate::server_settings::vac_current(&k) && crate::server_settings::vacation_draft_dirty(&k)
            })
    }

    /// Use template is asked about first: the picker stays open, the keyboard on its Use template.
    pub(crate) fn vacation_keep_picker(&mut self) {
        self.vacation_view.templates = true;
        self.vacation_view.pending_focus = Some(USE_TEMPLATE);
        self.load();
    }

    /// Use template was answered Replace: the picker closes as its press closes it, the
    /// keyboard on Save message; the text's editor, when open, goes with the text it held.
    pub(crate) fn vacation_template_replaced(&mut self) {
        self.vacation_view.templates = false;
        self.vacation_view.pending_focus = Some(SAVE_MESSAGE);
        if self.lines.as_ref().is_some_and(|l| l.tab == settings::page::VACATION && inline_editor(&l.key)) { self.lines = None; }
    }

    pub(crate) fn vacation_reveal_unsaved(&mut self) {
        self.vacation_view.pending_focus = Some(SAVE_AND_SWITCH);
    }


    fn vacation_forward_row(&self, row: &mut SettingRow) {
        let inline = self.form_width >= 510.0;
        row.kind = if inline { "vacation-forward-save" } else { "button" }.into();
        row.label = if inline { "" } else { "Forwarding address" }.into();
    }

    pub(super) fn vacation_layout(&mut self, p: &mut Painter, body: Rect, size: f32) {
        if let Some(i) = self.row_by_key(settings::page::VACATION, FORWARD_SAVE).filter(|_| self.query.is_empty()) {
            let mut row = self.rows[i].clone();
            self.vacation_forward_row(&mut row);
            if row.kind != self.rows[i].kind {
                let mut rows = self.rows.clone();
                rows[i] = row;
                self.set_shown_rows(rows);
            }
        }
        if let Some(i) = self.row_by_key(settings::page::VACATION, PREVIEW_PANEL) {
            let preview = &mut self.vacation_view.preview;
            preview.layout(preview_text_width(preview_frame_width(self.form_width)), size);
            let reserve = ((preview.layout.height + 65.0) / SPACE_HEIGHT).ceil().max(2.0) as usize;
            let end = i + 1 + self.rows[i + 1..].iter().take_while(|r| spacing(r, PREVIEW_PANEL)).count();
            if end - i != reserve {
                let mut rows = self.rows.clone();
                let mut spaces = Vec::new();
                append_space(&mut spaces, PREVIEW_PANEL, reserve - 1);
                rows.splice(i + 1..end, spaces);
                self.set_shown_rows(rows);
            }
        }
        if let Some(key) = self.vacation_view.pending_focus.take() {
            if let Some(i) = self.row_by_key(settings::page::VACATION, key) {
                self.form.layout(p, body);
                self.form.focus_row(self.control_id(i));
                if key == SAVE_AND_SWITCH {
                    self.kb = true;
                    if let Some(rect) = self.row_rect_for_key(DISCARD_MESSAGE) {
                        let spill = rect.bottom() + 12.0 - body.bottom();
                        if spill > 0.0 { self.form.wheel(body.cx(), body.cy(), spill); }
                    }
                }
            }
        }
    }

    pub(super) fn vacation_forward_inline(&self) -> bool {
        self.rows.iter().any(|row| row.kind == "vacation-forward-save")
    }

    fn forward_draft<'a>(&'a self, row: &'a SettingRow) -> Option<&'a str> {
        let pending = self.pending.as_ref().filter(|draft| draft.key == FORWARD_TO).map(|draft| draft.text.trim());
        (row.key == FORWARD_TO && (row.on || pending.is_some_and(|text| text != row.text)))
            .then(|| pending.unwrap_or(&row.text))
    }

    pub(super) fn vacation_forward_help<'a>(&self, row: &'a SettingRow) -> &'a str {
        match self.forward_draft(row) {
            Some(address) if !address.is_empty() && !crate::server_settings::forward_usable(address) => INVALID_FORWARD,
            Some(_) if !row.on => "Press Save forwarding to apply this address.",
            _ => &row.desc,
        }
    }

    pub(super) fn vacation_editor_at(&self, x: f32, y: f32) -> Option<usize> {
        if self.tab_id() != settings::page::VACATION || !self.form.body_rect().contains(x, y) { return None; }
        self.vacation_view.editors.iter().find(|(_, rect)| rect.contains(x, y)).map(|(i, _)| *i)
    }

    pub(crate) fn vacation_uses_inline_editor(&self) -> bool {
        self.tab_id() == settings::page::VACATION
            && self.lines.as_ref().is_some_and(|l| inline_editor(&l.key)
                && self.rows.iter().any(|row| row.key == l.key))
    }

    fn vacation_caption_end(&self, i: usize) -> usize {
        i + self.wrapped_for_row(&self.rows[i]).map_or(0, |layout| layout.help_rows)
    }

    pub(super) fn vacation_reveal_caret(&mut self, p: &mut Painter, body: Rect, text: f32) {
        let Some(lines) = self.lines.as_ref() else { return };
        let Some(i) = self.row_by_key(settings::page::VACATION, &lines.key) else { return };
        let caption = self.vacation_caption_end(i);
        let extra = self.rows[caption + 1..].iter().take_while(|item| spacing(item, &lines.key)).count();
        self.form.layout(p, body);
        let Some(row) = self.row_rect_of(caption) else { return };
        let Some(last) = self.row_rect_of(caption + extra) else { return };
        let frame = editor_frame(self.form.column_rect(), row, last.bottom(), true);
        let l = self.lines.as_mut().unwrap();
        let area = l.text_area(p, frame.inset(7.0), text, true);
        if let Some(caret) = l.area.caret_line_box(p.gfx, area) {
            let dy = reveal_delta(caret, body);
            if dy != 0.0 { self.form.wheel(body.cx(), body.cy(), dy); }
        }
    }

    pub(super) fn vacation_draw(&mut self, p: &mut Painter, pal: &Palette, body: Rect, m: &Metrics, caret_on: bool) {
        let column = self.form.column_rect();
        let card = card_fill(pal);
        let clip = p.clip(body);
        let mut editor = None;
        let mut editors = Vec::new();
        let unsaved_left = self.rows.iter().enumerate()
            .filter(|(_, row)| matches!(row.key.as_str(), SAVE_MESSAGE | SAVE_AND_SWITCH | DISCARD_MESSAGE))
            .filter_map(|(i, _)| self.form_index(i).map(|index| self.form.control_rect(index).x - 7.0))
            .fold(column.right() - 1.0, f32::min);
        if let Some(lines) = self.lines.as_mut() {
            lines.rect = Rect::default();
            lines.save = Rect::default();
            lines.cancel = Rect::default();
        }
        for (i, row) in self.rows.iter().enumerate() {
            if row.kind == SPACE { continue; }
            let Some(r) = self.row_rect_of(i) else { continue };
            let space_key = if notice(row) { &row.label } else { &row.key };
            let caption = if inline_editor(&row.key) { self.vacation_caption_end(i) } else { i };
            let extra = self.rows[caption + 1..].iter().take_while(|item| spacing(item, space_key)).count();
            let bottom = self.row_rect_of(caption + extra).map_or(r.bottom(), |r| r.bottom());
            if bottom <= body.y || r.y >= body.bottom() { continue; }
            let full = Rect::new(column.x, r.y, column.w, bottom - r.y);
            if row.key == PREVIEW_PANEL {
                p.fill(Rect::new(r.x, r.y, r.w, (bottom - r.y - 1.0).max(0.0)), card);
                let well = Rect::new(column.x + PREVIEW_INSET, r.y + 4.0, preview_frame_width(column.w), (bottom - r.y - 10.0).max(1.0));
                self.vacation_view.preview.draw(p, pal, well, m.text);
            } else if row.key == TEMPLATE_SAMPLE {
                p.fill(Rect::new(r.x, r.y, r.w, (bottom - r.y - 1.0).max(0.0)), card);
                let well = Rect::new(column.x + 14.0, r.y + 4.0, (column.w - 28.0).max(1.0), (bottom - r.y - 10.0).max(1.0));
                p.frame(well, 6.0, pal.pane, pal.line);
                p.text(Face::Semibold, m.text, well.x + 12.0, well.y + 16.0, &row.desc, pal.text, (well.w - 24.0).max(0.0));
                draw_text(p, pal, Rect::new(well.x + 12.0, well.y + 29.0, (well.w - 24.0).max(0.0), (well.h - 36.0).max(0.0)), m.text, &row.text);
            } else if inline_editor(&row.key) {
                let caption_rect = self.row_rect_of(caption).unwrap_or(r);
                p.fill(Rect::new(r.x, caption_rect.bottom() - 1.0, r.w, (bottom - caption_rect.bottom() - 1.0).max(0.0)), card);
                let active = self.lines.as_ref().is_some_and(|l| l.key == row.key);
                let frame = editor_frame(full, caption_rect, full.bottom(), active);
                p.frame(frame, 6.0, pal.field, if active { pal.accent } else { pal.line });
                if active { editor = Some(frame); }
                else {
                    editors.push((i, frame));
                    let text = if !row.text.is_empty() { &row.text }
                        else if row.key == HTML { "<p>Thank you for your message.</p>" }
                        else { "Write your automatic reply…" };
                    draw_text(p, pal, frame.inset(7.0), m.text, text);
                }
            } else if matches!(row.key.as_str(), SUBJECT | FORWARD_TO | "server.vacation.fromDate" | "server.vacation.toDate") {
                if let Some(control) = self.control_rect_of(i, None) {
                    let left = Rect::new(r.x + 11.0, r.y + 3.0, (control.x - r.x - 22.0).max(0.0), r.h - 6.0);
                    let wrapped = self.is_wrapped_help(row);
                    let clip = p.clip(left);
                    p.fill(left, card);
                    let label_y = if wrapped { left.cy() } else { left.y + 11.0 };
                    // a label too long for the row, with its Unsaved badge, stands above it
                    // (`Page::label_rows`, `vacation_label_room`)
                    let stacked = self.wrapped_for_row(row).is_some_and(|l| l.label_rows > 0);
                    if !stacked {
                        p.text(super::rd::LABEL_FACE, super::rd::LABEL_SIZE, left.x + 3.0, label_y, &row.label, pal.text, left.w - 6.0);
                    }
                    if self.forward_draft(row).is_some() {
                        // after the label, measured; at the front of the row when the label stands above
                        let x = left.x + 3.0 + if stacked { 0.0 } else { p.measure(super::rd::LABEL_FACE, super::rd::LABEL_SIZE, &row.label).ceil() + 8.0 };
                        let w = badge_width(p, "Unsaved");
                        draw_badge(p, Rect::new(x, label_y - 9.0, w, 17.0), pal.text,
                            super::super::tokens::warn_fill(pal.dark), "Unsaved");
                    }
                    if !wrapped {
                        let note = self.vacation_forward_help(row);
                        let muted = if note == INVALID_FORWARD { super::super::tokens::danger_ink(pal) } else { pal.muted };
                        let help = self.scope_help(&row.key, note);
                        p.paragraph(Face::Ui, 10.5, left.x + 3.0, left.y + 20.0, (left.w - 6.0).max(1.0), help.as_deref().unwrap_or(note), muted);
                    }
                    p.restore(clip);
                }
            } else if matches!(row.key.as_str(), REPLY_ON | FORWARD_ON) {
                if let Some(control) = self.control_rect_of(i, None) {
                    // before the switch, in the room the label leaves it (`status_badge_room`)
                    let text = status_badge_text(row);
                    let fill = if text == "Active" { mdshared_ui::gfx::mix(card, super::super::tokens::SUCCESS, 0.24) } else { pal.field };
                    let w = badge_width(p, text);
                    draw_badge(p, Rect::new(control.x - 8.0 - w, control.cy() - 9.0, w, 18.0), pal.muted, fill, text);
                }
            } else if matches!(row.key.as_str(), SAVE_MESSAGE | SAVE_AND_SWITCH | DISCARD_MESSAGE) {
                let panel = Rect::new(full.x + 1.0, full.y, (unsaved_left - full.x - 1.0).max(0.0), full.h);
                let fill = mdshared_ui::gfx::mix(card, pal.accent, 0.09);
                p.fill(panel, fill);
                p.fill(Rect::new(panel.x, panel.y, 2.0, panel.h), pal.accent);
                let tail = Rect::new(panel.right(), full.y, (full.right() - 1.0 - panel.right()).max(0.0), full.h);
                if let Some(control) = self.control_rect_of(i, None) {
                    let gap = 3.0;
                    let top = (control.y - gap - tail.y).max(0.0);
                    let end = (control.bottom() + gap).min(tail.bottom());
                    p.fill(Rect::new(tail.x, tail.y, tail.w, top), fill);
                    p.fill(Rect::new(tail.x, end, tail.w, tail.bottom() - end), fill);
                    p.fill(Rect::new(tail.x, tail.y + top, (control.x - gap - tail.x).max(0.0), end - tail.y - top), fill);
                    let x = (control.right() + gap).min(tail.right());
                    p.fill(Rect::new(x, tail.y + top, (tail.right() - x).max(0.0), end - tail.y - top), fill);
                }
                if row.key == SAVE_MESSAGE {
                    p.text(Face::Semibold, 13.0, panel.x + 14.0, panel.cy() - 7.0, &row.label, pal.text, panel.w - 24.0);
                    // after the label, measured, where it fits
                    let x = panel.x + 14.0 + p.measure(Face::Semibold, 13.0, &row.label).ceil() + 8.0;
                    let w = badge_width(p, "Not saved");
                    if x + w <= panel.right() - 10.0 {
                        draw_badge(p, Rect::new(x, panel.cy() - 16.0, w, 18.0), pal.text, super::super::tokens::warn_fill(pal.dark), "Not saved");
                    }
                }
                p.text(Face::Ui, 11.5, panel.x + 14.0, panel.cy() + 9.0, &row.desc, pal.muted, panel.w - 24.0);
            } else if notice(row) {
                p.fill(Rect::new(r.x, r.bottom() - 1.0, r.w, (bottom - r.bottom() - 1.0).max(0.0)), card);
                let right = self.control_rect_of(i, None).filter(|_| row.kind == "button").map_or(full.right() - 14.0, |r| r.x - 8.0);
                let box_rect = Rect::new(full.x + 14.0, full.y + 4.0, (right - full.x - 14.0).max(0.0), (full.h - 8.0).max(0.0));
                let fill = if row.label == OFFLINE_NOTICE { super::super::tokens::info_fill(pal.dark) }
                    else { super::super::tokens::warn_fill(pal.dark) };
                p.rbox(box_rect, 5.0, fill);
                p.text(Face::Semibold, 13.0, box_rect.x + 12.0, box_rect.y + 11.0, &row.label, pal.text, (box_rect.w - 24.0).max(0.0));
                draw_text(p, pal, Rect::new(box_rect.x + 12.0, box_rect.y + 20.0, (box_rect.w - 24.0).max(0.0), (box_rect.h - 21.0).max(0.0)), 11.0, &row.desc);
            }
        }
        self.vacation_view.editors = editors;
        if let Some(frame) = editor {
            self.vacation_draw_editor(p, pal, frame, body, m.text, caret_on);
        }
        p.restore(clip);
    }

    fn vacation_draw_editor(&mut self, p: &mut Painter, pal: &Palette, frame: Rect, body: Rect, text: f32, caret_on: bool) {
        let Some(l) = self.lines.as_mut() else { return };
        let inner = frame.inset(7.0);
        if inner.bottom() > body.y && inner.y < body.bottom() { l.rect = inner; }
        let area = l.text_area(p, inner, text, caret_on);
        l.area.draw_highlighted(p, area, &AreaColors::from_palette(pal),
            super::super::selection::highlight(pal, self.hc), caret_on, super::super::caret::on(caret_on, inner));
        l.area.draw_bars(p, pal, area, false);
        let y = frame.bottom() + 3.0;
        let mut place = |label, kind, right| {
            let w = button::width(p, label, kind);
            Rect::new(right - w, y, w, button::HEIGHT)
        };
        let save = place("Done", button::Kind::Primary, frame.right());
        let cancel = place("Cancel", button::Kind::Secondary, save.x - 6.0);
        for (name, rect, kind, hit, yes) in [
            ("Done", save, button::Kind::Primary, SetHit::LinesSave, true),
            ("Cancel", cancel, button::Kind::Secondary, SetHit::LinesCancel, false),
        ] {
            button::draw(p, pal, rect, name, kind, button::Look {
                hovered: l.hover == Some(yes), pressed: self.press.is(&hit), ..Default::default()
            });
        }
        // Pointer input follows the visible scroll viewport.
        l.save = if body.contains(save.cx(), save.cy()) { save } else { Rect::default() };
        l.cancel = if body.contains(cancel.cx(), cancel.cy()) { cancel } else { Rect::default() };
    }
}

fn editor_frame(column: Rect, row: Rect, bottom: f32, active: bool) -> Rect {
    Rect::new(column.x + 14.0, row.bottom() + 2.0, (column.w - 28.0).max(1.0),
        (bottom - row.bottom() - if active { 40.0 } else { 10.0 }).max(1.0))
}

fn draw_text(p: &mut Painter, pal: &Palette, r: Rect, size: f32, text: &str) {
    if r.w <= 0.0 || r.h <= 0.0 { return; }
    let clip = p.clip(r);
    p.paragraph(Face::Ui, size, r.x, r.y, r.w, text, pal.muted);
    p.restore(clip);
}



/// A badge's width: its word (10.5 semibold) and 8 px either side.
fn badge_width(p: &mut Painter, text: &str) -> f32 {
    p.measure(Face::Semibold, 10.5, text).ceil() + 16.0
}

impl Page {
    /// The room a row's label leaves on Out of office: its Active/Off badge before its switch
    /// (`status_badge_room`) and an Unsaved badge after a forwarding address being typed; 0 on
    /// other pages.
    pub(super) fn vacation_label_room(&self, p: &mut Painter, row: &SettingRow) -> f32 {
        if self.tab_id() != settings::page::VACATION { return 0.0; }
        status_badge_room(p, row) + if self.forward_draft(row).is_some() { badge_width(p, "Unsaved") + 8.0 } else { 0.0 }
    }
}

fn status_badge_text(row: &SettingRow) -> &str {
    if !row.on { "Off" } else if row.text.is_empty() { "Active" } else { &row.text }
}

/// The room an automatic reply's or forwarding's status badge takes before its switch
/// (its widest word and 8 px), which the row's label leaves it; 0 for other rows.
pub(super) fn status_badge_room(p: &mut Painter, row: &SettingRow) -> f32 {
    if !matches!(row.key.as_str(), REPLY_ON | FORWARD_ON) { return 0.0; }
    badge_width(p, status_badge_text(row)).max(badge_width(p, "Active")).max(badge_width(p, "Off")) + 8.0
}

fn draw_badge(p: &mut Painter, rect: Rect, ink: [u8; 3], fill: [u8; 3], text: &str) {
    p.rbox(rect, rect.h * 0.5, fill);
    p.text_center(Face::Semibold, 10.5, rect, text, ink);
}

fn draw_run(p: &mut Painter, x: f32, y: f32, t: &layout::PText, colour: [u8; 3]) {
    use mdshared_ui::richtext::parley::{FontContext, FontFamily, FontStyle, FontWeight, LayoutContext, StyleProperty};
    use mdshared_ui::gfx::Brush;
    thread_local! {
        static FONTS: std::cell::RefCell<(FontContext, LayoutContext<Brush>)> = Default::default();
    }
    FONTS.with(|fonts| {
        let (fonts, context) = &mut *fonts.borrow_mut();
        let mut builder = context.ranged_builder(fonts, &t.text, p.scale, true);
        builder.push_default(StyleProperty::FontFamily(FontFamily::named(
            if t.font == 1 { layout::MONO_FONT } else { layout::BODY_FONT },
        )));
        builder.push_default(StyleProperty::FontSize(t.size));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(t.weight as f32)));
        builder.push_default(StyleProperty::FontStyle(if t.italic { FontStyle::Italic } else { FontStyle::Normal }));
        builder.push_default(StyleProperty::Brush([colour[0], colour[1], colour[2], 255]));
        let mut layout = builder.build(&t.text);
        layout.break_all_lines(None);
        let offset = if t.right { (t.w - layout.width() / p.scale).max(0.0) } else { 0.0 };
        p.rich_text(&layout, x + t.x + offset, y + t.y);
    });
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::{server_settings as server, vacation::Filters};

    fn live(on: bool) -> server::Shared {
        let shared = server::demo_identities();
        {
            let mut cache = shared.lock().unwrap();
            cache.demo = false;
            cache.account = "account".into();
            cache.vac_account = cache.account.clone();
            cache.vacation = Some(json!({
                "isEnabled": on, "subject": "Away", "textBody": "Back soon",
                "htmlBody": "<p>Back <strong>soon</strong></p>", "fromDate": null,
                "toDate": "2026-12-22T12:00:00Z",
            }));
            cache.vac_filters = Some(Filters { forward_available: true, audience_available: true, ..Default::default() });
            cache.vac_domains = vec!["example.com".into()];
        }
        shared
    }

    fn page(cache: &server::Shared) -> Page {
        let mut page = Page::new(false, settings::Account::default());
        page.srv = Some(cache.clone());
        assert!(page.open_id(settings::page::VACATION));
        page.server_ready = true;
        page
    }

    #[test]
    fn rows_cover_live_offline_loading_error_and_sync_warning_states() {
        let shared = live(false);
        let prefs = Settings::load();
        let read = || server::rows("vacation", &shared, &prefs).unwrap();
        let list = read();
        for key in [REPLY_ON, "server.vacation.audience", "server.vacation.fromDate",
            "server.vacation.toDate", TEMPLATE, USE_TEMPLATE, SUBJECT, TEXT, HTML,
            PREVIEW, "server.vacation.forwardEnabled", FORWARD_TO, FORWARD_SAVE, "server.vacation.forwardKeep"] {
            assert!(list.iter().any(|r| r.key == key), "{key}");
        }
        assert!(list.iter().all(|r| r.key != STILL_RUNNING));
        {
            let mut cache = shared.lock().unwrap();
            cache.vac_off_failed = true;
            let filters = cache.vac_filters.as_mut().unwrap();
            filters.includes_vacation = true;
            filters.not_running = true;
        }
        let warnings = read();
        assert!(warnings.iter().position(|r| r.key == STILL_RUNNING) < warnings.iter().position(|r| r.key == REPLY_ON));
        assert!(warnings.iter().any(|r| r.label == "Not running yet"));
        {
            let mut cache = shared.lock().unwrap();
            cache.account = "other".into();
        }
        assert!(read().iter().any(|r| r.label == "Loading…"));
        assert!(read().iter().all(|r| r.key != SUBJECT));
        shared.lock().unwrap().error = "Server error".into();
        assert!(read().iter().any(|r| r.key == "server.rule.reload"));
        assert!(read().iter().all(|r| r.label != "Loading…"));
        shared.lock().unwrap().demo = true;
        let offline = read();
        assert!(offline.iter().any(|r| r.key == TEMPLATE_SAMPLE));
        assert!(offline.iter().all(|r| r.key != USE_TEMPLATE && r.key != REPLY_ON));
    }

    #[test]
    fn template_disclosure_keeps_the_return_date_and_applies_a_draft() {
        let shared = live(false);
        let mut page = page(&shared);
        assert!(page.row_by_key(settings::page::VACATION, TEMPLATE).is_none());
        assert_eq!(page.vacation_action(TEMPLATE_TOGGLE, None), Some(Act::Redraw));
        assert!(page.row_by_key(settings::page::VACATION, TEMPLATE).is_some());
        assert!(server::edit(TEMPLATE, &json!(1), &shared).is_none());
        page.load();
        let index = page.row_by_key(settings::page::VACATION, TEMPLATE_SAMPLE).unwrap();
        let expected = crate::vacation::message_template(1, shared.lock().unwrap().vacation.as_ref().unwrap()).unwrap();
        assert_eq!(page.rows[index].text, expected.1);
        assert_eq!(page.vacation_action(USE_TEMPLATE, None), Some(Act::Button(USE_TEMPLATE.into())));
        assert!(server::button(USE_TEMPLATE, &shared).is_none());
        page.load();
        assert!(page.row_by_key(settings::page::VACATION, TEMPLATE).is_none());
        assert!(page.row_by_key(settings::page::VACATION, SAVE_MESSAGE).is_some());
    }

    #[test]
    fn the_unsaved_panel_offers_each_pairing_for_on_and_off() {
        for initial in [false, true] {
            for action in [SAVE_MESSAGE, SAVE_AND_SWITCH, DISCARD_MESSAGE] {
                let shared = live(initial);
                let mut page = page(&shared);
                assert!(server::edit(SUBJECT, &json!("Back later"), &shared).is_none());
                assert!(server::edit(REPLY_ON, &json!(!initial), &shared).is_some());
                page.load();
                for key in [SAVE_MESSAGE, SAVE_AND_SWITCH, DISCARD_MESSAGE] {
                    assert!(page.row_by_key(settings::page::VACATION, key).is_some());
                }
                let i = page.row_by_key(settings::page::VACATION, SAVE_AND_SWITCH).unwrap();
                assert!(page.rows[i].text.ends_with(if initial { "turn off" } else { "turn on" }));
                let save = server::button(action, &shared);
                assert_eq!(save.is_some(), action != DISCARD_MESSAGE);
                let cache = shared.lock().unwrap();
                let reply = cache.vacation.as_ref().unwrap();
                assert_eq!(reply["isEnabled"], if action == SAVE_AND_SWITCH { !initial } else { initial });
                assert_eq!(reply["subject"], if action == DISCARD_MESSAGE { "Away" } else { "Back later" });
                assert!(cache.vac_message.is_none() && cache.vac_message_switch.is_none());
            }
        }
    }

    #[test]
    fn forwarding_discard_restores_address_without_discarding_the_reply() {
        let shared = live(false);
        {
            let mut cache = shared.lock().unwrap();
            cache.vac_filters.as_mut().unwrap().forward = Some(json!({"enabled":true,"to":"old@example.com","keepCopy":true}));
            cache.fwd_enabled = true;
            cache.fwd_to = "old@example.com".into();
        }
        let mut page = page(&shared);
        assert!(server::edit(FORWARD_TO, &json!("invalid"), &shared).is_none());
        page.load();
        let field = &page.rows[page.row_by_key(settings::page::VACATION, FORWARD_TO).unwrap()];
        assert!(field.on && !server::forward_usable(&field.text));
        assert_eq!(page.rows[page.row_by_key(settings::page::VACATION, FORWARD_SAVE).unwrap()].kind, "vacation-forward-save");
        server::edit(SUBJECT, &json!("Still editing this message"), &shared);
        assert!(server::button("server.vacation.forwardDiscard", &shared).is_none());
        page.load();
        let field = &page.rows[page.row_by_key(settings::page::VACATION, FORWARD_TO).unwrap()];
        assert_eq!(field.text, "old@example.com");
        assert!(!field.on && page.row_by_key(settings::page::VACATION, SAVE_MESSAGE).is_some());
    }

    #[test]
    fn advanced_html_hides_with_the_shared_switch_and_returns_in_search() {
        let _scope = settings::CacheScope::new();
        let shared = live(false);
        let mut page = page(&shared);
        assert!(page.row_by_key(settings::page::VACATION, HTML).is_some());
        page.button_act(SetHit::Advanced);
        assert!(page.row_by_key(settings::page::VACATION, HTML).is_none());
        assert!(page.row_by_key(settings::page::VACATION, TEXT).is_some());
        for (query, key) in [("message html", HTML), ("reply preview", PREVIEW),
            ("use template", TEMPLATE), ("save forwarding", FORWARD_SAVE)] {
            page.search(query);
            let tab = settings::page::VACATION;
            assert_eq!(page.tab_id(), tab, "{query}");
            assert!(page.row_by_key(tab, key).is_some(), "{query}");
        }
        page.search("");
        assert!(page.row_by_key(settings::page::VACATION, HTML).is_none());
    }


    #[test]
    fn reopening_at_a_narrow_width_keeps_boxes_clear_of_the_scrollbar() {
        let shared = live(false);
        let mut page = page(&shared);
        let mut bitmap = mdshared_text::Bitmap::new(560, 880);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let mut anim = Animator::new();
        let pal = super::super::super::metrics::Colours::new(false).pal;
        let area = Rect::new(105.0, 90.0, 455.0, 790.0);
        for _ in 0..2 {
            page.open_id(settings::page::VACATION);
            page.toggle_vacation_preview();
            page.draw_page(&mut painter, &pal, area, &Metrics::DEFAULT, false, &mut anim);
            let body = page.form.body_rect();
            assert!(page.form.column_rect().right() <= body.right() - SCROLLBAR_LANE);
            page.wheel(body.cx(), body.cy(), 10_000.0);
            let last = page.row_rect_for_key("server.vacation.forwardKeep").unwrap();
            assert!(last.y >= body.y && body.bottom() - last.bottom() >= 24.0);
        }
    }

    #[test]
    fn vacation_uses_the_fixed_account_chooser() {
        let shared = live(false);
        let mut page = page(&shared);
        page.account.email = "robin@example.test".into();
        page.managed_accounts = (0..2).map(|i| row_of("account-card", format!("accounts.remove.{i}"), "", "", "")).collect();
        page.load();
        assert!(page.row_by_key(settings::page::VACATION, "settings.account").is_none());
        let mut bitmap = mdshared_text::Bitmap::new(900, 480);
        let mut gfx = crate::ui::settings_page::test_gfx();
        let pal = super::super::super::metrics::Colours::new(false).pal;
        let mut anim = Animator::new();
        let mut draw = |page: &mut Page| page.draw_page(&mut Painter::new(&mut bitmap, &mut gfx, 1.0), &pal,
            Rect::new(0.0, 0.0, 900.0, 480.0), &Metrics::DEFAULT, true, &mut anim);

        draw(&mut page);
        let chooser = page.header_account_anchor().unwrap();
        let body = page.form.body_rect();
        assert!(chooser.bottom() < body.y);
        assert!(page.wheel(body.cx(), body.cy(), 10_000.0));
        draw(&mut page);
        assert_eq!(page.header_account_anchor(), Some(chooser));
        assert_eq!(page.press(chooser.cx(), chooser.cy(), Mods::default(), 1), Act::Redraw);
        assert_eq!(page.release(chooser.cx(), chooser.cy()), Act::Button("settings.account".into()));

        let editor = page.row_by_key(settings::page::VACATION, TEXT).unwrap();
        assert_eq!(page.open_lines(editor), Act::Redraw);
        draw(&mut page);
        assert!(page.header_account_anchor().is_none());
    }

    #[test]
    fn preview_uses_sanitised_message_and_native_formatting_without_resources() {
        let source = r#"<p onclick="run()">A <strong>bold</strong> and <em>italic</em> reply</p>
            <script>script_marker</script><style>@import url('https://styles.test')</style>
            <img src="https://tracker.test/pixel"><img src="cid:file"><iframe src="https://third.test"></iframe>
            <a href="javascript:run()">Unsafe</a><a href="mailto:office@example.com">Office</a>"#;
        let result = preview_html("plain", source);
        for removed in ["onclick", "script_marker", "styles.test", "tracker.test", "cid:file", "third.test", "javascript:", "<img", "<iframe"] {
            assert!(!result.contains(removed), "{result}");
        }
        assert!(result.contains("mailto:office@example.com"));
        let mut preview = Preview::default();
        preview.update("<b>Literal subject</b>", "plain", source);
        let doc = preview.doc.as_ref().unwrap();
        assert!(!doc.blocks.iter().any(|b| matches!(b.kind, model::Kind::Image(_))));
        assert!(doc.blocks.iter().flat_map(|b| &b.runs).any(|r| r.marks.bold && r.text == "bold"));
        assert!(doc.blocks.iter().flat_map(|b| &b.runs).any(|r| r.marks.italic && r.text == "italic"));
        assert_eq!(preview.subject, "<b>Literal subject</b>");
        preview.update("", "<plain> & text", "");
        assert!(preview.body.contains("&lt;plain&gt; &amp; text"));
        assert_eq!(preview.subject, "Reuses the sender’s subject");
    }

    #[test]
    fn narrow_reply_preview_fits_the_frame_and_keeps_the_html_editor_below_its_help() {
        let _scope = settings::CacheScope::new();
        let shared = live(true);
        shared.lock().unwrap().vacation.as_mut().unwrap()["htmlBody"] = json!(concat!(
            "<p>Thank you for writing. I’m away from my desk this week and will read your message as soon as I return.</p>",
            "<p>If you need a reply before then, please contact the office. They can help with enquiries, bookings, and changes to existing appointments.</p>",
        ));
        let mut page = page(&shared);
        page.load();
        page.toggle_vacation_preview();
        let out = std::env::var_os("MDMAIL_SETTINGS_RENDER_OUT").map(std::path::PathBuf::from);
        let (w, h) = (460, 1800);
        let mut gfx = crate::ui::settings_page::test_gfx();
        for (theme, dark) in [("light", false), ("dark", true)] {
            let pal = crate::ui::metrics::Colours::new(dark).pal;
            let mut bmp = mdshared_text::Bitmap::new(w, h);
            bmp.clear(pal.page);
            page.draw_page(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &pal,
                Rect::new(0.0, 0.0, w as f32, h as f32), &Metrics::DEFAULT, false, &mut Animator::new());
            let html = page.row_by_key(settings::page::VACATION, HTML).unwrap();
            assert!(page.is_wrapped_help(&page.rows[html]));
            let caption = page.row_rect_of(page.vacation_caption_end(html)).unwrap();
            let (_, editor) = page.vacation_view.editors.iter().find(|(i, _)| *i == html).unwrap();
            assert!(editor.y >= caption.bottom() && editor.h > 40.0);
            assert_eq!(page.vacation_editor_at(editor.cx(), editor.cy()), Some(html));

            let preview = &page.vacation_view.preview.layout;
            let width = page.form.column_rect().w;
            assert_eq!(preview.width, width - 52.0);
            let i = page.row_by_key(settings::page::VACATION, PREVIEW_PANEL).unwrap();
            let extra = page.rows[i + 1..].iter().take_while(|r| spacing(r, PREVIEW_PANEL)).count();
            let start = page.row_rect_of(i).unwrap().y;
            let end = page.row_rect_of(i + extra).unwrap().bottom();
            assert!(preview.height + 55.0 <= end - start, "the last reply line must fit in the preview");

            if let Some(out) = &out {
                let bottom = page.form.rect_of_row(page.form.rows().len() - 1).bottom();
                let height = (bottom + 8.0).ceil().min(h as f32) as u32;
                crate::ui::shot::write_png(&out.join(format!("vacation-preview-{theme}.png")), w, height, &bmp.pixels).unwrap();
            }
        }
    }

    #[test]
    fn reply_and_forwarding_outside_their_dates_say_ended_or_starts_in_user_zone() {
        let shared = live(true);
        let tz: crate::zone::Tz = "Europe/Berlin".parse().unwrap();
        let ts = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&chrono::Utc);
        {
            let mut cache = shared.lock().unwrap();
            cache.fwd_enabled = true;
            // 2026-12-10T23:30:00Z is 2026-12-11 00:30 in Europe/Berlin (next calendar day).
            cache.vacation.as_mut().unwrap()["fromDate"] = json!("2026-12-10T23:30:00Z");
            // 2026-12-20T23:00:00Z is midnight 2026-12-21 in Europe/Berlin (day start -> date alone).
            cache.vacation.as_mut().unwrap()["toDate"] = json!("2026-12-20T23:00:00Z");
        }
        let find = |now: &str, key: &str| {
            let cache = shared.lock().unwrap();
            rows_at(&cache, vec![], ts(now), tz).into_iter().find(|r| r.key == key).unwrap()
        };

        // Before start: switch stays on, description and badge say starts/Scheduled in Berlin time.
        let before = find("2026-12-09T12:00:00Z", REPLY_ON);
        assert!(before.on, "stored switch remains on");
        assert_eq!(before.desc, "The reply starts on 2026-12-11 00:30.");
        assert_eq!(before.text, "Scheduled");
        let fwd_before = find("2026-12-09T12:00:00Z", FORWARD_ON);
        assert!(fwd_before.on);
        assert_eq!(fwd_before.desc, "Forwarding starts on 2026-12-11 00:30.");
        assert_eq!(fwd_before.text, "Scheduled");

        // Within dates: active description and badge.
        let during = find("2026-12-15T12:00:00Z", REPLY_ON);
        assert!(during.on);
        assert_eq!(during.desc, "On while the dates below apply (or always, without dates).");
        assert_eq!(during.text, "Active");

        // After end: switch stays on, description and badge say ended/Ended in Berlin time.
        let after = find("2026-12-21T00:00:00Z", REPLY_ON);
        assert!(after.on, "stored switch remains on");
        assert_eq!(after.desc, "The reply ended on 2026-12-21.");
        assert_eq!(after.text, "Ended");
        let fwd_after = find("2026-12-21T00:00:00Z", FORWARD_ON);
        assert!(fwd_after.on);
        assert_eq!(fwd_after.desc, "Forwarding ended on 2026-12-21.");
        assert_eq!(fwd_after.text, "Ended");

        // Switched off: keeps default description and Off badge even past end date.
        shared.lock().unwrap().vacation.as_mut().unwrap()["isEnabled"] = json!(false);
        let off = find("2026-12-21T00:00:00Z", REPLY_ON);
        assert!(!off.on);
        assert_eq!(off.desc, "On while the dates below apply (or always, without dates).");
        assert_eq!(off.text, "Off");
    }
}
