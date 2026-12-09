//! Drag and drop, and resizable panes.
//!
//! Bulwark: dragging mail onto a folder or tag (mail-app / sidebar drop targets), the folder
//! tree's reorder and re-parent (lib/folder-tree-dnd.ts: drop above or below a folder to put it
//! next to it, onto it to nest it; the new sibling order is written as sortOrder 1..n, see
//! email-store moveMailbox), files dropped onto folders (file-browser), events moved or resized
//! in the day and week grids (15-minute steps), and the resize handles between the panes
//! (components/layout/resize-handle.tsx; ui-store limits: sidebar 180-400, list 240-600;
//! double-click puts a pane back to its default; widths kept per device).
//!
//! The window tracks the pointer and names the drop target; the plans for each drop live here.

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// Whether a message's only folder is already `f` (a move there would change nothing).
pub fn already_in(m: &Value, f: &str) -> bool {
    m["mailboxIds"].as_object().is_some_and(|o| o.len() == 1 && o.contains_key(f))
}

// ---------------- mail onto the sidebar (mail-app / sidebar drop targets) ----------------

/// Where dragged mail lands in the sidebar: a folder (the messages move there) or a tag (they
/// get it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MailDrop { Folder(String), Tag(String) }

/// The drop target of a sidebar row: a folder that holds messages (not a view such as Starred
/// or the unified inbox, and not the folder the list shows, where they are already), or a tag.
/// `open`: the folder the list shows; `is_view`: whether a folder id is a view.
pub fn mail_drop_target(folder: Option<&str>, tag: Option<&str>, open: &str, is_view: impl Fn(&str) -> bool) -> Option<MailDrop> {
    if let Some(t) = tag { return Some(MailDrop::Tag(t.to_string())); }
    let f = folder?;
    if is_view(f) || f == open { return None; }
    Some(MailDrop::Folder(f.to_string()))
}

/// The mail action a drop makes, for the messages `msgs` (as listed): a move leaves out those
/// already only in that folder (from a view over several folders) and is None when that is all
/// of them; a tag is added (`tag:`), or taken off (`untag:`) when every one of them has it
/// already (a second drop undoes the first, as the tag menu's tick does).
pub fn mail_drop_action(t: &MailDrop, msgs: &[Value]) -> Option<(String, Vec<String>)> {
    let id = |m: &Value| m["id"].as_str().map(String::from);
    match t {
        MailDrop::Folder(f) => {
            let ids: Vec<String> = msgs.iter().filter(|m| !already_in(m, f)).filter_map(id).collect();
            (!ids.is_empty()).then(|| (format!("move:{f}"), ids))
        }
        MailDrop::Tag(tag) => {
            let kw = format!("$label:{tag}");
            let all = !msgs.is_empty() && msgs.iter().all(|m| m["keywords"][kw.as_str()] == true);
            let ids: Vec<String> = msgs.iter().filter_map(id).collect();
            (!ids.is_empty()).then(|| (format!("{}:{tag}", if all { "untag" } else { "tag" }), ids))
        }
    }
}

// ---------------- folder tree (folder-tree-dnd.ts) ----------------

fn parent(m: &Value) -> String { m["parentId"].as_str().unwrap_or("").to_string() }
fn id_of(m: &Value) -> String { m["id"].as_str().unwrap_or("").to_string() }

/// Children of `p` in the order the sidebar shows them (role folders first, then sortOrder, name).
fn siblings(list: &[Value], p: &str, pins: &HashSet<String>) -> Vec<String> {
    let mut v: Vec<&Value> = list.iter().filter(|m| parent(m) == p).collect();
    v.sort_by_key(|m| crate::folders::sibling_key(m, pins.contains(&id_of(m))));
    v.into_iter().map(id_of).collect()
}

fn descendants(list: &[Value], root: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut stack = vec![root.to_string()];
    while let Some(p) = stack.pop() {
        for m in list.iter().filter(|m| parent(m) == p) {
            let id = id_of(m);
            if out.insert(id.clone()) { stack.push(id); }
        }
    }
    out
}

