//! The contact editor (Bulwark contact-form, mockup contacts-editor): photo, the name's parts,
//! company and job title, typed email, phone, address, date and website rows, notes, the
//! address book and the groups. The model is `contacts_x::Form` and its `Field` rows, and the card
//! is built by `contacts_x::build_card`, so what the form does not show is kept on save.
//!
//! The text boxes are kept apart from the model (`inputs`) and are copied into it when a row is
//! added or removed and when the form is saved.

use crate::ui::tokens as tk;
use crate::ui::textin::UndoPass;
use super::{Hit, MenuCmd};
use crate::contacts_x::{self, Field, Form, PhotoEdit};
use crate::ui::icons;
use crate::ui::metrics::Colours;
use crate::ui::metrics::Metrics;
use mdshared_ui::controls::button;
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::host::{Cx, Event};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::textarea::{Area, AreaColors, Outcome as AreaOutcome, TabKey, TextArea};
use mdshared_ui::textfield::{FieldInput, FieldOutcome};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub const BAR_H: f32 = 44.0;
const FOOT_H: f32 = 52.0;
const FIELD_H: f32 = 32.0;
const KIND_W: f32 = 124.0;
const GAP: f32 = 8.0;
const NOTES_H: f32 = 84.0;

/// The sections the form shows, in order: (section, heading, add button label).
pub const SECTIONS: [(&str, &str, &str); 5] = [
    ("email", "Email", "Add email"),
    ("phone", "Phone", "Phone"),
    ("address", "Address", "Address"),
    ("date", "Dates", "Birthday"),
    ("url", "Website", "Website"),
];

/// Which text box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot { Prefix, Given, Surname, Org, Job, A(usize), B(usize), C(usize), D(usize), E(usize), Category }

pub struct Inp {
    pub slot: Slot,
    pub f: FramedField,
    pub i: FieldInput,
    pub r: Rect,
}

/// Where the keyboard is in the form: a text box (index into `inputs`) or the notes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kb { Input(usize), Notes }

pub struct Editor {
    /// The card being edited; None for a new contact.
    pub orig: Option<Value>,
    pub fields: Vec<Field>,
    form: Form,
    initial: (Form, Vec<Field>, Option<String>),
    pub inputs: Vec<Inp>,
    pub notes: TextArea,
    notes_rect: Rect,
    pub kb: Kb,
    pub photo: PhotoEdit,
    pub has_photo: bool,
    /// The address book a new contact goes into (id, name); the books to choose from.
    pub book: Option<String>,
    pub books: Vec<(String, String)>,
    /// The groups (id, name, in it now, in it after the save).
    pub groups: Vec<(String, String, bool, bool)>,
    categories: BTreeSet<String>,
    initial_categories: BTreeSet<String>,
    category_names: BTreeMap<String, String>,
    category_draft: String,
    pub error: Option<String>,
    pub scroll: f32,
    pub(super) bar: super::kit::scroll::Scroll,
    area: Rect,
    content_h: f32,
    initials: String,
    name_for_tile: String,
}

fn framed(ph: &str) -> FramedField { FramedField::new().with_undo().with_placeholder(ph) }

