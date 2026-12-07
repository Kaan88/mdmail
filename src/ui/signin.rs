//! The sign-in screen (the mockups' shell-sign-in; the old app's form): email, the server (found
//! from the email's domain when left empty),
//! password with a show button, an optional code from an authenticator app, "Remember me",
//! Sign in, and single sign-on in the browser. The model here holds the fields and decides what
//! a press asks for (`Attempt`); the window runs the attempt on a worker through the real
//! transport (`app::sign_in_form` / `app::sign_in_sso`), or the demo's made-up one, and hands
//! the answer back with `landed`. Discovery is a separate worker that only receives the domain.
//!
//! Not built: "Sign in with an access token" (mdmail has no token sign-in; the mockup's link
//! waits for one). Single sign-on is built, so its building icon is drawn.
// ime: Email and Server are reported by `Shell::sync_ime`; the password and the code never are
use super::icons;
use super::metrics::Metrics;
use mdshared_ui::controls::checkbox::{self, State};
use mdshared_ui::controls::field::FramedField;
use mdshared_ui::controls::ChoiceLook;
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::textfield::FieldInput;
use mdshared_ui::theme::Palette;
use std::sync::{Arc, atomic::{AtomicBool, AtomicU64, Ordering}};

/// The form's fields, in Tab order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field { Email, Server, Password, Code }

impl Field {
    pub const ALL: [Field; 4] = [Field::Email, Field::Server, Field::Password, Field::Code];
}

/// The other things on the form that take a press or the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part { Field(Field), ShowPassword, Remember, SignIn, Sso, CodeLink, Cancel, Retry, Manage }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method { Password, Sso }

#[derive(Default)]
enum Discovery {
    #[default]
    Idle,
    Looking(u64, Arc<AtomicBool>),
    Missing,
    Found { present_at: Option<u64>, review: bool, acknowledged: bool },
}

/// What a press of Sign in (or single sign-on) asks the transport for.
#[derive(Clone, PartialEq, Eq)]
pub enum Attempt {
    Form { server: String, user: String, pass: String, totp: String, remember: bool },
    Sso { server: String, user: String, remember: bool },
}

// the password and the code are not printed
impl std::fmt::Debug for Attempt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Attempt::Form { server, user, remember, .. } => f.debug_struct("Form")
                .field("server", server).field("user", user).field("pass", &"<hidden>").field("totp", &"<hidden>")
                .field("remember", remember).finish(),
            Attempt::Sso { server, user, remember } => f.debug_struct("Sso").field("server", server).field("user", user).field("remember", remember).finish(),
        }
    }
}

use crate::restore::{address_domain, check_server as check_secure, valid_username};

pub struct SignIn {
    pub fields: [(FramedField, FieldInput); 4],
    pub show_password: bool,
    pub show_code: bool,
    pub remember: bool,
    pub busy: bool,
    /// The number of the attempt that is running (or ran last): an answer lands only for it.
    pub attempt: u64,
    /// The busy attempt is single sign-on in the browser (Cancel is offered).
    pub sso_busy: bool,
    discovery: Discovery,
    waiting_for_server: Option<Method>,
    /// The saved sign-in could not be tried for lack of a network: "Try again" is offered.
    pub retry: bool,
    /// There are local saved sign-ins the user can manage without a connection.
    pub manage_accounts: bool,
    pub repair_login: Option<String>,
    /// The line under the title: what went wrong, or "Continue in your browser…".
    pub status: String,
    pub error: bool,
    /// Where the parts were drawn last (hits), whole, at the offset `drawn`: what shows of them
    /// now is `placed`, so a wheel turn moves the hits before the next draw.
    parts: Vec<(Part, Rect)>,
    drawn: f32,
    /// How far the card's content is scrolled (a window too short for it), the furthest it
    /// goes, and the part of the window it shows in.
    scroll: f32,
    max_scroll: f32,
    view: Rect,
    /// The focus the scroll last made room for, and the status line last drawn: the card
    /// follows the focus when it moves, and shows a failure at its top when one comes.
    revealed: Option<Part>,
    seen: (String, bool),
    /// Where the focused part stood in the content at the last draw: when something above it
    /// grows or shrinks (the server found, a longer message), the card moves with it, so the
    /// part stays where the eye left it.
    anchor: Option<(Part, f32)>,
    /// The card's place (left edge, content top) and what its scrolling stands on (card height,
    /// scrolling, shed, text size) at the last draw.
    placed_at: (f32, f32),
    shape: (f32, bool, bool, f32),
    /// The card moved on the screen since the window last asked (the input method's caret).
    moved: bool,
    /// The card as drawn last (for the tests: every part lies inside it).
    card: Rect,
}

impl Default for SignIn {
    fn default() -> SignIn { SignIn::new("", "") }
}

impl Drop for SignIn {
    fn drop(&mut self) { self.cancel_discovery(); }
}

impl SignIn {
    /// A form with the last server and user filled in (`login.txt`, as the old form had).
    pub fn new(server: &str, user: &str) -> SignIn {
        // Hidden passwords clear undo, while explicitly revealed text supports undo.
        let mk = |ph: &str, timer: &'static str| (FramedField::new().with_undo().with_placeholder(ph), crate::ui::textin::input(timer));
        let mut fields = [mk("you@example.com", "mdmail.field.signin-email"), mk("mail.example.com", "mdmail.field.signin-server"), mk("Password", "mdmail.field.signin-password"), mk("6-digit code", "mdmail.field.signin-code")];
        fields[0].0.field_mut().set_text(user);
        fields[1].0.field_mut().set_text(server);
        fields[2].0.field_mut().set_secret(true);
        SignIn { fields, show_password: false, show_code: false, remember: true, busy: false, attempt: 0, sso_busy: false, discovery: Discovery::Idle, waiting_for_server: None, retry: false, manage_accounts: false, repair_login: None, status: String::new(), error: false, parts: Vec::new(), drawn: 0.0, scroll: 0.0, max_scroll: 0.0, view: Rect::default(), revealed: None, seen: (String::new(), false), anchor: None, placed_at: (0.0, 0.0), shape: (0.0, false, false, 1.0), moved: false, card: Rect::default() }
    }

    pub fn text(&self, f: Field) -> &str { self.fields[f as usize].0.text() }

    pub fn set_text(&mut self, f: Field, t: &str) { self.fields[f as usize].0.field_mut().set_text(t); }

    /// The fields shown (the code only after "I have a code from my authenticator app").
    pub fn shown(&self) -> Vec<Field> {
        Field::ALL.into_iter().filter(|f| *f != Field::Code || self.show_code).collect()
    }

    pub fn toggle_password(&mut self) {
        self.show_password = !self.show_password;
        self.fields[Field::Password as usize].0.field_mut().set_secret(!self.show_password);
    }

    fn fail(&mut self, msg: &str) -> Result<Option<Attempt>, String> {
        self.status = msg.into();
        self.error = true;
        Err(msg.into())
    }

