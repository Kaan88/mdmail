//! The engine through its C table, offscreen: a page is served from memory, posts to the app,
//! keeps remote content out until it is allowed, cannot navigate away, and paints frames.
//!
//! One test function: Servo runs once per process.

use std::cell::RefCell;
use std::ffi::c_void;
use std::io::Read;
use std::net::TcpListener;
use std::time::{Duration, Instant};

use mdmail_servo::abi;

#[derive(Debug, Clone)]
struct Ev {
    view: u64,
    kind: u32,
    value: i64,
    text: String,
}

thread_local! {
    static EVENTS: RefCell<Vec<Ev>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "C" fn wake(_: *mut c_void) {}
unsafe extern "C" fn event(_: *mut c_void, view: u64, kind: u32, value: i64, text: *const u8, len: usize) {
    let text = if len == 0 { String::new() } else { String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(text, len) }).into_owned() };
    EVENTS.with(|e| e.borrow_mut().push(Ev { view, kind, value, text }));
}

fn api() -> &'static abi::Api {
    assert_eq!(mdmail_servo::mdmail_servo_abi(), abi::ABI_VERSION);
    let api = unsafe { &*mdmail_servo::mdmail_servo_api() };
    assert_eq!(api.version, abi::ABI_VERSION);
    api
}

