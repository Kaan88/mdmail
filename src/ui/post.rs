//! The worker -> UI path. Windows posts a wake to the main window, which reads the next
//! message from the outbox. Other hosts use their event-loop proxy to deliver messages.
//! Sign-in and restore, the push stream, the folder and list loads and automation post here.
//!
//! What is posted before the window exists (a worker started early, an automation line that
//! arrives while the window is being made) waits in a bounded queue and goes out, in order,
//! when the window attaches. After the window is gone nothing is queued: the message
//! is dropped and `post` answers false, so a worker can stop.
use std::collections::VecDeque;

/// How many messages wait for the window at most; past that the oldest go.
pub const QUEUE_MAX: usize = 256;

enum Sink<M> {
    Proxy(Box<dyn Fn(M) -> bool + Send>),
    #[cfg(windows)]
    Window(Box<dyn Fn() -> bool + Send>),
}

/// Holds messages until the window attaches. A Windows window also reads messages from this queue.
pub struct Outbox<M> {
    sink: Option<Sink<M>>,
    queue: VecDeque<M>,
    closed: bool,
    /// Messages dropped from a full queue (for a diagnostic).
    pub dropped: usize,
}

impl<M> Outbox<M> {
    pub const fn new() -> Outbox<M> {
        Outbox { sink: None, queue: VecDeque::new(), closed: false, dropped: 0 }
    }

    /// Sends `m` to the window, or queues it until there is one. False: the window is gone (or
    /// its loop refused the message) and it was dropped.
    pub fn post(&mut self, m: M) -> bool {
        if self.closed { return false; }
        match &self.sink {
            Some(Sink::Proxy(send)) => {
                if send(m) { return true; }
                self.close();
                return false;
            }
            #[cfg(windows)]
            Some(Sink::Window(wake)) => {
                // One wake is outstanding for a nonempty queue. Hold the outbox lock across
                // posting and enqueueing so the UI cannot read before the message is stored.
                if self.queue.is_empty() && !wake() {
                    self.close();
                    return false;
                }
                self.queue.push_back(m);
                return true;
            }
            None => {}
        }
        if self.queue.len() >= QUEUE_MAX {
            self.queue.pop_front();
            self.dropped += 1;
        }
        self.queue.push_back(m);
        true
    }

    /// The window is up: what waited goes out in the order it came, then everything goes
    /// straight through `sink`.
    pub fn attach(&mut self, sink: impl Fn(M) -> bool + Send + 'static) {
        if self.closed { return; }
        for m in self.queue.drain(..) {
            if !sink(m) { self.closed = true; return; }
        }
        self.sink = Some(Sink::Proxy(Box::new(sink)));
    }

    #[cfg(windows)]
    fn attach_window(&mut self, wake: impl Fn() -> bool + Send + 'static) {
        if self.closed { return; }
        if !self.queue.is_empty() && !wake() {
            self.close();
            return;
        }
        self.sink = Some(Sink::Window(Box::new(wake)));
    }

    #[cfg(windows)]
    fn receive(&mut self) -> Option<M> {
        let Some(Sink::Window(wake)) = &self.sink else { return None };
        let message = self.queue.pop_front();
        // Let the host dispatch one message at a time so it can honor Cx::exit between them.
        if !self.queue.is_empty() && !wake() { self.close(); }
        message
    }

    /// The window is gone: drop what waits and refuse what comes.
    pub fn close(&mut self) {
        self.closed = true;
        self.sink = None;
        self.queue.clear();
    }

    pub fn waiting(&self) -> usize { self.queue.len() }
}

impl<M> Default for Outbox<M> {
    fn default() -> Outbox<M> { Outbox::new() }
}

static OUTBOX: std::sync::Mutex<Outbox<super::Msg>> = std::sync::Mutex::new(Outbox::new());

fn outbox() -> std::sync::MutexGuard<'static, Outbox<super::Msg>> {
    OUTBOX.lock().unwrap_or_else(|e| e.into_inner())
}

/// Hands the UI thread a message (any thread). False when the window is gone.
pub fn post(m: super::Msg) -> bool { outbox().post(m) }

/// Runs `f` on the UI thread with the shell and the window's context: the hop a worker makes
/// before touching view state (`unified::Notify`, `trustbook::Finished`, a load that landed).
pub fn hop(f: impl FnOnce(&mut super::window::Shell, &mut mdshared_ui::host::Cx<'_, super::Msg>) + Send + 'static) -> bool {
    post(super::Msg::Run(Box::new(f)))
}

/// The window's proxy (UI thread, at start).
pub(super) fn attach(proxy: mdshared_ui::host::Proxy<super::Msg>) {
    outbox().attach(move |m| proxy.send(m));
}

#[cfg(windows)]
pub(super) fn attach_window(wake: impl Fn() -> bool + Send + 'static) {
    outbox().attach_window(wake);
}

#[cfg(windows)]
pub(super) fn receive() -> Option<super::Msg> { outbox().receive() }

/// The window closed (UI thread, at exit).
pub(super) fn close() { outbox().close(); }

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn sink() -> (Arc<Mutex<Vec<u32>>>, impl Fn(u32) -> bool + Send + 'static) {
        let got = Arc::new(Mutex::new(Vec::new()));
        let g = got.clone();
        (got, move |m| { g.lock().unwrap().push(m); true })
    }

    #[test]
    fn messages_before_the_window_wait_and_go_out_in_order() {
        let mut o = Outbox::new();
        assert!(o.post(1) && o.post(2));
        assert_eq!(o.waiting(), 2);
        let (got, s) = sink();
        o.attach(s);
        assert!(o.post(3));
        assert_eq!(*got.lock().unwrap(), vec![1, 2, 3]);
        assert_eq!(o.waiting(), 0);
    }

    #[test]
    fn a_full_queue_drops_the_oldest() {
        let mut o = Outbox::new();
        for i in 0..(QUEUE_MAX as u32 + 3) { o.post(i); }
        assert_eq!(o.waiting(), QUEUE_MAX);
        assert_eq!(o.dropped, 3);
        let (got, s) = sink();
        o.attach(s);
        assert_eq!(got.lock().unwrap().first(), Some(&3));
    }

    #[test]
    fn after_the_window_is_gone_nothing_is_queued() {
        let mut o = Outbox::new();
        o.post(1);
        o.close();
        assert!(!o.post(2), "a worker learns the window is gone");
        assert_eq!(o.waiting(), 0);
        let (got, s) = sink();
        o.attach(s);
        assert!(got.lock().unwrap().is_empty());
    }

    #[test]
    fn a_loop_that_refuses_closes_the_outbox() {
        let mut o: Outbox<u32> = Outbox::new();
        o.attach(|_| false);
        assert!(!o.post(1));
        assert!(!o.post(2));
    }
}