    /// A submission can authenticate immediately, wait for discovery and display, or fail validation.
    pub fn submit(&mut self, method: Method) -> Result<Option<Attempt>, String> {
        if self.busy { return Err("A sign-in is already running.".into()); }
        let user = self.text(Field::Email).trim().to_string();
        if (method == Method::Password || !user.is_empty()) && !valid_username(&user) {
            return self.fail("Enter your email address or username.");
        }
        let server = self.text(Field::Server).trim().to_string();
        if server.is_empty() {
            let Some(domain) = discovery_domain(&user) else {
                return self.fail("Enter your mail server or use a full email address to find it.");
            };
            if matches!(self.discovery, Discovery::Missing) { return self.fail(&no_server(domain)); }
        } else if let Err(e) = check_secure(&server) { return self.fail(&e); }
        if method == Method::Password && self.text(Field::Password).is_empty() {
            return self.fail("Enter your password.");
        }
        if let Discovery::Found { present_at, review: true, acknowledged } = &mut self.discovery {
            if present_at.is_some() || !*acknowledged {
                *acknowledged = true;
                self.error = false;
                self.status.clear();
                return Ok(None);
            }
        }
        self.busy = true;
        self.error = false;
        if server.is_empty() || matches!(self.discovery, Discovery::Found { present_at: Some(_), .. }) {
            self.waiting_for_server = Some(method);
            self.status.clear();
            return Ok(None);
        }
        self.attempt += 1;
        self.sso_busy = method == Method::Sso;
        let remember = self.remember;
        let attempt = if self.sso_busy {
            self.status = "Continue in your browser…".into();
            Attempt::Sso { server, user, remember }
        } else {
            self.status = "Signing in…".into();
            let pass = self.text(Field::Password).to_string();
            let totp = if self.show_code { self.text(Field::Code).trim().into() } else { String::new() };
            Attempt::Form { server, user, pass, totp, remember }
        };
        Ok(Some(attempt))
    }

    /// The attempt's answer. A failure shows its message and keeps what was typed, but a code
    /// from an authenticator app is single-use and is emptied.
    pub fn landed(&mut self, res: Result<(), String>) {
        self.busy = false;
        self.sso_busy = false;
        if res.is_ok() { self.retry = false; }
        match res {
            Ok(()) => { self.status.clear(); self.error = false; self.set_text(Field::Password, ""); }
            Err(e) => { self.status = e; self.error = true; }
        }
        self.set_text(Field::Code, "");
    }

    /// Cancel pressed while single sign-on waits in the browser.
    pub fn cancel(&mut self) {
        if self.sso_busy {
            // the cancelled attempt's answer, whenever it comes, is nobody's
            self.attempt += 1;
            self.landed(Err("Sign-in cancelled.".into()));
        }
    }

    /// The answer of attempt `id`: shown (true) only while it is the current attempt, so a late
    /// answer of a cancelled one can neither show nor leave a newer attempt waiting.
    pub fn landed_for(&mut self, id: u64, res: Result<(), String>) -> bool {
        if id != self.attempt { return false; }
        self.landed(res);
        true
    }

    fn domain(&self) -> Option<&str> { discovery_domain(self.text(Field::Email).trim()) }

    /// A lookup can start only on an email with a blank Server field.
    pub fn start_discovery(&mut self) -> Option<(u64, String, Arc<AtomicBool>)> {
        if !matches!(self.discovery, Discovery::Idle) || !self.text(Field::Server).trim().is_empty() { return None; }
        let domain = self.domain()?.to_ascii_lowercase();
        // Distinguish callbacks even when the entire form has been replaced.
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let cancelled = Arc::new(AtomicBool::new(false));
        self.discovery = Discovery::Looking(id, cancelled.clone());
        Some((id, domain, cancelled))
    }

    pub fn discovery_landed(&mut self, id: u64, host: Option<(&str, crate::jmap::ProbeEvidence)>, present_at: u64) -> bool {
        if !matches!(self.discovery, Discovery::Looking(current, _) if current == id)
            || !self.text(Field::Server).trim().is_empty() { return false; }
        if let Some((host, evidence)) = host {
            let review = crate::jmap_discovery::requires_confirmation(self.domain().unwrap_or_default(), host, evidence);
            let acknowledged = review && self.waiting_for_server.take().is_some();
            if acknowledged { self.busy = false; }
            self.set_text(Field::Server, host);
            self.discovery = Discovery::Found { present_at: Some(present_at), review, acknowledged };
        } else {
            self.discovery = Discovery::Missing;
            if self.waiting_for_server.take().is_some() {
                self.busy = false;
                let message = no_server(self.domain().unwrap_or_default());
                let _ = self.fail(&message);
            }
        }
        true
    }

    /// Only resume authentication once the frame containing the discovered server was presented.
    pub fn server_presented(&mut self, frame: u64) -> Option<Method> {
        if let Discovery::Found { present_at, .. } = &mut self.discovery {
            if present_at.is_some_and(|first| frame >= first) {
                *present_at = None;
                if let Some(method) = self.waiting_for_server.take() {
                    self.busy = false;
                    return Some(method);
                }
            }
        }
        None
    }

    pub fn address_edited(&mut self, field: Field) {
        self.cancel_discovery();
        if field == Field::Email && matches!(self.discovery, Discovery::Found { .. }) {
            self.set_text(Field::Server, "");
        }
        self.discovery = Discovery::Idle;
    }

    fn cancel_discovery(&self) {
        if let Discovery::Looking(_, cancelled) = &self.discovery { cancelled.store(true, Ordering::Release); }
    }

    /// The line under Server and whether it describes a successful discovery.
    pub fn server_hint(&self) -> (String, bool) {
        let server = self.text(Field::Server).trim();
        let hint = match self.discovery {
            Discovery::Found { review: true, .. } => return (format!("Found {server} from your email. Check it, then press Sign in."), true),
            Discovery::Found { .. } => return (format!("Found {server} from your email"), true),
            _ if !server.is_empty() => "",
            Discovery::Looking(..) => "Searching for your mail server…",
            Discovery::Missing => "Enter your server's address.",
            _ => "Leave blank to find your mail server from your email.",
        };
        (hint.into(), false)
    }

    pub fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        // the show button lies over the password field: it comes first
        self.parts.iter().find(|(_, r)| self.placed(*r).is_some_and(|r| r.contains(x, y))).map(|(p, _)| *p)
    }

    /// The scroll in whole pixels: what is drawn, and what the hits follow.
    fn offset(&self) -> f32 { self.scroll.round() }

    /// `r` (as drawn) where it is now, as much of it as shows in the window.
    fn placed(&self, r: Rect) -> Option<Rect> {
        within(Rect::new(r.x, r.y + self.drawn - self.offset(), r.w, r.h), self.view)
    }

    /// A wheel turn (winit's sign: positive `dy` scrolls up) over the form; true when the card moved.
    /// The scroll keeps its fraction (a trackpad's small turns add up); the card moves by whole pixels.
    pub fn wheel(&mut self, dy: f32) -> bool {
        let before = self.offset();
        self.scroll = (self.scroll - dy).clamp(0.0, self.max_scroll);
        let moved = self.offset() != before;
        self.moved |= moved;
        moved
    }

    /// Whether the card moved on the screen since this was last asked.
    pub fn take_moved(&mut self) -> bool { std::mem::take(&mut self.moved) }

    /// The text of the focused part changed: bring it into view at the next draw.
    pub fn keep_in_view(&mut self) { self.revealed = None; }

    pub fn rect(&self, part: Part) -> Option<Rect> { self.parts.iter().find(|(p, _)| *p == part).and_then(|(_, r)| self.placed(*r)) }
}

