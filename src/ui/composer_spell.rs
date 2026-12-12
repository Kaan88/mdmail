//! The composer's spelling snapshot. Only the worker talks to the dictionary.
// ime: its text areas only measure the body for the spelling marks, they are never typed in
use mdshared_ui::{gfx::{Gfx, Painter, Rect, Rgb}, textarea::{Area, TextArea}};
use std::{ops::Range, sync::{Arc, Condvar, Mutex, OnceLock}};

pub const TIMER: &str = "mdmail.compose.spelling";
pub const DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(180);

type Revision = (u64, u64);

#[derive(Default, Clone)]
pub struct Checked {
    pub text: Arc<str>,
    pub issues: Arc<[Range<usize>]>,
    pub revision: Revision,
    pub(super) quote_regions: Arc<[String]>,
    names: Arc<crate::rte::spell::Names>,
    context: u64,
}

#[derive(Default)]
pub struct Spelling {
    pub wanted: Checked,
    pub checked: Checked,
    body_revision: u64,
    wanted_body: Option<u64>,
    disabled: bool,
    cached_names: Option<(u64, Arc<crate::rte::spell::Names>)>,
    views: std::collections::VecDeque<(View, Vec<Mark>)>,
}

#[derive(PartialEq)]
struct View {
    area: Rect,
    size: f32,
    scale: f32,
    // The document caret and its painted position identify where the text sits in the view,
    // even when the viewport is too short for a scrollbar or its thumb has not moved a pixel.
    caret: (usize, Rect),
}

struct Mark {
    issue: usize,
    rect: Rect,
    underline: Rect,
    path: Vec<(f32, f32)>,
}

type Job = Box<dyn FnOnce() + Send>;
type Queue = (Mutex<Option<Job>>, Condvar);

/// At most one waiting check. New input replaces a queued check from the same window.
pub fn submit(job: impl FnOnce() + Send + 'static) {
    static QUEUE: OnceLock<Arc<Queue>> = OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let queue: Arc<Queue> = Arc::default();
        let worker = queue.clone();
        std::thread::spawn(move || loop {
            let mut slot = worker.0.lock().unwrap_or_else(|e| e.into_inner());
            while slot.is_none() { slot = worker.1.wait(slot).unwrap_or_else(|e| e.into_inner()); }
            let job = slot.take().unwrap();
            drop(slot);
            job();
        });
        queue
    });
    *queue.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(job));
    queue.1.notify_one();
}

impl Spelling {
    pub fn want(&mut self, context: u64) -> bool {
        if !crate::settings::bool_pref("spellCheck", true) {
            self.disable();
            return false;
        }
        self.disabled = false;
        let revision = crate::rte::spell::revision();
        if self.wanted_body == Some(self.body_revision) && self.wanted.revision == revision && self.wanted.context == context { return false; }
        self.wanted_body = Some(self.body_revision);
        self.wanted = Checked { revision, context, ..Checked::default() };
        self.invalidate();
        true
    }

    pub fn disable(&mut self) -> bool {
        if self.disabled { return false; }
        self.disabled = true;
        self.wanted_body = None;
        self.checked = Checked::default();
        self.wanted = Checked::default();
        self.invalidate();
        true
    }

    pub fn cached_names(&self) -> Option<Arc<crate::rte::spell::Names>> {
        self.cached_names.as_ref().filter(|(key, _)| *key == self.wanted.context).map(|(_, names)| names.clone())
    }

    pub fn snapshot(&mut self, text: &str, names: Arc<crate::rte::spell::Names>) -> Checked {
        self.wanted.text = Arc::from(text);
        self.wanted.names = names.clone();
        self.cached_names = Some((self.wanted.context, names));
        self.wanted.clone()
    }

    pub fn accept(&mut self, result: Checked) -> bool {
        if !self.matches(&result) { return false; }
        self.checked = result;
        self.invalidate();
        true
    }

    pub fn matches(&self, result: &Checked) -> bool {
        self.wanted_body == Some(self.body_revision) && self.wanted.revision == result.revision
            && self.wanted.context == result.context
            && Arc::ptr_eq(&self.wanted.text, &result.text)
    }

    pub fn rearm(&mut self) { self.wanted_body = None; }

    pub fn body_changed(&mut self) { self.body_revision = self.body_revision.wrapping_add(1); }

    fn invalidate(&mut self) { self.views.clear(); }

    pub fn pending(&self) -> bool { !self.disabled && !self.matches(&self.checked) }

    pub fn issues(&self) -> &[Range<usize>] {
        if self.matches(&self.checked) { &self.checked.issues } else { &[] }
    }

    pub fn at(&self, x: f32, y: f32) -> Option<Range<usize>> {
        let hit = self.views.front()?.1.iter().find(|m| m.rect.contains(x, y))?;
        self.issues().get(hit.issue).cloned()
    }

