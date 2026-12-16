//! The tag picker's "New tag…" card (Bulwark's tag picker, MAIL-31): a name field, the rule that
//! a slash nests the tag, and Create, which makes the tag in the next palette colour and puts it
//! on the messages the picker was opened for. A name taken at that level, or a blank one, is said
//! under the field and the tag is not made.
//!
//! Drawing, hit-testing and keys only; the window makes the tag (`Shell::tag_new_create`).
use super::*;
use crate::ui::press::{Press, Pressed};
use mdshared_ui::keys::KeyName;
use mdshared_ui::overlay;
use mdshared_ui::textfield::{FieldArea, FieldColors, FieldHit, FieldInput, TextField};

/// The card's state while it is up.
pub struct TagNew {
    pub field: TextField,
    pub input: FieldInput,
    /// Why the last Create did not make the tag (a name taken, a blank one): said under the field.
    pub error: String,
    /// The messages the new tag goes on.
    pub ids: Vec<String>,
    pub login: String,
    /// The picker was opened from the list (the tag goes back to the list's menu, not the reader's).
    pub expand: bool,
    /// The button a press is on, until the release (it acts only if released on it).
    pub press: Press<TagHit>,
    /// Cancel and Create as the last frame drew them (the builder places them).
    pub buttons: Option<(Rect, Rect)>,
    /// When it came up (Enter makes the tag only after the settle).
    pub opened: std::time::Instant,
    /// The similar-emails groups the list's rows stood for when the card came up: Create puts the
    /// tag on those messages only, and does nothing if a group grew, shrank or formed meanwhile.
    pub frozen: crate::mail::Frozen,
}

/// What a press on the card can be on: the buttons, or the dimmed window around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagHit { Create, Cancel, Outside }

impl TagNew {
    pub fn new(ids: Vec<String>, expand: bool, login: String) -> TagNew {
        let frozen = if expand { crate::mail::freeze(&ids) } else { Default::default() };
        TagNew { field: TextField::default(), input: crate::ui::textin::input("mdmail.field.tag-new"), error: String::new(), ids, expand, login, press: Press::new(), buttons: None, opened: std::time::Instant::now(), frozen }
    }

    /// The name typed, without the spaces around it.
    pub fn name(&self) -> &str { self.field.text().trim() }
}

const W: f32 = 340.0;
const ROW: f32 = 30.0;
const CANCEL_W: f32 = 88.0;
const CREATE_W: f32 = 96.0;

/// The card as a dialog of the builder: an ordinary question, Cancel then Create in the accent
/// (Enter in the name field makes the tag), `extra` more high when an error line shows.
pub(super) fn new_tag_dialog(w: f32, extra: f32) -> crate::ui::dialog::Dialog {
    crate::ui::dialog::Dialog::new("New tag", "").width(W.min(w)).content(74.0 + ROW + 18.0 + extra + 20.0 - 56.0 - 20.0)
        .button(crate::ui::dialog::Role::Cancel, "Cancel").button(crate::ui::dialog::Role::Primary, "Create")
}

/// Where the card's parts are.
struct TagNewGeo { card: Rect, field: Rect, cancel: Rect, create: Rect }

impl Shell {
    /// Opens the card for `ids` (`expand`: the picker came from the list).
    pub(super) fn open_tag_new(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, expand: bool) {
        let current = crate::mail::view_login();
        let Some(login) = super::reading::tag_owner(&ids, &|id| crate::mail::owner(id).unwrap_or_else(|| current.clone())) else { return };
        self.menu = None;
        self.tip_hide();
        self.rx.tag_new = Some(TagNew::new(ids, expand, login));
        self.popup_opened(cx);
        cx.request_redraw_all();
    }

    pub(super) fn tag_new_close(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.rx.tag_new.take().is_some() { cx.request_redraw_all(); }
    }

