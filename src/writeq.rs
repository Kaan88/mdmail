//! Mail writes to the server (move, delete, archive, spam, star, read, tag), in the order they
//! were made, one lane per account.
//!
//! - Each account (its server and account id, [`key`]) has its own worker thread, made on its
//!   first write and ended when the account signs out ([`Queues::forget`]). Writes of one
//!   account run one after another, in the order they came (quick toggles of the same message
//!   reach the server as they were made); writes of different accounts run side by side. Keying
//!   finer (by message) was not done: a move and a tag on overlapping selections would need the
//!   sets intersected, and per account is already ordered for every message.
//! - Fail fast: a write that could not connect at all (refused, DNS, TLS, the 10 s connect
//!   timeout: [`connect_failed`]) fails every write already waiting in that lane at once with
//!   the same error, each through its own `done` (its own rollback and message, as a failed
//!   write always had), instead of each one waiting for its own timeout. A write that was sent
//!   but got no answer in time (the 30 s read timeout; a big move may still be done on the
//!   server) does not: the next write is tried, and only when that one is not answered either
//!   (no connection or another timeout) does the rest fail. A write made after that tries the
//!   server again. Nothing is retried by itself.
//! - Quit ([`Queues::drain`]): no new write is taken, the lanes get a bounded time to finish
//!   (`ui::run` gives them 3 s after the window is gone), then what still waits is not sent.
//!   The app keeps no offline action store: the list is held in memory and the next start reads
//!   the server, so a write that was not sent shows as not done there (rolled back); the count
//!   it returns is told in a desktop notification, so nothing is lost silently.
//! - A panic in a write or its `done` is caught; the lane goes on. `done` runs on the lane's
//!   thread (it posts to the UI thread, `post::hop`); nothing here runs on the UI thread or
//!   blocks it, except `drain`, which runs after the window has closed.
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub type Res = Result<(), String>;

/// What a write that was not sent because the app quit says.
pub const NOT_SENT_QUIT: &str = "mdmail was quitting; the change was not sent.";
/// What a write that was not sent because its account signed out says.
pub const NOT_SENT_SIGNED_OUT: &str = "The account signed out; the change was not sent.";

/// One server write: `run` does it (blocking), `done` hears how it went (or why it was not run).
pub struct Write {
    run: Box<dyn FnOnce() -> Res + Send>,
    done: Box<dyn FnOnce(Res) + Send>,
    /// Its place in its lane (from 1), set when it is queued: a failure fails only the writes
    /// queued before it was seen, never one made after.
    seq: u64,
}

impl Write {
    pub fn new(run: impl FnOnce() -> Res + Send + 'static, done: impl FnOnce(Res) + Send + 'static) -> Write {
        Write { run: Box::new(run), done: Box::new(done), seq: 0 }
    }
}

/// Whether `e` says the connection could not be made at all (`redirect::NO_CONNECTION`).
pub fn connect_failed(e: &str) -> bool { e.starts_with(crate::redirect::NO_CONNECTION) }

/// Whether `e` says the server gave no answer: no connection, or the request timed out. A
/// server's answer (4xx, 5xx, a method error) is not one.
pub fn unreachable(e: &str) -> bool { connect_failed(e) || e == "The request timed out." }

/// Pending writes over every lane, for the quit drain.
#[derive(Default)]
struct Count { state: Mutex<WriteCount>, cv: Condvar }

#[derive(Default)]
struct WriteCount {
    pending: usize,
    shutting_down: bool,
    failed_at_shutdown: usize,
}

impl Count {
    fn add(&self) { self.state.lock().unwrap_or_else(|e| e.into_inner()).pending += 1; }
    fn sub(&self, failed: bool) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.pending = state.pending.saturating_sub(1);
        if failed && state.shutting_down { state.failed_at_shutdown += 1; }
        self.cv.notify_all();
    }
}

struct Lane {
    tx: mpsc::Sender<Write>,
    /// Writes of this lane queued or running.
    pending: Arc<std::sync::atomic::AtomicUsize>,
    /// The account signed out: what waits is not sent.
    cancel: Arc<AtomicBool>,
    /// The last `seq` given out in this lane.
    queued: Arc<AtomicU64>,
}

/// The lanes. One per process ([`global`]); tests make their own.
#[derive(Default)]
pub struct Queues {
    lanes: Mutex<HashMap<String, Lane>>,
    count: Arc<Count>,
    /// Quitting: no new write is taken.
    closed: AtomicBool,
    /// The drain is over: what still waits is not sent.
    stop: Arc<AtomicBool>,
}

/// The lane key of a client: its server and account.
pub fn key(c: &crate::jmap::Client) -> String {
    c.account_scope()
}

pub fn global() -> &'static Queues {
    static Q: OnceLock<Queues> = OnceLock::new();
    Q.get_or_init(Queues::default)
}

fn finish(done: Box<dyn FnOnce(Res) + Send>, res: Res, count: &Count) {
    let failed = res.is_err();
    let _ = catch_unwind(AssertUnwindSafe(move || done(res)));
    count.sub(failed);
}

