//! The conversation in the window (v29-thread): the cards `ui::thread_view` keeps in date order
//! are expanded and collapsed in place here, their bodies loaded, their pages shown, the keys
//! that walk them run, and their motion set from the animator.
//!
//! The open message (the one the list selected) keeps the reader's own body and page. Every other
//! expanded card gets its body from the cache or a worker (`msgload::fetch_for_open`, as an open
//! does), its text drawn by the pane, or its HTML in a page of its own: a pool of WebView2 views
//! (`MailWeb::create_card`) each tagged with a number, at most [`POOL_MAX`], reused as cards
//! close. In a conversation every page is as tall as itself: the pane scrolls it, the page
//! passes the wheel on and is told how far its top is scrolled out (`MailWeb::at`).
use super::*;
use super::winmenu::WinMenu;
use crate::ui::actions::Kind;
use super::reading::Cmd;
use crate::ui::reader_pane::{CardBody, Head};
use crate::ui::thread_view::{Activated, Card, CardView, Conv};
use crate::ui::webview::{self, MailWeb, Place, WebEvent};
use mdshared_ui::anim::{fluent, Animator};
use std::collections::HashMap;

/// The most card pages alive at once (an expanded card past that shows its text).
pub(super) const POOL_MAX: usize = 6;

/// Cap on live Servo card views at once: Servo views are recreated on scroll-in and destroyed
/// when cards scroll away or the conversation closes, keeping memory bounded on long threads.
const SERVO_POOL_MAX: usize = 3;

/// Hard upper bound on simultaneous Servo card views: matches the engine's `MAX_CONTEXTS = 8`
/// minus 1 slot reserved for the main reader view so cards past the cap stay on fallback
/// text/placeholder instead of triggering WebView2 fallback.
const SERVO_CARD_HARD_MAX: usize = 7;

/// Extra vertical viewport margin (logical px) when deciding which cards get live Servo views.
const SERVO_VIEWPORT_MARGIN: f32 = 200.0;

/// How long a conversation is open before a spare card page is made.
const SPARE_WAIT: std::time::Duration = std::time::Duration::from_millis(300);

/// The most card bodies fetched at once.
const LOADS_MAX: usize = 3;

/// Keep already assigned pages, then fill the remaining slots in conversation order.
fn plan_card_pages<'a>(mut ready: Vec<String>, owners: impl Iterator<Item = &'a str>, capacity: usize) -> Vec<String> {
    let owners: HashSet<_> = owners.collect();
    ready.sort_by_key(|id| !owners.contains(id.as_str()));
    ready.truncate(capacity);
    ready
}

/// Servo card plan: ranks candidates strictly by priority:
///   0. protected existing owners (active DOM/text selection, keyboard/pointer focus, open menu),
///   1. cards actually intersecting the viewport (`viewport`),
///   2. focused / selected cards (`focused`),
///   3. overscan cards near the viewport (`overscan`).
///
/// Within each tier, existing owners stay ahead of new allocations to avoid churn.
///
/// When more than `base_capacity` ready cards actually intersect the viewport (or are protected
/// owners) and `can_grow` is true, the cap rises up to `hard_max` (`SERVO_CARD_HARD_MAX`, leaving
/// additional visible cards on fallback text until a slot frees) and returns to `base_capacity` once they leave. Before the first layout pass (`viewport`
/// is `None`), falls back to protected owners -> focused -> existing owners -> conversation order.
#[allow(clippy::too_many_arguments)]
fn plan_servo_card_pages<'a>(
    ready: Vec<String>,
    owners: impl Iterator<Item = &'a str>,
    viewport: Option<&HashSet<String>>,
    overscan: Option<&HashSet<String>>,
    focused: &HashSet<String>,
    protected: &HashSet<String>,
    base_capacity: usize,
    hard_max: usize,
    can_grow: bool,
) -> Vec<String> {
    let owners: HashSet<&str> = owners.collect();
    let is_owner = |id: &str| owners.contains(id);
    let is_protected_owner = |id: &str| is_owner(id) && protected.contains(id);
    match viewport {
        Some(in_view) => {
            let mut candidates: Vec<String> = ready
                .into_iter()
                .filter(|id| {
                    in_view.contains(id)
                        || is_protected_owner(id)
                        || focused.contains(id)
                        || overscan.is_some_and(|o| o.contains(id))
                })
                .collect();
            let must_keep = candidates
                .iter()
                .filter(|id| in_view.contains(id.as_str()) || is_protected_owner(id))
                .count();
            candidates.sort_by_key(|id| {
                let tier = if is_protected_owner(id) {
                    0u8
                } else if in_view.contains(id) {
                    1
                } else if focused.contains(id) {
                    2
                } else {
                    3
                };
                (tier, !is_owner(id))
            });
            let cap = if can_grow { base_capacity.max(must_keep).min(hard_max) } else { base_capacity.min(hard_max) };
            candidates.truncate(cap);
            candidates
        }
        None => {
            let must_keep = ready.iter().filter(|id| is_protected_owner(id)).count();
            let mut candidates = ready;
            candidates.sort_by_key(|id| {
                let tier = if is_protected_owner(id) {
                    0u8
                } else if focused.contains(id) {
                    1
                } else if is_owner(id) {
                    2
                } else {
                    3
                };
                (tier, !is_owner(id))
            });
            let cap = if can_grow { base_capacity.max(must_keep).min(hard_max) } else { base_capacity.min(hard_max) };
            candidates.truncate(cap);
            candidates
        }
    }
}

/// Pure predicate for whether Servo card pooling/eviction should apply: requires Servo pages
/// enabled, composition layers wanted, and no fallback to WebView2 on the main or card views.
fn servo_cards_enabled(servo_pages: bool, layers_wanted: bool, main_non_servo: bool, all_cards_non_servo: bool) -> bool {
    servo_pages && layers_wanted && !main_non_servo && !all_cards_non_servo
}

struct CardPreview {
    owner: String,
    show: u64,
    /// Asked for a popup over the card (no screenshot waits for it).
    cover: bool,
}

impl CardPreview {
    fn matches(&self, owner: Option<&str>, show: u64) -> bool {
        owner == Some(self.owner.as_str()) && show == self.show
    }
}

fn card_input_current(event: &WebEvent, input_show: u64, live_show: Option<u64>) -> bool {
    let show = match event {
        WebEvent::Link(_) | WebEvent::RiskyLink(..) | WebEvent::Key { .. } => input_show,
        WebEvent::Selection(seq, _) => *seq,
        WebEvent::Body(hit) => hit.seq,
        _ => return true,
    };
    show != 0 && live_show == Some(show)
}

/// One card page.
pub(super) struct CardWeb {
    web: MailWeb,
    tag: u32,
    /// The message it shows.
    owner: Option<String>,
    shell: bool,
    seq: u64,
    /// The scroll last sent (`at`), whether it was a resize restoration, and where it was placed.
    at: f32,
    restoring: bool,
    place: Option<Place>,
    /// The page colour it was shown on (a theme change shows it again).
    bg: String,
    /// Whether the card's DOM currently holds a non-empty text selection (`WebEvent::Selection`).
    has_selection: bool,
}

impl CardWeb {
    /// The page shows nothing and belongs to no card (blanked first, so the next card never
    /// shows this one's HTML).
    fn release(&mut self, bg: &str) {
        self.owner = None;
        self.web.blank(bg);
        self.at = 0.0;
        self.has_selection = false;
        self.restoring = false;
    }
}

/// Delays run only while a loaded, expanded card stays in view. A card receives at
/// most one automatic mark per visit, even if push reports its earlier unread state.
#[derive(Default)]
struct CardReadMarks {
    waiting: HashMap<String, std::time::Instant>,
    attempted: HashSet<String>,
    /// Cards marked unread on purpose (Ctrl+U, U, a menu's Mark as unread) while expanded in
    /// view: no automatic mark until the card leaves the view or is collapsed (`keep_shown`).
    kept_unread: HashSet<String>,
}

impl CardReadMarks {
    fn observe(&mut self, visible: &[&str], plan: MarkRead, now: std::time::Instant) -> Vec<String> {
        self.waiting.retain(|id, _| visible.contains(&id.as_str()));
        let mut read = Vec::new();
        for &id in visible {
            if self.attempted.contains(id) || self.kept_unread.contains(id) { continue; }
            match plan {
                MarkRead::Never => continue,
                MarkRead::Now => {}
                MarkRead::After(delay) => {
                    let due = *self.waiting.entry(id.to_owned()).or_insert(now + delay);
                    if due > now { continue; }
                    self.waiting.remove(id);
                }
            }
            self.attempted.insert(id.to_owned());
            read.push(id.to_owned());
        }
        read
    }

    fn next(&self) -> Option<std::time::Instant> { self.waiting.values().copied().min() }

    /// `ids` were marked unread on purpose: they stay unread while they show.
    fn keep_unread(&mut self, ids: &[String]) {
        for id in ids { self.waiting.remove(id); self.kept_unread.insert(id.clone()); }
    }

    /// The cards expanded in view now (`shown`): a kept-unread card that left the view or was
    /// collapsed is marked again by the usual rule when it next shows expanded.
    fn keep_shown(&mut self, shown: &HashSet<String>) { self.kept_unread.retain(|id| shown.contains(id)); }
}

/// What the open message's page was told: whether it is in a conversation, and how far the
/// reader scrolled it. A page made again (a fallback from layers to a windowed page, a crashed
/// view) starts with neither: [`MainPage::replaced`] makes the next frame tell it both again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct MainPage { conv: bool, at: f32, restoring: bool }

impl MainPage {
    /// For the reader's state (`conv`, the page's `top`): what to tell the page, (its
    /// conversation mode, its scroll), each only when it changed.
    #[cfg(test)]
    pub(super) fn sync(&mut self, conv: bool, top: f32) -> (Option<bool>, Option<f32>) {
        let (mode, at) = self.sync_scroll(conv, top, false);
        (mode, at.map(|(y, _)| y))
    }

    /// Like [`Self::sync`], also tracking whether `top` came from resize restoration (`restoring`)
    /// so restoration preserves the DOM anchor and leaving restoration re-enables capture.
    pub(super) fn sync_scroll(&mut self, conv: bool, top: f32, restoring: bool) -> (Option<bool>, Option<(f32, bool)>) {
        let mut out = (None, None);
        if self.conv != conv { out.0 = Some(conv); self.conv = conv; self.at = 0.0; self.restoring = false; }
        if conv && ((top - self.at).abs() >= 0.5 || (self.restoring && !restoring)) {
            out.1 = Some((top, restoring));
            self.at = top;
            self.restoring = restoring;
        }
        out
    }

    /// A new page took the old one's place: it was told nothing yet (out of a conversation, at
    /// the top, as its shell starts).
    pub(super) fn replaced(&mut self) { *self = MainPage::default(); }
}

/// The card pages, and what the conversation's cards need besides the pane's state.
#[derive(Default)]
pub struct Pool {
    webs: Vec<CardWeb>,
    planned: Vec<String>,
    next_tag: u32,
    error: Option<String>,
    /// Each loaded card's body as prepared on the fetch thread (the page is made from it).
    prepared: HashMap<String, crate::Prepared>,
    /// Cards whose "Show images" was pressed.
    images: HashSet<String>,
    /// A card moves this frame (its height animates): the pane is drawn again.
    pub moving: bool,
    /// The open message's page: in a conversation (what was told) and its scroll.
    main: MainPage,
    /// Card pictures asked for a screenshot, keyed by (tag, request).
    shots: HashMap<(u32, u64), CardPreview>,
    /// What answering a card waits for: (message, kind) once its body lands.
    then: Option<(String, Kind)>,
    /// A draft card's body on its way (it opens the composer when it lands).
    draft: Option<String>,
    /// Card bodies waiting to be fetched, and those on their way.
    queue: Vec<String>,
    flying: HashSet<String>,
    /// New mail that came in while the reader was not seen (opens once it is).
    unseen: Vec<String>,
    /// Cards marked read here that the server has not said are read yet.
    read_local: HashSet<String>,
    /// The conversation whose Trash and Spam messages were asked for ("Show"), and a merge that
    /// brings them in collapsed and without scrolling.
    away_for: Option<String>,
    quiet_merge: bool,
    /// When a spare card page may be made (a moment after the conversation opened).
    spare_after: Option<std::time::Instant>,
    mark_plan: Option<MarkRead>,
    marks: CardReadMarks,
    /// Cards that left this conversation while it was shown (deleted, moved out of a group): one
    /// that comes back (Undo) returns as it was, one line, and is not marked read until opened.
    departed: HashSet<String>,
    /// The reading the departed cards belong to (the open guard's revision and the open message):
    /// kept while the same message stays open, through a group that broke to one message and
    /// grew again (an Undo), and forgotten when another message opens.
    departed_for: Option<(u64, String)>,
    /// The conversation is being fetched again (live), and another refresh was asked meanwhile.
    refreshing: bool,
    refresh_again: bool,
}

impl Pool {
    /// The departed cards' memory for reading `session` (`departed_for`): another reading starts
    /// it afresh, the same one keeps it.
    fn departed_session(&mut self, session: (u64, String)) {
        if self.departed_for.as_ref() != Some(&session) {
            self.departed.clear();
            self.departed_for = Some(session);
        }
    }

    /// A card in `conv` that left while this message was shown and came back (an Undo) returns as
    /// it was: one line, never expanded for being unread nor marked read until the user opens it,
    /// and the ring not put on it.
    fn collapse_returned(&self, conv: &mut Conv) {
        if self.departed.is_empty() { return; }
        for i in 0..conv.len() {
            if i != conv.main && self.departed.contains(&conv.cards[i].id) { conv.open_quiet(i, false); }
        }
        if conv.cards.get(conv.focus).is_some_and(|k| self.departed.contains(&k.id)) { conv.focus = conv.main; }
    }

    /// An explicit open (Enter) of a stack shown as a passive preview (its plan `Never`): read
    /// marks run from now, by the setting's delay. Cards already marked stay as they are.
    pub(super) fn wake_read_tracking(&mut self, plan: MarkRead) -> bool {
        if !matches!(self.mark_plan, None | Some(MarkRead::Never)) || plan == MarkRead::Never { return false; }
        self.mark_plan = Some(plan);
        true
    }

    pub(super) fn start_read_tracking(&mut self, plan: MarkRead) {
        self.mark_plan = Some(plan);
        self.marks = CardReadMarks::default();
    }

    pub(super) fn clear_read_visibility(&mut self) { self.marks.waiting.clear(); }

    /// Messages marked unread on purpose, from any control: a card of them expanded in view is not
    /// marked read again by itself while it stays so (`CardReadMarks::keep_unread`).
    pub(super) fn keep_unread(&mut self, ids: &[String]) { self.marks.keep_unread(ids); }

    pub(super) fn read_pending(&self, id: &str) -> bool { self.read_local.contains(id) }

    fn refuse_read(&mut self, conv: &mut crate::ui::thread_view::Conv, id: &str) -> bool {
        if !self.read_local.remove(id) { return false; }
        let Some(index) = conv.index_of(id) else { return false };
        conv.cards[index].unread = true;
        true
    }
}

/// Threading is on (Settings > Reading): only then does a message show as a conversation.
fn threading_on() -> bool { crate::msgload::threading(&settings::snapshot()) }

/// The line about what a conversation leaves out: "1 message in Trash", "3 messages in Trash
/// or Spam"; empty for none.
#[cfg(test)]
#[test]
fn an_explicit_open_of_a_preview_starts_its_read_marks_and_keeps_those_made() {
    let mut pool = Pool::default();
    pool.start_read_tracking(MarkRead::Never);
    assert!(pool.marks.observe(&["a"], MarkRead::Never, std::time::Instant::now()).is_empty());
    assert!(pool.wake_read_tracking(MarkRead::Now), "Enter on the previewed stack");
    assert_eq!(pool.mark_plan, Some(MarkRead::Now));
    assert!(!pool.wake_read_tracking(MarkRead::After(std::time::Duration::from_secs(3))), "an open's own plan stays");
    assert!(!Pool::default().wake_read_tracking(MarkRead::Never));
}

pub(super) fn hidden_line(trash: usize, junk: usize) -> String {
    let n = trash + junk;
    if n == 0 { return String::new(); }
    let place = match (trash > 0, junk > 0) { (true, true) => "Trash or Spam", (false, true) => "Spam", _ => "Trash" };
    format!("{n} {} in {place}", if n == 1 { "message" } else { "messages" })
}

