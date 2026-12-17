//! The message pages the reader's view keeps to show again at once (c18-switch-speed).
//!
//! The view's shell (`mailview.rs` SHELL_JS `prep`, `swap`, `tag`, `retain`) can keep a few
//! message frames hidden besides the one on screen, laid out with their pictures decoded: the
//! message switched away from, and the neighbours of the open one made ahead. Switching to one
//! of them swaps it in within the same task, over the message on screen: no frame of the bare
//! ground, no half-laid-out page, nothing sent to the view but its number.
//!
//! This list is the app's side of that: which pages the shell holds, under which numbers, and
//! which of them are laid out. The app owns the decisions (the shell keeps exactly what each
//! call says), so the two never disagree; a page the shell does not have after all answers
//! `miss` and is sent whole again.
//!
//! Bounds: [`KEEP`] pages besides the one on screen, none whose HTML is over [`KEEP_HTML_MAX`],
//! and [`KEEP_HTML_TOTAL`] of HTML for all of them; the oldest goes first. The one page an open
//! waits for (`stage`) is made whatever its size and counts towards none of them until it shows;
//! it is not kept after that unless it fits. A page is known by its
//! row and a hash of everything the shell is given for it (the document with its policy, colour
//! and sandbox, the search terms), so a message shown in other colours, with its pictures let in
//! or as plain text is another page and never the kept one. What the body cache drops (a message
//! deleted, moved, or every message at sign-out) goes from here too (`sweep`, `generation`).
use std::hash::{Hash, Hasher};

/// How many pages the view keeps besides the one on screen.
pub const KEEP: usize = 4;
/// A page whose HTML is longer is not kept.
pub const KEEP_HTML_MAX: usize = 6 << 20;
/// The kept pages' HTML together.
pub const KEEP_HTML_TOTAL: usize = 16 << 20;

/// A page: its row (the message as the list knows it) and what the shell is given for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub row: String,
    hash: u64,
    len: usize,
}

impl Key {
    /// The page of `row`: `html` with `script` (our script runs in it), on `bg`, with the search
    /// terms `terms` highlighted.
    pub fn of(row: &str, html: &str, script: bool, bg: &str, terms: &[String]) -> Key {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        html.hash(&mut h);
        script.hash(&mut h);
        bg.hash(&mut h);
        terms.hash(&mut h);
        Key { row: row.to_string(), hash: h.finish(), len: html.len() }
    }
}

#[derive(Clone, Debug)]
struct Entry {
    pid: u64,
    key: Key,
    /// Laid out (shown before, or made ahead and reported `prepped`).
    ready: bool,
    /// Its height (CSS px) and whether it is wider than its view, when known, and the layout
    /// (view width and scale, [`layout`]) they were measured at.
    measure: Option<(f32, bool, u64)>,
    /// The page an open waits for: outside the bounds until it shows.
    staged: bool,
}

/// What a page's measurements depend on: the width of its view (logical px) and the window's
/// scale. A page measured at another layout is measured again once it shows.
pub fn layout(width: f32, scale: f32) -> u64 {
    (u64::from(width.round().max(0.0) as u32) << 32) | u64::from(scale.to_bits())
}

/// What a show of a page does in the shell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Plan {
    /// The page is kept as `pid`: swapped in (at once when `ready`).
    Swap { pid: u64, ready: bool, measure: Option<(f32, bool)> },
    /// A new frame, kept as `pid` once it leaves the screen.
    Build { pid: u64 },
}

/// The pages the view holds: the one on screen and the kept ones (oldest first).
#[derive(Debug, Default)]
pub struct Pages {
    next: u64,
    kept: Vec<Entry>,
    /// The page on screen (or on its way there); `revealed` once it showed.
    cur: Option<(Entry, bool)>,
    /// The body cache's generation the pages belong to.
    gen: u64,
    /// A page that showed is not kept once it leaves (Servo, `set_keep_shown`).
    no_shown: bool,
}

impl Pages {
    fn pid(&mut self) -> u64 { self.next += 1; self.next }

    /// The number of the page on screen.
    pub fn cur_pid(&self) -> Option<u64> { self.cur.as_ref().map(|(e, _)| e.pid) }

    /// The numbers of the kept pages (what the shell is told to keep).
    pub fn kept(&self) -> Vec<u64> { self.kept.iter().map(|e| e.pid).collect() }

    /// Its measurements when they were taken at `layout`.
    fn measured_at(e: &Entry, layout: u64) -> Option<(f32, bool)> {
        e.measure.filter(|m| m.2 == layout).map(|m| (m.0, m.1))
    }

