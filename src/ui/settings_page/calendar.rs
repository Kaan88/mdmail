//! Calendar settings. Local preferences still use the Settings form and its usual commit path.

use super::*;
use crate::server_settings::{self as server, CAL_COLORS};
use crate::ui::{icons, press::Press};
use mdshared_ui::{cursor::Cursor, gfx::Rgb, tooltip::Over};
use serde_json::Map;
use std::sync::Arc;

const HEADING: &str = "calendar.new";
const DAYS: &str = "calendar.working-days";
pub(super) const SAVE: &str = "calendar.save";
pub(super) const COLOR: &str = "calendar.draft.color";
const HEX: &str = "calendar.draft.hex";
const NAME: &str = "server.cal.newname";
const VISIBLE: &str = "calendar.draft.visible";
const ALERTS: [&str; 2] = ["defaultAlertsWithTime", "defaultAlertsWithoutTime"];
const GRIP: &str = "M5 4h.1M5 8h.1M5 12h.1M10 4h.1M10 8h.1M10 12h.1";
const CHANGED: &str = "The calendars changed on the server. Check the updated list and try again.";
const TIMED: [(&str, &str); 7] = [
    ("At time of event", "PT0S"),
    ("5 minutes before", "-PT5M"),
    ("10 minutes before", "-PT10M"),
    ("15 minutes before", "-PT15M"),
    ("30 minutes before", "-PT30M"),
    ("1 hour before", "-PT1H"),
    ("1 day before", "-P1D"),
];
const ALL_DAY: [(&str, &str); 4] = [
    ("At 9:00 on the day", "PT9H"),
    ("9:00 previous day", "-PT15H"),
    ("2 days before", "-P2D"),
    ("1 week before", "-P1W"),
];

pub(super) fn presets(group: usize) -> &'static [(&'static str, &'static str)] {
    if group == 0 {
        &TIMED
    } else {
        &ALL_DAY
    }
}

fn alert(offset: &str) -> Value {
    json!({"@type": "Alert", "action": "display",
        "trigger": {"@type": "OffsetTrigger", "offset": offset, "relativeTo": "start"}})
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    New,
    Grip,
    Color,
    Edit,
    Reminders,
    Default,
    Delete,
    Visible,
    Up,
    Down,
    Day,
}

