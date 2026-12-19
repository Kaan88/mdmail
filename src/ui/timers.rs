//! The UI thread's named timers, over the window host's (`Cx::timer_at` / `cancel_timer` /
//! `App::timer_fired`): the debounces and ticks PLAN.md lists for the rebuilt window. Each kind
//! has a name, a delay and a policy:
//!
//! * `Coalesce`: the first request arms it and later ones before it fires change nothing (push
//!   notifications: everything that arrives within 700 ms is handled once);
//! * `Debounce`: every request moves it to `delay` from now (a write that waits until the
//!   typing stops; the layout saved after a drag);
//! * `Repeat`: armed until cancelled, again `delay` after each firing (the composer's autosave
//!   tick, the notices queue);
//! * `Once`: armed for a moment the caller names (the reminder runner's next tick).
//!
//! The model keeps what is armed and the changes the host has still to hear of, so it is tested
//! without a window; `window.rs` hands the changes to the host after every event.
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Timer {
    /// Push StateChanges coalesced before the views reload (700 ms, PLAN.md).
    Push,
    /// A throttled reconnect refresh has reached its deadline.
    PimWake,
    /// The sidebar, list and window sizes saved after the last change.
    SaveLayout,
    DpiLayout,
    /// The search field's text sent after typing stops (U4b runs the search).
    Search,
    /// Start sign-in discovery after the email or server field settles.
    SigninDiscovery,
    /// A server-setting write held back while edits keep coming (`server_settings::debounce_delay`).
    ServerWrite,
    /// The open composer's autosave tick (`autosave::TICK`).
    Autosave,
    /// Automatically check the signed update feed.
    Updates,
    /// The reminder runner's next tick (`reminders::Tick::wake_ms`).
    Reminders,
    /// The open message marked read once it has been open for the "Mark as read" delay
    /// (`markAsReadDelay`), if it is still the one open.
    MarkRead,
    /// A keyboard move in the list paused: the message under the cursor opens.
    Open,
    /// The first delayed read mark of a conversation's cards is due (`window/thread_web.rs`).
    ConvMark,
    /// A screenshot the automation channel asked for that no whole frame has answered yet.
    Shot,
    /// The question about a risky attachment goes away (`actions::RISKY_TTL`).
    Risky,
    /// The tray and taskbar badge drawn again after the window came back (its taskbar button
    /// is new then).
    Badge,
    /// A toast's time is up (`window/toasts.rs`).
    Toast,
    /// The Files Trash operation is no longer offered for Undo.
    FilesUndo,
    FilesThumb,
    /// Undo send: the status line and the held message go when the delay is over.
    Undo,
    /// A send that has had no answer for a minute gives the composer back.
    SendWait,
    /// Check persisted filing choices for scheduled submissions that are due for release.
    ScheduledFiling,
    /// Quitting waits this long for the draft save (old desktop.rs: 15 s).
    QuitWait,
    /// The pointer rests on a control: its tooltip shows (`ui::tips::DELAY`, `window/tips.rs`).
    Tip,
    /// The pointer rests on a folder of the tree: its list is prefetched (`window/preload.rs`).
    Prefetch,
    /// The pointer rests on a calendar event: its preview shows (Event hover preview's delay,
    /// `calendar_page::Page::peek_fire`).
    CalPeek,
    TaskTicks,
    CalImportResult,
    /// A page held out of view while it lays out another message has reached its limit
    /// (`window/reading.rs` `PAGE_HOLD_MAX`): the window is drawn again and the page shows.
    PageHold,
    /// A message opened from the cache waits this long at most for its page to lay out, out of
    /// view, while the message before stays on screen (`window/reading.rs` `defer_open`,
    /// `PAGE_HOLD_MAX`).
    OpenHold,
    /// A page put on screen ahead of its header waits no longer for its acknowledgement and
    /// Servo's frame (`window/reading.rs` `FRONT_WAIT_MAX`).
    FrontWatch,
    /// The open message's page showed and the reader is quiet: its neighbours' pages are made
    /// ahead (`window/reading.rs` `prep_ahead`).
    PrepAhead,
    /// Time limit for the WebView2 callbacks that create a reader or conversation page.
    #[cfg(windows)]
    WebStart,
    /// The popped-out composer window's caret blink, flash ring and tooltip wake-up.
    PopoutTick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy { Coalesce, Debounce, Repeat, Once }

#[test]
fn sign_in_ignores_a_domain_prefix_typed_during_the_pause() {
    let now = Instant::now();
    let mut timers = Timers::default();
    let timer = Timer::SigninDiscovery;
    timers.arm(timer, now);
    let edit = now + Duration::from_millis(799);
    timers.arm(timer, edit);
    assert_eq!(timers.fired(timer.name(), now + Duration::from_millis(800)), None);
    assert_eq!(timers.fired(timer.name(), edit + Duration::from_millis(799)), None);
    assert_eq!(timers.fired(timer.name(), edit + Duration::from_millis(800)), Some(timer));
}

#[test]
fn task_ticks_wait_four_seconds_after_the_latest_tick() {
    let mut timers = Timers::new();
    let now = Instant::now();
    let timer = Timer::TaskTicks;
    timers.arm(timer, now);
    timers.arm(timer, now + Duration::from_secs(3));
    assert_eq!(timers.fired(timer.name(), now + Duration::from_secs(4)), None);
    assert_eq!(timers.fired(timer.name(), now + Duration::from_secs(7)), Some(timer));
}

impl Timer {
    pub const ALL: [Timer; 33 + cfg!(windows) as usize] = [Timer::PageHold, Timer::OpenHold, Timer::FrontWatch, Timer::PrepAhead, Timer::Updates, Timer::PimWake, Timer::CalImportResult, Timer::CalPeek, Timer::TaskTicks, Timer::Tip, Timer::Prefetch, Timer::Toast, Timer::FilesUndo, Timer::FilesThumb, Timer::SendWait, Timer::ScheduledFiling, Timer::QuitWait, Timer::Undo, Timer::Push, Timer::SaveLayout, Timer::DpiLayout, Timer::Search, Timer::SigninDiscovery, Timer::ServerWrite, Timer::Autosave, Timer::Reminders, Timer::MarkRead, Timer::ConvMark, Timer::Open, Timer::Shot, Timer::Risky, Timer::Badge, Timer::PopoutTick,
        #[cfg(windows)]
        Timer::WebStart,
    ];

    /// The host's name for it (the toolkit's own timers have other names, the search field's
    /// edit menu among them).
    pub fn name(self) -> &'static str {
        match self {
            Timer::Push => "mdmail.push",
            Timer::PimWake => "mdmail.pim-wake",
            Timer::SaveLayout => "mdmail.save-layout",
            Timer::DpiLayout => "mdmail.dpi-layout",
            Timer::Search => "mdmail.search",
            Timer::SigninDiscovery => "mdmail.signin-discovery",
            Timer::ServerWrite => "mdmail.server-write",
            Timer::Autosave => "mdmail.autosave",
            Timer::Updates => "mdmail.updates",
            Timer::Reminders => "mdmail.reminders",
            Timer::MarkRead => "mdmail.mark-read",
            Timer::ConvMark => "mdmail.conv-mark",
            Timer::Open => "mdmail.open",
            Timer::Shot => "mdmail.shot",
            Timer::Risky => "mdmail.risky",
            Timer::Badge => "mdmail.badge",
            Timer::Undo => "mdmail.undo",
            Timer::Toast => "mdmail.toast",
            Timer::FilesUndo => "mdmail.files-undo",
            Timer::FilesThumb => "mdmail.files-thumb",
            Timer::SendWait => "mdmail.send-wait",
            Timer::ScheduledFiling => "mdmail.scheduled-filing",
            Timer::QuitWait => "mdmail.quit-wait",
            Timer::Prefetch => "mdmail.prefetch",
            Timer::Tip => "mdmail.tip",
            Timer::CalPeek => "mdmail.cal-peek",
            Timer::TaskTicks => "mdmail.task-ticks",
            Timer::CalImportResult => "mdmail.cal-import-result",
            Timer::PageHold => "mdmail.page-hold",
            Timer::OpenHold => "mdmail.open-hold",
            Timer::FrontWatch => "mdmail.front-watch",
            Timer::PrepAhead => "mdmail.prep-ahead",
            Timer::PopoutTick => "mdmail.popout-tick",
            #[cfg(windows)]
            Timer::WebStart => "mdmail.web-start",
        }
    }

    pub fn from_name(name: &str) -> Option<Timer> { Timer::ALL.into_iter().find(|t| t.name() == name) }

    pub fn delay(self) -> Duration {
        match self {
            Timer::Push => Duration::from_millis(700),
            Timer::PimWake => Duration::ZERO,
            Timer::SaveLayout => Duration::from_millis(500),
            Timer::DpiLayout => Duration::from_millis(60),
            Timer::Search => Duration::from_millis(300),
            Timer::SigninDiscovery => Duration::from_millis(800),
            Timer::ServerWrite => Duration::from_millis(900),
            Timer::Autosave => crate::autosave::TICK,
            Timer::Updates => crate::updater::CHECK_EVERY,
            Timer::Reminders => Duration::from_secs(60),
            // the caller names the delay (the setting); this is the "after 3 seconds" choice
            Timer::MarkRead => Duration::from_secs(3),
            // the caller names the delay (the first mark due)
            Timer::ConvMark => Duration::from_secs(3),
            Timer::Open => Duration::from_millis(120),
            Timer::Shot => Duration::from_secs(5),
            Timer::Risky => crate::ui::actions::RISKY_TTL,
            Timer::Badge => Duration::from_millis(1500),
            Timer::Undo => Duration::from_millis(500),
            // the caller names the delay (the toast stack's next deadline)
            Timer::Toast => Duration::from_secs(6),
            Timer::FilesUndo => Duration::from_secs(15),
            Timer::FilesThumb => Duration::from_secs(30),
            Timer::SendWait => Duration::from_secs(60),
            Timer::ScheduledFiling => Duration::from_secs(30),
            Timer::QuitWait => Duration::from_secs(15),
            Timer::Prefetch => Duration::from_millis(250),
            // the caller names the moment (the tip's deadline)
            Timer::Tip => crate::ui::tips::DELAY,
            // the caller names the delay (the setting); this is its default
            Timer::CalPeek => Duration::from_millis(500),
            Timer::TaskTicks => Duration::from_secs(4),
            Timer::CalImportResult => crate::ui::cal_dialogs::IMPORT_RESULT_GRACE,
            // the caller names the moment (the hold's start and `PAGE_HOLD_MAX`)
            Timer::PageHold => Duration::from_millis(2500),
            // the caller names the moment (`PAGE_HOLD_MAX` after the open)
            Timer::OpenHold => Duration::from_millis(2500),
            Timer::PrepAhead => Duration::from_millis(150),
            // the caller names the moment
            Timer::FrontWatch => Duration::from_millis(400),
            Timer::PopoutTick => Duration::from_millis(500),
            #[cfg(windows)]
            Timer::WebStart => Duration::from_secs(15),
        }
    }

    pub fn policy(self) -> Policy {
        match self {
            #[cfg(windows)]
            Timer::WebStart => Policy::Once,
            Timer::Push => Policy::Coalesce,
            Timer::SaveLayout | Timer::DpiLayout | Timer::Search | Timer::SigninDiscovery | Timer::ServerWrite | Timer::Open | Timer::Prefetch | Timer::PrepAhead => Policy::Debounce,
            Timer::Autosave | Timer::Updates => Policy::Repeat,
            Timer::TaskTicks => Policy::Debounce,
            Timer::PimWake | Timer::Reminders | Timer::MarkRead | Timer::ConvMark | Timer::Shot | Timer::Risky | Timer::Badge | Timer::Undo | Timer::SendWait | Timer::ScheduledFiling | Timer::QuitWait | Timer::Toast | Timer::FilesUndo | Timer::FilesThumb | Timer::Tip | Timer::CalPeek | Timer::CalImportResult | Timer::PageHold | Timer::OpenHold | Timer::FrontWatch | Timer::PopoutTick => Policy::Once,
        }
    }
}

