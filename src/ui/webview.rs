//! The reader's HTML view (U5, K3): a WebView2 child in the reader pane's slot, made with wry
//! the way the toolkit's `webview_child` example makes it (built hidden as a child, registered
//! with `Cx::register_child_with_bounds`, placed every frame with `Cx::place_child`, parked when
//! its slot scrolls out or a popup covers it, pictured with `Cx::capture_child` for the scrim).
//!
//! The page is the old reader's shell (`mailview::shell_html`): each message is a sandboxed
//! `srcdoc` frame with its own CSP (main.rs `current_page`), shown hidden, revealed once laid out.
//! After the shell loaded, the navigation lock holds: nothing but message frames loads in the
//! view (`mailview::nav_decision`); a link click goes to the window, which applies the click-time
//! policy ([`link_action`]: the browser for web links, the composer for mailto, nothing while the
//! message's links are off).
//!
//! Keys: the page posts the app's single-key shortcuts (`key:show:flags|key`, [`page_key`]); keys
//! with Ctrl, the F keys and Escape come from the controller's `AcceleratorKeyPressed`
//! ([`accel_key`]) and are kept from the page, so F6 leaves the view and the shortcuts work
//! while it has the keyboard.
//!
//! Everything the view says goes to the window through `post::hop` as a [`WebEvent`]; nothing
//! here opens a browser or touches the reader's state itself.
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use mdshared_ui::gfx::Rect;
use mdshared_ui::keys::{KeyName, Mods};

#[cfg(target_os = "linux")]
pub(super) const ENGINE: &str = "WebKitGTK";
#[cfg(target_os = "macos")]
pub(super) const ENGINE: &str = "WKWebView";
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) const ENGINE: &str = "WebView2";

/// The open page's document height (CSS px) as the shell measured it, and the show it belongs to:
/// the reader sizes the body's slot to it, so a short mail ends where its text ends.
static SHOWN: AtomicU64 = AtomicU64::new(0);
static HEIGHT_OF: AtomicU64 = AtomicU64::new(0);
static HEIGHT: AtomicU32 = AtomicU32::new(0);
/// The show that turned out wider than its view (kept for the show: a wide slot must not narrow
/// again when the page then fits it).
static WIDE_OF: AtomicU64 = AtomicU64::new(0);

/// Wry gives device pixels relative to the child. The shell uses logical pixels
/// relative to the application's client area.
#[cfg(any(windows, test))]
fn drop_client_point(at: (i32, i32), origin: (i32, i32), scale: f32, size: (f32, f32)) -> Option<(f32, f32)> {
    let x = (at.0 as f32 + origin.0 as f32) / scale;
    let y = (at.1 as f32 + origin.1 as f32) / scale;
    (x >= 0.0 && y >= 0.0 && x < size.0 && y < size.1).then_some((x, y))
}

/// Whether the page on screen is wider than the body column (it gets the card's inner width in a conversation, the reader's width otherwise).
pub fn page_wide() -> bool { let w = WIDE_OF.load(Ordering::Relaxed); w != 0 && w == SHOWN.load(Ordering::Relaxed) }

/// The page height of the show on screen, once the shell measured it.
pub fn page_height() -> Option<f32> {
    let h = HEIGHT.load(Ordering::Relaxed);
    (h > 0 && HEIGHT_OF.load(Ordering::Relaxed) == SHOWN.load(Ordering::Relaxed)).then_some(h as f32)
}

fn shown(seq: u64) { SHOWN.store(seq, Ordering::Relaxed); }

/// (show on screen, show measured, its height): the automation channel's `reader` probe.
pub fn heights() -> (u64, u64, u32) { (SHOWN.load(Ordering::Relaxed), HEIGHT_OF.load(Ordering::Relaxed), HEIGHT.load(Ordering::Relaxed)) }

/// "s:h:w" from the shell: show `s` measures `h` px, and is wider than its view when `w` is 1.
pub fn parse_measure(spec: &str) -> Option<(u64, f32, bool)> {
    let mut it = spec.split(':');
    let (s, h) = (it.next()?.parse::<u64>().ok()?, it.next()?.parse::<f32>().ok()?);
    let wide = it.next() == Some("1");
    if !h.is_finite() || h < 0.0 { return None; }
    Some((s, h.min(1.0e7), wide))
}

/// The reader's own view measured its show: kept for `page_height` / `page_wide`. Answers the show.
fn measured(spec: &str) -> Option<u64> {
    let (s, h, wide) = parse_measure(spec)?;
    if wide { WIDE_OF.store(s, Ordering::Relaxed); }
    HEIGHT.store(h as u32, Ordering::Relaxed);
    HEIGHT_OF.store(s, Ordering::Relaxed);
    Some(s)
}

/// "wheel:dy" from the shell (a conversation's page passes the wheel on): CSS px down.
pub fn parse_wheel(spec: &str) -> Option<f32> {
    spec.parse::<f32>().ok().filter(|d| d.is_finite()).map(|d| d.clamp(-5000.0, 5000.0))
}

const FILES_TAG: u32 = 1 << 31;
pub fn file_tag(seq: u64) -> u32 { FILES_TAG | (seq as u32 & !FILES_TAG) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileFailure { Clear, Process }

/// What the view tells the window.
#[derive(Clone, Debug, PartialEq)]
pub enum WebEvent {
    FileNavigationFailed(String),
    /// The shell page loaded: the navigation lock holds from now on.
    Shell,
    /// The message frame of show `n` is laid out (reveal it).
    Ready(u64),
    /// Show `n` is on screen.
    Revealed(u64),
    /// Trusted input in the page which may not have a host action.
    Input,
    /// The user scrolled, clicked, selected or focused inside show `n`.
    Engaged(u64),
    /// A conversation HTML card finished rewrapping after a width change and reports the new
    /// vertical offset (CSS px) of the anchored DOM line inside show `n`.
    Anchor(u64, f32),
    /// A shortcut pressed in the page.
    Key { name: KeyName, mods: Mods, repeat: bool },
    /// A link was clicked (or a navigation was refused and wants the browser).
    Link(String),
    /// A web link click the page found worth a question (`mailview` riskLink): its address and
    /// its visible text. [`link_warning`] decides; with no warning it goes as a [`WebEvent::Link`].
    RiskyLink(String, String),
    /// The page's own picture (`CapturePreview`), for request `n`: PNG bytes.
    Preview(u64, Result<Vec<u8>, String>),
    /// A right-click (or Shift+F10, the Menu key) in the message: what is under it, validated
    /// (`body_menu::parse`).
    Body(crate::ui::body_menu::Hit),
    /// The whole text (textContent) of the code block whose app-created Copy code button was
    /// clicked in show `n`, or why none came ("size": too long). The app previews it before copying.
    CopyCode(u64, String, String),
    /// A conversation card's page (`MailWeb::create_card`) measured show `n`: its height (CSS px)
    /// and whether it is wider than its view.
    Height(u64, f32, bool),
    /// The wheel over a page in a conversation, passed on (CSS px down): the conversation scrolls.
    Wheel(f32),
    /// Whether a conversation card's DOM currently holds a non-empty text selection in show `n`.
    Selection(u64, bool),
    /// A page made ahead (`warm.rs`, the shell's `prep`) is laid out: its number, its height (CSS
    /// px) and whether it is wider than its view.
    Prepped(u64, f32, bool),
    /// Show `n` asked for a kept page the view does not have: it was made as a new one.
    Miss(u64),
    /// A kept page went on screen ahead of the header (`__bb.front`) and a frame with it has been
    /// drawn (true), or it could not (false: nothing changed).
    Fronted(u64, bool),
    /// The page on screen ahead of its header could not be swapped back for the open message's
    /// kept frame (`__bb.unfront`): that page is to be made again.
    Unfronted,
}

impl WebEvent {
    pub(super) fn is_user_input(&self) -> bool {
        matches!(self, Self::Input | Self::Key { .. } | Self::Body(_) | Self::Link(_) | Self::RiskyLink(..) | Self::CopyCode(..))
    }

    pub(super) fn blocked_by_code_preview(&self, preview_open: bool) -> bool {
        preview_open && matches!(self, Self::Key { .. } | Self::Wheel(_) | Self::Body(_) | Self::Link(_) | Self::RiskyLink(..) | Self::CopyCode(..))
    }
}

#[cfg(test)]
#[test]
fn copy_code_blocks_webview_input_but_still_allows_frame_updates() {
    for key in [KeyName::Space, KeyName::Enter, KeyName::Tab, KeyName::Char('c'), KeyName::F(6)] {
        let event = WebEvent::Key { name: key, mods: Mods::default(), repeat: false };
        assert!(!event.blocked_by_code_preview(false));
        assert!(event.blocked_by_code_preview(true));
    }
    assert!(WebEvent::Wheel(80.0).blocked_by_code_preview(true));
    assert!(WebEvent::CopyCode(1, "other".into(), String::new()).blocked_by_code_preview(true));
    assert!(!WebEvent::Revealed(1).blocked_by_code_preview(true));
}

/// What a click on a link does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkAct {
    /// Opens in the browser.
    Browser(String),
    /// Opens the composer with this mailto: link.
    Compose(String),
    Calendar(String),
    /// Nothing (the message's links are off, or the scheme is not one we follow).
    Refuse,
}

/// The click-time link policy (OLD mailview new-window handler): with the message's links off
/// (reported as phishing) nothing opens; a web link goes to the browser, a mailto: link to the
/// composer, anything else nowhere.
pub fn link_action(url: &str, links_off: bool) -> LinkAct {
    if links_off { return LinkAct::Refuse; }
    let u = url.trim();
    let l = u.to_ascii_lowercase();
    if l.starts_with("http://") || l.starts_with("https://") { return LinkAct::Browser(u.to_string()); }
    if crate::mailto::parse(u).is_some() { return LinkAct::Compose(u.to_string()); }
    if crate::protocol_links::feed(u).is_some() { return LinkAct::Calendar(u.into()); }
    LinkAct::Refuse
}

/// A `riskylink:` payload: `[url, text]`, both bounded.
#[cfg(any(windows, target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader")), test))]
fn risky_link(json: &str) -> Option<WebEvent> {
    if json.len() > 64 * 1024 { return None; }
    let v: Vec<String> = serde_json::from_str(json).ok()?;
    let [url, text] = <[String; 2]>::try_from(v).ok()?;
    (url.len() <= 32 * 1024).then(|| WebEvent::RiskyLink(url, text.chars().take(300).collect()))
}

/// Why a web link deserves a question before it opens (Z31/F39), or None. `text` is the link's
/// visible text. Asked when the address has a user name (`https://paypal.com@evil.example`),
/// a punycode label (`xn--`, look-alike letters), or when the text is itself an address whose
/// registered name differs from the link's. Gives the real host and the reason.
pub fn link_warning(url: &str, text: &str) -> Option<(String, &'static str)> {
    let u = reqwest::Url::parse(url.trim()).ok()?;
    if !matches!(u.scheme(), "http" | "https") { return None; }
    let host = u.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    if !u.username().is_empty() || u.password().is_some() {
        return Some((host, "Its address starts with a user name that can look like a site's name."));
    }
    if host.split('.').any(|l| l.starts_with("xn--")) {
        return Some((host, "Its address uses letters that can look like familiar ones (xn--)."));
    }
    let shown = shown_host(text)?;
    (registrable(&shown) != registrable(&host)).then_some((host, "The link's text shows a different address."))
}

