//! Formatting controls for the opt-in RTE body.
use crate::ui::tokens as tk;
use crate::rte::{editor::Editor, html::link_url, model::{Kind, Mark, Marks}};
use mdshared_ui::{
    controls::{button, field::{self, FramedField}},
    gfx::{Face, Painter, Rect},
    host::{Button, Cx, Event, KeyPress},
    keys::KeyName,
    textfield::{FieldInput, FieldOutcome}, theme::Palette,
};

use super::{caret, composer::{Look, Part}, fieldstyle, icons, textin};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    Style,
    Heading(u8),
    CodeBlock,
    Mark(Mark),
    Bullet,
    Ordered,
    Indent,
    Outdent,
    Quote,
    Link,
    Clear,
}

impl Format {
    pub const BAR: [Self; 13] = [
        Self::Style, Self::Mark(Mark::Bold), Self::Mark(Mark::Italic), Self::Mark(Mark::Underline),
        Self::Mark(Mark::Strike), Self::Mark(Mark::Code), Self::Bullet, Self::Ordered, Self::Outdent,
        Self::Indent, Self::Quote, Self::Link, Self::Clear,
    ];
    pub const COMPACT: [Self; 6] = [
        Self::Style, Self::Mark(Mark::Bold), Self::Mark(Mark::Italic), Self::Mark(Mark::Underline),
        Self::Bullet, Self::Link,
    ];
    pub const STYLES: [Self; 5] = [Self::Heading(0), Self::Heading(1), Self::Heading(2), Self::Heading(3), Self::CodeBlock];