fn discovery_domain(email: &str) -> Option<&str> {
    let domain = address_domain(email)?;
    let (_, tld) = domain.rsplit_once('.')?;
    let (letters, valid) = idna::domain_to_unicode(tld);
    (valid.is_ok() && letters.chars().count() >= 2 && letters.chars().all(char::is_alphabetic)).then_some(domain)
}

fn no_server(domain: &str) -> String {
    format!("Couldn't find a mail server for {domain}. Enter your server's address.")
}

/// What the card's height stands on before anything is measured: the mockup's, with the code row
/// and the "Manage accounts" line added in.
fn base_height(code: bool, manage: bool) -> f32 {
    576.0 + if code { 62.0 } else { 0.0 } + if manage { 24.0 } else { 0.0 }
}

/// How the form is drawn just now.
pub struct Look<'a> {
    pub focus: Option<Part>,
    pub ring: bool,
    pub hover: Option<Part>,
    pub pressed: Option<Part>,
    pub caret_on: bool,
    pub high_contrast: bool,
    pub demo_hint: Option<&'a str>,
}

/// Where everything on the card goes, measured before any of it is drawn (so a focus can be
/// brought into view first). Rectangles are relative to the content's left edge and the card's
/// top, which `shed` moves up by the logo row.
struct Plan {
    logo: Option<f32>,
    title: f32,
    status: f32,
    retry: Option<Rect>,
    /// Each shown field: its label's top and its box.
    fields: Vec<(Field, &'static str, f32, Rect)>,
    eye: Option<Rect>,
    /// The line under Server: its top.
    hint: f32,
    remember: Rect,
    signin: Rect,
    or_y: f32,
    sso: Rect,
    sso_size: f32,
    link: Rect,
    link_size: f32,
    manage: Option<Rect>,
    /// The bottom of the last thing.
    end: f32,
}

impl Plan {
    /// The parts that take a press or a key, with the show button (which lies over the password
    /// field) first.
    fn parts(&self, sso_busy: bool) -> Vec<(Part, Rect)> {
        let mut v = Vec::new();
        if let Some(r) = self.eye { v.push((Part::ShowPassword, r)); }
        if let Some(r) = self.retry { v.push((Part::Retry, r)); }
        for (fld, _, _, r) in &self.fields { v.push((Part::Field(*fld), *r)); }
        v.push((Part::Remember, self.remember));
        v.push((Part::SignIn, self.signin));
        v.push((if sso_busy { Part::Cancel } else { Part::Sso }, self.sso));
        v.push((Part::CodeLink, self.link));
        if let Some(r) = self.manage { v.push((Part::Manage, r)); }
        v
    }
}

/// `size`, or smaller when `text` would not fit `max_w` at it.
fn fit(p: &mut Painter, face: Face, size: f32, text: &str, max_w: f32) -> f32 {
    let w = p.measure(face, size, text);
    if w <= max_w || w <= 0.0 { size } else { (size * max_w / w).max(9.0) }
}

/// The part of `r` inside `view`.
fn within(r: Rect, view: Rect) -> Option<Rect> {
    let (x0, y0, x1, y1) = (r.x.max(view.x), r.y.max(view.y), r.right().min(view.right()), r.bottom().min(view.bottom()));
    (x1 > x0 && y1 > y0).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
}

/// Measures the card's content `w` wide. The heights follow the mockup (measured on shell-sign-in
/// from the card's top); a larger text size makes the rows that carry text taller. `shed` leaves
/// out the logo row and starts the title near the top, for a window too short for the whole.
fn layout(p: &mut Painter, m: &Metrics, f: &SignIn, w: f32, line: &str, shed: bool) -> Plan {
    let s = m.text_scale.max(1.0);
    let (title, mut y, logo) = if shed { (34.0, 55.0, None) } else { (87.0, 108.0, Some(43.0)) };
    let status = y;
    let used = p.paragraph_height(Face::Ui, m.text, w, line);
    y += used.max(18.0) - 18.0 + 32.0;
    let retry = (f.retry && !f.busy).then(|| {
        let lw = p.measure(Face::Ui, m.text_small, "Try again");
        let r = Rect::new(-2.0, y - 8.0, lw + 8.0, 20.0 * s);
        y += 24.0 * s;
        r
    });
    let fh = 28.0;
    let labels = [(Field::Email, "Email or username"), (Field::Server, "Server"), (Field::Password, "Password"), (Field::Code, "Code from your authenticator app")];
    let shown = f.shown();
    let mut fields = Vec::new();
    let (mut eye, mut hint) = (None, 0.0);
    for (fld, label) in labels {
        if !shown.contains(&fld) { continue; }
        let top = y;
        y += 20.0 * s;
        let r = Rect::new(0.0, y, w, fh);
        fields.push((fld, label, top, r));
        if fld == Field::Password { eye = Some(Rect::new(r.right() - 30.0, r.y + 2.0, 24.0, r.h - 4.0)); }
        y += fh;
        if fld == Field::Server {
            let (text, found) = f.server_hint();
            let inset = if found { 18.0 } else { 0.0 };
            hint = y + 6.0;
            y += p.paragraph_height(Face::Ui, m.text_small, w - inset, &text).max(13.0 * s) + 11.0;
        } else {
            y += 12.0;
        }
    }
    y += 2.0;
    let remember = checkbox::rect(p, Rect::new(-4.0, y, w + 4.0, 28.0), "Remember me");
    y += 43.0;
    let signin = Rect::new(0.0, y, w, 36.0);
    y += 54.0;
    let or_y = y + 6.0;
    y += 27.0 * s;
    let sso = Rect::new(0.0, y, w, 32.0 * s);
    let sso_size = fit(p, Face::Ui, m.text, "Sign in with single sign-on", w - 16.0 - 24.0);
    y += 32.0 * s + 14.0;
    let label = if f.show_code { "Sign in without a code" } else { "I have a code from my authenticator app" };
    let link_size = fit(p, Face::Ui, m.text_small, label, w - 8.0);
    let lw = p.measure(Face::Ui, link_size, label);
    let link = Rect::new(w / 2.0 - lw / 2.0 - 4.0, y, lw + 8.0, 20.0 * s);
    let mut end = link.bottom();
    let manage = f.manage_accounts.then(|| {
        let mw = p.measure(Face::Ui, m.text_small, "Manage accounts") + 8.0;
        let r = Rect::new(w / 2.0 - mw / 2.0, y + 24.0 * s, mw, 20.0 * s);
        end = r.bottom();
        r
    });
    Plan { logo, title, status, retry, fields, eye, hint, remember, signin, or_y, sso, sso_size, link, link_size, manage, end }
}

/// The line under the title before anything has been tried: plain words, no protocol names.
pub const INTRO: &str = "Sign in with your email address. Works with Stalwart mail servers.";

/// Draws the form in `area` (the window under the title row) and lays out its parts.
///
/// The card is the mockup's whenever it fits. In a window too short for it the card sheds its top
/// margin and its logo row first; when even that is too tall, it fills the window's height and
/// its content scrolls (the wheel; Tab brings the focused part into view).
pub fn draw(p: &mut Painter, pal: &Palette, m: &Metrics, area: Rect, f: &mut SignIn, look: &Look<'_>) {
    use mdshared_ui::controls::{button, field};
    p.fill(area, pal.title);
    let (line, ink) = if f.status.is_empty() {
        (INTRO.to_string(), pal.muted)
    } else if f.error { (f.status.clone(), pal.danger) } else { (f.status.clone(), pal.muted) };
    let s = m.text_scale.max(1.0);
    let cw = (400.0 * s).min(area.w - 32.0).max(260.0);
    let w = cw - 64.0;
    let cx = (area.cx() - cw / 2.0).round();
    // the mockup's card
    let mut plan = layout(p, m, f, w, &line, false);
    let manage = if f.manage_accounts { 24.0 } else { 0.0 };
    let full_h = base_height(f.show_code, f.manage_accounts).max(plan.end + 34.0);
    let top = (area.y + (area.h - manage) / 2.0 - (full_h - manage) / 2.0).round().max(area.y + 12.0);
    let mut c = Rect::new(cx, top, cw, full_h);
    let (mut content_h, mut scrolls) = (full_h, false);
    if c.bottom() + 12.0 > area.bottom() {
        // too short: no logo row, a short top margin, and the card's own bottom padding
        plan = layout(p, m, f, w, &line, true);
        content_h = plan.end + 20.0;
        if content_h + 16.0 <= area.h {
            c = Rect::new(cx, (area.y + (area.h - content_h) / 2.0).round().max(area.y + 8.0), cw, content_h);
        } else {
            c = Rect::new(cx, area.y + 8.0, cw, (area.h - 16.0).max(0.0));
            scrolls = true;
        }
    }
    // whole pixels, so the end can be reached exactly
    let max = if scrolls { (content_h - c.h).max(0.0).ceil() } else { 0.0 };
    f.max_scroll = max;
    let local = |part: Option<Part>, plan: &Plan, busy: bool| part.and_then(|part| plan.parts(busy).into_iter().find(|(q, _)| *q == part)).map(|(_, r)| r);
    if let (Some((part, was)), Some(r)) = (f.anchor, local(look.focus, &plan, f.sso_busy)) {
        if look.focus == Some(part) { f.scroll += r.y - was; }
    }
    f.scroll = f.scroll.clamp(0.0, max);
    // the card's height, its mode or the text size changed: the focused part is brought into view again
    let shape = (c.h, scrolls, plan.logo.is_none(), s);
    if shape != f.shape {
        f.shape = shape;
        f.revealed = None;
    }
    // a failure is shown at the top of the card: bring it into view; the focus then stays
    if (f.status.as_str(), f.error) != (f.seen.0.as_str(), f.seen.1) {
        if f.error && !f.status.is_empty() { f.scroll = 0.0; f.revealed = look.focus; }
        f.seen = (f.status.clone(), f.error);
    }
    // the focused part is brought into view when the focus moved (or the text there changed)
    if look.focus != f.revealed {
        f.revealed = look.focus;
        if let Some(r) = local(look.focus, &plan, f.sso_busy) {
            // a field's label goes with it; the ring and the halo need a little room
            let up = if matches!(look.focus, Some(Part::Field(_))) { 24.0 } else { 6.0 };
            let (a, b) = (r.y - up, r.bottom() + 6.0);
            if a < f.scroll { f.scroll = a; } else if b > f.scroll + c.h { f.scroll = b - c.h; }
            f.scroll = f.scroll.clamp(0.0, max);
        }
    }
    f.anchor = look.focus.zip(local(look.focus, &plan, f.sso_busy)).map(|(part, r)| (part, r.y));
    f.view = if scrolls { c.inset(1.0) } else { area };
    f.card = c;
    crate::ui::elevation::mid(p, c, 8.0, pal.dark);
    p.frame(c, 8.0, pal.popup, pal.popup_line);
    let clip = scrolls.then(|| p.clip(c.inset(1.0)));
    let (x, oy) = (c.x + 32.0, c.y - f.offset());
    if (x, oy) != f.placed_at {
        f.placed_at = (x, oy);
        f.moved = true;
    }
    f.drawn = f.offset();
    let at = |r: Rect| Rect::new(r.x + x, r.y + oy, r.w, r.h);
    f.parts.clear();
    for (part, r) in plan.parts(f.sso_busy) { f.parts.push((part, at(r))); }
    let focused = |part: Part| look.focus == Some(part);
    if let Some(y) = plan.logo {
        p.icon(icons::MAIL, 20.0, x + 10.0, oy + y, pal.accent);
        p.text(Face::Semibold, 15.0, x + 30.0, oy + y, "mdmail", pal.text, w - 30.0);
    }
    p.text(Face::Semibold, 22.0, x, oy + plan.title, "Sign in", pal.text, w);
    p.paragraph(Face::Ui, m.text, x, oy + plan.status, w, &line, ink);
    if let Some(r) = plan.retry.map(at) {
        let lw = p.measure(Face::Ui, m.text_small, "Try again");
        p.text(Face::Ui, m.text_small, r.x + 4.0, r.cy(), "Try again", if look.hover == Some(Part::Retry) { pal.text } else { pal.accent }, lw + 4.0);
        if focused(Part::Retry) && look.ring { mdshared_ui::focus::draw_ring(p, pal, r, 4.0); }
    }
    for (fld, label, ly, r) in plan.fields.clone() {
        let r = at(r);
        p.text(Face::Ui, m.text_small, x, oy + ly + 7.0 * s, label, pal.muted, w);
        let lk = field::Look { focused: focused(Part::Field(fld)), high_contrast: look.high_contrast, disabled: f.busy, ..field::Look::default() };
        let caret = !super::fieldstyle::selection_shown(&f.fields[fld as usize].0) && super::caret::on(look.caret_on && lk.focused, r);
        super::fieldstyle::draw(p, pal, r, &mut f.fields[fld as usize].0, lk, look.ring, caret);
        if fld == Field::Password {
            let eye = Rect::new(r.right() - 30.0, r.y + 2.0, 24.0, r.h - 4.0);
            if look.hover == Some(Part::ShowPassword) { p.rbox(eye, 4.0, pal.hover); }
            p.icon(if f.show_password { icons::EYE_OFF } else { icons::EYE }, 14.0, eye.cx(), eye.cy(), pal.muted);
            if focused(Part::ShowPassword) && look.ring { mdshared_ui::focus::draw_ring(p, pal, eye, 4.0); }
        }
        if fld == Field::Server {
            let (hint, found) = f.server_hint();
            let inset = if found { 18.0 } else { 0.0 };
            let y = oy + plan.hint;
            if found { p.icon(icons::CHECK_CIRCLE, 14.0, x + 7.0, y + 7.0, pal.accent); }
            p.paragraph(Face::Ui, m.text_small, x + inset, y, w - inset, &hint, pal.muted);
        }
    }
    // remember me
    let rr = at(plan.remember);
    let cl = ChoiceLook { hovered: look.hover == Some(Part::Remember), pressed: look.pressed == Some(Part::Remember), focused: focused(Part::Remember) && look.ring, disabled: f.busy, high_contrast: look.high_contrast };
    checkbox::draw(p, pal, rr, "Remember me", if f.remember { State::Checked } else { State::Unchecked }, cl);
    // Sign in
    let b = at(plan.signin);
    let bl = |part: Part| button::Look {
        hovered: look.hover == Some(part), pressed: look.pressed == Some(part), focused: focused(part) && look.ring,
        disabled: f.busy, high_contrast: look.high_contrast, ..button::Look::default()
    };
    button::draw(p, pal, b, if f.busy && f.waiting_for_server.is_none() { "Signing in…" } else { "Sign in" }, button::Kind::Primary, button::Look { default: true, ..bl(Part::SignIn) });
    // or
    let mid = oy + plan.or_y;
    p.fill(Rect::new(x, mid, w / 2.0 - 18.0, 1.0), pal.line);
    p.fill(Rect::new(x + w / 2.0 + 18.0, mid, w / 2.0 - 18.0, 1.0), pal.line);
    p.text_center(Face::Ui, m.text_small, Rect::new(x, mid - 9.0, w, 18.0), "or", pal.muted);
    let sr = at(plan.sso);
    if f.sso_busy {
        // the browser has the sign-in: Cancel gives the form back
        button::draw(p, pal, sr, "Cancel", button::Kind::Secondary, button::Look { disabled: false, ..bl(Part::Cancel) });
    } else {
        // the building icon before the label, the pair centred (the mockup's .btn with an icon)
        let label = "Sign in with single sign-on";
        button::draw(p, pal, sr, "", button::Kind::Secondary, bl(Part::Sso));
        let tw = p.measure(Face::Ui, plan.sso_size, label);
        let left = sr.cx() - (16.0 + 8.0 + tw) / 2.0;
        p.icon(icons::BUILDING, 16.0, left + 8.0, sr.cy(), if f.busy { pal.faint } else { pal.muted });
        p.text(Face::Ui, plan.sso_size, left + 24.0, sr.cy(), label, if f.busy { pal.faint } else { pal.text }, tw + 2.0);
    }
    let link = if f.show_code { "Sign in without a code" } else { "I have a code from my authenticator app" };
    let lr = at(plan.link);
    p.text_center(Face::Ui, plan.link_size, lr, link, if look.hover == Some(Part::CodeLink) { pal.text } else { pal.accent });
    if focused(Part::CodeLink) && look.ring { mdshared_ui::focus::draw_ring(p, pal, lr, 4.0); }
    if let Some(r) = plan.manage.map(at) {
        let ink = if f.busy { pal.faint } else if look.hover == Some(Part::Manage) { pal.text } else { pal.accent };
        p.text_center(Face::Ui, m.text_small, r, "Manage accounts", ink);
        if focused(Part::Manage) && look.ring { mdshared_ui::focus::draw_ring(p, pal, r, 4.0); }
    }
    if let Some(old) = clip { p.restore(old); }
    if scrolls && max > 0.0 {
        // a thin thumb at the card's right edge while the content runs on (the settings list's)
        let h = (c.h * c.h / content_h).max(24.0);
        let y = c.y + (c.h - h) * (f.offset() / max).clamp(0.0, 1.0);
        p.rbox(Rect::new(c.right() - 6.0, y, 3.0, h), 1.5, pal.muted);
    }
    if let Some(hint) = look.demo_hint.filter(|_| c.bottom() + 28.0 <= area.bottom()) {
        p.text_center(Face::Ui, m.text_small, Rect::new(c.x, c.bottom() + 10.0, c.w, 18.0), hint, pal.faint);
    }
}

#[cfg(test)]
mod tests {
    /// Every field has undo; the password's is inert while hidden (nothing recorded, Ctrl+Z goes
    /// on to the window), and a password shown, typed in and hidden again cannot be taken back to
    /// an older value after it is shown again: hiding forgets the history (toolkit #194).
    #[test]
    fn the_hidden_password_keeps_no_undo_and_hiding_forgets_it() {
        use crate::ui::textin::{idle_undo_key, UndoPass};
        use mdshared_ui::keys::{KeyName, Mods};
        let mut f = SignIn::new("", "");
        for x in Field::ALL { assert!(f.fields[x as usize].0.field().has_undo(), "{x:?}"); }
        let pw = Field::Password as usize;
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        let typed = |f: &mut SignIn, t: &str| for c in t.chars() { f.fields[pw].0.key_pass(&KeyName::Char(c), Mods::default(), Some(&c.to_string())); };
        // hidden: typing records nothing, Ctrl+Z is not the field's
        typed(&mut f, "old");
        assert!(!f.fields[pw].0.field().can_undo());
        assert!(idle_undo_key(f.fields[pw].0.field(), &KeyName::Char('z'), ctrl));
        assert_eq!(f.fields[pw].0.key_pass(&KeyName::Char('z'), ctrl, None), mdshared_ui::controls::field::Outcome::Unused);
        assert_eq!(f.text(Field::Password), "old");
        // shown: typing is a step
        f.toggle_password();
        typed(&mut f, "new");
        assert!(f.fields[pw].0.field().can_undo());
        // hidden again: forgotten, and still forgotten when shown once more
        f.toggle_password();
        assert!(!f.fields[pw].0.field().can_undo() && !f.fields[pw].0.field().can_redo());
        f.toggle_password();
        assert!(!f.fields[pw].0.field().can_undo(), "no older value to go back to");
        assert_eq!(f.fields[pw].0.key_pass(&KeyName::Char('z'), ctrl, None), mdshared_ui::controls::field::Outcome::Unused);
        assert_eq!(f.text(Field::Password), "oldnew");
    }