/// The registered name of a host (`mail.example.co.uk` gives `example.co.uk`); an IP stays whole.
fn registrable(host: &str) -> String {
    let host = host.trim_end_matches('.');
    if host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[') { return host.to_string(); }
    let labels: Vec<&str> = host.split('.').collect();
    let keep = crate::ui::body_menu::registrable_labels(&labels);
    labels[labels.len() - keep..].join(".")
}

/// The host a link's visible text names, when the text is an address: a scheme, `www.`, or a
/// bare name ending in a common or two-letter country suffix (so "report.pdf" is not one).
fn shown_host(text: &str) -> Option<String> {
    const COMMON: &[&str] = &["com", "net", "org", "edu", "gov", "mil", "int", "info", "biz", "io", "app", "dev", "online", "site", "shop", "store", "xyz", "top", "club", "bank", "link", "live", "cloud", "tech", "email"];
    let t = text.trim().trim_start_matches('<').trim_end_matches(['>', '.', ',', ')']).to_lowercase();
    if t.is_empty() || t.chars().any(char::is_whitespace) { return None; }
    let (schemed, rest) = match t.strip_prefix("https://").or_else(|| t.strip_prefix("http://")) {
        Some(r) => (true, r),
        None => (false, t.as_str()),
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    // text with a user name, or a mail address, is not read as a site
    if authority.contains('@') { return None; }
    let host = authority.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map_or(authority, |(h, _)| h);
    let host = idna::domain_to_ascii(host).ok()?.trim_end_matches('.').to_string();
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 || labels.iter().any(|l| l.is_empty()) { return None; }
    if host.parse::<std::net::IpAddr>().is_ok() { return Some(host); }
    let tld = labels[labels.len() - 1];
    let named = tld.chars().all(|c| c.is_ascii_alphabetic()) || tld.starts_with("xn--");
    let site = schemed || host.starts_with("www.") || (named && (tld.len() == 2 || COMMON.contains(&tld)));
    (named && site).then_some(host)
}

#[test]
fn review_short_country_domains_allow_their_own_subdomains() {
    for (text, url) in [("dhl.de", "https://www.dhl.de/x"), ("web.de", "https://click.web.de/x"),
        ("ing.nl", "https://www.ing.nl"), ("gmx.de", "https://news.gmx.de/"), ("sbb.ch", "https://m.sbb.ch/")] {
        assert!(link_warning(url, text).is_none());
    }
    assert!(link_warning("https://one.co.fr/", "two.co.fr").is_some());
    assert!(link_warning("https://one.duckdns.org/", "two.duckdns.org").is_some());
}

#[cfg(test)]
#[test]
fn deceptive_links_are_asked_about() {
    let w = |u, t| link_warning(u, t).map(|(h, _)| h);
    // text naming another site
    assert_eq!(w("https://evil.example.ru/login", "https://www.paypal.com/signin"), Some("evil.example.ru".into()));
    assert_eq!(w("https://evil.example.ru/login", "paypal.com"), Some("evil.example.ru".into()));
    assert_eq!(w("https://paypal.com.evil.ru/", "www.paypal.com"), Some("paypal.com.evil.ru".into()));
    // the same registered name (another subdomain) is fine
    assert_eq!(w("https://click.mail.paypal.com/x?y", "www.paypal.com"), None);
    assert_eq!(w("https://shop.example.co.uk/", "example.co.uk"), None);
    assert!(w("https://one.co.fr/", "two.co.fr").is_some());
    assert!(w("https://one.duckdns.org/", "two.duckdns.org").is_some());
    // a user name, look-alike letters
    assert_eq!(w("https://www.paypal.com@evil.example/", "Sign in"), Some("evil.example".into()));
    assert_eq!(w("https://xn--pypal-4ve.com/", "PayPal"), Some("xn--pypal-4ve.com".into()));
    // plain text, a file name, a mail address: no question
    assert_eq!(w("https://evil.example/", "Click here"), None);
    assert_eq!(w("https://evil.example/", "report.pdf"), None);
    assert_eq!(w("https://evil.example/", "help@paypal.com"), None);
    assert_eq!(w("mailto:a@b.example", "paypal.com"), None);
    // the payload is read whole or not at all
    assert_eq!(risky_link(r#"["https://a.example/","t"]"#), Some(WebEvent::RiskyLink("https://a.example/".into(), "t".into())));
    assert_eq!(risky_link(r#"["https://a.example/"]"#), None);
}

/// A top-level navigation of the view: whether it may load, and the link it hands the window
/// instead (`mailview::nav_decision` under the lock; a refused web link still opens in the
/// browser, unless the links are off).
pub fn navigation(url: &str, locked: bool, links_off: bool) -> (bool, Option<String>) {
    match crate::mailview::nav_decision(url, locked) {
        crate::mailview::Nav::Allow => (true, None),
        crate::mailview::Nav::Browser if links_off => (false, None),
        crate::mailview::Nav::Browser => (false, Some(url.trim().to_string())),
        crate::mailview::Nav::Cancel => (false, None),
    }
}

/// "show:0|1" from a card shell's `selectionchange`: non-empty DOM selection state.
#[cfg(any(windows, target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader")), test))]
pub(crate) fn parse_selection(spec: &str) -> Option<(u64, bool)> {
    let (show, flag) = page_input(spec)?;
    if show == 0 { return None; }
    match flag {
        "0" => Some((show, false)),
        "1" => Some((show, true)),
        _ => None,
    }
}

#[cfg(test)]
#[test]
fn page_input_keeps_the_source_show_separate_from_the_payload() {
    assert_eq!(page_input("7:https://example.test/path"), Some((7, "https://example.test/path")));
    assert_eq!(page_input("4:s|ArrowUp"), Some((4, "s|ArrowUp")));
    assert_eq!(page_input("s|ArrowUp"), None);
    assert_eq!(parse_selection("7:1"), Some((7, true)));
    assert_eq!(parse_selection("7:0"), Some((7, false)));
    assert_eq!(parse_selection("0:1"), None);
    assert_eq!(parse_selection("7:yes"), None);
}

/// A key the page posted (`flags|key`: c Ctrl, s Shift, a Alt, r repeat).
pub fn page_key(spec: &str) -> Option<WebEvent> {
    let (flags, key) = spec.split_once('|')?;
    let name = match key {
        "Escape" => KeyName::Escape,
        "Delete" => KeyName::Delete,
        "F5" => KeyName::F(5),
        "F9" => KeyName::F(9),
        // a conversation's page passes its scroll keys on (the reader scrolls it)
        "ArrowLeft" if flags.contains('a') => KeyName::Left,
        "ArrowUp" => KeyName::Up,
        "ArrowDown" => KeyName::Down,
        "PageUp" => KeyName::PageUp,
        "PageDown" => KeyName::PageDown,
        "Home" => KeyName::Home,
        "End" => KeyName::End,
        " " => KeyName::Space,
        k if k.chars().count() == 1 => KeyName::Char(k.chars().next()?),
        _ => return None,
    };
    let mods = Mods { ctrl: flags.contains('c'), shift: flags.contains('s'), alt: flags.contains('a'), ..Mods::default() };
    Some(WebEvent::Key { name, mods, repeat: flags.contains('r') })
}

/// The shell identifies the show that produced an input, before it is queued to the window.
#[cfg(any(windows, target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader")), test))]
fn page_input(spec: &str) -> Option<(u64, &str)> {
    let (show, payload) = spec.split_once(':')?;
    Some((show.parse().ok()?, payload))
}

fn page_code(json: &str) -> Option<WebEvent> {
    if json.len() > 1024 * 1024 { return None; }
    let v: Vec<serde_json::Value> = serde_json::from_str(json).ok()?;
    let seq = v.first()?.as_u64()?;
    let text = v.get(1)?.as_str()?.to_string();
    // why the page posted no text ("size": past what it posts)
    let why: String = v.get(2).and_then(|w| w.as_str()).unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric()).take(16).collect();
    // an empty block too: the preview says it is empty
    (seq > 0 && text.len() <= 512 * 1024).then_some(WebEvent::CopyCode(seq, text, why))
}

/// A key WebView2 raised as an accelerator (virtual key `vk`, the modifiers held): the window's
/// key when the window takes it (and the page then never sees it). The F keys (F6 leaves the
/// view), Escape, and Ctrl with a letter or digit are taken, except the page's own editing keys
/// (copy, select all, cut, paste, undo, redo: the selection in the message is the page's).
pub fn accel_key(vk: u32, ctrl: bool, shift: bool, alt: bool) -> Option<(KeyName, Mods)> {
    let mods = Mods { ctrl, shift, alt, ..Mods::default() };
    let name = match vk {
        0x1B => KeyName::Escape,
        0x25 if alt && !ctrl && !shift => KeyName::Left,
        0x70..=0x7B => KeyName::F((vk - 0x6F) as u8),
        0x2E if ctrl || shift || alt => KeyName::Delete,
        // Cmd+[ is Back to the list on a Mac (VK_OEM_4 / VK_OEM_6); elsewhere they stay the page's
        // (Ctrl+ğ / Ctrl+ü on a Turkish layout, the PDF viewer's rotate keys)
        0xDB if mdshared_ui::keys::MAC && ctrl && !alt && !shift => KeyName::Char('['),
        0xDD if mdshared_ui::keys::MAC && ctrl && !alt && !shift => KeyName::Char(']'),
        0x41..=0x5A | 0x30..=0x39 if ctrl && !alt => {
            let c = char::from_u32(vk)?.to_ascii_lowercase();
            if matches!(c, 'c' | 'a' | 'x' | 'v' | 'z' | 'y') { return None; }
            KeyName::Char(c)
        }
        _ => return None,
    };
    Some((name, mods))
}

/// [`accel_key`] for a key the window got itself, by its name: a Servo page has no window of its
/// own, so the window passes it every key but these, the window's own shortcuts.
#[cfg_attr(not(feature = "servo-reader"), allow(dead_code))]
pub fn accel_of(name: &KeyName, mods: Mods) -> Option<(KeyName, Mods)> {
    let (ctrl, shift, alt) = (mods.ctrl, mods.shift, mods.alt);
    let out = Mods { ctrl, shift, alt, ..Mods::default() };
    let name = match *name {
        KeyName::Escape => KeyName::Escape,
        KeyName::Left if alt && !ctrl && !shift => KeyName::Left,
        KeyName::F(n @ 1..=12) => KeyName::F(n),
        KeyName::Delete if ctrl || shift || alt => KeyName::Delete,
        KeyName::Char(c @ ('[' | ']')) if mdshared_ui::keys::MAC && ctrl && !alt && !shift => KeyName::Char(c),
        KeyName::Char(c) if ctrl && !alt && c.is_ascii_alphanumeric() => {
            let c = c.to_ascii_lowercase();
            if matches!(c, 'c' | 'a' | 'x' | 'v' | 'z' | 'y') { return None; }
            KeyName::Char(c)
        }
        _ => return None,
    };
    Some((name, out))
}

#[cfg(test)]
#[test]
fn the_window_keeps_the_same_shortcuts_from_a_servo_page_as_from_webview2() {
    let named = |vk: u32| -> Option<KeyName> {
        Some(match vk {
            0x1B => KeyName::Escape,
            0x25 => KeyName::Left,
            0x2E => KeyName::Delete,
            0x70..=0x7B => KeyName::F((vk - 0x6F) as u8),
            0x30..=0x39 | 0x41..=0x5A => KeyName::Char(char::from_u32(vk)?.to_ascii_lowercase()),
            0x0D => KeyName::Enter,
            0x09 => KeyName::Tab,
            0x20 => KeyName::Space,
            0x21 => KeyName::PageUp,
            0x22 => KeyName::PageDown,
            0x26 => KeyName::Up,
            0x28 => KeyName::Down,
            _ => return None,
        })
    };
    for vk in 0..=0xFFu32 {
        let Some(name) = named(vk) else { continue };
        for bits in 0..8u8 {
            let (ctrl, shift, alt) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
            let mods = Mods { ctrl, shift, alt, ..Mods::default() };
            assert_eq!(accel_of(&name, mods), accel_key(vk, ctrl, shift, alt), "{name:?} {mods:?}");
        }
    }
}

/// File previews own horizontal navigation even when WebView2 has the keyboard.
pub fn file_accel_key(vk: u32, ctrl: bool, shift: bool, alt: bool, app_undo: bool) -> Option<(KeyName, Mods)> {
    let mods = Mods { ctrl, shift, alt, ..Mods::default() };
    if app_undo && vk == 0x5A && preview_undo_key(&KeyName::Char('z'), mods) {
        return Some((KeyName::Char('z'), mods));
    }
    if !ctrl && !shift && !alt {
        match vk {
            0x25 => return Some((KeyName::Left, Mods::default())),
            0x27 => return Some((KeyName::Right, Mods::default())),
            _ => {}
        }
    }
    if alt && vk == 0x25 { return None; }
    accel_key(vk, ctrl, shift, alt)
}

pub fn preview_undo_key(name: &KeyName, mods: Mods) -> bool {
    matches!(name, KeyName::Char('z' | 'Z')) && mods.ctrl && !mods.shift && !mods.alt
}

/// What a new show of the page has under it while it lays out and fades in (`mailview.rs`
/// SHELL_JS `away`, `over`, `keep`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Under {
    /// Another message: the one on screen goes from view at once, so the page's own ground shows
    /// until the new one is laid out, and it fades in from that, never over the message before.
    Ground,
    /// The same message shown again (images allowed, a conversation's fill): it stays under the
    /// new frame, which fades in over it.
    Same,
    /// The same message in new colours: as `Same`, and the new frame takes its scroll position.
    Keep,
    /// Another message whose page the view keeps as this number (`warm.rs`): swapped in, at once
    /// when it is laid out, over the message on screen. Should the view not have it after all, the
    /// page is made as for `Ground` (and the view says `miss`).
    SwapIn(u64),
}

impl Under {
    /// What the page needs on screen under a show of `next`, when it showed `shown` last: only the
    /// same message (both known) may stay under it.
    pub fn of(shown: Option<&str>, next: Option<&str>) -> Under {
        match (shown, next) { (Some(a), Some(b)) if a == b => Under::Same, _ => Under::Ground }
    }

    /// The shell's call after `window.__bb.show(..)`, in the same script (no frame between them).
    pub fn suffix(self) -> &'static str {
        match self { Under::Ground | Under::SwapIn(_) => "", Under::Same => ";window.__bb.over()", Under::Keep => ";window.__bb.keep()" }
    }

    /// What comes before `window.__bb.show(..)` in show `seq`'s script: a kept page is swapped in
    /// instead, and only a view that does not have it goes on to the show.
    pub fn prefix(self, seq: u64, bg: &str) -> String {
        match self {
            Under::SwapIn(pid) => format!("window.__bb.swap({seq},{pid},{})||", serde_json::Value::from(bg)),
            _ => String::new(),
        }
    }
}

/// A script that shows a page (a show, or a kept page swapped in with the show after it): a later
/// one replaces one still waiting for the shell.
pub fn is_show_script(js: &str) -> bool { js.starts_with("window.__bb.show(") || js.starts_with("window.__bb.swap(") }

/// The page show `seq` is known to measure before it shows (a kept page, `warm.rs`): the reader
/// sizes its slot to it at once, not a frame after the page reports it.
pub fn premeasure(seq: u64, h: f32, wide: bool) {
    if !h.is_finite() || h <= 0.0 { return; }
    if wide { WIDE_OF.store(seq, Ordering::Relaxed); } else if WIDE_OF.load(Ordering::Relaxed) == seq { WIDE_OF.store(0, Ordering::Relaxed); }
    HEIGHT.store(h.min(1.0e7) as u32, Ordering::Relaxed);
    HEIGHT_OF.store(seq, Ordering::Relaxed);
}

/// What a show sends for a kept page laid out (`Under::SwapIn`): not its document, which the view
/// has, but a stand-in that says the same of remote content (`mailview::page_allows_remote`, which
/// Servo's gate follows). Shown only if the view does not have the page after all, and then
/// replaced at once (`WebEvent::Miss`).
pub fn kept_stub(remote: bool) -> &'static str {
    if remote {
        "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src https: data:\">"
    } else {
        "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'\">"
    }
}

/// `prepped:pid:h:w` from the shell: page `pid` made ahead is laid out, `h` px tall, wider than
/// its view when `w` is 1.
pub fn parse_prepped(spec: &str) -> Option<WebEvent> {
    let mut it = spec.split(':');
    let pid = it.next()?.parse::<u64>().ok()?;
    let h = it.next()?.parse::<f32>().ok().filter(|h| h.is_finite() && *h >= 0.0)?;
    Some(WebEvent::Prepped(pid, h.min(1.0e7), it.next() == Some("1")))
}

/// `fronted:pid:1` (or `:0`) from the shell (`WebEvent::Fronted`).
pub fn parse_fronted(spec: &str) -> Option<WebEvent> {
    let (pid, ok) = spec.split_once(':')?;
    Some(WebEvent::Fronted(pid.parse().ok()?, ok == "1"))
}

/// The page as the view's engine is given it: Servo's has its remote sources moved aside when its
/// policy lets none in (`servo::page`), the system engines' is as it is.
pub fn engine_page(html: &str, servo: bool) -> std::borrow::Cow<'_, str> {
    #[cfg(feature = "servo-reader")]
    if servo { return servo::page(html).0; }
    let _ = servo;
    std::borrow::Cow::Borrowed(html)
}

/// How the view is placed in a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place { Shown, Parked, Hidden }

impl Default for Place { fn default() -> Self { Self::Hidden } }

/// Where the view goes: hidden with nothing to show, parked (alive, off the window) when its slot
/// is too small, scrolled out or covered by a popup, else shown.
pub fn placement(slot: Rect, has_page: bool, covered: bool) -> Place {
    if !has_page { return Place::Hidden; }
    if covered || slot.w < 24.0 || slot.h < 24.0 { return Place::Parked; }
    Place::Shown
}

/// Whether a captured picture is all black (`PrintWindow` of a covered or occluded
/// compositor child): then the fallback (`CapturePreview`) is used.
pub fn all_black(rgba: &[u8]) -> bool {
    rgba.chunks_exact(4).step_by(7).all(|p| p[0] < 4 && p[1] < 4 && p[2] < 4)
}

/// A frame of the page may only (re)load the message's own `srcdoc` (or start blank); any other
/// frame navigation (a shadow-root link, a form, a redirect) is cancelled.
pub fn frame_navigation_allowed(url: &str) -> bool {
    matches!(url.trim().to_ascii_lowercase().as_str(), "about:srcdoc" | "about:blank")
}

/// The colour under the Files preview's page until the document has drawn: the host fills the
/// slot with it and the view's own background is it (R5). A page draws on `mailview::FILE_BG`
/// (white); WebView2's PDF viewer draws a #e6e6e6 frame first (then its own dark backdrop under
/// the white pages), so a PDF waits on that colour and its first frame is no flash.
pub const PDF_STAGE_BG: &str = "#e6e6e6";

/// `PDF_STAGE_BG` for a PDF, the page's own white for a document.
pub fn file_stage_bg(pdf: bool) -> &'static str { if pdf { PDF_STAGE_BG } else { crate::mailview::FILE_BG } }

/// `#rrggbb` (a page colour, `mailview::reader_bg`) as RGB; a mid dark grey for anything else.
pub fn rgb_of(hex: &str) -> [u8; 3] {
    let h = hex.trim().trim_start_matches('#');
    let byte = |i: usize| h.get(i..i + 2).and_then(|b| u8::from_str_radix(b, 16).ok());
    match (h.len() >= 6, byte(0), byte(2), byte(4)) {
        (true, Some(r), Some(g), Some(b)) => [r, g, b],
        _ => [32, 32, 32],
    }
}

/// The view's own background (what shows before its page has drawn): opaque `hex`.
#[cfg(any(windows, target_os = "macos", all(target_os = "linux", feature = "linux-web")))]
fn rgba_of(hex: &str) -> (u8, u8, u8, u8) { let [r, g, b] = rgb_of(hex); (r, g, b, 255) }

/// Monotonic generation counter for main reader views (`tag == 0`): carried through async UI
/// callbacks so events from a retired reader are dropped instead of mutating its replacement
/// (SL-16).
static READER_GEN: AtomicU64 = AtomicU64::new(1);

/// Allocates a fresh nonzero reader generation.
pub fn next_reader_gen() -> u64 {
    READER_GEN.fetch_add(1, Ordering::Relaxed)
}

/// What view `tag` said goes to the window: the reader's own view is 0, a conversation card's
/// page has its own number (`window/thread_web.rs`).
#[cfg(any(windows, target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader"))))]
#[allow(dead_code)]
fn send_from(tag: u32, ev: WebEvent) { send_input_for(tag, 0, 0, ev); }

#[cfg(any(windows, target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader"))))]
fn send_from_for(tag: u32, reader_gen: u64, ev: WebEvent) { send_input_for(tag, reader_gen, 0, ev); }

#[cfg(any(windows, target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader"))))]
#[allow(dead_code)]
fn send_input(tag: u32, show: u64, ev: WebEvent) { send_input_for(tag, 0, show, ev); }

#[cfg(any(windows, target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader"))))]
fn send_input_for(tag: u32, reader_gen: u64, show: u64, ev: WebEvent) {
    match tag {
        0 => crate::ui::post::hop(move |sh, cx| sh.web_event_for(cx, reader_gen, ev)),
        tag if tag & FILES_TAG != 0 => crate::ui::post::hop(move |sh, cx| sh.files_web_event(cx, tag, ev)),
        _ => crate::ui::post::hop(move |sh, cx| sh.card_web_event(cx, tag, show, ev)),
    };
}


#[cfg(any(test, windows, target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader"))))]
fn parse_engaged(s: &str) -> Option<WebEvent> {
    s.strip_prefix("engaged:").and_then(|n| n.parse().ok()).map(WebEvent::Engaged)
}

#[cfg(any(test, windows, target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader"))))]
fn parse_anchor(s: &str) -> Option<WebEvent> {
    let (seq, y) = s.strip_prefix("anchor:")?.split_once(':')?;
    let seq = seq.parse().ok()?;
    let y: f32 = y.parse().ok()?;
    (y.is_finite() && y >= 0.0).then_some(WebEvent::Anchor(seq, y))
}

#[cfg(any(windows, target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader"))))]
#[allow(dead_code)]
fn receive_page(tag: u32, b: &str, stamped_links: bool, revealed: impl Fn(u64)) {
    receive_page_for(tag, 0, b, stamped_links, revealed);
}

#[cfg(any(windows, target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader"))))]
fn receive_page_for(tag: u32, reader_gen: u64, b: &str, stamped_links: bool, revealed: impl Fn(u64)) {
    let ev = if b == "shell" { Some(WebEvent::Shell) }
        // `ready:n:colour`: the page's own background comes with it (a layer's ground, `win_layer.rs`)
        else if let Some(n) = b.strip_prefix("ready:") { parse_ready(n).map(|(n, _)| WebEvent::Ready(n)) }
        else if let Some(n) = b.strip_prefix("revealed:") {
            n.parse().ok().map(|n| {
                revealed(n);
                WebEvent::Revealed(n)
            })
        }
        // a card's page keeps its own height
        else if let (true, Some(m)) = (tag != 0, b.strip_prefix("height:").or_else(|| b.strip_prefix("resize:"))) {
            parse_measure(m).map(|(s, h, w)| WebEvent::Height(s, h, w))
        }
        // the first height comes before `revealed`; a later one (images, a resize) redraws
        else if let Some(m) = b.strip_prefix("height:") { measured(m); None }
        else if let Some(m) = b.strip_prefix("resize:") { measured(m).map(WebEvent::Revealed) }
        else if let (0, Some(p)) = (tag, b.strip_prefix("prepped:")) { parse_prepped(p) }
        else if let (0, Some(n)) = (tag, b.strip_prefix("miss:")) { n.parse().ok().map(WebEvent::Miss) }
        else if let (0, Some(f)) = (tag, b.strip_prefix("fronted:")) { parse_fronted(f) }
        else if tag == 0 && b == "unfronted:0" { Some(WebEvent::Unfronted) }
        else if b == "input" { Some(WebEvent::Input) }
        else if let Some(ev) = parse_engaged(b) { Some(ev) }
        else if let Some(ev) = parse_anchor(b) { Some(ev) }
        else if let Some(k) = b.strip_prefix("key:") {
            if let Some((show, key)) = page_input(k) {
                if let Some(event) = page_key(key) { send_input_for(tag, reader_gen, show, event); }
            }
            None
        }
        else if let (true, Some(u)) = (stamped_links || (tag != 0 && tag & FILES_TAG == 0), b.strip_prefix("link:")) {
            if let Some((show, url)) = page_input(u) {
                send_input_for(tag, reader_gen, show, WebEvent::Link(url.into()));
            }
            None
        }
        else if let Some(r) = b.strip_prefix("riskylink:") {
            if let Some((show, ev)) = page_input(r).and_then(|(show, j)| risky_link(j).map(|ev| (show, ev))) {
                // with its text: a mail attachment's preview asks about it (`files_web_event`)
                send_input_for(tag, reader_gen, show, ev);
            }
            None
        }
        else if let Some(j) = b.strip_prefix("ctx:") { crate::ui::body_menu::parse(j).map(WebEvent::Body) }
        else if let Some(j) = b.strip_prefix("code:") { page_code(j) }
        else if let Some(d) = b.strip_prefix("wheel:") { parse_wheel(d).map(WebEvent::Wheel) }
        else if let Some(s) = b.strip_prefix("sel:") {
            if let Some((show, on)) = parse_selection(s) {
                send_input(tag, show, WebEvent::Selection(show, on));
            }
            None
        }
        else { None };
    if let Some(ev) = ev { send_from_for(tag, reader_gen, ev); }
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::MailWeb;

/// macOS: a page drawn by Servo as an AppKit composition layer (`mac_servo.rs`).
#[cfg(all(target_os = "macos", feature = "servo-reader"))]
pub mod mac_servo;

#[cfg(all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader")))]
mod linux;
#[cfg(all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader")))]
pub use linux::MailWeb;

/// Linux: a page drawn by Servo as a pixel composition layer (`linux_servo.rs`).
#[cfg(all(target_os = "linux", feature = "servo-reader"))]
pub mod linux_servo;

pub mod layer_input;

/// Servo as the pages' engine, opt in (docs/SERVO-READER-PLAN.md).
#[cfg(feature = "servo-reader")]
pub mod servo;
pub use layer_input::parse_ready;

/// The message pages the reader's view keeps to show again at once (c18-switch-speed).
pub mod warm;

/// Windows: the pages as composition layers (`win_layer.rs`).
#[cfg(windows)]
pub mod win_layer;

/// Windows: a page drawn by Servo as a composition layer (`win_servo.rs`).
#[cfg(all(windows, feature = "servo-reader"))]
pub mod win_servo;

/// The Files preview's documents (Windows: wry's custom protocol, or the layer's own filter).
#[cfg(windows)]
const FILE_ORIGIN: &str = "https://mdmail-file.localhost";

/// Whether the message pages are requested to use Servo (feature `servo-reader`: asked for,
/// and the engine has not failed or timed out). Use [`servo_ready`] before skipping async
/// system-engine startup so Windows does not stall while Servo initializes off-thread (SL-09).
pub fn servo_pages() -> bool {
    #[cfg(feature = "servo-reader")]
    { servo::wanted() }
    #[cfg(not(feature = "servo-reader"))]
    { false }
}

/// Whether Servo is both requested and finished off-thread initialization (ready to create
/// views immediately).
pub fn servo_ready() -> bool {
    #[cfg(feature = "servo-reader")]
    { servo::wanted() && servo::is_ready() }
    #[cfg(not(feature = "servo-reader"))]
    { false }
}

/// Whether Servo is requested and currently initializing off the UI thread (transient state,
/// never stored as a permanent error: SL-10).
pub fn servo_starting() -> bool {
    #[cfg(feature = "servo-reader")]
    { servo::wanted() && servo::is_starting() }
    #[cfg(not(feature = "servo-reader"))]
    { false }
}

/// For the automation's `reader` probe: Servo's state ("servo", "servo untried", "servo failed:
/// why"), or None when the build has no Servo.
pub fn servo_status() -> Option<String> {
    #[cfg(feature = "servo-reader")]
    { Some(servo::status()) }
    #[cfg(not(feature = "servo-reader"))]
    { None }
}

/// Whether the pages are composition layers now: menus and dialogs draw over them, nothing is
/// parked, and the window gives them the pointer.
pub fn layers_active() -> bool {
    #[cfg(windows)]
    { win_layer::active() }
    #[cfg(all(not(windows), feature = "servo-reader"))]
    { servo::layers_active() }
    #[cfg(not(any(windows, feature = "servo-reader")))]
    { false }
}

#[cfg(windows)]
pub use imp::MailWeb;

#[cfg(windows)]
mod imp {
    use super::{next_reader_gen, send_from, send_from_for, send_input_for, FileFailure, FILES_TAG, FILE_ORIGIN, WebEvent};
    use super::win_layer::{self, LayerWeb};
    use crate::ui::{post, window::file_drop::DropSource, Msg};
    use mdshared_ui::child_window::{CaptureSource, DeviceBounds, Id as ChildId, SetBounds, Visibility};
    use mdshared_ui::cursor::Cursor;
    use mdshared_ui::gfx::{Painter, Rect};
    use mdshared_ui::host::Cx;
    use std::cell::Cell;
    use std::num::NonZeroIsize;
    use std::rc::{Rc, Weak};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
    use windows::Win32::UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetForegroundWindow, IsChild, SetWindowPos,
        SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    };
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2Environment,
        ICoreWebView2AcceleratorKeyPressedEventArgs, ICoreWebView2Controller, ICoreWebView2Settings2, ICoreWebView2_4, ICoreWebView2_13, COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK, COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT, COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
        COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN, COREWEBVIEW2_PHYSICAL_KEY_STATUS,
        COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED, COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE,
    };
    use webview2_com::{take_pwstr, AcceleratorKeyPressedEventHandler, CapturePreviewCompletedHandler, DownloadStartingEventHandler, NavigationCompletedEventHandler, NavigationStartingEventHandler, ProcessFailedEventHandler, WebResourceRequestedEventHandler};
    use windows::core::{Interface, HSTRING, PWSTR};
    use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
    use windows::Win32::System::Com::{IStream, STATFLAG_NONAME, STREAM_SEEK_SET};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle, Win32WindowHandle};
    use wry::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize};
    use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

    /// The host's bounds and visibility, passed on to wry so the WebView2 controller follows its
    /// container (the example's adapter).
    struct WryBounds {
        webview: Weak<WebView>,
        file: bool,
        visible: Cell<bool>,
    }

    impl SetBounds for WryBounds {
        fn set_device_bounds(&self, b: DeviceBounds) -> bool {
            self.webview.upgrade().is_some_and(|w| {
                w.set_bounds(wry::Rect { position: PhysicalPosition::new(b.x, b.y).into(), size: PhysicalSize::new(b.width as u32, b.height as u32).into() }).is_ok()
            })
        }

        fn set_visible(&self, shown: bool) {
            let Some(w) = self.webview.upgrade() else { return };
            if !self.file { let _ = w.set_visible(shown); return; }
            let hwnd = HWND(w.hwnd().0 as _);
            let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER
                | if shown { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
            // wry's set_visible uses SW_SHOW, which can activate the containing window.
            // Only the host's applied placement reaches this adapter.
            unsafe {
                if SetWindowPos(hwnd, None, 0, 0, 0, 0, flags).is_ok()
                    && w.controller().SetIsVisible(shown).is_ok() {
                    self.visible.set(shown);
                }
            }
        }
    }

    #[derive(Clone)]
    enum FileSurface { Empty, Clearing(Instant), Failed(FileFailure), Document, Pdf(Arc<Vec<u8>>) }

    struct FileContent {
        generation: u64,
        surface: FileSurface,
        url: String,
        navigation: Option<u64>,
        /// A document's page may fetch http and https subresources (its CSP still decides
        /// which): a file in Files under the reader's policy. Never a mail attachment's.
        remote: bool,
    }

    impl Default for FileContent {
        fn default() -> Self { Self { generation: 0, surface: FileSurface::Empty, url: String::new(), navigation: None, remote: false } }
    }

    type FileView = Mutex<FileContent>;

    impl FileContent {
        fn tag(&self) -> u32 { super::file_tag(self.generation) }
        fn document(&self) -> bool { matches!(self.surface, FileSurface::Document) }
        /// Whether a request for `uri` is served: the preview's own file, or (only for a document
        /// that may load remote content) an http or https subresource once the page is ready.
        fn serves(&self, uri: &str, ready: bool) -> bool {
            let internal = !self.url.is_empty() && uri == self.url;
            let web_resource = uri.starts_with("http://") || uri.starts_with("https://");
            internal || (web_resource && self.document() && self.remote && ready)
        }
        fn allows_navigation(&self, url: &str) -> bool {
            if matches!(self.surface, FileSurface::Failed(_)) { return false; }
            if self.url.is_empty() { url == "about:blank" } else { url == self.url }
        }
        /// Whether `url`, a navigation or new window the preview does not load, is a link
        /// clicked in a PDF: it goes through the app as a document's link does. Never one of
        /// the preview's own pages (an old file's late load is no link to open).
        fn pdf_link(&self, url: &str) -> bool {
            let l = url.trim().to_ascii_lowercase();
            matches!(self.surface, FileSurface::Pdf(_)) && !self.allows_navigation(url)
                && !l.starts_with(FILE_ORIGIN) && !l.starts_with("about:")
        }

        fn fail(&mut self, failure: FileFailure) {
            self.surface = FileSurface::Failed(failure);
            self.navigation = None;
            self.url.clear();
        }

        fn abandon_clear(&mut self) -> bool {
            if !matches!(self.surface, FileSurface::Clearing(_)) { return false; }
            self.fail(FileFailure::Clear);
            true
        }

        fn expire_clear(&mut self, now: Instant) -> bool {
            matches!(self.surface, FileSurface::Clearing(deadline) if now >= deadline) && self.abandon_clear()
        }

        fn process_failed(&mut self) {
            if !self.abandon_clear() && !matches!(self.surface, FileSurface::Failed(_)) {
                self.fail(FileFailure::Process);
            }
        }

        /// The PDF of preview `generation`, taken out (the view then serves nothing): for the
        /// page made in this one's place (`MailWeb::take_file_pdf`).
        fn take_pdf(&mut self, generation: u64) -> Option<Vec<u8>> {
            if self.generation != generation || !matches!(self.surface, FileSurface::Pdf(_)) { return None; }
            let FileSurface::Pdf(bytes) = std::mem::replace(&mut self.surface, FileSurface::Empty) else { return None };
            Some(Arc::unwrap_or_clone(bytes))
        }

        fn navigation_started(&mut self, url: &str, id: u64) {
            if url == self.url { self.navigation = Some(id); }
        }

        /// Only the currently requested navigation may unblock placement or report a failure.
        fn navigation_finished(&mut self, id: u64, success: bool) -> Option<bool> {
            if self.navigation != Some(id) { return None; }
            self.navigation = None;
            let clearing = matches!(self.surface, FileSurface::Clearing(_));
            if clearing {
                if success { self.surface = FileSurface::Empty; }
                else { self.abandon_clear(); }
            }
            Some(clearing)
        }
    }

    /// A link clicked in a PDF preview goes to the app; the PDF itself, the preview's own pages
    /// and a document's addresses do not.
    #[test]
    fn a_pdf_preview_hands_its_links_to_the_app() {
        let url = format!("{FILE_ORIGIN}/4/a.pdf");
        let mut file = FileContent { generation: 4, surface: FileSurface::Pdf(Arc::new(vec![1])), url: url.clone(), navigation: None, remote: false };
        assert!(file.pdf_link("https://example.com/terms"));
        assert!(file.pdf_link("mailto:a@example.com"));
        assert!(!file.pdf_link(&url), "the PDF loads");
        assert!(!file.pdf_link(&format!("{url}#page=2")) && !file.pdf_link(&format!("{FILE_ORIGIN}/3/old.pdf")), "the preview's own");
        assert!(!file.pdf_link("about:blank"));
        file.surface = FileSurface::Document;
        assert!(!file.pdf_link("https://example.com/terms"), "a document's links come from its page");
    }

    /// A document may fetch http and https subresources only when it may load remote content
    /// (a file in Files under the reader's policy): never a mail attachment's (PR #140).
    #[test]
    fn an_attachment_document_serves_no_web_subresource() {
        let url = format!("{FILE_ORIGIN}/preview-5.html");
        let mut file = FileContent { generation: 5, surface: FileSurface::Document, url: url.clone(), navigation: None, remote: false };
        assert!(file.serves(&url, true), "its own page");
        for uri in ["https://track.example/p.gif", "http://fonts.example/f.woff"] {
            assert!(!file.serves(uri, true), "{uri}");
            file.remote = true;
            assert!(file.serves(uri, true) && !file.serves(uri, false), "{uri}");
            file.remote = false;
        }
        assert!(!file.serves("file:///c:/secret.txt", true));
    }

    #[test]
    fn clearing_a_file_waits_for_its_own_navigation() {
        let mut file = FileContent { surface: FileSurface::Clearing(Instant::now()), url: "clear".into(), ..FileContent::default() };
        file.navigation_started("clear", 2);
        file.navigation_started("old-preview", 1);
        assert_eq!(file.navigation_finished(1, true), None);
        assert!(matches!(file.surface, FileSurface::Clearing(_)));
        assert!(!file.allows_navigation("new-preview"));
        assert_eq!(file.navigation_finished(2, true), Some(true));
        assert!(matches!(file.surface, FileSurface::Empty));
        file.url = "new-preview".into();
        file.surface = FileSurface::Document;
        file.navigation_started("new-preview", 3);
        assert_eq!(file.navigation_finished(2, false), None);
        assert_eq!(file.navigation_finished(3, true), Some(false));
    }

    #[test]
    fn a_timed_out_or_crashed_clear_cannot_later_show_the_old_webview() {
        for process_failed in [false, true] {
            let now = Instant::now();
            let deadline = now + std::time::Duration::from_secs(2);
            let mut file = FileContent { surface: FileSurface::Clearing(deadline), url: "clear".into(), ..FileContent::default() };
            file.navigation_started("clear", 2);
            if process_failed { file.process_failed(); }
            else {
                assert!(!file.expire_clear(now));
                assert!(file.expire_clear(deadline));
            }
            assert!(matches!(file.surface, FileSurface::Failed(FileFailure::Clear)));
            assert_eq!(file.navigation_finished(2, true), None);
            assert!(!file.allows_navigation("clear"));
        }
        let mut file = FileContent::default();
        assert!(!file.expire_clear(Instant::now()), "a timer after a successful clear has nothing to abandon");
        file.surface = FileSurface::Document;
        file.process_failed();
        assert!(matches!(file.surface, FileSurface::Failed(FileFailure::Process)));
    }

    fn content(file: &FileView) -> std::sync::MutexGuard<'_, FileContent> {
        file.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// L2: a layer's page gets the preview's PDF bytes themselves (no copy on the way to its
    /// stream); another path, or not a GET, is not found.
    #[test]
    fn a_layer_page_is_served_the_pdfs_own_bytes() {
        let bytes = Arc::new(b"%PDF-1.7 x".to_vec());
        let url = format!("{FILE_ORIGIN}/preview-4.pdf");
        let file: FileView = Mutex::new(FileContent { generation: 4, surface: FileSurface::Pdf(bytes.clone()), url: url.clone(), navigation: None, remote: false });
        let reply = file_reply(&file, "GET", &url);
        assert_eq!(reply.status, 200);
        assert!(matches!(&reply.body, win_layer::Body::Shared(b) if Arc::ptr_eq(b, &bytes)), "shared, not copied");
        assert_eq!(reply.body.as_slice(), b"%PDF-1.7 x");
        assert!(reply.headers.iter().any(|(k, v)| k == "Content-Length" && v == "10"));
        assert_eq!(file_reply(&file, "GET", &format!("{FILE_ORIGIN}/preview-3.pdf")).status, 404);
        assert_eq!(file_reply(&file, "POST", &url).status, 404);
        // the windowed view's response: the same document
        let request = wry::http::Request::builder().method("GET").uri(&url).body(Vec::new()).unwrap();
        let response = file_response(&file, request);
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(response.body().as_ref(), b"%PDF-1.7 x");
        // taken back for a page made again (M4): only this preview's, the same bytes, and the
        // old page then serves nothing
        drop((reply, bytes));
        assert_eq!(content(&file).take_pdf(3), None);
        assert_eq!(content(&file).take_pdf(4).as_deref(), Some(&b"%PDF-1.7 x"[..]));
        assert_eq!(content(&file).take_pdf(4), None);
        assert_eq!(file_reply(&file, "GET", &url).body.as_slice(), b"<!doctype html><title></title>");
    }

    /// The Files view's answer to a `GET` (`get`) of `path` (the URL's path): the document the
    /// view was asked to show, as a status, headers and body. The PDF's bytes are shared, not
    /// copied, until a caller needs its own copy.
    fn file_answer(file: &FileView, get: bool, path: &str) -> win_layer::Reply {
        let html = |body: win_layer::Body| win_layer::Reply {
            status: 200,
            headers: vec![("Content-Type".into(), "text/html; charset=utf-8".into()), ("Cache-Control".into(), "no-store".into())],
            body,
        };
        let surface = {
            let file = content(file);
            let want = file.url.strip_prefix(FILE_ORIGIN).unwrap_or("");
            (get && !want.is_empty() && path == want).then(|| file.surface.clone())
        };
        match surface {
            Some(FileSurface::Document) => html(win_layer::Body::Owned(crate::mailview::shell_html().into_bytes())),
            Some(FileSurface::Pdf(bytes)) => win_layer::Reply {
                status: 200,
                headers: [
                    ("Content-Type", "application/pdf".to_string()), ("Content-Disposition", "inline".into()),
                    ("Content-Length", bytes.len().to_string()), ("X-Content-Type-Options", "nosniff".into()),
                    ("Cache-Control", "no-store".into()),
                    ("Content-Security-Policy", "default-src 'none'; script-src 'none'; form-action 'none'; base-uri 'none'".into()),
                ].into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
                body: win_layer::Body::Shared(bytes),
            },
            Some(FileSurface::Clearing(_) | FileSurface::Empty) => html(win_layer::Body::Static(b"<!doctype html><title></title>")),
            Some(FileSurface::Failed(_)) | None => win_layer::Reply { status: 404, headers: Vec::new(), body: win_layer::Body::Static(&[]) },
        }
    }

    fn file_response(file: &FileView, request: wry::http::Request<Vec<u8>>) -> wry::http::Response<std::borrow::Cow<'static, [u8]>> {
        use std::borrow::Cow;
        // wry rewrites the Windows URL back to the custom scheme before calling the handler.
        let reply = file_answer(file, request.method() == wry::http::Method::GET, request.uri().path());
        let mut response = wry::http::Response::builder().status(reply.status);
        for (k, v) in &reply.headers { response = response.header(k.as_str(), v.as_str()); }
        // wry's response owns its body: the PDF is copied here (the windowed view only)
        let body = match reply.body {
            win_layer::Body::Static(b) => Cow::Borrowed(b),
            win_layer::Body::Owned(v) => Cow::Owned(v),
            win_layer::Body::Shared(bytes) => Cow::Owned(bytes.as_ref().clone()),
        };
        response.body(body).unwrap_or_else(|_| wry::http::Response::new(Cow::Borrowed(&[] as &[u8])))
    }

    /// [`file_answer`] for a layer's page, which asks for `uri` itself (no custom protocol): the
    /// PDF's bytes go to the page's stream without a copy of their own on the way.
    fn file_reply(file: &FileView, method: &str, uri: &str) -> win_layer::Reply {
        let path = uri.parse::<wry::http::Uri>().map(|u| u.path().to_string());
        let Ok(path) = path else { return win_layer::Reply { status: 404, headers: Vec::new(), body: win_layer::Body::Static(&[]) } };
        file_answer(file, method.eq_ignore_ascii_case("GET"), &path)
    }

    /// The view itself: a wry child window, or a composition layer (`win_layer.rs`).
    enum Engine {
        Child { view: Rc<WebView>, adapter: Rc<WryBounds>, _ctx: WebContext, id: ChildId },
        Layer(LayerWeb),
        /// A message page drawn by Servo (`win_servo.rs`): never the Files view's.
        #[cfg(feature = "servo-reader")]
        Servo(super::win_servo::ServoWeb),
    }

    /// The Files view's calls need WebView2's own view.
    const NOT_WEBVIEW2: &str = "The page is not WebView2's.";

    impl Engine {
        /// WebView2's view (none for a Servo page).
        fn core(&self) -> Option<ICoreWebView2> {
            match self {
                Engine::Child { view, .. } => Some(view.webview()),
                Engine::Layer(l) => Some(l.core().clone()),
                #[cfg(feature = "servo-reader")]
                Engine::Servo(_) => None,
            }
        }

        /// The scheme the engine reports to pages (`prefers-color-scheme`): the page's, not
        /// Windows' app mode (a profile setting; the page also pins its mail's hooks itself).
        fn set_scheme(&self, dark: bool) {
            let Some(core) = self.core() else { return };
            let want = if dark { COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK } else { COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT };
            // SAFETY: COM calls on live objects on the UI thread. The profile is shared by every
            // view of the environment, so the profile itself says what is set (no copy of it here
            // that another view could leave stale); it is written only when it differs.
            unsafe {
                if let Ok(profile) = core.cast::<ICoreWebView2_13>().and_then(|c| c.Profile()) {
                    let mut now = want;
                    let known = profile.PreferredColorScheme(&mut now).is_ok();
                    if !known || now != want { let _ = profile.SetPreferredColorScheme(want); }
                }
            }
        }

        fn controller(&self) -> Option<ICoreWebView2Controller> {
            match self {
                Engine::Child { view, .. } => Some(view.controller()),
                Engine::Layer(l) => Some(l.controller().clone()),
                #[cfg(feature = "servo-reader")]
                Engine::Servo(_) => None,
            }
        }

        fn eval(&self, js: &str) {
            match self {
                Engine::Child { view, .. } => { let _ = view.evaluate_script(js); }
                // SAFETY: a COM call on the view's own thread; no completion handler.
                Engine::Layer(l) => { let _ = unsafe { l.core().ExecuteScript(&HSTRING::from(js), None) }; }
                #[cfg(feature = "servo-reader")]
                Engine::Servo(s) => s.eval(js),
            }
        }

        fn navigate(&self, url: &str) -> Result<(), String> {
            match self {
                Engine::Child { view, .. } => view.load_url(url).map_err(|e| e.to_string()),
                // SAFETY: as above.
                Engine::Layer(l) => unsafe { l.core().Navigate(&HSTRING::from(url)) }.map_err(|e| e.to_string()),
                #[cfg(feature = "servo-reader")]
                Engine::Servo(_) => Err(NOT_WEBVIEW2.into()),
            }
        }

        fn set_background(&self, bg: [u8; 3]) {
            match self {
                Engine::Child { view, .. } => { let _ = view.set_background_color((bg[0], bg[1], bg[2], 255)); }
                Engine::Layer(l) => l.set_background(bg),
                // the layer's ground is drawn under the page (`MailWeb::put`)
                #[cfg(feature = "servo-reader")]
                Engine::Servo(_) => {}
            }
        }
    }

    pub struct MailWeb {
        engine: Engine,
        drop_source: DropSource,
        locked: Rc<Cell<bool>>,
        /// What waits for the shell page (a show asked for before it loaded), in order.
        pending: Vec<String>,
        seq: u64,
        previews: u64,
        card_show: Rc<Cell<(u64, u64)>>,
        /// 0 for the reader's own view, else the conversation card's number.
        tag: u32,
        /// Monotonic generation of this main reader instance (0 for cards/files; SL-16).
        reader_gen: u64,
        /// A card page's links are off (its message was reported as phishing).
        links_off: Rc<Cell<bool>>,
        file: Option<Arc<FileView>>,
        file_undo: Rc<Cell<bool>>,
        link_check_monitor: bool,
        conv_on: bool,
        at_y: Option<(f32, bool)>,
        /// The page's own background (layers: the slot's ground): the show's colour the shell
        /// posted with `ready:` once it is revealed, else the colour asked for.
        ground: Rc<Cell<[u8; 3]>>,
        asked_bg: Rc<Cell<(u64, [u8; 3])>>,
    }

    /// The page's restrictions: frames stay in their srcdoc, no downloads, no default context menu.
    fn lock_down(core: &ICoreWebView2) -> windows::core::Result<()> {
        // SAFETY: COM calls on the UI thread that made the view; the handlers are COM objects the view keeps.
        unsafe {
            // wry hooks only the top-level navigation: a frame (the message's own) must never leave its srcdoc
            let frames = NavigationStartingEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                if !super::frame_navigation_allowed(&take_pwstr(uri)) { args.SetCancel(true)?; }
                Ok(())
            }));
            let mut t = 0i64;
            core.add_FrameNavigationStarting(&frames, &mut t)?;
            // no downloads from a message, and no default context menu (Save image as, Print, Save page as)
            let c4 = core.cast::<ICoreWebView2_4>()?;
            let dl = DownloadStartingEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args { args.SetCancel(true)?; args.SetHandled(true)?; }
                Ok(())
            }));
            let mut t = 0i64;
            c4.add_DownloadStarting(&dl, &mut t)?;
            core.Settings()?.SetAreDefaultContextMenusEnabled(false)?;
            // the page's user agent: a picture the body menu fetches again goes out as the page did
            if let Ok(s2) = core.Settings()?.cast::<ICoreWebView2Settings2>() {
                let mut ua = PWSTR::null();
                if s2.UserAgent(&mut ua).is_ok() { crate::ui::body_menu::set_user_agent(&take_pwstr(ua)); }
            }
        }
        Ok(())
    }

    fn lock_file(core: &ICoreWebView2, environment: &ICoreWebView2Environment, file: &Arc<FileView>, ready: Rc<Cell<bool>>) -> windows::core::Result<()> {
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            ICoreWebView2Settings3, ICoreWebView2Settings7, ICoreWebView2_18,
            COREWEBVIEW2_PDF_TOOLBAR_ITEMS_BOOKMARKS, COREWEBVIEW2_PDF_TOOLBAR_ITEMS_FULL_SCREEN, COREWEBVIEW2_PDF_TOOLBAR_ITEMS_MORE_SETTINGS,
            COREWEBVIEW2_PDF_TOOLBAR_ITEMS_PAGE_LAYOUT, COREWEBVIEW2_PDF_TOOLBAR_ITEMS_PAGE_SELECTOR, COREWEBVIEW2_PDF_TOOLBAR_ITEMS_PRINT, COREWEBVIEW2_PDF_TOOLBAR_ITEMS_SAVE,
            COREWEBVIEW2_PDF_TOOLBAR_ITEMS_SAVE_AS, COREWEBVIEW2_WEB_ERROR_STATUS, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
        };
        use webview2_com::LaunchingExternalUriSchemeEventHandler;
        use windows::core::{w, BOOL};
        // SAFETY: the view is owned by this UI thread and it retains the COM handlers.
        unsafe {
            let settings = core.Settings()?;
            settings.SetIsScriptEnabled(false)?;
            settings.SetIsWebMessageEnabled(false)?;
            settings.cast::<ICoreWebView2Settings3>()?.SetAreBrowserAcceleratorKeysEnabled(false)?;
            settings.cast::<ICoreWebView2Settings7>()?.SetHiddenPdfToolbarItems(
                COREWEBVIEW2_PDF_TOOLBAR_ITEMS_PRINT | COREWEBVIEW2_PDF_TOOLBAR_ITEMS_SAVE
                | COREWEBVIEW2_PDF_TOOLBAR_ITEMS_SAVE_AS | COREWEBVIEW2_PDF_TOOLBAR_ITEMS_FULL_SCREEN
                | COREWEBVIEW2_PDF_TOOLBAR_ITEMS_MORE_SETTINGS
                // the preview's own header counts the files ("1 of 2"): the viewer's page counter
                // and the rest of what the header does not need are hidden, so there is one chrome
                | COREWEBVIEW2_PDF_TOOLBAR_ITEMS_PAGE_SELECTOR | COREWEBVIEW2_PDF_TOOLBAR_ITEMS_PAGE_LAYOUT
                | COREWEBVIEW2_PDF_TOOLBAR_ITEMS_BOOKMARKS)?;
            let mut token = 0;
            let external = LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args { args.SetCancel(true)?; }
                Ok(())
            }));
            core.cast::<ICoreWebView2_18>()?.add_LaunchingExternalUriScheme(&external, &mut token)?;
            let environment = environment.clone();
            let resource_file = file.clone();
            let resources = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut uri = PWSTR::null();
                args.Request()?.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                let allowed = content(&resource_file).serves(&uri, ready.get());
                if !allowed {
                    let response = environment.CreateWebResourceResponse(None, 403, w!("Forbidden"), w!("Content-Length: 0"))?;
                    args.SetResponse(&response)?;
                }
                Ok(())
            }));
            for filter in [w!("http://*"), w!("https://*"), w!("file://*")] {
                core.AddWebResourceRequestedFilter(filter, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
            }
            core.add_WebResourceRequested(&resources, &mut token)?;
            let nav_file = file.clone();
            let nav = NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                let mut id = 0;
                args.NavigationId(&mut id)?;
                content(&nav_file).navigation_started(&take_pwstr(uri), id);
                Ok(())
            }));
            core.add_NavigationStarting(&nav, &mut token)?;
            let completed_file = file.clone();
            let complete = NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut id = 0;
                let mut ok = BOOL(0);
                args.NavigationId(&mut id)?;
                args.IsSuccess(&mut ok)?;
                let mut file = content(&completed_file);
                let Some(cleared) = file.navigation_finished(id, ok.as_bool()) else { return Ok(()) };
                let tag = file.tag();
                drop(file);
                if cleared {
                    post::hop(|_, cx| cx.request_redraw_all());
                } else if !ok.as_bool() {
                    let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                    args.WebErrorStatus(&mut status)?;
                    send_from(tag, WebEvent::FileNavigationFailed(format!("Preview navigation failed (WebView2 status {})", status.0)));
                }
                Ok(())
            }));
            core.add_NavigationCompleted(&complete, &mut token)?;
            let failed_file = file.clone();
            let failed = ProcessFailedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                args.ProcessFailedKind(&mut kind)?;
                if matches!(kind, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
                    | COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                    | COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED
                    | COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE)
                {
                    content(&failed_file).process_failed();
                    post::hop(|_, cx| cx.request_redraw_all());
                }
                Ok(())
            }));
            core.add_ProcessFailed(&failed, &mut token)?;
        }
        Ok(())
    }

    fn held(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) -> bool {
        // SAFETY: a read of the calling thread's keyboard state.
        (unsafe { GetKeyState(i32::from(vk.0)) } as u16 & 0x8000) != 0
    }

    impl MailWeb {
        /// Makes the view, hidden, as a child of the window, and registers it with the host.
        pub fn create(cx: &mut Cx<'_, Msg>) -> Result<MailWeb, String> { Self::create_with(cx, 0, None) }

        /// A conversation card's page (v29-thread): the same locked-down view, its events tagged
        /// `tag` (never 0) and its height its own (`WebEvent::Height`).
        pub fn create_card(cx: &mut Cx<'_, Msg>, tag: u32) -> Result<MailWeb, String> {
            let mut web = Self::create_with(cx, tag.max(1), None)?;
            web.run("window.__bb.card()".into());
            Ok(web)
        }

        pub fn create_file(cx: &mut Cx<'_, Msg>) -> Result<MailWeb, String> {
            Self::create_with(cx, FILES_TAG, None)
        }

        pub(crate) fn from_ready(cx: &mut Cx<'_, Msg>, tag: u32, layer: win_layer::ReadyLayer) -> Result<Self, String> {
            let mut web = Self::create_with(cx, tag, Some(layer))?;
            if tag != 0 { web.run("window.__bb.card()".into()); }
            Ok(web)
        }

        fn create_with(cx: &mut Cx<'_, Msg>, tag: u32, ready: Option<win_layer::ReadyLayer>) -> Result<MailWeb, String> {
            let locked = Rc::new(Cell::new(false));
            let links_off = Rc::new(Cell::new(false));
            let card_off = links_off.clone();
            let lock = locked.clone();
            let file = (tag == FILES_TAG).then(|| Arc::new(FileView::default()));
            let ipc_file = file.clone();
            let nav_file = file.clone();
            let popup_file = file.clone();
            let popup_ready = locked.clone();
            let key_file = file.clone();
            let file_undo = Rc::new(Cell::new(false));
            let app_undo = file_undo.clone();
            // Native accelerators have no document payload. Stamp them with the last
            // acknowledged show, and disable that stamp while the card changes owner.
            let card_show = Rc::new(Cell::new((0u64, 0u64)));
            let ipc_show = card_show.clone();
            let key_show = card_show.clone();
            let initial_bg = if file.is_some() { super::PDF_STAGE_BG.to_string() } else { crate::mailview::reader_bg() };
            let ground = Rc::new(Cell::new(super::rgb_of(&initial_bg)));
            let asked_bg = Rc::new(Cell::new((0u64, super::rgb_of(&initial_bg))));
            let ready_bg = Rc::new(Cell::new((0u64, [0u8; 3])));
            let (page_ground, page_asked) = (ground.clone(), asked_bg.clone());
            // a Servo page's posts are the shell's own (its token checked), links included
            let stamped = Rc::new(Cell::new(false));
            let ipc_stamped = stamped.clone();
            let reader_gen = if tag == 0 && file.is_none() { next_reader_gen() } else { 0 };
            // What the page says, the same for both kinds of view: `source` is the document that
            // posted (a Files document must be the one asked for).
            let ipc: win_layer::Ipc = Rc::new(move |source: &str, b: &str| {
                let tag = if let Some(file) = &ipc_file {
                    let file = content(file);
                    if !file.document() || source != file.url { return; }
                    file.tag()
                } else { tag };
                // the shown page's own background, for the layer's ground once it is revealed
                if let Some((n, Some(rgb))) = b.strip_prefix("ready:").and_then(super::parse_ready) { ready_bg.set((n, rgb)); }
                super::receive_page_for(tag, reader_gen, b, ipc_stamped.get(), |n| {
                    if ipc_show.get().0 == n { ipc_show.set((n, n)); }
                    let (ready, asked) = (ready_bg.get(), page_asked.get());
                    if ready.0 == n { page_ground.set(ready.1); } else if asked.0 == n { page_ground.set(asked.1); }
                });
            });
            let navigation: win_layer::Navigation = Rc::new(move |url: String| {
                // a card's page has its own message's switch (reported as phishing), not the open one's
                if let Some(file) = &nav_file {
                    let file = content(file);
                    // a link in a PDF preview opens through the app (the window drops the same
                    // link come again from the new-window hook, `files_web_event`)
                    if file.pdf_link(&url) { send_from(file.tag(), WebEvent::Link(url)); return false; }
                    return file.allows_navigation(&url);
                }
                let off = if tag == 0 { crate::mailview::links_off() } else { card_off.get() };
                let (allow, link) = super::navigation(&url, lock.get(), off);
                if let (0, Some(u)) = (tag, link) { send_from_for(tag, reader_gen, WebEvent::Link(u)); }
                allow
            });
            let new_window: win_layer::NewWindow = Rc::new(move |url: String| {
                // never a window of ours: the window applies the click-time policy
                if let Some(file) = &popup_file {
                    let file = content(file);
                    if (file.document() && popup_ready.get()) || file.pdf_link(&url) { send_from(file.tag(), WebEvent::Link(url)); }
                } else if tag == 0 { send_from_for(tag, reader_gen, WebEvent::Link(url)); }
            });
            static DROP_ID: super::AtomicU64 = super::AtomicU64::new(0);
            let drop_source = DropSource::Web(DROP_ID.fetch_add(1, super::Ordering::Relaxed));
            // a composition layer when the window has layers (drops on it reach the window's own
            // drop target, as `DropSource::Host`); a windowed view else, or when the layer failed
            let mut engine = None;
            // Servo's page only once off-thread engine init is ready (while Starting, callers use
            // the async WebView2 LayerStartup path: SL-09). Never used for Files previews.
            #[cfg(feature = "servo-reader")]
            if file.is_none() && ready.is_none() && win_layer::wanted() && super::servo::wanted() && !super::servo::at_capacity() {
                if super::servo::is_ready() {
                    match super::win_servo::ServoWeb::create(cx, ipc.clone(), navigation.clone(), tag, reader_gen) {
                        Ok(s) => { stamped.set(true); engine = Some(Engine::Servo(s)); }
                        Err(super::servo::StartError::Starting) => {}
                        Err(super::servo::StartError::Failed(e)) => eprintln!("mdmail: the Servo page could not be made ({e}); WebView2 shows it"),
                    }
                } else {
                    super::servo::warm_up();
                }
            }
            if engine.is_none() && win_layer::wanted() {
                let hooks = win_layer::Hooks {
                    html: file.is_none().then(crate::mailview::shell_html),
                    ipc: ipc.clone(),
                    navigation: navigation.clone(),
                    new_window: new_window.clone(),
                    file: file.clone().map(|f| Rc::new(move |method: &str, uri: &str| file_reply(&f, method, uri)) as win_layer::Serve),
                };
                if let Some(ready) = ready {
                    engine = Some(Engine::Layer(LayerWeb::from_ready(cx, ready, hooks)?));
                } else {
                    match LayerWeb::create(cx, super::rgb_of(&initial_bg), hooks) {
                        Ok(l) => engine = Some(Engine::Layer(l)),
                        // the window lets go of the layered pages it has (`Shell::layers_check`)
                        Err(e) => win_layer::give_up(&e),
                    }
                }
            }
            let engine = match engine {
                Some(e) => e,
                None => {
                    win_layer::trace_start("windowed", "building");
                    let engine = Self::child(cx, file.as_ref(), &initial_bg, drop_source, ipc, navigation, new_window)?;
                    win_layer::trace_start("windowed", "ready");
                    engine
                }
            };
            // the window's shortcuts while the page has the keyboard
            let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_c: Option<ICoreWebView2Controller>, args: Option<ICoreWebView2AcceleratorKeyPressedEventArgs>| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                let mut vk = 0u32;
                // SAFETY: COM calls on the UI thread that made the view, writing two locals.
                unsafe {
                    args.KeyEventKind(&mut kind)?;
                    args.VirtualKey(&mut vk)?;
                }
                if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN { return Ok(()); }
                let (ctrl, shift, alt) = (held(VK_CONTROL), held(VK_SHIFT), held(VK_MENU));
                let key = if key_file.is_some() { super::file_accel_key(vk, ctrl, shift, alt, app_undo.get()) }
                    else { super::accel_key(vk, ctrl, shift, alt) };
                if let Some((name, mods)) = key {
                    let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
                    // SAFETY: as above.
                    unsafe { args.PhysicalKeyStatus(&mut status)?; args.SetHandled(true)?; }
                    let source = key_file.as_ref().map_or(tag, |file| content(file).tag());
                    send_input_for(source, reader_gen, key_show.get().1, WebEvent::Key { name, mods, repeat: status.WasKeyDown.as_bool() });
                }
                Ok(())
            }));
            let mut token = 0i64;
            // the view is only used locked down: any step that fails refuses it (the text shows)
            let refused = |e: windows::core::Error| format!("the HTML view could not be locked down: {e}");
            let web = MailWeb { engine, drop_source, locked: locked.clone(), pending: Vec::new(), seq: 0, previews: 0, card_show, tag, reader_gen, links_off, file: file.clone(), file_undo, link_check_monitor: false, conv_on: false, at_y: None, ground, asked_bg };
            let locking = (|| {
                // a Servo page is locked down by its engine (engines/servo: no navigation, no
                // new window, no download, its own address only)
                let (Some(controller), Some(core)) = (web.engine.controller(), web.engine.core()) else { return Ok(()) };
                // SAFETY: the controller lives as long as the view; the handler is a COM object it keeps.
                unsafe { controller.add_AcceleratorKeyPressed(&handler, &mut token) }.map_err(refused)?;
                lock_down(&core).map_err(refused)?;
                if let Some(file) = &file {
                    let environment = match &web.engine {
                        Engine::Child { view, .. } => view.environment(),
                        Engine::Layer(l) => l.environment().clone(),
                        #[cfg(feature = "servo-reader")]
                        Engine::Servo(_) => return Err(NOT_WEBVIEW2.into()),
                    };
                    lock_file(&core, &environment, file, locked.clone()).map_err(refused)?;
                }
                Ok::<(), String>(())
            })();
            if let Err(e) = locking { web.forget(cx); return Err(e); }
            Ok(web)
        }

        /// The windowed view (wry's WebView2 child), made hidden and registered with the host.
        #[allow(clippy::too_many_arguments)]
        fn child(cx: &mut Cx<'_, Msg>, file: Option<&Arc<FileView>>, initial_bg: &str, drop_source: DropSource,
            ipc: win_layer::Ipc, navigation: win_layer::Navigation, new_window: win_layer::NewWindow) -> Result<Engine, String> {
            let mut ctx = WebContext::new(Some(crate::platform::webview_dir()));
            let builder = WebViewBuilder::new_with_web_context(&mut ctx);
            let builder = if let Some(content) = file.cloned() {
                builder.with_https_scheme(true).with_custom_protocol("mdmail-file".into(), move |_, req| file_response(&content, req))
            } else { builder.with_html(crate::mailview::shell_html()) };
            let hwnd = cx.window().window_handle().ok().and_then(|h| match h.as_raw() {
                RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
                _ => None,
            });
            let drop_hwnd = Rc::new(Cell::new(HWND::default()));
            let child = drop_hwnd.clone();
            let view = builder
                // WebView2 has its own drop target. Keep external files out of HTML and route
                // reader drops with the same client coordinates as drops on the host window.
                .with_drag_drop_handler(move |event| {
                    use wry::DragDropEvent;
                    match event {
                        DragDropEvent::Enter { paths, .. } if !paths.is_empty() => {
                            post::hop(move |sh, cx| sh.file_hover(cx, drop_source, true));
                        }
                        DragDropEvent::Leave => {
                            post::hop(move |sh, cx| sh.file_hover(cx, drop_source, false));
                        }
                        DragDropEvent::Drop { paths, position } => {
                            let origin = hwnd.and_then(|hwnd| {
                                let mut origin = POINT::default();
                                // Translate the child's origin while the drop is delivered.
                                // Wry's event already carries the position within the child.
                                unsafe {
                                    (ClientToScreen(child.get(), &mut origin).as_bool() && ScreenToClient(hwnd, &mut origin).as_bool())
                                        .then_some((origin.x, origin.y))
                                }
                            });
                            post::hop(move |sh, cx| {
                                let at = origin.and_then(|origin| super::drop_client_point(position, origin, cx.scale(), cx.size()));
                                sh.files_dropped(cx, drop_source, at, paths);
                            });
                        }
                        _ => {}
                    }
                    true
                })
                .with_visible(false)
                .with_focused(false)
                .with_devtools(false)
                // until the page has drawn, WebView2 shows this (white otherwise: R4, R5)
                .with_background_color(super::rgba_of(initial_bg))
                .with_bounds(wry::Rect { position: LogicalPosition::new(-4000.0, -4000.0).into(), size: LogicalSize::new(100.0, 100.0).into() })
                .with_ipc_handler(move |req: wry::http::Request<String>| ipc(&req.uri().to_string(), req.body()))
                .with_navigation_handler(move |url| navigation(url))
                .with_new_window_req_handler(move |url, _| { new_window(url); NewWindowResponse::Deny })
                .build_as_child(cx.window())
                .map_err(|e| e.to_string())?;
            let view = Rc::new(view);
            let adapter = Rc::new(WryBounds { webview: Rc::downgrade(&view), file: file.is_some(), visible: Cell::new(false) });
            let hwnd = view.hwnd();
            drop_hwnd.set(HWND(hwnd.0 as _));
            let raw: RawWindowHandle = Win32WindowHandle::new(NonZeroIsize::new(hwnd.0 as isize).ok_or("no container window")?).into();
            let id = cx.register_child_with_bounds(raw, adapter.clone()).map_err(|e| format!("{e:?}"))?;
            Ok(Engine::Child { view, adapter, _ctx: ctx, id })
        }

        /// Whether the page is a composition layer.
        pub fn layered(&self) -> bool {
            match self.engine {
                Engine::Layer(_) => true,
                #[cfg(feature = "servo-reader")]
                Engine::Servo(_) => true,
                Engine::Child { .. } => false,
            }
        }

        /// Layers: during the draw, where the page lies in the frame, the page in `slot` over
        /// its own background. False when it is not shown (a windowed view, or the host refused).
        pub fn put(&self, cx: &mut Cx<'_, Msg>, p: &mut Painter, slot: Rect) -> bool {
            match &self.engine {
                Engine::Layer(l) => l.put(cx, p, slot, self.ground.get()),
                #[cfg(feature = "servo-reader")]
                Engine::Servo(s) => s.put(cx, p, slot, self.ground.get()),
                Engine::Child { .. } => false,
            }
        }

        /// Layers: during the draw, a page held out of view (`hold`) takes the size of the slot
        /// it will show in, so it lays out the next message as it will show.
        pub fn size_held(&self, p: &Painter, slot: Rect) {
            match &self.engine {
                Engine::Layer(l) => l.size_held(p, slot),
                #[cfg(feature = "servo-reader")]
                Engine::Servo(s) => s.size_held(p, slot),
                Engine::Child { .. } => {}
            }
        }

        /// The page's own background: what its slot shows where the page has drawn nothing.
        pub fn ground(&self) -> [u8; 3] { self.ground.get() }

        /// Layers: the slot the page shows in now (logical px).
        pub fn page_slot(&self) -> Option<Rect> {
            match &self.engine {
                Engine::Layer(l) => l.slot(),
                #[cfg(feature = "servo-reader")]
                Engine::Servo(s) => s.slot(),
                Engine::Child { .. } => None,
            }
        }

        /// Layers: one mouse event at the window's point `(x, y)` (logical px).
        pub fn page_mouse(&self, kind: super::layer_input::MouseKind, keys: u32, data: u32, (x, y): (f32, f32)) {
            match &self.engine {
                Engine::Layer(l) => l.mouse(kind, keys, data, super::layer_input::view_point(x, y, l.origin(), l.scale())),
                #[cfg(feature = "servo-reader")]
                Engine::Servo(s) => s.mouse(kind, keys, data, super::layer_input::view_point(x, y, s.origin(), s.scale())),
                Engine::Child { .. } => {}
            }
        }

        /// Layers: one mouse event far outside the page (`layer_input::AWAY`): a lost press's
        /// button-up there completes no click.
        pub fn page_mouse_away(&self, kind: super::layer_input::MouseKind, keys: u32, data: u32) {
            match &self.engine {
                Engine::Layer(l) => l.mouse(kind, keys, data, super::layer_input::AWAY),
                #[cfg(feature = "servo-reader")]
                Engine::Servo(s) => s.mouse(kind, keys, data, super::layer_input::AWAY),
                Engine::Child { .. } => {}
            }
        }

        /// Layers: shows the cursor the page asks for (its own picture by handle, or the
        /// toolkit's: `LayerWeb::show_cursor`).
        pub fn show_page_cursor(&self, cx: &mut Cx<'_, Msg>) {
            match &self.engine {
                Engine::Layer(l) => l.show_cursor(cx),
                #[cfg(feature = "servo-reader")]
                Engine::Servo(s) => s.show_cursor(cx),
                Engine::Child { .. } => cx.set_cursor(Cursor::Default),
            }
        }

        /// Monotonic generation of this main reader instance (0 for cards/files; SL-16).
        pub fn reader_gen(&self) -> u64 { self.reader_gen }

        /// Servo's network gate for the page's remote content (`servo::remote_transition`): open or
        /// not as the view stands; None for an engine without one (each page has its own policy).
        pub fn remote_gate(&self) -> Option<bool> {
            #[cfg(feature = "servo-reader")]
            if let Engine::Servo(s) = &self.engine { return Some(s.remote_open()); }
            None
        }

        /// Holds back (`true`) or lets out the page's new frames: Servo's are presented by the window,
        /// so a page that changes ahead of the window's own part shows with it. Nothing for WebView2.
        pub fn freeze(&self, on: bool) {
            #[cfg(feature = "servo-reader")]
            if let Engine::Servo(s) = &self.engine { s.freeze(on); }
            let _ = on;
        }

        /// Servo: frames from now on count as the page's (`awaits_frame`).
        pub fn mark_frames(&self) {
            #[cfg(feature = "servo-reader")]
            if let Engine::Servo(s) = &self.engine { s.mark_frames(); }
        }

        /// Whether the window holds the page's frames and is told of each (Servo here): a page put
        /// on screen ahead of the header waits for its frame. WebView2 composes its own.
        pub fn holds_frames(&self) -> bool {
            #[cfg(feature = "servo-reader")]
            if let Engine::Servo(_) = &self.engine { return true; }
            false
        }

        /// Lets the page's frames out again without showing the one held back last (it shows a
        /// page that is not coming); the next frame drawn shows.
        pub fn thaw_dropping(&self) {
            #[cfg(feature = "servo-reader")]
            if let Engine::Servo(s) = &self.engine { s.thaw_dropping(); }
        }

        /// The page is Servo's.
        pub fn is_servo(&self) -> bool {
            #[cfg(feature = "servo-reader")]
            if let Engine::Servo(_) = &self.engine { return true; }
            false
        }

        /// A Servo page has the keyboard (the window passes it its keys).
        pub fn servo_has_keyboard(&self) -> bool {
            match &self.engine {
                #[cfg(feature = "servo-reader")]
                Engine::Servo(s) => s.has_keyboard(),
                _ => false,
            }
        }

        /// A key the window got while a Servo page has the keyboard (a Servo page has no window
        /// of its own): the window's own shortcuts go to it as they come from a WebView2 page
        /// (`accel_key`), a copy reads the page's selection, and the rest are the page's. False
        /// when this page does not have the keyboard.
        pub fn servo_key(&self, key: &mdshared_ui::host::KeyPress) -> bool {
            #[cfg(feature = "servo-reader")]
            if let Engine::Servo(s) = &self.engine {
                if !s.has_keyboard() { return false; }
                match super::servo::classify_key(key) {
                    super::servo::ServoKeyAction::Accelerator { name, mods, repeat } => {
                        send_input_for(self.tag, self.reader_gen, self.card_show.get().1, WebEvent::Key { name, mods, repeat });
                    }
                    super::servo::ServoKeyAction::Copy => s.copy(),
                    super::servo::ServoKeyAction::Page => s.key(key),
                }
                return true;
            }
            let _ = key;
            false
        }

        /// Text an input method committed while a Servo page has the keyboard.
        pub fn servo_text(&self, text: &str) -> bool {
            #[cfg(feature = "servo-reader")]
            if let Engine::Servo(s) = &self.engine {
                if !s.has_keyboard() { return false; }
                s.text(text);
                return true;
            }
            let _ = text;
            false
        }

        /// Layers: the page's layer.
        pub fn layer_id(&self) -> Option<mdshared_ui::host::LayerId> {
            match &self.engine {
                Engine::Layer(l) => Some(l.layer()),
                #[cfg(feature = "servo-reader")]
                Engine::Servo(s) => s.layer(),
                Engine::Child { .. } => None,
            }
        }

        /// Layers: the host made its layers again (`Event::LayersRebuilt`): the page takes the new target.
        pub fn reattach(&self, cx: &mut Cx<'_, Msg>) -> Result<(), String> {
            match &self.engine {
                Engine::Layer(l) => l.reattach(cx),
                #[cfg(feature = "servo-reader")]
                Engine::Servo(s) => s.reattach(cx),
                Engine::Child { .. } => Ok(()),
            }
        }

        pub fn set_file_undo(&self, enabled: bool) { self.file_undo.set(enabled); }

        pub fn file_visible(&self) -> bool {
            match &self.engine {
                Engine::Child { adapter, .. } => adapter.visible.get(),
                Engine::Layer(l) => l.visible(),
                #[cfg(feature = "servo-reader")]
                Engine::Servo(s) => s.visible(),
            }
        }

        pub fn file_clear_ready(&self) -> bool {
            self.file.as_ref().is_some_and(|file| !matches!(content(file).surface, FileSurface::Clearing(_) | FileSurface::Failed(_)))
        }

        pub fn file_failure(&self) -> Option<FileFailure> {
            match content(self.file.as_ref()?).surface {
                FileSurface::Failed(failure) => Some(failure),
                _ => None,
            }
        }

        pub fn expire_file_clear(&self, now: Instant) -> bool {
            self.file.as_ref().is_some_and(|file| content(file).expire_clear(now))
        }

        /// `remote`: a document's page may fetch http and https subresources (its CSP still
        /// decides which); false for a mail attachment's preview.
        pub fn show_file(&mut self, generation: u64, html: Option<&str>, pdf: Option<Vec<u8>>, remote: bool) -> Result<(), String> {
            let Some(file) = &self.file else { return Err("Missing Files view.".into()) };
            let document = html.is_some();
            if !self.file_visible() || !self.file_clear_ready() { return Err("The Files view is not ready.".into()); }
            // SAFETY: COM calls stay on the UI thread that owns the WebView.
            unsafe {
                let settings = self.engine.core().ok_or(NOT_WEBVIEW2)?.Settings().map_err(|e| e.to_string())?;
                settings.SetIsScriptEnabled(document).map_err(|e| e.to_string())?;
                settings.SetIsWebMessageEnabled(document).map_err(|e| e.to_string())?;
            }
            let suffix = if document { "html" } else { "pdf" };
            let url = format!("{FILE_ORIGIN}/preview-{generation}.{suffix}");
            let surface = if document { FileSurface::Document } else {
                FileSurface::Pdf(Arc::new(pdf.ok_or("There is no PDF data.")?))
            };
            *content(file) = FileContent { generation, surface, url: url.clone(), navigation: None, remote };
            self.pending.clear();
            self.locked.set(false);
            self.engine.navigate(&url)?;
            if let Some(html) = html { self.show(html, false, crate::mailview::FILE_BG); }
            Ok(())
        }

        /// The PDF the Files page was given for preview `generation` (`show_file`), taken back
        /// out of it: the page is about to go (layers turned off) and the same file starts again
        /// in the page that takes its place. None for another file, a document or nothing.
        pub fn take_file_pdf(&self, generation: u64) -> Option<Vec<u8>> {
            content(self.file.as_ref()?).take_pdf(generation)
        }

        pub fn clear_file(&mut self, deadline: Instant) -> bool {
            let Some(file) = &self.file else { return false };
            if matches!(content(file).surface, FileSurface::Empty | FileSurface::Clearing(_) | FileSurface::Failed(_)) { return false; }
            self.focus(false);
            self.seq += 1;
            // Keep the child hidden until this blank document commits. A new preview cannot
            // supersede it or expose the previous document while its own navigation starts.
            let url = format!("{FILE_ORIGIN}/clear-{}.html", self.seq);
            *content(file) = FileContent { surface: FileSurface::Clearing(deadline), url: url.clone(), ..FileContent::default() };
            self.pending.clear();
            self.locked.set(false);
            if let Some(core) = self.engine.core() { unsafe { let _ = core.Stop(); } }
            if self.engine.navigate(&url).is_err() { content(file).abandon_clear(); }
            true
        }

        fn run(&mut self, js: String) {
            if self.locked.get() { self.engine.eval(&js); } else {
                // a later show replaces one that waited; the switches keep their order
                if super::is_show_script(&js) { self.pending.retain(|p| !super::is_show_script(p)); }
                self.pending.push(js);
            }
        }

        /// The shell page loaded: the lock holds, and what waited goes now.
        pub fn shell_loaded(&mut self) {
            self.locked.set(true);
            for js in std::mem::take(&mut self.pending) { self.engine.eval(&js); }
        }

        /// In a conversation (v29-thread) the page is as tall as itself: it passes the wheel on and
        /// shows no scrollbar of its own; the reader scrolls it with [`Self::at`].
        pub fn conv(&mut self, on: bool) {
            self.conv_on = on;
            if !on { self.at_y = None; }
            self.run(format!("window.__bb.conv({on})"));
        }

        pub fn monitor_link_check(&mut self, on: bool) {
            if self.link_check_monitor == on { return; }
            self.link_check_monitor = on;
            self.run(format!("window.__bb.linkCheck({on})"));
        }

        /// A card page's links are off (its own message was reported as phishing).
        pub fn set_links_off(&self, on: bool) { self.links_off.set(on); }

        /// Whether a card page's links are off.
        pub fn links_off(&self) -> bool { self.links_off.get() }

        /// Scrolls the page to `y` CSS px (the part of a conversation's page the view shows).
        /// When `keep_anchor` is true (resize restoration), the DOM reading anchor is preserved.
        pub fn at(&mut self, y: f32, keep_anchor: bool) {
            self.at_y = Some((y, keep_anchor));
            self.run(format!("window.__bb.at({},{})", y.max(0.0).round(), if keep_anchor { 1 } else { 0 }));
        }

        /// Loads a message page (hidden until laid out; the message before goes from view at
        /// once). Answers its show number.
        pub fn show(&mut self, html: &str, script: bool, bg: &str) -> u64 { self.show_under(html, script, bg, super::Under::Ground) }

        /// Shows the open message again (new colours), at the scroll position it had.
        pub fn reshow(&mut self, html: &str, script: bool, bg: &str) -> u64 { self.show_under(html, script, bg, super::Under::Keep) }

        /// Loads a message page with `under` under it until it is laid out (see [`super::Under`]).
        pub fn show_under(&mut self, html: &str, script: bool, bg: &str, under: super::Under) -> u64 {
            // Servo's speculative parser fetches before a message's policy is read: a message
            // that lets nothing remote in has its remote sources moved aside first, and opening
            // remote content reloads into a fresh Servo WebView so a blocked iframe cannot ride
            // on the newly opened gate (SL-03/SM-03).
            #[cfg(feature = "servo-reader")]
            let (html_owned, reloaded) = match &self.engine {
                Engine::Servo(s) => {
                    let (page, remote) = super::servo::page(html);
                    let reloaded = s.prepare_remote(remote);
                    (Some(page.into_owned()), reloaded)
                }
                _ => (None, false),
            };
            #[cfg(feature = "servo-reader")]
            if reloaded {
                self.locked.set(false);
                self.pending.clear();
                if self.tag != 0 { self.pending.push("window.__bb.card()".into()); }
                if self.conv_on { self.pending.push("window.__bb.conv(true)".into()); }
                if let Some((y, keep_anchor)) = self.at_y {
                    self.pending.push(format!("window.__bb.at({},{})", y.max(0.0).round(), if keep_anchor { 1 } else { 0 }));
                }
                if self.link_check_monitor { self.pending.push("window.__bb.linkCheck(true)".into()); }
            }
            #[cfg(feature = "servo-reader")]
            let html: &str = html_owned.as_deref().unwrap_or(html);
            // the engine reports the scheme this page is drawn in (`main.rs::page` says it first
            // in <html>); any other page (a document preview) is light.
            self.engine.set_scheme(html.starts_with("<!doctype html><html data-scheme=\"dark\""));
            self.seq += 1;
            self.card_show.set((self.seq, 0));
            self.asked_bg.set((self.seq, super::rgb_of(bg)));
            let js = format!("{}window.__bb.show({},{},{},{},{}){}", under.prefix(self.seq, bg), self.seq, serde_json::Value::from(html), serde_json::Value::from(bg),
                serde_json::Value::from(crate::mailview::mail_sandbox(script)), serde_json::json!(crate::search_ui::body_terms()), under.suffix());
            self.run(js);
            if self.tag == 0 { super::shown(self.seq); }
            self.seq
        }

        /// Show `n` is laid out: swap it in (a later show wins); `fade`: it fades in over the
        /// page it replaces (motion on), so no blank frame and no jump sit between the two.
        pub fn reveal(&mut self, n: u64, fade: bool) {
            if n == self.seq { self.engine.eval(&format!("window.__bb.reveal({n},{fade})")); }
        }

        /// What the view shows before its page has drawn (a theme change: the new page colour).
        pub fn set_background(&self, bg: &str) {
            self.engine.set_background(super::rgb_of(bg));
            if self.file.is_some() { self.ground.set(super::rgb_of(bg)); }
        }

        /// The view shows nothing.
        pub fn blank(&mut self, bg: &str) {
            #[cfg(feature = "servo-reader")]
            if let Engine::Servo(s) = &self.engine { s.prepare_remote(false); }
            self.seq += 1;
            self.card_show.set((self.seq, 0));
            self.ground.set(super::rgb_of(bg));
            if self.tag == 0 { super::shown(self.seq); }
            self.run(format!("window.__bb.blank({})", serde_json::Value::from(bg)));
        }

        /// Scrolls the message (a key of the reader while the native window has the keyboard).
        pub fn scroll(&self, key: &str) {
            self.engine.eval(&format!("window.__bb.scroll({})", serde_json::Value::from(key)));
        }

        pub fn seq(&self) -> u64 { self.seq }

        /// Runs one of the shell's own calls (`window.__bb...`, built by the app, never from a message).
        pub fn script(&self, js: &str) {
            if self.locked.get() { self.engine.eval(js); }
        }

        /// Places the view for this frame (draw only). A layer was put in the draw already
        /// ([`Self::put`]); this hides or parks it, or sizes a parked page.
        pub fn place(&self, cx: &mut Cx<'_, Msg>, slot: Rect, place: super::Place) {
            match &self.engine {
                Engine::Child { id, .. } => {
                    let vis = match place { super::Place::Shown => Visibility::Shown, super::Place::Parked => Visibility::Parked, super::Place::Hidden => Visibility::Hidden };
                    let _ = cx.place_child(*id, slot, vis);
                }
                Engine::Layer(l) => l.place(cx, slot, place),
                #[cfg(feature = "servo-reader")]
                Engine::Servo(s) => s.place(cx, slot, place),
            }
        }

        /// Layers: keeps the page out of view, still laying out at its place (`win_layer::hold`).
        pub fn hold(&self, cx: &mut Cx<'_, Msg>) {
            match &self.engine {
                Engine::Layer(l) => l.hold(cx),
                #[cfg(feature = "servo-reader")]
                Engine::Servo(s) => s.hold(cx),
                Engine::Child { .. } => {}
            }
        }

        /// A layer that was put in a slot before (a windowed page or a new layer cannot be held).
        pub fn can_hold(&self) -> bool {
            match &self.engine {
                Engine::Layer(l) => l.can_hold(),
                #[cfg(feature = "servo-reader")]
                Engine::Servo(s) => s.can_hold(),
                Engine::Child { .. } => false,
            }
        }

        pub fn keep_order_this_frame(&self, cx: &mut Cx<'_, Msg>) {
            if let Engine::Child { id, .. } = &self.engine { let _ = cx.keep_child_order_this_frame(*id); }
        }

        /// The page's picture as it is on screen now (before a popup covers it): RGBA, or None
        /// when the host's capture gave nothing usable (then [`Self::preview`]). A layer is never
        /// covered, so it has none.
        pub fn capture(&self, cx: &Cx<'_, Msg>) -> Option<(u32, u32, Vec<u8>)> {
            let Engine::Child { id, .. } = &self.engine else { return None };
            let img = cx.capture_child(*id, CaptureSource::Parent).ok()?;
            if img.width == 0 || img.height == 0 || super::all_black(&img.rgba) { return None; }
            Some((img.width, img.height, img.rgba))
        }

        /// The windowed view's container window.
        fn child_hwnd(&self) -> Option<HWND> {
            match &self.engine { Engine::Child { view, .. } => Some(HWND(view.hwnd().0 as _)), _ => None }
        }

        /// Writes `still` (RGBA, the view's size) into the window's own pixels under the view, just
        /// before the view is parked (v32-flicker). The window's frame is copied to the screen with
        /// its children clipped out, so under a shown view its pixels are whatever was last copied
        /// there while nothing covered it: the frame that showed the last menu, or the reader as it
        /// loaded. The host moves the view away before it copies the new frame, and the compositor
        /// can show those old pixels for a frame in between (a flash of an old menu or of a blank
        /// page under a new menu). With the still painted there first, that frame shows the page.
        /// Nothing when the view's place on screen does not match the still's size, and nothing
        /// for a layer (never parked under a popup).
        pub fn prime(&self, still: &(u32, u32, Vec<u8>)) {
            use windows::Win32::Foundation::{POINT, RECT};
            use windows::Win32::Graphics::Gdi::MapWindowPoints;
            use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
            let (w, h, rgba) = still;
            if *w == 0 || *h == 0 || rgba.len() != *w as usize * *h as usize * 4 { return; }
            let Some(hwnd) = self.child_hwnd() else { return };
            // SAFETY: handle queries on this thread's windows.
            let at = unsafe {
                let root = GetAncestor(hwnd, GA_ROOT);
                let mut r = RECT::default();
                if root.is_invalid() || GetWindowRect(hwnd, &mut r).is_err() { return; }
                let mut at = [POINT { x: r.left, y: r.top }, POINT { x: r.right, y: r.bottom }];
                MapWindowPoints(None, Some(root), &mut at);
                at
            };
            if at[1].x - at[0].x != *w as i32 || at[1].y - at[0].y != *h as i32 { return; }
            let bgra: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
            self.paint_under((at[0].x, at[0].y, *w, *h), &bgra);
        }

        /// The view is about to be shown at `slot` (it was hidden or parked): the frame's own pixels
        /// there (`bmp`, the painter's premultiplied BGRA) are written under it first. Until
        /// WebView2 has drawn its first frame the view shows what is under it, and the frame was
        /// copied to the screen with the view clipped out: without this, the window as it was
        /// before (the Files list behind a new preview) shows through it for a few frames. A
        /// layer needs none: its slot's ground is in the frame.
        pub fn prime_show(&self, slot: Rect, scale: f32, bmp: &mdshared_text::Bitmap) {
            if self.layered() { return; }
            let edge = |v: f32| (v * scale).round() as i64;
            let (x0, y0) = (edge(slot.x).max(0), edge(slot.y).max(0));
            let (x1, y1) = (edge(slot.right()).min(bmp.width as i64), edge(slot.bottom()).min(bmp.height as i64));
            if x1 <= x0 || y1 <= y0 { return; }
            let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
            let stride = bmp.width as usize * 4;
            let mut rows = Vec::with_capacity(w * h * 4);
            for y in y0 as usize..y1 as usize {
                let o = y * stride + x0 as usize * 4;
                rows.extend(bmp.pixels[o..o + w * 4].chunks_exact(4).flat_map(|p| [p[0], p[1], p[2], 255]));
            }
            self.paint_under((x0 as i32, y0 as i32, w as u32, h as u32), &rows);
        }

        /// Writes `bgra` (`w` x `h` opaque pixels) at device `x, y` of the window's own pixels,
        /// under its children: a cache DC with no DCX_CLIPCHILDREN.
        fn paint_under(&self, (x, y, w, h): (i32, i32, u32, u32), bgra: &[u8]) {
            use windows::Win32::Graphics::Gdi::{GdiFlush, GetDCEx, ReleaseDC, SetDIBitsToDevice, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DCX_CACHE, DIB_RGB_COLORS};
            // tools/flicker's A/B switch (automation runs only): the build as it was without it
            if crate::automation::enabled() && std::env::var_os("MDMAIL_FLICKER_NO_PRIME").is_some() { return; }
            if w == 0 || h == 0 || bgra.len() != w as usize * h as usize * 4 { return; }
            let Some(child) = self.child_hwnd() else { return };
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w as i32, biHeight: -(h as i32), biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
                ..Default::default()
            };
            // SAFETY: handles of this thread's windows; the DIB rows are `w` x `h` 32-bit pixels we
            // own for the length of the call; the cache DC is released on every path.
            unsafe {
                let root = GetAncestor(child, GA_ROOT);
                if root.is_invalid() { return; }
                let dc = GetDCEx(Some(root), None, DCX_CACHE);
                if dc.is_invalid() { return; }
                SetDIBitsToDevice(dc, x, y, w, h, 0, 0, 0, h, bgra.as_ptr().cast(), &info, DIB_RGB_COLORS);
                let _ = GdiFlush();
                ReleaseDC(Some(root), dc);
            }
        }

        /// Asks WebView2 for its own picture; it comes back as `WebEvent::Preview(n, png)`.
        pub fn preview(&mut self) -> Result<u64, String> {
            self.previews += 1;
            let (n, tag, reader_gen) = (self.previews, self.file.as_ref().map_or(self.tag, |f| content(f).tag()), self.reader_gen);
            let wv = self.engine.core().ok_or(NOT_WEBVIEW2)?;
            // SAFETY: COM calls on the thread that made the view; the stream frees its memory
            // when released, and WebView2 keeps the handler and stream until it answers.
            let stream: IStream = unsafe { CreateStreamOnHGlobal(Default::default(), true) }.map_err(|e| e.to_string())?;
            let read = stream.clone();
            let handler = CapturePreviewCompletedHandler::create(Box::new(move |res| {
                let out = res.map_err(|e| e.to_string()).and_then(|()| read_stream(&read).map_err(|e| e.to_string()));
                send_from_for(tag, reader_gen, WebEvent::Preview(n, out));
                Ok(())
            }));
            unsafe { wv.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &stream, &handler) }.map_err(|e| e.to_string())?;
            Ok(n)
        }

        /// Whether the keyboard is in the page now (the thread's focus is the page's window or
        /// one inside it).
        pub fn has_keyboard(&self) -> bool {
            match &self.engine {
                Engine::Child { view, .. } => {
                    let hwnd = HWND(view.hwnd().0 as _);
                    // SAFETY: queries of this thread's focus and windows.
                    unsafe { let current = GetFocus(); !current.is_invalid() && (current == hwnd || IsChild(hwnd, current).as_bool()) }
                }
                Engine::Layer(l) => l.has_keyboard(),
                #[cfg(feature = "servo-reader")]
                Engine::Servo(s) => s.has_keyboard(),
            }
        }

        /// The keyboard into the page (F6, a click), or back to the window.
        pub fn focus(&self, into: bool) {
            match &self.engine {
                Engine::Child { view, .. } => {
                    if self.file.is_some() {
                        let hwnd = HWND(view.hwnd().0 as _);
                        // SetFocus on an inactive app can activate it. Only hand an existing Files
                        // child focus back to mdmail when mdmail is already the foreground window.
                        let safe = unsafe {
                            let active = GetForegroundWindow() == GetAncestor(hwnd, GA_ROOT);
                            let current = GetFocus();
                            active && (into || current == hwnd || IsChild(hwnd, current).as_bool())
                        };
                        if !safe || crate::automation::enabled() { return; }
                    }
                    let _ = if into { view.focus() } else { view.focus_parent() };
                }
                Engine::Layer(l) => {
                    // the same care for every layer: the keyboard moves only within the window
                    // that is in front, and leaving takes it back only from the page itself
                    let parent = l.parent();
                    // SAFETY: queries of this thread's input state and windows.
                    let (front, inside) = unsafe {
                        let current = GetFocus();
                        (GetForegroundWindow() == parent, current != parent && IsChild(parent, current).as_bool())
                    };
                    if into && front { l.focus(true); } else if !into && inside { l.focus(false); }
                }
                // the keyboard stays the window's: it passes the page its keys
                #[cfg(feature = "servo-reader")]
                Engine::Servo(s) => s.focus(into),
            }
        }

        pub fn forget(self, cx: &mut Cx<'_, Msg>) {
            if self.file.is_some() { self.focus(false); }
            match self.engine {
                Engine::Child { id, .. } => { cx.unregister_child(id); }
                Engine::Layer(l) => l.forget(cx),
                #[cfg(feature = "servo-reader")]
                Engine::Servo(s) => s.forget(cx),
            }
            let source = self.drop_source;
            post::hop(move |sh, cx| sh.file_hover(cx, source, false));
        }
    }


    fn read_stream(stream: &IStream) -> windows::core::Result<Vec<u8>> {
        // SAFETY: COM calls on a live stream; `out` has `len` bytes of room and `read` is written.
        unsafe {
            let mut stat = Default::default();
            stream.Stat(&mut stat, STATFLAG_NONAME)?;
            let len = stat.cbSize as usize;
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            let mut out = vec![0u8; len];
            let mut read = 0u32;
            stream.Read(out.as_mut_ptr().cast(), len as u32, Some(&mut read)).ok()?;
            out.truncate(read as usize);
            Ok(out)
        }
    }
}