/// A change the host has still to be told of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Set(Timer, Instant),
    Cancel(Timer),
}

#[derive(Default)]
pub struct Timers {
    due: HashMap<Timer, Instant>,
    changes: Vec<Change>,
}

impl Timers {
    pub fn new() -> Timers { Timers::default() }

    /// Asks for `t` after its own delay, as its policy says. True when the deadline moved.
    pub fn arm(&mut self, t: Timer, now: Instant) -> bool { self.arm_in(t, now, t.delay()) }

    /// Asks for `t` after `delay` (a server write's shortened debounce, a reminder's wake).
    pub fn arm_in(&mut self, t: Timer, now: Instant, delay: Duration) -> bool {
        let at = now + delay;
        let set = match (t.policy(), self.due.get(&t)) {
            (Policy::Coalesce | Policy::Repeat, Some(_)) => false,
            (_, Some(old)) if *old == at => false,
            _ => true,
        };
        if set {
            self.due.insert(t, at);
            self.changes.push(Change::Set(t, at));
        }
        set
    }

    /// Stops `t`. True when it was armed.
    pub fn cancel(&mut self, t: Timer) -> bool {
        let was = self.due.remove(&t).is_some();
        if was { self.changes.push(Change::Cancel(t)); }
        was
    }

    /// The host fired `name` at `now`: which of ours it was (None for a toolkit widget's own).
    /// A repeating one is armed again; the others are spent.
    pub fn fired(&mut self, name: &str, now: Instant) -> Option<Timer> {
        let t = Timer::from_name(name)?;
        let at = *self.due.get(&t)?;
        // An older host wake can already be queued when these timers are rearmed.
        #[cfg(windows)]
        let rearmable = matches!(t, Timer::SigninDiscovery | Timer::TaskTicks | Timer::WebStart);
        #[cfg(not(windows))]
        let rearmable = matches!(t, Timer::SigninDiscovery | Timer::TaskTicks);
        if rearmable && now < at {
            self.changes.push(Change::Set(t, at));
            return None;
        }
        // a timer cancelled after the host took its turn's snapshot is not ours any more
        self.due.remove(&t);
        if t.policy() == Policy::Repeat {
            let at = now + t.delay();
            self.due.insert(t, at);
            self.changes.push(Change::Set(t, at));
        }
        Some(t)
    }