/// Mailbox/set patches for dropping folder `drag` onto `target`: `inside` nests it there (last),
/// `before` / `after` put it next to the target under the target's parent. The new parent's
/// children get sortOrder 1..n in their new order; only what changes is written.
pub fn plan_folder_drop(list: &[Value], pins: &HashSet<String>, drag: &str, target: &str, zone: &str) -> Result<Vec<(String, Value)>, String> {
    let by_id: HashMap<String, &Value> = list.iter().map(|m| (id_of(m), m)).collect();
    let Some(d) = by_id.get(drag) else { return Err("That folder is gone".into()) };
    let Some(t) = by_id.get(target) else { return Err("Can't drop it there".into()) };
    if drag == target { return Ok(vec![]); }
    let new_parent = if zone == "inside" { target.to_string() } else { parent(t) };
    if new_parent == drag || descendants(list, drag).contains(&new_parent) {
        return Err("A folder can't go inside itself".into());
    }
    let role = d["role"].as_str().unwrap_or("");
    if !role.is_empty() && new_parent != parent(d) {
        return Err("Special folders (Inbox, Sent, …) stay where they are".into());
    }
    let mut order: Vec<String> = siblings(list, &new_parent, pins).into_iter().filter(|x| x != drag).collect();
    match zone {
        "inside" => order.push(drag.to_string()),
        z => {
            let at = order.iter().position(|x| x == target).unwrap_or(order.len());
            order.insert(if z == "after" { at + 1 } else { at }, drag.to_string());
        }
    }
    let mut patches = vec![];
    for (i, id) in order.iter().enumerate() {
        let m = by_id[id];
        let mut p = serde_json::Map::new();
        let so = (i + 1) as i64;
        // role folders sort by role first, so their sortOrder is never rewritten
        let has_role = !m["role"].as_str().unwrap_or("").is_empty();
        if !has_role && m["sortOrder"].as_i64() != Some(so) { p.insert("sortOrder".into(), json!(so)); }
        if id == drag && parent(m) != new_parent {
            p.insert("parentId".into(), if new_parent.is_empty() { Value::Null } else { json!(new_parent) });
        }
        if !p.is_empty() { patches.push((id.clone(), Value::Object(p))); }
    }
    Ok(patches)
}

// ---------------- calendar (day / week grid) ----------------

/// Minutes per grid step when dragging an event.
pub const STEP_MIN: i64 = 15;

/// New start and duration of an event dragged by `days` columns and `minutes` (moved), or
/// stretched by `minutes` at its end (resized; never under one step).
pub fn moved_event(start: chrono::NaiveDateTime, dur: chrono::Duration, days: i64, minutes: i64, resize: bool) -> (chrono::NaiveDateTime, chrono::Duration) {
    let snap = |m: i64| (m as f64 / STEP_MIN as f64).round() as i64 * STEP_MIN;
    if resize {
        let d = (dur.num_minutes() + snap(minutes)).max(STEP_MIN);
        (start, chrono::Duration::minutes(d))
    } else {
        (start + chrono::Duration::days(days) + chrono::Duration::minutes(snap(minutes)), dur)
    }
}

/// ISO 8601 duration for a whole number of minutes (PT1H30M).
pub fn iso_minutes(m: i64) -> String {
    let (h, mm) = (m / 60, m % 60);
    match (h, mm) { (0, mm) => format!("PT{mm}M"), (h, 0) => format!("PT{h}H"), (h, mm) => format!("PT{h}H{mm}M") }
}

/// CalendarEvent/set arguments for a moved event: with attendees the server sends them the
/// new time (RFC 8984 / JMAP Calendars sendSchedulingMessages), like the answer path does.
pub fn update_args(id: &str, patch: Value, e: &Value) -> Value {
    let attendees = e["participants"].as_object().is_some_and(|p| !p.is_empty());
    let mut a = json!({"update": {id: patch}});
    if attendees { a["sendSchedulingMessages"] = json!(true); }
    a
}

// ---------------- panes ----------------

/// 0 = no width saved: the pane takes the width of the current style (Bento/Nordic).
pub const SIDE_DEFAULT: f32 = 0.0;
pub const LIST_DEFAULT: f32 = 0.0;
pub const SIDE_MIN: f32 = 180.0;
pub const SIDE_MAX: f32 = 400.0;
pub const LIST_MIN: f32 = 240.0;
pub const LIST_MAX: f32 = 600.0;

fn panes_path() -> std::path::PathBuf { crate::config_dir().join("panes.json") }

pub fn clamp_panes(side: f32, list: f32) -> (f32, f32) {
    let ok = |v: f32, lo: f32, hi: f32, d: f32| if v.is_finite() && v > 0.0 { v.clamp(lo, hi) } else { d };
    (ok(side, SIDE_MIN, SIDE_MAX, SIDE_DEFAULT), ok(list, LIST_MIN, LIST_MAX, LIST_DEFAULT))
}

