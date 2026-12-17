//! Calendar settings. Local preferences still use the Settings form and its usual commit path.

use super::*;
use crate::server_settings::{self as server, CAL_COLORS};
use crate::ui::{icons, press::Press};
use mdshared_ui::{cursor::Cursor, gfx::Rgb, tooltip::Over};
use serde_json::Map;
use std::sync::Arc;

/// The calendars' section heading ("Your calendars  ·  N"), keyed as its storage note's section.
const HEADING: &str = "calendar.your-calendars";
/// New calendar: the first row of the calendars' box, a form row (Phase 3, M02).
pub(super) const NEW: &str = "calendar.new";
/// A calendar's ⋯ menu press (the window opens it under [`Page::calendar_more_anchor`]).
pub(in crate::ui) const MORE: &str = "calendar.more:";
const DAYS: &str = "calendar.working-days";
pub(super) const SAVE: &str = "calendar.save";
/// The editor's Cancel: its footer's Cancel (`footer`), asking first when the editor changed.
pub(super) const CANCEL: &str = "calendar.cancel";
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
    More,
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
            Self::Edit => "Edit calendar (Enter)",
            Self::More => "Reminders, colour, default, order or delete (Shift+F10)",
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

    /// Whether the calendar of card `key` can move up, and down.
    fn arrow_availability(&self, key: &str) -> (bool, bool) {
        let position = self.position(key);
        (position.is_some_and(|index| index > 0), position.is_some_and(|index| index + 1 < self.order.len()))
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
                // the pages' one heading (with its icon), then New calendar as the box's first
                // row, a form row as every list page's New (Phase 3, M02), its editor under it
                row.key = HEADING.into();
                if !calendars.is_empty() { row.label = format!("{}  \u{b7}  {}", row.label, calendars.len()); }
                out.push(row);
                out.push(button(NEW, "Create a calendar", "", Action::New.title()));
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
        // the form ends with Cancel then its Save, in one row (`footer`)
        out.push(super::footer::cancel_row(CANCEL));
    }
}