    pub fn is_armed(&self, t: Timer) -> bool { self.due.contains_key(&t) }

    pub fn deadline(&self, t: Timer) -> Option<Instant> { self.due.get(&t).copied() }

    /// What the host has to be told, oldest first; told once.
    pub fn take_changes(&mut self) -> Vec<Change> { std::mem::take(&mut self.changes) }
}

/// What a push of these JMAP data types asks the views to reload (the old `schedule_refresh`,
/// PLAN.md "Slint removal": Mailbox/Email/Thread -> folders and list, Email/EmailDelivery ->
/// new-mail check, ContactCard/AddressBook, CalendarEvent/Calendar, FileNode, Identity, notices).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Refresh {
    pub folders: bool,
    pub list: bool,
    pub new_mail: bool,
    pub contacts: bool,
    pub calendar: bool,
    pub files: bool,
    pub identities: bool,
}

pub fn refresh_for<'a>(types: impl IntoIterator<Item = &'a str>) -> Refresh {
    let mut r = Refresh::default();
    for t in types {
        match t {
            "Mailbox" | "Thread" => { r.folders = true; r.list = true; }
            "Email" => { r.folders = true; r.list = true; r.new_mail = true; }
            "EmailDelivery" => r.new_mail = true,
            "ContactCard" | "AddressBook" => r.contacts = true,
            "CalendarEvent" | "Calendar" => r.calendar = true,
            "FileNode" => r.files = true,
            "Identity" => r.identities = true,
            _ => {}
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration { Duration::from_millis(n) }

    #[test]
    fn names_are_ours_and_round_trip() {
        for t in Timer::ALL {
            assert!(t.name().starts_with("mdmail."));
            assert_eq!(Timer::from_name(t.name()), Some(t));
        }
        assert_eq!(Timer::from_name("mdshared.field"), None);
        assert_eq!(Timer::Push.delay(), ms(700));
        assert_eq!(Timer::Autosave.delay(), crate::autosave::TICK);
    }

    #[test]
    fn push_coalesces_within_its_window() {
        let t0 = Instant::now();
        let mut t = Timers::new();
        assert!(t.arm(Timer::Push, t0));
        assert!(!t.arm(Timer::Push, t0 + ms(300)), "a second push does not move it");
        assert_eq!(t.deadline(Timer::Push), Some(t0 + ms(700)));
        assert_eq!(t.take_changes(), vec![Change::Set(Timer::Push, t0 + ms(700))]);
        assert_eq!(t.fired("mdmail.push", t0 + ms(700)), Some(Timer::Push));
        assert!(!t.is_armed(Timer::Push));
        assert!(t.take_changes().is_empty());
        assert!(t.arm(Timer::Push, t0 + ms(800)), "after it fired the next push arms it again");
    }

    #[test]
    fn a_debounce_moves_with_each_request() {
        let t0 = Instant::now();
        let mut t = Timers::new();
        t.arm(Timer::SaveLayout, t0);
        t.arm(Timer::SaveLayout, t0 + ms(200));
        assert_eq!(t.deadline(Timer::SaveLayout), Some(t0 + ms(700)));
        assert_eq!(t.take_changes().len(), 2);
        // a server write's own shortened delay
        t.arm_in(Timer::ServerWrite, t0, ms(100));
        assert_eq!(t.deadline(Timer::ServerWrite), Some(t0 + ms(100)));
    }

    #[test]
    fn a_repeating_tick_comes_back_until_cancelled() {
        let t0 = Instant::now();
        let mut t = Timers::new();
        t.arm(Timer::Autosave, t0);
        t.take_changes();
        assert_eq!(t.fired(Timer::Autosave.name(), t0 + ms(500)), Some(Timer::Autosave));
        assert_eq!(t.take_changes(), vec![Change::Set(Timer::Autosave, t0 + ms(1000))]);
        assert!(t.cancel(Timer::Autosave));
        assert_eq!(t.take_changes(), vec![Change::Cancel(Timer::Autosave)]);
        assert!(!t.cancel(Timer::Autosave));
        assert_eq!(t.fired(Timer::Autosave.name(), t0 + ms(1000)), None, "cancelled: not ours to act on");
    }

    #[test]
    fn a_once_timer_takes_the_callers_moment() {
        let t0 = Instant::now();
        let mut t = Timers::new();
        t.arm_in(Timer::Reminders, t0, ms(12_000));
        t.arm_in(Timer::Reminders, t0, ms(3_000));
        assert_eq!(t.deadline(Timer::Reminders), Some(t0 + ms(3_000)), "an earlier reminder moves it");
        assert_eq!(t.fired(Timer::Reminders.name(), t0 + ms(3_000)), Some(Timer::Reminders));
        assert!(!t.is_armed(Timer::Reminders));
    }

    #[test]
    fn push_types_map_to_what_reloads() {
        let r = refresh_for(["Mailbox"]);
        assert!(r.folders && r.list && !r.new_mail);
        let r = refresh_for(["EmailDelivery"]);
        assert!(r.new_mail && !r.folders);
        let r = refresh_for(["Email", "CalendarEvent", "FileNode", "Identity", "AddressBook"]);
        assert!(r.folders && r.list && r.new_mail && r.calendar && r.files && r.identities && r.contacts);
        assert_eq!(refresh_for(["Unknown"]), Refresh::default());
    }
}