/// The names Reply all to a message goes to, as the reply bar says them: "A, B and C".
pub(super) fn say_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The cards of a conversation from its messages (the server's thread list, any order).
pub(super) fn cards_of(open_id: &str, thread: &[Value]) -> (Vec<Card>, String) {
    let rows = crate::msgload::thread_rows(open_id, thread);
    let mut main = open_id.to_string();
    let cards = rows.into_iter().zip(thread).map(|(t, m)| {
        if t.current { main = t.id.clone(); }
        let mut avatar_sender = mail::avatar_sender(m, false);
        avatar_sender.id = t.id.clone();
        Card {
            initials: rp::initials(&t.sender),
            email: m["from"][0]["email"].as_str().unwrap_or("").to_string(),
            avatar_sender,
            draft: m["keywords"]["$draft"].as_bool() == Some(true),
            received: m["receivedAt"].as_str().unwrap_or("").to_string(),
            away: {
                // in the card's own account (a unified row's folder ids are not the active one's)
                let roles = mail::message_roles(&t.id, m);
                !roles.is_empty() && roles.iter().all(|r| r == "trash" || r == "junk")
            },
            id: t.id, sender: t.sender, date: t.date, preview: t.preview, unread: t.unread,
        }
    }).collect();
    (cards, main)
}

impl Shell {
    // ---------------- opening ----------------

    /// The open message landed with its conversation (`thread`, two or more messages): its cards,
    /// the newest (with the open message and the unread ones) expanded, the rest collapsed and the
    /// long runs folded; the first layout goes to the newest (or first unread) card.
    pub(super) fn conv_open(&mut self, cx: &mut Cx<'_, Msg>, id: &str, thread: &[Value], quiet: bool, saved: Option<CardView>) {
        // what Trash and Spam hold of another conversation stays out until asked for
        if self.rx.cards.away_for.as_deref() != Some(id) { self.rx.cards.away_for = None; }
        let (shown, hidden) = self.conv_visible(id, thread);
        mail::set_conv_messages(thread.to_vec());
        self.reader.conv_hidden = hidden;
        // a similar-emails group's stack (`mail::similar_thread`): what it shows, to follow the list
        self.rx.group_shown = mail::stacked_state(id, &shown);
        self.reader.similar = self.rx.group_shown.is_some();
        let thread = shown.as_slice();
        if thread.len() < 2 { self.reader.conv = None; crate::mailview::set_conv_bg(None); self.rx.ring_on_open = None; return; }
        crate::mailview::set_conv_bg(Some(self.card_bg()));
        // each card acts from its own mailbox (`mail::CONV`), so the thread's mailboxes are kept
        let (cards, main) = cards_of(id, thread);
        let mut conv = Conv::new(cards, &main);
        let restoring = saved.is_some();
        if let Some(saved) = saved { conv.restore_view(saved); }
        // the list's own message shows its body (a card opened from a ringed one stays open)
        conv.open_quiet(conv.main, true);
        // the same reading (a group that broke to one message grew again, an Undo): the cards that
        // left come back as they were, collapsed and unread, never opened (nor read) by themselves
        self.rx.cards.departed_session((self.reader.guard.revision(), id.to_string()));
        self.rx.cards.collapse_returned(&mut conv);
        if quiet {
            for i in 0..conv.len() {
                if i != conv.main && conv.cards[i].away { conv.open_quiet(i, false); }
            }
            conv.focus = conv.main;
        }
        self.timers.cancel(Timer::MarkRead);
        // the cards start where their state says, not where an earlier visit left them
        let anim = cx.anim();
        for (i, c) in conv.cards.iter().enumerate() {
            anim.set(("thread-card", c.id.as_str()), if conv.is_open(i) { 1.0f32 } else { 0.0 });
            anim.set(("thread-row", c.id.as_str()), if conv.is_folded(i) { 0.0f32 } else { 1.0 });
        }
        self.reader.card_frac.clear();
        self.reader.row_frac.clear();
        self.reader.cards.clear();
        // every card page is blanked and freed: a card of this conversation shown again (the
        // same thread reopened) gets its page shown again and measured, never a stale height
        self.release_card_pages();
        self.rx.cards.prepared.clear();
        self.rx.cards.images.clear();
        self.rx.cards.then = None;
        self.reader.conv = Some(conv);
        self.reader.open_scroll = true;
        self.reader.anchor = None;
        self.rx.cards.clear_read_visibility();
        self.rx.cards.unseen.clear();
        self.rx.cards.spare_after = None;
        // not seen (the window hidden): the cards other than the list's message wait collapsed
        if !restoring && !self.conv_seen(cx) {
            let main = self.reader.conv.as_ref().map(|c| c.main).unwrap_or(0);
            for i in self.reader.conv.as_ref().map(|c| c.opened()).unwrap_or_default().into_iter().filter(|&i| i != main) {
                if let Some(c) = self.reader.conv.as_mut() { c.open_quiet(i, false); self.rx.cards.unseen.push(c.cards[i].id.clone()); }
                cx.anim().set(("thread-card", self.rx.cards.unseen.last().map(String::as_str).unwrap_or("")), 0.0f32);
            }
        }
        for i in self.reader.conv.as_ref().map(|c| c.opened()).unwrap_or_default() { self.card_opened(cx, i); }
        self.refresh_quick_who();
        // Enter opened a group's row: the keyboard goes into its cards ("This message")
        if self.rx.ring_on_open.take().as_deref() == Some(id) { self.ring_into_cards(cx, id); }
    }

    /// A card's fill as the page colour (`mailview::set_conv_bg`).
    fn card_bg(&self) -> String {
        let c = rp::card_fill(&self.col.pal);
        format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
    }

    /// The messages a conversation shows (Gmail): outside Trash and Junk, those only in Trash or
    /// Junk are left out (a card deleted from its menu does not come back with the next sync);
    /// opened from Trash or Junk, all of them. The list's own message always shows.
    /// Answers the messages shown and the line about the rest ("2 messages in Trash"; empty when
    /// nothing is left out). "Show" on that line (`ConvHidden`) shows them for this conversation.
    pub(super) fn conv_visible(&self, open: &str, thread: &[Value]) -> (Vec<Value>, String) {
        // a similar-emails group shows every message its row stands for (in Trash too, in a tag's
        // view): the stack, its label and the toolbar's scope are the row's
        if thread.iter().any(|m| m["__similar"] == true) { return (thread.to_vec(), String::new()); }
        let viewing = mail::mailbox_role(self.open.as_deref().unwrap_or(""));
        let show_away = matches!(viewing.as_str(), "trash" | "junk") || self.rx.cards.away_for.as_deref() == Some(open);
        let (shown, trash, junk) = mail::conversation_visibility(open, thread, show_away);
        (shown, hidden_line(trash, junk))
    }

    /// "Show" on the line about what the conversation leaves out: those messages come in,
    /// collapsed, for this conversation.
    pub(super) fn conv_show_hidden(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(open) = self.reader.guard.current().map(String::from) else { return };
        self.rx.cards.away_for = Some(open);
        self.rx.cards.quiet_merge = true;
        self.conv_refresh(cx);
    }

    /// Who the reply bar answers: the people Reply all to the newest message goes to, worked out
    /// as the composer will (`compose::reply_all_recipients_in`: never the user's own addresses, nor
    /// one the message was forwarded from).
    pub(super) fn refresh_quick_who(&mut self) {
        let Some(c) = self.reader.conv.as_ref() else { return };
        let Some(i) = c.newest() else { return };
        let id = c.cards[i].id.clone();
        let Some(m) = self.card_message(&id) else { return };
        let (me, _) = self.compose_login();
        let active = self.rec_account();
        let login = crate::other_addresses::login_for_message(&id, &active);
        let mut own = crate::identity_addresses();
        own.extend(crate::other_addresses::for_login(login));
        let (to, cc) = crate::compose::reply_all_recipients_in(&m, &me, &own, self.shared_mailbox_email(&id).as_deref());
        let names: Vec<String> = to.iter().chain(&cc).map(|(n, e)| if n.trim().is_empty() { e.clone() } else { n.trim().to_string() }).collect();
        self.reader.quick_who = say_names(&names);
    }

    /// The whole message of card `id`: the open one as fetched, a loaded card's, else the list's copy.
    pub(super) fn card_message(&self, id: &str) -> Option<Value> {
        if self.reader.guard.current() == Some(id) { if let Some(m) = &self.rx.msg { return Some(m.as_ref().clone()); } }
        if let Some(m) = self.reader.cards.get(id).and_then(|b| b.msg.as_ref()) { return Some(m.as_ref().clone()); }
        mail::email(id)
    }

    // ---------------- clicks ----------------

    /// A click on card `i`: a collapsed one expands where it is, an expanded one collapses; its
    /// header stays where it was on screen. A draft opens in the composer.
    pub(super) fn card_toggle(&mut self, cx: &mut Cx<'_, Msg>, i: usize) {
        let Some(c) = self.reader.conv.as_mut() else { return };
        // a draft opens the composer; the list's own message (a draft it could not take) expands
        if i != c.main && c.cards.get(i).is_some_and(|k| k.draft) { return self.card_draft(cx, i); }
        self.reader.anchor_card(i);
        self.reader.kb_focus = false;
        let Some(c) = self.reader.conv.as_mut() else { return };
        if c.toggle(i) { self.card_opened(cx, i); }
        cx.request_redraw_all();
    }

    /// The divider over card `first` shows its cards, where it was.
    pub(super) fn card_unfold(&mut self, cx: &mut Cx<'_, Msg>, first: usize) {
        if let Some(c) = self.reader.conv.as_mut() { c.unfold(first); c.focus = first; }
        self.reader.anchor_card(first);
        cx.request_redraw_all();
    }

    /// Expand all (`open`) or Collapse all (the ⋯ menu, the palette, ; and :).
    pub(super) fn conv_all(&mut self, cx: &mut Cx<'_, Msg>, open: bool) {
        let Some(c) = self.reader.conv.as_mut() else { return };
        let keep = c.focus;
        if open { c.expand_all(); } else { c.collapse_all(); }
        self.reader.anchor_card(keep);
        for i in self.reader.conv.as_ref().map(|c| c.opened()).unwrap_or_default() { self.card_opened(cx, i); }
        cx.request_redraw_all();
    }

    /// Fetch the body of an expanded card unless it is the message the reader already holds.
    fn card_opened(&mut self, cx: &mut Cx<'_, Msg>, i: usize) {
        let Some(c) = self.reader.conv.as_ref() else { return };
        let Some(card) = c.cards.get(i).cloned() else { return };
        let main = i == c.main;
        // a body still on its way that nothing fetches any more (dropped while the card was
        // closed) is asked for again
        let stalled = self.reader.cards.get(&card.id).is_some_and(|b| b.state == rp::Shown::Loading)
            && !self.rx.cards.queue.contains(&card.id) && !self.rx.cards.flying.contains(&card.id);
        if !main && (!self.reader.cards.contains_key(&card.id) || stalled) {
            let head = Head {
                from: card.sender.clone(), email: card.email.clone(), initials: card.initials.clone(), date: card.date.clone(),
                avatar_sender: card.avatar_sender.clone(), ..Head::default()
            };
            self.reader.cards.entry(card.id.clone()).or_insert_with(|| CardBody::loading(head));
            self.load_card(cx, &card.id);
        }
    }

    /// Use the rendered viewport, including scroll and expansion, to start or finish read marks.
    fn conv_marks_in_view(&mut self, cx: &mut Cx<'_, Msg>, on: bool) {
        let Some(plan) = self.rx.cards.mark_plan.filter(|plan| *plan != MarkRead::Never) else { return };
        if !on || !self.conv_seen(cx) || self.modal_open() {
            self.rx.cards.clear_read_visibility();
            return;
        }
        // a card marked unread on purpose stays so while it shows expanded
        if let Some(c) = self.reader.conv.as_ref() {
            let shown: HashSet<String> = (0..c.len()).filter(|&i| c.is_open(i) && !c.is_folded(i) && self.reader.card_in_view(i))
                .map(|i| c.cards[i].id.clone()).collect();
            self.rx.cards.marks.keep_shown(&shown);
        }
        let visible: Vec<_> = self.reader.visible_unread_cards().collect();
        let now = cx.now();
        let read = self.rx.cards.marks.observe(&visible, plan, now);
        if let Some(next) = self.rx.cards.marks.next() {
            self.timers.arm_in(Timer::ConvMark, now, next.saturating_duration_since(now));
        }
        if read.is_empty() { return; }
        for id in read { self.card_read(cx, &id); }
        cx.request_redraw_all();
    }

    /// Card `id` was read: its row and the server (the list row too, when it is listed).
    pub(super) fn card_read(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        if let Some(c) = self.reader.conv.as_mut() { if let Some(i) = c.index_of(id) { if !c.cards[i].unread { return; } c.mark_read(i); } }
        // read here until the server says so too (a merge before the write lands keeps it read)
        self.rx.cards.read_local.insert(id.to_string());
        self.mark_read(cx, id);
    }

    pub(super) fn restore_failed_card_read(&mut self, id: &str, revision: Option<u64>) {
        if revision != Some(self.reader.guard.revision()) { return; }
        if let Some(conv) = self.reader.conv.as_mut() { self.rx.cards.refuse_read(conv, id); }
    }

    /// A draft in the conversation: its body, then the composer (as opening it from Drafts does).
    fn card_draft(&mut self, cx: &mut Cx<'_, Msg>, i: usize) {
        let Some(id) = self.reader.conv.as_ref().and_then(|c| c.cards.get(i)).map(|k| k.id.clone()) else { return };
        self.rx.cards.draft = Some(id.clone());
        self.load_card(cx, &id);
    }

    /// The keys of a conversation in the reader: j / n the next card (or divider), k / p the one
    /// before, Enter / o expands or collapses it (unfolds a divider), ; expands all, : collapses
    /// all. True: taken.
    /// Enter on a similar-emails group's row whose stack shows: the keyboard goes into its cards
    /// ("This message"), and an open that was a passive preview reads as an open from now on.
    /// False: the stack of `row` is not on screen yet.
    pub(super) fn ring_into_cards(&mut self, cx: &mut Cx<'_, Msg>, row: &str) -> bool {
        if self.reader.conv.is_none() || mail::similar_row_of(row).map(|g| g.0) != self.reader.guard.current().and_then(|o| mail::similar_row_of(o)).map(|g| g.0) {
            return false;
        }
        self.rx.ring_on_open = None;
        self.reader.kb_focus = true;
        self.focus.focus(super::Fid::Reader);
        let plan = rp::mark_plan(crate::msgload::mark_delay(&settings::snapshot()), true);
        if self.rx.cards.wake_read_tracking(plan) { self.conv_marks_in_view(cx, true); }
        cx.request_redraw_all();
        true
    }

    pub(super) fn conv_key(&mut self, cx: &mut Cx<'_, Msg>, name: &KeyName, mods: Mods) -> bool {
        if self.reader.conv.is_none() || mods.ctrl || mods.alt { return false; }
        let single = settings::bool_pref("singleKeyShortcuts", true);
        // in a similar-emails group's cards (the ring on), Down and Up step between them as n and p
        // do (the mockup's option A); elsewhere the arrows scroll
        let ring = self.reader.similar && self.reader.kb_focus;
        let step = match name {
            KeyName::Down if ring => Some(true),
            KeyName::Up if ring => Some(false),
            // n / p walk the messages (Gmail); j / k stay the next / previous email
            KeyName::Char('n') if single => Some(true),
            KeyName::Char('p') if single => Some(false),
            _ => None,
        };
        if let Some(fwd) = step {
            if let Some(c) = self.reader.conv.as_mut() { c.step(fwd); }
            // from a toolbar button (Tab to More, then P): the keyboard comes back to the cards, so
            // the ring shows where the next key acts
            if !self.focus.is_focused(super::Fid::Reader) { self.move_layout_focus(super::Fid::Reader); }
            self.reader.kb_focus = true;
            let f = self.reader.conv.as_ref().map(|c| c.focus).unwrap_or(0);
            self.reader.reveal_card(f);
            cx.request_redraw_all();
            return true;
        }
        match name {
            KeyName::Enter => {}
            KeyName::Char('o') if single => {}
            KeyName::Char(';') if single => { self.conv_all(cx, true); return true; }
            KeyName::Char(':') if single => { self.conv_all(cx, false); return true; }
            _ => return false,
        }
        let f = self.reader.conv.as_ref().map(|c| c.focus).unwrap_or(0);
        self.reader.anchor_card(f);
        if !self.focus.is_focused(super::Fid::Reader) { self.move_layout_focus(super::Fid::Reader); }
        self.reader.kb_focus = true;
        let act = self.reader.conv.as_mut().map(|c| c.activate()).unwrap_or(Activated::Nothing);
        match act {
            Activated::Toggled(i, true) => self.card_opened(cx, i),
            Activated::Draft(i) => self.card_draft(cx, i),
            _ => {}
        }
        cx.request_redraw_all();
        true
    }

    /// The card the keyboard's ring is on, when it is not the list's own message: the action keys
    /// (r, Shift+R, f, e, #, u, s, !, v, l) act on it while the ring shows, and so do the toolbar,
    /// its More and the palette (`reading::ReaderScope::Card`). A wheel, a press in the reader
    /// (not on the toolbar) or the keyboard leaving the reader takes the ring away.
    pub(super) fn ring_card(&self) -> Option<(usize, String)> {
        // the one resolver (`ring_target`: the keyboard in the reader, the card in view), less the
        // open message's own card and a draft
        let (i, id) = self.ring_target()?;
        let c = self.reader.conv.as_ref()?;
        c.cards.get(i).filter(|k| i != c.main && !k.draft).map(|_| (i, id))
    }

    /// A mail key while the ring is on a card: answered or acted on for that message. True: taken.
    pub(super) fn ring_key(&mut self, cx: &mut Cx<'_, Msg>, name: &KeyName, mods: Mods) -> bool {
        if mods.ctrl || mods.alt { return false; }
        let Some((i, id)) = self.ring_card() else { return false };
        // the table's mail keys (single keys only while single-key shortcuts are on)
        let action = match crate::shortcuts::resolve_key(crate::shortcuts::Place::Mail, self.key_ctx(), name, mods) {
            crate::shortcuts::Action::Mail(a) => a,
            _ => return false,
        };
        // the menus the keys open (v moves, l tags) are the ring card's too, as its actions are
        match action {
            "move-menu" => { self.open_picker_for(cx, vec![id], false); return true; }
            "tag-menu" => {
                let r = self.reader.tool_rect(Tool::Tag).unwrap_or_default();
                self.tag_menu_ids(cx, vec![id], false, (r.x, r.bottom()));
                return true;
            }
            _ => {}
        }
        match crate::ui::actions::action_do(action) {
            Some(crate::ui::actions::Do::Compose(k)) => self.card_answer(cx, k, i),
            Some(crate::ui::actions::Do::Mail(a)) => {
                // the card's own menu says Not spam for a message in Junk; so does its `!`
                let a = mail::spam_action(&a, &mail::message_role(&id)).to_string();
                // E is the card's own Archive slot (Restore in Trash, Move to Inbox in Archive), as
                // its toolbar button says
                let a = if a == "archive" { super::reading::SLOT } else { a.as_str() };
                self.act_scope(cx, super::reading::ReaderScope::Card(id), a);
            }
            None => return false,
        }
        cx.request_redraw_all();
        true
    }

    /// Reply (or another answer) to card `i`'s message; one not loaded yet is fetched first.
    pub(super) fn card_answer(&mut self, cx: &mut Cx<'_, Msg>, kind: Kind, i: usize) {
        let Some(id) = self.reader.conv.as_ref().and_then(|c| c.cards.get(i)).map(|k| k.id.clone()) else { return };
        self.card_answer_id(cx, kind, &id);
    }

    /// The same for message `id` (a menu keeps the id: the cards' places can change while it is up).
    pub(super) fn card_answer_id(&mut self, cx: &mut Cx<'_, Msg>, kind: Kind, id: &str) {
        let id = id.to_string();
        let loaded = (self.reader.guard.current() == Some(id.as_str()) && self.rx.msg.is_some())
            || self.reader.cards.get(&id).is_some_and(|b| b.msg.is_some());
        if kind == Kind::Forward {
            let cached = loaded.then(|| self.card_message(&id)).flatten();
            return self.load_and_answer(cx, kind, &id, cached);
        }
        match (loaded, self.card_message(&id)) {
            (true, Some(m)) => self.compose_answer(cx, kind, &id, &m),
            _ => {
                self.rx.cards.then = Some((id.clone(), kind));
                self.load_card(cx, &id);
                cx.request_redraw_all();
            }
        }
    }

    /// The reply bar: Reply all to the newest message.
    pub(super) fn quick_reply(&mut self, cx: &mut Cx<'_, Msg>) {
        match self.reader.conv.as_ref().and_then(|c| c.newest()) {
            Some(i) => self.card_answer(cx, Kind::ReplyAll, i),
            None => self.compose(cx, Kind::ReplyAll, false),
        }
    }

    /// Card `i`'s ⋯ menu: what the message's context menu does, for that message, and the whole
    /// conversation's Expand all / Collapse all.
    pub(super) fn card_menu(&mut self, cx: &mut Cx<'_, Msg>, i: usize) { self.card_menu_at(cx, i, None) }

    /// Card `i`'s menu, under its ⋯ or at a point (a right-click on the card).
    pub(super) fn card_menu_at(&mut self, cx: &mut Cx<'_, Msg>, i: usize, at: Option<(f32, f32)>) {
        let Some(id) = self.reader.conv.as_ref().and_then(|c| c.cards.get(i)).map(|k| k.id.clone()) else { return };
        let r = self.reader.part_rect(rp::Part::CardMore(i as u16)).unwrap_or_default();
        let at = at.unwrap_or((r.x, r.bottom()));
        let m = self.card_message(&id).unwrap_or_default();
        let unread = m["keywords"]["$seen"].as_bool() != Some(true);
        let flagged = m["keywords"]["$flagged"].as_bool() == Some(true);
        let junk = mail::message_role(&id) == "junk";
        let d = |c: Cmd| Pick::Do(c);
        let enabled = |action| self.shared_action_error(std::slice::from_ref(&id), action, mail::CONV).is_none();
        let items = vec![
            Item::new(d(Cmd::CardAnswer(id.clone(), Kind::Reply)), "&Reply").icon(icons::REPLY).hint("R"),
            Item::new(d(Cmd::CardAnswer(id.clone(), Kind::ReplyAll)), "Reply &all").icon(icons::REPLY_ALL).hint("Shift+R"),
            Item::new(d(Cmd::CardAnswer(id.clone(), Kind::Forward)), "&Forward").icon(icons::FWD).hint("F"),
            Item::new(d(Cmd::CardMail(if unread { "read!" } else { "unread!" }.into())), if unread { "Mark as r&ead" } else { "Mark as &unread" }).icon(icons::UNREAD).enabled(enabled("read")).sep(),
            Item::new(d(Cmd::CardMail(if flagged { "unstar" } else { "star" }.into())), if flagged { "Uns&tar" } else { "&Star" }).icon(icons::STAR).enabled(enabled("star")),
            Item::new(d(Cmd::Move), "&Move to\u{2026}").icon(icons::MOVE_TO).enabled(enabled("move")).sep(),
            Item::new(d(Cmd::CardMail("archive".into())), "Arc&hive").icon(icons::ARCHIVE).enabled(enabled("archive")),
            Item::new(d(Cmd::CardMail(if junk { "notspam" } else { "spam" }.into())), if junk { "&Not spam" } else { "Report s&pam" }).icon(icons::SPAM).enabled(enabled(if junk { "notspam" } else { "spam" })),
            Item::new(d(Cmd::CardMail("delete".into())), "&Delete").icon(icons::DELETE).enabled(enabled("delete")),
            Item::new(d(Cmd::Thread(true)), "E&xpand all").hint(";").sep(),
            Item::new(d(Cmd::Thread(false)), "&Collapse all").hint(":"),
        ];
        let copies = self.copy_rows(std::slice::from_ref(&id));
        let mut nodes: Vec<_> = items.into_iter().map(|item| {
            if item.id == d(Cmd::Move) { self.move_picker_node(item, std::slice::from_ref(&id)) }
            else { mdshared_ui::submenu::MarkedNode::new(item) }
        }).collect();
        if !copies.is_empty() {
            nodes.push(mdshared_ui::submenu::MarkedNode::submenu(
                Item::new(d(Cmd::CopyAccount), "Copy to").icon(mdshared_ui::glyph::COPY).sep(), copies,
            ));
        }
        self.set_menu_targets(vec![id], false);
        self.menu = Some(WinMenu::tree(nodes, at, 220.0, cx.high_contrast()));
        cx.request_redraw_all();
    }

    /// A mail action from a card's menu: from the card's own mailbox, never the folder shown.
    pub(super) fn card_act(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, action: &str) {
        if let Some(ids) = super::reading::still_here(&ids, |id| self.card_is_here(id)) {
            self.card_act_with_confirm(cx, ids, action, false);
        }
    }

    pub(super) fn card_is_here(&self, id: &str) -> bool {
        self.reader.conv.as_ref().is_some_and(|c| c.index_of(id).is_some())
    }

    pub(super) fn card_act_with_confirm(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, action: &str, confirmed: bool) {
        // marked unread here: the server's state comes through the next merge as it is
        if action.starts_with("unread") { for id in &ids { self.rx.cards.read_local.remove(id); } }
        if !self.act_in(cx, ids.clone(), action, mail::CONV, confirmed, false) { return; }
        // deleted or reported: the card leaves the conversation at once (the server's answer
        // and the next sync confirm it); archived or moved, it stays where it is
        if matches!(action, "delete" | "spam") {
            for id in &ids {
                if self.demo { self.demo_out.gone.insert(id.clone()); }
                self.conv_drop(cx, id);
            }
        }
    }

    /// Card `id` leaves the conversation where it is shown: its body and page go, the reply box
    /// answers the newest message left.
    pub(super) fn conv_drop(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let anchor_id = self.view_anchor_id(Some(id));
        let Some(c) = self.reader.conv.as_mut() else { return };
        if !c.remove(id) { return; }
        self.rx.cards.departed.insert(id.to_string());
        self.reader.cards.remove(id);
        // the ring was on it (or its place changed): the action keys go back to the open message
        self.reader.kb_focus = false;
        self.after_conv_change(anchor_id);
        cx.request_redraw_all();
    }

    /// The id of the card the view holds still (its index changes when cards come or go).
    fn anchor_id(&self) -> Option<(String, f32)> {
        let (i, y) = self.reader.anchor?;
        Some((self.reader.conv.as_ref()?.cards.get(i)?.id.clone(), y))
    }

    /// The card to hold still while cards come or go: the held one, else the first card in view
    /// (not `going`, the one leaving), so what is on screen does not move when a card above it goes.
    fn view_anchor_id(&self, going: Option<&str>) -> Option<(String, f32)> {
        if let Some(a) = self.anchor_id() { return Some(a); }
        let c = self.reader.conv.as_ref()?;
        let (first, y) = self.reader.first_visible()?;
        // the first card in view that stays (the leaving one's place goes to the next)
        let i = (first..c.len()).find(|&i| Some(c.cards[i].id.as_str()) != going)?;
        let dy = self.reader.card_screen(i).zip(self.reader.card_screen(first)).map(|((a, _), (b, _))| a - b).unwrap_or(0.0);
        Some((c.cards[i].id.clone(), y + dy))
    }

    /// After cards came or went: the per-index motion starts again from the state, the held
    /// card is held by its new index, the reply box names who the newest message's answer goes to.
    fn after_conv_change(&mut self, anchor_id: Option<(String, f32)>) {
        self.reader.card_frac.clear();
        self.reader.row_frac.clear();
        self.reader.anchor = anchor_id.and_then(|(id, y)| self.reader.conv.as_ref()?.index_of(&id).map(|i| (i, y)));
        self.refresh_quick_who();
    }

    /// The open conversation again from the server (a reply sent, a push, a card's action
    /// written): `conv_merged` brings the change in place. One fetch at a time; a refresh asked
    /// meanwhile runs once more when it lands.
    pub(super) fn conv_refresh(&mut self, cx: &mut Cx<'_, Msg>) {
        // (a single message too: an answer to it makes it a conversation, in place)
        let Some(open) = self.reader.guard.current().map(String::from).filter(|_| self.reader.is_ready() && threading_on()) else { return };
        // a similar-emails group is the list's, not a server thread: its members as listed now,
        // with the read state the list has (it takes each mark at once, so the cards follow it)
        if let Some(group) = mail::similar_thread(&open) {
            for m in &group { self.rx.cards.read_local.remove(&crate::unified::same_source(&open, m["id"].as_str().unwrap_or(""))); }
            return self.conv_merged(cx, &open, group);
        }
        match &self.session {
            Session::Demo { .. } => { let t = self.listed_thread(&open); self.conv_merged(cx, &open, t); }
            Session::Live { client, .. } => {
                // the conversation of the open message's own login and account (`row_client`)
                let Some(c) = self.row_client(&open) else { return };
                if self.rx.cards.refreshing { self.rx.cards.refresh_again = true; return; }
                self.rx.cards.refreshing = true;
                let session = client.clone();
                std::thread::spawn(move || {
                    let res = c.thread_emails(crate::unified::real_id(&open)).map(|mut list| {
                        list.sort_by_key(|x| x["receivedAt"].as_str().unwrap_or("").to_string());
                        // the next open of this conversation reads it from the cache: the new list
                        if let Some(tid) = list.first().and_then(|m| m["threadId"].as_str()).map(String::from) {
                            let (gen, acct) = (crate::bodycache::generation(), c.account_scope());
                            crate::bodycache::with(|b| { b.put_thread_gen(gen, &acct, &tid, list.clone()); });
                        }
                        list
                    });
                    post::hop(move |sh, cx| {
                        sh.rx.cards.refreshing = false;
                        if !sh.is_live(&session) { return; }
                        if let Ok(list) = res { sh.conv_merged(cx, &open, list); }
                        if std::mem::take(&mut sh.rx.cards.refresh_again) { sh.conv_refresh(cx); }
                    });
                });
            }
            _ => {}
        }
    }

    /// The conversation of `open` as the server (or the demo) has it now, brought in place:
    /// new cards grow in at their date, expanded, and come into view; gone ones leave.
    pub(super) fn conv_merged(&mut self, cx: &mut Cx<'_, Msg>, open: &str, thread: Vec<Value>) {
        // still the same message on screen
        if self.reader.guard.current() != Some(open) || thread.is_empty() { return; }
        self.ai_note_thread_policy(open, &thread);
        let quiet = std::mem::take(&mut self.rx.cards.quiet_merge);
        if self.reader.conv.is_none() {
            return self.conv_grew(cx, open, &thread, quiet);
        }
        let (thread, hidden) = self.conv_visible(open, &thread);
        self.reader.conv_hidden = hidden;
        self.rx.group_shown = mail::stacked_state(open, &thread);
        self.reader.similar = self.rx.group_shown.is_some();
        let similar = self.reader.similar;
        let (cards, _) = cards_of(open, &thread);
        mail::set_conv_messages(thread);
        let seen = self.conv_seen(cx);
        let near_bottom = self.reader.near_bottom();
        let anchor_id = self.view_anchor_id(None);
        let read_local = self.rx.cards.read_local.clone();
        let Some(c) = self.reader.conv.as_mut() else { return };
        let was_open: HashSet<String> = c.opened().into_iter().map(|i| c.cards[i].id.clone()).collect();
        let was_draft: HashSet<String> = c.cards.iter().filter(|k| k.draft).map(|k| k.id.clone()).collect();
        let before: Vec<String> = c.cards.iter().map(|k| k.id.clone()).collect();
        let mut added = c.merge(cards, seen);
        // cards that left (a move, a delete seen by the server) are remembered for this visit
        let gone: Vec<String> = before.into_iter().filter(|id| c.index_of(id).is_none()).collect();
        // a card that came back (an Undo, a move back) is not new mail: one line, as it was, its read
        // state its own, and no automatic mark until the user opens it; a similar-emails group's
        // member that joins read comes in one line too
        let departed = &mut self.rx.cards.departed;
        departed.extend(gone);
        let returned: Vec<String> = added.iter().filter(|id| departed.contains(*id)).cloned().collect();
        for id in &added {
            if let Some(i) = c.index_of(id).filter(|&i| returned.contains(id) || (similar && !c.cards[i].unread)) { c.open_quiet(i, false); }
        }
        added.retain(|id| !returned.contains(id));
        // read here and not yet on the server: no unread dot coming back for a moment
        let mut acked: Vec<String> = Vec::new();
        for k in c.cards.iter_mut().filter(|k| read_local.contains(&k.id)) { if k.unread { k.unread = false; } else { acked.push(k.id.clone()); } }
        // "Show" brought in Trash and Spam messages: they come in collapsed, out of the way; new
        // mail in the same fetch is new mail as ever
        let mut shown_away: Vec<String> = Vec::new();
        if quiet {
            shown_away = added.iter().filter(|id| c.index_of(id).is_some_and(|i| c.cards[i].away)).cloned().collect();
            for id in &shown_away { if let Some(i) = c.index_of(id) { c.open_quiet(i, false); } }
            added.retain(|id| !shown_away.contains(id));
        }
        // a held send that went while the reader was not seen opens once it is
        let went_unseen: Vec<String> = if seen { Vec::new() } else { c.cards.iter().filter(|k| was_draft.contains(&k.id) && !k.draft).map(|k| k.id.clone()).collect() };
        let now_open: Vec<String> = c.opened().into_iter().map(|i| c.cards[i].id.clone()).collect();
        let ids: HashSet<String> = c.cards.iter().map(|k| k.id.clone()).collect();
        let added_cards: Vec<Card> = added.iter().filter_map(|id| c.index_of(id).map(|i| c.cards[i].clone())).collect();
        // a held send that went (a draft card that is a message now) comes into view as a new one would
        let went: Vec<Card> = now_open.iter().filter(|id| !was_open.contains(*id) && !added.contains(*id)).filter_map(|id| c.index_of(id).map(|i| c.cards[i].clone())).collect();
        self.reader.cards.retain(|k, _| ids.contains(k));
        for id in acked { self.rx.cards.read_local.remove(&id); }
        let anim = cx.anim();
        for id in added.iter().chain(&shown_away) { anim.set(("thread-card", id.as_str()), 0.0f32); anim.set(("thread-row", id.as_str()), 0.0f32); }
        // New mail waits collapsed while the reader is hidden. It expands when the reader returns.
        if !seen {
            let wait: Vec<String> = added_cards.iter().filter(|k| !k.draft && !shown_away.contains(&k.id)).map(|k| k.id.clone()).chain(went_unseen).collect();
            for id in wait { if !self.rx.cards.unseen.contains(&id) { self.rx.cards.unseen.push(id); } }
        }
        self.after_conv_change(anchor_id);
        // Fetch bodies for cards that just opened, including a held send that went out.
        for id in now_open.iter().filter(|id| !was_open.contains(*id)) {
            if let Some(i) = self.reader.conv.as_ref().and_then(|c| c.index_of(id)) { self.card_opened(cx, i); }
        }
        // what comes into view (gliding, no jump): never a draft (an autosaved reply), always a
        // message of one's own (a reply sent), new mail only when the view is at the bottom
        {
            let me = self.me();
            let mine = |k: &Card| me.iter().any(|a| a.eq_ignore_ascii_case(&k.email));
            if let Some(k) = added_cards.iter().chain(&went).filter(|k| !k.draft && (mine(k) || (near_bottom && seen))).max_by(|a, b| a.received.cmp(&b.received)) {
                self.reader.conv_anchor = None;
                self.reader.reveal_new = Some(k.id.clone());
            }
        }
        cx.request_redraw_all();
    }

    /// The open single message got an answer (one's own reply, or one that arrived): it becomes
    /// a conversation in place, the message where it was and the others growing in.
    fn conv_grew(&mut self, cx: &mut Cx<'_, Msg>, open: &str, thread: &[Value], quiet: bool) {
        if self.conv_visible(open, thread).0.len() < 2 {
            // still one message shown: the line about what Trash and Spam hold of it follows
            self.reader.conv_hidden = self.conv_visible(open, thread).1;
            return;
        }
        self.conv_open(cx, open, thread, quiet, None);
        // the open message's page now sits in a card: shown again on the card's fill
        if self.reader.html { self.show_page(); }
        let seen = self.conv_seen(cx);
        let Some(c) = self.reader.conv.as_ref() else { return };
        let main = c.main;
        // (a card that came back is no new mail: it neither grows in nor comes into view)
        let departed = &self.rx.cards.departed;
        let others: Vec<Card> = c.cards.iter().enumerate().filter(|(i, k)| *i != main && !departed.contains(&k.id)).map(|(_, k)| k.clone()).collect();
        let anim = cx.anim();
        for k in &others { anim.set(("thread-card", k.id.as_str()), 0.0f32); anim.set(("thread-row", k.id.as_str()), 0.0f32); }
        self.reader.open_scroll = false;
        if seen && !quiet {
            if let Some(k) = others.iter().rev().find(|k| !k.draft) {
                self.reader.conv_anchor = None;
                self.reader.reveal_new = Some(k.id.clone());
            }
        }
        cx.request_redraw_all();
    }

    /// Whether the reader is seen: the mail view shows it and the window is on screen (not in
    /// the tray, not minimized).
    pub(super) fn conv_seen(&self, cx: &mut Cx<'_, Msg>) -> bool {
        self.reader_shown() && self.view == RailItem::Mail && !cx.hidden() && cx.window().is_minimized() != Some(true)
    }

    /// Expand mail that arrived while the reader was hidden.
    fn conv_seen_now(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.rx.cards.unseen.is_empty() || !self.conv_seen(cx) { return; }
        for id in std::mem::take(&mut self.rx.cards.unseen) {
            let Some(i) = self.reader.conv.as_ref().and_then(|c| c.index_of(&id)) else { continue };
            // (opened where they are; the keyboard's ring stays where it was)
            if let Some(c) = self.reader.conv.as_mut() { c.open_quiet(i, true); }
            self.card_opened(cx, i);
        }
        cx.request_redraw_all();
    }

    /// After every event: the open message's similar-emails group as the list shows it now, against
    /// the stack the reader shows. A member that joined, left (archived from its card, undone,
    /// moved by a sync), changed its read state, a single message that a group took in, or a group
    /// that broke up: the stack is made again from the list (`conv_refresh`), or the group view
    /// gives way to the message's own (its server conversation, when it has one).
    pub(super) fn similar_follow(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(open) = self.reader.guard.current().map(String::from).filter(|_| self.reader.is_ready() && threading_on()) else { return };
        let now = mail::similar_state(&open);
        if now == self.rx.group_shown { return; }
        let was_group = self.rx.group_shown.is_some();
        self.rx.group_shown = now;
        if now.is_none() && was_group {
            // no longer a group: its stack goes, the message shows on its own, then its own
            // conversation comes in if it has one
            self.reader.similar = false;
            // the members that left are remembered for this reading: one brought back (an Undo)
            // regrows the stack collapsed and unread (`conv_open`), as in a stack that stayed
            if let Some(c) = self.reader.conv.as_ref() {
                let gone = c.cards.iter().enumerate().filter(|&(i, _)| i != c.main).map(|(_, k)| k.id.clone());
                self.rx.cards.departed.extend(gone);
            }
            self.release_card_pages();
            self.reader.cards.clear();
            self.reader.conv = None;
            self.reader.kb_focus = false;
            crate::mailview::set_conv_bg(None);
            if self.reader.html { self.show_page(); }
        }
        self.conv_refresh(cx);
        cx.request_redraw_all();
    }

    /// Whether a sync delta touches the open conversation (or the open message's thread): its
    /// thread changed or went, or one of its messages changed. Nothing else is fetched again.
    pub(super) fn conv_touched(&self, d: &crate::jmap::ListDelta) -> bool {
        let tid = self.rx.msg.as_ref().and_then(|m| m["threadId"].as_str().map(String::from));
        let Some(tid) = tid else { return false };
        if d.threads.contains_key(&tid) || d.destroyed_threads.contains(&tid) { return true; }
        let real = |i: &str| crate::unified::real_id(i).to_string();
        let ids: Vec<String> = self.reader.conv.as_ref().map(|c| c.cards.iter().map(|k| real(&k.id)).collect()).unwrap_or_default();
        d.emails.iter().any(|(id, m)| ids.contains(id) || m["threadId"] == tid.as_str())
    }

    /// A reply went out (or a send was taken back): the open conversation follows. The demo
    /// has its sent message in its own thread list (`DemoOut::thread`).
    pub(super) fn conv_after_send(&mut self, cx: &mut Cx<'_, Msg>) {
        // a single message answered becomes a conversation in place (`conv_grew`)
        self.conv_refresh(cx);
    }

    /// The demo sent `o`: when it answers a message of the open conversation, it joins that
    /// conversation (as the server's Sent copy would).
    pub(super) fn conv_demo_sent(&mut self, o: &crate::jmap::Outgoing) {
        let Some(answering) = o.answering.as_deref() else { return };
        // an answer to the open message, or to one of its conversation
        let open = self.reader.guard.current().is_some_and(|c| c == answering || crate::unified::real_id(c) == answering);
        let in_conv = self.reader.conv.as_ref().is_some_and(|c| c.index_of(answering).is_some() || c.cards.iter().any(|k| crate::unified::real_id(&k.id) == answering));
        if !open && !in_conv { return; }
        let Some(tid) = self.rx.msg.as_ref().and_then(|m| m["threadId"].as_str().map(String::from)) else { return };
        let n = self.demo_out.thread.len() + 1;
        let (name, email) = crate::recipients::split_mailbox(&o.from);
        let name = if name.trim().is_empty() { self.reader.me_name.clone() } else { name };
        let to: Vec<Value> = o.to.split(',').map(str::trim).filter(|s| !s.is_empty()).map(|a| { let (n, e) = crate::recipients::split_mailbox(a); json!({"name": n, "email": e}) }).collect();
        let at = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let sent_box = mail::role_id("sent").unwrap_or_default();
        let text = o.text.clone();
        let preview: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
        self.demo_out.thread.push(json!({
            "id": format!("demo-sent-{n}"), "threadId": tid, "mailboxIds": {sent_box: true}, "keywords": {"$seen": true},
            "from": [{"name": name, "email": email}], "to": to, "subject": o.subject, "preview": preview,
            "receivedAt": at, "sentAt": at, "size": text.len(), "hasAttachment": false, "attachments": [],
            "textBody": [{"partId": "1", "type": "text/plain"}], "htmlBody": [{"partId": "1", "type": "text/plain"}],
            "bodyValues": {"1": {"value": text}},
        }));
    }

    /// A card's "Show quoted text".
    pub(super) fn card_quote(&mut self, cx: &mut Cx<'_, Msg>, i: usize) {
        let Some(id) = self.reader.conv.as_ref().and_then(|c| c.cards.get(i)).map(|k| k.id.clone()) else { return };
        self.reader.anchor_card(i);
        if let Some(b) = self.reader.cards.get_mut(&id) { b.toggle_quote(); }
        cx.request_redraw_all();
    }

    pub(super) fn toggle_card_light(&mut self, i: usize) {
        let Some(id) = self.reader.conv.as_ref().and_then(|c| c.cards.get(i)).map(|k| &k.id) else { return };
        if !self.reader.cards.get(id).is_some_and(|b| b.html) { return; }
        if !self.reader.flipped_cards.remove(id) { self.reader.flipped_cards.insert(id.clone()); }
        if let Some(w) = self.rx.cards.webs.iter_mut().find(|w| w.owner.as_ref() == Some(id)) { w.bg.clear(); }
    }

    /// A card's "Show images": its page again, its remote content on (this message, this visit).
    pub(super) fn card_images(&mut self, cx: &mut Cx<'_, Msg>, i: usize) {
        let Some(id) = self.reader.conv.as_ref().and_then(|c| c.cards.get(i)).map(|k| k.id.clone()) else { return };
        self.rx.cards.images.insert(id.clone());
        // Invalidate the rendered page so the next placement reloads it for the same owner.
        if let Some(w) = self.rx.cards.webs.iter_mut().find(|w| w.owner.as_deref() == Some(id.as_str())) { w.bg.clear(); }
        cx.request_redraw_all();
    }

    /// Whether the links of message `msg` are off (marked as phishing, its links turned off): the
    /// open message's as the reader has them now, a conversation card's as its page has them.
    pub(super) fn att_links_off(&self, msg: &str) -> bool {
        if self.reader.guard.is_open(msg) { return crate::mailview::links_off(); }
        if let Some(w) = self.rx.cards.webs.iter().find(|w| w.owner.as_deref() == Some(msg)) { return w.web.links_off(); }
        self.scope_message(msg).is_none_or(|m| crate::ui::actions::links_off_at_open(&m, false))
    }

    /// A card's attachment `k`, as Settings > Reading > Attachment click action says: saved
    /// through the same dialog as the open message's, or previewed in the app (else opened).
    pub(super) fn card_att(&mut self, cx: &mut Cx<'_, Msg>, i: usize, k: usize) {
        let Some(id) = self.reader.conv.as_ref().and_then(|c| c.cards.get(i)).map(|c| c.id.clone()) else { return };
        let Some(b) = self.reader.cards.get(&id) else { return };
        let (Some(a), Some(m)) = (b.atts.get(k), b.msg.as_ref()) else { return };
        let Some(v) = crate::tnef::shown_attachments(m).get(a.index).cloned() else { return };
        // Settings > Reading > Attachment click action: "Download immediately" saves it; "Preview
        // when possible" previews it in the app, else opens it in the system's app (as the open
        // message's attachment does)
        if settings::str_pref("mailAttachmentAction", "preview") == "download" { return self.save_att_value(cx, v); }
        if !self.preview_att_value(cx, &id, v.clone()) { self.open_att_value(cx, &id, v); }
    }

    // ---------------- loading ----------------

    /// Fetches card `id`'s message (the cache first, as an open does), off the UI thread.
    fn load_card(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let hide_inline = settings::bool_pref("hideInlineImageAttachments", true);
        match &self.session {
            Session::Demo { .. } => {
                let m = self.rx.demo_thread.iter().find(|m| m["id"] == id).cloned()
                    .or_else(|| demo::body(id, self.demo_now)).or_else(|| crate::ui::demo_mock::thread_body(id, self.demo_now))
                    .or_else(|| self.demo_out.thread.iter().find(|m| m["id"] == id).cloned());
                let res = m.map(|mut m| {
                    if self.rx.reader_fixture { crate::tnef::demo_message(&mut m); }
                    let prepared = crate::prepare_message_body(&m);
                    (Arc::new(m), prepared)
                }).ok_or_else(|| "The demo has no such message.".to_string());
                self.card_landed(cx, id, res, hide_inline, None);
            }
            Session::Live { .. } => {
                // at most LOADS_MAX fetches at once (Expand all on a long conversation queues the
                // rest); what the user asked for (an answer, a draft) goes first
                // already on its way: what waits for it (an answer, a draft) is served when it lands
                if self.rx.cards.flying.contains(id) { return; }
                let asked = self.rx.cards.then.as_ref().is_some_and(|(t, _)| t == id) || self.rx.cards.draft.as_deref() == Some(id);
                self.rx.cards.queue.retain(|q| q != id);
                if asked { self.rx.cards.queue.insert(0, id.to_string()); } else { self.rx.cards.queue.push(id.to_string()); }
                self.pump_loads();
            }
            _ => {}
        }
    }

    /// The next queued card bodies are fetched while fewer than [`LOADS_MAX`] are on their way;
    /// a card that closed (or left) meanwhile is skipped unless something waits for it.
    fn pump_loads(&mut self) {
        let Session::Live { client, .. } = &self.session else { return };
        let hide_inline = settings::bool_pref("hideInlineImageAttachments", true);
        while self.rx.cards.flying.len() < LOADS_MAX && !self.rx.cards.queue.is_empty() {
            let id = self.rx.cards.queue.remove(0);
            if self.rx.cards.flying.contains(&id) { continue; }
            let wanted = self.reader.conv.as_ref().and_then(|c| c.index_of(&id)).is_some_and(|i| self.reader.conv.as_ref().is_some_and(|c| c.is_open(i)))
                || self.rx.cards.then.as_ref().is_some_and(|(t, _)| *t == id) || self.rx.cards.draft.as_deref() == Some(id.as_str());
            if !wanted {
                // the card closed before its turn: its waiting body goes (it is asked for again
                // when the card opens)
                if self.reader.cards.get(&id).is_some_and(|b| b.state == rp::Shown::Loading) { self.reader.cards.remove(&id); }
                continue;
            }
            self.rx.cards.flying.insert(id.clone());
            let session = client.clone();
            // the card's own login and account (`row_client`), as the open message's
            let row = self.row_client(&id);
            let observe = self.ai_reader_observer();
            std::thread::spawn(move || {
                let res = match &row {
                    Some(c) => crate::assistant::tools::mail_observer::reader(c, observe, || {
                        crate::msgload::fetch_for_open(c, &id, false)
                    }).map(|(m, _)| { let p = crate::msgload::prepared_body(c, &id, &m); (m, p) }),
                    None => Err("That account is not connected.".to_string()),
                };
                post::hop(move |sh, cx| {
                    sh.rx.cards.flying.remove(&id);
                    if sh.is_live(&session) { sh.card_landed(cx, &id, res, hide_inline, row.as_deref()); sh.pump_loads(); }
                });
            });
        }
    }

    /// Card `id`'s message landed: its body (if the card is still expanded), then what waited
    /// for it (an answer, a draft).
    /// Whether HTML pages can be embedded in this window: either through native child windows
    /// or through composition layers when Servo is selected (e.g. Linux native Wayland).
    pub(super) fn page_embedding(&self, cx: &Cx<'_, Msg>) -> bool {
        #[cfg(all(not(windows), feature = "servo-reader"))]
        if webview::servo_pages() && cx.layer_capabilities().embedding { return true; }
        cx.child_window_capabilities().embedding
    }

    fn card_landed(&mut self, cx: &mut Cx<'_, Msg>, id: &str, res: Result<(Arc<Value>, crate::Prepared), String>, hide_inline: bool, client: Option<&jmap::Client>) {
        let me = self.me();
        match res {
            Ok((m, prep)) => {
                self.ai_note_link_policy(id, crate::assistant::tools::mail::message_links_off(&m));
                if let Some(b) = self.reader.cards.get_mut(id) {
                    b.landed(m.clone(), &me, hide_inline);
                    b.head.avatar_sender.id = id.into();
                    super::reading::fill_security(&mut b.head, id, &m, client, self.demo);
                }
                self.rx.cards.prepared.insert(id.to_string(), prep);
                self.update_card_page_intents(self.page_embedding(cx));
                if self.rx.cards.draft.as_deref() == Some(id) {
                    self.rx.cards.draft = None;
                    if self.composer.is_none() && self.draft_is_ours(id) { self.compose_draft_from(cx, Some(id), &m); }
                    else { self.status = "This draft opens from the Drafts folder.".as_warning(); }
                }
                if let Some((_, kind)) = self.rx.cards.then.take_if(|(t, _)| t == id) {
                    self.compose_answer(cx, kind, id, &m);
                }
                self.refresh_quick_who();
            }
            Err(e) => {
                if let Some(b) = self.reader.cards.get_mut(id) { b.failed(e.clone()); }
                if self.rx.cards.then.take_if(|(t, _)| t == id).is_some() {
                    self.status = format!("Could not load the message: {e}").as_error();
                }
                if self.rx.cards.draft.as_deref() == Some(id) { self.rx.cards.draft = None; }
            }
        }
        cx.request_redraw_all();
    }

    /// Whether card pages can be made here (WebView2 exists; the reader's own view says so).
    /// Not while WebView2 is slow to start or a slow start was given up (`slow_web_start`): the
    /// cards show their text then, not a page's skeleton for minutes.
    fn cards_web_ok(&self, embedding: bool) -> bool {
        #[cfg(windows)]
        if self.rx.web_start_held || (self.rx.web_start.is_some() && self.rx.web_start_waits > 0) { return false; }
        self.rx.web_error.is_none() && self.rx.cards.error.is_none() && embedding
    }

    pub(super) fn monitor_card_link_checks(&mut self, on: bool) {
        for card in &mut self.rx.cards.webs { card.web.monitor_link_check(on); }
    }

    // ---------------- the pages ----------------

    /// What card page `tag` said.
    pub(crate) fn card_web_event(&mut self, cx: &mut Cx<'_, Msg>, tag: u32, show: u64, ev: WebEvent) {
        if ev.is_user_input() && self.ai_cancel_link_check() { cx.request_redraw_all(); }
        if self.page_event_in_switch(cx, &ev) { return; }
        if matches!(ev, WebEvent::Key { .. } | WebEvent::Body(_)) && !self.reader_shown() { return; }
        if ev.blocked_by_code_preview(self.rx.code.is_some()) { return; }
        if matches!(&ev, WebEvent::Link(_) | WebEvent::RiskyLink(..) | WebEvent::CopyCode(..)) {
            let owner = self.rx.cards.webs.iter().find(|w| w.tag == tag).and_then(|w| w.owner.as_ref());
            if self.rx.covered || self.popups().any() || (webview::layers_active() && self.modal_open()) || owner.is_none_or(|id| {
                self.body_page_slot(&crate::ui::body_menu::BodyPage::Card(id.clone())).is_none()
            }) { return; }
        }
        if matches!(ev, WebEvent::Input | WebEvent::Body(_)) && self.page_took_pointer(cx) { return; }
        let Some(w) = self.rx.cards.webs.iter_mut().find(|w| w.tag == tag) else { return };
        let live_show = (w.owner.is_some() && w.seq == w.web.seq()).then_some(w.seq);
        if !card_input_current(&ev, show, live_show) { return; }
        match ev {
            // (the reader's own page only: a card's never makes pages ahead)
            WebEvent::Input | WebEvent::FileNavigationFailed(_) | WebEvent::Prepped(..) | WebEvent::Miss(_) | WebEvent::Fronted(..) | WebEvent::Unfronted => {}
            WebEvent::Engaged(n) => {
                if n == w.seq {
                    self.engage_reader();
                }
            }
            WebEvent::Anchor(n, y) => {
                if n == w.seq {
                    if let Some(card_i) = w.owner.as_deref().and_then(|id| self.reader.conv.as_ref()?.index_of(id)) {
                        if matches!(
                            self.reader.conv_anchor,
                            Some(rp::ConvAnchor::CardBodyFrac { card, .. } | rp::ConvAnchor::CardDomY { card, .. }) if card == card_i
                        ) {
                            self.reader.conv_anchor = Some(rp::ConvAnchor::CardDomY { card: card_i, y });
                            cx.request_redraw_all();
                        }
                    }
                }
            }
            WebEvent::Shell => { w.shell = true; w.web.shell_loaded(); cx.request_redraw_all(); }
            // the page fades in over the card's skeleton, as the open message's does (v29-list)
            WebEvent::Ready(n) => { let fade = cx.anim().animates(); w.web.reveal(n, fade); }
            WebEvent::Revealed(n) => {
                if n == w.seq { if let Some(b) = w.owner.clone().and_then(|o| self.reader.cards.get_mut(&o)) { b.page_shown = true; } }
                cx.request_redraw_all();
            }
            WebEvent::Height(n, h, _) => {
                if n == w.seq { if let Some(b) = w.owner.clone().and_then(|o| self.reader.cards.get_mut(&o)) { b.page_h = Some(h); } }
                cx.request_redraw_all();
            }
            WebEvent::Wheel(dy) => { if self.reader.wheel(0.0, -dy) { self.engage_reader(); cx.request_redraw_all(); } }
            WebEvent::Selection(n, on) => {
                if n == w.seq && w.owner.is_some() { w.has_selection = on; }
            }
            WebEvent::Preview(n, res) => {
                let Some(request) = self.rx.cards.shots.remove(&(tag, n)) else { return };
                if request.matches(w.owner.as_deref(), w.seq) {
                    let image = res.ok().and_then(|png| image::load_from_memory(&png).ok()).map(|i| i.to_rgba8());
                    if let (Some(img), Some(b)) = (image, self.reader.cards.get_mut(&request.owner)) {
                        b.still = Some((img.width(), img.height(), img.into_raw()));
                    }
                }
                if request.cover { cx.request_redraw_all(); } else { self.card_shots_flush(cx); }
            }
            // a card page's link follows that message's own state (reported as phishing: off)
            WebEvent::Link(url) => { let off = w.web.links_off(); self.engage_reader(); self.follow_link_with(cx, &url, off); }
            WebEvent::RiskyLink(url, text) => { let off = w.web.links_off(); self.engage_reader(); self.follow_checked_link(cx, &url, &text, off); }
            // a right-click in the card's page: the body's menu for that card's message
            WebEvent::Body(hit) => {
                let id = w.owner.clone();
                self.engage_reader();
                if let Some(id) = id { self.body_hit(cx, crate::ui::body_menu::BodyPage::Card(id), hit); }
            }
            WebEvent::CopyCode(n, text, why) => {
                if n == w.seq && n == w.web.seq() && w.place == Some(Place::Shown) {
                    let card = w.owner.clone();
                    self.engage_reader();
                    self.copy_code_block(cx, text, &why, card);
                }
            }
            // a key from the card's page goes the way the reader's page's keys go (its repeat flag
            // too); Shift+F10 then opens the menu in this card's page
            ev @ WebEvent::Key { .. } => {
                if let WebEvent::Key { name, mods, repeat } = &ev {
                    if (*name == KeyName::Delete && *mods == Mods::default())
                        || (*name == KeyName::Char('#') && !mods.ctrl && !mods.alt && settings::bool_pref("singleKeyShortcuts", true)) {
                        let owner = w.owner.clone();
                        if !repeat && w.place == Some(Place::Shown) && !self.modal_open() && self.menu.is_none() {
                            if let Some(id) = owner { self.card_act(cx, vec![id], "delete"); }
                        }
                        return;
                    }
                }
                self.body.key_card = w.owner.clone();
                self.web_event(cx, ev);
                self.body.key_card = None;
            }
        }
    }

    /// Card `id`'s page: its latest show (when it is the view's own latest too), whether it is
    /// placed on screen now, and whether its links are off. None: the card has no page.
    pub(super) fn card_page(&self, id: &str) -> Option<(Option<u64>, bool, bool)> {
        let w = self.rx.cards.webs.iter().find(|w| w.owner.as_deref() == Some(id))?;
        let latest = (w.seq != 0 && w.web.seq() == w.seq).then_some(w.seq);
        Some((latest, w.place == Some(Place::Shown), w.web.links_off()))
    }

    /// Card `id`'s page view (the body menu's script and focus).
    pub(super) fn card_page_web(&self, id: &str) -> Option<&MailWeb> {
        self.rx.cards.webs.iter().find(|w| w.owner.as_deref() == Some(id)).map(|w| &w.web)
    }

    /// The card page with the keyboard now (`window/page_keys.rs`): its tag, and its card (None:
    /// a page of the pool with no card now, a spare or one just let go of).
    pub(super) fn card_with_keyboard(&self) -> Option<(u32, Option<String>)> {
        self.rx.cards.webs.iter().find(|w| w.web.has_keyboard()).map(|w| (w.tag, w.owner.clone()))
    }

    /// Whether conversation cards are actually running on Servo (not when layers are off or when
    /// views fell back to WebView2).
    fn servo_cards_active(&self) -> bool {
        #[cfg(feature = "servo-reader")]
        {
            #[cfg(windows)]
            let layers = webview::win_layer::wanted();
            #[cfg(not(windows))]
            let layers = webview::servo_ready();
            let main_non_servo = self.web.as_ref().is_some_and(|w| !w.is_servo());
            let all_cards_non_servo = !self.rx.cards.webs.is_empty() && self.rx.cards.webs.iter().all(|w| !w.web.is_servo());
            servo_cards_enabled(webview::servo_pages(), layers, main_non_servo && self.rx.cards.webs.is_empty(), all_cards_non_servo)
        }
        #[cfg(not(feature = "servo-reader"))]
        {
            false
        }
    }

    /// Focused/selected cards (priority tier) and protected existing owners (never evicted while
    /// active DOM/text selection, keyboard/pointer interaction, or body menu is active on them).
    /// Passive search highlights (`search_ui::body_terms()`) are not protected here: scrolling
    /// through matching cards keeps live views bounded and highlights reapply on recreate.
    fn servo_card_signals(&self) -> (HashSet<String>, HashSet<String>) {
        let mut focused = HashSet::new();
        let mut protected = HashSet::new();
        if let Some(id) = self.reader.conv.as_ref().and_then(|c| c.cards.get(c.focus)).map(|k| k.id.clone()) {
            focused.insert(id);
        }
        if let Some(id) = self.reader.sel_card.clone() {
            focused.insert(id.clone());
            protected.insert(id);
        }
        for w in &self.rx.cards.webs {
            if w.has_selection {
                if let Some(id) = w.owner.as_ref() {
                    focused.insert(id.clone());
                    protected.insert(id.clone());
                }
            }
        }
        if let Some((_, Some(id))) = self.card_with_keyboard() {
            focused.insert(id.clone());
            protected.insert(id);
        }
        #[cfg(any(windows, feature = "servo-reader"))]
        if let Some(tag) = self.card_pointer_held() {
            if let Some(id) = self.rx.cards.webs.iter().find(|w| w.tag == tag).and_then(|w| w.owner.clone()) {
                focused.insert(id.clone());
                protected.insert(id);
            }
        }
        if let Some((crate::ui::body_menu::BodyPage::Card(id), _)) = &self.body.open {
            focused.insert(id.clone());
            protected.insert(id.clone());
        }
        (focused, protected)
    }

    /// Which expanded HTML cards can get a page. A full pool leaves the rest eligible
    /// for promotion when one of its owners closes.
    fn planned_card_pages(&self, open: &[String], embedding: bool, servo: bool) -> Vec<String> {
        // Other text widgets may retain a range after selection ownership moves.
        let active = self.reader.sel_card.as_deref();
        let ready: Vec<String> = open.iter().filter(|&id| {
            self.reader.cards.get(id).is_some_and(|b| b.state == rp::Shown::Ready
                && (!servo || b.html || active != Some(id.as_str()) || !b.text.has_selection()))
                && self.rx.cards.prepared.get(id).is_some_and(|p| p.html.is_some())
        }).cloned().collect();
        let can_grow = self.cards_web_ok(embedding);
        #[cfg(feature = "servo-reader")]
        let can_grow = can_grow && !(webview::servo_pages() && webview::servo::at_capacity());
        let max_pool = if servo { SERVO_POOL_MAX } else { POOL_MAX };
        let capacity = if can_grow { max_pool } else { self.rx.cards.webs.len().min(if servo { SERVO_CARD_HARD_MAX } else { max_pool }) };
        let owners = self.rx.cards.webs.iter().filter_map(|w| w.owner.as_deref());
        if servo {
            let viewport = self.reader.near_viewport_cards(0.0);
            let overscan = self.reader.near_viewport_cards(SERVO_VIEWPORT_MARGIN);
            let (focused, protected) = self.servo_card_signals();
            plan_servo_card_pages(
                ready,
                owners,
                viewport.as_ref(),
                overscan.as_ref(),
                &focused,
                &protected,
                capacity,
                SERVO_CARD_HARD_MAX,
                can_grow,
            )
        } else {
            plan_card_pages(ready, owners, capacity)
        }
    }

    /// Set the render path before painting, including for cached bodies and pages that are
    /// still being created. The allocator consumes this same plan after drawing.
    pub(super) fn update_card_page_intents(&mut self, embedding: bool) {
        let open = self.reader.other_open();
        let web_ok = self.cards_web_ok(embedding);
        let servo = self.servo_cards_active();
        let planned = self.planned_card_pages(&open, embedding, servo);
        let viewport = if servo { self.reader.near_viewport_cards(0.0) } else { None };
        self.apply_card_plan(&open, planned, servo && web_ok, viewport.as_ref());
    }

    fn apply_card_plan(&mut self, open: &[String], planned: Vec<String>, servo: bool, viewport: Option<&HashSet<String>>) {
        let evicting = servo && open.iter().any(|id| !planned.contains(id)
            && self.reader.cards.get(id).is_some_and(|b| b.html || (b.page_suspended && viewport.is_some_and(|v| v.contains(id)))));
        if evicting && self.reader.anchor.is_none() && self.reader.scroll_goal.is_none() && !self.reader.open_scroll {
            self.reader.anchor = self.reader.first_visible();
        }
        for id in open {
            let Some(body) = self.reader.cards.get_mut(id) else { continue };
            if planned.contains(id) {
                body.html = true;
                body.page_suspended = false;
            } else if servo && viewport.is_some_and(|v| !v.contains(id)) && body.page_h.is_some() {
                body.suspend_page();
            } else {
                body.release_page();
            }
        }
        self.rx.cards.planned = planned;
    }

    #[cfg(feature = "servo-reader")]
    pub(crate) fn servo_capacity(&mut self, cx: &mut Cx<'_, Msg>, tag: u32, reader_gen: u64) {
        if tag == 0 {
            if self.rx.web_gen != reader_gen || !self.web.as_ref().is_some_and(MailWeb::is_servo) { return; }
            if let Some(w) = self.web.take() { w.forget(cx); }
            self.rx.web_gen = webview::next_reader_gen();
            self.rx.shell_ready = false;
            self.rx.place = None;
            self.rx.page_on = None;
            self.rx.page_next = None;
            self.reader.html = false;
            self.reader_resume_html(cx);
        } else if let Some(i) = self.rx.cards.webs.iter().position(|w| w.tag == tag) {
            let w = self.rx.cards.webs.remove(i);
            if let Some(b) = w.owner.as_ref().and_then(|id| self.reader.cards.get_mut(id)) { b.release_page(); }
            self.rx.cards.shots.retain(|&(t, _), _| t != tag);
            w.web.forget(cx);
        }
        cx.request_redraw_all();
    }

    #[cfg(any(target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader"))))]
    pub(super) fn retire_failed_card_views(&mut self, cx: &mut Cx<'_, Msg>) {
        if !self.rx.cards.webs.iter().any(|page| page.web.process_failed()) { return; }
        self.release_card_pages();
        for page in self.rx.cards.webs.drain(..) { page.web.forget(cx); }
        self.rx.cards.error = Some(format!("{} stopped while displaying the conversation.", webview::ENGINE));
        self.update_card_page_intents(false);
    }

    fn card_pages(&mut self, cx: &mut Cx<'_, Msg>) {
        let embedding = self.page_embedding(cx);
        let want = std::mem::take(&mut self.rx.cards.planned);
        let open = self.reader.other_open();
        let servo_active = self.servo_cards_active();
        let bg = crate::mailview::reader_bg();
        let prefs = settings::snapshot();
        let mut layout_changed = false;
        for w in self.rx.cards.webs.iter_mut() {
            let wanted = w.owner.as_ref().is_some_and(|o| want.contains(o));
            // a theme change: the page is shown again in the new colours and fades in over its
            // old frame, as the open message's does (`MailWeb::reshow`); blanked first, the card
            // cut to an empty page of the new colour ahead of the window's own cross-fade (v32-flicker2)
            if wanted && w.bg != bg {
                let id = w.owner.clone().unwrap_or_default();
                if let (Some(m), Some(prep)) = (self.reader.cards.get(&id).and_then(|b| b.msg.clone()), self.rx.cards.prepared.get(&id).cloned()) {
                    let (html, script, page_bg, blocked) = crate::page_for(&m, prep, self.rx.cards.images.contains(&id), &prefs, self.reader.flipped_cards.contains(&id));
                    w.web.set_background(&bg);
                    w.seq = w.web.reshow(&html, script, &page_bg);
                    w.bg = bg.clone();
                    w.has_selection = false;
                    if let Some(b) = self.reader.cards.get_mut(&id) { b.images_blocked = blocked; }
                    continue;
                }
            }
            let keep = wanted && w.bg == bg;
            if !keep && w.owner.is_some() {
                if let Some(owner) = w.owner.as_ref() {
                    if !open.contains(owner) {
                        if let Some(b) = self.reader.cards.get_mut(owner) { b.release_page(); }
                    }
                }
                w.release(&bg);
                layout_changed = true;
            }
        }
        // Retire the old card layer and shell before assigning a new owner. Drop is queued
        // before ViewNew so the worker can reuse the context without reusing the old pixels.
        self.reap_idle_servo_cards(cx);
        let max_pool = if servo_active { want.len().clamp(SERVO_POOL_MAX, SERVO_CARD_HARD_MAX) } else { POOL_MAX };
        for id in want {
            if self.rx.cards.webs.iter().any(|w| w.owner.as_deref() == Some(id.as_str())) { continue; }
            let free = self.rx.cards.webs.iter().position(|w| w.owner.is_none());
            let at = match free {
                Some(k) => k,
                None if self.rx.cards.webs.len() < max_pool && self.cards_web_ok(embedding) => match self.new_card_web(cx) {
                    Some(k) => k,
                    None => {
                        if self.rx.cards.error.is_some() {
                            self.update_card_page_intents(embedding);
                            cx.request_redraw_all();
                        }
                        break;
                    }
                },
                // The remaining cards show fallback text until a page frees.
                None => break,
            };
            let (Some(m), Some(prep)) = (self.reader.cards.get(&id).and_then(|b| b.msg.clone()), self.rx.cards.prepared.get(&id).cloned()) else { continue };
            let images = self.rx.cards.images.contains(&id);
            let (html, script, page_bg, blocked) = crate::page_for(&m, prep, images, &prefs, self.reader.flipped_cards.contains(&id));
            let links_off = crate::ui::actions::links_off_at_open(&m, false);
            let w = &mut self.rx.cards.webs[at];
            w.web.set_links_off(links_off);
            w.seq = w.web.show(&html, script, &page_bg);
            w.owner = Some(id.clone());
            w.bg = bg.clone();
            w.at = 0.0;
            w.has_selection = false;
            if let Some(b) = self.reader.cards.get_mut(&id) {
                b.images_blocked = blocked;
                b.page_suspended = false;
            }
            layout_changed = true;
        }
        // The new geometry can bring a suspended card into view even without a scroll.
        if servo_active && self.reader.near_viewport_cards(0.0).is_some_and(|visible|
            visible.iter().any(|id| self.reader.cards.get(id).is_some_and(|b| b.page_suspended))) {
            layout_changed = true;
        }
        if layout_changed { cx.request_redraw_all(); }
    }

    /// Destroys every unowned Servo card view (WebView2 keeps its warm pool; Servo recreates
    /// cheaply on the shared engine when a card opens or scrolls back into view).
    fn reap_idle_servo_cards(&mut self, cx: &mut Cx<'_, Msg>) {
        #[cfg(any(windows, feature = "servo-reader"))]
        {
            if !self.rx.cards.webs.iter().any(|w| w.owner.is_none() && w.web.is_servo()) { return; }
            let (keep, gone): (Vec<CardWeb>, Vec<CardWeb>) =
                std::mem::take(&mut self.rx.cards.webs).into_iter().partition(|w| w.owner.is_some() || !w.web.is_servo());
            self.rx.cards.webs = keep;
            for w in gone {
                self.rx.cards.shots.retain(|&(tag, _), _| tag != w.tag);
                w.web.forget(cx);
            }
        }
        #[cfg(not(any(windows, feature = "servo-reader")))]
        let _ = cx;
    }

    /// A new card page (hidden until a card takes it); None when WebView2 refused (the cards
    /// show their text from then on).
    fn new_card_web(&mut self, cx: &mut Cx<'_, Msg>) -> Option<usize> {
        #[cfg(windows)]
        if self.rx.web_start.is_some() || self.rx.web_start_held { return None; }
        self.rx.cards.next_tag += 1;
        let tag = self.rx.cards.next_tag;
        #[cfg(windows)]
        if self.start_reader_layer(cx, tag) { return None; }
        // On Linux without an available system child webview (Servo-only builds or Wayland),
        // Servo's off-thread startup is transient: never record "initializing" in `cards.error` (SL-10).
        #[cfg(all(target_os = "linux", feature = "servo-reader"))]
        if webview::servo_pages() && !webview::servo_ready() {
            webview::servo::warm_up();
            let has_system_web = cfg!(feature = "linux-web") && cx.child_window_capabilities().embedding;
            if !has_system_web && webview::servo_starting() {
                return None;
            }
        }
        match MailWeb::create_card(cx, tag) {
            Ok(web) => Some(self.install_card_web(tag, web)),
            Err(e) => { self.rx.cards.error = Some(e); None }
        }
    }

    pub(super) fn install_card_web(&mut self, tag: u32, mut web: MailWeb) -> usize {
        web.conv(true);
        self.rx.cards.webs.push(CardWeb { web, tag, owner: None, shell: false, seq: 0, at: 0.0, has_selection: false, restoring: false, place: None, bg: String::new() });
        self.rx.cards.webs.len() - 1
    }

    #[cfg(windows)]
    pub(super) fn card_web_start_failed(&mut self, error: String) { self.rx.cards.error = Some(error); }

    /// While a conversation shows and nothing moves, one card page is kept ready (made, its
    /// shell loaded): a card expanded then shows its page as fast as the reader's own (making a
    /// WebView2 is most of a cold card's time).
    fn spare_card_web(&mut self, cx: &mut Cx<'_, Msg>) {
        // Servo creates a view quickly from its context pool; never pre-allocate an idle spare.
        if self.servo_cards_active() { return; }
        let c = &self.rx.cards;
        if c.moving || c.error.is_some() || c.webs.len() >= POOL_MAX || c.webs.iter().any(|w| w.owner.is_none()) { return; }
        if !self.reader.is_ready() || !self.cards_web_ok(self.page_embedding(cx)) { return; }
        // never while another page is still starting (making a WebView2 then blocked the window
        // for seconds, live): the reader's own page and every card page have their shell, and the
        // conversation has been open a moment
        if (self.web.is_some() && !self.rx.shell_ready) || c.webs.iter().any(|w| !w.shell) { return; }
        let now = cx.now();
        let since = *self.rx.cards.spare_after.get_or_insert(now + SPARE_WAIT);
        if now < since {
            // (the marks' timer wakes the window for it, unless a mark is due sooner)
            if self.rx.cards.marks.next().is_none_or(|at| at > since) { self.timers.arm_in(Timer::ConvMark, now, since - now); }
            return;
        }
        self.new_card_web(cx);
    }

    /// After the frame: each card page in its slot (scrolled to the part that shows), parked under
    /// a popup or when its card is off screen, hidden when it shows nothing; and the open
    /// message's page told whether it is in a conversation and how far it is scrolled.
    pub(super) fn place_card_webs(&mut self, cx: &mut Cx<'_, Msg>, on: bool) {
        let conv = self.reader.conv.is_some();
        if conv {
            self.conv_marks_in_view(cx, on);
            self.conv_seen_now(cx);
        } else {
            self.rx.cards.clear_read_visibility();
            self.rx.cards.queue.clear();
            self.rx.cards.unseen.clear();
        }
        // the pages take the card's fill: a theme change shows the open page again in the new one
        if crate::mailview::set_conv_bg(conv.then(|| self.card_bg())) && conv && self.reader.html && self.reader.is_ready() { self.show_page(); }
        let restoring = self.reader.conv_anchor.is_some();
        if let Some(w) = self.web.as_mut() {
            let (mode, at) = self.rx.cards.main.sync_scroll(conv, self.reader.page_top, restoring);
            if let Some(on) = mode { w.conv(on); }
            if let Some((top, keep)) = at { w.at(top, keep); }
        }
        if on && conv { self.card_pages(cx); self.spare_card_web(cx); }
        // no conversation (or reader not shown): blank and free card pages, and destroy idle Servo card views
        if !conv {
            self.release_card_pages();
            self.reap_idle_servo_cards(cx);
        } else if !on {
            self.reap_idle_servo_cards(cx);
        }
        for w in self.rx.cards.webs.iter_mut() {
            let slot = if on { w.owner.as_ref().and_then(|o| self.reader.card_slots.iter().find(|s| &s.id == o)) } else { None };
            let place = match (slot, &w.owner) {
                (Some(s), Some(_)) => {
                    if (s.top - w.at).abs() >= 0.5 || (w.restoring && !restoring) {
                        w.web.at(s.top, restoring);
                        w.at = s.top;
                        w.restoring = restoring;
                    }
                    #[cfg(not(target_os = "macos"))]
                    let covered = if w.web.layered() {
                        self.reader.card_stills
                    } else {
                        self.reader.covered_cards.contains(&s.id) || self.rx.web_cover.covers(s.slot)
                    };
                    #[cfg(target_os = "macos")]
                    let covered = if w.web.layered() {
                        self.reader.card_stills
                    } else {
                        self.rx.web_cover.covers(s.slot)
                    };
                    // not on screen before its shell page loaded: nothing of it has drawn (R4)
                    let p = webview::placement(s.slot, w.shell, covered);
                    w.web.place(cx, s.slot, p);
                    p
                }
                // alive off screen while the conversation shows (it keeps its height); hidden
                // while the reader is not shown (another view), and with nothing to show
                // (at the width its card gives it: laid out at another width it would measure wrong)
                (None, Some(o)) if on => {
                    let h = self.reader.cards.get(o).and_then(|b| b.page_h).unwrap_or(400.0).clamp(100.0, 4000.0);
                    let wd = if self.reader.card_page_w > 40.0 { self.reader.card_page_w } else { 500.0 };
                    w.web.place(cx, Rect::new(0.0, 0.0, wd, h), Place::Parked);
                    Place::Parked
                }
                _ => { w.web.place(cx, Rect::default(), Place::Hidden); Place::Hidden }
            };
            w.place = Some(place);
        }
    }

    /// Layers: during the draw, after the content, each card page that shows in its
    /// card's slot (the same pages `place_card_webs` shows after the frame).
    #[cfg(any(windows, feature = "servo-reader"))]
    pub(super) fn put_card_layers(&self, cx: &mut Cx<'_, Msg>, p: &mut mdshared_ui::gfx::Painter) {
        let on = self.reader_pages_on();
        if !on || self.reader.card_stills { return; }
        for w in self.rx.cards.webs.iter().filter(|w| w.shell && w.web.layered()) {
            let Some(o) = w.owner.as_ref() else { continue };
            let Some(s) = self.reader.card_slots.iter().find(|s| &s.id == o) else { continue };
            if webview::placement(s.slot, true, false) == Place::Shown { w.web.put(cx, p, s.slot); }
        }
    }

    /// Layers: the card pages shown in the last frame, by tag, with their slots.
    #[cfg(any(windows, feature = "servo-reader"))]
    pub(super) fn card_pages_shown(&self) -> Vec<(u32, Rect)> {
        self.rx.cards.webs.iter().filter_map(|w| Some((w.tag, w.web.page_slot()?))).collect()
    }

    pub(super) fn has_non_layered_visible_card(&self) -> bool {
        self.rx.cards.webs.iter().any(|c| c.owner.is_some() && !c.web.layered())
    }

    #[cfg(target_os = "macos")]
    pub(super) fn card_is_non_layered(&self, id: &str) -> bool {
        self.rx.cards.webs.iter().any(|w| w.owner.as_deref() == Some(id) && !w.web.layered())
    }

    pub(super) fn card_web_of(&self, tag: u32) -> Option<&MailWeb> {
        self.rx.cards.webs.iter().find(|w| w.tag == tag).map(|w| &w.web)
    }

    #[cfg(any(windows, feature = "servo-reader"))]
    pub(super) fn card_webs(&self) -> impl Iterator<Item = &MailWeb> { self.rx.cards.webs.iter().map(|w| &w.web) }

    #[cfg(feature = "servo-reader")]
    pub(super) fn selected_servo_card(&self) -> Option<u32> {
        self.rx.cards.webs.iter().find(|w| w.has_selection && w.web.servo_has_keyboard()
            && w.place == Some(Place::Parked)).map(|w| w.tag)
    }

    #[cfg(feature = "servo-reader")]
    pub(super) fn tagged_card_webs(&self) -> impl Iterator<Item = (u32, &MailWeb)> { self.rx.cards.webs.iter().map(|w| (w.tag, &w.web)) }

    /// Layers were turned off: the layered card pages go (the cards make windowed ones).
    #[cfg(any(windows, feature = "servo-reader"))]
    pub(super) fn release_layered_cards(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        if !self.rx.cards.webs.iter().any(|w| w.web.layered()) { return false; }
        self.release_card_pages();
        let (keep, gone): (Vec<CardWeb>, Vec<CardWeb>) = std::mem::take(&mut self.rx.cards.webs).into_iter().partition(|w| !w.web.layered());
        self.rx.cards.webs = keep;
        for w in gone { w.web.forget(cx); }
        self.rx.cards.shots.clear();
        true
    }

    /// Retires system-engine card pages when opening a new message/conversation after Servo
    /// has finished initializing (never called on a currently showing conversation).
    #[cfg(feature = "servo-reader")]
    pub(super) fn release_non_servo_cards(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        if !self.rx.cards.webs.iter().any(|w| !w.web.is_servo()) { return false; }
        self.release_card_pages();
        let (keep, gone): (Vec<CardWeb>, Vec<CardWeb>) = std::mem::take(&mut self.rx.cards.webs).into_iter().partition(|w| w.web.is_servo());
        self.rx.cards.webs = keep;
        for w in gone { w.web.forget(cx); }
        self.rx.cards.shots.clear();
        true
    }

    /// Every card page blanked and freed, including any off-screen Servo-suspended placeholders.
    pub(super) fn release_card_pages(&mut self) {
        let bg = crate::mailview::reader_bg();
        for w in self.rx.cards.webs.iter_mut() {
            if let Some(id) = w.owner.as_ref() {
                if let Some(b) = self.reader.cards.get_mut(id) { b.release_page(); }
                w.release(&bg);
            }
        }
        self.clear_suspended_card_pages();
    }

    /// Clears Servo-suspended placeholder state (`page_suspended` / `page_h`) on all cards so
    /// cards falling back to WebView2 or plain text never stay stuck as permanent skeletons.
    pub(super) fn clear_suspended_card_pages(&mut self) -> bool {
        let mut any = false;
        for b in self.reader.cards.values_mut() {
            if b.page_suspended {
                b.release_page();
                any = true;
            }
        }
        any
    }

    /// The card pages a popup now meets: each newly covered one takes its still first (as the open
    /// message's page does), so it can be parked under the popup; the others stay live. Without a
    /// synchronous capture (WebKitGTK) the page is asked for its own picture.
    #[cfg(not(target_os = "macos"))]
    pub(super) fn card_stills(&mut self, cx: &mut Cx<'_, Msg>) {
        let now: Vec<String> = self.reader.card_slots.iter()
            .filter(|c| {
                self.rx.cards.webs.iter().any(|w| w.owner.as_deref() == Some(c.id.as_str()) && !w.web.layered())
                    && self.rx.web_cover.covers(c.slot)
            })
            .map(|c| c.id.clone())
            .collect();
        self.card_cover_pictures(Some(cx), &now);
        self.reader.covered_cards = now;
    }

    /// Each card page in `now` that was not covered before takes its picture: captured (with
    /// `cx` and a synchronous capture), else asked of the page (WebKitGTK, WKWebView).
    pub(super) fn card_cover_pictures(&mut self, cx: Option<&mut Cx<'_, Msg>>, now: &[String]) {
        let cx = cx.filter(|cx| cx.child_window_capabilities().synchronous_capture);
        let mut asked = Vec::new();
        for w in self.rx.cards.webs.iter_mut() {
            let Some(owner) = w.owner.as_ref() else { continue };
            if w.place != Some(Place::Shown) || !now.contains(owner) || self.reader.covered_cards.contains(owner) { continue; }
            let Some(b) = self.reader.cards.get_mut(owner) else { continue };
            // a still from an earlier cover may show another state of the page
            b.still = None;
            match cx.as_deref().and_then(|cx| w.web.capture(cx)) {
                Some(img) => {
                    // the window's own pixels under the page, before the host parks it (`MailWeb::prime`)
                    w.web.prime(&img);
                    b.still = Some(img);
                }
                None => if let Ok(n) = w.web.preview() {
                    asked.push(((w.tag, n), CardPreview { owner: owner.clone(), show: w.seq, cover: true }));
                },
            }
            self.rx.cover_captures += 1;
        }
        self.rx.cards.shots.extend(asked);
        if now.is_empty() { self.rx.cards.shots.retain(|_, r| !r.cover); }
    }

    /// The shows of the open message's page and of the card pages, as one number: it changes
    /// whenever one of them is shown again (`web_before_draw` compares it with the parked one).
    pub(super) fn page_shows(&self) -> u64 {
        self.rx.cards.webs.iter().fold(self.rx.seq, |h, w| h.wrapping_mul(1_000_003).wrapping_add(w.seq ^ ((w.tag as u64) << 40)))
    }

    /// Whether a card page that was shown (live, not parked) in the last frame has its slot in `r`.
    pub(super) fn live_card_page_meets(&self, r: Rect) -> bool {
        self.rx.cards.webs.iter().filter(|w| w.place == Some(Place::Shown)).filter_map(|w| w.owner.as_ref())
            .filter_map(|o| self.reader.card_slots.iter().find(|s| &s.id == o))
            .any(|s| s.slot.x < r.right() && r.x < s.slot.right() && s.slot.y < r.bottom() && r.y < s.slot.bottom())
    }

    /// A screenshot while card pages are on screen: each is asked for its own picture first.
    /// True: the shot waits for them.
    pub(super) fn card_shots_wait(&mut self) -> bool {
        for w in self.rx.cards.webs.iter_mut() {
            let Some(owner) = w.owner.as_ref().filter(|_| w.place == Some(Place::Shown)) else { continue };
            if let Ok(n) = w.web.preview() {
                self.rx.cards.shots.insert((w.tag, n), CardPreview { owner: owner.clone(), show: w.seq, cover: false });
            }
        }
        if self.card_shots_pending() { self.reader.card_stills = true; }
        self.card_shots_pending()
    }

    /// Every picture a screenshot waited for is in: the shot goes (once the open page's has too).
    fn card_shots_flush(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.card_shots_pending() || self.rx.preview.is_some() { cx.request_redraw_all(); return; }
        self.shots.append(&mut self.rx.shots);
        if !self.timers.is_armed(Timer::Shot) { self.timers.arm(Timer::Shot, cx.now()); }
        cx.request_redraw_all();
    }

    /// The screenshots were written: the card pages show themselves again.
    pub(super) fn card_shots_done(&mut self) { self.reader.card_stills = false; }

    /// Whether a card picture is still on its way for a screenshot.
    pub(super) fn card_shots_pending(&self) -> bool { self.rx.cards.shots.values().any(|r| !r.cover) }

    // ---------------- motion ----------------

    /// Before the pane is drawn: how far each card is open, from the animator (a card that was
    /// clicked grows or shrinks to its new height; reduced motion jumps). Sets `moving`.
    pub(super) fn conv_motion(&mut self, anim: &mut Animator) {
        self.rx.cards.moving = false;
        let Some(c) = self.reader.conv.as_ref() else { self.reader.card_frac.clear(); self.reader.row_frac.clear(); return };
        let animates = anim.animates();
        let mut frac = HashMap::new();
        let mut rows = HashMap::new();
        for (i, k) in c.cards.iter().enumerate() {
            // a row a divider let out grows in (a folded one is not drawn)
            let target = if c.is_folded(i) { 0.0f32 } else { 1.0 };
            let key = ("thread-row", k.id.as_str());
            let v = if animates { anim.value(key, target, fluent::MOVE) } else { anim.set(key, target); target };
            if (v - target).abs() > 0.001 { self.rx.cards.moving = true; rows.insert(i, v.clamp(0.0, 1.0)); }
            let target = if c.is_open(i) { 1.0f32 } else { 0.0 };
            let key = ("thread-card", k.id.as_str());
            let v = if animates { anim.value(key, target, fluent::MOVE) } else { anim.set(key, target); target };
            if (v - target).abs() > 0.001 { self.rx.cards.moving = true; frac.insert(i, v.clamp(0.0, 1.0)); } else { frac.insert(i, target); }
        }
        self.reader.card_frac = frac;
        self.reader.row_frac = rows;
        // a card that came in: the scroll glides to it (`reader_pane::settle_scroll` sets the goal)
        if let Some(goal) = self.reader.scroll_goal {
            let key = "thread-scroll";
            if let Some(from) = self.reader.scroll_from.take() { anim.set(key, from); }
            let v = if animates { anim.value(key, goal, fluent::MOVE) } else { goal };
            self.reader.scroll.set_offset((0.0, f64::from(v)));
            if (v - goal).abs() < 0.5 && self.reader.reveal_new.is_none() { self.reader.scroll_goal = None; } else { self.rx.cards.moving = true; }
        }
    }

    /// The conversation's state for the automation channel's `reader` probe.
    pub(super) fn conv_probe(&self) -> Value {
        let Some(c) = self.reader.conv.as_ref() else { return Value::Null };
        let visible: HashSet<_> = self.reader.visible_unread_cards().collect();
        let viewport = self.reader.view_rect();
        json!({
            "viewport": [viewport.x, viewport.y, viewport.w, viewport.h],
            "cards": c.cards.iter().enumerate().map(|(i, k)| json!({
                "id": k.id, "open": c.is_open(i), "folded": c.is_folded(i), "unread": k.unread, "draft": k.draft, "main": i == c.main,
                "body": self.reader.cards.get(&k.id).map(|b| match &b.state { rp::Shown::Ready => if b.html { "page" } else { "text" }, rp::Shown::Loading => "loading", _ => "failed" }),
                "screen": self.reader.card_screen(i).map(|(t, h)| [t, h]),
                "details": self.reader.card_details_probe(&k.id),
                "visible_unread": visible.contains(k.id.as_str()),
                "page": self.reader.cards.get(&k.id).map(|b| json!({"h": b.page_h, "shown": b.page_shown})),
            })).collect::<Vec<_>>(),
            "entries": c.entries().len(),
            "focus": c.focus,
            "anchor": self.reader.anchor.map(|(i, y)| json!([i, y])),
            "scroll": self.reader.scroll.offset().1,
            "quick": self.reader.quick_who,
            "pages": self.rx.cards.webs.iter().map(|w| json!({"tag": w.tag, "owner": w.owner, "place": w.place.map(|p| format!("{p:?}")), "at": w.at, "shell": w.shell, "seq": w.seq})).collect::<Vec<_>>(),
            "page_error": self.rx.cards.error,
        })
    }

    /// The automation channel's `reader thread ...`: N toggles card N, `more` unfolds the first
    /// divider, `all` / `none` expand or collapse all, `key K` presses a conversation key.
    pub(super) fn conv_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        if rest == "show-hidden" && !self.reader.conv_hidden.is_empty() {
            self.conv_show_hidden(cx);
            return "ok".into();
        }
        if self.reader.conv.is_none() { return "no conversation".into(); }
        match rest.split_once(' ').unwrap_or((rest, "")) {
            ("more", _) => {
                let first = self.reader.conv.as_ref().and_then(|c| c.entries().into_iter().find_map(|e| match e { crate::ui::thread_view::Entry::More { first, .. } => Some(first), _ => None }));
                match first { Some(f) => { self.card_unfold(cx, f); "ok".into() } None => "no divider".into() }
            }
            // a card menu's mail action: `act N delete|archive|spam|read!|...`
            ("act", r) => {
                self.reader.bump_gesture();
                let (n, action) = r.split_once(' ').unwrap_or((r, ""));
                let id = n.parse::<usize>().ok().and_then(|i| self.reader.conv.as_ref()?.cards.get(i).map(|k| k.id.clone()));
                match (id, action.trim()) {
                    (Some(id), a) if !a.is_empty() => { self.card_act(cx, vec![id], a); format!("ok {}", self.rx.last) }
                    _ => "usage: thread act N ACTION".into(),
                }
            }
            ("all", _) => { self.conv_all(cx, true); "ok".into() }
            // card N's Reply button
            ("reply", n) => match n.trim().parse::<usize>() {
                Ok(i) => { self.card_answer(cx, Kind::Reply, i); "ok".into() }
                Err(_) => "usage: thread reply N".into(),
            },
            // the conversation's keyboard state (the ring) for the probes
            ("ring", _) => json!({"on": self.reader.kb_focus, "card": self.ring_card().map(|(i, _)| i)}).to_string(),
            ("none", _) => { self.conv_all(cx, false); "ok".into() }
            ("web-key", r) => {
                let (id, key) = r.split_once(' ').unwrap_or_default();
                let Some(event @ WebEvent::Key { .. }) = webview::page_key(key) else { return "usage: thread web-key ID KEY".into(); };
                let Some((tag, show)) = self.rx.cards.webs.iter().find(|w| w.owner.as_deref() == Some(id)).map(|w| (w.tag, w.seq)) else {
                    return "no expanded HTML card".into();
                };
                self.card_web_event(cx, tag, show, event);
                "ok".into()
            }
            ("key", k) => {
                let name = match k { "enter" => KeyName::Enter, s if s.chars().count() == 1 => KeyName::Char(s.chars().next().unwrap_or(' ')), _ => return "usage: thread key j|k|n|p|o|enter|;|:".into() };
                if self.conv_key(cx, &name, Mods::default()) { "ok".into() } else { "not taken".into() }
            }
            (n, _) => match n.parse::<usize>() {
                Ok(i) if self.reader.conv.as_ref().is_some_and(|c| i < c.len()) => { self.card_toggle(cx, i); "ok".into() }
                _ => "usage: thread N|more|all|none|key K".into(),
            },
        }
    }
}

impl Pool {
    /// The open message's page was made again (`Shell::web_ok`).
    pub(super) fn main_page_replaced(&mut self) { self.main.replaced(); }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Round 7: a group member that left (archived, deleted) while its message was read, and came
    /// back by Undo after the group had broken to one message, regrows the stack collapsed and
    /// unread: the departed memory outlives the singleton, keyed by the reading.
    #[test]
    fn a_member_brought_back_through_a_broken_group_returns_collapsed_and_unread() {
        let card = |id: &str, at: &str, unread: bool| Card { id: id.into(), received: at.into(), unread, ..Default::default() };
        let stack = || Conv::new(vec![card("m7", "2024-06-15T11:00:00Z", true), card("m6", "2024-06-15T12:00:00Z", false)], "m6");
        let mut pool = Pool::default();
        let reading = (7, "m6".to_string());
        pool.departed_session(reading.clone());
        // the group broke to one message (`similar_follow`): its other members are remembered
        pool.departed.extend(["m7".to_string(), "m8".to_string()]);
        // Undo: the stack grows again in the same reading (`conv_open`)
        pool.departed_session(reading.clone());
        let mut conv = stack();
        assert!(conv.is_open(0) && conv.focus == 0, "an unread card would open, and take the ring, by itself");
        pool.collapse_returned(&mut conv);
        assert!(!conv.is_open(0), "the member that came back is one line, so it is not marked read");
        assert!(conv.is_open(1) && conv.focus == conv.main);
        assert!(conv.cards[0].unread);
        // another reading (the same message opened again) starts the memory afresh
        pool.departed_session((8, "m6".to_string()));
        let mut conv = stack();
        pool.collapse_returned(&mut conv);
        assert!(conv.is_open(0), "new mail in a new reading opens as ever");
    }

    /// M3: a page made again after a fallback is told its conversation mode and scroll again.
    #[test]
    fn a_new_main_page_is_told_its_conversation_and_scroll_again() {
        let mut m = MainPage::default();
        assert_eq!(m.sync(true, 240.0), (Some(true), Some(240.0)));
        assert_eq!(m.sync(true, 240.2), (None, None), "nothing new");
        assert_eq!(m.sync(true, 300.0), (None, Some(300.0)));
        // the controller is replaced: its shell starts out of a conversation, at the top
        m.replaced();
        assert_eq!(m.sync(true, 300.0), (Some(true), Some(300.0)));
        // out of the conversation: the mode goes, no scroll is sent
        assert_eq!(m.sync(false, 0.0), (Some(false), None));
        m.replaced();
        assert_eq!(m.sync(false, 0.0), (None, None), "a new page is out of a conversation already");
        // back in at the top: the mode alone
        assert_eq!(m.sync(true, 0.0), (Some(true), None));
    }

    #[test]
    fn a_refused_mark_restores_the_card_and_clears_the_optimistic_merge_marker() {
        let cards = vec![Card { id: "first".into(), unread: true, ..Card::default() },
            Card { id: "second".into(), unread: true, ..Card::default() }];
        let mut conv = crate::ui::thread_view::Conv::new(cards, "first");
        let mut pool = Pool::default();
        pool.read_local.insert("first".into());
        conv.mark_read(0);
        assert!(!conv.cards[0].unread && pool.read_pending("first"));
        assert!(pool.refuse_read(&mut conv, "first"));
        assert!(conv.cards[0].unread && !pool.read_pending("first"));
        assert!(!pool.refuse_read(&mut conv, "first"));
    }

    #[test]
    fn a_card_marked_unread_on_purpose_stays_unread_while_it_shows() {
        use std::time::{Duration, Instant};
        let mut marks = CardReadMarks::default();
        let start = Instant::now();
        let plan = MarkRead::After(Duration::from_secs(2));
        let shown = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<HashSet<String>>();
        // m8 expanded in view, read; Ctrl+U makes it unread on purpose
        marks.keep_unread(&["m8".to_string()]);
        marks.keep_shown(&shown(&["m8", "m6"]));
        assert!(marks.observe(&["m8"], plan, start).is_empty());
        assert!(marks.observe(&["m8"], plan, start + Duration::from_secs(5)).is_empty(), "no automatic mark while it shows");
        // collapsed (or scrolled away), then shown again: read by the usual delay
        marks.keep_shown(&shown(&["m6"]));
        assert!(marks.observe(&["m8"], plan, start + Duration::from_secs(6)).is_empty());
        assert_eq!(marks.observe(&["m8"], plan, start + Duration::from_secs(8)), ["m8"]);
    }

    #[test]
    fn each_cards_delay_starts_in_view_and_restarts_after_leaving() {
        use std::time::{Duration, Instant};

        let mut marks = CardReadMarks::default();
        let start = Instant::now();
        let delay = Duration::from_secs(2);
        let plan = MarkRead::After(delay);
        let observe_at = |marks: &mut CardReadMarks, seconds, visible: &[&str]| {
            marks.observe(visible, plan, start + Duration::from_secs(seconds))
        };

        assert!(observe_at(&mut marks, 0, &["first"]).is_empty());
        assert_eq!(marks.next(), Some(start + delay));
        assert!(observe_at(&mut marks, 1, &["second"]).is_empty());
        assert!(observe_at(&mut marks, 2, &["second", "first"]).is_empty());
        assert_eq!(observe_at(&mut marks, 3, &["second", "first"]), ["second"]);
        assert_eq!(observe_at(&mut marks, 4, &["second", "first"]), ["first"]);
        assert!(observe_at(&mut marks, 5, &["second", "first"]).is_empty());
        assert!(marks.next().is_none());
        assert!(marks.observe(&["third"], MarkRead::Never, start + delay).is_empty());
    }

    #[test]
    fn a_new_html_card_reserves_a_page_before_it_draws() {
        let ready = || ["new", "a", "b", "c", "d", "e", "f"].map(String::from).to_vec();
        assert!(plan_card_pages(ready(), ["a", "b", "c", "d", "e"].into_iter(), POOL_MAX).contains(&"new".into()));
        assert!(!plan_card_pages(ready(), ["a", "b", "c", "d", "e", "f"].into_iter(), POOL_MAX).contains(&"new".into()));
        assert!(plan_card_pages(ready(), std::iter::empty(), 0).is_empty());
    }

    #[test]
    fn servo_card_plan_ranks_viewport_focused_overscan_and_respects_hard_cap() {
        let ready = || ["c0", "c1", "c2", "c3", "c4", "c5", "c6", "c7", "c8", "c9"].map(String::from).to_vec();
        let set = |xs: &[&str]| -> HashSet<String> { xs.iter().map(|s| (*s).to_string()).collect() };
        let empty = HashSet::new();

        // Viewport intersecting cards rank strictly ahead of focused, which ranks ahead of overscan.
        let planned = plan_servo_card_pages(
            ready(),
            ["c0", "c4"].into_iter(), // c0 offscreen, c4 in overscan
            Some(&set(&["c2"])),       // viewport
            Some(&set(&["c2", "c3", "c4"])),
            &set(&["c1"]),             // focused
            &empty,
            SERVO_POOL_MAX,
            SERVO_CARD_HARD_MAX,
            true,
        );
        assert_eq!(planned, vec!["c2".to_string(), "c1".to_string(), "c4".to_string()]);

        // More than SERVO_POOL_MAX (3) cards intersecting the viewport raises the cap while visible.
        let five_visible = set(&["c0", "c1", "c2", "c3", "c4"]);
        let planned_many = plan_servo_card_pages(
            ready(),
            ["c5"].into_iter(),
            Some(&five_visible),
            Some(&set(&["c0", "c1", "c2", "c3", "c4", "c5"])),
            &empty,
            &empty,
            SERVO_POOL_MAX,
            SERVO_CARD_HARD_MAX,
            true,
        );
        assert_eq!(planned_many.len(), 5, "all 5 visible cards keep HTML views");
        assert!(!planned_many.contains(&"c5".into()), "non-visible card evicted when over cap");

        // Reserve the protected owner, then allocate the remaining six slots to visible cards.
        let nine_visible = set(&["c0", "c1", "c2", "c3", "c4", "c5", "c6", "c7", "c8"]);
        let planned_hard = plan_servo_card_pages(
            ready(),
            ["c9"].into_iter(),
            Some(&nine_visible),
            Some(&nine_visible),
            &empty,
            &set(&["c9"]),
            SERVO_POOL_MAX,
            SERVO_CARD_HARD_MAX,
            true,
        );
        assert_eq!(planned_hard.len(), SERVO_CARD_HARD_MAX, "never exceeds SERVO_CARD_HARD_MAX");
        assert_eq!(planned_hard[0], "c9");
        assert!(planned_hard[1..].iter().all(|id| nine_visible.contains(id)));

        // Scrolling so only 2 cards remain visible shrinks back to SERVO_POOL_MAX.
        let two_visible = set(&["c0", "c1"]);
        let planned_back = plan_servo_card_pages(
            ready(),
            ["c0", "c1", "c2", "c3", "c4"].into_iter(),
            Some(&two_visible),
            Some(&set(&["c0", "c1", "c2"])),
            &empty,
            &empty,
            SERVO_POOL_MAX,
            SERVO_CARD_HARD_MAX,
            true,
        );
        assert_eq!(planned_back, vec!["c0".to_string(), "c1".to_string(), "c2".to_string()]);

        // SMEM-15: Protected existing owner (active DOM selection) is never evicted when scrolled away.
        let planned_protected = plan_servo_card_pages(
            ready(),
            ["c0", "c3"].into_iter(),
            Some(&set(&["c3", "c4", "c5"])),
            Some(&set(&["c3", "c4", "c5"])),
            &empty,
            &set(&["c0"]),
            SERVO_POOL_MAX,
            SERVO_CARD_HARD_MAX,
            true,
        );
        assert!(planned_protected.contains(&"c0".into()), "protected card with active selection kept");
        assert!(planned_protected.contains(&"c3".into()) && planned_protected.contains(&"c4".into()) && planned_protected.contains(&"c5".into()));

        // Before first layout pass (viewport = None), caps at SERVO_POOL_MAX with focused first.
        let initial = plan_servo_card_pages(
            ready(),
            std::iter::empty(),
            None,
            None,
            &set(&["c5"]),
            &empty,
            SERVO_POOL_MAX,
            SERVO_CARD_HARD_MAX,
            true,
        );
        assert_eq!(initial.len(), SERVO_POOL_MAX);
        assert_eq!(initial[0], "c5");
    }

    #[test]
    fn scrolling_many_search_matching_cards_keeps_live_count_bounded() {
        // SMEM-11: passive search highlights must not protect every visited card or grow the cap.
        crate::search_ui::highlight_query("common");
        let mut shell = Shell::new(true);
        let messages: Vec<Value> = (0..15)
            .map(|i| json!({"id": format!("c{i}"), "preview": "common term"}))
            .collect();
        let (cards, main) = cards_of("c0", &messages);
        let mut conv = Conv::new(cards, &main);
        conv.expand_all();
        shell.reader.conv = Some(conv);
        for i in 1..15 {
            let id = format!("c{i}");
            let mut body = CardBody::loading(Head::default());
            body.landed(Arc::new(json!({"id": id, "textBody": [{"partId": "1"}], "bodyValues": {"1": {"value": "common term here"}}})), &[], true);
            shell.reader.cards.insert(id.clone(), body);
            shell.rx.cards.prepared.insert(id, crate::Prepared {
                html: Some("<p>common term here</p>".into()), text: "common term here".into(), remote: false, sanitized: "".into(),
            });
        }
        let ready: Vec<String> = (1..15).map(|i| format!("c{i}")).collect();
        let mut live_owners: Vec<String> = Vec::new();
        for start in 1..=12 {
            let in_view: HashSet<String> = [format!("c{start}"), format!("c{}", start + 1)].into_iter().collect();
            let overscan: HashSet<String> = [format!("c{start}"), format!("c{}", start + 1), format!("c{}", start + 2)].into_iter().collect();
            let (focused, protected) = shell.servo_card_signals();
            assert!(protected.is_empty(), "passive search matches must not populate protected set");
            let planned = plan_servo_card_pages(
                ready.clone(),
                live_owners.iter().map(String::as_str),
                Some(&in_view),
                Some(&overscan),
                &focused,
                &protected,
                SERVO_POOL_MAX,
                SERVO_CARD_HARD_MAX,
                true,
            );
            assert!(planned.len() <= SERVO_POOL_MAX, "live Servo cards stay bounded while scrolling matching thread (got {})", planned.len());
            live_owners = planned;
        }
        crate::search_ui::highlight_query("");
    }

    #[test]
    fn fallback_selection_transfer_promotes_the_previous_owner() {
        let mut shell = Shell::new(true);
        let open = ["a".to_string(), "b".to_string()];
        for id in &open {
            let mut body = CardBody::loading(Head::default());
            body.landed(Arc::new(json!({"id": id, "preview": "Fallback text"})), &[], true);
            shell.reader.cards.insert(id.clone(), body);
            shell.rx.cards.prepared.insert(id.clone(), crate::Prepared {
                html: Some("<p>HTML</p>".into()), text: "Fallback text".into(), remote: false, sanitized: "".into(),
            });
        }
        shell.reader.sel_card = Some("a".into());
        shell.reader.selection_text().select_all();
        assert_eq!(shell.planned_card_pages(&open, true, true), ["b"]);

        shell.reader.sel_card = Some("b".into());
        shell.reader.selection_text().select_all();
        assert!(shell.reader.cards["a"].text.has_selection());
        let (_, protected) = shell.servo_card_signals();
        assert!(!protected.contains("a") && protected.contains("b"));
        let plan = shell.planned_card_pages(&open, true, true);
        shell.apply_card_plan(&open, plan, true, None);
        assert!(shell.reader.cards["a"].html && !shell.reader.cards["b"].html);
        assert_eq!(shell.reader.selection_text().selected_text(), "Fallback text");

        shell.reader.sel_card = None;
        assert_eq!(shell.planned_card_pages(&open, true, true), open);
    }

    #[test]
    fn selected_owner_displaces_visible_overflow_before_layout() {
        let mut shell = Shell::new(true);
        let open: Vec<_> = (0..10).map(|i| format!("c{i}")).collect();
        let visible: HashSet<_> = open[2..].iter().cloned().collect();
        let selected = HashSet::from([open[0].clone()]);
        let plan = plan_servo_card_pages(open.clone(), ["c0", "c1"].into_iter(),
            Some(&visible), None, &selected, &selected, SERVO_POOL_MAX, SERVO_CARD_HARD_MAX, true);
        assert_eq!(plan.len(), SERVO_CARD_HARD_MAX);
        assert_eq!(plan[0], "c0");
        for id in &open {
            let mut body = CardBody::loading(Head::default());
            body.landed(Arc::new(json!({"id": id, "preview": "Fallback text"})), &[], true);
            body.html = true;
            body.page_h = Some(4200.0);
            body.images_blocked = true;
            shell.reader.cards.insert(id.clone(), body);
        }
        shell.reader.set_test_card_geometry(vec![(1, -4220.0, 0.0, -20.0), (2, -20.0, 0.0, 80.0)]);
        shell.reader.open_scroll = false;
        shell.apply_card_plan(&open, plan, true, Some(&visible));
        assert_eq!(shell.reader.anchor, Some((2, -20.0)));
        let image = &shell.reader.cards["c1"];
        assert!(image.page_suspended && image.images_blocked && !image.html);
        assert_eq!(image.page_h, Some(4200.0));
        for id in ["c8", "c9"] {
            let overflow = &shell.reader.cards[id];
            assert!(!overflow.html && !overflow.page_suspended && overflow.page_h.is_none());
            shell.reader.card_select_all(id);
            assert!(shell.reader.card_selected_text(id).contains("Fallback text"));
        }
    }

    #[test]
    fn servo_eviction_preserves_measured_height_and_clears_suspended_on_webview2_fallback() {
        // SMEM-6: suspend_page keeps page_h and marks page_suspended while clearing live state.
        let mut b = CardBody::loading(Head::default());
        b.html = true;
        b.page_h = Some(512.0);
        b.page_shown = true;
        b.images_blocked = true;
        b.suspend_page();
        assert!(!b.html && !b.page_shown && b.page_suspended);
        assert_eq!(b.page_h, Some(512.0), "measured HTML height survives eviction");
        assert!(b.images_blocked, "blocked-image strip height survives eviction");

        // SMEM-13: on Servo -> WebView2 fallback, suspended cards beyond POOL_MAX clear
        // `page_suspended` and `page_h` so they render fallback text, never permanent skeletons.
        let mut shell = Shell::new(true);
        let messages: Vec<Value> = (0..9).map(|i| json!({"id": format!("c{i}")})).collect();
        let (cards, main) = cards_of("c0", &messages);
        let mut conv = Conv::new(cards, &main);
        conv.expand_all();
        shell.reader.conv = Some(conv);
        for i in 1..9 {
            let id = format!("c{i}");
            let mut body = CardBody::loading(Head::default());
            body.landed(Arc::new(json!({"id": id, "preview": "Fallback text"})), &[], true);
            body.page_h = Some(480.0);
            body.suspend_page();
            assert!(body.page_suspended);
            shell.reader.cards.insert(id.clone(), body);
            shell.rx.cards.prepared.insert(id, crate::Prepared {
                html: Some("<p>HTML</p>".into()), text: "Fallback text".into(), remote: false, sanitized: "".into(),
            });
        }
        // In test builds without Servo active, update_card_page_intents runs the WebView2 fallback
        // plan (POOL_MAX = 6): cards c1..c6 get HTML, c7..c8 must clear suspended state.
        shell.update_card_page_intents(true);
        for i in 1..=6 {
            let body = &shell.reader.cards[&format!("c{i}")];
            assert!(body.html && !body.page_suspended, "planned card c{i} promotes to active HTML");
        }
        for i in 7..9 {
            let body = &shell.reader.cards[&format!("c{i}")];
            assert!(!body.html && !body.page_suspended && body.page_h.is_none(), "unplanned card c{i} clears suspended state for plain-text fallback");
        }
        // And explicit fallback cleanup (`clear_suspended_card_pages`) clears any remaining suspended cards.
        shell.reader.cards.get_mut("c7").unwrap().page_h = Some(300.0);
        shell.reader.cards.get_mut("c7").unwrap().suspend_page();
        assert!(shell.clear_suspended_card_pages());
        assert!(!shell.reader.cards["c7"].page_suspended && shell.reader.cards["c7"].page_h.is_none());

        // SMEM-9: Servo cap applies only when Servo + layers are active and not fallen back.
        assert!(servo_cards_enabled(true, true, false, false));
        assert!(!servo_cards_enabled(false, true, false, false), "Servo disabled");
        assert!(!servo_cards_enabled(true, false, false, false), "layers off");
        assert!(!servo_cards_enabled(true, true, true, false), "main reader fell back to WebView2");
        assert!(!servo_cards_enabled(true, true, false, true), "cards fell back to WebView2");

        // SMEM-15: WebEvent::Selection validates show serial like other card inputs.
        assert!(card_input_current(&WebEvent::Selection(7, true), 0, Some(7)));
        assert!(!card_input_current(&WebEvent::Selection(6, true), 0, Some(7)));
        assert!(!card_input_current(&WebEvent::Selection(0, true), 0, Some(0)));
    }

    #[test]
    fn servo_dom_selection_protects_card_from_eviction_until_cleared() {
        // SMEM-15: non-empty DOM selection (`sel:seq:1`) protects an off-screen owner from
        // eviction; clearing the selection (`sel:seq:0`) allows normal eviction.
        let ready = || ["c0", "c1", "c2", "c3", "c4"].map(String::from).to_vec();
        let set = |xs: &[&str]| -> HashSet<String> { xs.iter().map(|s| (*s).to_string()).collect() };
        let empty = HashSet::new();

        let (show, sel_on) = webview::parse_selection("5:1").unwrap();
        assert!(card_input_current(&WebEvent::Selection(show, sel_on), 0, Some(5)));
        let mut protected = HashSet::new();
        if sel_on { protected.insert("c0".to_string()); }
        let kept = plan_servo_card_pages(
            ready(),
            ["c0", "c2", "c3"].into_iter(),
            Some(&set(&["c2", "c3", "c4"])),
            Some(&set(&["c2", "c3", "c4"])),
            &protected,
            &protected,
            SERVO_POOL_MAX,
            SERVO_CARD_HARD_MAX,
            true,
        );
        assert!(kept.contains(&"c0".into()), "card with non-empty DOM selection stays live off-screen");

        let (show, sel_on) = webview::parse_selection("5:0").unwrap();
        assert!(card_input_current(&WebEvent::Selection(show, sel_on), 0, Some(5)));
        if !sel_on { protected.remove("c0"); }
        let evicted = plan_servo_card_pages(
            ready(),
            ["c0", "c2", "c3"].into_iter(),
            Some(&set(&["c2", "c3", "c4"])),
            Some(&set(&["c2", "c3", "c4"])),
            &empty,
            &protected,
            SERVO_POOL_MAX,
            SERVO_CARD_HARD_MAX,
            true,
        );
        assert!(!evicted.contains(&"c0".into()), "card is evicted once DOM selection clears");
        assert_eq!(evicted.len(), SERVO_POOL_MAX);
    }

    #[cfg(windows)]
    #[test]
    fn a_ready_card_uses_the_html_path_before_the_pool_has_created_a_view() {
        let mut shell = Shell::new(true);
        let messages = vec![json!({"id": "card"}), json!({"id": "main"})];
        let (cards, main) = cards_of("main", &messages);
        let mut conversation = Conv::new(cards, &main);
        conversation.expand_all();
        shell.reader.conv = Some(conversation);
        let mut body = CardBody::loading(Head::default());
        body.landed(Arc::new(json!({"id": "card", "preview": "Fallback"})), &[], true);
        shell.reader.cards.insert("card".into(), body);
        shell.rx.cards.prepared.insert("card".into(), crate::Prepared {
            html: Some("<p>Page</p>".into()), text: "Fallback".into(), remote: false, sanitized: "".into(),
        });

        shell.update_card_page_intents(true);
        let card = &shell.reader.cards["card"];
        assert!(card.html && !card.page_shown && shell.rx.cards.webs.is_empty());

        shell.rx.cards.error = Some("WebView unavailable".into());
        shell.update_card_page_intents(true);
        assert!(!shell.reader.cards["card"].html);
    }

    #[test]
    fn card_input_rejects_links_menus_and_keys_from_previous_shows() {
        let link = WebEvent::Link("https://example.test".into());
        let key = webview::page_key("|Delete").unwrap();
        let menu = WebEvent::Body(crate::ui::body_menu::parse(r#"{"s":7}"#).unwrap());
        for event in [link, key, menu] {
            assert!(card_input_current(&event, 7, Some(7)));
            assert!(!card_input_current(&event, 7, Some(8)));
            assert!(!card_input_current(&event, 7, None));
        }
        assert!(!card_input_current(&WebEvent::Link(String::new()), 0, Some(0)));
    }

    #[test]
    fn card_preview_belongs_to_the_original_owner_and_show() {
        let request = CardPreview { owner: "original".into(), show: 3, cover: false };
        assert!(request.matches(Some("original"), 3));
        assert!(!request.matches(Some("new"), 3));
        assert!(!request.matches(Some("original"), 4));
        assert!(!request.matches(None, 3));
    }

    #[test]
    fn the_line_about_what_is_left_out() {
        assert_eq!(hidden_line(0, 0), "");
        assert_eq!(hidden_line(1, 0), "1 message in Trash");
        assert_eq!(hidden_line(0, 2), "2 messages in Spam");
        assert_eq!(hidden_line(2, 1), "3 messages in Trash or Spam");
    }

    #[test]
    fn the_reply_bar_says_names_as_a_sentence() {
        assert_eq!(say_names(&[]), "");
        assert_eq!(say_names(&["A".into()]), "A");
        assert_eq!(say_names(&["A".into(), "B".into()]), "A and B");
        assert_eq!(say_names(&["A".into(), "B".into(), "C".into()]), "A, B and C");
    }

    #[test]
    fn cards_come_from_the_thread_list() {
        let t = vec![
            json!({"id": "m2", "from": [{"name": "Bo", "email": "bo@x.test"}], "receivedAt": "2026-11-02T10:00:00Z", "keywords": {}, "preview": "two"}),
            json!({"id": "m1", "from": [{"name": "Al", "email": "al@x.test"}], "receivedAt": "2026-11-01T10:00:00Z", "keywords": {"$seen": true}, "preview": "one"}),
            json!({"id": "m3", "from": [{"name": "Me", "email": "me@x.test"}], "receivedAt": "2026-11-03T10:00:00Z", "keywords": {"$seen": true, "$draft": true}, "preview": "draft"}),
        ];
        let (cards, main) = cards_of("m2", &t);
        assert_eq!(main, "m2");
        let c = Conv::new(cards, &main);
        assert_eq!(c.cards.iter().map(|k| k.id.as_str()).collect::<Vec<_>>(), ["m1", "m2", "m3"]);
        // The main card stays unread until the same visibility check as every other card.
        assert!(c.cards[1].unread);
        assert!(c.cards[2].draft);
        assert_eq!(c.cards[0].email, "al@x.test");
        // the newest real message (the open one) is expanded, the draft is a card
        assert_eq!(c.opened(), [1]);
    }

    /// NR-01 + NR-07: Across 20 incremental resizes from 400 px to 600 px, `MainPage::sync_scroll`
    /// keeps `keep_anchor = true` on every restoration scroll so the original character offset
    /// never drifts; once the user scrolls (`restoring = false`), anchor capture re-enables.
    #[test]
    fn incremental_conversation_resizes_keep_original_anchor_without_drift() {
        let mut page = MainPage::default();
        // Model a 2400-char monospace paragraph: chars per line scales linearly with width.
        let line_h = 20.0_f32;
        let char_w = 8.0_f32;
        let char_y = |ch: usize, w: f32| -> f32 {
            let cpl = (w / char_w).floor().max(1.0) as usize;
            (ch / cpl) as f32 * line_h
        };
        let first_char_at = |y: f32, w: f32| -> usize {
            let cpl = (w / char_w).floor().max(1.0) as usize;
            ((y / line_h).floor().max(0.0) as usize) * cpl
        };

        // 1. User scrolls to char 1200 at 400 px (`restoring = false`).
        let y0 = char_y(1200, 400.0);
        let (mode, sent) = page.sync_scroll(true, y0, false);
        assert_eq!(mode, Some(true));
        assert_eq!(sent, Some((y0, false)));
        let mut dom_anchor = first_char_at(y0, 400.0);
        assert_eq!(dom_anchor, 1200);

        // 2. Run 20 incremental resizes (400 -> 600 px in 10 px steps) with restoration feedback.
        for step in 1..=20 {
            let w = 400.0 + step as f32 * 10.0;
            // JS restAnch computes new Y from the original `dom_anchor`.
            let want = char_y(dom_anchor, w);
            // Rust applies ConvAnchor::CardDomY and syncs the page with `restoring = true`.
            if let (_, Some((y, keep))) = page.sync_scroll(true, want, true) {
                assert!(keep, "step {step}: restoration scroll must pass keep_anchor=true");
                // Only recapture when !keep (mirroring SHELL_JS `at(y, keep)`).
                if !keep { dom_anchor = first_char_at(y, w); }
            }
        }
        assert_eq!(dom_anchor, 1200, "anchor must stay at char 1200 across all 20 incremental resizes");

        // 3. Once the user scrolls (`restoring = false`), even at the same Y, keep_anchor flips
        //    back to false so a new reading position can be captured.
        let (_, unlocked) = page.sync_scroll(true, page.at, false);
        assert_eq!(unlocked, Some((page.at, false)));
    }
}