    use super::*;

    /// A transport that answers without a server: the password "right" signs in.
    fn fake(a: &Attempt) -> Result<(), String> {
        match a {
            Attempt::Form { pass, .. } if pass == "right" => Ok(()),
            Attempt::Form { .. } => Err("Wrong username, password or 2FA code".into()),
            Attempt::Sso { server, .. } if server.ends_with("example.com") => Ok(()),
            Attempt::Sso { .. } => Err("The server has no single sign-on.".into()),
        }
    }

    /// The form drawn once in `area` with the focus on `focus` (the keyboard's).
    fn drawn(f: &mut SignIn, gfx: &mut mdshared_ui::gfx::Gfx, area: Rect, scale: f32, focus: Option<Part>) {
        let mut m = Metrics::DEFAULT;
        m.text_scale = scale;
        m.text *= scale;
        m.text_small *= scale;
        let mut bmp = mdshared_text::Bitmap::new(area.right() as u32, area.bottom() as u32);
        let mut p = Painter::new(&mut bmp, gfx, 1.0);
        let look = Look { focus, ring: true, hover: None, pressed: None, caret_on: false, high_contrast: false, demo_hint: None };
        draw(&mut p, &mdshared_ui::theme::LIGHT, &m, area, f, &look);
    }

    /// The states of the form that change what is on it.
    fn states() -> Vec<(&'static str, SignIn)> {
        let mut v = Vec::new();
        v.push(("plain", SignIn::new("mail.example.com", "robin@example.com")));
        let mut code = SignIn::new("", "");
        code.show_code = true;
        v.push(("code", code));
        let mut err = SignIn::new("http://mail.example.com", "robin@example.com");
        err.status = "Sign in over https: an address starting with http:// is only allowed for localhost.".into();
        err.error = true;
        v.push(("two-line error", err));
        let mut add = SignIn::default();
        add.status = "Sign in to another account. Your other accounts stay signed in. Esc goes back.".into();
        v.push(("add account", add));
        let mut all = SignIn::new("mail.example.com", "robin@example.com");
        all.show_code = true;
        all.retry = true;
        all.manage_accounts = true;
        all.status = "No network. Try again when you are online, or open Manage accounts.".into();
        v.push(("code, retry and manage", all));
        v
    }

