//! The conversation in the reader (v29-thread), as Gmail, Outlook, Apple Mail and Bulwark show
//! it: every message is a card in date order, the oldest at the top, and that order never
//! changes while the conversation is open. A card is collapsed (sender, snippet, date) or
//! expanded (the whole header and the body); a click expands or collapses it where it is, and
//! several can be open at once.
//!
//! On open the newest message is expanded, with the message the list selected and any unread
//! one; long runs of collapsed messages in the middle fold into an "N more messages" divider,
//! which unfolds where it is. Collapsing a card never folds anything again (cards above it
//! would move), and nothing is ever swapped.
//!
//! Pure state, no drawing: `reader_pane` lays the cards out from [`Conv::entries`], the window
//! (`window/reading.rs`) loads the bodies and runs the clicks and keys.

/// One message of the conversation, as its collapsed row shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub id: String,
    pub sender: String,
    pub email: String,
    pub avatar_sender: crate::avatars::Sender,
    pub initials: String,
    pub date: String,
    pub preview: String,
    pub unread: bool,
    /// A draft of the user's in the conversation: it shows as a draft card and opens the composer.
    pub draft: bool,
    /// `receivedAt` (RFC 3339): the order.
    pub received: String,
    /// The message is only in Trash or Junk: the reply box does not answer it.
    pub away: bool,
}

/// What a line of the conversation is: a card, or the divider standing for `n` folded cards
/// from `first` on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Card(usize),
    More { first: usize, n: usize },
}

impl Entry {
    /// The first card the entry stands for (the keyboard's place on it).
    pub fn first(self) -> usize {
        match self { Entry::Card(i) | Entry::More { first: i, .. } => i }
    }
}

/// What Enter (or o) did to the card under the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activated {
    /// Card `i` is now expanded (true) or collapsed.
    Toggled(usize, bool),
    /// A divider unfolded its cards.
    Unfolded,
    /// A draft: the composer opens it.
    Draft(usize),
    Nothing,
}

/// The fewest collapsed cards in a row that fold: one of them stays shown (the one just above the
/// next expanded card), so a divider always stands for at least two.
pub const FOLD_RUN: usize = 3;

/// A conversation of two or more messages.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Conv {
    pub cards: Vec<Card>,
    open: Vec<bool>,
    folded: Vec<bool>,
    /// The card (or the divider over it) the keyboard is on.
    pub focus: usize,
    /// The message the list selected: its body is the reader's own (banners, attachments).
    pub main: usize,
}

#[derive(Debug)]
pub(super) struct CardView {
    cards: Vec<(String, bool, bool)>,
    focus: Option<String>,
}

impl Conv {
    /// The conversation of `cards` (any order), opened on message `main_id`.
    pub fn new(mut cards: Vec<Card>, main_id: &str) -> Conv {
        // the date order, oldest first; equal times keep the server's order
        cards.sort_by(|a, b| a.received.cmp(&b.received));
        let n = cards.len();
        let main = cards.iter().position(|c| c.id == main_id).unwrap_or(n.saturating_sub(1));
        let mut open = vec![false; n];
        let newest = cards.iter().rposition(|c| !c.draft && !c.away).or_else(|| cards.iter().rposition(|c| !c.draft));
        if let Some(i) = newest { open[i] = true; }
        // the list's message is open, a draft too (it is shown here when the composer could not
        // take it: one is open already, or the draft is HTML)
        if let Some(o) = open.get_mut(main) { *o = true; }
        for (i, c) in cards.iter().enumerate() { if c.unread && !c.draft { open[i] = true; } }
        let folded = fold(&open);
        let focus = cards.iter().position(|c| c.unread && !c.draft).unwrap_or(main);
        Conv { cards, open, folded, focus, main }
    }

    pub fn len(&self) -> usize { self.cards.len() }

    pub fn is_empty(&self) -> bool { self.cards.is_empty() }

    pub fn is_open(&self, i: usize) -> bool { self.open.get(i).copied().unwrap_or(false) }

    pub fn is_folded(&self, i: usize) -> bool { self.folded.get(i).copied().unwrap_or(false) }