impl Action {
    fn title(self) -> &'static str {
        match self {
            Self::New => "New calendar",
            Self::Grip => "Drag to reorder. Use Alt+Up or Alt+Down on a focused calendar.",
            Self::Color => "Change colour",
            Self::Edit => "Edit calendar",
            Self::Reminders => "Default reminders",
            Self::Default => "Set as default",
            Self::Delete => "Delete calendar",
            Self::Visible => "Show in calendar",
            Self::Up => "Move up",
            Self::Down => "Move down",
            Self::Day => "Working day",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Hit {
    row: usize,
    action: Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Editor {
    New,
    Edit,
    Color,
    Reminders,
}

struct Panel {
    editor: Editor,
    id: String,
    epoch: u64,
    before: Value,
    draft: Value,
    custom: bool,
}

#[derive(Default)]
pub(super) struct Draft {
    panel: Option<Panel>,
    saving: Option<Arc<()>>,
    error: String,
}

impl Editor {
    fn focus(self, id: &str) -> String {
        match self {
            Self::New => NAME.into(),
            Self::Edit => format!("server.cal.rename:{id}"),
            Self::Reminders => "calendar.add-alert:0".into(),
            Self::Color => COLOR.into(),
        }
    }
}

impl Panel {
    fn new(editor: Editor, id: &str, epoch: u64, before: Value) -> Self {
        let custom = palette_index(before["color"].as_str().unwrap_or_default()) == CAL_COLORS.len();
        let draft = before.clone();
        Self { editor, id: id.into(), epoch, before, draft, custom }
    }
}

type Order = Vec<(String, Option<i64>)>;

struct Drag {
    row: usize,
    start: f32,
    order: Order,
}

#[derive(Default)]
pub(super) struct View {
    panel: Option<Panel>,
    saving: Option<Arc<()>>,
    error: String,
    body: Rect,
    cards: Vec<(usize, Rect)>,
    hits: Vec<(Hit, Rect)>,
    press: Press<Hit>,
    pointer: Option<(f32, f32)>,
    drag: Option<Drag>,
    order: Order,
    day: usize,
    card_action: usize,
    focus: Option<String>,
    /// Whether the cards were last painted too narrow for their Up and Down actions (they are
    /// then left out of the keyboard's action sequence too).
    arrows_hidden: bool,
}

impl View {
    fn at(&self, x: f32, y: f32) -> Option<Hit> {
        self.body.contains(x, y).then(|| self.hits.iter().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h)).flatten()
    }

    fn gap(&self, x: f32, y: f32) -> Option<(usize, f32)> {
        if !self.body.contains(x, y) {
            return None;
        }
        let (_, first) = self.cards.first()?;
        let (_, last) = self.cards.last()?;
        if x < first.x || x > first.right() || y < first.y - 10.0 || y > last.bottom() + 10.0 {
            return None;
        }
        Some(
            self.cards
                .iter()
                .enumerate()
                .find(|(_, (_, rect))| y < rect.cy())
                .map_or((self.cards.len(), last.bottom()), |(index, (_, rect))| (index, rect.y)),
        )
    }

    fn position(&self, key: &str) -> Option<usize> {
        let id = key.strip_prefix("calset:")?;
        self.order.iter().position(|(key, _)| key == id)
    }

    fn arrow_availability(&self, key: &str) -> (bool, bool) {
        let position = self.position(key);
        (position.is_some_and(|index| index > 0), position.is_some_and(|index| index + 1 < self.order.len()))
    }

    /// The Up and Down actions a card shows: available, and drawn (`arrows_hidden`).
    fn arrows_shown(&self, key: &str) -> (bool, bool) {
        let (up, down) = self.arrow_availability(key);
        (up && !self.arrows_hidden, down && !self.arrows_hidden)
    }

    pub(super) fn cancel(&mut self) -> bool {
        self.drag.take().is_some() | self.press.cancel()
    }

    pub(super) fn invalidate(&mut self) {
        self.cancel();
        self.hits.clear();
        self.cards.clear();
    }
}

fn calendar_palette_fits(width: f32) -> bool {
    use mdshared_ui::settings::{SWATCH, SWATCH_GAP};
    let count = CAL_COLORS.len() as f32 + 1.0;
    width >= count * SWATCH + (count - 1.0) * SWATCH_GAP + 82.0
}

pub(super) fn calendar_line_gap(p: &mut Painter, text: f32, small: f32) -> f32 {
    (p.text_metrics(Face::Semibold, text).0 + p.text_metrics(Face::Ui, small).0) * 0.5 + 1.0
}

#[test]
fn fixloop_set07_calendar_palette_has_a_bounded_narrow_layout() {
    assert!(!calendar_palette_fits(390.0));
    assert!(calendar_palette_fits(700.0));
}

fn palette_index(color: &str) -> usize {
    CAL_COLORS.iter().position(|(hex, _)| color.eq_ignore_ascii_case(hex)).unwrap_or(CAL_COLORS.len())
}

fn custom_color(color: &str) -> Option<&str> {
    let hex = color.trim().strip_prefix('#')?;
    (matches!(hex.len(), 3 | 6) && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| color.trim())
}

fn button(key: &str, label: &str, desc: &str, title: &str) -> SettingRow {
    row_of("button", key.into(), label, desc, title)
}

fn section(label: &str, desc: &str) -> SettingRow {
    row_of("section", String::new(), label, desc, "")
}

fn order_of(list: &[Value]) -> Order {
    server::sorted_calendars(list)
        .into_iter()
        .filter_map(|cal| Some((cal["id"].as_str()?.to_string(), cal["sortOrder"].as_i64())))
        .collect()
}

fn moved(order: &Order, id: &str, gap: usize) -> Option<Vec<String>> {
    let from = order.iter().position(|(key, _)| key == id)?;
    if gap > order.len() || gap == from || gap == from + 1 {
        return None;
    }
    let mut ids: Vec<_> = order.iter().map(|(id, _)| id.clone()).collect();
    let id = ids.remove(from);
    ids.insert(gap - usize::from(gap > from), id);
    Some(ids)
}

fn reorder_patch(live: &[Value], before: &Order, moved_id: &str, ids: &[String]) -> Result<Value, String> {
    if order_of(live) != *before {
        return Err(CHANGED.into());
    }
    let index = ids.iter().position(|id| id == moved_id).ok_or(CHANGED)?;
    let rank = |id: &String| before.iter().find(|(key, _)| key == id).and_then(|(_, rank)| *rank).unwrap_or(0);
    let lower = index.checked_sub(1).map_or(0, |i| rank(&ids[i]).saturating_add(1));
    let upper = ids.get(index + 1).map_or(i64::from(i32::MAX), |id| rank(id).saturating_sub(1));
    if lower >= 0 && lower <= upper && lower <= i64::from(i32::MAX) {
        // Prefer a single write. Leave some room on either side for subsequent moves.
        let value = if index + 1 == ids.len() { lower } else { lower + (upper.min(i64::from(i32::MAX)) - lower) / 2 };
        return Ok(json!({moved_id: {"sortOrder": value}}));
    }
    // Use the old slots when their values are distinct. Tied or missing values need
    // distinct ranks so the server and other clients agree.
    let ranks: Vec<_> = before.iter().map(|(_, rank)| rank.unwrap_or(0)).collect();
    let distinct = ranks.windows(2).all(|r| r[0] < r[1]) && ranks.iter().all(|&r| r >= 0);
    let mut update = Map::new();
    for (i, id) in ids.iter().enumerate() {
        let rank = if distinct { ranks[i] } else { i as i64 };
        if live.iter().find(|cal| cal["id"] == *id).is_none_or(|cal| cal["sortOrder"].as_i64().unwrap_or(0) != rank) {
            update.insert(id.clone(), json!({"sortOrder": rank}));
        }
    }
    Ok(Value::Object(update))
}

/// Prepare a Calendar settings save for the shared worker, with no optimistic cache changes.
pub(in crate::ui) fn write(key: &str, data: Value) -> crate::security::Job {
    if key == "server.cal.create" {
        return Box::new(move |client, cache| {
            server::collection_set(client, false, json!({"create": {"n": data}}))?;
            let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
            if cache.account == client.state_key() {
                cache.new_cal.clear();
            }
            Ok(())
        });
    }
    if key == "server.cal.order" {
        return Box::new(move |client, _| {
            let before: Order = serde_json::from_value(data["before"].clone()).map_err(|e| e.to_string())?;
            let id = data["id"].as_str().unwrap_or("");
            let ids = moved(&before, id, data["gap"].as_u64().unwrap_or(0) as usize).ok_or_else(|| CHANGED.to_string())?;
            server::calendar_update(client, None, &["id", "name", "sortOrder"], |live| {
                reorder_patch(live, &before, id, &ids)
            })
        });
    }
    let id = key.split_once(':').map_or("", |(_, id)| id).to_string();
    Box::new(move |client, _| {
        let patch = data["patch"].as_object().ok_or("Missing calendar changes.")?;
        let mut properties = vec!["id"];
        properties.extend(patch.keys().map(String::as_str));
        server::calendar_update(client, Some(&[id.clone()]), &properties, |live| {
            let calendar = live.iter().find(|cal| cal["id"] == id).ok_or(CHANGED)?;
            if patch.keys().any(|field| calendar[field] != data["before"][field]) {
                return Err(CHANGED.into());
            }
            Ok(json!({id: patch}))
        })
    })
}

pub(super) fn advanced(row: &SettingRow) -> bool {
    matches!(
        row.key.as_str(),
        "calendarMonthTimedEvents" | "calendarFreeScroll" | "calendarHoverPreview" | "calendar.link.caldav"
    )
}

/// Build the searchable rows before disclosure or the Advanced switch removes anything.
pub(super) fn catalog_rows(rows: &mut Vec<SettingRow>, prefs: &Settings) {
    let at = rows.iter().position(|r| r.kind == "section" && r.label == "Views").unwrap_or(rows.len());
    rows.insert(
        at,
        button(
            "calendar.link.caldav",
            "Use calendars in other apps (CalDAV)",
            "Server address and app passwords for phone or desktop calendar apps.",
            "Server settings",
        ),
    );
    if let Some(views) = rows.get_mut(at + 1) {
        views.label = "Views & hours".into();
        views.desc = "Choose how Calendar opens, how long new events last and what the grid shows.".into();
    }
    let first = match prefs.int("firstDayOfWeek", 1) {
        6 => "Saturday",
        0 => "Sunday",
        _ => "Monday",
    };
    let at = rows.iter().position(|r| r.kind == "section" && r.label == "Working days").unwrap_or(rows.len());
    rows.insert(
        at,
        button(
            "calendar.link.first",
            "First day of week",
            &format!("{first}. Used by the calendar grid and working days below."),
            "In General",
        ),
    );
    rows.push(button(
        "calendar.link.notifications",
        "Event alerts & reminder sound",
        "Desktop calendar notifications and audio for upcoming events.",
        "In Notifications",
    ));
    let mut out = Vec::with_capacity(rows.len());
    for mut row in rows.drain(..) {
        if row.label == "Calendars" && row.kind == "section" {
            row.label = "Your calendars".into();
            row.desc = "Manage calendars on this account. Drag a row’s grip to reorder.".into();
        }
        let calendar = row.key.strip_prefix("calset:").map(str::to_string);
        if row.key.starts_with("server.cal.delete:") {
            row.label = "Delete calendar".into();
        }
        if row.label == "Could not load from the server" {
            row.text = std::mem::take(&mut row.desc);
        }
        if row.key == "calendarViewMode" {
            row.desc = "Changing the view in Calendar updates this setting too.".into();
        }
        out.push(row);
        if let Some(id) = calendar {
            out.push(button(
                &format!("calendar.reminders:{id}"),
                "Default reminders",
                "Timed and all-day events",
                "Edit reminders",
            ));
            out.push(button(&format!("calendar.reorder:{id}"), "Reorder calendars", "", "Go to calendar row"));
        }
    }
    *rows = out;
}

/// A calendar's Name and Colour in search results (`search_results`): they open its editors.
pub(super) const SEARCH_EDIT: &str = "calendar.edit:";
/// The keys of a calendar row's ⋯ menu items that are the page's own steps
/// (`Page::row_menu_key`): `calendar.menu.<reminders|colour|up|down>:<id>`.
pub(super) const MENU_PREFIX: &str = "calendar.menu.";
const SEARCH_COLOUR: &str = "calendar.colour:";

/// A search shows New calendar as the one button that opens the page's own editor (with its
/// Create and Cancel), and a calendar's name as its Edit button: never a second, bare creation
/// form or a name that saves on its own.
fn search_results(rows: &mut Vec<SettingRow>) {
    let mut new_shown = false;
    rows.retain_mut(|r| {
        if matches!(r.key.as_str(), "server.cal.newname" | "server.cal.create") {
            if new_shown { return false; }
            new_shown = true;
            *r = button("server.cal.create", "New calendar", "Create a calendar to organise your events.", Action::New.title());
        } else if let Some(id) = r.key.strip_prefix("server.cal.rename:") {
            // its own key: the calendar's heading keeps `calset:<id>` (one key, one row)
            *r = button(&format!("{SEARCH_EDIT}{id}"), &r.label, &r.desc, "Edit");
        } else if let Some(id) = r.key.strip_prefix("server.cal.color:") {
            // a colour is changed in the calendar's colour editor, with its Save and Cancel
            *r = button(&format!("{SEARCH_COLOUR}{id}"), &r.label, &r.desc, Action::Color.title());
        }
        true
    });
}

impl Page {
    pub(super) fn calendar_rows(&mut self, rows: &mut Vec<SettingRow>) {
        if !self.query.is_empty() {
            search_results(rows);
            return;
        }
        let mut out = Vec::with_capacity(rows.len());
        let source = self.srv.as_ref().map(|srv| srv.lock().unwrap_or_else(|e| e.into_inner()));
        let calendars = source.as_ref().map_or(&[][..], |k| k.calendars.as_slice());
        self.calendar.order = order_of(calendars);
        let loading = self.waits_for_server() && source.as_ref().is_some_and(|k| !k.demo && k.error.is_empty());
        let panel = self.calendar.panel.as_ref().filter(|p| source.as_ref().is_some_and(|k| k.sec.epoch == p.epoch));
        let account_caption = panel.and_then(|_| self.editor_account_caption());
        for mut row in rows.drain(..) {
            if row.kind == "section" && row.label == "Your calendars" && !row.desc.starts_with("Sign in") {
                if loading {
                    row.desc = "Reading calendars from your mail server…".into();
                }
                if calendars.is_empty() && !loading && source.as_ref().is_some_and(|k| k.error.is_empty()) {
                    row.desc = "Create a calendar to organise your events.".into();
                }
                row.kind = "calendar-heading".into();
                row.key = HEADING.into();
                row.text = Action::New.title().into();
                out.push(row);
                if let Some(panel) = panel.filter(|p| p.editor == Editor::New) {
                    self.calendar.panel_rows(&mut out, panel, account_caption.as_deref());
                }
                continue;
            }
            if let Some(id) = row.key.strip_prefix("calset:") {
                let id = id.to_string();
                let Some(cal) = calendars.iter().find(|cal| cal["id"] == id) else {
                    continue;
                };
                row.kind = "calendar-card".into();
                row.text = cal["color"].as_str().unwrap_or(CAL_COLORS[0].0).into();
                row.on = cal["isVisible"] != false;
                row.index = i32::from(cal["isDefault"] == true);
                out.push(row);
                if let Some(panel) = panel.filter(|p| p.id == id) {
                    self.calendar.panel_rows(&mut out, panel, account_caption.as_deref());
                }
                continue;
            }
            if row.key.starts_with("server.cal.")
                || row.key.starts_with("calendar.reminders:")
                || row.key.starts_with("calendar.reorder:")
            {
                continue;
            }
            if row.key.starts_with("workday:") {
                if !out.iter().any(|r| r.key == DAYS) {
                    out.push(row_of(
                        "calendar-days",
                        DAYS.into(),
                        "Your working days",
                        "Use Left or Right to choose a day, then Space to toggle it.",
                        "",
                    ));
                }
                row.kind = "calendar-day".into();
            }
            out.push(row);
        }
        *rows = out;
    }
}

impl View {
    /// The calendar whose editor is open (for the tests).
    #[cfg(test)]
    pub(super) fn panel_id(&self) -> Option<&str> { self.panel.as_ref().map(|p| p.id.as_str()) }

    /// How many parts of the cards take a press (for the tests).
    #[cfg(test)]
    pub(super) fn hit_count(&self) -> usize { self.hits.len() }

    #[cfg(test)]
    pub(super) fn card_rects(&self) -> Vec<Rect> {
        self.cards.iter().map(|(_, r)| *r).collect()
    }

    fn panel_rows(&self, out: &mut Vec<SettingRow>, panel: &Panel, account_caption: Option<&str>) {
        let Panel { editor, draft, before, .. } = panel;
        let name = before["name"].as_str().unwrap_or("Calendar");
        let caption = |description: &str| match account_caption {
            Some(account) if !description.is_empty() => format!("{account} · {description}"),
            Some(account) => account.into(),
            None => description.into(),
        };
        match editor {
            Editor::Reminders => {
                out.push(section(
                    &format!("Default reminders for {name}"),
                    &caption("Used by events set to use their calendar’s reminders."),
                ));
                for (group, field) in ALERTS.iter().enumerate() {
                    out.push(section(if group == 0 { "Timed events" } else { "All-day events" }, ""));
                    for (id, value) in draft[field].as_object().into_iter().flatten() {
                        let supported = value["action"].as_str().unwrap_or("display") == "display"
                            && value["trigger"]["@type"].as_str().unwrap_or("OffsetTrigger") == "OffsetTrigger"
                            && value["trigger"]["relativeTo"].as_str().unwrap_or("start") == "start";
                        let options = presets(group);
                        let equivalent = supported
                            .then(|| {
                                let duration = crate::reminders::offset_ms(value["trigger"]["offset"].as_str()?)?;
                                options.iter().position(|(_, offset)| crate::reminders::offset_ms(offset) == Some(duration))
                            })
                            .flatten();
                        let mut row = server::sel(
                            &format!("calendar.alert:{group}:{id}"),
                            "Reminder",
                            &options.iter().map(|(title, _)| *title).collect::<Vec<_>>(),
                            equivalent.unwrap_or(options.len()) as i32,
                        );
                        row.options
                            .push(if equivalent.is_some() { "Remove reminder" } else { "Existing reminder (keep)" }.into());
                        if equivalent.is_none() {
                            row.options.push("Remove reminder".into());
                        }
                        out.push(row);
                    }
                    out.push(button(
                        &format!("calendar.add-alert:{group}"),
                        "",
                        "",
                        if group == 0 { "Add timed reminder" } else { "Add all-day reminder" },
                    ));
                }
            }
            Editor::New | Editor::Edit | Editor::Color => {
                out.push(section(
                    &match editor {
                        Editor::New => "New calendar".into(),
                        Editor::Edit => format!("Edit {name}"),
                        _ => format!("Colour for {name}"),
                    },
                    &caption(""),
                ));
                if *editor != Editor::Color {
                    let key = if *editor == Editor::New { NAME.into() } else { format!("server.cal.rename:{}", panel.id) };
                    out.push(row_of("text", key, "Calendar name", "", draft["name"].as_str().unwrap_or("")));
                }
                let mut options: Vec<_> = CAL_COLORS.iter().map(|(_, name)| *name).collect();
                options.push("Custom");
                let color = draft["color"].as_str().unwrap_or("");
                out.push(server::sel(
                    COLOR,
                    "Colour",
                    &options,
                    if panel.custom { CAL_COLORS.len() } else { palette_index(color) } as i32,
                ));
                if panel.custom {
                    out.push(row_of("text", HEX.into(), "Custom colour", "Enter an RGB hex value, such as #8b5cf6.", color));
                }
                if *editor == Editor::Edit {
                    out.push(SettingRow {
                        kind: "toggle".into(),
                        key: VISIBLE.into(),
                        label: "Show in calendar".into(),
                        on: draft["isVisible"] != false,
                        ..Default::default()
                    });
                }
            }
        }
        if !self.error.is_empty() {
            out.push(row_of("value", String::new(), &self.error, "", ""));
        }
        let action = match editor {
            _ if self.saving.is_some() => "Saving…",
            Editor::New => "Create",
            _ => "Save",
        };
        out.push(button(SAVE, "", "", action));
    }
}

fn card_actions(row: &SettingRow, (up, down): (bool, bool)) -> impl Iterator<Item = Action> + Clone {
    let is_default = row.index == 1;
    [
        Action::Edit,
        Action::Reminders,
        Action::Color,
        Action::Visible,
        Action::Default,
        Action::Delete,
        Action::Up,
        Action::Down,
    ]
    .into_iter()
    .filter(move |action| match action {
        Action::Default | Action::Delete => !is_default,
        Action::Up => up,
        Action::Down => down,
        _ => true,
    })
}

impl Page {
    fn calendar_waits(&self) -> bool {
        self.waits_for_server()
            && self.srv.as_ref().is_some_and(|cache| !cache.lock().unwrap_or_else(|e| e.into_inner()).demo)
    }

    fn calendar_mode(&self) -> bool {
        self.tab_id() == settings::page::CALENDAR && self.query.is_empty() && !self.in_list()
    }

    pub(super) fn calendar_focus(&mut self, p: &mut Painter, body: Rect) {
        if let Some(key) = self.calendar.focus.take() {
            if let Some(i) = self.rows.iter().position(|r| r.key == key) {
                self.form.layout(p, body);
                if let Some(id) = self.form_id(i) { self.form.focus_row(id); }
            }
        }
    }

    fn calendar_order(&self) -> Option<Order> {
        let cache = self.srv.as_ref()?.lock().unwrap_or_else(|e| e.into_inner());
        Some(order_of(&cache.calendars))
    }

    pub(super) fn calendar_editing(&self) -> bool { self.calendar.panel.is_some() }

    /// Keep editing (the unsaved question's Cancel): the keyboard goes back to the editor's field.
    pub(super) fn refocus_calendar_editor(&mut self) {
        if let Some(panel) = &self.calendar.panel { self.calendar.focus = Some(panel.editor.focus(&panel.id)); }
    }

    pub(super) fn calendar_draft_dirty(&self) -> bool {
        self.calendar.saving.is_none() && self.calendar.panel.as_ref().is_some_and(|p| p.draft != p.before)
    }

    /// What the unsaved calendar change is, for the list of drafts a Save or Discard covers.
    pub(super) fn calendar_draft_label(&self) -> Option<&'static str> {
        if !self.calendar_draft_dirty() { return None; }
        Some(match self.calendar.panel.as_ref()?.editor {
            Editor::New => "New calendar",
            Editor::Reminders => "Default reminders",
            _ => "Calendar",
        })
    }

    pub(super) fn take_calendar_draft(&mut self) -> Draft {
        if !self.calendar_draft_dirty() && self.calendar.saving.is_none() { return Draft::default(); }
        Draft { panel: self.calendar.panel.take(), saving: self.calendar.saving.take(), error: std::mem::take(&mut self.calendar.error) }
    }

    pub(super) fn adopt_calendar_draft(&mut self, draft: Draft) {
        self.calendar.focus = draft.panel.as_ref().map(|p| p.editor.focus(&p.id));
        self.calendar.panel = draft.panel;
        self.calendar.saving = draft.saving;
        self.calendar.error = draft.error;
    }

    pub(in crate::ui) fn calendar_open(&mut self, editor: Editor, id: &str) -> Act {
        self.flush_deferred();
        if self.calendar_waits() {
            return Act::Say(self.wait_text().into());
        }
        if self.calendar.saving.is_some() {
            return Act::Redraw;
        }
        if let Some(panel) = &self.calendar.panel {
            if panel.editor == editor && panel.id == id {
                // already open (a search may hide it): the search goes, as for a new editor
                self.leave_search_for_editor();
                self.calendar.focus = Some(editor.focus(id));
                self.load();
                return Act::Redraw;
            }
            if self.calendar_draft_dirty() {
                return Act::ReplaceInline(InlineEditorTarget::Calendar(editor, id.into()));
            }
        }
        let Some(cache) = &self.srv else {
            return Act::None;
        };
        let (epoch, before) = {
            let cache = cache.lock().unwrap_or_else(|e| e.into_inner());
            let before = if editor == Editor::New {
                server::calendar_create(&cache.new_cal, CAL_COLORS[cache.calendars.len() % CAL_COLORS.len()].0)
            } else {
                let Some(cal) = cache.calendars.iter().find(|cal| cal["id"] == id) else {
                    return Act::Say(CHANGED.into());
                };
                cal.clone()
            };
            (cache.sec.epoch, before)
        };
        self.leave_search_for_editor();
        self.calendar.error.clear();
        self.calendar.panel = Some(Panel::new(editor, id, epoch, before));
        self.calendar.focus = Some(editor.focus(id));
        self.load();
        Act::Redraw
    }

    /// Calendar `id` was deleted: an editor open on it goes with it, its typing too; an editor
    /// of any other calendar stays.
    pub(in crate::ui) fn calendar_forget_deleted(&mut self, id: &str) {
        if self.calendar.saving.is_some() || !self.calendar.panel.as_ref().is_some_and(|p| p.id == id) { return; }
        self.calendar.panel = None;
        self.calendar.error.clear();
        self.calendar.focus = Some(HEADING.into());
        self.return_to_search();
    }

    pub(super) fn calendar_cancel_editor(&mut self) -> Act {
        self.calendar_discard_draft();
        self.load();
        Act::Redraw
    }

    pub(super) fn calendar_discard_draft(&mut self) {
        if self.calendar.saving.is_some() {
            return;
        }
        if let Some(panel) = self.calendar.panel.take() {
            self.calendar.focus = Some(if panel.id.is_empty() { HEADING.into() } else { format!("calset:{}", panel.id) });
            self.calendar.error.clear();
            self.return_to_search();
        }
    }

    pub(super) fn calendar_apply(&mut self, key: &str, value: &FormValue) -> Option<Act> {
        if self.tab_id() != settings::page::CALENDAR {
            return None;
        }
        // a colour is never written from a bare chooser: the colour editor opens (Save, Cancel)
        if let Some(id) = key.strip_prefix("server.cal.color:") {
            return Some(self.calendar_open(Editor::Color, id));
        }
        if !self.query.is_empty() {
            return None;
        }
        let panel = self.calendar.panel.as_mut()?;
        if self.calendar.saving.is_some()
            && (key.starts_with("calendar.") || key == NAME || key.starts_with("server.cal.rename:"))
        {
            return Some(Act::Redraw);
        }
        match (key, value) {
            (NAME, FormValue::Text(text)) if panel.editor == Editor::New => panel.draft["name"] = json!(text),
            (k, FormValue::Text(text)) if k.starts_with("server.cal.rename:") => panel.draft["name"] = json!(text),
            (COLOR, FormValue::Choice(i)) => {
                panel.custom = *i >= CAL_COLORS.len();
                if let Some((hex, _)) = CAL_COLORS.get(*i) {
                    panel.draft["color"] = json!(hex);
                }
            }
            (HEX, FormValue::Text(hex)) => panel.draft["color"] = json!(hex),
            (VISIBLE, FormValue::Bool(on)) => panel.draft["isVisible"] = json!(on),
            (k, FormValue::Choice(i)) if k.starts_with("calendar.alert:") => {
                let (group, id) = k.strip_prefix("calendar.alert:")?.split_once(':')?;
                let group: usize = group.parse().ok()?;
                let alerts = panel.draft[ALERTS[group]].as_object_mut()?;
                let choices = presets(group);
                if let Some((_, offset)) = choices.get(*i) {
                    // A selection of the current offset leaves the original id, metadata and
                    // representation intact. A changed reminder gets a fresh id.
                    let old = alerts.get(id)?;
                    if old["action"].as_str().unwrap_or("display") != "display"
                        || old["trigger"]["@type"].as_str().unwrap_or("OffsetTrigger") != "OffsetTrigger"
                        || old["trigger"]["relativeTo"].as_str().unwrap_or("start") != "start"
                        || old["trigger"]["offset"].as_str().and_then(crate::reminders::offset_ms)
                            != crate::reminders::offset_ms(offset)
                    {
                        alerts.remove(id);
                        let fresh = crate::login_store::new_id();
                        self.calendar.focus = Some(format!("calendar.alert:{group}:{fresh}"));
                        alerts.insert(fresh, alert(offset));
                    }
                } else if *i > choices.len() || self.rows.iter().any(|r| r.key == k && r.options.len() == choices.len() + 1)
                {
                    alerts.remove(id);
                    self.calendar.focus = Some(format!("calendar.add-alert:{group}"));
                }
            }
            _ => return None,
        }
        self.calendar.error.clear();
        self.load();
        Some(Act::Redraw)
    }

    pub(super) fn calendar_action(&mut self, key: &str, slot: Option<Slot>) -> Option<Act> {
        if self.tab_id() != settings::page::CALENDAR {
            return None;
        }
        if matches!(key, HEADING | "server.cal.create") {
            return Some(self.calendar_open(Editor::New, ""));
        }
        if key == SAVE {
            // Cancel on a changed calendar asks as Escape does (Save / Discard / Cancel)
            if slot == Some(Slot::Pill) && self.calendar_draft_dirty() {
                self.flush_deferred();
                return Some(Act::ReplaceInline(InlineEditorTarget::CloseCalendar));
            }
            return Some(if slot == Some(Slot::Pill) { self.calendar_cancel_editor() } else { self.calendar_save() });
        }
        if let Some(group) = key.strip_prefix("calendar.add-alert:").and_then(|s| s.parse::<usize>().ok()) {
            if self.calendar.saving.is_some() {
                return Some(Act::Redraw);
            }
            let panel = self.calendar.panel.as_mut()?;
            let field = ALERTS[group];
            if !panel.draft[field].is_object() {
                panel.draft[field] = json!({});
            }
            let id = crate::login_store::new_id();
            panel.draft[field][&id] = alert(if group == 0 { "-PT15M" } else { "PT9H" });
            self.calendar.focus = Some(format!("calendar.alert:{group}:{id}"));
            self.load();
            return Some(Act::Redraw);
        }
        if let Some(id) = key.strip_prefix("calendar.reminders:") {
            return Some(self.calendar_open(Editor::Reminders, id));
        }
        if let Some(id) = key.strip_prefix("calendar.reorder:") {
            self.find.field_mut().set_text("");
            self.search("");
            self.find_focus = false;
            self.calendar.focus = Some(format!("calset:{id}"));
            return Some(Act::Redraw);
        }
        // a delete is asked about by the shared dialog the window opens for the key
        if key.starts_with("server.cal.delete:") {
            return Some(Act::Button(key.into()));
        }
        if let Some(id) = key.strip_prefix("calset:").or_else(|| key.strip_prefix(SEARCH_EDIT)) {
            return Some(self.calendar_open(Editor::Edit, id));
        }
        if let Some(id) = key.strip_prefix(SEARCH_COLOUR) {
            return Some(self.calendar_open(Editor::Color, id));
        }
        None
    }

    pub(super) fn calendar_save(&mut self) -> Act {
        if self.calendar.saving.is_some() {
            return Act::Redraw;
        }
        if self.calendar_waits() {
            return Act::Say(self.wait_text().into());
        }
        let Some(panel) = self.calendar.panel.as_ref() else {
            return Act::None;
        };
        let Some(cache) = self.srv.as_ref() else {
            return Act::None;
        };
        if cache.lock().unwrap_or_else(|e| e.into_inner()).sec.epoch != panel.epoch {
            return Act::Say(CHANGED.into());
        }
        let name = panel.draft["name"].as_str().unwrap_or("").trim();
        let raw_color = panel.draft["color"].as_str().unwrap_or("");
        let color = custom_color(raw_color);
        let error = if matches!(panel.editor, Editor::New | Editor::Edit) && name.is_empty() {
            "Enter a calendar name."
        } else if panel.editor != Editor::Reminders
            && (panel.editor == Editor::New || panel.draft["color"] != panel.before["color"])
            && color.is_none()
        {
            "Enter a colour like #8b5cf6."
        } else {
            ""
        };
        if !error.is_empty() {
            self.calendar.error = error.into();
            self.load();
            return Act::Redraw;
        }
        let (key, data) = match panel.editor {
            Editor::New => ("server.cal.create".into(), server::calendar_create(name, color.unwrap())),
            editor => {
                let mut patch = Map::new();
                let mut update = |field: &str, value: Value| {
                    if panel.before[field] != value {
                        patch.insert(field.into(), value);
                    }
                };
                if editor == Editor::Reminders {
                    for field in ALERTS {
                        if panel.draft[field] == panel.before[field] {
                            continue;
                        }
                        let value = &panel.draft[field];
                        let empty = value.as_object().is_some_and(Map::is_empty);
                        if empty && panel.before[field].is_null() {
                            continue;
                        }
                        update(field, if empty { Value::Null } else { value.clone() });
                    }
                } else {
                    if panel.draft["color"] != panel.before["color"] {
                        update("color", json!(color.unwrap().to_ascii_lowercase()));
                    }
                    if editor == Editor::Edit {
                        if panel.draft["name"] != panel.before["name"] {
                            update("name", json!(name));
                        }
                        if (panel.draft["isVisible"] != false) != (panel.before["isVisible"] != false) {
                            update("isVisible", json!(panel.draft["isVisible"] != false));
                        }
                    }
                }
                if patch.is_empty() {
                    return self.calendar_cancel_editor();
                }
                let field = match editor {
                    Editor::Color => "color",
                    Editor::Reminders => "alerts",
                    _ => "rename",
                };
                (format!("server.cal.{field}:{}", panel.id), json!({"before": panel.before, "patch": patch}))
            }
        };
        self.calendar_begin_write(key, data)
    }

    fn calendar_begin_write(&mut self, key: String, data: Value) -> Act {
        self.calendar.error.clear();
        self.calendar.saving = Some(Arc::new(()));
        self.load();
        Act::CalendarSave(key, data)
    }

    pub(in crate::ui) fn calendar_save_token(&self) -> Option<Arc<()>> {
        self.calendar.saving.clone()
    }

    pub(in crate::ui) fn calendar_save_finished(&mut self, token: &Arc<()>, result: &Result<(), String>) {
        if !self.calendar.saving.as_ref().is_some_and(|current| Arc::ptr_eq(current, token)) {
            return;
        }
        self.calendar.saving = None;
        if let Err(error) = result {
            self.calendar.error = error.clone();
        } else if let Some(panel) = self.calendar.panel.take() {
            self.calendar.focus = Some(if panel.id.is_empty() { HEADING.into() } else { format!("calset:{}", panel.id) });
            self.return_to_search();
        }
    }

    fn calendar_move(&mut self, order: Order, id: &str, gap: usize) -> Act {
        if self.calendar.saving.is_some() || moved(&order, id, gap).is_none() {
            return Act::Redraw;
        }
        if self.calendar.panel.is_some() {
            return Act::Say("Save or cancel the open calendar editor first.".into());
        }
        if self.calendar_waits() {
            return Act::Say(self.wait_text().into());
        }
        if self.calendar_order().as_ref() != Some(&order) {
            return Act::Say(CHANGED.into());
        }
        self.calendar_begin_write("server.cal.order".into(), json!({"before": order, "id": id, "gap": gap}))
    }

    fn calendar_activate(&mut self, hit: Hit) -> Act {
        let Some(row) = self.rows.get(hit.row) else {
            return Act::None;
        };
        if hit.action == Action::Day {
            let on = row.on;
            return self.apply(self.control_id(hit.row), FormValue::Bool(!on));
        }
        if hit.action == Action::New {
            return self.calendar_open(Editor::New, "");
        }
        let Some(id) = row.key.strip_prefix("calset:").map(str::to_string) else {
            return Act::None;
        };
        if self.calendar_waits() {
            return Act::Say(self.wait_text().into());
        }
        if self.calendar.saving.is_some() {
            return Act::Redraw;
        }
        match hit.action {
            Action::Edit => self.calendar_open(Editor::Edit, &id),
            Action::Color => self.calendar_open(Editor::Color, &id),
            Action::Reminders => self.calendar_open(Editor::Reminders, &id),
            Action::Delete => Act::Button(format!("server.cal.delete:{id}")),
            Action::Default => Act::Button(format!("server.cal.default:{id}")),
            Action::Visible => Act::Server(format!("server.cal.visible:{id}"), json!(!row.on)),
            Action::Up | Action::Down => {
                let Some(index) = self.calendar.position(&row.key) else {
                    return Act::Say(CHANGED.into());
                };
                let gap = if hit.action == Action::Up { index.saturating_sub(1) } else { index + 2 };
                self.calendar_move(self.calendar.order.clone(), &id, gap)
            }
            _ => Act::Redraw,
        }
    }

    pub(super) fn calendar_press(&mut self, x: f32, y: f32) -> Option<Act> {
        if !self.calendar_mode() || self.dropdown_open() {
            return None;
        }
        if !self.calendar.body.contains(x, y) {
            return None;
        }
        let hit = self.calendar.at(x, y);
        // the heading is the page's own: only its painted New calendar acts there (the form's
        // button under it stays where the toolkit placed it, unseen, when New calendar stacks)
        if hit.is_none() && self.calendar_heading_area().is_some_and(|area| area.contains(x, y)) {
            return Some(Act::None);
        }
        let row =
            hit.map(|h| h.row).or_else(|| self.calendar.cards.iter().find(|(_, r)| r.contains(x, y)).map(|(i, _)| *i))?;
        self.kb = false;
        self.calendar.card_action = 0;
        if hit.is_some_and(|h| h.action == Action::Day) {
            self.calendar.day =
                self.rows.iter().filter(|r| r.kind == "calendar-day").position(|r| r.key == self.rows[row].key).unwrap_or(0);
            if let Some(i) = self.row_by_key(settings::page::CALENDAR, DAYS) {
                self.focus_in_place(self.control_id(i));
            }
        } else {
            self.focus_in_place(self.control_id(row));
        }
        self.calendar.pointer = Some((x, y));
        if hit.is_some_and(|h| h.action == Action::Grip) {
            if self.calendar.saving.is_none() {
                self.calendar.drag = Some(Drag { row, start: y, order: self.calendar.order.clone() });
            }
        } else {
            self.calendar.press.arm(hit);
        }
        Some(Act::Redraw)
    }

    pub(super) fn calendar_release(&mut self, x: f32, y: f32) -> Option<Act> {
        if let Some(drag) = self.calendar.drag.take() {
            let drop = self.calendar.gap(x, y).filter(|_| (drag.start - y).abs() >= 4.0);
            let Some((gap, _)) = drop else {
                return Some(Act::Redraw);
            };
            let Some(id) = self.rows.get(drag.row).and_then(|r| r.key.strip_prefix("calset:")).map(str::to_string) else {
                return Some(Act::Redraw);
            };
            return Some(self.calendar_move(drag.order, &id, gap));
        }
        self.calendar.press.armed()?;
        let hit = self.calendar.at(x, y);
        let hit = self.calendar.press.release(hit);
        Some(hit.map_or(Act::Redraw, |hit| self.calendar_activate(hit)))
    }

    pub(super) fn calendar_key(&mut self, key: &KeyName, mods: Mods, repeat: bool) -> Option<Act> {
        if !self.calendar_mode() || self.dropdown_open() || mods.ctrl || mods.shift {
            return None;
        }
        if *key == KeyName::Escape {
            if repeat { return Some(Act::None); }
            if self.calendar.cancel() {
                return Some(Act::Redraw);
            }
            if self.calendar.panel.is_some() {
                self.flush_deferred();
                if self.calendar_draft_dirty() { return Some(Act::ReplaceInline(InlineEditorTarget::CloseCalendar)); }
                return Some(self.calendar_cancel_editor());
            }
        }
        let row = self.form_row_index(self.form.focus_id()?)?;
        let setting = self.rows.get(row)?;
        if setting.kind == "calendar-card" {
            // the actions drawn on the card, in order (Up and Down are left out when not drawn)
            let mut actions = card_actions(setting, self.calendar.arrows_shown(&setting.key));
            let count = actions.clone().count();
            let action = match key {
                KeyName::Up if mods.alt => Action::Up,
                KeyName::Down if mods.alt => Action::Down,
                KeyName::Left | KeyName::Right if !mods.alt => {
                    let step = if *key == KeyName::Right { 1 } else { count - 1 };
                    self.calendar.card_action = (self.calendar.card_action + step) % count;
                    self.kb = true;
                    return Some(Act::Redraw);
                }
                KeyName::Enter if mods.alt => Action::Edit,
                KeyName::Delete => Action::Delete,
                KeyName::Space => Action::Visible,
                KeyName::Enter => actions.nth(self.calendar.card_action % count)?,
                _ => return None,
            };
            self.kb = true;
            return Some(if repeat { Act::Redraw } else { self.calendar_activate(Hit { row, action }) });
        }
        if setting.key == DAYS && !mods.alt {
            self.kb = true;
            return match key {
                KeyName::Left | KeyName::Right => {
                    self.calendar.day = (self.calendar.day + if *key == KeyName::Left { 6 } else { 1 }) % 7;
                    Some(Act::Redraw)
                }
                KeyName::Space | KeyName::Enter if !repeat => {
                    let row =
                        self.rows.iter().enumerate().filter(|(_, r)| r.kind == "calendar-day").nth(self.calendar.day)?.0;
                    Some(self.calendar_activate(Hit { action: Action::Day, row }))
                }
                _ => None,
            };
        }
        None
    }

    pub(super) fn calendar_controls(&self, row: &SettingRow) -> Option<RowControls> {
        (row.key == SAVE).then(|| RowControls::new().button(&row.text).pill("Cancel").pill_pressable(true))
    }

    pub(super) fn calendar_decorate(&mut self) {
        let Some(row) = self.rows.iter().position(|r| r.key == COLOR) else {
            return;
        };
        let custom = self.calendar.panel.as_ref().and_then(|p| p.draft["color"].as_str()).unwrap_or("");
        let colors = if calendar_palette_fits(self.form_width) { CAL_COLORS
            .iter()
            .map(|(hex, _)| swatch(hex, [128; 3]))
            .chain(std::iter::once(swatch(custom, [128; 3])))
            .collect() } else { Vec::new() };
        let id = self.control_id(row);
        self.form.show_as_swatches(id, colors);
        self.form.show_as_dropdown(id);
    }

    pub(super) fn calendar_pointer(&mut self, x: f32, y: f32) -> bool {
        if !self.calendar_mode() {
            return false;
        }
        let old = self.calendar.pointer.replace((x, y));
        let over = |(x, y)| {
            self.calendar.body.contains(x, y)
                && (self.calendar.at(x, y).is_some() || self.calendar.cards.iter().any(|(_, r)| r.contains(x, y)))
        };
        self.calendar.drag.is_some() || over((x, y)) || old.is_some_and(over)
    }

    pub(in crate::ui) fn calendar_cursor(&self, x: f32, y: f32) -> Option<Cursor> {
        if !self.calendar_mode() || self.dropdown_open() {
            return None;
        }
        if self.calendar.drag.is_some() {
            return Some(Cursor::Grabbing);
        }
        match self.calendar.at(x, y) {
            Some(hit) => Some(if hit.action == Action::Grip { Cursor::Grab } else { Cursor::Hand }),
            // the heading's blank parts: the arrow (not the hand of the form's unseen button)
            None if self.calendar.body.contains(x, y) && self.calendar_heading_area().is_some_and(|a| a.contains(x, y)) => Some(Cursor::Default),
            None => None,
        }
    }

    pub(in crate::ui) fn calendar_tip(&self, x: f32, y: f32) -> Option<Over<String>> {
        if !self.calendar_mode() || self.dropdown_open() || self.calendar.drag.is_some() {
            return None;
        }
        let hit = self.calendar.at(x, y)?;
        let anchor = self.calendar.hits.iter().find(|(h, _)| *h == hit)?.1;
        let text = if hit.action == Action::Day { self.rows.get(hit.row)?.label.clone() } else { hit.action.title().into() };
        Some(Over { key: format!("calendar-{}-{:?}", hit.row, hit.action), text, anchor })
    }

    pub(super) fn draw_calendar(&mut self, p: &mut Painter, pal: &Palette, m: &Metrics, glide: bool) {
        self.calendar.hits.clear();
        self.calendar.cards.clear();
        let body = self.form.body_rect();
        let col = self.form.column_rect();
        let card = super::card_fill(pal);
        self.calendar.body = body;
        let focus = if self.kb && !self.find_focus { self.form.focus_id() } else { None };
        let text = m.text;
        let small = m.text_small;
        let line_gap = calendar_line_gap(p, text, small);
        let clip = p.clip(body);
        if !self.calendar_mode() {
            p.restore(clip);
            return;
        }
        let count = self.calendar.order.len();
        let mut caldav_after_cards = None;
        for (i, row) in self.rows.iter().enumerate() {
            if row.key == "calendar.link.caldav" {
                // its card starts at its label when the label stands above the button
                let first = i - self.wrapped_for_row(row).map_or(0, |layout| layout.label_rows);
                caldav_after_cards = self.row_rect_of(first).zip(self.row_rect_of(i))
                    .map(|(top, own)| Rect::new(own.x, top.y, own.w, own.bottom() - top.y));
                continue;
            }
            if !matches!(row.kind.as_str(), "calendar-card" | "calendar-heading" | "calendar-days") {
                continue;
            }
            let Some(rect) = self.row_rect_of(i) else {
                continue;
            };
            let focused = focus == Some(self.control_id(i));
            let mut card_row = rect;
            let mut starts_group = false;
            if row.kind == "calendar-card" {
                starts_group = i == 0 || self.rows[i - 1].kind != "calendar-card";
                let first = i - self.rows[..i].iter().rev().take_while(|r| r.kind == "calendar-card").count();
                let count = self.rows[first..].iter().take_while(|r| r.kind == "calendar-card").count();
                // the section's one box (`registry`): the CalDAV row after the calendars is in
                // the same outline, a divider apart, not a box of its own
                let joined = self.caldav_after(first + count);
                let ends_group = self.rows.get(i + 1).is_none_or(|next| next.kind != "calendar-card");
                let top = rect.y + if starts_group { 2.0 } else { 0.0 };
                let bottom = rect.bottom() - if ends_group && !joined { 2.0 } else { 0.0 };
                card_row = Rect::new(col.x, top, col.w, (bottom - top).max(0.0));
                self.calendar.cards.push((i, card_row));
                if starts_group {
                    let last = self.row_rect_of(i + count - 1).unwrap_or(rect);
                    if last.bottom() > body.y && rect.y < body.bottom() {
                        if joined {
                            // the box's top and sides down to the CalDAV row, which the form's box ends
                            p.fill(Rect::new(col.x, rect.y - 2.0, col.w, 2.0 + (top - rect.y)), pal.page);
                            let open = p.clip(Rect::new(col.x, top, col.w, (last.bottom() - top).max(0.0)));
                            super::draw_card_box(p, Rect::new(col.x, top, col.w, last.bottom() - top + 2.0 * CARD_RADIUS), card, pal.line);
                            p.restore(open);
                            p.fill(Rect::new(col.x + 1.0, last.bottom() - 1.0, (col.w - 2.0).max(0.0), 1.0), pal.line);
                        } else {
                            p.fill(Rect::new(col.x, rect.y - 2.0, col.w, last.bottom() - rect.y + 4.0), pal.page);
                            let group = Rect::new(col.x, top, col.w, (last.bottom() - 2.0 - top).max(0.0));
                            super::draw_card_box(p, group, card, pal.line);
                        }
                    }
                }
            }
            // the heading reaches over its description's own rows when that wraps
            let reach = if row.kind == "calendar-heading" {
                self.wrapped_for_row(row).filter(|l| l.help_rows > 0)
                    .and_then(|l| self.row_rect_of(i + l.help_rows)).map_or(rect.bottom(), |last| last.bottom())
            } else { rect.bottom() };
            if reach <= body.y || rect.y >= body.bottom() {
                continue;
            }
            let pointer = self.calendar.pointer.filter(|&(x, y)| body.contains(x, y));
            let cy = rect.cy();
            match row.kind.as_str() {
                "calendar-heading" => {
                    p.fill(Rect::new(col.x, rect.y - 2.0, col.w, rect.h + 4.0), pal.page);
                    let wrapped_desc = self.wrapped_for(&row.key).is_some_and(|l| l.help_rows > 0);
                    let title = heading_title(row, count);
                    // the title, its count and New calendar measured together (`heading_layout`)
                    let layout = heading_layout(p, &title, &row.text, rect.y, col);
                    let button_rect = layout.button;
                    let hit = Hit { row: i, action: Action::New };
                    button::draw(
                        p,
                        pal,
                        button_rect,
                        &row.text,
                        button::Kind::Secondary,
                        button::Look {
                            pressed: self.calendar.press.is(&hit),
                            hovered: pointer.is_some_and(|(x, y)| button_rect.contains(x, y)),
                            ..Default::default()
                        },
                    );
                    if focused {
                        mdshared_ui::focus::draw_ring(p, pal, button_rect, 5.0);
                    }
                    // the pages' one heading, with its icon (`registry::paint_heading`)
                    let icon = self.spec().section_icon(row);
                    super::registry::paint_heading(p, pal, layout.title, icon, &title, pal.text, false);
                    let desc = self.section_desc(row);
                    // under the title and the button; on more lines in the rows after the
                    // heading's own when it does not fit there (`wrap_form_help`)
                    if wrapped_desc {
                        p.paragraph_wrapped(Face::Ui, 12.0, col.x, layout.desc_top, (col.w - 4.0).max(1.0), &desc, pal.muted, mdshared_ui::gfx::Wrap::Anywhere);
                    } else {
                        let line = p.paragraph_height(Face::Ui, 12.0, f32::INFINITY, &desc);
                        p.text(Face::Ui, 12.0, col.x, layout.desc_top + line / 2.0, &desc, pal.muted, col.w);
                    }
                    self.calendar.hits.push((hit, button_rect));
                }
                "calendar-days" => {
                    p.fill(Rect::new(rect.x + 1.0, rect.y + 1.0, (rect.w - 2.0).max(0.0), (rect.h - 2.0).max(0.0)), card);
                    let inner_x = rect.x + 14.0;
                    let inner_right = rect.right() - 14.0;
                    let inner_w = (inner_right - inner_x).max(0.0);
                    let w = ((inner_w - 24.0) / 7.0).clamp(12.0, 41.0);
                    let strip = w * 7.0 + 24.0;
                    let label = p.measure(Face::Semibold, text, &row.label);
                    let stacked = inner_w < label + strip + 12.0;
                    let x = if stacked { inner_x } else { inner_right - strip };
                    let label_y = if stacked { cy - 15.0 } else { cy - 7.0 };
                    p.text(
                        Face::Semibold,
                        text,
                        inner_x,
                        label_y,
                        &row.label,
                        pal.text,
                        if stacked { inner_w } else { (x - inner_x - 10.0).max(0.0) },
                    );
                    if let Some(note) = self.scope_help("workday:0", "") {
                        let note_x = if stacked { inner_x + label + 12.0 } else { inner_x };
                        let note_y = if stacked { label_y } else { cy + 9.0 };
                        let right = if stacked { inner_right } else { x - 10.0 };
                        p.text(Face::Ui, small, note_x, note_y, &note, pal.muted, (right - note_x).max(0.0));
                    }
                    let y = if stacked { cy + 7.0 } else { cy };
                    for (d, (index, day)) in
                        self.rows.iter().enumerate().filter(|(_, r)| r.kind == "calendar-day").enumerate()
                    {
                        let r = Rect::new(x + d as f32 * (w + 4.0), y - 10.0, w, 22.0);
                        let hit = Hit { row: index, action: Action::Day };
                        let hot = pointer.is_some_and(|(x, y)| r.contains(x, y));
                        p.frame(
                            r,
                            5.0,
                            if day.on {
                                pal.accent
                            } else if hot {
                                pal.hover
                            } else {
                                pal.field
                            },
                            if day.on { pal.accent } else { pal.line },
                        );
                        let name = &day.label[..if w < 26.0 { 1 } else { 3 }];
                        let label_x = r.cx() - p.measure(Face::Semibold, small, name) / 2.0;
                        p.text(
                            Face::Semibold,
                            small,
                            label_x,
                            r.cy(),
                            name,
                            if day.on { pal.on_accent } else { pal.text },
                            r.w,
                        );
                        if focused && self.calendar.day == d {
                            mdshared_ui::focus::draw_ring(p, pal, r, 4.0);
                        }
                        self.calendar.hits.push((hit, r));
                    }
                }
                _ => {
                    let grabbed = self.calendar.drag.as_ref().is_some_and(|drag| drag.row == i);
                    let hovered = pointer.is_some_and(|(x, y)| card_row.contains(x, y));
                    if !starts_group {
                        let px = p.px().max(1.0);
                        p.fill(Rect::new(card_row.x + 1.0, card_row.y - px, card_row.w - 2.0, px), pal.line);
                    }
                    if focused {
                        mdshared_ui::focus::draw_ring(p, pal, card_row.inset(3.0), 5.0);
                    } else if hovered && !grabbed {
                        p.rbox(card_row.inset(2.0), 5.0, pal.hover);
                    }
                    if grabbed && glide {
                        continue;
                    }
                    let grip = Rect::new(card_row.x + 4.0, cy - 12.0, 21.0, 24.0);
                    let dot = Rect::new(grip.right() + 3.0, cy - 11.0, 22.0, 22.0);
                    // the pages' one switch, where the form puts its own (14 px in)
                    let (sw, sh) = (super::registry::metrics::SWITCH_W, super::registry::metrics::SWITCH_H);
                    let switch = Rect::new(card_row.right() - mdshared_ui::settings::INLINE_ROW_PAD_X - sw, (cy - sh / 2.0).round(), sw, sh);
                    let rgb = swatch(&row.text, pal.accent);
                    p.icon(GRIP, 15.0, grip.cx(), cy, pal.muted);
                    p.rbox(Rect::new(dot.cx() - 7.0, cy - 7.0, 14.0, 14.0), 7.0, rgb);
                    toggle::draw_toggle(p, pal, switch, &Toggle::new(row.on), toggle::Look::default());
                    self.calendar.hits.extend(
                        [(Action::Grip, grip), (Action::Color, dot), (Action::Visible, switch)]
                            .into_iter()
                            .map(|(action, rect)| (Hit { row: i, action }, rect)),
                    );
                    let mut right = switch.x - 3.0;
                    self.calendar.arrows_hidden = card_row.w < 390.0;
                    // in a narrow card the actions take the card's second line, so its name keeps
                    // its first line whole
                    let name_x = dot.right() + 5.0;
                    let icon_w = if card_row.w < 310.0 { 19.0 } else { 24.0 };
                    let actions_w = icon_w * (if row.index == 0 { 4.0 } else { 2.0 } + if card_row.w >= 390.0 { 2.0 } else { 0.0 });
                    let below = (hovered || focused) && !grabbed && right - actions_w - name_x < CARD_NAME_MIN;
                    let action_cy = if below { cy + 12.0 } else { cy };
                    let name_right = right;
                    if (hovered || focused) && !grabbed {
                        let (up, down) = self.calendar.arrow_availability(&row.key);
                        for (action, icon, shown, enabled) in [
                            (Action::Delete, icons::DELETE, row.index == 0, true),
                            (Action::Default, icons::STAR, row.index == 0, true),
                            (Action::Reminders, icons::BELL, true, true),
                            (Action::Edit, icons::EDIT, true, true),
                            (Action::Down, icons::DOWN, card_row.w >= 390.0, down),
                            (Action::Up, icons::UP, card_row.w >= 390.0, up),
                        ] {
                            if !shown {
                                continue;
                            }
                            let w = icon_w;
                            let ih = if below { 20.0 } else { 24.0 };
                            let r = Rect::new(right - w, action_cy - ih / 2.0, w, ih);
                            if enabled && pointer.is_some_and(|(x, y)| r.contains(x, y)) {
                                p.rbox(r, 4.0, pal.on);
                            }
                            // a delete is red, as in every row's menu (Phase 3, M03)
                            let ink = if !enabled { pal.muted } else if action == Action::Delete { pal.danger } else { pal.text };
                            p.icon(icon, 13.0, r.cx(), r.cy(), ink);
                            if enabled {
                                self.calendar.hits.push((Hit { row: i, action }, r));
                            }
                            right = r.x;
                        }
                        if focused {
                            let mut actions = card_actions(row, self.calendar.arrows_shown(&row.key));
                            if let Some(selected) = actions.nth(self.calendar.card_action % actions.clone().count()) {
                                if let Some((_, r)) =
                                    self.calendar.hits.iter().find(|(hit, _)| hit.row == i && hit.action == selected)
                                {
                                    mdshared_ui::focus::draw_ring(p, pal, *r, 4.0);
                                }
                            }
                        }
                    }
                    let x = name_x;
                    // the name to the switch when the actions are on the second line; the state
                    // line up to the actions
                    let width = (if below { name_right } else { right } - x - 4.0).max(0.0);
                    let state_width = (right - x - 4.0).max(0.0);
                    let state = if row.index == 1 {
                        if row.on {
                            "Default"
                        } else {
                            "Default · Hidden"
                        }
                    } else if !row.on {
                        "Hidden"
                    } else {
                        ""
                    };
                    let ink = if row.on && !grabbed { pal.text } else { pal.muted };
                    p.text(Face::Semibold, text, x, if state.is_empty() && !below { cy } else { cy - line_gap * 0.5 }, &row.label, ink, width);
                    if !state.is_empty() {
                        p.text(Face::Ui, small, x, cy + line_gap * 0.5, state, pal.muted, if below { state_width } else { width });
                    }
                }
            }
        }
        if let Some(rect) = caldav_after_cards.filter(|r| r.bottom() > body.y && r.y < body.bottom())
            .filter(|_| !self.rows.iter().enumerate().any(|(i, r)| r.kind == "calendar-card" && self.caldav_after(i + 1)))
        {
            let caldav_card = Rect::new(col.x, rect.y + 1.0, col.w, rect.h);
            super::draw_card_top_edge(p, pal, caldav_card, card);
        }
        if let (Some(drag), Some((x, y))) = (self.calendar.drag.as_ref(), self.calendar.pointer) {
            if (y - drag.start).abs() >= 4.0 {
                if let Some((_, rect)) = self.calendar.cards.iter().find(|(i, _)| *i == drag.row) {
                    if glide {
                        let lift = Rect::new(rect.x + 3.0, y - rect.h / 2.0, (rect.w - 6.0).max(0.0), rect.h);
                        super::draw_card_box(p, lift, card, pal.accent);
                        let row = &self.rows[drag.row];
                        p.rbox(Rect::new(lift.x + 11.0, lift.cy() - 6.0, 12.0, 12.0), 6.0, swatch(&row.text, pal.accent));
                        p.text(
                            Face::Semibold,
                            text,
                            lift.x + 33.0,
                            lift.cy(),
                            &row.label,
                            pal.text,
                            (lift.w - 44.0).max(0.0),
                        );
                    }
                    if let Some((gap, line)) = self.calendar.gap(x, y) {
                        if self
                            .calendar
                            .cards
                            .iter()
                            .position(|(i, _)| *i == drag.row)
                            .is_some_and(|from| gap != from && gap != from + 1)
                        {
                            p.fill(Rect::new(col.x, line - 1.0, col.w, 2.0), pal.accent);
                        }
                    }
                }
            }
        }
        p.restore(clip);
    }
}

fn swatch(hex: &str, fallback: Rgb) -> Rgb {
    crate::calendar::hex_color(hex).map_or(fallback, |c| [c.red(), c.green(), c.blue()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{jmap::Client, settings::CacheScope};
    use std::sync::Mutex;

    fn fixture() -> Vec<Value> {
        vec![
            json!({"id":"a", "name":"Personal", "color":"#3b82f6", "isDefault":true,
                "defaultAlertsWithTime":{"keep":alert("-PT15M"), "custom":{"action":"email", "trigger":{"@type":"AbsoluteTrigger","when":"2026-12-14T11:00:00Z"}}},
                "defaultAlertsWithoutTime":{"day":alert("PT9H")}}),
            json!({"id":"b", "name":"Work", "color":"#22c55e"}),
            json!({"id":"c", "name":"Weekend", "color":"#123456", "isVisible":false, "sortOrder":5}),
        ]
    }

    fn page() -> Page {
        let mut page = Page::new(false, settings::Account::default());
        page.srv = Some(server::Shared::default());
        page.srv.as_ref().unwrap().lock().unwrap().calendars = server::sorted_calendars(&fixture());
        assert!(page.open_id("calendar"));
        page.server_ready = true;
        page.load();
        page
    }

    fn draw(page: &mut Page, width: u32) {
        let mut bmp = mdshared_text::Bitmap::new(width, 950);
        let mut gfx = crate::ui::settings_page::test_gfx();
        page.draw_page(
            &mut Painter::new(&mut bmp, &mut gfx, 1.0),
            &mdshared_ui::theme::LIGHT,
            Rect::new(0.0, 0.0, width as f32, 950.0),
            &Metrics::DEFAULT,
            false,
            &mut Animator::default(),
        );
    }

    fn control(page: &Page, key: &str) -> u32 {
        page.control_id(page.row_by_key("calendar", key).unwrap())
    }

    fn fake(live: Vec<Value>, refusal: bool) -> (Client, Arc<Mutex<Vec<Value>>>) {
        let writes = Arc::new(Mutex::new(Vec::new()));
        let out = writes.clone();
        let client =
            Client::fake("https://calendar-settings.example.test", "personal", &[crate::calendar::CAL], move |calls| {
                let (method, args, tag) = (calls[0][0].as_str().unwrap(), &calls[0][1], &calls[0][2]);
                assert_eq!(args["accountId"], "personal");
                Ok(vec![match method {
                    "Calendar/get" => json!([method, {"list":live, "state":"current"}, tag]),
                    "Calendar/set" => {
                        out.lock().unwrap().push(args.clone());
                        if refusal {
                            json!([method, {"notUpdated":{"a":{"type":"forbidden"}}}, tag])
                        } else {
                            json!([method, {"updated":{}}, tag])
                        }
                    }
                    _ => panic!("unexpected {method}"),
                }])
            });
        (client, writes)
    }

    #[test]
    fn r3_1_calendar_drafts_survive_same_account_settings_reopen() {
        for (editor, id, key, value, property) in [
            (Editor::New, "", NAME, FormValue::Text("Calendar draft R3".into()), "name"),
            (Editor::Edit, "a", "server.cal.rename:a", FormValue::Text("Family draft".into()), "name"),
            (Editor::Color, "a", COLOR, FormValue::Choice(2), "color"),
        ] {
            let mut original = page();
            original.login = Some("first-account".into());
            assert_eq!(original.calendar_open(editor, id), Act::Redraw);
            original.calendar_apply(key, &value);
            let changed = original.calendar.panel.as_ref().unwrap().draft[property].clone();
            assert!(original.calendar_draft_dirty());
            let mut restored = page();
            restored.login = original.login.clone();
            restored.adopt_unsaved(original.take_unsaved());
            let panel = restored.calendar.panel.as_ref().expect("inline draft survived Mail → Settings");
            assert_eq!((panel.editor, panel.id.as_str(), &panel.draft[property]), (editor, id, &changed));
            assert!(restored.has_unsaved());
            restored.begin_save();
            assert!(matches!(restored.save_next_draft(), Some(Act::CalendarSave(..))));
            restored.end_save();
            let mut other = page();
            other.login = Some("second-account".into());
            other.adopt_unsaved(restored.take_unsaved());
            assert!(other.calendar.panel.is_none());
        }
    }

    #[test]
    fn r3_3_escape_repeat_after_confirmation_keeps_the_calendar_draft() {
        let mut page = page();
        page.calendar_open(Editor::New, "");
        page.calendar_apply(NAME, &FormValue::Text("Calendar draft R3".into()));
        assert!(matches!(page.calendar_open(Editor::Edit, "a"), Act::ReplaceInline(_)));
        // The window's save dialog consumed the first Escape. Deliver the held key's next event.
        page.key_with_repeat(&KeyName::Escape, Mods::default(), None, true);
        assert_eq!(page.calendar.panel.as_ref().unwrap().draft["name"], "Calendar draft R3");
        page.key_with_repeat(&KeyName::Escape, Mods::default(), None, false);
        assert!(page.calendar_draft_dirty(), "a fresh Escape needs an explicit decision too");
    }

    #[test]
    fn r3_6_a_clean_calendar_editor_is_replaced_without_a_prompt() {
        let mut page = page();
        assert_eq!(page.calendar_open(Editor::New, ""), Act::Redraw);
        assert_eq!(page.calendar_open(Editor::Edit, "a"), Act::Redraw);
        let editor = page.calendar.panel.as_ref().unwrap();
        assert_eq!((editor.editor, editor.id.as_str()), (Editor::Edit, "a"));
    }

    #[test]
    fn pr70_2_repeat_new_calendar_refocuses_the_existing_editor() {
        let mut page = page();
        assert_eq!(page.calendar_open(Editor::New, ""), Act::Redraw);
        page.calendar_apply(NAME, &FormValue::Text("Personal calendar".into()));
        page.calendar.focus = None;
        assert_eq!(page.calendar_open(Editor::New, ""), Act::Redraw);
        assert_eq!(page.calendar.focus.as_deref(), Some(NAME));
        assert_eq!(page.calendar.panel.as_ref().unwrap().draft["name"], "Personal calendar");
        assert_eq!(page.calendar_open(Editor::Edit, "a"), Act::ReplaceInline(InlineEditorTarget::Calendar(Editor::Edit, "a".into())));
        assert_eq!(page.calendar.panel.as_ref().unwrap().draft["name"], "Personal calendar");
    }

    #[test]
    fn calendar_inventory_and_availability_are_built_in_mockup_order() {
        let _prefs = CacheScope::new();
        let mut page = page();
        let keys: Vec<_> = page.rows.iter().map(|r| r.key.as_str()).collect();
        assert!(keys.iter().position(|&k| k == HEADING) < keys.iter().position(|&k| k == "calendarViewMode"));
        assert_eq!(
            page.rows
                .iter()
                .filter(|r| r.kind == "calendar-card")
                .map(|r| (r.key.as_str(), r.on, r.index))
                .collect::<Vec<_>>(),
            [("calset:a", true, 1), ("calset:b", true, 0), ("calset:c", false, 0)]
        );
        for key in [
            "defaultEventLength",
            "calendarDayStartHour",
            "calendarLimitHours",
            "calendarDayEndHour",
            "showWeekNumbers",
            "showTimeInMonthView",
            "calendarTintedEvents",
            "calendarFreeScroll",
            "calendarHoverPreview",
            "calendarMonthTimedEvents",
            "calendarHideNonWorkingDays",
            "calendarInvitationParsingEnabled",
            "showBirthdayCalendar",
            "enableCalendarTasks",
            "showTasksOnCalendar",
            "calendar.link.first",
            "calendar.link.caldav",
            "calendar.link.notifications",
        ] {
            assert!(keys.contains(&key), "{key}");
        }
        // Delete is the shared dialog's: the row's press only names the key, the page keeps its rows
        let rows = page.rows.len();
        assert_eq!(page.calendar_action("server.cal.delete:b", None), Some(Act::Button("server.cal.delete:b".into())));
        assert_eq!(page.rows.len(), rows);
        assert!(page.calendar.panel.is_none(), "no inline question");
        assert!(page.delete_question("server.cal.delete:a", false).is_none(), "the default calendar is not deleted");
        let q = page.delete_question("server.cal.delete:b", false).unwrap().unwrap();
        assert_eq!(q.body, "This also deletes all events in the calendar.");
        page.server_ready = false;
        page.load();
        assert_eq!(page.calendar_open(Editor::New, ""), Act::Say(SERVER_WAIT.into()));
        page.srv.as_ref().unwrap().lock().unwrap().error = "calendar temporarily unavailable".into();
        page.load();
        assert!(page.rows.iter().any(|r| r.key == "server.rule.reload"));
        assert_eq!(page.calendar_open(Editor::New, ""), Act::Say(SERVER_FAILED.into()));
        page.srv = None;
        page.load();
        assert!(page.rows.iter().any(|r| r.desc.starts_with("Sign in to an account")));
        assert!(!page.rows.iter().any(|r| r.key == HEADING));
    }

    #[test]
    fn working_days_follow_week_start_and_keep_the_existing_pref() {
        let _prefs = CacheScope::new();
        Settings::put("firstDayOfWeek", Some(json!(6)));
        let mut page = page();
        draw(&mut page, 540);
        assert!(page.form.focus_row(control(&page, DAYS)));
        draw(&mut page, 540);
        let days: Vec<_> = page
            .calendar
            .hits
            .iter()
            .filter(|(h, _)| h.action == Action::Day)
            .map(|(h, r)| (page.rows[h.row].key.clone(), *r))
            .collect();
        assert_eq!(
            days.iter().map(|(key, _)| key.as_str()).collect::<Vec<_>>(),
            ["workday:6", "workday:0", "workday:1", "workday:2", "workday:3", "workday:4", "workday:5"]
        );
        assert!(days.windows(2).all(|pair| pair[0].1.y == pair[1].1.y && pair[0].1.right() <= pair[1].1.x));
        let sat = days[0].1;
        page.press(sat.cx(), sat.cy(), Mods::default(), 1);
        assert_eq!(page.release(sat.cx(), sat.cy()), Act::Applied("workday:6".into()));
        assert_eq!(Settings::load().working_days(), vec![1, 2, 3, 4, 5, 6]);
        assert_eq!(page.key(&KeyName::Right, Mods::default(), None), Act::Redraw);
        assert_eq!(page.key(&KeyName::Space, Mods::default(), None), Act::Applied("workday:0".into()));
        assert_eq!(Settings::load().working_days(), (0..7).collect::<Vec<_>>());
    }

    #[test]
    fn calendar_uses_the_shared_account_header_and_form_spacing() {
        let _prefs = CacheScope::new();
        let mut page = page();
        page.account.email = "robin@example.test".into();
        page.managed_accounts = (0..2).map(|i| row_of("account-card", format!("accounts.remove.{i}"), "", "", "")).collect();
        page.load();
        draw(&mut page, 900);
        let chooser = page.header_account_anchor().unwrap();
        let body = page.form.body_rect();
        assert!(chooser.bottom() < body.y);
        assert!(page.wheel(body.cx(), body.cy(), 600.0));
        draw(&mut page, 900);
        assert_eq!(page.header_account_anchor(), Some(chooser));
        assert_eq!(page.press(chooser.cx(), chooser.cy(), Mods::default(), 1), Act::Redraw);
        assert_eq!(page.release(chooser.cx(), chooser.cy()), Act::Button("settings.account".into()));
        assert!(!page.rows.iter().any(|r| r.key == "settings.account"));
        assert!(page.form.column_rect().right() <= body.right() - SCROLLBAR_LANE);
        assert_eq!(page.form.rows().iter().filter(|r| matches!(r, Row::Header(label) if label == FORM_TAIL)).count(), 1);
        assert_eq!(page.calendar_open(Editor::Reminders, "a"), Act::Redraw);
        assert!(page
            .rows
            .iter()
            .any(|r| r.label == "Default reminders for Personal" && r.desc.starts_with("For robin@example.test")));
    }

    #[test]
    fn editors_send_the_existing_create_and_calendar_update_shapes() {
        let _prefs = CacheScope::new();
        let mut page = page();
        assert_eq!(page.calendar_open(Editor::New, ""), Act::Redraw);
        assert_eq!(page.calendar_save(), Act::Redraw);
        assert_eq!(page.calendar.error, "Enter a calendar name.");
        page.apply(control(&page, NAME), FormValue::Text(" Travel ".into()));
        page.apply(control(&page, COLOR), FormValue::Choice(CAL_COLORS.len()));
        page.apply(control(&page, HEX), FormValue::Text("not a colour".into()));
        assert_eq!(page.calendar_save(), Act::Redraw);
        assert_eq!(page.calendar.error, "Enter a colour like #8b5cf6.");
        page.apply(control(&page, HEX), FormValue::Text("#C0FFEE".into()));
        let Act::CalendarSave(key, data) = page.calendar_save() else {
            panic!("create");
        };
        let (client, sent) = fake(fixture(), false);
        write(&key, data)(&client, page.srv.as_ref().unwrap()).unwrap();
        assert_eq!(sent.lock().unwrap()[0]["create"]["n"], json!({"name":"Travel","color":"#C0FFEE","isVisible":true}));
        let token = page.calendar_save_token().unwrap();
        page.calendar_save_finished(&token, &Ok(()));
        page.calendar_open(Editor::Edit, "c");
        page.apply(control(&page, "server.cal.rename:c"), FormValue::Text(" Travel plans ".into()));
        page.apply(control(&page, VISIBLE), FormValue::Bool(true));
        let Act::CalendarSave(key, data) = page.calendar_save() else {
            panic!("edit");
        };
        write(&key, data)(&client, page.srv.as_ref().unwrap()).unwrap();
        assert_eq!(sent.lock().unwrap()[1]["update"]["c"], json!({"name":"Travel plans","isVisible":true}));
    }

    #[test]
    fn advanced_switch_hides_rows_and_search_reveals_actions_and_settings() {
        let _prefs = CacheScope::new();
        Settings::put(settings::SHOW_ADVANCED_KEY, Some(json!(false)));
        let mut page = page();
        assert!(!page.rows.iter().any(advanced));
        for (query, key) in [
            ("event hover preview", "calendarHoverPreview"),
            ("caldav", "calendar.link.caldav"),
            ("default reminders", "calendar.reminders:a"),
            ("reorder calendars", "calendar.reorder:a"),
        ] {
            page.search(query);
            assert!(page.open_id("calendar"), "{query}");
            assert!(page.row_by_key("calendar", key).is_some(), "{query}: {key}");
        }
        page.server_ready = false;
        assert_eq!(page.calendar_action("calendar.reminders:a", None), Some(Act::Say(SERVER_WAIT.into())));
        page.server_ready = true;
        assert_eq!(page.calendar_action("calendar.reminders:a", None), Some(Act::Redraw));
        assert!(page.query.is_empty() && !page.rows.iter().any(advanced));
        assert!(page.row_by_key("calendar", "calendar.add-alert:0").is_some());
    }

    #[test]
    fn reminder_edit_preserves_existing_alerts_and_writes_only_the_changed_map() {
        let _prefs = CacheScope::new();
        let mut page = page();
        assert_eq!(page.calendar_open(Editor::Reminders, "a"), Act::Redraw);
        assert_eq!(page.calendar_save(), Act::Redraw);
        assert!(page.calendar.panel.is_none());
        page.calendar_open(Editor::Reminders, "a");
        page.calendar_action("calendar.add-alert:0", None);
        page.apply(control(&page, "calendar.alert:0:keep"), FormValue::Choice(1));
        let Act::CalendarSave(key, data) = page.calendar_save() else {
            panic!("timed write");
        };
        let (client, sent) = fake(fixture(), false);
        write(&key, data.clone())(&client, page.srv.as_ref().unwrap()).unwrap();
        let sent = sent.lock().unwrap();
        let patch = &sent[0]["update"]["a"];
        assert_eq!(sent[0]["ifInState"], "current");
        assert!(patch.get(ALERTS[1]).is_none());
        assert_eq!(patch[ALERTS[0]]["custom"], fixture()[0][ALERTS[0]]["custom"]);
        assert!(patch[ALERTS[0]].get("keep").is_none());
        let offsets: Vec<_> =
            patch[ALERTS[0]].as_object().unwrap().values().filter_map(|a| a["trigger"]["offset"].as_str()).collect();
        assert_eq!(offsets.len(), 2);
        assert!(offsets.contains(&"-PT5M") && offsets.contains(&"-PT15M"));
        let token = page.calendar_save_token().unwrap();
        page.calendar_save_finished(&token, &Err("Forbidden".into()));
        assert_eq!(page.calendar.error, "Forbidden");
        assert!(page.calendar.panel.is_some());
        page.calendar_cancel_editor();
        page.calendar_open(Editor::Reminders, "a");
        page.apply(control(&page, "calendar.alert:1:day"), FormValue::Choice(4));
        let Act::CalendarSave(key, cleared) = page.calendar_save() else {
            panic!("all-day write");
        };
        assert_eq!(cleared["patch"], json!({"defaultAlertsWithoutTime":null}));
        let mut live = fixture();
        live[0][ALERTS[1]] = json!({"new": alert("-P1D")});
        let (client, sent) = fake(live, false);
        assert_eq!(write(&key, cleared)(&client, page.srv.as_ref().unwrap()), Err(CHANGED.into()));
        assert!(sent.lock().unwrap().is_empty());
        assert_eq!(crate::reminders::offset_ms(ALL_DAY[0].1), Some(9 * 60 * 60 * 1000));
        assert_eq!(crate::reminders::offset_ms(ALL_DAY[1].1), Some(-15 * 60 * 60 * 1000));
    }

    #[test]
    fn calendar_row_arrows_follow_each_cards_position() {
        let _prefs = CacheScope::new();
        let mut page = page();
        draw(&mut page, 900);

        let arrow = |page: &Page, key: &str, action| {
            page.calendar
                .hits
                .iter()
                .find(|(hit, _)| page.rows[hit.row].key == key && hit.action == action)
                .map(|(_, rect)| *rect)
        };
        for (key, up, down) in [("calset:a", false, true), ("calset:b", true, true), ("calset:c", true, false)] {
            let row = page.row_by_key("calendar", key).unwrap();
            let rect = page.row_rect_of(row).unwrap();
            page.pointer_move(rect.cx(), rect.cy());
            draw(&mut page, 900);
            assert_eq!(arrow(&page, key, Action::Up).is_some(), up, "Up on {key}");
            assert_eq!(arrow(&page, key, Action::Down).is_some(), down, "Down on {key}");
        }

        assert!(page.form.focus_row(control(&page, "calset:a")));
        page.key(&KeyName::Left, Mods::default(), None); // Edit wraps to Down.
        page.key(&KeyName::Left, Mods::default(), None); // The unavailable Up is skipped.
        assert_eq!(
            page.key(&KeyName::Enter, Mods::default(), None),
            Act::Server("server.cal.visible:a".into(), json!(false))
        );

        let rect = page.row_rect_of(page.row_by_key("calendar", "calset:b").unwrap()).unwrap();
        page.pointer_move(rect.cx(), rect.cy());
        draw(&mut page, 900);
        let up = arrow(&page, "calset:b", Action::Up).unwrap();
        page.press(up.cx(), up.cy(), Mods::default(), 1);
        let Act::CalendarSave(key, data) = page.release(up.cx(), up.cy()) else {
            panic!("second-row Up must save a reorder");
        };
        assert_eq!(key, "server.cal.order");
        assert_eq!(data["id"], "b");
        assert_eq!(data["gap"], 0);
    }

    #[test]
    fn calendar_plain_arrows_move_focus_and_alt_arrows_reorder() {
        let _prefs = CacheScope::new();
        let mut page = page();
        draw(&mut page, 900);
        let middle = control(&page, "calset:b");
        assert!(page.form.focus_row(middle));
        for (key, next) in [(KeyName::Up, "calset:a"), (KeyName::Down, "calset:c")] {
            assert_eq!(page.key(&key, Mods::default(), None), Act::Redraw, "plain {key:?}");
            assert_eq!(page.form.focus_id(), Some(control(&page, next)));
            assert!(page.calendar_save_token().is_none());
            assert!(page.form.focus_row(middle));
        }
        let alt = Mods { alt: true, ..Mods::default() };
        for (key, gap) in [(KeyName::Up, 0), (KeyName::Down, 3)] {
            let Act::CalendarSave(method, data) = page.key(&key, alt, None) else {
                panic!("Alt+{key:?} must save a reorder");
            };
            assert_eq!(method, "server.cal.order");
            assert_eq!(data["id"], "b");
            assert_eq!(data["gap"], gap);
            assert_eq!(page.form.focus_id(), Some(middle));
            let token = page.calendar_save_token().unwrap();
            page.calendar_save_finished(&token, &Ok(()));
        }
    }

    #[test]
    fn drag_and_keyboard_reorder_and_refusals_leave_cache_authoritative() {
        let _prefs = CacheScope::new();
        let mut page = page();
        draw(&mut page, 900);
        let grip = page
            .calendar
            .hits
            .iter()
            .find(|(h, _)| h.action == Action::Grip && page.rows[h.row].key == "calset:c")
            .unwrap()
            .1;
        let first = page.calendar.cards[0].1;
        let x = grip.cx();
        page.press(x, grip.cy(), Mods::default(), 1);
        assert_eq!(page.release(x + 35.0, grip.cy()), Act::Redraw, "horizontal movement alone");
        page.press(x, grip.cy(), Mods::default(), 1);
        page.pointer_move(x, first.y + 3.0);
        let Act::CalendarSave(key, data) = page.release(x, first.y + 3.0) else {
            panic!("drag save");
        };
        assert_eq!(data["gap"], 0);
        let (client, sent) = fake(fixture(), false);
        write(&key, data.clone())(&client, page.srv.as_ref().unwrap()).unwrap();
        assert_eq!(
            sent.lock().unwrap()[0]["update"],
            json!({"a":{"sortOrder":1}, "b":{"sortOrder":2}, "c":{"sortOrder":0}})
        );
        assert_eq!(page.calendar_order().unwrap(), order_of(&fixture()), "UI waits for the server");
        let token = page.calendar_save_token().unwrap();
        page.calendar_save_finished(&token, &Ok(()));
        let mut reordered = fixture();
        for (cal, order) in reordered.iter_mut().zip([1, 2, 0]) {
            cal["sortOrder"] = json!(order);
        }
        page.srv.as_ref().unwrap().lock().unwrap().calendars = server::sorted_calendars(&reordered);
        page.load();
        draw(&mut page, 900);
        assert!(page.form.focus_row(control(&page, "calset:c")));
        let Act::CalendarSave(key, keyboard) = page.key(&KeyName::Down, Mods { alt: true, ..Mods::default() }, None) else {
            panic!("keyboard save");
        };
        let (client, sent) = fake(reordered.clone(), true);
        assert!(write(&key, keyboard.clone())(&client, page.srv.as_ref().unwrap()).is_err());
        assert_eq!(sent.lock().unwrap()[0]["update"], json!({"c":{"sortOrder":1},"a":{"sortOrder":0}}));
        assert_eq!(page.calendar_order().unwrap(), order_of(&reordered));
        let (client, sent) = fake(fixture(), false);
        assert_eq!(write(&key, keyboard)(&client, page.srv.as_ref().unwrap()), Err(CHANGED.into()));
        assert!(sent.lock().unwrap().is_empty());

        let mut spaced = fixture();
        for (cal, rank) in spaced.iter_mut().zip([10, 20, 30]) {
            cal["sortOrder"] = json!(rank);
        }
        let before = order_of(&spaced);
        let ids = moved(&before, "c", 0).unwrap();
        assert_eq!(reorder_patch(&spaced, &before, "c", &ids), Ok(json!({"c":{"sortOrder":4}})));
    }
}

impl Page {
    /// Whether the CalDAV row (or the label standing above it) is row `i`: what follows the
    /// calendars directly, in their box.
    fn caldav_after(&self, i: usize) -> bool {
        self.rows[i.min(self.rows.len())..].iter().find(|r| !r.kind.starts_with("wrapped-"))
            .is_some_and(|r| r.key == "calendar.link.caldav")
            && self.rows.get(i).is_some_and(|r| r.key == "calendar.link.caldav" || r.kind == "wrapped-label")
    }
}

/// The calendar heading's title: "Your calendars" and how many.
pub(super) fn heading_title(row: &SettingRow, count: usize) -> String {
    if count == 0 { row.label.clone() } else { format!("{}  {count}", row.label) }
}

/// Where the calendar heading's parts go in column `col` from `top`: its title (the rect
/// `registry::paint_heading` takes), its New calendar button, and where its description starts.
pub(super) struct HeadingLayout {
    pub title: Rect,
    pub button: Rect,
    pub desc_top: f32,
}

/// The title with its count, and the button, measured together: on one line while the title
/// fits beside the button; else the title (wrapped in the column) and the button under it. The
/// description starts 4 px under both.
pub(super) fn heading_layout(p: &mut Painter, title: &str, button_text: &str, top: f32, col: Rect) -> HeadingLayout {
    use super::registry::{self, metrics};
    let bh = metrics::INLINE_BUTTON_H;
    let bw = (p.measure(Face::Ui, Metrics::DEFAULT.text, button_text) + 23.0).ceil().min(col.w);
    let beside = (col.w - bw - 10.0).max(0.0);
    let (one, _) = registry::heading_layout(p, title, beside, false);
    if beside > registry::TITLE_INSET && one <= metrics::HEADING_LINE + 0.5 {
        let line = bh.max(metrics::HEADING_LINE);
        let cy = top + 1.0 + line / 2.0;
        return HeadingLayout {
            title: Rect::new(col.x, cy - metrics::HEADING_LINE / 2.0, beside, metrics::HEADING_LINE),
            button: Rect::new(col.right() - bw, (cy - bh / 2.0).round(), bw, bh),
            desc_top: top + 1.0 + line + 4.0,
        };
    }
    let (h, _) = registry::heading_layout(p, title, col.w, false);
    let title = Rect::new(col.x, top + 2.0, col.w, metrics::HEADING_LINE);
    let button = Rect::new(col.x, (top + 2.0 + h + 6.0).round(), bw, bh);
    HeadingLayout { title, button, desc_top: button.bottom() + 4.0 }
}

impl Page {
    /// How many rows after its own the calendar heading `row` needs in a column `width` wide:
    /// its title and button (one line, or the title and the button under it), then its
    /// description (`heading_layout`), beyond its own row.
    pub(super) fn calendar_heading_rows(&self, p: &mut Painter, row: &SettingRow, width: f32) -> usize {
        let col = Rect::new(0.0, 0.0, width, 0.0);
        let layout = heading_layout(p, &heading_title(row, self.calendar.order.len()), &row.text, 0.0, col);
        let desc = self.section_desc(row);
        let fits = p.measure(Face::Ui, 12.0, &desc).ceil() <= (width - 4.0).max(1.0);
        let desc_h = if desc.is_empty() { 0.0 } else if fits { p.paragraph_height(Face::Ui, 12.0, f32::INFINITY, &desc) }
            else { p.paragraph_height_wrapped(Face::Ui, 12.0, (width - 4.0).max(1.0), &desc, mdshared_ui::gfx::Wrap::Anywhere) };
        let need = layout.desc_top + desc_h + 4.0 - super::rd::CONTROL_ROW;
        if need <= 0.0 { 0 } else { (need / 38.0).ceil() as usize }
    }
}

/// The least room a calendar's name keeps on its card's line beside its actions.
const CARD_NAME_MIN: f32 = 90.0;

#[cfg(test)]
impl Page {
    /// The action buttons drawn on calendar card `i` (its hover or focus actions).
    pub(super) fn calendar_action_rects(&self, i: usize) -> Vec<Rect> {
        self.calendar.hits.iter().filter(|(h, _)| h.row == i && !matches!(h.action, Action::Grip | Action::Color | Action::Visible | Action::Day | Action::New))
            .map(|(_, r)| *r).collect()
    }
}

impl Page {
    /// Where the calendar heading is drawn: its own row and the rows its title, button and
    /// description take after it (`calendar_heading_rows`).
    pub(super) fn calendar_heading_area(&self) -> Option<Rect> {
        let i = self.rows.iter().position(|r| r.kind == "calendar-heading")?;
        let first = self.row_rect_of(i)?;
        let rows = self.wrapped_for_row(&self.rows[i]).map_or(0, |l| l.help_rows);
        let last = self.row_rect_of(i + rows).unwrap_or(first);
        Some(Rect::new(first.x, first.y, first.w, last.bottom() - first.y))
    }
}

#[cfg(test)]
impl Page {
    /// Where New calendar was painted (and is pressed).
    pub(super) fn calendar_new_rect(&self) -> Option<Rect> {
        self.calendar.hits.iter().find(|(h, _)| h.action == Action::New).map(|(_, r)| *r)
    }
}

#[cfg(test)]
impl Page {
    /// The keyboard's current action on calendar card `i`, and whether it is drawn there.
    pub(super) fn calendar_focused_action_drawn(&self, i: usize) -> (String, bool) {
        let row = &self.rows[i];
        let mut actions = card_actions(row, self.calendar.arrows_shown(&row.key));
        let count = actions.clone().count();
        let Some(action) = actions.nth(self.calendar.card_action % count.max(1)) else { return (String::new(), false) };
        (format!("{action:?}"), self.calendar.hits.iter().any(|(h, _)| h.row == i && h.action == action))
    }

    /// How many actions the keyboard steps through on calendar card `i`.
    pub(super) fn calendar_keyboard_actions(&self, i: usize) -> usize {
        card_actions(&self.rows[i], self.calendar.arrows_shown(&self.rows[i].key)).count()
    }
}

#[cfg(test)]
impl Page {
    /// Whether the editor for a new calendar is open.
    pub(super) fn calendar_new_editor_open(&self) -> bool {
        self.calendar.panel.as_ref().is_some_and(|panel| panel.editor == Editor::New)
    }
}