    /// Every control of the form is reachable in the smallest window the app allows (520 x 480,
    /// under the 40 px title row), at the standard text size and the larger ones: with the focus
    /// on it, the card has scrolled it fully into view, and a press at its middle is its own.
    #[test]
    fn every_control_can_be_reached_in_the_smallest_window() {
        let area = Rect::new(0.0, 40.0, 520.0, 440.0);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for (name, mut f) in states() {
                let mut order = Vec::new();
                for fld in f.shown() {
                    order.push(Part::Field(fld));
                    if fld == Field::Password { order.push(Part::ShowPassword); }
                }
                order.extend([Part::Remember, Part::SignIn, Part::Sso, Part::CodeLink]);
                if f.retry { order.insert(0, Part::Retry); }
                if f.manage_accounts { order.push(Part::Manage); }
                // forward, then back: the card follows the focus each way
                let back: Vec<Part> = order.iter().rev().cloned().collect();
                for part in order.into_iter().chain(back) {
                    drawn(&mut f, &mut gfx, area, scale, Some(part));
                    let r = f.rect(part).unwrap_or_else(|| panic!("{name} at {scale}: {part:?} is not on the screen"));
                    assert!(r.y >= area.y + 4.0 && r.bottom() <= area.bottom() - 4.0, "{name} at {scale}: {part:?} at {r:?} is cut");
                    assert_eq!(f.part_at(r.cx(), r.cy()), Some(part), "{name} at {scale}: {part:?} is not what a press at its middle hits");
                }
            }
        }
    }

