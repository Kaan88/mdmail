//! Where everything in the window goes, from its size, the `Metrics` and the two splitters
//! (sidebar | content, list | reader), and the sizes kept between runs. Pure: the window code
//! asks for a `Frame` in every event and every frame, and nothing here keeps a layout.
//!
//! Kept between runs, in `shell.json` in the profile's config folder (this computer only: not a
//! synced setting, not exported): the window's place (`mdshared_ui::window_state`'s settings
//! line) and each splitter's (`Splitter::to_setting`, the sidebar's folded state included).
use super::metrics::Metrics;
use mdshared_ui::chrome;
use mdshared_ui::gfx::Rect;
use mdshared_ui::host::Cx;
use mdshared_ui::splitter::{Axis, Hold, Side, Splitter};
use serde_json::{json, Value};

/// Default and smallest size of the popped-out composer window, logical px.
pub const COMPOSE_DEFAULT: (f32, f32) = (640.0, 640.0);
pub const COMPOSE_MIN: (f32, f32) = super::MIN_SIZE;

/// Remembered position and size of the popped-out composer window (logical px).
/// When `monitor` is `Some`, `(x, y)` is relative to that monitor's work area origin at that
/// monitor's DPI scale; when `None` (legacy saved state), `(x, y)` is desktop-origin logical px.
#[derive(Clone, Debug, PartialEq)]
pub struct ComposeWindow {
    pub monitor: Option<String>,
    pub x: i32,
    pub y: i32,
    pub w: f32,
    pub h: f32,
    pub maximized: bool,
}

impl ComposeWindow {
    fn from_json(v: &Value) -> Option<Self> {
        let x = v["x"].as_i64()? as i32;
        let y = v["y"].as_i64()? as i32;
        let w = v["w"].as_f64()? as f32;
        let h = v["h"].as_f64()? as f32;
        if !w.is_finite() || !h.is_finite() { return None; }
        let monitor = v["monitor"].as_str()
            .filter(|s| !s.is_empty() && s.len() < 256)
            .map(String::from);
        Some(Self {
            monitor,
            x, y,
            w: w.clamp(COMPOSE_MIN.0, 8192.0).round(),
            h: h.clamp(COMPOSE_MIN.1, 8192.0).round(),
            maximized: v["maximized"].as_bool().unwrap_or(false),
        })
    }

    fn to_json(&self) -> Value {
        let mut obj = json!({ "x": self.x, "y": self.y, "w": self.w.round(), "h": self.h.round(), "maximized": self.maximized });
        if let Some(m) = &self.monitor { obj["monitor"] = json!(m); }
        obj
    }
}

/// One monitor's work area in physical desktop pixels, with its identity and DPI scale factor.
#[derive(Clone, Debug, PartialEq)]
pub struct MonitorWork {
    pub id: String,
    /// Work area in physical desktop pixels `(left, top, width, height)`.
    pub work_phys: Rect,
    pub scale: f32,
}

/// Resolved physical desktop placement and logical state for creating the popped-out compose window.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedCompose {
    pub phys_x: i32,
    pub phys_y: i32,
    pub phys_w: i32,
    pub phys_h: i32,
    pub scale: f32,
    pub logical: ComposeWindow,
}

fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 { scale } else { 1.0 }
}

fn dist_sq_to_rect(px: f32, py: f32, r: Rect) -> f32 {
    let cx = px.clamp(r.x, r.right());
    let cy = py.clamp(r.y, r.bottom());
    let dx = px - cx;
    let dy = py - cy;
    dx * dx + dy * dy
}

