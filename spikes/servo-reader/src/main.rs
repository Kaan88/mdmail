//! Servo reader spike: render mail bodies offscreen with Servo, the way the reader would hand
//! them to a renderer, and write each one to a PNG with its timings and the process's memory.
//!
//!   servo-reader-spike <corpus dir> <out dir> [--width 800] [--max-height 6000] [--dark]
//!
//! Every `*.html` in the corpus dir is one message body (what `htmlBody` holds after the reader
//! inlined its cid: pictures as data: URIs). Each is wrapped in the reader's document
//! (`page.rs`), loaded from a file:// URL into one WebView on a `SoftwareRenderingContext`, laid
//! out at the reader's width, resized to the page's height and captured with `take_screenshot`
//! (which waits for load, fonts, pictures and a finished frame). Any http(s) request is refused
//! in `load_web_resource`, as the reader blocks remote content by default. One line per message
//! goes to stdout as tab-separated values; a summary follows.

mod page;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use dpi::PhysicalSize;
use servo::{
    ConsoleLogLevel, EventLoopWaker, JSValue, LoadStatus, Preferences, RenderingContext, ServoBuilder,
    SoftwareRenderingContext, WebResourceLoad, WebResourceResponse, WebView, WebViewBuilder, WebViewDelegate,
};
use url::Url;

#[derive(Clone)]
struct Waker;
impl EventLoopWaker for Waker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> { Box::new(self.clone()) }
    fn wake(&self) {}
}

#[derive(Default)]
struct Delegate {
    complete: Cell<bool>,
    crashed: RefCell<Option<String>>,
    refused: Cell<u32>,
    console: RefCell<Vec<String>>,
}

impl WebViewDelegate for Delegate {
    fn notify_new_frame_ready(&self, webview: WebView) { webview.paint(); }
    fn notify_load_status_changed(&self, _: WebView, status: LoadStatus) {
        if matches!(status, LoadStatus::Complete | LoadStatus::Stopped) { self.complete.set(true); }
    }
    fn notify_crashed(&self, _: WebView, reason: String, _: Option<String>) { *self.crashed.borrow_mut() = Some(reason); }
    fn show_console_message(&self, _: WebView, level: ConsoleLogLevel, message: String) {
        if matches!(level, ConsoleLogLevel::Warn | ConsoleLogLevel::Error) { self.console.borrow_mut().push(message); }
    }
    fn load_web_resource(&self, _: WebView, load: WebResourceLoad) {
        let url = load.request().url.clone().into_url();
        // SPIKE_PASS_LOCAL=1 lets loopback requests through, to check that the page's CSP
        // (img-src data:) blocks them on its own: Servo asks the embedder even about a request
        // its CSP check already turned into a network error
        if std::env::var_os("SPIKE_PASS_LOCAL").is_some() && url.host_str() == Some("127.0.0.1") { return; }
        // SPIKE_IMAGES=1: remote content allowed, as with the reader's "Show images"
        if std::env::var_os("SPIKE_IMAGES").is_some() { return; }
        if matches!(url.scheme(), "http" | "https") {
            self.refused.set(self.refused.get() + 1);
            if std::env::var_os("SPIKE_LOG_REFUSED").is_some() { eprintln!("refused {:?} {url}", load.request().destination); }
            load.intercept(WebResourceResponse::new(url).status_code(http::StatusCode::FORBIDDEN)).finish();
        }
    }
}

/// (resident now, peak resident) in MiB, from /proc/self/status.
fn rss() -> (f64, f64) {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let kb = |k: &str| s.lines().find(|l| l.starts_with(k)).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0) / 1024.0;
    (kb("VmRSS:"), kb("VmHWM:"))
}

