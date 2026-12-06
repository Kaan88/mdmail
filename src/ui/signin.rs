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
    /// Where the parts were drawn last (hits).
    parts: Vec<(Part, Rect)>,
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
        SignIn { fields, show_password: false, show_code: false, remember: true, busy: false, attempt: 0, sso_busy: false, discovery: Discovery::Idle, waiting_for_server: None, retry: false, manage_accounts: false, repair_login: None, status: String::new(), error: false, parts: Vec::new() }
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
        self.parts.iter().find(|(_, r)| r.contains(x, y)).map(|(p, _)| *p)
    }

    pub fn rect(&self, part: Part) -> Option<Rect> { self.parts.iter().find(|(p, _)| *p == part).map(|(_, r)| *r) }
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

/// The card's size, and where it goes in `area`.
fn card(area: Rect, shown_code: bool) -> Rect {
    let h = 576.0 + if shown_code { 62.0 } else { 0.0 };
    let w = 400.0f32.min(area.w - 32.0).max(260.0);
    Rect::new((area.cx() - w / 2.0).round(), (area.cy() - h / 2.0).round().max(area.y + 12.0), w, h)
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

/// Draws the form in `area` (the window under the title row) and lays out its parts.
pub fn draw(p: &mut Painter, pal: &Palette, m: &Metrics, area: Rect, f: &mut SignIn, look: &Look<'_>) {
    use mdshared_ui::controls::{button, field};
    p.fill(area, pal.title);
    let area = if f.manage_accounts { Rect::new(area.x, area.y, area.w, area.h - 24.0) } else { area };
    let mut c = card(area, f.show_code);
    if f.manage_accounts { c.h += 24.0; }
    let (line, ink) = if f.status.is_empty() {
        ("Use your mail account. mdmail talks to it over JMAP.".to_string(), pal.muted)
    } else if f.error { (f.status.clone(), pal.danger) } else { (f.status.clone(), pal.muted) };
    let status_height = p.paragraph_height(Face::Ui, m.text, c.w - 64.0, &line);
    let extra = (status_height - 36.0).max(0.0);
    c.y = (c.y - extra / 2.0).round().max(area.y + 12.0);
    c.h += extra;
    crate::ui::elevation::mid(p, c, 8.0, pal.dark);
    p.frame(c, 8.0, pal.popup, pal.popup_line);
    let x = c.x + 32.0;
    let w = c.w - 64.0;
    let t = c.y;
    f.parts.clear();
    // every y below is the mockup's, from the card's top (measured on shell-sign-in)
    p.icon(icons::MAIL, 20.0, x + 10.0, t + 43.0, pal.accent);
    p.text(Face::Semibold, 15.0, x + 30.0, t + 43.0, "mdmail", pal.text, w - 30.0);
    p.text(Face::Semibold, 22.0, x, t + 87.0, "Sign in", pal.text, w);
    let mut y = t + 108.0;
    let used = p.paragraph(Face::Ui, m.text, x, y, w, &line, ink);
    y += used.max(18.0) - 18.0 + 32.0;
    if f.retry && !f.busy {
        let lw = p.measure(Face::Ui, m.text_small, "Try again");
        let lr = Rect::new(x - 2.0, y - 8.0, lw + 8.0, 20.0);
        p.text(Face::Ui, m.text_small, lr.x + 4.0, lr.cy(), "Try again", if look.hover == Some(Part::Retry) { pal.text } else { pal.accent }, lr.w);
        if look.focus == Some(Part::Retry) && look.ring { mdshared_ui::focus::draw_ring(p, pal, lr, 4.0); }
        f.parts.push((Part::Retry, lr));
        y += 24.0;
    }
    let fh = 28.0;
    let focused = |part: Part| look.focus == Some(part);
    let labels = [(Field::Email, "Email or username"), (Field::Server, "Server"), (Field::Password, "Password"), (Field::Code, "Code from your authenticator app")];
    let shown = f.shown();
    for (fld, label) in labels {
        if !shown.contains(&fld) { continue; }
        p.text(Face::Ui, m.text_small, x, y + 7.0, label, pal.muted, w);
        y += 20.0;
        let r = Rect::new(x, y, w, fh);
        let lk = field::Look { focused: focused(Part::Field(fld)), high_contrast: look.high_contrast, disabled: f.busy, ..field::Look::default() };
        let caret = !super::fieldstyle::selection_shown(&f.fields[fld as usize].0) && super::caret::on(look.caret_on && lk.focused, r);
        super::fieldstyle::draw(p, pal, r, &mut f.fields[fld as usize].0, lk, look.ring, caret);
        f.parts.push((Part::Field(fld), r));
        if fld == Field::Password {
            let eye = Rect::new(r.right() - 30.0, r.y + 2.0, 24.0, r.h - 4.0);
            if look.hover == Some(Part::ShowPassword) { p.rbox(eye, 4.0, pal.hover); }
            p.icon(if f.show_password { icons::EYE_OFF } else { icons::EYE }, 14.0, eye.cx(), eye.cy(), pal.muted);
            if focused(Part::ShowPassword) && look.ring { mdshared_ui::focus::draw_ring(p, pal, eye, 4.0); }
            f.parts.insert(0, (Part::ShowPassword, eye));
        }
        y += fh;
        if fld == Field::Server {
            let (hint, found) = f.server_hint();
            let inset = if found { 18.0 } else { 0.0 };
            if found { p.icon(icons::CHECK_CIRCLE, 14.0, x + 7.0, y + 13.0, pal.accent); }
            let height = p.paragraph(Face::Ui, m.text_small, x + inset, y + 6.0, w - inset, &hint, pal.muted);
            y += height.max(13.0) + 11.0;
        } else {
            y += 12.0;
        }
    }
    // remember me
    y += 2.0;
    let rr = Rect::new(x - 4.0, y, w + 4.0, 28.0);
    let rr = checkbox::rect(p, rr, "Remember me");
    let cl = ChoiceLook { hovered: look.hover == Some(Part::Remember), pressed: look.pressed == Some(Part::Remember), focused: focused(Part::Remember) && look.ring, disabled: f.busy, high_contrast: look.high_contrast };
    checkbox::draw(p, pal, rr, "Remember me", if f.remember { State::Checked } else { State::Unchecked }, cl);
    f.parts.push((Part::Remember, rr));
    y += 43.0;
    // Sign in
    let b = Rect::new(x, y, w, 36.0);
    let bl = |part: Part| button::Look {
        hovered: look.hover == Some(part), pressed: look.pressed == Some(part), focused: focused(part) && look.ring,
        disabled: f.busy, high_contrast: look.high_contrast, ..button::Look::default()
    };
    button::draw(p, pal, b, if f.busy && f.waiting_for_server.is_none() { "Signing in…" } else { "Sign in" }, button::Kind::Primary, button::Look { default: true, ..bl(Part::SignIn) });
    f.parts.push((Part::SignIn, b));
    y += 54.0;
    // or
    let mid = y + 6.0;
    p.fill(Rect::new(x, mid, w / 2.0 - 18.0, 1.0), pal.line);
    p.fill(Rect::new(x + w / 2.0 + 18.0, mid, w / 2.0 - 18.0, 1.0), pal.line);
    p.text_center(Face::Ui, m.text_small, Rect::new(x, mid - 9.0, w, 18.0), "or", pal.muted);
    y += 27.0;
    let s = Rect::new(x, y, w, 32.0);
    if f.sso_busy {
        // the browser has the sign-in: Cancel gives the form back
        button::draw(p, pal, s, "Cancel", button::Kind::Secondary, button::Look { disabled: false, ..bl(Part::Cancel) });
        f.parts.push((Part::Cancel, s));
    } else {
        // the building icon before the label, the pair centred (the mockup's .btn with an icon)
        let label = "Sign in with single sign-on";
        button::draw(p, pal, s, "", button::Kind::Secondary, bl(Part::Sso));
        let tw = p.measure(Face::Ui, m.text, label);
        let left = s.cx() - (16.0 + 8.0 + tw) / 2.0;
        p.icon(icons::BUILDING, 16.0, left + 8.0, s.cy(), if f.busy { pal.faint } else { pal.muted });
        p.text(Face::Ui, m.text, left + 24.0, s.cy(), label, if f.busy { pal.faint } else { pal.text }, tw + 2.0);
        f.parts.push((Part::Sso, s));
    }
    y += 46.0;
    let link = if f.show_code { "Sign in without a code" } else { "I have a code from my authenticator app" };
    let lw = p.measure(Face::Ui, m.text_small, link);
    let lr = Rect::new(c.cx() - lw / 2.0 - 4.0, y, lw + 8.0, 20.0);
    p.text_center(Face::Ui, m.text_small, lr, link, if look.hover == Some(Part::CodeLink) { pal.text } else { pal.accent });
    if focused(Part::CodeLink) && look.ring { mdshared_ui::focus::draw_ring(p, pal, lr, 4.0); }
    f.parts.push((Part::CodeLink, lr));
    if f.manage_accounts {
        let label = "Manage accounts";
        let w = p.measure(Face::Ui, m.text_small, label) + 8.0;
        let r = Rect::new(c.cx() - w / 2.0, y + 24.0, w, 20.0);
        let ink = if f.busy { pal.faint } else if look.hover == Some(Part::Manage) { pal.text } else { pal.accent };
        p.text_center(Face::Ui, m.text_small, r, label, ink);
        if focused(Part::Manage) && look.ring { mdshared_ui::focus::draw_ring(p, pal, r, 4.0); }
        f.parts.push((Part::Manage, r));
    }
    if let Some(hint) = look.demo_hint {
        p.text_center(Face::Ui, m.text_small, Rect::new(c.x, c.bottom() + 10.0, c.w, 18.0), hint, pal.faint);
    }
}

#[cfg(test)]
mod tests {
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