    pub fn draw(&mut self, p: &mut Painter, body: &mut TextArea, area: Area, caret: Option<Rect>, ink: Rgb) {
        if body.preedit().is_some() { return; }
        self.draw_mapped(p, area, caret.map(|rect| (body.caret().0, rect)), ink, |gfx, issues| {
            let range = visible_issues(issues, body.visible_range(gfx, area));
            (range.start, body.range_rects_many(gfx, area, &issues[range]))
        });
    }

    pub(super) fn draw_mapped(&mut self, p: &mut Painter, area: Area, caret: Option<(usize, Rect)>, ink: Rgb,
        geometry: impl FnOnce(&mut Gfx, &[Range<usize>]) -> (usize, Vec<Vec<Rect>>)) {
        if self.issues().is_empty() { return; }
        let Some(caret) = caret else { self.invalidate(); return; };
        let view = View { area: area.rect, size: area.size, scale: p.scale, caret };
        let existing = self.views.iter().position(|(key, _)| *key == view);
        match existing {
            Some(0) => {}
            Some(i) => {
                if let Some(view) = self.views.remove(i) { self.views.push_front(view); }
            }
            None => {
                let mut marks = Vec::new();
                let (first, rects) = geometry(p.gfx, &self.checked.issues);
                for (i, word) in rects.into_iter().enumerate() {
                    collect_word(p.px(), area, first + i, word, &mut marks);
                }
                self.views.push_front((view, marks));
                self.views.truncate(4);
            }
        }
        let clip = p.clip(area.rect);
        for mark in &self.views[0].1 {
            let (left, top, right, bottom) = p.dev_rect(mark.underline);
            if left < clip.2 && top < clip.3 && right > clip.0 && bottom > clip.1 {
                p.polygon(&mark.path, ink);
            }
        }
        p.restore(clip);
    }
}

pub(super) fn visible_issues(issues: &[Range<usize>], visible: Range<usize>) -> Range<usize> {
    if visible.is_empty() { return 0..0; }
    let first = issues.partition_point(|issue| issue.end <= visible.start);
    let end = issues.partition_point(|issue| issue.start < visible.end);
    first..end
}

fn collect_word(px: f32, area: Area, issue: usize, rects: Vec<Rect>, out: &mut Vec<Mark>) {
    for rect in rects {
        if rect.bottom() <= area.rect.y || rect.y >= area.rect.bottom() { continue; }
        let left = rect.x.max(area.rect.x);
        let right = rect.right().min(area.rect.right());
        if right <= left { continue; }
        let text_height = (area.size * 1.33).min(rect.h);
        let y = ((rect.y + (rect.h + text_height) / 2.0) / px).round() * px;
        let steps = ((right - left) / (2.0 * px)).ceil().max(1.0) as usize;
        let point = |i: usize| (left + (right - left) * i as f32 / steps as f32, y + (i % 2) as f32 * 1.5 * px);
        let mut path: Vec<_> = (0..=steps).map(point).collect();
        path.extend((0..=steps).rev().map(|i| { let (x, y) = point(i); (x, y + 1.6 * px) }));
        let underline = Rect::new(left, y, right - left, 3.2 * px);
        out.push(Mark { issue, rect, underline, path });
    }
}

const CONTEXT: usize = 256;
const CHUNK: usize = 2048;

/// Use whitespace near the edit, and a paragraph edge if it is closer. Very long
/// paragraphs are rechecked only locally. Previous ranges outside that region survive.
fn context_start(text: &str, at: usize) -> usize {
    let floor = text.floor_char_boundary(at.saturating_sub(CONTEXT));
    let head = &text[floor..at];
    if let Some(i) = head.rfind('\n') { return floor + i + 1; }
    if floor == 0 { return 0; }
    head.find(char::is_whitespace).map(|i| floor + i)
        .or_else(|| text[..floor].rfind(char::is_whitespace)).unwrap_or(0)
}

fn context_end(text: &str, at: usize) -> usize {
    let ceiling = text.ceil_char_boundary((at + CONTEXT).min(text.len()));
    let tail = &text[at..ceiling];
    if let Some(i) = tail.find('\n') { return at + i; }
    if ceiling == text.len() { return ceiling; }
    tail.rfind(char::is_whitespace).map(|i| at + i)
        .or_else(|| text[ceiling..].find(char::is_whitespace).map(|i| ceiling + i)).unwrap_or(text.len())
}