    /// The card: a title, the field under "Name", the rule (or why not) and Cancel / Create.
    fn tag_new_geo(&self, cx: &Cx<'_, Msg>) -> Option<TagNewGeo> {
        let t = self.rx.tag_new.as_ref()?;
        let f = self.frame(cx);
        let extra = if t.error.is_empty() { 0.0 } else { 22.0 };
        let te = crate::ui::dialog::Dialog::title_extra(self.m.text);
        let body = 74.0 + te + ROW + 18.0 + extra + 20.0;
        let c0 = overlay::dialog_card(W.min(f.content.w - 32.0), body + overlay::DIALOG_FOOTER, f.content.w, f.content.h);
        let card = Rect::new(c0.x + f.content.x, c0.y + f.content.y, c0.w, c0.h);
        let x = card.x + overlay::DIALOG_PAD;
        let w = card.w - 2.0 * overlay::DIALOG_PAD;
        let field = Rect::new(x, card.y + 74.0 + te, w, ROW);
        let by = card.bottom() - overlay::DIALOG_FOOTER + (overlay::DIALOG_FOOTER - 32.0) / 2.0;
        let create = Rect::new(card.right() - overlay::DIALOG_PAD - CREATE_W, by, CREATE_W, 32.0);
        let cancel = Rect::new(create.x - 8.0 - CANCEL_W, by, CANCEL_W, 32.0);
        // the builder's own buttons once a frame has drawn them
        let (cancel, create) = t.buttons.unwrap_or((cancel, create));
        Some(TagNewGeo { card, field, cancel, create })
    }

    fn tag_new_area(&self, g: &TagNewGeo, scale: f32) -> FieldArea {
        let text = Rect::new(g.field.x + 10.0, g.field.y, g.field.w - 20.0, g.field.h);
        FieldArea::new(g.field, FieldHit { area: text, face: Face::Ui, size: self.m.text, scale })
    }

    /// The input method's rectangle: the name field's text, while the card is up.
    pub(super) fn tag_new_ime(&self, cx: &Cx<'_, Msg>) -> Option<Rect> {
        let g = self.tag_new_geo(cx)?;
        Some(self.tag_new_area(&g, cx.scale()).text().area)
    }

    pub(super) fn draw_tag_new(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter) {
        let Some(g) = self.tag_new_geo(cx) else { return };
        let pal = self.col.pal;
        let m = self.m;
        let hot = |r: Rect| r.contains(self.pointer.0, self.pointer.1);
        let area = self.tag_new_area(&g, p.scale);
        let content = self.frame(cx).content;
        let Some(t) = self.rx.tag_new.as_mut() else { return };
        let extra = if t.error.is_empty() { 0.0 } else { 22.0 };
        let dlg = new_tag_dialog(g.card.w, extra);
        let armed = t.press.armed().copied();
        let look = crate::ui::dialog::Look { disabled: 0,
            hover: if hot(g.cancel) { Some(0) } else if hot(g.create) { Some(1) } else { None },
            pressed: if armed == Some(TagHit::Cancel) && hot(g.cancel) { Some(0) } else if armed == Some(TagHit::Create) && hot(g.create) { Some(1) } else { None },
            focus: None,
        };
        let (fr, _) = dlg.frame(p, &pal, content, m.text, look, 1.0, crate::ui::kit::key("tag-new"));
        dlg.finish(p, &pal, &fr);
        t.buttons = Some((fr.buttons[0], fr.buttons[1]));
        let x = g.card.x + overlay::DIALOG_PAD;
        let w = g.card.w - 2.0 * overlay::DIALOG_PAD;
        p.text(Face::Semibold, m.text_small, x, g.card.y + 60.0 + crate::ui::dialog::Dialog::title_extra(m.text), "Name", pal.muted, w);
        // the field, the card's own (it has the keyboard while it is up)
        p.frame(g.field, 6.0, pal.field, pal.accent);
        let caret = crate::ui::caret::on(cx.focused(), g.field);
        let colors = FieldColors { text: pal.text, placeholder: pal.faint, selection: pal.selection, caret: pal.text };
        t.field.draw_highlighted(p, area.text().area, Face::Ui, m.text, &colors, crate::ui::selection::highlight(&pal, false), "Work/Clients", true, caret);
        let (note, ink) = if t.error.is_empty() {
            ("A slash nests the tag: Work/Clients sits under Work.", pal.muted)
        } else { (t.error.as_str(), pal.danger) };
        p.text(Face::Ui, m.text_small, x, g.field.bottom() + 16.0, note, ink, w);
    }