/// Resolves a compose window's physical desktop rect and target scale from saved monitor-relative
/// placement (or first-time beside-main placement) across a multi-monitor, mixed-DPI desktop.
/// If the saved monitor is still present, restores on that monitor at its own scale; otherwise
/// falls back to the nearest work area with off-screen clamping.
pub fn resolve_compose_placement(
    saved: Option<&ComposeWindow>,
    main_phys: Rect,
    main_monitor: Option<&str>,
    monitors: &[MonitorWork],
) -> ResolvedCompose {
    let fallback = MonitorWork {
        id: "primary".into(),
        work_phys: Rect::new(0.0, 0.0, (main_phys.w + 700.0).max(1920.0), (main_phys.h + 200.0).max(1080.0)),
        scale: 1.0,
    };
    let pick_for_main = || -> &MonitorWork {
        if let Some(id) = main_monitor {
            if let Some(m) = monitors.iter().find(|m| m.id == id) { return m; }
        }
        let cx = main_phys.x + main_phys.w * 0.5;
        let cy = main_phys.y + main_phys.h * 0.5;
        monitors.iter()
            .min_by(|a, b| dist_sq_to_rect(cx, cy, a.work_phys)
                .total_cmp(&dist_sq_to_rect(cx, cy, b.work_phys)))
            .unwrap_or(&fallback)
    };
    let resolve_on = |mon: &MonitorWork, rel_x: f32, rel_y: f32, w: f32, h: f32, maximized: bool| -> ResolvedCompose {
        let s = sanitize_scale(mon.scale);
        let work_w = (mon.work_phys.w / s).max(1.0);
        let work_h = (mon.work_phys.h / s).max(1.0);
        let min_w = COMPOSE_MIN.0.min(work_w);
        let min_h = COMPOSE_MIN.1.min(work_h);
        let w = w.clamp(min_w, work_w.max(min_w)).round();
        let h = h.clamp(min_h, work_h.max(min_h)).round();
        let rx = rel_x.clamp(0.0, (work_w - w).max(0.0)).round();
        let ry = rel_y.clamp(0.0, (work_h - h).max(0.0)).round();
        ResolvedCompose {
            phys_x: (mon.work_phys.x + rx * s).round() as i32,
            phys_y: (mon.work_phys.y + ry * s).round() as i32,
            phys_w: (w * s).round().max(1.0) as i32,
            phys_h: (h * s).round().max(1.0) as i32,
            scale: s,
            logical: ComposeWindow {
                monitor: Some(mon.id.clone()),
                x: rx as i32,
                y: ry as i32,
                w,
                h,
                maximized,
            },
        }
    };

    if let Some(s) = saved {
        if let Some(ref saved_id) = s.monitor {
            if let Some(mon) = monitors.iter().find(|m| m.id == *saved_id) {
                return resolve_on(mon, s.x as f32, s.y as f32, s.w, s.h, s.maximized);
            }
            // Saved monitor is no longer attached: restore on the active/nearest work area,
            // preserving the relative offset clamped inside its bounds.
            let mon = pick_for_main();
            return resolve_on(mon, s.x as f32, s.y as f32, s.w, s.h, s.maximized);
        }
        // Legacy saved placement without monitor identity: treat (x, y) as desktop logical px and
        // pick the monitor whose logical work area is closest.
        let mon = monitors.iter().min_by(|a, b| {
            let sa = sanitize_scale(a.scale);
            let sb = sanitize_scale(b.scale);
            let ra = Rect::new(a.work_phys.x / sa, a.work_phys.y / sa, a.work_phys.w / sa, a.work_phys.h / sa);
            let rb = Rect::new(b.work_phys.x / sb, b.work_phys.y / sb, b.work_phys.w / sb, b.work_phys.h / sb);
            dist_sq_to_rect(s.x as f32, s.y as f32, ra)
                .total_cmp(&dist_sq_to_rect(s.x as f32, s.y as f32, rb))
        }).unwrap_or_else(pick_for_main);
        let ms = sanitize_scale(mon.scale);
        let rel_x = s.x as f32 - mon.work_phys.x / ms;
        let rel_y = s.y as f32 - mon.work_phys.y / ms;
        return resolve_on(mon, rel_x, rel_y, s.w, s.h, s.maximized);
    }

    // First-time pop-out: place beside the main window on its monitor's work area.
    let mon = pick_for_main();
    let s = sanitize_scale(mon.scale);
    let work_w = (mon.work_phys.w / s).max(1.0);
    let work_h = (mon.work_phys.h / s).max(1.0);
    let main_rel = Rect::new(
        (main_phys.x - mon.work_phys.x) / s,
        (main_phys.y - mon.work_phys.y) / s,
        main_phys.w / s,
        main_phys.h / s,
    );
    let beside = place_compose_beside(main_rel, Rect::new(0.0, 0.0, work_w, work_h));
    resolve_on(mon, beside.x as f32, beside.y as f32, beside.w, beside.h, false)
}

/// First-time placement of the popped-out composer window: beside `main` (right first, then left,
/// else offset inside `work`), sized to [`COMPOSE_DEFAULT`] clamped to `work`.
pub fn place_compose_beside(main: Rect, work: Rect) -> ComposeWindow {
    let w = COMPOSE_DEFAULT.0.min(work.w.max(COMPOSE_MIN.0)).max(COMPOSE_MIN.0.min(work.w));
    let h = COMPOSE_DEFAULT.1.min(work.h.max(COMPOSE_MIN.1)).max(COMPOSE_MIN.1.min(work.h));
    let gap = 12.0;
    let right_x = main.right() + gap;
    let left_x = main.x - gap - w;
    let x = if right_x + w <= work.right() {
        right_x
    } else if left_x >= work.x {
        left_x
    } else {
        (main.right() - w + 24.0).clamp(work.x, (work.right() - w).max(work.x))
    };
    let y = main.y.clamp(work.y, (work.bottom() - h).max(work.y));
    ComposeWindow { monitor: None, x: x.round() as i32, y: y.round() as i32, w: w.round(), h: h.round(), maximized: false }
}

/// Restores a remembered compose window placement, keeping at least [`COMPOSE_MIN`] and fitting
/// the window inside `work`.
pub fn clamp_compose_placement(saved: &ComposeWindow, work: Rect) -> ComposeWindow {
    let min_w = COMPOSE_MIN.0.min(work.w);
    let min_h = COMPOSE_MIN.1.min(work.h);
    let w = saved.w.clamp(min_w, work.w.max(min_w)).round();
    let h = saved.h.clamp(min_h, work.h.max(min_h)).round();
    let x = (saved.x as f32).clamp(work.x, (work.right() - w).max(work.x)).round() as i32;
    let y = (saved.y as f32).clamp(work.y, (work.bottom() - h).max(work.y)).round() as i32;
    ComposeWindow { monitor: saved.monitor.clone(), x, y, w, h, maximized: saved.maximized }
}

/// What `shell.json` holds. A field that is missing or unreadable is the default.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Saved {
    pub window: Option<String>,
    pub sidebar: Option<String>,
    pub list: Option<String>,
    pub assistant_width: Option<f32>,
    pub compose_window: Option<ComposeWindow>,
}

impl Saved {
    pub fn parse(text: &str) -> Saved {
        let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        // a value longer than any real line is not believed
        let line = |k: &str| v[k].as_str().filter(|s| !s.is_empty() && s.len() < 8192).map(String::from);
        Saved {
            window: line("window"), sidebar: line("sidebar"), list: line("list"),
            assistant_width: v["assistantWidth"].as_f64().map(|w| assistant_width(w as f32)),
            compose_window: ComposeWindow::from_json(&v["composeWindow"]),
        }
    }