fn check_region(text: &str, check: &mut impl FnMut(&str) -> Vec<(usize, usize)>) -> Vec<Range<usize>> {
    let mut result = Vec::new();
    let mut offset = 0;
    for line in text.split('\n') {
        let mut rest = line;
        let mut start = offset;
        while !rest.is_empty() {
            let cut = if rest.len() <= CHUNK { rest.len() } else {
                let limit = rest.floor_char_boundary(CHUNK);
                rest[..limit].rfind(char::is_whitespace).filter(|i| *i > 0).unwrap_or_else(|| {
                    rest[limit..].find(char::is_whitespace).map_or(rest.len(), |i| limit + i)
                })
            };
            if cut <= CHUNK {
                result.extend(check(&rest[..cut]).into_iter().map(|(a,b)| start + a..start + b));
            }
            let next = rest[cut..].trim_start_matches(char::is_whitespace);
            start += rest.len() - next.len();
            rest = next;
        }
        offset += line.len() + 1;
    }
    result
}

fn update(before: &Checked, next: &mut Checked, mut check: impl FnMut(&str) -> Vec<(usize, usize)>) {
    let text = next.text.as_ref();
    let names_changed = !Arc::ptr_eq(&before.names, &next.names) && before.names != next.names;
    if before.revision != next.revision || names_changed || before.text.is_empty() {
        next.issues = check_region(text, &mut check).into();
        return;
    }
    if before.text == next.text {
        next.issues = before.issues.clone();
        return;
    }
    let (start, old_end, new_end) = crate::rte::quote::edit_region(&before.text, text);
    let from = context_start(text, start);
    let to = context_end(text, new_end);
    let old_to = old_end + (to - new_end);
    let left = before.issues.partition_point(|r| r.end <= from);
    let right = before.issues.partition_point(|r| r.start < old_to);
    let mut issues = before.issues[..left].to_vec();
    issues.extend(check_region(&text[from..to], &mut check).into_iter().map(|r| from + r.start..from + r.end));
    issues.extend(before.issues[right..].iter().map(|r| {
        (r.start - old_to + to)..(r.end - old_to + to)
    }));
    next.issues = issues.into();
}

