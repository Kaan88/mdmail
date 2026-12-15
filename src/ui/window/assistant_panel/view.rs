//! Dock chrome, native input and hit geometry. Transcript layouts are cached per row.
mod accessibility;
mod probes;
use super::*;
use crate::ui::icons::SPARKLE;
use mdshared_ui::{cursor::Cursor, menu, scroll, textarea::AreaColors, tooltip::Over};
use mdshared_ui::seltext::{self, rich::{self, Outcome, RichView}};
use std::time::Instant;
use crate::ui::code_dialog::{self, FrameSample, InputTime};

fn card_delay() -> Duration {
    code_dialog::answer_delay(mdshared_ui::platform::double_click_time().as_millis() as u32)
}

struct CardFrame {
    rect: Rect,
    first: bool,
    since: Option<InputTime>,
}

const RESET: &str = "M2.5 6a5.8 5.8 0 1 1 0 4M2.5 2.5V6H6";
const SETTINGS: &str = "M6.8 2h2.4l.4 1.7 1.2.7 1.7-.5 1.2 2.1-1.2 1.2v1.5l1.2 1.2-1.2 2.1-1.7-.5-1.2.7-.4 1.8H6.8l-.4-1.8-1.2-.7-1.7.5-1.2-2.1 1.2-1.2V7.2L2.3 6l1.2-2.1 1.7.5 1.2-.7z M10 8a2 2 0 1 1-4 0 2 2 0 0 1 4 0z";
pub(super) const CHEVRON: &str = "M4 6l4 4 4-4";
const SEND: &str = "M8 13V3M3.5 7.5L8 3l4.5 4.5";
const STOP: &str = "M4 4h8v8H4z";
const TICK: &str = "mdmail.assistant.tick";
const LINK_CHECK_STATUS: &str = "Checking assistant link…";
pub(super) const EFFORT: [(&str, &str); 5] = [("", "Auto"), ("low", "Low"), ("medium", "Medium"), ("high", "High"), ("max", "Max")];