    pub fn to_json(&self) -> String {
        let mut v = json!({"version": 1});
        for (k, x) in [("window", &self.window), ("sidebar", &self.sidebar), ("list", &self.list)] {
            if let Some(x) = x { v[k] = json!(x); }
        }
        if let Some(w) = self.assistant_width { v["assistantWidth"] = json!(assistant_width(w)); }
        if let Some(cw) = &self.compose_window { v["composeWindow"] = cw.to_json(); }
        serde_json::to_string_pretty(&v).unwrap_or_default()
    }
}

fn path() -> std::path::PathBuf { crate::config_dir().join("shell.json") }

pub fn load() -> Saved {
    std::fs::read_to_string(path()).map(|t| Saved::parse(&t)).unwrap_or_default()
}

pub fn save(s: &Saved) {
    let p = path();
    if let Some(dir) = p.parent() { let _ = std::fs::create_dir_all(dir); }
    let _ = write_atomic(&p, s.to_json().as_bytes());
}

/// Writes `bytes` to a file beside `p` and renames it over `p`, so a crash or a full disk in the
/// middle never leaves half a file where the sizes were.
fn write_atomic(p: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, p).inspect_err(|_| { let _ = std::fs::remove_file(&tmp); })
}

/// The 1 px line between two panes (the mockups' `.split`): the last pixel of the left pane's rect.
pub const SPLIT: f32 = 1.0;
pub const ASSISTANT_DEFAULT: f32 = 380.0;
pub const ASSISTANT_MIN: f32 = 260.0;

pub fn assistant_width(width: f32) -> f32 {
    if width.is_finite() { width.clamp(280.0, 900.0).round() } else { ASSISTANT_DEFAULT }
}

/// The minimum practical reader and panel fit before applying the preferred width.
pub fn assistant_frame(area: Rect, preferred: f32, other_min: f32) -> (Rect, Rect, Rect) {
    let min = ASSISTANT_MIN.min(area.w);
    let width = assistant_width(preferred).min((area.w - other_min).max(min));
    Splitter::new(Hold::B(width)).rects(area, Axis::Horizontal)
}