    /// The card's events: the field, its buttons, Enter to make the tag and Escape to give it up.
    /// True: taken (nothing under it hears the event).
    pub(super) fn tag_new_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        let Some(g) = self.tag_new_geo(cx) else { return false };
        let area = self.tag_new_area(&g, cx.scale());
        if let Some(t) = self.rx.tag_new.as_mut() {
            // the keys the field must not take: Escape and Enter are the card's
            let field_event = match event {
                Event::Key(k) => match k.name {
                    Some(KeyName::Enter | KeyName::Escape) => false,
                    Some(KeyName::Left | KeyName::Right | KeyName::Home | KeyName::End) => !t.field.is_empty() || k.mods.shift,
                    _ => true,
                },
                _ => true,
            };
            if t.input.menu_open() || field_event {
                let out = t.input.on_event(cx, &mut t.field, area, true, event);
                // a refusal is about the old name: typing again takes it away
                if out.taken() {
                    if let Some(t) = self.rx.tag_new.as_mut() { if matches!(event, Event::Key(_) | Event::Text(_)) { t.error.clear(); } }
                    return true;
                }
            }
            if let Event::PointerMove { x, y } = *event {
                cx.set_cursor(if g.field.contains(x, y) { Cursor::Text } else { Cursor::Default });
            }
        }
        // a button acts on release over the one the press was on; a press elsewhere is not one
        let at = |x: f32, y: f32| if g.create.contains(x, y) { Some(TagHit::Create) }
            else if g.cancel.contains(x, y) { Some(TagHit::Cancel) }
            else if !g.card.contains(x, y) { Some(TagHit::Outside) } else { None };
        if let Some(t) = self.rx.tag_new.as_mut() {
            if t.press.escape(event) { cx.request_redraw_all(); return true; }
            if let Some(act) = t.press.event(event, at) {
                cx.request_redraw_all();
                match act {
                    Pressed::Fire(TagHit::Create) => self.tag_new_create(cx),
                    Pressed::Fire(TagHit::Cancel | TagHit::Outside) => self.tag_new_close(cx),
                    _ => {}
                }
                return true;
            }
        }
        match event {
            Event::Press { button: Button::Left, .. } => {}
            Event::Press { x, y, button: Button::Right, .. } if !g.card.contains(*x, *y) => self.tag_new_close(cx),
            Event::Key(k) => match k.name {
                Some(KeyName::Escape) => self.tag_new_close(cx),
                Some(KeyName::Enter) if !k.repeat && self.rx.tag_new.as_ref().is_some_and(|t| t.opened.elapsed() >= crate::ui::dialog::SETTLE) => self.tag_new_create(cx),
                _ => {}
            },
            Event::PointerMove { .. } | Event::Release { .. } | Event::Text(_) | Event::Wheel { .. } => {}
            _ => return false,
        }
        cx.request_redraw_all();
        true
    }

    /// The caret's timer while the card is up.
    pub(super) fn tag_new_timer(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> bool {
        let Some(g) = self.tag_new_geo(cx) else { return false };
        let area = self.tag_new_area(&g, cx.scale());
        let Some(t) = self.rx.tag_new.as_mut() else { return false };
        t.input.on_timer(cx, &mut t.field, area, name).taken()
    }

    /// Makes the tag from the field's name, in the next palette colour, and puts it on the
    /// messages the picker was opened for. A blank name, or one taken at that level, stays in
    /// the card with the reason under the field.
    pub(super) fn tag_new_create(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(t) = self.rx.tag_new.as_mut() else { return };
        // the rows' groups changed while the card was up: no tag goes on a message not meant
        if !crate::mail::frozen_holds(&t.frozen) {
            self.rx.tag_new = None;
            self.group_changed(cx);
            return;
        }
        let Some(t) = self.rx.tag_new.as_mut() else { return };
        let name = t.name().to_string();
        let (ids, expand) = (t.ids.clone(), t.expand);
        let login = t.login.clone();
        let mut defs = crate::tags::defs_for(&login);
        let colour = crate::tags::next_colour(&defs);
        match crate::tags::add_path(&mut defs, &name, colour) {
            Ok(id) => {
                crate::tags::save_for(&login, &defs);
                let label = defs.iter().find(|d| d.id == id).map(|d| d.label.clone()).unwrap_or_else(|| id.clone());
                self.rx.tag_new = None;
                self.folders_changed(cx);
                self.status = format!("Tag created: {label}").into();
                self.act(cx, ids, &format!("tag:{id}"), expand);
            }
            Err(e) => t.error = e,
        }
        cx.request_redraw_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_new_tag_card_keeps_the_groups_its_rows_stood_for() {
        use serde_json::json;
        let _s = crate::settings::CacheScope::new();
        let pay = |id: &str, minute: u32, pinned: bool| {
            let mut row = json!({"id": id, "threadId": format!("t-{id}"), "from": [{"email": "no.reply@pay.example.net"}],
                "subject": "Payment edited", "receivedAt": format!("2024-06-15T12:{minute:02}:00Z"),
                "mailboxIds": {"inbox": true}, "keywords": {"$seen": true, "$pinned": pinned}});
            crate::thread_rows::attach(&mut row, Vec::new(), "me@example.test");
            row
        };
        crate::mail::set_rows_for_test(true, vec![pay("m6", 9, true), pay("m7", 8, false), pay("m8", 7, false)]);
        crate::mail::list_rows();
        let card = TagNew::new(vec!["m6".into()], true, "me".into());
        assert!(crate::mail::frozen_holds(&card.frozen));
        // m6 unpinned while the card is up: it would tag three; Create refuses
        crate::mail::patch_local(&["m6".into()], |m| m["keywords"]["$pinned"] = json!(false));
        crate::mail::list_rows();
        assert!(!crate::mail::frozen_holds(&card.frozen));
        // the reader's own card (one message, not the list's rows) has nothing to hold
        assert!(crate::mail::frozen_holds(&TagNew::new(vec!["m6".into()], false, "me".into()).frozen));
        crate::mail::forget_list();
    }

    #[test]
    fn only_one_message_owner_can_create_a_tag() {
        let owner = |id: &String| if id.starts_with('a') { "alice".to_string() } else { "bob".to_string() };
        assert_eq!(super::super::reading::tag_owner(&["a1".into(), "a2".into()], &owner).as_deref(), Some("alice"));
        assert_eq!(super::super::reading::tag_owner(&["a1".into(), "b1".into()], &owner), None);
        assert_eq!(super::super::reading::tag_owner(&[], &owner), None);
    }

    #[test]
    fn the_new_tag_card_reads_its_name_without_the_spaces() {
        let mut t = TagNew::new(vec!["m1".into()], false, "owner".into());
        assert_eq!(t.name(), "", "an empty field makes nothing");
        t.field.set_text("  Work/Clients  ");
        assert_eq!(t.name(), "Work/Clients", "a slash nests it; the spaces go");
        assert_eq!(t.ids, ["m1"]);
        assert_eq!(t.login, "owner");
        assert!(!t.expand);
    }
}