fn main() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let args: Vec<String> = std::env::args().collect();
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).and_then(|v| v.parse::<u32>().ok());
    let width = flag("--width").unwrap_or(800);
    let max_h = flag("--max-height").unwrap_or(6000);
    let dark = args.iter().any(|a| a == "--dark");
    // --repeat N: run the corpus N times in one process (does memory settle?)
    let repeat = flag("--repeat").unwrap_or(1);
    // --fresh: a new WebView for every message, the old one dropped (else one WebView navigates)
    let fresh = args.iter().any(|a| a == "--fresh");
    // --viewport: capture the 800x600 viewport only, as a reader pane shows it (no full-height grow)
    let viewport = args.iter().any(|a| a == "--viewport");
    let corpus = PathBuf::from(args.get(1).expect("corpus dir"));
    let out = PathBuf::from(args.get(2).expect("out dir"));
    std::fs::create_dir_all(&out).unwrap();
    let pages = out.join("pages");
    std::fs::create_dir_all(&pages).unwrap();

    let mut mails: Vec<PathBuf> = std::fs::read_dir(&corpus).unwrap().filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "html")).collect();
    mails.sort();

    let (rss0, _) = rss();
    let t0 = Instant::now();
    let ctx = Rc::new(SoftwareRenderingContext::new(PhysicalSize { width, height: 600 }).expect("software rendering context"));
    ctx.make_current().expect("make current");
    let mut prefs = Preferences::default();
    prefs.network_http_proxy_uri = String::new();
    prefs.network_https_proxy_uri = String::new();
    let servo = ServoBuilder::default().preferences(prefs).event_loop_waker(Box::new(Waker)).build();
    let init = t0.elapsed();
    let (rss_init, _) = rss();
    eprintln!("servo up in {:.0} ms, rss {:.0} -> {:.0} MiB", init.as_secs_f64() * 1e3, rss0, rss_init);

    let delegate = Rc::new(Delegate::default());
    let spin = |until: &dyn Fn() -> bool, limit: Duration| -> bool {
        let start = Instant::now();
        while !until() {
            if start.elapsed() > limit { return false; }
            servo.spin_event_loop();
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    };

    let mut webview: Option<WebView> = None;
    println!("mail\tmode\tbytes\tload_ms\tshot_ms\ttotal_ms\theight\tdark_ran\trefused\trss_mib\tpeak_mib\tnote");
    let mut totals = Vec::new();
    for (round, mail) in (0..repeat).flat_map(|r| mails.iter().map(move |m| (r, m))) {
        if fresh { webview = None; }
        let name = mail.file_stem().unwrap().to_string_lossy().to_string();
        let body = std::fs::read_to_string(mail).unwrap_or_else(|_| String::from_utf8_lossy(&std::fs::read(mail).unwrap()).into_owned());
        // SPIKE_RAW=1: the body as the whole document, no reader page around it (a control run)
        let (doc, mode) = if std::env::var_os("SPIKE_RAW").is_some() { (body.clone(), page::Mode::Light) } else { page::page_with(&body, dark, std::env::var_os("SPIKE_IMAGES").is_some()) };
        let mode_s = match mode { page::Mode::Light => "light", page::Mode::Themed => "themed", page::Mode::Recolor => "recolor" };
        let file = pages.join(format!("{name}.{}.html", if dark { "dark" } else { "light" }));
        std::fs::write(&file, &doc).unwrap();
        let url = Url::from_file_path(std::fs::canonicalize(&file).unwrap()).unwrap();

        delegate.complete.set(false);
        delegate.refused.set(0);
        delegate.console.borrow_mut().clear();
        *delegate.crashed.borrow_mut() = None;
        let start = Instant::now();
        match &webview {
            None => {
                webview = Some(WebViewBuilder::new(&servo, ctx.clone()).url(url).delegate(delegate.clone()).build());
            }
            Some(w) => {
                w.resize(PhysicalSize { width, height: 600 });
                w.load(url);
            }
        }
        let w = webview.as_ref().unwrap();
        let loaded = spin(&|| delegate.complete.get() || delegate.crashed.borrow().is_some(), Duration::from_secs(30));
        let load = start.elapsed();
        let mut note = String::new();
        if let Some(c) = delegate.crashed.borrow().as_ref() { note = format!("crashed: {c}"); }
        if !loaded { note = "load timed out".into(); }

        // the dark pass runs at DOMContentLoaded; give it the frames it needs, then read back
        let measured: Rc<RefCell<Option<String>>> = Rc::default();
        {
            let m = measured.clone();
            w.evaluate_javascript(
                "JSON.stringify([Math.max(document.documentElement.scrollHeight, document.body ? document.body.scrollHeight : 0), document.documentElement.className, Array.from(document.images).filter(i => i.complete && i.naturalWidth > 0).length, document.images.length])",
                move |r| *m.borrow_mut() = Some(match r { Ok(JSValue::String(s)) => s, Ok(v) => format!("{v:?}"), Err(e) => format!("error {e:?}") }),
            );
        }
        spin(&|| measured.borrow().is_some(), Duration::from_secs(10));
        let measured = measured.borrow().clone().unwrap_or_default();
        let (height, class, imgs_ok, imgs) = serde_json::from_str::<(f64, String, u32, u32)>(&measured).map(|(h, c, a, b)| (h as u32, c, a, b)).unwrap_or((600, format!("?{measured}"), 0, 0));
        if imgs > 0 { note.push_str(&format!(" pictures {imgs_ok}/{imgs} shown")); }
        let dark_ran = match mode { page::Mode::Recolor => if class.contains("mdmail-dark-pending") { "no" } else { "yes" }, _ => "-" };
        let h = if viewport { 600 } else { height.clamp(1, max_h) };

        let shot_start = Instant::now();
        w.resize(PhysicalSize { width, height: h });
        let image: Rc<RefCell<Option<Result<servo::RgbaImage, String>>>> = Rc::default();
        {
            let img = image.clone();
            w.take_screenshot(None, move |r| *img.borrow_mut() = Some(r.map_err(|e| format!("{e:?}"))));
        }
        let shot_ok = spin(&|| image.borrow().is_some(), Duration::from_secs(30));
        let shot = shot_start.elapsed();
        let total = start.elapsed();
        match image.borrow_mut().take() {
            Some(Ok(img)) => { img.save(out.join(format!("{name}.{}.png", if dark { "dark" } else { "light" }))).unwrap(); }
            Some(Err(e)) => note.push_str(&format!(" screenshot: {e}")),
            None => if !shot_ok { note.push_str(" screenshot timed out") },
        }
        let console = delegate.console.borrow();
        if !console.is_empty() { note.push_str(&format!(" console({}): {}", console.len(), console[0].chars().take(120).collect::<String>())); }
        let (now, peak) = rss();
        let name = if repeat > 1 { format!("{round}:{name}") } else { name };
        println!("{name}\t{mode_s}\t{}\t{:.0}\t{:.0}\t{:.0}\t{height}\t{dark_ran}\t{}\t{now:.0}\t{peak:.0}\t{}",
            body.len(), load.as_secs_f64() * 1e3, shot.as_secs_f64() * 1e3, total.as_secs_f64() * 1e3, delegate.refused.get(), note.trim());
        totals.push(total.as_secs_f64() * 1e3);
    }
    let (now, peak) = rss();
    let mut sorted = totals.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
    let first = totals.first().copied().unwrap_or(0.0);
    eprintln!("{} mails; init {:.0} ms; first {:.0} ms; median {:.0} ms; max {:.0} ms; rss now {:.0} MiB, peak {:.0} MiB",
        totals.len(), init.as_secs_f64() * 1e3, first, median, sorted.last().copied().unwrap_or(0.0), now, peak);
    drop(webview);
}