#[cfg(test)]
#[test]
fn assistant_width_round_trips_and_window_constraints_do_not_change_the_preference() {
    let saved = Saved { assistant_width: Some(572.0), ..Saved::default() };
    assert_eq!(Saved::parse(&saved.to_json()), saved);
    assert_eq!(Saved::parse(r#"{"assistantWidth":40}"#).assistant_width, Some(280.0));
    assert_eq!(Saved::parse(r#"{"assistantWidth":1100}"#).assistant_width, Some(900.0));
    assert_eq!(Saved::parse("{}").assistant_width.unwrap_or(ASSISTANT_DEFAULT), 380.0);
    let width = saved.assistant_width.unwrap();
    let small = assistant_frame(Rect::new(0.0, 0.0, 650.0, 710.0), width, 600.0);
    assert_eq!(small.2.w, 260.0);
    let large = assistant_frame(Rect::new(0.0, 0.0, 1500.0, 710.0), width, 600.0);
    assert_eq!(large.2.w, 572.0);
    assert_eq!(large.0.right(), large.2.x);
}

/// Widths are measured in logical pixels, like the rest of the shell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Responsive {
    pub fold: bool,
    pub single: bool,
}

impl Responsive {
    const SIDEBAR: f32 = 900.0;
    const SINGLE: f32 = 760.0;
    const RELEASE_MARGIN: f32 = 16.0;

    pub fn at(width: f32) -> Self {
        Self { fold: width <= Self::SIDEBAR, single: width < Self::SINGLE }
    }

    /// Keep the compact layout until there is room beyond the entry threshold.
    pub fn resized(self, width: f32) -> Self {
        let enter = Self::at(width);
        Self {
            fold: enter.fold || (self.fold && width < Self::SIDEBAR + Self::RELEASE_MARGIN),
            single: enter.single || (self.single && width < Self::SINGLE + Self::RELEASE_MARGIN),
        }
    }

    pub fn list_only(self, pane_off: bool) -> bool { self.single || pane_off }
}

/// Defer responsive decisions until the scale and physical resize have both had time to arrive.
pub(super) fn defer_dpi_resize(timers: &mut super::timers::Timers, scale_changed: bool, now: std::time::Instant) -> bool {
    use super::timers::Timer;
    let defer = scale_changed || timers.is_armed(Timer::DpiLayout);
    if defer { timers.arm(Timer::DpiLayout, now); }
    defer
}

/// The window's surface around the client area the toolkit lays out. On Linux the toolkit's
/// shadow (`host-shadow` with `client-margin`) can make winit's window larger than the client area
/// by a margin on every side: `Cx::window`'s `inner_size` is then the surface, while `Cx::size` is
/// the client area. The margin is the host's (`Cx::margin`), read at each call and never kept: the
/// host can change it with no `Resize` given to the app (a maximize while minimized or covered).
/// Elsewhere it is 0. On X11 it stays in force while maximized (the surface is still larger, off
/// screen): it is only for converting between surface and client coordinates, never a sign that
/// the shadow shows.
///
/// The native client area after placement, logical px: the surface less the margin. Read from the
/// window because the host keeps its size until the first resize event, which can come after the
/// first draw (a restored size).
pub(super) fn client_size(cx: &Cx<'_, super::Msg>) -> (f32, f32) {
    let window = cx.window();
    let size = window.inner_size();
    if size.width == 0 || size.height == 0 { return cx.size(); }
    let extra = margin_device(cx.margin(), cx.scale()).saturating_mul(2);
    let w = size.width.saturating_sub(extra).max(1);
    let h = size.height.saturating_sub(extra).max(1);
    logical_client_size(w, h, window.scale_factor())
}

/// A client-area size (logical px) as the surface size winit's `request_inner_size` takes.
pub(super) fn surface_size(cx: &Cx<'_, super::Msg>, w: f64, h: f64) -> (f64, f64) {
    grown_by_margin(w, h, margin_device(cx.margin(), cx.scale()), cx.window().scale_factor())
}

/// `w` x `h` logical px grown by a `margin` (device px) on every side at `scale`.
fn grown_by_margin(w: f64, h: f64, margin: u32, scale: f64) -> (f64, f64) {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let extra = f64::from(margin.saturating_mul(2)) / scale;
    (w + extra, h + extra)
}

/// The host's margin (logical px) in device px at `scale`: `(margin * scale).round()`, as the
/// toolkit documents for `Cx::margin` (a scale that is not one counts as 1).
fn margin_device(margin: f32, scale: f32) -> u32 {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let m = (margin * scale).round();
    if m.is_finite() && m > 0.0 { m as u32 } else { 0 }
}

fn logical_client_size(w: u32, h: u32, scale: f64) -> (f32, f32) {
    ((f64::from(w) / scale) as f32, (f64::from(h) / scale) as f32)
}

/// A temporary sidebar presentation can use the saved open width or the strip without changing
/// either the width or the user's collapse flag.
pub(super) fn sidebar_frame(
    area: Rect, m: &Metrics, side: &Splitter, folded: bool,
) -> (Rect, Rect, Rect) {
    if folded == (side.collapsed() == Some(Side::A)) {
        return side.rects(area, Axis::Horizontal);
    }
    let width = if folded { m.strip_w + SPLIT }
        else { match side.hold() { Hold::A(w) => w, _ => m.sidebar_w + SPLIT } };
    let presented = Splitter::new(Hold::A(width))
        .min(if folded { width } else { m.sidebar_min }, m.list_min);
    presented.rects(area, Axis::Horizontal)
}

/// Fit a priority-ordered prefix of a toolbar, reserving its More button when needed.
/// Each requested width includes its adjacent gap.
pub(super) fn toolbar_prefix(width: f32, widths: &[f32], more_width: f32, always_more: bool) -> usize {
    if !always_more && widths.iter().sum::<f32>() <= width { return widths.len(); }
    let mut room = width - more_width;
    widths.iter().take_while(|&&w| { room -= w; room >= 0.0 }).count()
}

/// The content's top border: the panes under the title row start this far below it.
pub const CONTENT_TOP: f32 = 1.0;

/// The two splitters as made at first, before a saved line is applied: the sidebar holds its
/// width, closes when dragged far into its least size and folds to the icon strip; the list
/// holds its width. Each held width includes the 1 px `SPLIT` line at its right.
pub fn splitters(m: &Metrics) -> (Splitter, Splitter) {
    let side = Splitter::new(Hold::A(m.sidebar_w + SPLIT))
        .min(m.sidebar_min, m.list_min)
        .snaps(Side::A)
        .collapses_to(Side::A, m.strip_w + SPLIT);
    let list = Splitter::new(Hold::A(m.list_w + SPLIT)).min(m.list_min, m.reader_min);
    (side, list)
}

/// The places of the window's parts, logical px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub title: Rect,
    /// The title row's search field; None when the window is too narrow for one.
    pub search: Option<Rect>,
    pub rail: Rect,
    /// The sidebar (the strip when folded), its splitter handle, and what is right of it.
    pub side: Rect,
    pub side_grip: Rect,
    pub content: Rect,
    pub list: Rect,
    pub list_grip: Rect,
    pub reader: Rect,
    pub assistant: Rect,
    pub assistant_grip: Rect,
}

impl Frame {
    pub fn mail_area(&self) -> Rect {
        if self.assistant.w <= 0.0 { self.content }
        else { Rect::new(self.content.x, self.content.y, self.assistant.x - self.content.x, self.content.h) }
    }
}

/// The area right of the rail and under the title row: what the sidebar splitter cuts.
pub fn body(w: f32, h: f32, m: &Metrics) -> Rect {
    Rect::new(m.rail_w, m.title_h, (w - m.rail_w).max(0.0), (h - m.title_h).max(0.0))
}

pub(super) fn frame(w: f32, h: f32, m: &Metrics, side: &Splitter, list: &Splitter, auto_fold: Option<bool>) -> Frame {
    let body = body(w, h, m);
    let (side_r, side_grip, content) = sidebar_frame(body, m, side, auto_fold.unwrap_or(side.collapsed() == Some(Side::A)));
    // the mockups' .content has a 1 px border at its top (and its left, the split line): the
    // panes start one row under the title row's foot
    let content = Rect::new(content.x, content.y + CONTENT_TOP, content.w, (content.h - CONTENT_TOP).max(0.0));
    let (list_r, list_grip, reader) = list.rects(content, Axis::Horizontal);
    Frame {
        title: Rect::new(0.0, 0.0, w, m.title_h),
        search: search_rect(w, m, frame_search_anchor(m, side, content.x, auto_fold)),
        rail: Rect::new(0.0, m.title_h, m.rail_w, (h - m.title_h).max(0.0)),
        side: side_r,
        side_grip,
        content,
        list: list_r,
        list_grip,
        reader,
        assistant: Rect::default(),
        assistant_grip: Rect::default(),
    }
}

pub(super) fn frame_search_anchor(m: &Metrics, side: &Splitter, content_x: f32, auto_fold: Option<bool>) -> f32 {
    if auto_fold == Some(true) { content_x - SPLIT } else { search_anchor(m, side, content_x) }
}

/// Where the search field lines up: the content's left edge, except that folding a sidebar of
/// the default width or wider leaves the field where the default sidebar puts it (294: the
/// mockups' shell-sidebar-folded). Folding a narrower one lets it follow the content.
pub fn search_anchor(m: &Metrics, side: &Splitter, content_x: f32) -> f32 {
    let open_w = match side.hold() { Hold::A(w) => w, _ => m.sidebar_w + SPLIT };
    // the field starts where the title row's app mark ends, one left of the content: the 1 px
    // split between the panes belongs to the sidebar's rect, not to the field's offset
    (if side.collapsed().is_some() && open_w >= m.sidebar_w + SPLIT { m.rail_w + m.sidebar_w + SPLIT } else { content_x }) - SPLIT
}

/// The title row's search field: over the content (the mockups line it up with the list), after
/// the app mark, and short of the caption buttons by at least `chrome::DRAG_MIN` of empty row so
/// the row can still be dragged, double-clicked and snapped. None when that leaves less than the
/// least width.
pub fn search_rect(w: f32, m: &Metrics, content_x: f32) -> Option<Rect> {
    let left = (content_x + m.search_gap).max(m.mark_w);
    title_search_rect(w, m, left, m.search_min)
}

/// Move toward the usual alignment as space becomes available. The field keeps its width
/// while its left edge is moving, so growing the window cannot hide more of the query.
pub(super) fn calendar_search_rect(w: f32, m: &Metrics, content_x: f32) -> Option<Rect> {
    let mark_inset = m.mark_w - Metrics::DEFAULT.mark_w;
    let compact_left = (mark_inset + 46.0 + m.mark_text * 4.0).ceil();
    let aligned_left = (content_x + m.search_gap).max(m.mark_w);
    let transition_width = m.search_min + (aligned_left - compact_left).max(0.0);
    let left = (title_search_right(w) - transition_width).min(aligned_left).max(compact_left);
    title_search_rect(w, m, left, 96.0)
}

fn title_search_right(w: f32) -> f32 { caption(w, 2).x - chrome::DRAG_MIN }

fn title_search_rect(w: f32, m: &Metrics, left: f32, min_width: f32) -> Option<Rect> {
    let width = (title_search_right(w) - left).min(m.search_w);
    (width >= min_width).then(|| Rect::new(left, ((m.title_h - m.search_h) / 2.0).round(), width.floor(), m.search_h))
}

/// Caption button `n` from the right: 0 close, 1 maximize, 2 minimize.
pub fn caption(w: f32, n: usize) -> Rect { chrome::win_button_rect(w, n) }

/// The rail's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RailItem { Mail, Calendar, Contacts, Files, Admin, Assistant, Notifications, Settings, Account }

impl RailItem {
    pub const TOP: [RailItem; 4] = [RailItem::Mail, RailItem::Calendar, RailItem::Contacts, RailItem::Files];
    pub const FOOT: [RailItem; 3] = [RailItem::Notifications, RailItem::Settings, RailItem::Account];

    pub fn label(self) -> &'static str {
        match self {
            RailItem::Mail => "Mail",
            RailItem::Calendar => "Calendar",
            RailItem::Contacts => "Contacts",
            RailItem::Files => "Files",
            RailItem::Admin => "Admin",
            RailItem::Assistant => "Assistant",
            RailItem::Notifications => "Notifications",
            RailItem::Settings => "Settings",
            RailItem::Account => "Accounts",
        }
    }

    pub fn icon(self) -> &'static str {
        use super::icons as i;
        match self {
            RailItem::Mail => i::MAIL,
            RailItem::Calendar => i::CALENDAR,
            RailItem::Contacts => i::CONTACTS,
            RailItem::Files => i::FOLDER,
            RailItem::Admin => i::SHIELD,
            RailItem::Assistant => i::SPARKLE,
            RailItem::Notifications => i::BELL,
            RailItem::Settings => i::SETTINGS_GEAR,
            RailItem::Account => i::USER,
        }
    }

    /// A view the rail switches to (the others open something over it).
    pub fn is_view(self) -> bool { RailItem::TOP.contains(&self) || self == RailItem::Admin }

    /// The rail's buttons in order: the views (Admin after Files, only with an admin key, as
    /// the Slint app had it), then the foot.
    pub fn all(admin: bool, assistant: bool) -> Vec<RailItem> {
        let mut v: Vec<RailItem> = RailItem::TOP.to_vec();
        if admin { v.push(RailItem::Admin); }
        if assistant { v.push(RailItem::Assistant); }
        v.extend(RailItem::FOOT);
        v
    }
}