    pub fn index_of(&self, id: &str) -> Option<usize> { self.cards.iter().position(|c| c.id == id) }

    /// The newest message that is not a draft (what the reply box at the bottom answers).
    pub fn newest(&self) -> Option<usize> { self.cards.iter().rposition(|c| !c.draft && !c.away).or_else(|| self.cards.iter().rposition(|c| !c.draft)) }

    /// The expanded cards, oldest first.
    pub fn opened(&self) -> Vec<usize> { (0..self.len()).filter(|&i| self.is_open(i)).collect() }

    pub(super) fn save_view(&self) -> CardView {
        CardView {
            cards: self.cards.iter().enumerate().map(|(i, card)|
                (card.id.clone(), self.is_open(i), self.is_folded(i))).collect(),
            focus: self.cards.get(self.focus).map(|card| card.id.clone()),
        }
    }

    pub(super) fn restore_view(&mut self, view: CardView) {
        for (id, open, folded) in view.cards {
            if let Some(i) = self.index_of(&id) {
                self.open[i] = open && (!self.cards[i].draft || i == self.main);
                self.folded[i] = folded && !self.open[i];
            }
        }
        if let Some(i) = view.focus.as_deref().and_then(|id| self.index_of(id)) { self.focus = i; }
    }

    /// The lines of the conversation, top to bottom.
    pub fn entries(&self) -> Vec<Entry> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.len() {
            if self.is_folded(i) {
                let first = i;
                while i < self.len() && self.is_folded(i) { i += 1; }
                out.push(Entry::More { first, n: i - first });
            } else {
                out.push(Entry::Card(i));
                i += 1;
            }
        }
        out
    }

    /// Expands or collapses card `i` in place (a draft does neither). Answers whether it is open.
    pub fn toggle(&mut self, i: usize) -> bool {
        let to = !self.is_open(i);
        self.set_open(i, to)
    }

    /// Card `i` expanded or collapsed; nothing else changes (a folded card unfolds its run first,
    /// so what opens is on screen). Answers whether it is open.
    pub fn set_open(&mut self, i: usize, on: bool) -> bool {
        if i >= self.len() || (self.cards[i].draft && i != self.main) { return false; }
        if self.is_folded(i) { self.unfold(i); }
        self.open[i] = on;
        self.focus = i;
        on
    }

    /// Card `i` expanded or collapsed without the keyboard's place moving (new mail opening when
    /// the reader shows again, a card that waits). A folded card's run unfolds first.
    pub fn open_quiet(&mut self, i: usize, on: bool) {
        if i >= self.len() { return; }
        if self.is_folded(i) { self.unfold(i); }
        self.open[i] = on;
    }

    /// The divider over card `first` shows its cards, where it was.
    pub fn unfold(&mut self, first: usize) {
        if !self.is_folded(first) { return; }
        let mut a = first;
        while a > 0 && self.folded[a - 1] { a -= 1; }
        let mut b = first;
        while b < self.len() && self.folded[b] { self.folded[b] = false; b += 1; }
        for f in &mut self.folded[a..first] { *f = false; }
    }

    /// Every message expanded (drafts stay cards), nothing folded.
    pub fn expand_all(&mut self) {
        let main = self.main;
        for (i, (o, c)) in self.open.iter_mut().zip(&self.cards).enumerate() { *o = !c.draft || i == main; }
        self.folded.iter_mut().for_each(|f| *f = false);
    }

    /// Every message collapsed and shown: the whole conversation as rows.
    pub fn collapse_all(&mut self) {
        self.open.iter_mut().for_each(|o| *o = false);
        self.folded.iter_mut().for_each(|f| *f = false);
    }

    /// The line the keyboard is on.
    pub fn focus_entry(&self) -> Entry {
        let es = self.entries();
        es.iter().copied().find(|e| match *e { Entry::Card(i) => i == self.focus, Entry::More { first, n } => (first..first + n).contains(&self.focus) })
            .unwrap_or(Entry::Card(self.focus.min(self.len().saturating_sub(1))))
    }

    /// j / n (forward) or k / p: the keyboard moves to the next line (a divider is one).
    /// Answers whether it moved.
    pub fn step(&mut self, forward: bool) -> bool {
        let es = self.entries();
        let Some(at) = es.iter().position(|e| *e == self.focus_entry()) else { return false };
        let to = if forward { at + 1 } else { match at.checked_sub(1) { Some(t) => t, None => return false } };
        match es.get(to) {
            Some(e) => { self.focus = e.first(); true }
            None => false,
        }
    }

    /// Enter / o on the line the keyboard is on.
    pub fn activate(&mut self) -> Activated {
        match self.focus_entry() {
            Entry::More { first, .. } => { self.unfold(first); self.focus = first; Activated::Unfolded }
            Entry::Card(i) if i != self.main && self.cards.get(i).is_some_and(|c| c.draft) => Activated::Draft(i),
            Entry::Card(i) if i < self.len() => { let on = self.toggle(i); Activated::Toggled(i, on) }
            Entry::Card(_) => Activated::Nothing,
        }
    }

    /// The conversation as the server has it now (a reply sent, a message arrived, one deleted or
    /// moved elsewhere): the cards that stay keep their place, state and fold; a card that is gone
    /// leaves (never the list's own message, whose body the reader shows); a new one comes in at
    /// its date, expanded unless it is a draft (and `open_new`: the reader is seen; else it
    /// waits collapsed). Each card takes the server's read state. Answers the ids that came in.
    pub fn merge(&mut self, fresh: Vec<Card>, open_new: bool) -> Vec<String> {
        let main_id = self.cards.get(self.main).map(|c| c.id.clone()).unwrap_or_default();
        let focus_id = self.cards.get(self.focus).map(|c| c.id.clone()).unwrap_or_default();
        let mut keep: Vec<(Card, bool, bool)> = Vec::new();
        for (i, c) in self.cards.iter().enumerate() {
            match fresh.iter().find(|f| f.id == c.id) {
                // what the server says now (read or unread, from here or elsewhere)
                // (a held send shows as a draft first: once it went, it opens like a new message)
                Some(f) => keep.push((f.clone(), self.open[i] || (c.draft && !f.draft && open_new), self.folded[i])),
                None if c.id == main_id => keep.push((c.clone(), self.open[i], self.folded[i])),
                None => {}
            }
        }
        let added: Vec<String> = fresh.iter().filter(|f| !self.cards.iter().any(|c| c.id == f.id)).map(|f| f.id.clone()).collect();
        for f in fresh.into_iter().filter(|f| added.contains(&f.id)) { let open = !f.draft && open_new; keep.push((f, open, false)); }
        // date order; a card that stays keeps its place among equal times
        keep.sort_by(|a, b| a.0.received.cmp(&b.0.received));
        self.cards = keep.iter().map(|k| k.0.clone()).collect();
        self.open = keep.iter().map(|k| k.1).collect();
        self.folded = keep.iter().map(|k| k.2).collect();
        self.main = self.index_of(&main_id).unwrap_or(self.len().saturating_sub(1));
        self.focus = self.index_of(&focus_id).unwrap_or(self.main);
        added
    }

    /// Card `id` left the conversation here (deleted or reported from its menu); the list's own
    /// message never does. True when it went.
    pub fn remove(&mut self, id: &str) -> bool {
        let Some(i) = self.index_of(id).filter(|&i| i != self.main) else { return false };
        let (main_id, focus_id) = (self.cards[self.main].id.clone(), self.cards.get(self.focus).map(|c| c.id.clone()).unwrap_or_default());
        self.cards.remove(i);
        self.open.remove(i);
        self.folded.remove(i);
        self.main = self.index_of(&main_id).unwrap_or(0);
        self.focus = self.index_of(&focus_id).unwrap_or(self.main);
        true
    }

    /// Card `i` was read (expanded with the mark-as-read setting): its row loses the unread mark.
    pub fn mark_read(&mut self, i: usize) { if let Some(c) = self.cards.get_mut(i) { c.unread = false; } }
}