/// A calendar card's buttons, as Left and Right step through them: its Edit, then its ⋯ menu
/// (Phase 3, M03: the rest are in the menu).
const CARD_BUTTONS: [Action; 2] = [Action::Edit, Action::More];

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
        self.return_to_search(None);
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
            self.calendar.focus = Some(if panel.id.is_empty() { NEW.into() } else { format!("calset:{}", panel.id) });
            self.calendar.error.clear();
            self.return_to_search(None);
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

    pub(super) fn calendar_action(&mut self, key: &str) -> Option<Act> {
        if self.tab_id() != settings::page::CALENDAR {
            return None;
        }
        if matches!(key, NEW | "server.cal.create") {
            return Some(self.calendar_open(Editor::New, ""));
        }
        // a calendar's ⋯ menu: its reminders, its colour, its order (`calendar_menu`)
        if let Some((step, id)) = key.strip_prefix(MENU_PREFIX).and_then(|k| k.split_once(':')) {
            let action = match step {
                "reminders" => Action::Reminders,
                "colour" => Action::Color,
                "up" => Action::Up,
                "down" => Action::Down,
                _ => return None,
            };
            let Some(row) = self.rows.iter().position(|r| r.kind == "calendar-card" && r.key == format!("calset:{id}")) else {
                return Some(Act::Say(CHANGED.into()));
            };
            return Some(self.calendar_activate(Hit { row, action }));
        }
        if key == CANCEL {
            // Cancel on a changed calendar asks as Escape does (Save / Discard / Cancel)
            if self.calendar_draft_dirty() {
                self.flush_deferred();
                return Some(Act::ReplaceInline(InlineEditorTarget::CloseCalendar));
            }
            return Some(self.calendar_cancel_editor());
        }
        if key == SAVE { return Some(self.calendar_save()); }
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
            self.calendar.focus = Some(if panel.id.is_empty() { NEW.into() } else { format!("calset:{}", panel.id) });
            self.return_to_search(None);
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
            // the row's ⋯ menu, the window's (`calendar_menu`)
            Action::More => Act::Button(format!("{MORE}{id}")),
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
        // (Shift only with F10: a card's menu)
        if !self.calendar_mode() || self.dropdown_open() || mods.ctrl || (mods.shift && *key != KeyName::F(10)) {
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
            // its buttons, Edit and ⋯ (`CARD_BUTTONS`): Left and Right move between them, Enter
            // presses the one ringed; Shift+F10 is its menu, Delete asks to delete it (not the
            // default), Space shows or hides it, Alt+Up and Alt+Down move it
            let count = CARD_BUTTONS.len();
            let action = match key {
                KeyName::F(10) if mods.shift && !mods.alt => Action::More,
                KeyName::Up if mods.alt => Action::Up,
                KeyName::Down if mods.alt => Action::Down,
                KeyName::Left | KeyName::Right if !mods.alt => {
                    let step = if *key == KeyName::Right { 1 } else { count - 1 };
                    self.calendar.card_action = (self.calendar.card_action + step) % count;
                    self.kb = true;
                    return Some(Act::Redraw);
                }
                KeyName::Enter if mods.alt => Action::Edit,
                KeyName::Delete if setting.index == 1 => return Some(Act::Redraw),
                KeyName::Delete => Action::Delete,
                KeyName::Space => Action::Visible,
                KeyName::Enter => CARD_BUTTONS[self.calendar.card_action % count],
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
        self.calendar.at(x, y).map(|hit| if hit.action == Action::Grip { Cursor::Grab } else { Cursor::Hand })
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
        let groups = self.calendar_groups();
        let edit_w = button::width(p, EDIT_WORD, button::Kind::Secondary);
        let mut caldav_after_cards = None;
        for (i, row) in self.rows.iter().enumerate() {
            if row.key == "calendar.link.caldav" {
                // its card starts at its label when the label stands above the button
                let first = i - self.wrapped_for_row(row).map_or(0, |layout| layout.label_rows);
                caldav_after_cards = self.row_rect_of(first).zip(self.row_rect_of(i))
                    .map(|(top, own)| Rect::new(own.x, top.y, own.w, own.bottom() - top.y));
                continue;
            }
            if !matches!(row.kind.as_str(), "calendar-card" | "calendar-days") {
                continue;
            }
            let Some(rect) = self.row_rect_of(i) else {
                continue;
            };
            let focused = focus == Some(self.control_id(i));
            let mut card_row = rect;
            let mut starts_group = false;
            // a narrow card's own row under it, for its Edit and ⋯ (`card_actions_below`)
            let own_end = self.calendar_card_end(i);
            let below = row.kind == "calendar-card" && own_end > i + 1;
            if row.kind == "calendar-card" {
                let (first, end) = groups.iter().copied().find(|&(first, end)| (first..end).contains(&i)).unwrap_or((i, own_end));
                starts_group = i == first;
                // the section's one box (`registry`): the CalDAV row after the calendars is in
                // the same outline, a divider apart, not a box of its own
                let joined = self.caldav_after(end);
                // and New calendar, the box's first row, above them: the calendars go on in its
                // box, a divider under it (Phase 3, M02), not in a box of their own
                let under_new = self.rows[..first].iter().rev().find(|r| !r.kind.starts_with("wrapped-")).is_some_and(|r| r.key == NEW);
                let ends_group = own_end == end;
                let tail = self.row_rect_of(own_end - 1).unwrap_or(rect);
                let top = rect.y + if starts_group && !under_new { 2.0 } else { 0.0 };
                let bottom = tail.bottom() - if ends_group && !joined { 2.0 } else { 0.0 };
                card_row = Rect::new(col.x, top, col.w, (bottom - top).max(0.0));
                self.calendar.cards.push((i, card_row));
                if starts_group {
                    let last = self.row_rect_of(end - 1).unwrap_or(rect);
                    if last.bottom() > body.y && rect.y < body.bottom() {
                        // the page around the box's own rounded ends (the form's box goes on
                        // through an open end)
                        if !under_new { p.fill(Rect::new(col.x, rect.y - 2.0, col.w, 2.0 + (top - rect.y)), pal.page); }
                        if !joined { p.fill(Rect::new(col.x, top, col.w, last.bottom() + 2.0 - top), pal.page); }
                        let box_top = if under_new { top - 2.0 * CARD_RADIUS } else { top };
                        let box_bottom = if joined { last.bottom() + 2.0 * CARD_RADIUS } else { last.bottom() - 2.0 };
                        let shown = Rect::new(col.x, top, col.w, ((if joined { last.bottom() } else { box_bottom }) - top).max(0.0));
                        let open = p.clip(shown);
                        super::draw_card_box(p, Rect::new(col.x, box_top, col.w, (box_bottom - box_top).max(0.0)), card, pal.line);
                        p.restore(open);
                        // the CalDAV row after the calendars is in the same outline, a divider apart
                        if joined { p.fill(Rect::new(col.x + 1.0, last.bottom() - 1.0, (col.w - 2.0).max(0.0), 1.0), pal.line); }
                    }
                }
            }
            if card_row.bottom().max(rect.bottom()) <= body.y || rect.y >= body.bottom() {
                continue;
            }
            let pointer = self.calendar.pointer.filter(|&(x, y)| body.contains(x, y));
            let cy = rect.cy();
            match row.kind.as_str() {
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
                    let name_x = dot.right() + 5.0;
                    // a visible Edit and the ⋯ menu before the switch (Phase 3, M03: as every list
                    // row); a narrow card has them on its own row under its name, at its right
                    let bh = super::registry::metrics::INLINE_BUTTON_H;
                    let tail = self.row_rect_of(own_end - 1).unwrap_or(rect);
                    let action_cy = if below { tail.cy().min(card_row.bottom() - 4.0 - bh / 2.0) } else { cy };
                    let more_right = if below { card_row.right() - mdshared_ui::settings::INLINE_ROW_PAD_X } else { switch.x - 10.0 };
                    let more = Rect::new(more_right - MORE_W, (action_cy - bh / 2.0).round(), MORE_W, bh);
                    let edit = Rect::new(more.x - 6.0 - edit_w, more.y, edit_w, bh);
                    let ringed = CARD_BUTTONS[self.calendar.card_action % CARD_BUTTONS.len()];
                    for (action, r) in [(Action::More, more), (Action::Edit, edit)] {
                        let hit = Hit { row: i, action };
                        let hot = !grabbed && pointer.is_some_and(|(x, y)| r.contains(x, y));
                        let look = button::Look { hovered: hot, pressed: self.calendar.press.is(&hit), ..Default::default() };
                        if action == Action::More {
                            button::draw(p, pal, r, "", button::Kind::Subtle, look);
                            p.icon(mdshared_ui::glyph::MORE, 16.0, r.cx(), r.cy(), pal.text);
                        } else {
                            button::draw(p, pal, r, EDIT_WORD, button::Kind::Secondary, look);
                        }
                        if self.calendar.drag.is_none() { self.calendar.hits.push((hit, r)); }
                        if focused && ringed == action { mdshared_ui::focus::draw_ring(p, pal, r, 4.0); }
                    }
                    // the name and its state up to the buttons, or to the switch on a narrow card
                    let right = if below { switch.x - 8.0 } else { edit.x - 6.0 };
                    let x = name_x;
                    let width = (right - x - 4.0).max(0.0);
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
                    p.text(Face::Semibold, text, x, if state.is_empty() { cy } else { cy - line_gap * 0.5 }, &row.label, ink, width);
                    if !state.is_empty() {
                        p.text(Face::Ui, small, x, cy + line_gap * 0.5, state, pal.muted, width);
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
        // the heading, then New calendar as its box's first row, before the views
        let heading = keys.iter().position(|&k| k == HEADING).expect("the heading");
        assert_eq!(page.rows[heading].kind, "section");
        assert_eq!(keys.get(heading + 1), Some(&NEW));
        assert!(Some(heading) < keys.iter().position(|&k| k == "calendarViewMode"));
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
        assert_eq!(page.calendar_action("server.cal.delete:b"), Some(Act::Button("server.cal.delete:b".into())));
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
        assert!(!page.rows.iter().any(|r| r.key == HEADING || r.key == NEW));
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
        assert_eq!(page.calendar_action("calendar.reminders:a"), Some(Act::Say(SERVER_WAIT.into())));
        page.server_ready = true;
        assert_eq!(page.calendar_action("calendar.reminders:a"), Some(Act::Redraw));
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
        page.calendar_action("calendar.add-alert:0");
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

    /// Phase 3 (M03): a card's other actions are its ⋯ menu, which follows its place: Set as
    /// default and the red Delete… last only for a calendar that is not the default, Move up
    /// and Move down always, unavailable where they cannot go (they were a hover strip of icons).
    #[test]
    fn calendar_menus_follow_each_cards_position() {
        let _prefs = CacheScope::new();
        let mut page = page();
        draw(&mut page, 900);
        let items = |page: &Page, id| page.calendar_menu(id).into_iter().map(|(key, label, _, enabled, danger)| (key, label, enabled, danger)).collect::<Vec<_>>();
        let item = |key: &str, label, danger| (key.to_string(), label, true, danger);
        // Move up and Move down are always there, unavailable where they cannot apply (a
        // stable menu, as a filter's)
        let off = |key: &str, label| (key.to_string(), label, false, false);
        assert_eq!(items(&page, "a"), [
            item("calendar.menu.reminders:a", "Default reminders\u{2026}", false),
            item("calendar.menu.colour:a", "Change colour\u{2026}", false),
            off("calendar.menu.up:a", "Move up"),
            item("calendar.menu.down:a", "Move down", false),
        ], "the default calendar, first");
        assert_eq!(items(&page, "b"), [
            item("calendar.menu.reminders:b", "Default reminders\u{2026}", false),
            item("calendar.menu.colour:b", "Change colour\u{2026}", false),
            item("server.cal.default:b", "Set as default", false),
            item("calendar.menu.up:b", "Move up", false),
            item("calendar.menu.down:b", "Move down", false),
            item("server.cal.delete:b", "Delete calendar\u{2026}", true),
        ], "a calendar in the middle");
        assert_eq!(items(&page, "c"), [
            item("calendar.menu.reminders:c", "Default reminders\u{2026}", false),
            item("calendar.menu.colour:c", "Change colour\u{2026}", false),
            item("server.cal.default:c", "Set as default", false),
            item("calendar.menu.up:c", "Move up", false),
            off("calendar.menu.down:c", "Move down"),
            item("server.cal.delete:c", "Delete calendar\u{2026}", true),
        ], "the last calendar");
        assert!(page.calendar_menu("gone").is_empty());

        // the ⋯ press asks the window for the menu, which opens under the button
        let row = page.row_by_key("calendar", "calset:b").unwrap();
        let (_, more, _) = page.calendar_buttons(row).expect("Edit and ⋯ drawn without a hover");
        assert_eq!(page.calendar_more_anchor("b"), Some(page.window_rect(more)));
        page.press(more.cx(), more.cy(), Mods::default(), 1);
        assert_eq!(page.release(more.cx(), more.cy()), Act::Button(format!("{MORE}b")));
        // Left from Edit wraps to ⋯, Shift+F10 is the menu too
        assert!(page.form.focus_row(control(&page, "calset:a")));
        assert_eq!(page.key(&KeyName::Left, Mods::default(), None), Act::Redraw);
        assert_eq!(page.key(&KeyName::Enter, Mods::default(), None), Act::Button(format!("{MORE}a")));
        assert_eq!(page.key(&KeyName::F(10), Mods { shift: true, ..Mods::default() }, None), Act::Button(format!("{MORE}a")));
        // the default calendar is not deleted from the keyboard either
        assert_eq!(page.key(&KeyName::Delete, Mods::default(), None), Act::Redraw);

        // the menu's own steps: reminders and colour open their editors, Move up saves the order
        assert_eq!(page.row_menu_key("calendar.menu.reminders:b"), Some(Act::Redraw));
        assert_eq!(page.calendar.panel.as_ref().map(|p| (p.editor, p.id.as_str())), Some((Editor::Reminders, "b")));
        page.calendar_cancel_editor();
        assert_eq!(page.row_menu_key("calendar.menu.colour:c"), Some(Act::Redraw));
        assert_eq!(page.calendar.panel.as_ref().map(|p| (p.editor, p.id.as_str())), Some((Editor::Color, "c")));
        page.calendar_cancel_editor();
        let Some(Act::CalendarSave(key, data)) = page.row_menu_key("calendar.menu.up:b") else {
            panic!("the second calendar's Move up must save a reorder");
        };
        assert_eq!(key, "server.cal.order");
        assert_eq!(data["id"], "b");
        assert_eq!(data["gap"], 0);
        assert_eq!(page.row_menu_key("server.cal.default:b"), None, "the window presses it as the row's button");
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

impl Page {
    /// The row after calendar card `i` and its own rows (a narrow card's row for its buttons,
    /// `card_actions_below`).
    fn calendar_card_end(&self, i: usize) -> usize {
        let own = self.rows.get(i + 1..).unwrap_or_default().iter()
            .take_while(|r| matches!(r.kind.as_str(), "wrapped-help" | "wrapped-space")).count();
        i + 1 + own
    }

    /// The runs of calendar cards one after another (one box each): the first card's row and
    /// the row after the last card's own rows.
    fn calendar_groups(&self) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.rows.len() {
            if self.rows[i].kind != "calendar-card" { i += 1; continue; }
            let first = i;
            while self.rows.get(i).is_some_and(|r| r.kind == "calendar-card") { i = self.calendar_card_end(i); }
            out.push((first, i));
        }
        out
    }

    /// Where calendar `id`'s ⋯ button is, in the window's pixels: the menu opens under it.
    pub(in crate::ui) fn calendar_more_anchor(&self, id: &str) -> Option<Rect> {
        let key = format!("calset:{id}");
        let row = self.rows.iter().position(|r| r.kind == "calendar-card" && r.key == key)?;
        self.calendar.hits.iter().find(|(h, _)| h.row == row && h.action == Action::More).map(|(_, r)| self.window_rect(*r))
    }

    /// Calendar `id`'s ⋯ menu: Default reminders…, Change colour…, Set as default (not for the
    /// default calendar), Move up and Move down (unavailable where it cannot go), then the red Delete calendar…
    /// last (not for the default calendar; the shared dialog asks first). Each item: the key it
    /// presses, its words, its icon, whether it is enabled and whether it is the red delete.
    pub(in crate::ui) fn calendar_menu(&self, id: &str) -> Vec<(String, &'static str, &'static str, bool, bool)> {
        let key = format!("calset:{id}");
        let Some(row) = self.rows.iter().find(|r| r.kind == "calendar-card" && r.key == key) else { return vec![] };
        let is_default = row.index == 1;
        let (up, down) = self.calendar.arrow_availability(&key);
        let mut items = vec![
            (format!("{MENU_PREFIX}reminders:{id}"), "Default reminders\u{2026}", icons::BELL, true, false),
            (format!("{MENU_PREFIX}colour:{id}"), "Change colour\u{2026}", icons::PALETTE, true, false),
        ];
        if !is_default { items.push((format!("server.cal.default:{id}"), "Set as default", icons::STAR, true, false)); }
        // always listed, unavailable where the calendar cannot go (a stable menu, as a filter's)
        items.push((format!("{MENU_PREFIX}up:{id}"), "Move up", icons::UP, up, false));
        items.push((format!("{MENU_PREFIX}down:{id}"), "Move down", icons::DOWN, down, false));
        if !is_default { items.push((format!("server.cal.delete:{id}"), "Delete calendar\u{2026}", icons::DELETE, true, true)); }
        items
    }
}

/// Whether a calendar card `w` wide puts its Edit and ⋯ on a row of its own under its name: its
/// grip and colour, Edit, ⋯ and its switch would leave its name less than `CARD_NAME_MIN` on its
/// line.
pub(super) fn card_actions_below(p: &mut Painter, w: f32) -> bool {
    let edit_w = button::width(p, EDIT_WORD, button::Kind::Secondary);
    // grip, colour, then the name's 4 px, Edit, ⋯ and the switch 14 px in
    let fixed = 4.0 + 21.0 + 3.0 + 22.0 + 5.0 + 4.0 + 6.0 + edit_w + 6.0 + MORE_W + 10.0
        + super::registry::metrics::SWITCH_W + mdshared_ui::settings::INLINE_ROW_PAD_X;
    w - fixed < CARD_NAME_MIN
}

/// A calendar row's ⋯ button (as a filter's) and its Edit's word.
const MORE_W: f32 = 32.0;
const EDIT_WORD: &str = "Edit";

/// The least room a calendar's name keeps on its card's line beside its buttons.
const CARD_NAME_MIN: f32 = 90.0;

#[cfg(test)]
impl Page {
    /// The buttons drawn on calendar card `i`: its ⋯ and its Edit.
    pub(super) fn calendar_action_rects(&self, i: usize) -> Vec<Rect> {
        self.calendar.hits.iter().filter(|(h, _)| h.row == i && matches!(h.action, Action::Edit | Action::More))
            .map(|(_, r)| *r).collect()
    }

    /// Calendar card `i`'s Edit, ⋯ and switch, where they were drawn.
    pub(super) fn calendar_buttons(&self, i: usize) -> Option<(Rect, Rect, Rect)> {
        let find = |action| self.calendar.hits.iter().find(|(h, _)| h.row == i && h.action == action).map(|(_, r)| *r);
        Some((find(Action::Edit)?, find(Action::More)?, find(Action::Visible)?))
    }

    /// Where calendar card `i`'s name starts (after its grip and colour).
    pub(super) fn calendar_name_x(&self, i: usize) -> Option<f32> {
        self.calendar.hits.iter().find(|(h, _)| h.row == i && h.action == Action::Color).map(|(_, r)| r.right() + 5.0)
    }

    /// Where calendar card `i` (with its own rows) was painted.
    pub(super) fn calendar_card_rect(&self, i: usize) -> Option<Rect> {
        self.calendar.cards.iter().find(|(row, _)| *row == i).map(|(_, r)| *r)
    }

    /// The button the keyboard rings on calendar card `i` ("Edit" or "More"), and where it is drawn.
    pub(super) fn calendar_ringed_button(&self, i: usize) -> (String, Option<Rect>) {
        let action = CARD_BUTTONS[self.calendar.card_action % CARD_BUTTONS.len()];
        (format!("{action:?}"), self.calendar.hits.iter().find(|(h, _)| h.row == i && h.action == action).map(|(_, r)| *r))
    }

    /// Whether the editor for a new calendar is open.
    pub(super) fn calendar_new_editor_open(&self) -> bool {
        self.calendar.panel.as_ref().is_some_and(|panel| panel.editor == Editor::New)
    }

    /// Which editor is open, and for which calendar.
    pub(super) fn calendar_editor(&self) -> Option<(Editor, &str)> {
        self.calendar.panel.as_ref().map(|panel| (panel.editor, panel.id.as_str()))
    }
}