pub fn check(before: &Checked, mut next: Checked) -> Checked {
    if crate::settings::bool_pref("spellCheck", true) {
        let mut quoted = crate::rte::spell::Names::new();
        crate::rte::spell::add_marked_quoted_senders(&mut quoted, &next.text);
        for region in next.quote_regions.iter() { crate::rte::spell::add_quoted_senders(&mut quoted, region); }
        if quoted.iter().any(|name| !next.names.contains(name)) {
            Arc::make_mut(&mut next.names).extend(quoted);
        }
        let names = next.names.clone();
        update(before, &mut next, |text| crate::rte::spell::misspelled(text, &names));
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn third_review_42_04_rich_quote_structure_reaches_the_spelling_worker() {
        use crate::rte::model::{Block, Doc, Kind};
        let _rich = crate::compose::RichEditorScope::enabled();
        let quote = Block::with_text(Kind::Quote, "From: Niamh", Default::default());
        crate::rte::set_doc(Doc { blocks: vec![Block::para("From: Invented"), quote, Block::para("Reply to Niamh.")] });
        let mut composer = crate::ui::composer::Composer::new("Reply", "", &Default::default());
        assert!(composer.rich_body_active());
        let result = check(&Checked::default(), composer.spelling_snapshot(None));
        assert!(result.names.contains("niamh"));
        assert!(!result.names.contains("invented"));
    }

    #[test]
    fn rereview_42_08_only_quoted_from_headers_add_spelling_names() {
        let text = "From: Invented\n\n> From: Niamh\n> This note is quoted.";
        let result = check(&Checked::default(), Checked { text: Arc::from(text), ..Default::default() });
        assert!(result.names.contains("niamh"));
        assert!(!result.names.contains("invented"));
    }

    #[test]
    fn review_42_11_disabled_spelling_does_not_queue_a_snapshot() {
        let _scope = crate::settings::CacheScope::new();
        let mut prefs = crate::settings::Settings::load();
        prefs.prefs.insert("spellCheck".into(), serde_json::json!(false));
        prefs.save();
        let mut spelling = Spelling::default();
        assert!(!spelling.want(1));
        assert!(!spelling.pending());
    }

    #[test]
    fn a_change_to_known_names_rechecks_unchanged_text_and_rejects_a_stale_result() {
        let mut spelling = Spelling::default();
        let text = "Please ask Eilidh.";
        assert!(spelling.want(1));
        let mut old = spelling.snapshot(text, Default::default());
        update(&Checked::default(), &mut old, |_| vec![(11, 17)]);
        assert!(spelling.accept(old.clone()));
        assert!(spelling.want(2));
        assert!(!spelling.accept(old.clone()));
        let mut next = spelling.snapshot(text, Arc::new(["eilidh".into()].into_iter().collect()));
        update(&old, &mut next, |_| Vec::new());
        assert!(spelling.accept(next));
        assert!(spelling.issues().is_empty());
    }

    #[test]
    fn scrolled_spelling_marks_keep_their_original_issue_indexes() {
        use mdshared_ui::{gfx::{Face, Gfx}, textarea::Outcome};
        let text = "mispelled words on wrapped lines. ".repeat(100);
        let mut body = TextArea::with_text(&text);
        let area = Area::new(Rect::new(0.0, 0.0, 170.0, 80.0), Face::Ui, 14.0, 1.0);
        let mut gfx = Gfx::new();
        assert_eq!(body.wheel(&mut gfx, area, (40.0, 40.0), (0.0, -250.0)), Outcome::Redraw);
        let mut spelling = Spelling::default();
        assert!(spelling.want(0));
        let mut checked = spelling.snapshot(&text, Default::default());
        checked.issues = text.match_indices("mispelled").map(|(at, word)| at..at + word.len()).collect();
        assert!(spelling.accept(checked));
        let mut bmp = mdshared_text::Bitmap::new(170, 80);
        let caret = body.caret_rect(&mut gfx, area);
        spelling.draw(&mut Painter::new(&mut bmp, &mut gfx, 1.0), &mut body, area, caret, [255, 0, 0]);
        let marks = &spelling.views[0].1;
        assert!(marks.first().is_some_and(|mark| mark.issue > 0));
        let mut expected = Vec::new();
        for (i, issue) in spelling.issues().iter().enumerate() {
            collect_word(1.0, area, i, body.range_rects(&mut gfx, area, issue.clone()), &mut expected);
        }
        assert_eq!(
            marks.iter().map(|m| (m.issue, m.rect)).collect::<Vec<_>>(),
            expected.iter().map(|m| (m.issue, m.rect)).collect::<Vec<_>>(),
        );
    }

    #[test]
    fn short_viewport_scroll_moves_spelling_marks_without_a_scrollbar() {
        use mdshared_ui::{gfx::{Face, Gfx}, textarea::Outcome, theme::LIGHT};
        let text = "mispelled\nrecieved\nhirring";
        let mut body = TextArea::with_text(text);
        let area = Area::new(Rect::new(0.0, 0.0, 170.0, 18.0), Face::Ui, 14.0, 1.0);
        let mut gfx = Gfx::new();
        let mut bmp = mdshared_text::Bitmap::new(170, 18);
        let mut spelling = Spelling::default();
        assert!(spelling.want(0));
        let mut checked = spelling.snapshot(text, Default::default());
        checked.issues = vec![0..9, 10..18, 19..26].into();
        assert!(spelling.accept(checked));

        let draw = |body: &mut TextArea, spelling: &mut Spelling, bmp: &mut mdshared_text::Bitmap, gfx: &mut Gfx| {
            let mut painter = Painter::new(bmp, gfx, 1.0);
            let caret = body.draw(&mut painter, area, &mdshared_ui::textarea::AreaColors::from_palette(&LIGHT), true, false);
            let bars = body.bars(painter.gfx, area);
            assert_eq!(bars, (None, None));
            spelling.draw(&mut painter, body, area, caret, LIGHT.danger);
        };
        draw(&mut body, &mut spelling, &mut bmp, &mut gfx);
        assert_eq!(spelling.views[0].1[0].issue, 0);
        assert_eq!(body.wheel(&mut gfx, area, (40.0, 8.0), (0.0, -24.0)), Outcome::Redraw);
        draw(&mut body, &mut spelling, &mut bmp, &mut gfx);
        assert_eq!(spelling.views[0].1[0].issue, 1);
        let top = spelling.views[0].1[0].rect.y;
        assert_eq!(body.wheel(&mut gfx, area, (40.0, 8.0), (0.0, -2.0)), Outcome::Redraw);
        draw(&mut body, &mut spelling, &mut bmp, &mut gfx);
        assert_eq!(spelling.views[0].1[0].issue, 1);
        assert_eq!(spelling.views[0].1[0].rect.y, top - 2.0);
    }
    #[test]
    fn a_long_paragraph_edit_rechecks_only_surrounding_words() {
        let original = "mispelled correctly ".repeat(6_000);
        let mut old = Checked { text: Arc::from(original.as_str()), ..Default::default() };
        let checker = |s: &str| s.match_indices("mispelled").map(|(i, word)| (i, i + word.len())).collect();
        update(&Checked::default(), &mut old, checker);
        let at = 3_000 * "mispelled correctly ".len();
        let mut changed = original.clone();
        changed.replace_range(at..at + "mispelled".len(), "misspelled");
        let mut new = Checked { text: Arc::from(changed.as_str()), ..Default::default() };
        let mut checked = 0;
        update(&old, &mut new, |s| { checked += s.len(); checker(s) });
        assert!(checked < 600, "checked {checked} bytes of a long paragraph");
        assert_eq!(new.issues.len(), 5_999);
        assert!(new.issues.iter().all(|r| &new.text[r.clone()] == "mispelled"));
    }
}