/// The rail's buttons and where each is: the views from the top (Admin after Files when
/// `admin`), the rest from the foot.
pub fn rail_items(rail: Rect, m: &Metrics, admin: bool, assistant: bool) -> Vec<(RailItem, Rect)> {
    let x = rail.x + ((rail.w - m.rail_btn) / 2.0).round();
    let all = RailItem::all(admin, assistant);
    let n = all.len();
    all.into_iter().enumerate().map(|(i, it)| {
        let y = if it.is_view() { rail.y + 2.0 + i as f32 * m.rail_pitch }
            else { rail.bottom() - 10.0 - m.rail_btn - (n - i - 1) as f32 * m.rail_pitch };
        (it, Rect::new(x, y, m.rail_btn, m.rail_btn))
    }).collect()
}

/// The open sidebar's parts, top to bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SideParts {
    /// The account head (avatar, name, address, chevron): opens the account switcher. Zero
    /// height when the head is off (the default: accounts switch from the rail's avatar).
    pub head: Rect,
    pub compose: Rect,
    /// The folder tree's rows.
    pub tree: Rect,
    /// The fold button, on its own row above the storage meter.
    pub fold: Rect,
    /// The storage meter at the foot (text row, then the 4 px bar at its bottom), when shown.
    pub meter: Option<Rect>,
}