/// Spins until `until` holds for the events so far, or the time runs out.
fn spin_until(api: &abi::Api, limit: Duration, until: impl Fn(&[Ev]) -> bool) -> bool {
    let start = Instant::now();
    loop {
        unsafe { (api.spin)() };
        if EVENTS.with(|e| until(&e.borrow())) {
            return true;
        }
        if start.elapsed() > limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn take() -> Vec<Ev> {
    EVENTS.with(|e| std::mem::take(&mut *e.borrow_mut()))
}

fn load(api: &abi::Api, view: u64, html: &str) -> u64 {
    unsafe { (api.load)(view, html.as_ptr(), html.len()) }
}

fn script(api: &abi::Api, view: u64, js: &str, token: u64) -> Option<String> {
    unsafe { (api.script)(view, js.as_ptr(), js.len(), token) };
    if token == 0 {
        return None;
    }
    let mut out = None;
    spin_until(api, Duration::from_secs(10), |e| e.iter().any(|e| e.kind == abi::EV_SCRIPT && e.value == token as i64));
    for e in take() {
        if e.kind == abi::EV_SCRIPT && e.value == token as i64 {
            out = Some(e.text);
        }
    }
    out
}

/// A local server that only counts who connects (remote content must not reach it).
struct Server {
    listener: TcpListener,
    port: u16,
}
impl Server {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        Server { listener, port }
    }
    fn hits(&self) -> usize {
        let mut n = 0;
        while let Ok((mut s, _)) = self.listener.accept() {
            let _ = s.set_read_timeout(Some(Duration::from_millis(200)));
            let mut buf = [0; 512];
            let _ = s.read(&mut buf);
            n += 1;
        }
        n
    }
}

#[test]
fn the_engine_shows_a_page_and_keeps_it_in() {
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        // Servo's software context needs it on Linux; CI sets it
        unsafe { std::env::set_var("XDG_RUNTIME_DIR", std::env::temp_dir()) };
    }
    let api = api();
    let host = abi::Host { ctx: std::ptr::null_mut(), wake, event };
    assert!(unsafe { (api.start)(&host) }, "servo starts");
    let view = unsafe { (api.view_new)(400, 300, 1.0) };
    assert_ne!(view, 0);

    let server = Server::new();
    let remote = format!("http://127.0.0.1:{}/pixel.png", server.port);
    let page = format!(
        "<!doctype html><html><head><meta charset=utf-8><style>html,body{{margin:0;background:#ff0000}}</style></head>\
<body><script>window.ipc.postMessage('hello '+typeof window.ipc+' 100%s')</script>\
<img id=r src=\"{remote}\"><img id=d src=\"data:image/gif;base64,R0lGODlhAQABAIAAAP///wAAACH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==\"></body></html>"
    );
    let serial = load(api, view, &page);
    assert_eq!(serial, 1);
    assert!(
        spin_until(api, Duration::from_secs(60), |e| [abi::EV_LOADED, abi::EV_FRAME, abi::EV_MESSAGE].iter().all(|k| e.iter().any(|e| e.kind == *k))),
        "the page loads, posts and paints: {:?}",
        EVENTS.with(|e| e.borrow().clone())
    );
    let events = take();
    let messages: Vec<&str> = events.iter().filter(|e| e.kind == abi::EV_MESSAGE).map(|e| e.text.as_str()).collect();
    assert_eq!(messages, ["hello object 100%s"], "the page's post reaches the app as it was written: {events:?}");
    assert!(events.iter().all(|e| e.view == view));
    assert!(events.iter().any(|e| e.kind == abi::EV_LOADED && e.value == 1));

    // the page is ours, served from memory; the data: picture shows, the remote one does not
    assert_eq!(script(api, view, "location.host", 7).as_deref(), Some("\"mdmail.invalid\""));
    assert_eq!(script(api, view, "[document.getElementById('d').naturalWidth, document.getElementById('r').naturalWidth]", 8).as_deref(), Some("[1,0]"));
    assert_eq!(server.hits(), 0, "remote content stays out while it is off");

    // the page cannot leave: the engine refuses and tells the app where it wanted to go
    script(api, view, "location.href='https://example.com/x?y=1'", 0);
    assert!(spin_until(api, Duration::from_secs(10), |e| e.iter().any(|e| e.kind == abi::EV_NAVIGATE)));
    let nav: Vec<String> = take().into_iter().filter(|e| e.kind == abi::EV_NAVIGATE).map(|e| e.text).collect();
    assert_eq!(nav, ["https://example.com/x?y=1"]);
    assert_eq!(script(api, view, "location.host", 9).as_deref(), Some("\"mdmail.invalid\""));

    // a frame: the page's red, as BGRA
    let mut frame = abi::Frame::EMPTY;
    assert!(unsafe { (api.frame)(view, &mut frame) });
    assert_eq!((frame.width, frame.height, frame.stride), (400, 300, 1600));
    let px = unsafe { std::slice::from_raw_parts(frame.pixels, (frame.stride * frame.height) as usize) };
    let at = |x: u32, y: u32| &px[(y * frame.stride + x * 4) as usize..][..4];
    assert_eq!(at(200, 250), [0, 0, 255, 255], "bottom of the page is its red background");

    // a new page with remote content allowed reaches the server
    unsafe { (api.set_remote)(view, true) };
    let serial = load(api, view, &page);
    assert_eq!(serial, 2);
    // (the page does not finish loading: the server never answers)
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut hits = 0;
    while hits == 0 && Instant::now() < deadline {
        unsafe { (api.spin)() };
        hits += server.hits();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(hits > 0, "remote content loads once it is allowed");

    // resize: the next frame has the new size
    unsafe { (api.resize)(view, 200, 100, 1.0) };
    assert!(spin_until(api, Duration::from_secs(10), |e| e.iter().any(|e| e.kind == abi::EV_FRAME)));
    take();
    assert!(unsafe { (api.frame)(view, &mut frame) });
    assert_eq!((frame.width, frame.height), (200, 100));

    unsafe { (api.view_drop)(view) };
    let mut frame = abi::Frame::EMPTY;
    assert!(!unsafe { (api.frame)(view, &mut frame) });

    // S04 regression: closing a view immediately after starting a remote load must not leak
    // requests through the global delegate (deny-by-default).
    let server2 = Server::new();
    let v2 = unsafe { (api.view_new)(200, 150, 1.0) };
    assert_ne!(v2, 0);
    let closing_page = format!(
        "<!doctype html><html><body><img src=\"http://127.0.0.1:{}/a.png\"><img src=\"http://127.0.0.1:{}/b.png\"></body></html>",
        server2.port, server2.port
    );
    let _ = load(api, v2, &closing_page);
    unsafe { (api.view_drop)(v2) };
    let settle = Instant::now() + Duration::from_millis(400);
    while Instant::now() < settle {
        unsafe { (api.spin)() };
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(server2.hits(), 0, "global delegate must refuse requests after view drop");
}