fn work(rx: mpsc::Receiver<Write>, cancel: Arc<AtomicBool>, stop: Arc<AtomicBool>, count: Arc<Count>, queued: Arc<AtomicU64>) {
    // the last write timed out without an answer
    let mut unanswered = false;
    // a write taken off the channel while failing what waited, but queued after the failure
    let mut held: Option<Write> = None;
    while let Some(w) = held.take().or_else(|| rx.recv().ok()) {
        if stop.load(Ordering::SeqCst) { finish(w.done, Err(NOT_SENT_QUIT.into()), &count); continue; }
        if cancel.load(Ordering::SeqCst) { finish(w.done, Err(NOT_SENT_SIGNED_OUT.into()), &count); continue; }
        let res = catch_unwind(AssertUnwindSafe(w.run)).unwrap_or_else(|_| Err("The change failed (an internal error).".into()));
        // no connection: the server is not there. A timeout: this write may still be done there;
        // the next one is tried, and a second write without an answer means it is gone.
        let down = match &res {
            Err(e) if connect_failed(e) || (unanswered && unreachable(e)) => Some(e.clone()),
            _ => None,
        };
        unanswered = matches!(&res, Err(e) if unreachable(e)) && down.is_none();
        // what waits now: read before `done` runs, so a write made once `done` has told of the
        // failure is past it
        let cut = queued.load(Ordering::SeqCst);
        finish(w.done, res, &count);
        if let Some(e) = down {
            // the server is not there: what already waited fails now, each on its own; a write
            // queued after that (once a `done` here told of the failure) tries the server again
            while let Ok(w) = rx.try_recv() {
                if w.seq > cut { held = Some(w); break; }
                finish(w.done, Err(e.clone()), &count);
            }
        }
    }
}

impl Queues {
    /// Count failures from the time the window starts submitting its final writes.
    pub fn begin_shutdown(&self) {
        self.count.state.lock().unwrap_or_else(|e| e.into_inner()).shutting_down = true;
    }

    /// Queues `w` in `key`'s lane (made now if there is none). After quit it is not run: its
    /// `done` hears so at once (on this thread).
    pub fn push(&self, key: &str, w: Write) {
        if self.closed.load(Ordering::SeqCst) { return (w.done)(Err(NOT_SENT_QUIT.into())); }
        let refused = {
            let mut lanes = self.lanes.lock().unwrap_or_else(|e| e.into_inner());
            if !lanes.contains_key(key) {
                let (tx, rx) = mpsc::channel::<Write>();
                let cancel = Arc::new(AtomicBool::new(false));
                let queued = Arc::new(AtomicU64::new(0));
                let (c, s, n, q) = (cancel.clone(), self.stop.clone(), self.count.clone(), queued.clone());
                let made = std::thread::Builder::new().name("mail-writes".into()).spawn(move || work(rx, c, s, n, q));
                if made.is_err() { drop(lanes); return (w.done)(Err("Could not start the server writes.".into())); }
                lanes.insert(key.to_string(), Lane { tx, cancel, pending: Default::default(), queued });
            }
            self.count.add();
            let n = lanes[key].pending.clone();
            n.fetch_add(1, Ordering::SeqCst);
            let Write { run, done, .. } = w;
            // under the lanes lock: seqs reach the channel in order
            let seq = lanes[key].queued.fetch_add(1, Ordering::SeqCst) + 1;
            let w = Write { run, done: Box::new(move |r| { n.fetch_sub(1, Ordering::SeqCst); done(r) }), seq };
            lanes[key].tx.send(w).err()
        };
        if let Some(mpsc::SendError(w)) = refused {
            // the lane's thread is gone (it cannot panic out; for safety): a new one next time
            self.lanes.lock().unwrap_or_else(|e| e.into_inner()).remove(key);
            finish(w.done, Err("The change could not be queued.".into()), &self.count);
        }
    }