/// The storage meter's height: 10 above, the 12 px caption row (16), 6, the 4 px bar, 10 below
/// (the mockups' sidebar foot).
pub const METER_H: f32 = 46.0;

/// The meter's bar inside the meter rect: 4 tall, radius 2, 10 above the sidebar's foot.
pub fn meter_bar(meter: Rect) -> Rect { Rect::new(meter.x, meter.bottom() - 14.0, meter.w, 4.0) }

pub fn side_parts(side: Rect, m: &Metrics, head_on: bool, meter_on: bool) -> SideParts {
    // the mockups' .sidebar: padding 2 / 8 / 10 / 4, inside the rect less its 1 px split line
    let (pad_l, pad_r) = (4.0, m.side_pad);
    let inner_w = (side.w - SPLIT - pad_l - pad_r).max(0.0);
    let x = side.x + pad_l;
    let head = if head_on { Rect::new(x, side.y + 2.0, inner_w, m.head_h) } else { Rect::new(x, side.y, inner_w, 0.0) };
    // the head 2 under the title row (its 32 px avatar at y 50); Compose 6 under the title row
    // with the head off (y 46), 4 under the head with it on (y 94); both 2 right of the rows
    // (the mockups' hstack padding-left 2) and half the rows' width less that
    let compose_y = if head_on { head.bottom() + 4.0 } else { side.y + 6.0 };
    let compose = Rect::new(x + 2.0, compose_y, ((inner_w - 2.0) * 0.5).clamp(96.0, 140.0).min(inner_w), m.compose_h);
    // the compose row's 6 under it and the scroll area's 6 margin: the first row at 138 (head on)
    let tree_y = compose.bottom() + 12.0;
    let meter = meter_on.then(|| Rect::new(x + 10.0, side.bottom() - METER_H, (inner_w - 20.0).max(0.0), METER_H));
    let foot_y = meter.map(|r| r.y).unwrap_or(side.bottom()) - m.foot_h;
    let tree = Rect::new(x, tree_y, inner_w, (foot_y - tree_y).max(0.0));
    let fold = Rect::new(x + 4.0, foot_y + ((m.foot_h - m.strip_btn) / 2.0).round(), m.strip_btn, m.strip_btn);
    SideParts { head, compose, tree, fold, meter }
}

/// The folded strip's parts: Compose at the top, the folder buttons, the unfold button at the foot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StripParts {
    pub compose: Rect,
    pub items: Rect,
    pub unfold: Rect,
}

/// The mockups' folded `.sidebar`: padding 2 / 6 / 10 / 0, its buttons centred in what is left of
/// the strip less its split line; Compose 40 x 36 (4 below the title row's padding, 8 above the
/// rows); the unfold button a 30 px square at the foot.
pub fn strip_parts(strip: Rect, m: &Metrics) -> StripParts {
    let inner = Rect::new(strip.x, strip.y, (strip.w - SPLIT - 6.0).max(0.0), strip.h);
    let x = inner.x + ((inner.w - m.strip_btn_w) / 2.0).round();
    let compose = Rect::new(x, strip.y + 6.0, m.strip_btn_w, m.strip_btn);
    let unfold = Rect::new(inner.x + ((inner.w - 30.0) / 2.0).round(), strip.bottom() - 10.0 - 30.0, 30.0, 30.0);
    let items_y = compose.bottom() + 8.0;
    let items = Rect::new(inner.x, items_y, inner.w, (unfold.y - 6.0 - items_y).max(0.0));
    StripParts { compose, items, unfold }
}

/// What a group break takes in the strip: a 1 px line with 6 above and below (the mockups' `.hr`).
pub const STRIP_BREAK: f32 = 13.0;