impl Editor {
    pub fn new(card: Option<&Value>) -> Editor {
        let (form, fields) = contacts_x::editor_of(card);
        let account = card.map(crate::contacts::source).map(str::to_owned).or_else(crate::contacts::account).unwrap_or_default();
        let client = crate::contacts::client();
        let writable: Vec<_> = crate::contacts::books().into_iter().filter(|b| {
            crate::contacts::source(b) == account && crate::contacts::writable_book(client.as_deref(), b)
        }).collect();
        let books = book_choices(&writable);
        let groups = match card.and_then(|c| c["id"].as_str()) {
            Some(id) => crate::contacts::groups_for(id).into_iter().map(|(i, n, on)| (i, n, on, on)).collect(),
            None => crate::contacts::groups().into_iter().filter(|g| crate::contacts::source(g) == account)
                .filter_map(|g| Some((g["id"].as_str()?.into(), crate::contacts::display_name(&g), false, false))).collect(),
        };
        let name = [form.given.as_str(), form.surname.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" ");
        let has_photo = card.is_some_and(|c| c["media"].as_object().is_some_and(|m| m.values().any(|x| x["kind"] == "photo")));
        let book = crate::contacts::default_book_in(&writable);
        let initial = (form.clone(), fields.clone(), book.clone());
        let mut category_names: BTreeMap<_, _> = crate::contacts::category_catalog(
            crate::contacts::cards().iter().filter(|card| crate::contacts::source(card) == account),
        ).into_iter().map(|(key, (name, _))| (key, name)).collect();
        let categories: BTreeSet<_> = card.into_iter().flat_map(crate::contacts::keywords).map(|name| {
            let key = crate::contacts::category_key(&name);
            category_names.entry(key.clone()).or_insert(name);
            key
        }).collect();
        let mut e = Editor {
            orig: card.cloned(), fields, notes: crate::ui::caret::style(TextArea::with_text(&form.notes)).tab_key(TabKey::MoveFocus).placeholder("Anything to remember").menu_look(crate::ui::elevation::menu_look()).timer_name("mdmail.area.contact-notes"),
            form, initial, inputs: vec![], notes_rect: Rect::default(), kb: Kb::Input(0), photo: PhotoEdit::Unchanged, has_photo,
            book, books, groups, error: None, scroll: 0.0, bar: super::kit::scroll::Scroll::new("contact-editor-bar"), area: Rect::default(), content_h: 0.0,
            initials: String::new(), name_for_tile: name,
            initial_categories: categories.clone(), categories, category_names, category_draft: String::new(),
        };
        e.build_inputs();
        e.initials = super::initials_of(&e.name_for_tile);
        e
    }

    pub fn is_new(&self) -> bool { self.orig.is_none() }

    pub fn has_unsaved_changes(&mut self) -> bool {
        self.sync();
        self.form != self.initial.0 || self.fields != self.initial.1 || self.book != self.initial.2
            || !matches!(self.photo, PhotoEdit::Unchanged) || !self.group_changes().is_empty()
            || self.categories != self.initial_categories || !self.category_draft.trim().is_empty()
    }

    /// Fills a new contact's first email row and first name (the message body's "Add to
    /// contacts": the address of a mail link and the name shown with it).
    pub fn prefill(&mut self, name: &str, email: &str) {
        let first_mail = self.fields.iter().position(|f| f.section == "email");
        for inp in self.inputs.iter_mut() {
            match inp.slot {
                Slot::Given if !name.is_empty() => inp.f.field_mut().set_text(name),
                Slot::A(i) if Some(i) == first_mail => inp.f.field_mut().set_text(email),
                _ => {}
            }
        }
        self.sync();
        self.name_for_tile = if name.is_empty() { email.to_string() } else { name.to_string() };
        self.initials = super::initials_of(&self.name_for_tile);
    }

    fn build_inputs(&mut self) {
        let f = &self.form;
        let mut v: Vec<(Slot, FramedField, String)> = vec![
            (Slot::Prefix, framed("Dr."), f.prefix.clone()),
            (Slot::Given, framed("First name"), f.given.clone()),
            (Slot::Surname, framed("Last name"), f.surname.clone()),
            (Slot::Org, framed("Company"), f.org.clone()),
            (Slot::Job, framed("Job title"), f.job_title.clone()),
        ];
        for (i, fl) in self.fields.iter().enumerate() {
            match fl.section.as_str() {
                "email" => v.push((Slot::A(i), framed("name@example.com"), fl.a.clone())),
                "phone" => v.push((Slot::A(i), framed("+1 555 0100"), fl.a.clone())),
                "address" => {
                    v.push((Slot::A(i), framed("Street"), fl.a.clone()));
                    v.push((Slot::B(i), framed("City"), fl.b.clone()));
                    v.push((Slot::C(i), framed("State"), fl.c.clone()));
                    v.push((Slot::D(i), framed("Postcode"), fl.d.clone()));
                    v.push((Slot::E(i), framed("Country"), fl.e.clone()));
                }
                "date" => v.push((Slot::A(i), framed("YYYY-MM-DD or --MM-DD"), fl.a.clone())),
                "url" => v.push((Slot::A(i), framed("example.org"), fl.a.clone())),
                _ => {}
            }
        }
        v.push((Slot::Category, framed("New category name"), self.category_draft.clone()));
        self.inputs = v.into_iter().enumerate().map(|(n, (slot, mut f, text))| { f.field_mut().set_text(&text); Inp { slot, f, i: crate::ui::textin::input(crate::ui::textin::timer_name(&format!("mdmail.field.contact-edit.{n}"))), r: Rect::default() } }).collect();
    }