/// The saved pane widths (sidebar, list), clamped; 0 where none is saved.
pub fn load_panes() -> (f32, f32) {
    let v: Value = std::fs::read_to_string(panes_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(json!({}));
    clamp_panes(v["sidebar"].as_f64().unwrap_or(SIDE_DEFAULT as f64) as f32, v["list"].as_f64().unwrap_or(LIST_DEFAULT as f64) as f32)
}

/// Saves the pane widths (clamped) for this device.
pub fn save_panes(side: f32, list: f32) {
    let (s, l) = clamp_panes(side, list);
    let p = panes_path();
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    let _ = std::fs::write(p, json!({"sidebar": s.round(), "list": l.round()}).to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_drops_on_real_folders_and_tags() {
        let view = |f: &str| f.starts_with("__");
        assert_eq!(mail_drop_target(Some("work"), None, "in", view), Some(MailDrop::Folder("work".into())));
        assert_eq!(mail_drop_target(Some("in"), None, "in", view), None, "the folder shown: they are there");
        assert_eq!(mail_drop_target(Some("__starred"), None, "in", view), None, "a view holds nothing");
        assert_eq!(mail_drop_target(None, Some("red"), "in", view), Some(MailDrop::Tag("red".into())));
        assert_eq!(mail_drop_target(None, None, "in", view), None, "a section heading");
        // from Starred, a drop on Inbox moves only what is not in the Inbox alone
        assert_eq!(mail_drop_target(Some("in"), None, "__starred", view), Some(MailDrop::Folder("in".into())));
    }

    #[test]
    fn a_drop_moves_what_is_elsewhere_and_toggles_a_tag() {
        let a = json!({"id": "a", "mailboxIds": {"in": true}, "keywords": {}});
        let b = json!({"id": "b", "mailboxIds": {"work": true}, "keywords": {"$label:red": true}});
        let to = |f: &str| MailDrop::Folder(f.into());
        assert_eq!(mail_drop_action(&to("work"), &[a.clone(), b.clone()]), Some(("move:work".into(), vec!["a".into()])));
        assert_eq!(mail_drop_action(&to("work"), &[b.clone()]), None, "all there already");
        let red = MailDrop::Tag("red".into());
        assert_eq!(mail_drop_action(&red, &[a.clone(), b.clone()]), Some(("tag:red".into(), vec!["a".into(), "b".into()])));
        assert_eq!(mail_drop_action(&red, &[b]), Some(("untag:red".into(), vec!["b".into()])), "all have it: off");
        assert_eq!(mail_drop_action(&red, &[]), None);
    }
    use chrono::NaiveDate;

    #[test]
    fn mail_already_in_target_is_skipped() {
        assert!(already_in(&json!({"mailboxIds": {"in": true}}), "in"));
        assert!(!already_in(&json!({"mailboxIds": {"in": true}}), "a"));
        // in two folders: the move still consolidates it
        assert!(!already_in(&json!({"mailboxIds": {"in": true, "a": true}}), "in"));
        assert!(!already_in(&json!({}), "in"));
    }

    #[test]
    fn tiny_drag_snaps_back_to_no_change() {
        let s = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(9, 0, 0).unwrap();
        let d = chrono::Duration::minutes(60);
        assert_eq!(moved_event(s, d, 0, 5, false), (s, d));
        assert_eq!(moved_event(s, d, 0, -7, true), (s, d));
        assert_ne!(moved_event(s, d, 0, 8, false), (s, d));
    }

    #[test]
    fn move_notifies_attendees_only_when_there_are_some() {
        let p = json!({"start": "2026-01-05T10:00:00"});
        let a = update_args("e1", p.clone(), &json!({"participants": {"x": {"email": "a@b"}}}));
        assert_eq!(a["sendSchedulingMessages"], true);
        assert_eq!(a["update"]["e1"], p);
        let a = update_args("e1", p.clone(), &json!({"participants": {}}));
        assert!(a.get("sendSchedulingMessages").is_none());
        assert!(update_args("e1", p, &json!({})).get("sendSchedulingMessages").is_none());
    }

    fn tree() -> Vec<Value> {
        vec![
            json!({"id": "in", "name": "Inbox", "role": "inbox", "parentId": null, "sortOrder": 0}),
            json!({"id": "a", "name": "Alpha", "parentId": null, "sortOrder": 1}),
            json!({"id": "b", "name": "Beta", "parentId": null, "sortOrder": 2}),
            json!({"id": "c", "name": "Gamma", "parentId": null, "sortOrder": 3}),
            json!({"id": "a1", "name": "Child", "parentId": "a", "sortOrder": 1}),
            json!({"id": "a11", "name": "Grandchild", "parentId": "a1", "sortOrder": 1}),
        ]
    }

    #[test]
    fn reorder_among_siblings() {
        // Gamma before Alpha: Inbox stays first (role folders lead) and its sortOrder is left alone
        let p = plan_folder_drop(&tree(), &HashSet::new(), "c", "a", "before").unwrap();
        assert_eq!(p, vec![
            ("c".to_string(), json!({"sortOrder": 2})),
            ("a".to_string(), json!({"sortOrder": 3})),
            ("b".to_string(), json!({"sortOrder": 4})),
        ]);
        // Alpha after Beta
        let p = plan_folder_drop(&tree(), &HashSet::new(), "a", "b", "after").unwrap();
        assert!(p.contains(&("a".to_string(), json!({"sortOrder": 3}))));
        assert!(p.contains(&("c".to_string(), json!({"sortOrder": 4}))));
        // Beta keeps its place: nothing written for it
        assert!(!p.iter().any(|x| x.0 == "b"));
        // no-op drop
        assert!(plan_folder_drop(&tree(), &HashSet::new(), "a", "a", "inside").unwrap().is_empty());
    }

    #[test]
    fn reparent() {
        // Beta into Gamma: becomes its only child
        let p = plan_folder_drop(&tree(), &HashSet::new(), "b", "c", "inside").unwrap();
        assert_eq!(p, vec![("b".to_string(), json!({"sortOrder": 1, "parentId": "c"}))]);
        // the grandchild out to the top level, after Beta
        let p = plan_folder_drop(&tree(), &HashSet::new(), "a11", "b", "after").unwrap();
        let mine = p.iter().find(|x| x.0 == "a11").unwrap();
        assert_eq!(mine.1["parentId"], Value::Null);
        assert_eq!(mine.1["sortOrder"], 4);
    }

    #[test]
    fn refuses_cycles_and_moving_special_folders() {
        assert!(plan_folder_drop(&tree(), &HashSet::new(), "a", "a11", "inside").is_err());
        assert!(plan_folder_drop(&tree(), &HashSet::new(), "a", "a1", "after").is_err());
        assert!(plan_folder_drop(&tree(), &HashSet::new(), "in", "a", "inside").is_err());
        // reordering Inbox among the top level is fine
        assert!(plan_folder_drop(&tree(), &HashSet::new(), "in", "b", "after").is_ok());
        assert!(plan_folder_drop(&tree(), &HashSet::new(), "zz", "a", "inside").is_err());
    }

    #[test]
    fn event_moves_snap_to_quarters() {
        let s = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap().and_hms_opt(9, 0, 0).unwrap();
        let d = chrono::Duration::minutes(60);
        let (ns, nd) = moved_event(s, d, 1, 37, false);
        assert_eq!(ns.format("%Y-%m-%d %H:%M").to_string(), "2026-11-17 09:30");
        assert_eq!(nd, d);
        let (ns, nd) = moved_event(s, d, 0, -52, false);
        assert_eq!(ns.format("%H:%M").to_string(), "08:15");
        assert_eq!(nd, d);
        let (_, nd) = moved_event(s, d, 0, 22, true);
        assert_eq!(nd.num_minutes(), 75);
        let (_, nd) = moved_event(s, d, 0, -200, true);
        assert_eq!(nd.num_minutes(), STEP_MIN);
        assert_eq!(iso_minutes(90), "PT1H30M");
        assert_eq!(iso_minutes(120), "PT2H");
        assert_eq!(iso_minutes(15), "PT15M");
    }

    #[test]
    fn pane_limits() {
        assert_eq!(clamp_panes(100.0, 900.0), (SIDE_MIN, LIST_MAX));
        assert_eq!(clamp_panes(250.0, 300.0), (250.0, 300.0));
        assert_eq!(clamp_panes(f32::NAN, 0.0), (SIDE_DEFAULT, LIST_DEFAULT));
        // nothing saved: the style decides the width
        assert_eq!(clamp_panes(0.0, -5.0), (0.0, 0.0));
    }
}
