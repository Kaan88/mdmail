//! Servo mail viewer: a window that shows mails the way mdmail's reader would hand them to Servo,
//! one at a time, to try Servo by hand (GAPS.md, Servo reader experiment).
//!
//!   servo-mail-viewer [folder]
//!
//! The folder (default: `mails` next to the exe) holds `.eml` files and `.html` message bodies.
//! An `.eml` is read like the reader reads a message: its HTML body (else its text as `<pre>`),
//! with inline `cid:` pictures turned into `data:` URIs. Each body is wrapped in the reader's page
//! (`page.rs`), light or dark.
//!
//! Keys: Left/Right previous/next mail, D dark or light, I remote pictures on or off (on by
//! default in this test build; the reader starts with them off), A the td-align centring fix on or off. Mouse wheel scrolls. The
//! title shows the mail, the mode and how long Servo took to load it.

#[path = "../page.rs"]
mod page;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use euclid::Scale;
use mail_parser::{MessageParser, MimeHeaders};
use servo::{
    DevicePoint, EventLoopWaker, InputEvent, LoadStatus, Modifiers, NavigationRequest, RenderingContext, Servo,
    ServoBuilder, WebResourceLoad, WebResourceResponse, WebView, WebViewBuilder, WebViewDelegate, WheelDelta, WheelEvent,
    WheelMode, WindowRenderingContext,
};
use url::Url;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::window::{Window, WindowId};

/// What the reader adds when it centres legacy `align=center` cells (Servo 0.9 does not centre a
/// table inside one; see the spike's findings).
const ALIGN_FIX: &str = "<style>td[align=\"center\" i],th[align=\"center\" i]{text-align:-webkit-center}</style>";

#[derive(Clone)]
struct Waker(EventLoopProxy<()>);
impl EventLoopWaker for Waker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> { Box::new(self.clone()) }
    fn wake(&self) { let _ = self.0.send_event(()); }
}

struct Mail { name: String, body: String }

/// The message body as the reader hands it over.
fn read_mail(path: &Path) -> Option<Mail> {
    let name = path.file_name()?.to_string_lossy().to_string();
    let bytes = std::fs::read(path).ok()?;
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if ext == "html" || ext == "htm" {
        return Some(Mail { name, body: String::from_utf8_lossy(&bytes).into_owned() });
    }
    let msg = MessageParser::default().parse(&bytes)?;
    let subject = msg.subject().map(str::to_string);
    let body = match msg.body_html(0) {
        Some(html) => {
            let mut html = html.into_owned();
            for part in &msg.parts {
                let (Some(cid), Some(ct)) = (part.content_id(), part.content_type()) else { continue };
                if !ct.ctype().eq_ignore_ascii_case("image") { continue; }
                let cid = cid.trim_matches(|c| c == '<' || c == '>');
                let mime = format!("image/{}", ct.subtype().unwrap_or("png"));
                use base64::Engine;
                let uri = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(part.contents()));
                for pre in ["cid:", "CID:", "Cid:"] { html = html.replace(&format!("{pre}{cid}"), &uri); }
            }
            html
        }
        None => {
            let text = msg.body_text(0).map(|t| t.into_owned()).unwrap_or_default();
            format!("<pre>{}</pre>", text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"))
        }
    };
    Some(Mail { name: subject.filter(|s| !s.is_empty()).map(|s| format!("{name}: {s}")).unwrap_or(name), body })
}

#[derive(Default)]
struct Delegate {
    remote: Cell<bool>,
    refused: Cell<u32>,
    loaded_at: Cell<Option<Instant>>,
    window: RefCell<Option<Rc<Window>>>,
}

impl WebViewDelegate for Delegate {
    fn notify_new_frame_ready(&self, _: WebView) {
        if let Some(w) = self.window.borrow().as_ref() { w.request_redraw(); }
    }
    fn notify_load_status_changed(&self, _: WebView, status: LoadStatus) {
        if status == LoadStatus::Complete && self.loaded_at.get().is_none() { self.loaded_at.set(Some(Instant::now())); }
    }
    // the reader never navigates: only our own file pages load in the main frame
    fn request_navigation(&self, _: WebView, request: NavigationRequest) {
        if request.url.scheme() == "file" { request.allow() } else { request.deny() }
    }
    // remote content is refused here, not by the page's CSP alone (Servo prefetches past it)
    fn load_web_resource(&self, _: WebView, load: WebResourceLoad) {
        let url = load.request().url.clone().into_url();
        if matches!(url.scheme(), "http" | "https") && !self.remote.get() {
            self.refused.set(self.refused.get() + 1);
            load.intercept(WebResourceResponse::new(url).status_code(http::StatusCode::FORBIDDEN)).finish();
        }
    }
}

struct State {
    window: Rc<Window>,
    servo: Servo,
    ctx: Rc<WindowRenderingContext>,
    webview: WebView,
    delegate: Rc<Delegate>,
    mails: Vec<Mail>,
    at: usize,
    dark: bool,
    align_fix: bool,
    cursor: (f64, f64),
    started: Instant,
    pages: PathBuf,
}

impl State {
    fn show(&mut self) {
        let mail = &self.mails[self.at];
        let body = if self.align_fix { format!("{ALIGN_FIX}{}", mail.body) } else { mail.body.clone() };
        let (doc, _) = page::page_with(&body, self.dark, self.delegate.remote.get());
        let file = self.pages.join(format!("page-{}.html", self.at));
        let _ = std::fs::write(&file, doc);
        self.delegate.loaded_at.set(None);
        self.delegate.refused.set(0);
        self.started = Instant::now();
        if let Ok(url) = Url::from_file_path(&file) { self.webview.load(url); }
        self.title();
    }