    /// The wheel moves the card to its ends and no further, and a failure comes to the top.
    #[test]
    fn the_wheel_scrolls_the_card_and_a_failure_shows_at_its_top() {
        let area = Rect::new(0.0, 40.0, 520.0, 440.0);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut f = SignIn::new("mail.example.com", "robin@example.com");
        drawn(&mut f, &mut gfx, area, 1.0, None);
        assert!(f.max_scroll > 0.0 && f.scroll == 0.0);
        assert!(f.rect(Part::CodeLink).is_none(), "the link starts below the window");
        assert!(!f.wheel(50.0), "no further up than the top");
        assert!(f.wheel(-10_000.0));
        assert_eq!(f.scroll, f.max_scroll);
        assert!(!f.wheel(-50.0), "no further down than the end");
        drawn(&mut f, &mut gfx, area, 1.0, None);
        assert!(f.rect(Part::CodeLink).is_some() && f.rect(Part::Sso).is_some());
        f.status = "Wrong username, password or 2FA code".into();
        f.error = true;
        drawn(&mut f, &mut gfx, area, 1.0, None);
        assert_eq!(f.scroll, 0.0, "the message is under the title");
        // the part in focus stays where it is when what is above it changes height
        let mut f = SignIn::new("", "");
        f.set_text(Field::Email, "robin@example.com");
        drawn(&mut f, &mut gfx, area, 2.0, Some(Part::SignIn));
        assert!(f.scroll > 0.0);
        let before = f.rect(Part::SignIn).unwrap();
        f.set_text(Field::Server, "mail.example.com");
        drawn(&mut f, &mut gfx, area, 2.0, Some(Part::SignIn));
        let after = f.rect(Part::SignIn).unwrap();
        assert!((after.y - before.y).abs() <= 1.0, "{before:?} then {after:?}: the scroll is whole pixels");
    }

    /// Small turns of a trackpad add up in either direction, the hits follow the card at once,
    /// and a card that is resized, or its text made larger, still shows the focused part.
    #[test]
    fn small_wheel_turns_add_up_and_the_card_follows_focus_through_a_resize() {
        let area = Rect::new(0.0, 40.0, 520.0, 440.0);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut f = SignIn::new("mail.example.com", "robin@example.com");
        drawn(&mut f, &mut gfx, area, 1.0, None);
        let at = |f: &SignIn| f.rect(Part::Sso).map(|r| r.y);
        let top = f.rect(Part::SignIn).unwrap().y;
        // down by quarter pixels: whole pixels show only as they add up
        let mut moved = 0;
        for _ in 0..8 { if f.wheel(-0.25) { moved += 1; } }
        assert_eq!(moved, 2, "2 px in eight turns of a quarter");
        assert_eq!(f.offset(), 2.0);
        // the hits are where the card is now, before the next draw
        assert_eq!(f.rect(Part::SignIn).unwrap().y, top - 2.0);
        assert_eq!(f.part_at(area.cx(), top - 2.0 + 10.0), Some(Part::SignIn));
        // and back up: 9.5 does not stick at 10
        f.scroll = 10.0;
        assert!(!f.wheel(0.5) && f.offset() == 10.0);
        assert!(f.wheel(0.5) && f.offset() == 9.0, "the half turns added up");
        assert!(f.take_moved() && !f.take_moved());
        let _ = at(&f);
        // the focus in view through a taller window and a larger text size
        let mut f = SignIn::new("mail.example.com", "robin@example.com");
        drawn(&mut f, &mut gfx, area, 1.0, Some(Part::CodeLink));
        for (h, scale) in [(560.0, 1.0), (440.0, 2.0), (330.0, 1.0), (440.0, 1.0)] {
            let a = Rect::new(0.0, 40.0, 520.0, h);
            drawn(&mut f, &mut gfx, a, scale, Some(Part::CodeLink));
            let r = f.rect(Part::CodeLink).unwrap_or_else(|| panic!("{h} at {scale}: not shown"));
            assert!(r.y >= a.y + 4.0 && r.bottom() <= a.bottom() - 4.0, "{h} at {scale}: {r:?}");
        }
    }

    /// Room enough, the card is the mockup's: it does not scroll, shed its logo or move.
    #[test]
    fn a_window_with_room_shows_the_whole_card() {
        let area = Rect::new(0.0, 40.0, 1280.0, 760.0);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        for (name, mut f) in states() {
            drawn(&mut f, &mut gfx, area, 1.0, None);
            assert_eq!(f.max_scroll, 0.0, "{name}");
            for part in [Part::SignIn, Part::Sso, Part::CodeLink] {
                let r = f.rect(part).unwrap_or_else(|| panic!("{name}: {part:?}"));
                assert!(r.bottom() <= area.bottom(), "{name}: {part:?}");
            }
        }
        // the mockup's card, in terms no font changes: the rows that carry no wrapped text keep
        // their pitch, the card is centred and holds every control, and it is at least the
        // mockup's 576 high (a longer message or hint, in another font, makes it taller)
        let mut f = SignIn::new("mail.example.com", "robin@example.com");
        drawn(&mut f, &mut gfx, area, 1.0, None);
        let (b, o, l) = (f.rect(Part::SignIn).unwrap(), f.rect(Part::Sso).unwrap(), f.rect(Part::CodeLink).unwrap());
        assert!((b.h - 36.0).abs() < 0.01 && (o.h - 32.0).abs() < 0.01);
        assert!((o.y - b.y - 81.0).abs() < 0.01 && (l.y - o.y - 46.0).abs() < 0.01, "{b:?} {o:?} {l:?}");
        assert!(f.card.h >= 576.0 - 0.01, "{:?}", f.card);
        assert!((f.card.cy() - area.cy()).abs() <= 1.0, "centred: {:?} in {area:?}", f.card);
        for (name, mut f) in states() {
            drawn(&mut f, &mut gfx, area, 1.0, None);
            assert!(f.card.y >= area.y + 12.0 - 0.01 && f.card.bottom() <= area.bottom() - 12.0 + 0.01, "{name}: {:?}", f.card);
            for (part, r) in f.parts.clone() {
                assert!(r.x >= f.card.x && r.right() <= f.card.right() && r.y >= f.card.y && r.bottom() <= f.card.bottom(), "{name}: {part:?} at {r:?} is outside {:?}", f.card);
            }
        }
    }