    /// The text boxes' texts into the model.
    fn sync(&mut self) {
        for inp in &self.inputs {
            let t = inp.f.text().to_string();
            match inp.slot {
                Slot::Prefix => self.form.prefix = t,
                Slot::Given => self.form.given = t,
                Slot::Surname => self.form.surname = t,
                Slot::Org => self.form.org = t,
                Slot::Job => self.form.job_title = t,
                Slot::A(i) => if let Some(f) = self.fields.get_mut(i) { f.a = t },
                Slot::B(i) => if let Some(f) = self.fields.get_mut(i) { f.b = t },
                Slot::C(i) => if let Some(f) = self.fields.get_mut(i) { f.c = t },
                Slot::D(i) => if let Some(f) = self.fields.get_mut(i) { f.d = t },
                Slot::E(i) => if let Some(f) = self.fields.get_mut(i) { f.e = t },
                Slot::Category => self.category_draft = t,
            }
        }
        self.form.notes = self.notes.text().to_string();
    }

    fn rebuild_keep(&mut self, focus: Option<Slot>) {
        self.sync();
        self.build_inputs();
        self.kb = match focus.and_then(|s| self.inputs.iter().position(|i| i.slot == s)) { Some(i) => Kb::Input(i), None => self.kb };
        if let Kb::Input(i) = self.kb { if i >= self.inputs.len() { self.kb = Kb::Input(0); } }
    }

    /// A new, empty row of a section, with the keyboard on it.
    pub fn add(&mut self, section: &str) {
        let kind = match section { "phone" => 1, "date" => 0, _ => 0 };
        self.fields.push(Field { section: section.into(), kind, ..Default::default() });
        let at = self.fields.len() - 1;
        self.rebuild_keep(Some(Slot::A(at)));
    }

    pub fn remove(&mut self, i: usize) {
        if i < self.fields.len() {
            self.sync();
            self.fields.remove(i);
            self.build_inputs();
            self.kb = Kb::Input(0);
        }
    }

    pub fn set_kind(&mut self, i: usize, kind: i32) { if let Some(f) = self.fields.get_mut(i) { f.kind = kind; } }

    pub fn toggle_group(&mut self, id: &str) {
        if let Some(g) = self.groups.iter_mut().find(|g| g.0 == id) { g.3 = !g.3; }
    }

    pub(super) fn toggle_category(&mut self, name: String) {
        let key = crate::contacts::category_key(&name);
        if self.category_names.contains_key(&key) && !self.categories.remove(&key) {
            self.categories.insert(key);
        }
    }

    pub(super) fn category_menu(&self) -> Vec<(String, MenuCmd, bool)> {
        let mut menu: Vec<_> = self.category_names.iter().map(|(key, name)| {
            (name.clone(), MenuCmd::Category(name.clone()), self.categories.contains(key))
        }).collect();
        menu.sort_by(|a, b| a.0.cmp(&b.0));
        menu
    }

    pub(super) fn add_category(&mut self) -> bool {
        let i = self.input_at(Slot::Category).expect("category field");
        let input = &mut self.inputs[i].f;
        let name = input.text().trim();
        if name.eq_ignore_ascii_case(crate::contacts::FAVOURITE) {
            input.set_error("Choose a different category name.");
            self.kb = Kb::Input(i);
            self.reveal();
            return false;
        }
        if !name.is_empty() {
            let key = crate::contacts::category_key(name);
            self.category_names.entry(key.clone()).or_insert_with(|| name.to_owned());
            self.categories.insert(key);
            input.field_mut().clear();
            self.category_draft.clear();
        }
        true
    }

    pub fn set_photo(&mut self, mime: String, bytes: Vec<u8>) { self.photo = PhotoEdit::New(mime, bytes); self.has_photo = true; }
    pub fn remove_photo(&mut self) { self.photo = PhotoEdit::Removed; self.has_photo = false; }

