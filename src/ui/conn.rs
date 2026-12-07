//! The window's one connection state (T1): whether the server answers, derived from the real
//! results of the mail loads (the list's first page, its reloads and syncs, the folders) and the
//! push stream. The mail view draws it as the "Not connected" bar with the "Can't reach {host}"
//! pane (no rows to show) or as a stale mark over the rows it still holds; a failed load never
//! shows an empty state. Nothing here polls: the state changes only when a result lands.

use std::time::SystemTime;

/// Where the connection stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// The last load was answered (or nothing was asked yet).
    #[default]
    Online,
    /// A load failed: the rows shown (if any) are stale.
    Offline,
    /// After a failure, a retry was asked for and has not landed ("Trying again...").
    Trying,
}

#[derive(Clone, Debug, Default)]
pub struct Conn {
    phase: Phase,
    /// The newest failure's own words (the Details box).
    error: String,
    /// Failures since the last answer.
    failures: u32,
    /// When the server last answered, and when it last failed.
    last_ok: Option<SystemTime>,
    failed_at: Option<SystemTime>,
    /// The list's own read failed: only the list's next answer clears it (a folders answer
    /// says the server is back, not that the list is there to show).
    list_failed: bool,
}

impl Conn {
    pub fn phase(&self) -> Phase { self.phase }

    /// A load failed or is being tried again: the bar shows and rows are stale.
    pub fn down(&self) -> bool { self.phase != Phase::Online }

    pub fn trying(&self) -> bool { self.phase == Phase::Trying }

    pub fn error(&self) -> &str { &self.error }

    pub fn failures(&self) -> u32 { self.failures }

    /// Whether the newest failure was the server not answering (no connection, a timeout), not
    /// an answer that refused the request.
    pub fn unreachable(&self) -> bool { crate::writeq::unreachable(&self.error) }

    /// A load was answered (`list`: the list's own). True: the state changed (the window draws
    /// again).
    pub fn answered(&mut self, list: bool) -> bool {
        self.last_ok = Some(SystemTime::now());
        if list { self.list_failed = false; }
        if self.list_failed { return false; }
        let was = self.down();
        self.phase = Phase::Online;
        self.failures = 0;
        self.error.clear();
        was
    }

    /// A load failed with `e` (`list`: the list's own). True: the state changed.
    pub fn failed(&mut self, e: &str, list: bool) -> bool {
        if list { self.list_failed = true; }
        let was = (self.phase, self.error.clone());
        self.phase = Phase::Offline;
        self.failures = self.failures.saturating_add(1);
        self.failed_at = Some(SystemTime::now());
        self.error = e.trim().to_string();
        // (the count changed: the Details say it, so it always draws again)
        let _ = was;
        true
    }

    /// A retry was asked for while down. True: the state changed.
    pub fn retry(&mut self) -> bool {
        if self.phase != Phase::Offline { return false; }
        self.phase = Phase::Trying;
        true
    }

    /// The state is the session's: a new session starts online.
    pub fn reset(&mut self) { *self = Conn::default(); }

    /// The Details box's lines: what failed, how often, the last answer.
    pub fn details(&self, host: &str) -> Vec<String> {
        let mut v = vec![format!("https://{host}"), self.error.clone()];
        let at = |t: SystemTime| chrono::DateTime::<chrono::Local>::from(t).format("%H:%M").to_string();
        let tries = if self.failures == 1 { "1 failed attempt".to_string() } else { format!("{} failed attempts", self.failures) };
        v.push(match (self.last_ok, self.failed_at) {
            (Some(ok), _) => format!("{tries}; last answer at {}", at(ok)),
            (None, Some(_)) => format!("{tries}; no answer yet this session"),
            _ => tries,
        });
        v.retain(|l| !l.is_empty());
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_then_an_answer_goes_down_and_back() {
        let mut c = Conn::default();
        assert!(!c.down());
        assert!(c.failed("Could not connect to the server (refused).", true));
        assert_eq!(c.phase(), Phase::Offline);
        assert!(c.unreachable());
        assert_eq!(c.failures(), 1);
        assert!(c.answered(true));
        assert!(!c.down());
        assert_eq!(c.failures(), 0);
        assert!(c.error().is_empty());
        assert!(!c.answered(true), "a second answer changes nothing");
    }

    #[test]
    fn retry_shows_trying_until_the_result_lands() {
        let mut c = Conn::default();
        assert!(!c.retry(), "nothing to retry while online");
        c.failed("The request timed out.", true);
        assert!(c.retry());
        assert!(c.trying() && c.down());
        // the retry failed again: back to the bar, with the count
        assert!(c.failed("The request timed out.", true));
        assert_eq!(c.phase(), Phase::Offline);
        assert_eq!(c.failures(), 2);
        c.retry();
        assert!(c.answered(true));
        assert_eq!(c.phase(), Phase::Online);
    }

    #[test]
    fn only_the_lists_answer_clears_the_lists_failure() {
        let mut c = Conn::default();
        c.failed("Could not connect to the server (x).", true);
        assert!(!c.answered(false), "the folders came back; the list is still not there");
        assert!(c.down());
        assert!(c.answered(true));
        assert!(!c.down());
        // a folders failure is cleared by any answer
        c.failed("The request timed out.", false);
        assert!(c.answered(false));
    }

    #[test]
    fn a_refusal_is_down_but_not_unreachable() {
        let mut c = Conn::default();
        c.failed("Server error (500)", true);
        assert!(c.down() && !c.unreachable());
    }

    #[test]
    fn details_come_from_the_real_error() {
        let mut c = Conn::default();
        c.failed("Could not connect to the server (dns error).", true);
        let d = c.details("mail.example.com");
        assert_eq!(d[0], "https://mail.example.com");
        assert_eq!(d[1], "Could not connect to the server (dns error).");
        assert!(d[2].starts_with("1 failed attempt; no answer yet"), "{d:?}");
        c.answered(true);
        c.failed("x", true);
        assert!(c.details("h")[2].contains("last answer at"));
    }
}