/// Which cards fold: in every run of [`FOLD_RUN`] or more collapsed cards after the first
/// message, all but the run's last (the one just above the next expanded card, or the last
/// message) fold behind a divider.
pub fn fold(open: &[bool]) -> Vec<bool> {
    let n = open.len();
    let mut out = vec![false; n];
    let mut i = 1;
    while i < n {
        if open[i] { i += 1; continue; }
        let a = i;
        while i < n && !open[i] { i += 1; }
        if i - a >= FOLD_RUN { for f in &mut out[a..i - 1] { *f = true; } }
    }
    out
}

// ---------------- scrolling ----------------

/// The scroll offset that keeps a card's top at `screen_y` in the view (an anchored card: one
/// clicked, or the one the conversation opened on, while bodies above it load or cards animate).
pub fn anchored(card_top: f32, screen_y: f32, view_h: f32, content_h: f32) -> f32 {
    (card_top - screen_y).clamp(0.0, (content_h - view_h).max(0.0))
}

/// Where the view starts when a conversation opens on the card at `top` (content px): at the top
/// while the card's header and the start of its body (`peek`) show from there, else with the
/// card `margin` under the view's top.
pub fn open_offset(top: f32, peek: f32, margin: f32, view_h: f32, content_h: f32) -> f32 {
    if top + peek <= view_h { return 0.0; }
    anchored(top, margin, view_h, content_h)
}