    /// The kept page for `key`, laid out: its number.
    pub fn ready(&self, key: &Key) -> Option<u64> {
        self.kept.iter().find(|e| e.key == *key && e.ready).map(|e| e.pid)
    }

    /// Whether `key` is kept (laid out or still laying out) or on screen.
    pub fn has(&self, key: &Key) -> bool {
        self.kept.iter().any(|e| e.key == *key) || self.cur.as_ref().is_some_and(|(e, _)| e.key == *key)
    }

    /// The number of `key`'s page when it is kept (laid out or still laying out).
    pub fn pid_of(&self, key: &Key) -> Option<u64> {
        self.kept.iter().find(|e| e.key == *key).map(|e| e.pid)
    }

    /// The rows of the kept pages and of the page on screen (which is kept once it leaves).
    pub fn rows(&self) -> Vec<String> {
        self.kept.iter().map(|e| e.key.row.clone()).chain(self.cur.as_ref().map(|(e, _)| e.key.row.clone())).collect()
    }

    /// How many pages are kept (not counting the one on screen).
    pub fn len(&self) -> usize { self.kept.len() }

    /// The HTML of all kept pages, in bytes.
    pub fn html_bytes(&self) -> usize { self.kept.iter().filter(|e| !e.staged).map(|e| e.key.len).sum() }

    /// A page is shown (`key`; None: one that is not kept, such as a file or a page with no row)
    /// at `layout`. The page on screen before is kept once it leaves, if it showed (one replaced
    /// while it laid out is dropped by the shell) and `still` says its message is still there,
    /// with `measure` (its last height and width, at `layout`). Answers how the shell shows it
    /// and the pages it keeps from now on.
    pub fn show(&mut self, key: Option<Key>, measure: Option<(f32, bool)>, layout: u64, still: impl Fn(&str) -> bool) -> (Option<Plan>, Vec<u64>) {
        // the very page on screen shown again (the shell makes a new frame over it): not kept twice
        let same = matches!((&self.cur, &key), (Some((e, _)), Some(k)) if e.key == *k);
        if let Some((mut prev, revealed)) = self.cur.take() {
            if revealed && !same && !self.no_shown && prev.key.len <= KEEP_HTML_MAX && still(&prev.key.row) {
                prev.ready = true;
                prev.staged = false;
                prev.measure = measure.map(|(h, w)| (h, w, layout)).or(prev.measure);
                self.kept.push(prev);
            }
        }
        let plan = key.map(|key| {
            // another page of the same row (other colours, pictures let in) replaces the one kept
            let (entry, plan) = match self.kept.iter().position(|e| e.key == key) {
                Some(i) => {
                    let mut e = self.kept.remove(i);
                    let plan = Plan::Swap { pid: e.pid, ready: e.ready, measure: Self::measured_at(&e, layout) };
                    e.staged = false;
                    (e, plan)
                }
                None => {
                    let pid = self.pid();
                    (Entry { pid, key, ready: false, measure: None, staged: false }, Plan::Build { pid })
                }
            };
            self.kept.retain(|e| e.key.row != entry.key.row);
            self.cur = Some((entry, false));
            plan
        });
        self.trim();
        (plan, self.kept())
    }

    /// The page on screen showed (its `revealed`).
    pub fn revealed(&mut self) {
        if let Some((_, r)) = self.cur.as_mut() { *r = true; }
    }

    /// A page to make ahead: its number and the pages kept from then on; None when it is kept or
    /// on screen already, or too large to keep.
    pub fn prep(&mut self, key: Key) -> Option<(u64, Vec<u64>)> { self.prep_as(key, false) }

    /// The page an open waits for, made whatever its size (see the bounds above): its number and
    /// the pages kept from then on; None when it is kept or on screen already.
    pub fn stage(&mut self, key: Key) -> Option<(u64, Vec<u64>)> { self.prep_as(key, true) }

    /// The page an open waited for will not show (another open came): back under the bounds.
    pub fn unstage(&mut self) -> Option<Vec<u64>> {
        if !self.kept.iter().any(|e| e.staged) { return None; }
        for e in self.kept.iter_mut() { e.staged = false; }
        self.trim();
        Some(self.kept())
    }

    fn prep_as(&mut self, key: Key, staged: bool) -> Option<(u64, Vec<u64>)> {
        if (!staged && key.len > KEEP_HTML_MAX) || self.has(&key) { return None; }
        let pid = self.pid();
        self.kept.push(Entry { pid, key, ready: false, measure: None, staged });
        self.trim();
        // trimmed at once (the bounds are smaller than this one page and the others together)
        self.kept.iter().any(|e| e.pid == pid).then(|| (pid, self.kept()))
    }