    fn title(&self) {
        let mail = &self.mails[self.at];
        let took = self.delegate.loaded_at.get().map(|t| format!("{} ms", (t - self.started).as_millis())).unwrap_or_else(|| "loading".into());
        let blocked = if self.delegate.remote.get() { "remote on".to_string() } else { format!("remote off, {} blocked", self.delegate.refused.get()) };
        self.window.set_title(&format!(
            "{}/{}  {}  [{}, {}, align fix {}]  {}   (Left/Right, D, I, A)",
            self.at + 1, self.mails.len(), mail.name, if self.dark { "dark" } else { "light" }, blocked,
            if self.align_fix { "on" } else { "off" }, took
        ));
    }
}

enum App { Start { proxy: EventLoopProxy<()>, mails: Option<Vec<Mail>>, folder: PathBuf }, Running(Box<State>) }

impl ApplicationHandler<()> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        let App::Start { proxy, mails, folder } = self else { return };
        let mails = mails.take().unwrap_or_default();
        let attrs = Window::default_attributes().with_title("Servo mail viewer").with_inner_size(winit::dpi::LogicalSize::new(900.0, 1000.0));
        let window = Rc::new(el.create_window(attrs).expect("window"));
        let ctx = Rc::new(
            WindowRenderingContext::new(el.display_handle().expect("display"), window.window_handle().expect("window handle"), window.inner_size())
                .expect("Servo could not make a rendering context for the window"),
        );
        let _ = ctx.make_current();
        let servo = ServoBuilder::default().event_loop_waker(Box::new(Waker(proxy.clone()))).build();
        let delegate = Rc::new(Delegate::default());
        delegate.remote.set(true);
        *delegate.window.borrow_mut() = Some(window.clone());
        let pages = std::env::temp_dir().join(format!("servo-mail-viewer-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&pages);
        let webview = WebViewBuilder::new(&servo, ctx.clone())
            .hidpi_scale_factor(Scale::new(window.scale_factor() as f32))
            .delegate(delegate.clone())
            .build();
        let mails = if mails.is_empty() {
            vec![Mail { name: "no mails".into(), body: format!("<p>No .eml or .html files in <b>{}</b>. Put some there, or start the viewer with a folder: <code>servo-mail-viewer.exe C:\\path\\to\\mails</code></p>", folder.display()) }]
        } else { mails };
        let mut state = State { window, servo, ctx, webview, delegate, mails, at: 0, dark: false, align_fix: true, cursor: (0.0, 0.0), started: Instant::now(), pages };
        state.show();
        *self = App::Running(Box::new(state));
    }

    fn user_event(&mut self, _: &ActiveEventLoop, _: ()) {
        if let App::Running(s) = self { s.servo.spin_event_loop(); s.title(); }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let App::Running(s) = self else { return };
        s.servo.spin_event_loop();
        match event {
            WindowEvent::CloseRequested => {
                let _ = std::fs::remove_dir_all(&s.pages);
                el.exit();
            }
            WindowEvent::RedrawRequested => {
                s.webview.paint();
                s.ctx.present();
            }
            WindowEvent::Resized(size) => s.webview.resize(size),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => s.webview.set_hidpi_scale_factor(Scale::new(scale_factor as f32)),
            WindowEvent::CursorMoved { position, .. } => s.cursor = (position.x, position.y),
            WindowEvent::MouseWheel { delta, .. } => {
                let (x, y, mode) = match delta {
                    MouseScrollDelta::LineDelta(dx, dy) => ((dx * 76.0) as f64, (dy * 76.0) as f64, WheelMode::DeltaLine),
                    MouseScrollDelta::PixelDelta(d) => (d.x, d.y, WheelMode::DeltaPixel),
                };
                let point = DevicePoint::new(s.cursor.0 as f32, s.cursor.1 as f32);
                s.webview.notify_input_event(InputEvent::Wheel(WheelEvent::new(WheelDelta { x, y, z: 0.0, mode }, point.into(), Modifiers::default())));
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let n = s.mails.len();
                match event.logical_key.as_ref() {
                    Key::Named(NamedKey::ArrowRight) => { s.at = (s.at + 1) % n; s.show(); }
                    Key::Named(NamedKey::ArrowLeft) => { s.at = (s.at + n - 1) % n; s.show(); }
                    Key::Character(c) if c.eq_ignore_ascii_case("d") => { s.dark = !s.dark; s.show(); }
                    Key::Character(c) if c.eq_ignore_ascii_case("i") => { s.delegate.remote.set(!s.delegate.remote.get()); s.show(); }
                    Key::Character(c) if c.eq_ignore_ascii_case("a") => { s.align_fix = !s.align_fix; s.show(); }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn main() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let folder = std::env::args_os().nth(1).map(PathBuf::from).unwrap_or_else(|| {
        std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.join("mails"))).unwrap_or_else(|| PathBuf::from("mails"))
    });
    let mut files: Vec<PathBuf> = std::fs::read_dir(&folder).map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).collect()).unwrap_or_default();
    files.retain(|p| p.extension().is_some_and(|x| ["eml", "html", "htm"].iter().any(|e| x.eq_ignore_ascii_case(e))));
    files.sort();
    let mails: Vec<Mail> = files.iter().filter_map(|p| read_mail(p)).collect();

    let event_loop = EventLoop::<()>::with_user_event().build().expect("event loop");
    let proxy = event_loop.create_proxy();
    let mut app = App::Start { proxy, mails: Some(mails), folder };
    event_loop.run_app(&mut app).expect("run");
}