#[derive(Clone)]
pub(super) enum Choice { Prompt(MenuItem), Provider(String), Effort(&'static str), Heading, SelectionCopy, SelectionAll }

#[derive(Clone, Copy)]
struct PresentedRow {
    index: usize,
    id: u64,
    rect: Rect,
    scale: f32,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum ScrollId { Log, Item(usize, usize) }

#[derive(Clone, Copy)]
struct Scrollbar {
    id: ScrollId,
    area: Rect,
    track: Rect,
    thumb: Rect,
    extent: f32,
    max: f32,
    horizontal: bool,
}

#[derive(Clone, Copy)]
struct Grip { offset: f32, width: Option<f32> }

#[derive(Default)]
pub(super) struct View {
    pub focus: Option<Hit>,
    pub pressed: Option<Hit>,
    pub reveal_pending: bool,
    pub close_confirmation: Option<usize>,
    presented: Option<Rect>,
    pub(super) focus_after_draw: bool,
    card_painted: HashMap<Hit, CardFrame>,
    card_samples: Vec<(Hit, Rect, Option<FrameSample>)>,
    covered: Vec<Rect>,
    pub menu: Option<menu::Menu<Choice>>,
    pub(super) settings_popover: Option<super::settings_popover::SettingsPopover>,
    menu_press: bool,
    hit_rects: Vec<(Hit, Rect)>,
    context: Option<(String, Rect)>,
    selection_tip: Option<(String, Rect)>,
    links: Vec<(Hit, String)>,
    rich_rows: Vec<PresentedRow>,
    drawn_rows: std::ops::Range<usize>,
    active_row: Option<u64>,
    drag_row: Option<u64>,
    hover_row: Option<u64>,
    timer_row: Option<u64>,
    link_check: Option<(Arc<()>, Instant, Cancel)>,
    link_confirmation: Option<(u64, rich::Target, String)>,
    confirmation_rect: Option<Rect>,
    confirmation_scroll: f32,
    confirmation_max: f32,
    menu_row: Option<u64>,
    accessible_card_focus: Option<Hit>,
    armed_link: Option<(u64, rich::Target, String)>,
    pub(super) demo_copy: Option<String>,
    demo_anchor: Option<(usize, f64)>,
    demo_contrast: bool,
    accessible: HashMap<mdshared_ui::a11y::accesskit::NodeId, (Hit, Option<u64>)>,
    a11y_stamp: Option<accessibility::Stamp>,
    a11y_nodes: Option<accessibility::Nodes>,
    #[cfg(test)]
    a11y_builds: usize,
    #[cfg(test)]
    a11y_text_builds: HashMap<u64, usize>,
    #[cfg(test)]
    a11y_text_clones: usize,
    bars: Vec<Scrollbar>,
    offsets: HashMap<ScrollId, f32>,
    bar_drag: Option<(ScrollId, f32)>,
    input: Option<Area>,
    pub caret: Option<Rect>,
    pub(super) body: Rect,
    grip: Option<Grip>,
    ime: bool,
    copied: Option<(Hit, Instant)>,
    draft_failure: Option<(usize, usize, DraftAction, String)>,
    draft_load: Option<Arc<()>>,
    typing_visible: bool,
}

impl View {
    fn begin_link_check(&mut self, now: Instant) -> Arc<()> {
        let token = Arc::new(());
        self.cancel_link_check();
        self.link_check = Some((token.clone(), now, Cancel::new()));
        token
    }

    fn finish_link_check(&mut self, token: &Arc<()>, now: Instant) -> Option<bool> {
        if !self.link_check.as_ref().is_some_and(|(pending, _, _)| Arc::ptr_eq(pending, token)) { return None; }
        let (_, press, _) = self.link_check.take().unwrap();
        Some(now.saturating_duration_since(press) <= Duration::from_secs(5))
    }

    fn cancel_link_check(&mut self) {
        if let Some((_, _, cancel)) = self.link_check.take() { cancel.cancel(); }
    }

    fn cancel_rich(&mut self, log: &mut Log) {
        self.armed_link = None;
        let drag = self.drag_row.take();
        let timer = self.timer_row.take().filter(|id| Some(*id) != drag);
        for id in [drag, timer].into_iter().flatten() {
            if let Some(view) = log.rows.iter_mut().find(|entry| entry.id == id).and_then(|entry| entry.rich.as_mut()) {
                view.cancel();
            }
        }
    }

    pub fn blur(&mut self, log: &mut Log) {
        self.cancel_rich(log);
        self.cancel_link_check();
        self.focus = None;
        self.accessible_card_focus = None;
        self.reveal_pending = false;
        self.close_confirmation = None;
        self.pressed = None;
        self.menu = None;
        if let Some(popup) = self.settings_popover.as_mut() { popup.close(); }
        self.bar_drag = None;
        self.ime = false;
        self.caret = None;

    }

    pub fn offer_close(&mut self, pending: Option<usize>) {
        self.close_confirmation = pending;
        self.hit_rects.retain(|(hit, _)| *hit != Hit::ConfirmClose);
    }

    pub fn request_close(&mut self, pending: Option<usize>) -> bool {
        if pending.is_none() { return true; }
        if self.close_confirmation == pending && self.control_visible(Hit::ConfirmClose) { return true; }
        self.offer_close(pending);
        false
    }

    fn handles_escape(&self, prompt: &TextArea) -> bool {
        !prompt.menu_open() && (self.focus != Some(Hit::Prompt) || prompt.preedit().is_none())
    }

    pub(super) fn escape(&mut self, pending: bool) -> bool {
        let dismissed_confirmation = self.close_confirmation.is_some();
        self.offer_close(None);
        if self.focus == Some(Hit::Transcript) && !pending && !dismissed_confirmation { return true; }
        self.focus = Some(Hit::Transcript);
        self.pressed = None;
        self.ime = false;
        self.caret = None;
        false
    }

    pub fn cancel_draft_load(&mut self) { self.draft_load = None; }

    pub fn invalidate_geometry(&mut self, log: &mut Log) {
        self.cancel_rich(log);
        self.pressed = None;
        self.hit_rects.clear();
        self.card_painted.clear();
        self.card_samples.clear();
        self.accessible_card_focus = None;
        self.links.clear();
        self.accessible.clear();
        self.a11y_nodes = None;
        self.rich_rows.clear();
        self.bars.clear();
        self.input = None;
        self.caret = None;
        self.context = None;
        self.selection_tip = None;
        self.hover_row = None;
        self.bar_drag = None;
        self.menu = None;
        self.menu_row = None;
    }

    pub fn hide(&mut self, log: &mut Log) {
        self.presented = None;
        self.covered.clear();
        self.focus_after_draw = false;
        self.blur(log);
        self.invalidate_geometry(log);
        self.cancel_draft_load();
        self.grip = None;
    }

    pub(super) fn forget_unplaced_panel(&mut self, panel: Rect, log: &mut Log) -> bool {
        if panel.w > 0.0 && panel.h > 0.0 { return false; }
        let had_panel = self.is_presented() || self.focus.is_some() || self.focus_after_draw;
        if had_panel { self.hide(log); }
        had_panel
    }

    pub(super) fn details_scrolled(&self) -> bool {
        self.offsets.iter().any(|(id, offset)| matches!(id, ScrollId::Item(..)) && *offset > 0.0)
    }

    pub fn drag_width(&self) -> Option<f32> { self.grip.and_then(|g| g.width) }

    fn finish_drag(&mut self, released: bool) -> Option<f32> {
        self.grip.take().and_then(|g| g.width.filter(|_| released))
    }

    pub(super) fn is_presented(&self) -> bool { self.presented.is_some() }

    pub(super) fn presented_in(&self, panel: Rect) -> bool { self.presented == Some(panel) }

    pub(super) fn record_geometry(&mut self, panel: Rect, damage: Rect, covered: Vec<Rect>,
        prompt_menu: bool) -> (bool, Vec<(Hit, Rect)>) {
        if !self.presented_in(panel) {
            self.pressed = None;
            self.card_painted.clear();
            self.presented = covers(damage, panel).then_some(panel);
        }
        self.covered = covered;
        let mut samples = Vec::new();
        if !self.is_presented() { return (true, samples); }
        let transcript_menu = self.menu.is_some() || prompt_menu;
        let confirmation = self.confirmation_rect;
        let visible = |hit, r| covers(panel, r) && !self.covered.iter().any(|overlay| meets(*overlay, r))
            && (matches!(hit, Hit::ConfirmLink | Hit::CancelLink)
                || !confirmation.is_some_and(|overlay| meets(overlay, r)));
        self.card_painted.retain(|hit, frame| !transcript_menu && visible(*hit, frame.rect)
            && self.hit_rects.contains(&(*hit, frame.rect)));
        self.pressed = self.pressed.filter(|hit| self.rect(*hit).is_some_and(|rect| visible(*hit, rect))
            && (!card_action(*hit) || self.card_painted.contains_key(hit)));
        let mut repaint = false;
        for &(hit, rect) in &self.hit_rects {
            if transcript_menu || !card_action(hit) || !visible(hit, rect) { continue; }
            let frame = self.card_painted.entry(hit).or_insert(CardFrame { rect, first: false, since: None });
            if covers(damage, rect) { samples.push((hit, rect)); }
            else if frame.since.is_none() { repaint = true; }
        }
        (repaint, samples)
    }

    pub(super) fn card_presented(&mut self, visible: bool, samples: impl IntoIterator<Item = (Hit, Rect, bool)>, input: InputTime) -> bool {
        if !visible {
            self.card_painted.clear();
            self.pressed = self.pressed.filter(|hit| !card_action(*hit));
            return false;
        }
        let mut next = false;
        for (hit, rect, verified) in samples {
            let Some(frame) = self.card_painted.get_mut(&hit).filter(|frame| frame.rect == rect) else { continue; };
            if !verified {
                self.card_painted.remove(&hit);
                if self.pressed == Some(hit) { self.pressed = None; }
            } else if frame.since.is_none() {
                if frame.first { frame.since = Some(input); }
                else { frame.first = true; next = true; }
            }
        }
        next
    }

    #[cfg(test)]
    fn record_draw(&mut self, panel: Rect, damage: Rect, now: Instant, covered: Vec<Rect>, prompt_menu: bool) -> bool {
        let (repaint, samples) = self.record_geometry(panel, damage, covered, prompt_menu);
        let input = InputTime::new(now, None);
        for _ in 0..2 { self.card_presented(true, samples.iter().map(|&(hit, rect)| (hit, rect, true)), input); }
        repaint
    }

    fn pointer_covered(&self, event: &Event, pointer: (f32, f32)) -> bool {
        popup::event_point(event, pointer).is_some_and(|(x, y)| self.covered.iter().any(|rect| rect.contains(x, y)))
    }

    fn control_visible(&self, hit: Hit) -> bool {
        self.is_presented() && self.rect(hit).is_some_and(|r| !self.covered.iter().any(|overlay| meets(*overlay, r))
            && (matches!(hit, Hit::ConfirmLink | Hit::CancelLink)
                || !self.confirmation_rect.is_some_and(|overlay| meets(overlay, r))))
    }

    pub(super) fn action_ready(&self, hit: Hit, input: Option<InputTime>, guard_time: Duration) -> bool {
        self.control_visible(hit) && (!card_action(hit) || input.is_some_and(|input| self.card_painted.get(&hit)
            .and_then(|frame| frame.since).is_some_and(|since| input.settled_after(since, guard_time))))
    }

    fn keyboard_action(&self, k: &KeyPress, input: Option<InputTime>, guard_time: Duration) -> Option<Hit> {
        if k.repeat || !k.name.as_ref().is_some_and(|key| button::key(key, k.mods)) { return None; }
        self.focus.filter(|hit| *hit != Hit::Prompt && self.action_ready(*hit, input, guard_time))
    }

    fn press_hit(&mut self, hit: Option<Hit>, clicks: u32, input: Option<InputTime>, guard_time: Duration) {
        self.pressed = None;
        if !self.is_presented() || hit.is_some_and(|h| !self.action_ready(h, input, guard_time)) { return; }
        self.pressed = hit.filter(|_| clicks == 1);
        self.focus = hit.or(Some(Hit::Transcript));
    }

    fn release_hit(&mut self, x: f32, y: f32, input: Option<InputTime>, guard_time: Duration) -> Option<Hit> {
        let pressed = self.pressed.take()?;
        (self.hit(x, y) == Some(pressed) && self.action_ready(pressed, input, guard_time)).then_some(pressed)
    }

    pub fn clear_log(&mut self, log: &mut Log) {
        self.blur(log);
        self.invalidate_geometry(log);
        self.grip = None;
        self.active_row = None;
        self.timer_row = None;
        self.offsets.clear();
        self.copied = None;
        self.draft_failure = None;
        self.draft_load = None;
        self.link_confirmation = None;
        self.confirmation_rect = None;
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        let inside = self.confirmation_rect.is_some_and(|rect| rect.contains(x, y));
        self.hit_rects.iter().rev().find(|(hit, r)| !matches!(hit, Hit::Link(..)) && r.contains(x, y)
            && (!inside || matches!(hit, Hit::ConfirmLink | Hit::CancelLink))).map(|(h, _)| *h)
    }

    pub(super) fn rect(&self, hit: Hit) -> Option<Rect> {
        self.hit_rects.iter().find(|(h, _)| *h == hit).map(|(_, r)| *r)
    }

    fn add(&mut self, hit: Hit, r: Rect, enabled: bool) {
        if enabled && r.w > 0.0 && r.h > 0.0 { self.hit_rects.push((hit, r)); }
    }

    fn ring(&self, p: &mut Painter, pal: &Palette, hit: Hit, r: Rect) {
        if self.focus == Some(hit) { focus::draw_ring(p, pal, r, 6.0); }
    }
}

fn assistant_escape(focus: Option<Fid>, event: &Event) -> Option<bool> {
    match event {
        Event::Key(key) if focus == Some(Fid::Assistant) && key.name == Some(KeyName::Escape) => Some(key.repeat),
        _ => None,
    }
}

fn card_action(hit: Hit) -> bool {
    matches!(hit, Hit::Approve(_) | Hit::Skip(_) | Hit::Step(_) | Hit::Found(..)
        | Hit::Navigate(_) | Hit::Copy(_) | Hit::HtmlLinks(_) | Hit::Undo(_) | Hit::DismissUndo(_) | Hit::Draft(..))
}

fn covers(outer: Rect, inner: Rect) -> bool {
    let eps = 0.01;
    outer.x <= inner.x + eps && outer.y <= inner.y + eps
        && outer.right() >= inner.right() - eps && outer.bottom() >= inner.bottom() - eps
}

fn card_on_screen(rect: Rect, scale: f32, origin: (i32, i32), size: (u32, u32),
    monitors: impl IntoIterator<Item = (i32, i32, u32, u32)>) -> bool {
    let scaled = |v: f32| f64::from(v) * f64::from(scale);
    let (left, top, right, bottom) = (scaled(rect.x).floor(), scaled(rect.y).floor(),
        scaled(rect.right()).ceil(), scaled(rect.bottom()).ceil());
    if !(0.0 <= left && left < right && right <= f64::from(size.0)
        && 0.0 <= top && top < bottom && bottom <= f64::from(size.1)) { return false; }
    let (x, y) = (i64::from(origin.0), i64::from(origin.1));
    let (left, top, right, bottom) = (left as i64 + x, top as i64 + y, right as i64 + x, bottom as i64 + y);
    monitors.into_iter().any(|(x, y, w, h)| {
        let (x, y) = (i64::from(x), i64::from(y));
        left >= x && top >= y && right <= x + i64::from(w) && bottom <= y + i64::from(h)
    })
}

/// `content`: the client area on the desktop (`Cx::content_rect`, inside Linux's shadow margin);
/// `None` where the system does not tell the window's position.
fn window_card_on_screen(window: &winit::window::Window, content: Option<mdshared_app::sister::Rect>, rect: Rect, scale: f32) -> bool {
    let Some(content) = content else { return false; };
    card_on_screen(rect, scale, (content.x, content.y), (content.w, content.h), window.available_monitors().map(|monitor| {
        let origin = monitor.position();
        let size = monitor.size();
        (origin.x, origin.y, size.width, size.height)
    }))
}

fn intersection(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    Rect::new(x, y, (a.right().min(b.right()) - x).max(0.0), (a.bottom().min(b.bottom()) - y).max(0.0))
}

fn translated(r: Rect, x: f32, y: f32) -> Rect { Rect::new(x + r.x, y + r.y, r.w, r.h) }


pub(super) fn provider_label(provider: &config::Provider) -> &str {
    provider.title.as_deref().unwrap_or(provider.label)
}

pub(super) fn effort_applies(provider: &config::Provider) -> bool {
    provider.kind != config::Kind::OpenAi && ai::anthropic::supports_effort(&provider.model)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Enter { Send, Newline, Composing, Ignore }

fn input_enter(mods: Mods, ime: bool, repeat: bool) -> Enter {
    if ime { Enter::Composing }
    else if mods.ctrl || mods.control || mods.alt { Enter::Ignore }
    else if mods.shift { Enter::Newline }
    else if repeat { Enter::Ignore }
    else { Enter::Send }
}

struct Paint<'a, 'p> {
    p: &'a mut Painter<'p>,
    pal: Palette,
    view: &'a mut View,
    pointer: (f32, f32),
    size: f32,
    small: f32,
    busy: bool,
    high_contrast: bool,
    now: Instant,
}

impl Paint<'_, '_> {
    fn label(&mut self, r: Rect, s: &str, face: Face, size: f32, ink: Rgb) {
        self.p.text(face, size, r.x, r.cy(), s, ink, r.w);
    }

    fn frame_button(&mut self, hit: Hit, r: Rect, label: &str, kind: button::Kind, enabled: bool) {
        self.view.add(hit, r, enabled);
        button::draw(self.p, &self.pal, r, label, kind, button::Look {
            hovered: enabled && r.contains(self.pointer.0, self.pointer.1),
            pressed: enabled && self.view.pressed == Some(hit),
            disabled: !enabled, high_contrast: self.high_contrast, ..Default::default()
        });
        self.view.ring(self.p, &self.pal, hit, r);
    }

    fn icon(&mut self, hit: Hit, r: Rect, icon: &str, enabled: bool, primary: bool) {
        self.view.add(hit, r, enabled);
        let over = enabled && r.contains(self.pointer.0, self.pointer.1);
        let pal = self.pal;
        if primary {
            let color = if enabled { pal.accent } else { pal.on };
            self.p.frame(r, r.h * 0.5, color, color);
        } else if over {
            let color = if self.view.pressed == Some(hit) { pal.press } else { pal.hover };
            self.p.frame(r, 6.0, color, color);
        }
        let ink = if primary && enabled { pal.on_accent } else if enabled { pal.text } else { pal.muted };
        self.p.icon(icon, 15.0, r.cx(), r.cy(), ink);
        if hit != Hit::Settings || !self.view.settings_popover.as_ref().is_some_and(|s| s.is_open()) {
            self.view.ring(self.p, &pal, hit, r);
        }
    }

    fn combo(&mut self, hit: Hit, r: Rect, label: &str) {
        self.view.add(hit, r, true);
        let pal = self.pal;
        let fill = if r.contains(self.pointer.0, self.pointer.1) { pal.hover } else { pal.field };
        self.p.frame(r, 6.0, fill, pal.line);
        self.label(Rect::new(r.x + 7.0, r.y, r.w - 22.0, r.h), label, Face::Ui, self.small, pal.text);
        self.p.icon(CHEVRON, 11.0, r.right() - 9.0, r.cy(), pal.muted);
        self.view.ring(self.p, &pal, hit, r);
    }

    fn header(&mut self, panel: Rect, provider: Option<&config::Provider>, multiple: bool, effort: &str, subject: Option<&str>) -> f32 {
        let pal = self.pal;
        let head = Rect::new(panel.x, panel.y, panel.w, 42.0);
        self.p.fill(head, pal.bar);
        self.p.fill(Rect::new(head.x, head.bottom() - 1.0, head.w, 1.0), pal.line);
        self.p.icon(SPARKLE, 18.0, head.x + 20.0, head.cy(), pal.accent);
        if panel.w >= 400.0 {
            self.label(Rect::new(head.x + 34.0, head.y + 11.0, 92.0, 20.0), "AI assistant", Face::Semibold, self.size, pal.text);
        }
        let mut right = head.right() - 8.0;
        for (hit, glyph) in [(Hit::Close, mdshared_ui::glyph::CLOSE), (Hit::Settings, SETTINGS), (Hit::Reset, RESET)] {
            right -= 26.0;
            self.icon(hit, Rect::new(right, head.y + 7.0, 26.0, 28.0), glyph, true, false);
        }
        if let Some(provider) = provider {
            let show_effort = effort_applies(provider);
            if show_effort {
                right -= 69.0;
                let label = EFFORT.iter().find(|(id, _)| *id == effort).map_or("Auto", |(_, label)| *label);
                self.combo(Hit::Effort, Rect::new(right, head.y + 8.0, 65.0, 26.0), label);
            }
            if multiple {
                let left = head.x + if panel.w >= 400.0 { 123.0 } else { 34.0 };
                let w = 130.0_f32.min(right - left - 4.0);
                self.combo(Hit::Provider, Rect::new(right - 4.0 - w, head.y + 8.0, w, 26.0), provider_label(provider));
            }
        }
        self.view.context = subject.map(|subject| {
            let subject = if subject.trim().is_empty() { "(no subject)" } else { subject };
            let full = format!("Now about: {}", context::one_line(subject));
            let r = Rect::new(panel.x + 12.0, head.bottom() + 5.0, panel.w - 24.0, 18.0);
            self.label(r, &full, Face::Ui, self.small, pal.muted);
            (full, r)
        });
        head.bottom() + if subject.is_some() { 24.0 } else { 0.0 }
    }

    fn close_question(&mut self, panel: Rect, y: f32) -> f32 {
        const PROMPT: &str = "Closing will deny the pending action.";
        let pal = self.pal;
        let width = panel.w - 118.0;
        let height = (self.p.paragraph_height(Face::Ui, self.size, width, PROMPT) + 12.0).max(36.0);
        self.p.fill(Rect::new(panel.x, y, panel.w, height), pal.bar);
        self.p.paragraph(Face::Ui, self.size, panel.x + 12.0, y + 6.0, width, PROMPT, pal.danger);
        self.frame_button(Hit::ConfirmClose, Rect::new(panel.right() - 96.0, y + (height - 26.0) / 2.0, 84.0, 26.0),
            "Close panel", button::Kind::Destructive, true);
        y + height
    }

    fn link_question(&mut self, body: Rect, href: &str) {
        let width = (body.w - 24.0).max(1.0);
        let measured = self.p.paragraph_height(Face::Ui, self.size, width, href);
        let height = (measured + 64.0).clamp(80.0, 116.0).min(body.h);
        let overlay = Rect::new(body.x, body.y, body.w, height);
        self.view.confirmation_rect = Some(overlay);
        let clip = self.p.clip(overlay);
        self.p.fill(overlay, self.pal.bar);
        self.label(Rect::new(body.x + 12.0, body.y + 4.0, width, 20.0),
            "Confirm this URL before opening it.", Face::Ui, self.small, self.pal.text);
        let url = Rect::new(body.x + 12.0, body.y + 26.0, width, (height - 62.0).max(0.0));
        self.view.confirmation_max = (measured - url.h).max(0.0);
        self.view.confirmation_scroll = self.view.confirmation_scroll.min(self.view.confirmation_max);
        let url_clip = self.p.clip(url);
        self.p.paragraph(Face::Ui, self.size, url.x, url.y - self.view.confirmation_scroll, width, href, self.pal.text);
        self.p.restore(url_clip);
        let buttons = overlay.bottom() - 34.0;
        self.frame_button(Hit::ConfirmLink, Rect::new(body.x + 12.0, buttons, 80.0, 26.0),
            "Open URL", button::Kind::Primary, height >= 80.0);
        self.frame_button(Hit::CancelLink, Rect::new(body.x + 100.0, buttons, 72.0, 26.0),
            "Cancel", button::Kind::Secondary, height >= 80.0);
        self.p.restore(clip);
    }

    fn composer(&mut self, panel: Rect, prompt: &mut TextArea, passage: Option<&str>, about: bool, usable: bool, hc: bool, active: bool) -> f32 {
        let pal = self.pal;
        let width = panel.w - 16.0;
        let text_width = width - 18.0;
        let height = self.p.paragraph_height(Face::Ui, self.size, text_width, prompt.text())
            .clamp((self.size * 2.8).ceil(), (panel.h - 186.0).clamp(38.0, 160.0));
        let top = panel.bottom() - height - 52.0 - if passage.is_some() { 24.0 } else { 0.0 };
        self.p.fill(Rect::new(panel.x, top, panel.w, panel.bottom() - top), pal.bar);
        self.p.fill(Rect::new(panel.x, top, panel.w, 1.0), pal.line);
        self.view.selection_tip = passage.map(|text| {
            let row = Rect::new(panel.x + 9.0, top + 3.0, width, 23.0);
            let preview = format!("“{}”", context::one_line(text));
            self.label(row, "Highlighted:", Face::Semibold, self.size - 1.0, pal.accent);
            let start = self.p.measure(Face::Semibold, self.size - 1.0, "Highlighted:") + 5.0;
            self.label(Rect::new(row.x + start, row.y, row.w - start - 25.0, row.h), &preview, Face::Ui, self.size - 1.0, pal.muted);
            self.icon(Hit::ClearSelection, Rect::new(row.right() - 22.0, row.y, 22.0, 22.0), mdshared_ui::glyph::CLOSE, true, false);
            (text.to_owned(), row)
        });
        let box_y = top + if passage.is_some() { 32.0 } else { 8.0 };
        let frame = Rect::new(panel.x + 8.0, box_y, width, height + 36.0);
        let edit_focus = active && self.view.focus == Some(Hit::Prompt);
        self.p.frame(frame, 12.0, pal.field, if edit_focus { pal.accent } else if hc { pal.text } else { pal.line });
        let area = Area::new(Rect::new(frame.x + 9.0, frame.y + 4.0, text_width, height), Face::Ui, self.size, self.p.scale);
        self.view.add(Hit::Prompt, area.rect, true);
        self.view.input = Some(area);
        prompt.set_placeholder(if passage.is_some() { "Ask about the highlighted passage…" } else if about { "Ask about this message…" } else { "Ask anything or search your mail…" });
        self.view.caret = prompt.draw_highlighted(self.p, area, &AreaColors::from_palette(&pal), crate::ui::selection::highlight(&pal, hc), edit_focus,
            edit_focus && crate::ui::caret::on(edit_focus, area.rect));
        prompt.draw_bars(self.p, &pal, area, area.rect.contains(self.pointer.0, self.pointer.1));
        let button_y = frame.bottom() - 32.0;
        let actions_w = (self.p.measure(Face::Ui, self.small, "Actions") + 40.0).max(93.0).min(frame.w - 40.0);
        let actions = Rect::new(frame.x + 4.0, button_y, actions_w, 28.0);
        self.view.add(Hit::Actions, actions, true);
        if actions.contains(self.pointer.0, self.pointer.1) || self.view.menu.is_some() && self.view.focus == Some(Hit::Actions) {
            self.p.frame(actions, 6.0, pal.hover, pal.hover);
        }
        self.p.icon(SPARKLE, 15.0, actions.x + 11.0, actions.cy(), pal.accent);
        self.label(Rect::new(actions.x + 22.0, actions.y, actions.w - 40.0, actions.h), "Actions", Face::Ui, self.small, pal.text);
        self.p.icon(CHEVRON, 10.0, actions.right() - 10.0, actions.cy(), pal.muted);
        self.view.ring(self.p, &pal, Hit::Actions, actions);
        let action = if self.busy { (Hit::Stop, STOP) } else { (Hit::Send, SEND) };
        self.icon(action.0, Rect::new(frame.right() - 34.0, button_y, 28.0, 28.0), action.1, self.busy || usable, true);
        top
    }

    fn empty(&mut self, body: Rect, message: bool, usable: bool, lookups: bool) {
        let pal = self.pal;
        let x = body.x + 12.0;
        let w = body.w - 24.0;
        let mut y = body.y + 12.0;
        let intro = if message {
            "Pick an action from the Actions menu, or ask about this message. Highlight a passage to ask about that part."
        } else {
            "Open a message to work on it, or ask anything: the assistant can look in your mail, calendar and contacts."
        };
        y += self.p.paragraph(Face::Ui, self.size, x, y, w, intro, pal.muted) + 12.0;
        if message || lookups {
            let mut left = x;
            for (i, item) in prompts::chips(message).iter().enumerate() {
                let width = (self.p.measure(Face::Ui, self.size - 1.0, item.label) + 20.0).min(w);
                if left + width > x + w { left = x; y += 32.0; }
                let r = Rect::new(left, y, width, 26.0);
                self.view.add(Hit::Chip(i), intersection(r, body), usable);
                let fill = if usable && r.contains(self.pointer.0, self.pointer.1) { pal.hover } else { pal.field };
                self.p.frame(r, 13.0, fill, pal.line);
                self.p.text_center(Face::Ui, self.size - 1.0, r, item.label, if usable { pal.text } else { pal.muted });
                self.view.ring(self.p, &pal, Hit::Chip(i), r);
                left += width + 6.0;
            }
            y += 38.0;
        }
        if !usable {
            let text = "Set up an AI service first: an OpenAI-compatible one (OpenAI, Ollama, …) or Anthropic.";
            y += self.p.paragraph(Face::Ui, self.size, x, y, w, text, pal.muted) + 8.0;
            self.frame_button(Hit::OpenAiSettings, Rect::new(x, y, 124.0, 30.0), "Open settings", button::Kind::Primary, y + 30.0 <= body.bottom());
        }
    }

    fn scrollbar(&mut self, area: Rect, extent: f32, offset: f32, axis_x: bool, id: ScrollId) {
        let view = if axis_x { area.w } else { area.h };
        let rects = if axis_x { scroll::hscrollbar(area, extent, view, offset) } else { scroll::scrollbar(area, extent, view, offset) };
        if let Some((track, thumb)) = rects {
            let active = area.contains(self.pointer.0, self.pointer.1) || self.view.bar_drag.is_some_and(|(which, _)| which == id);
            if axis_x { scroll::draw_hscrollbar(self.p, &self.pal, track, thumb, active); }
            else { scroll::draw_scrollbar(self.p, &self.pal, track, thumb, active); }
            self.view.bars.push(Scrollbar { id, area, track, thumb, extent, max: (extent - view).max(0.0), horizontal: axis_x });
        }
    }

    fn items(&mut self, items: &[render::Item], row: usize, origin: (f32, f32), viewport: Rect,
        failed: bool, ordered_lines: bool, rich_view: Option<&RichView>) {
        use render::Shape::*;
        let first = if ordered_lines { items.partition_point(|i| origin.1 + i.rect.bottom() <= viewport.y) } else { 0 };
        for (i, item) in items.iter().enumerate().skip(first) {
            let r = translated(item.rect, origin.0, origin.1);
            if ordered_lines && r.y >= viewport.bottom() { break; }
            let visible = intersection(r, viewport);
            if visible.h <= 0.0 || visible.w <= 0.0 { continue; }
            match &item.shape {
                Fill(c) => self.p.fill(r, *c),
                Bubble => {
                    let (x, y, right, bottom) = (r.x, r.y, r.right(), r.bottom());
                    let path = mdshared_ui::gfx::Path::new().move_to(x + 12.0, y)
                        .line_to(right - 12.0, y).quad_to(right, y, right, y + 12.0)
                        .line_to(right, bottom - 2.0).quad_to(right, bottom, right - 2.0, bottom)
                        .line_to(x + 12.0, bottom).quad_to(x, bottom, x, bottom - 12.0)
                        .line_to(x, y + 12.0).quad_to(x, y, x + 12.0, y).close();
                    self.p.fill_path(&path, self.pal.on, 1.0);
                    if self.high_contrast { self.p.stroke_path(&path, 1.0, self.pal.text, 1.0); }
                }
                Frame { radius, fill, line } => self.p.frame(r, *radius, *fill, *line),
                Text(text) => {
                    if let Some(layout) = text.layout.as_deref().filter(|_| rich_view.is_none() || text.key.is_none()) {
                        self.p.rich_text(layout, r.x, r.y);
                        mdshared_ui::richtext::draw_decorations(self.p, layout, r.x, r.y);
                    }
                }
                Control { hit, label, kind, enabled } => {
                    let enabled = *enabled;
                    let label = if self.view.copied.is_some_and(|(id, until)| id == *hit && self.now < until) { "Copied" } else { label };
                    if matches!(hit, Hit::Step(_) | Hit::Found(..) | Hit::Navigate(_) | Hit::Copy(_)) {
                        self.view.add(*hit, visible, enabled);
                        if visible.contains(self.pointer.0, self.pointer.1) {
                            self.p.frame(r, 5.0, self.pal.hover, self.pal.hover);
                        }
                        let ink = if matches!(hit, Hit::Step(_)) && failed { self.pal.danger }
                            else if matches!(hit, Hit::Found(..) | Hit::Navigate(_)) { self.pal.accent } else { self.pal.muted };
                        let size = self.size - if matches!(hit, Hit::Copy(_)) { 2.0 } else { 1.0 };
                        self.label(Rect::new(r.x + 4.0, r.y + 3.0, r.w - 8.0, r.h), label, Face::Ui, size, ink);
                        self.view.ring(self.p, &self.pal, *hit, r);
                    } else {
                        // Keep focus and hit-testing on the visible part of a scrolled card.
                        let clickable = enabled && (!matches!(hit, Hit::Approve(_) | Hit::Skip(_)) || covers(visible, r));
                        self.frame_button(*hit, r, label, *kind, clickable);
                        if clickable { if let Some(last) = self.view.hit_rects.last_mut() { last.1 = visible; } }
                    }
                }
                Scroll { children, extent, horizontal, ordered_lines, key } => {
                    let id = ScrollId::Item(row, i);
                    let view = if *horizontal { r.w } else { r.h };
                    let scroller = key.zip(rich_view);
                    let offset = scroller.map_or_else(|| self.view.offsets.get(&id).copied().unwrap_or(0.0),
                        |(key, rich)| rich.offset(key)).clamp(0.0, (*extent - view).max(0.0));
                    let area = if *horizontal && *extent > r.w + 0.5 { Rect::new(r.x, r.y, r.w, r.h - rich::BAR_BAND) } else { r };
                    let clip = intersection(area, viewport);
                    let save = self.p.clip(clip);
                    let origin = if *horizontal { (r.x - offset, r.y) } else { (r.x, r.y - offset) };
                    self.items(children, row, origin, clip, failed, *ordered_lines, rich_view);
                    self.p.restore(save);
                    let save = self.p.clip(viewport);
                    if scroller.is_none() { self.scrollbar(r, *extent, offset, *horizontal, id); }
                    self.p.restore(save);
                }
            }
        }
    }
}



impl Shell {
    pub(in crate::ui::window) fn ai_redraw(&self, cx: &mut Cx<'_, Msg>) {
        if let Some(surface) = self.ai_surface(&self.frame(cx)) {
            cx.request_redraw(surface);
        }
    }

    pub(in crate::ui::window) fn ai_wake(&self, cx: &mut Cx<'_, Msg>) {
        cx.timer_at(TICK, cx.now() + Duration::from_millis(100));
    }

    pub(in crate::ui::window) fn draw_ai(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame) {
        let panel = f.assistant;
        if panel.w <= 0.0 || panel.h <= 0.0 {
            if self.ai_compact_approval_active(f) {
                self.draw_compact_approval(cx, p, f.reader);
            }
            return;
        }
        let row = self.reader.guard.current();
        let subject = row.map(|_| self.reader.head.as_ref().map_or("", |h| h.subject.as_str()));
        let fixture_contrast = self.demo && self.background && self.ai.view.demo_contrast;
        let pal = if fixture_contrast {
            if self.dark() { mdshared_ui::tokens::HIGH_CONTRAST_DARK } else { mdshared_ui::tokens::HIGH_CONTRAST_LIGHT }
        } else { self.col.pal };
        let hc = cx.high_contrast() || fixture_contrast;
        let pointer = if self.ai_settings_popover_open() { popup::AWAY } else { self.content_pointer() };
        let busy = self.ai.run.is_some();
        let size = self.m.text;
        let small = self.m.text_small;
        let provider = self.ai.provider();
        let has_keyboard = self.focus.is_focused(Fid::Assistant);
        let ai = &mut self.ai;
        let passage = ai.selection.as_ref().filter(|p| Some(p.reader_row.as_str()) == row);
        let selection = passage.map(|p| ai.log.safe_text(&p.text));
        let subject = Panel::context_subject(passage, ai.run.as_ref(), subject).map(|text| ai.log.safe_text(text));
        let log = &mut ai.log;
        let view = &mut ai.view;
        view.hit_rects.clear();
        view.links.clear();
        view.bars.clear();
        let previous_rich = std::mem::take(&mut view.rich_rows);
        let previous_drawn = std::mem::take(&mut view.drawn_rows);
        if !view.is_presented() && log.pending.is_some() { view.reveal_pending = true; }

        p.fill(panel, pal.page);
        let cut = if view.grip.is_some() || f.assistant_grip.contains(pointer.0, pointer.1) { pal.accent } else { pal.line };
        p.fill(Rect::new(panel.x, panel.y, 1.0, panel.h), cut);
        let panel = Rect::new(panel.x + 1.0, panel.y, panel.w - 1.0, panel.h);
        let clip = p.clip(panel);
        let mut paint = Paint { p, pal, view, pointer, size, small, busy, high_contrast: hc, now: cx.now() };
        let mut log_top = paint.header(panel, provider.as_ref(), ai.providers.len() > 1, &ai.settings.effort, subject.as_deref());
        if log.pending.is_some() && paint.view.close_confirmation == log.pending {
            log_top = paint.close_question(panel, log_top);
        }
        paint.view.confirmation_rect = None;
        let log_bottom = paint.composer(panel, &mut ai.prompt, selection.as_deref(), subject.is_some(), provider.is_some(), hc,
            cx.focused() || self.background);
        let body = Rect::new(panel.x, log_top, panel.w, (log_bottom - log_top).max(0.0));
        paint.view.body = body;
        let focus_item = paint.view.focus.filter(|_| has_keyboard).and_then(Hit::feed_row);
        log.feed.set_focus_item(focus_item);
        log.feed.set_view(body.h);
        let typing = busy && log.pending.is_none() && !log.rows.is_empty();
        log.feed.set_tail(if typing { 20.0 } else { 0.0 });
        let log_clip = paint.p.clip(body);
        if log.rows.is_empty() {
            paint.empty(body, subject.is_some(), provider.is_some(), ai.settings.lookups);
        } else {
            let width = body.w - 24.0;
            let failure = paint.view.draft_failure.as_ref().map(|(i, n, action, message)| (*i, *n, *action, message.as_str()));
            let mut measured = std::collections::BTreeSet::new();
            let mut masked_rows = Vec::new();
            let drag_row = paint.view.drag_row;
            let mut measure = |i: usize, log: &mut Log, p: &mut Painter| {
                if !measured.insert(i) { return; }
                let failure = failure.filter(|(row, ..)| *row == i).map(|(_, n, action, message)| (n, action, message));
                let dragging = drag_row == Some(log.rows[i].id);
                let (height, masked) = render::measure(p, pal, i, &mut log.rows[i], &log.layouts, &log.redactor, width, size, hc,
                    log.streaming == Some(i), dragging, failure);
                if masked {
                    masked_rows.push(log.rows[i].id);
                    log.accessibility_revision += 1;
                }
                if log.feed.set_height(i, height) { log.accessibility_revision += 1; }
            };
            if let Some(first) = log.dirty.take() {
                for i in first..log.rows.len() {
                    if log.rows[i].page.is_none() || log.rows[i].rich.is_some()
                        && log.rows[i].page.as_ref().is_some_and(|page| page.needs_update(log.rows[i].revision,
                            log.streaming == Some(i), log.rows[i].rich.as_ref().is_some_and(RichView::has_selection)))
                    {
                        measure(i, log, paint.p);
                    }
                }
            }
            if std::mem::take(&mut paint.view.reveal_pending) { log.reveal_pending(); }
            let kept = [paint.view.active_row, paint.view.drag_row, paint.view.timer_row];
            let mut retained = Vec::new();
            for id in kept.into_iter().flatten() {
                if let Some(i) = log.rows.iter().position(|entry| entry.id == id) { retained.push(i); }
            }
            for &i in &retained { measure(i, log, paint.p); }
            loop {
                let visible = log.feed.visible();
                for i in visible.clone() { measure(i, log, paint.p); }
                if visible == log.feed.visible() { break; }
            }
            if paint.view.menu_row.is_some_and(|id| masked_rows.contains(&id)) {
                paint.view.menu = None;
                paint.view.menu_row = None;
            }
            if paint.view.drag_row.is_some_and(|id| masked_rows.contains(&id)) {
                paint.view.cancel_rich(log);
            }
            for i in log.feed.visible() {
                let entry = &mut log.rows[i];
                let rect = log.feed.rect(body, i);
                let failed = matches!(&entry.row, Row::Step { result, .. } if result.is_error);
                if let Some(page) = &entry.page {
                    let origin = (rect.x + 12.0, rect.y);
                    if let Some(view) = &mut entry.rich {
                        let geometry = transcript::RowFlow::new(page.shown(), origin.0, origin.1);
                        let flow = geometry.flow(paint.p.scale);
                        view.relayout(&flow);
                        let focus = match paint.view.focus {
                            Some(Hit::Link(row, piece, id)) if row == i && has_keyboard => Some(rich::Target::Link { piece, id }),
                            _ => None,
                        };
                        view.set_focused(focus);
                        paint.items(page.shown(), i, origin, body, failed, false, Some(view));
                        for target in view.targets(&flow) {
                            let rich::Target::Link { piece, id } = target.target else { continue; };
                            let Some((_, href)) = geometry.link(target.target) else { continue; };
                            let rect = intersection(body, target.bounds);
                            let hit = Hit::Link(i, piece, id);
                            if rect.w > 0.0 && rect.h > 0.0 {
                                paint.view.links.push((hit, href.into()));
                                paint.view.add(hit, rect, true);
                            }
                        }
                        rich::draw(paint.p, &pal, &flow, view, rich::Look::default().rings(has_keyboard && self.focus.ring_visible(Fid::Assistant)));
                        paint.view.rich_rows.push(PresentedRow { index: i, id: entry.id, rect, scale: paint.p.scale });
                    } else {
                        paint.items(page.shown(), i, origin, body, failed, false, None);
                    }
                }
            }
            let visible = log.feed.visible();
            paint.view.drawn_rows = visible.clone();
            for i in retained.iter().copied().filter(|i| !visible.contains(i)) {
                let entry = &log.rows[i];
                if !paint.view.rich_rows.iter().any(|row| row.id == entry.id) {
                    paint.view.rich_rows.push(PresentedRow { index: i, id: entry.id, rect: log.feed.rect(body, i), scale: paint.p.scale });
                }
            }
            let release = previous_rich.into_iter().map(|row| row.index)
                .chain(previous_drawn)
                .chain(measured)
                .filter(|i| !visible.contains(i) && !retained.contains(i) && log.streaming != Some(*i))
                .collect::<Vec<_>>();
            for i in release {
                if let Some(page) = log.rows.get_mut(i).and_then(|entry| entry.page.as_mut()) {
                    page.keep_layouts(&log.layouts, false);
                }
            }
            if typing && (paint.view.typing_visible || self.background || !cx.anim().animates()) {
                paint.p.text(Face::Semibold, size + 2.0, body.x + 12.0, log.feed.tail_rect(body).y + 5.0, "…", pal.muted, 40.0);
            }
            paint.scrollbar(body, log.feed.content() as f32, log.feed.scroll() as f32, false, ScrollId::Log);

        }
        if paint.view.menu_row.is_some_and(|id| !log.rows.iter().any(|entry| entry.id == id)) {
            paint.view.menu_row = None;
            paint.view.menu = None;
        }
        paint.p.restore(log_clip);
        if self.background || cx.focused() {
            let ring = Rect::new(body.x + 4.0, body.y + 4.0, (body.w - 8.0).max(0.0), (body.h - 8.0).max(0.0));
            paint.view.ring(paint.p, &pal, Hit::Transcript, ring);
        }
        if let Some((_, _, href)) = paint.view.link_confirmation.clone() { paint.link_question(body, &href); }
        paint.p.restore(clip);
        if let Some(anchor) = paint.view.rect(Hit::Settings) {
            if let Some(settings) = paint.view.settings_popover.as_mut() {
                settings.draw(paint.p, &pal, f.assistant, anchor, provider.as_ref(), &ai.settings.effort,
                    self.pointer, self.focus.focused());
            }
        }
        if let Some(menu) = paint.view.menu.as_mut() {
            let from_actions = paint.view.focus == Some(Hit::Actions);
            let menu_area = if from_actions {
                let bottom = paint.view.input.map_or(panel.bottom(), |input| input.rect.bottom() + 7.0);
                let height = (panel.h * 0.6).min(bottom - panel.y);
                Rect::new(panel.x, bottom - height, panel.w, height)
            } else { panel };
            menu.set_high_contrast(hc);
            menu.draw_in(paint.p, &pal, menu_area);
        }
        let (w, h) = cx.size();
        ai.prompt.draw_menu(paint.p, &pal, Rect::new(0.0, 0.0, w, h));
    }

    fn draw_compact_approval(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, area: Rect) {
        let fixture_contrast = self.demo && self.background && self.ai.view.demo_contrast;
        let hc = cx.high_contrast() || fixture_contrast;
        let pointer = self.content_pointer();
        self.draw_compact_approval_in(p, area, pointer, hc, cx.now());
    }

    pub(super) fn compact_account_display(&self, card: &Approval) -> Option<(String, String)> {
        let acct = card.account.as_deref().map(str::trim).filter(|s| !s.is_empty())?;
        let seed = self.accounts.iter()
            .find(|a| a.email.eq_ignore_ascii_case(acct) || a.name.eq_ignore_ascii_case(acct))
            .filter(|a| !a.name.is_empty())
            .map_or(acct, |a| a.name.as_str());
        Some((seed.to_owned(), acct.to_owned()))
    }

    pub(super) fn compact_html_links(card: &Approval) -> Option<(&str, usize)> {
        let links = card.html_links.as_deref()?;
        let count = card.html_link_count.unwrap_or_else(|| {
            if links.trim() == "No links in the HTML body." {
                0
            } else {
                links.split("\n\n").filter(|s| !s.trim().is_empty()).count()
            }
        });
        (count > 0).then_some((links, count))
    }

    pub(super) fn ai_compact_wheel(&mut self, pointer: (f32, f32), dy: f32) -> bool {
        if !self.ai.view.body.contains(pointer.0, pointer.1) { return false; }
        let next = (self.ai.compact_scroll - dy).clamp(0.0, self.ai.compact_scroll_max);
        let moved = (next - self.ai.compact_scroll).abs() > f32::EPSILON;
        self.ai.compact_scroll = next;
        moved
    }

    pub(super) fn draw_compact_approval_in(&mut self, p: &mut Painter, area: Rect, pointer: (f32, f32), hc: bool, now: Instant) {
        let Some(index) = self.ai.log.pending else { return; };
        let Some(log::Entry { row: Row::Approval { card, links_open, .. }, .. }) = self.ai.log.rows.get(index) else { return; };
        let acct_display = self.compact_account_display(card);
        let html_links = Self::compact_html_links(card).map(|(text, count)| (text.to_owned(), count));
        let card = (
            card.description.clone(),
            card.details.clone(),
            card.confirm_label.clone(),
            card.danger,
            *links_open,
        );
        let (description, details, confirm_label, danger, links_open) = card;
        let pal = if hc && self.demo && self.background && self.ai.view.demo_contrast {
            if self.dark() { mdshared_ui::tokens::HIGH_CONTRAST_DARK } else { mdshared_ui::tokens::HIGH_CONTRAST_LIGHT }
        } else { self.col.pal };
        let m = self.m;
        let size = m.text;
        let small = m.text_small;
        let caption = m.text_caption;
        let title_size = m.text_title;
        let back_to_list = self.list_only() && !self.reading;

        self.ai.view.hit_rects.clear();
        self.ai.view.links.clear();
        self.ai.view.bars.clear();
        self.ai.view.rich_rows.clear();
        self.ai.view.drawn_rows = 0..0;
        self.ai.view.input = None;
        self.ai.view.caret = None;
        self.ai.view.context = None;
        self.ai.view.selection_tip = None;
        self.ai.view.confirmation_rect = None;

        p.fill(area, pal.page);
        let clip = p.clip(area);

        // Header (.ap-head)
        let head_h = m.pane_head.max((size * 2.8).ceil());
        let head = Rect::new(area.x, area.y, area.w, head_h);
        p.fill(head, pal.bar);
        p.fill(Rect::new(head.x, head.bottom() - 1.0, head.w, 1.0), pal.line);
        p.icon(SPARKLE, 16.0, head.x + 14.0 + 8.0, head.cy(), pal.accent);
        let back_label = if back_to_list { "Back to list" } else { "Back to message" };
        let back_h = (small * 2.1).ceil().clamp(26.0, (head_h - 8.0).max(24.0));
        let back_text_w = p.measure(Face::Ui, small, back_label);
        let back_w = (back_text_w + 32.0).ceil().min((head.w - 90.0).max(40.0));
        let back_rect = Rect::new(head.right() - 8.0 - back_w, head.cy() - back_h / 2.0, back_w, back_h);
        let title_x = head.x + 14.0 + 16.0 + 8.0;
        let title_w = (back_rect.x - title_x - 8.0).max(0.0);
        if title_w > 12.0 {
            p.text(Face::Semibold, size, title_x, head.cy(), "Assistant", pal.text, title_w);
        }
        // Back button
        self.ai.view.add(Hit::CompactBack, back_rect, true);
        let back_hot = back_rect.contains(pointer.0, pointer.1);
        let back_pressed = self.ai.view.pressed == Some(Hit::CompactBack) && back_hot;
        if back_pressed {
            p.frame(back_rect, m.radius.min(6.0), pal.on, pal.line);
        } else if back_hot {
            p.frame(back_rect, m.radius.min(6.0), pal.hover, pal.hover);
        }
        p.icon(icons::BACK, 14.0, back_rect.x + 12.0, back_rect.cy(), pal.text);
        p.text(Face::Ui, small, back_rect.x + 24.0, back_rect.cy(), back_label, pal.text, (back_rect.w - 30.0).max(0.0));
        self.ai.view.ring(p, &pal, Hit::CompactBack, back_rect);

        // Scrollable body (.ap-body)
        let body = Rect::new(area.x, head.bottom(), area.w, (area.bottom() - head.bottom()).max(0.0));
        self.ai.view.body = body;
        let pad_x = 16.0_f32.min((body.w * 0.08).max(8.0));
        let scrollbar_reserve = 10.0;
        let content_w = (body.w - pad_x * 2.0 - scrollbar_reserve).max(80.0);
        let x = body.x + pad_x;

        // Pre-measure total height for accurate scrollbar and scroll clamping.
        let heading = "Approval needed";
        let subtitle = "The assistant has stopped and waits for your answer.";
        let heading_h = p.paragraph_height(Face::Semibold, title_size, content_w, heading);
        let subtitle_h = p.paragraph_height(Face::Ui, small, content_w, subtitle);

        let key_w = if acct_display.is_some() {
            p.measure(Face::Ui, caption, "Account").max(p.measure(Face::Ui, caption, "Action")).ceil().max(52.0)
        } else {
            p.measure(Face::Ui, caption, "Action").ceil().max(52.0)
        };
        let fact_inner_w = (content_w - 24.0).max(40.0);
        let av_size: f32 = 20.0;
        let acct_row_h = av_size.max((size * 1.45).ceil());
        let action_val_w = (fact_inner_w - key_w - 8.0).max(40.0);
        let action_val_h = p.paragraph_height(Face::Semibold, size, action_val_w, &description).max((size * 1.45).ceil());
        let facts_h = if acct_display.is_some() {
            10.0 + acct_row_h + 8.0 + action_val_h + 10.0
        } else {
            10.0 + action_val_h + 10.0
        };

        let card_inner_w = (content_w - 24.0).max(40.0);
        let (card_icon, card_title) = if confirm_label.to_ascii_lowercase().contains("send") {
            (icons::SEND, "Email to send")
        } else if confirm_label.to_ascii_lowercase().contains("delete") {
            (icons::DELETE, "What will be deleted")
        } else {
            (icons::SPARKLE, "Details")
        };
        let card_head_h = (size * 1.45).ceil().max(18.0);
        let pre_text = details.as_deref().unwrap_or(&description);
        let pre_inner_w = (card_inner_w - 20.0).max(40.0);
        let pre_text_h = p.paragraph_height(Face::Ui, small, pre_inner_w, pre_text);
        let pre_box_h = pre_text_h + 16.0;
        let card_h = 10.0 + card_head_h + 8.0 + pre_box_h + 10.0;

        let links_btn_h = (small * 2.0).ceil().max(24.0);
        let links_box_h = if let Some((links, _)) = html_links.as_ref().filter(|_| links_open) {
            p.paragraph_height(Face::Ui, small, (content_w - 20.0).max(40.0), links) + 16.0
        } else {
            0.0
        };
        let links_total_h = if html_links.is_some() {
            links_btn_h + if links_open { 6.0 + links_box_h } else { 0.0 }
        } else {
            0.0
        };

        let confirm_text = if confirm_label.is_empty() { "Do it" } else { &confirm_label };
        let btn_h = (size * 2.3).ceil().max(32.0);
        let confirm_w = (p.measure(Face::Semibold, size, confirm_text) + 28.0).ceil().min(content_w);
        let skip_w = (p.measure(Face::Ui, size, "Skip") + 28.0).ceil().min(content_w);
        let stacked_btns = confirm_w + 8.0 + skip_w > content_w;
        let actions_h = if stacked_btns { btn_h * 2.0 + 8.0 } else { btn_h };

        let note = if back_to_list { "Your list comes back after you choose." } else { "Your message comes back after you choose." };
        let note_h = p.paragraph_height(Face::Ui, small, content_w, note);

        let extent = 14.0 + heading_h + 6.0 + subtitle_h + 12.0 + facts_h + 12.0 + card_h
            + if html_links.is_some() { 10.0 + links_total_h } else { 0.0 }
            + 12.0 + actions_h + 10.0 + note_h + 16.0;
        self.ai.compact_scroll_max = (extent - body.h).max(0.0);
        self.ai.compact_scroll = self.ai.compact_scroll.clamp(0.0, self.ai.compact_scroll_max);
        let scroll_y = self.ai.compact_scroll;

        let body_clip = p.clip(body);
        let mut y = body.y + 14.0 - scroll_y;

        // Title + Subtitle
        p.paragraph(Face::Semibold, title_size, x, y, content_w, heading, pal.text);
        y += heading_h + 6.0;
        p.paragraph(Face::Ui, small, x, y, content_w, subtitle, pal.muted);
        y += subtitle_h + 12.0;

        // Facts box (.ap-facts)
        let facts_rect = Rect::new(x, y, content_w, facts_h);
        p.frame(facts_rect, m.radius, pal.bar, pal.line);
        let fx = x + 12.0;
        let mut ay = y + 10.0;
        if let Some((av_seed, acct_label)) = acct_display.as_ref() {
            p.text(Face::Ui, caption, fx, ay + acct_row_h / 2.0, "Account", pal.muted, key_w);
            let av_rect = Rect::new(fx + key_w + 8.0, ay + (acct_row_h - av_size) / 2.0, av_size, av_size);
            self.avatar(p, av_rect, av_seed);
            let acct_x = av_rect.right() + 8.0;
            let acct_w = (facts_rect.right() - 12.0 - acct_x).max(0.0);
            p.text(Face::Semibold, size, acct_x, ay + acct_row_h / 2.0, acct_label, pal.text, acct_w);
            ay += acct_row_h + 8.0;
        }
        p.text(Face::Ui, caption, fx, ay + (size * 1.45) / 2.0, "Action", pal.muted, key_w);
        p.paragraph(Face::Semibold, size, fx + key_w + 8.0, ay, action_val_w, &description, pal.text);
        y += facts_h + 12.0;

        // Details card (.ap-card)
        let card_rect = Rect::new(x, y, content_w, card_h);
        let card_fill = if hc { pal.page } else { pal.on };
        let card_line = if danger { pal.danger } else { pal.accent };
        p.frame(card_rect, 8.0, card_fill, card_line);
        let cx_in = x + 12.0;
        let cy_in = y + 10.0;
        p.icon(card_icon, 15.0, cx_in + 7.5, cy_in + card_head_h / 2.0, pal.text);
        p.text(Face::Semibold, size, cx_in + 21.0, cy_in + card_head_h / 2.0, card_title, pal.text, (card_inner_w - 21.0).max(0.0));
        let pre_rect = Rect::new(cx_in, cy_in + card_head_h + 8.0, card_inner_w, pre_box_h);
        p.frame(pre_rect, 5.0, pal.field, pal.line);
        p.paragraph(Face::Ui, small, pre_rect.x + 10.0, pre_rect.y + 8.0, pre_inner_w, pre_text, pal.text);
        y += card_h;

        // Optional HTML links disclosure (.ap-links)
        if let Some((links, count)) = html_links.as_ref() {
            y += 10.0;
            let links_label = if links_open {
                format!("⌄  HTML links ({count})")
            } else {
                format!("›  HTML links ({count})")
            };
            let btn_rect = Rect::new(x, y, content_w, links_btn_h);
            let visible = intersection(btn_rect, body);
            let clickable = visible.w > 0.0 && visible.h > 0.0;
            let mut paint = Paint { p, pal, view: &mut self.ai.view, pointer, size, small, busy: false, high_contrast: hc, now };
            paint.frame_button(Hit::HtmlLinks(index), btn_rect, &links_label, button::Kind::Subtle, clickable);
            if clickable {
                if let Some(last) = paint.view.hit_rects.last_mut() { last.1 = visible; }
            }
            y += links_btn_h;
            if links_open {
                y += 6.0;
                let box_rect = Rect::new(x, y, content_w, links_box_h);
                p.frame(box_rect, 5.0, pal.field, pal.line);
                p.paragraph(Face::Ui, small, box_rect.x + 10.0, box_rect.y + 8.0, (content_w - 20.0).max(40.0), links, pal.text);
                y += links_box_h;
            }
        }

        // Action buttons (.ap-actions): Confirm + Skip, guarded by full-visibility check + hardware input guard.
        y += 12.0;
        let approve_rect = Rect::new(x, y, confirm_w, btn_h);
        let skip_rect = if stacked_btns {
            Rect::new(x, y + btn_h + 8.0, skip_w, btn_h)
        } else {
            Rect::new(x + confirm_w + 8.0, y, skip_w, btn_h)
        };
        let approve_kind = if danger { button::Kind::Destructive } else { button::Kind::Primary };
        {
            let mut paint = Paint { p, pal, view: &mut self.ai.view, pointer, size, small, busy: false, high_contrast: hc, now };
            for (hit, rect, label, kind) in [
                (Hit::Approve(index), approve_rect, confirm_text, approve_kind),
                (Hit::Skip(index), skip_rect, "Skip", button::Kind::Secondary),
            ] {
                let visible = intersection(rect, body);
                let clickable = covers(visible, rect);
                paint.frame_button(hit, rect, label, kind, clickable);
                if clickable {
                    if let Some(last) = paint.view.hit_rects.last_mut() { last.1 = visible; }
                }
            }
        }
        y += actions_h + 10.0;

        // Footer note (.ap-note)
        p.paragraph(Face::Ui, small, x, y, content_w, note, pal.muted);

        p.restore(body_clip);

        // Scrollbar when content overflows body height.
        if self.ai.compact_scroll_max > 0.5 {
            let mut paint = Paint { p, pal, view: &mut self.ai.view, pointer, size, small, busy: false, high_contrast: hc, now };
            paint.scrollbar(body, extent, scroll_y, false, ScrollId::Log);
        }

        p.restore(clip);
    }

    /// Record the controls after the shell has painted every layer above the assistant.
    pub(in crate::ui::window) fn finish_ai_frame(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame, damage: Rect, covered: Vec<Rect>) {
        let Some(surface) = self.ai_surface(f) else { return; };
        let was_ready = self.ai_presented_in(f);
        let (repaint, samples) = self.ai.view.record_geometry(surface, damage, covered, self.ai.prompt.menu_open());
        let hardware = !self.demo_approval_automation();
        self.ai.view.card_samples = samples.into_iter().map(|(hit, rect)| {
            let sample = hardware.then(|| FrameSample::paint_at(p, rect.x + rect.w.min(6.0) / 2.0,
                rect.cy(), cx.scale(), self.col.pal.field));
            (hit, rect, sample)
        }).collect();
        if repaint { cx.request_redraw(surface); }
        if !self.ai_presented_in(f) { return; }
        if std::mem::take(&mut self.ai.view.focus_after_draw) {
            self.ai_focus_pane(cx);
        } else if !was_ready {
            // The shell declares the stops before drawing the content. Register a restored
            // assistant now, before the next F6 can use that earlier order.
            self.declare_focus(f);
        }
        self.sync_ime(cx);
    }

    pub(in crate::ui::window) fn ai_frame_presented(&mut self, cx: &mut Cx<'_, Msg>, report: &mdshared_ui::host::Presented) {
        let visible = report.ok && report.on_screen && !cx.hidden() && !cx.window().is_minimized().unwrap_or(false);
        if report.repeat && visible { return; }
        let demo = self.demo_approval_automation();
        let samples = std::mem::take(&mut self.ai.view.card_samples);
        let verified = samples.into_iter().map(|(hit, rect, sample)| {
            let verified = window_card_on_screen(cx.window(), cx.content_rect(), rect, cx.scale())
                && sample.as_ref().map_or(demo, |sample| sample.verified(cx.window()));
            (hit, rect, verified)
        });
        if self.ai.view.card_presented(visible, verified, InputTime::frame(Instant::now())) { self.ai_redraw(cx); }
    }

    pub(in crate::ui::window) fn ai_window_moved(&mut self, cx: &mut Cx<'_, Msg>) {
        self.ai.view.card_samples.clear();
        self.ai.view.card_presented(false, [], InputTime::frame(Instant::now()));
        if self.ai.open { self.ai_redraw(cx); }
    }

    pub(in crate::ui::window) fn ai_cancel_press(&mut self) {
        self.ai.view.pressed = None;
        self.ai.view.cancel_rich(&mut self.ai.log);
    }

    pub(in crate::ui::window) fn ai_tip(&self, x: f32, y: f32) -> Option<Over<String>> {
        if !self.ai.view.is_presented() || self.ai_settings_popover_open() { return None; }
        let v = &self.ai.view;
        if v.menu.is_some() || self.ai.prompt.menu_open() || v.covered.iter().any(|r| r.contains(x, y)) { return None; }
        if let Some(hit) = v.hit(x, y) {
            let text = match hit {
                Hit::Close => "Close", Hit::Settings => "Settings", Hit::Reset => "New chat",
                Hit::Provider => "AI service and model", Hit::Effort => "Effort: how long the model may think",
                Hit::Stop => "Stop", Hit::Send => "Send (Enter)", Hit::ClearSelection => "Don't use the highlighted passage",
                Hit::CompactBack => if self.list_only() && !self.reading {
                    "Return to the list while the approval waits"
                } else {
                    "Keep reading while the approval waits"
                },
                Hit::Navigate(i) => {
                    let Row::Step { result, .. } = &self.ai.log.rows.get(i)?.row else { return None; };
                    result.navigation.as_ref()?.1.as_str()
                }
                _ => "",
            };
            if !text.is_empty() { return Some(Over { key: format!("assistant:{hit:?}"), text: text.into(), anchor: v.rect(hit)? }); }
            if let Hit::Found(row, index) = hit {
                let Row::Step { result, .. } = &self.ai.log.rows.get(row)?.row else { return None; };
                let header = &result.found.get(index)?.header;
                let from = &header["from"][0];
                let author = from["name"].as_str().filter(|s| !s.is_empty()).or_else(|| from["email"].as_str()).unwrap_or("");
                let date = context::short_date(header["receivedAt"].as_str().unwrap_or(""));
                let text = [author, &date].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
                if !text.is_empty() { return Some(Over { key: format!("assistant:{hit:?}"), text, anchor: v.rect(hit)? }); }
            }
        }
        if let Some(row) = self.ai_rich_at(x, y) {
            let entry = &self.ai.log.rows[row.index];
            if let Some(target @ rich::Target::Link { .. }) = entry.rich.as_ref()?.hovered() {
                let geometry = transcript::RowFlow::new(entry.page.as_ref()?.shown(), row.rect.x + 12.0, row.rect.y);
                let (_, href) = geometry.link(target)?;
                let at = entry.rich.as_ref()?.targets(&geometry.flow(row.scale)).into_iter()
                    .find(|at| at.target == target && at.rects.iter().any(|rect| rect.contains(x, y)))?;
                return Some(Over { key: format!("assistant:{}:{target:?}", row.id), text: href.into(), anchor: at.bounds });
            }
        }
        for (key, tip) in [("context", &v.context), ("selection", &v.selection_tip)] {
            if let Some((text, rect)) = tip.as_ref().filter(|(_, r)| r.contains(x, y)) {
                return Some(Over { key: format!("assistant:{key}"), text: text.clone(), anchor: *rect });
            }
        }
        None
    }

    pub(in crate::ui::window) fn ai_has_keyboard(&self) -> bool {
        self.ai.view.is_presented() && self.focus.is_focused(Fid::Assistant) && self.ai.view.focus.is_some()
    }

    pub(in crate::ui::window) fn ai_caret(&self) -> Option<Rect> {
        if self.ai.view.focus == Some(Hit::Prompt) { self.ai.view.caret } else { None }
    }

    pub(in crate::ui::window) fn ai_timer(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> bool {
        if name == transcript::TIMER {
            if let Some(row) = self.ai.view.timer_row.and_then(|id| self.ai_rich_row(id)) {
                let entry = &mut self.ai.log.rows[row.index];
                let page = entry.page.as_ref().unwrap();
                let geometry = transcript::RowFlow::new(page.shown(), row.rect.x + 12.0, row.rect.y);
                let view = entry.rich.as_mut().unwrap();
                view.on_timer(cx, &geometry.flow(row.scale), name);
                self.ai.view.timer_row = view.deadline().map(|_| row.id);
            } else {
                self.ai.view.timer_row = None;
            }
            return true;
        }
        if name == TICK {
            let active = self.ai.run.is_some() && self.ai.log.pending.is_none();
            let copied = self.ai.view.copied.is_some_and(|(_, until)| cx.now() < until);
            if !copied { self.ai.view.copied = None; }
            self.ai.view.typing_visible = !self.ai.view.typing_visible;
            self.ai_redraw(cx);
            if self.ai_input_visible(cx) && (active || copied) {
                cx.timer_at(TICK, cx.now() + Duration::from_millis(500));
            }
            return true;
        }
        self.ai_input_visible(cx) && self.ai.view.input.is_some_and(|area| self.ai.prompt.on_timer(cx, area, name).taken())
    }

    fn ai_open_menu(&mut self, cx: &mut Cx<'_, Msg>, hit: Hit) {
        let Some(r) = self.ai.view.rect(hit) else { return; };
        self.ai_open_menu_at(cx, hit, r);
    }

    pub(super) fn ai_open_menu_at(&mut self, cx: &mut Cx<'_, Msg>, hit: Hit, r: Rect) {
        self.ai.prompt.close_menu();
        let items = match hit {
            Hit::Provider => {
                let picked = self.ai.provider();
                self.ai.providers.iter().map(|p| {
                    menu::Item::new(Choice::Provider(p.id.clone()), menu::escape_access(provider_label(p)))
                        .radio(picked.as_ref().is_some_and(|s| s.id == p.id))
                }).collect()
            }
            Hit::Effort => EFFORT.iter().map(|(id, label)| {
                menu::Item::new(Choice::Effort(id), *label).radio(self.ai.settings.effort == *id)
            }).collect(),
            Hit::Actions => {
                let mut items = vec![];
                let usable = self.ai.provider().is_some() && self.ai.run.is_none();
                for (group, actions) in prompts::actions_menu(&self.ai.settings, self.reader.guard.current().is_some()) {
                    items.push(menu::Item::new(Choice::Heading, group).heading());
                    for action in actions {
                        let label = menu::escape_access(&action.label);
                        items.push(menu::Item::new(Choice::Prompt(action), label).enabled(usable).into());
                    }
                }
                items
            }
            _ => return,
        };
        if items.is_empty() { return; }
        let above = hit == Hit::Actions;
        let mut look = crate::ui::elevation::menu_look();
        look.row = 27.0;
        look.text = 12.0;
        look.pad = 4.0;
        let mut menu = menu::Menu::new_marked(items, r.x, if above { r.y } else { r.bottom() }, false)
            .min_width(if above { 230.0 } else { 172.0 }).with_look(look).access_keys(false);
        if above { menu = menu.above(); }
        menu.step(true);
        self.ai.view.menu = Some(menu);
        self.ai.view.menu_row = None;
        self.ai.view.menu_press = false;
        self.ai.view.focus = Some(hit);
        self.ai_redraw(cx);
    }

    pub(super) fn ai_menu_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        let Some(menu) = self.ai.view.menu.as_mut() else { return false; };
        let mut close = false;
        let choice = match event {
            Event::Key(k) if k.name == Some(KeyName::Escape) => { close = true; None }
            Event::Key(k) if k.name == Some(KeyName::Up) => { menu.step(false); None }
            Event::Key(k) if k.name == Some(KeyName::Down) => { menu.step(true); None }
            Event::Key(k) if !k.repeat && k.name.as_ref().is_some_and(|n| button::key(n, k.mods)) => menu.chosen(),
            Event::PointerMove { x, y } => { menu.pointer(*x, *y); None }
            Event::Wheel { dy, .. } => { menu.scroll_by(-dy); None }
            Event::Press { x, y, button: Button::Left, .. } => {
                self.ai.view.menu_press = menu.contains(*x, *y);
                close = !self.ai.view.menu_press;
                menu.pointer(*x, *y);
                None
            }
            Event::Release { x, y, button: Button::Left } => {
                let pressed = std::mem::take(&mut self.ai.view.menu_press);
                menu.pointer(*x, *y);
                if pressed && menu.contains(*x, *y) { menu.chosen() } else { None }
            }
            Event::Press { .. } | Event::Focus(false) | Event::PressLost { .. } => { close = true; None }
            Event::Text(_) | Event::Preedit(_) | Event::Key(_) | Event::Release { .. } => None,
            _ => return false,
        };
        let menu_row = self.ai.view.menu_row;
        if close || choice.is_some() { self.ai.view.menu = None; self.ai.view.menu_row = None; }
        match choice {
            Some(Choice::Prompt(item)) => self.ai_quick(cx, item),
            Some(Choice::Provider(id)) => self.ai.preferred = Some(id),
            Some(Choice::Effort(effort)) => {
                if self.demo { self.ai.settings.effort = effort.into(); }
                else if let Err(error) = self.ai.settings.save_effort(effort) { self.status = format!("Could not save effort: {error}").as_error(); }
            }
            Some(Choice::SelectionCopy) => {
                if let Some(row) = menu_row.and_then(|id| self.ai_rich_row(id)) { self.ai_copy_selection(row); }
            }
            Some(Choice::SelectionAll) => {
                if let Some(row) = menu_row.and_then(|id| self.ai_rich_row(id)) { self.ai_select_all(row); }
            }
            Some(Choice::Heading) | None => {}
        }
        self.ai_redraw(cx);
        true
    }

    fn ai_quick(&mut self, cx: &mut Cx<'_, Msg>, item: MenuItem) {
        if let Some(fill) = item.fill {
            self.ai.prompt.set_text("");
            self.ai.prompt.insert(&fill);
            self.ai.view.focus = Some(Hit::Prompt);
        } else if let Some(prompt) = item.prompt { self.ai_send_text(cx, item.label, prompt); }
    }

    fn ai_undo_mail(&mut self, cx: &mut Cx<'_, Msg>, i: usize) {
        let mail = self.ai.log.undo_mail.get(&i).cloned();
        if !self.demo && mail.is_none() { return; }
        let Some(mut change) = self.ai.log.begin_undo(i) else { return; };
        if self.demo {
            change.discard_undo();
            self.ai.log.finish_undo(i, change, Ok(()));
            return;
        }
        let Some(mail) = mail else { return; };
        let Some(attempt) = self.ai.log.undo_attempt(i) else { return; };
        let generation = app::session_gen();
        let chat = self.ai.log.chat_id.clone();
        self.ai_redraw(cx);
        std::thread::spawn(move || {
            struct UndoHost(Arc<()>, u64);
            impl Host for UndoHost {
                fn approve(&self, _: &str, _: tools::Approve<'_>, _: &Cancel) -> bool { false }
                fn mail_prepared(&self, sources: tools::MailSources) {
                    super::post_chat_observations(self.0.clone(), self.1, sources);
                }
            }
            let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(UndoHost(chat, generation)), mail, Cancel::new());
            let result = change.undo(&ctx);
            post::hop(move |sh, cx| {
                if sh.ai.log.finish_attempt(&attempt, change, result) {
                    sh.folders_changed(cx);
                    sh.ai_redraw(cx);
                }
            });
        });
    }

    fn ai_click(&mut self, cx: &mut Cx<'_, Msg>, hit: Hit) {
        if !self.ai_input_visible(cx) || !self.ai.view.action_ready(hit, self.ai.input, card_delay()) { return; }
        if card_action(hit) && !self.ai.view.rect(hit).is_some_and(|rect| window_card_on_screen(cx.window(), cx.content_rect(), rect, cx.scale())) { return; }
        match hit {
            Hit::Prompt => self.ai.view.focus = Some(Hit::Prompt),
            Hit::Transcript => {}
            Hit::Send => self.ai_send(cx),
            Hit::Stop => {
                self.ai.stop();
                self.ai.view.focus = Some(Hit::Prompt);
            }
            Hit::Close | Hit::ConfirmClose => self.ai_request_close(cx),
            Hit::CompactBack => {
                self.ai_compact_back(cx);
                return;
            }
            Hit::Reset => self.ai.new_chat(),
            Hit::CancelLink => { self.ai.view.link_confirmation = None; }
            Hit::ConfirmLink => {
                if self.ai.input.is_some() { self.ai_confirm_link(cx, None); }
            }
            Hit::Settings => self.ai_open_full_settings(cx),
            Hit::OpenAiSettings => self.ai_open_full_settings(cx),
            Hit::ClearSelection => {
                self.ai.selection = None;
                self.ai.view.focus = Some(Hit::Prompt);
            }
            Hit::Actions | Hit::Provider | Hit::Effort => self.ai_open_menu(cx, hit),
            Hit::Chip(i) => {
                if let Some(item) = prompts::chips(self.reader.guard.current().is_some()).get(i) {
                    self.ai_quick(cx, MenuItem::from(item));
                }
            }
            Hit::Skip(i) | Hit::Approve(i) => {
                self.ai.log.answer(i, matches!(hit, Hit::Approve(_)));
                self.ai.view.offer_close(None);
                if self.ai.compact_approval {
                    self.ai_compact_finish(cx);
                    self.ai_wake(cx);
                    return;
                }
                self.ai.view.focus = Some(Hit::Prompt);

                self.ai_wake(cx);
            }
            Hit::Step(i) => self.ai.log.toggle(i),
            Hit::HtmlLinks(i) => self.ai.log.toggle_links(i),
            Hit::Undo(i) => self.ai_undo_mail(cx, i),
            Hit::DismissUndo(i) => self.ai.log.dismiss_undo(i),
            Hit::Found(i, n) => self.ai_open_found(cx, i, n),
            Hit::Navigate(i) => {
                let Some(log::Entry { row: Row::Step { result, .. }, .. }) = self.ai.log.rows.get(i) else { return; };
                let Some((target, _)) = result.navigation.clone() else { return; };
                if let Err(error) = self.ai_navigate(cx, &target) { self.status = error.as_warning(); }
            }
            Hit::Copy(i) => {
                if let Some(text) = self.ai.log.copy_answer(i) { self.ai_copy(cx, hit, text.trim()); }
            }
            Hit::Draft(row, n, action) => self.ai_draft(cx, row, n, action),
            Hit::Link(..) => {}
        }
        self.ai_redraw(cx);
    }

    fn ai_copy(&mut self, cx: &mut Cx<'_, Msg>, hit: Hit, text: &str) {
        if self.ai_write_clipboard(text) {
            self.ai.view.copied = Some((hit, cx.now() + Duration::from_millis(1500)));
            self.ai_wake(cx);
        }
    }

    fn ai_write_clipboard(&mut self, text: &str) -> bool {
        let safe;
        let text = if self.ai.log.redactor.contains_key(text) {
            safe = self.ai.log.safe_text(text);
            &safe
        } else { text };
        if self.demo && self.background {
            self.ai.view.demo_copy = Some(text.into());
            true
        } else {
            mail::copy_to_clipboard(text)
        }
    }

    fn ai_draft(&mut self, cx: &mut Cx<'_, Msg>, row: usize, n: usize, action: DraftAction) {
        let Some(log::Entry { row: Row::Answer { text, reply }, .. }) = self.ai.log.rows.get(row) else { return; };
        let Some(text) = render::draft_text(text, n).map(|text| self.ai.log.safe_text(&text)) else { return; };
        let reply = reply.clone();
        if action == DraftAction::Copy {
            self.ai_copy(cx, Hit::Draft(row, n, action), &text);
            return;
        }
        if self.ai.view.draft_load.is_some() { return; }
        let kind = match action {
            DraftAction::Forward => crate::ui::actions::Kind::Forward,
            DraftAction::ReplyAll => crate::ui::actions::Kind::ReplyAll,
            _ => crate::ui::actions::Kind::Reply,
        };
        let result = match (action, reply) {
            (DraftAction::New, _) => self.assistant_draft_card(cx, &text, None, kind).map(|()| {
                crate::compose::assistant_origins(self.ai.log.sources.members.iter().cloned().collect());
            }),
            (_, Some(target)) => {
                let id = target.message;
                self.ai.log.sources.track(id.clone());
                let sources = self.ai_sources();
                let Some((login, client)) = sources.iter().find(|(login, _)| *login == id.login) else {
                    return self.ai_draft_error(row, n, action, "The original account is unavailable.".into());
                };
                let shared = (client.account != id.account).then_some(id.account.as_str());
                let source_row = if shared.is_none() && sources.first().is_some_and(|(active, _)| active == login) {
                    id.id.clone()
                } else {
                    crate::unified::row_id(login, shared, &id.id)
                };
                let (login, client) = (login.clone(), client.clone());
                let generation = app::session_gen();
                let chat = self.ai.log.chat_id.clone();
                let token = Arc::new(());
                self.ai.view.draft_load = Some(token.clone());
                let observe = self.ai_reader_observer();
                std::thread::spawn(move || {
                    let scoped = client.scoped(&id.account);
                    let message = fetch_draft_original(&scoped, &id.id, observe).and_then(|m| {
                        if m["id"] == id.id { Ok(m) } else { Err("The original message is unavailable.".into()) }
                    });
                    post::hop(move |sh, cx| {
                        if !app::is_current(generation) || !Arc::ptr_eq(&sh.ai.log.chat_id, &chat) { return; }
                        sh.ai.log.sources.observe(id.clone(), message.as_ref().ok().and_then(message_links_off));
                        if !sh.ai.view.draft_load.as_ref().is_some_and(|current| Arc::ptr_eq(current, &token)) { return; }
                        sh.ai.view.draft_load = None;
                        if !sh.ai_input_visible(cx) || !app::is_current(generation) { return; }
                        let result = if crate::unified::cached_client(&login).is_some_and(|current| Arc::ptr_eq(&client, &current)) {
                            message.and_then(|m| {
                                sh.assistant_draft_card(cx, &text, Some((&source_row, &m)), kind)?;
                                crate::compose::assistant_origins(sh.ai.log.sources.members.iter().cloned().collect());
                                Ok(())
                            })
                        } else {
                            Err("The original account is unavailable.".into())
                        };
                        if let Err(error) = result { sh.ai_draft_error(row, n, action, error); }
                        sh.ai_redraw(cx);
                    });
                });
                return;
            }
            _ => Err("The original message is unavailable.".into()),
        };
        if let Err(error) = result { self.ai_draft_error(row, n, action, error); }
    }

    fn ai_draft_error(&mut self, row: usize, n: usize, action: DraftAction, error: String) {
        self.ai.view.draft_failure = Some((row, n, action, self.ai.log.safe_text(&error)));
        self.ai.log.rows[row].page = None;
        self.ai.log.dirty = Some(self.ai.log.dirty.map_or(row, |old| old.min(row)));
    }

    fn ai_open_found(&mut self, cx: &mut Cx<'_, Msg>, i: usize, n: usize) {
        let Some(log::Entry { row: Row::Step { result, .. }, .. }) = self.ai.log.rows.get(i) else { return; };
        let Some(found) = result.found.get(n) else { return; };
        let target = NavigationTarget::Message(found.message.clone());
        if let Err(error) = self.ai_navigate(cx, &target) { self.status = error.as_warning(); }
    }

    fn ai_scroll_to(&mut self, id: ScrollId, offset: f32) {
        if id == ScrollId::Log {
            if self.ai_compact_approval_open() {
                self.ai.compact_scroll = offset.clamp(0.0, self.ai.compact_scroll_max);
            } else {
                self.ai.log.feed.scroll_to(f64::from(offset));
            }
        } else {
            self.ai.view.offsets.insert(id, offset);
        }
    }

    fn ai_drag_bar(&mut self, bar: Scrollbar, value: f32) {
        let offset = if bar.horizontal {
            scroll::offset_for_hthumb(bar.track, bar.thumb.w, value, bar.extent, bar.area.w)
        } else {
            scroll::offset_for_thumb(bar.track, bar.thumb.h, value, bar.extent, bar.area.h)
        };
        self.ai_scroll_to(bar.id, offset);
    }

    fn ai_rich_row(&self, id: u64) -> Option<PresentedRow> {
        self.ai.view.rich_rows.iter().copied().find(|row| row.id == id
            && self.ai.log.rows.get(row.index).is_some_and(|entry| entry.id == id && entry.page.is_some()))
    }

    fn ai_rich_at(&self, x: f32, y: f32) -> Option<PresentedRow> {
        if self.ai.view.confirmation_rect.is_some_and(|rect| rect.contains(x, y)) { return None; }
        let index = self.ai.log.feed.item_at(self.ai.view.body, x, y)?;
        let row = self.ai_rich_row(self.ai.log.rows.get(index)?.id)?;
        row.rect.contains(x, y).then_some(row)
    }

    fn ai_active_row(&self) -> Option<PresentedRow> {
        let link_row = match self.ai.view.focus {
            Some(Hit::Link(index, ..)) => self.ai.log.rows.get(index).map(|entry| entry.id),
            _ => None,
        };
        link_row.into_iter().chain(self.ai.view.active_row)
            .chain(self.ai.view.rich_rows.iter().filter(|row| intersection(self.ai.view.body, row.rect).h > 0.0).map(|row| row.id))
            .find_map(|id| self.ai_rich_row(id))
    }

    fn ai_use_row(&mut self, id: u64) {
        if let Some(old) = self.ai.view.active_row.replace(id).filter(|old| *old != id) {
            if let Some((index, view)) = self.ai.log.rows.iter_mut().enumerate().find(|(_, entry)| entry.id == old)
                .and_then(|(index, entry)| Some((index, entry.rich.as_mut()?))) {
                view.clear_selection();
                self.ai.log.mark_dirty(index);
            }
        }
    }

    fn ai_enter_transcript(&mut self) {
        let visible = |row: &PresentedRow| intersection(self.ai.view.body, row.rect).h > 0.0;
        let next = self.ai.view.active_row.and_then(|id| self.ai_rich_row(id)).filter(visible)
            .or_else(|| self.ai.view.rich_rows.iter().filter(|row| visible(row)).find_map(|row| self.ai_rich_row(row.id)));
        if let Some(row) = next { self.ai_use_row(row.id); }
    }

    fn ai_row_event(&mut self, cx: &mut Cx<'_, Msg>, row: PresentedRow, event: &Event) -> Outcome {
        let entry = &mut self.ai.log.rows[row.index];
        let page = entry.page.as_mut().unwrap();
        let watching = page.has_frozen_selection();
        let geometry = transcript::RowFlow::new(page.shown(), row.rect.x + 12.0, row.rect.y);
        let flow = geometry.flow(row.scale);
        let view = entry.rich.as_mut().unwrap();
        let before = watching.then(|| view.selection(&flow));
        let outcome = view.on_event(cx, &flow, event);
        self.ai.view.timer_row = view.deadline().map(|_| row.id);
        if before.is_some_and(|old| old != view.selection(&flow)) && page.selection_changed() {
            self.ai.log.mark_dirty(row.index);
        }
        outcome
    }

    fn ai_copy_selection(&mut self, row: PresentedRow) {
        let entry = &self.ai.log.rows[row.index];
        let geometry = transcript::RowFlow::new(entry.page.as_ref().unwrap().shown(), row.rect.x + 12.0, row.rect.y);
        let text = entry.rich.as_ref().unwrap().selected_text(&geometry.flow(row.scale));
        if !text.is_empty() { self.ai_write_clipboard(&text); }
    }

    fn ai_rich_link(&mut self, cx: &mut Cx<'_, Msg>, row: PresentedRow, target: rich::Target, expected: &str) {
        if self.ai.input.is_none() { return; }
        self.ai_activate_link(cx, row, target, expected, None);
    }

    fn ai_activate_link(&mut self, cx: &mut Cx<'_, Msg>, row: PresentedRow, target: rich::Target, expected: &str,
        accessible: Option<mdshared_ui::a11y::accesskit::NodeId>) {
        if !self.ai_input_visible(cx) { return; }
        let Some(href) = self.ai_presented_link(row.index, target, expected) else { return; };
        if let rich::Target::Link { piece, id } = target {
            let hit = Hit::Link(row.index, piece, id);
            if accessible.is_none() || self.ai.accessible_focus_allowed(hit) {
                self.ai.view.focus = Some(hit);
                if accessible.is_some() { self.ai.view.accessible_card_focus = Some(hit); }
            }
        }
        self.ai.view.link_confirmation = None;
        self.ai_check_link(cx, row.id, target, href, accessible, false);
    }

    fn ai_confirm_link(&mut self, cx: &mut Cx<'_, Msg>, accessible: Option<mdshared_ui::a11y::accesskit::NodeId>) {
        let Some((row, target, href)) = self.ai.view.link_confirmation.clone() else { return; };
        let Some(index) = self.ai.log.rows.iter().position(|entry| entry.id == row) else { return; };
        if self.ai_presented_link(index, target, &href).is_some() {
            self.ai_check_link(cx, row, target, href, accessible, true);
        }
    }

    fn ai_check_link(&mut self, cx: &mut Cx<'_, Msg>, row: u64, target: rich::Target, href: String,
        accessible: Option<mdshared_ui::a11y::accesskit::NodeId>, confirmed: bool) {
        self.ai_cancel_link_check();
        self.ai_note_list_policy();
        let messages: Vec<_> = self.ai.log.sources.check_members().cloned().collect();
        let threads = self.ai.log.sources.threads.clone();
        if self.demo || (messages.is_empty() && threads.is_empty()) {
            return self.ai_link_disposition(cx, row, target, &href, self.ai.log.sources.blocked(), confirmed);
        }

        let generation = app::session_gen();
        let mail = Arc::new(AppMail::new(generation, self.ai_sources()));
        let chat = self.ai.log.chat_id.clone();
        let token = self.ai.view.begin_link_check(cx.now());
        let cancel = self.ai.view.link_check.as_ref().unwrap().2.clone();
        self.status = LINK_CHECK_STATUS.as_info();
        self.ai_redraw(cx);
        std::thread::spawn(move || {
            let late_chat = chat.clone();
            let checked = tools::check_link_sources_observed(mail, messages, threads, cancel,
                move |sources| super::post_chat_observations(late_chat.clone(), generation, sources));
            post::hop(move |shell, cx| {
                if !app::is_current(generation) || !Arc::ptr_eq(&shell.ai.log.chat_id, &chat) { return; }
                shell.ai_note_list_policy();
                let Some(fresh) = shell.ai.view.finish_link_check(&token, cx.now()) else { return; };
                let off = shell.ai.log.sources.finish_check(checked);
                if shell.status == LINK_CHECK_STATUS { shell.status.clear(); }
                let presented = shell.ai.log.rows.iter().position(|entry| entry.id == row)
                    .and_then(|index| shell.ai_presented_link(index, target, &href));
                let accepts_origin = accessible.map_or_else(|| cx.focused(), |id| cx.accessibility_accepts(id));
                if fresh && presented.is_some() && shell.ai_input_visible(cx) && accepts_origin && !shell.ai_accessibility_disabled() {
                    shell.ai_link_disposition(cx, row, target, &href, off, confirmed);
                }
                shell.ai_redraw(cx);
            });
        });
    }

    fn ai_link_disposition(&mut self, cx: &mut Cx<'_, Msg>, row: u64, target: rich::Target, href: &str,
        off: bool, confirmed: bool) {
        if confirmed { self.ai.view.link_confirmation = None; }
        match self.ai.log.sources.disposition(href, off, confirmed) {
            super::LinkDecision::Open => self.follow_assistant_link(cx, href, false),
            super::LinkDecision::Flagged => self.follow_assistant_link(cx, href, true),
            super::LinkDecision::Unavailable => {
                self.follow_assistant_link(cx, href, true);
                self.status = "Could not verify the mail for this link. Try again.".as_error();
            }
            super::LinkDecision::Confirm => {
                self.ai.view.confirmation_scroll = 0.0;
                self.ai.view.link_confirmation = Some((row, target, href.into()));
                self.ai_redraw(cx);
            }
        }
    }

    pub(super) fn ai_presented_link(&self, index: usize, target: rich::Target, expected: &str) -> Option<String> {
        let page = self.ai.log.rows.get(index)?.page.as_ref()?;
        let geometry = transcript::RowFlow::new(page.shown(), 0.0, 0.0);
        geometry.presented_href(target, expected).map(str::to_owned)
    }

    fn ai_rich_menu(&mut self, cx: &mut Cx<'_, Msg>, row: PresentedRow, x: f32, y: f32) {
        self.ai_use_row(row.id);
        let entry = &self.ai.log.rows[row.index];
        let geometry = transcript::RowFlow::new(entry.page.as_ref().unwrap().shown(), row.rect.x + 12.0, row.rect.y);
        let items: Vec<_> = entry.rich.as_ref().unwrap().context_menu_items(&geometry.flow(row.scale)).into_iter().map(|item| {
            let choice = match item.id {
                seltext::Action::Copy(_) => Choice::SelectionCopy,
                seltext::Action::SelectAll => Choice::SelectionAll,
            };
            menu::Item::new(choice, item.label).hint(item.hint).enabled(item.enabled).into()
        }).collect();
        let mut menu = menu::Menu::new_marked(items, x, y, false)
            .min_width(145.0).with_look(crate::ui::elevation::menu_look()).access_keys(false);
        menu.step(true);
        self.ai.view.menu = Some(menu);
        self.ai.view.menu_row = Some(row.id);
        self.ai.view.menu_press = false;
        self.focus.focus(Fid::Assistant);
        self.ai.view.focus = Some(Hit::Transcript);
        self.ai_redraw(cx);
    }

    fn ai_select_all(&mut self, row: PresentedRow) {
        self.ai_use_row(row.id);
        let entry = &mut self.ai.log.rows[row.index];
        let geometry = transcript::RowFlow::new(entry.page.as_ref().unwrap().shown(), row.rect.x + 12.0, row.rect.y);
        if entry.rich.as_mut().unwrap().select_all(&geometry.flow(row.scale))
            && entry.page.as_mut().unwrap().selection_changed()
        {
            self.ai.log.mark_dirty(row.index);
        }
    }


    fn ai_transcript_key(&mut self, cx: &mut Cx<'_, Msg>, k: &KeyPress) -> bool {
        let Some(name) = k.name.as_ref() else { return false; };
        if *name == KeyName::Tab && !k.mods.ctrl && !k.mods.alt {
            let v = &mut self.ai.view;
            if k.mods.shift && v.focus == Some(Hit::Prompt)
                && self.ai.log.pending.is_some_and(|i| v.rect(Hit::Approve(i)).is_none()) {
                v.reveal_pending = true;
                return true;
            }
            let guard_time = card_delay();
            let mut order = v.hit_rects.iter().map(|(hit, r)| (*hit, *r))
                .filter(|(hit, _)| v.action_ready(*hit, self.ai.input, guard_time)).collect::<Vec<_>>();
            order.push((Hit::Transcript, Rect::new(v.body.x, v.body.y, 0.0, 0.0)));
            order.sort_by(|(a, ar), (b, br)| {
                let section = |hit: Hit, rect: &Rect| match hit {
                    Hit::Transcript => 1,
                    Hit::ClearSelection => 3,
                    Hit::Prompt => 4,
                    Hit::Actions => 5,
                    Hit::Send | Hit::Stop => 6,
                    _ if hit.feed_row().is_some() || rect.y >= v.body.y => 2,
                    _ => 0,
                };
                section(*a, ar).cmp(&section(*b, br))
                    .then_with(|| ar.y.total_cmp(&br.y)).then_with(|| ar.x.total_cmp(&br.x))
            });
            let next = v.focus.and_then(|hit| order.iter().position(|(h, _)| *h == hit))
                .and_then(|i| if k.mods.shift { i.checked_sub(1) } else { Some(i + 1) });
            let old = v.focus;
            v.focus = next.and_then(|i| order.get(i)).map(|(hit, _)| *hit);
            if v.focus == Some(Hit::Transcript) && old != v.focus {
                self.ai_enter_transcript();
            }
            return self.ai.view.focus.is_some();
        }
        if self.ai.view.focus == Some(Hit::Prompt) { return false; }
        if k.mods.shift && !k.mods.ctrl && !k.mods.alt && *name == KeyName::F(10) {
            if let Some(row) = self.ai_active_row() {
                let body = self.ai.view.body;
                self.ai_rich_menu(cx, row, row.rect.x + 12.0, row.rect.y.clamp(body.y, body.bottom()));
            }
            return true;
        }
        let target = if let Some(Hit::Link(index, piece, id)) = self.ai.view.focus {
            self.ai.log.rows.get(index).and_then(|entry| self.ai_rich_row(entry.id))
                .map(|row| (row, rich::Target::Link { piece, id }))
        } else { None };
        if k.mods.ctrl && !k.mods.alt && matches!(name, KeyName::Char('a' | 'A' | 'c' | 'C')) {
            if let Some(row) = self.ai_active_row() {
                self.ai_use_row(row.id);
                let name = if matches!(name, KeyName::Char('a' | 'A')) { KeyName::Char('a') } else { KeyName::Char('c') };
                let key = Event::Key(KeyPress { name: Some(name), ..k.clone() });
                if let Outcome::Copy(text) = self.ai_row_event(cx, row, &key) { self.ai_write_clipboard(&text); }
            }
            return true;
        }
        if let Some((row, target)) = target {
            let Hit::Link(_, piece, id) = self.ai.view.focus.unwrap() else { unreachable!(); };
            let expected = self.ai.view.links.iter().find_map(|(hit, href)| (*hit == Hit::Link(row.index, piece, id)).then(|| href.clone()));
            self.ai.log.rows[row.index].rich.as_mut().unwrap().set_focused(Some(target));
            let outcome = self.ai_row_event(cx, row, &Event::Key(k.clone()));
            if let (false, Outcome::Activated(target), Some(expected)) = (k.repeat, &outcome, expected) {
                self.ai_rich_link(cx, row, *target, &expected);
            }
            if outcome.taken() { return true; }
        } else if let Some(hit) = self.ai.view.keyboard_action(k, self.ai.input, card_delay()) {
            self.ai_click(cx, hit);
            return true;
        }
        let compact = self.ai_compact_approval_open();
        let delta = match name {
            KeyName::PageDown => self.ai.view.body.h * 0.9, KeyName::PageUp => -self.ai.view.body.h * 0.9,
            KeyName::Down => 32.0, KeyName::Up => -32.0,
            KeyName::End => {
                if compact {
                    self.ai.compact_scroll = self.ai.compact_scroll_max;
                } else {
                    self.ai.log.feed.jump_to_latest();
                }
                return true;
            }
            KeyName::Home => f32::NEG_INFINITY,
            _ => return false,
        };
        if compact {
            self.ai.compact_scroll = (self.ai.compact_scroll + delta).clamp(0.0, self.ai.compact_scroll_max);
        } else {
            self.ai.log.feed.scroll_by(f64::from(delta));
        }
        true
    }


    fn ai_finish_grip(&mut self, cx: &mut Cx<'_, Msg>, released: bool) {
        if let Some(width) = self.ai.view.finish_drag(released) {
            self.saved.assistant_width = Some(width);
            self.save_layout(cx);
        }
        cx.request_redraw_all();
    }

    pub(in crate::ui::window) fn ai_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if matches!(event, Event::Focus(false) | Event::PressLost { button: Button::Left } | Event::Scale(_)) {
            self.ai_cancel_press();
            cx.cancel_timer(transcript::TIMER);
        }
        if matches!(event, Event::PointerLeave) {
            if let Some(row) = self.ai.view.hover_row.take().and_then(|id| self.ai_rich_row(id)) {
                self.ai_row_event(cx, row, event);
            }
        }
        if cx.hidden() || self.modal_open() || self.menu.is_some() || self.cal_modal() { return false; }
        // Escape does not hit-test. An assistant that still owns the keyboard keeps its
        // Escape rules while a resize is waiting for its new geometry to be painted.
        if let Some(repeat) = assistant_escape(self.focus.focused(), event) {
            if self.ai_compact_approval_open() {
                if !repeat { self.ai_compact_back(cx); }
                return true;
            }
            if self.ai_menu_event(cx, event) { return true; }
            if !self.ai.view.handles_escape(&self.ai.prompt) {
                if let Some(area) = self.ai.view.input {
                    self.ai.prompt.on_event(cx, area, true, event);
                }
                self.ai_redraw(cx);
            } else if !repeat {
                if self.ai.view.escape(self.ai.log.pending.is_some()) {
                    self.ai_hide(cx);
                    cx.request_redraw_all();
                } else {
                    self.ai_enter_transcript();
                    crate::ui::textin::cancel_area(cx, &mut self.ai.prompt);
                    cx.set_ime_focus(None);
                    self.ai_redraw(cx);
                }
            }
            return true;
        }
        if let Event::Key(k) = event {
            if matches!(k.name, Some(KeyName::Char('y' | 'Y'))) && k.mods.ctrl && k.mods.shift && !k.mods.alt {
                if !k.repeat { self.ai_toggle(cx); }
                return true;
            }
        }
        let f = self.frame(cx);
        if self.side.dragging() || self.list.dragging() { return false; }
        if self.ai.view.pointer_covered(event, self.pointer) {
            if matches!(event, Event::Press { .. } | Event::Release { .. }) { self.ai_cancel_press(); }
            return false;
        }
        if !self.ai_presented_in(&f) {
            if self.ai.view.grip.is_some() && matches!(event,
                Event::Release { button: Button::Left, .. } | Event::PressLost { button: Button::Left }) {
                self.ai_finish_grip(cx, matches!(event, Event::Release { .. }));
                return true;
            }
            return false;
        }
        let has_keyboard = self.ai_has_keyboard();
        if matches!(event, Event::Key(k) if k.name == Some(KeyName::F(6))) {
            if let Event::Key(k) = event {
                if has_keyboard { self.focus_next_pane(cx, k.mods.shift); }
            }
            return has_keyboard;
        }
        let surface = self.ai_surface(&f).unwrap_or_default();
        let compact = self.ai_compact_approval_active(&f);
        if self.ai_menu_event(cx, event) { return true; }
        if !compact && self.ai.view.input.is_none() {
            return (has_keyboard && matches!(event, Event::Key(_) | Event::Text(_) | Event::Preedit(_)))
                || matches!(event, Event::Press { x, y, .. } | Event::Release { x, y, .. } if surface.contains(*x, *y));
        }
        let pointer = self.pointer;
        if let Event::Wheel { dy, .. } = event {
            let view = &mut self.ai.view;
            if view.confirmation_rect.is_some_and(|rect| rect.contains(pointer.0, pointer.1)) {
                view.confirmation_scroll = (view.confirmation_scroll - dy).clamp(0.0, view.confirmation_max);
                self.ai_redraw(cx);
                return true;
            }
        }
        if has_keyboard { self.ai.return_card_typing_to_prompt(event); }
        let command_focus = has_keyboard && self.ai.view.focus == Some(Hit::Prompt);
        let resizing = self.ai.view.grip.is_some();
        let area = self.ai.view.input;
        let is_prompt_press = matches!(event, Event::Press { x, y, .. } if area.is_some_and(|a| a.rect.contains(*x, *y)));
        if is_prompt_press {
            self.focus.focus(Fid::Assistant);
            self.ai.view.focus = Some(Hit::Prompt);
        }
        if command_focus && !self.ai.prompt.menu_open() {
            if let Event::Key(k) = event {
                if k.name == Some(KeyName::Enter) {
                    match input_enter(k.mods, self.ai.view.ime || self.ai.prompt.preedit().is_some(), k.repeat) {
                        Enter::Send => self.ai_send(cx),
                        Enter::Newline => { self.ai.prompt.insert("\n"); }
                        Enter::Composing | Enter::Ignore => {}
                    }
                    self.ai_redraw(cx);
                    return true;
                }
            }
        }
        if let Some(area) = area {
            if self.ai.view.focus == Some(Hit::Prompt) {
                match event {
                    Event::ImeEnabled => self.ai.view.ime = true,
                    Event::ImeDisabled | Event::Focus(false) => self.ai.view.ime = false,
                    _ => {}
                }
            }
            let took = !resizing && self.ai.prompt.on_event(cx, area, self.ai.view.focus == Some(Hit::Prompt), event).taken();
            if took {
                if matches!(event, Event::PointerMove { .. }) && area.rect.contains(pointer.0, pointer.1) { cx.set_cursor(Cursor::Text); }
                self.ai_redraw(cx);
                return true;
            }
        }
        match *event {
            Event::Press { x, y, button: Button::Left, clicks, .. } if f.assistant_grip.contains(x, y) => {
                if clicks == 2 {
                    self.saved.assistant_width = Some(layout::ASSISTANT_DEFAULT);
                    self.save_layout(cx);
                } else { self.ai.view.grip = Some(Grip { offset: x - f.assistant.x, width: None }); }
                cx.request_redraw_all();
            }
            Event::PointerMove { x, .. } if resizing => {
                let grip = self.ai.view.grip.as_mut().unwrap();
                let wanted = layout::assistant_width(f.assistant.right() - x + grip.offset);
                if grip.width != Some(wanted) {
                    grip.width = Some(wanted);
                    cx.request_redraw_all();
                }
                cx.set_cursor(Cursor::ResizeEw);
            }
            Event::Release { button: Button::Left, .. } | Event::PressLost { button: Button::Left } if resizing => {
                self.ai_finish_grip(cx, matches!(event, Event::Release { .. }));
            }
            Event::PointerMove { x, y } if f.assistant_grip.contains(x, y) => cx.set_cursor(Cursor::ResizeEw),
            Event::Key(ref k) if has_keyboard => {
                if !self.ai_transcript_key(cx, k) {
                    if self.ai.view.focus.is_none() { cx.set_ime_focus(None); }
                    self.ai_redraw(cx);
                    return self.ai.view.focus.is_some();
                }
            }
            Event::MenuKey { repeat: false, .. } if has_keyboard && !command_focus => {
                if let Some(row) = self.ai_active_row() {
                    let body = self.ai.view.body;
                    self.ai_rich_menu(cx, row, row.rect.x + 12.0, row.rect.y.clamp(body.y, body.bottom()));
                }
            }
            Event::Press { x, y, button: Button::Right, .. } if self.ai.view.body.contains(x, y) => {
                if let Some(row) = self.ai_rich_at(x, y) { self.ai_rich_menu(cx, row, x, y); }
            }
            Event::Press { x, y, button: Button::Left, clicks, .. } if surface.contains(x, y) => {
                if let Some(bar) = self.ai.view.bars.iter().rev()
                    .find(|b| self.ai.view.body.contains(x, y) && b.track.contains(x, y)).copied() {
                    let (pointer, start, half) = if bar.horizontal { (x, bar.thumb.x, bar.thumb.w / 2.0) } else { (y, bar.thumb.y, bar.thumb.h / 2.0) };
                    let grab = if bar.thumb.contains(x, y) { pointer - start } else { half };
                    self.ai.view.bar_drag = Some((bar.id, grab));
                    self.ai_drag_bar(bar, pointer - grab);
                } else {
                    let hit = self.ai.view.hit(x, y);
                    self.ai.view.press_hit(hit, clicks, self.ai.input, card_delay());
                    if self.ai.view.focus.is_some() { self.focus.focus(Fid::Assistant); }
                    self.ai.view.armed_link = None;
                    if let Some(row) = self.ai_rich_at(x, y).filter(|_| hit.is_none()) {
                        self.ai_use_row(row.id);
                        let entry = &self.ai.log.rows[row.index];
                        let geometry = transcript::RowFlow::new(entry.page.as_ref().unwrap().shown(), row.rect.x + 12.0, row.rect.y);
                        let target = entry.rich.as_ref().unwrap().targets(&geometry.flow(row.scale)).into_iter()
                            .find(|at| at.rects.iter().any(|rect| rect.contains(x, y)));
                        if let Some(at) = target.filter(|_| self.ai.input.is_some() && clicks == 1) {
                            self.ai.view.armed_link = geometry.link(at.target).map(|(_, href)| (row.id, at.target, href.into()));
                        }
                        if self.ai_row_event(cx, row, event).taken() { self.ai.view.drag_row = Some(row.id); }
                    }
                }
            }
            Event::PointerMove { x, y } if self.ai.view.bar_drag.is_some() => {
                let (id, grab) = self.ai.view.bar_drag.unwrap();
                if let Some(bar) = self.ai.view.bars.iter().find(|b| b.id == id).copied() {
                    self.ai_drag_bar(bar, (if bar.horizontal { x } else { y }) - grab);
                }
            }
            Event::PointerMove { .. } if self.ai.view.drag_row.is_some() => {
                if let Some(row) = self.ai.view.drag_row.and_then(|id| self.ai_rich_row(id)) {
                    self.ai_row_event(cx, row, event);
                }
                cx.set_cursor(Cursor::Text);
            }
            Event::PointerMove { x, y } if surface.contains(x, y) => {
                if self.hover.is_some() { self.drop_hover(cx); }
                let row = self.ai_rich_at(x, y);
                let previous = std::mem::replace(&mut self.ai.view.hover_row, row.map(|row| row.id));
                if let Some(previous) = previous.filter(|previous| Some(*previous) != self.ai.view.hover_row)
                    .and_then(|id| self.ai_rich_row(id)) {
                    self.ai_row_event(cx, previous, &Event::PointerLeave);
                }
                let mut cursor = if self.ai.view.hit(x, y).is_some() { Cursor::Hand } else { Cursor::Default };
                if let Some(row) = row.filter(|_| cursor == Cursor::Default) {
                    self.ai_row_event(cx, row, event);
                    cursor = if self.ai.log.rows[row.index].rich.as_ref().unwrap().hovered().is_some() { Cursor::Hand } else { Cursor::Text };
                }
                cx.set_cursor(cursor);
            }
            Event::Release { x, y, button: Button::Left } if surface.contains(x, y) || self.ai.view.pressed.is_some()
                || self.ai.view.drag_row.is_some() || self.ai.view.bar_drag.is_some() => {
                let owner = self.ai.view.drag_row.take();
                let armed = self.ai.view.armed_link.take();
                if let Some(row) = owner.and_then(|id| self.ai_rich_row(id)) {
                    if let Outcome::Activated(target) = self.ai_row_event(cx, row, event) {
                        if let Some((_, _, href)) = armed.filter(|(id, expected, _)| *id == row.id && *expected == target) {
                            self.ai_rich_link(cx, row, target, &href);
                        }
                    }
                } else if let Some(hit) = self.ai.view.release_hit(x, y, self.ai.input, card_delay()) {
                    self.ai_click(cx, hit);
                }
                self.ai.view.bar_drag = None;
            }
            Event::Wheel { dx, dy, .. } if surface.contains(pointer.0, pointer.1) => {
                if compact {
                    if self.ai_compact_wheel(pointer, dy) { self.ai_redraw(cx); }
                    return true;
                }
                if let Some(row) = self.ai_rich_at(pointer.0, pointer.1) {
                    let entry = &mut self.ai.log.rows[row.index];
                    let geometry = transcript::RowFlow::new(entry.page.as_ref().unwrap().shown(), row.rect.x + 12.0, row.rect.y);
                    let wheeled = entry.rich.as_mut().unwrap().wheel(&geometry.flow(row.scale), pointer.0, pointer.1,
                        dx, dy, cx.mods().shift);
                    let moved = self.ai.log.feed.scroll_by(-f64::from(wheeled.rest.1));
                    if moved || wheeled.moved { self.ai_redraw(cx); }
                    return true;
                }
                let bar = self.ai.view.bars.iter().rev().find(|b| b.id != ScrollId::Log && b.area.contains(pointer.0, pointer.1)
                    && if b.horizontal { dx != 0.0 } else { dy != 0.0 }).copied();
                let mut used = false;
                if let Some(bar) = bar {
                    let before = self.ai.view.offsets.get(&bar.id).copied().unwrap_or(0.0);
                    let offset = (before - if bar.horizontal { dx } else { dy }).clamp(0.0, bar.max);
                    self.ai_scroll_to(bar.id, offset);
                    used = offset != before || bar.horizontal;
                }
                if !used && self.ai.view.body.contains(pointer.0, pointer.1) { self.ai.log.feed.scroll_by(f64::from(-dy)); }
            }
            Event::Text(_) | Event::Preedit(_) if has_keyboard => {}
            // Keep focus through the press. The drawer buttons handle it on release.
            Event::Press { x, y, button: Button::Left, .. }
                if matches!(self.target(cx, x, y), Some(Target::Rail(RailItem::Assistant) | Target::AssistantDrawer)) => return false,
            Event::Press { .. } | Event::ChildFocus(Some(_)) => {
                if has_keyboard {
                    self.ai_leave_keyboard(cx);
                    self.ai_release_focus();
                    self.ai_redraw(cx);
                }
                return false;
            }
            Event::Focus(false) | Event::PressLost { .. } => {
                if self.ai.view.grip.take().is_some() { cx.request_redraw_all(); }
                self.ai.view.pressed = None;
                self.ai.view.bar_drag = None;
                return false;
            }
            _ => return false,
        }
        self.ai_redraw(cx);
        true
    }

    pub(in crate::ui::window) fn ai_link_check_pending(&self) -> bool {
        self.ai.view.link_check.is_some()
    }

    pub(in crate::ui::window) fn ai_cancel_link_check(&mut self) -> bool {
        self.ai.view.cancel_link_check();
        if self.status != LINK_CHECK_STATUS { return false; }
        self.status.clear();
        true
    }
}

fn fetch_draft_original(client: &jmap::Client, id: &str, observe: impl Fn(tools::MailSources) + 'static) -> Result<Value, String> {
    tools::mail_observer::reader(client, observe, || client.email_body(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn activation_key(name: KeyName) -> KeyPress {
        KeyPress { name: Some(name), mods: Mods::default(), text: None, repeat: false }
    }

    #[test]
    fn reply_forward_reads_both_responses_and_keeps_the_first_phishing_flag() {
        let fixture = tools::fake::store();
        fixture.override_call(|calls| {
            let call = &calls[0];
            let full = call[1]["maxBodyValueBytes"] == jmap::TRUNCATED_BODY_REFETCH_MAX_BYTES;
            Some(Ok(vec![json!([call[0], {"accountId":"a","list":[{
                "id":"origin", "keywords":{"$phishing":!full}, "textBody":[{"partId":"1"}],
                "bodyValues":{"1":{"value": if full { "full body" } else { "cut" }, "isTruncated":!full}}
            }]},call[2]])]))
        });
        let client = fixture.client("a");
        let (tx, rx) = std::sync::mpsc::channel();
        let message = fetch_draft_original(&client, "origin", move |sources| tx.send(sources).unwrap()).unwrap();
        let observations: Vec<_> = rx.try_iter().flat_map(|sources| sources.messages).map(|(_, flag)| flag).collect();
        assert_eq!(observations, vec![Some(true), Some(false)]);
        assert_eq!(message_links_off(&message), Some(true));
        assert_eq!(message["bodyValues"]["1"]["value"], "full body");
    }

    #[test]
    fn new_chat_clears_confirmation_and_the_bounded_overlay_keeps_its_own_area() {
        let mut panel = Panel::default();
        let href = format!("https://example.test/{}", "fragment ".repeat(300));
        let target = rich::Target::Link { piece: 1, id: 1 };
        panel.view.link_confirmation = Some((1, target, href.clone()));
        let body = Rect::new(10.0, 20.0, 300.0, 400.0);
        panel.view.body = body;
        let mut bitmap = mdshared_text::Bitmap::new(360, 480);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let mut paint = Paint { p:&mut painter, pal:mdshared_ui::theme::LIGHT, view:&mut panel.view,
            pointer:(0.0, 0.0), size:13.0, small:12.0, busy:false, high_contrast:false, now:Instant::now() };
        paint.link_question(body, &href);
        assert_eq!(panel.view.body, body);
        assert!(panel.view.confirmation_rect.unwrap().h <= 116.0);
        assert!(panel.view.confirmation_max > 0.0);
        panel.new_chat();
        assert!(panel.view.link_confirmation.is_none());
        assert!(panel.view.confirmation_rect.is_none());
    }

    #[test]
    fn a_link_check_can_finish_only_once_for_the_current_fresh_gesture() {
        let mut view = View::default();
        let now = Instant::now();
        let first = view.begin_link_check(now);
        let second = view.begin_link_check(now + Duration::from_millis(1));
        assert_eq!(view.finish_link_check(&first, now + Duration::from_millis(2)), None);
        assert_eq!(view.finish_link_check(&second, now + Duration::from_millis(3)), Some(true));
        assert_eq!(view.finish_link_check(&second, now + Duration::from_millis(4)), None);
        let expired = view.begin_link_check(now);
        assert_eq!(view.finish_link_check(&expired, now + Duration::from_secs(6)), Some(false));
    }

    #[test]
    fn accessible_focus_keeps_the_prompt_when_text_or_preedit_is_pending() {
        let mut panel = Panel::default();
        panel.event(AnswerEvent::Text("[Transcript link](https://example.test)".into()));
        let targets = [Hit::Link(0, 0, 0), Hit::Reset, Hit::Close, Hit::Send, Hit::ConfirmClose,
            Hit::Actions, Hit::Settings, Hit::ClearSelection, Hit::Stop];
        for target in targets {
            panel.view.focus = Some(Hit::Prompt);
            panel.prompt.set_text("kept draft");
            assert!(!panel.accessible_move_focus(target), "{target:?}");
            assert_eq!(panel.view.focus, Some(Hit::Prompt));
            assert_eq!(panel.prompt.text(), "kept draft");
            panel.prompt.set_text("");
            panel.prompt.set_preedit(mdshared_ui::textfield::Preedit::new("か".into(), Some((0, 3))));
            assert!(!panel.accessible_move_focus(target), "{target:?}");
            assert_eq!(panel.view.focus, Some(Hit::Prompt));
            assert!(panel.prompt.preedit().is_some());
            panel.prompt.set_preedit(None);
            assert!(panel.accessible_move_focus(target));
            assert_eq!(panel.view.focus, Some(target));
        }
    }

    #[test]
    fn accessible_set_value_leaves_the_prompt_alone_during_a_turn_or_composition() {
        let mut panel = Panel::default();
        panel.accessible_set_prompt("initial text");
        assert_eq!(panel.prompt.text(), "initial text");
        panel.run = Some(Run::new(None, None));
        panel.accessible_set_prompt("replace while running");
        assert_eq!(panel.prompt.text(), "initial text");
        panel.run = None;
        panel.prompt.set_preedit(mdshared_ui::textfield::Preedit::new("か".into(), Some((0, 3))));
        panel.accessible_set_prompt("replace while composing");
        assert_eq!(panel.prompt.text(), "initial text");
        assert!(panel.prompt.preedit().is_some());
        panel.prompt.set_preedit(None);
        panel.accessible_set_prompt("replacement");
        assert_eq!(panel.prompt.text(), "replacement");
    }

    #[test]
    fn accessible_approval_focus_can_request_a_real_key_but_cannot_approve() {
        use mdshared_ui::a11y::{self, accesskit::Action};
        let mut panel = Panel::default();
        panel.open = true;
        let (event, response) = approval_event("Send a message", tools::Approve {
            report_after: false, account: None, html_links: None, html_link_count: None, name: "send_message", details: Some("Literal draft\n**not markup**".into()),
            confirm_label: Some("Send email".into()), always: true, danger: true,
        });
        panel.event(event);
        let response = response.unwrap();
        let area = Rect::new(0.0, 0.0, 300.0, 400.0);
        let mut tree = a11y::Tree::new(a11y::id("test"));
        let (region, _) = panel.accessibility_tree(area, 1.0, true, false, &mut tree);
        tree.add(tree.root(), a11y::window("Test", 1.0, vec![region]));
        let node = a11y::id(&format!("assistant.row.{}.approve", panel.log.rows[0].id));
        let update = tree.end(tree.root());
        let approve = &update.nodes.iter().find(|(id, _)| *id == node).unwrap().1;
        assert!(approve.supports_action(Action::Focus));
        assert!(!approve.supports_action(Action::Click));
        assert_eq!(approve.label(), Some("Send email"));
        assert!(update.nodes.iter().any(|(_, node)| node.value() == Some("Literal draft\n**not markup**")));
        assert!(panel.accessible_card_focus(Hit::Approve(0), true));
        assert_eq!(panel.view.focus, Some(Hit::Approve(0)));
        assert_eq!(panel.announcements.back().unwrap().1, "Press Enter to approve");
        assert_eq!(panel.log.pending, Some(0));
        assert_eq!(response.try_recv(), Err(mpsc::TryRecvError::Empty));
        assert_eq!(panel.view.keyboard_action(&activation_key(KeyName::Enter), None, Duration::ZERO), None);
    }

    #[test]
    fn accesskit_approval_focus_respects_the_prompt_and_requires_a_new_painted_delay() {
        let mut panel = Panel::default();
        panel.open = true;
        let (event, reply) = approval_event("Approve the review", tools::Approve {
            report_after: false, account: None, html_links: None, html_link_count: None, name: "send_message", details: None,
            confirm_label: None, always: true, danger: true,
        });
        panel.event(event);
        let hit = Hit::Approve(0);
        let panel_rect = Rect::new(0.0, 0.0, 300.0, 300.0);
        let rect = Rect::new(10.0, 10.0, 70.0, 25.0);
        let start = Instant::now();
        let guard = Duration::from_millis(500);
        let enter = activation_key(KeyName::Enter);
        panel.view.hit_rects.push((hit, rect));
        panel.view.record_draw(panel_rect, panel_rect, start, vec![], false);
        panel.view.focus = Some(Hit::Prompt);
        panel.prompt.set_text("unsent text");
        assert!(!panel.accessible_card_focus(hit, false));
        assert_eq!(panel.view.focus, Some(Hit::Prompt));
        panel.prompt.set_text("");
        panel.prompt.set_preedit(mdshared_ui::textfield::Preedit::new("か".into(), Some((0, 3))));
        panel.view.ime = true;
        for click in [false, true] {
            assert!(!panel.accessible_card_focus(hit, click));
            assert_eq!(panel.view.focus, Some(Hit::Prompt));
            assert!(panel.prompt.preedit().is_some());
            assert!(panel.view.ime);
        }
        panel.prompt.set_preedit(None);
        panel.view.ime = false;
        assert!(panel.accessible_card_focus(hit, false));
        let queued = Some(InputTime::new(start + 2 * guard, None));
        assert_eq!(panel.view.keyboard_action(&enter, queued, guard), None);
        panel.view.record_draw(panel_rect, panel_rect, start + 2 * guard, vec![], false);
        assert_eq!(panel.view.keyboard_action(&enter, queued, guard), None);
        let deliberate = Some(InputTime::new(start + 3 * guard, None));
        assert_eq!(panel.view.keyboard_action(&enter, deliberate, guard), Some(hit));
        assert_eq!(reply.unwrap().try_recv(), Err(mpsc::TryRecvError::Empty));
    }

    #[test]
    fn accesskit_step_focus_and_returning_text_input_use_the_card_guard() {
        let mut panel = Panel::default();
        let call = ai::ToolCall { name: "read_thread".into(), args: json!({}), id: "example".into(), invalid: false };
        panel.event(AnswerEvent::Step { call, result: tools::Outcome::ok("Details") });
        let hit = Hit::Step(0);
        let area = Rect::new(0.0, 0.0, 300.0, 300.0);
        let start = Instant::now();
        let delay = Duration::from_millis(500);
        let enter = activation_key(KeyName::Enter);
        panel.view.hit_rects.push((hit, Rect::new(10.0, 10.0, 70.0, 25.0)));
        panel.view.record_draw(area, area, start, vec![], false);
        panel.view.focus = Some(Hit::Prompt);
        panel.prompt.set_text("Unsent");
        assert!(!panel.accessible_card_focus(hit, false));
        panel.prompt.set_text("");
        panel.prompt.set_preedit(mdshared_ui::textfield::Preedit::new("か".into(), Some((0, 3))));
        assert!(!panel.accessible_card_focus(hit, false));
        assert_eq!(panel.view.focus, Some(Hit::Prompt));
        assert!(panel.prompt.preedit().is_some());
        panel.prompt.set_preedit(None);
        assert!(panel.accessible_card_focus(hit, false));
        let now = start + 2 * delay;
        let time = Some(InputTime::new(now, None));
        assert_eq!(panel.view.keyboard_action(&enter, time, delay), None);
        panel.view.record_draw(area, area, now, vec![], false);
        assert_eq!(panel.view.keyboard_action(&enter, time, delay), None);
        let time = Some(InputTime::new(now + delay, None));
        assert_eq!(panel.view.keyboard_action(&enter, time, delay), Some(hit));
        for event in [Event::Text("continued".into()),
            Event::Preedit(mdshared_ui::textfield::Preedit::new("か".into(), Some((0, 3))))] {
            assert!(panel.accessible_card_focus(hit, false));
            panel.return_card_typing_to_prompt(&event);
            assert_eq!(panel.view.focus, Some(Hit::Prompt));
            assert!(!panel.view.card_painted.contains_key(&hit));
            assert_eq!(panel.view.keyboard_action(&enter, time, delay), None);
        }
    }

    #[test]
    fn streaming_last_row_reuses_completed_accesskit_text_and_link_semantics() {
        use mdshared_ui::a11y;
        let mut panel = Panel::default();
        for i in 0..4 {
            panel.event(AnswerEvent::Text(format!("Completed {i} [link](https://example.test)")));
            panel.event(AnswerEvent::Done);
        }
        panel.event(AnswerEvent::Text("Streaming start".into()));
        let mut bitmap = mdshared_text::Bitmap::new(400, 400);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let rect = Rect::new(0.0, 0.0, 400.0, 400.0);
        panel.view.body = rect;
        panel.log.feed.set_view(400.0);
        let mut tree = a11y::Tree::new(a11y::id("assistant.semantics.test"));
        let mut draw = |panel: &mut Panel| {
            let log = &mut panel.log;
            for (i, row) in log.rows.iter_mut().enumerate().filter(|(_, row)| row.rich.is_some()) {
                let (height, _) = render::measure(&mut painter, mdshared_ui::theme::LIGHT, i, row, &log.layouts, &log.redactor,
                    350.0, 13.0, false, log.streaming == Some(i), false, None);
                log.feed.set_height(i, height);
            }
            let (region, _) = panel.accessibility_tree(rect, 1.0, true, false, &mut tree);
            tree.add(tree.root(), a11y::window("Test", 1.0, vec![region]));
            tree.end(tree.root())
        };
        draw(&mut panel);
        let counts = |panel: &Panel| panel.log.rows.iter().filter_map(|entry| entry.page.as_ref())
            .map(|page| page.semantic_builds.get()).collect::<Vec<_>>();
        let node_counts = |panel: &Panel| panel.log.rows.iter().filter(|entry| entry.rich.is_some())
            .map(|entry| panel.view.a11y_text_builds[&entry.id]).collect::<Vec<_>>();
        assert_eq!(counts(&panel), [1; 5]);
        assert_eq!(node_counts(&panel), [1; 5]);
        assert_eq!(panel.view.a11y_text_clones, 5);
        panel.event(AnswerEvent::Text(" and later text".into()));
        let update = draw(&mut panel);
        assert_eq!(counts(&panel), [1, 1, 1, 1, 2]);
        assert_eq!(node_counts(&panel), [1, 1, 1, 1, 2]);
        assert_eq!(panel.view.a11y_text_clones, 10);
        assert!(update.nodes.iter().any(|(_, node)| node.value() == Some("Streaming start and later text")));
    }

    #[test]
    fn accesskit_focus_reveals_the_result_at_the_bottom_of_a_tall_card() {
        let mut panel = Panel::default();
        let call = ai::ToolCall { name: "search_mail".into(), args: json!({}), id: "search".into(), invalid: false };
        let mut result = tools::Outcome::ok("results");
        result.found = (0..20).map(|i| tools::mail::FoundMessage {
            message: MessageId { login: "login".into(), account: "account".into(), id: i.to_string() },
            header: json!({"subject":format!("Result {i}")}),
        }).collect();
        panel.event(AnswerEvent::Step { call, result });
        panel.log.toggle(0);
        let mut bitmap = mdshared_text::Bitmap::new(350, 180);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let body = Rect::new(0.0, 0.0, 350.0, 180.0);
        panel.view.body = body;
        panel.log.feed.set_view(body.h);
        let log = &mut panel.log;
        let (height, _) = render::measure(&mut painter, mdshared_ui::theme::LIGHT, 0, &mut log.rows[0],
            &log.layouts, &log.redactor, 320.0, 13.0, false, false, false, None);
        log.feed.set_height(0, height);
        log.feed.scroll_to(0.0);
        let hit = Hit::Found(0, 19);
        let rect = log.rows[0].page.as_ref().unwrap().shown().iter().find_map(|item| match item.shape {
            render::Shape::Control { hit: found, .. } if found == hit => Some(item.rect),
            _ => None,
        }).unwrap();
        assert!(rect.y > body.bottom());
        assert!(panel.accessible_card_focus(hit, false));
        assert_eq!(panel.view.focus, Some(hit));
        let row = panel.log.feed.rect(body, 0);
        assert!(row.y + rect.y >= body.y && row.y + rect.bottom() <= body.bottom());
        assert!(!panel.view.action_ready(hit, None, Duration::ZERO));
    }

    #[test]
    fn accesskit_exposes_errors_and_follows_the_composer_tab_order() {
        use mdshared_ui::a11y;
        let mut panel = Panel::default();
        let rect = Rect::new(0.0, 0.0, 300.0, 400.0);
        panel.view.body = rect;
        panel.view.input = Some(Area::new(rect, Face::Ui, 13.0, 1.0));
        panel.event(AnswerEvent::Error("The mail server closed the connection.".into()));
        for sending in [false, true] {
            let button = if sending { Hit::Stop } else { Hit::Send };
            panel.view.hit_rects = vec![(button, rect), (Hit::Actions, rect)];
            let mut tree = a11y::Tree::new(a11y::id("test"));
            let (region, _) = panel.accessibility_tree(rect, 1.0, true, false, &mut tree);
            tree.add(tree.root(), a11y::window("Test", 1.0, vec![region]));
            let update = tree.end(tree.root());
            let region = &update.nodes.iter().find(|(id, _)| *id == region).unwrap().1;
            let expected = [a11y::id("assistant.prompt"), a11y::id("assistant.Actions"), a11y::id(&format!("assistant.{button:?}"))];
            assert!(region.children().windows(3).any(|window| window == expected));
            assert!(update.nodes.iter().any(|(_, node)| node.label() == Some("Assistant error")));
            assert!(update.nodes.iter().any(|(_, node)| node.value() == Some("The mail server closed the connection.")));
        }
    }

    #[test]
    fn cancelling_rich_gestures_releases_two_distinct_row_owners() {
        let mut panel = Panel::default();
        panel.event(AnswerEvent::Text("[Drag](https://example.test)".into()));
        panel.event(AnswerEvent::TurnStart);
        panel.event(AnswerEvent::Text(format!("~~~\n{}\n~~~", "a long code line ".repeat(90))));
        let mut bitmap = mdshared_text::Bitmap::new(350, 180);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let pages: Vec<_> = panel.log.rows.iter().enumerate().map(|(i, entry)|
            render::row(&mut painter, mdshared_ui::theme::LIGHT, i, &entry.row, 320.0, 13.0, false, None)).collect();
        let flows: Vec<_> = pages.iter().map(|page| transcript::RowFlow::new(page.shown(), 0.0, 0.0)).collect();
        let now = Instant::now();
        let link = panel.log.rows[0].rich.as_mut().unwrap();
        let link_flow = flows[0].flow(1.0);
        let rect = link.targets(&link_flow)[0].rects[0];
        let link_at = (rect.cx(), rect.cy());
        link.press(&link_flow, link_at.0, link_at.1, Mods::default(), 1, now);
        let scroll = pages[1].shown().iter().find_map(|item| match &item.shape {
            render::Shape::Scroll { children, .. } => Some((item.rect, children[0].rect)),
            _ => None,
        }).unwrap();
        let code_at = (scroll.0.x + scroll.1.x + 12.0, scroll.0.y + scroll.1.cy());
        let code = panel.log.rows[1].rich.as_mut().unwrap();
        let code_flow = flows[1].flow(1.0);
        code.press(&code_flow, code_at.0, code_at.1, Mods::default(), 1, now);
        code.pointer_move(&code_flow, scroll.0.right() + 30.0, code_at.1, now);
        assert!(code.deadline().is_some());
        panel.view.drag_row = Some(panel.log.rows[0].id);
        panel.view.timer_row = Some(panel.log.rows[1].id);
        panel.view.cancel_rich(&mut panel.log);
        assert_eq!((panel.view.drag_row, panel.view.timer_row), (None, None));
        for ((entry, flow), (x, y)) in panel.log.rows.iter_mut().zip(&flows).zip([link_at, code_at]) {
            let view = entry.rich.as_mut().unwrap();
            assert!(view.deadline().is_none());
            assert!(!view.release(&flow.flow(1.0), x, y).taken());
        }
    }

    #[test]
    fn unchanged_frames_rebuild_no_accesskit_nodes() {
        use mdshared_ui::a11y;
        let mut panel = Panel::default();
        let rect = Rect::new(0.0, 0.0, 300.0, 400.0);
        let mut tree = a11y::Tree::new(a11y::id("assistant.test"));
        let rebuild = |panel: &mut Panel, tree: &mut a11y::Tree, area, focused| {
            let changed = panel.accessibility_dirty(Some(area), 1.0, focused, false);
            tree.begin();
            let (region, focus) = panel.accessibility_tree(area, 1.0, focused, false, tree);
            tree.add(tree.root(), a11y::window("Test", 1.0, vec![region]));
            tree.end(focus.unwrap_or(tree.root()));
            changed
        };
        assert!(rebuild(&mut panel, &mut tree, rect, true));
        for _ in 0..60 { assert!(!rebuild(&mut panel, &mut tree, rect, true)); }
        assert_eq!(panel.view.a11y_builds, 1);
        panel.event(AnswerEvent::Text("A streamed answer".into()));
        assert!(rebuild(&mut panel, &mut tree, rect, true));
        panel.view.focus = Some(Hit::Transcript);
        assert!(rebuild(&mut panel, &mut tree, rect, true));
        panel.view.body = rect;
        assert!(rebuild(&mut panel, &mut tree, rect, true));
        assert_eq!(panel.view.a11y_builds, 4);
    }

    #[test]
    fn invalidating_or_blurring_cancels_an_armed_richview_drag() {
        for (blur, timer_only) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut panel = Panel::default();
            panel.event(AnswerEvent::Text("[Target](https://example.test)".into()));
            let mut bitmap = mdshared_text::Bitmap::new(400, 400);
            let mut gfx = mdshared_ui::gfx::Gfx::new();
            let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
            let entry = &mut panel.log.rows[0];
            let page = render::row(&mut painter, mdshared_ui::theme::LIGHT, 0, &entry.row, 300.0, 13.0, false, None);
            let geometry = transcript::RowFlow::new(page.shown(), 12.0, 20.0);
            let flow = geometry.flow(1.0);
            let rich = entry.rich.as_mut().unwrap();
            let rect = rich.targets(&flow)[0].rects[0];
            let (x, y) = (rect.cx(), rect.cy());
            let now = Instant::now();
            rich.press(&flow, x, y, Mods::default(), 1, now);
            if timer_only { panel.view.timer_row = Some(entry.id); }
            else { panel.view.drag_row = Some(entry.id); }
            if blur { panel.view.blur(&mut panel.log); } else { panel.view.invalidate_geometry(&mut panel.log); }
            assert!(panel.view.drag_row.is_none() && panel.view.timer_row.is_none());
            let rich = panel.log.rows[0].rich.as_mut().unwrap();
            assert!(!rich.release(&flow, x, y).taken());
            rich.pointer_move(&flow, x + 80.0, y, now);
            assert!(!rich.has_selection());
        }
    }

    #[test]
    fn queued_card_input_needs_two_verified_frames_and_the_original_timestamp() {
        let now = Instant::now();
        let guard = Duration::from_millis(600);
        let panel = Rect::new(0.0, 0.0, 300.0, 500.0);
        let rect = Rect::new(10.0, 10.0, 40.0, 20.0);
        let hit = Hit::Approve(0);
        let mut view = View { focus: Some(hit), ..View::default() };
        view.add(hit, rect, true);
        let enter = activation_key(KeyName::Enter);
        let frame_tick = u32::MAX - 100;
        let later = now + guard * 4;
        let input = |tick| Some(InputTime::new(later, Some(tick)));
        assert!(!view.record_geometry(panel, panel, vec![], false).1.is_empty());
        assert_eq!(view.keyboard_action(&enter, input(1_000), guard), None);
        assert!(!view.card_presented(true, [(hit, rect, false)], InputTime::new(now, Some(frame_tick))));
        let first = now + Duration::from_millis(10);
        view.record_geometry(panel, panel, vec![], false);
        assert!(view.card_presented(true, [(hit, rect, true)], InputTime::new(first, Some(frame_tick - 10))));
        assert_eq!(view.keyboard_action(&enter, input(1_000), guard), None);
        let second = first + Duration::from_millis(10);
        view.record_geometry(panel, panel, vec![], false);
        assert!(!view.card_presented(true, [(hit, rect, true)], InputTime::new(second, Some(frame_tick))));
        for tick in [frame_tick - 1, frame_tick, frame_tick.wrapping_add(599)] {
            assert_eq!(view.keyboard_action(&enter, input(tick), guard), None);
            view.press_hit(Some(hit), 1, input(tick), guard);
            assert_eq!(view.release_hit(15.0, 15.0, input(1_000), guard), None);
        }
        assert_eq!(view.keyboard_action(&enter, None, guard), None);
        assert_eq!(view.keyboard_action(&enter, input(1_000), guard), Some(hit));
        view.press_hit(Some(hit), 1, input(1_000), guard);
        assert_eq!(view.release_hit(15.0, 15.0, input(frame_tick - 1), guard), None);
        view.press_hit(Some(hit), 1, input(1_000), guard);
        assert_eq!(view.release_hit(15.0, 15.0, input(1_010), guard), Some(hit));
    }

    #[test]
    fn new_approval_cannot_inherit_focus_or_a_held_press() {
        let now = Instant::now();
        let guard = Duration::from_millis(500);
        let panel = Rect::new(0.0, 0.0, 300.0, 500.0);
        let rect = Rect::new(10.0, 10.0, 40.0, 20.0);
        let confirm = Hit::Approve(2);
        let enter = activation_key(KeyName::Enter);
        let mut view = View { focus: Some(Hit::Prompt), ..View::default() };
        view.add(confirm, rect, true);
        view.press_hit(Some(confirm), 1, Some(InputTime::new(now, None)), guard);
        view.record_draw(panel, panel, now + Duration::from_millis(10), vec![], false);
        assert_eq!(view.focus, Some(Hit::Prompt));
        assert!(view.pressed.is_none());
        view.press_hit(Some(confirm), 1, Some(InputTime::new(now + guard, None)), guard);
        assert_eq!(view.focus, Some(Hit::Prompt));
        assert!(view.pressed.is_none());
        assert_eq!(view.keyboard_action(&enter, Some(InputTime::new(now + guard * 2, None)), guard), None);
        view.focus = Some(confirm); // explicit Tab navigation
        assert_eq!(view.keyboard_action(&enter, Some(InputTime::new(now + guard, None)), guard), None);
        assert_eq!(view.keyboard_action(&enter, Some(InputTime::new(now + guard * 2, None)), guard), Some(confirm));
        assert!(view.pressed.is_none()); // holding through the grace period never arms a click
        view.press_hit(Some(confirm), 1, Some(InputTime::new(now + guard * 2, None)), guard);
        assert_eq!(view.pressed, Some(confirm));
    }

    #[test]
    fn a_point_on_screen_cannot_arm_an_approval_that_extends_past_the_client_or_monitor() {
        let now = Instant::now();
        let panel = Rect::new(0.0, 0.0, 280.0, 500.0);
        let button = Rect::new(70.0, 20.0, 20.0, 16.0);
        let monitor = [(-100, 0, 100, 80), (10, 0, 100, 80)];
        let fit = |client_width, offset| card_on_screen(button, 1.25, offset, (client_width, 120), monitor);
        let approve = Hit::Approve(0);
        let mut view = View { focus: Some(approve), ..View::default() };
        view.add(approve, button, true);
        // The left-side sample can still fit when the right edge clips or crosses a monitor gap.
        for (client_width, origin) in [(105, (-125, 0)), (120, (-100, 0))] {
            for _ in 0..2 {
                assert_eq!(view.record_geometry(panel, panel, vec![], false).1, vec![(approve, button)]);
                view.card_presented(true, [(approve, button, fit(client_width, origin))], InputTime::new(now, None));
            }
            assert!(!fit(client_width, origin));
            assert_eq!(view.keyboard_action(&activation_key(KeyName::Enter),
                Some(InputTime::new(now + Duration::from_secs(2), None)), Duration::from_millis(500)), None);
        }
        assert!(fit(120, (-125, 0)));
    }

    #[test]
    fn a_visible_control_cannot_arm_approve_with_its_own_sample() {
        let now = Instant::now();
        let guard = Duration::from_millis(500);
        let panel = Rect::new(0.0, 0.0, 280.0, 500.0);
        let approve = Hit::Approve(0);
        let skip = Hit::Skip(0);
        let approve_rect = Rect::new(10.0, 200.0, 90.0, 26.0);
        let skip_rect = Rect::new(110.0, 240.0, 90.0, 26.0);
        let mut view = View { focus: Some(approve), ..View::default() };
        view.add(approve, approve_rect, true);
        view.add(skip, skip_rect, true);
        for tick in [1000, 1100] {
            let (_, samples) = view.record_geometry(panel, panel, vec![], false);
            assert_eq!(samples.len(), 2);
            view.card_presented(true, samples.into_iter().map(|(hit, rect)| (hit, rect, hit == skip)),
                InputTime::new(now, Some(tick)));
        }
        let enter = activation_key(KeyName::Enter);
        let hardware = Some(InputTime::new(now + Duration::from_secs(2), Some(3000)));
        assert_eq!(view.keyboard_action(&enter, hardware, guard), None);
        view.focus = Some(skip);
        assert_eq!(view.keyboard_action(&enter, hardware, guard), Some(skip));
    }

    #[test]
    fn an_offscreen_present_disarms_a_focused_approval_even_without_a_sample() {
        let now = Instant::now();
        let guard = Duration::from_millis(500);
        let panel = Rect::new(0.0, 0.0, 280.0, 500.0);
        let button = Rect::new(10.0, 70.0, 90.0, 26.0);
        let approve = Hit::Approve(0);
        let enter = activation_key(KeyName::Enter);
        let mut sh = Shell::new(false);
        sh.ai.open = true;
        let (card, reply) = approval_event("Send a message", tools::Approve {
            report_after: false, account: None, html_links: None, html_link_count: None, name: "send_message", details: None,
            confirm_label: None, always: true, danger: true,
        });
        sh.ai.event(card);
        let reply = reply.unwrap();
        let view = &mut sh.ai.view;
        view.add(approve, button, true);
        view.record_draw(panel, panel, now, vec![], false);
        view.focus = Some(approve);
        let hardware = |seconds| Some(InputTime::new(now + Duration::from_secs(seconds), Some(1000 * seconds as u32)));
        assert_eq!(view.keyboard_action(&enter, hardware(2), guard), Some(approve));
        view.press_hit(Some(approve), 1, hardware(2), guard);
        assert_eq!(view.pressed, Some(approve));

        let offscreen = now + Duration::from_secs(3);
        let (_, sample) = view.record_geometry(panel, Rect::new(0.0, 0.0, 20.0, 20.0), vec![], false);
        assert!(sample.is_empty());
        view.card_presented(false, [], InputTime::new(offscreen, Some(3000)));
        assert_eq!(view.focus, Some(approve));
        assert_eq!(view.pressed, None);
        assert_eq!(view.keyboard_action(&enter, hardware(4), guard), None);
        assert_eq!(sh.ai.log.pending, Some(0));
        assert_eq!(reply.try_recv(), Err(mpsc::TryRecvError::Empty));

        for (seconds, ready) in [(5, false), (6, true)] {
            assert!(!view.record_geometry(panel, panel, vec![], false).1.is_empty());
            view.card_presented(true, [(approve, button, true)], hardware(seconds).unwrap());
            assert_eq!(view.keyboard_action(&enter, hardware(seconds + 1), guard), ready.then_some(approve));
        }
        assert!(!view.record_geometry(panel, panel, vec![], false).1.is_empty(), "repaint of an armed control is sampled");
        view.card_presented(true, [(approve, button, false)], hardware(8).unwrap());
        assert_eq!(view.keyboard_action(&enter, hardware(9), guard), None);
    }

    #[test]
    fn synthetic_input_in_live_automation_leaves_approval_pending() {
        let now = Instant::now();
        let guard = Duration::from_millis(500);
        let panel = Rect::new(0.0, 0.0, 280.0, 500.0);
        let button = Rect::new(10.0, 70.0, 90.0, 26.0);
        let approve = Hit::Approve(0);
        let enter = activation_key(KeyName::Enter);
        let mut sh = Shell::new(false);
        sh.background = true;
        sh.session = Session::Live {
            client: std::sync::Arc::new(crate::jmap::Client::fake("https://mail.test", "a", &[], |_| unreachable!())),
        };
        sh.ai.open = true;
        let (approval, reply) = approval_event("Send a message", tools::Approve {
            report_after: false, account: None, html_links: None, html_link_count: None, name: "send_message", details: None,
            confirm_label: None, always: true, danger: true,
        });
        sh.ai.event(approval);
        let reply = reply.unwrap();
        sh.ai.view.add(approve, button, true);
        sh.ai.view.record_draw(panel, panel, now, vec![], false);
        sh.ai.view.focus = Some(approve);
        let late = now + guard * 2;
        let synthetic = sh.approval_input_time(late, None);
        assert!(!sh.demo_approval_automation());
        assert_eq!(sh.ai.view.keyboard_action(&enter, synthetic, guard), None);
        sh.ai.view.press_hit(Some(approve), 1, synthetic, guard);
        assert_eq!(sh.ai.view.release_hit(15.0, 75.0, synthetic, guard), None);
        assert_eq!(sh.ai.log.pending, Some(0));
        assert_eq!(reply.try_recv(), Err(mpsc::TryRecvError::Empty));
        let hardware = sh.approval_input_time(late, Some(InputTime::new(late, Some(10_000))));
        assert_eq!(sh.ai.view.keyboard_action(&enter, hardware, guard), Some(approve));

        sh.session = Session::Demo { account: 0 };
        let automation = sh.approval_input_time(late, None);
        assert!(sh.demo_approval_automation());
        assert_eq!(sh.ai.view.keyboard_action(&enter, automation, guard), Some(approve));
    }

    #[test]
    fn hidden_approval_cannot_take_enter_space_or_an_old_click() {
        let now = Instant::now();
        let guard = Duration::from_millis(500);
        let panel = Rect::new(420.0, 0.0, 280.0, 500.0);
        let button = Rect::new(451.0, 70.0, 90.0, 26.0);
        let approve = Hit::Approve(0);

        for dpi_settling in [false, true] {
            let mut sh = Shell::new(true);
            sh.session = Session::Demo { account: 0 };
            sh.ai.open = true;
            let (approval, reply) = approval_event("Send a message", tools::Approve {
                report_after: false, account: None, html_links: None, html_link_count: None, name: "send_message", details: None, confirm_label: None, always: true, danger: true,
            });
            sh.ai.event(approval);
            let reply = reply.unwrap();
            sh.ai.view.add(approve, button, true);
            sh.ai.view.record_draw(panel, panel, now, vec![], false);
            sh.ai.view.press_hit(Some(approve), 1, Some(InputTime::new(now + guard, None)), guard);
            assert_eq!(sh.ai.view.pressed, Some(approve));
            assert_eq!(sh.ai.view.focus, Some(approve));
            assert!(sh.ai.view.presented_in(panel));
            let narrow_room = layout::ASSISTANT_MIN - 1.0;
            if !dpi_settling { assert!(sh.ai.sync_width(narrow_room)); }
            // At the Scale notification, the width preference is unchanged, but the
            // temporary logical size still has no slot that can paint the assistant.
            assert_eq!(sh.ai.width_hidden, !dpi_settling);
            assert!(!sh.ai_fits_layout(narrow_room));
            assert!(!sh.ai.view.presented_in(Rect::default()));
            sh.ai.view.forget_unplaced_panel(Rect::default(), &mut sh.ai.log);
            assert!(sh.ai.view.focus.is_none());

            for key in [KeyName::Enter, KeyName::Space] {
                assert_eq!(sh.ai.view.keyboard_action(&activation_key(key), Some(InputTime::new(now + guard, None)), guard), None);
            }
            assert_eq!(sh.ai.view.release_hit(460.0, 75.0, Some(InputTime::new(now + guard, None)), guard), None);
            sh.ai.view.press_hit(Some(approve), 1, Some(InputTime::new(now + guard, None)), guard);
            assert_eq!(sh.ai.view.release_hit(460.0, 75.0, Some(InputTime::new(now + guard, None)), guard), None);
            assert!(sh.ai.open);
            assert_eq!(sh.ai.log.pending, Some(0));
            assert_eq!(reply.try_recv(), Err(mpsc::TryRecvError::Empty));

            sh.ai.view.add(approve, button, true);
            sh.ai.view.record_draw(panel, panel, now + guard * 2, vec![], false);
            sh.ai.view.focus = Some(approve);
            let space = activation_key(KeyName::Space);
            assert_eq!(sh.ai.view.keyboard_action(&space, Some(InputTime::new(now + guard * 2, None)), guard), None);
            assert_eq!(sh.ai.view.keyboard_action(&space, Some(InputTime::new(now + guard * 3, None)), guard), Some(approve));
        }
    }

    #[test]
    fn foreground_overlays_disarm_the_covered_card_and_only_it() {
        let now = Instant::now();
        let guard = Duration::from_millis(500);
        let panel = Rect::new(0.0, 0.0, 300.0, 500.0);
        let button = Rect::new(20.0, 250.0, 90.0, 26.0);
        let separate = Rect::new(150.0, 250.0, 90.0, 26.0);
        let approve = Hit::Approve(0);
        let draft = Hit::Draft(1, 0, DraftAction::Reply);
        let overlay = Rect::new(100.0, 248.0, 12.0, 30.0);
        let mut view = View::default();
        view.add(approve, button, true);
        view.add(draft, separate, true);
        view.record_draw(panel, panel, now, vec![], false);
        view.press_hit(Some(approve), 1, Some(InputTime::new(now + guard, None)), guard);
        assert_eq!(view.pressed, Some(approve));
        view.record_draw(panel, overlay, now + guard, vec![overlay], false);
        assert!(view.pressed.is_none());
        assert!(view.action_ready(draft, Some(InputTime::new(now + guard, None)), guard));
        // Even a click outside the overlay cannot activate a partly covered control.
        assert!(!view.action_ready(approve, Some(InputTime::new(now + guard, None)), guard));
        assert_eq!(view.keyboard_action(&activation_key(KeyName::Enter), Some(InputTime::new(now + guard, None)), guard), None);
        assert!(view.record_draw(panel, overlay, now + guard * 2, vec![], false));
        assert!(!view.action_ready(approve, Some(InputTime::new(now + guard * 2, None)), guard));
        assert!(!view.record_draw(panel, panel, now + guard * 2, vec![], false));
        assert!(view.action_ready(approve, Some(InputTime::new(now + guard * 3, None)), guard));
    }

    #[test]
    fn releasing_after_scrolling_an_approval_out_and_back_needs_a_new_press() {
        let now = Instant::now();
        let guard = Duration::from_millis(500);
        let panel = Rect::new(0.0, 0.0, 300.0, 500.0);
        let button = Rect::new(20.0, 250.0, 90.0, 26.0);
        let approve = Hit::Approve(0);
        let mut view = View::default();
        view.add(approve, button, true);
        view.record_draw(panel, panel, now, vec![], false);
        view.press_hit(Some(approve), 1, Some(InputTime::new(now + guard, None)), guard);
        assert_eq!(view.pressed, Some(approve));
        view.hit_rects.clear();
        view.record_draw(panel, panel, now + guard * 2, vec![], false);
        view.add(approve, button, true);
        view.record_draw(panel, panel, now + guard * 3, vec![], false);
        assert!(view.action_ready(approve, Some(InputTime::new(now + guard * 4, None)), guard));
        assert_eq!(view.release_hit(28.0, 258.0, Some(InputTime::new(now + guard * 4, None)), guard), None);
        view.press_hit(Some(approve), 1, Some(InputTime::new(now + guard * 4, None)), guard);
        assert_eq!(view.release_hit(28.0, 258.0, Some(InputTime::new(now + guard * 4, None)), guard), Some(approve));
    }

    #[test]
    fn escape_belongs_to_the_focused_assistant_with_stale_geometry() {
        let mut sh = Shell::new(true);
        sh.focus.focus(Fid::Assistant);
        let mut view = View::default();
        let panel = Rect::new(420.0, 0.0, 280.0, 500.0);
        view.record_draw(panel, panel, Instant::now(), vec![], false);
        assert!(!view.presented_in(Rect::new(420.0, 0.0, 285.0, 500.0)));
        let escape = Event::Key(activation_key(KeyName::Escape));
        assert_eq!(assistant_escape(sh.focus.focused(), &escape), Some(false));
        view.focus = Some(Hit::Approve(0));
        assert!(!view.escape(true));
        assert_eq!(view.focus, Some(Hit::Transcript));
        assert!(!view.escape(true));
        sh.focus.focus(Fid::Reader);
        assert_eq!(assistant_escape(sh.focus.focused(), &escape), None);
    }

    #[test]
    fn a_card_control_needs_paint_and_a_fresh_delay_after_scrolling_into_view() {
        let now = Instant::now();
        let guard = Duration::from_millis(500);
        let panel = Rect::new(0.0, 0.0, 300.0, 500.0);
        let rect = Rect::new(20.0, 250.0, 60.0, 30.0);
        let mut view = View::default();
        let hit = Hit::Draft(0, 0, DraftAction::Reply);
        view.record_draw(panel, panel, now, vec![], false);
        view.add(hit, rect, true);
        view.record_draw(panel, Rect::new(0.0, 0.0, 300.0, 80.0), now, vec![], false);
        assert!(!view.action_ready(hit, Some(InputTime::new(now + guard, None)), guard));
        view.record_draw(panel, rect, now + guard, vec![], false);
        assert!(!view.action_ready(hit, Some(InputTime::new(now + guard, None)), guard));
        assert!(view.action_ready(hit, Some(InputTime::new(now + guard * 2, None)), guard));
        view.hit_rects.clear();
        view.record_draw(panel, panel, now + guard * 2, vec![], false);
        view.add(hit, rect, true);
        view.record_draw(panel, panel, now + guard * 3, vec![], false);
        assert!(!view.action_ready(hit, Some(InputTime::new(now + guard * 3, None)), guard));
    }

    #[test]
    fn hiding_or_losing_a_splitter_grab_cannot_commit_the_trial_width() {
        let mut view = View { grip: Some(Grip { offset: 2.0, width: Some(525.0) }), ..View::default() };
        view.add(Hit::Send, Rect::new(0.0, 0.0, 40.0, 20.0), true);
        view.hide(&mut Log::default());
        assert_eq!(view.hit(3.0, 3.0), None);
        assert_eq!(view.drag_width(), None);
        assert_eq!(view.finish_drag(true), None);
        view.grip = Some(Grip { offset: 4.0, width: Some(510.0) });
        assert_eq!(view.finish_drag(false), None);
        view.grip = Some(Grip { offset: 4.0, width: Some(510.0) });
        assert_eq!(view.finish_drag(true), Some(510.0));
    }

    #[test]
    fn escape_goes_to_the_text_area_during_preedit_and_keeps_prompt_focus() {
        let mut view = View { focus: Some(Hit::Prompt), ime: true, ..Default::default() };
        let mut prompt = TextArea::new();
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let area = Area::new(Rect::new(0.0, 0.0, 200.0, 50.0), Face::Ui, 13.0, 1.0);
        let now = Instant::now();
        prompt.set_text("Draft question");
        assert!(view.handles_escape(&prompt)); // IME enabled, but no composition
        let preedit = Event::Preedit(mdshared_ui::textfield::Preedit::new("か".into(), Some((0, 3))));
        prompt.route(&mut gfx, area, true, Mods::default(), now, &preedit);
        assert!(prompt.preedit().is_some());
        assert!(!view.handles_escape(&prompt));
        let escape = Event::Key(KeyPress { name: Some(KeyName::Escape), mods: Mods::default(), text: None, repeat: false });
        assert!(prompt.route(&mut gfx, area, true, Mods::default(), now, &escape).0.taken());

        // The input method reports that Escape cancelled the composition.
        prompt.route(&mut gfx, area, true, Mods::default(), now, &Event::Preedit(None));
        assert_eq!(view.focus, Some(Hit::Prompt));
        assert_eq!(prompt.text(), "Draft question");
        assert!(view.handles_escape(&prompt));
        assert!(!view.escape(false));
        assert_eq!(view.focus, Some(Hit::Transcript));
    }

    #[test]
    fn escape_leaves_the_prompt_and_only_closes_from_an_unblocked_dock() {
        let mut view = View { focus: Some(Hit::Prompt), ..Default::default() };
        assert!(!view.escape(true));
        assert_eq!(view.focus, Some(Hit::Transcript));
        assert!(!view.escape(true));
        view.focus = Some(Hit::Approve(7));
        assert!(!view.escape(true));
        assert_eq!(view.focus, Some(Hit::Transcript));
        assert!(!view.escape(true));

        view.focus = Some(Hit::Prompt);
        assert!(!view.escape(false));
        assert_eq!(view.focus, Some(Hit::Transcript));
        assert!(view.escape(false));
    }

    #[test]
    fn closing_a_pending_card_requires_its_own_painted_confirmation() {
        let mut view = View::default();
        let rect = Rect::new(10.0, 10.0, 84.0, 26.0);
        assert!(view.request_close(None));
        assert!(!view.request_close(Some(2)));
        assert!(!view.request_close(Some(2)));
        view.add(Hit::ConfirmClose, rect, true);
        assert!(!view.request_close(Some(2)));
        view.add(Hit::ConfirmClose, rect, true);
        let panel = Rect::new(0.0, 0.0, 200.0, 400.0);
        view.record_draw(panel, panel, Instant::now(), vec![rect], false);
        assert!(!view.request_close(Some(2)));
        view.add(Hit::ConfirmClose, rect, true);
        view.record_draw(panel, panel, Instant::now(), vec![], false);
        assert!(view.request_close(Some(2)));
        assert!(!view.request_close(Some(3)));
        assert!(!view.request_close(Some(3)));
        view.add(Hit::ConfirmClose, rect, true);
        assert!(!view.escape(true));
        assert!(view.rect(Hit::ConfirmClose).is_none());
        assert!(!view.request_close(Some(3)));
    }

    #[test]
    fn enter_routes_send_newline_repeat_and_ime() {
        assert_eq!(input_enter(Mods::default(), false, false), Enter::Send);
        let shift = Mods { shift: true, ..Mods::default() };
        assert_eq!(input_enter(shift, false, false), Enter::Newline);
        assert_eq!(input_enter(shift, true, false), Enter::Composing);
        assert_eq!(input_enter(Mods::default(), true, false), Enter::Composing);
        assert_eq!(input_enter(Mods::default(), false, true), Enter::Ignore);
    }
}