    #[test]
    fn only_the_domain_is_given_to_discovery() {
        let mut f = SignIn::new("", "robin@Example.COM");
        assert_eq!(f.start_discovery().unwrap().1, "example.com");
        assert!(f.start_discovery().is_none(), "only one lookup for the current address");
        for email in ["robin", "robin@localhost", "robin@http:evil.com", "robin@evil.com/x", "robin@example.c", "robin@example.c0", "robin@example.co-"] {
            assert!(SignIn::new("", email).start_discovery().is_none());
        }
    }

    #[test]
    fn unconfirmed_server_is_shown_before_another_explicit_press() {
        use crate::jmap::ProbeEvidence::{Challenge, Session};
        for (host, evidence) in [("provider.example.net:8443", Session), ("notexample.com", Session), ("mail.example.com", Challenge)] {
            for method in [Method::Password, Method::Sso] {
                let mut form = SignIn::new("", "robin@example.com");
                form.set_text(Field::Password, "fixture");
                assert_eq!(form.submit(method), Ok(None));
                let (id, _, _) = form.start_discovery().unwrap();
                assert!(form.discovery_landed(id, Some((host, evidence)), 8));
                assert!(!form.busy);
                assert!(form.server_presented(8).is_none());
                assert_eq!(form.attempt, 0);
                assert_eq!(form.server_hint().0, format!("Found {host} from your email. Check it, then press Sign in."));
                assert!(matches!(form.submit(method), Ok(Some(_))));
            }
        }
        let mut form = SignIn::new("", "robin@example.com");
        let (id, _, _) = form.start_discovery().unwrap();
        form.discovery_landed(id, Some(("provider.example.net", Session)), 8);
        form.server_presented(8);
        assert_eq!(form.submit(Method::Sso), Ok(None));
        assert!(matches!(form.submit(Method::Sso), Ok(Some(Attempt::Sso { .. }))));
    }

    #[test]
    fn the_form_asks_for_what_it_needs_and_takes_the_answer() {
        let mut f = SignIn::new("", "");
        assert!(f.submit(Method::Password).is_err());
        assert!(f.error && f.status.contains("email"));
        f.set_text(Field::Email, "robin@example.com");
        assert_eq!(f.submit(Method::Password).unwrap_err(), "Enter your password.");
        f.set_text(Field::Server, "example.com");
        f.set_text(Field::Password, "wrong");
        let a = f.submit(Method::Password).unwrap().unwrap();
        assert!(f.busy);
        assert!(f.submit(Method::Password).is_err(), "one sign-in at a time");
        assert_eq!(a, Attempt::Form { server: "example.com".into(), user: "robin@example.com".into(), pass: "wrong".into(), totp: String::new(), remember: true });
        f.landed(fake(&a));
        assert!(!f.busy && f.error);
        assert_eq!(f.status, "Wrong username, password or 2FA code");
        assert_eq!(f.text(Field::Password), "wrong", "what was typed stays for another try");
        // with a code: it goes along, and is emptied after the try (single-use)
        f.show_code = true;
        f.set_text(Field::Code, " 123456 ");
        f.set_text(Field::Password, "right");
        f.remember = false;
        let a = f.submit(Method::Password).unwrap().unwrap();
        assert!(matches!(&a, Attempt::Form { totp, remember: false, .. } if totp == "123456"));
        f.landed(fake(&a));
        assert!(!f.error && f.status.is_empty());
        assert_eq!(f.text(Field::Code), "");
        assert_eq!(f.text(Field::Password), "", "a password is not kept after it worked");
    }

    #[test]
    fn no_password_attempt_until_a_pass_and_a_visible_server_field() {
        let mut f = SignIn::new("", "robin@example.com");
        f.set_text(Field::Password, "right");
        assert_eq!(f.submit(Method::Password), Ok(None));
        let (id, _, _) = f.start_discovery().unwrap();
        assert!(f.server_presented(20).is_none());
        assert!(f.discovery_landed(id, Some(("mail.example.com:8443", crate::jmap::ProbeEvidence::Session)), 21));
        assert!(f.shown().contains(&Field::Server));
        assert_eq!(f.text(Field::Server), "mail.example.com:8443");
        assert!(f.server_presented(20).is_none());
        let method = f.server_presented(21).unwrap();
        assert!(matches!(f.submit(method), Ok(Some(Attempt::Form { server, pass, .. }))
            if server == "mail.example.com:8443" && pass == "right"));
    }

    #[test]
    fn a_typed_server_is_not_probed_and_the_probe_result_shows() {
        let mut f = SignIn::new("", "robin@example.com");
        let (id, _, _) = f.start_discovery().unwrap();
        f.discovery_landed(id, Some(("mail.example.com", crate::jmap::ProbeEvidence::Session)), 1);
        assert_eq!(f.server_hint().0, "Found mail.example.com from your email");
        f.address_edited(Field::Email);
        assert_eq!(f.text(Field::Server), "");
        let (id, _, _) = f.start_discovery().unwrap();
        f.set_text(Field::Server, "mail.example.org");
        f.address_edited(Field::Server);
        assert!(!f.discovery_landed(id, Some(("mail.example.com", crate::jmap::ProbeEvidence::Session)), 2));
        assert!(f.start_discovery().is_none());
        f.address_edited(Field::Email);
        f.set_text(Field::Password, "x");
        assert!(matches!(f.submit(Method::Password), Ok(Some(Attempt::Form { server, .. })) if server == "mail.example.org"));
    }

    #[test]
    fn ignores_old_results_even_after_editing_back_or_recreating_the_form() {
        let mut f = SignIn::new("", "robin@example.com");
        let (old, _, cancelled) = f.start_discovery().unwrap();
        for address in ["robin@example.org", "robin@example.com"] {
            f.set_text(Field::Email, address);
            f.address_edited(Field::Email);
        }
        assert!(cancelled.load(Ordering::Acquire));
        let (new, _, _) = f.start_discovery().unwrap();
        assert!(!f.discovery_landed(old, Some(("old.example.com", crate::jmap::ProbeEvidence::Session)), 1));
        assert_eq!(f.text(Field::Server), "");
        f = SignIn::new("", "robin@example.com");
        let (current, _, _) = f.start_discovery().unwrap();
        assert!(!f.discovery_landed(new, Some(("old.example.com", crate::jmap::ProbeEvidence::Session)), 1));
        assert!(f.discovery_landed(current, Some(("mail.example.com", crate::jmap::ProbeEvidence::Session)), 1));
    }