    /// The page made ahead as `pid` is laid out: its height and width at `layout`.
    pub fn prepped(&mut self, pid: u64, measure: (f32, bool), layout: u64) -> bool {
        match self.kept.iter_mut().find(|e| e.pid == pid) {
            Some(e) => { e.ready = true; e.measure = Some((measure.0, measure.1, layout)); true }
            None => false,
        }
    }

    /// The row of the page made ahead as `pid`.
    pub fn row_of(&self, pid: u64) -> Option<&str> {
        self.kept.iter().find(|e| e.pid == pid).map(|e| e.key.row.as_str())
    }

    /// Whether a page that showed is kept once it leaves (else only pages made ahead are; the
    /// shell is told the same, `keepShown`).
    pub fn set_keep_shown(&mut self, on: bool) { self.no_shown = !on; }

    /// Page `pid` is no longer in the view (it showed and left where shown pages are not kept, or
    /// it could not go on screen): never kept, never swapped in.
    pub fn forget(&mut self, pid: u64) {
        self.kept.retain(|e| e.pid != pid);
        if self.cur.as_ref().is_some_and(|(e, _)| e.pid == pid) { self.cur = None; }
    }

    /// The kept pages go (they can never show again: the colours changed); the one on screen stays.
    pub fn drop_kept(&mut self) { self.kept.clear(); }

    /// The shell holds nothing any more (a blank view, a new shell, a `miss`).
    pub fn clear(&mut self) {
        self.kept.clear();
        self.cur = None;
    }

    /// The kept pages of the rows `still` says no longer hold (the body cache dropped their
    /// message): gone. The pages kept from then on when that changed anything.
    pub fn sweep(&mut self, still: impl Fn(&str) -> bool) -> Option<Vec<u64>> {
        let n = self.kept.len();
        self.kept.retain(|e| still(&e.key.row));
        (self.kept.len() != n).then(|| self.kept())
    }

    /// The body cache's generation is `gen`: another one (a sign-out) drops every page kept for
    /// the one before. True when it did.
    pub fn generation(&mut self, gen: u64) -> bool {
        if self.gen == gen { return false; }
        self.gen = gen;
        let had = !self.kept.is_empty();
        self.kept.clear();
        had
    }