    /// Validates, then hands the form and its rows over: Err is the message shown.
    pub fn collect(&mut self) -> Result<(Form, Vec<Field>), String> {
        self.sync();
        for i in &mut self.inputs { i.f.clear_error(); }
        self.error = None;
        // an email that is not one marks its box (the mockup's red field and line)
        let mut bad = None;
        for (n, inp) in self.inputs.iter_mut().enumerate() {
            if let Slot::A(i) = inp.slot {
                if self.fields.get(i).is_some_and(|f| f.section == "email") {
                    let a = inp.f.text().trim().to_string();
                    let ok = a.is_empty() || (a.contains('@') && !a.contains(char::is_whitespace) && a.rsplit('@').next().is_some_and(|d| d.contains('.') && !d.ends_with('.') && !d.starts_with('.')));
                    if !ok { inp.f.set_error("That is not a full address: it needs a part after the dot."); bad.get_or_insert(n); }
                }
            }
        }
        if let Some(n) = bad { self.kb = Kb::Input(n); return Err("Fix the email address first.".into()); }
        if !self.add_category() { return Err("Choose a different category name.".into()); }
        match contacts_x::build_card(self.orig.as_ref(), &self.form, &self.fields) {
            Ok(card) => {
                let has_name = !card["name"].is_null() || !card["organizations"].is_null();
                if !has_name && card["emails"].is_null() { let m = "Add a name, an organisation or an email address.".to_string(); self.error = Some(m.clone()); return Err(m); }
                let mut form = self.form.clone();
                form.category_changes = self.categories.difference(&self.initial_categories)
                    .map(|key| (self.category_names[key].clone(), true))
                    .chain(self.initial_categories.difference(&self.categories).map(|key| (self.category_names[key].clone(), false))).collect();
                form.category_changes.sort_by(|a, b| a.0.cmp(&b.0));
                Ok((form, self.fields.clone()))
            }
            Err(e) => { self.error = Some(e.clone()); Err(e) }
        }
    }

    /// The groups to join and leave: (group id, on).
    pub fn group_changes(&self) -> Vec<(String, bool)> {
        self.groups.iter().filter(|g| g.2 != g.3).map(|g| (g.0.clone(), g.3)).collect()
    }

    fn input_at(&self, slot: Slot) -> Option<usize> { self.inputs.iter().position(|i| i.slot == slot) }

    // ---------------- events ----------------