    /// The account signed out: its lane ends; what waits there is not sent (a write already
    /// running finishes).
    pub fn forget(&self, key: &str) {
        if let Some(l) = self.lanes.lock().unwrap_or_else(|e| e.into_inner()).remove(key) {
            l.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// Writes queued or running in `key`'s lane (an account's: [`key`]).
    pub fn pending_for(&self, key: &str) -> usize {
        self.lanes.lock().unwrap_or_else(|e| e.into_inner()).get(key).map_or(0, |l| l.pending.load(Ordering::SeqCst))
    }

    /// Writes queued or running, over every lane.
    pub fn pending(&self) -> usize { self.count.state.lock().unwrap_or_else(|e| e.into_inner()).pending }

    /// Quit: no new write is taken; waits up to `limit` for the lanes to finish, then what still
    /// waits is not sent. Returns writes that failed during shutdown or were still pending when
    /// the time ran out.
    pub fn drain(&self, limit: Duration) -> usize {
        self.closed.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + limit;
        let mut state = self.count.state.lock().unwrap_or_else(|e| e.into_inner());
        state.shutting_down = true;
        while state.pending > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() { break; }
            state = self.count.cv.wait_timeout(state, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        let left = state.pending + state.failed_at_shutdown;
        drop(state);
        self.stop.store(true, Ordering::SeqCst);
        left
    }
}

/// After the quit drain: `n` changes did not reach the server. The window is gone, so a desktop
/// notification says so (always, as the new-mail settings are about new mail, not this).
pub fn tell_not_sent(n: usize) {
    let body = if n == 1 { "1 server change failed or was still pending when mdmail quit.".to_string() }
        else { format!("{n} server changes failed or were still pending when mdmail quit.") };
    crate::notify::show(crate::notify::Note { id: "action:not-sent".into(), group: "mail:failed".into(), title: "mdmail".into(), body,
        context: String::new(), actions: vec![], sound: false, tone: Default::default() });
}

/// A mail action already applied locally, sent to the server through `key(c)`'s lane: the
/// reader, the list, the menus and the notification buttons all come here. `fill_dates`: the
/// archive-by-date plan may hold messages the list had not loaded; their dates are read first.
pub fn mail(q: &Queues, c: &Arc<crate::jmap::Client>, plan: crate::mail::ApplyPlan, fill_dates: bool,
            done: impl FnOnce(crate::mail::ApplyPlan, Res) + Send + 'static) {
    let c2 = c.clone();
    let plan = Arc::new(Mutex::new(Some(plan)));
    let (p_run, p_done) = (plan.clone(), plan);
    q.push(&key(c), Write::new(move || {
        let mut g = p_run.lock().unwrap_or_else(|e| e.into_inner());
        let Some(plan) = g.as_mut() else { return Ok(()) };
        if fill_dates {
            for (id, at) in plan.received.iter_mut().filter(|(_, at)| at.is_empty()) {
                if let Ok(r) = c2.call(serde_json::json!([["Email/get", {"accountId": c2.account, "ids": [id], "properties": ["receivedAt"]}, "r"]])) {
                    if let Some(s) = r[0][1]["list"][0]["receivedAt"].as_str() { *at = s.into(); }
                }
            }
        }
        crate::mail::apply_remote_record(&c2, plan)
    }, move |res| {
        let plan = p_done.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(plan) = plan { done(plan, res); }
    }));
}

/// Marking message `id` read on opening it, in `key(c)`'s lane (after the account's earlier
/// writes, before later ones: open then Mark unread ends unread on the server).
pub fn seen(q: &Queues, c: &Arc<crate::jmap::Client>, id: &str, done: impl FnOnce(Res) + Send + 'static) {
    let (c2, id) = (c.clone(), id.to_string());
    q.push(&key(c), Write::new(move || crate::msgload::mark_seen(&c2, &id), done));
}

/// Any other write of the account (Mark all as read) in `key(c)`'s lane.
pub fn other<T: Send + 'static>(q: &Queues, c: &Arc<crate::jmap::Client>, run: impl FnOnce(&crate::jmap::Client) -> Result<T, String> + Send + 'static,
                                done: impl FnOnce(Result<T, String>) + Send + 'static) {
    let c2 = c.clone();
    let out: Arc<Mutex<Option<Result<T, String>>>> = Default::default();
    let (o_run, o_done) = (out.clone(), out);
    q.push(&key(c), Write::new(move || {
        let r = run(&c2);
        let res = r.as_ref().map(|_| ()).map_err(|e| e.clone());
        *o_run.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
        res
    }, move |res| {
        let r = o_done.lock().unwrap_or_else(|e| e.into_inner()).take();
        // not run (failed fast, quit, signed out): the lane's reason
        done(r.unwrap_or_else(|| Err(res.err().unwrap_or_else(|| "The change was not made.".into()))));
    }));
}

/// Whether the list and the folders may be wrong after failed writes (UI thread). A failed write
/// puts its rows back at once, but the server may have changed meanwhile: the list and folders
/// are reloaded once, on the next request that is answered (a write that goes through, a push,
/// a folder load), not once per failed write and not against a server that does not answer.
#[derive(Debug, Default)]
pub struct Stale { stale: bool, loading: bool, again: bool }

impl Stale {
    /// A write failed.
    /// A write failed (or the reload's folder read did): during a reload, that reload no
    /// longer makes the list current.
    pub fn failed(&mut self) { self.stale = true; if self.loading { self.again = true; } }
    /// A request was answered: true when the reload is to start now (it then runs until
    /// [`Stale::landed`]; no second one meanwhile).
    pub fn begin(&mut self) -> bool {
        if !self.stale || self.loading { return false; }
        self.loading = true;
        true
    }
    /// The reload landed: on success the list is current again.
    pub fn landed(&mut self, ok: bool) {
        self.loading = false;
        if ok && !self.again { self.stale = false; }
        self.again = false;
    }
    pub fn is_stale(&self) -> bool { self.stale }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::sync::mpsc::channel;

    type Log = Arc<Mutex<Vec<String>>>;

    fn wait(rx: &mpsc::Receiver<(String, Res)>, n: usize) -> Vec<(String, Res)> {
        (0..n).map(|_| rx.recv_timeout(Duration::from_secs(10)).expect("a write finished")).collect()
    }

    fn noted(tx: &mpsc::Sender<(String, Res)>, name: &str) -> impl FnOnce(Res) + Send + 'static {
        let (tx, name) = (tx.clone(), name.to_string());
        move |r| { let _ = tx.send((name, r)); }
    }

    #[test]
    fn one_account_runs_in_order() {
        let q = Queues::default();
        let log: Log = Default::default();
        let (tx, rx) = channel();
        for i in 0..20 {
            let l = log.clone();
            // earlier writes are slower: without the order a later one would overtake them
            q.push("a", Write::new(move || { std::thread::sleep(Duration::from_millis((20 - i) as u64)); l.lock().unwrap().push(format!("w{i}")); Ok(()) }, noted(&tx, &format!("w{i}"))));
        }
        let done: Vec<String> = wait(&rx, 20).into_iter().map(|d| d.0).collect();
        let want: Vec<String> = (0..20).map(|i| format!("w{i}")).collect();
        assert_eq!(*log.lock().unwrap(), want);
        assert_eq!(done, want);
    }

    #[test]
    fn an_accounts_waiting_writes_are_counted_on_their_own() {
        let q = Queues::default();
        let (tx, rx) = channel();
        let (go_tx, go_rx) = channel::<()>();
        q.push("a", Write::new(move || go_rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "never".to_string()), noted(&tx, "a1")));
        q.push("a", Write::new(|| Ok(()), noted(&tx, "a2")));
        assert_eq!((q.pending_for("a"), q.pending_for("b")), (2, 0));
        go_tx.send(()).unwrap();
        wait(&rx, 2);
        // `done` has run: nothing waits for a any more
        assert_eq!(q.pending_for("a"), 0);
    }