/// The text reader is used on platforms without a native browser backend.
#[cfg(not(any(windows, target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader")))))]
pub struct MailWeb;

#[cfg(not(any(windows, target_os = "macos", all(target_os = "linux", any(feature = "linux-web", feature = "servo-reader")))))]
impl MailWeb {
    pub fn create(_cx: &mut mdshared_ui::host::Cx<'_, super::Msg>) -> Result<MailWeb, String> { Err("no HTML view on this system yet".into()) }
    pub fn create_card(_cx: &mut mdshared_ui::host::Cx<'_, super::Msg>, _tag: u32) -> Result<MailWeb, String> { Err("no HTML view on this system yet".into()) }
    pub fn create_file(_cx: &mut mdshared_ui::host::Cx<'_, super::Msg>) -> Result<MailWeb, String> { Err("no HTML view on this system yet".into()) }
    pub fn reader_gen(&self) -> u64 { 0 }
    pub fn clear_file(&mut self, _deadline: std::time::Instant) -> bool { false }
    pub fn set_file_undo(&self, _enabled: bool) {}
    pub fn file_visible(&self) -> bool { false }
    pub fn file_clear_ready(&self) -> bool { false }
    pub fn file_failure(&self) -> Option<FileFailure> { None }
    pub fn expire_file_clear(&self, _now: std::time::Instant) -> bool { false }
    pub fn show_file(&mut self, _generation: u64, _html: Option<&str>, _pdf: Option<Vec<u8>>, _remote: bool) -> Result<(), String> { Err("no HTML view".into()) }
    pub fn shell_loaded(&mut self) {}
    pub fn conv(&mut self, _on: bool) {}
    pub fn set_links_off(&self, _on: bool) {}
    pub fn monitor_link_check(&mut self, _on: bool) {}
    pub fn links_off(&self) -> bool { false }
    pub fn at(&mut self, _y: f32, _keep_anchor: bool) {}
    pub fn show(&mut self, _html: &str, _script: bool, _bg: &str) -> u64 { 0 }
    pub fn reshow(&mut self, _html: &str, _script: bool, _bg: &str) -> u64 { 0 }
    pub fn show_under(&mut self, _html: &str, _script: bool, _bg: &str, _under: Under) -> u64 { 0 }
    pub fn reveal(&mut self, _n: u64, _fade: bool) {}
    pub fn blank(&mut self, _bg: &str) {}
    pub fn set_background(&self, _bg: &str) {}
    pub fn scroll(&self, _key: &str) {}
    pub fn layered(&self) -> bool { false }
    pub fn seq(&self) -> u64 { 0 }
    pub fn script(&self, _js: &str) {}
    pub fn is_servo(&self) -> bool { false }
    pub fn remote_gate(&self) -> Option<bool> { None }
    pub fn freeze(&self, _on: bool) {}
    pub fn holds_frames(&self) -> bool { false }
    pub fn thaw_dropping(&self) {}
    pub fn mark_frames(&self) {}
    pub fn place(&self, _cx: &mut mdshared_ui::host::Cx<'_, super::Msg>, _slot: Rect, _place: Place) {}
    pub fn keep_order_this_frame(&self, _cx: &mut mdshared_ui::host::Cx<'_, super::Msg>) {}
    pub fn capture(&self, _cx: &mdshared_ui::host::Cx<'_, super::Msg>) -> Option<(u32, u32, Vec<u8>)> { None }
    pub fn prime(&self, _still: &(u32, u32, Vec<u8>)) {}
    pub fn prime_show(&self, _slot: Rect, _scale: f32, _bmp: &mdshared_text::Bitmap) {}
    pub fn preview(&mut self) -> Result<u64, String> { Err("no HTML view".into()) }
    pub fn has_keyboard(&self) -> bool { false }
    pub fn focus(&self, _into: bool) {}
    pub fn forget(self, _cx: &mut mdshared_ui::host::Cx<'_, super::Msg>) {}
}

#[cfg(test)]
mod tests {

    #[test]
    fn only_the_same_message_stays_under_a_new_show() {
        // another message (or none known): the one on screen goes from view at once
        assert_eq!(Under::of(Some("a"), Some("b")), Under::Ground);
        assert_eq!(Under::of(None, Some("b")), Under::Ground);
        assert_eq!(Under::of(Some("a"), None), Under::Ground);
        assert_eq!(Under::of(None, None), Under::Ground);
        // the same message shown again: it stays under the new frame
        assert_eq!(Under::of(Some("a"), Some("a")), Under::Same);
        assert_eq!(Under::Ground.suffix(), "");
        assert_eq!(Under::Same.suffix(), ";window.__bb.over()");
        assert_eq!(Under::Keep.suffix(), ";window.__bb.keep()");
        // a kept page: swapped in first, and only a view without it makes the page
        assert_eq!(Under::SwapIn(7).suffix(), "");
        assert_eq!(Under::SwapIn(7).prefix(12, "#fff"), "window.__bb.swap(12,7,\"#fff\")||");
        assert_eq!(Under::Ground.prefix(12, "#fff"), "");
        assert_eq!(Under::Same.prefix(12, "#fff"), "");
        // the stand-in sent for a kept page says the same of remote content as the page
        assert!(crate::mailview::page_allows_remote(kept_stub(true)));
        assert!(!crate::mailview::page_allows_remote(kept_stub(false)));
        assert_eq!(parse_prepped("13:840.5:1"), Some(WebEvent::Prepped(13, 840.5, true)));
        assert_eq!(parse_prepped("13:840:0"), Some(WebEvent::Prepped(13, 840.0, false)));
        assert_eq!(parse_prepped("13:-4:0"), None);
        assert_eq!(parse_prepped("x:4:0"), None);
        assert_eq!(parse_fronted("13:1"), Some(WebEvent::Fronted(13, true)));
        assert_eq!(parse_fronted("13:0"), Some(WebEvent::Fronted(13, false)));
        assert_eq!(parse_fronted("13"), None);
    }
    use super::*;

    #[test]
    fn a_page_colour_reads_as_the_views_background() {
        assert_eq!(rgb_of("#202020"), [0x20, 0x20, 0x20]);
        assert_eq!(rgb_of("#FBFBFB"), [0xfb, 0xfb, 0xfb]);
        assert_eq!(rgb_of(file_stage_bg(true)), [0xe6, 0xe6, 0xe6]);
        assert_eq!(rgb_of(file_stage_bg(false)), [0xff, 0xff, 0xff]);
        // never white for something unexpected: a dark grey
        assert_eq!(rgb_of("rgb(1,2,3)"), [32, 32, 32]);
        assert_eq!(rgb_of("#12"), [32, 32, 32]);
    }

    #[test]
    fn external_drop_converts_the_child_event_point_at_high_dpi() {
        let size = (1280.0, 800.0);
        assert_eq!(drop_client_point((150, 30), (1050, 120), 1.5, size), Some((800.0, 100.0)));
        assert_eq!(drop_client_point((960, 50), (1050, 120), 1.5, size), None);
        assert_eq!(drop_client_point((1, -200), (1050, 120), 1.5, size), None);
    }

    #[test]
    fn file_accelerator_claims_ctrl_z_only_for_an_app_undo() {
        assert!(file_accel_key(0x5A, true, false, false, false).is_none());
        assert!(matches!(file_accel_key(0x5A, true, false, false, true), Some((KeyName::Char('z'), _))));
        assert!(file_accel_key(0x5A, true, true, false, true).is_none());
    }

    #[test]
    fn a_frame_may_only_load_its_srcdoc() {
        assert!(frame_navigation_allowed("about:srcdoc") && frame_navigation_allowed("about:blank"));
        assert!(!frame_navigation_allowed("https://evil.example/") && !frame_navigation_allowed("data:text/html,x") && !frame_navigation_allowed("javascript:1"));
    }

    #[test]
    fn the_link_policy_at_click_time() {
        assert_eq!(link_action("https://example.com/a", false), LinkAct::Browser("https://example.com/a".into()));
        assert_eq!(link_action(" HTTP://example.com ", false), LinkAct::Browser("HTTP://example.com".into()));
        assert_eq!(link_action("mailto:ada@example.com?subject=Hi", false), LinkAct::Compose("mailto:ada@example.com?subject=Hi".into()));
        // links off (reported as phishing): nothing opens, not even mail
        assert_eq!(link_action("https://example.com/a", true), LinkAct::Refuse);
        assert_eq!(link_action("mailto:ada@example.com", true), LinkAct::Refuse);
        for bad in ["javascript:alert(1)", "file:///C:/x", "data:text/html,hi", "ms-settings:", ""] {
            assert_eq!(link_action(bad, false), LinkAct::Refuse, "{bad}");
        }
    }

    #[test]
    fn the_navigation_lock_keeps_the_view_on_the_message() {
        // before the shell loaded its own page may load
        assert_eq!(navigation("data:text/html,shell", false, false), (true, None));
        // locked: only message frames; a web link goes to the browser, the view stays
        assert_eq!(navigation("about:srcdoc", true, false), (true, None));
        assert_eq!(navigation("about:blank", true, false), (true, None));
        assert_eq!(navigation("data:text/html,evil", true, false), (false, None));
        assert_eq!(navigation("https://evil.example/", true, false), (false, Some("https://evil.example/".into())));
        assert_eq!(navigation("https://evil.example/", true, true), (false, None), "links off: not even the browser");
        assert_eq!(navigation("file:///C:/Windows", true, false), (false, None));
        assert_eq!(navigation("mailto:a@b.c", true, false), (false, None));
    }

    #[test]
    fn keys_from_the_page_reach_the_window() {
        let key = |name, mods, repeat| Some(WebEvent::Key { name, mods, repeat });
        assert_eq!(page_key("|r"), key(KeyName::Char('r'), Mods::default(), false));
        assert_eq!(page_key("s|R"), key(KeyName::Char('R'), Mods { shift: true, ..Mods::default() }, false));
        assert_eq!(page_key("|Escape"), key(KeyName::Escape, Mods::default(), false));
        assert_eq!(page_key("|Delete"), key(KeyName::Delete, Mods::default(), false));
        assert_eq!(page_key("r|Delete"), key(KeyName::Delete, Mods::default(), true));
        assert_eq!(page_key("csr|g"), key(KeyName::Char('g'), Mods { ctrl: true, shift: true, ..Mods::default() }, true));
        assert_eq!(page_key("|ArrowLeft"), None);
        assert_eq!(page_key("r|PageDown"), key(KeyName::PageDown, Mods::default(), true));
        assert_eq!(page_key("s| "), key(KeyName::Space, Mods { shift: true, ..Mods::default() }, false));
        assert_eq!(page_key("nonsense"), None);
        // accelerators: F6 leaves the view, Ctrl shortcuts reach the window, editing keys stay
        assert_eq!(accel_key(0x75, false, false, false), Some((KeyName::F(6), Mods::default())));
        assert_eq!(accel_key(0x75, false, true, false), Some((KeyName::F(6), Mods { shift: true, ..Mods::default() })));
        assert_eq!(accel_key(0x1B, false, false, false), Some((KeyName::Escape, Mods::default())));
        assert_eq!(accel_key(0x25, false, false, true), Some((KeyName::Left, Mods { alt: true, ..Mods::default() })));
        assert!(file_accel_key(0x25, false, false, true, false).is_none());
        let bracket = mdshared_ui::keys::MAC.then(|| (KeyName::Char('['), Mods { ctrl: true, ..Mods::default() }));
        assert_eq!(accel_key(0xDB, true, false, false), bracket);
        assert_eq!(accel_key(0xDB, true, true, false), None);
        assert_eq!(accel_key(0x52, true, true, false), Some((KeyName::Char('r'), Mods { ctrl: true, shift: true, ..Mods::default() })));
        for editing in [0x43, 0x41, 0x58, 0x56, 0x5A, 0x59] { assert_eq!(accel_key(editing, true, false, false), None); }
        assert_eq!(accel_key(0x52, false, false, false), None, "a plain letter is the page's (it posts the shortcut itself)");
    }

    #[test]
    fn the_view_is_parked_when_covered_or_too_small() {
        let slot = Rect::new(10.0, 10.0, 400.0, 300.0);
        assert_eq!(placement(slot, true, false), Place::Shown);
        assert_eq!(placement(slot, true, true), Place::Parked);
        assert_eq!(placement(Rect::new(0.0, 0.0, 400.0, 10.0), true, false), Place::Parked);
        assert_eq!(placement(slot, false, false), Place::Hidden);
        assert!(all_black(&[0, 0, 0, 255, 1, 2, 3, 255]));
        assert!(!all_black(&[200, 0, 0, 255]));
    }

    #[test]
    fn engaged_ipc_message_parses_show_sequence() {
        assert_eq!(parse_engaged("engaged:42"), Some(WebEvent::Engaged(42)));
        assert_eq!(parse_engaged("engaged:0"), Some(WebEvent::Engaged(0)));
        assert_eq!(parse_engaged("engaged:bad"), None);
        assert_eq!(parse_engaged("engaged:"), None);
        assert_eq!(parse_engaged("other:42"), None);
        assert_eq!(parse_anchor("anchor:7:320"), Some(WebEvent::Anchor(7, 320.0)));
        assert_eq!(parse_anchor("anchor:7:0"), Some(WebEvent::Anchor(7, 0.0)));
        assert_eq!(parse_anchor("anchor:7:-5"), None);
        assert_eq!(parse_anchor("anchor:7:NaN"), None);
        assert_eq!(parse_anchor("anchor:bad:10"), None);
    }
}