    /// A host timer of a text box or the notes (a drag past the ends). True when it was theirs.
    pub fn timer<M: 'static>(&mut self, cx: &mut Cx<'_, M>, name: &str, text: f32) -> bool {
        if let Some(a) = self.notes_area(text, cx.scale()) {
            if self.notes.on_timer(cx, a, name).taken() { return true; }
        }
        self.inputs.iter_mut().any(|inp| inp.f.on_timer(cx, &mut inp.i, inp.r, name).taken())
    }

    /// The input method's rectangle: the box or the notes with the form's keyboard (`textin`).
    pub fn ime_rect<M: 'static>(&mut self, cx: &mut Cx<'_, M>, text: f32) -> Option<Rect> {
        match self.kb {
            Kb::Input(i) => self.inputs.get(i).and_then(|inp| crate::ui::textin::framed_ime(&inp.f, inp.r)),
            Kb::Notes => { let a = self.notes_area(text, cx.scale())?; crate::ui::textin::area_ime(cx, &mut self.notes, a) }
        }
    }

    /// A text box's or the notes' edit menu is open.
    pub fn text_menu_open(&self) -> bool { self.inputs.iter().any(|i| i.i.menu_open()) || self.notes.menu_open() }

    /// Routes an event to the text boxes and the notes. True when one took it.
    pub fn route<M: 'static>(&mut self, cx: &mut Cx<'_, M>, event: &Event, keyed: bool, text: f32) -> bool {
        if matches!(*event, Event::Press { x, y, .. } if self.area.contains(x, y)
            && (y < self.area.y + BAR_H || y >= self.area.bottom() - FOOT_H)) { return false; }
        if let Some(a) = self.notes_area(text, cx.scale()) {
            let on = keyed && self.kb == Kb::Notes;
            match self.notes.on_event(cx, a, on, event) {
                AreaOutcome::Focus => { self.kb = Kb::Notes; cx.request_redraw_all(); return true; }
                o if o.taken() => { cx.request_redraw_all(); return true; }
                _ => {}
            }
        }
        for n in 0..self.inputs.len() {
            let on = keyed && self.kb == Kb::Input(n);
            let r = self.inputs[n].r;
            if r.w <= 0.0 && !on { continue; }
            let inp = &mut self.inputs[n];
            match inp.f.on_event_pass(cx, &mut inp.i, r, on, event) {
                FieldOutcome::Focus => { self.kb = Kb::Input(n); cx.request_redraw_all(); return true; }
                o if o.taken() => { if o == FieldOutcome::Edited { self.inputs[n].f.clear_error(); } return true; }
                _ => {}
            }
        }
        false
    }

    fn notes_area(&self, text: f32, scale: f32) -> Option<Area> {
        (self.notes_rect.w > 0.0).then(|| Area::new(self.notes_rect, Face::Ui, text, scale))
    }

    /// A key the boxes did not use: Tab and Shift+Tab walk the form, Enter moves on.
    /// Returns None for a key that is not the form's (Escape and Ctrl+Enter are the page's).
    pub fn key(&mut self, name: &KeyName, mods: Mods) -> Option<bool> {
        let n = self.inputs.len();
        let at = match self.kb { Kb::Input(i) => i as i64, Kb::Notes => n as i64 };
        let step = |d: i64| -> Kb { let t = (at + d).rem_euclid(n as i64 + 1); if t as usize == n { Kb::Notes } else { Kb::Input(t as usize) } };
        match name {
            KeyName::Tab => { self.kb = step(if mods.shift { -1 } else { 1 }); self.reveal(); Some(true) }
            KeyName::Enter if !mods.ctrl && self.input_at(Slot::Category).is_some_and(|i| self.kb == Kb::Input(i)) => {
                self.add_category();
                Some(true)
            }
            KeyName::Enter if !mods.ctrl && matches!(self.kb, Kb::Input(_)) => { self.kb = step(1); self.reveal(); Some(true) }
            _ => None,
        }
    }

    fn reveal(&mut self) {
        if let Kb::Input(i) = self.kb {
            let r = self.inputs[i].r;
            if r.w > 0.0 {
                if r.y < self.area.y + BAR_H { self.scroll = (self.scroll - (self.area.y + BAR_H - r.y + 16.0)).max(0.0); }
                else if r.bottom() > self.area.bottom() - FOOT_H { self.scroll += r.bottom() - (self.area.bottom() - FOOT_H) + 24.0; }
            }
        }
    }

    fn body(&self) -> Rect {
        Rect::new(self.area.x, self.area.y + BAR_H, self.area.w, (self.area.h - BAR_H - FOOT_H).max(0.0))
    }

    pub(super) fn scroll_extent(&self) -> super::kit::scroll::Extent {
        super::kit::scroll::Extent::vertical(self.body(), self.content_h, self.scroll)
    }

    pub fn wheel(&mut self, by: f32) {
        self.scroll = (self.scroll + by).clamp(0.0, (self.content_h - self.body().h).max(0.0));
    }

    // ---------------- drawing ----------------

    pub fn draw(&mut self, p: &mut Painter, cols: &Colours, area: Rect, m: &Metrics, hover: Option<Hit>, pressed: Option<Hit>, hits: &mut Vec<(Hit, Rect)>, focused: bool) {
        let pal = cols.pal;
        let (text, small) = (m.text, m.text_small);
        self.area = area;
        p.fill(area, pal.page);
        for i in &mut self.inputs { i.r = Rect::default(); }
        self.notes_rect = Rect::default();
        let hot = |h: Hit| hover == Some(h);
        let ix = |h: Hit| super::kit::Ix::of(hover == Some(h), pressed == Some(h));
        // the body, scrolled, under the command bar
        let body = self.body();
        let first_hit = hits.len();
        let clip = p.clip(body);
        let w = (body.w - 56.0).clamp(240.0, 720.0);
        let x = body.x + 28.0;
        let mut y = body.y + 20.0 - self.scroll;
        if let Some(e) = self.error.clone() { p.text(Face::Ui, small, x, y + 6.0, &e, pal.danger, w); y += 24.0; }
        // photo
        let av = Rect::new(x, y, 80.0, 80.0);
        let tile = cols.tile(if self.name_for_tile.is_empty() { "?" } else { &self.name_for_tile });
        p.rbox(av, (av.w * 0.23).round(), tile);
        p.text_center(Face::Semibold, tk::TEXT_AVATAR_XL, av, if self.initials.is_empty() { "?" } else { &self.initials }, tk::INK_WHITE);
        let pw = button::width_with_icon(p, "Change photo", button::Kind::Secondary);
        let pb = Rect::new(av.right() + 18.0, y + 8.0, pw, 28.0);
        super::kit::button(p, &pal, super::control_key(Hit::EdPhoto), pb, Some(icons::IMAGE), "Change photo", super::kit::Role::Secondary, ix(Hit::EdPhoto));
        hits.push((Hit::EdPhoto, pb));
        if self.has_photo {
            let rr = Rect::new(pb.x, pb.bottom() + 8.0, 110.0, 20.0);
            p.text(Face::Ui, small, rr.x, rr.cy(), "Remove photo", if hot(Hit::EdPhotoRemove) { pal.text } else { pal.accent }, rr.w);
            hits.push((Hit::EdPhotoRemove, rr));
        }
        y = av.bottom() + 14.0;
        // the name: prefix 90, first, last
        let labels = ["Prefix", "First name", "Last name"];
        let (pw_, rest) = (90.0, (w - 90.0 - 2.0 * 10.0) / 2.0);
        let cols_x = [x, x + pw_ + 10.0, x + pw_ + 10.0 + rest + 10.0];
        let cols_w = [pw_, rest, rest];
        for (k, slot) in [Slot::Prefix, Slot::Given, Slot::Surname].into_iter().enumerate() {
            p.text(Face::Ui, small, cols_x[k], y + 7.0, labels[k], pal.muted, cols_w[k]);
            if let Some(n) = self.input_at(slot) { self.place(p, &pal, n, Rect::new(cols_x[k], y + 16.0, cols_w[k], FIELD_H), focused, hits); }
        }
        y += 16.0 + FIELD_H + 12.0;
        let half = (w - 10.0) / 2.0;
        for (k, (slot, label)) in [(Slot::Org, "Company"), (Slot::Job, "Job title")].into_iter().enumerate() {
            let cx0 = x + k as f32 * (half + 10.0);
            p.text(Face::Ui, small, cx0, y + 7.0, label, pal.muted, half);
            if let Some(n) = self.input_at(slot) { self.place(p, &pal, n, Rect::new(cx0, y + 16.0, half, FIELD_H), focused, hits); }
        }
        y += 16.0 + FIELD_H + 14.0;
        // the typed rows
        for (section, heading, add_label) in SECTIONS {
            let idx: Vec<usize> = self.fields.iter().enumerate().filter(|(_, f)| f.section == section).map(|(i, _)| i).collect();
            if idx.is_empty() && section != "email" { continue; }
            p.text(Face::Semibold, small, x, y + 8.0, heading, pal.text, w);
            y += 22.0;
            for i in idx {
                let kinds = contacts_x::kinds_for(&self.fields[i]).0;
                let kind = self.fields[i].kind;
                let label = kinds.get(kind as usize).cloned().unwrap_or_else(|| "Other".into());
                let kr = Rect::new(x, y, KIND_W, FIELD_H);
                let kh = Hit::EdKind(i);
                p.frame(kr, tk::RADIUS, pal.field, if hot(kh) { pal.accent } else { pal.line });
                p.text(Face::Ui, text, kr.x + 10.0, kr.cy(), &label, pal.text, KIND_W - 34.0);
                p.icon(icons::DOWN, 12.0, kr.right() - 14.0, kr.cy(), pal.muted);
                hits.push((kh, kr));
                let xr = Rect::new(x + w - FIELD_H, y, FIELD_H, FIELD_H);
                super::kit::button(p, &pal, super::control_key(Hit::EdRemove(i)), xr, Some(icons::CROSS), "", super::kit::Role::Subtle, ix(Hit::EdRemove(i)));
                hits.push((Hit::EdRemove(i), xr));
                let fx = kr.right() + GAP;
                let fw = (xr.x - GAP - fx).max(40.0);
                let Some(n) = self.input_at(Slot::A(i)) else { y += FIELD_H + 8.0; continue };
                self.place(p, &pal, n, Rect::new(fx, y, fw, FIELD_H), focused, hits);
                let mut used = FIELD_H + 8.0 + if self.inputs[n].f.error().is_some() { field::ERROR_H } else { 0.0 };
                if section == "address" {
                    // city, state, postcode, country under the street
                    let cw = ((fw - 3.0 * GAP) / 4.0).max(40.0);
                    for (k, s) in [Slot::B(i), Slot::C(i), Slot::D(i), Slot::E(i)].into_iter().enumerate() {
                        if let Some(nn) = self.input_at(s) { self.place(p, &pal, nn, Rect::new(fx + k as f32 * (cw + GAP), y + used, cw, FIELD_H), focused, hits); }
                    }
                    used += FIELD_H + 8.0;
                }
                y += used;
            }
            if section == "email" {
                let aw = button::width_with_icon(p, add_label, button::Kind::Subtle);
                let ar = Rect::new(x, y, aw, 28.0);
                super::kit::button(p, &pal, super::control_key(Hit::EdAdd("email")), ar, Some(icons::PLUS), add_label, super::kit::Role::Subtle, ix(Hit::EdAdd("email")));
                hits.push((Hit::EdAdd("email"), ar));
                y += 28.0 + 10.0;
            }
        }
        // the add buttons for the other fields
        let mut bx = x;
        for (section, _, label) in SECTIONS.iter().skip(1) {
            let bw = button::width_with_icon(p, label, button::Kind::Subtle);
            if bx + bw > x + w { bx = x; y += 32.0; }
            let r = Rect::new(bx, y, bw, 28.0);
            let h = Hit::EdAdd(section);
            super::kit::button(p, &pal, super::control_key(h), r, Some(icons::PLUS), label, super::kit::Role::Subtle, ix(h));
            hits.push((h, r));
            bx = r.right() + GAP;
        }
        y += 28.0 + 14.0;
        // the notes
        p.text(Face::Ui, small, x, y + 7.0, "Notes", pal.muted, w);
        let nr = Rect::new(x, y + 16.0, w, NOTES_H);
        let on = focused && self.kb == Kb::Notes;
        p.frame(nr, tk::RADIUS, pal.field, if on { pal.accent } else { pal.line });
        self.notes_rect = Rect::new(nr.x + 8.0, nr.y + 4.0, nr.w - 12.0, nr.h - 8.0);
        let colors = AreaColors::from_palette(&pal);
        let a = Area::new(self.notes_rect, Face::Ui, text, p.scale);
        self.notes.draw_highlighted(p, a, &colors, crate::ui::selection::highlight(&pal, false), on, crate::ui::caret::on(on, nr));
        y = nr.bottom() + 14.0;
        p.text(Face::Ui, small, x, y + 7.0, "Categories", pal.muted, w);
        let chosen = Rect::new(x, y + 16.0, w, FIELD_H);
        let can_choose = !self.category_names.is_empty();
        let label = if !can_choose { "No categories yet".to_string() }
            else if self.categories.is_empty() { "Choose categories".to_string() }
            else { self.categories.iter().map(|key| self.category_names[key].as_str()).collect::<Vec<_>>().join(", ") };
        p.frame(chosen, tk::RADIUS, pal.field, if hot(Hit::EdCategories) { pal.accent } else { pal.line });
        p.text(Face::Ui, text, chosen.x + 10.0, chosen.cy(), &label, if can_choose { pal.text } else { pal.muted }, (chosen.w - 34.0).max(0.0));
        if can_choose {
            p.icon(icons::DOWN, 12.0, chosen.right() - 14.0, chosen.cy(), pal.muted);
            hits.push((Hit::EdCategories, chosen));
        }
        let add = Hit::EdAdd("category");
        let add_w = button::width(p, "Add category", button::Kind::Secondary);
        let add_r = Rect::new(chosen.right() - add_w, chosen.bottom() + GAP, add_w, FIELD_H);
        if let Some(n) = self.input_at(Slot::Category) {
            self.place(p, &pal, n, Rect::new(x, add_r.y, (w - add_w - GAP).max(1.0), FIELD_H), focused, hits);
        }
        super::kit::button(p, &pal, super::control_key(add), add_r, None, "Add category", super::kit::Role::Secondary, ix(add));
        hits.push((add, add_r));
        y = add_r.bottom() + 16.0;
        // the address book and the groups
        let mut bx = x;
        if self.is_new() && self.books.len() > 1 {
            p.text(Face::Ui, small, bx, y + 14.0, "Address book", pal.muted, 100.0);
            let name = self.books.iter().find(|b| Some(&b.0) == self.book.as_ref()).map(|b| b.1.clone()).unwrap_or_else(|| "Default".into());
            let book_r = Rect::new(bx + 96.0, y, 190.0, FIELD_H);
            p.frame(book_r, tk::RADIUS, pal.field, if hot(Hit::EdBook) { pal.accent } else { pal.line });
            p.text(Face::Ui, text, book_r.x + 10.0, book_r.cy(), &name, pal.text, book_r.w - 34.0);
            p.icon(icons::DOWN, 12.0, book_r.right() - 14.0, book_r.cy(), pal.muted);
            hits.push((Hit::EdBook, book_r));
            bx = book_r.right() + 24.0;
        }
        if !self.groups.is_empty() {
            p.text(Face::Ui, small, bx, y + 14.0, "Groups", pal.muted, 60.0);
            bx += 56.0;
            for (_, name, _, now) in self.groups.clone().iter().filter(|g| g.3) {
                let cw = p.measure(Face::Ui, small, name) + 30.0;
                let chip = Rect::new(bx, y + 4.0, cw, tk::CHIP_H_LARGE);
                p.rbox(chip, tk::CHIP_H_LARGE / 2.0, pal.on);
                p.icon(icons::PEOPLE, 12.0, chip.x + 12.0, chip.cy(), pal.muted);
                p.text(Face::Ui, small, chip.x + 22.0, chip.cy(), name, pal.text, cw - 26.0);
                let _ = now;
                bx = chip.right() + 6.0;
            }
            let pr = Rect::new(bx, y + 2.0, 28.0, 28.0);
            super::kit::button(p, &pal, super::control_key(Hit::EdGroups), pr, Some(icons::PLUS), "", super::kit::Role::Subtle, ix(Hit::EdGroups));
            hits.push((Hit::EdGroups, pr));
        }
        y += FIELD_H + 24.0;
        self.content_h = (y + self.scroll) - body.y;
        p.restore(clip);
        self.bar.draw(p, &pal, self.scroll_extent(), false);
        for (_, r) in &mut hits[first_hit..] {
            let bottom = r.bottom().min(body.bottom());
            r.y = r.y.max(body.y);
            r.h = (bottom - r.y).max(0.0);
        }
        // the command bar (over the body)
        let bar = Rect::new(area.x, area.y, area.w, BAR_H);
        p.fill(bar, pal.bar);
        p.fill(Rect::new(bar.x, bar.bottom() - 1.0, bar.w, 1.0), pal.line);
        p.text(Face::Semibold, m.text_title, bar.x + 20.0, bar.cy(), if self.is_new() { "New contact" } else { "Edit contact" }, pal.text, bar.w - 40.0);
        let foot = Rect::new(area.x, area.bottom() - FOOT_H, area.w, FOOT_H);
        p.fill(foot, pal.bar);
        p.fill(Rect::new(foot.x, foot.y, foot.w, 1.0), pal.line);
        let sw = button::width(p, "Save", button::Kind::Primary);
        let cw = button::width(p, "Cancel", button::Kind::Secondary);
        let sr = Rect::new(foot.right() - 16.0 - sw, foot.cy() - tk::BTN_H_SMALL / 2.0, sw, tk::BTN_H_SMALL);
        let cr = Rect::new(sr.x - 8.0 - cw, sr.y, cw, tk::BTN_H_SMALL);
        super::kit::button(p, &pal, super::control_key(Hit::EdCancel), cr, None, "Cancel", super::kit::Role::Secondary, ix(Hit::EdCancel));
        super::kit::button(p, &pal, super::control_key(Hit::EdSave), sr, None, "Save", super::kit::Role::Primary, ix(Hit::EdSave));
        hits.push((Hit::EdCancel, cr));
        hits.push((Hit::EdSave, sr));
        // the boxes' own menus last
        let win = area;
        for i in &mut self.inputs { i.i.draw_menu(p, &pal, win); }
        self.notes.draw_menu(p, &pal, win);
    }

    /// Draws one text box at `r`, records its place and its hit.
    fn place(&mut self, p: &mut Painter, pal: &mdshared_ui::theme::Palette, n: usize, r: Rect, focused: bool, hits: &mut Vec<(Hit, Rect)>) {
        let on = focused && self.kb == Kb::Input(n);
        let inp = &mut self.inputs[n];
        inp.r = r;
        crate::ui::fieldstyle::draw_framed(p, pal, r, &mut inp.f, field::Look { focused: on, ..Default::default() }, crate::ui::caret::on(on, r));
        hits.push((Hit::EdInput(n), r));
    }

    /// The kind menu for row `i`.
    pub fn kind_menu(&self, i: usize) -> Vec<(String, MenuCmd, bool)> {
        let f = &self.fields[i];
        contacts_x::kinds_for(f).0.into_iter().enumerate().map(|(k, l)| (l, MenuCmd::Kind(i, k as i32), k as i32 == f.kind)).collect()
    }
}

fn book_choices(books: &[Value]) -> Vec<(String, String)> {
    books.iter().filter_map(|b| Some((b["id"].as_str()?.into(), b["name"].as_str().unwrap_or("Address book").into()))).collect()
}