/// The least scroll that brings `top..bottom` (a card's header) into view, from `offset`.
pub fn reveal(top: f32, bottom: f32, offset: f32, view_h: f32, content_h: f32) -> f32 {
    let max = (content_h - view_h).max(0.0);
    let to = if top < offset { top } else if bottom > offset + view_h { bottom - view_h } else { offset };
    to.clamp(0.0, max)
}

/// Where the scroll goes to bring a card that came in (top..bottom) into view from `offset`:
/// its bottom and `foot` under it (the reply bar) shown when there is room, never past its top.
pub fn bring_in(top: f32, bottom: f32, offset: f32, view_h: f32, content_h: f32, foot: f32) -> f32 {
    let max = (content_h - view_h).max(0.0);
    let want = offset.max(bottom + foot - view_h).min(top - 8.0).max(offset.min(top - 8.0));
    want.clamp(0.0, max)
}

/// A card's height part way through its expand (`frac` 0 collapsed, 1 expanded).
pub fn between(collapsed: f32, expanded: f32, frac: f32) -> f32 {
    collapsed + (expanded - collapsed) * frac.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: &str, at: &str, unread: bool) -> Card {
        Card { id: id.into(), sender: id.into(), received: at.into(), unread, ..Card::default() }
    }

    fn conv(n: usize, unread: &[usize], main: usize) -> Conv {
        // given newest first, as a list gives them: the model puts them in date order
        let cards: Vec<Card> = (0..n).rev().map(|i| card(&format!("m{i}"), &format!("2026-11-{:02}T10:00:00Z", i + 1), unread.contains(&i))).collect();
        Conv::new(cards, &format!("m{main}"))
    }

    fn ids(c: &Conv) -> Vec<&str> { c.cards.iter().map(|c| c.id.as_str()).collect() }

    #[test]
    fn oldest_first_and_the_order_never_changes() {
        let mut c = conv(5, &[], 4);
        assert_eq!(ids(&c), ["m0", "m1", "m2", "m3", "m4"]);
        c.unfold(1);
        for i in [1, 3, 0, 4, 2, 1] { c.toggle(i); assert_eq!(ids(&c), ["m0", "m1", "m2", "m3", "m4"]); }
        c.expand_all();
        c.collapse_all();
        assert_eq!(ids(&c), ["m0", "m1", "m2", "m3", "m4"]);
    }

    #[test]
    fn opens_on_the_newest_the_selected_and_the_unread() {
        let c = conv(5, &[], 4);
        assert_eq!(c.opened(), [4]);
        assert_eq!(c.focus, 4);
        // an older message selected (a search hit) and an unread one in the middle
        let c = conv(6, &[2], 1);
        assert_eq!(c.opened(), [1, 2, 5]);
        assert_eq!(c.main, 1);
        // the keyboard starts on the first unread
        assert_eq!(c.focus, 2);
    }

    #[test]
    fn a_draft_is_a_card_that_never_expands() {
        let mut cards: Vec<Card> = (0..4).map(|i| card(&format!("m{i}"), &format!("2026-11-0{}T10:00:00Z", i + 1), false)).collect();
        cards[3].draft = true;
        let mut c = Conv::new(cards.clone(), "m2");
        // the newest real message is open, not the draft
        assert_eq!(c.opened(), [2]);
        assert_eq!(c.newest(), Some(2));
        assert!(!c.toggle(3));
        c.focus = 3;
        assert_eq!(c.activate(), Activated::Draft(3));
        c.expand_all();
        assert_eq!(c.opened(), [0, 1, 2]);
        // a draft the list opened (the composer could not take it) shows its body like a message
        let mut c = Conv::new(cards, "m3");
        assert_eq!(c.opened(), [2, 3]);
        assert_eq!(c.newest(), Some(2));
        assert!(!c.toggle(3));
        assert!(c.toggle(3));
        c.focus = 3;
        assert_eq!(c.activate(), Activated::Toggled(3, false));
        c.expand_all();
        assert_eq!(c.opened(), [0, 1, 2, 3]);
    }

    #[test]
    fn long_collapsed_runs_fold_behind_one_divider() {
        // the owner's five: first, "2 more", the one before the newest, the newest
        let c = conv(5, &[], 4);
        assert_eq!(c.entries(), [Entry::Card(0), Entry::More { first: 1, n: 2 }, Entry::Card(3), Entry::Card(4)]);
        // three or four messages: nothing folds (a divider for one would hide nothing)
        assert_eq!(conv(4, &[], 3).entries(), [Entry::Card(0), Entry::Card(1), Entry::Card(2), Entry::Card(3)]);
        // an unread one in the middle splits the run: each part folds on its own when long enough
        let c = conv(10, &[5], 9);
        assert_eq!(c.entries(), [Entry::Card(0), Entry::More { first: 1, n: 3 }, Entry::Card(4), Entry::Card(5), Entry::More { first: 6, n: 2 }, Entry::Card(8), Entry::Card(9)]);
        assert_eq!(fold(&[false, false, false, false]), [false, true, true, false]);
        assert_eq!(fold(&[true]), [false]);
        assert!(fold(&[]).is_empty());
    }

    #[test]
    fn the_divider_unfolds_in_place_and_collapsing_folds_nothing_again() {
        let mut c = conv(6, &[], 5);
        assert_eq!(c.entries()[1], Entry::More { first: 1, n: 3 });
        c.unfold(2);
        assert_eq!(c.entries().len(), 6);
        assert!(c.entries().iter().all(|e| matches!(e, Entry::Card(_))));
        // expand two in the middle, collapse them: the rows stay where they are
        c.toggle(2); c.toggle(3);
        assert_eq!(c.opened(), [2, 3, 5]);
        c.toggle(2); c.toggle(3);
        assert_eq!(c.entries().len(), 6);
        // opening a folded card unfolds its run
        let mut c = conv(6, &[], 5);
        assert!(c.set_open(2, true));
        assert_eq!(c.entries().len(), 6);
        assert_eq!(c.opened(), [2, 5]);
    }

    #[test]
    fn several_open_at_once_and_all_or_none() {
        let mut c = conv(5, &[], 4);
        c.unfold(1);
        c.toggle(0);
        c.toggle(2);
        assert_eq!(c.opened(), [0, 2, 4]);
        c.toggle(4);
        assert_eq!(c.opened(), [0, 2]);
        c.collapse_all();
        assert!(c.opened().is_empty());
        assert_eq!(c.entries().len(), 5);
        c.expand_all();
        assert_eq!(c.opened(), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn the_keyboard_walks_the_lines() {
        let mut c = conv(5, &[], 4);
        assert_eq!(c.focus_entry(), Entry::Card(4));
        assert!(!c.step(true));
        assert!(c.step(false));
        assert_eq!(c.focus_entry(), Entry::Card(3));
        assert!(c.step(false));
        // the divider is a stop of its own
        assert_eq!(c.focus_entry(), Entry::More { first: 1, n: 2 });
        assert_eq!(c.activate(), Activated::Unfolded);
        assert_eq!(c.focus_entry(), Entry::Card(1));
        assert!(c.step(false));
        assert_eq!(c.focus_entry(), Entry::Card(0));
        assert!(!c.step(false));
        assert_eq!(c.activate(), Activated::Toggled(0, true));
        assert_eq!(c.activate(), Activated::Toggled(0, false));
        // forward again over the unfolded cards
        assert!(c.step(true));
        assert_eq!(c.focus_entry(), Entry::Card(1));
    }

    #[test]
    fn the_reply_box_skips_what_is_in_trash_or_junk() {
        let mut cards: Vec<Card> = (0..3).map(|i| card(&format!("m{i}"), &format!("2026-11-0{}T10:00:00Z", i + 1), false)).collect();
        cards[2].away = true;
        let c = Conv::new(cards.clone(), "m0");
        assert_eq!(c.newest(), Some(1));
        assert_eq!(c.opened(), [0, 1]);
        // all of it in Trash (opened from there): the newest is still the newest
        for k in cards.iter_mut() { k.away = true; }
        assert_eq!(Conv::new(cards, "m0").newest(), Some(2));
    }

    #[test]
    fn a_reply_sent_comes_in_at_the_bottom_expanded_and_nothing_else_moves() {
        let mut c = conv(5, &[], 4);
        c.unfold(1);
        c.toggle(2);
        let before = c.entries();
        let mut fresh: Vec<Card> = (0..5).map(|i| card(&format!("m{i}"), &format!("2026-11-{:02}T10:00:00Z", i + 1), false)).collect();
        fresh.push(card("sent", "2026-11-09T10:00:00Z", false));
        assert_eq!(c.merge(fresh, true), ["sent"]);
        assert_eq!(ids(&c), ["m0", "m1", "m2", "m3", "m4", "sent"]);
        assert_eq!(c.opened(), [2, 4, 5]);
        assert_eq!(&c.entries()[..before.len()], &before[..]);
        assert_eq!(c.main, 4);
        assert_eq!(c.newest(), Some(5));
        // a held send came in as a draft card; once sent it opens
        let mut fresh = c.cards.clone();
        fresh.push(Card { draft: true, ..card("held", "2026-11-10T10:00:00Z", false) });
        assert_eq!(c.merge(fresh.clone(), true), ["held"]);
        assert!(!c.is_open(6));
        fresh[6].draft = false;
        assert!(c.merge(fresh, true).is_empty());
        assert!(c.is_open(6));
        c.toggle(6);
        // the same list again changes nothing
        let again: Vec<Card> = c.cards.clone();
        assert!(c.merge(again, true).is_empty());
        assert_eq!(c.opened(), [2, 4, 5]);
    }

    #[test]
    fn new_mail_waits_collapsed_while_the_reader_is_not_seen_and_read_state_is_the_servers() {
        let mut c = conv(3, &[], 2);
        let mut fresh: Vec<Card> = c.cards.clone();
        fresh.push(card("new", "2026-11-09T10:00:00Z", true));
        assert_eq!(c.merge(fresh.clone(), false), ["new"]);
        assert!(!c.is_open(3));
        assert!(c.cards[3].unread);
        // Mark as unread from a card (or elsewhere): the server's state comes through
        fresh[0].unread = true;
        assert!(c.merge(fresh, false).is_empty());
        assert!(c.cards[0].unread);
    }

    #[test]
    fn a_message_gone_elsewhere_leaves_and_the_rest_keep_their_state() {
        let mut c = conv(6, &[], 5);
        // m2 deleted from another client; the list's own message (m5) is never taken out
        let fresh: Vec<Card> = [0, 1, 3, 4].iter().map(|&i| card(&format!("m{i}"), &format!("2026-11-{:02}T10:00:00Z", i + 1), false)).collect();
        assert!(c.merge(fresh, true).is_empty());
        assert_eq!(ids(&c), ["m0", "m1", "m3", "m4", "m5"]);
        assert_eq!(c.main, 4);
        assert_eq!(c.opened(), [4]);
        // folded cards stay folded (the divider now stands for the two left)
        assert_eq!(c.entries()[1], Entry::More { first: 1, n: 2 });
        // a card's own Delete takes it out at once; the list's message is never taken out
        assert!(c.remove("m4"));
        assert!(!c.remove("m5"));
        assert_eq!(ids(&c), ["m0", "m1", "m3", "m5"]);
        assert_eq!(c.newest(), Some(3));
    }

    #[test]
    fn opening_quietly_leaves_the_keyboard_where_it_was() {
        let mut c = conv(6, &[], 5);
        c.focus = 0;
        c.open_quiet(2, true);
        assert_eq!(c.focus, 0);
        assert!(c.is_open(2));
        // a folded card's run unfolds so what opened shows
        assert!(!c.is_folded(2) && !c.is_folded(1));
        c.open_quiet(2, false);
        assert!(!c.is_open(2));
        assert_eq!(c.focus, 0);
    }

    #[test]
    fn read_marks_only_the_card() {
        let mut c = conv(3, &[1], 2);
        assert!(c.cards[1].unread);
        c.mark_read(1);
        assert!(!c.cards[1].unread);
        assert_eq!(c.opened(), [1, 2]);
    }

    #[test]
    fn anchoring_keeps_the_card_where_it_was() {
        // a card at 900 shown 120 under the view's top: offset 780, whatever the content above did
        assert_eq!(anchored(900.0, 120.0, 600.0, 3000.0), 780.0);
        // a body above it loaded and pushed it down 400: the offset follows, the card stays put
        assert_eq!(anchored(1300.0, 120.0, 600.0, 3400.0), 1180.0);
        // never past the ends
        assert_eq!(anchored(50.0, 120.0, 600.0, 3000.0), 0.0);
        assert_eq!(anchored(2900.0, 0.0, 600.0, 3000.0), 2400.0);
        assert_eq!(anchored(400.0, 0.0, 600.0, 500.0), 0.0);
    }

    #[test]
    fn opening_scrolls_only_when_the_card_would_not_show() {
        // the newest card's header and some body show from the top: no scroll
        assert_eq!(open_offset(300.0, 120.0, 12.0, 800.0, 1400.0), 0.0);
        // it starts far down: it comes to the top with a margin
        assert_eq!(open_offset(1500.0, 120.0, 12.0, 800.0, 2600.0), 1488.0);
        // near the end the scroll stops at the bottom
        assert_eq!(open_offset(1500.0, 120.0, 12.0, 800.0, 1900.0), 1100.0);
    }

    #[test]
    fn reveal_moves_the_least() {
        assert_eq!(reveal(100.0, 160.0, 0.0, 600.0, 2000.0), 0.0);
        assert_eq!(reveal(700.0, 760.0, 0.0, 600.0, 2000.0), 160.0);
        assert_eq!(reveal(100.0, 160.0, 500.0, 600.0, 2000.0), 100.0);
        assert_eq!(reveal(1990.0, 2050.0, 0.0, 600.0, 2000.0), 1400.0);
    }

    #[test]
    fn a_new_card_comes_into_view_without_losing_its_top() {
        // a short card under the view: scrolled just enough for it and the reply bar
        assert_eq!(bring_in(900.0, 1000.0, 0.0, 800.0, 1100.0, 90.0), 290.0);
        // a tall one: its top stays in view (8 px under the view's top)
        assert_eq!(bring_in(900.0, 2000.0, 0.0, 800.0, 2100.0, 90.0), 892.0);
        // already in view: no move
        assert_eq!(bring_in(300.0, 400.0, 100.0, 800.0, 1100.0, 90.0), 100.0);
        // never past the end
        assert_eq!(bring_in(900.0, 1000.0, 0.0, 800.0, 950.0, 90.0), 150.0);
    }

    #[test]
    fn heights_part_way() {
        assert_eq!(between(50.0, 250.0, 0.0), 50.0);
        assert_eq!(between(50.0, 250.0, 0.5), 150.0);
        assert_eq!(between(50.0, 250.0, 2.0), 250.0);
    }
}
