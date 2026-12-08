use crate::ui::tokens as tk;
use crate::assistant::{config, prompts::{self, ComposeDetails, ComposeDoc, Job}, sse::Cancel};
use mdshared_ui::{
    combo::{self, ComboBox, InputOutcome},
    controls::{button, field::{self, FramedField}},
    gfx::{Face, Painter, Rect},
    host::{Button, Cx, Event},
    keys::KeyName,
    textarea::{Area, AreaColors, Outcome as AreaOutcome, TabKey, TextArea},
    textfield::{FieldInput, FieldOutcome},
    theme::Palette,
};
use std::{ops::Range, sync::{Arc, Mutex}, time::{Duration, Instant}};

pub const TIMER: &str = "mdmail.compose.ai";
pub const LANGUAGES: &[&str] = &["English", "Turkish", "German", "French", "Spanish", "Italian", "Dutch", "Portuguese", "Arabic", "Japanese", "Chinese"];
pub const TONES: &[(&str, &str)] = &[("More formal", "formal"), ("Friendlier", "friendly"), ("More direct", "direct")];
pub const CONTEXT: &[(&str, Entry)] = &[
    ("Improve writing", Entry::Rewrite("improve")),
    ("Fix spelling", Entry::Rewrite("grammar")),
    ("Make shorter", Entry::Rewrite("shorter")),
    ("More formal", Entry::Rewrite("formal")),
    ("Friendlier", Entry::Rewrite("friendly")),
    ("Translate…", Entry::Translate),
    ("More…", Entry::Open),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry { Open, Rewrite(&'static str), Translate }

pub struct Target {
    pub original: String,
    pub range: Range<usize>,
    pub blocked: Option<&'static str>,
    pub doc: ComposeDoc,
    pub details: ComposeDetails,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Choice { Service, Tone }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Control {
    Ask, Custom, Language, Result, Settings, Write, Rewrite(&'static str), ChangeTone,
    Translate, Choose(Choice), CustomRewrite, Replace, Copy, Again, Stop, Back, Close,
}

pub enum Action {
    Stay, Close, Settings, Start(Job), Choose(Choice, Rect), Replace,
}

struct Input {
    field: FramedField,
    input: FieldInput,
    rect: Rect,
}

impl Input {
    fn new(timer: &'static str, hint: &str, value: &str) -> Self {
        let mut field = FramedField::new().with_undo().with_placeholder(hint);
        field.field_mut().set_text(value);
        Self { field, input: crate::ui::textin::input(timer), rect: Rect::default() }
    }
}

#[derive(Default)]
struct Stream {
    accumulated: String,
    preview: Option<String>,
    result: Option<Result<String, String>>,
}

struct Running {
    cancel: Cancel,
    stream: Arc<Mutex<Stream>>,
}

pub struct Popup {
    pub target: Target,
    settings: config::Settings,
    services: Vec<config::Provider>,
    service: Option<usize>,
    tone: usize,
    ask: TextArea,
    custom: Input,
    language: ComboBox,
    language_input: FieldInput,
    language_rect: Rect,
    language_arrow_hovered: bool,
    output: TextArea,
    job: Option<Job>,
    running: Option<Running>,
    answer: String,
    error: String,
    copied: bool,
    demo: bool,
    focus: Control,
    keyboard: bool,
    hover: Option<Control>,
    pressed: Option<Control>,
    parts: Vec<(Control, Rect, bool)>,
    ask_rect: Rect,
    output_rect: Rect,
    blink_from: Instant,
}

impl Drop for Popup {
    fn drop(&mut self) {
        if let Some(run) = &self.running { run.cancel.cancel(); }
    }
}

fn area(rect: Rect, scale: f32) -> Area { Area::new(rect.inset(7.0), Face::Ui, tk::TEXT, scale) }

impl Popup {
    pub fn new(target: Target, settings: config::Settings, demo: bool) -> Self {
        let mut services = config::available_providers(&settings);
        if demo {
            services.push(config::Provider {
                id: "preview".into(), kind: config::Kind::OpenAi, label: "OpenAI-compatible",
                title: None, model: "mockup".into(), base_url: String::new(),
            });
        }
        let service = config::pick_provider(&settings, None).and_then(|p| services.iter().position(|s| s.id == p.id))
            .or_else(|| (!services.is_empty()).then_some(0));
        let mut language = ComboBox::new(LANGUAGES.iter().copied()).with_undo().with_check(true).with_placeholder("Language");
        language.set_text(prompts::translate_to(&settings));
        Self {
            target, settings, services, service, tone: 0,
            ask: crate::ui::caret::style(TextArea::new()).tab_key(TabKey::MoveFocus)
                .placeholder("What should the email say? e.g. accept, but ask to move it to Friday")
                .timer_name("mdmail.area.ai-ask"),
            custom: Input::new("mdmail.field.ai-rewrite", "Or say how to change it…", ""),
            language, language_input: crate::ui::textin::input("mdmail.field.ai-language"),
            language_rect: Rect::default(), language_arrow_hovered: false,
            output: TextArea::new().read_only(true).tab_key(TabKey::MoveFocus).timer_name("mdmail.area.ai-output"),
            job: None, running: None, answer: String::new(), error: String::new(), copied: false, demo,
            focus: if service.is_some() { Control::Ask } else { Control::Settings },
            keyboard: true, hover: None, pressed: None, parts: vec![],
            ask_rect: Rect::default(), output_rect: Rect::default(),
            blink_from: Instant::now(),
        }
    }

    pub fn open_job(&self, entry: Entry) -> Option<Job> {
        match entry {
            Entry::Open => None,
            Entry::Translate => Some(Job::Translate { lang: self.language.text().trim().into() }),
            Entry::Rewrite(id) => prompts::rewrite(id).map(|how| Job::Rewrite { how: how.into() }),
        }
    }

    pub fn choice_rows(&self, choice: Choice) -> Vec<String> {
        match choice {
            Choice::Service => self.services.iter().map(|p| p.title.clone().unwrap_or_else(|| format!("{} · {}", p.label, p.model))).collect(),
            Choice::Tone => TONES.iter().map(|(label, _)| (*label).into()).collect(),
        }
    }

    pub fn choose(&mut self, choice: Choice, index: usize) {
        match choice {
            Choice::Service if index < self.services.len() => self.service = Some(index),
            Choice::Tone if index < TONES.len() => self.tone = index,
            _ => {}
        }
    }

    pub fn start(&mut self, job: Job) {
        let Some(provider) = self.service.and_then(|i| self.services.get(i)).cloned() else { return };
        if self.target.blocked.is_none() && matches!(&job, Job::Write { ask } if ask.is_empty()) && self.target.doc == ComposeDoc::default() {
            self.focus = Control::Ask;
            return;
        }
        if let Some(run) = self.running.take() { run.cancel.cancel(); }
        self.language.focus_lost();
        self.job = Some(job.clone());
        self.answer.clear();
        self.output.set_text("");
        self.error.clear();
        self.copied = false;
        self.focus = Control::Back;
        if let Some(reason) = self.target.blocked {
            self.error = reason.into();
            return;
        }
        let redactor = self.settings.provider_redactor();
        let Some(prompt) = prompts::build_prompt_redacted(&self.target.doc, &self.target.details, &self.settings.instructions, &job, &redactor) else {
            self.error = prompts::NOTHING_TO_WORK_ON.into();
            return;
        };
        if self.demo {
            self.answer = "Hi Ada,\n\nThanks for sending the updated plan. Friday works for me. Could we meet at 10?\n\nKind regards,\nRobin".into();
            self.output.set_text(&self.answer);
            self.focus = Control::Result;
            return;
        }
        let settings = self.settings.clone();
        let cancel = Cancel::new();
        let stream = Arc::new(Mutex::new(Stream::default()));
        self.running = Some(Running { cancel: cancel.clone(), stream: stream.clone() });
        self.blink_from = Instant::now();
        let started = std::thread::Builder::new().name("mdmail-writing".into()).spawn(move || {
            let result = config::complete(&settings, &provider, prompts::COMPOSE_SYSTEM, &prompt, &cancel, &mut |chunk| {
                let mut stream = stream.lock().unwrap_or_else(|e| e.into_inner());
                stream.accumulated.push_str(chunk);
                stream.preview = Some(redactor.outgoing_text(&stream.accumulated));
            }).map(|raw| redactor.outgoing_text(&prompts::clean_result(&raw))).map_err(|e| redactor.outgoing_text(&e.message));
            let mut stream = stream.lock().unwrap_or_else(|e| e.into_inner());
            stream.accumulated.clear();
            stream.result = Some(result);
        });
        if let Err(e) = started {
            self.running = None;
            self.error = format!("The writing help could not start: {e}");
        }
    }

    pub fn running(&self) -> bool { self.running.is_some() }

    pub fn tick(&mut self) {
        let Some(run) = &self.running else { return };
        let (preview, result) = {
            let mut stream = run.stream.lock().unwrap_or_else(|e| e.into_inner());
            (stream.preview.take(), stream.result.take())
        };
        let changed = preview.is_some() || result.is_some();
        if let Some(preview) = preview { self.answer = preview; }
        if let Some(result) = result {
            self.running = None;
            match result {
                Ok(answer) if !answer.is_empty() => self.answer = answer,
                Ok(_) => { self.answer.clear(); self.error = "The AI service returned no text.".into(); }
                Err(e) => { self.answer.clear(); self.error = e; }
            }
            if self.focus == Control::Stop { self.focus = Control::Back; }
        }
        if changed {
            self.output.set_text(&self.answer);
            self.output.set_caret(self.answer.len());
        }
    }

    pub fn can_replace(&self) -> bool { !self.running() && !self.answer.is_empty() && self.error.is_empty() }
    pub fn result(&self) -> &str { &self.answer }
    pub fn replace_failed(&mut self) { self.error = "Could not change the draft. Copy the text instead.".into(); }
    fn can_copy(&self) -> bool { !self.running() && !self.answer.is_empty() }

    fn act(&mut self, control: Control) -> Action {
        let rewrite = |how: &str| Action::Start(Job::Rewrite { how: how.into() });
        match control {
            Control::Close => Action::Close,
            Control::Settings => Action::Settings,
            Control::Write => Action::Start(Job::Write { ask: self.ask.text().trim().into() }),
            Control::Rewrite(id) => rewrite(prompts::rewrite(id).unwrap_or("")),
            Control::ChangeTone => rewrite(prompts::rewrite(TONES[self.tone].1).unwrap_or("")),
            Control::CustomRewrite if !self.custom.field.text().trim().is_empty() => rewrite(self.custom.field.text().trim()),
            Control::Translate if !self.language.text().trim().is_empty() => Action::Start(Job::Translate { lang: self.language.text().trim().into() }),
            Control::Choose(choice) => self.parts.iter().find(|(id, _, _)| *id == control)
                .map_or(Action::Stay, |(_, rect, _)| Action::Choose(choice, *rect)),
            Control::Replace if self.can_replace() => Action::Replace,
            Control::Copy if self.can_copy() => {
                self.copied = crate::mail::copy_to_clipboard(&self.answer);
                if !self.copied { self.error = "Could not copy to the clipboard.".into(); }
                Action::Stay
            }
            Control::Again if !self.running() => self.job.clone().map_or(Action::Stay, Action::Start),
            Control::Stop => {
                if let Some(run) = self.running.take() { run.cancel.cancel(); }
                self.answer.clear();
                self.output.set_text("");
                self.error = "Stopped.".into();
                self.focus = Control::Back;
                Action::Stay
            }
            Control::Back => {
                if let Some(run) = self.running.take() { run.cancel.cancel(); }
                self.job = None;
                self.error.clear();
                self.focus = Control::Ask;
                Action::Stay
            }
            _ => Action::Stay,
        }
    }

    pub fn focus(&self) -> Control { self.focus }

    pub fn focus_control(&mut self, control: Control) {
        if self.focus == Control::Language && control != Control::Language { self.language.focus_lost(); }
        self.focus = control;
        self.keyboard = true;
    }

    pub fn stops(&self) -> impl Iterator<Item = Control> + '_ {
        self.parts.iter().filter(|(_, _, enabled)| *enabled).map(|(control, _, _)| *control)
    }

    pub fn edit_menu_open(&self) -> bool {
        self.ask.menu_open() || self.output.menu_open() || self.custom.input.menu_open() || self.language_input.menu_open()
    }

    pub fn inner_open(&self) -> bool {
        self.edit_menu_open() || self.language.is_open() || self.ask.preedit().is_some()
            || self.custom.field.field().preedit().is_some() || self.language.field().preedit().is_some()
    }

    pub fn ime_rect(&self) -> Option<Rect> {
        let rect = match self.focus {
            Control::Ask => self.ask_rect,
            Control::Custom => self.custom.field.text_rect(self.custom.rect),
            Control::Language => self.language.text_rect(self.language_rect),
            _ => return None,
        };
        (rect.w > 0.0 && rect.h > 0.0).then_some(rect)
    }

    pub fn content_size(&self, window: Rect) -> (f32, f32) {
        let height = if self.service.is_none() { 151.0 } else if self.job.is_some() { 333.0 } else { 365.0 };
        (342.0f32.min((window.w - 42.0).max(0.0)), height - 26.0)
    }

    pub fn event<M: 'static>(&mut self, cx: &mut Cx<'_, M>, event: &Event) -> Action {
        if let Event::Key(key) = event {
            self.keyboard = true;
            if !key.repeat {
                match key.name {
                    Some(KeyName::Enter) if self.service.is_some() => match self.focus {
                        Control::Ask if key.mods.ctrl => return self.act(Control::Write),
                        Control::Custom => return self.act(Control::CustomRewrite),
                        _ => {}
                    },
                    _ => {}
                }
            }
        }
        match *event {
            Event::PointerMove { x, y } => self.language_arrow_hovered = self.language.arrow_rect(self.language_rect).contains(x, y),
            Event::PointerLeave => self.language_arrow_hovered = false,
            Event::PressLost { .. } => self.pressed = None,
            _ => {}
        }
        if self.language_rect.w > 0.0 {
            match self.language.on_event(cx, &mut self.language_input, self.language_rect, self.focus == Control::Language, event) {
                InputOutcome::Focus => { self.focus = Control::Language; self.keyboard = false; return Action::Stay; }
                InputOutcome::Entered => return self.act(Control::Translate),
                InputOutcome::Chosen(_) => return Action::Stay,
                out if out.taken() => return Action::Stay,
                _ => {}
            }
        }
        if self.custom.rect.w > 0.0 {
            let out = self.custom.field.on_event(cx, &mut self.custom.input, self.custom.rect, self.focus == Control::Custom, event);
            if matches!(out, FieldOutcome::Focus) { self.focus = Control::Custom; self.keyboard = false; }
            if out.taken() { return Action::Stay; }
        }
        for (control, rect, text) in [
            (Control::Ask, self.ask_rect, &mut self.ask), (Control::Result, self.output_rect, &mut self.output)
        ] {
            if rect.w <= 0.0 { continue; }
            let out = text.on_event(cx, area(rect, cx.scale()), self.focus == control, event);
            if out == AreaOutcome::Focus { self.focus = control; self.keyboard = false; }
            if out.taken() { return Action::Stay; }
        }
        let hit = |x, y| self.parts.iter().rev().find(|(_, r, enabled)| *enabled && r.contains(x, y)).map(|(c, _, _)| *c);
        match event {
            Event::PointerMove { x, y } => self.hover = hit(*x, *y),
            Event::Press { x, y, button: Button::Left, .. } => {
                self.keyboard = false;
                self.pressed = hit(*x, *y);
                if let Some(control) = self.pressed { self.focus = control; }
            }
            Event::Release { x, y, button: Button::Left } => {
                if let Some(control) = self.pressed.take().filter(|c| Some(*c) == hit(*x, *y)) { return self.act(control); }
            }
            Event::Key(key) if !key.repeat && matches!(key.name, Some(KeyName::Enter | KeyName::Space))
                && self.parts.iter().any(|(c, _, enabled)| *c == self.focus && *enabled) => return self.act(self.focus),
            _ => {}
        }
        Action::Stay
    }

    pub fn timer<M: 'static>(&mut self, cx: &mut Cx<'_, M>, name: &str) -> bool {
        let scale = cx.scale();
        self.ask.on_timer(cx, area(self.ask_rect, scale), name).taken()
            || self.output.on_timer(cx, area(self.output_rect, scale), name).taken()
            || self.custom.field.on_timer(cx, &mut self.custom.input, self.custom.rect, name).taken()
            || self.language.on_timer(cx, &mut self.language_input, self.language_rect, name).taken()
    }

    fn button(&mut self, p: &mut Painter, pal: &Palette, r: Rect, id: Control, label: &str, kind: button::Kind, enabled: bool) {
        button::draw(p, pal, r, label, kind, button::Look {
            hovered: self.hover == Some(id), pressed: self.pressed == Some(id),
            disabled: !enabled, ..Default::default()
        });
        if enabled && self.keyboard && self.focus == id {
            mdshared_ui::focus::draw_ring(p, pal, r, 5.0);
        }
        self.parts.push((id, r, enabled));
    }

    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, window: Rect, card: Rect) {
        use button::Kind::{Primary, Secondary, Subtle};
        self.parts.clear();
        self.ask_rect = Rect::default();
        self.output_rect = Rect::default();
        self.custom.rect = Rect::default();
        self.language_rect = Rect::default();
        let (x, y, w, h) = (card.x + 13.0, card.y, card.w - 26.0, card.h);
        crate::ui::elevation::mid(p, card, 8.0, pal.dark);
        p.frame(card, tk::RADIUS_POPUP, pal.popup, pal.popup_line);
        let r = |dx, dy, w| Rect::new(x + dx, y + dy, w, 28.0);
        let heading = |p: &mut Painter, text, yy| p.text(Face::Semibold, tk::TEXT, x, y + yy, text, pal.text, w);
        p.text(Face::Semibold, tk::TEXT_SECTION, x, y + 24.0, "AI writing help", pal.text, w);
        if self.services.len() >= 2 {
            let label = self.service.and_then(|i| self.services.get(i)).map_or("AI service", |p| p.label);
            self.button(p, pal, r(w - 184.0, 10.0, 149.0), Control::Choose(Choice::Service), label, Secondary, !self.running());
        }
        self.button(p, pal, r(w - 27.0, 10.0, 27.0), Control::Close, "", Subtle, true);
        p.icon(super::icons::CROSS, 14.0, x + w - 13.5, y + 24.0, pal.muted);
        let target = self.target.blocked.filter(|_| self.job.is_none())
            .map_or_else(|| prompts::target_line(&self.target.doc), String::from);
        p.paragraph(Face::Ui, tk::TEXT_SMALL, x, y + 47.0, w, &target, pal.muted);
        if self.service.is_none() {
            heading(p, "Set up an AI service first.", 93.0);
            self.button(p, pal, r(0.0, 109.0, 110.0), Control::Settings, "Open settings", Primary, true);
            return;
        }
        let colors = AreaColors::from_palette(pal);
        if let Some(job) = &self.job {
            heading(p, &prompts::result_title(job), 92.0);
            if self.running() && (self.blink_from.elapsed().as_millis() / 500) % 2 == 0 {
                p.text(Face::Ui, tk::TEXT, x + w - 22.0, y + 92.0, "…", pal.accent, 22.0);
            }
            self.output_rect = Rect::new(x, y + 107.0, w, 144.0);
            p.frame(self.output_rect, tk::RADIUS, pal.field, pal.line);
            let a = area(self.output_rect, p.scale);
            self.output.draw_highlighted(p, a, &colors, super::selection::highlight(pal, false), self.focus == Control::Result, false);
            self.output.draw_bars(p, pal, a, true);
            self.parts.push((Control::Result, self.output_rect, true));
            if !self.error.is_empty() {
                p.paragraph(Face::Ui, tk::TEXT_SMALL, x, y + 257.0, w, &self.error, pal.danger);
            }
            self.button(p, pal, r(0.0, h - 39.0, 126.0), Control::Replace, prompts::apply_label(&self.target.doc), Primary, self.can_replace());
            self.button(p, pal, r(131.0, h - 39.0, 56.0), Control::Copy, if self.copied { "Copied" } else { "Copy" }, Secondary, self.can_copy());
            let (id, label) = if self.running() { (Control::Stop, "Stop") } else { (Control::Again, "Try again") };
            self.button(p, pal, r(192.0, h - 39.0, 69.0), id, label, Secondary, true);
            self.button(p, pal, r(w - 55.0, h - 39.0, 55.0), Control::Back, "Back", Subtle, true);
            self.output.draw_menu(p, pal, window);
            return;
        }
        heading(p, "Write", 93.0);
        self.ask_rect = Rect::new(x, y + 106.0, w, 55.0);
        p.frame(self.ask_rect, tk::RADIUS, pal.field, if self.focus == Control::Ask { pal.accent } else { pal.line });
        let a = area(self.ask_rect, p.scale);
        let focused = self.focus == Control::Ask;
        self.ask.draw_highlighted(p, a, &colors, super::selection::highlight(pal, false), focused, super::caret::on(focused, self.ask_rect));
        self.parts.push((Control::Ask, self.ask_rect, true));
        self.button(p, pal, r(0.0, 167.0, 100.0), Control::Write, "Write draft", Primary, true);
        heading(p, "Rewrite", 216.0);
        let mut left = 0.0;
        for (label, id, width) in [("Improve", "improve", 70.0), ("Fix spelling", "grammar", 86.0), ("Shorter", "shorter", 65.0), ("Longer", "longer", 65.0)] {
            self.button(p, pal, r(left, 229.0, width), Control::Rewrite(id), label, Secondary, true);
            left += width + 5.0;
        }
        p.text(Face::Ui, tk::TEXT, x, y + 276.0, "Tone", pal.muted, 36.0);
        self.button(p, pal, r(39.0, 262.0, 140.0), Control::Choose(Choice::Tone), TONES[self.tone].0, Secondary, true);
        self.button(p, pal, r(w - 100.0, 262.0, 100.0), Control::ChangeTone, "Change tone", Secondary, true);
        self.custom.rect = r(0.0, 296.0, w - 84.0);
        let focused = self.focus == Control::Custom;
        crate::ui::fieldstyle::draw_framed(p, pal, self.custom.rect, &mut self.custom.field, field::Look { focused, ..Default::default() }, super::caret::on(focused, self.custom.rect));
        self.parts.push((Control::Custom, self.custom.rect, true));
        self.button(p, pal, r(w - 77.0, 296.0, 77.0), Control::CustomRewrite, "Rewrite", Secondary, true);
        self.language_rect = r(0.0, 330.0, w - 86.0);
        let focused = self.focus == Control::Language;
        combo::draw_combo(p, pal, self.language_rect, &mut self.language, combo::Look {
            focused, hovered_arrow: self.language_arrow_hovered, ..Default::default()
        }, super::caret::on(focused, self.language_rect));
        self.parts.push((Control::Language, self.language_rect, true));
        self.button(p, pal, r(w - 80.0, 330.0, 80.0), Control::Translate, "Translate", Secondary, true);
        self.ask.draw_menu(p, pal, window);
        self.custom.input.draw_menu(p, pal, window);
        combo::draw_combo_menu(p, pal, &mut self.language, window);
        self.language_input.draw_menu(p, pal, window);
    }
}

/// Losing the window keyboard doesn't cancel work or dismiss the draft's writing tools.
pub(super) fn keep_open_on_focus_loss(
    popover: &mut mdshared_ui::flyout::popover::Popover,
    outcome: &mdshared_ui::flyout::popover::Outcome,
) -> bool {
    use mdshared_ui::flyout::popover::{Dismiss, Outcome};
    if matches!(outcome, Outcome::Closed { why: Dismiss::FocusLost, .. }) {
        popover.open();
        return true;
    }
    false
}

pub fn tick_after(now: Instant) -> Instant { now + Duration::from_millis(40) }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::fake::{FakeServer, Reply};

    fn target() -> Target {
        Target {
            original: "Original".into(), range: 0..8, blocked: None,
            doc: ComposeDoc { own: "Original".into(), ..Default::default() },
            details: Default::default(),
        }
    }

    fn finish(popup: &mut Popup) {
        let until = Instant::now() + Duration::from_secs(2);
        while popup.running() && Instant::now() < until {
            popup.tick();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!popup.running());
    }

    #[test]
    fn popup_streams_clean_text_without_a_tool_or_a_real_host() {
        let reply = |text| format!("data: {}\n\n", serde_json::json!({"choices":[{"delta":{"content":text}}]})).into_bytes();
        let server = FakeServer::start(vec![Reply::stream(200, vec![reply("<text>Revised "), reply("draft</text>"), b"data: [DONE]\n\n".to_vec()])]);
        let mut settings = config::Settings::from(config::Slots { openai_base_url: server.base.clone(), openai_model: "fake".into(), instructions: "Keep it brief.".into(), ..Default::default() });
        let mut popup = Popup::new(target(), settings.clone(), false);
        let job = popup.open_job(Entry::Rewrite("improve")).unwrap();
        popup.start(job.clone());
        assert!(!popup.can_replace());
        finish(&mut popup);
        assert_eq!(popup.result(), "Revised draft");
        assert!(popup.can_replace());
        let request: serde_json::Value = serde_json::from_str(&server.requests()[0].body).unwrap();
        assert!(request.get("tools").is_none());
        assert!(request["messages"][1]["content"].as_str().unwrap().contains("Keep it brief."));
        settings.conn_mut("openai").unwrap().base_url = "https://writing.invalid/v1".into();
        let mut outside = Popup::new(target(), settings, false);
        outside.start(job);
        finish(&mut outside);
        assert_eq!(outside.error, "Provider tests require a loopback address.");
        assert!(!outside.can_replace());
    }

    #[test]
    fn split_key_echo_is_redacted_in_the_joined_preview_and_the_final_answer() {
        let key = "synthetic-writing-credential-R31";
        let sse = |text| format!("data: {}\n\n", serde_json::json!({"choices":[{"delta":{"content":text}}]})).into_bytes();
        let (release, chunks) = std::sync::mpsc::channel();
        let server = FakeServer::start(vec![Reply::stream(200, vec![
            sse(&format!("<text>Echo {}", &key[..16])), sse(&format!("{}</text>", &key[16..])), b"data: [DONE]\n\n".to_vec(),
        ]).gate_chunks(chunks)]);
        let settings = config::Settings::from(config::Slots { openai_base_url: server.base.clone(), openai_model: "fake".into(),
            anthropic_key: key.into(), ..Default::default() });
        let mut popup = Popup::new(target(), settings, false);
        popup.start(Job::Rewrite { how: "Make it shorter.".into() });
        for expected in [format!("<text>Echo {}", &key[..16]), "<text>Echo [redacted key]</text>".into()] {
            let until = Instant::now() + Duration::from_secs(5);
            while popup.output.text() != expected && popup.running() && Instant::now() < until {
                popup.tick();
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(popup.running(), "the fake reply is still waiting at the gate");
            assert_eq!(popup.output.text(), expected);
            assert!(!popup.output.text().contains(key));
            release.send(()).unwrap();
        }
        finish(&mut popup);
        assert_eq!(popup.result(), "Echo [redacted key]");
        assert_eq!(popup.output.text(), popup.result());
    }

    #[test]
    fn focus_loss_keeps_the_prompt_and_a_running_answer() {
        use mdshared_ui::flyout::{Flyout, popover::Popover};

        let sse = |text| format!("data: {}\n\n", serde_json::json!({"choices":[{"delta":{"content":text}}]})).into_bytes();
        let (release, chunks) = std::sync::mpsc::channel();
        let server = FakeServer::start(vec![Reply::stream(200, vec![
            sse("First "), sse("part"), b"data: [DONE]\n\n".to_vec(),
        ]).gate_chunks(chunks)]);
        let settings = config::Settings::from(config::Slots { openai_base_url: server.base.clone(), openai_model: "fake".into(), ..Default::default() });
        let mut writing = Popup::new(target(), settings, false);
        writing.ask.set_text("Keep the details.");
        writing.start(Job::Rewrite { how: "Make it shorter.".into() });
        let until = Instant::now() + Duration::from_secs(5);
        while writing.result().is_empty() && Instant::now() < until {
            writing.tick();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(writing.result().trim_end(), "First");
        let mut popover = Popover::new(Flyout::new(Rect::default(), (180.0, 90.0)));
        let loss = popover.focus_lost();
        assert!(keep_open_on_focus_loss(&mut popover, &loss));
        assert!(popover.is_open());
        assert!(writing.running());
        assert_eq!(writing.ask.text(), "Keep the details.");
        assert_eq!(writing.result().trim_end(), "First");
        release.send(()).unwrap();
        release.send(()).unwrap();
        finish(&mut writing);
        assert_eq!(writing.result(), "First part");
    }

    #[test]
    fn suspending_the_composer_cancels_the_stream_and_discards_any_late_result() {
        let server = FakeServer::start(vec![Reply::stream(200, vec![]).then_pause(500)]);
        let config = config::Settings::from(config::Slots { openai_base_url: server.base.clone(), openai_model: "fake".into(), ..Default::default() });
        let mut popup = Popup::new(target(), config, false);
        popup.start(Job::Rewrite { how: "Make it shorter.".into() });
        let run = popup.running.as_ref().unwrap();
        let (cancel, stream) = (run.cancel.clone(), run.stream.clone());
        let mut composer = crate::ui::composer::Composer::new("Draft", "", &Default::default());
        composer.writing = Some(popup);
        composer.suspend_writing();
        assert!(cancel.is_cancelled());
        stream.lock().unwrap().result = Some(Ok("late response".into()));
        assert!(composer.writing.is_none(), "a composer resumed from the dock has no writing run");
    }
}