    #[test]
    fn accounts_run_side_by_side() {
        let q = Queues::default();
        let (tx, rx) = channel();
        let (gate_tx, gate_rx) = channel::<()>();
        // account a's write waits until account b's has run: it can only finish if b is not
        // stuck behind it
        q.push("a", Write::new(move || gate_rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "b never ran".to_string()), noted(&tx, "a")));
        q.push("b", Write::new(move || { gate_tx.send(()).unwrap(); Ok(()) }, noted(&tx, "b")));
        // a finishing Ok proves b ran beside it (else a's write says "b never ran"); the order the
        // two done callbacks land in is the scheduler's, so it is not asserted
        let mut done = wait(&rx, 2);
        done.sort();
        assert_eq!(done, vec![("a".to_string(), Ok(())), ("b".to_string(), Ok(()))]);
    }

    #[test]
    fn unreachable_fails_what_waits_at_once() {
        let q = Queues::default();
        let (tx, rx) = channel();
        let ran: Log = Default::default();
        let (go_tx, go_rx) = channel::<()>();
        let r1 = ran.clone();
        // the first write holds until the rest are queued, then finds the server gone
        q.push("a", Write::new(move || { go_rx.recv().unwrap(); r1.lock().unwrap().push("w0".into()); Err("Could not connect to the server (error sending request for url (http://127.0.0.1:9/jmap/)).".into()) }, noted(&tx, "w0")));
        for i in 1..5 {
            let r = ran.clone();
            q.push("a", Write::new(move || { r.lock().unwrap().push(format!("w{i}")); std::thread::sleep(Duration::from_secs(30)); Ok(()) }, noted(&tx, &format!("w{i}"))));
        }
        // another account is not affected
        q.push("b", Write::new(|| Ok(()), noted(&tx, "b")));
        let t = Instant::now();
        go_tx.send(()).unwrap();
        let mut done = wait(&rx, 6);
        assert!(t.elapsed() < Duration::from_secs(5), "the waiting writes failed at once");
        done.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(done[0], ("b".to_string(), Ok(())));
        for (i, (name, r)) in done[1..].iter().enumerate() {
            assert_eq!(name, &format!("w{i}"));
            assert_eq!(r.as_ref().unwrap_err(), "Could not connect to the server (error sending request for url (http://127.0.0.1:9/jmap/)).", "each hears the error");
        }
        assert_eq!(*ran.lock().unwrap(), vec!["w0".to_string()], "the waiting ones were not run");
        // a write made after that tries the server again
        q.push("a", Write::new(|| Ok(()), noted(&tx, "later")));
        assert_eq!(wait(&rx, 1)[0], ("later".to_string(), Ok(())));
        // the count goes down just after `done` (the drain waits for it)
        let t = Instant::now();
        while q.pending() > 0 && t.elapsed() < Duration::from_secs(5) { std::thread::sleep(Duration::from_millis(5)); }
        assert_eq!(q.pending(), 0);
    }

    #[test]
    fn a_write_made_while_the_waiting_ones_fail_is_still_tried() {
        let q = Arc::new(Queues::default());
        let (tx, rx) = channel();
        let (go_tx, go_rx) = channel::<()>();
        let err = "Could not connect to the server (error sending request for url (http://127.0.0.1:9/jmap/)).";
        q.push("a", Write::new(move || { go_rx.recv().unwrap(); Err(err.into()) }, noted(&tx, "w0")));
        // w1 fails with the rest; its `done` makes a new write at once, while the lane is still
        // failing what waited (before, that new write was failed with the old error too)
        let (q2, tx2, tx3) = (q.clone(), tx.clone(), tx.clone());
        q.push("a", Write::new(|| Ok(()), move |r| {
            let _ = tx2.send(("w1".to_string(), r));
            q2.push("a", Write::new(|| Ok(()), noted(&tx3, "new")));
        }));
        q.push("a", Write::new(|| Ok(()), noted(&tx, "w2")));
        go_tx.send(()).unwrap();
        let mut done = wait(&rx, 4);
        done.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(done[0], ("new".to_string(), Ok(())));
        for (name, r) in &done[1..] { assert_eq!(r.as_ref().unwrap_err(), err, "{name}"); }
    }

    #[test]
    fn a_server_refusal_does_not_fail_the_rest() {
        let q = Queues::default();
        let (tx, rx) = channel();
        q.push("a", Write::new(|| Err("m1: forbidden".into()), noted(&tx, "w0")));
        q.push("a", Write::new(|| Ok(()), noted(&tx, "w1")));
        let done = wait(&rx, 2);
        assert!(done[0].1.is_err() && done[1].1.is_ok());
        assert!(unreachable("The request timed out.") && !unreachable("Server returned 503") && !unreachable("m1: forbidden"));
    }

    #[test]
    fn a_panic_is_caught_and_the_lane_goes_on() {
        let q = Queues::default();
        let (tx, rx) = channel();
        q.push("a", Write::new(|| panic!("boom"), noted(&tx, "w0")));
        q.push("a", Write::new(|| Ok(()), |_| panic!("done boom")));
        q.push("a", Write::new(|| Ok(()), noted(&tx, "w2")));
        let done = wait(&rx, 2);
        assert!(done[0].1.is_err());
        assert_eq!(done[1], ("w2".to_string(), Ok(())));
    }

    #[test]
    fn rereview_7_failed_writes_submitted_as_the_window_exits_are_reported() {
        let q = Queues::default();
        let (done_tx, done_rx) = channel();
        let (gate_tx, gate_rx) = channel();
        let (started_tx, started_rx) = channel();
        q.push("account", Write::new(move || {
            started_tx.send(()).unwrap();
            gate_rx.recv().unwrap();
            Ok(())
        }, noted(&done_tx, "first")));
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        q.begin_shutdown();
        q.push("account", Write::new(|| Err("The server refused the task.".into()), noted(&done_tx, "task")));
        gate_tx.send(()).unwrap();
        let done = wait(&done_rx, 2);
        assert_eq!(done[0], ("first".into(), Ok(())));
        assert!(done[1].1.is_err());
        assert_eq!(q.drain(Duration::from_secs(2)), 1);
    }

    #[test]
    fn quit_drains_then_stops() {
        // everything finishes in time: nothing is left
        let q = Queues::default();
        let (tx, rx) = channel();
        for i in 0..3 { q.push("a", Write::new(|| { std::thread::sleep(Duration::from_millis(50)); Ok(()) }, noted(&tx, &format!("w{i}")))); }
        assert_eq!(q.drain(Duration::from_secs(3)), 0);
        assert!(wait(&rx, 3).iter().all(|d| d.1.is_ok()));

        // a slow lane: the drain gives up at its limit, and what waited is not sent
        let q = Queues::default();
        let (tx, rx) = channel();
        let ran: Log = Default::default();
        let r = ran.clone();
        let (started_tx, started_rx) = channel::<()>();
        q.push("a", Write::new(move || { started_tx.send(()).unwrap(); std::thread::sleep(Duration::from_millis(600)); r.lock().unwrap().push("w0".into()); Ok(()) }, noted(&tx, "w0")));
        let r = ran.clone();
        q.push("a", Write::new(move || { r.lock().unwrap().push("w1".into()); Ok(()) }, noted(&tx, "w1")));
        q.push("b", Write::new(|| Ok(()), noted(&tx, "b")));
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), ("b".to_string(), Ok(())));
        let t = Instant::now();
        let left = q.drain(Duration::from_millis(200));
        assert!(t.elapsed() < Duration::from_secs(1), "bounded");
        assert_eq!(left, 2, "the running write and the one behind it");
        let done = wait(&rx, 2);
        assert_eq!(done[0], ("w0".to_string(), Ok(())));
        assert_eq!(done[1], ("w1".to_string(), Err(NOT_SENT_QUIT.into())));
        assert_eq!(*ran.lock().unwrap(), vec!["w0".to_string()]);
        // after quit nothing new is taken
        q.push("a", Write::new(|| panic!("must not run"), noted(&tx, "late")));
        assert_eq!(wait(&rx, 1)[0], ("late".to_string(), Err(NOT_SENT_QUIT.into())));
    }

    #[test]
    fn sign_out_drops_what_waits() {
        let q = Queues::default();
        let (tx, rx) = channel();
        let (go_tx, go_rx) = channel::<()>();
        let (started_tx, started_rx) = channel::<()>();
        q.push("a", Write::new(move || { started_tx.send(()).unwrap(); go_rx.recv().unwrap(); Ok(()) }, noted(&tx, "w0")));
        q.push("a", Write::new(|| panic!("must not run"), noted(&tx, "w1")));
        // the first write is running when the account signs out
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        q.forget("a");
        go_tx.send(()).unwrap();
        let done = wait(&rx, 2);
        assert_eq!(done[0], ("w0".to_string(), Ok(())));
        assert_eq!(done[1], ("w1".to_string(), Err(NOT_SENT_SIGNED_OUT.into())));
        // a new sign-in of the account gets a new lane
        q.push("a", Write::new(|| Ok(()), noted(&tx, "again")));
        assert_eq!(wait(&rx, 1)[0], ("again".to_string(), Ok(())));
    }

    /// A fake server that logs each Email/set's keyword patch; `slow` ids take a while.
    fn server(log: Log, slow: &'static str) -> Arc<crate::jmap::Client> {
        Arc::new(crate::jmap::Client::fake("https://mail.example.test", "A", &[], move |calls: &Value| {
            let upd = &calls[0][1]["update"];
            let ids: Vec<String> = upd.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
            if ids.iter().any(|i| i == slow) { std::thread::sleep(Duration::from_millis(300)); }
            let patch = upd.as_object().and_then(|o| o.values().next()).cloned().unwrap_or(json!({}));
            log.lock().unwrap().push(format!("{} {}", ids.join(","), patch));
            Ok(vec![json!(["Email/set", {"updated": ids.iter().map(|i| (i.clone(), Value::Null)).collect::<serde_json::Map<_, _>>()}, "u"])])
        }))
    }

    fn plan(action: &str, ids: &[&str]) -> crate::mail::ApplyPlan {
        crate::mail::ApplyPlan { action: action.into(), expanded: false, move_scope: vec![], failures: vec![], not_sent: None, restore_patches: Default::default(), restore_destinations: Default::default(), ids: ids.iter().map(|s| s.to_string()).collect(), shared: None, permanent: false, confirmed_delete: vec![], read_after: false,
            received: vec![], archive_mode: String::new(), removed: false, close_reader: false, open_next: None }
    }

    #[test]
    fn rereview_plain_move_connection_failure_reaches_the_account_lane() {
        let queues = Queues::default();
        let (started_tx, started_rx) = channel();
        let (release_tx, release_rx) = channel();
        let release_rx = Mutex::new(release_rx);
        let error = format!("{} offline", crate::redirect::NO_CONNECTION);
        let client_error = error.clone();
        let client = Arc::new(crate::jmap::Client::fake("https://move-offline.example.test", "own", &[], move |calls| {
            assert_eq!(calls[0][0], "Email/set");
            started_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();
            Err(client_error.clone())
        }));
        let (result_tx, result_rx) = channel();
        let ids = vec!["one".into(), "two".into()];
        crate::mail::set_rows_for_test(false, vec![json!({"id": "one"}), json!({"id": "two"})]);
        let planned = crate::ui::actions::run_resolved(&ids, "move:in", "", "", &ids);
        mail(&queues, &client, planned.plan, false, move |p, result| {
            result_tx.send((p, result)).unwrap();
        });
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let (tx, rx) = channel();
        queues.push(&key(&client), Write::new(|| Ok(()), noted(&tx, "queued")));
        release_tx.send(()).unwrap();
        let (p, result) = result_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(result, Err(error.clone()));
        assert!(p.restore_destinations.is_empty());
        assert!(!crate::mail::has_email("one") && !crate::mail::has_email("two"));
        assert_eq!(p.not_sent.as_deref(), Some(ids.as_slice()));
        assert!(crate::mail::restore_move_rows(&planned.revert, &ids));
        assert!(crate::mail::has_email("one") && crate::mail::has_email("two"));
        assert_eq!(wait(&rx, 1)[0], ("queued".into(), Err(error)));
    }

    #[test]
    fn rereview_plain_move_keeps_earlier_receipts_and_restores_only_unsent_rows() {
        let client = Arc::new(crate::jmap::Client::fake("https://move-timeout.example.test", "own", &[], |calls| {
            let update = calls[0][1]["update"].as_object().unwrap();
            assert_eq!(update.len(), 1);
            if update.contains_key("sent") {
                Ok(vec![json!(["Email/set", {"updated": {"sent": null}}, calls[0][2]])])
            } else {
                assert!(update.contains_key("uncertain"), "the remaining batch must never be sent");
                Err("The request timed out.".into())
            }
        }));
        client.set_live_session(json!({"capabilities": {"urn:ietf:params:jmap:core": {"maxObjectsInSet": 1}}}));
        let mut row = json!({"id": "sent", "threadId": "thread", "mailboxIds": {"work": true}});
        crate::thread_rows::attach(&mut row, vec![
            json!({"id": "uncertain", "threadId": "thread", "mailboxIds": {"work": true}}),
            json!({"id": "unsent", "threadId": "thread", "mailboxIds": {"work": true}}),
        ], "");
        crate::mail::set_rows_for_test(true, vec![row]);
        let ids = vec!["sent".into(), "uncertain".into(), "unsent".into()];
        let planned = crate::ui::actions::run_resolved(&ids, "move:in", "", "", &ids);
        let (tx, rx) = channel();
        let queues = Queues::default();
        mail(&queues, &client, planned.plan, false, move |plan, result| { tx.send((plan, result)).unwrap(); });
        let (plan, result) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(result, Err("The request timed out.".into()));
        assert_eq!(plan.restore_destinations.len(), 1);
        assert_eq!(plan.restore_destinations.get("sent"), Some(&json!({"in": true})));
        let unsent = plan.not_sent.unwrap();
        assert_eq!(unsent, ["unsent"]);
        assert!(crate::mail::restore_move_rows(&planned.revert, &unsent));
        assert_eq!(crate::mail::list_ids(), ["unsent"]);
    }

    #[test]
    fn notification_actions_share_the_accounts_lane() {
        // the reader tags m1 (slow on the server), then the notification's Mark as read on m1:
        // the notification's write waits for the reader's, as both go through `mail`
        let q = Queues::default();
        let log: Log = Default::default();
        let c = server(log.clone(), "m1");
        let (tx, rx) = channel();
        let t1 = tx.clone();
        mail(&q, &c, plan("tag:red", &["m1"]), false, move |p, r| { let _ = t1.send((p.action, r)); });
        mail(&q, &c, plan("read", &["m1"]), true, move |p, r| { let _ = tx.send((p.action, r)); });
        let done = wait(&rx, 2);
        assert_eq!(done.iter().map(|d| d.0.as_str()).collect::<Vec<_>>(), vec!["tag:red", "read"]);
        assert!(done.iter().all(|d| d.1.is_ok()));
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert!(log[0].contains("$label:red") && log[1].contains("$seen"), "{log:?}");
    }

    #[test]
    fn a_timeout_tries_the_next_write_and_a_second_fails_the_rest() {
        const TIMEOUT: &str = "The request timed out.";
        // one write timed out (a big move the server may still do): the next ones still run
        let q = Queues::default();
        let (tx, rx) = channel();
        let ran: Log = Default::default();
        let (go_tx, go_rx) = channel::<()>();
        let r = ran.clone();
        q.push("a", Write::new(move || { go_rx.recv().unwrap(); r.lock().unwrap().push("w0".into()); Err(TIMEOUT.into()) }, noted(&tx, "w0")));
        for i in 1..3 { let r = ran.clone(); q.push("a", Write::new(move || { r.lock().unwrap().push(format!("w{i}")); Ok(()) }, noted(&tx, &format!("w{i}")))); }
        go_tx.send(()).unwrap();
        let done = wait(&rx, 3);
        assert_eq!(done[0].1, Err(TIMEOUT.into()));
        assert!(done[1].1.is_ok() && done[2].1.is_ok());
        assert_eq!(ran.lock().unwrap().len(), 3);

        // two in a row without an answer: the server is gone, the rest fail at once unrun
        let q = Queues::default();
        let (tx, rx) = channel();
        let ran: Log = Default::default();
        let (go_tx, go_rx) = channel::<()>();
        let r = ran.clone();
        q.push("a", Write::new(move || { go_rx.recv().unwrap(); r.lock().unwrap().push("w0".into()); Err(TIMEOUT.into()) }, noted(&tx, "w0")));
        let r = ran.clone();
        q.push("a", Write::new(move || { r.lock().unwrap().push("w1".into()); Err(TIMEOUT.into()) }, noted(&tx, "w1")));
        for i in 2..5 { let r = ran.clone(); q.push("a", Write::new(move || { r.lock().unwrap().push(format!("w{i}")); Ok(()) }, noted(&tx, &format!("w{i}")))); }
        go_tx.send(()).unwrap();
        let done = wait(&rx, 5);
        assert!(done.iter().all(|d| d.1 == Err(TIMEOUT.into())), "{done:?}");
        assert_eq!(*ran.lock().unwrap(), vec!["w0".to_string(), "w1".to_string()]);

        // a timeout, then an answered write: the count starts over
        let q = Queues::default();
        let (tx, rx) = channel();
        q.push("a", Write::new(|| Err(TIMEOUT.into()), noted(&tx, "w0")));
        q.push("a", Write::new(|| Err("m1: forbidden".into()), noted(&tx, "w1")));
        q.push("a", Write::new(|| Err(TIMEOUT.into()), noted(&tx, "w2")));
        q.push("a", Write::new(|| Ok(()), noted(&tx, "w3")));
        let done = wait(&rx, 4);
        assert_eq!(done[3], ("w3".to_string(), Ok(())));
        // only a failed connection or a timeout count as no answer
        assert!(connect_failed("Could not connect to the server (error sending request for url (http://x/))."));
        assert!(!unreachable("error decoding response body") && !unreachable("Server returned 503"));
    }

    #[test]
    fn the_stale_list_is_read_again_once_on_the_next_answer() {
        let mut s = Stale::default();
        assert!(!s.begin(), "nothing failed: no reload");
        s.failed(); s.failed(); s.failed();
        assert!(s.begin(), "the next answered request reloads");
        assert!(!s.begin(), "one reload at a time, not one per failed write");
        s.failed();
        s.landed(false);
        assert!(s.is_stale(), "a reload that failed leaves it stale");
        assert!(s.begin());
        s.landed(true);
        assert!(!s.is_stale() && !s.begin());
        // a failure while the reload runs (its folder read): the list is not current after it
        s.failed();
        assert!(s.begin());
        s.failed();
        s.landed(true);
        assert!(s.is_stale() && s.begin());
    }

    fn seed(ids: &[&str]) {
        let lo = crate::mail::start_list(json!({"inMailbox": "trash"}));
        let emails: Vec<Value> = ids.iter().map(|i| json!({"id": i, "keywords": {"$seen": true}, "mailboxIds": {"trash": true}})).collect();
        let total = emails.len();
        crate::mail::list_landed_local(lo.generation, crate::jmap::ListPage { emails, total, ..Default::default() });
    }

    fn kw(id: &str) -> Value { crate::mail::email(id).map(|m| m["keywords"].clone()).unwrap_or(Value::Null) }

    fn local(ids: &[String], action: &str) -> crate::mail::Revert {
        let r = crate::mail::revert_for(ids, action);
        let (k, on) = crate::mail::action_keyword(action).unwrap();
        crate::mail::patch_local(ids, |m| if on { m["keywords"][k.as_str()] = json!(true) } else if let Some(o) = m["keywords"].as_object_mut() { o.remove(&k); });
        r
    }

    #[test]
    fn a_failed_batch_puts_the_rows_back() {
        // the review's case: in Trash, 3 selected, Mark unread, Tag Red, Mark unread, all failed
        seed(&["m1", "m2", "m3"]);
        let ids: Vec<String> = ["m1", "m2", "m3"].iter().map(|s| s.to_string()).collect();
        let r0 = local(&ids, "unread");
        let r1 = local(&ids, "tag:red");
        let r2 = local(&ids, "unread");
        assert_eq!(kw("m2"), json!({"$label:red": true}));
        crate::mail::settle(&r0, false);
        crate::mail::settle(&r1, false);
        assert!(crate::mail::settle(&r2, false));
        for id in &ids { assert_eq!(kw(id), json!({"$seen": true}), "{id} is read again, without the label"); }

        // unread went through, then read and unread failed: the server has it unread
        let one = vec!["m1".to_string()];
        let r0 = local(&one, "unread");
        let r1 = local(&one, "read");
        let r2 = local(&one, "unread");
        crate::mail::settle(&r0, true);
        crate::mail::settle(&r1, false);
        crate::mail::settle(&r2, false);
        assert_eq!(kw("m1"), json!({}));

        // a move that failed: the row is back where it was
        let r = crate::mail::revert_for(&["m2".to_string()], "archive");
        crate::mail::remove_local(&["m2".to_string()]);
        assert!(crate::mail::email("m2").is_none());
        assert!(crate::mail::settle(&r, false));
        assert_eq!(crate::mail::list_counts(), (3, 3));
        assert_eq!(crate::mail::list_rows().iter().map(|m| m.id.clone()).collect::<Vec<_>>(), vec!["m1", "m2", "m3"]);
    }

    #[test]
    fn open_then_mark_unread_ends_unread() {
        // the server: the mark-read on opening is slow; Mark unread pressed right after
        let q = Queues::default();
        let log: Log = Default::default();
        let c = server(log.clone(), "m1");
        let (tx, rx) = channel();
        let t1 = tx.clone();
        seen(&q, &c, "m1", move |r| { let _ = t1.send(("seen".to_string(), r)); });
        mail(&q, &c, plan("unread", &["m1"]), false, move |p, r| { let _ = tx.send((p.action, r)); });
        let done = wait(&rx, 2);
        assert_eq!(done.iter().map(|d| d.0.as_str()).collect::<Vec<_>>(), vec!["seen", "unread"]);
        {
            let log = log.lock().unwrap();
            assert!(log[0].contains(r#""keywords/$seen":true"#) && log[1].contains(r#""keywords/$seen":null"#), "{log:?}");
        }
        // the list: both confirmed, it stays unread
        seed(&["m1"]);
        crate::mail::patch_local(&["m1".to_string()], |m| { m["keywords"].as_object_mut().unwrap().remove("$seen"); });
        let one = vec!["m1".to_string()];
        let r0 = local(&one, "read");
        let r1 = local(&one, "unread");
        crate::mail::settle(&r0, true);
        crate::mail::settle(&r1, true);
        assert_eq!(kw("m1"), json!({}));
    }

    #[test]
    fn mark_all_read_goes_through_the_lane() {
        let q = Queues::default();
        let (tx, rx) = channel();
        let (go_tx, go_rx) = channel::<()>();
        let c = server(Default::default(), "");
        let lane = key(&c);
        q.push(&lane, Write::new(move || { go_rx.recv().unwrap(); Ok(()) }, noted(&tx, "first")));
        let t2 = tx.clone();
        other(&q, &c, |_| Ok::<usize, String>(7), move |r| { let _ = t2.send((format!("all {r:?}"), Ok(()))); });
        assert_eq!(q.pending_for(&lane), 2);
        go_tx.send(()).unwrap();
        let done = wait(&rx, 2);
        assert_eq!(done[0].0, "first");
        assert_eq!(done[1].0, "all Ok(7)");
    }

    fn trash_unread() -> (i64, i64) {
        let m = crate::mail::mailbox_list().into_iter().find(|m| m["id"] == "trash").unwrap();
        (m["totalEmails"].as_i64().unwrap(), m["unreadEmails"].as_i64().unwrap())
    }

    #[test]
    fn counts_undone_out_of_order_come_back() {
        // the recheck's case: Trash 3 messages, 2 unread; Mark read (-2), Tag Red, Mark unread
        // (+3), all failed and undone in the order they were made
        crate::mail::install_mailboxes("A", "test", vec![json!({"id": "trash", "role": "trash", "name": "Trash", "totalEmails": 3, "unreadEmails": 2})]);
        let read = vec![("trash".to_string(), 0, -2)];
        let unread = vec![("trash".to_string(), 0, 3)];
        crate::mail::adjust_counts(&read);
        assert_eq!(trash_unread(), (3, 0));
        crate::mail::adjust_counts(&unread);
        assert_eq!(trash_unread(), (3, 3));
        crate::ui::actions::undo_counts(&read);
        assert_eq!(trash_unread(), (3, 3), "shown clamped");
        crate::ui::actions::undo_counts(&unread);
        assert_eq!(trash_unread(), (3, 2), "back where it started");
    }

    #[test]
    fn a_full_folder_read_replaces_drifted_counts() {
        crate::mail::install_mailboxes("A", "test", vec![json!({"id": "trash", "role": "trash", "name": "Trash", "totalEmails": 3, "unreadEmails": 2})]);
        crate::mail::adjust_counts(&[("trash".to_string(), 0, -2)]);
        assert_eq!(trash_unread(), (3, 0));
        let c = crate::jmap::Client::fake("https://mail.example.test", "A", &[], |_| {
            Ok(vec![json!(["Mailbox/get", {"state": "s9", "list": [{"id": "trash", "role": "trash", "name": "Trash", "totalEmails": 3, "unreadEmails": 2}]}, "0"])])
        });
        // the stale reload reads every folder (no Mailbox/changes base)
        let load = crate::mail::fetch_mailboxes(&c, None).unwrap();
        assert!(crate::mail::mailboxes_loaded(&c, load).is_some());
        assert_eq!(trash_unread(), (3, 2));
    }

    #[test]
    fn a_failed_move_after_a_failed_tag_brings_the_row_back_untagged() {
        seed(&["m1", "m2"]);
        let one = vec!["m1".to_string()];
        let r0 = local(&one, "tag:red");
        let r1 = crate::mail::revert_for(&one, "archive");
        crate::mail::remove_local(&one);
        crate::mail::settle(&r0, false);
        assert!(crate::mail::settle(&r1, false));
        assert_eq!(kw("m1"), json!({"$seen": true}), "back without the optimistic tag");
    }
}