    #[test]
    fn sso_uses_the_discovered_host_and_shows_the_missing_server_error() {
        let mut f = SignIn::new("", "robin@example.com");
        let (id, _, _) = f.start_discovery().unwrap();
        assert_eq!(f.submit(Method::Sso), Ok(None));
        assert!(!f.sso_busy);
        assert!(f.discovery_landed(id, Some(("jmap.example.com:8443", crate::jmap::ProbeEvidence::Session)), 4));
        let method = f.server_presented(4).unwrap();
        assert_eq!(f.submit(method), Ok(Some(Attempt::Sso {
            server: "jmap.example.com:8443".into(), user: "robin@example.com".into(), remember: true,
        })));

        let mut f = SignIn::new("", "robin@example.com");
        assert_eq!(f.submit(Method::Sso), Ok(None));
        let (id, _, _) = f.start_discovery().unwrap();
        assert!(f.discovery_landed(id, None, 5));
        assert!(!f.busy && !f.sso_busy && f.error);
        assert_eq!(f.status, "Couldn't find a mail server for example.com. Enter your server's address.");
        assert_eq!(f.submit(Method::Sso), Err(f.status.clone()));
    }

    #[test]
    fn only_https_or_loopback() {
        assert!(check_secure("example.com").is_ok());
        assert!(check_secure("https://mail.example.com").is_ok());
        assert!(check_secure("http://localhost:8080").is_ok());
        assert!(check_secure("http://127.0.0.1:8080/x").is_ok());
        assert!(check_secure("http://[::1]:8080").is_ok());
        assert!(check_secure("http://mail.example.com").is_err());
        assert!(check_secure("HTTP://localhost.evil.com").is_err());
        assert!(check_secure("http://localhost@evil.com").is_err());
        assert!(check_secure("ftp://localhost").is_err());
        assert!(check_secure("http:mail.example.com").is_err());
        assert!(check_secure("http:/mail.example.com").is_err());
        assert!(check_secure("https:/mail.example.com").is_err());
        assert!(check_secure("https://http:evil.com").is_err());
        assert!(check_secure("HtTp://mail.example.com").is_err());
        let mut g = SignIn::new("", "robin@http:evil.com");
        g.set_text(Field::Password, "x");
        assert!(g.submit(Method::Password).is_err() && !g.busy);
        let mut f = SignIn::new("http://mail.example.com", "robin@example.com");
        f.set_text(Field::Password, "x");
        assert!(f.submit(Method::Password).is_err() && f.error && !f.busy);
        assert!(f.submit(Method::Sso).is_err() && !f.busy);
    }

    #[test]
    fn a_principal_without_a_domain_needs_an_explicit_server() {
        let mut form = SignIn::new("stalwart", "mail");
        form.set_text(Field::Password, "fixture");
        assert!(matches!(form.submit(Method::Password), Ok(Some(Attempt::Form { user, server, .. }))
            if user == "mail" && server == "stalwart"));
        let mut sso = SignIn::new("stalwart", "mail");
        assert!(matches!(sso.submit(Method::Sso), Ok(Some(Attempt::Sso { user, .. })) if user == "mail"));
        for address in ["mail", "mail@", "@example.test", "a@b@example.test", "a@example..test", "a b@example.test"] {
            let mut f = SignIn::new("", address);
            f.set_text(Field::Password, "fixture");
            assert!(f.submit(Method::Password).is_err(), "{address}");
            assert!(f.submit(Method::Sso).is_err(), "{address}");
            assert!(!f.busy);
        }
        for server in ["https://", "https:///mail.example.test", "https://u@mail.example.test", "mail.example.test:"] {
            let mut f = SignIn::new(server, "mail@example.test");
            f.set_text(Field::Password, "fixture");
            assert!(f.submit(Method::Password).is_err(), "{server}");
            assert!(f.submit(Method::Sso).is_err(), "{server}");
        }
    }

    #[test]
    fn the_password_is_not_in_the_debug_text() {
        let a = Attempt::Form { server: "s".into(), user: "u".into(), pass: "hunter2".into(), totp: "123456".into(), remember: true };
        let t = format!("{a:?}");
        assert!(!t.contains("hunter2") && !t.contains("123456"));
    }

    #[test]
    fn single_sign_on_can_be_cancelled() {
        let mut f = SignIn::new("sso.example.com", "");
        f.submit(Method::Sso).unwrap().unwrap();
        assert!(f.busy && f.sso_busy);
        f.cancel();
        assert!(!f.busy && !f.sso_busy && f.error);
        assert_eq!(f.status, "Sign-in cancelled.");
        // a password sign-in has no cancel
        f.set_text(Field::Email, "a@example.com");
        f.set_text(Field::Password, "x");
        f.submit(Method::Password).unwrap().unwrap();
        f.cancel();
        assert!(f.busy);
    }

    #[test]
    fn a_cancelled_attempt_cannot_leave_the_next_one_waiting() {
        let mut f = SignIn::new("sso.example.com", "robin@example.com");
        f.submit(Method::Sso).unwrap().unwrap();
        let sso = f.attempt;
        f.cancel();
        assert!(!f.busy);
        f.set_text(Field::Password, "right");
        let a = f.submit(Method::Password).unwrap().unwrap();
        let pw = f.attempt;
        assert_ne!(sso, pw);
        // the cancelled one's answer arrives late: it shows nothing and changes nothing
        assert!(!f.landed_for(sso, Err("Signed out meanwhile.".into())));
        assert!(f.busy && !f.error);
        // the current one's answer always lands, whatever the session generation did meanwhile
        assert!(f.landed_for(pw, fake(&a)));
        assert!(!f.busy && !f.error);
    }

    #[test]
    fn single_sign_on_needs_a_server() {
        let mut f = SignIn::new("", "");
        assert!(f.submit(Method::Sso).is_err());
        f.set_text(Field::Server, "sso.example.com");
        let a = f.submit(Method::Sso).unwrap().unwrap();
        assert_eq!(a, Attempt::Sso { server: "sso.example.com".into(), user: String::new(), remember: true });
        assert!(f.status.contains("browser"));
        f.landed(fake(&a));
        assert!(!f.busy && !f.error);
    }

    #[test]
    fn the_password_shows_on_request_and_the_code_field_on_the_link() {
        let mut f = SignIn::new("mail.example.org", "robin@example.org");
        assert_eq!(f.text(Field::Server), "mail.example.org");
        assert!(f.fields[Field::Password as usize].0.field().is_secret());
        f.toggle_password();
        assert!(!f.fields[Field::Password as usize].0.field().is_secret());
        assert_eq!(f.shown(), vec![Field::Email, Field::Server, Field::Password]);
        f.show_code = true;
        assert_eq!(f.shown().len(), 4);
    }
}

#[cfg(test)]
mod intro_tests {
    #[test]
    fn the_sign_in_line_is_plain_words() {
        assert!(!super::INTRO.contains("JMAP") && super::INTRO.contains("Stalwart"));
    }
}