/// The strip's button number `i`, after `breaks` group breaks (it may lie past the area's foot:
/// then it is not shown).
pub fn strip_item(items: Rect, m: &Metrics, i: usize, breaks: usize) -> Rect {
    let x = items.x + ((items.w - m.strip_btn_w) / 2.0).round();
    Rect::new(x, items.y + i as f32 * m.strip_pitch + breaks as f32 * STRIP_BREAK, m.strip_btn_w, m.strip_btn)
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: Metrics = Metrics::DEFAULT;

    #[test]
    fn the_shadow_margin_is_the_hosts_in_device_px() {
        // Linux's client-drawn shadow: 36 device px on every side at scale 1, 54 at 1.5
        assert_eq!(margin_device(36.0, 1.0), 36);
        assert_eq!(margin_device(36.0, 1.5), 54);
        assert_eq!(margin_device(54.0 / 1.25, 1.25), 54);
        // no margin, and a scale that is not one counts as 1
        assert_eq!(margin_device(0.0, 2.0), 0);
        assert_eq!(margin_device(36.0, f32::NAN), 36);
        assert_eq!(margin_device(f32::NAN, 1.0), 0);
        assert_eq!(grown_by_margin(1208.0, 728.0, margin_device(36.0, 1.0), 1.0), (1280.0, 800.0));
        assert_eq!(grown_by_margin(800.0, 600.0, margin_device(18.0, 2.0), 2.0), (836.0, 636.0));
        assert_eq!(grown_by_margin(800.0, 600.0, 0, 1.5), (800.0, 600.0));
    }

    #[test]
    fn responsive_breakpoints_keep_manual_list_focus() {
        assert_eq!(Responsive::at(901.0), Responsive::default());
        assert_eq!(Responsive::at(900.0), Responsive { fold: true, single: false });
        assert!(!Responsive::at(760.0).single);
        assert!(Responsive::at(759.0).list_only(false));
        assert!(Responsive::at(1280.0).list_only(true));
    }

    #[test]
    fn compact_modes_survive_small_resizes_around_their_entry_thresholds() {
        let mut layout = Responsive::at(1280.0);
        for width in [900.0, 901.0, 899.0, 915.0] {
            layout = layout.resized(width);
            assert!(layout.fold);
        }
        layout = layout.resized(916.0);
        assert!(!layout.resized(901.0).fold);
        for width in [759.0, 760.0, 759.0, 775.0] {
            layout = layout.resized(width);
            assert!(layout.single);
        }
        assert!(!layout.resized(776.0).resized(760.0).single);
    }

    #[test]
    fn restored_client_pixels_choose_the_first_layout_at_native_scale() {
        let size = logical_client_size(780, 780, 1.5);
        assert_eq!(size, (520.0, 520.0));
        assert_eq!(Responsive::at(size.0), Responsive { fold: true, single: true });
    }

    #[test]
    fn folding_and_constraining_the_frame_leave_saved_widths_and_fold_unchanged() {
        let (mut side, mut list) = splitters(&M);
        list.set_position(455.0, 1100.0);
        for user_fold in [false, true] {
            side.apply_setting(if user_fold { "a:260;a" } else { "a:260" });
            let saved = (side.to_setting(), list.to_setting());
            let before = frame(1280.0, 800.0, &M, &side, &list, None);
            let narrow = frame(520.0, 480.0, &M, &side, &list, Some(true));
            assert_eq!(narrow.side.w, M.strip_w + SPLIT);
            let open = frame(700.0, 480.0, &M, &side, &list, Some(false));
            assert_eq!(open.side.w, 260.0);
            assert_eq!((side.to_setting(), list.to_setting()), saved);
            assert_eq!(frame(1280.0, 800.0, &M, &side, &list, None), before);
        }
    }

    #[test]
    fn more_is_reserved_only_when_required_and_hidden_items_keep_their_priority() {
        let widths = [44.0, 30.0, 18.0];
        assert_eq!(toolbar_prefix(92.0, &widths, 28.0, false), 3);
        assert_eq!(toolbar_prefix(91.0, &widths, 28.0, false), 1);
        assert_eq!(toolbar_prefix(92.0, &widths, 28.0, true), 1);
        assert_eq!(toolbar_prefix(35.0, &widths, 28.0, true), 0);
    }

    #[test]
    fn the_parts_tile_the_window() {
        let (side, list) = splitters(&M);
        let f = frame(1280.0, 800.0, &M, &side, &list, None);
        assert_eq!(f.rail.w, M.rail_w);
        assert_eq!(f.side.x, M.rail_w);
        // each pane's rect ends with the 1 px split line (the mockups' .split)
        assert_eq!(f.side.w, M.sidebar_w + SPLIT);
        assert_eq!(f.list.x, f.side.right());
        assert_eq!(f.list.w, M.list_w + SPLIT);
        assert_eq!(f.reader.right(), 1280.0);
        assert_eq!(f.reader.bottom(), 800.0);
        assert_eq!(f.side.y, M.title_h);
        // the content's 1 px top border (the line itself is drawn over the title row's foot)
        assert_eq!((f.content.y, f.list.y, f.reader.y), (M.title_h + CONTENT_TOP, M.title_h + CONTENT_TOP, M.title_h + CONTENT_TOP));
    }

    #[test]
    fn folded_the_sidebar_is_the_strip() {
        let (mut side, list) = splitters(&M);
        side.toggle_collapse(Side::A);
        let f = frame(1280.0, 800.0, &M, &side, &list, None);
        assert_eq!(f.side.w, M.strip_w + SPLIT);
        assert_eq!(f.list.x, M.rail_w + M.strip_w + SPLIT);
        // the saved line keeps the open width and the fold
        let line = side.to_setting();
        assert_eq!(line, format!("a:{};a", (M.sidebar_w + SPLIT) as i64));
        let (mut again, _) = splitters(&M);
        again.apply_setting(&line);
        assert_eq!(again.collapsed(), Some(Side::A));
    }

    #[test]
    fn the_search_field_leaves_the_row_draggable() {
        for w in [700.0, 900.0, 1280.0, 2560.0] {
            let (side, list) = splitters(&M);
            let f = frame(w, 800.0, &M, &side, &list, None);
            let Some(s) = f.search else { continue };
            assert!(caption(w, 2).x - s.right() >= chrome::DRAG_MIN, "{w}");
            assert!(s.w <= M.search_w && s.w >= M.search_min);
            assert!(s.x >= M.mark_w, "never over the app mark");
        }
        // too narrow for a usable field: none
        assert_eq!(search_rect(500.0, &M, 400.0), None);
        // at the usual width it lines up with the list
        assert_eq!(search_rect(1280.0, &M, 284.0).map(|r| r.x), Some(294.0));
        // folding a sidebar of the first width keeps the field at 294; a narrower one lets it follow
        let (mut side, _) = splitters(&M);
        assert_eq!(search_anchor(&M, &side, M.rail_w + M.sidebar_w + SPLIT), 284.0);
        side.toggle_collapse(Side::A);
        assert_eq!(search_anchor(&M, &side, M.rail_w + M.strip_w), 284.0);
        let (mut narrow, _) = splitters(&M);
        narrow.set_position(180.0, 1228.0);
        narrow.toggle_collapse(Side::A);
        assert_eq!(search_anchor(&M, &narrow, M.rail_w + M.strip_w), M.rail_w + M.strip_w - SPLIT);
    }

    #[test]
    fn the_rail_has_views_on_top_and_the_rest_at_the_foot() {
        use RailItem::*;
        let (w, h) = crate::ui::MIN_SIZE;
        let (side, list) = splitters(&M);
        let rail = frame(w, h, &M, &side, &list, None).rail;
        let base = rail_items(rail, &M, false, false);
        for (admin, assistant) in [(false, false), (true, false), (false, true), (true, true)] {
            let items = rail_items(rail, &M, admin, assistant);
            let mut expected = vec![Mail, Calendar, Contacts, Files];
            if admin { expected.push(Admin); }
            if assistant { expected.push(Assistant); }
            expected.extend([Notifications, Settings, Account]);
            assert_eq!(RailItem::all(admin, assistant), expected);
            assert!(items.iter().map(|(item, _)| *item).eq(expected));
            assert!(items.windows(2).all(|pair| pair[0].1.bottom() <= pair[1].1.y));
            assert_eq!(items.last().unwrap().1.bottom(), rail.bottom() - 10.0);
            assert_eq!(items[items.len() - 3..], base[base.len() - 3..]);
        }
        assert!(Admin.is_view() && Calendar.is_view() && !Settings.is_view() && !Assistant.is_view());
    }

    #[test]
    fn sidebar_parts_stack_without_overlap() {
        let side = Rect::new(52.0, 40.0, 233.0, 760.0);
        for (head, meter) in [(false, false), (true, false), (false, true), (true, true)] {
            let p = side_parts(side, &M, head, meter);
            assert!(p.head.bottom() <= p.compose.y && p.compose.bottom() <= p.tree.y && p.tree.bottom() <= p.fold.y);
            assert!(p.fold.bottom() <= p.meter.map(|r| r.y).unwrap_or(side.bottom()));
        }
        // the mockups: Compose at 46 with the head off, 94 with it on; the bar at 786 in an 800 window
        assert_eq!(side_parts(side, &M, false, true).compose.y, 46.0);
        assert_eq!(side_parts(side, &M, true, true).compose.y, 94.0);
        assert_eq!(meter_bar(side_parts(side, &M, false, true).meter.unwrap()).y, 786.0);
        let s = strip_parts(Rect::new(52.0, 40.0, 53.0, 760.0), &M);
        assert!(s.compose.bottom() < s.items.y && s.items.bottom() < s.unfold.y);
        assert_eq!(strip_item(s.items, &M, 1, 0).y - strip_item(s.items, &M, 0, 0).y, M.strip_pitch);
        assert_eq!(strip_item(s.items, &M, 1, 1).y - strip_item(s.items, &M, 0, 0).y, M.strip_pitch + STRIP_BREAK);
        // the mockups: Compose 46..82, the first row at 90, the rows centred at x 75
        assert_eq!((s.compose.y, s.compose.bottom(), s.compose.x, s.compose.w), (46.0, 82.0, 55.0, 40.0));
        assert_eq!(strip_item(s.items, &M, 0, 0).y, 90.0);
    }

    #[test]
    fn saved_sizes_round_trip_and_bad_ones_are_dropped() {
        let s = Saved { window: Some("w".into()), sidebar: Some("a:240;a".into()), list: None, assistant_width: None, compose_window: None };
        assert_eq!(Saved::parse(&s.to_json()), s);
        assert_eq!(Saved::parse("not json"), Saved::default());
        assert_eq!(Saved::parse(r#"{"sidebar": 5, "list": ""}"#), Saved::default());
    }

    #[test]
    fn sizes_are_written_whole_or_not_at_all() {
        let dir = std::env::temp_dir().join(format!("mdmail-layout-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("layout.json");
        std::fs::write(&p, "old").unwrap();
        write_atomic(&p, b"{\"new\":1}").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "{\"new\":1}");
        assert!(!p.with_extension("json.tmp").exists(), "nothing left beside it");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn dpi_resize_feeds_hysteresis_only_the_settled_logical_width() {
    use super::timers::{Timer, Timers};
    use std::time::{Duration, Instant};

    let mut timers = Timers::new();
    let now = Instant::now();
    let mut layout = Responsive::at(768.0);
    let old_pixels = logical_client_size(768, 600, 1.5).0;
    assert!(layout.resized(old_pixels).single);
    if !defer_dpi_resize(&mut timers, true, now) { layout = layout.resized(old_pixels); }
    assert!(!layout.single);

    let resize = now + Duration::from_millis(20);
    let settled = logical_client_size(1152, 900, 1.5).0;
    assert!(defer_dpi_resize(&mut timers, false, resize));
    let due = timers.deadline(Timer::DpiLayout).unwrap();
    assert!(due > now + Timer::DpiLayout.delay());
    assert_eq!(timers.fired(Timer::DpiLayout.name(), due), Some(Timer::DpiLayout));
    assert!(!layout.resized(settled).single);
    assert!(!defer_dpi_resize(&mut timers, false, due));
}