    fn trim(&mut self) {
        self.kept.retain(|e| e.staged || e.key.len <= KEEP_HTML_MAX);
        while self.kept.iter().filter(|e| !e.staged).count() > KEEP || self.html_bytes() > KEEP_HTML_TOTAL {
            let Some(i) = self.kept.iter().position(|e| !e.staged) else { break };
            self.kept.remove(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(row: &str, html: &str) -> Key { Key::of(row, html, false, "#fff", &[]) }

    const L: u64 = 7;

    impl Pages {
        /// A show at the tests' layout, every message still there.
        fn show_t(&mut self, key: Option<Key>, measure: Option<(f32, bool)>) -> (Option<Plan>, Vec<u64>) { self.show(key, measure, L, |_| true) }
    }

    /// Shown, then left: a page is kept, and showing it again swaps the kept frame in (laid out).
    #[test]
    fn a_page_left_is_kept_and_swapped_back_in() {
        let mut p = Pages::default();
        let (a, _) = p.show_t(Some(key("A", "<p>a</p>")), None);
        assert!(matches!(a, Some(Plan::Build { .. })));
        p.revealed();
        let (b, kept) = p.show_t(Some(key("B", "<p>b</p>")), Some((900.0, false)));
        assert!(matches!(b, Some(Plan::Build { .. })));
        assert_eq!(kept.len(), 1, "A is kept once B shows");
        p.revealed();
        let (again, kept) = p.show_t(Some(key("A", "<p>a</p>")), Some((400.0, true)));
        let Some(Plan::Swap { ready, measure, .. }) = again else { panic!("{again:?}") };
        assert!(ready, "a page that showed is laid out");
        assert_eq!(measure, Some((900.0, false)), "with the height it had");
        assert_eq!(kept.len(), 1, "B kept, A on screen");
    }

    /// A page replaced before it showed is dropped by the shell, so it is not counted as kept.
    #[test]
    fn a_page_replaced_while_laying_out_is_not_kept() {
        let mut p = Pages::default();
        p.show_t(Some(key("A", "a")), None);
        p.revealed();
        p.show_t(Some(key("B", "b")), None);
        let (_, kept) = p.show_t(Some(key("C", "c")), None);
        assert_eq!(kept.len(), 1, "only A: B never showed");
        assert!(!p.has(&key("B", "b")));
        assert!(p.has(&key("A", "a")));
    }

    /// The same message in other colours or with its pictures let in is another page: the old one
    /// is not swapped in for it, and it is dropped (it can never be shown again).
    #[test]
    fn another_page_of_the_same_row_replaces_the_kept_one() {
        let mut p = Pages::default();
        p.show_t(Some(key("A", "light")), None);
        p.revealed();
        p.show_t(Some(key("B", "b")), None);
        p.revealed();
        let (plan, kept) = p.show_t(Some(key("A", "dark")), None);
        assert!(matches!(plan, Some(Plan::Build { .. })), "{plan:?}");
        assert_eq!(kept.len(), 1, "B only: A's light page went");
        assert!(!p.has(&key("A", "light")));
        // the page on screen shown again is a new frame, and the old one is not kept beside it
        p.revealed();
        let (plan, kept) = p.show_t(Some(key("A", "dark")), None);
        assert!(matches!(plan, Some(Plan::Build { .. })), "{plan:?}");
        assert_eq!(kept.len(), 1, "still B only");
        // and a different search term is another page too
        let terms = Key::of("B", "b", false, "#fff", &["invoice".into()]);
        assert_ne!(terms, key("B", "b"));
    }

    /// At most `KEEP` pages, and never more HTML than the bounds; the oldest goes first.
    #[test]
    fn the_kept_pages_are_bounded() {
        let mut p = Pages::default();
        for i in 0..20 {
            p.show_t(Some(key(&format!("R{i}"), &format!("page {i}"))), None);
            p.revealed();
            assert!(p.len() <= KEEP);
        }
        assert!(!p.has(&key("R0", "page 0")), "the oldest went");
        assert!(p.has(&key("R18", "page 18")), "the newest stays");
        // a page too large to keep is never kept, nor made ahead
        let big = "x".repeat(KEEP_HTML_MAX + 1);
        p.show_t(Some(key("BIG", &big)), None);
        p.revealed();
        p.show_t(Some(key("S", "s")), None);
        assert!(!p.has(&key("BIG", &big)));
        assert!(p.prep(key("BIG2", &big)).is_none());
        // the HTML of all kept pages stays under the total
        let mut p = Pages::default();
        let page = "y".repeat(KEEP_HTML_MAX);
        for i in 0..KEEP {
            p.show_t(Some(key(&format!("L{i}"), &format!("{page}{i}"))), None);
            p.revealed();
        }
        p.show_t(Some(key("end", "e")), None);
        assert!(p.html_bytes() <= KEEP_HTML_TOTAL, "{}", p.html_bytes());
    }

    /// Pages made ahead count towards the bound, are laid out only once the shell says so, and a
    /// page kept or on screen is not made again.
    #[test]
    fn pages_made_ahead() {
        let mut p = Pages::default();
        p.show_t(Some(key("A", "a")), None);
        p.revealed();
        assert!(p.prep(key("A", "a")).is_none(), "on screen");
        let (pid, kept) = p.prep(key("N", "n")).unwrap();
        assert_eq!(kept, vec![pid]);
        assert!(p.prep(key("N", "n")).is_none(), "made already");
        assert_eq!(p.ready(&key("N", "n")), None, "not laid out yet");
        assert!(p.prepped(pid, (1200.0, true), L));
        assert_eq!(p.ready(&key("N", "n")), Some(pid));
        assert_eq!(p.row_of(pid), Some("N"));
        let (plan, _) = p.show_t(Some(key("N", "n")), None);
        assert_eq!(plan, Some(Plan::Swap { pid, ready: true, measure: Some((1200.0, true)) }));
        // a page dropped meanwhile answers nothing
        assert!(!p.prepped(999, (1.0, false), L));
    }

    /// Where pages that showed are not kept (Servo), a page left is dropped and only pages made
    /// ahead are kept.
    #[test]
    fn pages_that_showed_can_be_left_out() {
        let mut p = Pages::default();
        p.set_keep_shown(false);
        p.show_t(Some(key("A", "a")), None);
        p.revealed();
        let (_, kept) = p.show_t(Some(key("B", "b")), None);
        assert!(kept.is_empty(), "A is not kept");
        let (pid, _) = p.prep(key("N", "n")).unwrap();
        assert!(p.prepped(pid, (10.0, false), L));
        assert_eq!(p.ready(&key("N", "n")), Some(pid), "a page made ahead still is");
    }

    /// What the body cache drops goes from here: a message no longer cached, and everything at a
    /// sign-out (the cache's generation).
    #[test]
    fn the_kept_pages_follow_the_body_cache() {
        let mut p = Pages::default();
        p.generation(1);
        for r in ["A", "B", "C"] {
            p.show_t(Some(key(r, r)), None);
            p.revealed();
        }
        assert_eq!(p.len(), 2);
        assert!(p.sweep(|row| row != "A").is_some(), "A was deleted");
        assert!(!p.has(&key("A", "A")) && p.has(&key("B", "B")));
        assert!(p.sweep(|_| true).is_none(), "nothing changed");
        assert!(!p.generation(1));
        assert!(p.generation(2), "a sign-out");
        assert_eq!(p.len(), 0);
        assert!(p.has(&key("C", "C")), "the page on screen is the view's own (blanked with the reader)");
        p.clear();
        assert!(!p.has(&key("C", "C")));
    }

    /// Measurements belong to the layout they were taken at: after a resize or a scale change a
    /// kept page is measured again once it shows, never sized from the old layout.
    #[test]
    fn measurements_follow_the_layout() {
        let mut p = Pages::default();
        p.show(Some(key("A", "a")), None, layout(600.0, 1.0), |_| true);
        p.revealed();
        // A leaves measured at 600 px
        p.show(Some(key("B", "b")), Some((900.0, true)), layout(600.0, 1.0), |_| true);
        p.revealed();
        // the view is now 800 px wide: A's height from 600 px is not used; B leaves measured at 800
        let (plan, _) = p.show(Some(key("A", "a")), Some((700.0, false)), layout(800.0, 1.0), |_| true);
        assert!(matches!(plan, Some(Plan::Swap { measure: None, .. })), "wider: no old height: {plan:?}");
        p.revealed();
        let (plan, _) = p.show(Some(key("B", "b")), None, layout(800.0, 1.0), |_| true);
        assert_eq!(plan, Some(Plan::Swap { pid: 2, ready: true, measure: Some((700.0, false)) }), "the layout it was measured at");
        assert_ne!(layout(600.0, 1.0), layout(600.0, 1.25), "the scale counts");
    }

    /// A page left whose message is gone from the body cache (deleted while it showed) is not kept.
    #[test]
    fn a_page_whose_message_went_is_not_kept() {
        let mut p = Pages::default();
        p.show(Some(key("A", "a")), None, L, |_| true);
        p.revealed();
        assert!(p.rows().contains(&"A".to_string()), "the page on screen's row is looked at too");
        let (_, kept) = p.show(Some(key("B", "b")), None, L, |row| row != "A");
        assert!(kept.is_empty(), "A was deleted while on screen");
    }

    /// The page an open waits for is made whatever its size and outside the bounds; once that open
    /// is given up it is back under them.
    #[test]
    fn the_page_an_open_waits_for_is_outside_the_bounds() {
        let mut p = Pages::default();
        for i in 0..KEEP {
            p.show_t(Some(key(&format!("R{i}"), "r")), None);
            p.revealed();
        }
        p.show_t(Some(key("S", "s")), None);
        assert_eq!(p.len(), KEEP);
        let big = "z".repeat(KEEP_HTML_MAX + 10);
        let (pid, kept) = p.stage(key("BIG", &big)).expect("staged whatever its size");
        assert!(kept.contains(&pid) && p.len() == KEEP + 1, "nothing kept was dropped for it");
        assert!(p.prepped(pid, (100.0, false), L));
        assert_eq!(p.ready(&key("BIG", &big)), Some(pid));
        let kept = p.unstage().unwrap();
        assert!(!kept.contains(&pid), "too large to keep once nothing waits for it");
    }

    /// A page that left the view (a waiting open given up where shown pages are not kept, or one
    /// that could not go on screen) is never offered as ready again: its next open makes it.
    #[test]
    fn a_page_gone_from_the_view_is_made_again() {
        let mut p = Pages::default();
        p.show_t(Some(key("A", "a")), None);
        p.revealed();
        let (pid, _) = p.stage(key("B", "b")).unwrap();
        assert!(p.prepped(pid, (100.0, false), L));
        assert_eq!(p.ready(&key("B", "b")), Some(pid));
        p.forget(pid);
        assert_eq!(p.ready(&key("B", "b")), None);
        assert!(!p.kept().contains(&pid));
        let (plan, _) = p.show_t(Some(key("B", "b")), None);
        assert!(matches!(plan, Some(Plan::Build { .. })), "made again, never a swap of a page the view lost: {plan:?}");
    }
}