    pub fn current_style(self, editor: &Editor) -> bool {
        let kind = match self {
            Self::Heading(0) => Kind::Para,
            Self::Heading(n) => Kind::Heading(n),
            Self::CodeBlock => Kind::Code,
            _ => return false,
        };
        editor.block_is(&kind)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Style => "Paragraph style",
            Self::Heading(0) => "Body",
            Self::Heading(1) => "Heading 1",
            Self::Heading(2) => "Heading 2",
            Self::Heading(3) => "Heading 3",
            Self::Heading(_) => "Heading 3",
            Self::CodeBlock => "Code block",
            Self::Mark(Mark::Bold) => "Bold",
            Self::Mark(Mark::Italic) => "Italic",
            Self::Mark(Mark::Underline) => "Underline",
            Self::Mark(Mark::Strike) => "Strikethrough",
            Self::Mark(Mark::Code) => "Inline code",
            Self::Bullet => "Bulleted list",
            Self::Ordered => "Numbered list",
            Self::Indent => "Increase list indent",
            Self::Outdent => "Decrease list indent",
            Self::Quote => "Block quote",
            Self::Link => "Insert or edit link",
            Self::Clear => "Clear formatting",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Heading(0) => "Ctrl+Shift+F5",
            Self::Heading(1) => "Ctrl+Shift+F1",
            Self::Heading(2) => "Ctrl+Shift+F2",
            Self::Heading(3) => "Ctrl+Shift+F3",
            Self::CodeBlock => "Ctrl+Shift+E",
            Self::Mark(Mark::Bold) => "Ctrl+B",
            Self::Mark(Mark::Italic) => "Ctrl+I",
            Self::Mark(Mark::Underline) => "Ctrl+U",
            Self::Mark(Mark::Strike) => "Ctrl+Shift+X",
            Self::Mark(Mark::Code) => "Ctrl+E",
            Self::Bullet => "Ctrl+Shift+U",
            Self::Ordered => "Ctrl+Shift+O",
            Self::Indent => "Tab in a list",
            Self::Outdent => "Shift+Tab in a list",
            Self::Quote => "Ctrl+Shift+Q",
            Self::Link => "Ctrl+K",
            Self::Clear => "Ctrl+Shift+F4",
            _ => "",
        }
    }

    pub fn shortcut(key: &KeyPress, in_list: bool) -> Option<Self> {
        let name = key.name.as_ref()?;
        let mods = key.mods;
        if mods.alt || mods.control { return None; }
        if !mods.ctrl {
            return (in_list && *name == KeyName::Tab).then_some(if mods.shift { Self::Outdent } else { Self::Indent });
        }
        if let (true, KeyName::F(n)) = (mods.shift, name) {
            return match *n {
                1..=3 => Some(Self::Heading(*n)),
                4 => Some(Self::Clear),
                5 => Some(Self::Heading(0)),
                _ => None,
            };
        }
        let KeyName::Char(ch) = *name else { return None; };
        match (mods.shift, ch.to_ascii_lowercase()) {
            (false, 'b') => Some(Self::Mark(Mark::Bold)),
            (false, 'i' | 'ı' | 'İ') => Some(Self::Mark(Mark::Italic)),
            (false, 'u') => Some(Self::Mark(Mark::Underline)),
            (false, 'e') => Some(Self::Mark(Mark::Code)),
            (true, 'e') => Some(Self::CodeBlock),
            (true, 'x') => Some(Self::Mark(Mark::Strike)),
            (false, 'k') => Some(Self::Link),
            (true, 'o') => Some(Self::Ordered),
            (true, 'u') => Some(Self::Bullet),
            (true, 'q') => Some(Self::Quote),
            _ => None,
        }
    }

    pub fn apply(self, editor: &mut Editor) {
        match self {
            Self::Mark(mark) => editor.toggle_mark(mark),
            Self::Heading(0) => editor.set_block(Kind::Para),
            Self::Heading(n @ 1..=3) if !editor.block_is(&Kind::Heading(n)) => editor.set_block(Kind::Heading(n)),
            Self::CodeBlock if !editor.block_is(&Kind::Code) => editor.set_block(Kind::Code),
            Self::Bullet => editor.set_block(Kind::Bullet),
            Self::Ordered => editor.set_block(Kind::Ordered),
            Self::Quote => editor.set_block(Kind::Quote),
            Self::Indent | Self::Outdent => { editor.indent(if self == Self::Indent { 1 } else { -1 }); }
            Self::Clear => editor.clear_format(),
            _ => {}
        }
    }

    pub fn enabled(self, editor: &Editor) -> bool {
        match self {
            Self::Indent => editor.can_indent(1),
            Self::Outdent => editor.can_indent(-1),
            _ => true,
        }
    }

    pub fn enabled_shortcut(key: &KeyPress, editor: &Editor, list_shortcuts: bool) -> Option<Self> {
        Self::shortcut(key, list_shortcuts)
            .filter(|command| command.enabled(editor) && (*command != Self::Outdent
                || editor.doc.blocks[editor.block_range()].iter().any(|b| b.kind.is_list() && b.indent > 0)))
    }

    pub(super) fn active(self, editor: &Editor, marks: &Marks) -> bool {
        match self {
            Self::Mark(m) => m.get(marks),
            Self::Bullet => editor.block_is(&Kind::Bullet),
            Self::Ordered => editor.block_is(&Kind::Ordered),
            Self::Quote => editor.block_is(&Kind::Quote),
            Self::Link => editor.current_link().is_some(),
            _ => false,
        }
    }
}

pub fn style_label(editor: &Editor) -> &'static str {
    match &editor.doc.blocks[*editor.block_range().start()].kind {
        Kind::Heading(n) if editor.block_is(&Kind::Heading(*n)) => Format::Heading(*n).label(),
        Kind::Code if editor.block_is(&Kind::Code) => "Code",
        kind if editor.block_is(kind) => "Body",
        _ => "Mixed",
    }
}

pub(super) fn bar_height(width: f32) -> f32 {
    // Width of the style selector, then as many icon buttons as fit on each line.
    let first = ((width - 24.0 - 108.0) / 32.0).floor().max(0.0) as usize;
    let next = ((width - 24.0 + 3.0) / 32.0).floor().max(1.0) as usize;
    38.0 + 32.0 * (Format::BAR.len() - 1).saturating_sub(first).div_ceil(next) as f32
}

