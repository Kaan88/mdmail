//! The window's connection state (T1, `ui::conn`) as the mail view shows it: fed by the real
//! results of the list's loads, reloads and syncs, the folder reloads and the push stream; drawn
//! as the "Not connected" bar with the "Can't reach {host}" pane when there are no rows to show,
//! and as a stale strip over the list when the rows on screen are the last ones that loaded.
//! "Retry now", "Try again" and F5 while down ask again and show "Trying again..." until the
//! answer lands. Nothing polls: the push stream's own reconnect brings the state back.

use super::*;
use crate::ui::conn::Phase;

impl Shell {
    /// A mail load was answered (`list`: the list's own, which alone clears the list's failure).
    pub(super) fn conn_answered(&mut self, cx: &mut Cx<'_, Msg>, list: bool) {
        if self.conn.answered(list) { cx.request_redraw_all(); }
        crate::app::LINK_DOWN.store(self.conn.down(), std::sync::atomic::Ordering::SeqCst);
    }

    /// A mail load failed with `e`: the bar, and the pane or the stale strip.
    pub(super) fn conn_failed(&mut self, cx: &mut Cx<'_, Msg>, e: &str, list: bool) {
        if self.conn.failed(e, list) { cx.request_redraw_all(); }
        crate::app::LINK_DOWN.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// A background read (the folders, a reload, a sync) failed with `e`: down only when the
    /// server gave no answer (a refusal is that request's own trouble), or when it answers a
    /// retry (which must land somewhere).
    pub(super) fn conn_lost(&mut self, cx: &mut Cx<'_, Msg>, e: &str, list: bool) {
        if crate::writeq::unreachable(e) || self.conn.trying() { self.conn_failed(cx, e, list); }
    }

    /// The bar and the error pane take the mail view: forced by the automation, or a failed load
    /// left no rows to show (never the empty state in their place).
    pub(super) fn conn_pane(&self) -> bool {
        if self.view != RailItem::Mail || self.signed_out() || !self.has_folders() { return false; }
        match self.forced {
            states::Forced::Error => true,
            states::Forced::Off => self.composer.is_none() && self.conn.down() && self.mlist.rows.is_empty() && !mail::list_loading(),
            _ => false,
        }
    }

    /// The rows on screen are the last ones that loaded: the list's stale strip.
    pub(super) fn conn_stale(&self) -> bool {
        self.forced == states::Forced::Off && self.conn.down() && !self.mlist.rows.is_empty()
    }

    /// The server's host name, as the pane names it.
    fn conn_host(&self) -> String {
        match &self.session {
            Session::Live { client, .. } => client.base.split("://").last().unwrap_or("").split('/').next().unwrap_or("").to_string(),
            _ => "mail.example.com".to_string(),
        }
    }

    /// "Retry now" / "Try again" (and F5 while down, and the push stream back): the folders and
    /// the list are asked for again and the bar says "Trying again..." until they land; the
    /// forced picture goes.
    pub(super) fn retry_now(&mut self, cx: &mut Cx<'_, Msg>) {
        // one retry at a time: F5 and Retry wait for the one out
        if self.conn.trying() { return; }
        self.forced = states::Forced::Off;
        self.retry_btns.clear();
        self.conn.retry();
        match &self.session {
            Session::Live { .. } => {
                self.reload_folders_from(false);
                if !self.reload_list() { self.relist(cx); }
                self.status = "Trying again\u{2026}".as_info();
            }
            Session::Demo { .. } if crate::jmap::offline_simulated() => {
                // the demo's load path fails as the server's would, a turn later
                self.status = "Trying again\u{2026}".as_info();
                post::hop(|sh, cx| sh.conn_failed(cx, crate::jmap::SIMULATED_OFFLINE, true));
            }
            Session::Demo { .. } => { self.relist(cx); self.status = "Reloaded.".into(); }
            _ => {}
        }
        cx.request_redraw_all();
    }

    /// F5 and the list head's Refresh: while down, a retry; else the folders and the list again
    /// (the rows stay until the answer; a failure marks them stale).
    pub(super) fn refresh_mail(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.conn.down() { return self.retry_now(cx); }
        match &self.session {
            Session::Live { .. } => {
                self.reload_folders();
                if mail::list_scope().is_some_and(|s| !s.failures.is_empty()) || !self.reload_list() { self.relist(cx); }
            }
            Session::Demo { .. } if crate::jmap::offline_simulated() => {
                post::hop(|sh, cx| sh.conn_failed(cx, crate::jmap::SIMULATED_OFFLINE, true));
            }
            _ => self.relist(cx),
        }
    }

    /// What the push stream said (`app::Link`). Opened (or a change) while down: "Trying
    /// again..." and the loads the push brings settle it. A ping while down: the server answers
    /// again after a blip the stream outlived, so a retry (at most one per ping, none while one
    /// is out). Dropped for want of a connection while up: the folders are asked for, and their
    /// answer decides (a stream can drop while the server answers).
    pub(super) fn push_link(&mut self, cx: &mut Cx<'_, Msg>, link: crate::app::Link) {
        use crate::app::Link;
        match link {
            Link::Open if self.conn.phase() == Phase::Offline => {
                self.conn.retry();
                self.status = "Trying again\u{2026}".as_info();
                cx.request_redraw_all();
            }
            Link::Alive if self.conn.phase() == Phase::Offline => self.retry_now(cx),
            Link::Lost(e) if !self.conn.down() && crate::writeq::unreachable(&e) => self.reload_folders_from(false),
            _ => {}
        }
    }

    /// The bar across the content and the error pane under it; their buttons for the hits.
    pub(super) fn draw_conn_pane(&mut self, p: &mut Painter, f: &Frame) {
        let (pal, m) = (self.col.pal, self.m);
        let bar = Rect::new(f.content.x, f.content.y, f.content.w, 40.0);
        let unreachable = !self.conn.down() || self.conn.unreachable();
        let retry = states::offline_bar(p, &pal, &m, bar, self.conn.trying(), unreachable);
        let host = self.conn_host();
        let area = Rect::new(f.content.x, bar.bottom(), f.content.w, f.content.bottom() - bar.bottom());
        let details = if self.conn.down() { self.conn.details(&host) } else { vec![format!("https://{host}"), "Could not connect to the server (sample: the automation's state error).".into(), "1 failed attempt; no answer yet this session".into()] };
        let again = states::error_pane(p, &pal, &m, area, &host, unreachable, !self.conn.trying(), &details);
        self.retry_btns = retry.into_iter().chain(again).collect();
    }

    /// The stale strip in the list's note row: the rows are the last ones that loaded, and
    /// "Retry now" (or "Trying again...").
    pub(super) fn draw_stale_strip(&mut self, p: &mut Painter, row: Rect) {
        let (pal, m) = (self.col.pal, self.m);
        let clip = p.clip(row);
        let fill = if pal.dark { [0x33, 0x2a, 0x1c] } else { [0xff, 0xf7, 0xe6] };
        p.fill(row, fill);
        p.fill(Rect::new(row.x, row.bottom() - 1.0, row.w, 1.0), mdshared_ui::gfx::mix(fill, pal.warn, 0.45));
        p.icon(states::WIFI_OFF, 14.0, row.x + 22.0, row.cy(), pal.warn);
        let x = row.x + 36.0;
        if self.conn.trying() {
            p.text(Face::Ui, m.text_small, x, row.cy(), "Trying again\u{2026}", pal.warn, (row.right() - x - 8.0).max(0.0));
        } else {
            let label = "Retry now";
            let lw = p.measure(Face::Semibold, m.text_small, label);
            let r = Rect::new(row.right() - 14.0 - lw, row.y, lw, row.h);
            let say = if self.conn.unreachable() { "Not connected: may be out of date." } else { "Couldn\u{2019}t refresh: may be out of date." };
            p.text(Face::Ui, m.text_small, x, row.cy(), say, pal.warn, (r.x - x - 12.0).max(0.0));
            let part = list_head::HeadPart::Retry;
            p.text(Face::Semibold, m.text_small, r.x, r.cy(), label, pal.accent, lw + 1.0);
            if self.hover == Some(Target::ListHead(part)) { p.fill(Rect::new(r.x, r.cy() + 7.0, lw, 1.0), pal.accent); }
            self.head_geo.push((part, r.inset(-3.0)));
        }
        p.restore(clip);
    }

    /// The reader's picture with no message in it, from the list's state: a list still loading
    /// leaves it blank, an empty folder offers what can be done, rows to choose from ask for one.
    pub(super) fn reader_idle(&self) -> rp::Idle {
        if self.forced == states::Forced::Empty { return rp::Idle::Empty { single_keys: settings::bool_pref("singleKeyShortcuts", true) }; }
        let (empty, loading) = self.list_flags();
        if loading { rp::Idle::Blank }
        else if empty { rp::Idle::Empty { single_keys: settings::bool_pref("singleKeyShortcuts", true) } }
        else { rp::Idle::Choose }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo_shell() -> Shell {
        let mut sh = Shell::new(true);
        sh.session = Session::Demo { account: 0 };
        sh.view = RailItem::Mail;
        sh
    }

    #[test]
    fn net_off_fails_the_real_list_load_as_an_unreachable_server() {
        let c = jmap::Client::fake("https://mx.example.test/A", "acct", &[], |_| Ok(Vec::new()));
        crate::jmap::simulate_offline(true);
        let res = mail::fetch_list(&c, json!({}), 50, &[], None, false);
        crate::jmap::simulate_offline(false);
        let e = res.err().expect("the load fails while the network is off");
        assert!(crate::writeq::unreachable(&e), "{e}");
        let mut conn = crate::ui::conn::Conn::default();
        conn.failed(&e, true);
        assert!(conn.unreachable());
        assert_eq!(conn.details("mx.example.test")[1], e, "Details carry the real error");
    }

    #[test]
    fn a_failed_first_page_shows_the_error_pane_never_the_empty_state() {
        let mut sh = demo_shell();
        let load = mail::start_list(json!({}));
        assert!(mail::list_failed_local(load.generation));
        sh.mlist.replace(mail::list_rows());
        sh.conn.failed(crate::jmap::SIMULATED_OFFLINE, true);
        assert!(sh.conn_pane());
        assert!(!sh.conn_stale());
        assert_eq!(sh.list_flags(), (false, false), "not \"All done\"");
        assert_ne!(sh.reader_idle(), rp::Idle::Empty { single_keys: true });
        // Retry now: "Trying again..." keeps the pane until the answer lands
        assert!(sh.conn.retry());
        assert!(sh.conn_pane() && sh.conn.trying());
        // the answer: the pane goes and the list's own state shows again
        sh.conn.answered(true);
        assert!(!sh.conn_pane());
        assert_eq!(sh.list_flags(), (true, false));
    }

    #[test]
    fn cached_rows_stay_with_a_stale_mark_when_a_refresh_fails() {
        let mut sh = demo_shell();
        sh.mlist.replace(vec![mail::Mail { id: "a".into(), ..Default::default() }, mail::Mail { id: "b".into(), ..Default::default() }]);
        sh.conn.failed("The request timed out.", true);
        assert!(!sh.conn_pane(), "rows on screen: no error pane over them");
        assert!(sh.conn_stale());
        assert_eq!(sh.mlist.rows.len(), 2);
        assert_eq!(sh.chip_row_h(), 28.0, "the stale strip takes the note row");
        assert_eq!(sh.list_flags(), (false, false));
        sh.conn.answered(true);
        assert!(!sh.conn_stale());
    }

    #[test]
    fn the_reader_follows_the_list_state() {
        let mut sh = demo_shell();
        let load = mail::start_list(json!({}));
        assert_eq!(sh.reader_idle(), rp::Idle::Blank, "loading: no instruction yet");
        mail::list_landed_local(load.generation, Default::default());
        sh.mlist.replace(mail::list_rows());
        assert!(matches!(sh.reader_idle(), rp::Idle::Empty { .. }), "an empty folder offers what can be done");
        sh.mlist.replace(vec![mail::Mail { id: "a".into(), ..Default::default() }]);
        assert_eq!(sh.reader_idle(), rp::Idle::Choose);
    }

    #[test]
    fn the_forced_automation_states_still_draw() {
        let mut sh = demo_shell();
        sh.mlist.replace(vec![mail::Mail { id: "a".into(), ..Default::default() }]);
        sh.forced = states::Forced::Error;
        assert!(sh.conn_pane(), "state error: the pane while online");
        sh.forced = states::Forced::Empty;
        sh.conn.failed("x", true);
        assert!(!sh.conn_pane() && !sh.conn_stale());
        assert!(matches!(sh.reader_idle(), rp::Idle::Empty { .. }));
        // another view: the mail view's pane is not drawn there
        sh.forced = states::Forced::Off;
        sh.mlist.replace(vec![]);
        assert!(sh.conn_pane());
        sh.view = RailItem::Calendar;
        assert!(!sh.conn_pane());
    }
}