pub fn draw_bar(p: &mut Painter, pal: &Palette, area: Rect, look: &Look, editor: &Editor,
    parts: &mut Vec<(Part, Rect)>) -> f32 {
    let marks = editor.current_marks();
    let mut x = area.x + 12.0;
    let mut y = area.y + 4.0;
    let left = x;
    let right = area.right() - 12.0;
    let commands = if look.compact { &Format::COMPACT[..] } else { &Format::BAR };
    for &command in commands {
        let w = if command == Format::Style {
            if look.compact { 78.0 } else { 108.0 }
        } else if look.compact { 27.0 } else { 29.0 };
        if !look.compact && x + w > right && x > left { x = left; y += 32.0; }
        let r = Rect::new(x, y, w, 29.0);
        let part = Part::Format(command);
        let active = command.active(editor, &marks);
        let enabled = command.enabled(editor);
        let hover = look.hover == Some(part);
        let ink = if enabled { pal.text } else { pal.faint };
        if active { p.rbox(r, tk::RADIUS, pal.on); }
        let state = button::Look { focused: look.ring && look.focus == Some(part), hovered: hover,
            pressed: look.pressed == Some(part), disabled: !enabled, high_contrast: look.high_contrast, ..Default::default() };
        button::draw(p, pal, r, "", button::Kind::Subtle, state);
        if command == Format::Style {
            p.text(Face::Ui, tk::TEXT, r.x + 9.0, r.cy(), style_label(editor), ink, w - 30.0);
            p.icon(icons::DOWN, 12.0, r.right() - 13.0, r.cy(), ink);
        } else {
            p.icon(glyph(command), 16.0, r.cx(), r.cy(), ink);
        }
        if active { p.fill(Rect::new(r.x + 6.0, r.bottom() - 3.0, r.w - 12.0, 1.0), pal.accent); }
        parts.push((part, r));
        x += w + 3.0;
    }
    y + 34.0 - area.y
}

pub(super) fn glyph(command: Format) -> &'static str {
    match command {
        Format::Mark(Mark::Bold) => "M5 2.5h4a2.5 2.5 0 0 1 0 5H5m0-5v11h4.5a3 3 0 0 0 0-6H5",
        Format::Mark(Mark::Italic) => "M7 2.5h6m-10 11h6M10 2.5l-4 11",
        Format::Mark(Mark::Underline) => "M4 2.5V8a4 4 0 0 0 8 0V2.5M3 14h10",
        Format::Mark(Mark::Strike) => "M12 4.5a4 4 0 0 0-8 0c0 4 8 3 8 7a4 4 0 0 1-8 0M2 8h12",
        Format::Mark(Mark::Code) => "M6 4L2 8l4 4m4-8 4 4-4 4",
        Format::Bullet => icons::LIST,
        Format::Ordered => "M7 4h7M7 8h7M7 12h7M3 3l1-1v4M2.5 8a1 1 0 0 1 2 0c0 1-2 1.5-2 2.5h2",
        Format::Outdent => "M3 3h10M3 13h10M8 6h5M8 10h5M6 5L3 8l3 3",
        Format::Indent => "M3 3h10M3 13h10M8 6h5M8 10h5M3 5l3 3-3 3",
        Format::Quote => "M3 9h3v3H3V8c0-2 1-3.5 3-4m4 5h3v3h-3V8c0-2 1-3.5 3-4",
        Format::Link => "M6 6l2-2a3 3 0 0 1 4.2 4.2l-2 2M10 10l-2 2a3 3 0 0 1-4.2-4.2l2-2M6 10l4-4",
        Format::Clear => "M6 3h8M10 3L7 10M2 13h12M3 7l4 4m0-4-4 4",
        _ => "",
    }
}

/// The link question as a dialog of the builder: Cancel, Remove link (red: it takes the link
/// away) when there is one, Apply (the accent).
pub(super) fn link_dialog(can_remove: bool) -> super::dialog::Dialog {
    use super::dialog::{Dialog, Role};
    let mut dlg = Dialog::new(if can_remove { "Edit link" } else { "Insert link" }, "").width(440.0).content(112.0)
        .button(Role::Cancel, "Cancel").button(Role::Primary, "Apply");
    if can_remove { dlg = dlg.button(Role::Destructive, "Remove link"); }
    dlg
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LinkPart { Text, Address, Remove, Cancel, Apply }

pub enum LinkAction { Stay, Close, Apply { url: String, text: String } }

pub struct LinkDialog {
    text: (FramedField, FieldInput, Rect),
    address: (FramedField, FieldInput, Rect),
    edit_text: bool,
    can_remove: bool,
    focus: LinkPart,
    pressed: Option<LinkPart>,
    hover: Option<LinkPart>,
    buttons: Vec<(LinkPart, Rect)>,
    error: bool,
    /// When it came up (an ordinary question takes no Enter for a moment).
    opened: std::time::Instant,
}

impl LinkDialog {
    pub fn new(label: &str, url: &str, edit_text: bool, can_remove: bool) -> Self {
        let input = |value: &str, name| {
            let mut field = FramedField::new().with_undo();
            field.field_mut().set_text(value);
            (field, textin::input(name), Rect::default())
        };
        let mut address = input(url, "mdmail.field.compose-link-address");
        address.0.field_mut().select_all();
        Self { text: input(label, "mdmail.field.compose-link-text"), address, edit_text, can_remove,
            focus: LinkPart::Address, pressed: None, hover: None, buttons: vec![], error: false, opened: std::time::Instant::now() }
    }

    pub fn ime_rect(&self) -> Option<Rect> {
        let field = match self.focus { LinkPart::Address => &self.address, LinkPart::Text => &self.text, _ => return None };
        (field.2.w > 0.0).then(|| field.0.text_rect(field.2))
    }

    fn timer_field(&mut self, name: &str) -> Option<&mut (FramedField, FieldInput, Rect)> {
        if self.address.1.timer() == name { Some(&mut self.address) }
        else if self.edit_text && self.text.1.timer() == name { Some(&mut self.text) }
        else { None }
    }

    pub fn timer<M: 'static>(&mut self, cx: &mut Cx<'_, M>, name: &str) -> bool {
        let Some((field, input, rect)) = self.timer_field(name) else { return false; };
        field.on_timer(cx, input, *rect, name).taken()
    }

    fn act(&mut self, part: LinkPart) -> LinkAction {
        match part {
            LinkPart::Cancel => LinkAction::Close,
            LinkPart::Remove => LinkAction::Apply { url: String::new(), text: String::new() },
            LinkPart::Apply => {
                let Some(url) = link_url(self.address.0.text()) else {
                    self.error = true;
                    self.focus = LinkPart::Address;
                    return LinkAction::Stay;
                };
                LinkAction::Apply { url, text: self.edit_text.then(|| self.text.0.text().to_owned()).unwrap_or_default() }
            }
            _ => LinkAction::Stay,
        }
    }

    pub fn event<M: 'static>(&mut self, cx: &mut Cx<'_, M>, event: &Event) -> LinkAction {
        for (part, (field, input, rect)) in [(LinkPart::Text, &mut self.text), (LinkPart::Address, &mut self.address)] {
            if part == LinkPart::Text && !self.edit_text { continue; }
            match field.on_event(cx, input, *rect, part == self.focus, event) {
                FieldOutcome::Focus => { self.focus = part; return LinkAction::Stay; }
                FieldOutcome::Edited => { self.error = false; return LinkAction::Stay; }
                out if out.taken() => return LinkAction::Stay,
                _ => {}
            }
        }
        let hit = |x, y| self.buttons.iter().find(|(_, r)| r.contains(x, y)).map(|(part, _)| *part);
        match event {
            Event::PointerMove { x, y } => { self.hover = hit(*x, *y); }
            Event::Press { x, y, button: Button::Left, .. } => {
                self.pressed = hit(*x, *y);
                if let Some(part) = self.pressed { self.focus = part; }
            }
            Event::Release { x, y, button: Button::Left } => {
                let at = hit(*x, *y);
                if let Some(part) = self.pressed.take().filter(|p| Some(*p) == at) { return self.act(part); }
            }
            Event::Key(k) if !k.repeat => match k.name.as_ref() {
                Some(KeyName::Escape) => return LinkAction::Close,
                Some(KeyName::Enter | KeyName::Space) if self.opened.elapsed() < super::dialog::SETTLE => {}
                Some(KeyName::Enter) => return self.act(match self.focus { LinkPart::Text | LinkPart::Address => LinkPart::Apply, p => p }),
                Some(KeyName::Space) if !matches!(self.focus, LinkPart::Text | LinkPart::Address) => return self.act(self.focus),
                Some(KeyName::Tab) => {
                    // the fields, then the buttons as they stand: Cancel, Remove link, Apply
                    let mut stops = vec![LinkPart::Address, LinkPart::Cancel];
                    if self.edit_text { stops.insert(0, LinkPart::Text); }
                    if self.can_remove { stops.push(LinkPart::Remove); }
                    stops.push(LinkPart::Apply);
                    let index = stops.iter().position(|p| *p == self.focus).unwrap_or(0);
                    self.focus = stops[(index + if k.mods.shift { stops.len() - 1 } else { 1 }) % stops.len()];
                }
                _ => {}
            },
            _ => {}
        }
        LinkAction::Stay
    }

    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, window: Rect, hc: bool) {
        let dlg = link_dialog(self.can_remove);
        let parts: Vec<LinkPart> = std::iter::once(LinkPart::Cancel).chain(self.can_remove.then_some(LinkPart::Remove)).chain([LinkPart::Apply]).collect();
        let at = |c: Option<LinkPart>| c.and_then(|c| parts.iter().position(|p| *p == c));
        let look = super::dialog::Look { disabled: 0, hover: at(self.hover), pressed: at(self.pressed), focus: at(Some(self.focus)) };
        let (frame, _) = dlg.frame(p, pal, window, super::metrics::Metrics::DEFAULT.text, look, 1.0, super::kit::key("link-dialog"));
        let foot = frame.foot;
        let x = frame.content.x;
        let w = frame.content.w;
        for (i, (part, label, (field, _, r))) in [(LinkPart::Text, "Text", &mut self.text),
            (LinkPart::Address, "Address", &mut self.address)].into_iter().enumerate() {
            let y = frame.content.y - 6.0 + 56.0 * i as f32;
            p.text(Face::Ui, tk::TEXT_SMALL, x, y + 7.0, label, pal.muted, w);
            *r = Rect::new(x, y + 17.0, w, 29.0);
            let focused = self.focus == part;
            fieldstyle::draw(p, pal, *r, field, field::Look { focused, high_contrast: hc, disabled: part == LinkPart::Text && !self.edit_text, ..Default::default() },
                focused, caret::on(focused, *r));
        }
        if self.error {
            p.text(Face::Ui, tk::TEXT_SMALL, x, foot.y - 12.0, "Enter a web address or email address.", pal.danger, w);
        }
        self.buttons = parts.iter().copied().zip(frame.buttons.iter().copied()).collect();
        dlg.finish(p, pal, &frame);
        self.text.1.draw_menu(p, pal, window);
        self.address.1.draw_menu(p, pal, window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rte::{html, model::{Doc, Pos}};
    use mdshared_ui::keys::Mods;

    fn edit(text: &str) -> Editor { Editor::new(Doc::from_text(text)) }

    #[test]
    fn each_inline_toggle_updates_selection_and_is_one_undo_step() {
        let _rich = crate::compose::RichEditorScope::enabled();
        for (mark, tag) in [(Mark::Bold, "strong"), (Mark::Italic, "em"), (Mark::Underline, "u"),
            (Mark::Strike, "s"), (Mark::Code, "code")] {
            let mut editor = edit("İşık here");
            editor.select(Pos::new(0, 6), Pos::new(0, 0));
            let selection = editor.sel;
            let plain = editor.doc.clone();
            let command = Format::Mark(mark);
            command.apply(&mut editor);
            assert!(command.active(&editor, &editor.current_marks()));
            assert_eq!(editor.sel, selection);
            let formatted = editor.doc.clone();
            assert!(html::export(&formatted).contains(&format!("</{tag}>")));
            assert!(editor.undo());
            assert_eq!(editor.doc, plain);
            assert_eq!(editor.sel, selection);
            assert!(!editor.can_undo(), "{mark:?}");
            assert!(editor.redo());
            assert_eq!(editor.doc, formatted);
            command.apply(&mut editor);
            assert_eq!(editor.doc, plain);
        }
    }

    #[test]
    fn pending_marks_are_undoable_and_group_separately_from_typing() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut editor = edit("");
        Format::Mark(Mark::Bold).apply(&mut editor);
        editor.edit_text(editor.sel, "a", crate::rte::editor::EditKind::Typing);
        editor.edit_text(editor.sel, "b", crate::rte::editor::EditKind::Typing);
        assert_eq!(editor.focus_block().text(), "ab");
        assert!(editor.current_marks().bold);
        assert!(editor.undo());
        assert!(editor.focus_block().is_empty());
        assert!(editor.current_marks().bold);
        assert!(editor.undo());
        assert!(!editor.current_marks().bold);
        assert!(editor.redo());
        assert!(editor.current_marks().bold);
    }

    #[test]
    fn headings_body_quote_and_clear_round_trip_with_selection_and_undo() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut editor = edit("Title\nNext");
        editor.select(Pos::new(0, 0), Pos::new(1, 0));
        for n in 1..=3 {
            Format::Heading(n).apply(&mut editor);
            assert_eq!(style_label(&editor), Format::Heading(n).label());
            assert_eq!(editor.doc.blocks[1].kind, Kind::Para);
            assert_eq!(html::import(&html::export(&editor.doc)), editor.doc.blocks);
            assert!(editor.undo());
            assert_eq!(editor.doc.blocks[0].kind, Kind::Para);
        }
        Format::Heading(2).apply(&mut editor);
        Format::Heading(0).apply(&mut editor);
        assert_eq!(editor.focus_block().kind, Kind::Para);
        assert!(editor.undo());
        Format::Quote.apply(&mut editor);
        assert!(Format::Quote.active(&editor, &editor.current_marks()));
        let quoted = editor.doc.clone();
        assert_eq!(html::import(&html::export(&quoted)), quoted.blocks);
        assert_eq!(html::to_text(&quoted), "> Title\nNext");
        Format::Mark(Mark::Italic).apply(&mut editor);
        Format::Clear.apply(&mut editor);
        assert_eq!(editor.doc, Doc::from_text("Title\nNext"));
        assert!(editor.undo());
        assert!(editor.current_marks().italic);
        assert_eq!(editor.doc.blocks[0].kind, Kind::Quote);
    }

    #[test]
    fn lists_indent_outdent_and_continuation_keep_valid_nested_html() {
        let _rich = crate::compose::RichEditorScope::enabled();
        for (format, kind) in [(Format::Bullet, Kind::Bullet), (Format::Ordered, Kind::Ordered)] {
            let mut editor = edit("First\nSecond\nThird");
            editor.select_all();
            format.apply(&mut editor);
            assert!(format.active(&editor, &editor.current_marks()));
            editor.set_caret(Pos::new(0, 0));
            let version = editor.version;
            Format::Indent.apply(&mut editor);
            assert_eq!(editor.version, version);
            editor.set_caret(Pos::new(1, 0));
            Format::Indent.apply(&mut editor);
            assert_eq!(editor.focus_block().indent, 1);
            assert_eq!(html::import(&html::export(&editor.doc)), editor.doc.blocks);
            let marker = if format == Format::Bullet { "-" } else { "1." };
            assert!(html::to_text(&editor.doc).contains(&format!("\n   {marker} Second")));
            Format::Outdent.apply(&mut editor);
            assert_eq!(editor.focus_block().indent, 0);
            assert!(editor.undo());
            assert_eq!(editor.focus_block().indent, 1);
            assert!(editor.undo());
            assert_eq!(editor.focus_block().indent, 0);
            editor.set_caret(editor.doc.end());
            editor.enter(false);
            assert_eq!(editor.focus_block().kind, kind);
            editor.enter(false);
            assert_eq!(editor.focus_block().kind, Kind::Para);
            assert!(editor.undo());
            assert_eq!(editor.focus_block().kind, kind);
        }
    }

    #[test]
    fn a_soft_return_in_each_formatted_block_survives_html_export() {
        let _rich = crate::compose::RichEditorScope::enabled();
        for style in [Format::Heading(3), Format::Bullet, Format::Ordered, Format::Quote] {
            let mut editor = edit("A line");
            style.apply(&mut editor);
            editor.set_caret(editor.doc.end());
            editor.enter(true);
            assert_eq!(editor.doc.blocks.len(), 1);
            assert_eq!(html::import(&html::export(&editor.doc)), editor.doc.blocks);
        }
    }

    #[test]
    fn links_insert_edit_remove_and_round_trip_without_duplicating_the_plain_target() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let url = link_url("example.test/path?a=1&b=2").unwrap();
        let mut editor = edit("Bir ışık");
        editor.select(Pos::new(0, 0), Pos::new(0, 3));
        Format::Mark(Mark::Bold).apply(&mut editor);
        editor.select_all();
        editor.set_link(&url, "");
        let linked = editor.doc.clone();
        assert!(Format::Link.active(&editor, &editor.current_marks()));
        assert_eq!(html::import(&html::export(&linked)), linked.blocks);
        assert_eq!(html::to_text(&linked), format!("Bir ışık <{url}>"));
        editor.set_link("https://example.test/changed", "Yeni");
        assert_eq!(editor.selected_text(), "Yeni");
        assert!(editor.undo());
        assert_eq!(editor.doc, linked);
        editor.set_link("", "");
        assert!(!Format::Link.active(&editor, &editor.current_marks()));
        assert_eq!(editor.focus_block().text(), "Bir ışık");
        assert!(editor.undo());
        editor.set_caret(editor.doc.end());
        editor.set_link("https://example.test/edited", "");
        assert_eq!(editor.current_link().as_deref(), Some("https://example.test/edited"));
        let mut editor = edit("");
        editor.set_link("mailto:contact@example.test", "Contact");
        assert_eq!(editor.focus_block().text(), "Contact");
        assert!(editor.current_marks().link.is_none());
        assert!(editor.undo());
        assert!(editor.focus_block().is_empty());
    }

    #[test]
    fn link_input_requires_web_or_mail_and_keeps_the_form_open_on_invalid_input() {
        let _rich = crate::compose::RichEditorScope::enabled();
        for bad in ["file:///x.txt", "javascript:alert(1)", "data:text/html,example", "https://user@example.test", "https://ex ample.test"] {
            assert_eq!(link_url(bad), None, "{bad}");
        }
        assert_eq!(link_url(" mailto:contact@example.test "), Some("mailto:contact@example.test".into()));
        assert_eq!(link_url("contact@example.test"), Some("mailto:contact@example.test".into()));
        assert_eq!(link_url("example.test:8443"), Some("https://example.test:8443".into()));
        assert_eq!(link_url("localhost:8040/path"), Some("https://localhost:8040/path".into()));
        assert_eq!(link_url("example.test:70000"), None);
        assert_eq!(link_url("//example.test"), Some("https://example.test".into()));
        assert_eq!(link_url("example.test/path?next=https://other.test"), Some("https://example.test/path?next=https://other.test".into()));
        assert_eq!(link_url("tel:+15550100"), None);
        assert_eq!(link_url("tel:5550"), None);
        assert_eq!(link_url("CID:123"), None);
        let mut dialog = LinkDialog::new("Text", "file:///file", true, false);
        assert!(matches!(dialog.act(LinkPart::Apply), LinkAction::Stay));
        assert!(dialog.error);
    }

    #[test]
    fn formatting_shortcuts_work_with_turkish_i_and_leave_altgr_alone() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let key = |name, ctrl, shift, alt| KeyPress {
            name: Some(name), mods: Mods { ctrl, shift, alt, control: false },
            text: None, repeat: false,
        };
        let cases = [('b', false, Format::Mark(Mark::Bold)), ('ı', false, Format::Mark(Mark::Italic)),
            ('İ', false, Format::Mark(Mark::Italic)), ('u', false, Format::Mark(Mark::Underline)),
            ('X', true, Format::Mark(Mark::Strike)), ('e', false, Format::Mark(Mark::Code)),
            ('u', true, Format::Bullet), ('o', true, Format::Ordered), ('q', true, Format::Quote), ('k', false, Format::Link)];
        for (ch, shift, format) in cases {
            assert_eq!(Format::shortcut(&key(KeyName::Char(ch), true, shift, false), false), Some(format));
        }
        for (f, command) in [(1, Format::Heading(1)), (2, Format::Heading(2)), (3, Format::Heading(3)), (4, Format::Clear), (5, Format::Heading(0))] {
            assert_eq!(Format::shortcut(&key(KeyName::F(f), true, true, false), false), Some(command));
        }
        for (shift, command) in [(false, Format::Indent), (true, Format::Outdent)] {
            let tab = key(KeyName::Tab, false, shift, false);
            assert_eq!(Format::shortcut(&tab, true), Some(command));
            assert_eq!(Format::shortcut(&tab, false), None);
        }
        for ch in ['[', ']', '\\', '²', 'ı'] {
            assert_eq!(Format::shortcut(&key(KeyName::Char(ch), true, false, true), false), None);
        }
    }

    #[test]
    fn disabled_list_shortcuts_leave_tab_available_for_focus_navigation() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut editor = Editor::new(Doc { blocks: crate::rte::html::import("<ul><li>First</li><li>Second</li></ul><p>After</p>") });
        let tab = KeyPress { name: Some(KeyName::Tab), mods: Mods::default(), text: None, repeat: false };
        assert_eq!(Format::enabled_shortcut(&tab, &editor, true), None);
        editor.set_caret(Pos::new(1, 0));
        assert_eq!(Format::enabled_shortcut(&tab, &editor, true), Some(Format::Indent));
        assert_eq!(Format::enabled_shortcut(&tab, &editor, false), None);
        let shift_tab = KeyPress { mods: Mods { shift: true, ..Mods::default() }, ..tab.clone() };
        assert_eq!(Format::enabled_shortcut(&shift_tab, &editor, true), None);
        let mut toolbar = Editor::new(editor.doc.clone());
        assert!(Format::Outdent.enabled(&toolbar));
        Format::Outdent.apply(&mut toolbar);
        assert_eq!(toolbar.doc.blocks[0].kind, Kind::Para);
        // Selection ends at the following paragraph, which the toolbar excludes.
        editor.select(Pos::new(1, 0), Pos::new(2, 0));
        assert_eq!(Format::enabled_shortcut(&tab, &editor, true), Some(Format::Indent));
        Format::Indent.apply(&mut editor);
        assert_eq!(Format::enabled_shortcut(&shift_tab, &editor, true), Some(Format::Outdent));
        assert!(crate::rte::html::export(&editor.doc).contains("</li></ul></li></ul>"));
    }

    #[test]
    fn link_timers_find_the_address_and_only_the_editable_text_field() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut dialog = LinkDialog::new("Label", "example.test", true, false);
        assert_eq!(dialog.timer_field("mdmail.field.compose-link-text").unwrap().0.text(), "Label");
        assert_eq!(dialog.timer_field("mdmail.field.compose-link-address").unwrap().0.text(), "example.test");
        assert!(dialog.timer_field("mdmail.field.compose-subject").is_none());
        dialog.edit_text = false;
        assert!(dialog.timer_field("mdmail.field.compose-link-text").is_none());
    }
}
